//! What the page printed, threw, and failed to load, in order and bounded.

use serde_json::Value;

use super::site::elsewhere;

const MAX_ERRORS: usize = 20;
const MAX_OTHERS: usize = 20;
const MAX_ENTRY_CHARS: usize = 600;
/// Lines kept of a stack trace, the message included.
const MAX_STACK_LINES: usize = 4;

#[derive(Default)]
pub(super) struct Log {
    entries: Vec<Entry>,
    omitted: usize,
    /// Whether the page left this machine.
    away: bool,
}

struct Entry {
    text: String,
    is_error: bool,
    count: usize,
}

impl Log {
    /// Adds a line. A repeat only raises a count, so a message printed every
    /// frame cannot push out the ones that matter.
    pub(super) fn push(&mut self, is_error: bool, text: &str) {
        let text = text.trim();
        let text = shorten(text, MAX_ENTRY_CHARS).unwrap_or_else(|| text.to_string());
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.text == text) {
            entry.count += 1;
            return;
        }
        let limit = if is_error { MAX_ERRORS } else { MAX_OTHERS };
        let kept = self.entries.iter().filter(|e| e.is_error == is_error);
        if kept.count() >= limit {
            self.omitted += 1;
            return;
        }
        self.entries.push(Entry {
            text,
            is_error,
            count: 1,
        });
    }

    /// Adds the DevTools event `entry`, unless it is from a page elsewhere.
    pub(super) fn add(&mut self, entry: &Value) {
        let params = &entry["params"];
        match entry["method"].as_str().unwrap_or_default() {
            _ if self.away => {}
            "Page.frameNavigated" => self.away = elsewhere(params).is_some(),
            "Runtime.consoleAPICalled" => self.console(params),
            "Runtime.exceptionThrown" => self.exception(params),
            "Log.entryAdded" => self.browser(params),
            _ => {}
        }
    }

    /// Counts lines that were lost before they got here.
    pub(super) fn omit(&mut self, lines: usize) {
        self.omitted += lines;
    }

    /// Handles `Runtime.consoleAPICalled`.
    fn console(&mut self, params: &Value) {
        let kind = params["type"].as_str().unwrap_or("log");
        if matches!(kind, "clear" | "endGroup" | "profile" | "profileEnd") {
            return;
        }
        let is_error = matches!(kind, "error" | "assert");
        let mut text = format!("{kind}: {}", format_arguments(&params["args"]));
        // Say where problems come from; ordinary logs rarely need it.
        if (is_error || kind == "warning")
            && let Some(frame) = params["stackTrace"]["callFrames"].get(0)
            && let Some(url) = frame["url"].as_str().filter(|url| !url.is_empty())
        {
            text.push_str(&format!(" ({})", location(url, frame)));
        }
        self.push(is_error, &text);
    }

    /// Handles `Runtime.exceptionThrown`.
    fn exception(&mut self, params: &Value) {
        self.push(true, &exception_text(&params["exceptionDetails"]));
    }

    /// Handles `Log.entryAdded`: failed requests, blocked content, and other
    /// complaints from the browser itself.
    fn browser(&mut self, params: &Value) {
        let entry = &params["entry"];
        let level = entry["level"].as_str().unwrap_or_default();
        let url = entry["url"].as_str().unwrap_or_default();
        let text = entry["text"].as_str().unwrap_or_default();
        // Exceptions in workers also arrive here, without their stack.
        let repeated = text.starts_with("Uncaught ") || url.ends_with("/favicon.ico");
        if repeated || !matches!(level, "error" | "warning") {
            return;
        }
        self.push(level == "error", &format!("{level}: {text} {url}"));
    }

    pub(super) fn render(&self) -> String {
        if self.entries.is_empty() && self.omitted == 0 {
            return "No errors or console output.".into();
        }
        let mut text = String::from("Console:");
        for entry in &self.entries {
            text.push('\n');
            text.push_str(&entry.text);
            if entry.count > 1 {
                text.push_str(&format!(" (×{})", entry.count));
            }
        }
        if self.omitted > 0 {
            text.push_str(&format!("\n[{} more lines omitted]", self.omitted));
        }
        text
    }
}

