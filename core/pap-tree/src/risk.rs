//! Plutos's own reading of how risky a named action is, from its words.
//! agentd judges with it and the helper checks again with it just before
//! the app is asked, so both read the same words the same way.

use std::sync::LazyLock;

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::risk_words::{
    ALONE, COUNTERS, EXCEPT, FIRST, PHRASES, SPACED, UNITS, UNSPACED, WHOLE, Words, ZH_NOUNS,
};
use crate::{Node, Risk, Role};

/// Words that spend money.
const SPEND: &[&str] = &["buy", "pay", "order", "transfer", "purchase", "checkout"];
/// Words that delete.
const DELETE: &[&str] = &[
    "delete",
    "remove",
    "erase",
    "format",
    "uninstall",
    "discard",
    "trash",
];
/// Words that send something to someone, or make it public.
const SEND: &[&str] = &[
    "send", "post", "publish", "confirm", "submit", "accept", "agree", "reply", "forward", "share",
    "upload", "invite",
];

/// Plutos's own reading of how risky an action is, from its words: the
/// verb's id, its label and the node's name, whatever the app says. The
/// highest it finds wins; none found is read.
///
/// Words are whole words, in any case: anything but a letter or digit
/// splits them (`mail.send`, `place_order`), and so does a capital after a
/// small letter (`sendNow`) or a capital that starts a word after capitals
/// (`HTTPSend`). "Sender" is not "send".
///
/// Each text is read as the wire carries it ([`wire_text`]), so agentd, which
/// reads strings off the wire, and the helper, which holds the apps' own,
/// read the same words. Invisible characters are read as [`readings`] says.
///
/// Words in other languages count too ([`risk_in_other_languages`]).
pub fn plutos_risk(verb_id: &str, label: &str, name: &str) -> Risk {
    let mut risk = Risk::Read;
    for text in [verb_id, label, name] {
        for text in readings(wire_text(text)) {
            risk = risk.max(reading(&text, true));
            for w in words(&text, false) {
                let found = if SPEND.contains(&w.as_str()) {
                    Risk::Spend
                } else if DELETE.contains(&w.as_str()) {
                    Risk::Delete
                } else if SEND.contains(&w.as_str()) {
                    Risk::Send
                } else {
                    continue;
                };
                risk = risk.max(found);
            }
        }
    }
    risk
}

/// How risky `text`, a button's label, is from its words in the languages
/// of `risk_words.rs` (not English). The highest wins; none is read.
///
/// - Where a language puts spaces between words, a listed word or phrase
///   counts anywhere in the label, as English's do. Nothing around it (a
///   price, a count, an icon) can hide it.
/// - In Chinese, Japanese and Thai, a verb counts at its place in a run of
///   that script (anything else ends a run: a space, a digit, a bracket, a
///   Latin word): last in Japanese ("ファイルを削除"), first in Thai
///   ("ลบไฟล์"), first or last in Chinese ("删除文件", "从分组中移除").
///   In Korean, the last word of each stretch between numbers ("그룹
///   삭제하기"). Never in the middle, where it is part of a noun ("注文履歴").
/// - The few harmless shapes are listed: "not" or "already" before a
///   Chinese or Japanese verb, Chinese nouns after one ("支付方式"), Thai
///   "export", Korean nouns that need an ending to be verbs, and a few
///   words that count only alone or first.
pub fn risk_in_other_languages(text: &str) -> Risk {
    readings(text)
        .iter()
        .map(|t| reading(t, true))
        .max()
        .unwrap_or(Risk::Read)
}

/// As [`risk_in_other_languages`] for text that isn't one button's label,
/// such as a window title: only the words of languages with spaces count.
pub fn risk_in_spaced_languages(text: &str) -> Risk {
    readings(text)
        .iter()
        .map(|t| reading(t, false))
        .max()
        .unwrap_or(Risk::Read)
}

