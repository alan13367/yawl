//! The TUI event loop. One loop serves an idle agent and an agent handed to
//! a worker thread for a job; only submissions, picker actions, and a
//! few keys behave differently while a job runs.
//!
//! While a job runs the worker owns the agent, so the UI cannot reach it by
//! construction: busy commands act on the config snapshot in the running job,
//! which is handed back when the job settles.

mod window;

pub use window::Session;

use std::io::Read;

use crate::agent::{Agent, TurnRequest};
use crate::chat::{Job, RunningJob, Submission, Wake};
use crate::error::Error;

use super::commands::{
    Command, activate_picker_action, busy_command, plan_handoff_picker, promote_queued,
};
use super::completion::handle_completion_key;
use super::events::{Event, EventReader, Key, event_requests_redraw};
use super::input::{EditAction, Editor};
use super::picker::{
    ActivePickers, PickerAction, paste_into_picker, picker_is_editing, picker_is_plan_handoff,
    poll_model_picker, sync_color_preview, take_picker_action,
};
use super::state::{ViewState, advance_ticks, scroll, toggle_tool_expansion};
use super::terminal::Terminal;
use super::worker::{
    activate_picker_action_while_busy, apply_focus_events, handle_mouse_selection,
    handle_question_key, handle_steering_while_busy, handle_submission_while_busy, is_cancel_key,
    mark_question_present, paste_clipboard_image, paste_question_answer, sync_question,
};
use super::{
    Submitted, connection, continue_turn, git, handle_submission, navigation, processes, subagents,
};

/// A job in progress, with the settings pickers that work without the agent.
struct Busy {
    job: RunningJob,
    pickers: ActivePickers,
}

struct Controller<R> {
    /// `None` while a job owns the agent.
    agent: Option<Agent>,
    state: ViewState,
    editor: Editor,
    terminal: Terminal,
    events: EventReader<R>,
    needs_draw: bool,
    /// Called when a job has news, for a front end that sleeps meanwhile.
    wake: Option<Wake>,
    /// Last, so the terminal is restored before a job that an error cut
    /// short is waited for.
    busy: Option<Busy>,
}

/// Whether the loop keeps running after handling something.
enum Flow {
    Continue,
    Quit,
}

/// Runs the loop until `/quit` and returns the agent.
pub(super) fn run<R: Read>(
    agent: Agent,
    state: ViewState,
    editor: Editor,
    terminal: Terminal,
    events: EventReader<R>,
) -> Result<Agent, Error> {
    let mut controller = Controller {
        agent: Some(agent),
        state,
        editor,
        terminal,
        events,
        needs_draw: true,
        wake: None,
        busy: None,
    };
    controller.run()?;
    controller
        .agent
        .take()
        .ok_or_else(|| Error::Protocol("the interface closed while a job was running".into()))
}

impl<R: Read> Controller<R> {
    fn run(&mut self) -> Result<(), Error> {
        loop {
            if let Flow::Quit = self.catch_up()? {
                return Ok(());
            }
            if self.needs_draw || self.terminal.size_changed() {
                self.draw()?;
            }
            let event = self.events.read_event()?;
            if let Flow::Quit = self.handle_batch(event)? {
                return Ok(());
            }
            if let Some(busy) = &mut self.busy {
                busy.job.forward_reasoning();
            }
        }
    }

    /// Applies a job's progress, settles finished jobs, and starts what
    /// waited for them, until there is nothing left to do now.
    fn catch_up(&mut self) -> Result<Flow, Error> {
        loop {
            if self.busy.is_some() {
                self.sync_job_view();
                if !self.job_finished() {
                    return Ok(Flow::Continue);
                }
                self.finish_job()?;
            } else {
                match self.start_idle_work()? {
                    Some(Flow::Quit) => return Ok(Flow::Quit),
                    Some(Flow::Continue) => {}
                    None => return Ok(Flow::Continue),
                }
            }
        }
    }

