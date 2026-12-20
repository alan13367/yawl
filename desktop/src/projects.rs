//! The projects in the sidebar with their sessions, and moving between them.
//! A session that is at work goes on in the background while another is open.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rune::{PointerPress, Tx, Waker};
use yawl::desktop::{self, Earlier, GitAction, Project, Session};

use crate::app::{focused, ring};
use crate::{App, Page, Stage};

/// How many sessions of a project show until the user asks for all.
const SHOWN: usize = 5;
/// How often to look for a session the list lacks, in milliseconds.
const LOOK_AGAIN: u128 = 250;
/// How long the line at the end of the list stays.
const NOTICE: Duration = Duration::from_secs(8);

#[derive(Default)]
pub(crate) struct Projects {
    pub(crate) list: Vec<Project>,
    collapsed: HashSet<PathBuf>,
    /// The projects that show all their sessions.
    unfolded: HashSet<PathBuf>,
    rows: Vec<Row>,
    background: Vec<Background>,
    /// A session to open once its project is.
    wanted: Option<String>,
    reading: Reading,
    /// What [`App::follow_projects`] last read the list for.
    read_for: (String, bool, u128),
    /// The session whose line asks whether to delete it.
    deleting: Option<String>,
    /// The project whose menu is open, and where it was asked for.
    pub(crate) menu: Option<(PathBuf, PointerPress)>,
    pub(crate) notice: Option<Notice>,
}

/// What just happened to the list, with a way back where there is one.
pub(crate) struct Notice {
    pub(crate) text: String,
    pub(crate) removal: Option<Removal>,
    /// `None` while the pointer is on it.
    until: Option<Instant>,
}

/// A project that was taken out of the list.
pub(crate) struct Removal {
    place: usize,
    project: Project,
    /// The session that was open, if it has a log, and what was being written
    /// in it. `None` when another project was open.
    open: Option<(Option<String>, String)>,
}

/// Reads the list on its own thread, one at a time.
#[derive(Default)]
struct Reading {
    found: Arc<Mutex<Option<Vec<Project>>>>,
    busy: bool,
    again: bool,
}

/// A line of the sidebar, as places in `Projects::list`.
#[derive(Clone, Copy)]
enum Row {
    Project(usize),
    Session(usize, usize),
    Fold(usize),
}

pub(crate) enum Line<'a> {
    Project {
        project: &'a Project,
        collapsed: bool,
        /// What a session hidden in a closed project is doing.
        mark: Option<Mark>,
        /// Its menu is open.
        chosen: bool,
    },
    Session {
        project: &'a Project,
        session: &'a Earlier,
        open: bool,
        mark: Option<Mark>,
        /// It asks whether to delete the session.
        deleting: bool,
    },
    /// Shows all sessions, or the latest ones again.
    Fold { project: &'a Project, all: bool },
}

/// What a session is doing, the most pressing last.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Mark {
    /// Background commands or another device keep it going.
    Alive,
    Running,
    /// Its turn ended since the user last looked.
    Done,
    /// It waits for an answer.
    Asking,
}

struct Background {
    session: Box<Session>,
    was_running: bool,
    done: bool,
}

impl Background {
    fn mark(&self) -> Mark {
        if self.session.question().is_some() {
            Mark::Asking
        } else if self.session.is_running() {
            Mark::Running
        } else if self.done {
            Mark::Done
        } else {
            Mark::Alive
        }
    }
}

impl Projects {
    pub(crate) fn load(&mut self, waker: &Waker) {
        self.collapsed = desktop::collapsed_projects();
        self.read(None, waker);
    }

    fn read(&mut self, open: Option<&Path>, waker: &Waker) {
        if self.reading.busy {
            self.reading.again = true;
            return;
        }
        self.reading.busy = true;
        let (found, waker) = (Arc::clone(&self.reading.found), waker.clone());
        let open = open.map(Path::to_path_buf);
        std::thread::spawn(move || {
            let projects = desktop::projects(open.as_deref());
            *found.lock().unwrap_or_else(PoisonError::into_inner) = Some(projects);
            waker();
        });
    }

    /// Works out the lines again after the list or what is open changed.
    fn arrange(&mut self, open: Option<&str>) {
        self.rows.clear();
        for (index, project) in self.list.iter().enumerate() {
            self.rows.push(Row::Project(index));
            if self.collapsed.contains(&project.path) {
                continue;
            }
            // A line that says one more is there could as well be that one.
            let folds = project.sessions.len() > SHOWN + 1;
            let all = !folds || self.unfolded.contains(&project.path);
            for (number, session) in project.sessions.iter().enumerate() {
                let live = || {
                    open == Some(&session.id)
                        || self
                            .background
                            .iter()
                            .any(|it| it.session.id() == session.id)
                };
                if all || number < SHOWN || live() {
                    self.rows.push(Row::Session(index, number));
                }
            }
            if folds {
                self.rows.push(Row::Fold(index));
            }
        }
    }

