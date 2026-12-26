//! Text as every kind of import reads it.

use rakazo_core::js;
use rakazo_core::patterns::Pattern;

/// The text with one kind of line break.
pub fn lines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// What `\w` matches.
pub fn is_word(letter: char) -> bool {
    letter.is_ascii_alphanumeric() || letter == '_'
}

/// Letters and digits of any script, lower case, with one `-` between them. At most this long.
pub fn slug(title: &str, longest: usize) -> String {
    static OTHER: Pattern = Pattern::new(r"[^\p{L}\p{N}]+", "u");
    let words = OTHER.replaced(&title.to_lowercase(), None, "-");
    js::prefix(words.trim_matches('-'), longest).to_owned()
}

/// The last folder or file of a path of any system.
pub fn last_name(path: &str) -> &str {
    let slashes = ['\\', '/'];
    let path = path.trim_end_matches(slashes);
    path.rsplit(slashes).next().unwrap_or(path)
}

/// Which backticks or tildes this starts with when that could open a block of code, and how many.
pub fn fence(text: &str) -> Option<(char, usize)> {
    let mark = text
        .chars()
        .next()
        .filter(|mark| matches!(mark, '`' | '~'))?;
    let count = text.chars().take_while(|one| *one == mark).count();
    (count >= 3).then_some((mark, count))
}

/// The order `sort()` puts texts in.
pub fn by_units(one: &str, other: &str) -> std::cmp::Ordering {
    one.encode_utf16().cmp(other.encode_utf16())
}
