//! Takes what looks like a password or a key out of a text before it is kept. People
//! paste such things into a chat, and agents repeat them. It cannot find them all.

use std::ops::Range;

/// What stands there instead.
pub const HIDDEN: &str = "[hidden]";

/// Names of things that are secret, in small letters.
const NAMES: [&str; 18] = [
    "password",
    "passwd",
    "passphrase",
    "passcode",
    "pwd",
    "secret",
    "credential",
    "token",
    "apikey",
    "api_key",
    "api-key",
    "api key",
    "access_key",
    "access key",
    "accesskey",
    "private_key",
    "private key",
    "encryption key",
];

/// How the keys of well known services begin, and how long they are at least.
const BEGINNINGS: [(&str, usize); 27] = [
    ("sk-", 16),
    ("sk_live_", 16),
    ("sk_test_", 16),
    ("rk_live_", 16),
    ("rk_test_", 16),
    ("whsec_", 16),
    ("ghp_", 20),
    ("gho_", 20),
    ("ghu_", 20),
    ("ghs_", 20),
    ("ghr_", 20),
    ("github_pat_", 20),
    ("glpat-", 16),
    ("xoxa-", 16),
    ("xoxb-", 16),
    ("xoxp-", 16),
    ("xoxr-", 16),
    ("xapp-", 16),
    ("AKIA", 16),
    ("ASIA", 16),
    ("AIza", 30),
    ("ya29", 20),
    ("npm_", 20),
    ("pypi-", 20),
    ("hf_", 20),
    ("shpat_", 20),
    ("dop_v1_", 20),
];

/// The text without secrets, as far as they can be told, and whether there were any.
pub fn hide(text: &str) -> (String, bool) {
    let mut found = Vec::new();
    find_key_files(text, &mut found);
    find_named(text, &mut found);
    find_in_addresses(text, &mut found);
    find_keys(text, &mut found);
    found.retain(|range: &Range<usize>| !range.is_empty() && &text[range.clone()] != HIDDEN);
    found.sort_unstable_by_key(|range| (range.start, range.end));
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for range in &found {
        // It can be found in more than one way.
        if range.start >= at {
            out.push_str(&text[at..range.start]);
            out.push_str(HIDDEN);
        }
        at = at.max(range.end);
    }
    out.push_str(&text[at..]);
    (out, !found.is_empty())
}

/// "-----BEGIN RSA PRIVATE KEY-----" and what follows, also if the end is missing.
fn find_key_files(text: &str, found: &mut Vec<Range<usize>>) {
    const END: &str = "-----END ";
    let mut at = 0;
    while let Some(start) = text[at..].find("-----BEGIN ").map(|i| at + i) {
        let line_end = text[start..].find('\n').map_or(text.len(), |i| start + i);
        if !text[start..line_end].contains("PRIVATE KEY") {
            at = start + END.len();
            continue;
        }
        let end = text[start..].find(END).map_or(text.len(), |i| {
            let end = start + i;
            text[end..].find('\n').map_or(text.len(), |i| end + i)
        });
        found.push(start..end);
        at = end;
    }
}

/// How many bytes at the start have only such characters.
fn count(text: &str, is_in: impl Fn(char) -> bool) -> usize {
    text.find(|c| !is_in(c)).unwrap_or(text.len())
}

const QUOTES: [char; 3] = ['"', '\'', '`'];

/// The value after a name: "PASSWORD=...", "password: ...", "--token ...", "the
/// password is ...".
fn find_named(text: &str, found: &mut Vec<Range<usize>>) {
    // This keeps every byte where it is.
    let small = text.to_ascii_lowercase();
    for name in NAMES {
        for (start, _) in small.match_indices(name) {
            let mut at = start + name.len();
            at += count(&small[at..], |c| {
                c.is_ascii_alphanumeric() || "_-".contains(c)
            });
            let whole = &small[start..at];
            // A number of tokens is not a secret.
            if name == "token" && (whole == "tokens" || whole.starts_with("tokeni")) {
                continue;
            }
            let before = small[..start]
                .trim_end_matches(|c: char| c.is_ascii_alphanumeric() || "_-".contains(c));
            let is_option = small[before.len()..].starts_with("--");
            at += count(&text[at..], |c| QUOTES.contains(&c) || c == ']');
            let spaces = |at: usize| count(&text[at..], |c| c == ' ' || c == '\t');
            let after = at + spaces(at);
            let signs = count(&text[after..], |c| "=:>".contains(c));
            if signs > 0 {
                let from = after + signs;
                found.extend(value_at(text, from + spaces(from), |_| true));
                continue;
            }
            if after == at {
                continue;
            }
            let word = count(&small[after..], |c| c.is_ascii_alphabetic());
            let is_link = matches!(&small[after..after + word], "is" | "was" | "are");
            let from = if is_link { after + word } else { after };
            // Here it can also be a word like any other.
            let is_odd = |value: &str| {
                let value = value.trim_end_matches(['.', ',', '!', '?', ')']);
                is_option || value.contains(|c: char| !c.is_alphabetic() && !"-'’/".contains(c))
            };
            found.extend(value_at(text, from + spaces(from), is_odd));
        }
    }
    for name in ["bearer ", "basic "] {
        for (start, _) in small.match_indices(name) {
            let from = start + name.len();
            found.extend(value_at(text, from, |value| {
                value.len() >= 16 && value.contains(|c: char| c.is_ascii_digit())
            }));
        }
    }
}

