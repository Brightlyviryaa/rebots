//! Random numbers nobody can guess.

use crate::failure::Failure;

pub fn bytes<const N: usize>() -> Result<[u8; N], Failure> {
    let mut random = [0; N];
    getrandom::fill(&mut random)
        .map_err(|error| Failure::new(format!("the system gives no random numbers: {error}")))?;
    Ok(random)
}

/// Text of this length, each of its characters as likely as the others.
pub fn text(alphabet: &[u8], length: usize) -> Result<String, Failure> {
    // A byte past the last whole round of the alphabet would make its first characters likelier.
    let round = 256 - 256 % alphabet.len().max(1);
    let mut text = String::with_capacity(length);
    while text.len() < length {
        let picked = bytes::<64>()?.map(usize::from);
        let picked = picked.into_iter().filter(|picked| *picked < round);
        let picked = picked.filter_map(|picked| alphabet.get(picked % alphabet.len()));
        text.extend(picked.take(length - text.len()).copied().map(char::from));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_every_character_of_the_alphabet() {
        let text = text(b"abc", 1000).unwrap();
        assert_eq!(text.len(), 1000);
        for letter in ['a', 'b', 'c'] {
            let count = text.matches(letter).count();
            assert!((200..500).contains(&count), "{letter} {count}");
        }
    }
}
