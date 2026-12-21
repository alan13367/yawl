//! The view of one subagent: its transcript as it grows, and a composer that
//! talks to it.

use std::sync::Arc;
use std::time::Instant;

use crate::config::UiColor;
use crate::subagent::{
    RunOrigin, RunOutcome, SubagentSnapshot, SubagentStatus, SubagentTranscriptItem,
    format_duration,
};
use crate::tui::dashboard::PinnedScroll;
use crate::tui::events::{Event, Key, MouseKind};
use crate::tui::input::{EditAction, Editor};
use crate::tui::render::{
    HIDDEN_CURSOR, SPINNER_FRAMES, activity_color, composer_top_border, foreground_color,
    render_reasoning, render_thinking_tag, render_user_panel, status_style,
};
use crate::tui::{ViewState, markdown, tool_view};

use super::{capitalized, ellipsize, neighbor, snapshot_by_id, state_color};

/// Dark text for labels drawn on the light subagent ink.
const BADGE_TEXT: &str = "\x1b[38;2;18;18;22m";
const STEER_PENDING: &str = "\x1b[2;36m";
const STEER_DELIVERED: &str = "\x1b[36m";
const QUEUED: &str = "\x1b[2;33m";

pub(in crate::tui) struct Takeover {
    id: String,
    scroll: TakeoverScroll,
    confirm_stop: bool,
    /// Tool cards and thinking blocks show their full content.
    expanded: bool,
    /// Why the last message or stop did not go through, until the next key.
    problem: Option<String>,
}

/// Where an event leads.
pub(super) enum Next {
    Stay,
    Back,
    Switch(String),
}

impl Takeover {
    pub(super) fn new(id: String, expanded: bool) -> Self {
        Self {
            id,
            scroll: TakeoverScroll::default(),
            confirm_stop: false,
            expanded,
            problem: None,
        }
    }

    pub(super) fn id(&self) -> &str {
        &self.id
    }

    #[cfg(test)]
    pub(super) fn is_pinned(&self) -> bool {
        self.scroll.pin.is_pinned()
    }

    pub(super) fn handle(&mut self, state: &ViewState, editor: &mut Editor, event: Event) -> Next {
        if matches!(event, Event::Key(_)) {
            self.problem = None;
        }
        if self.confirm_stop {
            match event {
                Event::Key(Key::Enter) => {
                    self.problem = state.subagent_manager.stop(&self.id).err();
                    self.confirm_stop = false;
                }
                Event::Key(Key::Escape | Key::Ctrl('c')) => self.confirm_stop = false,
                _ => {}
            }
            return Next::Stay;
        }
        let scroll = &mut self.scroll;
        // Keys the composer has no use for while nothing is typed.
        let idle = editor.is_empty();
        match event {
            Event::Key(Key::Escape) => return Next::Back,
            Event::Key(key @ (Key::Left | Key::Right)) if idle => {
                let next = neighbor(&state.subagent_snapshots, &self.id, key == Key::Right);
                return next.map_or(Next::Stay, |id| Next::Switch(id.to_string()));
            }
            Event::Key(Key::Home) if idle => scroll.pin.up(usize::MAX),
            Event::Key(Key::End) if idle => scroll.pin.follow(),
            Event::Key(Key::Ctrl('c')) => {
                let snapshot = snapshot_by_id(&state.subagent_snapshots, &self.id);
                self.confirm_stop = snapshot.is_some_and(|it| it.status.is_active());
            }
            Event::Key(Key::Ctrl('o')) => {
                self.expanded = !self.expanded;
                scroll.cache.clear_toggles();
            }
            // Arrows scroll the transcript; this is a reading view and
            // intentionally has no editor history recall.
            Event::Key(Key::PageUp) => scroll.pin.up(10),
            Event::Key(Key::Up) => scroll.pin.up(1),
            Event::Key(Key::PageDown) => scroll.pin.down(10),
            Event::Key(Key::Down) => scroll.pin.down(1),
            Event::MouseScroll(amount) => scroll.wheel(amount),
            Event::Mouse(mouse) => match mouse.kind {
                MouseKind::Press => scroll.press = Some((mouse.row, mouse.column)),
                MouseKind::Release => {
                    if let Some(press) = scroll.press.take() {
                        scroll.click(press, (mouse.row, mouse.column));
                    }
                }
                MouseKind::Drag | MouseKind::Move => {}
            },
            Event::Paste(text) => editor.paste(&text),
            Event::Key(key) => {
                let action = if key == Key::Tab {
                    editor.queue()
                } else {
                    editor.handle_key(key)
                };
                self.send(state, editor, action);
            }
            Event::Tick | Event::FocusGained | Event::FocusLost => {}
        }
        Next::Stay
    }