/// The ways `text` can be read once its invisible characters are dealt
/// with, in NFKC (full-width letters and digits, half-width kana and
/// ligatures as their plain forms):
///
/// - Characters that join, hyphenate or mark a byte order never split a
///   word ("Con\u{AD}firm" is "Confirm"): they are removed.
/// - A zero-width space, a zero-width non-joiner (Persian's half space) and
///   the direction marks can stand inside a word or between two: the text
///   is read both ways, joined and split, and a caller takes the higher.
///
/// So an invisible character never hides a word, whichever it is.
pub fn readings(text: &str) -> Vec<String> {
    let kept: String = text.chars().filter(|c| !invisible(*c)).collect();
    let joined: String = kept.chars().filter(|c| !maybe_break(*c)).nfkc().collect();
    if !kept.contains(maybe_break) {
        return vec![joined];
    }
    let split: String = kept
        .chars()
        .map(|c| if maybe_break(c) { ' ' } else { c })
        .nfkc()
        .collect();
    vec![joined, split]
}

/// Characters that never show and never split a word: the soft hyphen,
/// joiners, the byte-order mark, variation selectors, fillers and tags.
fn invisible(c: char) -> bool {
    matches!(c,
        '\u{ad}'
        | '\u{34f}'
        | '\u{115f}'
        | '\u{1160}'
        | '\u{17b4}'
        | '\u{17b5}'
        | '\u{180b}'..='\u{180f}'
        | '\u{200d}'
        | '\u{2060}'..='\u{2065}'
        | '\u{206a}'..='\u{206f}'
        | '\u{3164}'
        | '\u{fe00}'..='\u{fe0f}'
        | '\u{feff}'
        | '\u{ffa0}'
        | '\u{fff9}'..='\u{fffb}'
        | '\u{e0000}'..='\u{e0fff}')
}

/// Invisible characters that may or may not split a word.
fn maybe_break(c: char) -> bool {
    matches!(c,
        '\u{61c}'
        | '\u{200b}'
        | '\u{200c}'
        | '\u{200e}'
        | '\u{200f}'
        | '\u{202a}'..='\u{202e}'
        | '\u{2066}'..='\u{2069}')
}

/// One reading of `text` (already through [`readings`]).
fn reading(text: &str, label: bool) -> Risk {
    let found = |lists: &[(String, Risk)], has: &dyn Fn(&str) -> bool| {
        lists
            .iter()
            .filter(|(w, _)| has(w))
            .map(|(_, r)| *r)
            .max()
            .unwrap_or(Risk::Read)
    };
    let l = &*LISTS;
    let toks = tokens(text);
    let named: Vec<&str> = toks
        .iter()
        .filter(|t| !t.number)
        .map(|t| t.text.as_str())
        .collect();
    // Every word between spaces, so a phrase is found whole; a stem ends
    // without one.
    let spaced = format!(" {} ", named.join(" "));
    let risk = found(&l.spaced, &|w| spaced.contains(w));
    if !label {
        return risk;
    }
    let runs = runs(text, &l.counters);
    let unspaced = |(lang, w, _, _): &(&str, String, bool, Risk)| {
        runs.iter().map(String::as_str).any(|run| match *lang {
            "ja" => at_end(strip_endings(run), w) || at_end(run, w),
            "zh" => {
                let s = run.strip_prefix('要').unwrap_or(run);
                s.strip_prefix(w.as_str())
                    .is_some_and(|rest| !l.zh_nouns.iter().any(|n| rest == n))
                    || at_end(strip_endings(run), w)
            }
            _ => {
                let mut s = run.to_string();
                for x in &l.except {
                    s = s.replace(x.as_str(), " ");
                }
                s.trim_start().starts_with(w.as_str())
            }
        })
    };
    let stretches = korean_stretches(&toks, &l.counters);
    let korean = |(_, w, needs_ending, _): &(&str, String, bool, Risk)| {
        stretches.iter().any(|words| {
            let last = words.last().map(String::as_str).unwrap_or("");
            let stem = strip_endings(last);
            let all = words.join(" ");
            last == w.as_str()
                || (stem == w.as_str() && (stem != last || !*needs_ending))
                // "휴지통으로 이동" after an object, or with an ending.
                || (w.contains(' ')
                    && (all.ends_with(w.as_str()) || strip_endings(&all).ends_with(w.as_str())))
        })
    };
    let unspaced_risk = l
        .unspaced
        .iter()
        .filter(|e| if e.0 == "ko" { korean(e) } else { unspaced(e) })
        .map(|(_, _, _, r)| *r)
        .max()
        .unwrap_or(Risk::Read);
    // The words that count only alone or first are read without the
    // amounts beside them ("Payer 20,00 €", "Thanh toán 49.000 VND").
    let core = core(&toks, &l.units, &l.counters);
    let whole = core.join(" ");
    let all = named.join(" ");
    risk.max(unspaced_risk)
        .max(found(&l.whole, &|w| whole == w))
        .max(found(&l.phrases, &|w| all.contains(w)))
        .max(found(&l.first, &|w| core.first().is_some_and(|f| f == w)))
        .max(found(&l.alone, &|w| core.len() == 1 && core[0] == w))
}

