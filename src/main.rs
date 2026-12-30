#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod interface;
mod worker;

use anyhow::Result;
use arboard::Clipboard;
use pulse_ui::{self as pulse, Shell, eframe, egui};
use rfd::FileDialog;
use std::{
    path::PathBuf,
    sync::{Arc, mpsc::TryRecvError},
    time::Duration,
};
use voice::{
    files,
    speech::{self, Engine, Input, Signal},
    transcript::{Destination, Dictionary, Transcript, Vocabulary},
};
use worker::{Done, Job, Message};

fn main() {
    pulse::run("Voice", |cc, shell| Voice::new(&cc.egui_ctx, shell));
}

const DICTATE: usize = 0;
const REVIEW: usize = 1;
const VOCABULARY: usize = 2;
const OUTPUT: usize = 3;
const SETTINGS: &str = "vocabulary.json";

enum Prompt {
    Clear,
    Close,
    Reapply,
    AddText(String),
}

struct Voice {
    shell: Shell,
    page: usize,
    devices: Vec<Engine>,
    selected: usize,
    job: Option<Job>,
    session: Transcript,
    revision: u64,
    destination: Destination,
    dictionary: Arc<Dictionary>,
    saved: Vocabulary,
    draft: Vocabulary,
    heard: String,
    correction: String,
    test_phrase: String,
    status: String,
    error: Option<String>,
    prompt: Option<Prompt>,
    quitting: bool,
}

impl Voice {
    fn new(ctx: &egui::Context, shell: Shell) -> Self {
        let config = Vocabulary::load(&shell.dir.join(SETTINGS))
            .and_then(|v| Dictionary::build(&v).map(|d| (v, d)));
        let (saved, dictionary, error) = match config {
            Ok((v, d)) => (v, d, None),
            Err(e) => {
                let v = Vocabulary::default();
                let d = Dictionary::build(&v).expect("Built-in technical terms are valid");
                (
                    v,
                    d,
                    Some(format!("Using defaults. Could not load vocabulary: {e:#}")),
                )
            }
        };
        let mut app = Self {
            shell,
            page: DICTATE,
            devices: Vec::new(),
            selected: 0,
            job: None,
            session: Transcript::default(),
            revision: 0,
            destination: Destination::Notes,
            dictionary: Arc::new(dictionary),
            draft: saved.clone(),
            saved,
            heard: String::new(),
            correction: String::new(),
            test_phrase: String::new(),
            status: String::new(),
            error,
            prompt: None,
            quitting: false,
        };
        app.check_engines(ctx);
        app
    }

    fn queue(&mut self, job: Result<Job>) {
        match job {
            Ok(job) => self.job = Some(job),
            Err(e) => self.error = Some(format!("Could not start task: {e:#}")),
        }
    }

    fn check_engines(&mut self, ctx: &egui::Context) {
        if self.job.is_some() {
            return;
        }
        self.devices.clear();
        self.queue(Job::work(
            ctx,
            "Checking installed speech languages",
            || Ok(Done::Engines(speech::engines()?)),
        ));
    }

