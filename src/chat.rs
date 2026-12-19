//! A live session as an interactive front end shows and drives it, with
//! nothing about the terminal in it: what the session looks like right now
//! ([`Chat`]), and the jobs that change it on a worker thread
//! ([`RunningJob`]). The terminal interface adds layout, input, and menus.

mod diff;
mod job;
mod search;
mod shell;
mod submission;
mod transcript;
mod update;

use std::collections::VecDeque;
use std::time::Instant;

use crate::agent::{Agent, PlanPhase, TurnRequest};
use crate::provider::UsageSummary;

pub(crate) use diff::{DiffKind, DiffLine, edit_diff};
pub(crate) use job::{Job, RunningJob, Wake};
pub(crate) use submission::{AttachedImage, StagedImage, Submission};
#[cfg(test)]
pub(crate) use transcript::TranscriptEvent;
pub(crate) use transcript::{Entry, Transcript};
pub(crate) use update::Update;

/// What a session looks like right now. It mirrors the agent, so a front end
/// can show it while a job owns the agent.
pub(crate) struct Chat {
    pub(crate) transcript: Transcript,
    pub(crate) model: String,
    pub(crate) reasoning_effort: Option<String>,
    pub(crate) hide_reasoning: bool,
    /// What the running job is doing, or the result of the last small action.
    pub(crate) activity: String,
    /// Start of the in-flight turn, driving the turn timer.
    pub(crate) turn_started: Option<Instant>,
    pub(crate) context_tokens: u64,
    pub(crate) context_window: u64,
    pub(crate) usage: UsageSummary,
    /// Messages that wait for the running job to settle.
    pub(crate) queued_inputs: VecDeque<Submission>,
    /// Steering the running turn has not taken yet.
    pub(crate) pending_steers: VecDeque<Submission>,
    /// Set by a cancel, so waiting messages are not sent unasked.
    pub(crate) queue_paused: bool,
    /// Set after a turn fails, so an empty submission continues it.
    pub(crate) continue_offered: bool,
    pub(crate) active_goal: Option<String>,
    pub(crate) goal_running: bool,
    pub(crate) active_plan: Option<String>,
    pub(crate) plan_draft: bool,
    /// Plan phase of the running turn.
    pub(crate) plan_phase: Option<PlanPhase>,
}

impl Chat {
    pub(crate) fn from_agent(agent: &Agent) -> Self {
        let mut chat = Self {
            transcript: Transcript::from_messages(agent.messages()),
            model: agent.model().to_string(),
            reasoning_effort: crate::model::effective_reasoning_effort(
                agent.config(),
                agent.model(),
            )
            .map(str::to_string),
            hide_reasoning: agent.config().hide_reasoning,
            activity: String::new(),
            turn_started: None,
            context_tokens: agent.context_tokens(),
            context_window: agent.context_window(),
            usage: agent.usage(),
            queued_inputs: VecDeque::new(),
            pending_steers: VecDeque::new(),
            queue_paused: false,
            continue_offered: false,
            active_goal: None,
            goal_running: false,
            active_plan: None,
            plan_draft: false,
            plan_phase: None,
        };
        chat.sync_modes(agent);
        chat
    }

    /// An empty, idle session with fixed values, for tests to override with
    /// struct-update syntax.
    #[cfg(test)]
    pub(crate) fn test_default() -> Self {
        Self {
            transcript: Transcript::from_messages(&[]),
            model: "test".into(),
            reasoning_effort: None,
            hide_reasoning: false,
            activity: String::new(),
            turn_started: None,
            context_tokens: 0,
            context_window: 100,
            usage: UsageSummary::default(),
            queued_inputs: VecDeque::new(),
            pending_steers: VecDeque::new(),
            queue_paused: false,
            continue_offered: false,
            active_goal: None,
            goal_running: false,
            active_plan: None,
            plan_draft: false,
            plan_phase: None,
        }
    }

    /// Mirrors the agent's goal and plan.
    pub(crate) fn sync_modes(&mut self, agent: &Agent) {
        self.active_goal = agent.active_goal().map(str::to_string);
        self.active_plan = agent.active_plan().map(str::to_string);
        self.plan_draft = matches!(
            agent.plan_state(),
            Some(crate::session::PlanState::Draft { .. })
        );
    }

    /// Starts the elapsed and quiet clocks for an agent job. Jobs that begin
    /// without a typed message (resumed goals, `/continue`, subagent
    /// results) would otherwise inherit the quiet time since the last turn.
    pub(crate) fn begin_turn(&mut self, activity: &str) {
        self.activity = activity.into();
        self.turn_started = Some(Instant::now());
        self.plan_phase = None;
        self.transcript.mark_progress();
    }

    /// Shows `job` as started.
    fn begin_job(&mut self, agent: &Agent, job: &Job) {
        match job {
            Job::Turn { displayed, request } => {
                self.continue_offered = false;
                if let Some(displayed) = displayed {
                    self.transcript.push_user(displayed.clone());
                }
                self.begin_turn("sending");
                self.sync_modes(agent);
                self.goal_running = matches!(request, TurnRequest::Goal);
            }
            Job::Compact => self.apply(Update::Compacting),
            Job::Deferred => self.begin_turn("delivering subagent results"),
            Job::DownloadBrowser => self.apply(Update::DownloadingBrowser(0)),
            Job::Shell { script } => {
                self.transcript.begin_shell(script);
                self.activity = "running command".into();
            }
        }
    }

    /// Shows a requested cancel. Messages that were waiting stay paused, so
    /// stopping a turn never sends the next one.
    fn begin_cancel(&mut self) {
        self.queue_paused = !self.queued_inputs.is_empty() || !self.pending_steers.is_empty();
        self.transcript.mark_progress();
        self.activity = "canceling turn".into();
    }
}