    /// Sends what was typed. A message the subagent cannot take goes back to
    /// the composer, with the reason under it.
    fn send(&mut self, state: &ViewState, editor: &mut Editor, action: EditAction) {
        let manager = &state.subagent_manager;
        let (message, queued) = match action {
            EditAction::None => return,
            EditAction::Submit(message) | EditAction::Steer(message) => (message, false),
            EditAction::Queue(message) => (message, true),
        };
        let text = editor.expand_submission(&message.text);
        let sent = if queued {
            manager.send(&self.id, &text, RunOrigin::PrivateUser)
        } else {
            manager.steer(&self.id, &text)
        };
        match sent {
            Ok(_) => self.scroll.pin.follow(),
            Err(error) => {
                editor.restore_submission(message);
                self.problem = Some(format!("Not sent: {error}"));
            }
        }
    }
}

/// Scroll state for the takeover transcript, which follows the live tail
/// unless the reader pins it.
#[derive(Default)]
pub(super) struct TakeoverScroll {
    pin: PinnedScroll,
    /// Blank rows above short content and the transcript height in the last
    /// frame, which map clicked rows back to content lines.
    region_padding: usize,
    region_height: usize,
    /// Cell of a pending mouse press; a release on the same cell is a click.
    press: Option<(usize, usize)>,
    cache: SnapshotRenderCache,
}

impl TakeoverScroll {
    /// Wheel amounts are positive toward earlier content.
    fn wheel(&mut self, amount: i32) {
        let rows = amount.unsigned_abs() as usize;
        if amount > 0 {
            self.pin.up(rows);
        } else {
            self.pin.down(rows);
        }
    }

    /// Click-to-expand, matching the main transcript: a press and release on
    /// the same cell toggles a tool card from any row, or a thinking block
    /// from its tag row. Row 0 is the header.
    fn click(&mut self, press: (usize, usize), release: (usize, usize)) -> bool {
        if press != release {
            return false;
        }
        let Some(offset) = release
            .0
            .checked_sub(1)
            .filter(|row| *row < self.region_height)
            .and_then(|row| row.checked_sub(self.region_padding))
        else {
            return false;
        };
        self.cache.toggle_at(self.pin.window_top() + offset)
    }
}

/// What the view draws from.
pub(super) struct Context<'a> {
    pub(super) snapshots: &'a [SubagentSnapshot],
    pub(super) hide_reasoning: bool,
    pub(super) accent_color: UiColor,
    pub(super) spinner_tick: usize,
}

/// Everything that changes how a transcript item renders.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct ItemStyle {
    pub(super) width: usize,
    pub(super) hide_reasoning: bool,
    pub(super) expanded: bool,
    pub(super) accent: UiColor,
}

