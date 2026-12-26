//! The helper's fixed command line and its JSON-lines output.
//!
//! ```text
//! refresh [apt|snap|flatpak|all]
//! search <query> [--limit N]      query at most 100 characters, N from 1 to 30
//! plan | install | uninstall <source> <id>
//! installed
//! today                           what to show first: picks and featured apps
//! category <word>                 one of Flathub's main categories
//! details | pictures <source> <id>
//! ```
//! Anything else is a usage error: exit 2 and nothing on stdout. An id is parsed by
//! `AppRef::parse` before any backend is touched. Exit 0 ok, 1 error, 2 usage.

use crate::shelf::Shelf;
use pikko_appsrc::details::CATEGORIES;
use pikko_appsrc::{AppRef, InstallPlan, Level, Progress, Source, SourceBackend, SourceError};
use serde_json::{Value, json};
use std::io::Write;

pub const EXIT_OK: i32 = 0;
pub const EXIT_ERROR: i32 = 1;
pub const EXIT_USAGE: i32 = 2;

const QUERY_MAX: usize = 100;
const LIMIT_MAX: usize = 30;
const LIMIT_DEFAULT: usize = 20;

enum Cmd {
    Refresh(Option<Source>),
    Search { query: String, limit: usize },
    Plan(AppRef),
    Install(AppRef),
    Uninstall(AppRef),
    Installed,
    Today,
    Category(String),
    Details(AppRef),
    Pictures(AppRef),
}

fn source_of(word: &str) -> Option<Source> {
    match word {
        "apt" => Some(Source::Apt),
        "snap" => Some(Source::Snap),
        "flatpak" => Some(Source::Flatpak),
        _ => None,
    }
}

fn parse(args: &[String]) -> Option<Cmd> {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a.as_slice() {
        ["refresh"] | ["refresh", "all"] => Some(Cmd::Refresh(None)),
        ["refresh", s] => Some(Cmd::Refresh(Some(source_of(s)?))),
        ["search", q] => search_cmd(q, LIMIT_DEFAULT),
        ["search", q, "--limit", n] => {
            if n.is_empty() || n.len() > 2 || !n.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let n: usize = n.parse().ok()?;
            if !(1..=LIMIT_MAX).contains(&n) {
                return None;
            }
            search_cmd(q, n)
        }
        [
            verb @ ("plan" | "install" | "uninstall" | "details" | "pictures"),
            s,
            id,
        ] => {
            let app = AppRef::parse(source_of(s)?, id).ok()?;
            Some(match *verb {
                "plan" => Cmd::Plan(app),
                "install" => Cmd::Install(app),
                "details" => Cmd::Details(app),
                "pictures" => Cmd::Pictures(app),
                _ => Cmd::Uninstall(app),
            })
        }
        ["installed"] => Some(Cmd::Installed),
        ["today"] => Some(Cmd::Today),
        ["category", w] if CATEGORIES.contains(w) => Some(Cmd::Category(w.to_string())),
        _ => None,
    }
}

fn search_cmd(q: &str, limit: usize) -> Option<Cmd> {
    if q.trim().is_empty() || q.chars().count() > QUERY_MAX || q.chars().any(char::is_control) {
        return None;
    }
    Some(Cmd::Search {
        query: q.to_string(),
        limit,
    })
}

fn emit(out: &mut dyn Write, v: Value) {
    let _ = writeln!(out, "{v}");
    let _ = out.flush();
}

fn emit_error(out: &mut dyn Write, e: &SourceError) -> i32 {
    emit(
        out,
        json!({"error": {"kind": e.kind(), "message": e.to_string()}}),
    );
    EXIT_ERROR
}

fn emit_result(out: &mut dyn Write, r: Result<Value, SourceError>) -> i32 {
    match r {
        Ok(v) => {
            emit(out, json!({"ok": v}));
            EXIT_OK
        }
        Err(e) => emit_error(out, &e),
    }
}

fn level_word(l: Level) -> &'static str {
    match l {
        Level::Info => "info",
        Level::Notice => "notice",
        Level::Strong => "strong",
    }
}

fn plan_json(p: &InstallPlan) -> Value {
    json!({
        "app": p.app,
        "name": p.name,
        "download_size": p.download_size,
        "installed_size": p.installed_size,
        "permissions": p.permissions.iter()
            .map(|l| json!({"words": l.words, "level": level_word(l.level)}))
            .collect::<Vec<_>>(),
        "answers": p.answers.iter()
            .map(|a| json!({"what": a.what, "answer": a.answer, "level": level_word(a.level)}))
            .collect::<Vec<_>>(),
        "needs_snapd": p.needs_snapd,
        "steps": p.steps,
    })
}

fn backend_for(
    backends: &[Box<dyn SourceBackend>],
    s: Source,
) -> Result<&dyn SourceBackend, SourceError> {
    backends
        .iter()
        .find(|b| b.source() == s)
        .map(|b| b.as_ref())
        .ok_or(SourceError::Unavailable(s))
}

fn source_word(s: Source) -> &'static str {
    match s {
        Source::Apt => "apt",
        Source::Snap => "snap",
        Source::Flatpak => "flatpak",
    }
}

