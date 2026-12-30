use crate::files::TEXT_LIMIT;
use anyhow::{Context, Result, ensure};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    io::{ErrorKind, Read},
    path::Path,
};

pub const TECHNICAL: &[(&str, &str)] = &[
    ("a p i", "API"),
    ("api", "API"),
    ("c sharp", "C#"),
    ("see sharp", "C#"),
    ("c plus plus", "C++"),
    ("see plus plus", "C++"),
    ("c s s", "CSS"),
    ("dot net", ".NET"),
    ("git hub", "GitHub"),
    ("github", "GitHub"),
    ("h t m l", "HTML"),
    ("h t t p s", "HTTPS"),
    ("java script", "JavaScript"),
    ("javascript", "JavaScript"),
    ("j son", "JSON"),
    ("json", "JSON"),
    ("post gre s q l", "PostgreSQL"),
    ("s q l", "SQL"),
    ("sql", "SQL"),
    ("type script", "TypeScript"),
    ("typescript", "TypeScript"),
    ("u r l", "URL"),
    ("u t f eight", "UTF-8"),
    ("yaml", "YAML"),
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Vocabulary {
    pub technical: bool,
    pub entries: String,
}

impl Default for Vocabulary {
    fn default() -> Self {
        Self {
            technical: true,
            entries: String::new(),
        }
    }
}

impl Vocabulary {
    pub fn load(path: &Path) -> Result<Self> {
        let file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.into()),
        };
        ensure!(
            file.metadata()?.len() <= 256 * 1024,
            "Vocabulary file too large"
        );
        let mut data = Vec::new();
        file.take(256 * 1024).read_to_end(&mut data)?;
        serde_json::from_slice(&data).context("Invalid vocabulary settings")
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        pulse_ui::save(path, serde_json::to_vec_pretty(self)?).context("Could not save vocabulary")
    }
}

pub struct Dictionary {
    pattern: Option<Regex>,
    replacements: HashMap<String, String>,
    pub custom_count: usize,
}

