//! What the window remembers, and what happens when the user does something.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use rune::{FileDialogOptions, Image, ImageCache, Key, KeyEvent, Pixels, TextEdit, Tx, Waker};
use rune_kit::shell::PaneState;
use yawl::desktop::{
    self, GitAction, Menu, MenuAction, Opened, Panel, QrCode, Session, Setup, Trust, Untrusted,
    Workspace,
};

use crate::git::Review;
use crate::projects::Projects;
use crate::settings::Fields;
use crate::subagents::Helpers;
use crate::timeline::Timeline;
use crate::{menu, transcript};

/// How often setup looks for progress it waits for.
const SETUP_POLL: Duration = Duration::from_millis(100);

/// What the main pane shows.
pub(crate) enum Stage {
    /// The user has not picked a project or started a scratch chat yet.
    Empty,
    /// Why the project could not be opened.
    Problem(String),
    Untrusted(Untrusted),
    Setup(Box<Setup>),
    Session(Box<Session>),
}

/// What the main pane shows of a session.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    Chat,
    Changes,
    Settings,
}

pub(crate) struct App {
    pub(crate) page: Page,
    pub(crate) workspace: Option<Workspace>,
    pub(crate) stage: Stage,
    pub(crate) sidebar: PaneState,
    pub(crate) inspector: PaneState,
    /// The panel beside the conversation, unless Git is open.
    pub(crate) panel: Option<Panel>,
    pub(crate) open_process: Option<String>,
    pub(crate) helpers: Helpers,
    pub(crate) draft: TextEdit,
    /// The search text or the value typed in the open menu.
    pub(crate) menu_text: TextEdit,
    /// An answer in the user's own words.
    pub(crate) answer: TextEdit,
    pub(crate) search: Option<TextEdit>,
    pub(crate) git: Review,
    pub(crate) git_remote: TextEdit,
    pub(crate) settings: Fields,
    /// The next message asks for a plan instead of changes.
    pub(crate) plan: bool,
    pub(crate) timeline: Timeline,
    /// Items the user opened or closed, against their usual state.
    pub(crate) toggled: HashSet<String>,
    pub(crate) pairing: Option<(QrCode, Pixels)>,
    images: Option<ImageCache>,
    /// Decoded images by item and position.
    pictures: RefCell<HashMap<(usize, usize), Image>>,
    /// The session and number of items `toggled` and `pictures` belong to.
    shown: (String, usize),
    /// The title of the open menu, to tell when another one opens.
    menu: Option<(String, bool, usize)>,
    pub(crate) git_was_open: bool,
    /// The message the last Git action was given.
    sent_git_message: String,
    pub(crate) waker: Option<Waker>,
    pub(crate) projects: Projects,
}

impl App {
    pub(crate) fn new(workspace: Option<Workspace>) -> Self {
        Self {
            page: Page::Chat,
            workspace,
            stage: Stage::Empty,
            sidebar: PaneState::new(250.0).range(180.0, 420.0),
            inspector: PaneState::new(440.0).range(300.0, 900.0).collapsed(),
            panel: None,
            open_process: None,
            helpers: Helpers::default(),
            draft: focused(String::new()),
            menu_text: TextEdit::default(),
            answer: TextEdit::default(),
            search: None,
            git: Review::default(),
            git_remote: TextEdit::default(),
            settings: Fields::default(),
            plan: false,
            timeline: Timeline::default(),
            toggled: HashSet::new(),
            pairing: None,
            images: None,
            pictures: RefCell::default(),
            shown: (String::new(), 0),
            menu: None,
            git_was_open: false,
            sent_git_message: String::new(),
            waker: None,
            projects: Projects::default(),
        }
    }

    pub(crate) fn start(&mut self, waker: Waker) {
        self.images = Some(ImageCache::new(waker.clone()));
        self.projects.load(&waker);
        self.waker = Some(waker);
        self.open(None);
    }

