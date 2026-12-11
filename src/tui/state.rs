//! Mutable UI state and owned agent-event updates.

use crate::agent::{Agent, TurnEvent};
use crate::background::BackgroundProcessManager;
use crate::config::{Config, StatusBarConfig, UiColor};
use crate::provider::UsageSummary;
use crate::subagent::{SubagentManager, SubagentSnapshot};

use super::completion::{Completion, command_completions};
use super::events::{MouseEvent, MouseKind};
use super::git::{GitInitFlow, GitView};
use super::picker::{Picker, PickerAction};
use super::processes::ProcessView;
use super::subagents::SubagentView;
use super::transcript::{Transcript, TranscriptEvent};

pub(super) enum QuestionInput {
    Choices,
    Custom(Box<super::input::Editor>),
}

pub(super) struct ActiveQuestion {
    pub(super) snapshot: crate::tools::QuestionSnapshot,
    pub(super) selected: usize,
    pub(super) input: QuestionInput,
}

impl ActiveQuestion {
    pub(super) fn new(snapshot: crate::tools::QuestionSnapshot) -> Self {
        let selected = snapshot.question.recommended;
        Self {
            snapshot,
            selected,
            input: QuestionInput::Choices,
        }
    }

    pub(super) fn is_custom(&self) -> bool {
        matches!(self.input, QuestionInput::Custom(_))
    }
}

pub(super) const COPY_TOAST_TICKS: u8 = 15;

/// Ticks an idle transcript scroll bar stays visible before auto-hide
/// engages (~2s at the terminal's 100 ms raw-mode read timeout).
pub(super) const SCROLL_BAR_AUTO_HIDE_TICKS: u32 = 20;

/// Output-following state: where the viewport is pinned while scrolled up,
/// and the "Scroll to bottom" button drawn in that case.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct FollowState {
    /// Width and total transcript rows of the last rendered window.
    pub(super) anchor: Option<(usize, usize)>,
    /// Screen rows and columns (end-exclusive) of the jump button.
    pub(super) button: Option<JumpButton>,
    /// Last pointer cell (`column`, `row`) while the jump button is shown.
    /// Cleared when the button hides or the terminal loses focus, because
    /// motion tracking is off in those cases and a saved cell would be stale.
    pub(super) pointer: Option<(usize, usize)>,
    /// The last press landed on the jump button, so its release belongs to
    /// it too.
    pub(super) pressed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct JumpButton {
    pub(super) top: usize,
    pub(super) bottom: usize,
    pub(super) left: usize,
    pub(super) right: usize,
}

impl JumpButton {
    pub(super) fn contains(&self, row: usize, column: usize) -> bool {
        (self.top..self.bottom).contains(&row) && (self.left..self.right).contains(&column)
    }
}

/// Layout facts the scroll bar needs to render and hit-test. Captured each
/// frame while the bar is drawn.
#[derive(Debug, Clone, Copy)]
pub(super) struct ScrollGeometry {
    pub(super) rows: usize,
    pub(super) columns: usize,
    pub(super) max_scroll: usize,
    pub(super) travel: usize,
    pub(super) thumb_length: usize,
}

impl ScrollGeometry {
    /// Whether a screen cell lies on the rail, the last transcript column.
    pub(super) fn contains(&self, row: usize, column: usize) -> bool {
        column + 1 == self.columns && row < self.rows
    }
}

/// Committed colors captured when an accent or selection color picker opens.
/// The picker previews its highlighted row by overriding these for the whole
/// interface, and Escape restores the captured values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ColorPreview {
    pub(super) accent: UiColor,
    /// `None` when the selection color followed the accent, so the preview
    /// keeps following the previewed accent instead of freezing it.
    pub(super) selection: Option<UiColor>,
}

