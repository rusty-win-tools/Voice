use anyhow::{Context, Result, anyhow, bail, ensure};
use rusty_voice_engine::{
    files,
    speech::{self, Input, Signal},
    transcript::{Destination, Dictionary, TECHNICAL, Transcript, Vocabulary},
};
use serde_json::{Value, json};
use std::{
    fs::File,
    path::{Component, Path, PathBuf, Prefix},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread::{self, JoinHandle},
    time::{Instant, SystemTime},
};
use windows::{Win32::Storage::FileSystem::GetDriveTypeW, core::HSTRING};

#[derive(Default)]
pub struct Engine {
    profile: Option<File>,
    session: Option<Session>,
    languages: Vec<speech::Engine>,
    capture: Option<Capture>,
    selected: Option<Selected>,
    ticket: u64,
}

enum Selected {
    Text(String),
    Wave {
        path: PathBuf,
        duration: u64,
        modified: SystemTime,
        size: u64,
    },
}

struct Session {
    words: Transcript,
    saved: Vocabulary,
    dictionary: Dictionary,
}

impl Session {
    fn new(saved: Vocabulary) -> Result<Self> {
        let dictionary = Dictionary::build(&saved)?;
        Ok(Self {
            words: Transcript::default(),
            saved,
            dictionary,
        })
    }

    fn document(&self) -> Value {
        json!({
            "raw": self.words.raw, "reviewed": self.words.reviewed,
            "changes": self.words.changes, "manual": self.words.manual, "dirty": self.words.dirty,
            "words": self.words.reviewed.split_whitespace().count()
        })
    }

    fn settings(&self) -> Value {
        json!({"rules": self.saved, "count": self.dictionary.custom_count})
    }

    fn save_rules(&mut self, path: &Path, rules: Vocabulary) -> Result<Value> {
        let dictionary = Dictionary::build(&rules)?;
        ensure!(
            Vocabulary::load(path)? == self.saved,
            "Vocabulary changed in another window. Reopen Voice before saving."
        );
        rules.save(path)?;
        self.saved = rules;
        self.dictionary = dictionary;
        Ok(self.settings())
    }

    fn output(&self, request: &Value) -> Result<(Destination, String)> {
        let destination = Destination::ALL
            .into_iter()
            .find(|d| request["format"] == d.name())
            .context("Choose an output format.")?;
        Ok((destination, destination.format(&self.words.reviewed)))
    }

    fn change(&mut self, op: &str, request: &Value) -> Result<Value> {
        match op {
            "append" => self.words.append(text(request)?, &self.dictionary)?,
            "edit" => {
                let review = text(request)?;
                ensure!(!self.words.raw.is_empty(), "Add input before editing.");
                if review != self.words.reviewed {
                    self.words.reviewed = review.to_owned();
                    self.words.dirty = true;
                    self.words.manual = true;
                }
            }
            "reapply" => {
                ensure!(!self.words.raw.is_empty(), "Add input first.");
                ensure!(
                    !self.words.manual || request["consent"] == true,
                    "Confirm replacing manual edits."
                );
                self.words.reapply(&self.dictionary)?;
            }
            "clear" => {
                ensure!(
                    request["consent"] == true,
                    "Confirm clearing this transcript."
                );
                self.words = Transcript::default();
            }
            "save" => {
                let (format, output) = self.output(request)?;
                ensure!(
                    request["preview"] == output,
                    "The transcript changed. Review it again."
                );
                files::save_text(&local_file(request, true)?, &output)?;
                if format == Destination::Notes {
                    self.words.dirty = false;
                }
            }
            _ => bail!("Unknown transcript command."),
        }
        Ok(self.document())
    }
}

fn text(request: &Value) -> Result<&str> {
    let text = request["text"].as_str().context("Enter text first.")?;
    ensure!(
        text.len() <= files::TEXT_LIMIT && !text.contains('\0'),
        "Use plain text up to 256 KiB."
    );
    Ok(text)
}

fn local_drive(path: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return false;
    };
    let root = HSTRING::from(format!("{}:\\", letter as char));
    matches!(unsafe { GetDriveTypeW(&root) }, 2 | 3 | 5 | 6)
}

