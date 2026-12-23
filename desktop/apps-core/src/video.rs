//! The Video player's rules: subtitles, remembered places, and words for what can't play.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::files::{display_name, is_hostile};
use crate::viewer::sniff;

/// A subtitle file over this isn't read.
pub const MAX_SUBTITLES: u64 = 4 * 1024 * 1024;
/// The most subtitle files offered for one film.
pub const MAX_TRACKS: usize = 40;
const MAX_LABEL_CHARS: usize = 60;
const MAX_LINE_CHARS: usize = 300;
const MAX_LINES: usize = 6;
const MAX_AT_ONCE: usize = 4;

/// Names and codes (ISO 639-1 and 639-2) as subtitle files use them.
const LANGUAGES: &[(&str, &str)] = &[
    ("Albanian", "sq alb sqi"),
    ("Arabic", "ar ara"),
    ("Basque", "eu baq eus"),
    ("Bengali", "bn ben"),
    ("Bulgarian", "bg bul"),
    ("Catalan", "ca cat"),
    ("Chinese", "zh chi zho"),
    ("Croatian", "hr hrv"),
    ("Czech", "cs cze ces"),
    ("Danish", "da dan"),
    ("Dutch", "nl dut nld"),
    ("English", "en eng"),
    ("Estonian", "et est"),
    ("Finnish", "fi fin"),
    ("French", "fr fre fra"),
    ("Galician", "gl glg"),
    ("German", "de ger deu"),
    ("Greek", "el gre ell"),
    ("Gujarati", "gu guj"),
    ("Hebrew", "he heb"),
    ("Hindi", "hi hin"),
    ("Hungarian", "hu hun"),
    ("Icelandic", "is ice isl"),
    ("Indonesian", "id ind"),
    ("Irish", "ga gle"),
    ("Italian", "it ita"),
    ("Japanese", "ja jpn"),
    ("Kannada", "kn kan"),
    ("Korean", "ko kor"),
    ("Latvian", "lv lav"),
    ("Lithuanian", "lt lit"),
    ("Malay", "ms may msa"),
    ("Malayalam", "ml mal"),
    ("Marathi", "mr mar"),
    ("Norwegian", "no nb nn nor nob nno"),
    ("Persian", "fa per fas"),
    ("Polish", "pl pol"),
    ("Portuguese", "pt por"),
    ("Punjabi", "pa pan"),
    ("Romanian", "ro rum ron"),
    ("Russian", "ru rus"),
    ("Serbian", "sr srp"),
    ("Slovak", "sk slo slk"),
    ("Slovenian", "sl slv"),
    ("Spanish", "es spa"),
    ("Swedish", "sv swe"),
    ("Tagalog", "tl tgl fil"),
    ("Tamil", "ta tam"),
    ("Telugu", "te tel"),
    ("Thai", "th tha"),
    ("Turkish", "tr tur"),
    ("Ukrainian", "uk ukr"),
    ("Urdu", "ur urd"),
    ("Vietnamese", "vi vie"),
];

fn language(code: &str) -> Option<&'static str> {
    LANGUAGES
        .iter()
        .find(|(name, codes)| {
            name.eq_ignore_ascii_case(code)
                || codes.split(' ').any(|c| c.eq_ignore_ascii_case(code))
        })
        .map(|(name, _)| *name)
}

/// A subtitle file beside a film.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subtitles {
    /// Its name, in the film's folder.
    pub file: OsString,
    /// "English", or "Subtitles" when the name doesn't say.
    pub label: String,
    /// Named like the film and nothing else, or in the person's language.
    pub likely: bool,
}

struct Named {
    language: Option<&'static str>,
    forced: bool,
    label: String,
}