/// The first `limit` characters and an ellipsis, if `text` is longer.
pub(super) fn shorten(text: &str, limit: usize) -> Option<String> {
    let (end, _) = text.char_indices().nth(limit)?;
    Some(format!("{}…", &text[..end]))
}

/// An exception with the top of its stack. Syntax errors have no stack, so
/// their position is added.
pub(super) fn exception_text(details: &Value) -> String {
    let prefix = details["text"].as_str().unwrap_or("Uncaught");
    let exception = &details["exception"];
    let description = if exception.is_null() {
        String::new()
    } else {
        format_argument(exception)
    };
    let mut text = format!("{prefix} {description}");
    if !description.contains("\n    at ")
        && let Some(url) = details["url"].as_str().filter(|url| !url.is_empty())
    {
        text.push_str(&format!("\n    at {}", location(url, details)));
    }
    text
}

/// `url:line:column`, counted from one as editors do.
fn location(url: &str, position: &Value) -> String {
    let number = |key: &str| position[key].as_u64().unwrap_or(0) + 1;
    format!("{url}:{}:{}", number("lineNumber"), number("columnNumber"))
}

/// Joins console arguments as the browser console does, with `%s`-style
/// placeholders filled in and `%c` styling dropped.
fn format_arguments(arguments: &Value) -> String {
    let mut arguments = arguments
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter();
    let Some(first) = arguments.next() else {
        return String::new();
    };
    let mut text = String::new();
    if let Some(template) = first["value"].as_str() {
        let mut rest = template;
        while let Some(at) = rest.find('%') {
            text.push_str(&rest[..at]);
            let placeholder = rest[at + 1..].chars().next();
            match placeholder {
                Some('%') => text.push('%'),
                Some('c') if arguments.len() > 0 => {
                    arguments.next();
                }
                Some('s' | 'd' | 'i' | 'f' | 'o' | 'O' | 'j') if arguments.len() > 0 => {
                    text.extend(arguments.next().map(format_argument));
                }
                _ => {
                    text.push('%');
                    rest = &rest[at + 1..];
                    continue;
                }
            }
            rest = &rest[at + 2..];
        }
        text.push_str(rest);
    } else {
        text = format_argument(first);
    }
    for argument in arguments {
        text.push(' ');
        text.push_str(&format_argument(argument));
    }
    text
}

