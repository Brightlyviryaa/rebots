//! UTF-16, which the positions of a YAML error count in.

pub const TAB: u16 = 0x09;
pub const BREAK: u16 = 0x0a;
pub const RETURN: u16 = 0x0d;
pub const SPACE: u16 = 0x20;

/// The code unit of an ASCII character, or of another that is one unit long.
pub const fn unit(character: char) -> u16 {
    character as u16
}

/// The text that these units are. Half of an emoji becomes U+FFFD, as it does when it is stored.
pub fn text(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

pub fn contains(units: &[u16], wanted: u16) -> bool {
    units.contains(&wanted)
}

/// Characters that a value may only have as an escape.
pub fn is_control(letter: char) -> bool {
    matches!(letter, '\0'..='\u{8}' | '\u{b}'..='\u{1f}' | '\u{7f}'..='\u{9f}')
}