impl Takeover {
    /// The takeover mirrors the main screen (transcript, live tail, composer,
    /// hint line) but draws its chrome in the subagent activity color under a
    /// `Subagent` header, so it never reads as the orchestrator's conversation.
    pub(super) fn render(
        &mut self,
        context: &Context<'_>,
        editor: &Editor,
        columns: usize,
        rows: usize,
    ) -> (Vec<String>, (usize, usize)) {
        let columns = columns.max(20);
        let rows = rows.max(8);
        let Some(snapshot) = snapshot_by_id(context.snapshots, &self.id) else {
            return (
                vec![markdown::fit_width(
                    &format!("Subagent {} is no longer tracked. Press Esc.", self.id),
                    columns,
                )],
                HIDDEN_CURSOR,
            );
        };
        let scroll = &mut self.scroll;
        let inner_width = columns.saturating_sub(2);
        let layout = editor.layout(inner_width);
        let max_input_lines = (rows / 3).max(1);
        let input_start = layout
            .cursor_row
            .saturating_add(1)
            .saturating_sub(max_input_lines)
            .min(layout.lines.len().saturating_sub(max_input_lines));
        let input_end = (input_start + max_input_lines).min(layout.lines.len());
        let input_lines = layout.lines.get(input_start..input_end).unwrap_or(&[]);
        let input_rows = input_lines.len().max(1);
        // The header, both composer borders, and the hint line frame the transcript.
        let transcript_height = rows.saturating_sub(input_rows + 4);
        let style = ItemStyle {
            width: columns,
            hide_reasoning: context.hide_reasoning,
            expanded: self.expanded,
            accent: context.accent_color,
        };
        scroll.cache.update(style, snapshot);
        scroll.cache.tail_thinking = shows_live_thinking(snapshot, style);
        let tail = render_snapshot_tail(
            snapshot,
            style,
            style.expanded != scroll.cache.live_toggled,
            context.spinner_tick,
        );
        let content_len = scroll.cache.lines.len() + tail.len();
        let top = scroll.pin.place(content_len, transcript_height);
        let end = top
            .checked_add(transcript_height)
            .unwrap_or(content_len)
            .min(content_len);
        let visible = (top..end)
            .map(|index| {
                if index < scroll.cache.lines.len() {
                    scroll.cache.lines[index].clone()
                } else {
                    tail[index - scroll.cache.lines.len()].clone()
                }
            })
            .collect::<Vec<_>>();
        scroll.region_height = transcript_height;
        scroll.region_padding = transcript_height.saturating_sub(visible.len());
        let mut frame = Vec::with_capacity(rows);
        let position = context
            .snapshots
            .iter()
            .position(|it| it.id == snapshot.id)
            .filter(|_| context.snapshots.len() > 1)
            .map(|index| (index + 1, context.snapshots.len()));
        frame.push(render_header(
            snapshot,
            position,
            context.accent_color,
            columns,
        ));
        frame.extend(std::iter::repeat_n(
            " ".repeat(columns),
            transcript_height.saturating_sub(visible.len()),
        ));
        frame.extend(
            visible
                .into_iter()
                .map(|line| markdown::fit_width(&line, columns)),
        );
        let ink = foreground_color(activity_color(context.accent_color));
        let label = composer_label(snapshot, inner_width);
        frame.push(format!(
            "{ink}┌{}┐\x1b[0m",
            composer_top_border(inner_width, Some(&label))
        ));
        if input_lines.is_empty() {
            frame.push(format!(
                "{ink}│\x1b[0m{}{ink}│\x1b[0m",
                " ".repeat(inner_width)
            ));
        }
        for line in input_lines {
            frame.push(format!(
                "{ink}│\x1b[0m{}{ink}│\x1b[0m",
                markdown::fit_composer_width(line, inner_width)
            ));
        }
        let active = snapshot.status.is_active();
        let bottom_border = if active && !editor.is_empty() {
            const HINT: &str = " Tab queues ";
            format!(
                "{}{HINT}",
                "─".repeat(inner_width.saturating_sub(HINT.len()))
            )
        } else {
            "─".repeat(inner_width)
        };
        frame.push(format!("{ink}└{bottom_border}┘\x1b[0m"));
        let hint = if let Some(problem) = &self.problem {
            format!(
                "\x1b[31m {}",
                crate::subagent::sanitize_preview(problem, 400)
            )
        } else {
            let hint = if self.confirm_stop {
                "Stop this run? Enter confirms, Esc keeps it running".to_string()
            } else {
                self.key_hints(active, position.is_some() && editor.is_empty(), columns)
            };
            format!("{} {hint}", status_style(context.accent_color))
        };
        frame.push(format!("{}\x1b[0m", markdown::fit_width(&hint, columns)));
        let cursor_row = transcript_height + 3 + layout.cursor_row.saturating_sub(input_start);
        let cursor_col = (2 + layout.cursor_col).min(columns.saturating_sub(1));
        (frame, (cursor_row, cursor_col))
    }

