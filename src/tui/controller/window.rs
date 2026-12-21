//! A session shown in a window instead of a terminal. The same controller
//! runs it, so commands, menus, queueing, and remote control behave alike;
//! the window reads plain data and passes on what the user does.

use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::agent::{Agent, PlanPhase};
use crate::chat::{DiffLine, Entry as Shown, Submission, Wake};
use crate::config::{Config, Theme as ThemeSetting, UiColor, WorkspaceKind};
use crate::desktop::{
    Choice, Completion, DraftKey, Entry, Git, GitAction, GitSetup, Line, Menu, MenuAction, Panel,
    Pick, Process, Question, Remote, Setting, SettingChange, Step, Subagent, SubagentLog, Theme,
    Tone, Tool, ToolStatus, Waiting, Welcome, Workspace,
};
use crate::error::Error;
use crate::subagent::{RunOrigin, SubagentSnapshot, SubagentStatus, SubagentTranscriptItem};
use crate::text::{Tabs, sanitize_block, sanitize_line};

use super::super::commands::delete_session;
use super::super::completion::{menu_rows, sync_completion_filter};
use super::super::events::{Event, EventReader, Key};
use super::super::input::{EditAction, Editor};
use super::super::picker::{
    Picker, PickerAction, PickerEdit, settings_category_picker, settings_window,
};
use super::super::remote::{self, RemoteInput};
use super::super::state::{QuestionInput, ViewState};
use super::super::terminal::Terminal;
use super::super::tool_view::{self, SubagentLabel, ToolLine};
use super::super::{git::window as git_window, markdown, processes, status_bar, theme};
use super::{Busy, Controller, Flow};

/// How often to poll while something changes without waking the window.
const ACTIVE_POLL: Duration = Duration::from_millis(100);
const REMOTE_POLL: Duration = Duration::from_millis(40);
/// Keeps clocks running.
const CLOCK_POLL: Duration = Duration::from_millis(500);
/// How often an open Git panel looks for changes made elsewhere.
const GIT_POLL: Duration = Duration::from_secs(2);
const STATUS_WIDTH: usize = 400;

/// A conversation in one project. Turns run on their own thread, and dropping
/// the session stops a running turn and everything the session started.
pub struct Session {
    controller: Controller<RemoteInput<io::Empty>>,
    completions: Vec<Completion>,
    /// The session's id, also while a turn has the agent.
    id: String,
    /// The draft, while the composer's editor holds a queued message.
    draft: Option<Submission>,
    panel: Option<Panel>,
    copied: Option<String>,
    bell: bool,
    closed: bool,
}

impl Session {
    pub(crate) fn start(
        mut config: Config,
        wake: Wake,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let model = config.model.clone().ok_or("No model is configured yet.")?;
        crate::app::ensure_resolvable(&config, &model)?;
        let log = crate::session::create_for_config(&mut config, &model)?;
        let agent = Agent::new(config, model, log);
        Ok(Self::from_agent(agent, wake))
    }

    /// Opens an existing log directly, so a scratch chat resumes in its own
    /// directory rather than in the directory of a newly created chat.
    pub(crate) fn resume_saved(
        mut config: Config,
        id: &str,
        wake: Wake,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let fallback = config.model.clone().ok_or("No model is configured yet.")?;
        let (log, recreated) = crate::session::open_for_config(&mut config, id)?;
        let folder = config.work_dir.clone();
        let resumed: Result<Agent, Box<dyn std::error::Error>> = (|| {
            let model = log.resumed_model(&config, &fallback);
            crate::app::ensure_resolvable(&config, &model)?;
            let warning = recreated.then(|| crate::session::recreated_folder_warning(id));
            Ok(Agent::resume(config, model, log, warning)?)
        })();
        let agent = match resumed {
            Ok(agent) => agent,
            Err(error) => {
                // Leave the folder missing, so the next attempt says so again.
                if recreated {
                    let _ = std::fs::remove_dir(&folder);
                }
                return Err(error);
            }
        };
        let warning = agent.session_warning();
        let mut session = Self::from_agent(agent, wake);
        if let Some(warning) = warning {
            session.notice(warning);
        }
        Ok(session)
    }

    fn from_agent(agent: Agent, wake: Wake) -> Self {
        agent.enable_interactive_questions();
        theme::init(agent.config().theme, None);
        let terminal = Terminal::windowed();
        let events = EventReader::new(terminal.remote().input(io::empty()));
        let state = ViewState::from_agent(&agent);
        let mut session = Self {
            controller: Controller {
                agent: Some(agent),
                state,
                editor: Editor::default(),
                terminal,
                events,
                needs_draw: true,
                wake: Some(wake),
                busy: None,
            },
            completions: Vec::new(),
            id: String::new(),
            draft: None,
            panel: None,
            copied: None,
            bell: false,
            closed: false,
        };
        session.settle();
        session
    }

