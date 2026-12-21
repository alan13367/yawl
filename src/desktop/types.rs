//! Everything the desktop app draws, as plain data safe to show as it is.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// One item of the conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    User(String),
    /// What the main agent told a subagent.
    Instruction(String),
    /// Markdown. `streaming` while more of it may arrive.
    Assistant {
        text: String,
        streaming: bool,
    },
    Reasoning {
        text: String,
        streaming: bool,
        duration: Option<Duration>,
    },
    Tool(Tool),
    Subagent {
        /// Set while its log can be opened.
        id: Option<String>,
        name: String,
        status: String,
        text: String,
    },
    /// Markdown.
    Notice(String),
    Diff {
        path: String,
        lines: Vec<Line>,
    },
}

/// One tool call with its result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tool {
    pub brief: Brief,
    /// What the call does, on one line, such as `$ cargo test`.
    pub title: String,
    /// The rest of the call and its output.
    pub lines: Vec<Line>,
    pub status: ToolStatus,
    /// How long a running call has taken.
    pub elapsed: Option<Duration>,
    /// How many images it returned. `Session::image` has them.
    pub images: usize,
    /// The subagent it started or is about, while its log can be opened.
    pub subagent: Option<String>,
}

/// What a tool call does, in parts a window can lay out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Brief {
    pub kind: ToolKind,
    /// Such as `Edited`, or `Editing` while it runs.
    pub verb: &'static str,
    /// What it works on: a path, a command, or a search.
    pub target: String,
    /// Lines added and removed by an edit.
    pub lines: Option<(usize, usize)>,
    pub status: ToolStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolKind {
    Read,
    Edit,
    Run,
    Search,
    Web,
    Subagent,
    Other,
}

/// What an item of the conversation is, without its contents: enough to group
/// the work of a turn apart from its answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Message,
    /// What a subagent sent back, which the model answers like a message.
    Report,
    Answer,
    Thought,
    Tool(Brief),
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolStatus {
    Running,
    Done,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    pub tone: Tone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// The main line of a call.
    Strong,
    Normal,
    Muted,
    Added,
    Removed,
    Error,
}

/// A list to choose from, or one field to fill in, shown over the session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Menu {
    pub title: String,
    pub rows: Vec<MenuRow>,
    pub selected: usize,
    /// The search text, when the list can be searched.
    pub filter: Option<String>,
    /// Shown instead of the rows while a value is typed.
    pub field: Option<Field>,
    /// Choosing a row switches it on or off, and [`MenuAction::Submit`]
    /// confirms them all.
    pub multiple: bool,
    /// Belongs to the conversation, which it must not cover: a question about
    /// its end, or the messages waiting to be sent.
    pub about_conversation: bool,
    /// Whether [`MenuAction::Cancel`] leads anywhere.
    pub leaves: bool,
    /// Set for the lists that belong to a button showing the current choice.
    pub picks: Option<Pick>,
}

/// What a list that belongs to a button chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Model,
    Reasoning,
}

/// Indexes are those of [`Menu::rows`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuAction {
    Select(usize),
    Choose(usize),
    Filter(String),
    /// What the field holds now.
    Field(String),
    Submit,
    /// One step back, or out of the menu.
    Cancel,
    Edit(usize),
    MoveUp(usize),
    MoveDown(usize),
    Remove(usize),
}

/// One setting, with what changes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Setting {
    pub label: String,
    /// What it does, or an empty string.
    pub description: String,
    pub control: Control,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Control {
    Switch(bool),
    Choice {
        options: Vec<String>,
        selected: usize,
    },
    Colors {
        colors: Vec<[u8; 3]>,
        current: [u8; 3],
    },
    /// A typed value. A secret one is never read back.
    Value {
        value: String,
        secret: bool,
    },
    /// Opens a menu to choose from, and shows what is chosen now.
    Menu(String),
    /// Does what the label says.
    Action(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingChange {
    /// Flips a switch, opens a menu, or runs an action.
    Press,
    Pick(usize),
    Color([u8; 3]),
    Value(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuRow {
    pub label: String,
    pub description: String,
    /// Whether this is what is in use now.
    pub current: bool,
    /// The color this row stands for.
    pub swatch: Option<[u8; 3]>,
    pub can_edit: bool,
    pub can_move: bool,
    pub can_remove: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub label: String,
    /// What to type, or what is wrong with it when `invalid`.
    pub message: String,
    pub invalid: bool,
    pub placeholder: String,
    pub value: String,
    pub secret: bool,
    /// The value may have more than one line.
    pub multiline: bool,
}

/// One row of the menu under the composer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    pub label: String,
    pub detail: String,
}

/// Keys the composer passes on before it acts on them itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DraftKey {
    Up,
    Down,
    Tab,
    Escape,
}

/// A question the model asks during a turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    /// Counted from one.
    pub number: usize,
    pub count: usize,
    pub text: String,
    /// The last one lets the user type their own answer.
    pub options: Vec<Choice>,
    pub selected: usize,
    /// Set while the user types their own answer.
    pub typing: bool,
    /// Time until the recommended answer is taken.
    pub remaining: Option<Duration>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub label: String,
    pub description: String,
    pub recommended: bool,
}

/// A message waiting for the running turn, or for its end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting {
    pub text: String,
    /// Read by the running turn, instead of starting the next one.
    pub steers: bool,
}

/// A stable workspace identity in the window. Both variants carry their root
/// path; scratch sessions additionally have a per-chat directory below Yawl's
/// own scratch root.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Workspace {
    Project(PathBuf),
    Scratch(PathBuf),
}

impl Workspace {
    pub fn path(&self) -> &Path {
        match self {
            Self::Project(path) | Self::Scratch(path) => path,
        }
    }

