//! The transcript as entries, built from replayed messages and live events.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use crate::provider::{ImageContent, Message, ReasoningKind, Role, SubagentResult};

use super::search::TranscriptSearch;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Entry {
    User(String),
    Steer(String),
    Assistant(String),
    Reasoning {
        kind: ReasoningKind,
        content: String,
        /// Live start time of the streaming thinking segment. Always `None`
        /// once the segment settles or on replay, mirroring `Tool::started`.
        started: Option<Instant>,
        /// Frozen thinking duration shown in the tag once the segment
        /// settles. On replay it comes from persisted session metadata.
        duration: Option<Duration>,
    },
    Tool {
        name: String,
        args: String,
        output: String,
        images: Vec<Arc<ImageContent>>,
        is_error: bool,
        running: bool,
        /// Live start time of a running call. Always `None` once the call
        /// settles so live and replayed transcripts stay identical.
        started: Option<Instant>,
    },
    Notice(String),
    /// Ephemeral `/diff` output for one file. Never produced by replay.
    Diff {
        path: String,
        lines: Vec<super::DiffLine>,
    },
    SubagentResult {
        id: String,
        name: String,
        status: String,
        content: String,
    },
}

impl From<&SubagentResult> for Entry {
    fn from(result: &SubagentResult) -> Self {
        Self::SubagentResult {
            id: result.id.clone(),
            name: result.name.clone(),
            status: result.status.clone(),
            content: result.content.clone(),
        }
    }
}

pub(crate) enum TranscriptEvent {
    TextDelta(String),
    ReasoningDelta {
        kind: ReasoningKind,
        text: String,
    },
    RetryReset,
    AssistantDone,
    AssistantReplace(String),
    ToolStart {
        name: String,
        args: String,
    },
    ToolEnd {
        name: String,
        output: String,
        images: Vec<ImageContent>,
        is_error: bool,
    },
}

/// Output past this stays out of the live view of a `!` command; the
/// recorded run keeps the head and tail of everything it printed.
const LIVE_SHELL_LIMIT: usize = 128 * 1024;
const LIVE_SHELL_TRUNCATED: &str = "\n[... live view truncated ...]";

struct LiveShell {
    index: usize,
    script: String,
    output: String,
}

pub(crate) struct Transcript {
    entries: Vec<Entry>,
    streaming_entries_start: Option<usize>,
    streaming_assistant: Option<usize>,
    streaming_reasoning: Option<(ReasoningKind, usize)>,
    running_tool: Option<usize>,
    /// The `!` command entry [`Transcript::shell_output`] grows while the
    /// command runs. The run's recorded message replaces it when it settles.
    live_shell: Option<LiveShell>,
    focused: bool,
    selected: Option<usize>,
    expansion_overrides: std::collections::BTreeMap<usize, bool>,
    viewer_open: bool,
    search: Option<TranscriptSearch>,
    reveal_selected: bool,
    /// When the live turn last showed progress: a submission, a model
    /// delta, a tool event, or a new step such as tool preparation. A quiet
    /// gap after that brings the waiting spinner back while a server buffers
    /// a tool call, and its length is shown so a stall is visible.
    last_progress: Option<Instant>,
}