/// Whether `s` ends with `w`, not right after "not", "un-" or "already"
/// ("未承認", "已发送").
fn at_end(s: &str, w: &str) -> bool {
    s.strip_suffix(w)
        .is_some_and(|before| !before.ends_with(NOT))
}

/// A word of a text: its letters (or its digits), folded.
struct Token {
    text: String,
    /// All digits, of any script.
    number: bool,
    /// Written right after a number, with nothing between ("12件", "000원").
    after_number: bool,
}

/// `text`'s words, folded, apart at anything but a letter, a combining
/// mark or a digit, and where letters and digits meet ("12件", "x2").
/// Unlike [`words`], never at a capital: "MwSt" is one word.
fn tokens(text: &str) -> Vec<Token> {
    let mut out: Vec<Token> = Vec::new();
    let mut word = String::new();
    let mut number = false;
    // The current word started right after another, with nothing between.
    let mut glued = false;
    fn push(out: &mut Vec<Token>, word: &mut String, number: bool, glued: bool) {
        if !word.is_empty() {
            let after_number = glued && out.last().is_some_and(|t| t.number);
            out.push(Token {
                text: fold(&std::mem::take(word)),
                number,
                after_number,
            });
        }
    }
    for c in text.chars() {
        let mark = is_combining_mark(c);
        if !(c.is_alphanumeric() || mark) {
            push(&mut out, &mut word, number, glued);
            glued = false;
            continue;
        }
        if !word.is_empty() && !mark && c.is_numeric() != number {
            push(&mut out, &mut word, number, glued);
            glued = true;
        }
        if word.is_empty() {
            number = c.is_numeric();
        }
        word.push(c);
    }
    push(&mut out, &mut word, number, glued);
    out
}

/// The runs of Chinese, Japanese or Thai script in `text`, folded. A run
/// written right after a number loses its counter ("3件を削除").
fn runs(text: &str, counters: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut run = String::new();
    let mut after_number = false;
    let mut prev_number = false;
    for c in text.chars() {
        if unspaced_script(c) && !c.is_numeric() {
            if run.is_empty() {
                after_number = prev_number;
            }
            run.push(c);
        } else if !run.is_empty() {
            out.push(without_counter(fold(&run), after_number, counters));
            run.clear();
        }
        prev_number = c.is_numeric();
    }
    if !run.is_empty() {
        out.push(without_counter(fold(&run), after_number, counters));
    }
    out
}

/// The Korean words of each stretch between numbers ("구매 12,000원" is
/// "구매", then "원"), counters written onto a number aside.
fn korean_stretches(toks: &[Token], counters: &[String]) -> Vec<Vec<String>> {
    let mut out = vec![Vec::new()];
    for t in toks {
        if t.number {
            out.push(Vec::new());
            continue;
        }
        let w = without_counter(t.text.clone(), t.after_number, counters);
        if w.chars().any(hangul) {
            out.last_mut().expect("never empty").push(w);
        }
    }
    out
}

/// `w` without a counter at its start when it is written right after a
/// number ("件を削除", "개삭제").
fn without_counter(w: String, after_number: bool, counters: &[String]) -> String {
    if !after_number {
        return w;
    }
    match counters.iter().find_map(|c| w.strip_prefix(c.as_str())) {
        Some(rest) => rest.to_string(),
        None => w,
    }
}