    /// Applies what happened since the last call and starts work that was
    /// waiting. Returns whether there is anything new to show.
    pub fn poll(&mut self) -> bool {
        let quiet = self.controller.state.picker.is_none();
        let result = self.controller.advance();
        self.check(result);
        // A change of model that waited for the turn to end. A controlling
        // device still gets the question, as a terminal would.
        if quiet && !self.controller.terminal.remote().snapshot().controlled {
            self.skip_reasoning();
        }
        self.settle();
        std::mem::take(&mut self.controller.needs_draw)
    }

    /// When to call [`Self::poll`] next without being woken, if at all.
    pub fn next_poll(&self) -> Option<Duration> {
        let state = &self.controller.state;
        let remote = self.controller.terminal.remote().snapshot();
        let soon = state.git_job.is_some()
            || state.connection.is_some()
            || state.model_refresh.is_some()
            || state.chat.transcript.search_active();
        let clocks = self.is_running()
            || state.subagent_manager.active_count() > 0
            || state.background_active_count > 0;
        let idle_results = self
            .controller
            .agent
            .as_ref()
            .is_some_and(Agent::has_deferred_subagent_results);
        if remote.address.is_some() {
            Some(REMOTE_POLL)
        } else if soon || idle_results {
            Some(ACTIVE_POLL)
        } else if clocks {
            Some(CLOCK_POLL)
        } else {
            state.git_view.is_some().then_some(GIT_POLL)
        }
    }

    /// Whether the session ended, such as through `/quit`.
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Changes when another session takes this one's place.
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn is_running(&self) -> bool {
        self.controller.busy.is_some()
    }

    /// What the session is doing, or the result of the last small action.
    pub fn activity(&self) -> String {
        line(&self.controller.state.chat.activity)
    }

    /// The configured status line.
    pub fn status(&self) -> String {
        let status = status_bar::render(&self.controller.state, STATUS_WIDTH);
        line(markdown::strip_ansi(&status.unwrap_or_default()).trim())
    }

    /// The model in use as `PROVIDER:MODEL`.
    pub fn model(&self) -> &str {
        &self.controller.state.chat.model
    }

