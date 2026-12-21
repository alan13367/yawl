//! The subagent dashboard, and the view that takes over one of them.

mod dashboard;
mod takeover;
pub(super) mod window;

use crate::desktop::ToolStatus;
use crate::subagent::{RunOutcome, SubagentSnapshot, SubagentStatus, summary_line};

use self::dashboard::Dashboard;
use self::takeover::Takeover;
use super::events::{Event, Key};
use super::input::Editor;
use super::{ViewState, markdown, tool_view};

pub(super) enum SubagentView {
    Dashboard(Dashboard),
    Takeover(Takeover),
}

pub(super) fn open_dashboard(state: &mut ViewState) {
    refresh(state);
    if state.subagent_snapshots.is_empty() {
        state.subagent_view = None;
        state.notice(empty_dashboard_message(state.subagents_enabled));
        return;
    }
    let dashboard = Dashboard::at(&state.subagent_snapshots, None);
    state.subagent_view = Some(SubagentView::Dashboard(dashboard));
    state.picker = None;
}

fn empty_dashboard_message(subagents_enabled: bool) -> &'static str {
    if subagents_enabled {
        "No tracked subagents. The dashboard opens once the model spawns one."
    } else {
        "Subagents are off. Enable them with /settings subagents on, then ask the model to spawn one."
    }
}

pub(super) fn refresh(state: &mut ViewState) {
    let selected = match state.subagent_view.as_ref() {
        Some(SubagentView::Takeover(takeover)) => Some(takeover.id()),
        _ => None,
    };
    (state.subagent_snapshots, state.subagent_tokens) =
        state.subagent_manager.display_snapshots(selected);
    if let Some(SubagentView::Dashboard(dashboard)) = state.subagent_view.as_mut() {
        dashboard.follow(&state.subagent_snapshots);
    }
}

/// Routes SIGINT, which Ctrl+C raises while the terminal keeps signals on, to
/// the shown subagent. Returns whether the subagent view consumed it, so that
/// it does not stop the main turn and every other subagent.
pub(super) fn handle_interrupt(state: &mut ViewState, editor: &mut Editor) -> bool {
    if state.subagent_view.is_none() {
        return false;
    }
    handle_event(state, editor, Event::Key(Key::Ctrl('c')));
    true
}

pub(super) fn handle_event(state: &mut ViewState, editor: &mut Editor, event: Event) {
    let Some(mut view) = state.subagent_view.take() else {
        return;
    };
    // These views take every event, so ticks must drive their spinners here.
    if matches!(event, Event::Tick) {
        state.spinner_tick = state.spinner_tick.wrapping_add(1);
    }
    // `None` stays in this view.
    let next = match &mut view {
        SubagentView::Dashboard(dashboard) => match dashboard.handle(state, event) {
            dashboard::Next::Stay => None,
            dashboard::Next::Close => Some(None),
            dashboard::Next::Open(id) => Some(Some(take_over(state, id))),
        },
        SubagentView::Takeover(takeover) => match takeover.handle(state, editor, event) {
            takeover::Next::Stay => None,
            takeover::Next::Back => {
                let id = Some(takeover.id());
                let dashboard = Dashboard::at(&state.subagent_snapshots, id);
                Some(Some(SubagentView::Dashboard(dashboard)))
            }
            takeover::Next::Switch(id) => Some(Some(take_over(state, id))),
        },
    };
    state.subagent_view = match next {
        Some(next) => {
            // What was typed belongs to the view it was typed in.
            editor.clear();
            next
        }
        None => Some(view),
    };
    refresh(state);
}

fn take_over(state: &ViewState, id: String) -> SubagentView {
    SubagentView::Takeover(Takeover::new(id, state.tools_expanded))
}

pub(super) fn render(
    state: &mut ViewState,
    editor: &Editor,
    columns: usize,
    rows: usize,
) -> (Vec<String>, (usize, usize)) {
    let view = state
        .subagent_view
        .as_mut()
        .expect("subagent rendering requires an active view");
    match view {
        SubagentView::Dashboard(dashboard) => dashboard.render(
            &state.subagent_snapshots,
            state.accent_color,
            state.selection_color,
            columns,
            rows,
        ),
        SubagentView::Takeover(takeover) => {
            let context = takeover::Context {
                snapshots: &state.subagent_snapshots,
                hide_reasoning: state.chat.hide_reasoning,
                accent_color: state.accent_color,
                spinner_tick: state.spinner_tick,
            };
            takeover.render(&context, editor, columns, rows)
        }
    }
}

fn snapshot_by_id<'a>(snapshots: &'a [SubagentSnapshot], id: &str) -> Option<&'a SubagentSnapshot> {
    snapshots.iter().find(|it| it.id.as_str() == id)
}

/// The subagent before or after `id` in the dashboard, around its ends.
fn neighbor<'a>(snapshots: &'a [SubagentSnapshot], id: &str, forward: bool) -> Option<&'a str> {
    let index = snapshots.iter().position(|it| it.id.as_str() == id)?;
    let step = if forward { 1 } else { snapshots.len() - 1 };
    let next = snapshots[(index + step) % snapshots.len()].id.as_str();
    (next != id).then_some(next)
}

/// The colors of a run's state: green while it works, and for how it ended.
fn state_color(snapshot: &SubagentSnapshot) -> &'static str {
    match (snapshot.status, snapshot.latest_outcome) {
        (SubagentStatus::Queued, _) => "\x1b[90m",
        (SubagentStatus::Canceling, _) => "\x1b[33m",
        (status, _) if status.is_active() => "\x1b[32m",
        (_, Some(RunOutcome::Interrupted)) => "\x1b[33m",
        _ if snapshot.has_failed() => "\x1b[31m",
        _ => "\x1b[36m",
    }
}

/// What a subagent does now, or how its last run ended, on one line.
fn headline(snapshot: &SubagentSnapshot) -> String {
    match snapshot.status {
        SubagentStatus::Queued => "Waiting for a free slot".into(),
        SubagentStatus::Starting => "Starting".into(),
        SubagentStatus::Canceling => "Stopping".into(),
        SubagentStatus::Running => match &snapshot.current_tool {
            Some(tool) => {
                let running = ToolStatus::Running;
                let brief = tool_view::brief(&tool.name, &tool.arguments, "", running, &[]);
                format!("{} {}", brief.verb, brief.target)
            }
            None => match snapshot.current_activity.as_str() {
                "" | "sending" => "Waiting for the model".into(),
                "responding" => "Writing its answer".into(),
                "reasoning" => "Thinking".into(),
                other => capitalized(other),
            },
        },
        SubagentStatus::Done | SubagentStatus::Failed => {
            if !snapshot.error.is_empty() {
                summary_line(&snapshot.error)
            } else if snapshot.latest_outcome == Some(RunOutcome::Interrupted) {
                "Stopped before it finished".into()
            } else if snapshot.result_summary.is_empty() {
                "No answer".into()
            } else {
                snapshot.result_summary.clone()
            }
        }
    }
}

fn ellipsize(text: &str, width: usize) -> String {
    if markdown::visible_width(text) <= width {
        text.to_string()
    } else {
        let kept = markdown::fit_width(text, width.saturating_sub(1));
        format!("{}…", kept.trim_end())
    }
}

pub(super) fn capitalized(text: &str) -> String {
    let mut characters = text.chars();
    let first = characters.next().map(char::to_uppercase);
    first.into_iter().flatten().chain(characters).collect()
}

#[cfg(test)]
mod tests;