    /// The keys that do something now, without the least needed ones when they do
    /// not all fit.
    fn key_hints(&self, active: bool, switches: bool, columns: usize) -> String {
        let expand = if self.expanded { "collapse" } else { "expand" };
        let expand = format!("Ctrl+O {expand}");
        // With how soon each gives way.
        let mut hints = vec![
            (
                if active {
                    "Enter steer"
                } else {
                    "Enter message"
                },
                0,
            ),
            ("↑↓ scroll", 3),
            (expand.as_str(), 2),
            ("Esc back", 0),
        ];
        if active {
            hints.insert(1, ("Tab queue", 1));
            hints.insert(4, ("Ctrl+C stop", 0));
        }
        if switches {
            hints.insert(1, ("←→ other agents", 1));
        }
        loop {
            let words = hints.iter().map(|(hint, _)| *hint).collect::<Vec<_>>();
            let line = words.join(" · ");
            let last = hints.iter().map(|(_, order)| *order).max().unwrap_or(0);
            if last == 0 || markdown::visible_width(&line) + 1 < columns {
                return line;
            }
            hints.retain(|(_, order)| *order != last);
        }
    }
}

/// `Subagent` badge with its place among the others, identity, and a
/// right-aligned state summary.
fn render_header(
    snapshot: &SubagentSnapshot,
    position: Option<(usize, usize)>,
    accent: UiColor,
    columns: usize,
) -> String {
    let ink = activity_color(accent);
    let place = position.map_or_else(String::new, |(index, count)| format!(" {index}/{count}"));
    let badge = format!(
        "\x1b[1m{BADGE_TEXT}\x1b[48;2;{};{};{}m Subagent{place} \x1b[0m",
        ink.red, ink.green, ink.blue
    );
    let name = crate::subagent::sanitize_preview(&snapshot.name, 256);
    let mut details = Vec::new();
    if snapshot.agent != "default" {
        details.push(crate::subagent::sanitize_preview(&snapshot.agent, 128));
    }
    details.push(snapshot.id.to_string());
    details.push(crate::subagent::sanitize_preview(&snapshot.model, 256));
    let left = format!(
        " {badge} {}\x1b[1m{name}\x1b[0m \x1b[2m· {}\x1b[0m",
        foreground_color(ink),
        details.join(" · ")
    );
    let (state, color) = (snapshot.state(), state_color(snapshot));
    let percentage = snapshot.context_percent();
    let right = format!(
        "{color}{state}\x1b[0m \x1b[2m· {} · {percentage}% ctx\x1b[0m ",
        format_duration(snapshot.elapsed(Instant::now()))
    );
    let left_width = markdown::visible_width(&left);
    let right_width = markdown::visible_width(&right);
    if left_width + right_width < columns {
        format!(
            "{left}{}{right}",
            " ".repeat(columns - left_width - right_width)
        )
    } else {
        markdown::fit_width(&left, columns)
    }
}

/// Names where composer input goes: a steer while the child works, a new
/// message once it settled.
fn composer_label(snapshot: &SubagentSnapshot, width: usize) -> String {
    let verb = match snapshot.status {
        SubagentStatus::Canceling => return "Stopping".into(),
        status if status.is_active() => "Steer",
        _ => "Message",
    };
    let name = crate::subagent::sanitize_preview(&snapshot.name, 256);
    let room = width.saturating_sub(verb.len() + 6);
    if room < 4 {
        return verb.into();
    }
    format!("{verb} {}", ellipsize(&name, room))
}

