//! What a call did as plain data, for a window that lays it out itself.

use std::time::Instant;

use serde_json::Value;

use super::calls::{
    arg_ids, bool_arg, display_open, display_path, generic_summary, join_labels, labeled_id,
    string_arg,
};
use super::{SubagentLabel, ToolLine};
use crate::chat::DiffKind;
use crate::desktop::{Brief, Line, Tone, Tool, ToolKind, ToolStatus};
use crate::text::{Tabs, sanitize_line};

/// `target` is at most this long, so a large script stays cheap to lay out.
const TARGET_CHARS: usize = 400;

pub(in crate::tui) fn brief(
    name: &str,
    raw_args: &str,
    output: &str,
    status: ToolStatus,
    labels: &[SubagentLabel],
) -> Brief {
    let parsed = serde_json::from_str::<Value>(raw_args).ok();
    let args = parsed.as_ref();
    let text = |key: &str| string_arg(args, key).unwrap_or_default().to_string();
    let path = || display_path(string_arg(args, "path").unwrap_or("?"));
    let one = || labeled_id(string_arg(args, "id").unwrap_or("?"), labels);
    let several = || join_labels(&arg_ids(args), labels);
    let mut lines = None;
    // The verbs while the call runs and once it is done.
    let (kind, running, done, target) = match name {
        "read_file" => (ToolKind::Read, "Reading", "Read", path()),
        "read_skill" => (ToolKind::Read, "Reading skill", "Read skill", text("name")),
        "list_files" => (ToolKind::Search, "Listing", "Listed", path()),
        "search_files" => (
            ToolKind::Search,
            "Searching for",
            "Searched for",
            text("pattern"),
        ),
        "edit_file" => {
            lines = Some(edited_lines(args));
            (ToolKind::Edit, "Editing", "Edited", path())
        }
        "write_file" => {
            // What an overwritten file lost is not known any more.
            if output.starts_with("created ") {
                let content = string_arg(args, "content").unwrap_or_default();
                lines = Some((content.lines().count(), 0));
            }
            (ToolKind::Edit, "Writing", "Wrote", path())
        }
        "shell" if bool_arg(args, "background") == Some(true) => {
            (ToolKind::Run, "Starting", "Started", text("command"))
        }
        "shell" => {
            let command = string_arg(args, "command").unwrap_or(raw_args);
            (ToolKind::Run, "Running", "Ran", command.to_string())
        }
        "shell_output" => (ToolKind::Run, "Waiting for", "Checked", text("id")),
        "shell_list" => (
            ToolKind::Run,
            "Listing",
            "Listed",
            "background commands".into(),
        ),
        "shell_stop" => (ToolKind::Run, "Stopping", "Stopped", text("id")),
        "web_search" => (
            ToolKind::Web,
            "Searching the web for",
            "Searched the web for",
            text("query"),
        ),
        "web_fetch" => (ToolKind::Web, "Opening", "Opened", text("url")),
        "browser" => {
            let page =
                string_arg(args, "open").map_or_else(|| "the open page".into(), display_open);
            (ToolKind::Web, "Testing", "Tested", page)
        }
        "subagent_spawn" => {
            let name = string_arg(args, "name").unwrap_or("a subagent");
            (ToolKind::Subagent, "Starting", "Started", name.to_string())
        }
        "subagent_send" => (ToolKind::Subagent, "Messaging", "Messaged", one()),
        "subagent_wait" => (ToolKind::Subagent, "Waiting for", "Waited for", several()),
        "subagent_cancel" => (ToolKind::Subagent, "Stopping", "Stopped", several()),
        "subagent_list" => (
            ToolKind::Subagent,
            "Checking",
            "Checked",
            "subagents".into(),
        ),
        crate::tools::USER_INPUT_TOOL_NAME => {
            (ToolKind::Other, "Asking", "Asked", "you a question".into())
        }
        crate::tools::DEFINE_TOOL_NAME => {
            (ToolKind::Other, "Saving tool", "Saved tool", text("name"))
        }
        _ => {
            let summary = generic_summary(args, raw_args);
            let target = format!("{name} {summary}");
            (ToolKind::Other, "Calling", "Called", target)
        }
    };
    Brief {
        kind,
        verb: if status == ToolStatus::Running {
            running
        } else {
            done
        },
        target: short(&target),
        lines: lines.filter(|_| status == ToolStatus::Done),
        status,
    }
}