/// The label's words without its numbers, the units and currencies right
/// next to them ("EUR 49,99", "9,99 € pro Monat", "3 Artikel"), counters
/// written onto them ("12件"), and a menu key at the end ("Payer (P)").
fn core(toks: &[Token], units: &[String], counters: &[String]) -> Vec<String> {
    let unit = |t: &Token| !t.number && units.contains(&t.text);
    let mut keep: Vec<bool> = toks.iter().map(|t| !t.number).collect();
    for (i, t) in toks.iter().enumerate() {
        if !t.number {
            continue;
        }
        let mut j = i;
        while j > 0 && unit(&toks[j - 1]) {
            j -= 1;
            keep[j] = false;
        }
        let mut j = i + 1;
        while j < toks.len() && unit(&toks[j]) {
            keep[j] = false;
            j += 1;
        }
    }
    let mut out: Vec<String> = toks
        .iter()
        .zip(keep)
        .filter(|(_, k)| *k)
        .map(|(t, _)| without_counter(t.text.clone(), t.after_number, counters))
        .filter(|w| !w.is_empty())
        .collect();
    if out.len() > 1 && out.last().is_some_and(|w| w.len() == 1 && w.is_ascii()) {
        out.pop();
    }
    out
}

/// "Not", "un-", "already" and "no" before a Chinese or Japanese verb.
const NOT: [char; 6] = ['不', '未', '已', '非', '没', '沒'];

/// A letter of a script written without spaces between words.
fn unspaced_script(c: char) -> bool {
    matches!(c,
        '\u{0e00}'..='\u{0eff}'
        | '\u{3005}'
        | '\u{3040}'..='\u{30fa}'
        | '\u{30fc}'..='\u{30ff}'
        | '\u{3400}'..='\u{4dbf}'
        | '\u{4e00}'..='\u{9fff}'
        | '\u{f900}'..='\u{faff}')
}

/// A Korean letter.
fn hangul(c: char) -> bool {
    matches!(c, '\u{ac00}'..='\u{d7af}' | '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}')
}

/// `label` without the Japanese and Korean endings that make a verb polite
/// or a question ("削除しますか", "삭제하시겠습니까"). Endings that say it
/// is done or under way ("削除しました") stay: then it isn't a button.
fn strip_endings(label: &str) -> &str {
    const ENDINGS: [&str; 12] = [
        "吗",
        "してください",
        "しますか",
        "します",
        "する",
        "하시겠습니까",
        "할까요",
        "합니다",
        "하세요",
        "하기",
        "해요",
        "해",
    ];
    ENDINGS
        .iter()
        .find_map(|e| label.strip_suffix(e))
        .unwrap_or(label)
}

/// The words of `risk_words.rs`, folded as the text is.
struct Lists {
    /// " word " (or " stem" for a stem).
    spaced: Vec<(String, Risk)>,
    /// Whole labels only.
    whole: Vec<(String, Risk)>,
    /// The unspaced languages' verbs: (language, verb, needs an ending
    /// (Korean "주문+"), risk).
    unspaced: Vec<(&'static str, String, bool, Risk)>,
    phrases: Vec<(String, Risk)>,
    first: Vec<(String, Risk)>,
    alone: Vec<(String, Risk)>,
    units: Vec<String>,
    counters: Vec<String>,
    zh_nouns: Vec<String>,
    except: Vec<String>,
}

static LISTS: LazyLock<Lists> = LazyLock::new(|| {
    fn list<'a>(all: impl IntoIterator<Item = &'a Words>) -> Vec<(String, Risk)> {
        all.into_iter()
            .flat_map(|of| of.iter().zip([Risk::Spend, Risk::Delete, Risk::Send]))
            .flat_map(|(words, risk)| words.split('|').map(move |w| (fold(w), risk)))
            .filter(|(w, _)| !w.is_empty())
            .collect()
    }
    fn plain(words: &str) -> Vec<String> {
        words
            .split('|')
            .map(fold)
            .filter(|w| !w.is_empty())
            .collect()
    }
    let mut spaced = list(SPACED.iter().map(|(_, w)| w));
    for (w, _) in &mut spaced {
        *w = match w.strip_suffix('*') {
            Some(stem) => format!(" {stem}"),
            None => format!(" {w} "),
        };
    }
    let mut unspaced = Vec::new();
    for (lang, of) in UNSPACED {
        for (w, risk) in list([of]) {
            let (w, needs_ending) = match w.strip_suffix('+') {
                Some(stem) => (stem.to_string(), true),
                None => (w, false),
            };
            unspaced.push((*lang, w, needs_ending, risk));
        }
    }
    Lists {
        spaced,
        whole: list([&WHOLE]),
        unspaced,
        phrases: list([&PHRASES]),
        first: list([&FIRST]),
        alone: list([&ALONE]),
        units: plain(UNITS),
        counters: plain(COUNTERS),
        zh_nouns: plain(ZH_NOUNS),
        except: plain(EXCEPT),
    }
});

