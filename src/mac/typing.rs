//! MAC-19: text read from handwriting, as the Mac keys that type it (a US keyboard: Shift for
//! capitals and the symbols over digits and punctuation).

use super::proto::Input;

/// The keys for `c`: its key name and whether Shift goes with it; None if no key types it.
pub fn key_for(c: char) -> Option<(&'static str, bool)> {
    const LETTERS: [&str; 26] = [
        "KeyA", "KeyB", "KeyC", "KeyD", "KeyE", "KeyF", "KeyG", "KeyH", "KeyI", "KeyJ", "KeyK", "KeyL", "KeyM",
        "KeyN", "KeyO", "KeyP", "KeyQ", "KeyR", "KeyS", "KeyT", "KeyU", "KeyV", "KeyW", "KeyX", "KeyY", "KeyZ",
    ];
    const DIGITS: [&str; 10] = ["Digit0", "Digit1", "Digit2", "Digit3", "Digit4", "Digit5", "Digit6", "Digit7", "Digit8", "Digit9"];
    // Shifted digits, from 0: ) ! @ # $ % ^ & * (
    const OVER_DIGITS: &str = ")!@#$%^&*(";
    const PUNCT: [(char, char, &str); 11] = [
        ('-', '_', "Minus"),
        ('=', '+', "Equal"),
        ('[', '{', "BracketLeft"),
        (']', '}', "BracketRight"),
        ('\\', '|', "Backslash"),
        (';', ':', "Semicolon"),
        ('\'', '"', "Quote"),
        (',', '<', "Comma"),
        ('.', '>', "Period"),
        ('/', '?', "Slash"),
        ('`', '~', "Backquote"),
    ];
    Some(match c {
        'a'..='z' => (LETTERS[c as usize - 'a' as usize], false),
        'A'..='Z' => (LETTERS[c as usize - 'A' as usize], true),
        '0'..='9' => (DIGITS[c as usize - '0' as usize], false),
        ' ' => ("Space", false),
        '\n' => ("Enter", false),
        '\t' => ("Tab", false),
        _ => {
            if let Some(i) = OVER_DIGITS.find(c) {
                (DIGITS[i], true)
            } else {
                let &(plain, shifted, name) = PUNCT.iter().find(|p| p.0 == c || p.1 == c)?;
                (name, c == shifted && c != plain)
            }
        }
    })
}

/// Typographic characters a model may write, as what the keyboard has.
fn plain(c: char) -> &'static str {
    match c {
        '‘' | '’' | '‚' | '′' => "'",
        '“' | '”' | '„' | '″' => "\"",
        '–' | '—' | '−' => "-",
        '…' => "...",
        '\u{a0}' => " ",
        '×' => "x",
        _ => "",
    }
}

/// The typed keys for `text` (lines end in Return), and the characters no key types (left out).
pub fn keys_for(text: &str) -> (Vec<Input>, String) {
    let mut keys = Vec::new();
    let mut missing = String::new();
    let text = text.replace("\r\n", "\n");
    for c in text.chars() {
        let p = plain(c);
        let chars: Vec<char> = if p.is_empty() { vec![c] } else { p.chars().collect() };
        for c in chars {
            match key_for(c) {
                Some((k, shift)) => keys.push(Input::Type(k, shift)),
                None if !missing.contains(c) => missing.push(c),
                None => {}
            }
        }
    }
    (keys, missing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac19_text_as_keys() {
        let (k, missing) = keys_for("Hi! a_b\n“x” é");
        assert_eq!(
            k,
            [
                Input::Type("KeyH", true),
                Input::Type("KeyI", false),
                Input::Type("Digit1", true),
                Input::Type("Space", false),
                Input::Type("KeyA", false),
                Input::Type("Minus", true),
                Input::Type("KeyB", false),
                Input::Type("Enter", false),
                Input::Type("Quote", true),
                Input::Type("KeyX", false),
                Input::Type("Quote", true),
                Input::Type("Space", false),
            ]
        );
        assert_eq!(missing, "é");
        // Every printable ASCII character has a key.
        for c in ' '..='~' {
            assert!(key_for(c).is_some(), "{c:?}");
        }
        assert_eq!(key_for('-'), Some(("Minus", false)));
        assert_eq!(key_for('"'), Some(("Quote", true)));
    }
}