pub(super) struct ViewState {
    pub(super) transcript: Transcript,
    pub(super) tools_expanded: bool,
    pub(super) model: String,
    pub(super) reasoning_effort: Option<String>,
    pub(super) hide_reasoning: bool,
    pub(super) accent_color: UiColor,
    /// Effective selection highlight color: `selection_color` from the
    /// config when set, otherwise the accent color.
    pub(super) selection_color: UiColor,
    pub(super) status_bar: StatusBarConfig,
    /// Unsaved layout shown while the status-bar editor is open.
    pub(super) status_bar_draft: Option<StatusBarConfig>,
    /// Committed colors captured when a color picker opened. When set, the
    /// picker's highlighted row overrides the accent and/or selection color
    /// for the whole interface, and Escape restores these values.
    pub(super) color_preview: Option<ColorPreview>,
    pub(super) show_scroll_bar: bool,
    /// Whether the config enables the scroll bar at all. Kept beside the
    /// effective `show_scroll_bar` so auto-hide can re-show it on activity.
    pub(super) scroll_bar_enabled: bool,
    pub(super) scroll_bar_auto_hide: bool,
    /// Whether the terminal bell rings on settle and pending questions.
    pub(super) bell: bool,
    pub(super) scroll_bar_idle_ticks: u32,
    pub(super) scroll_geometry: Option<ScrollGeometry>,
    /// Keeps a scrolled-up viewport still while output streams in below it.
    pub(super) follow: FollowState,
    pub(super) scroll_bar_drag: Option<usize>,
    /// The pointer rests on the scroll rail, so the thumb draws wider. Only
    /// tracked while the bar is drawn; focus loss clears it.
    pub(super) scroll_bar_hovered: bool,
    /// Maps each transcript screen row (0..transcript height) to its owning
    /// transcript entry, captured each frame for click-to-expand hit-testing.
    /// `None` rows are padding, separators, or non-transcript content.
    pub(super) transcript_row_entries: Vec<Option<super::render::LineOwner>>,
    /// Pending mouse press for click (press+release on the same cell)
    /// detection. Drags select text instead of toggling expansion.
    pub(super) tool_click_press: Option<MouseEvent>,
    pub(super) copy_toast_ticks: u8,
    pub(super) spinner_tick: usize,
    /// Start of the in-flight turn, driving the status-bar turn timer.
    pub(super) turn_started: Option<std::time::Instant>,
    pub(super) context_tokens: u64,
    pub(super) context_window: u64,
    pub(super) usage: UsageSummary,
    pub(super) activity: String,
    pub(super) scroll_offset: usize,
    pub(super) queued_inputs: std::collections::VecDeque<super::input::Submission>,
    pub(super) pending_steers: std::collections::VecDeque<super::input::Submission>,
    pub(super) queue_paused: bool,
    /// Set after a turn fails, so Enter on an empty prompt continues it.
    pub(super) continue_offered: bool,
    pub(super) active_goal: Option<String>,
    pub(super) goal_running: bool,
    pub(super) active_plan: Option<String>,
    pub(super) plan_draft: bool,
    /// Plan phase of the running turn, which labels the composer.
    pub(super) plan_phase: Option<crate::agent::PlanPhase>,
    pub(super) pending_plan_implementation: bool,
    /// Set when the user agreed to download a browser.
    pub(super) pending_browser_download: bool,
    pub(super) question: Option<ActiveQuestion>,
    pub(super) pending_actions: std::collections::VecDeque<PickerAction>,
    pub(super) completions: Vec<Completion>,
    pub(super) completion_index: usize,
    /// Slash-command or `@` mention prefix last used to rank the completion
    /// menu. When it changes, the cursor returns to the first match.
    pub(super) completion_filter: Option<String>,
    /// Lazily-built project file index behind `@` mention completion.
    pub(super) file_index: super::files::FileIndex,
    pub(super) picker: Option<Picker>,
    pub(super) connection: Option<super::connection::ConnectFlow>,
    pub(super) model_refresh: Option<super::picker::ModelRefreshJob>,
    /// Whether subagent orchestration is enabled, mirrored from the config
    /// so busy-path commands can answer without the agent.
    pub(super) subagents_enabled: bool,
    pub(super) subagent_manager: SubagentManager,
    pub(super) subagent_snapshots: Vec<SubagentSnapshot>,
    /// Session-wide usage tokens across finished subagent runs.
    pub(super) subagent_tokens: u64,
    pub(super) subagent_view: Option<SubagentView>,
    pub(super) git_view: Option<GitView>,
    pub(super) git_job: Option<super::git::jobs::GitJob>,
    /// Repository-init modal opened by `/git` outside a work tree: asks for
    /// a remote URL, then runs the first-commit push flow.
    pub(super) git_init: Option<GitInitFlow>,
    pub(super) background_processes: BackgroundProcessManager,
    pub(super) background_active_count: usize,
    pub(super) process_view: Option<ProcessView>,
    pub(super) render_cache: super::render::RenderCache,
    /// Project facts under the welcome wordmark of an empty session.
    pub(super) welcome: super::render::WelcomeDetails,
}