impl Transcript {
    pub(crate) fn from_messages(messages: &[Message]) -> Self {
        let mut entries = Vec::new();
        let mut pending_tools = VecDeque::new();
        let skipped_tool_ids = messages
            .iter()
            .filter(|message| message.is_skipped_tool())
            .filter_map(|message| message.tool_call_id.as_deref())
            .collect::<std::collections::HashSet<_>>();
        for message in messages {
            match message.role {
                Role::User if message.is_hidden_control() => {}
                // The planning conversation is gone from history; show what
                // replaced it.
                Role::User if message.is_plan_handoff() => {
                    entries.push(Entry::Notice(message.content.clone()));
                }
                Role::User if message.is_steering() => {
                    entries.push(Entry::Steer(message.content.clone()));
                }
                Role::User if message.is_summary() => {
                    entries.push(Entry::Notice(message.content.clone()));
                }
                Role::User if !message.subagent_results.is_empty() => {
                    entries.extend(message.subagent_results.iter().map(Entry::from));
                }
                Role::User => entries.push(Entry::User(message.content.clone())),
                Role::Assistant => {
                    for (index, reasoning) in message.reasoning.iter().enumerate() {
                        if !reasoning.content.is_empty() {
                            entries.push(Entry::Reasoning {
                                kind: reasoning.kind,
                                content: reasoning.content.clone(),
                                started: None,
                                duration: message
                                    .reasoning_duration_ms(index)
                                    .map(Duration::from_millis),
                            });
                        }
                    }
                    if !message.content.is_empty() {
                        entries.push(Entry::Assistant(message.content.clone()));
                    }
                    for call in &message.tool_calls {
                        if crate::tools::is_private_tool_name(&call.name)
                            || skipped_tool_ids.contains(call.id.as_str())
                        {
                            continue;
                        }
                        entries.push(Entry::Tool {
                            name: call.name.clone(),
                            args: call.arguments.clone(),
                            output: String::new(),
                            images: Vec::new(),
                            is_error: false,
                            running: false,
                            started: None,
                        });
                        pending_tools.push_back((call.id.as_str(), entries.len() - 1));
                    }
                }
                Role::Tool
                    if message
                        .tool_name
                        .as_deref()
                        .is_some_and(crate::tools::is_private_tool_name)
                        || message.is_skipped_tool() => {}
                Role::Tool => {
                    let pending_position = message.tool_call_id.as_deref().and_then(|id| {
                        pending_tools
                            .iter()
                            .position(|(pending_id, _)| *pending_id == id)
                    });
                    let pending_index = pending_position
                        .and_then(|position| pending_tools.remove(position))
                        .map(|(_, index)| index);
                    if let Some(Entry::Tool {
                        name,
                        output,
                        images,
                        is_error,
                        ..
                    }) = pending_index.and_then(|index| entries.get_mut(index))
                    {
                        if let Some(tool_name) = &message.tool_name {
                            name.clone_from(tool_name);
                        }
                        output.clone_from(&message.content);
                        images.extend(message.images.iter().cloned().map(Arc::new));
                        *is_error = message.is_error;
                    } else {
                        entries.push(Entry::Tool {
                            name: message.tool_name.clone().unwrap_or_else(|| "tool".into()),
                            args: String::new(),
                            output: message.content.clone(),
                            images: message.images.iter().cloned().map(Arc::new).collect(),
                            is_error: message.is_error,
                            running: false,
                            started: None,
                        });
                    }
                }
            }
        }
        Self {
            entries,
            streaming_entries_start: None,
            streaming_assistant: None,
            streaming_reasoning: None,
            running_tool: None,
            live_shell: None,
            focused: false,
            selected: None,
            expansion_overrides: std::collections::BTreeMap::new(),
            viewer_open: false,
            search: None,
            reveal_selected: false,
            last_progress: None,
        }
    }

    pub(crate) fn last_progress(&self) -> Option<Instant> {
        self.last_progress
    }

    /// Restarts the quiet timer for a step that is not a transcript event,
    /// such as tool preparation, compaction, or cancellation.
    pub(crate) fn mark_progress(&mut self) {
        self.last_progress = Some(Instant::now());
    }

    #[cfg(test)]
    pub(crate) fn set_last_progress(&mut self, at: Instant) {
        self.last_progress = Some(at);
    }

    pub(crate) fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(crate) fn entry(&self, index: usize) -> Option<&Entry> {
        self.entries.get(index)
    }

    pub(crate) fn selected_index(&self) -> Option<usize> {
        self.selected.filter(|index| *index < self.entries.len())
    }

    pub(crate) fn selected_entry(&self) -> Option<&Entry> {
        self.selected_index()
            .and_then(|index| self.entries.get(index))
    }

    /// An open search counts as focus so its selected match is marked, without
    /// touching `focused`: closing the search restores what it found.
    pub(crate) fn is_focused(&self) -> bool {
        self.focused || self.search.is_some()
    }

    pub(crate) fn focus(&mut self) {
        let Some(last) = self.visible_indices().last() else {
            return;
        };
        self.focused = true;
        if self.selected_entry().is_none_or(|entry| entry.is_hidden()) {
            self.selected = Some(last);
        }
        self.reveal_selected = true;
    }