    /// The kind of turn or input in progress, such as `Planning`.
    pub fn mode(&self) -> Option<&'static str> {
        if self.controller.editor.shell_mode() {
            return Some("Shell command");
        }
        let chat = &self.controller.state.chat;
        chat.turn_started?;
        match chat.plan_phase {
            Some(PlanPhase::Planning) => Some("Planning"),
            Some(PlanPhase::FollowUp) => Some("Plan follow-up"),
            Some(PlanPhase::Revising) => Some("Revising plan"),
            Some(PlanPhase::Implementing) => Some("Implementing plan"),
            None => chat.goal_running.then_some("Working towards the goal"),
        }
    }

    /// Whether an empty message picks up the turn that failed or was stopped.
    pub fn offers_continue(&self) -> bool {
        !self.is_running() && self.controller.state.chat.continue_offered
    }

    /// How long the running turn has taken.
    pub fn turn_time(&self) -> Option<Duration> {
        let started = self.controller.state.chat.turn_started?;
        Some(started.elapsed())
    }

    /// How hard the model thinks, when it lets that be chosen. `default`
    /// leaves it to the provider.
    pub fn reasoning_effort(&self) -> Option<&str> {
        let chat = &self.controller.state.chat;
        chat.reasoning_effort.as_deref().or_else(|| {
            let efforts = crate::model::reasoning_efforts(self.config()?, &chat.model);
            (!efforts.is_empty()).then_some("default")
        })
    }

    /// Tokens the conversation takes, and how many fit.
    pub fn context(&self) -> (u64, u64) {
        let chat = &self.controller.state.chat;
        (chat.context_tokens, chat.context_window)
    }

    /// The accent color, unless it is the white the terminal app starts with,
    /// which is no accent in a window.
    pub fn accent(&self) -> Option<[u8; 3]> {
        let color = self.controller.state.accent_color;
        (color != UiColor::WHITE).then_some([color.red, color.green, color.blue])
    }

    pub fn theme(&self) -> Theme {
        match self
            .config()
            .map_or(ThemeSetting::Auto, |config| config.theme)
        {
            ThemeSetting::Auto => Theme::Auto,
            ThemeSetting::Dark => Theme::Dark,
            ThemeSetting::Light => Theme::Light,
        }
    }

    pub fn welcome(&self) -> Welcome {
        self.controller.state.welcome.to_plain()
    }

    // The composer.

    /// The draft and its cursor as a byte offset.
    pub fn draft(&self) -> (String, usize) {
        if self.edits_waiting() {
            let text = self.draft.as_ref().map_or("", |draft| &draft.text);
            return (text.to_string(), text.len());
        }
        let editor = &self.controller.editor;
        (editor.text(), editor.cursor_offset())
    }

    /// Takes over what the user typed.
    pub fn set_draft(&mut self, text: &str, cursor: usize) {
        if !self.edits_waiting() {
            self.controller.editor.set_text(text, cursor);
            self.settle();
        }
    }

    /// Sends the draft: to the running turn if there is one, otherwise as a
    /// new turn or command.
    pub fn submit(&mut self) {
        self.press(Key::Enter);
    }

    /// Keeps the draft for after the running turn.
    pub fn submit_later(&mut self) {
        let action = self.controller.editor.queue();
        self.submit_action(action);
    }

    /// Runs a command such as `/git` and leaves the draft alone.
    pub fn command(&mut self, command: &str) {
        self.submit_action(EditAction::Submit(Submission::from(command)));
    }

    fn submit_action(&mut self, action: EditAction) {
        let result = match action {
            EditAction::None => Ok(Flow::Continue),
            action if self.is_running() => self.controller.submit_while_busy(action),
            EditAction::Submit(input) | EditAction::Queue(input) | EditAction::Steer(input) => {
                self.controller.submit(input)
            }
        };
        self.check(result);
        self.settle();
    }

    /// Lets the completion menu and the prompt history use a key first.
    /// Returns whether one did.
    pub fn key(&mut self, key: DraftKey) -> bool {
        let key = match key {
            DraftKey::Escape if self.is_running() => return self.stop(),
            DraftKey::Escape => return false,
            DraftKey::Tab => Key::Tab,
            DraftKey::Up => Key::Up,
            DraftKey::Down => Key::Down,
        };
        if self.completions.is_empty() {
            let editor = &mut self.controller.editor;
            if key == Key::Tab || !(editor.is_empty() || editor.recalls_history()) {
                return false;
            }
            // Lines break only where the text does.
            let _ = editor.layout(STATUS_WIDTH * 10);
            let _ = editor.handle_key(key);
            self.settle();
            return true;
        }
        self.press(key);
        true
    }

    /// The commands or files that match what is typed.
    pub fn completions(&self) -> &[Completion] {
        &self.completions
    }

    pub fn selected_completion(&self) -> usize {
        self.controller
            .state
            .completion_index
            .min(self.completions.len().saturating_sub(1))
    }

    pub fn complete(&mut self, index: usize) {
        self.controller.state.completion_index = index;
        self.press(Key::Tab);
    }

    /// Attaches the image on the clipboard to the draft.
    pub fn paste_image(&mut self) {
        self.controller.paste_clipboard_image();
        self.settle();
    }

    /// Stops the running turn. Returns whether there was one.
    pub fn stop(&mut self) -> bool {
        let Some(Busy { job, .. }) = &self.controller.busy else {
            return false;
        };
        job.cancel(&mut self.controller.state.chat);
        true
    }

    /// Messages the running turn has not read yet and those for after it.
    pub fn waiting(&self) -> Vec<Waiting> {
        let chat = &self.controller.state.chat;
        let plain = |steers: bool| {
            move |input: &Submission| Waiting {
                text: line(&input.text),
                steers,
            }
        };
        let steers = chat.pending_steers.iter().map(plain(true));
        steers
            .chain(chat.queued_inputs.iter().map(plain(false)))
            .collect()
    }

    // The conversation.

    pub fn entry_count(&self) -> usize {
        self.controller.state.chat.transcript.entries().len()
    }

    /// Whether the conversation shows what the model thinks.
    pub fn shows_thoughts(&self) -> bool {
        !self.controller.state.chat.hide_reasoning
    }

    /// What the item at `index` is, or `None` when it has nothing to show.
    /// Once `false` comes with it, it does not change any more.
    pub fn step(&self, index: usize) -> Option<(Step, bool)> {
        let state = &self.controller.state;
        let transcript = &state.chat.transcript;
        let entry = transcript.entry(index)?;
        if entry.is_hidden() {
            return None;
        }
        Some(match entry {
            Shown::User(_) | Shown::Steer(_) => (Step::Message, false),
            Shown::Assistant(_) => (Step::Answer, false),
            Shown::Reasoning { started, .. } => (Step::Thought, started.is_some()),
            Shown::Tool {
                name,
                args,
                output,
                is_error,
                running,
                ..
            } => {
                let status = status(*running, *is_error);
                let labels = subagent_labels(&state.subagent_snapshots);
                let brief = tool_view::brief(name, args, output, status, &labels);
                (Step::Tool(brief), *running)
            }
            Shown::SubagentResult { .. } => (Step::Report, false),
            Shown::Notice(_) | Shown::Diff { .. } => (Step::Other, false),
        })
    }

    /// The item at `index`, or `None` when it is hidden or does not exist.
    pub fn entry(&self, index: usize) -> Option<Entry> {
        let state = &self.controller.state;
        let transcript = &state.chat.transcript;
        let entry = transcript.entry(index)?;
        let hidden = matches!(entry, Shown::Reasoning { .. }) && state.chat.hide_reasoning;
        if entry.is_hidden() || hidden {
            return None;
        }
        Some(match entry {
            Shown::User(text) | Shown::Steer(text) => Entry::User(block(text)),
            Shown::Assistant(text) => Entry::Assistant {
                text: block(text),
                streaming: transcript.streaming_index() == Some(index),
            },
            Shown::Reasoning {
                content,
                started,
                duration,
                ..
            } => Entry::Reasoning {
                text: block(content),
                streaming: started.is_some(),
                duration: duration.or_else(|| started.map(|started| started.elapsed())),
            },
            Shown::Tool {
                name,
                args,
                output,
                images,
                is_error,
                running,
                started,
            } => {
                let mut tool = tool(
                    (name, args, output),
                    *is_error,
                    started.filter(|_| *running),
                    &subagent_labels(&state.subagent_snapshots),
                );
                if *running {
                    tool.status = ToolStatus::Running;
                    tool.brief.status = ToolStatus::Running;
                }
                tool.images = images.len();
                Entry::Tool(tool)
            }
            Shown::SubagentResult {
                name,
                status,
                content,
                ..
            } => Entry::Subagent {
                name: line(name),
                status: line(status),
                text: block(content),
            },
            Shown::Notice(text) => Entry::Notice(without_qr_code(&block(text))),
            Shown::Diff { path, lines } => Entry::Diff {
                path: line(path),
                lines: lines
                    .iter()
                    .map(|line: &DiffLine| plain_line(line.into()))
                    .collect(),
            },
        })
    }

    /// An image that the call at `index` returned, as a PNG, JPEG, GIF, or WebP
    /// file.
    pub fn image(&self, index: usize, number: usize) -> Option<Vec<u8>> {
        let Shown::Tool { images, .. } = self.controller.state.chat.transcript.entry(index)? else {
            return None;
        };
        decode(&images.get(number)?.data)
    }

    /// The text being searched for, or `None` while search is closed.
    pub fn search_query(&self) -> Option<&str> {
        self.controller.state.chat.transcript.search_query()
    }

    /// Opens search, or searches for something else.
    pub fn search(&mut self, query: &str) {
        let transcript = &mut self.controller.state.chat.transcript;
        if transcript.search_query() == Some(query) {
            return;
        }
        transcript.close_search();
        transcript.open_search();
        transcript.search_paste(query);
    }

    pub fn search_next(&mut self, backwards: bool) {
        let transcript = &mut self.controller.state.chat.transcript;
        transcript.search_next(backwards);
    }

    pub fn close_search(&mut self) {
        let transcript = &mut self.controller.state.chat.transcript;
        transcript.close_search();
        transcript.blur();
    }

    /// The item of the current match, its number, and how many there are.
    pub fn search_hit(&self) -> Option<(usize, usize, usize)> {
        let transcript = &self.controller.state.chat.transcript;
        let (number, count) = transcript.search_position()?;
        Some((transcript.selected_index()?, number, count))
    }

    // Menus and questions.

    pub fn menu(&self) -> Option<Menu> {
        let picker = self.controller.state.picker.as_ref()?;
        let config = self.config();
        let current = |action: &PickerAction| match action {
            PickerAction::SwitchModel(model) => *model == self.controller.state.chat.model,
            PickerAction::SaveModel(model) => {
                config.is_some_and(|config| config.model.as_ref() == Some(model))
            }
            PickerAction::ApplySetting { argument, .. } => config.is_some_and(|config| {
                argument.strip_prefix("subagent_model ") == Some(config.subagent_model.as_str())
            }),
            PickerAction::SetReasoning { effort, .. } => {
                config.is_some_and(|config| config.reasoning_effort == *effort)
            }
            _ => false,
        };
        Some(picker.menu(&self.controller.editor.text(), current))
    }

    pub fn act_on_menu(&mut self, action: MenuAction) {
        if self.edits_waiting()
            && let MenuAction::Field(text) = &action
        {
            let end = text.len();
            self.controller.editor.set_text(text, end);
            return;
        }
        let before = self.selection();
        let entries = self.entry_count();
        let Some(picker) = &mut self.controller.state.picker else {
            return;
        };
        let picks = picker.picks();
        if matches!(action, MenuAction::Edit(_)) {
            self.draft = self.controller.editor.set_aside();
        }
        match picker.key_for(action) {
            Some(key) => {
                let result = self.controller.handle_picker_event(Event::Key(key));
                self.check(result);
            }
            None => super::sync_color_preview(&mut self.controller.state),
        }
        if picks == Some(Pick::Model) {
            self.skip_reasoning();
        }
        // The buttons already show what was chosen.
        if picks.is_some() && self.selection() != before {
            self.hide_notices(entries);
        }
        self.settle();
    }

    /// The model and the effort in use.
    fn selection(&self) -> (String, Option<String>) {
        let chat = &self.controller.state.chat;
        (chat.model.clone(), chat.reasoning_effort.clone())
    }

    /// Hides the notices from the item at `start` on.
    fn hide_notices(&mut self, start: usize) {
        let transcript = &mut self.controller.state.chat.transcript;
        for index in start..transcript.entries().len() {
            if let Some(Shown::Notice(text)) = transcript.entry(index) {
                let text = text.clone();
                transcript.hide_notice(index, &text);
            }
        }
    }

    /// Drops the question a terminal asks after a change of model. A window
    /// always shows the button that answers it.
    fn skip_reasoning(&mut self) {
        let picker = &mut self.controller.state.picker;
        if picker.as_ref().and_then(Picker::picks) == Some(Pick::Reasoning) {
            *picker = None;
        }
    }

    /// The sections of the settings page, each with what is in it.
    pub fn settings_sections() -> Vec<(&'static str, &'static str)> {
        settings_window::sections()
    }

    /// The settings of a section, each with the index that
    /// [`Self::change_setting`] takes.
    pub fn settings(&self, section: usize) -> Vec<(usize, Setting)> {
        match (self.settings_picker(section), self.config()) {
            (Some(picker), Some(config)) => settings_window::settings(&picker, config),
            _ => Vec::new(),
        }
    }

    pub fn change_setting(&mut self, section: usize, index: usize, change: SettingChange) {
        let Some(mut picker) = self.settings_picker(section) else {
            return;
        };
        let typed = settings_window::prepare(&mut picker, index, change);
        self.controller.state.picker = Some(picker);
        if let Some(value) = typed {
            let result = self.controller.handle_picker_event(Event::Key(Key::Enter));
            self.check(result);
            let picker = self.controller.state.picker.as_mut();
            if let Some(PickerEdit::Field(field)) = picker.and_then(|it| it.editing.as_mut()) {
                field.set_value(&value);
            }
        }
        let result = self.controller.handle_picker_event(Event::Key(Key::Enter));
        self.check(result);
        self.settle();
    }

    fn settings_picker(&self, section: usize) -> Option<Picker> {
        let category = settings_window::section(section);
        if let Some(agent) = &self.controller.agent {
            return Some(settings_category_picker(agent, category, 0));
        }
        let Busy { pickers, .. } = self.controller.busy.as_ref()?;
        let mut categories = pickers.settings_categories.iter();
        let (_, picker) = categories.find(|(candidate, _)| *candidate == category)?;
        Some(picker.clone())
    }

    pub fn question(&self) -> Option<Question> {
        let active = self.controller.state.question.as_ref()?;
        let question = &active.snapshot.question;
        let given = question
            .options
            .iter()
            .enumerate()
            .map(|(index, option)| Choice {
                label: line(&option.label),
                description: line(&option.description),
                recommended: index == question.recommended,
            });
        let own = Choice {
            label: "Something else".into(),
            description: String::new(),
            recommended: false,
        };
        Some(Question {
            number: active.snapshot.question_index + 1,
            count: active.snapshot.question_count,
            text: block(&question.question),
            options: given.chain([own]).collect(),
            selected: active.selected,
            typing: active.is_custom(),
            remaining: active.snapshot.remaining,
        })
    }

    /// Answers with the option at `index`. The last one asks for text
    /// instead, through [`Self::answer_in_words`].
    pub fn answer(&mut self, index: usize) {
        if let Some(question) = &mut self.controller.state.question {
            question.input = QuestionInput::Choices;
            question.selected = index.min(question.snapshot.question.options.len());
            self.question_key(Key::Enter);
        }
    }

    pub fn answer_in_words(&mut self, answer: &str) {
        if let Some(question) = &mut self.controller.state.question {
            let mut editor = Editor::default();
            editor.set_text(answer, answer.len());
            question.input = QuestionInput::Custom(Box::new(editor));
            self.question_key(Key::Enter);
        }
    }

    /// Back from typing an answer to the options.
    pub fn show_options(&mut self) {
        if let Some(question) = &mut self.controller.state.question {
            question.input = QuestionInput::Choices;
        }
    }

    /// Tells the model the user is here, which stops the countdown.
    pub fn attend_question(&mut self) {
        if let Some(Busy { job, .. }) = &self.controller.busy {
            super::mark_question_present(self.controller.state.question.as_ref(), &job.questions);
        }
    }

    fn question_key(&mut self, key: Key) {
        let result = self.controller.handle_question_event(Event::Key(key));
        self.check(result.map(|()| Flow::Continue));
        self.settle();
    }

    // Sessions.

    /// The folder the session works in. For scratch chats this is the
    /// per-session directory, not the shared scratch root.
    pub fn folder(&self) -> &Path {
        &self.controller.state.work_dir
    }

    /// The stable identity used by the window to group and reopen this session.
    pub fn workspace(&self) -> Workspace {
        if let Some(config) = self.config()
            && config.workspace() == WorkspaceKind::Scratch
        {
            return Workspace::Scratch(config.scratch_root());
        }
        Workspace::Project(self.folder().to_path_buf())
    }

    pub fn is_scratch(&self) -> bool {
        matches!(self.workspace(), Workspace::Scratch(_))
    }

    /// Whether ending the session would stop something: a turn, a subagent, a
    /// background command, or another device's control.
    pub fn is_working(&self) -> bool {
        let state = &self.controller.state;
        self.is_running()
            || state.subagent_manager.active_count() > 0
            || state.background_active_count > 0
            || self.remote().is_some()
    }

    /// Opens another session of the workspace, which then shows for itself that
    /// it is open.
    pub fn resume(&mut self, id: &str) {
        self.command(&format!("/resume {id}"));
        self.hide_notice(&format!("Resumed session {id}"));
    }

    /// Hides the notices that start with `said`, for what the window shows in
    /// its own way.
    fn hide_notice(&mut self, said: &str) {
        let transcript = &mut self.controller.state.chat.transcript;
        for index in 0..transcript.entries().len() {
            if let Some(Shown::Notice(text)) = transcript.entry(index)
                && text.starts_with(said)
            {
                let text = text.clone();
                transcript.hide_notice(index, &text);
            }
        }
    }

    /// Deletes this session without asking and starts a new one. Does nothing
    /// while a turn runs.
    pub fn delete(&mut self) {
        if let Some(agent) = &mut self.controller.agent {
            let state = &mut self.controller.state;
            delete_session(agent, &self.id, state);
            state.picker = None;
            self.hide_notice("Deleted session ");
            self.settle();
        }
    }

    // Background commands and subagents.

    /// The panel a command asked for, once.
    pub fn take_panel(&mut self) -> Option<Panel> {
        self.panel.take()
    }

    pub fn processes(&self) -> Vec<Process> {
        let now = Instant::now();
        let manager = &self.controller.state.background_processes;
        let process = |process: crate::background::BackgroundSnapshot| Process {
            id: process.id.as_str().to_string(),
            name: line(process.display_name()),
            command: line(&process.command),
            status: line(&process.status.detail()),
            active: process.status.is_active(),
            failed: process.status.has_failed(),
            pid: process.pid,
            elapsed: process.elapsed(now),
        };
        manager.snapshots().into_iter().map(process).collect()
    }

    pub fn process_log(&self, id: &str) -> String {
        let manager = &self.controller.state.background_processes;
        match manager.detail(id) {
            Ok(detail) => block(&processes::log_text(&detail)),
            Err(error) => error,
        }
    }

    pub fn stop_process(&mut self, id: &str) {
        let result = self.controller.state.background_processes.stop(id);
        self.report(result);
    }

    pub fn restart_process(&mut self, id: &str) {
        let result = self.controller.state.background_processes.restart(id);
        self.report(result);
    }

    pub fn remove_process(&mut self, id: &str) {
        let result = self.controller.state.background_processes.remove(id);
        self.report(result);
    }

    pub fn subagents(&self) -> Vec<Subagent> {
        let snapshots = self.controller.state.subagent_snapshots.iter();
        snapshots.map(subagent).collect()
    }

    pub fn subagent_log(&self, id: &str) -> Option<SubagentLog> {
        let manager = &self.controller.state.subagent_manager;
        let (snapshots, _) = manager.display_snapshots(Some(id));
        let snapshot = snapshots
            .iter()
            .find(|snapshot| snapshot.id.as_str() == id)?;
        Some(subagent_log(snapshot))
    }

    /// Sends a message to a subagent: to its running turn, or as a new one.
    pub fn message_subagent(&mut self, id: &str, message: &str) {
        let result = self.controller.state.subagent_manager.steer(id, message);
        self.report(result);
    }

    /// Sends a message a running subagent reads after its current turn.
    pub fn message_subagent_later(&mut self, id: &str, message: &str) {
        let manager = &self.controller.state.subagent_manager;
        let result = manager.send(id, message, RunOrigin::PrivateUser);
        self.report(result);
    }

    pub fn stop_subagent(&mut self, id: &str) {
        let manager = &self.controller.state.subagent_manager;
        let result = manager.cancel(&[id.to_string()], true);
        self.report(result);
    }

    // Git.

    /// `None` until `/git` opens the panel.
    pub fn git(&self) -> Option<Git> {
        git_window::panel(&self.controller.state)
    }

    pub fn act_on_git(&mut self, action: GitAction) {
        git_window::act(&mut self.controller.state, action);
    }

    pub fn set_git_message(&mut self, message: &str) {
        git_window::set_message(&mut self.controller.state, message);
    }

    /// The commit message, which a successful commit or stash clears.
    pub fn git_message(&self) -> &str {
        git_window::message(&self.controller.state)
    }

    /// Set when `/git` found no repository.
    pub fn git_setup(&self) -> Option<GitSetup> {
        git_window::setup_panel(&self.controller.state)
    }

    /// Creates a repository and, unless `remote` is empty, pushes to it.
    pub fn set_up_git(&mut self, remote: &str) {
        git_window::set_up(&mut self.controller.state, remote);
    }

    pub fn close_git_setup(&mut self) {
        git_window::close_setup(&mut self.controller.state);
    }

    // Remote control.

    /// `None` while `/remote` is off.
    pub fn remote(&self) -> Option<Remote> {
        let pairing = self.controller.terminal.remote().pairing()?;
        Some(Remote {
            address: pairing.snapshot.address?.to_string(),
            controlled: pairing.snapshot.controlled,
            peer: pairing.snapshot.peer.map(|peer| peer.to_string()),
            code: pairing.link,
        })
    }

    pub fn stop_remote(&mut self) {
        let Controller {
            terminal, state, ..
        } = &mut self.controller;
        remote::command(terminal, state, "off");
        self.settle();
    }

    // What the window does for the session.

    /// Text to put on the clipboard.
    pub fn take_copied(&mut self) -> Option<String> {
        self.copied.take()
    }

    /// Whether the user's attention is wanted: a turn ended or asks something.
    pub fn take_bell(&mut self) -> bool {
        std::mem::take(&mut self.bell)
    }

    pub(crate) fn notice(&mut self, text: String) {
        self.controller.state.notice(text);
    }

    fn config(&self) -> Option<&Config> {
        match (&self.controller.busy, &self.controller.agent) {
            (Some(busy), _) => Some(&busy.job.config),
            (None, agent) => agent.as_ref().map(Agent::config),
        }
    }

    /// Whether the editor holds a queued message instead of the draft.
    fn edits_waiting(&self) -> bool {
        let picker = self.controller.state.picker.as_ref();
        picker.is_some_and(|picker| matches!(picker.editing, Some(PickerEdit::Queued(_))))
    }

    /// Presses a key in the composer, whatever else is open.
    fn press(&mut self, key: Key) {
        self.controller.state.chat.transcript.blur();
        let result = self.controller.handle_key(key);
        self.check(result);
        self.settle();
    }

    fn report<T>(&mut self, result: Result<T, String>) {
        if let Err(error) = result {
            self.notice(error);
        }
        self.settle();
    }

    fn check(&mut self, result: Result<Flow, Error>) {
        match result {
            Ok(Flow::Continue) => {}
            Ok(Flow::Quit) => self.closed = true,
            Err(error) => {
                self.controller.state.chat.activity.clear();
                self.notice(format!(
                    "Something went wrong: {error}. If the session stops answering, \
                     resume it from the list of sessions."
                ));
            }
        }
    }

    /// Brings everything derived from the controller up to date.
    fn settle(&mut self) {
        let Controller {
            state,
            editor,
            terminal,
            agent,
            ..
        } = &mut self.controller;
        let controlled = terminal.remote().snapshot().controlled;
        // A controlling device sees these as terminal dashboards.
        if !controlled {
            if state.process_view.take().is_some() {
                self.panel = Some(Panel::Processes);
            }
            if state.subagent_view.take().is_some() {
                self.panel = Some(Panel::Subagents);
            }
            if state.picker.as_ref().is_some_and(settings_window::is_page) {
                state.picker = None;
                self.panel = Some(Panel::Settings);
            }
        }
        let requests = terminal.take_requests();
        self.copied = requests.copied.or(self.copied.take());
        self.bell |= requests.bell;
        let editing = state
            .picker
            .as_ref()
            .is_some_and(|picker| matches!(picker.editing, Some(PickerEdit::Queued(_))));
        if !editing && let Some(draft) = self.draft.take() {
            editor.restore_submission(draft);
        }
        sync_completion_filter(state, editor);
        let rows = if editing {
            Vec::new()
        } else {
            menu_rows(state, editor)
        };
        let row = |(label, detail): (String, String)| Completion {
            label: line(&label),
            detail: line(&detail),
        };
        self.completions = rows.into_iter().map(row).collect();
        if let Some(agent) = agent
            && agent.session_id() != self.id
        {
            self.id = agent.session_id().to_string();
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(agent) = &mut self.controller.agent {
            let _ = agent.discard_if_empty();
        }
    }
}

