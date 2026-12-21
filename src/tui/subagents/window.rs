//! Subagents as plain data for the desktop app.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::desktop::{Entry, Step, Subagent, ToolStatus, Waiting};
use crate::subagent::{
    QueuedSubagentMessage, SubagentManager, SubagentSnapshot, SubagentTranscriptItem,
};
use crate::text::{Tabs, sanitize_block, sanitize_line};
use crate::tui::tool_view;

use super::headline;

/// What one subagent did up to when this was made.
pub struct SubagentLog {
    snapshot: SubagentSnapshot,
    /// Past the transcript: what is still being written or runs now.
    live: Vec<Live>,
    thoughts: bool,
}

#[derive(Clone, Copy)]
enum Live {
    Thought,
    Answer,
    Tool,
}

impl SubagentLog {
    pub(in crate::tui) fn new(manager: &SubagentManager, id: &str, thoughts: bool) -> Option<Self> {
        let (snapshots, _) = manager.display_snapshots(Some(id));
        let snapshot = snapshots.into_iter().find(|it| it.id.as_str() == id)?;
        Some(Self::from_snapshot(snapshot, thoughts))
    }

    pub(super) fn from_snapshot(snapshot: SubagentSnapshot, thoughts: bool) -> Self {
        let live = [
            (!snapshot.live_reasoning.trim().is_empty()).then_some(Live::Thought),
            (!snapshot.live_assistant.trim().is_empty()).then_some(Live::Answer),
            snapshot.current_tool.is_some().then_some(Live::Tool),
        ];
        Self {
            live: live.into_iter().flatten().collect(),
            snapshot,
            thoughts,
        }
    }

    pub fn subagent(&self) -> Subagent {
        subagent(&self.snapshot)
    }

    /// The first item that is still kept. Earlier ones are gone, and the
    /// others keep their indexes.
    pub fn first_entry(&self) -> usize {
        self.snapshot.dropped_items
    }

    /// One more than the last index.
    pub fn entry_count(&self) -> usize {
        self.first_entry() + self.snapshot.transcript.len() + self.live.len()
    }

    /// Whether it shows what the model thinks.
    pub fn shows_thoughts(&self) -> bool {
        self.thoughts
    }

    /// The transcript item at `index`, or what is live there.
    fn item(&self, index: usize) -> Option<Result<&Arc<SubagentTranscriptItem>, Live>> {
        let index = index.checked_sub(self.first_entry())?;
        let settled = &self.snapshot.transcript;
        match settled.get(index) {
            Some(item) => Some(Ok(item)),
            None => self.live.get(index - settled.len()).copied().map(Err),
        }
    }

    /// Like `Session::step`.
    pub fn step(&self, index: usize) -> Option<(Step, bool)> {
        Some(match self.item(index)? {
            Ok(item) => {
                let step = match &**item {
                    SubagentTranscriptItem::User { .. } | SubagentTranscriptItem::Steer { .. } => {
                        Step::Message
                    }
                    SubagentTranscriptItem::Assistant(text) if text.trim().is_empty() => {
                        return None;
                    }
                    SubagentTranscriptItem::Assistant(_) => Step::Answer,
                    SubagentTranscriptItem::Reasoning { .. } => Step::Thought,
                    SubagentTranscriptItem::Tool {
                        name,
                        arguments,
                        output,
                        is_error,
                    } => {
                        let status = if *is_error {
                            ToolStatus::Failed
                        } else {
                            ToolStatus::Done
                        };
                        let brief = tool_view::brief(name, arguments, output, status, &[]);
                        Step::Tool(brief)
                    }
                };
                (step, false)
            }
            Err(Live::Thought) => (Step::Thought, true),
            Err(Live::Answer) => (Step::Answer, true),
            Err(Live::Tool) => {
                let tool = self.snapshot.current_tool.as_ref()?;
                let running = ToolStatus::Running;
                let brief = tool_view::brief(&tool.name, &tool.arguments, "", running, &[]);
                (Step::Tool(brief), true)
            }
        })
    }

    /// The item at `index`, or `None` when it is gone, hidden, or empty.
    pub fn entry(&self, index: usize) -> Option<Entry> {
        let snapshot = &self.snapshot;
        let thought = |entry| self.thoughts.then_some(entry);
        match self.item(index)? {
            Ok(item) => match &**item {
                SubagentTranscriptItem::User { text, private }
                | SubagentTranscriptItem::Steer { text, private } => {
                    let text = block(text);
                    Some(if *private {
                        Entry::User(text)
                    } else {
                        Entry::Instruction(text)
                    })
                }
                SubagentTranscriptItem::Assistant(text) => {
                    (!text.trim().is_empty()).then(|| Entry::Assistant {
                        text: block(text),
                        streaming: false,
                    })
                }
                SubagentTranscriptItem::Reasoning { text, duration, .. } => {
                    thought(Entry::Reasoning {
                        text: block(text),
                        streaming: false,
                        duration: *duration,
                    })
                }
                SubagentTranscriptItem::Tool {
                    name,
                    arguments,
                    output,
                    is_error,
                } => {
                    let call = (name.as_str(), arguments.as_str(), output.as_str());
                    let tool = tool_view::plain_tool(call, *is_error, None, &[]);
                    Some(Entry::Tool(tool))
                }
            },
            Err(Live::Thought) => thought(Entry::Reasoning {
                text: block(&snapshot.live_reasoning),
                streaming: snapshot.live_reasoning_duration.is_none(),
                duration: snapshot
                    .live_reasoning_duration
                    .or_else(|| snapshot.live_reasoning_started.map(|it| it.elapsed())),
            }),
            Err(Live::Answer) => Some(Entry::Assistant {
                text: block(&snapshot.live_assistant),
                streaming: true,
            }),
            Err(Live::Tool) => {
                let live = snapshot.current_tool.as_ref()?;
                let call = (live.name.as_str(), live.arguments.as_str(), "");
                let tool = tool_view::plain_tool(call, false, Some(live.started), &[]);
                Some(Entry::Tool(tool))
            }
        }
    }

    /// Messages it has not read yet: those for its running turn, then those
    /// for after it.
    pub fn waiting(&self) -> Vec<Waiting> {
        let plain = |steers: bool| {
            move |message: &QueuedSubagentMessage| Waiting {
                text: line(&message.text),
                steers,
            }
        };
        let steers = self.snapshot.pending_steers.iter().map(plain(true));
        steers
            .chain(self.snapshot.queued_messages.iter().map(plain(false)))
            .collect()
    }

    /// How long its current or last run took.
    pub fn elapsed(&self) -> Duration {
        self.snapshot.elapsed(Instant::now())
    }
}

pub(in crate::tui) fn subagent(snapshot: &SubagentSnapshot) -> Subagent {
    Subagent {
        id: snapshot.id.to_string(),
        name: line(&snapshot.name),
        preset: (snapshot.agent != "default").then(|| line(&snapshot.agent)),
        model: line(&snapshot.model),
        task: line(&snapshot.task),
        status: snapshot.state().to_string(),
        active: snapshot.status.is_active(),
        failed: snapshot.has_failed(),
        activity: line(&headline(snapshot)),
        problem: (!snapshot.error.is_empty()).then(|| block(&snapshot.error)),
        elapsed: snapshot.elapsed(Instant::now()),
        requests: snapshot.requests,
        context_tokens: snapshot.context_tokens,
        context_window: snapshot.context_window,
    }
}

fn line(text: &str) -> String {
    sanitize_line(text, Tabs::Space)
}

fn block(text: &str) -> String {
    sanitize_block(text).into_owned()
}
