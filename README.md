<p align="center"><img src="docs/images/banner.svg" width="100%" alt="Rusty Voice: Dictate locally and review corrections before pasting"></p>
<h1 align="center"><img src="docs/images/icon.svg" width="40" height="40" align="middle" alt=""> Rusty Voice</h1>
<p align="center">
  <a href="https://github.com/rusty-win-tools/Voice/actions/workflows/windows.yml"><img src="https://github.com/rusty-win-tools/Voice/actions/workflows/windows.yml/badge.svg?branch=main" alt="Windows CI and release"></a>
  <a href="https://github.com/rusty-win-tools/Voice/actions/workflows/security.yml"><img src="https://github.com/rusty-win-tools/Voice/actions/workflows/security.yml/badge.svg?branch=main" alt="Repository security"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
</p>
<p align="center"><a href="#windows-downloads">Install</a> &middot; <a href="#dictate-and-review">Dictate and review</a> &middot; <a href="#privacy">Privacy</a> &middot; <a href="#offline-examples-and-development">Build</a> &middot; <a href="https://github.com/rusty-win-tools/Voice/blob/main/docs/images/icon.ico?raw=true">Windows icon</a></p>

Dictate locally with an installed Microsoft desktop speech recognizer. Voice uses the native, in-process Windows Speech API (SAPI), not online dictation. There is no account, model download, remote fallback or microphone activation on startup.

## Windows downloads

Choose the download that matches **Settings > System > About > System type**. No GitHub account is required.

