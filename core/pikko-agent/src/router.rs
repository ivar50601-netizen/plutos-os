//! Decides how a request is handled. Simple commands are matched with fixed
//! patterns and never reach a model.

use std::sync::OnceLock;

use regex::Regex;
use serde_json::json;

use crate::tool::ToolCall;

#[derive(Debug, Clone, PartialEq)]
pub enum Route {
    Direct(ToolCall),
    Local,
    Cloud,
}

struct Patterns {
    adjust: Regex,
    adjust_turn_first: Regex,
    adjust_word: Regex,
    set: Regex,
    mute: Regex,
    cleanup: Regex,
    making: Regex,
    play: Regex,
    pause: Regex,
    next: Regex,
    text_size: Regex,
    mix: Regex,
}

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| Patterns {
        adjust: Regex::new(
            r"(?i)^(?:please\s+)?(?:turn\s+|make\s+|bring\s+)?(?:the\s+)?(brightness|volume)\s+(up|down)(?:\s+a\s+(?:bit|little))?(?:\s+please)?$",
        )
        .unwrap(),
        adjust_turn_first: Regex::new(
            r"(?i)^(?:please\s+)?turn\s+(up|down)\s+(?:the\s+)?(brightness|volume)(?:\s+a\s+(?:bit|little))?(?:\s+please)?$",
        )
        .unwrap(),
        adjust_word: Regex::new(
            r"(?i)^(?:please\s+)?(?:make\s+it\s+)?(?:a\s+(?:bit|little)\s+)?(louder|quieter|softer|brighter|dimmer|darker)(?:\s+a\s+(?:bit|little))?(?:\s+please)?$",
        )
        .unwrap(),
        set: Regex::new(
            r"(?i)^(?:please\s+)?(?:set|change|make)\s+(?:the\s+)?(brightness|volume)\s+(?:to|at)\s+(\d{1,3})\s*(?:%|percent)?(?:\s+please)?$",
        )
        .unwrap(),
        mute: Regex::new(
            r"(?i)^(?:please\s+)?(un)?mute(?:\s+(?:the\s+)?(?:sound|volume|audio))?(?:\s+please)?$",
        )
        .unwrap(),
        cleanup: Regex::new(
            r"(?i)^(?:please\s+)?(?:free\s+up\s+(?:some\s+)?(?:disk\s+)?space|clean\s+up\s+(?:my\s+)?(?:computer|disk|files|storage))(?:\s+please)?$",
        )
        .unwrap(),
        making: Regex::new(
            r"(?i)\b(make|create|write|draft|build|generate)\b(?:\W+\w+){0,2}?\W+(slides?|presentation|deck|document|doc|letter|report|spreadsheet|sheet|table|app|tool|tracker|timetable|poster|email)\b",
        )
        .unwrap(),
        play: Regex::new(r"(?i)^(?:please\s+)?(?:play|resume)(?:\s+(?:the\s+)?music)?(?:\s+please)?$").unwrap(),
        pause: Regex::new(r"(?i)^(?:please\s+)?(?:pause|stop)(?:\s+the)?\s+music(?:\s+please)?$|^(?:please\s+)?pause(?:\s+please)?$").unwrap(),
        mix: Regex::new(
            r"(?i)^(?:please\s+)?play\s+(?:my\s+|the\s+)?(recently[ _]added|on[ _]repeat|focus|evening|workout|tamil|hindi)(?:\s+(?:mix|music))?(?:\s+please)?$",
        )
        .unwrap(),
        next: Regex::new(r"(?i)^(?:please\s+)?(?:next|skip)(?:\s+(?:this|the))?\s+(?:song|track)(?:\s+please)?$").unwrap(),
        text_size: Regex::new(r"(?i)^(?:please\s+)?make\s+the\s+text\s+(bigger|larger|smaller)(?:\s+please)?$").unwrap(),
    })
}

fn adjust_call(what: &str, dir: &str) -> ToolCall {
    let delta = if dir.eq_ignore_ascii_case("up") {
        10
    } else {
        -10
    };
    let tool = if what.eq_ignore_ascii_case("brightness") {
        "display.adjust_brightness"
    } else {
        "audio.adjust_volume"
    };
    ToolCall {
        tool: tool.into(),
        args: json!({ "delta": delta }),
    }
}

/// The fixed first line the Notes app puts on its Summarise request. Only this
/// exact text, at the very start, sends a request to the cloud: the user pressed
/// Summarise on that one note. (desktop/app-host/src/apps/notes.rs has the same
/// text; keep them equal.)
pub const SUMMARISE_NOTE_MARKER: &str = "[pikko:summarise-note]\n";

pub fn route(text: &str, device_only: bool) -> Route {
    if text.starts_with(SUMMARISE_NOTE_MARKER) {
        return if device_only {
            Route::Local
        } else {
            Route::Cloud
        };
    }
    let p = patterns();
    let t = text.trim().trim_end_matches(['.', '!']).trim();

    if let Some(c) = p.adjust.captures(t) {
        return Route::Direct(adjust_call(&c[1], &c[2]));
    }
    if let Some(c) = p.adjust_turn_first.captures(t) {
        return Route::Direct(adjust_call(&c[2], &c[1]));
    }
    if let Some(c) = p.adjust_word.captures(t) {
        let word = c[1].to_ascii_lowercase();
        let (what, dir) = match word.as_str() {
            "louder" => ("volume", "up"),
            "quieter" | "softer" => ("volume", "down"),
            "brighter" => ("brightness", "up"),
            _ => ("brightness", "down"),
        };
        return Route::Direct(adjust_call(what, dir));
    }
    if let Some(c) = p.set.captures(t) {
        let percent: u32 = c[2].parse().unwrap_or(100);
        let percent = percent.min(100);
        let tool = if c[1].eq_ignore_ascii_case("brightness") {
            "display.set_brightness"
        } else {
            "audio.set_volume"
        };
        return Route::Direct(ToolCall {
            tool: tool.into(),
            args: json!({ "percent": percent }),
        });
    }
    if let Some(c) = p.mute.captures(t) {
        let on = c.get(1).is_none();
        return Route::Direct(ToolCall {
            tool: "audio.mute".into(),
            args: json!({ "on": on }),
        });
    }
    if let Some(c) = p.text_size.captures(t) {
        let direction = if c[1].eq_ignore_ascii_case("smaller") {
            "smaller"
        } else {
            "bigger"
        };
        return Route::Direct(ToolCall {
            tool: "display.adjust_text_scale".into(),
            args: json!({ "direction": direction }),
        });
    }
    if p.cleanup.is_match(t) {
        return Route::Direct(ToolCall {
            tool: "storage.cleanup".into(),
            args: json!({}),
        });
    }
    if let Some(c) = p.mix.captures(t) {
        let mix = c[1].to_lowercase().replace(' ', "_");
        return Route::Direct(ToolCall {
            tool: "music.play_mix".into(),
            args: json!({ "mix": mix }),
        });
    }
    for (re, tool) in [
        (&p.play, "media.play"),
        (&p.pause, "media.pause"),
        (&p.next, "media.next"),
    ] {
        if re.is_match(t) {
            return Route::Direct(ToolCall {
                tool: tool.into(),
                args: json!({}),
            });
        }
    }
    if p.making.is_match(t) && !device_only {
        return Route::Cloud;
    }
    Route::Local
}