    pub(crate) fn count(&self) -> usize {
        self.rows.len()
    }

    fn note(&mut self, text: String, removal: Option<Removal>, tx: &mut Tx) {
        self.notice = Some(Notice {
            text,
            removal,
            until: Some(Instant::now() + NOTICE),
        });
        tx.wake_after(NOTICE);
    }

    /// Takes the notice away when its time is over. Returns whether it did,
    /// and else how long it has left.
    fn expire_notice(&mut self) -> (bool, Option<Duration>) {
        let Some(until) = self.notice.as_ref().and_then(|it| it.until) else {
            return (false, None);
        };
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            self.notice = None;
            return (true, None);
        }
        (false, Some(left))
    }

    fn mark(&self, id: &str) -> Option<Mark> {
        let mut background = self.background.iter();
        Some(background.find(|it| it.session.id() == id)?.mark())
    }
}

impl App {
    pub(crate) fn sidebar_line(&self, index: usize) -> Option<Line<'_>> {
        let projects = &self.projects;
        let open = match &self.stage {
            Stage::Session(session) => Some(session),
            _ => None,
        };
        let is_open = |id: &str| open.is_some_and(|open| open.id() == id);
        let mark = |id: &str| match open {
            Some(open) if open.id() == id => open.is_running().then_some(Mark::Running),
            _ => projects.mark(id),
        };
        Some(match *projects.rows.get(index)? {
            Row::Project(place) => {
                let project = projects.list.get(place)?;
                let collapsed = projects.collapsed.contains(&project.path);
                let marks = project.sessions.iter().filter_map(|it| mark(&it.id));
                Line::Project {
                    project,
                    collapsed,
                    mark: marks.max().filter(|_| collapsed),
                    chosen: matches!(&projects.menu, Some((path, _)) if *path == project.path),
                }
            }
            Row::Session(place, number) => {
                let project = projects.list.get(place)?;
                let session = project.sessions.get(number)?;
                Line::Session {
                    project,
                    session,
                    open: is_open(&session.id),
                    mark: mark(&session.id),
                    deleting: projects.deleting.as_ref() == Some(&session.id),
                }
            }
            Row::Fold(place) => {
                let project = projects.list.get(place)?;
                Line::Fold {
                    project,
                    all: projects.unfolded.contains(&project.path),
                }
            }
        })
    }

    /// The title of the open session, once it has one.
    pub(crate) fn session_title(&self) -> Option<&str> {
        let Stage::Session(open) = &self.stage else {
            return None;
        };
        let mut sessions = self.projects.list.iter().flat_map(|it| &it.sessions);
        Some(&sessions.find(|it| it.id == open.id())?.title)
    }

    pub(crate) fn toggle_project(&mut self, project: &Path) {
        toggle(&mut self.projects.collapsed, project);
        desktop::remember_collapsed(&self.projects.collapsed);
        self.arrange_projects();
    }

    pub(crate) fn toggle_all_sessions(&mut self, project: &Path) {
        toggle(&mut self.projects.unfolded, project);
        self.arrange_projects();
    }

    fn arrange_projects(&mut self) {
        let open = match &self.stage {
            Stage::Session(session) => Some(session.id()),
            _ => None,
        };
        self.projects.arrange(open);
    }

    fn read_projects(&mut self) {
        if let Some(waker) = &self.waker {
            self.projects.read(self.project.as_deref(), waker);
        }
    }

    /// Reads the list again when another session is open or a turn started or
    /// ended. A new session gets into it with its first message, which is
    /// written a moment after the turn starts.
    pub(crate) fn follow_projects(&mut self) {
        let Stage::Session(session) = &self.stage else {
            return;
        };
        let mut listed = self.projects.list.iter().flat_map(|it| &it.sessions);
        let looks = match session.turn_time() {
            Some(time) if !listed.any(|it| it.id == session.id()) => time.as_millis() / LOOK_AGAIN,
            _ => 0,
        };
        let now = (session.id().to_string(), session.is_running(), looks);
        if self.projects.read_for != now {
            self.projects.read_for = now;
            self.arrange_projects();
            self.read_projects();
        }
    }

    /// Takes in a list that was read, and what the sessions in the background
    /// did. Returns whether the sidebar changed, and when to look again.
    pub(crate) fn poll_projects(&mut self) -> (bool, Option<Duration>) {
        let found = &self.projects.reading.found;
        let found = found.lock().unwrap_or_else(PoisonError::into_inner).take();
        let (mut changed, mut next) = self.projects.expire_notice();
        if let Some(list) = found {
            self.projects.reading.busy = false;
            let outdated = std::mem::take(&mut self.projects.reading.again);
            // What was removed meanwhile would show up once more.
            if !outdated || self.projects.list.is_empty() {
                self.projects.list = list;
                self.arrange_projects();
                changed = true;
            }
            if outdated {
                self.read_projects();
            }
        }
        let mut ended = false;
        for it in &mut self.projects.background {
            let before = it.mark();
            it.session.poll();
            if it.session.take_bell() {
                ring();
            }
            let running = it.session.is_running();
            if it.was_running && !running {
                (it.done, ended) = (true, true);
            }
            it.was_running = running;
            changed |= it.mark() != before;
            next = [next, it.session.next_poll()].into_iter().flatten().min();
        }
        if ended {
            self.read_projects();
        }
        (changed, next)
    }

    /// Leaves the open session: in the background if it is at work, for good
    /// if not. Returns a message that was being written and goes along.
    pub(crate) fn leave_session(&mut self) -> String {
        self.panel = None;
        self.search = None;
        self.page = Page::Chat;
        self.git = Default::default();
        self.git_was_open = false;
        self.plan = false;
        let Stage::Session(mut session) = std::mem::replace(&mut self.stage, Stage::Empty) else {
            return String::new();
        };
        if !session.is_working() {
            return session.draft().0;
        }
        if session.git().is_some() {
            session.act_on_git(GitAction::Close);
        }
        self.projects.background.push(Background {
            was_running: session.is_running(),
            done: false,
            session,
        });
        String::new()
    }

    /// Whether the open session is in `project` and has nothing to stop.
    fn is_free_in(&self, project: &Path) -> bool {
        matches!(&self.stage, Stage::Session(session)
            if session.folder() == project && !session.is_working())
    }

    /// Starts a new session in `project`.
    pub(crate) fn start_in(&mut self, project: &Path) {
        if self.is_free_in(project) {
            self.page = Page::Chat;
            self.command("/new");
        } else {
            self.open_project(project.to_path_buf());
        }
    }

    pub(crate) fn new_session(&mut self) {
        if let Some(project) = self.project.clone() {
            self.start_in(&project);
        }
    }

    /// Opens a session of any project.
    pub(crate) fn go_to(&mut self, project: &Path, id: &str) {
        if self.session().is_some_and(|open| open.id() == id) {
            self.show_page(Page::Chat);
            return;
        }
        let mut background = self.projects.background.iter();
        if let Some(place) = background.position(|it| it.session.id() == id) {
            let session = self.projects.background.remove(place).session;
            let draft = self.leave_session();
            self.project = Some(session.folder().to_path_buf());
            self.enter(session, draft);
        } else if self.is_free_in(project) {
            self.page = Page::Chat;
            if let Some(session) = self.session() {
                session.resume(id);
            }
        } else {
            self.projects.wanted = Some(id.to_string());
            self.project = Some(project.to_path_buf());
            self.open(None);
        }
    }

    /// Shows `session`, with what was being written before it.
    pub(crate) fn enter(&mut self, mut session: Box<Session>, draft: String) {
        if let Some(id) = self.projects.wanted.take() {
            session.resume(&id);
        }
        let (own, _) = session.draft();
        self.draft = focused(if own.is_empty() { draft } else { own });
        session.set_draft(&self.draft.text, self.draft.focus);
        self.stage = Stage::Session(session);
        self.pull();
    }

    /// Opens a project the user picked, with a new session.
    pub(crate) fn open_project(&mut self, project: PathBuf) {
        self.projects.wanted = None;
        self.project = Some(project);
        self.open(None);
    }

    /// Opens the project again, with what was being written in it.
    fn reopen(&mut self, draft: &str) {
        self.open(None);
        if !draft.is_empty()
            && let Some(session) = self.session()
        {
            session.set_draft(draft, draft.len());
            self.pull();
        }
    }

    /// Asks about deleting a session in its own line, or stops asking.
    pub(crate) fn ask_to_delete(&mut self, id: &str) {
        let asked = self.projects.deleting.take();
        self.projects.deleting = Some(id.to_string()).filter(|_| asked.as_deref() != Some(id));
    }

    /// Keeps the session that was asked about. Returns whether one was.
    pub(crate) fn keep_session(&mut self) -> bool {
        self.projects.deleting.take().is_some()
    }

    /// Deletes a session, which ends what it was doing.
    pub(crate) fn delete_session(&mut self, project: &Path, id: &str, tx: &mut Tx) {
        self.projects.deleting = None;
        let mut reopen = None;
        if let Some(open) = self.session().filter(|open| open.id() == id) {
            if open.is_working() {
                reopen = Some(open.draft().0);
                self.leave_session();
            } else {
                open.delete();
                if open.id() != id {
                    self.forget_session(id);
                }
                return self.pull();
            }
        }
        // Dropping it ends its work, so nothing writes its log any more.
        self.projects.background.retain(|it| it.session.id() != id);
        match desktop::delete_session(project, id) {
            Ok(()) => self.forget_session(id),
            Err(error) => {
                let text = format!("Could not delete the session: {error}");
                self.projects.note(text, None, tx);
            }
        }
        self.read_projects();
        if let Some(draft) = reopen {
            self.reopen(&draft);
        }
    }

    /// Takes a deleted session out of the list before it is read again.
    fn forget_session(&mut self, id: &str) {
        for project in &mut self.projects.list {
            project.sessions.retain(|it| it.id != id);
        }
        self.arrange_projects();
    }

    /// Whether a session of `project` would be stopped by leaving it.
    pub(crate) fn is_at_work(&self, project: &Path) -> bool {
        let open = match &self.stage {
            Stage::Session(session) => Some(session),
            _ => None,
        };
        let background = self.projects.background.iter().map(|it| &it.session);
        let mut sessions = background.chain(open);
        sessions.any(|it| it.folder() == project && it.is_working())
    }

    /// Takes a project out of the list. Its sessions stay on disk, and opening
    /// the project brings it back.
    pub(crate) fn remove_project(&mut self, project: &Path, tx: &mut Tx) {
        let mut list = self.projects.list.iter();
        let Some(place) = list.position(|it| it.path == project) else {
            return;
        };
        if self.is_at_work(project) {
            return;
        }
        desktop::hide_project(project);
        let project = self.projects.list.remove(place);
        let background = &mut self.projects.background;
        background.retain(|it| it.session.folder() != project.path);
        let open = (self.project.as_ref() == Some(&project.path)).then(|| {
            let id = self.session().map(|open| open.id().to_string());
            let id = id.filter(|id| project.sessions.iter().any(|it| it.id == *id));
            let draft = self.leave_session();
            self.project = None;
            self.draft = focused(String::new());
            (id, draft)
        });
        let text = format!("Removed {}", project.name);
        let removal = Removal {
            place,
            project,
            open,
        };
        self.projects.note(text, Some(removal), tx);
        self.arrange_projects();
        self.read_projects();
    }

    pub(crate) fn undo_removal(&mut self, tx: &mut Tx) {
        let notice = self.projects.notice.take();
        let Some(removal) = notice.and_then(|it| it.removal) else {
            return;
        };
        let path = removal.project.path.clone();
        desktop::show_project(&path);
        tx.scroll_into_view(format!("project-{}", removal.project.folder));
        let list = &mut self.projects.list;
        if !list.iter().any(|it| it.path == path) {
            list.insert(removal.place.min(list.len()), removal.project);
        }
        self.arrange_projects();
        // Unless the user went on with another project.
        if let Some((id, draft)) = removal.open
            && self.project.is_none()
        {
            self.projects.wanted = id;
            self.project = Some(path);
            self.reopen(&draft);
        }
        self.read_projects();
    }

    /// Keeps the notice while the pointer is on it.
    pub(crate) fn hold_notice(&mut self, hold: bool, tx: &mut Tx) {
        if let Some(notice) = &mut self.projects.notice {
            notice.until = (!hold).then(|| Instant::now() + NOTICE);
            tx.wake_after(NOTICE);
        }
    }

    /// Ends every session, for the process is about to.
    pub(crate) fn quit(&mut self) {
        if let Stage::Session(session) = &mut self.stage
            && session.git().is_some()
        {
            session.act_on_git(GitAction::Stop);
        }
        self.stage = Stage::Empty;
        self.projects.background.clear();
    }
}

fn toggle(set: &mut HashSet<PathBuf>, project: &Path) {
    if !set.remove(project) {
        set.insert(project.to_path_buf());
    }
}