impl ViewState {
    /// An empty, idle view with fixed values, for tests to override with
    /// struct-update syntax.
    #[cfg(test)]
    pub(super) fn test_default() -> Self {
        Self {
            transcript: Transcript::from_messages(&[]),
            tools_expanded: false,
            model: "test".into(),
            reasoning_effort: None,
            hide_reasoning: false,
            accent_color: UiColor::WHITE,
            selection_color: UiColor::WHITE,
            status_bar: Default::default(),
            status_bar_draft: None,
            color_preview: None,
            show_scroll_bar: true,
            scroll_bar_enabled: true,
            scroll_bar_auto_hide: false,
            bell: false,
            scroll_bar_idle_ticks: 0,
            scroll_geometry: None,
            follow: Default::default(),
            scroll_bar_drag: None,
            scroll_bar_hovered: false,
            transcript_row_entries: Vec::new(),
            tool_click_press: None,
            copy_toast_ticks: 0,
            spinner_tick: 0,
            turn_started: None,
            context_tokens: 0,
            context_window: 100,
            usage: UsageSummary::default(),
            activity: String::new(),
            scroll_offset: 0,
            queued_inputs: std::collections::VecDeque::new(),
            pending_steers: std::collections::VecDeque::new(),
            queue_paused: false,
            continue_offered: false,
            active_goal: None,
            goal_running: false,
            active_plan: None,
            plan_draft: false,
            plan_phase: None,
            pending_plan_implementation: false,
            pending_browser_download: false,
            question: None,
            pending_actions: std::collections::VecDeque::new(),
            completions: Vec::new(),
            completion_index: 0,
            completion_filter: None,
            file_index: super::files::FileIndex::default(),
            picker: None,
            connection: None,
            model_refresh: None,
            subagent_manager: SubagentManager::new("test".into(), 3),
            subagent_snapshots: Vec::new(),
            subagent_tokens: 0,
            subagents_enabled: false,
            subagent_view: None,
            background_processes: BackgroundProcessManager::default(),
            background_active_count: 0,
            process_view: None,
            git_view: None,
            git_job: None,
            git_init: None,
            render_cache: super::render::RenderCache::default(),
            welcome: Default::default(),
        }
    }