impl Controller<RemoteInput<io::Empty>> {
    /// One round of the event loop for a window: what jobs did, what a
    /// remote device typed, and what runs in the background.
    fn advance(&mut self) -> Result<Flow, Error> {
        if let Flow::Quit = self.catch_up()? {
            return Ok(Flow::Quit);
        }
        loop {
            match self.events.read_event()? {
                Event::Tick => break,
                event => {
                    if let Flow::Quit = self.handle_event(event)? {
                        return Ok(Flow::Quit);
                    }
                }
            }
        }
        self.needs_draw |= self.terminal.remote().poll(&mut self.state);
        if let Some(busy) = &mut self.busy {
            busy.job.nudge();
            busy.job.forward_reasoning();
        }
        self.poll_ticks();
        self.needs_draw |= self.terminal.size_changed();
        if self.needs_draw {
            // Reaches a controlling device, if there is one.
            self.terminal.draw(&mut self.state, &self.editor)?;
        }
        Ok(Flow::Continue)
    }
}

fn line(text: &str) -> String {
    sanitize_line(text, Tabs::Space)
}

fn block(text: &str) -> String {
    sanitize_block(text).into_owned()
}

fn decode(data: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.decode(data).ok()
}

/// The window draws the pairing code itself.
fn without_qr_code(notice: &str) -> String {
    match notice.split_once("```\n") {
        Some((before, rest)) if rest.starts_with('█') => {
            let after = rest.split_once("```").map_or("", |(_, after)| after);
            format!("{}\n\n{}", before.trim_end(), after.trim_start())
        }
        _ => notice.to_string(),
    }
}