    fn draw(&mut self) -> Result<(), Error> {
        self.needs_draw = false;
        self.terminal.draw(&mut self.state, &self.editor)
    }

    /// Idle work that waits for the agent: a requested implementation,
    /// subagent results, queued picker changes, and queued messages.
    /// `None` means nothing was waiting.
    fn start_idle_work(&mut self) -> Result<Option<Flow>, Error> {
        let Some(agent) = self.agent.as_mut() else {
            return Ok(None);
        };
        if self.state.pending_plan_implementation {
            self.state.pending_plan_implementation = false;
            self.start_job(Job::Turn {
                displayed: None,
                request: TurnRequest::PlanImplement(None),
            })?;
            return Ok(Some(Flow::Continue));
        }
        if std::mem::take(&mut self.state.pending_browser_download) {
            self.start_job(Job::DownloadBrowser)?;
            return Ok(Some(Flow::Continue));
        }
        if agent.has_deferred_subagent_results() {
            self.start_job(Job::Deferred)?;
            return Ok(Some(Flow::Continue));
        }
        if let Some(action) = self.state.pending_actions.pop_front() {
            activate_picker_action(agent, &mut self.state, action);
            self.draw()?;
            return Ok(Some(Flow::Continue));
        }
        if self.state.picker.is_none()
            && !self.state.chat.queue_paused
            && let Some(input) = self.state.chat.queued_inputs.pop_front()
        {
            return self.submit(input).map(Some);
        }
        Ok(None)
    }

    /// Handles an idle submission, starting the job it asks for.
    fn submit(&mut self, input: Submission) -> Result<Flow, Error> {
        let Some(agent) = self.agent.as_mut() else {
            return Ok(Flow::Continue);
        };
        match handle_submission(
            agent,
            input,
            &mut self.state,
            &mut self.editor,
            &mut self.terminal,
        )? {
            Submitted::Quit => Ok(Flow::Quit),
            Submitted::Start(job) => {
                self.start_job(job)?;
                Ok(Flow::Continue)
            }
            Submitted::Handled => Ok(Flow::Continue),
        }
    }

    fn start_job(&mut self, job: Job) -> Result<(), Error> {
        let Some(agent) = self.agent.take() else {
            return Ok(());
        };
        if matches!(job, Job::Turn { .. }) {
            self.state.scroll_offset = 0;
        }
        let pickers = ActivePickers::from_agent(&agent);
        let job = RunningJob::start(agent, job, &mut self.state.chat, self.wake.clone())?;
        self.busy = Some(Busy { job, pickers });
        self.draw()
    }

    /// Applies the worker's progress and the pending question.
    fn sync_job_view(&mut self) {
        let Some(Busy { job, .. }) = &self.busy else {
            return;
        };
        self.needs_draw |= sync_question(&mut self.terminal, &mut self.state, &job.questions);
        self.needs_draw |= job.sync(&mut self.state.chat);
    }

    fn job_finished(&self) -> bool {
        self.busy
            .as_ref()
            .is_some_and(|busy| busy.job.is_finished())
    }

    /// Takes the agent back from a finished job and settles the view.
    fn finish_job(&mut self) -> Result<(), Error> {
        let Some(Busy { job, .. }) = self.busy.take() else {
            return Ok(());
        };
        let (agent, settled) = job.finish(&mut self.state.chat)?;
        self.agent = Some(agent);
        // A Ctrl+C meant for the job must not act on what comes next.
        crate::set_interrupted(false);
        self.needs_draw = true;
        self.state.question = None;
        if settled.rebuilt {
            self.state.render_cache.invalidate();
        }
        if settled.paused {
            self.state
                .notice("Waiting messages paused. Use /unqueue and Enter to send them when ready.");
        }
        for notice in settled.notices {
            self.state.notice(notice);
        }
        if settled.announce && self.state.bell {
            self.terminal.ring_bell();
        }
        if settled.plan_ready {
            self.state.picker = Some(plan_handoff_picker());
        }
        match settled.follow_up {
            Some(job) => self.start_job(job),
            None => Ok(()),
        }
    }