fn valid_name(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if name.ends_with(['.', ' ']) || name.contains(['<', '>', '"', '|', '?', '*']) {
        return false;
    }
    let base = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let port = base
        .strip_prefix("COM")
        .or_else(|| base.strip_prefix("LPT"));
    !matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) && !port.is_some_and(|s| s.chars().count() == 1 && "0123456789¹²³".contains(s))
}

fn local_file(request: &Value, writing: bool) -> Result<PathBuf> {
    let input = match request.get("paths") {
        Some(paths) if !writing => {
            let [input] = paths.as_array().context("Choose a local file.")?.as_slice() else {
                bail!("Open one local mono WAV or UTF-8 TXT file at a time.");
            };
            input
        }
        _ => &request["path"],
    };
    let path = PathBuf::from(input.as_str().context("Choose a local file.")?);
    ensure!(
        crate::store::local(&path)
            && !path.components().any(|c| c == Component::ParentDir)
            && valid_name(&path)
            && local_drive(&path),
        "Choose a valid filename on a local drive."
    );
    let extension = files::extension(&path);
    if writing {
        ensure!(extension == "txt", "Save as a new .txt file.");
    } else {
        ensure!(
            matches!(extension.as_str(), "txt" | "wav"),
            "Open one local mono PCM WAV or a UTF-8 TXT file."
        );
    }
    let existing = if writing {
        path.parent().context("Choose a folder.")?
    } else {
        path.as_path()
    };
    ensure!(
        local_drive(&existing.canonicalize()?),
        "Choose a local folder."
    );
    if !writing {
        let info = path.symlink_metadata()?;
        ensure!(
            info.is_file(),
            "Choose a regular file, not a folder or link."
        );
        if extension == "wav" {
            ensure!(
                info.len() <= 512 * 1024 * 1024,
                "Choose a WAV up to 512 MiB."
            );
        }
    }
    Ok(path)
}

#[derive(Default)]
struct Progress {
    started: bool,
    level: u8,
    interim: String,
    hint: &'static str,
    phrases: usize,
    rejected: usize,
    error: Option<String>,
}

impl Progress {
    fn receive(&mut self, session: &mut Session, signal: Signal) -> Result<()> {
        match signal {
            Signal::Started => self.started = true,
            Signal::Level(value) => self.level = value,
            Signal::Hypothesis(phrase) => self.interim = phrase,
            Signal::Interference(hint) => self.hint = hint,
            Signal::Rejected => {
                self.interim.clear();
                self.rejected += 1;
            }
            Signal::Phrase(phrase) => {
                self.interim.clear();
                session.words.append(&phrase, &session.dictionary)?;
                self.phrases += 1;
            }
        }
        Ok(())
    }
}

struct Capture {
    microphone: bool,
    since: Instant,
    stop: Arc<AtomicBool>,
    events: Receiver<Signal>,
    worker: JoinHandle<Result<()>>,
    progress: Progress,
}

impl Capture {
    fn start(engine: speech::Engine, input: Input) -> Result<Self> {
        let microphone = matches!(input, Input::Microphone);
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let (sender, events) = mpsc::sync_channel(128);
        let worker = thread::Builder::new()
            .name("Voice recognizer".into())
            .spawn(move || {
                speech::recognize(&engine, &input, &flag, |signal| {
                    // A slow window may drop meter updates, never a final phrase.
                    if matches!(signal, Signal::Level(_) | Signal::Hypothesis(_)) {
                        let _ = sender.try_send(signal);
                    } else {
                        sender.send(signal).context("The window was closed.")?;
                    }
                    Ok(())
                })
            })?;
        Ok(Self {
            microphone,
            since: Instant::now(),
            stop,
            events,
            worker,
            progress: Progress::default(),
        })
    }

    fn state(&self, document: Option<Value>) -> Value {
        let p = &self.progress;
        json!({
            "running": true, "microphone": self.microphone, "started": p.started,
            "stopping": self.stop.load(Ordering::Acquire), "elapsed": self.since.elapsed().as_secs(),
            "phrases": p.phrases, "rejected": p.rejected, "level": p.level,
            "interim": p.interim, "hint": p.hint, "document": document
        })
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        if let Some(task) = self.capture.take() {
            task.stop.store(true, Ordering::Release);
            drop(task.events);
            let _ = task.worker.join();
        }
    }
}

