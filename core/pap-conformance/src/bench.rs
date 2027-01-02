//! `--bench`: the PAP benchmark's stage 3 measurements (plan Task 27), from
//! the consumer's side of a provider's ring. It checks nothing: it times.
//!
//!   pap-conformance --provider CMD --bench snapshot=20,invoke=200,flood=2097152
//!
//! - `snapshot=N`: N times, the window is unobserved, then observed again,
//!   and the time from the subscribe to the whole new snapshot being read
//!   is taken (the provider builds and sends its whole tree, the consumer
//!   reads it). Any provider.
//! - `invoke=N`: N presses of the target's counter, each timed from the
//!   invoke to its answer in the ring (the compositor passes it on, the app
//!   runs it, its answer comes back). The conformance target only.
//! - `flood=BYTES`: one flood of the target's rows (`conf.flood`), with the
//!   ring read as usual (never paused): how many times the ring said resync,
//!   how many snapshots followed, and how long until the target said it was
//!   done. The conformance target only.
//!
//! Each measurement is one JSON line on stdout, as it is taken
//! (`{"bench":"snapshot","i":1,"ms":2.4,"nodes":52,"frames":1}`, and so on),
//! so a run that stops early keeps what it measured. bench/stage3.sh adds
//! what was run (the app, the ring's size, the rows) and report.py reads
//! them.

use std::time::Instant;

use pap_schema::pb;
use serde_json::{Value, json};

use crate::scenarios::{Driver, keys, verbs};
use crate::stream::Stream;

/// The press verb (`pap_schema`'s standard verbs: press is 1).
const PRESS: u32 = crate::scenarios::PRESS_VERB;
/// How long the first snapshot may take to come.
const OBSERVE_WITHIN_MS: u64 = 20_000;
/// How long one measured snapshot or answer may take before it counts as
/// lost (and is reported so, never left out).
const WITHIN_MS: u64 = 10_000;
/// How long a flood may run before it is reported unfinished.
const FLOOD_WITHIN_MS: u64 = 60_000;
/// After an unsubscribe, the frames already on their way are read for this
/// long before the next subscribe.
const SETTLE_MS: u64 = 300;
/// The most of any one measurement.
const MAX_COUNT: u32 = 10_000;
const MAX_FLOOD_BYTES: u64 = 1 << 30;

/// What `--bench` asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Spec {
    pub snapshots: u32,
    pub invokes: u32,
    pub flood_bytes: Option<u64>,
}

impl Spec {
    /// `snapshot=N,invoke=N,flood=BYTES`, any of them, in any order.
    pub fn parse(s: &str) -> Result<Spec, String> {
        let mut spec = Spec::default();
        for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            let (name, n) = part
                .split_once('=')
                .ok_or_else(|| format!("--bench: {part:?} is not NAME=NUMBER"))?;
            let n: u64 = n
                .trim()
                .parse()
                .map_err(|_| format!("--bench: {name}: {n:?} is not a whole number"))?;
            match name.trim() {
                "snapshot" | "invoke" if n == 0 || n > u64::from(MAX_COUNT) => {
                    return Err(format!("--bench: {name} takes 1 to {MAX_COUNT}"));
                }
                "snapshot" => spec.snapshots = n as u32,
                "invoke" => spec.invokes = n as u32,
                "flood" if n == 0 || n > MAX_FLOOD_BYTES => {
                    return Err(format!("--bench: flood takes 1 to {MAX_FLOOD_BYTES} bytes"));
                }
                "flood" => spec.flood_bytes = Some(n),
                other => {
                    return Err(format!(
                        "--bench: no measurement called {other:?} (snapshot, invoke, flood)"
                    ));
                }
            }
        }
        if spec == Spec::default() {
            return Err("--bench: name at least one of snapshot=N, invoke=N, flood=BYTES".into());
        }
        Ok(spec)
    }
}

/// Milliseconds, to a hundredth.
pub fn ms_since(t: Instant) -> f64 {
    (t.elapsed().as_secs_f64() * 100_000.0).round() / 100.0
}

/// Pumps a millisecond at a time until `done` says so or `ms` pass;
/// whether it did. (The scenarios' own wait pumps 20 ms at a time, too
/// coarse to time with.)
fn wait_fine(d: &mut dyn Driver, ms: u64, mut done: impl FnMut(&mut Stream) -> bool) -> bool {
    let t = Instant::now();
    loop {
        if done(d.stream()) {
            return true;
        }
        if t.elapsed().as_millis() as u64 >= ms {
            return false;
        }
        d.pump(1);
    }
}

/// Runs what `spec` asks of the provider behind `d` (its window just found,
/// not yet subscribed), handing each line to `out` as it is measured.
/// Err when it could not start at all (no first snapshot).
pub fn run(d: &mut dyn Driver, spec: &Spec, out: &mut dyn FnMut(Value)) -> Result<(), String> {
    d.pump(200);
    d.stream().observed();
    d.subscribe(true);
    if !wait_fine(d, OBSERVE_WITHIN_MS, |s| !s.snapshots.is_empty()) {
        return Err(format!(
            "no whole snapshot came within {} s of being observed",
            OBSERVE_WITHIN_MS / 1000
        ));
    }
    // What came with the first snapshot settles before anything is timed.
    d.pump(SETTLE_MS);
    for i in 1..=spec.snapshots {
        out(snapshot(d, i));
    }
    for i in 1..=spec.invokes {
        out(invoke(d, i));
    }
    if let Some(bytes) = spec.flood_bytes {
        out(flood(d, bytes));
    }
    Ok(())
}