#[derive(Default)]
pub(super) struct SnapshotRenderCache {
    style: Option<ItemStyle>,
    entries: Vec<Arc<SubagentTranscriptItem>>,
    pub(super) starts: Vec<usize>,
    pub(super) lines: Vec<String>,
    /// Items clicked away from the view's default expansion. Holding the
    /// `Arc` keeps each identity unique while the toggle lasts.
    toggled: Vec<Arc<SubagentTranscriptItem>>,
    /// The streaming thinking block was clicked; the toggle moves to its
    /// transcript item once the block settles.
    live_toggled: bool,
    /// Whether the live tail opens with a thinking tag.
    tail_thinking: bool,
}

impl SnapshotRenderCache {
    fn is_toggled(&self, item: &Arc<SubagentTranscriptItem>) -> bool {
        self.toggled
            .iter()
            .any(|toggled| Arc::ptr_eq(toggled, item))
    }

    fn clear_toggles(&mut self) {
        self.toggled.clear();
        self.live_toggled = false;
    }

    /// Toggles the expandable item at content `line`. Returns false for
    /// lines that do not own a tool card or a thinking tag.
    fn toggle_at(&mut self, line: usize) -> bool {
        if line >= self.lines.len() {
            if line == self.lines.len() && self.tail_thinking {
                self.live_toggled = !self.live_toggled;
                return true;
            }
            return false;
        }
        let index = self
            .starts
            .partition_point(|start| *start <= line)
            .saturating_sub(1);
        let Some(item) = self.entries.get(index) else {
            return false;
        };
        let toggleable = match item.as_ref() {
            SubagentTranscriptItem::Tool { .. } => true,
            SubagentTranscriptItem::Reasoning { .. } => self.starts[index] == line,
            _ => false,
        };
        if !toggleable {
            return false;
        }
        if let Some(position) = self
            .toggled
            .iter()
            .position(|toggled| Arc::ptr_eq(toggled, item))
        {
            self.toggled.remove(position);
        } else {
            self.toggled.push(Arc::clone(item));
        }
        // Render this item and everything after it again on the next frame.
        self.lines.truncate(self.starts[index]);
        self.entries.truncate(index);
        self.starts.truncate(index);
        true
    }

    pub(super) fn update(&mut self, style: ItemStyle, snapshot: &SubagentSnapshot) {
        let same_style = self.style == Some(style);
        // The bounded history can evict its front. Retain the rendering of
        // surviving entries instead of reparsing the full transcript.
        if same_style
            && let Some(first) = snapshot.transcript.first()
            && let Some(offset) = self
                .entries
                .iter()
                .position(|entry| Arc::ptr_eq(entry, first))
            && offset > 0
        {
            let removed_lines = self.starts[offset];
            self.lines.drain(..removed_lines);
            self.entries.drain(..offset);
            self.starts.drain(..offset);
            for start in &mut self.starts {
                *start -= removed_lines;
            }
            let entries = &self.entries;
            self.toggled
                .retain(|toggled| entries.iter().any(|entry| Arc::ptr_eq(entry, toggled)));
        }
        let common = if same_style {
            self.entries
                .iter()
                .zip(&snapshot.transcript)
                .take_while(|(old, new)| Arc::ptr_eq(old, new))
                .count()
        } else {
            0
        };
        self.lines
            .truncate(self.starts.get(common).copied().unwrap_or(self.lines.len()));
        if common == 0 {
            self.lines.clear();
        }
        self.entries.truncate(common);
        self.starts.truncate(common);
        self.style = Some(style);
        for item in &snapshot.transcript[common..] {
            if same_style
                && self.live_toggled
                && matches!(item.as_ref(), SubagentTranscriptItem::Reasoning { .. })
            {
                self.live_toggled = false;
                self.toggled.push(Arc::clone(item));
            }
            let expanded = style.expanded != self.is_toggled(item);
            self.starts.push(self.lines.len());
            self.lines
                .extend(render_snapshot_item(item, style, expanded));
            self.entries.push(Arc::clone(item));
        }
        if snapshot.live_reasoning.is_empty() {
            self.live_toggled = false;
        }
    }
}