    pub(super) fn from_agent(agent: &Agent) -> Self {
        let completions = command_completions(agent);
        let mut state = Self {
            transcript: Transcript::from_messages(agent.messages()),
            tools_expanded: false,
            model: agent.model().to_string(),
            reasoning_effort: crate::model::effective_reasoning_effort(
                agent.config(),
                agent.model(),
            )
            .map(str::to_string),
            hide_reasoning: agent.config().hide_reasoning,
            accent_color: agent.config().accent_color,
            selection_color: agent.config().effective_selection_color(),
            status_bar: agent.config().status_bar.clone(),
            status_bar_draft: None,
            color_preview: None,
            scroll_bar_enabled: agent.config().scroll_bar,
            scroll_bar_auto_hide: agent.config().scroll_bar_auto_hide,
            bell: agent.config().bell,
            show_scroll_bar: agent.config().scroll_bar,
            scroll_bar_idle_ticks: 0,
            scroll_geometry: None,
            follow: Default::default(),
            scroll_bar_drag: None,
            scroll_bar_hovered: false,
            transcript_row_entries: Vec::new(),
            tool_click_press: None,
            copy_toast_ticks: 0,
            spinner_tick: 0,
            turn_started: None,
            context_tokens: agent.context_tokens(),
            context_window: agent.context_window(),
            usage: agent.usage(),
            activity: String::new(),
            scroll_offset: 0,
            queued_inputs: std::collections::VecDeque::new(),
            pending_steers: std::collections::VecDeque::new(),
            queue_paused: false,
            continue_offered: false,
            active_goal: agent.active_goal().map(str::to_string),
            goal_running: false,
            active_plan: agent.active_plan().map(str::to_string),
            plan_draft: matches!(
                agent.plan_state(),
                Some(crate::session::PlanState::Draft { .. })
            ),
            plan_phase: None,
            pending_plan_implementation: false,
            pending_browser_download: false,
            question: None,
            pending_actions: std::collections::VecDeque::new(),
            completions,
            completion_index: 0,
            completion_filter: None,
            file_index: super::files::FileIndex::default(),
            picker: None,
            connection: None,
            model_refresh: None,
            subagents_enabled: agent.config().subagents,
            subagent_manager: agent.subagents(),
            subagent_snapshots: agent.subagents().display_snapshots(None).0,
            subagent_tokens: agent.subagents().total_child_tokens(),
            subagent_view: None,
            git_view: None,
            git_job: None,
            git_init: None,
            background_processes: agent.background_processes(),
            background_active_count: agent.background_processes().active_count(),
            process_view: None,
            render_cache: super::render::RenderCache::default(),
            welcome: Default::default(),
        };
        state.refresh_welcome(agent);
        state
    }

    /// Gathers the welcome details only while the transcript is empty, since
    /// they cost session-list and instruction-file reads. Callers that can
    /// empty the transcript without rebuilding the view (`/undo`) call this.
    /// Replaces the transcript with one rebuilt from `messages`.
    pub(super) fn rebuild_transcript(&mut self, messages: &[crate::provider::Message]) {
        self.transcript = super::transcript::Transcript::from_messages(messages);
        self.render_cache.invalidate();
    }

    /// Mirrors the agent's goal and plan, which the composer and status bar
    /// show.
    pub(super) fn sync_modes(&mut self, agent: &Agent) {
        self.active_goal = agent.active_goal().map(str::to_string);
        self.active_plan = agent.active_plan().map(str::to_string);
        self.plan_draft = matches!(
            agent.plan_state(),
            Some(crate::session::PlanState::Draft { .. })
        );
    }

    pub(super) fn refresh_welcome(&mut self, agent: &Agent) {
        if !self.transcript.is_empty() {
            return;
        }
        let skill_count = self
            .completions
            .iter()
            .filter(|completion| completion.command.starts_with("/skill:"))
            .count();
        self.welcome = super::render::WelcomeDetails::gather(agent, skill_count);
    }

    pub(super) fn refresh_completions(&mut self, agent: &Agent) {
        self.completions = command_completions(agent);
        self.completion_index = 0;
        self.completion_filter = None;
    }

    /// Mirrors scroll-bar settings from the config into runtime state and
    /// recomputes effective visibility after a settings change or reload.
    /// Unrelated settings leave an auto-hidden bar hidden.
    pub(super) fn sync_scroll_bar_config(&mut self, config: &Config) {
        let enabling = config.scroll_bar && !self.scroll_bar_enabled;
        self.scroll_bar_enabled = config.scroll_bar;
        self.scroll_bar_auto_hide = config.scroll_bar_auto_hide;
        if !config.scroll_bar {
            self.show_scroll_bar = false;
            self.scroll_bar_idle_ticks = 0;
        } else if !config.scroll_bar_auto_hide || enabling {
            self.show_scroll_bar = true;
            self.scroll_bar_idle_ticks = 0;
        }
    }