    fn start(&mut self, ctx: &egui::Context, input: Input) {
        if self.job.is_some() {
            return;
        }
        let Some(engine) = self.devices.get(self.selected).cloned() else {
            self.error = Some("No Microsoft desktop speech language is ready. Check the language options and retry.".into());
            return;
        };
        self.error = None;
        self.status.clear();
        self.page = DICTATE;
        self.queue(Job::recognize(ctx, engine, input));
        if self
            .job
            .as_ref()
            .and_then(|job| job.capture.as_ref())
            .is_some_and(|c| c.microphone)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(
                "Voice • Starting microphone".into(),
            ));
        }
    }

    fn add_text(
        &mut self,
        ctx: &egui::Context,
        input: impl FnOnce() -> Result<String> + Send + 'static,
    ) {
        self.error = None;
        let mut session = self.session.clone();
        let dictionary = self.dictionary.clone();
        self.queue(Job::work(ctx, "Applying vocabulary", move || {
            session.append(&input()?, &dictionary)?;
            Ok(Done::Text(session))
        }));
    }

    fn open(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        if self.job.is_some() {
            return;
        }
        let mut paths = paths.into_iter();
        match (paths.next(), paths.next()) {
            (Some(path), None) if files::extension(&path) == "wav" => {
                self.start(ctx, Input::Wave(path))
            }
            (Some(path), None) if files::extension(&path) == "txt" => {
                self.add_text(ctx, move || files::load_text(&path));
            }
            _ => {
                self.error = Some("Open one local mono PCM WAV or UTF-8 TXT file at a time.".into())
            }
        }
    }

    fn choose(&mut self, ctx: &egui::Context) {
        if let Some(path) = FileDialog::new()
            .set_title("Append local audio or text")
            .add_filter("WAV recording or text", &["wav", "txt"])
            .pick_file()
        {
            self.open(ctx, vec![path]);
        }
    }

    fn apply_settings(&mut self, ctx: &egui::Context) {
        self.error = None;
        let settings = self.draft.clone();
        let path = self.shell.dir.join(SETTINGS);
        self.queue(Job::work(ctx, "Validating corrections", move || {
            let dictionary = Dictionary::build(&settings)?;
            settings.save(&path)?;
            Ok(Done::Vocabulary(settings, Arc::new(dictionary)))
        }));
    }

    fn reapply(&mut self, ctx: &egui::Context) {
        self.error = None;
        let mut session = self.session.clone();
        let dictionary = self.dictionary.clone();
        self.queue(Job::work(ctx, "Reapplying saved vocabulary", move || {
            session.reapply(&dictionary)?;
            Ok(Done::Text(session))
        }));
    }

    fn copy(&mut self) {
        let text = self.destination.format(&self.session.reviewed);
        if text.is_empty() {
            return;
        }
        let result = Clipboard::new().and_then(|mut clipboard| clipboard.set_text(text));
        match result {
            Ok(()) => {
                self.error = None;
                self.shell
                    .notice("Copied. Switch to your destination and press Ctrl+V.");
            }
            Err(e) => {
                self.error = Some(format!(
                    "Clipboard unavailable. Retry or save a text file. {e}"
                ))
            }
        }
    }

    fn save_output(&mut self, ctx: &egui::Context) {
        let text = self.destination.format(&self.session.reviewed);
        if text.is_empty() {
            return;
        }
        if let Some(mut path) = FileDialog::new()
            .set_title("Save a new transcript")
            .add_filter("UTF-8 text", &["txt"])
            .set_file_name("Transcript.txt")
            .save_file()
        {
            if path.extension().is_none() {
                path.set_extension("txt");
            }
            self.error = None;
            self.queue(Job::work(ctx, "Saving output", move || {
                files::save_text(&path, &text)?;
                Ok(Done::Saved(path))
            }));
        }
    }

    fn received(&mut self, job: &mut Job, signal: Signal) {
        let Some(capture) = &mut job.capture else {
            return;
        };
        match signal {
            Signal::Started => capture.active = true,
            Signal::Level(level) => capture.level = level,
            Signal::Interference(hint) => capture.interference = hint,
            Signal::Hypothesis(text) => capture.partial = text,
            Signal::Rejected => {
                capture.partial.clear();
                capture.rejected += 1;
            }
            Signal::Phrase(text) => {
                capture.partial.clear();
                if let Err(e) = self.session.append(&text, &self.dictionary) {
                    self.error = Some(e.to_string());
                    job.stop();
                } else {
                    capture.phrases += 1;
                }
            }
        }
    }

    fn completed(&mut self, result: Result<Done>, job: &Job) {
        match result {
            Ok(Done::Engines(engines)) => {
                self.devices = engines;
                self.selected = self.selected.min(self.devices.len().saturating_sub(1));
            }
            Ok(Done::Speech) => {
                if let Some(capture) = &job.capture {
                    self.status = if capture.phrases == 0 {
                        "No final phrases. Check the language and input, pause after speaking, then retry.".into()
                    } else {
                        format!(
                            "{} final phrases • {} unclear. Check the wording in Review.",
                            capture.phrases, capture.rejected
                        )
                    };
                    self.revision += 1;
                }
            }
            Ok(Done::Vocabulary(settings, dictionary)) => {
                self.saved = settings;
                self.dictionary = dictionary;
                self.shell.notice(
                    "Saved for future phrases. Choose Reapply in Review to update existing text.",
                );
            }
            Ok(Done::Text(session)) => {
                self.session = session;
                self.page = REVIEW;
                self.revision += 1;
            }
            Ok(Done::Saved(path)) => {
                if self.destination == Destination::Notes {
                    self.session.dirty = false;
                }
                self.shell.notice(format!("Saved {}", path.display()));
            }
            Err(error) => {
                let error = match job.capture.as_ref() {
                    Some(c) if c.microphone => error.context(
                        "Microphone stopped. Check Windows sound input and desktop app microphone permission, then retry"),
                    Some(_) => error.context(
                        "WAV stopped. Check for 16-bit mono PCM and a matching installed speech language"),
                    None => error,
                };
                self.error = Some(format!("{error:#}"));
            }
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(mut job) = self.job.take() else {
            return;
        };
        for _ in 0..128 {
            match job.updates.try_recv() {
                Ok(Message::Speech(signal)) => {
                    if matches!(signal, Signal::Started)
                        && job.capture.as_ref().is_some_and(|c| c.microphone)
                    {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Title(
                            "Voice • Microphone active".into(),
                        ));
                    }
                    self.received(&mut job, signal);
                }
                Ok(Message::Finished(result)) => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Title("Voice".into()));
                    self.completed(result, &job);
                    return;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Title("Voice".into()));
                    self.error =
                        Some("Worker stopped. Check the speech language and retry.".into());
                    return;
                }
            }
        }
        ctx.request_repaint_after(Duration::from_millis(100));
        self.job = Some(job);
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers, ViewportCommand};
        let close = ctx.input(|i| i.viewport().close_requested()) && !self.quitting;
        if let Some(job) = &self.job {
            if close {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.shell
                    .notice("Waiting for the current task to finish. Close again when ready.");
            }
            if let Some(capture) = &job.capture {
                let minimized = ctx.input(|i| i.viewport().minimized == Some(true));
                if close
                    || (capture.microphone && minimized)
                    || ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
                {
                    job.stop();
                }
            }
            return;
        }
        if close && (self.session.dirty || self.draft != self.saved || self.prompt.is_some()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if self.prompt.is_none() {
                self.prompt = Some(Prompt::Close);
            }
        }
        if self.prompt.is_some() {
            return;
        }
        let dropped = pulse::dropped(ctx);
        if !dropped.is_empty() {
            self.open(ctx, dropped);
        } else if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::O)) {
            self.choose(ctx);
        } else if self.page == OUTPUT {
            if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::C)) {
                self.copy();
            } else if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::S)) {
                self.save_output(ctx);
            }
        }
    }
}