    /// Handles `event` and every event already waiting behind it.
    fn handle_batch(&mut self, mut event: Event) -> Result<Flow, Error> {
        loop {
            let (next, focus_redraw) =
                apply_focus_events(event, &mut self.events, &mut self.terminal, &mut self.state)?;
            self.needs_draw |= focus_redraw;
            let Some(next) = next else {
                return Ok(Flow::Continue);
            };
            if let Flow::Quit = self.handle_event(next)? {
                return Ok(Flow::Quit);
            }
            if !self.events.has_pending() {
                return Ok(Flow::Continue);
            }
            event = self.events.read_event()?;
        }
    }

    fn handle_event(&mut self, event: Event) -> Result<Flow, Error> {
        self.needs_draw |= event_requests_redraw(&event);
        if matches!(event, Event::Tick) {
            self.needs_draw |= self.terminal.remote().poll(&mut self.state);
            if crate::interrupted() {
                crate::set_interrupted(false);
                self.interrupt();
                self.needs_draw = true;
            }
            if let Some(busy) = &self.busy {
                busy.job.nudge();
            }
        }
        // Dashboards and modals own every event while open.
        if self.state.git_init.is_some() {
            self.needs_draw = true;
            git::handle_init_event(&mut self.state, event);
            return Ok(Flow::Continue);
        }
        if self.state.subagent_view.is_some() {
            self.needs_draw = true;
            subagents::handle_event(&mut self.state, &mut self.editor, event);
            return Ok(Flow::Continue);
        }
        if self.state.process_view.is_some() {
            self.needs_draw = true;
            processes::handle_event(&mut self.state, event);
            return Ok(Flow::Continue);
        }
        if self.state.git_view.is_some() {
            self.needs_draw = true;
            git::handle_event(&mut self.state, &mut self.editor, event);
            return Ok(Flow::Continue);
        }
        if self.busy.is_some() && self.state.question.is_some() {
            self.handle_question_event(event)?;
            return Ok(Flow::Continue);
        }
        if self.state.picker.is_some() {
            return self.handle_picker_event(event);
        }
        match event {
            Event::Tick => self.poll_ticks(),
            Event::FocusGained | Event::FocusLost => {}
            Event::MouseScroll(amount) => scroll(&mut self.state, amount),
            Event::Mouse(mouse) => {
                self.needs_draw |=
                    handle_mouse_selection(&mut self.terminal, &mut self.state, mouse)?;
            }
            Event::Paste(text) => self.paste(&text),
            Event::Key(key) => return self.handle_key(key),
        }
        Ok(Flow::Continue)
    }

    fn poll_ticks(&mut self) {
        self.needs_draw |= advance_ticks(&mut self.state);
        self.needs_draw |= connection::poll(&mut self.state);
        self.needs_draw |= poll_model_picker(&mut self.state);
    }

    /// Ctrl+C from outside the TUI (SIGINT): stop a dashboard's operation,
    /// otherwise stop subagents and the running turn or clear the editor.
    fn interrupt(&mut self) {
        if git::handle_interrupt(&mut self.state)
            || processes::handle_interrupt(&mut self.state)
            || subagents::handle_interrupt(&mut self.state, &mut self.editor)
        {
            return;
        }
        self.state.subagent_manager.interrupt_all();
        match &self.busy {
            Some(Busy { job, .. }) => {
                job.cancel(&mut self.state.chat);
            }
            None => {
                self.editor.clear();
                self.state.chat.activity = "input cleared".into();
            }
        }
    }