/// One line, cut to a length that can still fill a wide window.
fn short(target: &str) -> String {
    let first = target.trim().lines().next().unwrap_or_default();
    let more = target.trim().lines().nth(1).is_some();
    let mut line = sanitize_line(first, Tabs::Space);
    if more {
        line.push_str(" …");
    }
    crate::text::ellipsize(&line, TARGET_CHARS)
}

fn edited_lines(args: Option<&Value>) -> (usize, usize) {
    let edits = args.and_then(|args| args.get("edits"));
    let edits = edits.and_then(Value::as_array).into_iter().flatten();
    args.into_iter()
        .chain(edits)
        .map(|edit| {
            let old = string_arg(Some(edit), "old_string").unwrap_or_default();
            let new = string_arg(Some(edit), "new_string").unwrap_or_default();
            crate::chat::edit_diff(old, new)
        })
        .fold((0, 0), |(added, removed), diff| {
            let count = |kind| diff.iter().filter(|line| line.kind == kind).count();
            (
                added + count(DiffKind::Added),
                removed + count(DiffKind::Removed),
            )
        })
}

pub(in crate::tui) fn plain_line(line: ToolLine) -> Line {
    Line {
        text: sanitize_line(&line.text, Tabs::Space),
        tone: match line.tone {
            super::Tone::Header => Tone::Strong,
            super::Tone::Output => Tone::Normal,
            super::Tone::Muted => Tone::Muted,
            super::Tone::Added => Tone::Added,
            super::Tone::Removed => Tone::Removed,
            super::Tone::Error => Tone::Error,
        },
    }
}

/// `running_since` is set while the call runs.
pub(in crate::tui) fn plain_tool(
    (name, args, output): (&str, &str, &str),
    is_error: bool,
    running_since: Option<Instant>,
    labels: &[SubagentLabel],
) -> Tool {
    let running = running_since.is_some();
    let lines = super::plain_lines(name, args, output, is_error, running, labels);
    let mut lines = lines.into_iter().map(plain_line);
    let title = lines
        .next()
        .map_or_else(|| sanitize_line(name, Tabs::Space), |line| line.text);
    let mut lines = lines
        .skip_while(|line| line.text.trim().is_empty())
        .collect::<Vec<_>>();
    while lines.last().is_some_and(|line| line.text.trim().is_empty()) {
        lines.pop();
    }
    let status = status(running, is_error);
    Tool {
        brief: brief(name, args, output, status, labels),
        title,
        lines,
        status,
        elapsed: running_since.map(|started| started.elapsed()),
        images: 0,
        subagent: None,
    }
}

pub(in crate::tui) fn status(running: bool, is_error: bool) -> ToolStatus {
    match (running, is_error) {
        (true, _) => ToolStatus::Running,
        (false, true) => ToolStatus::Failed,
        (false, false) => ToolStatus::Done,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_names_its_file_and_counts_lines() {
        let args = r#"{"path":"a.rs","edits":[{"old_string":"a\nb","new_string":"a\nc\nd"}]}"#;
        let done = brief("edit_file", args, "", ToolStatus::Done, &[]);
        assert_eq!((done.kind, done.verb), (ToolKind::Edit, "Edited"));
        assert!(done.target.ends_with("a.rs"));
        assert_eq!(done.lines, Some((2, 1)));
        let failed = brief("edit_file", args, "", ToolStatus::Failed, &[]);
        assert_eq!(failed.lines, None);
    }

    #[test]
    fn a_script_is_cut_to_its_first_line() {
        let args = r#"{"command":"cargo test\necho done"}"#;
        let running = brief("shell", args, "", ToolStatus::Running, &[]);
        assert_eq!(
            (running.verb, running.target.as_str()),
            ("Running", "cargo test …")
        );
    }
}