impl eframe::App for Voice {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll(ctx);
        self.shortcuts(ctx);
        self.shell.nav(
            ctx,
            &mut self.page,
            &[
                ("\u{e720}", "Dictate"),
                ("\u{e70f}", "Review"),
                ("\u{e82d}", "Vocabulary"),
                ("\u{e8c8}", "Output"),
            ],
            "Ctrl+O   WAV or text\nEsc   Stop input\nCtrl+B   Sidebar",
        );
        pulse::body(self.shell.t).show(ctx, |ui| {
            self.progress(ui);
            if let Some(message) = &self.error {
                let dismiss = ui
                    .horizontal(|ui| {
                        let dismiss = ui.small_button("Dismiss").clicked();
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(message).color(self.shell.t.danger),
                            )
                            .wrap(),
                        );
                        dismiss
                    })
                    .inner;
                if dismiss {
                    self.error = None;
                }
            }
            egui::ScrollArea::vertical()
                .id_salt(self.page)
                .show(ui, |ui| {
                    ui.add_enabled_ui(self.job.is_none(), |ui| match self.page {
                        DICTATE => self.dictate(ui),
                        REVIEW => self.review(ui),
                        VOCABULARY => self.vocabulary(ui),
                        _ => self.output(ui),
                    });
                });
        });
        self.modal(ctx);
        self.shell.finish(ctx);
    }
}
