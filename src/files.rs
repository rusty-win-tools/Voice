use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::{Component, Path, Prefix},
};
use windows::{
    Win32::{Storage::FileSystem::GetDriveTypeW, System::WindowsProgramming::DRIVE_REMOTE},
    core::HSTRING,
};

pub const TEXT_LIMIT: usize = 256 * 1024;

pub fn extension(path: &Path) -> String {
    path.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}

fn local(path: &Path, expected: &str) -> Result<()> {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        bail!("Choose an absolute local path")
    };
    let Prefix::Disk(drive) = prefix.kind() else {
        bail!("Choose a local file, not a network or device path")
    };
    let root = HSTRING::from(format!("{}:\\", drive as char));
    ensure!(
        extension(path) == expected
            && path.is_absolute()
            && !path.to_string_lossy()[2..].contains(':')
            && unsafe { GetDriveTypeW(&root) } != DRIVE_REMOTE,
        "Choose a local .{expected} file"
    );
    Ok(())
}

pub fn load_text(path: &Path) -> Result<String> {
    local(path, "txt")?;
    let mut text = String::new();
    File::open(path)?
        .take(TEXT_LIMIT as u64 + 1)
        .read_to_string(&mut text)
        .context("Select a UTF-8 text file")?;
    ensure!(
        text.len() <= TEXT_LIMIT && !text.contains('\0'),
        "Choose plain text up to 256 KiB"
    );
    let text = text
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    ensure!(!text.trim().is_empty(), "The text file is empty");
    Ok(text)
}

pub fn save_text(path: &Path, text: &str) -> Result<()> {
    local(path, "txt")?;
    ensure!(!text.trim().is_empty(), "Nothing to save");
    let mut file = File::create_new(path)
        .context("Choose a new file name. Voice never replaces a transcript")?;
    let result = file
        .write_all(text.as_bytes())
        .and_then(|_| file.sync_all());
    if result.is_err() {
        drop(file);
        let _ = std::fs::remove_file(path);
    }
    result.context("Could not save the transcript")
}

pub fn wave_duration(path: &Path) -> Result<u64> {
    local(path, "wav")?;
    let mut file = File::open(path)?;
    let mut header = [0; 12];
    file.read_exact(&mut header)
        .context("Incomplete WAV header")?;
    ensure!(
        &header[..4] == b"RIFF" && &header[8..] == b"WAVE",
        "Expected a RIFF WAV file"
    );
    let len = u32::from_le_bytes(header[4..8].try_into()?) as u64 + 8;
    ensure!(len <= file.metadata()?.len(), "Incomplete WAV file");
    let mut offset = 12;
    let mut rate = 0;
    // Skip metadata and alignment padding without loading a whole recording.
    for _ in 0..512 {
        if offset + 8 > len {
            break;
        }
        file.seek(SeekFrom::Start(offset))?;
        let mut chunk = [0; 8];
        file.read_exact(&mut chunk)?;
        let size = u32::from_le_bytes(chunk[4..].try_into()?) as u64;
        offset += 8 + size;
        ensure!(offset <= len, "Incomplete WAV chunk");
        match &chunk[..4] {
            b"fmt " => {
                ensure!(size >= 16, "Incomplete WAV format");
                let mut fmt = [0; 16];
                file.read_exact(&mut fmt)?;
                rate = u32::from_le_bytes(fmt[4..8].try_into()?) as u64;
                ensure!(
                    fmt[..4] == [1, 0, 1, 0]
                        && fmt[12..] == [2, 0, 16, 0]
                        && (8_000..=48_000).contains(&rate)
                        && u32::from_le_bytes(fmt[8..12].try_into()?) as u64 == rate * 2,
                    "Export as 16-bit mono PCM WAV (8–48 kHz, preferably 16 kHz)"
                );
            }
            b"data" if rate != 0 => {
                ensure!(
                    size > 0 && size.is_multiple_of(2),
                    "No complete audio samples"
                );
                let ms = size * 500 / rate;
                ensure!(
                    (1..=3_600_000).contains(&ms),
                    "Choose a recording up to one hour long"
                );
                return Ok(ms);
            }
            _ => (),
        }
        offset += size % 2;
    }
    bail!("Missing PCM format or audio data")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wave_and_text_ingestion_are_distinct_and_local() -> Result<()> {
        let dir = std::env::current_dir()?.join(r"src\fixtures");
        assert!((4_000..5_000).contains(&wave_duration(&dir.join("morning.wav"))?));
        assert!(load_text(&dir.join("notes.txt"))?.contains("the type script changes"));
        assert!(wave_duration(&dir.join("notes.txt")).is_err());
        assert!(load_text(Path::new(r"\\server\share\example.txt")).is_err());
        Ok(())
    }

    #[test]
    fn reject_truncated_wave_and_preserve_existing_export() -> Result<()> {
        let root =
            std::env::current_dir()?.join(format!(".voice-input-test-{}", std::process::id()));
        std::fs::create_dir(&root)?;
        let wave = root.join("broken.wav");
        let text = root.join("output.txt");
        std::fs::write(&wave, b"RIFF\xFF\xFF\xFF\xFFWAVE")?;
        assert!(wave_duration(&wave).is_err());
        save_text(&text, "Use the original.")?;
        assert!(save_text(&text, "Replace").is_err());
        assert_eq!(load_text(&text)?, "Use the original.");
        std::fs::remove_dir_all(root)?;
        Ok(())
    }
}