/// Runs one command and returns the exit code. All output goes to `out`.
pub fn run(
    args: &[String],
    backends: &[Box<dyn SourceBackend>],
    shelf: &Shelf,
    out: &mut dyn Write,
) -> i32 {
    let Some(cmd) = parse(args) else {
        return EXIT_USAGE;
    };
    match cmd {
        Cmd::Refresh(only) => {
            let chosen: Vec<&dyn SourceBackend> = match only {
                Some(s) => match backend_for(backends, s) {
                    Ok(b) => vec![b],
                    Err(e) => return emit_error(out, &e),
                },
                None => backends.iter().map(|b| b.as_ref()).collect(),
            };
            fan_out(out, &chosen, |b| b.refresh().map(|_| json!(true)))
        }
        Cmd::Search { query, limit } => {
            let chosen: Vec<&dyn SourceBackend> = backends.iter().map(|b| b.as_ref()).collect();
            fan_out_merge(out, &chosen, |b| {
                b.search(&query, limit)
                    .map(|v| v.into_iter().map(|e| json!(e)).collect::<Vec<_>>())
            })
        }
        Cmd::Plan(app) => match backend_for(backends, app.source).and_then(|b| b.plan(&app)) {
            Ok(p) => {
                emit(out, json!({"ok": plan_json(&p)}));
                EXIT_OK
            }
            Err(e) => emit_error(out, &e),
        },
        Cmd::Install(app) => {
            let b = match backend_for(backends, app.source) {
                Ok(b) => b,
                Err(e) => return emit_error(out, &e),
            };
            let mut progress = |p: Progress| {
                emit(
                    out,
                    json!({"progress": {"step": p.step, "percent": p.percent}}),
                );
            };
            match b.install(&app, &mut progress) {
                Ok(()) => {
                    emit(out, json!({"ok": true}));
                    EXIT_OK
                }
                Err(e) => emit_error(out, &e),
            }
        }
        Cmd::Uninstall(app) => {
            match backend_for(backends, app.source).and_then(|b| b.uninstall(&app)) {
                Ok(()) => {
                    emit(out, json!({"ok": true}));
                    EXIT_OK
                }
                Err(e) => emit_error(out, &e),
            }
        }
        Cmd::Today => {
            let shown = shelf.today(backends).map(|s| {
                for (source, e) in &s.failed {
                    emit(
                        out,
                        json!({"source_error": {"source": source_word(*source), "kind": e.kind()}}),
                    );
                }
                s.value
            });
            emit_result(out, shown)
        }
        Cmd::Category(word) => emit_result(out, shelf.category(backends, &word)),
        Cmd::Details(app) => emit_result(out, shelf.details(backends, &app)),
        Cmd::Pictures(app) => emit_result(out, shelf.pictures(backends, &app)),
        Cmd::Installed => {
            let mut all = Vec::new();
            let mut first_err = None;
            let mut any_ok = backends.is_empty();
            for b in backends {
                match b.installed() {
                    Ok(v) => {
                        any_ok = true;
                        all.extend(v.into_iter().map(|i| json!({"app": i.app, "name": i.name})))
                    }
                    Err(e) => {
                        emit(
                            out,
                            json!({"source_error": {"source": source_word(b.source()), "kind": e.kind()}}),
                        );
                        first_err.get_or_insert(e);
                    }
                }
            }
            match first_err {
                Some(e) if !any_ok => emit_error(out, &e),
                _ => {
                    emit(out, json!({"ok": all}));
                    EXIT_OK
                }
            }
        }
    }
}

/// Runs `f` on each backend. Failing sources print a `source_error` line; the run is an
/// error only when every source failed.
fn fan_out(
    out: &mut dyn Write,
    chosen: &[&dyn SourceBackend],
    f: impl Fn(&dyn SourceBackend) -> Result<Value, SourceError>,
) -> i32 {
    let mut first_err = None;
    let mut any_ok = chosen.is_empty();
    for b in chosen {
        match f(*b) {
            Ok(_) => any_ok = true,
            Err(e) => {
                emit(
                    out,
                    json!({"source_error": {"source": source_word(b.source()), "kind": e.kind()}}),
                );
                first_err.get_or_insert(e);
            }
        }
    }
    match (any_ok, first_err) {
        (false, Some(e)) => emit_error(out, &e),
        _ => {
            emit(out, json!({"ok": true}));
            EXIT_OK
        }
    }
}

fn fan_out_merge(
    out: &mut dyn Write,
    chosen: &[&dyn SourceBackend],
    f: impl Fn(&dyn SourceBackend) -> Result<Vec<Value>, SourceError>,
) -> i32 {
    let mut merged = Vec::new();
    let mut first_err = None;
    let mut any_ok = chosen.is_empty();
    for b in chosen {
        match f(*b) {
            Ok(v) => {
                any_ok = true;
                merged.extend(v);
            }
            Err(e) => {
                emit(
                    out,
                    json!({"source_error": {"source": source_word(b.source()), "kind": e.kind()}}),
                );
                first_err.get_or_insert(e);
            }
        }
    }
    match (any_ok, first_err) {
        (false, Some(e)) => emit_error(out, &e),
        _ => {
            emit(out, json!({"ok": merged}));
            EXIT_OK
        }
    }
}