    /// Starts previewing colors for the picker that is about to open,
    /// capturing the committed values so Escape can restore them.
    ///
    /// `selection` is the raw `selection_color` config value: `None` means the
    /// selection follows the accent, so previewing an accent keeps it in step.
    pub(super) fn begin_color_preview(&mut self, selection: Option<UiColor>) {
        self.color_preview = Some(ColorPreview {
            accent: self.accent_color,
            selection,
        });
    }

    /// Repaints the interface with a previewed accent color.
    pub(super) fn preview_accent_color(&mut self, accent: UiColor) {
        self.accent_color = accent;
        self.selection_color = self
            .color_preview
            .and_then(|preview| preview.selection)
            .unwrap_or(accent);
    }

    /// Repaints the interface with a previewed selection color, where `None`
    /// follows the accent color in effect.
    pub(super) fn preview_selection_color(&mut self, selection: Option<UiColor>) {
        self.selection_color = selection.unwrap_or(self.accent_color);
    }

    /// Repaints with the committed colors without ending the preview.
    pub(super) fn reset_color_preview(&mut self) {
        if let Some(preview) = self.color_preview {
            self.preview_accent_color(preview.accent);
        }
    }

    /// Restores the committed colors and stops previewing.
    pub(super) fn end_color_preview(&mut self) {
        if let Some(preview) = self.color_preview.take() {
            self.accent_color = preview.accent;
            self.selection_color = preview.selection.unwrap_or(preview.accent);
        }
    }

    /// Starts the elapsed and quiet clocks for an agent job. Jobs that begin
    /// without a typed message (resumed goals, `/continue`, subagent
    /// results) would otherwise inherit the quiet time since the last turn.
    pub(super) fn begin_turn(&mut self, activity: &str) {
        self.activity = activity.into();
        self.turn_started = Some(std::time::Instant::now());
        self.plan_phase = None;
        self.transcript.mark_progress();
    }

    /// Stops previewing while keeping the colors currently on screen, which
    /// are the ones just written to the configuration.
    pub(super) fn commit_color_preview(&mut self) {
        self.color_preview = None;
    }

    /// Accent color the transcript renders with. An active preview keeps the
    /// committed accent so browsing the palette does not re-render the whole
    /// transcript behind the open picker.
    pub(super) fn transcript_accent_color(&self) -> UiColor {
        self.color_preview
            .map_or(self.accent_color, |preview| preview.accent)
    }

    pub(super) fn notice(&mut self, text: impl Into<String>) {
        self.transcript.notice(text.into());
        self.scroll_offset = 0;
    }

    pub(super) fn apply(&mut self, update: Update) {
        let follow_bottom = self.scroll_offset == 0;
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
        if follow_bottom {
            self.scroll_offset = 0;
        }
    }
}