/// Who wrote a message the child received.
fn sender(private: bool) -> &'static str {
    if private { "you" } else { "orchestrator" }
}

pub(super) fn render_snapshot_item(
    item: &SubagentTranscriptItem,
    style: ItemStyle,
    expanded: bool,
) -> Vec<String> {
    let width = style.width;
    let mut lines = Vec::new();
    match item {
        SubagentTranscriptItem::User { text, private } => {
            let label = if *private {
                "From you · private"
            } else {
                "From orchestrator"
            };
            lines.push(markdown::fit_width(
                &format!("\x1b[2m{label}\x1b[0m"),
                width,
            ));
            lines.extend(render_user_panel(text, width));
        }
        SubagentTranscriptItem::Steer { text, private } => {
            lines.push(markdown::fit_width(
                &format!(
                    "{STEER_DELIVERED}✓ Steer from {} · delivered\x1b[0m",
                    sender(*private)
                ),
                width,
            ));
            lines.extend(render_user_panel(text, width));
        }
        SubagentTranscriptItem::Assistant(text) => {
            if text.trim().is_empty() {
                return lines;
            }
            lines.extend(markdown::render(text.trim(), width));
        }
        SubagentTranscriptItem::Reasoning { .. } if style.hide_reasoning => return lines,
        SubagentTranscriptItem::Reasoning {
            kind,
            text,
            duration,
        } => {
            if text.trim().is_empty() {
                return lines;
            }
            lines.extend(render_thinking_tag(
                *duration,
                false,
                expanded,
                0,
                style.accent,
                width,
            ));
            if expanded {
                lines.push(String::new());
                lines.extend(render_reasoning(*kind, text, width));
            }
        }
        SubagentTranscriptItem::Tool {
            name,
            arguments,
            output,
            is_error,
        } => lines.extend(tool_view::render(
            name, arguments, output, *is_error, false, None, width, expanded,
        )),
    }
    lines.push(String::new());
    lines
}

fn shows_live_thinking(snapshot: &SubagentSnapshot, style: ItemStyle) -> bool {
    !style.hide_reasoning && !snapshot.live_reasoning.trim().is_empty()
}

/// Live content below the cached transcript: the streaming response, a
/// running tool, a progress spinner, waiting steers and queued turns, and
/// how the run ended.
pub(super) fn render_snapshot_tail(
    snapshot: &SubagentSnapshot,
    style: ItemStyle,
    thinking_expanded: bool,
    spinner_tick: usize,
) -> Vec<String> {
    let width = style.width;
    let mut lines = Vec::new();
    if shows_live_thinking(snapshot, style) {
        let streaming = snapshot.live_reasoning_duration.is_none() && snapshot.status.is_active();
        lines.extend(render_thinking_tag(
            snapshot.live_reasoning_duration,
            streaming,
            thinking_expanded,
            spinner_tick,
            style.accent,
            width,
        ));
        if thinking_expanded {
            lines.push(String::new());
            lines.extend(render_reasoning(
                snapshot
                    .live_reasoning_kind
                    .unwrap_or(crate::provider::ReasoningKind::Summary),
                &snapshot.live_reasoning,
                width,
            ));
        }
        lines.push(String::new());
    }
    if !snapshot.live_assistant.trim().is_empty() {
        lines.extend(markdown::render(snapshot.live_assistant.trim(), width));
        lines.push(String::new());
    }
    if let Some(tool) = &snapshot.current_tool {
        lines.extend(tool_view::render(
            &tool.name,
            &tool.arguments,
            "",
            false,
            true,
            Some(tool.started.elapsed()),
            width,
            style.expanded,
        ));
        lines.push(String::new());
    }
    if let Some(loading) = render_loading_line(snapshot, style, spinner_tick) {
        lines.push(loading);
        lines.push(String::new());
    }
    for (index, steer) in snapshot.pending_steers.iter().enumerate() {
        lines.push(markdown::fit_width(
            &format!(
                "{STEER_PENDING}Steer {} from {} · waiting for a safe boundary\x1b[0m",
                index + 1,
                sender(steer.origin == RunOrigin::PrivateUser)
            ),
            width,
        ));
        lines.extend(render_user_panel(&steer.text, width));
        lines.push(String::new());
    }
    for (index, queued) in snapshot.queued_messages.iter().enumerate() {
        lines.push(markdown::fit_width(
            &format!(
                "{QUEUED}Queued {} from {} · runs after the current turn\x1b[0m",
                index + 1,
                sender(queued.origin == RunOrigin::PrivateUser)
            ),
            width,
        ));
        lines.extend(render_user_panel(&queued.text, width));
        lines.push(String::new());
    }
    lines.extend(render_run_end(snapshot, width));
    lines
}