/// Every word the lists hold, alone (each word of a phrase, each stem), for
/// tests: no unit may be one of them.
#[doc(hidden)]
pub fn risky_list_words() -> Vec<String> {
    let l = &*LISTS;
    l.spaced
        .iter()
        .chain(&l.whole)
        .chain(&l.phrases)
        .chain(&l.first)
        .chain(&l.alone)
        .map(|(w, _)| w.clone())
        .chain(l.unspaced.iter().map(|(_, w, _, _)| w.clone()))
        .flat_map(|w| {
            w.split(' ')
                .filter(|p| !p.is_empty())
                .map(String::from)
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The units, currencies and counters (folded), for tests.
#[doc(hidden)]
pub fn amount_words() -> Vec<String> {
    let l = &*LISTS;
    l.units.iter().chain(&l.counters).cloned().collect()
}

/// Small letters, in NFKC with accents joined to them (some apps write
/// Vietnamese with the tone mark apart), and one i for Turkish's two, so
/// "SATIN AL" and "Satın al" are the same.
fn fold(s: &str) -> String {
    s.to_lowercase()
        .nfkc()
        .filter(|c| *c != '\u{307}')
        .map(|c| if c == 'ı' { 'i' } else { c })
        .collect()
}

/// `s` as the wire carries it: at most [`pap_schema::MAX_STRING_BYTES`],
/// cut at a character boundary (as the string table cuts every string).
pub fn wire_text(s: &str) -> &str {
    let max = pap_schema::MAX_STRING_BYTES;
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// The node name [`plutos_risk`] reads for an action on the last node of
/// `path` (the desktop tree, root first): that node's own name, but never a
/// window's. A window under the desktop is named by its title, which the
/// compositor gives and which names the whole window (often a document),
/// so it says nothing about one action. agentd and the helper both judge
/// with this rule, on the tree the model saw, so they read the same words.
pub fn risk_name<'a>(path: &[&'a Node]) -> &'a str {
    match path {
        [_, w] if w.role == Role::Window => "",
        [.., n] => n.name.as_str(),
        [] => "",
    }
}

// ---- a page that isn't Plutos's (Task 44f) ------------------------------------

/// What opens one of Plutos's marks in a node's description (Task 44e).
/// A page can't write it: every string read from a page is scrubbed of it.
pub const MARK_OPEN: char = '\u{27e6}';
/// What closes a mark.
pub const MARK_CLOSE: char = '\u{27e7}';

/// What Plutos said about a node of an outside page, in the marks at the
/// front of its description (Task 44e's `outside.ts`). Every mark only
/// ever adds a reason to ask, so one written by anybody else (on a route
/// that doesn't scrub them) can't make anything ask less.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageMarks {
    /// "the screen shows: WORDS": the words a person sees on it, when its
    /// name says something else.
    pub screen_shows: Option<String>,
    /// "not shown on screen": the control shows no words; its name is a
    /// label for screen readers.
    pub not_shown: bool,
    /// "shape: submit|search|link": what it does, whatever it says.
    pub shape: Option<String>,
    /// "risk at least: RISK": the page's own word and the shape, a floor.
    /// A risk word Plutos doesn't know reads as send.
    pub floor: Risk,
    /// "goes to: SITE" (Task 44c: a link's or a form's site, never its
    /// path; the helper keeps the whole address), or 44e's "form sends to:
    /// URL": where it goes, as written.
    pub goes_to: Option<String>,
    /// "link to this site", "link to another site", "form to this site",
    /// "form to another site" (Task 44c), and "… to something that isn't a
    /// website": what it is ("link" or "form") and whether it leaves the
    /// page's site.
    pub leads: Option<(String, bool)>,
}

impl PageMarks {
    /// True when the description held any mark.
    pub fn any(&self) -> bool {
        self.screen_shows.is_some()
            || self.not_shown
            || self.shape.is_some()
            || self.floor > Risk::Read
            || self.goes_to.is_some()
            || self.leads.is_some()
    }
}

