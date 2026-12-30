use crate::files;
use anyhow::{Context, Result, bail, ensure};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Media::Speech::*,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, CoUninitialize,
        },
    },
    core::{HRESULT, HSTRING, IUnknown, Interface, PCWSTR, PWSTR, w},
};

#[derive(Debug, Clone)]
pub struct Engine {
    id: String,
    pub name: String,
    pub language: String,
}

#[derive(Debug)]
pub enum Input {
    Microphone,
    Wave(PathBuf),
}

#[derive(Debug)]
pub enum Signal {
    Started,
    Level(u8),
    Phrase(String),
    Hypothesis(String),
    Rejected,
    Interference(&'static str),
}

fn apartment<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe { CoUninitialize() }
        }
    }
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
    let _guard = Guard;
    work()
}

// SAPI returns caller-owned, CoTaskMem-allocated UTF-16 strings.
unsafe fn string(ptr: PWSTR) -> Result<String> {
    ensure!(!ptr.is_null(), "Speech engine returned no text");
    let value = unsafe { ptr.to_string() };
    unsafe { CoTaskMemFree(Some(ptr.0.cast())) };
    value.context("Invalid speech text")
}

fn category(id: PCWSTR) -> Result<ISpObjectTokenCategory> {
    unsafe {
        let category: ISpObjectTokenCategory =
            CoCreateInstance(&SpObjectTokenCategory, None, CLSCTX_INPROC_SERVER)?;
        category.SetId(id, false)?;
        Ok(category)
    }
}

fn tokens() -> Result<Vec<(Engine, ISpObjectToken)>> {
    unsafe {
        let list = category(SPCAT_RECOGNIZERS)?.EnumTokens(PCWSTR::null(), PCWSTR::null())?;
        let mut count = 0;
        list.GetCount(&mut count)?;
        let mut engines = Vec::new();
        for i in 0..count {
            let token = list.Item(i)?;
            let Ok(attributes) = token.OpenKey(w!("Attributes")) else {
                continue;
            };
            let Ok(vendor) = attributes.GetStringValue(w!("Vendor")) else {
                continue;
            };
            if !string(vendor)?.eq_ignore_ascii_case("Microsoft") {
                continue;
            }
            let id = string(token.GetId()?)?;
            let name = string(token.GetStringValue(PCWSTR::null())?)?;
            let language = string(attributes.GetStringValue(w!("Language"))?)?;
            engines.push((Engine { id, name, language }, token));
        }
        Ok(engines)
    }
}

pub fn engines() -> Result<Vec<Engine>> {
    // Enumeration reads the recognizer token category only, never audio devices.
    apartment(|| Ok(tokens()?.into_iter().map(|(engine, _)| engine).collect()))
        .context("Cannot list Microsoft desktop speech recognizers")
}

fn set_input(recognizer: &ISpRecognizer, input: &Input) -> Result<()> {
    unsafe {
        match input {
            Input::Wave(path) => {
                let stream: ISpStream = CoCreateInstance(&SpStream, None, CLSCTX_INPROC_SERVER)?;
                stream
                    .BindToFile(
                        &HSTRING::from(path.as_path()),
                        SPFM_OPEN_READONLY,
                        None,
                        None,
                        0,
                    )
                    .context("Cannot open this WAV for recognition")?;
                recognizer
                    .SetInput(&stream, true)
                    .context("The selected recognizer does not support this WAV")?;
            }
            Input::Microphone => {
                let token: ISpObjectToken =
                    CoCreateInstance(&SpObjectToken, None, CLSCTX_INPROC_SERVER)?;
                let id = string(category(SPCAT_AUDIOIN)?.GetDefaultTokenId()?)?;
                token.SetId(PCWSTR::null(), &HSTRING::from(id), false)?;
                recognizer
                    .SetInput(&token, true)
                    .context("Cannot access the default Windows speech input")?;
            }
        }
    }
    Ok(())
}

struct Session(ISpRecognizer);

impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            let _ = self.0.SetRecoState(SPRST_INACTIVE_WITH_PURGE);
        }
    }
}

struct Event(SPEVENT);

impl Event {
    fn next(context: &ISpRecoContext) -> Result<Option<Self>> {
        let mut raw = SPEVENT::default();
        let mut fetched = 0;
        unsafe {
            context.GetEvents(1, &mut raw, &mut fetched)?;
        }
        Ok((fetched != 0).then_some(Self(raw)))
    }