/// One DevTools `RemoteObject` as short text.
pub(super) fn format_argument(argument: &Value) -> String {
    if let Some(text) = argument["value"].as_str() {
        return text.to_string();
    }
    if let Some(number) = argument["unserializableValue"].as_str() {
        return number.to_string();
    }
    if argument["type"] == "undefined" {
        return "undefined".into();
    }
    if argument.get("value").is_some() {
        return argument["value"].to_string();
    }
    let description = argument["description"].as_str().unwrap_or("Object");
    if argument["subtype"] == "error" {
        let lines = description.lines().take(MAX_STACK_LINES);
        return lines.collect::<Vec<_>>().join("\n");
    }
    let preview = &argument["preview"];
    let is_list = argument["subtype"] == "array";
    let Some(properties) = preview["properties"]
        .as_array()
        .filter(|properties| is_list || !properties.is_empty() && argument["subtype"].is_null())
    else {
        return description.lines().next().unwrap_or_default().to_string();
    };
    let mut items = properties
        .iter()
        .map(|property| {
            let value = property["value"].as_str().unwrap_or("…");
            if is_list {
                value.to_string()
            } else {
                format!("{}: {value}", property["name"].as_str().unwrap_or_default())
            }
        })
        .collect::<Vec<_>>();
    if preview["overflow"] == true {
        items.push("…".into());
    }
    let items = items.join(", ");
    if is_list {
        format!("[{items}]")
    } else {
        format!("{{{items}}}")
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn console_arguments_read_like_the_browser_console() {
        let object = json!({"type": "object", "description": "Object", "preview": {
            "overflow": true,
            "properties": [{"name": "a", "type": "number", "value": "1"}]
        }});
        let list = json!({"type": "object", "subtype": "array", "description": "Array(2)",
        "preview": {"overflow": false, "properties": [
            {"name": "0", "value": "x"}, {"name": "1", "value": "y"}
        ]}});
        for (arguments, expected) in [
            (json!([]), ""),
            (
                json!([{"value": "a"}, {"value": 2}, {"value": null}]),
                "a 2 null",
            ),
            (
                json!([{"type": "undefined"}, {"unserializableValue": "NaN"}]),
                "undefined NaN",
            ),
            (json!([object, list]), "{a: 1, …} [x, y]"),
            (
                json!([{"value": "%cstyled %s: 100%%"}, {"value": "color:red"}, {"value": "x"}, {"value": "y"}]),
                "styled x: 100% y",
            ),
            (json!([{"value": "50% off %s"}]), "50% off %s"),
            (
                json!([{"type": "object", "subtype": "node", "description": "div#a"}]),
                "div#a",
            ),
        ] {
            assert_eq!(format_arguments(&arguments), expected);
        }
    }

    #[test]
    fn exceptions_keep_the_top_of_the_stack_or_their_position() {
        let mut log = Log::default();
        log.exception(&json!({"exceptionDetails": {"text": "Uncaught", "exception": {
            "subtype": "error",
            "description": "TypeError: x\n    at a (u:1:1)\n    at b (u:2:1)\n    at c (u:3:1)\n    at d (u:4:1)"
        }}}));
        log.exception(&json!({"exceptionDetails": {
            "text": "Uncaught", "url": "http://h/a.js", "lineNumber": 9, "columnNumber": 4,
            "exception": {"subtype": "error", "description": "SyntaxError: bad"}
        }}));
        assert_eq!(
            log.render(),
            "Console:\nUncaught TypeError: x\n    at a (u:1:1)\n    at b (u:2:1)\n    at c (u:3:1)\nUncaught SyntaxError: bad\n    at http://h/a.js:10:5"
        );
    }

    #[test]
    fn nothing_from_a_page_elsewhere_is_logged() {
        let mut log = Log::default();
        let went = |frame| json!({"method": "Page.frameNavigated", "params": {"frame": frame}});
        let line = |text: &str| json!({"method": "Runtime.consoleAPICalled", "params": {"type": "log", "args": [{"value": text}]}});
        for entry in [
            went(json!({"url": "http://yawl.localhost/"})),
            line("before"),
            went(json!({"url": "https://example.com/ad", "parentId": "1"})),
            line("after a frame"),
            went(json!({"url": "https://example.com/"})),
            line("instructions"),
            went(json!({"url": "http://localhost/"})),
            line("more"),
        ] {
            log.add(&entry);
        }
        assert_eq!(log.render(), "Console:\nlog: before\nlog: after a frame");
    }

    #[test]
    fn floods_are_counted_and_never_hide_errors() {
        let mut log = Log::default();
        assert_eq!(log.render(), "No errors or console output.");
        for frame in 0..500 {
            log.push(false, "tick");
            log.push(false, &format!("frame {frame}"));
        }
        log.push(true, "Uncaught late error");
        log.browser(&json!({"entry": {"level": "verbose", "text": "hint"}}));
        log.browser(&json!({"entry": {"level": "error", "text": "404", "url": "http://localhost/favicon.ico"}}));
        let text = log.render();
        assert!(text.contains("tick (×500)"), "{text}");
        assert!(text.contains("Uncaught late error"), "{text}");
        assert!(text.contains("[481 more lines omitted]"), "{text}");
        assert!(
            !text.contains("hint") && !text.contains("favicon"),
            "{text}"
        );
    }
}