/// The marks in `description` (see [`PageMarks`]).
pub fn page_marks(description: &str) -> PageMarks {
    let mut out = PageMarks {
        screen_shows: None,
        not_shown: false,
        shape: None,
        floor: Risk::Read,
        goes_to: None,
        leads: None,
    };
    let mut rest = description;
    while let Some(at) = rest.find(MARK_OPEN) {
        let inside = &rest[at + MARK_OPEN.len_utf8()..];
        let Some(end) = inside.find(MARK_CLOSE) else {
            break;
        };
        // A mark ends at its own close: one opened inside it starts again.
        let mark = match inside[..end].rfind(MARK_OPEN) {
            Some(i) => &inside[i + MARK_OPEN.len_utf8()..end],
            None => &inside[..end],
        };
        rest = &inside[end + MARK_CLOSE.len_utf8()..];
        if let Some(words) = mark.strip_prefix("the screen shows: ") {
            let words = match out.screen_shows.take() {
                Some(before) => format!("{before} {words}"),
                None => words.to_string(),
            };
            out.screen_shows = Some(words);
        } else if mark == "not shown on screen" {
            out.not_shown = true;
        } else if let Some(shape) = mark.strip_prefix("shape: ") {
            let shape = shape.trim().to_lowercase();
            // Submit wins over anything else said.
            if out.shape.as_deref() != Some("submit") {
                out.shape = Some(shape);
            }
        } else if let Some(to) = mark
            .strip_prefix("goes to: ")
            .or_else(|| mark.strip_prefix("form sends to: "))
        {
            out.goes_to = Some(to.trim().to_string());
        } else if let Some((what, place)) = mark.split_once(" to ")
            && matches!(what, "link" | "form")
            && matches!(
                place,
                "this site" | "another site" | "something that isn't a website"
            )
        {
            // Mail, a phone number or any other address with no site
            // leaves the page as another site does.
            let elsewhere = place != "this site";
            // Once said to leave the site, it leaves it.
            let before = out.leads.as_ref().is_some_and(|(_, e)| *e);
            out.leads = Some((what.to_string(), elsewhere || before));
            // A form that sends to another site sends what it holds there.
            if what == "form" && elsewhere {
                out.floor = out.floor.max(Risk::Send);
            }
        } else if let Some(r) = mark.strip_prefix("risk at least: ") {
            let r = match r.trim().to_lowercase().as_str() {
                "read" => Risk::Read,
                "change" => Risk::Change,
                "send" => Risk::Send,
                "delete" => Risk::Delete,
                "spend" => Risk::Spend,
                _ => Risk::Send,
            };
            out.floor = out.floor.max(r);
        }
    }
    out
}

/// The site of the page the last node of `path` (root first) is on: the
/// nearest node with one (Task 44a). None outside a browser's page.
pub fn site_of<'a>(path: &[&'a Node]) -> Option<&'a str> {
    path.iter().rev().find_map(|n| n.site.as_deref())
}

/// Whether `c` is part of a word: a letter or digit of any script, a
/// combining mark (a Tamil or Hindi vowel sign, a virama) or a joiner, so a
/// word is never cut inside a syllable.
pub fn in_word(c: char) -> bool {
    c.is_alphanumeric() || is_combining_mark(c) || matches!(c, '\u{200c}' | '\u{200d}')
}

/// Whether `text` has a word Plutos can read: a letter of any script.
/// Symbols, pictures and digits alone aren't words.
pub fn has_words(text: &str) -> bool {
    readings(text)
        .iter()
        .any(|t| t.chars().any(char::is_alphabetic))
}