/// What a subtitle file's name says after the film's own: `.en.forced`.
fn named(rest: &str) -> Named {
    let (mut lang, mut forced, mut hearing) = (None, false, false);
    let mut words: Vec<String> = Vec::new();
    for piece in rest.split('.').filter(|p| !p.is_empty()) {
        let (code, region) = piece.split_once(['-', '_']).unwrap_or((piece, ""));
        match piece {
            "forced" => forced = true,
            "sdh" | "cc" => hearing = true,
            "hi" if lang.is_some() => hearing = true,
            "default" | "full" => {}
            _ => match language(code) {
                Some(name) if lang.is_none() => {
                    lang = Some(name);
                    words.push(match region {
                        "" => name.to_owned(),
                        r => format!("{name} ({})", r.to_uppercase()),
                    });
                }
                _ => words.push(piece.to_owned()),
            },
        }
    }
    if words.is_empty() {
        words.push("subtitles".to_owned());
    }
    let mut label: String = display_name(OsStr::new(&words.join(" ")))
        .chars()
        .take(MAX_LABEL_CHARS)
        .collect();
    if let Some(first) = label.get(..1).map(str::to_ascii_uppercase) {
        label.replace_range(..1, &first);
    }
    if hearing {
        label.push_str(", for hard of hearing");
    }
    if forced {
        label.push_str(", foreign parts only");
    }
    Named {
        language: lang,
        forced,
        label,
    }
}

/// The subtitle files among `names` for `film`, the likeliest first; `languages` are as in `LANG`.
pub fn subtitles_for(
    film: &OsStr,
    names: impl IntoIterator<Item = OsString>,
    languages: &[String],
) -> Vec<Subtitles> {
    let lower = |p: Option<&OsStr>| p.map(|s| s.to_string_lossy().to_lowercase());
    let Some(film) = lower(Path::new(film).file_stem()) else {
        return Vec::new();
    };
    let mine: Vec<&str> = languages
        .iter()
        .filter_map(|l| language(l.split(['_', '-', '.', '@']).next()?))
        .collect();
    let mut found = Vec::new();
    for name in names {
        let path = Path::new(&name);
        if !matches!(
            lower(path.extension()).as_deref(),
            Some("srt") | Some("vtt")
        ) {
            continue;
        }
        let Some(own) = lower(path.file_stem()) else {
            continue;
        };
        let Some(rest) = own
            .strip_prefix(&film)
            .filter(|r| r.is_empty() || r.starts_with('.'))
        else {
            continue;
        };
        let n = named(rest);
        let rank = match n.language {
            _ if rest.is_empty() => 0,
            Some(l) if mine.contains(&l) => 1,
            _ => 2,
        };
        found.push((rank, n.forced, n.label, name));
    }
    found.sort();
    let mut seen: HashMap<String, usize> = HashMap::new();
    found
        .into_iter()
        .take(MAX_TRACKS)
        .map(|(rank, forced, label, file)| {
            let n = seen.entry(label.clone()).or_default();
            *n += 1;
            Subtitles {
                file,
                label: match *n {
                    1 => label,
                    n => format!("{label} {n}"),
                },
                likely: rank < 2 && !forced,
            }
        })
        .collect()
}

/// Which of them shows from the start: the likeliest, or the only one there is.
pub fn shown_first(found: &[Subtitles]) -> Option<usize> {
    let first = found.first()?;
    (first.likely || found.len() == 1).then_some(0)
}

/// What a subtitle file shows, and when.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Timeline {
    changes: Vec<(u64, String)>,
}

impl Timeline {
    fn after(&self, ms: u64) -> usize {
        self.changes.partition_point(|(from, _)| *from <= ms)
    }

    /// The text at `ms`; empty for none.
    pub fn at(&self, ms: u64) -> &str {
        match self.after(ms) {
            0 => "",
            n => &self.changes[n - 1].1,
        }
    }

    /// When that next changes.
    pub fn next(&self, ms: u64) -> Option<u64> {
        self.changes.get(self.after(ms)).map(|(from, _)| *from)
    }
}

struct Cue {
    from: u64,
    to: u64,
    text: String,
}

/// An SRT or WebVTT file's text, without its markup; `None` when there is none in it.
pub fn read_subtitles(bytes: &[u8]) -> Option<Timeline> {
    let codec = sniff(bytes)?;
    let (text, _) = codec.enc.decode_without_bom_handling(&bytes[codec.bom..]);
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut cues = Vec::new();
    let mut open: Option<(u64, u64)> = None;
    let mut lines: Vec<String> = Vec::new();
    let mut finish = |times: Option<(u64, u64)>, lines: &mut Vec<String>| {
        if let Some((from, to)) = times
            && to > from
            && !lines.is_empty()
        {
            cues.push(Cue {
                from,
                to,
                text: lines.join("\n"),
            });
        }
        lines.clear();
    };
    for line in text.lines() {
        if let Some(times) = timing(line) {
            // The next cue's number, in a file without empty lines.
            if lines
                .last()
                .is_some_and(|l| l.bytes().all(|b| b.is_ascii_digit()))
            {
                lines.pop();
            }
            finish(open.replace(times), &mut lines);
        } else if line.trim().is_empty() {
            finish(open.take(), &mut lines);
        } else if open.is_some() && lines.len() < MAX_LINES {
            let line = plain(line);
            if !line.is_empty() {
                lines.push(line);
            }
        }
    }
    finish(open, &mut lines);
    let timeline = timeline(cues);
    (!timeline.changes.is_empty()).then_some(timeline)
}

