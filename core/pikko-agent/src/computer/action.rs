//! The fixed list of things the assistant may do on screen.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::pap::wire::{Mark, has_words, marks_problem};

const CANT: &str = "I can't do that on screen.";

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ElementId(pub String);

/// A position in screen points.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// A rectangle in screen points.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.x < self.x + self.width && p.y >= self.y && p.y < self.y + self.height
    }
}

/// One thing on screen, as the accessibility tree describes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Element {
    pub id: ElementId,
    pub role: String,
    pub name: String,
    pub frame: Rect,
    pub secure: bool,
    pub enabled: bool,
    pub app_bundle: String,
    pub window_title: String,
    /// True when this is the button Enter would press in its window.
    pub default_button: bool,
    /// True when this element's window has a default button that couldn't
    /// be read, so what Enter would press is unknown (O2).
    #[serde(default)]
    pub default_button_unknown: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    Element(ElementId),
    Point(Point),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dir {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ComputerAction {
    Look {
        window: Option<String>,
    },
    Click {
        target: Target,
        button: Button,
        count: u8,
    },
    Drag {
        from: Point,
        to: Point,
    },
    Scroll {
        dir: Dir,
        amount: u8,
        element: Option<ElementId>,
    },
    Type {
        text: String,
    },
    Press {
        combo: String,
    },
    OpenApp {
        name: String,
    },
    Done {
        summary: String,
    },
    GiveUp {
        reason: String,
    },
    AskUser {
        question: String,
    },
    /// A named action on a node of the PAP tree (Task 17): a standard verb
    /// (`press`, `set_value`, …) or an app verb the node offers.
    Act {
        node: String,
        action: String,
        params: Value,
        /// A condition to wait for after acting (`pap_tree::parse`'s
        /// grammar), in place of the screen settling (Task 29).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wait_for: Option<String>,
    },
    /// An app verb, on its window or (with none named) the one window that
    /// has it.
    Verb {
        window: Option<String>,
        verb: String,
        params: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wait_for: Option<String>,
    },
    /// Up to `len` characters of a node's value from character `from`,
    /// read from agentd's own copy of the tree.
    ReadText {
        node: String,
        from: u32,
        len: u32,
    },
    /// Up to `len` children of a node from child `from` (counted from 0),
    /// as outline lines read from agentd's own copy of the tree: what a
    /// `… <n> more rows in [#id]` line left out.
    ReadChildren {
        node: String,
        from: u32,
        len: u32,
    },
    /// Teaching marks pinned to nodes by their refs (Task 32), drawn by
    /// Plutos over the screen; they replace any shown before.
    TeachShow {
        marks: Vec<Mark<String>>,
    },
    /// Takes every teaching mark away.
    TeachClear,
}

fn str_arg(args: &Value, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("Missing \"{key}\"."))
}

fn element_arg(args: &Value, key: &str) -> Option<ElementId> {
    match args.get(key)? {
        Value::String(s) if !s.is_empty() => Some(ElementId(s.clone())),
        Value::Number(n) => Some(ElementId(n.to_string())),
        _ => None,
    }
}

fn point_arg(v: Option<&Value>, what: &str) -> Result<Point, String> {
    let v = v.ok_or_else(|| format!("Missing \"{what}\"."))?;
    match (
        v.get("x").and_then(Value::as_f64),
        v.get("y").and_then(Value::as_f64),
    ) {
        (Some(x), Some(y)) if x.is_finite() && y.is_finite() => Ok(Point { x, y }),
        _ => Err(format!("\"{what}\" needs x and y.")),
    }
}