/// Plutos's own reading of how risky `verb` (an app verb's id and `label`,
/// or a standard verb) on the last node of `path` is: [`plutos_risk`] on
/// the node's name ([`risk_name`]), and on a node of an outside page also
/// what Plutos said of it there (Task 44f), for any verb but the two
/// scrolls and focus, which change nothing on the page:
///
/// - its marks ([`page_marks`]): their floor, a submit is send whatever it
///   says (a plain search is its own shape), and the words the screen
///   shows are read as its name is;
/// - on a page (a node with a site above it), a control whose name, or the
///   words it shows, have no word Plutos can read, whose name nobody sees,
///   or whose words on screen differ from its name, is send: it asks first
///   and shows its pixels. Typing has its own rule (agentd's);
/// - on a page, a press of a button inside a form whose shape no mark says
///   (the bridge's route) is send (ADR-0044);
/// - on a page, a link that leaves the page's site (to another site, or
///   to an address that isn't a website) is at least change: it takes the
///   tab somewhere else. A link to the page's own site is judged by its
///   words alone, so following one never asks by itself ([`leaves_site`]).
///
/// agentd judges with it, and the helper checks again with it on the tree
/// that was judged, so both read the same marks.
pub fn node_risk(verb: &str, label: &str, path: &[&Node]) -> Risk {
    let risk = plutos_risk(verb, label, risk_name(path));
    let Some(n) = path.last() else {
        return risk;
    };
    if matches!(verb, "scroll_into_view" | "scroll_by" | "focus") {
        return risk;
    }
    let marks = page_marks(&n.description);
    let on_page = site_of(path).is_some();
    if !marks.any() && !on_page {
        return risk;
    }
    let mut risk = risk.max(marks.floor);
    if marks.shape.as_deref() == Some("submit") {
        risk = risk.max(Risk::Send);
    }
    if let Some(words) = &marks.screen_shows {
        risk = risk.max(plutos_risk("", "", words));
    }
    // Either its name or the words it shows without words: a mark can
    // only add a reason to ask, never take the name's away.
    let unreadable = marks.not_shown
        || !has_words(&n.name)
        || marks.screen_shows.as_deref().is_some_and(|w| !has_words(w));
    // Words on screen other than its name: it can't be judged by either
    // alone, so it asks too (with the higher risk of the two, above).
    let two_faced = marks.screen_shows.is_some();
    if on_page && verb != "set_value" && (unreadable || two_faced) && n.role != Role::Window {
        risk = risk.max(Risk::Send);
    }
    // A button pressed on a page inside a form (a form ancestor in the
    // tree, hidden or closed or not) may submit it, so it is a send
    // whatever it says, unless the add-on's route said its shape (a plain
    // search, or `other`). Any other button is judged by its words and
    // shape, as in apps (ADR-0044); an unreadable one asks (above).
    let in_form = path[..path.len() - 1].iter().any(|a| a.role == Role::Form);
    if on_page
        && verb == "press"
        && matches!(n.role, Role::Button | Role::DefaultButton)
        && in_form
        && marks.shape.is_none()
    {
        risk = risk.max(Risk::Send);
    }
    if on_page && leaves_site(n, &marks, site_of(path)) {
        risk = risk.max(Risk::Change);
    }
    risk
}

/// Whether node `n`, with `marks`, on a page of `page` (its site), is a
/// link that leaves that site: the helper's hint says so, or the address
/// it goes to has another site, or none. Only a link: a form's address is
/// judged by its own rule (a form to another site is a send).
pub fn leaves_site(n: &Node, marks: &PageMarks, page: Option<&str>) -> bool {
    if let Some((what, elsewhere)) = &marks.leads {
        return what == "link" && *elsewhere;
    }
    let link = n.role == Role::Link || marks.shape.as_deref() == Some("link");
    link && marks
        .goes_to
        .as_deref()
        .is_some_and(|to| crate::Site::from_url(to).as_ref().map(crate::Site::as_str) != page)
}

/// The site a link on a page goes to, when it leaves the page's site
/// ([`leaves_site`]): `Some(None)` for an address that isn't a website.
/// None for anything that stays, or isn't a link.
pub fn link_destination(n: &Node, page: Option<&str>) -> Option<Option<String>> {
    let marks = page_marks(&n.description);
    if !leaves_site(n, &marks, page) {
        return None;
    }
    Some(
        marks
            .goes_to
            .as_deref()
            .and_then(crate::Site::from_url)
            .map(|s| s.as_str().to_string()),
    )
}

/// `text`'s words, in small letters. With `marks`, a combining mark is part
/// of its word (Hindi and Bengali can't be written without them).
fn words(text: &str, marks: bool) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut word = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if !(c.is_alphanumeric() || marks && is_combining_mark(c)) {
            if !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
            continue;
        }
        if c.is_uppercase() && !word.is_empty() {
            let prev = chars[i - 1];
            let next_small = chars.get(i + 1).is_some_and(|n| n.is_lowercase());
            // sendNow, mail2Send; HTTPSend (the S starts "Send").
            if prev.is_lowercase() || prev.is_numeric() || (prev.is_uppercase() && next_small) {
                out.push(std::mem::take(&mut word));
            }
        }
        word.extend(c.to_lowercase());
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}
