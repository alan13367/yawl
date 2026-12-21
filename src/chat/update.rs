//! Agent events as owned values, and what each one changes in a [`Chat`].

use crate::agent::TurnEvent;
use crate::provider::{SubagentResult, UsageSummary};

use super::Chat;
use super::transcript::TranscriptEvent;

pub(crate) enum Update {
    Transcript(TranscriptEvent),
    ToolPreparing {
        name: String,
    },
    Retrying {
        attempt: u32,
        delay_ms: u64,
        error: String,
    },
    Compacting,
    /// Percentage of the browser download that is done.
    DownloadingBrowser(u64),
    /// Output streamed by a running `!` shell command.
    ShellOutput(String),
    Compacted {
        replaced: usize,
    },
    PlanHandoff {
        path: String,
        replaced: usize,
    },
    PlanPhase(Option<crate::agent::PlanPhase>),
    Warning(String),
    SubagentResult(SubagentResult),
    WaitingForSubagents {
        active: usize,
    },
    SteerAccepted {
        text: String,
    },
    Usage {
        context_tokens: u64,
        context_window: u64,
        session_usage: UsageSummary,
    },
}

impl Update {
    pub(crate) fn from_event(event: TurnEvent<'_>) -> Self {
        match event {
            TurnEvent::TextDelta(text) => {
                Self::Transcript(TranscriptEvent::TextDelta(text.to_string()))
            }
            TurnEvent::ReasoningDelta { kind, text } => {
                Self::Transcript(TranscriptEvent::ReasoningDelta {
                    kind,
                    text: text.to_string(),
                })
            }
            TurnEvent::RetryReset => Self::Transcript(TranscriptEvent::RetryReset),
            TurnEvent::Retrying {
                attempt,
                delay_ms,
                error,
            } => Self::Retrying {
                attempt,
                delay_ms,
                error,
            },
            TurnEvent::AssistantDone => Self::Transcript(TranscriptEvent::AssistantDone),
            TurnEvent::AssistantReplace(text) => {
                Self::Transcript(TranscriptEvent::AssistantReplace(text.to_string()))
            }
            TurnEvent::SteerAccepted { text } => Self::SteerAccepted {
                text: text.to_string(),
            },
            TurnEvent::ToolPreparing { name } => Self::ToolPreparing {
                name: name.to_string(),
            },
            TurnEvent::ToolStart { name, args } => Self::Transcript(TranscriptEvent::ToolStart {
                name: name.to_string(),
                args: args.to_string(),
            }),
            TurnEvent::ToolEnd {
                name,
                output,
                images,
                is_error,
            } => Self::Transcript(TranscriptEvent::ToolEnd {
                name: name.to_string(),
                output: output.to_string(),
                images: images.to_vec(),
                is_error,
            }),
            TurnEvent::Compacting => Self::Compacting,
            TurnEvent::Compacted { replaced } => Self::Compacted { replaced },
            TurnEvent::PlanHandoff { path, replaced } => Self::PlanHandoff {
                path: path.to_string(),
                replaced,
            },
            TurnEvent::PlanPhase(phase) => Self::PlanPhase(phase),
            TurnEvent::Warning(text) => Self::Warning(text),
            TurnEvent::SubagentResult(result) => Self::SubagentResult(result.clone()),
            TurnEvent::WaitingForSubagents { active } => Self::WaitingForSubagents { active },
            TurnEvent::Usage {
                context_tokens,
                context_window,
                request_usage: _,
                session_usage,
            } => Self::Usage {
                context_tokens,
                context_window,
                session_usage,
            },
        }
    }
}

impl Chat {
    /// Shows one step of the running job.
    pub(crate) fn apply(&mut self, update: Update) {
        match update {
            Update::Transcript(event) => {
                let hide_private_tool = match &event {
                    TranscriptEvent::ToolStart { name, .. }
                    | TranscriptEvent::ToolEnd { name, .. } => {
                        crate::tools::is_private_tool_name(name)
                    }
                    _ => false,
                };
                if hide_private_tool {
                    // Keep history valid without showing the internal tool.
                } else {
                    self.activity = match &event {
                        TranscriptEvent::TextDelta(_) => "responding".into(),
                        TranscriptEvent::ReasoningDelta { .. } if !self.hide_reasoning => {
                            "reasoning".into()
                        }
                        TranscriptEvent::ReasoningDelta { .. } => "responding".into(),
                        TranscriptEvent::ToolStart { name, .. } if name == "read_skill" => {
                            "loading skill".into()
                        }
                        TranscriptEvent::ToolStart { .. } => "running tool".into(),
                        TranscriptEvent::AssistantDone => String::new(),
                        TranscriptEvent::AssistantReplace(_) => self.activity.clone(),
                        TranscriptEvent::ToolEnd { .. } => "sending".into(),
                        TranscriptEvent::RetryReset => self.activity.clone(),
                    };
                    self.transcript.apply(event);
                }
            }
            Update::SteerAccepted { text } => {
                let _ = self.pending_steers.pop_front();
                self.transcript.push_steer(text);
            }
            Update::ShellOutput(text) => {
                self.transcript.shell_output(&text);
            }
            Update::ToolPreparing { name } => {
                // The provider freezes the thinking duration when it names
                // the tool, so close the live segment here too; otherwise
                // the spinner keeps ticking until ToolStart.
                self.transcript.close_streaming_reasoning();
                self.transcript.mark_progress();
                if !crate::tools::is_private_tool_name(&name) {
                    self.activity = match name.as_str() {
                        "write_file" => "preparing write".into(),
                        "edit_file" => "preparing edit".into(),
                        "read_skill" => "loading skill".into(),
                        _ => "preparing tool".into(),
                    };
                }
            }
            Update::Retrying {
                attempt,
                delay_ms,
                error,
            } => {
                self.activity = format!(
                    "attempt {attempt} failed, retrying in {:.1}s (Esc cancels): {}",
                    delay_ms as f64 / 1000.0,
                    crate::error::truncate(&error, 80)
                );
            }
            Update::DownloadingBrowser(percent) => {
                self.activity = format!("Downloading browser… {percent}%");
            }
            Update::Compacting => {
                self.transcript.mark_progress();
                self.activity = "compacting conversation".into();
            }
            Update::SubagentResult(result) => self.transcript.push_subagent_result(&result),
            Update::WaitingForSubagents { active } => {
                let noun = if active == 1 { "subagent" } else { "subagents" };
                self.activity = format!("waiting for {active} {noun}");
            }
            Update::Compacted { replaced } => {
                self.activity.clear();
                self.transcript
                    .notice(format!("Compacted {replaced} older messages."));
            }
            Update::PlanHandoff { path, replaced } => {
                self.activity.clear();
                let messages = if replaced == 1 { "message" } else { "messages" };
                self.transcript.notice(format!(
                    "Implementing the plan. The planning conversation ({replaced} {messages}) left the model's context, which now starts from the saved plan; the session log keeps it.\n\nPlan: `{path}`"
                ));
            }
            Update::PlanPhase(phase) => self.plan_phase = phase,
            Update::Warning(text) => {
                self.activity.clear();
                self.transcript.notice(text);
            }
            Update::Usage {
                context_tokens,
                context_window,
                session_usage,
            } => {
                self.context_tokens = context_tokens;
                self.context_window = context_window;
                self.usage = session_usage;
            }
        }
    }
}
