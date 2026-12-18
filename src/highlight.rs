//! Syntax highlighting for the Rust source embedded in Pion Space.
//!
//! The page shows source text from the snapshot. Each file gets a compact list
//! of highlighted runs, so the page does not carry markup for every token.

use tree_sitter_highlight::{HighlightConfiguration, HighlightEvent, Highlighter};

/// Highlight names from the Rust grammar's query, and the letter each one
/// takes in the encoded runs. Names not listed stay plain.
const CLASSES: [(&str, char); 14] = [
    ("attribute", 'A'),
    ("comment", 'C'),
    ("constant", 'N'),
    ("constant.builtin", 'N'),
    ("constructor", 'T'),
    ("escape", 'S'),
    ("function", 'F'),
    ("function.macro", 'M'),
    ("function.method", 'F'),
    ("keyword", 'K'),
    ("label", 'L'),
    ("string", 'S'),
    ("type", 'T'),
    ("type.builtin", 'T'),
];

pub struct RustHighlighter {
    config: HighlightConfiguration,
    highlighter: Highlighter,
}

impl RustHighlighter {
    pub fn new() -> Self {
        let mut config = HighlightConfiguration::new(
            tree_sitter_rust::LANGUAGE.into(),
            "rust",
            tree_sitter_rust::HIGHLIGHTS_QUERY,
            "",
            "",
        )
        .expect("the Rust grammar's highlight query compiles");
        config.configure(&CLASSES.map(|(name, _)| name));
        Self {
            config,
            highlighter: Highlighter::new(),
        }
    }

    /// Encodes the highlighted runs of `source` as `<letter><gap>,<length>`
    /// repeated, with numbers in base 36 and offsets in UTF-16 code units from
    /// the end of the previous run, the unit JavaScript strings index by.
    /// Returns an empty string when the source does not parse.
    pub fn encode(&mut self, source: &str) -> String {
        let Ok(events) = self
            .highlighter
            .highlight(&self.config, source.as_bytes(), None, |_| None)
        else {
            return String::new();
        };
        let mut runs = Runs::default();
        let mut stack = Vec::new();
        for event in events {
            match event {
                Ok(HighlightEvent::HighlightStart(class)) => stack.push(CLASSES[class.0].1),
                Ok(HighlightEvent::HighlightEnd) => _ = stack.pop(),
                Ok(HighlightEvent::Source { start, end }) => {
                    runs.add(stack.last().copied(), &source[start..end]);
                }
                Err(_) => return String::new(),
            }
        }
        runs.finish()
    }
}

/// Collects runs, merging neighbours of the same class.
#[derive(Default)]
struct Runs {
    encoded: String,
    /// Plain text since the last run, in UTF-16 units.
    gap: usize,
    open: Option<(char, usize, usize)>,
}

impl Runs {
    fn add(&mut self, class: Option<char>, text: &str) {
        let length = text.encode_utf16().count();
        match (class, &mut self.open) {
            (Some(class), Some((open, _, run))) if *open == class => *run += length,
            (Some(class), _) => {
                self.close();
                self.open = Some((class, self.gap, length));
                self.gap = 0;
            }
            (None, _) => {
                self.close();
                self.gap += length;
            }
        }
    }

    fn close(&mut self) {
        if let Some((class, gap, length)) = self.open.take() {
            self.encoded.push(class);
            self.encoded.push_str(&base36(gap));
            self.encoded.push(',');
            self.encoded.push_str(&base36(length));
        }
    }

    fn finish(mut self) -> String {
        self.close();
        self.encoded
    }
}

fn base36(mut value: usize) -> String {
    let mut digits = Vec::new();
    loop {
        digits.push(char::from_digit((value % 36) as u32, 36).expect("digit below 36"));
        value /= 36;
        if value == 0 {
            break;
        }
    }
    digits.iter().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(source: &str, encoded: &str) -> Vec<(char, String)> {
        let units: Vec<u16> = source.encode_utf16().collect();
        let starts: Vec<usize> = encoded
            .match_indices(|c: char| c.is_ascii_uppercase())
            .map(|(i, _)| i)
            .collect();
        let mut at = 0;
        let mut runs = Vec::new();
        for (n, &start) in starts.iter().enumerate() {
            let token = &encoded[start..*starts.get(n + 1).unwrap_or(&encoded.len())];
            let (gap, length) = token[1..].split_once(',').unwrap();
            at += usize::from_str_radix(gap, 36).unwrap();
            let end = at + usize::from_str_radix(length, 36).unwrap();
            runs.push((
                token.chars().next().unwrap(),
                String::from_utf16(&units[at..end]).unwrap(),
            ));
            at = end;
        }
        runs
    }

    #[test]
    fn marks_keywords_strings_comments_and_names() {
        let source =
            "// note\npub fn greet(name: &str) -> String {\n    format!(\"hi {name}\")\n}\n";
        let runs = decode(source, &RustHighlighter::new().encode(source));
        for expected in [
            ('C', "// note"),
            ('K', "pub"),
            ('K', "fn"),
            ('F', "greet"),
            ('T', "str"),
            ('T', "String"),
            ('M', "format!"),
        ] {
            assert!(
                runs.iter()
                    .any(|(class, text)| (*class, text.as_str()) == expected),
                "{expected:?} missing from {runs:?}"
            );
        }
        assert!(
            runs.contains(&('S', "\"hi {name}\"".to_owned())),
            "{runs:?}"
        );
    }

    #[test]
    fn counts_offsets_in_utf16_units() {
        let source = "// 日本語 🦀\nfn main() {}\n";
        let runs = decode(source, &RustHighlighter::new().encode(source));
        assert!(runs.contains(&('K', "fn".to_owned())), "{runs:?}");
        assert!(runs.contains(&('F', "main".to_owned())), "{runs:?}");
    }
}