impl Engine {
    fn lock_profile(path: &Path) -> Result<File> {
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .context("Cannot open the Voice preview session lock.")?;
        lock.try_lock()
            .context("Another Voice preview is open. Use its window or close it first.")?;
        Ok(lock)
    }

    fn inspect(&mut self, request: &Value) -> Result<Value> {
        let path = local_file(request, false)?;
        let (selection, mut preview) = match files::extension(&path).as_str() {
            "txt" => {
                let content = files::load_text(&path)?;
                let preview = json!({"wave":false,"words":content.split_whitespace().count(),
                    "sample":content.chars().take(320).collect::<String>()});
                (Selected::Text(content), preview)
            }
            "wav" => {
                let duration = files::wave_duration(&path)?;
                let metadata = path.metadata()?;
                let selected = Selected::Wave {
                    path: path.clone(),
                    duration,
                    modified: metadata.modified()?,
                    size: metadata.len(),
                };
                (selected, json!({"wave":true,"duration":duration}))
            }
            _ => bail!("Open one local mono PCM WAV or a UTF-8 TXT file."),
        };
        self.ticket += 1;
        preview["ticket"] = json!(self.ticket);
        preview["path"] = json!(path);
        self.selected = Some(selection);
        Ok(preview)
    }

    fn append_selected(&mut self, request: &Value) -> Result<Value> {
        ensure!(
            request["consent"] == true && request["ticket"] == self.ticket,
            "Review the file before appending text."
        );
        let Some(Selected::Text(content)) = self.selected.as_ref() else {
            bail!("Choose a text file first.");
        };
        let session = self.session.as_mut().context("Open Voice first.")?;
        session.words.append(content, &session.dictionary)?;
        self.selected = None;
        Ok(session.document())
    }

    fn init(&mut self) -> Result<Value> {
        let mut warning = None;
        if self.session.is_none() {
            let dir = crate::data_dir()?;
            let lock = Self::lock_profile(&dir.join("session.lock"))?;
            let loaded = Vocabulary::load(&dir.join("vocabulary.json")).and_then(Session::new);
            self.session = Some(match loaded {
                Ok(session) => session,
                Err(error) => {
                    warning = Some(format!(
                        "Using built-in corrections. Could not load vocabulary: {error:#}"
                    ));
                    Session::new(Vocabulary::default())?
                }
            });
            self.profile = Some(lock);
        }
        let session = self.session.as_ref().context("Cannot initialize Voice.")?;
        Ok(json!({
            "document": session.document(), "settings": session.settings(),
            "technical": TECHNICAL, "formats": Destination::ALL.map(Destination::name),
            "warning": warning
        }))
    }

    fn start(&mut self, request: &Value) -> Result<Value> {
        ensure!(
            request["consent"] == true,
            "Confirm the selected input before starting."
        );
        let index: usize = serde_json::from_value(request["language"].clone())?;
        let language = self
            .languages
            .get(index)
            .context("Select an installed speech language.")?;
        let input = match request["source"].as_str() {
            Some("microphone") => Input::Microphone,
            Some("wave") => {
                ensure!(
                    request["ticket"] == self.ticket,
                    "Review the WAV file again."
                );
                let Some(Selected::Wave {
                    path,
                    duration,
                    modified,
                    size,
                }) = self.selected.as_ref()
                else {
                    bail!("Select a WAV file before starting.");
                };
                let path = local_file(&json!({"path":path}), false)?;
                let metadata = path.metadata()?;
                ensure!(
                    *modified == metadata.modified()?
                        && *size == metadata.len()
                        && *duration == files::wave_duration(&path)?,
                    "The recording changed. Open it again before transcribing."
                );
                Input::Wave(path)
            }
            _ => bail!("Choose a WAV file or the default microphone."),
        };
        let task = Capture::start(language.clone(), input)?;
        if !task.microphone {
            self.selected = None;
        }
        let response = task.state(None);
        self.capture = Some(task);
        Ok(response)
    }