/// Maps a wire tool name (such as `computer__pointer__click`) and its
/// arguments to a typed action. Anything else is rejected.
pub fn parse_action(tool_name: &str, args: &Value) -> Result<ComputerAction, String> {
    match tool_name {
        "computer__screen__look" => Ok(ComputerAction::Look {
            window: args
                .get("window")
                .and_then(Value::as_str)
                .map(str::to_string),
        }),
        "computer__pointer__click" => {
            let button = match args.get("button").and_then(Value::as_str).unwrap_or("left") {
                "left" => Button::Left,
                "right" => Button::Right,
                _ => return Err("The button must be left or right.".into()),
            };
            let count = match args.get("count") {
                None => 1,
                Some(v) => match v.as_u64() {
                    Some(1) => 1,
                    Some(2) => 2,
                    _ => return Err("The click count must be 1 or 2.".into()),
                },
            };
            let target = if let Some(id) = element_arg(args, "element") {
                Target::Element(id)
            } else if args.get("x").is_some() || args.get("y").is_some() {
                Target::Point(point_arg(Some(args), "x,y")?)
            } else {
                return Err("A click needs an element or an x,y position.".into());
            };
            Ok(ComputerAction::Click {
                target,
                button,
                count,
            })
        }
        "computer__pointer__drag" => Ok(ComputerAction::Drag {
            from: point_arg(args.get("from"), "from")?,
            to: point_arg(args.get("to"), "to")?,
        }),
        "computer__pointer__scroll" => {
            let dir = match args.get("direction").and_then(Value::as_str) {
                Some("up") => Dir::Up,
                Some("down") => Dir::Down,
                Some("left") => Dir::Left,
                Some("right") => Dir::Right,
                _ => return Err("The direction must be up, down, left or right.".into()),
            };
            let amount = match args.get("amount").and_then(Value::as_u64) {
                Some(n @ 1..=10) => n as u8,
                _ => return Err("The scroll amount must be from 1 to 10.".into()),
            };
            Ok(ComputerAction::Scroll {
                dir,
                amount,
                element: element_arg(args, "element"),
            })
        }
        "computer__keyboard__type" => Ok(ComputerAction::Type {
            text: str_arg(args, "text")?,
        }),
        "computer__keyboard__press" => Ok(ComputerAction::Press {
            combo: str_arg(args, "combo")?.trim().to_lowercase(),
        }),
        "computer__app__open" => Ok(ComputerAction::OpenApp {
            name: str_arg(args, "name")?,
        }),
        "computer__session__done" => Ok(ComputerAction::Done {
            summary: str_arg(args, "summary")?,
        }),
        "computer__session__give_up" => Ok(ComputerAction::GiveUp {
            reason: str_arg(args, "reason")?,
        }),
        "computer__session__ask_user" => Ok(ComputerAction::AskUser {
            question: str_arg(args, "question")?,
        }),
        "computer__node__act" => Ok(ComputerAction::Act {
            node: ref_arg(args, "node")?,
            action: str_arg(args, "action")?,
            params: params_arg(args)?,
            wait_for: wait_arg(args)?,
        }),
        "computer__app__verb" => Ok(ComputerAction::Verb {
            window: match args.get("window") {
                None | Some(Value::Null) => None,
                Some(_) => Some(ref_arg(args, "window")?),
            },
            verb: str_arg(args, "verb")?,
            params: params_arg(args)?,
            wait_for: wait_arg(args)?,
        }),
        "computer__node__read_text" => Ok(ComputerAction::ReadText {
            node: ref_arg(args, "node")?,
            from: count_arg(args, "from")?,
            len: count_arg(args, "len")?,
        }),
        "computer__node__read_children" => Ok(ComputerAction::ReadChildren {
            node: ref_arg(args, "node")?,
            from: count_arg(args, "from")?,
            len: count_arg(args, "len")?,
        }),
        "computer__teach__show" => Ok(ComputerAction::TeachShow {
            marks: marks_arg(args)?,
        }),
        "computer__teach__clear" => Ok(ComputerAction::TeachClear),
        _ => Err(CANT.into()),
    }
}

/// A node ref (`[save]`, `#45`, or a bare id number).
fn ref_arg(args: &Value, key: &str) -> Result<String, String> {
    element_arg(args, key)
        .map(|e| e.0)
        .ok_or_else(|| format!("Missing \"{key}\"."))
}