    /// Indices of entries that render, in order; hidden notices are skipped
    /// by navigation.
    fn visible_indices(&self) -> impl DoubleEndedIterator<Item = usize> + '_ {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| !entry.is_hidden())
            .map(|(index, _)| index)
    }

    pub(crate) fn blur(&mut self) {
        self.focused = false;
    }

    pub(crate) fn move_selection(&mut self, amount: isize) {
        let visible = self.visible_indices().collect::<Vec<_>>();
        let Some(&last) = visible.last() else {
            self.selected = None;
            return;
        };
        let current = self.selected_index().unwrap_or(last);
        // The first visible entry at or after the current one.
        let position = visible.partition_point(|index| *index < current);
        let position = if amount < 0 {
            position.saturating_sub(amount.unsigned_abs())
        } else {
            position
                .saturating_add(amount as usize)
                .min(visible.len() - 1)
        };
        self.selected = Some(visible[position]);
        self.reveal_selected = true;
    }

    pub(crate) fn set_selected_expanded(&mut self, expanded: bool) -> bool {
        let Some(index) = self.selected_index() else {
            return false;
        };
        self.set_entry_expanded(index, expanded)
    }

    pub(crate) fn set_entry_expanded(&mut self, index: usize, expanded: bool) -> bool {
        if index >= self.entries.len() {
            return false;
        }
        self.expansion_overrides.insert(index, expanded) != Some(expanded)
    }

    pub(crate) fn toggle_entry_expanded(&mut self, index: usize, default: bool) -> bool {
        if index >= self.entries.len() {
            return false;
        }
        let current = self.entry_expanded(index, default);
        self.set_entry_expanded(index, !current)
    }

    pub(crate) fn select_entry(&mut self, index: usize) {
        if index < self.entries.len() {
            self.selected = Some(index);
        }
    }

    pub(crate) fn entry_expanded(&self, index: usize, default: bool) -> bool {
        self.expansion_overrides
            .get(&index)
            .copied()
            .unwrap_or(default)
    }

    pub(crate) fn clear_expansion_overrides(&mut self) {
        self.expansion_overrides.clear();
    }

    pub(crate) fn viewer_open(&self) -> bool {
        self.viewer_open
    }

    pub(crate) fn open_viewer(&mut self) {
        if self
            .selected_entry()
            .is_some_and(|entry| !entry.is_hidden())
        {
            self.viewer_open = true;
        }
    }

    pub(crate) fn close_viewer(&mut self) {
        self.viewer_open = false;
    }

    pub(crate) fn open_search(&mut self) {
        let corpus = self
            .entries
            .iter()
            .enumerate()
            .map(|(index, entry)| (index, entry.searchable_text()))
            .collect();
        self.search = Some(TranscriptSearch::open(corpus));
        self.viewer_open = false;
    }

    pub(crate) fn close_search(&mut self) {
        self.search = None;
    }

    pub(crate) fn search_active(&self) -> bool {
        self.search.is_some()
    }

    pub(crate) fn search_query(&self) -> Option<&str> {
        self.search.as_ref().map(TranscriptSearch::query)
    }

    pub(crate) fn search_position(&self) -> Option<(usize, usize)> {
        self.search.as_ref().and_then(TranscriptSearch::position)
    }

    pub(crate) fn search_push(&mut self, character: char) {
        if let Some(search) = self.search.as_mut() {
            search.push(character);
        }
    }

    pub(crate) fn search_backspace(&mut self) {
        if let Some(search) = self.search.as_mut() {
            search.backspace();
        }
    }

    pub(crate) fn search_paste(&mut self, text: &str) {
        if let Some(search) = self.search.as_mut() {
            search.paste(text);
        }
    }

    pub(crate) fn search_next(&mut self, reverse: bool) {
        if let Some(index) = self.search.as_mut().and_then(|search| search.next(reverse)) {
            self.selected = Some(index);
            self.reveal_selected = true;
        }
    }

    pub(crate) fn poll_search(&mut self) -> bool {
        let Some(result) = self.search.as_mut().and_then(TranscriptSearch::poll) else {
            return false;
        };
        if let Some(index) = result {
            self.selected = Some(index);
            self.reveal_selected = true;
        }
        true
    }

    pub(crate) fn take_reveal_selected(&mut self) -> bool {
        std::mem::take(&mut self.reveal_selected)
    }

    pub(crate) fn last_assistant_text(&self) -> Option<&str> {
        self.entries.iter().rev().find_map(|entry| match entry {
            Entry::Assistant(text) if !text.is_empty() => Some(text.as_str()),
            _ => None,
        })
    }

    pub(crate) fn has_streaming_assistant(&self) -> bool {
        self.streaming_assistant.is_some()
    }

    pub(crate) fn streaming_index(&self) -> Option<usize> {
        self.streaming_assistant
            .or_else(|| self.streaming_reasoning.map(|(_, index)| index))
    }

    pub(crate) fn running_tool_index(&self) -> Option<usize> {
        self.running_tool
    }

    /// Freezes the streaming thinking segment's duration so the tag stops
    /// ticking. Called when the reasoning phase ends: text arrives, a new
    /// segment opens, a tool is prepared or starts, or the response
    /// completes.
    pub(crate) fn close_streaming_reasoning(&mut self) {
        let Some((_, index)) = self.streaming_reasoning.take() else {
            return;
        };
        if let Some(Entry::Reasoning {
            started, duration, ..
        }) = self.entries.get_mut(index)
        {
            *duration = started.take().map(|started| started.elapsed());
        }
    }

    /// Settles all stream-only state after a response succeeds, fails, or is
    /// canceled. Without this cleanup, the next turn can append to an old
    /// reasoning segment or reset the transcript to an earlier turn.
    pub(crate) fn finish_streaming_response(&mut self) {
        self.streaming_entries_start = None;
        self.streaming_assistant = None;
        self.close_streaming_reasoning();
    }

    pub(crate) fn push_user(&mut self, content: String) {
        self.mark_progress();
        self.entries.push(Entry::User(content));
        if self.focused {
            self.selected = Some(self.entries.len() - 1);
        }
    }

    /// Opens the live entry of a `!` command. It shows the command and its
    /// output as the recorded run will, so settling only adds the ending.
    pub(crate) fn begin_shell(&mut self, script: &str) {
        self.mark_progress();
        self.entries
            .push(Entry::User(Message::shell_run_text(script, "")));
        let index = self.entries.len() - 1;
        self.live_shell = Some(LiveShell {
            index,
            script: script.to_string(),
            output: String::new(),
        });
        if self.focused {
            self.selected = Some(index);
        }
    }

    /// Appends streamed output to the live `!` entry, up to a bound so a
    /// chatty command cannot grow the view without end.
    pub(crate) fn shell_output(&mut self, text: &str) {
        let Some(live) = &mut self.live_shell else {
            return;
        };
        if live.output.len() < LIVE_SHELL_LIMIT {
            live.output.push_str(text);
        } else if !live.output.ends_with(LIVE_SHELL_TRUNCATED) {
            live.output.push_str(LIVE_SHELL_TRUNCATED);
        } else {
            return;
        }
        if let Some(entry) = self.entries.get_mut(live.index) {
            *entry = Entry::User(Message::shell_run_text(&live.script, &live.output));
        }
        self.mark_progress();
    }

    /// The live `!` entry, which keeps changing until the run settles.
    pub(crate) fn live_shell_index(&self) -> Option<usize> {
        self.live_shell.as_ref().map(|live| live.index)
    }

    pub(crate) fn push_steer(&mut self, content: String) {
        self.mark_progress();
        self.entries.push(Entry::Steer(content));
        if self.focused {
            self.selected = Some(self.entries.len() - 1);
        }
    }

    pub(crate) fn push_subagent_result(&mut self, result: &SubagentResult) {
        self.mark_progress();
        self.entries.push(result.into());
        if self.focused {
            self.selected = Some(self.entries.len() - 1);
        }
    }

    pub(crate) fn notice(&mut self, text: String) {
        self.entries.push(Entry::Notice(text));
    }

    /// Hides the notice at `index` if it still reads `text`, which guards
    /// against a transcript rebuilt since it was shown. The entry stays in
    /// place, empty, so indices held elsewhere remain valid; hidden entries
    /// render nothing and navigation skips them.
    pub(crate) fn hide_notice(&mut self, index: usize, text: &str) -> bool {
        let Some(Entry::Notice(content)) = self.entries.get_mut(index) else {
            return false;
        };
        if content != text {
            return false;
        }
        content.clear();
        if self.selected == Some(index) {
            let before = self.visible_indices().rfind(|visible| *visible < index);
            let fallback = before.or_else(|| self.visible_indices().next());
            self.selected = fallback;
            self.viewer_open &= fallback.is_some();
        }
        true
    }

    pub(crate) fn push_diff(&mut self, path: String, lines: Vec<super::DiffLine>) {
        self.entries.push(Entry::Diff { path, lines });
        if self.focused {
            self.selected = Some(self.entries.len() - 1);
        }
    }

    pub(crate) fn apply(&mut self, event: TranscriptEvent) {
        self.mark_progress();
        match event {
            TranscriptEvent::TextDelta(text) => {
                self.streaming_entries_start
                    .get_or_insert(self.entries.len());
                self.close_streaming_reasoning();
                let index = match self.streaming_assistant {
                    Some(index) => index,
                    None => {
                        self.entries.push(Entry::Assistant(String::new()));
                        let index = self.entries.len() - 1;
                        self.streaming_assistant = Some(index);
                        index
                    }
                };
                if let Some(Entry::Assistant(content)) = self.entries.get_mut(index) {
                    content.push_str(&text);
                }
            }
            TranscriptEvent::ReasoningDelta { kind, text } => {
                self.streaming_entries_start
                    .get_or_insert(self.entries.len());
                self.streaming_assistant = None;
                let index = match self.streaming_reasoning {
                    Some((current_kind, index)) if current_kind == kind => index,
                    _ => {
                        self.close_streaming_reasoning();
                        self.entries.push(Entry::Reasoning {
                            kind,
                            content: String::new(),
                            started: Some(Instant::now()),
                            duration: None,
                        });
                        let index = self.entries.len() - 1;
                        self.streaming_reasoning = Some((kind, index));
                        index
                    }
                };
                if let Some(Entry::Reasoning { content, .. }) = self.entries.get_mut(index) {
                    content.push_str(&text);
                }
            }
            TranscriptEvent::RetryReset => {
                if let Some(start) = self.streaming_entries_start {
                    self.entries.truncate(start);
                }
                self.streaming_assistant = None;
                self.streaming_reasoning = None;
                self.selected = self.selected.filter(|index| *index < self.entries.len());
                self.expansion_overrides
                    .retain(|index, _| *index < self.entries.len());
            }
            TranscriptEvent::AssistantDone => self.finish_streaming_response(),
            TranscriptEvent::AssistantReplace(text) => {
                if let Some(index) = self.streaming_assistant
                    && let Some(Entry::Assistant(content)) = self.entries.get_mut(index)
                {
                    *content = text;
                }
            }
            TranscriptEvent::ToolStart { name, args } => {
                self.close_streaming_reasoning();
                self.entries.push(Entry::Tool {
                    name,
                    args,
                    output: String::new(),
                    images: Vec::new(),
                    is_error: false,
                    running: true,
                    started: Some(Instant::now()),
                });
                self.running_tool = Some(self.entries.len() - 1);
            }
            TranscriptEvent::ToolEnd {
                name,
                output,
                images,
                is_error,
            } => {
                let index = self.running_tool.take();
                if let Some(Entry::Tool {
                    name: entry_name,
                    output: entry_output,
                    images: entry_images,
                    is_error: entry_error,
                    running,
                    started,
                    ..
                }) = index.and_then(|index| self.entries.get_mut(index))
                {
                    *entry_name = name;
                    *entry_output = output;
                    entry_images.extend(images.into_iter().map(Arc::new));
                    *entry_error = is_error;
                    *running = false;
                    *started = None;
                }
            }
        }
    }
}

