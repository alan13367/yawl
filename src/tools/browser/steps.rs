//! The arguments of one call: the page to open, its size, and the steps.
//!
//! Small local models guess at formats. A guess is accepted only when its
//! meaning is certain; anything else is an error, because a step that was
//! ignored or misread would be reported to the model as done.

use std::time::Duration;

use serde_json::{Map, Value};

use super::{keys, site};

const MAX_STEPS: usize = 50;
/// The longest `hold` or wait.
const MAX_TIME_MS: u64 = 10_000;
const EXAMPLE: &str = r##"[{"fill": "#name", "text": "Ana"}, {"click": "text=Add"}]"##;
const ACTIONS: &str = "click, double_click, right_click, hover, drag, scroll, fill, press, wait_for, eval, or screenshot";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Size {
    pub(super) width: u64,
    pub(super) height: u64,
}

impl Size {
    /// Some vision models give positions in pixels and others, such as Qwen,
    /// on a scale of 0 to 1000 whatever the prompt says. Here both agree.
    pub(super) const DEFAULT: Self = Self {
        width: 1000,
        height: 1000,
    };
}

/// The sides of the viewport a call sets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct NewSize {
    width: Option<u64>,
    height: Option<u64>,
}

impl NewSize {
    /// The size these make of `current`.
    pub(super) fn over(self, current: Size) -> Size {
        Size {
            width: self.width.unwrap_or(current.width),
            height: self.height.unwrap_or(current.height),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Step {
    Open(String),
    Reload,
    Resize(NewSize),
    Click(String),
    Check { target: String, on: bool },
    DoubleClick(String),
    RightClick(String),
    Hover(String),
    Drag { from: String, to: String },
    Scroll(i64),
    Fill { field: String, text: String },
    Press { key: String, hold: Duration },
    Wait(Duration),
    WaitFor(String),
    Eval(String),
    Screenshot(String),
}

impl Step {
    pub(super) fn label(&self) -> String {
        let (action, target) = match self {
            Self::Open(target) => ("open", target.as_str()),
            Self::Reload => return "reload".into(),
            Self::Resize(_) => return "resize".into(),
            Self::Click(target) => ("click", target.as_str()),
            Self::Check { target, on } => (if *on { "check" } else { "uncheck" }, target.as_str()),
            Self::DoubleClick(target) => ("double_click", target.as_str()),
            Self::RightClick(target) => ("right_click", target.as_str()),
            Self::Hover(target) => ("hover", target.as_str()),
            Self::Drag { from, to } => return format!("drag {from} to {to}"),
            Self::Scroll(pixels) => return format!("scroll {pixels}"),
            Self::Fill { field, .. } => ("fill", field.as_str()),
            Self::Press { key, .. } => ("press", key.as_str()),
            Self::Wait(time) => return format!("wait {} ms", time.as_millis()),
            Self::WaitFor(selector) => ("wait_for", selector.as_str()),
            // The model wrote the script; repeating it only costs tokens.
            Self::Eval(_) => return "eval".into(),
            Self::Screenshot(area) => ("screenshot", area.as_str()),
        };
        format!("{action} {target}")
    }
}

/// The checked arguments of one call.
pub(super) struct Call {
    /// The address to load and the files behind it, or `None` to go on with
    /// the open page.
    pub(super) open: Option<(String, Option<site::Site>)>,
    pub(super) steps: Vec<Step>,
    pub(super) size: NewSize,
}

impl Call {
    pub(super) fn parse(args: &Value) -> Result<Self, String> {
        let open = match args.get("open") {
            None | Some(Value::Null) => None,
            Some(Value::String(open)) if open.is_empty() => None,
            Some(Value::String(open)) => Some(target(open)?),
            Some(_) => return Err("'open' must be a string".into()),
        };
        // An action next to `steps` must not be dropped while the call succeeds:
        // the model would believe it happened.
        let mut loose = args.as_object().cloned().unwrap_or_default();
        loose.retain(|name, value| {
            !matches!(name.as_str(), "open" | "steps" | "width" | "height") && !is_blank(value)
        });
        let mut steps = parse_steps(args.get("steps"))?;
        if let Some(name) = loose.keys().next() {
            if !steps.is_empty() {
                return Err(format!("nothing ran; '{name}' belongs inside 'steps'"));
            }
            steps = parse_steps(Some(&Value::Object(loose)))?;
        }
        Ok(Self {
            open,
            steps,
            size: parse_size(args)?,
        })
    }
}

pub(super) fn target(open: &str) -> Result<(String, Option<site::Site>), String> {
    let cwd = std::env::current_dir()
        .map_err(|error| format!("could not read the working directory: {error}"))?;
    site::target(open, &cwd)
}

fn parse_steps(steps: Option<&Value>) -> Result<Vec<Step>, String> {
    let parsed;
    let steps = match steps {
        None => return Ok(Vec::new()),
        Some(steps) if is_blank(steps) => return Ok(Vec::new()),
        // Some models send nested arrays as JSON text.
        Some(Value::String(text)) => {
            parsed = serde_json::from_str::<Value>(text).map_err(|error| {
                format!("nothing ran; 'steps' is not valid JSON ({error}); send an array such as {EXAMPLE}")
            })?;
            &parsed
        }
        Some(steps) => steps,
    };
    let steps = match steps {
        Value::Array(steps) => steps.as_slice(),
        Value::Object(_) => std::slice::from_ref(steps),
        _ => return Err(format!("'steps' must be an array, such as {EXAMPLE}")),
    };
    let mut parsed = Vec::new();
    for (index, step) in steps.iter().enumerate() {
        let step = parse_step(step)
            .map_err(|error| format!("nothing ran; step {}: {error}", index + 1))?;
        parsed.extend(step);
    }
    if parsed.len() > MAX_STEPS {
        return Err(format!("'steps' takes at most {MAX_STEPS} steps"));
    }
    Ok(parsed)
}

/// Reads one step. Models like to add a look at the result to an action, which
/// has only one sensible order, so that makes several steps.
fn parse_step(step: &Value) -> Result<Vec<Step>, String> {
    const LOOKS: [&str; 3] = ["wait_for", "eval", "screenshot"];
    let mut fields = unpack(
        step.as_object()
            .ok_or_else(|| format!("must be an object with {ACTIONS}"))?,
    );
    let size = parse_size(step)?;
    fields.retain(|name, _| !matches!(name.as_str(), "width" | "height"));
    let resize = (size != NewSize::default()).then_some(Step::Resize(size));
    // Small models fill in every field, so one without a value is ignored. Two
    // kinds mean something, though: a lone `screenshot` or `reload`, and the
    // empty text that clears a field.
    let alone = fields.len() == 1;
    let fills = has(&fields, "fill");
    let typed = fields
        .keys()
        .any(|name| is_text(name) && has(&fields, name));
    fields.retain(|name, value| {
        !is_blank(value)
            || (alone && is_plain(name))
            || (fills && !typed && is_text(name) && !value.is_null())
    });
    let mut actions = Vec::new();
    let mut details = Details::default();
    for (name, value) in &fields {
        let name = name.as_str();
        let value = match value {
            Value::String(value) => value.clone(),
            Value::Number(value) => value.to_string(),
            Value::Null | Value::Bool(true) if is_plain(name) => String::new(),
            _ => return Err(format!("'{name}' must be a string, such as {EXAMPLE}")),
        };
        // A detail without its action would hide that the model expects
        // something else to happen.
        let detail = match name {
            "hold" if !fields.contains_key("press") => {
                return Err(
                    r#"'hold' goes in the same step as press, such as {"press": "ArrowRight", "hold": 2000}"#
                        .into(),
                );
            }
            "to" if !fields.contains_key("drag") => return Err("'to' goes only with drag".into()),
            _ if is_text(name) && !fills => {
                return Err(format!(
                    "'{name}' is only what fill types; to act, use {EXAMPLE}"
                ));
            }
            "hold" => &mut details.hold,
            "to" => &mut details.to,
            _ if is_text(name) => &mut details.text,
            _ => {
                actions.push((name, value));
                continue;
            }
        };
        if detail.as_ref().is_some_and(|other| *other != value) {
            return Err("fill takes one 'text', and this step has two".into());
        }
        *detail = Some(value);
    }
    actions.sort_by_key(|(name, _)| LOOKS.iter().position(|look| look == name));
    let names = actions.iter().map(|(name, _)| *name).collect::<Vec<_>>();
    match names.as_slice() {
        [] if resize.is_none() => return Err(format!("needs {ACTIONS}")),
        // With nothing before them, a script may start what is waited for, or
        // look at it.
        [first, second, ..] if !LOOKS.contains(second) || names.starts_with(&LOOKS[..2]) => {
            return Err(format!(
                "'{first}' and '{second}' must be separate steps, such as {EXAMPLE}"
            ));
        }
        _ => {}
    }
    let actions = actions
        .into_iter()
        .map(|(name, value)| parse_action(name, value, &details));
    resize.map(Ok).into_iter().chain(actions).collect()
}

/// Turns `{"fill": {"selector": "#name", "text": "Ana"}}`, which many models
/// write, into `{"fill": "#name", "text": "Ana"}`. Choosing from a list is
/// filling it in, and what to choose may be called an option.
fn unpack(fields: &Map<String, Value>) -> Map<String, Value> {
    let mut plain = fields.clone();
    if !has(fields, "fill")
        && let Some(list) = plain.remove("select")
    {
        plain.insert("fill".into(), list);
    }
    if let Some(Value::Array(ends)) = plain.get("drag")
        && let Some((from, to)) = match ends.as_slice() {
            [from, to] => place(from).zip(place(to)),
            [x, y, to_x, to_y] => position(x, y).zip(position(to_x, to_y)),
            _ => None,
        }
    {
        let both = format!("{from} to {to}");
        plain.insert("drag".into(), both.into());
    }
    for (action, value) in &plain.clone() {
        let Value::Object(inner) = value else {
            continue;
        };
        let (details, mut targets): (Vec<_>, Vec<_>) = inner
            .iter()
            .partition(|(name, _)| is_text(name) || matches!(name.as_str(), "hold" | "to"));
        targets.extend(fields.get_key_value("selector"));
        // With any other number, or a name that may say how rather than what,
        // the meaning is a guess. So is a detail given twice.
        if let [(name, target)] = targets.as_slice()
            && is_target(action, name)
            && !details.iter().any(|(name, _)| has(&plain, name))
        {
            plain.insert(action.clone(), (*target).clone());
            plain.remove("selector");
            plain.extend(details.into_iter().map(|(k, v)| (k.clone(), v.clone())));
        }
    }
    for name in [
        "click",
        "double_click",
        "right_click",
        "hover",
        "drag",
        "to",
    ] {
        if let Some(place) = plain.get(name).and_then(place) {
            plain.insert(name.into(), place.into());
        }
    }
    plain
}

/// A selector, or a position written as `[x, y]` or `{"x": x, "y": y}`.
fn place(value: &Value) -> Option<String> {
    match value {
        Value::String(place) => Some(place.clone()),
        Value::Array(at) => match at.as_slice() {
            [x, y] => position(x, y),
            _ => None,
        },
        Value::Object(at) if at.len() == 2 => position(at.get("x")?, at.get("y")?),
        _ => None,
    }
}

fn position(x: &Value, y: &Value) -> Option<String> {
    (x.is_number() && y.is_number()).then(|| format!("{x},{y}"))
}

/// Whether `name`, inside the object given for `action`, is what it acts on.
fn is_target(action: &str, name: &str) -> bool {
    matches!(
        (action, name),
        (_, "selector" | "target" | "path")
            | ("press", "key")
            | ("eval", "script" | "code" | "expression")
            | ("wait_for", "ms" | "milliseconds")
            | ("scroll", "y" | "down" | "pixels")
            | ("drag", "from")
            | ("open", "url")
    )
}

/// Whether a field holds what `fill` types or chooses.
fn is_text(name: &str) -> bool {
    matches!(name, "text" | "value" | "option" | "options")
}

/// Whether an action needs no value.
fn is_plain(name: &str) -> bool {
    matches!(name, "screenshot" | "reload")
}

fn is_blank(value: &Value) -> bool {
    value.is_null() || value == "" || value == 0
}

fn has(fields: &Map<String, Value>, name: &str) -> bool {
    fields.get(name).is_some_and(|value| !is_blank(value))
}

/// What some actions take besides their target.
#[derive(Default)]
struct Details {
    /// What `fill` types.
    text: Option<String>,
    /// How long `press` holds the key.
    hold: Option<String>,
    /// Where `drag` ends, when that is given apart.
    to: Option<String>,
}

fn parse_action(name: &str, value: String, details: &Details) -> Result<Step, String> {
    if value.trim().is_empty() && name != "press" && !is_plain(name) {
        return Err(format!("'{name}' is empty"));
    }
    Ok(match name {
        "open" => Step::Open(value),
        "reload" => Step::Reload,
        "press" if keys::reloads(&value) => Step::Reload,
        "click" => Step::Click(value),
        "check" | "uncheck" => Step::Check {
            target: value,
            on: name == "check",
        },
        "double_click" => Step::DoubleClick(value),
        "right_click" => Step::RightClick(value),
        "hover" => Step::Hover(value),
        "drag" => {
            let (from, to) = match &details.to {
                Some(to) => (value.as_str(), to.as_str()),
                None => value
                    .split_once(" to ")
                    .ok_or("drag takes two places, such as #card to #bin or 50,50 to 200,80")?,
            };
            Step::Drag {
                from: from.trim().into(),
                to: to.trim().into(),
            }
        }
        "scroll" => Step::Scroll(
            value
                .parse()
                .map_err(|_| "scroll takes whole pixels, such as 600 or -600")?,
        ),
        "fill" => Step::Fill {
            field: value,
            text: details.text.clone().ok_or("fill needs 'text'")?,
        },
        "press" => Step::Press {
            key: value,
            hold: match &details.hold {
                Some(hold) => parse_time("hold", hold)?,
                None => Duration::ZERO,
            },
        },
        "wait_for" if value.parse::<f64>().is_ok() => Step::Wait(parse_time(name, &value)?),
        "wait_for" => Step::WaitFor(value),
        "eval" => Step::Eval(value),
        "screenshot" if matches!(value.as_str(), "" | "true") => {
            Step::Screenshot("viewport".into())
        }
        "screenshot" => Step::Screenshot(value),
        _ => {
            return Err(format!(
                "unknown action '{name}'; use {ACTIONS}, such as {EXAMPLE}"
            ));
        }
    })
}

fn parse_time(name: &str, time: &str) -> Result<Duration, String> {
    time.parse()
        .ok()
        .filter(|time| *time <= MAX_TIME_MS)
        .map(Duration::from_millis)
        .ok_or_else(|| format!("'{name}' takes up to {MAX_TIME_MS} milliseconds"))
}

fn parse_size(args: &Value) -> Result<NewSize, String> {
    let side = |key: &str| match args.get(key) {
        None => Ok(None),
        Some(value) if is_blank(value) => Ok(None),
        Some(value) => value
            .as_u64()
            .filter(|value| (200..=2560).contains(value))
            .map(Some)
            .ok_or_else(|| format!("'{key}' must be an integer between 200 and 2560")),
    };
    Ok(NewSize {
        width: side("width")?,
        height: side("height")?,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn parse(steps: Value) -> Result<Vec<Step>, String> {
        parse_steps(Some(&steps))
    }

    #[test]
    fn steps_take_one_action_each() {
        let steps = parse(json!([
            {"click": "#add", "hover": null, "eval": "", "text": "", "scroll": 0},
            {"fill": "#name", "text": ""},
            {"fill": "#age", "value": 7},
            {"screenshot": true},
        ]));
        assert_eq!(
            steps.unwrap(),
            [
                Step::Click("#add".into()),
                Step::Fill {
                    field: "#name".into(),
                    text: String::new()
                },
                Step::Fill {
                    field: "#age".into(),
                    text: "7".into()
                },
                Step::Screenshot("viewport".into()),
            ]
        );
        assert_eq!(
            parse(json!(r#"[{"press":"Enter"}]"#)).unwrap(),
            [Step::Press {
                key: "Enter".into(),
                hold: Duration::ZERO
            }]
        );
        let steps = parse(json!([
            {"drag": "#a to 10,20"},
            {"drag": "#a", "to": "10,20"},
            {"wait_for": 300},
            {"scroll": -300},
            {"scroll": "40"},
            {"press": "ArrowUp", "hold": 250},
        ]));
        assert_eq!(
            steps.unwrap(),
            [
                Step::Drag {
                    from: "#a".into(),
                    to: "10,20".into()
                },
                Step::Drag {
                    from: "#a".into(),
                    to: "10,20".into()
                },
                Step::Wait(Duration::from_millis(300)),
                Step::Scroll(-300),
                Step::Scroll(40),
                Step::Press {
                    key: "ArrowUp".into(),
                    hold: Duration::from_millis(250)
                },
            ]
        );
        assert_eq!(
            parse(json!({"click": "#a"})).unwrap(),
            [Step::Click("#a".into())]
        );
        let name = |text: &str| Step::Fill {
            field: "#name".into(),
            text: text.into(),
        };
        let steps = parse(json!([
            {"fill": {"selector": "#name", "text": "Ana"}},
            {"fill": {"path": "#name", "value": "Bo"}},
            {"fill": {"text": "Cy"}, "selector": "#name"},
            {"press": {"key": "a", "hold": 9}},
            {"screenshot": ""},
            {"screenshot": "true"},
            {"press": "Control+r"},
            {"press": "F5"},
            {"reload": true},
            {"open": "index.html"},
            {"select": "#name", "value": "Di"},
            {"select": {"selector": "#name", "options": "Ed"}},
            {"drag": ["#a", "#b"]},
            {"uncheck": "#a"},
            {"screenshot": "full", "width": 390},
            {"width": 1280, "height": 800},
        ]));
        assert_eq!(
            steps.unwrap(),
            [
                name("Ana"),
                name("Bo"),
                name("Cy"),
                Step::Press {
                    key: "a".into(),
                    hold: Duration::from_millis(9)
                },
                Step::Screenshot("viewport".into()),
                Step::Screenshot("viewport".into()),
                Step::Reload,
                Step::Reload,
                Step::Reload,
                Step::Open("index.html".into()),
                name("Di"),
                name("Ed"),
                Step::Drag {
                    from: "#a".into(),
                    to: "#b".into()
                },
                Step::Check {
                    target: "#a".into(),
                    on: false
                },
                Step::Resize(NewSize {
                    width: Some(390),
                    height: None
                }),
                Step::Screenshot("full".into()),
                Step::Resize(NewSize {
                    width: Some(1280),
                    height: Some(800)
                }),
            ]
        );
        // An action comes before a look at its result.
        assert_eq!(
        parse(
            json!([{"screenshot": "full", "eval": "n", "press": "a", "wait_for": "#b", "hold": 9}])
        )
        .unwrap(),
        [
            Step::Press {
                key: "a".into(),
                hold: Duration::from_millis(9)
            },
            Step::WaitFor("#b".into()),
            Step::Eval("n".into()),
            Step::Screenshot("full".into()),
        ]
    );
        assert_eq!(parse_steps(None), Ok(Vec::new()));
        for (steps, message) in [
            (
                json!([{"click": "#a", "press": "b"}]),
                "nothing ran; step 1: 'click' and 'press' must be separate steps",
            ),
            (
                json!([{"click": "#a"}, {"tap": "#b"}]),
                "step 2: unknown action 'tap'",
            ),
            (json!([{"fill": "#a"}]), "fill needs 'text'"),
            (
                json!([{"screenshot": "viewport", "text": "click Add twice"}]),
                "'text' is only what fill types; to act, use",
            ),
            (json!([{"click": ["#a"]}]), "must be a string"),
            (json!([{"click": {"x": 1, "y": "2"}}]), "must be a string"),
            (json!([{"timeout": 60}]), "unknown action 'timeout'"),
            (
                json!([{"click": "#a", "to": "#b"}]),
                "'to' goes only with drag",
            ),
            (json!([{"wait_for": 60_000}]), "up to 10000"),
            (json!([{"drag": "#a"}]), "drag takes two places"),
            (
                json!([{"click": "#a", "hold": 100}]),
                "'hold' goes in the same step as press",
            ),
            (json!([{"press": "a", "hold": 60_000}]), "up to 10000"),
            (json!([{"scroll": "down"}]), "such as 600 or -600"),
            (json!([{"eval": " "}]), "'eval' is empty"),
            (json!([{}]), "needs click"),
            (json!("3"), "must be an array"),
            (
                json!(r##"[{"drag": "#a" to "#b"}]"##),
                "'steps' is not valid JSON (expected `,` or `}` at line 1 column 16)",
            ),
        ] {
            let error = parse(steps).unwrap_err();
            assert!(error.contains(message), "{error}");
        }
    }

    #[test]
    fn blank_fields_change_nothing() {
        let press = |hold| Step::Press {
            key: "Enter".into(),
            hold: Duration::from_millis(hold),
        };
        let fill = |text: &str| Step::Fill {
            field: "#a".into(),
            text: text.into(),
        };
        for (step, expected) in [
            (
                json!({"press": "Enter", "fill": "", "text": "", "to": ""}),
                press(0),
            ),
            (
                json!({"press": "Enter", "hold": 5, "fill": "", "text": ""}),
                press(5),
            ),
            (
                json!({"drag": "#a to #b", "fill": "", "text": "", "hold": 0}),
                Step::Drag {
                    from: "#a".into(),
                    to: "#b".into(),
                },
            ),
            (
                json!({"click": "#a", "fill": null, "text": null}),
                Step::Click("#a".into()),
            ),
            (
                json!({"fill": "#a", "text": "Ana", "value": ""}),
                fill("Ana"),
            ),
            (
                json!({"fill": "#a", "text": "Ana", "value": "Ana"}),
                fill("Ana"),
            ),
            (json!({"fill": "#a", "text": 0}), fill("0")),
            (json!({"fill": "#a", "text": "", "hold": 0}), fill("")),
            (json!({"fill": "", "select": "#a", "value": "x"}), fill("x")),
        ] {
            assert_eq!(parse(json!([step])), Ok(vec![expected]), "{step}");
        }
    }

    #[test]
    fn positions_may_be_numbers() {
        for step in [
            json!({"drag": "640,450 to 840,430.5"}),
            json!({"drag": [640, 450, 840, 430.5]}),
            json!({"drag": [[640, 450], {"x": 840, "y": 430.5}]}),
            json!({"drag": ["640,450", [840, 430.5]]}),
            json!({"drag": [640, 450], "to": [840, 430.5]}),
            json!({"drag": {"from": [640, 450], "to": {"x": 840, "y": 430.5}}}),
        ] {
            let expected = Step::Drag {
                from: "640,450".into(),
                to: "840,430.5".into(),
            };
            assert_eq!(parse(json!([step])), Ok(vec![expected]), "{step}");
        }
        for step in [json!({"click": [5, 6]}), json!({"click": {"x": 5, "y": 6}})] {
            let expected = Step::Click("5,6".into());
            assert_eq!(parse(json!([step])), Ok(vec![expected]), "{step}");
        }
    }

    #[test]
    fn a_guess_at_the_meaning_is_an_error() {
        for (step, message) in [
            (
                json!({"fill": "#a", "text": "Ana", "value": "Bo"}),
                "fill takes one 'text'",
            ),
            (json!({"fill": "#a", "text": null}), "fill needs 'text'"),
            (
                json!({"wait_for": {"hidden": "#spinner"}}),
                "'wait_for' must be a string",
            ),
            (json!({"scroll": {"up": 300}}), "'scroll' must be a string"),
            (json!({"drag": [640, 450]}), "drag takes two places"),
            (json!({"drag": [1, 2, 3]}), "'drag' must be a string"),
            (json!({"click": ["#a", "#b"]}), "'click' must be a string"),
            (json!({"click": {"x": 5}}), "'click' must be a string"),
            (json!({"scroll": {"x": 300}}), "'scroll' must be a string"),
            (
                json!({"screenshot": {"fullPage": true}}),
                "'screenshot' must be a string",
            ),
            (
                json!({"fill": {"selector": "#a", "text": "x"}, "text": "y"}),
                "'fill' must be a string",
            ),
            // The script may start what is waited for, or look at it.
            (
                json!({"eval": "start()", "wait_for": "#done"}),
                "'wait_for' and 'eval' must be separate steps",
            ),
            (
                json!({"eval": "start()", "wait_for": 500, "screenshot": "full"}),
                "'wait_for' and 'eval' must be separate steps",
            ),
        ] {
            let error = parse(json!([step])).unwrap_err();
            assert!(error.contains(message), "{step}: {error}");
        }
        assert_eq!(
            parse(json!([{"scroll": {"y": 300}}, {"wait_for": {"ms": 5}}])),
            Ok(vec![
                Step::Scroll(300),
                Step::Wait(Duration::from_millis(5))
            ])
        );
    }

    #[test]
    fn an_action_outside_steps_is_never_dropped() {
        let steps = |args| Call::parse(&args).map(|call| call.steps);
        assert_eq!(
            steps(json!({"eval": "1", "steps": [], "width": 500, "hover": ""})),
            Ok(vec![Step::Eval("1".into())])
        );
        for (args, message) in [
            (
                json!({"eval": "1", "steps": [{"click": "#a"}]}),
                "'eval' belongs inside 'steps'",
            ),
            (
                json!({"hold": "10000"}),
                "'hold' goes in the same step as press",
            ),
            (json!({"url": "index.html"}), "unknown action 'url'"),
        ] {
            let error = steps(args).unwrap_err();
            assert!(error.contains(message), "{error}");
        }
    }

    #[test]
    fn the_viewport_has_sane_limits() {
        let size = |args| parse_size(&args).map(|size| size.over(Size::DEFAULT));
        assert_eq!(
            size(json!({})),
            Ok(Size {
                width: 1000,
                height: 1000
            })
        );
        assert_eq!(size(json!({"width": 390})).unwrap().width, 390);
        assert!(size(json!({"width": 10})).is_err());
        assert!(size(json!({"height": "720"})).is_err());
    }
}
