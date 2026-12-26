//! Turns text into the words that searches go by.
//!
//! A name counts as itself and as its parts: `parseHttpRequest` is also found
//! as "parse", "http" and "request". Endings are cut, so that "indexing" finds
//! "indexed".

use xxhash_rust::xxh3::xxh3_64;

/// A word, by the hash of its text. Two words share one so rarely that it only
/// ever costs a place in the ranking.
pub type Term = u32;

pub fn term(word: &str) -> Term {
    xxh3_64(word.as_bytes()) as Term
}

/// What a place where something with this name is defined is found by.
pub fn definition_term(name: &str) -> Term {
    xxh3_64(format!("\0{name}").as_bytes()) as Term
}

/// Calls each for every name, as it is written.
pub fn each_name<'a>(text: &'a str, mut each: impl FnMut(&'a str)) {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if !is_name_byte(bytes[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && is_name_byte(bytes[i]) {
            i += 1;
        }
        // Everything outside ASCII counts, so these are always whole characters.
        each(&text[start..i]);
    }
}

fn is_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

/// Calls each for every word of a text, in lower case and without endings.
pub fn each_word(text: &str, mut each: impl FnMut(&str)) {
    /// Longer ones are keys and encoded data.
    const LONGEST: usize = 80;
    let mut lower = String::new();
    each_name(text, |name| {
        if name.len() > LONGEST {
            return;
        }
        if !name.is_ascii() {
            each_foreign_word(name, &mut each);
            return;
        }
        lower.clear();
        lower.push_str(name);
        lower.make_ascii_lowercase();
        let mut count = 0;
        each_part(name, |from, to| {
            count += 1;
            if from > 0 || to < name.len() {
                each(stem(&lower[from..to]));
            }
        });
        if count > 0 {
            each(stem(lower.trim_matches('_')));
        }
    });
}

/// Languages that are written without spaces are searched by character.
fn each_foreign_word(name: &str, each: &mut impl FnMut(&str)) {
    const FIRST_WITHOUT_SPACES: char = '\u{2e80}';
    let lower = name.to_lowercase();
    let is_single = |c: char| c >= FIRST_WITHOUT_SPACES;
    for part in lower.split(|c: char| !c.is_alphanumeric()) {
        let mut rest = part;
        while let Some(first) = rest.chars().next() {
            let end = if is_single(first) {
                first.len_utf8()
            } else {
                rest.find(is_single).unwrap_or(rest.len())
            };
            each(&rest[..end]);
            rest = &rest[end..];
        }
    }
}

/// The parts of a name: "XMLHttp_v2" has XML, Http, v and 2.
fn each_part(name: &str, mut each: impl FnMut(usize, usize)) {
    let bytes = name.as_bytes();
    let mut start = 0;
    for i in 1..=bytes.len() {
        let ends = i == bytes.len() || {
            let (last, this) = (bytes[i - 1], bytes[i]);
            let next_is_lower = bytes.get(i + 1).is_some_and(u8::is_ascii_lowercase);
            this == b'_'
                || last == b'_'
                || (this.is_ascii_uppercase() && !last.is_ascii_uppercase())
                || (this.is_ascii_uppercase() && next_is_lower)
                || this.is_ascii_digit() != last.is_ascii_digit()
        };
        if ends {
            if bytes[start] != b'_' {
                each(start, i);
            }
            start = i;
        }
    }
}

/// Cuts the endings that differ between a question and the code it is about.
pub fn stem(word: &str) -> &str {
    const SHORTEST: usize = 3;
    let without = |word: &str, ending: &str| -> Option<usize> {
        let left = word.strip_suffix(ending)?.len();
        (left >= SHORTEST).then_some(left)
    };
    let mut word = word;
    if word.ends_with('s') && !word.ends_with("ss") && !word.ends_with("us") {
        if let Some(left) = without(word, "ies") {
            return &word[..left];
        }
        if let Some(left) = without(word, "s") {
            word = &word[..left];
        }
    }
    for ending in ["ation", "ing", "ion", "ed", "or", "er", "e", "y"] {
        if let Some(left) = without(word, ending) {
            let bytes = &word.as_bytes()[..left];
            // "running" and "run", but not "calling" and "cal".
            let doubled = left > SHORTEST
                && bytes[left - 1] == bytes[left - 2]
                && !matches!(bytes[left - 1], b'l' | b's' | b'z');
            return &word[..left - usize::from(doubled)];
        }
    }
    word
}