    fn handle_question_event(&mut self, event: Event) -> Result<(), Error> {
        let Some(Busy { job, .. }) = &self.busy else {
            return Ok(());
        };
        match event {
            Event::Key(Key::Ctrl('c')) => {
                job.cancel(&mut self.state.chat);
            }
            Event::Key(Key::Escape)
                if self
                    .state
                    .question
                    .as_ref()
                    .is_none_or(|question| !question.is_custom()) =>
            {
                job.cancel(&mut self.state.chat);
            }
            Event::Key(key) => {
                if let Some(question) = self.state.question.as_mut() {
                    handle_question_key(question, &job.questions, key);
                }
            }
            Event::Tick => {
                self.needs_draw |= advance_ticks(&mut self.state);
                self.needs_draw |=
                    sync_question(&mut self.terminal, &mut self.state, &job.questions);
            }
            Event::MouseScroll(amount) => {
                mark_question_present(self.state.question.as_ref(), &job.questions);
                scroll(&mut self.state, amount);
            }
            Event::Mouse(mouse) => {
                // Scroll-bar drags and jump-button clicks scroll the
                // transcript; bare pointer motion proves nothing.
                if mouse.kind != super::events::MouseKind::Move {
                    mark_question_present(self.state.question.as_ref(), &job.questions);
                }
                self.needs_draw |=
                    handle_mouse_selection(&mut self.terminal, &mut self.state, mouse)?;
            }
            Event::Paste(text) => {
                mark_question_present(self.state.question.as_ref(), &job.questions);
                paste_question_answer(&mut self.state, &text);
            }
            Event::FocusGained | Event::FocusLost => {}
        }
        Ok(())
    }

    fn handle_picker_event(&mut self, event: Event) -> Result<Flow, Error> {
        // The plan handoff picker sits over the finished plan, which stays
        // scrollable while the agent is idle.
        let plan_handoff = self.busy.is_none()
            && self
                .state
                .picker
                .as_ref()
                .is_some_and(picker_is_plan_handoff);
        match event {
            Event::Key(Key::Ctrl('l')) => self.terminal.invalidate(),
            Event::Key(Key::PageUp) if plan_handoff => scroll(&mut self.state, 10),
            Event::Key(Key::PageDown) if plan_handoff => scroll(&mut self.state, -10),
            Event::Key(key) => {
                if let Some(action) = take_picker_action(&mut self.state, &mut self.editor, key) {
                    self.activate_picker(action);
                } else {
                    sync_color_preview(&mut self.state);
                }
            }
            Event::Paste(text) if picker_is_editing(&self.state) => {
                paste_into_picker(&mut self.state, &mut self.editor, &text);
            }
            Event::MouseScroll(amount) if plan_handoff => scroll(&mut self.state, amount),
            Event::Mouse(mouse) => {
                self.needs_draw |=
                    handle_mouse_selection(&mut self.terminal, &mut self.state, mouse)?;
            }
            Event::Tick => self.poll_ticks(),
            Event::MouseScroll(_) | Event::Paste(_) | Event::FocusGained | Event::FocusLost => {}
        }
        Ok(Flow::Continue)
    }

    fn activate_picker(&mut self, action: PickerAction) {
        if let Some(agent) = self.agent.as_mut() {
            activate_picker_action(agent, &mut self.state, action);
            return;
        }
        let Some(Busy { job, pickers }) = &mut self.busy else {
            return;
        };
        if let PickerAction::SendQueued(index) = action {
            // Sending a queued message now interrupts the running turn.
            if promote_queued(&mut self.state, index) {
                job.cancel(&mut self.state.chat);
                self.state.chat.queue_paused = false;
            }
        } else {
            activate_picker_action_while_busy(&mut self.state, action, pickers, &mut job.config);
        }
    }

    fn paste(&mut self, text: &str) {
        if self.state.chat.transcript.search_active() {
            self.state.chat.transcript.search_paste(text);
            return;
        }
        self.state.chat.transcript.blur();
        if text.is_empty() {
            self.paste_clipboard_image();
        } else {
            self.editor.paste(text);
        }
        if self.busy.is_none() {
            self.state.scroll_offset = 0;
        }
    }