fn timing(line: &str) -> Option<(u64, u64)> {
    let (from, rest) = line.split_once("-->")?;
    let to = rest.split_whitespace().next()?;
    Some((stamp(from.trim())?, stamp(to)?))
}

/// "01:02:03,450", "02:03.450" or "1:02:03", in milliseconds.
fn stamp(text: &str) -> Option<u64> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let (clock, part) = text.split_once([',', '.']).unwrap_or((text, "0"));
    let parts: Vec<&str> = clock.splitn(4, ':').collect();
    if !(2..=3).contains(&parts.len()) || !digits(part) {
        return None;
    }
    let mut seconds = 0;
    for p in parts {
        if !digits(p) || p.len() > 4 {
            return None;
        }
        seconds = seconds * 60 + p.parse::<u64>().ok()?;
    }
    let ms: u64 = format!("{part:0<3}")[..3].parse().ok()?;
    Some(seconds * 1000 + ms)
}

const TAGS: &[&str] = &[
    "b", "c", "em", "font", "i", "lang", "rt", "ruby", "s", "span", "strong", "u", "v",
];

/// How long the tag `text` starts with is, if it is one subtitle files use.
fn tag_len(text: &str) -> Option<usize> {
    if text.starts_with("{\\") {
        return text.find('}').map(|i| i + 1);
    }
    let end = text.strip_prefix('<')?.find('>')? + 1;
    let inside = text[1..end].trim_start_matches('/');
    let name = inside
        .split(|c: char| !c.is_ascii_alphanumeric())
        .next()
        .unwrap_or_default();
    let known = TAGS.iter().any(|t| t.eq_ignore_ascii_case(name));
    (known || stamp(inside).is_some()).then_some(end + 1)
}

/// One line of a cue without its tags, codes and control characters.
fn plain(line: &str) -> String {
    let line: String = line.chars().take(MAX_LINE_CHARS).collect();
    let mut out = String::with_capacity(line.len());
    let mut rest = line.as_str();
    while let Some(i) = rest.find(['<', '{']) {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let n = tag_len(rest).unwrap_or_else(|| {
            out.push_str(&rest[..1]);
            1
        });
        rest = &rest[n..];
    }
    out.push_str(rest);
    for (code, text) in [
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&nbsp;", " "),
        ("&lrm;", ""),
        ("&rlm;", ""),
        ("&amp;", "&"),
        ("\t", " "),
    ] {
        out = out.replace(code, text);
    }
    out.retain(|c| !is_hostile(c) && c != '\u{FEFF}');
    out.trim().to_owned()
}

fn timeline(mut cues: Vec<Cue>) -> Timeline {
    cues.sort_by_key(|c| c.from);
    let mut changes: Vec<(u64, String)> = Vec::new();
    let mut shown: Vec<&Cue> = Vec::new();
    let mut coming = cues.iter().peekable();
    loop {
        let ends = shown.iter().map(|c| c.to).min();
        let starts = coming.peek().map(|c| c.from);
        let Some(at) = ends.into_iter().chain(starts).min() else {
            break;
        };
        shown.retain(|c| c.to > at);
        while let Some(c) = coming.next_if(|c| c.from <= at) {
            shown.push(c);
            if shown.len() > MAX_AT_ONCE {
                shown.remove(0);
            }
        }
        let text = shown
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        if changes.last().is_none_or(|(_, last)| *last != text) {
            changes.push((at, text));
        }
    }
    Timeline { changes }
}

/// How many films' places are kept.
pub const MAX_PLACES: usize = 200;
/// Less than this into a film isn't worth coming back to.
const BEGUN_MS: u64 = 5_000;
/// The last twentieth of a film counts as finished.
const LAST_PART: u64 = 20;
const END_BYTES: u64 = 64 * 1024;