/// An action's params: an object, or nothing (none).
fn params_arg(args: &Value) -> Result<Value, String> {
    match args.get("params") {
        None | Some(Value::Null) => Ok(Value::Object(Default::default())),
        Some(v @ Value::Object(_)) => Ok(v.clone()),
        Some(_) => Err("\"params\" must be an object.".into()),
    }
}

/// What to wait for after acting: text, or nothing (none, or empty).
fn wait_arg(args: &Value) -> Result<Option<String>, String> {
    match args.get("wait_for") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.trim().is_empty() => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.trim().to_string())),
        Some(_) => Err("\"wait_for\" must be text, such as: node save enabled.".into()),
    }
}

/// A whole number of characters, 0 or more.
fn count_arg(args: &Value, key: &str) -> Result<u32, String> {
    args.get(key)
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| format!("\"{key}\" must be a whole number, 0 or more."))
}

/// The teaching marks of `computer.teach.show`: at least one, each a
/// kind and its nodes (see [`Mark`]).
fn marks_arg(args: &Value) -> Result<Vec<Mark<String>>, String> {
    let list = args
        .get("marks")
        .and_then(Value::as_array)
        .ok_or("\"marks\" must be a list of marks.")?;
    if list.is_empty() {
        return Err(
            "Give at least one mark. To take them away, use computer__teach__clear.".into(),
        );
    }
    let marks = list
        .iter()
        .enumerate()
        .map(|(i, m)| mark_arg(m).map_err(|why| format!("Mark {}: {why}", i + 1)))
        .collect::<Result<Vec<_>, _>>()?;
    match marks_problem(&marks) {
        Some(why) => Err(why),
        None => Ok(marks),
    }
}

/// One mark: `kind`, then `node`, `nodes`, `x`, `y` and `text` as its kind
/// takes them.
fn mark_arg(m: &Value) -> Result<Mark<String>, String> {
    if !m.is_object() {
        return Err("a mark must be an object with a kind.".into());
    }
    let node = || ref_arg(m, "node");
    // Words to show: text, or none (none, or only spaces).
    let text = || -> Result<Option<String>, String> {
        match m.get("text") {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(t)) if has_words(t) => Ok(Some(t.trim().to_string())),
            Some(Value::String(_)) => Ok(None),
            Some(_) => Err("\"text\" must be text.".into()),
        }
    };
    match m.get("kind").and_then(Value::as_str) {
        Some("arrow") => Ok(Mark::Arrow { node: node()? }),
        Some("highlight") => Ok(Mark::Highlight { node: node()? }),
        Some("note") => Ok(Mark::Note {
            node: node()?,
            text: text()?.ok_or("a note needs text.")?,
        }),
        Some("steps") => {
            let nodes = m
                .get("nodes")
                .and_then(Value::as_array)
                .ok_or("steps need \"nodes\", a list of refs.")?;
            let nodes = nodes
                .iter()
                .map(|v| match v {
                    Value::String(s) if !s.trim().is_empty() => Ok(s.trim().to_string()),
                    Value::Number(n) => Ok(n.to_string()),
                    _ => Err("each step must be a node's ref.".to_string()),
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Mark::Steps { nodes })
        }
        Some("canvas_point") => Ok(Mark::CanvasPoint {
            node: node()?,
            x: point_coord(m, "x")?,
            y: point_coord(m, "y")?,
            text: text()?,
        }),
        _ => Err("the kind must be arrow, highlight, note, steps or canvas_point.".into()),
    }
}

/// A canvas point's `x` or `y`: points from the canvas's left or top edge.
fn point_coord(m: &Value, key: &str) -> Result<i32, String> {
    m.get(key)
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0 && *v <= f64::from(i32::MAX))
        .map(|v| v.round() as i32)
        .ok_or_else(|| format!("a canvas point needs \"{key}\", 0 or more."))
}