    fn poll(&mut self, stop: bool) -> Result<Value> {
        let Some(task) = self.capture.as_mut() else {
            // The window can retry Stop after a broken pipe. Never replace its
            // last known transcript with an empty document from a new process.
            return Ok(
                json!({"running":false, "error":"Input closed. Review the last received text."}),
            );
        };
        let session = self.session.as_mut().context("Open Voice first.")?;
        if stop {
            task.stop.store(true, Ordering::Release);
        }
        let previous = task.progress.phrases;
        for _ in 0..256 {
            match task.events.try_recv() {
                Ok(signal) => {
                    if task.progress.error.is_none()
                        && let Err(error) = task.progress.receive(session, signal)
                    {
                        task.stop.store(true, Ordering::Release);
                        task.progress.error = Some(format!("{error:#}"));
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    let task = self.capture.take().context("Input already closed.")?;
                    let mut response = task.state(Some(session.document()));
                    response["running"] = json!(false);
                    let result = task
                        .worker
                        .join()
                        .unwrap_or_else(|_| Err(anyhow!("The speech worker stopped unexpectedly.")))
                        .context(if task.microphone {
                            "Microphone stopped. Check the default speech input and desktop app microphone permission"
                        } else {
                            "WAV stopped. Check for 16-bit mono PCM and a matching installed speech language"
                        });
                    response["error"] = json!(
                        task.progress
                            .error
                            .or_else(|| result.err().map(|e| format!("{e:#}")))
                    );
                    return Ok(response);
                }
            }
        }
        Ok(task.state((previous != task.progress.phrases).then(|| session.document())))
    }

    pub fn handle(&mut self, request: &Value) -> Result<Value> {
        let op = request["op"].as_str().context("Choose a Voice command.")?;
        if op == "poll" || op == "stop" {
            return self.poll(op == "stop");
        }
        ensure!(
            self.capture.is_none(),
            "Stop input before changing the transcript."
        );
        if op == "init" {
            return self.init();
        }
        let session = self
            .session
            .as_mut()
            .context("Voice was interrupted. Keep your edits and reopen the preview.")?;
        match op {
            "inspect" => self.inspect(request),
            "appendSelected" => self.append_selected(request),
            "dismissInput" => {
                ensure!(
                    request["ticket"] == self.ticket,
                    "The selected file changed."
                );
                self.selected = None;
                Ok(json!(true))
            }
            "languages" => {
                ensure!(
                    request["consent"] == true,
                    "Choose Check languages to list installed speech recognizers."
                );
                self.languages = speech::engines()?;
                Ok(json!(
                    self.languages
                        .iter()
                        .map(|e| json!({"name":e.name,"language":e.language}))
                        .collect::<Vec<_>>()
                ))
            }
            "start" => self.start(request),
            "saveRules" => {
                ensure!(
                    self.profile.is_some(),
                    "Reopen the Voice preview before saving vocabulary."
                );
                session.save_rules(
                    &crate::data_dir()?.join("vocabulary.json"),
                    serde_json::from_value(request["rules"].clone())?,
                )
            }
            "tryRules" => {
                let (corrected, count) = session.dictionary.apply(text(request)?)?;
                Ok(json!({"corrected":corrected,"changes":count}))
            }
            "output" => Ok(json!(session.output(request)?.1)),
            _ => session.change(op, request),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic() -> Result<Engine> {
        let mut engine = Engine::default();
        engine.session = Some(Session::new(Vocabulary::default())?);
        Ok(engine)
    }

    #[test]
    fn profile_lock_excludes_other_sessions_until_released() -> Result<()> {
        let path =
            std::env::current_dir()?.join(format!(".voice-session-{}.lock", std::process::id()));
        let first = Engine::lock_profile(&path)?;
        assert!(Engine::lock_profile(&path).is_err());
        drop(first);
        drop(Engine::lock_profile(&path)?);
        std::fs::remove_file(path)?;
        Ok(())
    }

    #[test]
    fn stop_drains_final_phrases_and_preserves_them_after_a_worker_error() -> Result<()> {
        let mut engine = synthetic()?;
        engine.handle(&json!({"op":"append","text":"Existing"}))?;
        let (sender, events) = mpsc::channel();
        sender.send(Signal::Started)?;
        sender.send(Signal::Level(56))?;
        sender.send(Signal::Interference("Quiet"))?;
        sender.send(Signal::Rejected)?;
        sender.send(Signal::Phrase("a p i".into()))?;
        sender.send(Signal::Hypothesis("still hearing".into()))?;
        drop(sender);
        let stop = Arc::new(AtomicBool::new(false));
        engine.capture = Some(Capture {
            microphone: false,
            since: Instant::now(),
            stop: stop.clone(),
            events,
            progress: Progress::default(),
            worker: thread::spawn(|| Err(anyhow!("Synthetic interruption"))),
        });
        assert!(
            engine
                .handle(&json!({"op":"clear","consent":true}))
                .is_err()
        );
        let final_state = engine.handle(&json!({"op":"stop"}))?;
        assert!(stop.load(Ordering::Acquire));
        assert_eq!(final_state["running"], false);
        assert_eq!(final_state["level"], 56);
        assert_eq!(final_state["hint"], "Quiet");
        assert_eq!(final_state["phrases"], 1);
        assert_eq!(final_state["rejected"], 1);
        assert_eq!(final_state["document"]["reviewed"], "Existing\nAPI");
        assert!(
            final_state["error"]
                .as_str()
                .unwrap()
                .contains("Synthetic interruption")
        );
        assert!(engine.capture.is_none());
        Ok(())
    }

    #[test]
    fn interim_and_rejected_results_do_not_replace_manual_edits() -> Result<()> {
        let mut session = Session::new(Vocabulary::default())?;
        session.change("append", &json!({"text":"a p i"}))?;
        session.change("edit", &json!({"text":"My API."}))?;
        let mut progress = Progress::default();
        progress.receive(&mut session, Signal::Hypothesis("not final".into()))?;
        progress.receive(&mut session, Signal::Rejected)?;
        progress.receive(&mut session, Signal::Phrase("type script".into()))?;
        assert_eq!(session.words.raw, "a p i\ntype script");
        assert_eq!(session.words.reviewed, "My API.\nTypeScript");
        assert_eq!((progress.phrases, progress.rejected), (1, 1));
        assert!(session.change("reapply", &json!({})).is_err());
        session.change("reapply", &json!({"consent":true}))?;
        assert_eq!(session.words.reviewed, "API\nTypeScript");
        Ok(())
    }

    #[test]
    fn microphone_and_destructive_commands_need_explicit_consent() -> Result<()> {
        let mut engine = synthetic()?;
        let attempt = engine.handle(&json!({"op":"start","source":"microphone","language":0}));
        assert!(attempt.unwrap_err().to_string().contains("Confirm"));
        assert!(engine.capture.is_none());
        assert!(engine.handle(&json!({"op":"languages"})).is_err());
        assert!(engine.handle(&json!({"op":"clear"})).is_err());
        assert!(
            engine
                .handle(&json!({"op":"edit","text":"No original"}))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn reviewed_handoff_keeps_manual_text_and_never_starts_recognition() -> Result<()> {
        let mut engine = synthetic()?;
        let fixtures = std::env::current_dir()?
            .ancestors()
            .nth(2)
            .context("Missing fixtures.")?
            .join(r"src\fixtures");
        let text = fixtures.join("notes.txt");
        let wave = fixtures.join("morning.wav");
        engine.handle(&json!({"op":"append","text":"my first phrase"}))?;
        engine.handle(&json!({"op":"edit","text":"My edited phrase."}))?;
        let pending = engine.handle(&json!({"op":"inspect","paths":[text]}))?;
        for paths in [
            json!([]),
            json!([text, wave]),
            json!([fixtures]),
            json!([fixtures.join(r"..\fixtures\notes.txt")]),
            json!([r"\\remote\audio.wav"]),
        ] {
            assert!(
                engine
                    .handle(&json!({"op":"inspect","paths":paths}))
                    .is_err()
            );
        }
        assert!(
            engine
                .handle(&json!({"op":"appendSelected","ticket":pending["ticket"]}))
                .is_err()
        );
        let append = json!({"op":"appendSelected","ticket":pending["ticket"],"consent":true});
        let result = engine.handle(&append)?;
        assert!(
            result["reviewed"]
                .as_str()
                .unwrap()
                .starts_with("My edited phrase.\n")
        );
        assert!(engine.handle(&append).is_err());
        let selected = engine.handle(&json!({"op":"inspect","paths":[wave]}))?;
        assert_eq!(selected["wave"], true);
        assert!(selected["duration"].as_u64().unwrap() > 4000);
        assert!(engine.capture.is_none() && engine.languages.is_empty());
        assert!(engine.handle(&append).is_err());
        assert_eq!(
            engine
                .session
                .as_ref()
                .context("Missing session.")?
                .document(),
            result
        );
        Ok(())
    }

    #[test]
    fn selected_text_and_wav_are_distinct_and_exports_never_replace() -> Result<()> {
        let mut engine = synthetic()?;
        let root = std::env::current_dir()?;
        let fixtures = root
            .ancestors()
            .nth(2)
            .context("Missing repository.")?
            .join(r"src\fixtures");
        let sample = fixtures.join("morning.wav");
        assert!((4_000..5_000).contains(&files::wave_duration(&sample)?));
        let wav = engine.handle(&json!({"op":"inspect","paths":[sample]}))?;
        assert!(
            engine
                .handle(&json!({"op":"appendSelected","ticket":wav["ticket"],"consent":true}))
                .is_err()
        );
        let text = engine.handle(&json!({"op":"inspect","paths":[fixtures.join("notes.txt")]}))?;
        let doc = engine
            .handle(&json!({"op":"appendSelected","ticket":text["ticket"],"consent":true}))?;
        assert!(doc["reviewed"].as_str().unwrap().contains("TypeScript"));
        let preview = engine.handle(&json!({"op":"output","format":"Checklist"}))?;
        assert!(preview.as_str().unwrap().starts_with("- [ ] Please review"));
        let path = root.join(format!(".voice-output-{}.txt", std::process::id()));
        let request = json!({"op":"save","path":path,"format":"Checklist","preview":preview});
        let result = engine.handle(&request)?;
        assert_eq!(result["dirty"], true);
        assert!(engine.handle(&request).is_err());
        assert_eq!(files::load_text(&path)?, preview);
        std::fs::remove_file(path)?;
        Ok(())
    }

    #[test]
    fn only_current_notes_export_marks_the_review_clean() -> Result<()> {
        let mut engine = synthetic()?;
        engine.handle(&json!({"op":"append","text":"Original"}))?;
        let review = "Edited café.\nAnother line.";
        engine.handle(&json!({"op":"edit","text":review}))?;
        for (format, expected) in [
            ("Chat", "Edited café. Another line."),
            ("Email", "Hi,\n\nEdited café.\n\nAnother line.\n\nThanks,"),
            ("Code comment", "// Edited café.\n// Another line."),
        ] {
            assert_eq!(
                engine.handle(&json!({"op":"output","format":format}))?,
                expected
            );
        }
        let folder = std::env::current_dir()?;
        for invalid in ["NUL.txt", "com1.copy.txt", "LPT².txt", "CONOUT$.txt"] {
            assert!(local_file(&json!({"path":folder.join(invalid)}), true).is_err());
        }
        let path = folder.join(format!(".voice-notes-{}.txt", std::process::id()));
        let mut save = json!({"op":"save","path":path,"format":"Notes","preview":"Original"});
        assert!(engine.handle(&save).is_err());
        assert!(!path.exists());
        save["preview"] = json!(review);
        assert_eq!(engine.handle(&save)?["dirty"], false);
        assert_eq!(files::load_text(&path)?, review);
        std::fs::remove_file(path)?;
        Ok(())
    }

    #[test]
    fn saved_rules_validate_before_replacing_the_active_dictionary() -> Result<()> {
        let mut session = Session::new(Vocabulary::default())?;
        let path =
            std::env::current_dir()?.join(format!(".voice-rules-{}.json", std::process::id()));
        let mut rules = Vocabulary {
            entries: "a p i => Service".into(),
            technical: true,
        };
        session.save_rules(&path, rules.clone())?;
        rules.entries.push_str("\nA P I => duplicate");
        assert!(session.save_rules(&path, rules).is_err());
        assert_eq!(session.dictionary.apply("A p i")?.0, "Service");
        assert_eq!(Vocabulary::load(&path)?, session.saved);
        std::fs::remove_file(path)?;
        Ok(())
    }
}