/// A value in quotes, or one word. One that only names a variable is no secret.
fn value_at(text: &str, at: usize, is_secret: impl Fn(&str) -> bool) -> Option<Range<usize>> {
    let rest = &text[at..];
    let quote = rest.chars().next().filter(|c| QUOTES.contains(c));
    let (start, len) = match quote {
        Some(quote) => {
            let line = count(&rest[1..], |c| c != '\n');
            (at + 1, rest[1..1 + line].find(quote).unwrap_or(line))
        }
        None => {
            let ends = |c: char| c.is_whitespace() || QUOTES.contains(&c) || ",;&".contains(c);
            (at, count(rest, |c| !ends(c)))
        }
    };
    let value = &text[start..start + len];
    let is_variable = value.starts_with(['$', '<', '{', '%']) || value == HIDDEN;
    (!value.is_empty() && !is_variable && is_secret(value)).then_some(start..start + len)
}

/// "https://user:password@host"
fn find_in_addresses(text: &str, found: &mut Vec<Range<usize>>) {
    for (at, sign) in text.match_indices("://") {
        let start = at + sign.len();
        let len = count(&text[start..], |c| {
            !c.is_whitespace() && !QUOTES.contains(&c) && c != '/'
        });
        let host = &text[start..start + len];
        if let Some((user, _)) = host.rsplit_once('@')
            && let Some((name, _)) = user.split_once(':')
        {
            found.push(start + name.len() + 1..start + user.len());
        }
    }
}

/// Words that look like a key by themselves.
fn find_keys(text: &str, found: &mut Vec<Range<usize>>) {
    let is_in = |c: char| c.is_ascii_alphanumeric() || "_-+".contains(c);
    let mut at = 0;
    while at < text.len() {
        let len = count(&text[at..], is_in);
        let word = &text[at..at + len];
        if word.starts_with("eyJ") && len >= 20 {
            // Three parts with dots between them.
            let len = count(&text[at..], |c| is_in(c) || c == '.');
            found.push(at..at + len);
            at += len;
            continue;
        }
        let is_known = |(start, least): &(&str, usize)| len >= *least && word.starts_with(start);
        if BEGINNINGS.iter().any(is_known) || is_random(word) {
            found.push(at..at + len);
        }
        at += len + text[at + len..].chars().next().map_or(0, char::len_utf8);
    }
}

/// Long, and mixed as nobody would write it.
fn is_random(word: &str) -> bool {
    let digits = word.bytes().filter(u8::is_ascii_digit).count();
    let is_hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&(b | 32));
    if word.len() >= 32 && digits >= 4 && word.bytes().all(is_hex) {
        return true;
    }
    let kind = |b: u8| match b {
        b'0'..=b'9' => 0,
        b'a'..=b'z' => 1,
        b'A'..=b'Z' => 2,
        _ => 3,
    };
    let kinds: Vec<_> = word.bytes().map(kind).collect();
    let changes = kinds.windows(2).filter(|pair| pair[0] != pair[1]).count();
    word.len() >= 24
        && digits >= 3
        && kinds.contains(&1)
        && kinds.contains(&2)
        && changes * 3 >= word.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_taken_out() {
        for (text, wanted) in [
            (
                "My key is sk-test-FAKE1234567890abcdef.",
                "My key is [hidden].",
            ),
            (
                "DB_PASSWORD=hunter2 npm start",
                "DB_PASSWORD=[hidden] npm start",
            ),
            (
                "password: hunter2, user: me",
                "password: [hidden], user: me",
            ),
            (
                r#"{"apiKey": "a b c", "n": 1}"#,
                r#"{"apiKey": "[hidden]", "n": 1}"#,
            ),
            ("the password is hunter2.", "the password is [hidden]"),
            ("my api key is x9-22", "my api key is [hidden]"),
            (
                "login --token abc --user me",
                "login --token [hidden] --user me",
            ),
            (
                "use postgres://me:p@ss@db/x now",
                "use postgres://me:[hidden]@db/x now",
            ),
            (
                "Authorization: Bearer abcdefgh12345678",
                "Authorization: Bearer [hidden]",
            ),
            ("eyJhbGciOiJIUzI1NiJ9.eyJzdWIi.abc end", "[hidden] end"),
            ("a 0123456789abcdef0123456789abcdef b", "a [hidden] b"),
            ("x wJalrXUtnFEMI7K7MDENGbPxRfiCY9 y", "x [hidden] y"),
            (
                "a\n-----BEGIN RSA PRIVATE KEY-----\nMII\n-----END RSA PRIVATE KEY-----\nb",
                "a\n[hidden]\nb",
            ),
            ("-----BEGIN PRIVATE KEY-----\nMII", "[hidden]"),
            (
                "Passwort é password=é\u{1F600}x ok",
                "Passwort é password=[hidden] ok",
            ),
        ] {
            assert_eq!(hide(text), (wanted.to_owned(), true), "{text}");
            // Nothing is left to find.
            assert_eq!(hide(wanted).0, wanted);
        }
    }

    #[test]
    fn everything_else_stays() {
        for text in [
            "",
            "Free delivery from 50 euros please",
            "Fix the password reset page, and the token refresh.",
            "Use at most 4096 tokens: 5 per call",
            "The secret is in the sauce",
            "Read it from process.env and set TOKEN=$TOKEN",
            "See src/components/UserProfileCard2Component.tsx:120",
            "commit 61aae0c on claude/project-thread-h3n5ik",
            "https://example.com/a@b?x=1 and snapshot-1798291857333-6c154108",
            "0f2c6644-46ce-453f-a7b7-f3906ed34a6c",
            "calculateTotalPriceWithDiscountAndTax(order)",
            "日本語のテキスト 🎉",
        ] {
            assert_eq!(hide(text), (text.to_owned(), false));
        }
    }
}