fn normalize(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Dictionary {
    pub fn build(settings: &Vocabulary) -> Result<Self> {
        let mut replacements = HashMap::new();
        if settings.technical {
            replacements.extend(
                TECHNICAL
                    .iter()
                    .map(|(a, b)| (a.to_string(), b.to_string())),
            );
        }
        let mut custom = HashSet::new();
        ensure!(
            settings.entries.len() <= 32_768,
            "Limit the dictionary to 32 KiB"
        );
        for (i, row) in settings.entries.lines().enumerate() {
            if row.trim().is_empty() {
                continue;
            }
            let line = i + 1;
            let (from, to) = row
                .split_once("=>")
                .with_context(|| format!("Line {line}: expected heard phrase => correction"))?;
            let from = normalize(from);
            let to = to.trim();
            ensure!(
                (1..=128).contains(&from.len())
                    && (1..=256).contains(&to.len())
                    && !row.contains('\0'),
                "Line {line}: supply a phrase (1–128 bytes) and correction (1–256 bytes)"
            );
            ensure!(
                custom.insert(from.clone()),
                "Line {line}: repeated phrase “{from}”"
            );
            ensure!(custom.len() <= 256, "Use up to 256 custom corrections");
            replacements.insert(from, to.into());
        }
        // Leftmost-first alternation selects the longest phrase at a position.
        // Patterns are escaped and replacement text is never interpreted as code.
        let mut phrases = replacements.keys().collect::<Vec<_>>();
        phrases.sort_by_key(|s| std::cmp::Reverse(s.len()));
        let pattern = if phrases.is_empty() {
            None
        } else {
            let options = phrases
                .into_iter()
                .map(|phrase| {
                    let mut literal = phrase
                        .split(' ')
                        .map(regex::escape)
                        .collect::<Vec<_>>()
                        .join(r"[ \t]+");
                    if phrase.starts_with(word) {
                        literal.insert_str(0, r"\b");
                    }
                    if phrase.ends_with(word) {
                        literal.push_str(r"\b");
                    }
                    literal
                })
                .collect::<Vec<_>>()
                .join("|");
            Some(RegexBuilder::new(&options).case_insensitive(true).build()?)
        };
        Ok(Self {
            pattern,
            replacements,
            custom_count: custom.len(),
        })
    }

    pub fn apply(&self, input: &str) -> Result<(String, usize)> {
        ensure!(
            input.len() <= TEXT_LIMIT,
            "Text limit reached. Start a new transcript"
        );
        let Some(pattern) = &self.pattern else {
            return Ok((input.to_owned(), 0));
        };
        let mut corrected = String::with_capacity(input.len());
        let mut cursor = 0;
        let mut changes = 0;
        for found in pattern.find_iter(input) {
            let before = &input[..found.start()];
            let after = &input[found.end()..];
            if before.ends_with(word) || after.starts_with(word) {
                continue;
            }
            let Some(value) = self.replacements.get(&normalize(found.as_str())) else {
                continue;
            };
            corrected.push_str(&input[cursor..found.start()]);
            corrected.push_str(value);
            ensure!(
                corrected.len() <= TEXT_LIMIT,
                "Corrections would exceed 256 KiB"
            );
            cursor = found.end();
            changes += usize::from(found.as_str() != value);
        }
        corrected.push_str(&input[cursor..]);
        ensure!(
            corrected.len() <= TEXT_LIMIT,
            "Corrections would exceed 256 KiB"
        );
        Ok((corrected, changes))
    }
}

#[derive(Clone, Default)]
pub struct Transcript {
    pub raw: String,
    pub reviewed: String,
    pub changes: usize,
    pub manual: bool,
    pub dirty: bool,
}

impl Transcript {
    pub fn append(&mut self, text: &str, dictionary: &Dictionary) -> Result<()> {
        let input = text.trim();
        ensure!(!input.is_empty() && !input.contains('\0'), "No usable text");
        let (corrected, changes) = dictionary.apply(input)?;
        for (target, addition) in [(&self.raw, input), (&self.reviewed, &corrected)] {
            ensure!(
                target.len() + usize::from(!target.is_empty()) + addition.len() <= TEXT_LIMIT,
                "Transcript full. Save it before starting a new one"
            );
        }
        for (target, addition) in [(&mut self.raw, input), (&mut self.reviewed, &corrected)] {
            if !target.is_empty() {
                target.push('\n');
            }
            target.push_str(addition);
        }
        self.changes += changes;
        self.dirty = true;
        Ok(())
    }

    pub fn reapply(&mut self, dictionary: &Dictionary) -> Result<()> {
        let (corrected, changes) = dictionary.apply(&self.raw)?;
        self.reviewed = corrected;
        self.changes = changes;
        self.manual = false;
        self.dirty = true;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Destination {
    #[default]
    Notes,
    Message,
    Email,
    Tasks,
    Code,
}

impl Destination {
    pub const ALL: [Self; 5] = [
        Self::Notes,
        Self::Message,
        Self::Email,
        Self::Tasks,
        Self::Code,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Notes => "Notes",
            Self::Message => "Chat",
            Self::Email => "Email",
            Self::Tasks => "Checklist",
            Self::Code => "Code comment",
        }
    }

    pub fn format(self, text: &str) -> String {
        if text.trim().is_empty() {
            return String::new();
        }
        let lines = || text.lines().map(str::trim).filter(|s| !s.is_empty());
        match self {
            Self::Notes => text.to_owned(),
            Self::Message => text.split_whitespace().collect::<Vec<_>>().join(" "),
            Self::Email => format!(
                "Hi,\n\n{}\n\nThanks,",
                lines().collect::<Vec<_>>().join("\n\n")
            ),
            Self::Tasks => lines()
                .map(|s| format!("- [ ] {s}"))
                .collect::<Vec<_>>()
                .join("\n"),
            Self::Code => text
                .lines()
                .map(|s| format!("// {s}"))
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(text: &str) -> Dictionary {
        Dictionary::build(&Vocabulary {
            entries: text.into(),
            technical: true,
        })
        .unwrap()
    }

    #[test]
    fn literal_rules_win_once_on_phrase_boundaries() -> Result<()> {
        let dictionary =
            rules("type => word\ntype script => TS\nTS => expanded\nc++ => $1\ncafé => café.h");
        let (corrected, count) =
            dictionary.apply("TYPE    script, prototype C++ and CAFÉ. c++x déjà! TS")?;
        assert_eq!(
            corrected,
            "TS, prototype $1 and café.h. c++x déjà! expanded"
        );
        assert_eq!(count, 4);
        Ok(())
    }

    #[test]
    fn append_preserves_manual_edits_and_formats_from_review_not_raw() -> Result<()> {
        let dictionary = rules(include_str!(r"fixtures\corrections.txt"));
        let mut text = Transcript::default();
        text.append(include_str!(r"fixtures\notes.txt"), &dictionary)?;
        assert!(text.reviewed.contains("TypeScript"));
        assert!(text.reviewed.contains("API notes to River Team."));
        assert!(text.reviewed.contains("build.log"));
        text.reviewed = "My edit.".into();
        text.manual = true;
        text.append("Try dot net.", &dictionary)?;
        assert_eq!(
            Destination::Tasks.format(&text.reviewed),
            "- [ ] My edit.\n- [ ] Try .NET."
        );
        assert_eq!(
            Destination::Message.format(&text.reviewed),
            "My edit. Try .NET."
        );
        assert_eq!(
            Destination::Code.format(&text.reviewed),
            "// My edit.\n// Try .NET."
        );
        assert!(text.raw.contains("a p i"));
        text.reapply(&dictionary)?;
        assert!(text.reviewed.contains("TypeScript") && !text.manual);
        Ok(())
    }

    #[test]
    fn save_and_reload_custom_terms_with_technical_vocabulary_disabled() -> Result<()> {
        let dir =
            std::env::current_dir()?.join(format!(".voice-vocabulary-{}", std::process::id()));
        std::fs::create_dir(&dir)?;
        let path = dir.join("vocabulary.json");
        let mut settings = Vocabulary::load(&path)?;
        settings.entries = "rain bow => Rainbow".into();
        settings.save(&path)?;
        settings.technical = false;
        settings.save(&path)?;
        let dictionary = Dictionary::build(&Vocabulary::load(&path)?)?;
        let (text, _) = dictionary.apply("rain bow and type script")?;
        assert_eq!(text, "Rainbow and type script");
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn invalid_dictionary_is_rejected_and_overflow_keeps_session_intact() -> Result<()> {
        for bad in ["cat", "=> empty", "cat =>", "CAT => 1\ncat => 2"] {
            assert!(
                Dictionary::build(&Vocabulary {
                    entries: bad.into(),
                    ..Default::default()
                })
                .is_err()
            );
        }
        let mut text = Transcript::default();
        let dictionary = rules("x => expansion");
        text.append("Keep me.", &dictionary)?;
        assert!(text.append(&"x ".repeat(30_000), &dictionary).is_err());
        assert_eq!(text.raw, "Keep me.");
        assert_eq!(text.reviewed, "Keep me.");
        Ok(())
    }
}