impl Entry {
    /// A notice emptied by [`Transcript::hide_notice`].
    pub(crate) fn is_hidden(&self) -> bool {
        matches!(self, Self::Notice(text) if text.is_empty())
    }

    pub(crate) fn searchable_text(&self) -> String {
        match self {
            Self::User(text)
            | Self::Steer(text)
            | Self::Assistant(text)
            | Self::Notice(text)
            | Self::Reasoning { content: text, .. } => text.clone(),
            Self::Tool {
                name, args, output, ..
            } => format!("{name}\n{args}\n{output}"),
            Self::Diff { path, lines } => {
                let mut text = String::from(path.as_str());
                for line in lines {
                    text.push('\n');
                    text.push_str(&line.marked());
                }
                text
            }
            Self::SubagentResult {
                id,
                name,
                status,
                content,
            } => format!("{id}\n{name}\n{status}\n{content}"),
        }
    }

    pub(crate) fn copy_text(&self) -> String {
        match self {
            Self::Tool { output, args, .. } if output.is_empty() => args.clone(),
            Self::Tool { output, .. } => output.clone(),
            Self::User(text)
            | Self::Steer(text)
            | Self::Assistant(text)
            | Self::Notice(text)
            | Self::Reasoning { content: text, .. } => text.clone(),
            Self::Diff { path, lines } => {
                let mut text = String::from(path.as_str());
                for line in lines {
                    text.push('\n');
                    text.push_str(&line.marked());
                }
                text
            }
            Self::SubagentResult { content, .. } => content.clone(),
        }
    }