fn plain_line(line: ToolLine) -> Line {
    Line {
        text: sanitize_line(&line.text, Tabs::Space),
        tone: match line.tone {
            tool_view::Tone::Header => Tone::Strong,
            tool_view::Tone::Output => Tone::Normal,
            tool_view::Tone::Muted => Tone::Muted,
            tool_view::Tone::Added => Tone::Added,
            tool_view::Tone::Removed => Tone::Removed,
            tool_view::Tone::Error => Tone::Error,
        },
    }
}

/// `running_since` is set while the call runs.
fn tool(
    (name, args, output): (&str, &str, &str),
    is_error: bool,
    running_since: Option<Instant>,
    labels: &[SubagentLabel],
) -> Tool {
    let running = running_since.is_some();
    let lines = tool_view::plain_lines(name, args, output, is_error, running, labels);
    let mut lines = lines.into_iter().map(plain_line);
    let title = lines.next().map_or_else(|| line(name), |line| line.text);
    let mut lines = lines
        .skip_while(|line| line.text.trim().is_empty())
        .collect::<Vec<_>>();
    while lines.last().is_some_and(|line| line.text.trim().is_empty()) {
        lines.pop();
    }
    let status = status(running, is_error);
    Tool {
        brief: tool_view::brief(name, args, output, status, labels),
        title,
        lines,
        status,
        elapsed: running_since.map(|started| started.elapsed()),
        images: 0,
    }
}

