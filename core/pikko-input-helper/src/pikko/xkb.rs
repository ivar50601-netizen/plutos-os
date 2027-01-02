//! The session's real keyboard layout, read with xkbcommon (Linux only).
//! `XkbLookup` answers `KeyLookup` for whatever `XKB_DEFAULT_*` names
//! (`LAYOUT`, `VARIANT` and so on), so AZERTY and the other layouts work. The
//! same compiled keymap is what the virtual keyboard sends to the compositor,
//! so a key code means to the compositor what the plan means by it.

use std::collections::HashMap;

use pikko_agent::computer::HelperError;
use xkbcommon::xkb;

use super::keymap::{KeyLookup, Mods, named_key};

/// evdev codes go to xkb codes with this offset.
const EVDEV_OFFSET: u32 = 8;
/// The highest evdev code looked at: up to KEY_YEN (124), so the extra keys
/// of Japanese and Brazilian boards (KEY_RO, 89, and KEY_YEN) are in:
/// KEY_RO is the only way to type `_` on a Japanese board. Between 89 and 124 the keys
/// make no characters (media, power, editing keys) but the keypad's, which
/// `KEYPAD` skips.
const LAST_EVDEV: u32 = 124;

/// KEY_KPASTERISK, KEY_KP7 to KEY_KPDOT, and the keypad keys past KEY_RO:
/// KEY_KPJPCOMMA (95), KEY_KPENTER (96), KEY_KPSLASH (98), KEY_KPEQUAL (117),
/// KEY_KPPLUSMINUS (118) and KEY_KPCOMMA (121).
const KEYPAD: &[u32] = &[
    55, 71, 72, 73, 74, 75, 76, 77, 78, 79, 80, 81, 82, 83, 95, 96, 98, 117, 118, 121,
];

pub struct XkbLookup {
    chars: HashMap<char, (u32, Mods)>,
    keymap_text: String,
    masks: ModMasks,
}

/// The modifier bits the keymap gives Shift, Control and AltGr.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ModMasks {
    pub shift: u32,
    pub ctrl: u32,
    pub altgr: u32,
}

fn mask_of(keymap: &xkb::Keymap, name: &str) -> u32 {
    let i = keymap.mod_get_index(name);
    if i == xkb::MOD_INVALID { 0 } else { 1u32 << i }
}

fn cost(m: Mods) -> u8 {
    u8::from(m.shift) + u8::from(m.altgr)
}

impl XkbLookup {
    /// From the layout the session is set up with (`XKB_DEFAULT_RULES`,
    /// `_MODEL`, `_LAYOUT`, `_VARIANT`, `_OPTIONS`; xkbcommon reads them).
    pub fn from_env() -> Result<Self, HelperError> {
        Self::new("", "", "", "", None)
    }

    /// Empty names mean the `XKB_DEFAULT_*` value, else the system default.
    pub fn new(
        rules: &str,
        model: &str,
        layout: &str,
        variant: &str,
        options: Option<String>,
    ) -> Result<Self, HelperError> {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let keymap = xkb::Keymap::new_from_names(
            &context,
            rules,
            model,
            layout,
            variant,
            options,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .ok_or_else(|| HelperError::Failed("I can't read the keyboard layout.".into()))?;
        let mut chars: HashMap<char, (u32, Mods)> = HashMap::new();
        for evdev in 1..=LAST_EVDEV {
            // The keypad makes the same characters as the main block, but its
            // keys mean other things with Num Lock off: type with the main block.
            if KEYPAD.contains(&evdev) {
                continue;
            }
            let key = xkb::Keycode::new(evdev + EVDEV_OFFSET);
            let levels = keymap.num_levels_for_key(key, 0);
            for level in 0..levels.min(4) {
                let mods = Mods {
                    shift: level & 1 == 1,
                    altgr: level & 2 == 2,
                };
                for sym in keymap.key_get_syms_by_level(key, 0, level) {
                    let Some(c) = char::from_u32(xkb::keysym_to_utf32(*sym)) else {
                        continue;
                    };
                    if c == '\0' || c.is_control() {
                        continue;
                    }
                    // The plainest way to make a character wins; the lowest key on a tie.
                    match chars.get(&c) {
                        Some((_, have)) if cost(*have) <= cost(mods) => {}
                        _ => {
                            chars.insert(c, (evdev, mods));
                        }
                    }
                }
            }
        }
        let masks = ModMasks {
            shift: mask_of(&keymap, xkb::MOD_NAME_SHIFT),
            ctrl: mask_of(&keymap, xkb::MOD_NAME_CTRL),
            altgr: mask_of(&keymap, xkb::MOD_NAME_ISO_LEVEL3_SHIFT),
        };
        Ok(Self {
            chars,
            keymap_text: keymap.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1),
            masks,
        })
    }