/// What a film is known by, also when it was moved or renamed: its size and its two ends.
pub fn film_id<R: Read + Seek>(film: &mut R) -> io::Result<String> {
    let len = film.seek(SeekFrom::End(0))?;
    let mut bytes = len.to_le_bytes().to_vec();
    for from in [0, len.saturating_sub(END_BYTES)] {
        film.seek(SeekFrom::Start(from))?;
        film.by_ref().take(END_BYTES).read_to_end(&mut bytes)?;
    }
    // FNV-1a
    let hash = bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    });
    Ok(format!("{hash:016x}"))
}

/// Where the person stopped, newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Places {
    places: Vec<FilmPlace>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct FilmPlace {
    film: String,
    at_ms: u64,
}

impl Places {
    /// A damaged list is an empty one: all it costs is a film starting at its beginning.
    pub fn parse(bytes: &[u8]) -> Places {
        let mut all: Places = serde_json::from_slice(bytes).unwrap_or_default();
        all.places.truncate(MAX_PLACES);
        all
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }

    pub fn find(&self, film: &str) -> Option<u64> {
        self.places.iter().find(|p| p.film == film).map(|p| p.at_ms)
    }

    /// Keeps where `film` was stopped, if that is worth coming back to. Whether anything changed.
    pub fn keep(&mut self, film: &str, at_ms: u64, length_ms: Option<u64>) -> bool {
        let before = self.places.iter().position(|p| p.film == film);
        let finished = length_ms.is_some_and(|l| at_ms >= l - l / LAST_PART);
        if at_ms < BEGUN_MS || finished {
            return before.map(|i| self.places.remove(i)).is_some();
        }
        let place = FilmPlace {
            film: film.to_owned(),
            at_ms,
        };
        if self.places.first() == Some(&place) {
            return false;
        }
        if let Some(i) = before {
            self.places.remove(i);
        }
        self.places.insert(0, place);
        self.places.truncate(MAX_PLACES);
        true
    }
}

/// Which part of a film a format is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    File,
    Picture,
    Sound,
}

/// A format there is nothing to play with, by the name people meet it under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    pub part: Part,
    pub name: Option<&'static str>,
}

/// GStreamer's description of a stream: the name of its caps, and what tells some formats apart.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stream<'a> {
    pub caps: &'a str,
    pub version: Option<i32>,
    pub layer: Option<i32>,
    /// Pictures and sound together: a file, not one stream.
    pub system: bool,
}

/// The format of a stream nothing here can play; `None` for one a film plays without.
pub fn format_of(s: Stream) -> Option<Format> {
    let file = |name| Some((Part::File, Some(name)));
    let picture = |name| Some((Part::Picture, Some(name)));
    let sound = |name| Some((Part::Sound, Some(name)));
    let (part, name) = match s.caps {
        "video/x-h264" => picture("H.264"),
        "video/x-h265" => picture("HEVC"),
        "video/x-h263" => picture("H.263"),
        "video/x-av1" => picture("AV1"),
        "video/mpeg" if s.system => file("MPEG"),
        "video/mpeg" if s.version == Some(4) => picture("MPEG-4"),
        "video/mpeg" => picture("MPEG-2"),
        "video/x-divx" => picture("DivX"),
        "video/x-xvid" => picture("Xvid"),
        "video/x-msmpeg" => picture("an old Microsoft format"),
        "video/x-wmv" => picture("Windows Media Video"),
        "video/x-prores" => picture("ProRes"),
        "video/x-dnxhd" => picture("DNxHD"),
        "video/x-vp6" | "video/x-vp6-flash" | "video/x-flash-video" => picture("Flash Video"),
        "video/x-pn-realvideo" => picture("RealVideo"),
        "video/mpegts" => file("MPEG-TS"),
        "video/x-ms-asf" => file("Windows Media"),
        "application/vnd.rn-realmedia" => file("RealMedia"),
        "audio/mpeg" if s.version == Some(1) && s.layer == Some(3) => sound("MP3"),
        "audio/mpeg" if s.version == Some(1) => sound("MP2"),
        "audio/mpeg" => sound("AAC"),
        "audio/x-ac3" => sound("Dolby Digital"),
        "audio/x-eac3" => sound("Dolby Digital Plus"),
        "audio/x-true-hd" => sound("Dolby TrueHD"),
        "audio/x-dts" => sound("DTS"),
        "audio/x-wma" => sound("Windows Media Audio"),
        "audio/x-alac" => sound("Apple Lossless"),
        "audio/AMR" | "audio/AMR-WB" => sound("AMR"),
        c if c.starts_with("video/") => Some((Part::Picture, None)),
        c if c.starts_with("audio/") => Some((Part::Sound, None)),
        _ => None,
    }?;
    Some(Format { part, name })
}