    /// Opens the current workspace, or the saved session waiting to resume.
    pub(crate) fn open(&mut self, trust: Option<Trust>) {
        let draft = self.leave_session();
        let (Some(workspace), Some(waker)) = (self.workspace.clone(), self.waker.clone()) else {
            return;
        };
        let saved = self.projects.wanted.clone();
        let opened = match saved.as_deref() {
            Some(id) => desktop::resume_workspace(&workspace, id, trust, waker),
            None => desktop::open_workspace(&workspace, trust, waker),
        };
        self.stage = match opened {
            Ok(Opened::Session(session)) => {
                // Canonicalize project paths and retain the stable scratch root.
                self.workspace = Some(session.workspace());
                self.projects.wanted = None;
                return self.enter(session, draft);
            }
            Ok(Opened::Untrusted(project)) => Stage::Untrusted(project),
            Ok(Opened::Setup(setup)) => Stage::Setup(setup),
            Err(error) => Stage::Problem(error.to_string()),
        };
        self.draft = focused(String::new());
        self.pull();
    }

    /// Sets up a provider for a workspace whose model cannot be used.
    pub(crate) fn set_up(&mut self) {
        if let Some(workspace) = self.workspace.clone() {
            self.stage = match desktop::set_up_workspace(&workspace) {
                Ok(setup) => Stage::Setup(Box::new(setup)),
                Err(error) => Stage::Problem(error.to_string()),
            };
            self.pull();
        }
    }