    pub fn is_scratch(&self) -> bool {
        matches!(self, Self::Scratch(_))
    }

    /// The working directory belonging to one session in this workspace.
    pub fn session_folder(&self, id: &str) -> PathBuf {
        match self {
            Self::Project(path) => path.clone(),
            Self::Scratch(root) => root.join(id),
        }
    }
}

/// A project or scratch group in the sidebar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub workspace: Workspace,
    pub name: String,
    /// The whole path, with `~` for the home folder, or a scratch description.
    pub folder: String,
    /// Most recently used first.
    pub sessions: Vec<Earlier>,
}

impl Project {
    pub fn path(&self) -> &Path {
        self.workspace.path()
    }
}

/// A saved session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Earlier {
    pub id: String,
    pub title: String,
    /// How long ago it was last used, such as `3h`.
    pub age: String,
}

/// A view that opens beside the conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Processes,
    Subagents,
    Settings,
}

/// A background shell command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    pub id: String,
    pub name: String,
    pub command: String,
    /// Such as `running` or `exited (1)`.
    pub status: String,
    pub active: bool,
    pub failed: bool,
    pub pid: Option<u32>,
    pub elapsed: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subagent {
    pub id: String,
    pub name: String,
    /// The preset it was started with, if any.
    pub preset: Option<String>,
    pub model: String,
    /// What it was asked to do, on one line.
    pub task: String,
    /// Such as `running`, `completed`, or `interrupted`.
    pub status: String,
    pub active: bool,
    pub failed: bool,
    /// What it is doing now, or how its last run ended, on one line.
    pub activity: String,
    /// The whole reason a run failed or stopped, or a warning while it works.
    pub problem: Option<String>,
    /// How long its current or last run took.
    pub elapsed: Duration,
    /// Model requests in that run.
    pub requests: u64,
    pub context_tokens: u64,
    pub context_window: u64,
}

/// The Git panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Git {
    pub branch: String,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    /// Staged files first, then changed, then new ones.
    pub files: Vec<GitFile>,
    pub amend: bool,
    /// The open file or commit.
    pub diff: Option<GitDiff>,
    pub history: Vec<GitCommit>,
    /// Older commits can be loaded.
    pub more_history: bool,
    /// Set while a branch is chosen.
    pub branches: Option<Vec<String>>,
    /// A question to confirm before changes are thrown away.
    pub confirm: Option<String>,
    pub notice: String,
    pub notice_is_error: bool,
    /// What Git is doing now.
    pub busy: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitSection {
    Staged,
    Changed,
    New,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitFile {
    pub path: String,
    pub renamed_from: Option<String>,
    /// Git's short status, such as `M`, `A`, or `UU`.
    pub status: String,
    pub section: GitSection,
    /// Lines added and removed, when Git counted them.
    pub lines: Option<(usize, usize)>,
}

/// Cheap to copy, so the window can ask for it whenever it draws.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitDiff {
    /// The file's path, or the commit's title.
    pub title: String,
    pub is_commit: bool,
    pub staged: bool,
    /// What Git prints, with whole files as context when they are short.
    pub patch: Arc<str>,
    pub binary: bool,
    /// Longer than what is shown.
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitCommit {
    pub short: String,
    /// Branches and tags here, or an empty string.
    pub refs: String,
    pub author: String,
    pub date: String,
    pub subject: String,
}

/// Indexes are those of the lists in [`Git`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitAction {
    OpenFile(usize),
    OpenCommit(usize),
    CloseDiff,
    Stage(usize),
    Unstage(usize),
    StageAll,
    UnstageAll,
    /// Asks first, through [`Git::confirm`].
    Discard(usize),
    DiscardAll,
    Confirm,
    Keep,
    /// Uses the message set with `Session::set_git_message`.
    Commit,
    CommitAndPush,
    CommitAndSync,
    ToggleAmend,
    Push,
    Pull,
    Fetch,
    /// Named after the commit message, when there is one.
    Stash,
    RestoreStash,
    MoreHistory,
    ShowBranches,
    HideBranches,
    SwitchBranch(usize),
    CreateBranch(String),
    Refresh,
    /// Stops what Git is doing.
    Stop,
    Close,
}

/// Offered by the Git panel in a folder without a repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitSetup {
    pub folder: String,
    pub error: Option<String>,
    pub busy: bool,
}

/// A device that can control the session, or already does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    pub address: String,
    /// A device has control, so this window only watches.
    pub controlled: bool,
    pub peer: Option<String>,
    /// Set until a device has control.
    pub invite: Option<Invite>,
}

/// What another device needs to take control.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invite {
    /// Opens the session and pairs the device.
    pub link: String,
    /// Typed in by hand after opening the address.
    pub code: String,
    /// The link to scan.
    pub qr: QrCode,
}

/// A square of light and dark modules, without its light border.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QrCode {
    pub size: usize,
    /// Row by row.
    pub dark: Vec<bool>,
}

/// Where the session runs and what it loaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Welcome {
    pub location: String,
    pub facts: Vec<String>,
}

/// What provider setup says above its menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetupPage {
    pub title: String,
    pub details: Vec<String>,
    /// The stages, and how many are done.
    pub steps: &'static [&'static str],
    pub done: usize,
    pub notice: Option<String>,
    /// Something runs in the background, so the page changes by itself.
    pub busy: bool,
}

/// A project that brings its own settings, which only run once trusted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Untrusted {
    pub folder: String,
    /// Such as `skills` or `tools`.
    pub found: Vec<String>,
    pub verify_command: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trust {
    Always,
    ThisTime,
    Never,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    /// Follows the system.
    Auto,
    Dark,
    Light,
}