/// A spinner with the child's current step while nothing else on screen
/// shows progress, mirroring the orchestrator's loading row.
fn render_loading_line(
    snapshot: &SubagentSnapshot,
    style: ItemStyle,
    spinner_tick: usize,
) -> Option<String> {
    let activity = snapshot.current_activity.as_str();
    let label = match snapshot.status {
        SubagentStatus::Queued => {
            return Some(markdown::fit_width(
                "\x1b[2m◌ Queued · starts when a running subagent settles\x1b[0m",
                style.width,
            ));
        }
        SubagentStatus::Starting => "Starting…".to_string(),
        SubagentStatus::Canceling => "Stopping…".to_string(),
        SubagentStatus::Done | SubagentStatus::Failed => return None,
        SubagentStatus::Running => match activity {
            "" | "sending" | "responding" | "reasoning" => "Waiting…".to_string(),
            "compacting" => "Compacting conversation…".to_string(),
            other if other.starts_with("running ") => return None,
            other => format!("{}…", capitalized(other)),
        },
    };
    let announces_step = snapshot.status != SubagentStatus::Running
        || activity.starts_with("preparing ")
        || activity.starts_with("retrying")
        || activity == "loading skill"
        || activity == "compacting";
    let in_flight = !snapshot.live_assistant.trim().is_empty()
        || snapshot.current_tool.is_some()
        || (!style.hide_reasoning
            && !snapshot.live_reasoning.trim().is_empty()
            && snapshot.live_reasoning_duration.is_none());
    if in_flight && !announces_step {
        return None;
    }
    let frame = SPINNER_FRAMES[spinner_tick % SPINNER_FRAMES.len()];
    let accent = foreground_color(style.accent);
    Some(markdown::fit_width(
        &format!("{accent}{frame}\x1b[0m \x1b[2m{label}\x1b[0m"),
        style.width,
    ))
}

/// Warnings while the child works; once it settles, a marker that makes
/// the end of the run unmistakable, followed by any error.
fn render_run_end(snapshot: &SubagentSnapshot, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    if snapshot.status.is_active() {
        if !snapshot.error.is_empty() {
            lines.push(markdown::fit_width("\x1b[33m⚠ Warning\x1b[0m", width));
            lines.extend(markdown::render(&snapshot.error, width));
            lines.push(String::new());
        }
        return lines;
    }
    let (mark, color, label) = match snapshot.latest_outcome {
        Some(RunOutcome::Completed) => ("✓", "\x1b[32m", "Done"),
        Some(RunOutcome::Interrupted) => ("■", "\x1b[33m", "Interrupted"),
        Some(RunOutcome::Failed) => ("✗", "\x1b[31m", "Failed"),
        None if snapshot.status == SubagentStatus::Failed => ("✗", "\x1b[31m", "Failed"),
        None => return lines,
    };
    let requests = snapshot.requests;
    lines.push(markdown::fit_width(
        &format!(
            "{color}{mark} {label}\x1b[0m \x1b[2m· {} · {requests} request{}\x1b[0m",
            format_duration(snapshot.elapsed(Instant::now())),
            if requests == 1 { "" } else { "s" }
        ),
        width,
    ));
    if !snapshot.error.is_empty() {
        lines.extend(markdown::render(&snapshot.error, width));
    }
    lines.push(String::new());
    lines
}