    fn kind(&self) -> SPEVENTENUM {
        SPEVENTENUM(self.0._bitfield & 0xffff)
    }

    fn parameter(&self) -> SPEVENTLPARAMTYPE {
        SPEVENTLPARAMTYPE(self.0._bitfield >> 16)
    }

    fn text(&self) -> Result<String> {
        ensure!(
            self.parameter() == SPET_LPARAM_IS_OBJECT && self.0.lParam.0 != 0,
            "Missing speech result"
        );
        unsafe {
            // The queue owns one reference until Event is dropped. Borrow it
            // while querying for the phrase; never transfer it to the UI.
            let ptr = self.0.lParam.0 as *mut std::ffi::c_void;
            let unknown =
                IUnknown::from_raw_borrowed(&ptr).context("Missing recognition result")?;
            let phrase: ISpRecoResult = unknown.cast()?;
            let mut text = PWSTR::null();
            phrase.GetText(0, SPPR_ALL_ELEMENTS.0 as u32, true, &mut text, None)?;
            string(text)
        }
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // Equivalent to the SDK's SpClearEvent, including ignored events.
        let ptr = self.0.lParam.0 as *mut std::ffi::c_void;
        if !ptr.is_null() {
            unsafe {
                match self.parameter() {
                    SPET_LPARAM_IS_OBJECT | SPET_LPARAM_IS_TOKEN => drop(IUnknown::from_raw(ptr)),
                    SPET_LPARAM_IS_POINTER | SPET_LPARAM_IS_STRING => CoTaskMemFree(Some(ptr)),
                    _ => (),
                }
            }
        }
    }
}

fn interest() -> u64 {
    // SPFEI requires the two reserved flag-check bits as well as the event IDs.
    [
        SPEI_RESERVED1,
        SPEI_RESERVED2,
        SPEI_RECOGNITION,
        SPEI_HYPOTHESIS,
        SPEI_FALSE_RECOGNITION,
        SPEI_END_SR_STREAM,
        SPEI_SR_AUDIO_LEVEL,
        SPEI_INTERFERENCE,
    ]
    .iter()
    .fold(0, |mask, event| mask | (1u64 << event.0))
}

fn interference(code: isize) -> &'static str {
    match SPINTERFERENCE(code as i32) {
        SPINTERFERENCE_NONE => "",
        SPINTERFERENCE_NOISE => "Background noise detected",
        SPINTERFERENCE_NOSIGNAL => "No signal • check your input",
        SPINTERFERENCE_TOOQUIET => "Input is too quiet",
        SPINTERFERENCE_TOOLOUD => "Input is too loud",
        SPINTERFERENCE_TOOFAST => "Try speaking more slowly",
        SPINTERFERENCE_TOOSLOW => "Try speaking a little faster",
        _ => "The recognizer is struggling to keep up",
    }
}

