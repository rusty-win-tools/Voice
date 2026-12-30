use anyhow::{Context, Result};
use pulse_ui::egui;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Instant,
};
use voice::{
    speech::{self, Engine, Input, Signal},
    transcript::{Dictionary, Transcript, Vocabulary},
};

pub enum Done {
    Engines(Vec<Engine>),
    Speech,
    Text(Transcript),
    Vocabulary(Vocabulary, Arc<Dictionary>),
    Saved(PathBuf),
}

pub enum Message {
    Speech(Signal),
    Finished(Result<Done>),
}

pub struct Job {
    pub label: String,
    pub updates: mpsc::Receiver<Message>,
    pub capture: Option<Capture>,
    stop: Arc<AtomicBool>,
}

pub struct Capture {
    pub microphone: bool,
    pub started: Instant,
    pub active: bool,
    pub level: u8,
    pub phrases: usize,
    pub rejected: usize,
    pub partial: String,
    pub interference: &'static str,
}

impl Job {
    fn run(
        ctx: &egui::Context,
        label: String,
        capture: Option<Capture>,
        task: impl FnOnce(&AtomicBool, &mut dyn FnMut(Signal) -> Result<()>) -> Result<Done>
        + Send
        + 'static,
    ) -> Result<Self> {
        let ctx = ctx.clone();
        let (tx, updates) = mpsc::sync_channel(128);
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        thread::Builder::new()
            .name("Voice worker".into())
            .spawn(move || {
                let result = task(&flag, &mut |signal| {
                    if matches!(signal, Signal::Level(_) | Signal::Hypothesis(_)) {
                        // A slow/minimized window can skip interim updates, never final phrases.
                        let _ = tx.try_send(Message::Speech(signal));
                    } else {
                        tx.send(Message::Speech(signal)).context("Session closed")?;
                    }
                    ctx.request_repaint();
                    Ok(())
                });
                let _ = tx.send(Message::Finished(result));
                ctx.request_repaint();
            })?;
        Ok(Self {
            label,
            updates,
            capture,
            stop,
        })
    }

    pub fn work(
        ctx: &egui::Context,
        label: &str,
        task: impl FnOnce() -> Result<Done> + Send + 'static,
    ) -> Result<Self> {
        Self::run(ctx, label.into(), None, move |_, _| task())
    }

    pub fn recognize(ctx: &egui::Context, engine: Engine, input: Input) -> Result<Self> {
        let label = match &input {
            Input::Microphone => "Default speech microphone".into(),
            Input::Wave(path) => path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
        };
        let capture = Capture {
            microphone: matches!(input, Input::Microphone),
            started: Instant::now(),
            active: false,
            level: 0,
            phrases: 0,
            rejected: 0,
            partial: String::new(),
            interference: "",
        };
        Self::run(ctx, label, Some(capture), move |stop, send| {
            speech::recognize(&engine, &input, stop, send)?;
            Ok(Done::Speech)
        })
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop();
    }
}
