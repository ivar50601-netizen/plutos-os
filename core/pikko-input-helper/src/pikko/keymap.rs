//! Planning key presses for the Pikko desktop (Task 29). Pure: the plan is
//! made against a `KeyLookup` (the session's real layout on Linux, tables in
//! the tests), so every platform tests it. Nothing here touches a device.

use pikko_agent::computer::HelperError;
use pikko_agent::computer::rules::ALLOWED_KEYS;

/// Modifiers a character needs on its key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    /// AltGr (ISO level 3).
    pub altgr: bool,
}

/// Linux evdev key codes of the modifier keys the plans press.
pub const KEY_LEFTCTRL: u32 = 29;
pub const KEY_LEFTSHIFT: u32 = 42;
pub const KEY_RIGHTALT: u32 = 100;

/// Characters per `TypeStep::Keys`: a stop is looked for between steps.
pub const TYPE_CHUNK_CHARS: usize = 20;

pub const CANT_PRESS: &str = "I can't press that key.";
pub const CANT_TYPE: &str = "I can't type that here.";

/// What the session's keyboard layout can make.
pub trait KeyLookup {
    /// The key (evdev code) and modifiers that make `c`, if the layout has it.
    fn key_for(&self, c: char) -> Option<(u32, Mods)>;
    /// A key that is the same on every layout, by name ("enter", "tab", ...).
    fn key_named(&self, name: &str) -> Option<u32>;
}

