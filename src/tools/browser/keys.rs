//! Key names for `press`, such as `Enter`, `a`, or `Control+Shift+K`.

use serde_json::{Value, json};

const ALT: u8 = 1;
const CONTROL: u8 = 2;
const META: u8 = 4;
const SHIFT: u8 = 8;
/// What Shift types on a US keyboard, after the character without it.
const SHIFTED: &str = "1!2@3#4$5%6^7&8*9(0)-_=+[{]}\\|;:'\",<.>/?`~";

/// The two `Input.dispatchKeyEvent` parameter sets that press and release
/// `combination`.
pub(super) fn events(combination: &str) -> Result<[Value; 2], String> {
    let mut modifiers = 0;
    let mut rest = combination;
    // A trailing `+` is the plus key itself, as in `Control++`.
    while let Some((name, key)) = rest
        .split_once('+')
        .filter(|(name, key)| !name.is_empty() && !key.is_empty())
    {
        modifiers |= match name.to_ascii_lowercase().as_str() {
            "alt" | "option" => ALT,
            "control" | "ctrl" => CONTROL,
            "meta" | "cmd" | "command" => META,
            "shift" => SHIFT,
            _ => return Err(format!("unknown modifier '{name}' in '{combination}'")),
        };
        rest = key;
    }
    let (key, code, number, text) = key(rest, modifiers & SHIFT != 0).ok_or_else(|| {
        format!("unknown key '{rest}'; use a character or a name such as Enter or ArrowRight")
    })?;
    let mut down = json!({
        "type": "rawKeyDown",
        "key": key,
        "code": code,
        "windowsVirtualKeyCode": number,
        "modifiers": modifiers,
    });
    let mut up = down.clone();
    up["type"] = "keyUp".into();
    // A shortcut types nothing.
    if let Some(text) = text.filter(|_| modifiers & !SHIFT == 0) {
        down["type"] = "keyDown".into();
        down["text"] = text.into();
    }
    // macOS gives these shortcuts to the browser as commands, so the keys alone
    // would do nothing there.
    if cfg!(target_os = "macos") && modifiers & (CONTROL | META) != 0 {
        let command = match (code.as_str(), modifiers & SHIFT != 0) {
            ("KeyA", false) => Some("selectAll"),
            ("KeyZ", false) => Some("undo"),
            ("KeyZ", true) => Some("redo"),
            _ => None,
        };
        if let Some(command) = command {
            down["commands"] = json!([command]);
        }
    }
    Ok([down, up])
}

/// Whether a browser reloads the page on `combination`. Headless Chromium has
/// no shortcuts of its own, so the key alone would do nothing.
pub(super) fn reloads(combination: &str) -> bool {
    events(combination).is_ok_and(|[down, _]| {
        let modifiers = down["modifiers"].as_u64().unwrap_or_default();
        let shortcut = modifiers & u64::from(CONTROL | META) != 0;
        down["key"] == "F5" || (shortcut && down["code"] == "KeyR")
    })
}

/// The DOM `key`, `code`, legacy key number, and typed text of a key.
fn key(name: &str, shift: bool) -> Option<(String, String, u32, Option<String>)> {
    let mut characters = name.chars();
    if let (Some(character), None) = (characters.next(), characters.next()) {
        let mut pairs = SHIFTED.chars();
        let shifted = std::iter::from_fn(|| Some((pairs.next()?, pairs.next()?)))
            .find(|(plain, _)| *plain == character);
        let typed = match shifted {
            _ if !shift => character,
            Some((_, shifted)) => shifted,
            None => character.to_ascii_uppercase(),
        };
        let upper = character.to_ascii_uppercase();
        let (code, number) = match upper {
            'A'..='Z' => (format!("Key{upper}"), upper.into()),
            '0'..='9' => (format!("Digit{upper}"), upper.into()),
            ' ' => ("Space".into(), 32),
            _ => (String::new(), 0),
        };
        return Some((typed.into(), code, number, Some(typed.into())));
    }
    // `Right Arrow` and `Page Down` are names people use too.
    let name = name.to_ascii_lowercase().replace([' ', '_', '-'], "");
    let (key, number, text) = match name.as_str() {
        "enter" | "return" => ("Enter", 13, Some("\r")),
        "space" => return self::key(" ", shift),
        "tab" => ("Tab", 9, None),
        "escape" | "esc" => ("Escape", 27, None),
        "backspace" => ("Backspace", 8, None),
        "delete" => ("Delete", 46, None),
        "pageup" => ("PageUp", 33, None),
        "pagedown" => ("PageDown", 34, None),
        "end" => ("End", 35, None),
        "home" => ("Home", 36, None),
        "arrowleft" | "leftarrow" | "left" => ("ArrowLeft", 37, None),
        "arrowup" | "uparrow" | "up" => ("ArrowUp", 38, None),
        "arrowright" | "rightarrow" | "right" => ("ArrowRight", 39, None),
        "arrowdown" | "downarrow" | "down" => ("ArrowDown", 40, None),
        function => {
            let number = function.strip_prefix('f')?.parse::<u32>().ok()?;
            let name = format!("F{number}");
            return (1..=12)
                .contains(&number)
                .then(|| (name.clone(), name, 111 + number, None));
        }
    };
    Some((key.into(), key.into(), number, text.map(str::to_string)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_named_keys_characters_and_shortcuts() {
        let [down, up] = events("Enter").unwrap();
        assert_eq!(down["type"], "keyDown");
        assert_eq!(down["text"], "\r");
        assert_eq!(up["type"], "keyUp");
        assert!(up.get("text").is_none());

        let [down, _] = events("shift+a").unwrap();
        assert_eq!((&down["key"], &down["text"]), (&json!("A"), &json!("A")));
        assert_eq!(down["code"], "KeyA");

        let [down, _] = events("Ctrl+Shift+k").unwrap();
        assert_eq!(down["type"], "rawKeyDown");
        assert_eq!(down["modifiers"], CONTROL | SHIFT);
        assert!(down.get("text").is_none(), "a shortcut types nothing");

        let text = |name: &str| events(name).unwrap()[0]["text"].clone();
        assert_eq!(text("Shift+1"), "!");
        assert_eq!(text("Shift+/"), "?");
        assert_eq!(text("Shift+?"), "?");
        assert_eq!(text("Shift+ "), " ");

        for name in ["ArrowLeft", "left", "Left Arrow"] {
            assert_eq!(events(name).unwrap()[0]["key"], "ArrowLeft");
        }
        assert_eq!(events("Space").unwrap()[0]["code"], "Space");
        assert_eq!(events("F5").unwrap()[0]["windowsVirtualKeyCode"], 116);
        assert_eq!(events("+").unwrap()[0]["text"], "+");
        assert_eq!(events("Control++").unwrap()[0]["key"], "+");
    }

    #[test]
    fn rejects_names_it_does_not_know() {
        for name in ["", "Enterr", "F13", "Hyper+a"] {
            assert!(events(name).is_err(), "{name:?}");
        }
    }
}
