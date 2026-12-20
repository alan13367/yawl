//! The agent loop: send messages, stream, execute tool calls, append results,
//! and repeat until the model stops calling tools. Iterations are uncapped;
//! Ctrl+C aborts the in-flight turn, not the process.

mod conversation;
mod events;

use crate::background::BackgroundProcessManager;
use crate::cancellation::CancellationToken;
use crate::config::{Config, ConfigChange, ConfigChangeEffect};
use crate::error::Error;
use crate::provider::{Message, TurnInput, UsageSummary};
use crate::session::{PlanState, Session};
use crate::subagent::SubagentManager;
use crate::tools::Registry;

pub use conversation::UndoReport;
pub(crate) use conversation::{Conversation, RunLimits, SteerInbox, TurnRequest};
pub use events::{PlanPhase, TurnEvent};

/// A persistent user-facing conversation.
pub struct Agent {
    conversation: Conversation,
}

impl Agent {
    pub fn new(config: Config, model: String, session: Session) -> Self {
        Self {
            conversation: Conversation::persistent(config, model, session),
        }
    }

    /// Opens a saved log directly and performs the same recovery as `/resume`.
    /// `warning` is about its folder, and joins [`Self::session_warning`].
    pub(crate) fn resume(
        config: Config,
        model: String,
        session: Session,
        warning: Option<String>,
    ) -> Result<Self, Error> {
        let mut agent = Self::new(config, model, session);
        agent.conversation.recover(warning)?;
        Ok(agent)
    }

    pub fn context_window(&self) -> u64 {
        self.conversation.context_window()
    }

    pub fn config(&self) -> &Config {
        self.conversation.config()
    }

    pub fn model(&self) -> &str {
        self.conversation.model()
    }

    pub fn session_id(&self) -> &str {
        self.conversation.session_id()
    }

    pub fn messages(&self) -> &[Message] {
        self.conversation.messages()
    }

    /// Records a command the user ran with `!` and its output as a turn of
    /// its own. Returns a warning when its `/undo` checkpoint failed.
    pub(crate) fn record_shell_run(
        &mut self,
        script: &str,
        output: &str,
    ) -> Result<Option<String>, Error> {
        self.conversation.record_shell_run(script, output)
    }

    /// A note about history the session log could not restore.
    pub(crate) fn session_warning(&self) -> Option<String> {
        self.conversation.session_warning()
    }

    pub fn context_tokens(&self) -> u64 {
        self.conversation.context_tokens()
    }

    pub fn usage(&self) -> UsageSummary {
        self.conversation.usage()
    }

    pub(crate) fn subagents(&self) -> SubagentManager {
        self.conversation.subagent_manager()
    }

    pub(crate) fn background_processes(&self) -> BackgroundProcessManager {
        self.conversation.background_manager()
    }

    pub(crate) fn cancellation_token(&self) -> CancellationToken {
        self.conversation.cancellation_token()
    }

    pub(crate) fn steer_inbox(&self) -> SteerInbox {
        self.conversation.steer_inbox()
    }

    pub(crate) fn question_broker(&self) -> crate::tools::QuestionBroker {
        self.conversation.question_broker()
    }

    pub(crate) fn enable_interactive_questions(&self) {
        self.conversation.enable_interactive_questions();
    }

    pub(crate) fn active_goal(&self) -> Option<&str> {
        self.conversation.active_goal()
    }

    pub(crate) fn plan_state(&self) -> Option<&PlanState> {
        self.conversation.plan_state()
    }

    pub(crate) fn active_plan(&self) -> Option<&str> {
        self.conversation.active_plan()
    }

    pub(crate) fn plan_ready_this_turn(&self) -> bool {
        self.conversation.plan_ready_this_turn()
    }

    pub(crate) fn take_unaccepted_steers(&self) -> Vec<TurnInput> {
        self.conversation.take_unaccepted_steers()
    }

    pub(crate) fn start_goal(&mut self, input: TurnInput) -> Result<Option<String>, Error> {
        self.conversation.start_goal(input)
    }

    pub(crate) fn cancel_goal(&mut self) -> Result<bool, Error> {
        self.conversation.cancel_goal()
    }

    pub(crate) fn start_plan(&mut self, input: TurnInput) -> Result<Option<String>, Error> {
        self.conversation.start_plan(input)
    }