| Your PC | Installer | Portable |
| --- | --- | --- |
| Intel or AMD (x64) | [Install x64](https://github.com/rusty-win-tools/Voice/releases/latest/download/Voice-windows-x64.msi) | [x64 ZIP](https://github.com/rusty-win-tools/Voice/releases/latest/download/Voice-windows-x64.zip) |
| Windows on Arm (ARM64) | [Install ARM64](https://github.com/rusty-win-tools/Voice/releases/latest/download/Voice-windows-arm64.msi) | [ARM64 ZIP](https://github.com/rusty-win-tools/Voice/releases/latest/download/Voice-windows-arm64.zip) |

- **Installer:** Close the app before updating. Run the MSI, then open **Rusty Voice** from Start. It installs for your account only. Uninstall in **Settings > Apps** without removing your data or portable copies.
- **Portable:** Extract the **entire ZIP** into a new folder and run `Voice.exe`. Keep `rusty-voice-engine.exe`, the runtime, resources and subfolders together.

Both formats contain the WinUI 3 app, its local Rust engine, .NET and the Windows App SDK.
`Voice.exe` alone is not a portable copy. To check the download in PowerShell, run
`Get-FileHash .\Voice-windows-x64.msi -Algorithm SHA256`, replacing the filename with your MSI or ZIP.
Compare the hash with the entry in [SHA256SUMS.txt](https://github.com/rusty-win-tools/Voice/releases/latest/download/SHA256SUMS.txt) from the same release.

## Dictate and review

1. In **Dictate**, choose an installed speech language matching the speaker. **Start microphone** explicitly uses the default Windows speech input. The input status and **Stop** stay visible across pages. Pause between phrases and wait for final text before stopping. **Esc** also stops input. Minimizing requests a microphone stop.
2. Alternatively, drop a local WAV or use **Open WAV or TXT**. A WAV goes to the recognizer as a file, never through the microphone. A UTF-8 TXT file or **Add text** appends existing writing for correction; neither is reported as recognized speech. New input appends to this session.
3. **Review** shows the original and a separate editable transcript. Interim guesses and rejected phrases are not inserted. Correct names, punctuation and line breaks. New phrases preserve your manual changes.
4. **Vocabulary** can normalize technical terms such as `a p i` → `API` and `see plus plus` → `C++`. Add personal aliases with **Add line**, or edit the list directly, one `heard phrase => replacement` per line. **Save & use** validates and persists the list. Test it in **Try the saved rules**. Choose **Reapply** in Review to rebuild existing text from the original; confirm first if this would replace manual edits.
5. In **Output**, choose **Notes** (as reviewed), **Chat** (one line), **Email** (greeting, paragraphs and sign-off), **Checklist** (Markdown tasks) or **Code comment** (`//` per line). Verify the exact result. **Copy for pasting** writes only that text; switch apps and press `Ctrl+V`. Voice does not inject keystrokes. **Save as TXT** writes a new UTF-8 file without overwriting an existing one.

**Shortcuts:** `Ctrl+O` open WAV/TXT · `Esc` stop input · `Ctrl+Shift+C` copy and `Ctrl+S` save on Output · `Ctrl+B` toggle sidebar. These are application shortcuts, not global hooks.

## Troubleshooting and limits

- Requires Windows 10/11 with a compatible **Microsoft desktop SAPI recognizer**. If none appears, check **Settings → Time & language → Language & region → Language options → Speech**, then **Check again**. Voice typing, a text-to-speech voice or an online language alone does not guarantee an offline recognizer. Availability varies by language, Windows edition and architecture. Voice does not install or change language packs. Text review and formatting still work without speech.
- For microphone failures, check **Settings → System → Sound → Input**, the default Windows speech recording device and **Privacy & security → Microphone → Let desktop apps access your microphone**. Close competing recorders, refresh the language list and retry. A stopped session keeps previously finalized phrases; an unfinished last phrase can be lost.
- Use local, uncompressed RIFF **16-bit mono PCM WAV**, 8–48 kHz (16 kHz recommended), up to one hour. No MP3, stereo or automatic conversion. Dictation accuracy, punctuation, signal level events and very short recordings depend on the installed engine. There is no speaker separation.
- Corrections are post-processing, not speech-model training. Matches are literal, case-insensitive, whole phrases on one line, longest first. Personal rules override built-ins and replacements are not processed recursively. Up to 256 custom rules / 32 KiB. Input and corrected transcripts are intended for sessions up to 256 KiB; save and clear before continuing.

## Privacy

Voice does not record audio to disk, upload input, read the clipboard automatically or store a transcript history. Original and corrected text stay in process memory unless copied or explicitly saved. Save Notes before closing to keep the reviewed wording. Windows clipboard history/sync and the destination app can retain copied data. Appearance and personal rules are stored under `%LOCALAPPDATA%\Rusty\Voice.WinUI`; `vocabulary.json` is plain text. Avoid sensitive data in aliases.

## App updates

**App updates > Check for updates** compares this copy with the latest stable release on GitHub.
Turn on **Check automatically** for daily checks while the app is open and an in-app notice for each new version.
Checks are optional and off by default. They request only this app's public release address, never upload
your files or install anything. Check preferences and results are saved locally.

## Worksets and offline guide

Open **Worksets** from the sidebar or press **Ctrl+Alt+J**. Search page names,
saved worksets and the built-in guide. Press Enter to open the first matching page.
Choose **Build**, add pages in the order you use them, rearrange the steps and
save a named workset. Reopen it under **Saved** and choose a step to go there.
Press **Ctrl+Alt+J** again to pick up at the next step. A step changes the view;
it never automatically runs a command. Up to 24 worksets are stored locally in
`worksets.txt` alongside appearance settings.

To reuse inputs, drop them into the app first. **Attach last drop** adds up to
64 local paths to a draft. Saving records the paths in plain text, not the files
or unsaved changes. Review the list and use **Open inputs in this view** to send
it through the normal drop handler. Existing format and item limits still apply.
Removing a workset never removes source files.

From Hub or a shortcut, `Voice.exe --handoff "C:\Example\input"` routes local
paths through the same import flow at startup. Use supported input types only.

## WinUI 3 and local builds

The Windows downloads use WinUI 3 and a local Rust engine. Settings and
Worksets live in `%LOCALAPPDATA%\Rusty\Voice.WinUI`, separate from the classic app.

For a framework-dependent build, use the .NET 10 SDK, Windows App Runtime 2, stable Rust
for MSVC, Visual C++ tools and the Windows SDK:

```powershell
dotnet build .\winui\RustyVoice.csproj -c Release -r win-x64 -p:Platform=x64
cargo test --locked --release --manifest-path .\winui\engine\Cargo.toml
```

Open `Voice.exe` in the build output. Keep `rusty-voice-engine.exe` and
the other output files beside it. Press **Ctrl+Alt+J** for Worksets and help.

For a self-contained build, run `.\release.ps1` from the repository root.
It checks the Rust engine, publishes the WinUI project and verifies the ZIP
under `dist`. The root Cargo project also contains the classic interface.
GitHub Actions builds x64 and ARM64, checks the installers against the ZIPs,
and publishes both formats and checksums only for the PR merge at the tip of `main`.

## Offline examples and development

The source tree includes `src\fixtures\morning.wav`, a synthetic, file-only Windows speech sample: “Good morning. Please send the meeting notes before lunch.” Open it with a US English recognizer; wording can vary. No microphone is needed. For a deterministic text-only exercise, paste the lines in `src\fixtures\corrections.txt` into Vocabulary, save, and open `src\fixtures\notes.txt`. Review the results for `TypeScript`, `API`, `River Team` and `build.log`.

Use stable MSVC Rust, Visual Studio C++ build tools and the Windows SDK:

```powershell
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
.\release.ps1
```

Tests cover WAV validation, real recognition of the synthetic WAV when a US English engine is installed, literal corrections, non-recursive matching, review/formatting, size limits and non-overwriting text export. Tests never open a microphone or change the clipboard. With dependencies cached, use `cargo test --locked --offline`.

### Build the Windows installer

From the repository root in PowerShell 7.3 or later, with the .NET 10 SDK:

```powershell
.\release.ps1 -Architecture x64
.\installer\build.ps1 -Architecture x64
```

Use `arm64` in both commands for Windows on Arm. The installer script restores WiX 5.0.2
in a temporary folder and checks every installed file against the ZIP before writing
the MSI to `dist`.