    /// Attaches the clipboard image, checked against the job's config
    /// snapshot while busy.
    fn paste_clipboard_image(&mut self) {
        let config = match (&self.busy, &self.agent) {
            (Some(busy), _) => &busy.job.config,
            (None, Some(agent)) => agent.config(),
            (None, None) => return,
        };
        paste_clipboard_image(config, &mut self.state, &mut self.editor);
    }

    fn handle_key(&mut self, key: Key) -> Result<Flow, Error> {
        if let Some(Busy { job, .. }) = &self.busy
            && is_cancel_key(key)
            && !self.state.chat.transcript.search_active()
            && !self.state.chat.transcript.viewer_open()
        {
            job.cancel(&mut self.state.chat);
            return Ok(Flow::Continue);
        }
        if navigation::handle_key(&mut self.state, &mut self.terminal, key)? {
            // Transcript search, focus, or the block viewer owns the key.
            return Ok(Flow::Continue);
        }
        let busy = self.busy.is_some();
        match key {
            Key::PageUp => scroll(&mut self.state, 10),
            Key::PageDown => scroll(&mut self.state, -10),
            Key::Ctrl('c') if !busy => {
                self.editor.clear();
                self.state.chat.activity = "input cleared".into();
            }
            Key::Ctrl('l') => self.terminal.invalidate(),
            Key::Ctrl('o') => toggle_tool_expansion(&mut self.state),
            Key::Ctrl('v') | Key::Super('v') => self.paste_clipboard_image(),
            _ if handle_completion_key(&mut self.state, &mut self.editor, key) => {
                // The completion menu consumed navigation or Tab.
            }
            Key::Tab if !busy || self.editor.is_empty() => {
                navigation::focus_transcript(&mut self.state);
            }
            Key::Enter if !busy && self.state.chat.continue_offered && self.editor.is_empty() => {
                if let Some(agent) = self.agent.as_mut()
                    && let Some(job) = continue_turn(agent, &mut self.state)
                {
                    self.start_job(job)?;
                }
            }
            // Tab with a draft queues it behind the running turn.
            Key::Tab => {
                let action = self.editor.queue();
                return self.submit_while_busy(action);
            }
            _ if busy => {
                let action = self.editor.handle_key(key);
                return self.submit_while_busy(action);
            }
            _ => match self.editor.handle_key(key) {
                EditAction::Submit(input) | EditAction::Queue(input) | EditAction::Steer(input) => {
                    return self.submit(input);
                }
                EditAction::None => {}
            },
        }
        Ok(Flow::Continue)
    }

    /// Routes a submission made while a job runs: steering, a command the
    /// table allows mid-turn, or the queue.
    fn submit_while_busy(&mut self, action: EditAction) -> Result<Flow, Error> {
        let Some(Busy { job, pickers }) = &mut self.busy else {
            return Ok(Flow::Continue);
        };
        let input = match action {
            EditAction::None => return Ok(Flow::Continue),
            EditAction::Steer(input)
                if !matches!(
                    busy_command(&input.text),
                    Some((Command::Reasoning | Command::Remote, _))
                ) =>
            {
                handle_steering_while_busy(input, &mut self.state, &self.editor, job);
                return Ok(Flow::Continue);
            }
            EditAction::Submit(input) if !input.text.trim().starts_with('/') => {
                handle_steering_while_busy(input, &mut self.state, &self.editor, job);
                return Ok(Flow::Continue);
            }
            EditAction::Steer(input) | EditAction::Submit(input) | EditAction::Queue(input) => {
                input
            }
        };
        if input.has_images() && busy_command(&input.text).is_some() {
            self.state
                .notice("Images cannot accompany commands while a turn is running.");
            self.editor.restore_submission(input);
            return Ok(Flow::Continue);
        }
        let mut input = input;
        self.editor.expand_pastes_in_submission(&mut input);
        handle_submission_while_busy(
            input,
            &mut self.state,
            pickers,
            &mut job.config,
            &job.background,
            &mut self.terminal,
        )?;
        Ok(Flow::Continue)
    }
}