pub fn recognize(
    engine: &Engine,
    input: &Input,
    stop: &AtomicBool,
    mut send: impl FnMut(Signal) -> Result<()>,
) -> Result<()> {
    let limit = match input {
        Input::Wave(path) => Some(Duration::from_millis(
            files::wave_duration(path)? * 3 + 30_000,
        )),
        Input::Microphone => None,
    };
    apartment(|| {
        let (_, token) = tokens()?
            .into_iter()
            .find(|(candidate, _)| candidate.id == engine.id)
            .context("The selected speech language was removed. Refresh the list")?;
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let session =
            Session(unsafe { CoCreateInstance(&SpInprocRecognizer, None, CLSCTX_INPROC_SERVER)? });
        let recognizer = &session.0;
        unsafe {
            recognizer
                .SetRecognizer(&token)
                .context("This speech language is unavailable")?;
            recognizer.SetRecoState(SPRST_INACTIVE)?;
            for property in [
                SPPROP_ADAPTATION_ON,
                SPPROP_PERSISTED_BACKGROUND_ADAPTATION,
                SPPROP_PERSISTED_LANGUAGE_MODEL_ADAPTATION,
            ] {
                let _ = recognizer.SetPropertyNum(property, 0);
            }
        }
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        set_input(recognizer, input)?;
        let context = unsafe { recognizer.CreateRecoContext()? };
        let grammar = unsafe { context.CreateGrammar(1)? };
        unsafe {
            context.SetNotifyWin32Event()?;
            context.SetInterest(interest(), interest())?;
            grammar
                .LoadDictation(PCWSTR::null(), SPLO_STATIC)
                .context("No offline dictation grammar for this language")?;
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            grammar.SetDictationState(SPRS_ACTIVE)?;
            recognizer
                .SetRecoState(SPRST_ACTIVE)
                .context("Speech input could not start")?;
        }
        send(Signal::Started)?;
        let started = Instant::now();
        let mut finishing = None::<Instant>;
        loop {
            if stop.load(Ordering::Relaxed) && finishing.is_none() {
                if limit.is_some() {
                    return Ok(());
                }
                // Close microphone input before draining the final recognition.
                unsafe {
                    recognizer.SetRecoState(SPRST_INACTIVE)?;
                }
                finishing = Some(Instant::now());
            }
            if finishing.is_some_and(|t| t.elapsed() > Duration::from_secs(2)) {
                return Ok(());
            }
            if limit.is_some_and(|d| started.elapsed() > d) {
                bail!("Windows timed out while decoding the WAV. Try a shorter 16 kHz mono file");
            }
            unsafe {
                context.WaitForNotifyEvent(60)?;
            }
            for _ in 0..64 {
                let Some(event) = Event::next(&context)? else {
                    break;
                };
                match event.kind() {
                    SPEI_RECOGNITION => {
                        let text = event.text()?;
                        if !text.trim().is_empty() {
                            send(Signal::Phrase(text))?;
                        }
                    }
                    SPEI_HYPOTHESIS => {
                        if let Ok(text) = event.text() {
                            send(Signal::Hypothesis(text))?;
                        }
                    }
                    SPEI_FALSE_RECOGNITION => send(Signal::Rejected)?,
                    SPEI_SR_AUDIO_LEVEL => send(Signal::Level(event.0.wParam.0.min(100) as u8))?,
                    SPEI_INTERFERENCE => {
                        send(Signal::Interference(interference(event.0.lParam.0)))?
                    }
                    SPEI_END_SR_STREAM => {
                        HRESULT(event.0.lParam.0 as i32)
                            .ok()
                            .context("Windows stopped speech input")?;
                        ensure!(
                            limit.is_some() || stop.load(Ordering::Relaxed),
                            "Microphone disconnected or unavailable"
                        );
                        return Ok(());
                    }
                    _ => (),
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stopping_wav_input_before_the_first_result_returns_no_phrases() -> Result<()> {
        let Some(engine) = engines()?.into_iter().next() else {
            return Ok(());
        };
        let path = std::env::current_dir()?.join(r"src\fixtures\morning.wav");
        let stop = AtomicBool::new(false);
        recognize(&engine, &Input::Wave(path), &stop, |signal| {
            if matches!(signal, Signal::Started) {
                stop.store(true, Ordering::Relaxed);
            }
            ensure!(
                !matches!(signal, Signal::Phrase(_)),
                "Unexpected phrase after Stop"
            );
            Ok(())
        })?;
        assert!(stop.load(Ordering::Relaxed));
        Ok(())
    }

    #[test]
    fn recognize_synthetic_wav_without_opening_a_microphone() -> Result<()> {
        let path = std::env::current_dir()?.join(r"src\fixtures\morning.wav");
        let Some(english) = engines()?
            .into_iter()
            .find(|e| e.language.split(';').any(|tag| tag == "409"))
        else {
            eprintln!("No local US English Microsoft recognizer; skipping the live WAV check.");
            return Ok(());
        };
        let mut phrases = Vec::new();
        recognize(
            &english,
            &Input::Wave(path),
            &AtomicBool::new(false),
            |event| {
                if let Signal::Phrase(text) = event {
                    phrases.push(text);
                }
                Ok(())
            },
        )?;
        let text = phrases.join(" ").to_lowercase();
        println!("Offline WAV result: {text}");
        ensure!(
            ["morning", "meeting", "notes", "lunch"]
                .iter()
                .any(|word| text.contains(word)),
            "No recognizable speech in fixture"
        );
        Ok(())
    }
}