    /// The keymap as text, for the virtual keyboard.
    pub fn keymap_text(&self) -> &str {
        &self.keymap_text
    }

    pub fn masks(&self) -> ModMasks {
        self.masks
    }
}

impl KeyLookup for XkbLookup {
    fn key_for(&self, c: char) -> Option<(u32, Mods)> {
        self.chars.get(&c).copied()
    }
    fn key_named(&self, name: &str) -> Option<u32> {
        named_key(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pikko::keymap::fakes::{azerty, qwerty};

    /// Every character the fixture table has is on the same key, with the same
    /// modifiers, in the real layout (`us` and `fr`).
    fn matches(real: &XkbLookup, table: &dyn KeyLookup, chars: &str) {
        for c in chars.chars() {
            assert_eq!(real.key_for(c), table.key_for(c), "{c:?}");
        }
    }

    #[test]
    fn xkb_lookup_matches_the_fixture_layouts() {
        let us = XkbLookup::new("evdev", "pc105", "us", "", None).unwrap();
        matches(
            &us,
            &qwerty(),
            "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890-=!@#$%^&*()_+[]{};:'\",>./? ",
        );
        // '<' is not compared: a 105-key board has a second key for it (evdev 86), which the lookup may pick.
        let fr = XkbLookup::new("evdev", "pc105", "fr", "", None).unwrap();
        matches(
            &fr,
            &azerty(),
            "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ &é\"'(-è_çà)=,;:!?./§°+$£",
        );
        assert_ne!(us.key_for('a'), fr.key_for('a'), "AZERTY a is not QWERTY a");
        // The same keymap text goes to the compositor, and the masks are real bits.
        assert!(fr.keymap_text().contains("xkb_keymap"));
        assert_eq!(fr.masks().shift, 1);
        assert_eq!(fr.masks().ctrl, 4);
        assert_eq!(us.key_for('é'), None);
        assert!(fr.key_for('é').is_some());
    }

    /// Japanese and Brazilian ABNT2 boards have keys past evdev 88: KEY_RO (89)
    /// is the only way to type `_` on a Japanese one.
    #[test]
    fn the_extra_keys_of_japanese_boards_are_looked_at() {
        let shift = Mods {
            shift: true,
            altgr: false,
        };
        let jp = XkbLookup::new("evdev", "pc105", "jp", "", None).unwrap();
        assert_eq!(jp.key_for('_'), Some((89, shift)));
        // `|` is on KEY_YEN (124) with Shift and, in this layout, on evdev 86 with
        // AltGr: the lowest key wins the tie.
        let altgr = Mods {
            shift: false,
            altgr: true,
        };
        assert_eq!(jp.key_for('|'), Some((86, altgr)));
        // The main block still wins where it has the character.
        assert_eq!(jp.key_for('a').map(|(code, _)| code), Some(30));
        // The keypad's slash and enter are not used.
        let us = XkbLookup::new("evdev", "pc105", "us", "", None).unwrap();
        assert_eq!(us.key_for('/').map(|(code, _)| code), Some(53));
        assert_eq!(us.key_for('='), qwerty().key_for('='));
    }

    #[test]
    fn tamil_is_not_on_a_latin_layout() {
        let us = XkbLookup::new("evdev", "pc105", "us", "", None).unwrap();
        assert_eq!(us.key_for('த'), None);
    }
}