/// The evdev codes of the named keys; they sit in the same place on every layout.
pub fn named_key(name: &str) -> Option<u32> {
    Some(match name {
        "escape" => 1,
        "backspace" => 14,
        "tab" => 15,
        "enter" => 28,
        "space" => 57,
        "home" => 102,
        "up" => 103,
        "pageup" => 104,
        "left" => 105,
        "right" => 106,
        "end" => 107,
        "down" => 108,
        "pagedown" => 109,
        "delete" => 111,
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyEvent {
    Down(u32),
    Up(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyPlan(pub Vec<KeyEvent>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeStep {
    Keys(KeyPlan),
    /// Text the keymap cannot make: goes in through AT-SPI.
    Insert(String),
}

fn cant_press() -> HelperError {
    HelperError::Failed(CANT_PRESS.into())
}

fn mod_keys(m: Mods) -> Vec<u32> {
    let mut v = Vec::new();
    if m.shift {
        v.push(KEY_LEFTSHIFT);
    }
    if m.altgr {
        v.push(KEY_RIGHTALT);
    }
    v
}

/// `held` down in order, then the key down and up, then `held` up in reverse.
fn chord(held: &[u32], key: u32, out: &mut Vec<KeyEvent>) {
    out.extend(held.iter().map(|k| KeyEvent::Down(*k)));
    out.push(KeyEvent::Down(key));
    out.push(KeyEvent::Up(key));
    out.extend(held.iter().rev().map(|k| KeyEvent::Up(*k)));
}

/// Where the US layout has the ASCII letter or digit `c` (evdev code): the
/// place GTK and Firefox fall back to for a shortcut when the session's
/// layout has no plain key for it, as on AZERTY's digits or a layout with no
/// Latin letters.
fn us_position(c: char) -> Option<u32> {
    const ROWS: [(u32, &str); 4] = [
        (2, "1234567890"),
        (16, "qwertyuiop"),
        (30, "asdfghjkl"),
        (44, "zxcvbnm"),
    ];
    let c = c.to_ascii_lowercase();
    ROWS.iter().find_map(|&(first, row)| {
        row.chars()
            .position(|r| r == c)
            .map(|i| first + u32::try_from(i).unwrap_or(0))
    })
}

/// The key presses for an allowed combo. `cmd+` is Ctrl here (R10).
pub fn key_plan(combo: &str, keys: &dyn KeyLookup) -> Result<KeyPlan, HelperError> {
    let combo = combo.trim().to_lowercase();
    if !ALLOWED_KEYS.contains(&combo.as_str()) {
        return Err(cant_press());
    }
    let (held, key): (Vec<u32>, &str) = match combo.split_once('+') {
        Some(("cmd", k)) => (vec![KEY_LEFTCTRL], k),
        Some(("shift", k)) => (vec![KEY_LEFTSHIFT], k),
        Some(_) => return Err(cant_press()),
        None => (Vec::new(), combo.as_str()),
    };
    let mut chars = key.chars();
    let code = match (chars.next(), chars.next()) {
        (Some(c), None) => keys
            .key_for(c)
            .map(|(code, _)| code)
            .or_else(|| us_position(c)),
        _ => keys.key_named(key),
    }
    .ok_or_else(cant_press)?;
    let mut out = Vec::new();
    chord(&held, code, &mut out);
    Ok(KeyPlan(out))
}

/// Linux evdev key code of the left Alt key.
pub const KEY_LEFTALT: u32 = 56;

/// The key presses for an app verb's own shortcut (Task 17), as its
/// descriptor writes it: `Ctrl` or `Alt` (not both), maybe `Shift`, and one
/// letter or digit (`Ctrl+S`, `Ctrl+Shift+N`, `Alt+1`). Anything else is
/// refused. A letter or digit the layout has no plain key for is pressed
/// where the US layout has it.
pub fn shortcut_plan(combo: &str, keys: &dyn KeyLookup) -> Result<KeyPlan, HelperError> {
    let parts: Vec<String> = combo.split('+').map(|p| p.trim().to_lowercase()).collect();
    let Some((key, mods)) = parts.split_last() else {
        return Err(cant_press());
    };
    let (mut ctrl, mut alt, mut shift) = (false, false, false);
    for m in mods {
        let seen = match m.as_str() {
            "ctrl" | "control" | "cmd" => &mut ctrl,
            "alt" => &mut alt,
            "shift" => &mut shift,
            _ => return Err(cant_press()),
        };
        if *seen {
            return Err(cant_press());
        }
        *seen = true;
    }
    if ctrl == alt {
        return Err(cant_press());
    }
    let mut chars = key.chars();
    let c = match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphanumeric() => c,
        _ => return Err(cant_press()),
    };
    // A letter or digit with no plain key on this layout (AZERTY's digits, a
    // layout with no Latin letters) is where the US layout has it.
    let code = keys
        .key_for(c)
        .filter(|(_, m)| !m.altgr && !m.shift)
        .map(|(code, _)| code)
        .or_else(|| us_position(c))
        .ok_or_else(cant_press)?;
    let mut held = vec![if ctrl { KEY_LEFTCTRL } else { KEY_LEFTALT }];
    if shift {
        held.push(KEY_LEFTSHIFT);
    }
    let mut out = Vec::new();
    chord(&held, code, &mut out);
    Ok(KeyPlan(out))
}

/// The steps that type `text`: keys in chunks of `TYPE_CHUNK_CHARS`, and
/// whatever the keymap cannot make as `Insert`s (neighbours merged).
pub fn type_plan(text: &str, keys: &dyn KeyLookup) -> Vec<TypeStep> {
    let mut steps: Vec<TypeStep> = Vec::new();
    let mut chunk: Vec<KeyEvent> = Vec::new();
    let mut in_chunk = 0usize;
    let mut insert = String::new();
    let flush_keys =
        |chunk: &mut Vec<KeyEvent>, in_chunk: &mut usize, steps: &mut Vec<TypeStep>| {
            if !chunk.is_empty() {
                steps.push(TypeStep::Keys(KeyPlan(std::mem::take(chunk))));
            }
            *in_chunk = 0;
        };
    for c in text.chars() {
        match keys.key_for(c) {
            Some((code, mods)) => {
                if !insert.is_empty() {
                    steps.push(TypeStep::Insert(std::mem::take(&mut insert)));
                }
                chord(&mod_keys(mods), code, &mut chunk);
                in_chunk += 1;
                if in_chunk == TYPE_CHUNK_CHARS {
                    flush_keys(&mut chunk, &mut in_chunk, &mut steps);
                }
            }
            None => {
                flush_keys(&mut chunk, &mut in_chunk, &mut steps);
                insert.push(c);
            }
        }
    }
    flush_keys(&mut chunk, &mut in_chunk, &mut steps);
    if !insert.is_empty() {
        steps.push(TypeStep::Insert(insert));
    }
    steps
}

/// Table-driven layouts for the tests (and the Linux `XkbLookup` check).
#[cfg(test)]
pub(crate) mod fakes {
    use super::*;
    use std::collections::HashMap;

    pub struct Table(pub HashMap<char, (u32, Mods)>);

    impl KeyLookup for Table {
        fn key_for(&self, c: char) -> Option<(u32, Mods)> {
            self.0.get(&c).copied()
        }
        fn key_named(&self, name: &str) -> Option<u32> {
            named_key(name)
        }
    }

    const NO: Mods = Mods {
        shift: false,
        altgr: false,
    };
    const SHIFT: Mods = Mods {
        shift: true,
        altgr: false,
    };

    /// Rows of the US layout: (first evdev code, unshifted, shifted).
    const QWERTY_ROWS: &[(u32, &str, &str)] = &[
        (2, "1234567890-=", "!@#$%^&*()_+"),
        (16, "qwertyuiop[]", "QWERTYUIOP{}"),
        (30, "asdfghjkl;'", "ASDFGHJKL:\""),
        (44, "zxcvbnm,./", "ZXCVBNM<>?"),
    ];
    /// Rows of the French layout (letters that moved, digits on shift).
    const AZERTY_ROWS: &[(u32, &str, &str)] = &[
        (2, "&é\"'(-è_çà)=", "1234567890°+"),
        (16, "azertyuiop^$", "AZERTYUIOP¨£"),
        (30, "qsdfghjklm", "QSDFGHJKLM"),
        (44, "wxcvbn,;:!", "WXCVBN?./§"),
    ];

    fn table(rows: &[(u32, &str, &str)]) -> Table {
        let mut m = HashMap::new();
        for (first, plain, shifted) in rows {
            for (i, c) in plain.chars().enumerate() {
                m.insert(c, (first + i as u32, NO));
            }
            for (i, c) in shifted.chars().enumerate() {
                m.entry(c).or_insert((first + i as u32, SHIFT));
            }
        }
        m.insert(' ', (57, NO));
        Table(m)
    }

    pub fn qwerty() -> Table {
        table(QWERTY_ROWS)
    }
    pub fn azerty() -> Table {
        table(AZERTY_ROWS)
    }
}

#[cfg(test)]
mod tests {
    use super::fakes::{azerty, qwerty};
    use super::*;

    fn codes(plan: &KeyPlan) -> Vec<KeyEvent> {
        plan.0.clone()
    }

    #[test]
    fn an_app_shortcut_is_ctrl_or_alt_and_one_letter_or_digit() {
        let q = qwerty();
        let s = q.key_for('s').unwrap().0;
        assert_eq!(
            codes(&shortcut_plan("Ctrl+S", &q).unwrap()),
            vec![
                KeyEvent::Down(KEY_LEFTCTRL),
                KeyEvent::Down(s),
                KeyEvent::Up(s),
                KeyEvent::Up(KEY_LEFTCTRL),
            ]
        );
        let n = q.key_for('n').unwrap().0;
        assert_eq!(
            codes(&shortcut_plan("ctrl+shift+n", &q).unwrap()),
            vec![
                KeyEvent::Down(KEY_LEFTCTRL),
                KeyEvent::Down(KEY_LEFTSHIFT),
                KeyEvent::Down(n),
                KeyEvent::Up(n),
                KeyEvent::Up(KEY_LEFTSHIFT),
                KeyEvent::Up(KEY_LEFTCTRL),
            ]
        );
        assert!(shortcut_plan("Alt+1", &q).is_ok());
        // On AZERTY the letters move with the layout.
        let a = azerty();
        let az_s = a.key_for('s').unwrap().0;
        assert_eq!(
            codes(&shortcut_plan("Ctrl+S", &a).unwrap())[1],
            KeyEvent::Down(az_s)
        );
        for bad in [
            "S",
            "Shift+S",
            "Ctrl+Alt+Delete",
            "Ctrl+Alt+T",
            "Ctrl+F4",
            "Ctrl+Ctrl+S",
            "Super+S",
            "Ctrl+",
            "Ctrl+Enter",
            "",
        ] {
            assert_eq!(
                shortcut_plan(bad, &q),
                Err(HelperError::Failed(CANT_PRESS.into())),
                "{bad}"
            );
        }
    }

    /// A layout with Cyrillic letters only, in the Russian layout's places.
    fn russian() -> fakes::Table {
        let rows: &[(u32, &str)] = &[
            (2, "1234567890-="),
            (16, "йцукенгшщзхъ"),
            (30, "фывапролджэ"),
            (44, "ячсмитьбю."),
        ];
        let mut t = std::collections::HashMap::new();
        for (first, row) in rows {
            for (i, c) in row.chars().enumerate() {
                t.insert(c, (first + i as u32, Mods::default()));
            }
        }
        fakes::Table(t)
    }

    #[test]
    fn a_digit_that_needs_shift_is_pressed_where_the_us_layout_has_it() {
        let a = azerty();
        // AZERTY makes `1` with Shift on key 2: Alt+1 is Alt and key 2.
        assert_eq!(
            codes(&shortcut_plan("Alt+1", &a).unwrap()),
            vec![
                KeyEvent::Down(KEY_LEFTALT),
                KeyEvent::Down(2),
                KeyEvent::Up(2),
                KeyEvent::Up(KEY_LEFTALT),
            ]
        );
        assert_eq!(
            codes(&shortcut_plan("Ctrl+0", &a).unwrap())[1],
            KeyEvent::Down(11)
        );
        // A letter the layout has plainly stays where the layout has it.
        assert_eq!(
            codes(&shortcut_plan("Ctrl+A", &a).unwrap())[1],
            KeyEvent::Down(16)
        );
        // Only ASCII letters and digits: nothing else gets a position.
        assert!(shortcut_plan("Ctrl+é", &a).is_err());
    }

    #[test]
    fn a_layout_with_no_latin_letters_still_plans_its_shortcuts() {
        let r = russian();
        assert_eq!(
            codes(&shortcut_plan("ctrl+c", &r).unwrap()),
            vec![
                KeyEvent::Down(KEY_LEFTCTRL),
                KeyEvent::Down(46),
                KeyEvent::Up(46),
                KeyEvent::Up(KEY_LEFTCTRL),
            ]
        );
        assert_eq!(
            codes(&shortcut_plan("Ctrl+Shift+N", &r).unwrap())[2],
            KeyEvent::Down(49)
        );
        // The allowed combos work too, on every key they name.
        for combo in ALLOWED_KEYS {
            key_plan(combo, &r).unwrap_or_else(|e| panic!("{combo}: {e}"));
        }
        assert_eq!(
            codes(&key_plan("cmd+c", &r).unwrap())[1],
            KeyEvent::Down(46)
        );
    }

    #[test]
    fn the_us_positions_are_evdevs() {
        for (c, code) in [
            ('1', 2),
            ('0', 11),
            ('q', 16),
            ('p', 25),
            ('a', 30),
            ('l', 38),
            ('z', 44),
            ('m', 50),
            ('S', 31),
        ] {
            assert_eq!(us_position(c), Some(code), "{c}");
        }
        assert_eq!(us_position('é'), None);
        assert_eq!(us_position('-'), None);
    }

    #[test]
    fn cmd_c_is_ctrl_c() {
        let q = qwerty();
        let c = q.key_for('c').unwrap().0;
        assert_eq!(
            codes(&key_plan("cmd+c", &q).unwrap()),
            vec![
                KeyEvent::Down(KEY_LEFTCTRL),
                KeyEvent::Down(c),
                KeyEvent::Up(c),
                KeyEvent::Up(KEY_LEFTCTRL)
            ]
        );
        assert_eq!(
            codes(&key_plan("shift+tab", &q).unwrap()),
            vec![
                KeyEvent::Down(KEY_LEFTSHIFT),
                KeyEvent::Down(15),
                KeyEvent::Up(15),
                KeyEvent::Up(KEY_LEFTSHIFT)
            ]
        );
        assert_eq!(
            codes(&key_plan("enter", &q).unwrap()),
            vec![KeyEvent::Down(28), KeyEvent::Up(28)]
        );
    }

    #[test]
    fn azerty_a_is_a_different_keycode_from_qwerty_a() {
        let (q, a) = (qwerty(), azerty());
        assert_ne!(q.key_for('a').unwrap().0, a.key_for('a').unwrap().0);
        assert_eq!(q.key_for('a').unwrap().0, 30);
        assert_eq!(a.key_for('a').unwrap().0, 16);
        // Ctrl+A follows the letter, not the position.
        let plan = key_plan("cmd+a", &a).unwrap();
        assert_eq!(plan.0[1], KeyEvent::Down(16));
        // On AZERTY a digit needs Shift.
        assert_eq!(
            a.key_for('1').unwrap().1,
            Mods {
                shift: true,
                altgr: false
            }
        );
    }

    #[test]
    fn unknown_combo_is_refused() {
        let q = qwerty();
        for combo in ["cmd+q", "alt+f4", "ctrl+c", "f5", "", "cmd+", "super+l"] {
            let e = key_plan(combo, &q).unwrap_err();
            assert_eq!(e, HelperError::Failed(CANT_PRESS.into()), "{combo}");
        }
    }

    #[test]
    fn every_allowed_combo_has_a_plan_on_both_layouts() {
        for layout in [qwerty(), azerty()] {
            for combo in ALLOWED_KEYS {
                let plan = key_plan(combo, &layout).unwrap_or_else(|e| panic!("{combo}: {e}"));
                let downs = plan
                    .0
                    .iter()
                    .filter(|e| matches!(e, KeyEvent::Down(_)))
                    .count();
                let ups = plan
                    .0
                    .iter()
                    .filter(|e| matches!(e, KeyEvent::Up(_)))
                    .count();
                assert_eq!(downs, ups, "{combo} leaves a key down");
            }
        }
    }

    #[test]
    fn tamil_becomes_an_insert_step() {
        let q = qwerty();
        let steps = type_plan("ab தமிழ் cd", &q);
        assert_eq!(steps.len(), 3, "{steps:?}");
        assert!(matches!(&steps[0], TypeStep::Keys(_)));
        assert_eq!(steps[1], TypeStep::Insert("தமிழ்".into()));
        assert!(matches!(&steps[2], TypeStep::Keys(_)));
        // The space between the words is a key; only Tamil is inserted.
        let only = type_plan("தமிழ்", &q);
        assert_eq!(only, vec![TypeStep::Insert("தமிழ்".into())]);
    }

    #[test]
    fn latin_text_is_keys_in_chunks() {
        let q = qwerty();
        let text = "a".repeat(45);
        let steps = type_plan(&text, &q);
        assert_eq!(steps.len(), 3);
        let sizes: Vec<usize> = steps
            .iter()
            .map(|s| match s {
                TypeStep::Keys(p) => p.0.len() / 2,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(sizes, vec![20, 20, 5]);
        // A capital is Shift down, key, key up, Shift up.
        let steps = type_plan("A", &q);
        let TypeStep::Keys(p) = &steps[0] else {
            panic!()
        };
        assert_eq!(
            p.0,
            vec![
                KeyEvent::Down(KEY_LEFTSHIFT),
                KeyEvent::Down(30),
                KeyEvent::Up(30),
                KeyEvent::Up(KEY_LEFTSHIFT)
            ]
        );
        assert!(type_plan("", &q).is_empty());
    }
}