/// Whether a file of this type only says where a film is, often on the web.
pub fn is_list(caps: &str) -> bool {
    matches!(
        caps,
        "application/x-hls"
            | "application/dash+xml"
            | "application/vnd.ms-sstr+xml"
            | "application/sdp"
            | "application/x-xges"
            | "application/xges"
            | "text/uri-list"
    )
}

/// Why a film doesn't play.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    Gone,
    NotAFile,
    NotAllowed,
    NotAVideo,
    Damaged,
    /// The disk or the network it is on stopped answering.
    Unreadable,
    /// The sound had nowhere to go any more.
    Sound,
    /// Anything else in the player.
    Stopped,
    /// There is nothing here to play this with.
    Format(Format),
    /// The player's own parts are missing.
    NoPlayer,
}

/// What to say about it, and whether another player would help.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Words {
    pub title: String,
    pub detail: String,
    pub get_player: bool,
}

/// Another player, which knows every format that has a name here.
fn vlc(format: Option<&str>) -> String {
    let can = if format.is_some() { "can" } else { "may" };
    format!("VLC, a free player, {can} play it.")
}

pub fn words(trouble: &Trouble) -> Words {
    let (title, detail) = match trouble {
        Trouble::Gone => (
            "That video isn't there any more",
            "It may have been moved or deleted. Look for it in Files.",
        ),
        Trouble::NotAFile => ("That isn't a video", "Choose another file."),
        Trouble::NotAllowed => (
            "You can't open this video",
            "Your account isn't allowed to read it. Ask the person it belongs to.",
        ),
        Trouble::NotAVideo => (
            "This doesn't look like a video",
            "Its name may say so, but there is no picture or sound in it. Choose another file.",
        ),
        Trouble::Damaged => (
            "This video is damaged",
            "Part of the file can't be read. It may not have finished downloading. Get it again, or try another copy.",
        ),
        Trouble::Unreadable => (
            "I can't read this video any more",
            "The drive or network it is on may be disconnected. Connect it again, then open the video.",
        ),
        Trouble::Sound => (
            "The sound stopped working",
            "Check Sound in Settings, and your headphones or speakers. Then open the video again.",
        ),
        Trouble::Stopped => (
            "The video stopped",
            "Something went wrong in the player. Open the video again.",
        ),
        Trouble::NoPlayer => (
            "The video player couldn't start",
            "A part of it is missing. Check for updates in Settings, then try again.",
        ),
        Trouble::Format(format) => {
            return Words {
                title: "This video can't play here yet".to_owned(),
                detail: format!("{} {}", which(format), vlc(format.name)),
                get_player: true,
            };
        }
    };
    Words {
        title: title.to_owned(),
        detail: detail.to_owned(),
        get_player: false,
    }
}

/// The picture plays, but not the sound.
pub fn no_sound(name: Option<&str>) -> Words {
    let why = match name {
        Some(n) => format!("It is in {n}, and Plutos doesn't come with that."),
        None => "It is in a format Plutos doesn't know.".to_owned(),
    };
    Words {
        title: "There is no sound".to_owned(),
        detail: format!("{why} {}", vlc(name)),
        get_player: true,
    }
}

fn which(format: &Format) -> String {
    let Some(name) = format.name else {
        return "It is in a format Plutos doesn't know.".to_owned();
    };
    let from = match name {
        "H.264" => ", the format most phones and websites use",
        "HEVC" => ", the format newer phones and cameras use",
        _ => "",
    };
    match format.part {
        Part::File => format!("It is in {name}, a kind of file Plutos can't open."),
        Part::Picture => format!("Its picture is in {name}{from}. Plutos doesn't come with it."),
        Part::Sound => format!("Its sound is in {name}. Plutos doesn't come with it."),
    }
}