pub(super) enum Update {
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
    pub(super) fn from_event(event: TurnEvent<'_>) -> Self {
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

pub(super) fn advance_ticks(state: &mut ViewState) -> bool {
    let mut changed = false;
    if state.copy_toast_ticks > 0 {
        state.copy_toast_ticks -= 1;
        changed |= state.copy_toast_ticks == 0;
    }
    let has_active_subagent = state
        .subagent_snapshots
        .iter()
        .any(|snapshot| snapshot.status.is_active());
    let background_active_count = state.background_processes.active_count();
    if background_active_count != state.background_active_count {
        state.background_active_count = background_active_count;
        changed = true;
    }
    let animate = super::render::loading_label(&state.activity).is_some()
        || state.turn_started.is_some()
        || (state.transcript.is_empty()
            && state.spinner_tick < super::render::WELCOME_ANIMATION_TICKS)
        || state.subagent_view.is_some()
        || state.process_view.is_some()
        || has_active_subagent
        || background_active_count > 0;
    if animate {
        state.spinner_tick = state.spinner_tick.wrapping_add(1);
        changed = true;
    }
    if state.scroll_bar_enabled && state.scroll_bar_auto_hide && state.scroll_bar_drag.is_none() {
        if state.scroll_bar_hovered {
            // A pointer resting on the rail keeps the bar it is about to grab.
            state.scroll_bar_idle_ticks = 0;
        } else {
            state.scroll_bar_idle_ticks = state.scroll_bar_idle_ticks.saturating_add(1);
            if state.show_scroll_bar && state.scroll_bar_idle_ticks >= SCROLL_BAR_AUTO_HIDE_TICKS {
                state.show_scroll_bar = false;
                changed = true;
            }
        }
    }
    super::subagents::refresh(state);
    super::processes::refresh(state);
    changed |= super::git::poll_tick(state);
    if state.transcript.poll_search() {
        changed = true;
        if state.transcript.search_position().is_some()
            && state.transcript.set_selected_expanded(true)
        {
            state.render_cache.invalidate();
        }
    }
    changed
}

/// Re-shows the scroll bar and restarts its idle timer after scrolling
/// activity. A no-op when the bar is disabled entirely.
fn wake_scroll_bar(state: &mut ViewState) {
    if !state.scroll_bar_enabled {
        return;
    }
    state.show_scroll_bar = true;
    state.scroll_bar_idle_ticks = 0;
}

pub(super) fn scroll(state: &mut ViewState, amount: i32) {
    wake_scroll_bar(state);
    if amount >= 0 {
        state.scroll_offset = state.scroll_offset.saturating_add(amount as usize);
    } else {
        state.scroll_offset = state
            .scroll_offset
            .saturating_sub(amount.unsigned_abs() as usize);
    }
}

/// Thumb length and travel range for a viewport of `height` rows over
/// `total_lines` of content.
pub(super) fn scroll_bar_span(height: usize, total_lines: usize) -> (usize, usize) {
    let minimum = height.min(3);
    let length = (height * height / total_lines).clamp(minimum, height);
    (length, height - length)
}

/// Thumb top row for the current scroll offset. `scroll_offset` counts from
/// the bottom, so an offset of zero pins the thumb to the last row.
pub(super) fn scroll_bar_position(travel: usize, max_scroll: usize, scroll_offset: usize) -> usize {
    let viewport_top = max_scroll.saturating_sub(scroll_offset);
    (viewport_top * travel / max_scroll).min(travel)
}

/// Whether the pointer cell from the last motion report lies on the jump button.
pub(super) fn pointer_over_jump_button(state: &ViewState) -> bool {
    state.follow.button.is_some_and(|button| {
        state
            .follow
            .pointer
            .is_some_and(|(column, row)| button.contains(row, column))
    })
}

/// Drops a saved pointer cell. Returns whether one was stored, so focus loss
/// can redraw a highlighted pill.
pub(super) fn clear_jump_pointer(state: &mut ViewState) -> bool {
    state.follow.pointer.take().is_some()
}

/// Handles a press on the "Scroll to bottom" button. Returns true when the
/// event belongs to it: a press on the button, the release that ends that
/// press, or motion while the pointer is over it. Any other release reaches
/// text selection.
pub(super) fn handle_jump_button_mouse(state: &mut ViewState, event: MouseEvent) -> bool {
    if event.kind == MouseKind::Move && state.follow.button.is_some() {
        state.follow.pointer = Some((event.column, event.row));
    }
    match event.kind {
        MouseKind::Press => {
            let hit = state
                .follow
                .button
                .is_some_and(|button| button.contains(event.row, event.column));
            if hit {
                state.scroll_offset = 0;
                state.follow.button = None;
            }
            state.follow.pressed = hit;
            hit
        }
        MouseKind::Release => std::mem::take(&mut state.follow.pressed),
        MouseKind::Drag => false,
        MouseKind::Move => pointer_over_jump_button(state),
    }
}

/// Records whether the pointer in a mouse report rests on the scroll rail.
pub(super) fn hover_scroll_bar(state: &mut ViewState, event: MouseEvent) {
    state.scroll_bar_hovered = state
        .scroll_geometry
        .is_some_and(|geometry| geometry.contains(event.row, event.column));
}

/// Handles presses and drags on the transcript scroll bar. Returns true when
/// the event belongs to the bar so text selection leaves it alone.
pub(super) fn handle_scroll_bar_mouse(state: &mut ViewState, event: MouseEvent) -> bool {
    match event.kind {
        MouseKind::Move => false,
        MouseKind::Press => {
            let Some(geometry) = state.scroll_geometry else {
                return false;
            };
            if !geometry.contains(event.row, event.column) {
                state.scroll_bar_drag = None;
                return false;
            }
            let start =
                scroll_bar_position(geometry.travel, geometry.max_scroll, state.scroll_offset);
            let grab = if event.row >= start && event.row < start + geometry.thumb_length {
                event.row - start
            } else {
                geometry.thumb_length / 2
            };
            state.scroll_bar_drag = Some(grab);
            scroll_bar_jump(state, geometry, event.row, grab);
            wake_scroll_bar(state);
            true
        }
        MouseKind::Drag => {
            let Some(grab) = state.scroll_bar_drag else {
                return false;
            };
            if let Some(geometry) = state.scroll_geometry {
                scroll_bar_jump(state, geometry, event.row, grab);
                wake_scroll_bar(state);
            }
            true
        }
        MouseKind::Release => state.scroll_bar_drag.take().is_some(),
    }
}

fn scroll_bar_jump(state: &mut ViewState, geometry: ScrollGeometry, row: usize, grab: usize) {
    if geometry.travel == 0 || geometry.max_scroll == 0 {
        return;
    }
    let wanted = row.saturating_sub(grab).min(geometry.travel);
    let viewport_top = (wanted * geometry.max_scroll / geometry.travel).min(geometry.max_scroll);
    state.scroll_offset = geometry.max_scroll - viewport_top;
}
pub(super) fn toggle_tool_expansion(state: &mut ViewState) {
    state.tools_expanded = !state.tools_expanded;
    state.transcript.clear_expansion_overrides();
    state.tool_click_press = None;
    state.render_cache.invalidate();
    state.scroll_offset = 0;
    state.activity = if state.tools_expanded {
        "tool output expanded".into()
    } else {
        "tool output compact".into()
    };
}

/// Toggles a single tool/diff/thinking entry, leaving every other entry
/// untouched. Returns true when `index` names a card whose expansion changed.
pub(super) fn toggle_tool_entry(state: &mut ViewState, index: usize) -> bool {
    let Some(entry) = state.transcript.entry(index) else {
        return false;
    };
    if !matches!(
        entry,
        super::transcript::Entry::Tool { .. }
            | super::transcript::Entry::Diff { .. }
            | super::transcript::Entry::Reasoning { .. }
    ) {
        return false;
    }
    let default = super::render::entry_default_expanded(entry, state.tools_expanded);
    if state.transcript.toggle_entry_expanded(index, default) {
        state.transcript.select_entry(index);
        state.tool_click_press = None;
        state.render_cache.invalidate();
        true
    } else {
        false
    }
}

fn entry_at_mouse_row(state: &ViewState, row: usize) -> Option<super::render::LineOwner> {
    state.transcript_row_entries.get(row).copied().flatten()
}

/// Click-to-expand hit-test: a press+release on the exact same cell toggles
/// only that entry. Tool and diff cards toggle from any row; thinking blocks
/// only from their tag row, so clicks land on the reasoning text untouched.
/// Drags (different cells) stay reserved for text selection and return false.
pub(super) fn handle_tool_click(
    state: &mut ViewState,
    press: MouseEvent,
    release: MouseEvent,
) -> bool {
    if press.row != release.row || press.column != release.column {
        return false;
    }
    let Some(owner) = entry_at_mouse_row(state, release.row) else {
        return false;
    };
    if matches!(
        state.transcript.entry(owner.entry),
        Some(super::transcript::Entry::Reasoning { .. })
    ) && !owner.first
    {
        return false;
    }
    toggle_tool_entry(state, owner.entry)
}