fn status(running: bool, is_error: bool) -> ToolStatus {
    match (running, is_error) {
        (true, _) => ToolStatus::Running,
        (false, true) => ToolStatus::Failed,
        (false, false) => ToolStatus::Done,
    }
}

fn subagent_labels(snapshots: &[SubagentSnapshot]) -> Vec<SubagentLabel> {
    let label = |snapshot: &SubagentSnapshot| SubagentLabel {
        id: snapshot.id.to_string(),
        name: snapshot.name.clone(),
        active: snapshot.status.is_active(),
    };
    snapshots.iter().map(label).collect()
}

fn subagent(snapshot: &SubagentSnapshot) -> Subagent {
    let active = snapshot.status.is_active();
    Subagent {
        id: snapshot.id.to_string(),
        name: line(&snapshot.name),
        preset: line(&snapshot.agent),
        model: line(&snapshot.model),
        status: snapshot.status.label().to_string(),
        active,
        failed: snapshot.status == SubagentStatus::Failed,
        activity: if active {
            line(&snapshot.current_activity)
        } else {
            line(&snapshot.error)
        },
        elapsed: snapshot.elapsed(Instant::now()),
        context_tokens: snapshot.context_tokens,
        context_window: snapshot.context_window,
    }
}

fn subagent_log(snapshot: &SubagentSnapshot) -> SubagentLog {
    let settled = snapshot.transcript.iter().map(|item| match &**item {
        SubagentTranscriptItem::User { text, .. } | SubagentTranscriptItem::Steer { text, .. } => {
            Entry::User(block(text))
        }
        SubagentTranscriptItem::Assistant(text) => Entry::Assistant {
            text: block(text),
            streaming: false,
        },
        SubagentTranscriptItem::Reasoning { text, duration, .. } => Entry::Reasoning {
            text: block(text),
            streaming: false,
            duration: *duration,
        },
        SubagentTranscriptItem::Tool {
            name,
            arguments,
            output,
            is_error,
        } => Entry::Tool(tool((name, arguments, output), *is_error, None, &[])),
    });
    let mut entries = settled.collect::<Vec<_>>();
    if !snapshot.live_reasoning.is_empty() {
        entries.push(Entry::Reasoning {
            text: block(&snapshot.live_reasoning),
            streaming: snapshot.live_reasoning_duration.is_none(),
            duration: snapshot.live_reasoning_duration,
        });
    }
    if !snapshot.live_assistant.is_empty() {
        entries.push(Entry::Assistant {
            text: block(&snapshot.live_assistant),
            streaming: true,
        });
    }
    if let Some(live) = &snapshot.current_tool {
        entries.push(Entry::Tool(tool(
            (&live.name, &live.arguments, &live.output),
            live.is_error,
            Some(live.started),
            &[],
        )));
    }
    let waiting = |steers: bool| {
        move |message: &crate::subagent::QueuedSubagentMessage| Waiting {
            text: line(&message.text),
            steers,
        }
    };
    let steers = snapshot.pending_steers.iter().map(waiting(true));
    SubagentLog {
        entries,
        waiting: steers
            .chain(snapshot.queued_messages.iter().map(waiting(false)))
            .collect(),
    }
}
