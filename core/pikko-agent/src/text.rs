//! Cleaning text from outside before it is shown in a terminal.

/// Removes terminal control sequences and control characters. Tabs are kept,
/// and newlines too when `keep_newlines` is set.
pub fn strip_control(text: &str, keep_newlines: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.peek().copied() {
                // CSI: ESC [ parameters, then a final byte in @..~
                Some('[') => {
                    chars.next();
                    for n in chars.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&n) {
                            break;
                        }
                    }
                }
                // OSC: ESC ] ... ended by BEL or ESC \
                Some(']') => {
                    chars.next();
                    while let Some(n) = chars.next() {
                        if n == '\u{7}' {
                            break;
                        }
                        if n == '\u{1b}' {
                            chars.next();
                            break;
                        }
                    }
                }
                // Any other escape: intermediate characters (space to /), then
                // one final character. `ESC ( B` is one of these.
                Some(_) => {
                    for n in chars.by_ref() {
                        if !('\u{20}'..='\u{2f}').contains(&n) {
                            break;
                        }
                    }
                }
                None => {}
            },
            '\t' => out.push('\t'),
            '\n' if keep_newlines => out.push('\n'),
            '\n' | '\r' => out.push(' '),
            c if c.is_control() => {} // other C0, DEL and C1
            c => out.push(c),
        }
    }
    out
}

/// Writes a file atomically: a temporary file in the same folder, flushed to
/// disk, then renamed over the target. A crash leaves the old file or the new
/// one, never half of one.
pub fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    let tmp = path.with_file_name(name);
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

/// Control characters and the bidi controls that can reorder text. U+200C and
/// U+200D are kept: Tamil and Hindi need them. The same rule as `clean_label`
/// in the desktop's syscore.
fn is_stripped(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
                | '\u{061C}' | '\u{2028}' | '\u{2029}'
        )
}

/// True when `raw` holds a control or bidi-control character.
pub fn has_stripped(raw: &str) -> bool {
    raw.chars().any(is_stripped)
}

/// Drops control and bidi-control characters, then keeps at most `max_chars`
/// characters (no ellipsis).
pub fn clean_plain(raw: &str, max_chars: usize) -> String {
    raw.chars()
        .filter(|c| !is_stripped(*c))
        .take(max_chars)
        .collect()
}