    pub(crate) fn choose_project(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: "Choose a project folder".into(),
            ..FileDialogOptions::default()
        };
        tx.open_folder(options, |s: &mut App, answer, _| match answer {
            Ok(Some(folder)) => s.open_project(folder),
            Ok(None) => {}
            Err(error) => {
                s.leave_session();
                s.stage = Stage::Problem(error.to_string());
            }
        });
    }

    pub(crate) fn poll(&mut self, _: f64, tx: &mut Tx) -> bool {
        let (listed, mut next) = self.poll_projects();
        let changed = match &mut self.stage {
            Stage::Session(session) => {
                let changed = session.poll();
                if let Some(text) = session.take_copied() {
                    tx.copy(text);
                }
                if session.take_bell() {
                    ring();
                }
                next = [next, session.next_poll()].into_iter().flatten().min();
                if session.is_closed() {
                    tx.request_quit();
                }
                changed
            }
            Stage::Setup(setup) => {
                let changed = setup.poll();
                if setup.page().busy {
                    next = Some(next.map_or(SETUP_POLL, |next| next.min(SETUP_POLL)));
                }
                if setup.is_finished() {
                    self.open(None);
                    return true;
                }
                changed
            }
            _ => false,
        };
        if let Some(delay) = next {
            tx.wake_after(delay);
        }
        self.pull();
        if self.follow_menu(tx) {
            menu::reveal(self, tx);
        }
        changed || listed
    }

    /// Brings the text fields and panels in line with the session.
    pub(crate) fn pull(&mut self) {
        self.follow_projects();
        let Stage::Session(session) = &mut self.stage else {
            return;
        };
        let (draft, cursor) = session.draft();
        if draft != self.draft.text {
            self.draft = focused(draft);
            (self.draft.anchor, self.draft.focus) = (cursor, cursor);
        }
        match session.take_panel() {
            Some(Panel::Settings) => {
                if self.page != Page::Settings {
                    self.settings.open(0);
                }
                self.page = Page::Settings;
            }
            Some(panel) => {
                self.panel = Some(panel);
                self.open_process = None;
                self.helpers.close();
            }
            None => {}
        }
        if self.page == Page::Settings {
            self.settings.follow(session);
        }
        if !self.sent_git_message.is_empty() && session.git_message().is_empty() {
            self.sent_git_message.clear();
            self.git.message = TextEdit::default();
        }
        let git = session.git();
        match &git {
            Some(git) => {
                if !self.git_was_open {
                    self.page = Page::Changes;
                }
                if let Some(file) = self.git.follow(git) {
                    session.act_on_git(GitAction::OpenFile(file));
                }
            }
            None if self.page == Page::Changes => {
                self.git.close();
                self.page = Page::Chat;
            }
            None => {}
        }
        self.git_was_open = git.is_some();
        if self.shown.0 != session.id() {
            // Its subagents and commands are not this session's.
            self.panel = None;
            self.open_process = None;
            self.helpers = Helpers::default();
        }
        // It belongs to the conversation, and the other pages need the room.
        let open = self.panel.is_some() && self.page == Page::Chat;
        if self.inspector.is_open() != open {
            self.inspector.set_open(open);
        }
        if session.question().is_none_or(|question| !question.typing) {
            self.answer = focused(String::new());
        }
        let count = session.entry_count();
        if self.shown.0 != session.id() {
            self.page = match self.page {
                Page::Settings => Page::Chat,
                page => page,
            };
        }
        if self.shown.0 != session.id() || count < self.shown.1 {
            self.toggled.clear();
            self.timeline.clear();
            self.pictures.borrow_mut().clear();
        }
        self.shown = (session.id().to_string(), count);
        self.timeline.update(&**session, &self.toggled);
        self.helpers.follow(session, &self.toggled);
        let invite = session.remote().and_then(|remote| remote.invite);
        let code = invite.map(|invite| invite.qr);
        if code.as_ref() != self.pairing.as_ref().map(|(code, _)| code) {
            self.pairing = code.map(|code| {
                let pixels = crate::remote::pixels(&code);
                (code, pixels)
            });
        }
    }

    /// Gives a newly opened menu its text. Returns whether the selection or
    /// the menu changed.
    fn follow_menu(&mut self, tx: &mut Tx) -> bool {
        let menu = self.menu();
        let Some(menu) = menu else {
            if self.menu.take().is_some() && self.page != Page::Settings {
                self.draft.focused = true;
            }
            if let Some(index) = self.settings.listed.take() {
                tx.focus(crate::settings::list_key(index), false);
            }
            return false;
        };
        // So the menu gets the keys.
        self.draft.focused = false;
        let typed = match &menu.field {
            Some(field) => &field.value,
            None => menu.filter.as_ref().unwrap_or(&self.menu_text.text),
        };
        let now = (menu.title.clone(), menu.field.is_some(), menu.selected);
        let another = self
            .menu
            .as_ref()
            .is_none_or(|before| (&before.0, before.1) != (&now.0, now.1));
        if another || *typed != self.menu_text.text {
            self.menu_text = focused(typed.clone());
        }
        let moved = self.menu.as_ref() != Some(&now);
        self.menu = Some(now);
        moved
    }

    pub(crate) fn on_key(&mut self, key: &KeyEvent, tx: &mut Tx) -> bool {
        if key.key == Key::Escape && self.keep_session() {
            return true;
        }
        if menu::key(self, key) {
            return true;
        }
        if key.is_command('o') {
            self.choose_project(tx);
        } else if key.is_command('n') && key.mods.shift {
            self.new_chat();
        } else if key.is_command('n') {
            self.new_session();
        } else if key.is_command('f') {
            self.open_search();
        } else if key.is_command('g') {
            self.toggle_git();
        } else if key.is_command(',') {
            self.command("/settings");
        } else if key.is_command('m') && key.mods.shift {
            self.command("/model");
        } else if key.key == Key::Escape && self.leave_git_choice() {
            return true;
        } else if key.key == Key::Escape && self.page == Page::Settings {
            self.show_page(Page::Chat);
        } else if key.key == Key::Escape {
            if self.session().is_some_and(Session::stop) {
                return true;
            }
            let open = self.panel.is_some() && self.page == Page::Chat;
            if open {
                self.close_panel();
            }
            return open;
        } else {
            return crate::question::key(self, key);
        }
        true
    }

    /// Leaves a question or the branches on the Changes page.
    pub(crate) fn leave_git_choice(&mut self) -> bool {
        let git = match &self.stage {
            Stage::Session(session) if self.page == Page::Changes => session.git(),
            _ => None,
        };
        let action = match git {
            Some(git) if git.confirm.is_some() => GitAction::Keep,
            Some(git) if git.branches.is_some() => GitAction::HideBranches,
            _ => return false,
        };
        self.git(action);
        true
    }

    // The session.

    pub(crate) fn session(&mut self) -> Option<&mut Session> {
        match &mut self.stage {
            Stage::Session(session) => Some(session),
            _ => None,
        }
    }

    pub(crate) fn command(&mut self, command: &str) {
        self.settings.listed = None;
        if let Some(session) = self.session() {
            session.command(command);
        }
    }

    /// Passes on what was typed, so completions and history follow it.
    pub(crate) fn draft_changed(&mut self) {
        let (text, cursor) = (self.draft.text.clone(), self.draft.focus);
        if let Some(session) = self.session() {
            session.set_draft(&text, cursor);
        }
    }

    /// Names dropped files in the draft, as a terminal does.
    pub(crate) fn drop_files(&mut self, files: &[PathBuf], _: &mut Tx) {
        let mut text = self.draft.text.clone();
        for file in files {
            if !text.is_empty() && !text.ends_with(char::is_whitespace) {
                text.push(' ');
            }
            let path = file.to_string_lossy();
            if path.contains(char::is_whitespace) {
                text.push_str(&format!("\"{path}\" "));
            } else {
                text.push_str(&format!("{path} "));
            }
        }
        self.draft = focused(text);
        self.draft_changed();
    }

    /// Names files the user picks in the draft.
    pub(crate) fn attach(&mut self, tx: &mut Tx) {
        let directory = self
            .session()
            .map(|session| session.folder().to_path_buf())
            .or_else(|| self.workspace.as_ref().map(|it| it.path().to_path_buf()));
        let options = FileDialogOptions {
            title: "Add files to the message".into(),
            directory,
            ..FileDialogOptions::default()
        };
        tx.open_files(options, |s: &mut App, answer, tx| {
            if let Ok(Some(files)) = answer {
                s.drop_files(&files, tx);
            }
        });
    }

    /// Puts a suggestion in the draft, ready to change or send.
    pub(crate) fn suggest(&mut self, prompt: &str) {
        self.draft = focused(prompt.to_string());
        self.draft_changed();
    }

    /// Opens or closes an item of the conversation.
    pub(crate) fn toggle(&mut self, key: &str) {
        if !self.toggled.remove(key) {
            self.toggled.insert(key.to_string());
        }
        if let Stage::Session(session) = &self.stage {
            self.timeline.update(&**session, &self.toggled);
        }
        self.helpers.lay_out(&self.toggled);
    }

    pub(crate) fn send(&mut self, tx: &mut Tx) {
        let is_command = self.draft.text.starts_with(['/', '!']);
        if std::mem::take(&mut self.plan) && !is_command && !self.draft.text.trim().is_empty() {
            self.draft = focused(format!("/plan {}", self.draft.text));
        }
        self.draft_changed();
        if let Some(session) = self.session() {
            session.submit();
        }
        tx.scroll_to_bottom(transcript::SCROLL);
    }

    /// An image a tool returned, decoded in the background.
    pub(crate) fn picture(&self, index: usize, number: usize) -> Option<Image> {
        let mut pictures = self.pictures.borrow_mut();
        if let Some(image) = pictures.get(&(index, number)) {
            return Some(image.clone());
        }
        let Stage::Session(session) = &self.stage else {
            return None;
        };
        let file = session.image(index, number)?;
        let image = self.images.as_ref()?.load(file);
        pictures.insert((index, number), image.clone());
        Some(image)
    }

    // Search.

    pub(crate) fn open_search(&mut self) {
        self.show_page(Page::Chat);
        if let Some(session) = self.session() {
            session.search("");
            self.search = Some(focused(String::new()));
        }
    }

    pub(crate) fn search_changed(&mut self, tx: &mut Tx) {
        let query = self
            .search
            .as_ref()
            .map(|it| it.text.clone())
            .unwrap_or_default();
        if let Some(session) = self.session() {
            session.search(&query);
        }
        self.reveal_hit(tx);
    }

    pub(crate) fn search_next(&mut self, backwards: bool, tx: &mut Tx) {
        if let Some(session) = self.session() {
            session.search_next(backwards);
        }
        self.reveal_hit(tx);
    }

    fn reveal_hit(&mut self, tx: &mut Tx) {
        let hit = self.session().and_then(|session| session.search_hit());
        if let Some((index, ..)) = hit {
            if let Some(group) = self.timeline.hidden_in(index) {
                self.toggle(&group);
            }
            tx.release_stick_bottom(transcript::SCROLL);
            tx.scroll_center_unless_visible_in(transcript::SCROLL, index.to_string());
        }
    }

    pub(crate) fn close_search(&mut self) {
        self.search = None;
        self.draft.focused = true;
        if let Some(session) = self.session() {
            session.close_search();
        }
    }

    // Menus.

    pub(crate) fn menu(&self) -> Option<Menu> {
        match &self.stage {
            Stage::Session(session) => session.menu(),
            Stage::Setup(setup) => Some(setup.menu()),
            _ => None,
        }
    }

    /// Closes the open menu, whatever step it is at.
    pub(crate) fn close_menu(&mut self) {
        while let Some(before) = self.menu() {
            self.act(MenuAction::Cancel);
            if self.menu().as_ref() == Some(&before) {
                break;
            }
        }
    }

    pub(crate) fn act(&mut self, action: MenuAction) {
        match &mut self.stage {
            Stage::Session(session) => session.act_on_menu(action),
            Stage::Setup(setup) => setup.act(action),
            _ => {}
        }
    }

    // Panels.

    /// Opens a panel, or closes it if it is what is open.
    pub(crate) fn show(&mut self, panel: Panel) {
        if self.panel == Some(panel) && self.page == Page::Chat {
            return self.close_panel();
        }
        self.show_page(Page::Chat);
        self.command(match panel {
            Panel::Processes => "/ps",
            Panel::Subagents => "/subagents",
            Panel::Settings => "/settings",
        });
    }

    pub(crate) fn show_page(&mut self, page: Page) {
        match page {
            Page::Chat => {
                // Nothing watches the repository while no one looks.
                if self.page == Page::Changes {
                    self.git(GitAction::Close);
                }
                self.page = Page::Chat;
                self.draft.focused = true;
            }
            Page::Changes if self.page == Page::Changes => {}
            Page::Changes => self.command("/git"),
            Page::Settings => self.command("/settings"),
        }
    }

    pub(crate) fn toggle_git(&mut self) {
        self.show_page(match self.page {
            Page::Changes => Page::Chat,
            _ => Page::Changes,
        });
    }

    /// Opens the changes, at one file if it is named.
    pub(crate) fn review(&mut self, file: Option<String>) {
        self.git.wanted = file;
        self.show_page(Page::Changes);
    }

    pub(crate) fn open_settings(&mut self, section: usize) {
        self.settings.open(section);
        if let Stage::Session(session) = &self.stage {
            self.settings.follow(session);
        }
    }

    pub(crate) fn git(&mut self, action: GitAction) {
        let message = self.git.message.text.clone();
        if matches!(
            action,
            GitAction::CreateBranch(_) | GitAction::SwitchBranch(_) | GitAction::HideBranches
        ) {
            self.git.branch = TextEdit::default();
        } else if action == GitAction::ShowBranches {
            self.git.branch = focused(String::new());
        }
        if let Some(session) = self.session() {
            session.set_git_message(&message);
            session.act_on_git(action);
        }
        self.sent_git_message = message;
    }

    pub(crate) fn close_panel(&mut self) {
        self.panel = None;
        self.open_process = None;
        self.helpers.close();
        self.draft.focused = true;
    }

    pub(crate) fn stop_process(&mut self, id: &str) {
        if let Some(session) = self.session() {
            session.stop_process(id);
        }
    }

    pub(crate) fn restart_process(&mut self, id: &str) {
        if let Some(session) = self.session() {
            session.restart_process(id);
        }
    }

    pub(crate) fn remove_process(&mut self, id: &str) {
        if let Some(session) = self.session() {
            session.remove_process(id);
        }
    }
}

pub(crate) fn focused(text: String) -> TextEdit {
    let mut edit = TextEdit::new(text);
    edit.focused = true;
    edit
}

/// Plays the system's alert sound.
pub(crate) fn ring() {
    #[cfg(target_os = "macos")]
    {
        #[link(name = "AppKit", kind = "framework")]
        unsafe extern "C" {
            fn NSBeep();
        }
        // SAFETY: `NSBeep` takes nothing and may be called from any thread.
        unsafe { NSBeep() };
    }
}