    pub(crate) fn cancel_plan(&mut self) -> Result<bool, Error> {
        self.conversation.cancel_plan()
    }

    pub(crate) fn clear_cancellation(&self) {
        self.conversation.clear_cancellation();
    }

    /// Disables automatic subagent follow-ups and adjusts orchestration
    /// guidance for a one-shot print-mode run.
    pub fn set_print_mode(&mut self) {
        self.conversation.set_print_mode();
    }

    /// Runs with a subagent preset's tool allowlist and role instruction
    /// (`yawl --agent`).
    pub(crate) fn apply_preset(&mut self, preset: &crate::subagent::AgentPreset) {
        self.conversation
            .apply_preset(preset.tools.clone(), preset.prompt.clone());
    }

    pub(crate) fn switch_model(&mut self, model: String) -> Result<(), Error> {
        self.conversation.switch_model(model)
    }

    pub(crate) fn set_reasoning_effort(&mut self, effort: Option<String>) -> Result<(), Error> {
        self.conversation.set_reasoning_effort(effort)
    }

    pub(crate) fn sync_display_config(&mut self, config: &Config) {
        self.conversation.sync_display_config(config);
    }

    pub fn reset(&mut self) -> Result<(), Error> {
        self.conversation.reset()
    }

    pub fn delete_session(&mut self, id: &str) -> Result<(), Error> {
        self.conversation.delete_session(id)
    }

    pub fn discard_if_empty(&mut self) -> Result<bool, Error> {
        self.conversation.discard_if_empty()
    }

    pub fn load_session(&mut self, id: &str) -> Result<(), Error> {
        self.conversation.load_session(id)
    }

    /// Reverts the last user-initiated turn.
    ///
    /// # Errors
    ///
    /// Returns session or checkpoint I/O errors.
    pub fn undo_last_turn(&mut self) -> Result<UndoReport, Error> {
        self.conversation.undo_last_turn()
    }

    /// Every path `write_file`/`edit_file` touched this session, each with its
    /// oldest pre-image.
    pub fn touched_files(&self) -> Vec<crate::checkpoint::TouchedFile> {
        self.conversation.touched_files()
    }

    pub fn scan_tools(&mut self) -> Registry {
        self.conversation.scan_tools()
    }

    pub(crate) fn change_global_config(
        &mut self,
        change: ConfigChange,
    ) -> Result<ConfigChangeEffect, Error> {
        self.conversation.change_global_config(change)
    }

    pub(crate) fn change_global_config_batch(
        &mut self,
        changes: Vec<ConfigChange>,
    ) -> Result<Vec<ConfigChangeEffect>, Error> {
        self.conversation.change_global_config_batch(changes)
    }

    /// Runs one turn. Callers clear the cancellation token when a new job
    /// starts; an earlier cancel is kept so an interrupt is never lost.
    pub(crate) fn run(
        &mut self,
        request: TurnRequest,
        sink: &mut dyn FnMut(TurnEvent<'_>),
    ) -> Result<bool, Error> {
        self.conversation.run(request, sink)
    }

    /// Whether the last turn stopped early through an error or interrupt
    /// and can be continued from the saved history.
    pub(crate) fn can_continue(&self) -> bool {
        self.conversation.can_continue()
    }

    pub(crate) fn has_deferred_subagent_results(&self) -> bool {
        self.subagents().has_deferred()
    }

    pub(crate) fn run_deferred_subagent_results(
        &mut self,
        sink: &mut dyn FnMut(TurnEvent<'_>),
    ) -> Result<Option<bool>, Error> {
        self.conversation.run_deferred_subagent_results(sink)
    }

    /// Delivers settled subagent results and waits for still-running ones
    /// until nothing is pending. Follow-up turns stream through `sink`.
    /// Returns `false` when the pump was interrupted.
    pub fn pump_subagent_results(
        &mut self,
        sink: &mut dyn FnMut(TurnEvent<'_>),
        wait_slice_secs: u64,
    ) -> Result<bool, Error> {
        self.conversation
            .pump_subagent_results(sink, wait_slice_secs)
    }

    /// Summarizes older history (`/compact`).
    pub(crate) fn compact(&mut self, sink: &mut dyn FnMut(TurnEvent<'_>)) -> Result<(), Error> {
        self.conversation.compact(sink)
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        self.subagents().shutdown_and_discard();
        self.background_processes().shutdown_and_discard();
    }
}
