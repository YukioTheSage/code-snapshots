//! What somebody typed, taken apart.

use super::rank::MOST_WORDS;
use super::words::{Term, definition_term, each_name, each_word, term};

/// Words that say how a question is asked, not what it is about.
const FILLERS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "by", "can", "code", "could", "do", "does", "for",
    "from", "get", "has", "have", "how", "i", "if", "in", "into", "is", "it", "its", "me", "my",
    "not", "of", "on", "or", "our", "should", "show", "so", "that", "the", "their", "them", "then",
    "there", "these", "they", "this", "to", "was", "we", "what", "when", "where", "which", "while",
    "who", "why", "will", "with", "would", "you", "find", "used", "uses", "using", "via",
];

pub struct Word {
    pub term: Term,
    pub text: String,
}

pub struct Question {
    pub words: Vec<Word>,
    /// Names from code in it.
    pub names: Vec<String>,
    /// It is only such a name.
    pub is_name: bool,
}

impl Question {
    pub fn new(typed: &str) -> Question {
        let typed = typed.trim();
        let is_name = is_code_name(typed);
        let mut names: Vec<String> = Vec::new();
        each_name(typed, |name| {
            if (is_name || has_inner_capital(name) || name.trim_matches('_').contains('_'))
                && !names.iter().any(|known| known == name)
            {
                names.push(name.to_owned());
            }
        });
        if is_name {
            // "Router::merge" is about merge.
            names.drain(..names.len().saturating_sub(1));
        }
        let mut words = Vec::new();
        each_name(typed, |name| {
            if !FILLERS.contains(&name.to_ascii_lowercase().as_str()) {
                each_word(name, |word| add(&mut words, word));
            }
        });
        if words.is_empty() {
            each_word(typed, |word| add(&mut words, word));
        }
        Question {
            words,
            names,
            is_name,
        }
    }

    pub fn definitions(&self) -> impl Iterator<Item = Term> {
        self.names.iter().map(|name| definition_term(name))
    }
}

fn add(words: &mut Vec<Word>, text: &str) {
    let term = term(text);
    if words.len() < MOST_WORDS && words.iter().all(|word| word.term != term) {
        words.push(Word {
            term,
            text: text.to_owned(),
        });
    }
}

/// "parseUrl", "parse_url", "Url" and "url::parse", but not "url".
fn is_code_name(typed: &str) -> bool {
    let is_part = |part: &str| {
        !part.is_empty()
            && !part.starts_with(|c: char| c.is_ascii_digit())
            && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    };
    let plain = typed
        .replace("::", ".")
        .replace("->", ".")
        .replace('\\', ".");
    plain.split('.').all(is_part)
        && (plain.contains(['.', '_']) || plain.contains(|c: char| c.is_ascii_uppercase()))
}

/// "parseUrl" and "UrlParser", but not "Url" or "URL".
fn has_inner_capital(name: &str) -> bool {
    let pairs = name.as_bytes().windows(2);
    let turns = pairs.filter(|pair| pair[0].is_ascii_lowercase() && pair[1].is_ascii_uppercase());
    turns.count() > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_told_from_words() {
        let names = |typed| Question::new(typed).names;
        assert_eq!(names("url"), [""; 0]);
        assert_eq!(names("how does parseUrl call the URL class"), ["parseUrl"]);
        assert_eq!(names("Router::merge"), ["merge"]);
        assert!(Question::new("parse_url").is_name);
        assert!(!Question::new("Url parsing").is_name);
        assert!(!Question::new("where is it").words.is_empty());
    }
}