/// One snapshot: unobserved, then observed again, timed from the subscribe.
fn snapshot(d: &mut dyn Driver, i: u32) -> Value {
    d.subscribe(false);
    d.stream().unobserved(SETTLE_MS);
    d.pump(SETTLE_MS);
    let before = d.stream().snapshots.len();
    d.stream().observed();
    let t = Instant::now();
    d.subscribe(true);
    let came = wait_fine(d, WITHIN_MS, |s| s.snapshots.len() > before);
    let ms = ms_since(t);
    let s = d.stream();
    if !came {
        return json!({"bench": "snapshot", "i": i, "ms": null, "lost": true});
    }
    let frames = s.snapshots.last().map_or(0, |x| x.frames);
    json!({"bench": "snapshot", "i": i, "ms": ms, "nodes": s.mirror.len(), "frames": frames})
}

/// One press of the target's counter, timed from the invoke to its answer.
fn invoke(d: &mut dyn Driver, i: u32) -> Value {
    let Some(counter) = d.stream().key(keys::COUNTER).map(|n| n.id) else {
        return json!({"bench": "invoke", "i": i, "ms": null,
                      "error": format!("no node keyed {}", keys::COUNTER)});
    };
    let request_id = 1_000_000 + u64::from(i);
    d.take_refusals();
    let deadline = d.now_ms() + WITHIN_MS;
    let t = Instant::now();
    d.invoke(&pb::Invoke {
        request_id,
        node: Some(counter),
        action: PRESS,
        params: Vec::new(),
        change_id: String::new(),
        deadline_unix_ms: deadline,
        approved_risk: None,
        expect: None,
    });
    let answered = wait_fine(d, WITHIN_MS, |s| s.results.contains_key(&request_id));
    let ms = ms_since(t);
    if let Some(reason) = d.take_refusals().first() {
        return json!({"bench": "invoke", "i": i, "ms": null, "refused": reason});
    }
    if !answered {
        return json!({"bench": "invoke", "i": i, "ms": null, "lost": true});
    }
    let status = d.stream().results[&request_id].status;
    let status = match pb::InvokeStatus::try_from(status) {
        Ok(pb::InvokeStatus::Done) => "done",
        Ok(pb::InvokeStatus::Refused) => "refused",
        Ok(pb::InvokeStatus::Failed) => "failed",
        _ => "unspecified",
    };
    json!({"bench": "invoke", "i": i, "ms": ms, "status": status})
}

/// One flood of `bytes`, with the ring read as usual.
fn flood(d: &mut dyn Driver, bytes: u64) -> Value {
    let Some(action) = d.stream().verb(verbs::FLOOD) else {
        return json!({"bench": "flood", "bytes": bytes,
                      "error": format!("no verb {}", verbs::FLOOD)});
    };
    let token = format!("bench-{}", d.now_ms());
    let want = format!("flooded {token}");
    let (resyncs, snapshots) = {
        let s = d.stream();
        (s.resyncs, s.snapshots.len())
    };
    let t = Instant::now();
    d.invoke(&pb::Invoke {
        request_id: 2_000_000,
        node: None,
        action,
        params: vec![
            pb::ParamValue {
                name: "bytes".to_string(),
                value: Some(pb::param_value::Value::Number(bytes as f64)),
            },
            pb::ParamValue {
                name: "token".to_string(),
                value: Some(pb::param_value::Value::Text(token)),
            },
        ],
        change_id: String::new(),
        deadline_unix_ms: d.now_ms() + WITHIN_MS,
        approved_risk: None,
        expect: None,
    });
    // Done: the target says so, and the tree read is whole (no snapshot
    // still owed after a resync).
    let finished = wait_fine(d, FLOOD_WITHIN_MS, |s| {
        s.name(keys::STATUS).as_deref() == Some(want.as_str())
            && (s.resyncs == resyncs || s.snapshots.len() > snapshots)
    });
    let ms = ms_since(t);
    let ring = d.ring_size();
    let s = d.stream();
    json!({
        "bench": "flood",
        "bytes": bytes,
        "ring": ring,
        "ms": ms,
        "finished": finished,
        "resyncs": s.resyncs - resyncs,
        "snapshots": s.snapshots.len() - snapshots,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_takes_any_of_the_three() {
        assert_eq!(
            Spec::parse("snapshot=20,invoke=200,flood=2097152"),
            Ok(Spec {
                snapshots: 20,
                invokes: 200,
                flood_bytes: Some(2_097_152),
            })
        );
        assert_eq!(
            Spec::parse(" invoke = 5 "),
            Ok(Spec {
                invokes: 5,
                ..Spec::default()
            })
        );
    }

    #[test]
    fn spec_refuses_what_it_does_not_know() {
        for bad in [
            "",
            ",",
            "snapshot",
            "snapshot=0",
            "snapshot=x",
            "invoke=10001",
            "flood=0",
            "wait=3",
            "snapshot=-1",
        ] {
            assert!(Spec::parse(bad).is_err(), "{bad:?} was taken");
        }
    }

    #[test]
    fn ms_are_kept_to_a_hundredth() {
        let ms = ms_since(Instant::now());
        assert!((0.0..1000.0).contains(&ms), "{ms}");
        let hundredths = ms * 100.0;
        assert!((hundredths - hundredths.round()).abs() < 1e-6, "{ms}");
    }
}