    pub(crate) fn label(&self) -> &str {
        match self {
            Self::User(_) => "Prompt",
            Self::Steer(_) => "Steer",
            Self::Assistant(_) => "Reply",
            Self::Reasoning { .. } => "Thinking",
            Self::Tool { name, .. } => name,
            Self::Notice(_) => "Notice",
            Self::Diff { .. } => "Diff",
            Self::SubagentResult { name, .. } => name,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{Reasoning, SubagentResult, ToolCall};

    #[test]
    fn plan_handoff_replays_as_a_notice_without_the_summary_marker() {
        let handoff = crate::provider::Message::plan_handoff(
            "Implementation handoff: the planning conversation was replaced.\n\nPlan:\n\n# Plan",
        );
        let transcript = Transcript::from_messages(&[handoff]);
        match transcript.entries() {
            [Entry::Notice(text)] => {
                assert!(text.starts_with("Implementation handoff"));
                assert!(!text.contains("[conversation summary]"));
            }
            _ => panic!("expected one handoff notice"),
        }
    }

    #[test]
    fn hiding_a_notice_empties_it_in_place() {
        let mut transcript = Transcript::from_messages(&[]);
        transcript.notice("pairing".into());
        transcript.notice("other".into());
        assert!(!transcript.hide_notice(1, "pairing"));
        assert!(!transcript.hide_notice(5, "pairing"));
        assert!(transcript.hide_notice(0, "pairing"));
        assert!(transcript.entries()[0].is_hidden());
        assert!(matches!(&transcript.entries()[1], Entry::Notice(text) if text == "other"));
    }

    #[test]
    fn shell_output_streams_into_the_live_entry_as_it_will_be_recorded() {
        let mut transcript = Transcript::from_messages(&[]);
        transcript.begin_shell("git status");
        assert_eq!(transcript.live_shell_index(), Some(0));
        transcript.shell_output("On branch main\n");
        transcript.shell_output("``` nothing to commit");
        assert_eq!(transcript.entries().len(), 1);
        let recorded = Message::shell_run("git status", "On branch main\n``` nothing to commit");
        assert_eq!(transcript.entries()[0], Entry::User(recorded.content));
    }

    #[test]
    fn shell_output_without_a_live_entry_is_dropped() {
        let mut transcript = Transcript::from_messages(&[Message::user("hi")]);
        transcript.shell_output("ignored");
        assert_eq!(transcript.entries(), [Entry::User("hi".into())]);
        assert_eq!(transcript.live_shell_index(), None);
    }

    #[test]
    fn shell_output_stops_growing_past_the_live_bound() {
        let mut transcript = Transcript::from_messages(&[]);
        transcript.begin_shell("yes");
        transcript.shell_output(&"x".repeat(LIVE_SHELL_LIMIT));
        transcript.shell_output("more");
        transcript.shell_output("more");
        let Entry::User(content) = &transcript.entries()[0] else {
            panic!("expected the live shell entry");
        };
        assert!(content.contains(LIVE_SHELL_TRUNCATED));
        assert!(!content.contains("more"));
        assert_eq!(content.matches(LIVE_SHELL_TRUNCATED).count(), 1);
    }

    #[test]
    fn navigation_skips_hidden_notices() {
        let mut transcript = Transcript::from_messages(&[]);
        transcript.notice("first".into());
        transcript.notice("pairing".into());
        transcript.notice("last".into());
        transcript.focus();
        transcript.move_selection(-1);
        assert_eq!(transcript.selected_index(), Some(1));
        // Hiding the selected notice moves the selection off it.
        assert!(transcript.hide_notice(1, "pairing"));
        assert_eq!(transcript.selected_index(), Some(0));
        transcript.move_selection(1);
        assert_eq!(transcript.selected_index(), Some(2));
        transcript.move_selection(-1);
        assert_eq!(transcript.selected_index(), Some(0));
        transcript.select_entry(1);
        transcript.open_viewer();
        assert!(!transcript.viewer_open());

        let mut only_hidden = Transcript::from_messages(&[]);
        only_hidden.notice("pairing".into());
        assert!(only_hidden.hide_notice(0, "pairing"));
        only_hidden.focus();
        assert!(!only_hidden.is_focused());
    }

    /// Strips live timing fields so live and replayed entries compare equal:
    /// the live freeze and the persisted duration differ by channel latency.
    fn without_timing(entries: &[Entry]) -> Vec<Entry> {
        entries
            .iter()
            .cloned()
            .map(|entry| match entry {
                Entry::Reasoning {
                    kind,
                    content,
                    started: _,
                    duration: _,
                } => Entry::Reasoning {
                    kind,
                    content,
                    started: None,
                    duration: None,
                },
                other => other,
            })
            .collect()
    }

    #[test]
    fn diff_entries_carry_label_copy_and_search_text() {
        let lines = super::super::edit_diff("before", "after");
        let mut transcript = Transcript::from_messages(&[]);

        transcript.push_diff("note.txt".into(), lines);

        assert_eq!(transcript.entry(0).map(Entry::label), Some("Diff"));
        let entry = transcript.entry(0).expect("diff entry");
        assert!(entry.copy_text().starts_with("note.txt"));
        assert!(entry.copy_text().contains("- before"));
        assert!(entry.copy_text().contains("+ after"));
        assert_eq!(entry.searchable_text(), entry.copy_text());
    }

    #[test]
    fn live_events_and_replayed_messages_produce_the_same_entries() {
        let image = ImageContent {
            media_type: "image/png".into(),
            data: "aW1hZ2U=".into(),
        };
        let mut assistant = Message::assistant(
            "hello".into(),
            vec![ToolCall {
                id: "id".into(),
                name: "shell".into(),
                arguments: r#"{"command":"pwd"}"#.into(),
            }],
        );
        assistant.reasoning.push(Reasoning {
            kind: ReasoningKind::Summary,
            content: "Checking the directory".into(),
        });
        let replayed = Transcript::from_messages(&[
            Message::user("hi"),
            assistant,
            Message::tool_result_with_images(
                "id",
                "shell",
                "ok".into(),
                vec![image.clone()],
                false,
            ),
        ]);

        let mut live = Transcript::from_messages(&[]);
        live.push_user("hi".into());
        live.apply(TranscriptEvent::ReasoningDelta {
            kind: ReasoningKind::Summary,
            text: "Checking the directory".into(),
        });
        live.apply(TranscriptEvent::TextDelta("hello".into()));
        live.apply(TranscriptEvent::AssistantDone);
        live.apply(TranscriptEvent::ToolStart {
            name: "shell".into(),
            args: r#"{"command":"pwd"}"#.into(),
        });
        live.apply(TranscriptEvent::ToolEnd {
            name: "shell".into(),
            output: "ok".into(),
            images: vec![image],
            is_error: false,
        });

        assert_eq!(
            without_timing(live.entries()),
            without_timing(replayed.entries())
        );
        let live_reasoning = live.entries().iter().find_map(|entry| match entry {
            Entry::Reasoning { duration, .. } => Some(duration),
            _ => None,
        });
        assert!(
            live_reasoning.is_some_and(Option::is_some),
            "the text delta must freeze the live thinking duration"
        );
    }

    #[test]
    fn replayed_reasoning_carries_the_persisted_duration() {
        let mut assistant = Message::assistant(String::new(), vec![]);
        assistant.reasoning.push(Reasoning {
            kind: ReasoningKind::Full,
            content: "deliberating".into(),
        });
        assistant.set_reasoning_durations_ms(&[Some(1_250)]);

        let transcript = Transcript::from_messages(&[assistant]);

        assert_eq!(
            transcript.entries(),
            &[Entry::Reasoning {
                kind: ReasoningKind::Full,
                content: "deliberating".into(),
                started: None,
                duration: Some(Duration::from_millis(1_250)),
            }]
        );
    }

    #[test]
    fn aborted_response_settles_reasoning_before_the_next_turn() {
        let mut transcript = Transcript::from_messages(&[]);
        transcript.apply(TranscriptEvent::ReasoningDelta {
            kind: ReasoningKind::Summary,
            text: "interrupted thought".into(),
        });

        transcript.finish_streaming_response();
        transcript.push_user("try again".into());
        transcript.apply(TranscriptEvent::ReasoningDelta {
            kind: ReasoningKind::Summary,
            text: "new thought".into(),
        });

        assert_eq!(transcript.entries().len(), 3);
        assert!(matches!(
            &transcript.entries()[0],
            Entry::Reasoning {
                content,
                started: None,
                duration: Some(_),
                ..
            } if content == "interrupted thought"
        ));
        assert!(matches!(
            &transcript.entries()[2],
            Entry::Reasoning { content, .. } if content == "new thought"
        ));
    }

    #[test]
    fn reasoning_freezes_when_a_tool_starts_or_the_response_completes() {
        let mut transcript = Transcript::from_messages(&[]);
        transcript.apply(TranscriptEvent::ReasoningDelta {
            kind: ReasoningKind::Summary,
            text: "picking a tool".into(),
        });
        transcript.apply(TranscriptEvent::ToolStart {
            name: "shell".into(),
            args: "{}".into(),
        });

        let Entry::Reasoning {
            started, duration, ..
        } = &transcript.entries()[0]
        else {
            panic!("reasoning entry expected");
        };
        assert!(started.is_none(), "the tool start closes the segment");
        assert!(duration.is_some(), "the duration freezes instead");

        let mut transcript = Transcript::from_messages(&[]);
        transcript.apply(TranscriptEvent::ReasoningDelta {
            kind: ReasoningKind::Full,
            text: "thinking only".into(),
        });
        transcript.apply(TranscriptEvent::AssistantDone);

        let Entry::Reasoning {
            started, duration, ..
        } = &transcript.entries()[0]
        else {
            panic!("reasoning entry expected");
        };
        assert!(started.is_none());
        assert!(duration.is_some());
    }

    #[test]
    fn replay_hides_tool_calls_skipped_by_steering() {
        let assistant = Message::assistant(
            "working".into(),
            vec![ToolCall {
                id: "skipped".into(),
                name: "shell".into(),
                arguments: r#"{"command":"pwd"}"#.into(),
            }],
        );
        let skipped = Message::tool_result(
            "skipped",
            "shell",
            "[skipped because the user steered]".into(),
            true,
        )
        .with_control(crate::provider::MessageControl::ToolSkipped);

        let replayed = Transcript::from_messages(&[assistant, skipped]);

        assert_eq!(replayed.entries(), &[Entry::Assistant("working".into())]);
    }

    #[test]
    fn retry_reset_discards_only_the_partial_assistant_response() {
        let mut transcript = Transcript::from_messages(&[Message::user("hi")]);
        transcript.apply(TranscriptEvent::ReasoningDelta {
            kind: ReasoningKind::Summary,
            text: "partial reasoning".into(),
        });
        transcript.apply(TranscriptEvent::TextDelta("partial answer".into()));
        transcript.apply(TranscriptEvent::RetryReset);
        transcript.apply(TranscriptEvent::TextDelta("complete answer".into()));
        transcript.apply(TranscriptEvent::AssistantDone);

        assert_eq!(
            transcript.entries(),
            &[
                Entry::User("hi".into()),
                Entry::Assistant("complete answer".into()),
            ]
        );
    }

    #[test]
    fn replay_keeps_a_tool_call_without_a_result() {
        let transcript = Transcript::from_messages(&[Message::assistant(
            String::new(),
            vec![ToolCall {
                id: "id".into(),
                name: "shell".into(),
                arguments: "{}".into(),
            }],
        )]);

        assert_eq!(
            transcript.entries(),
            &[Entry::Tool {
                name: "shell".into(),
                args: "{}".into(),
                output: String::new(),
                images: Vec::new(),
                is_error: false,
                running: false,
                started: None,
            }]
        );
    }

    #[test]
    fn replayed_subagent_results_use_dedicated_entries() {
        let message = Message::subagent_results(vec![SubagentResult {
            id: "sa-1".into(),
            name: "review".into(),
            status: "completed".into(),
            run_number: 1,
            content: "done".into(),
        }]);
        let transcript = Transcript::from_messages(&[message]);

        assert_eq!(
            transcript.entries(),
            &[Entry::SubagentResult {
                id: "sa-1".into(),
                name: "review".into(),
                status: "completed".into(),
                content: "done".into(),
            }]
        );
    }

    #[test]
    fn focus_does_nothing_when_the_transcript_is_empty() {
        let mut transcript = Transcript::from_messages(&[]);
        transcript.focus();
        assert!(!transcript.is_focused());
        assert_eq!(transcript.selected_index(), None);
    }

    #[test]
    fn closing_search_restores_the_focus_it_found() {
        let mut transcript = Transcript::from_messages(&[crate::provider::Message::assistant(
            "hello".into(),
            Vec::new(),
        )]);

        transcript.open_search();
        assert!(transcript.is_focused(), "search marks the selected match");
        transcript.close_search();
        assert!(
            !transcript.is_focused(),
            "the composer must get keys back when search opened from it"
        );

        transcript.focus();
        transcript.open_search();
        transcript.close_search();
        assert!(
            transcript.is_focused(),
            "block navigation resumes when search opened from it"
        );
    }

    #[test]
    fn search_selects_the_matching_entry_for_reveal() {
        let mut transcript = Transcript::from_messages(&[
            Message::assistant("alpha".into(), vec![]),
            Message::assistant("beta unique".into(), vec![]),
        ]);
        transcript.open_search();
        for character in "unique".chars() {
            transcript.search_push(character);
        }
        for _ in 0..100 {
            if transcript.poll_search() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(transcript.selected_index(), Some(1));
        assert!(transcript.take_reveal_selected());
        assert!(transcript.set_selected_expanded(true));
    }
}
