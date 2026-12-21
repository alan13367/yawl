//! What the desktop app in `desktop/` uses of Yawl: one live session as plain
//! data and a few actions, with none of the types behind it. It is the only
//! public module, so everything else stays free to change.

mod types;

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use crate::config::Config;
use crate::project_trust;
use crate::tui::TrustAnswer;

pub use crate::tui::{Session, Setup, SubagentLog};
pub use types::*;

#[cfg(unix)]
const LOGIN_SHELL_TIMEOUT: Duration = Duration::from_secs(3);

/// What the app remembers from one start to the next.
const MEMORY: &str = "desktop.json";
/// The lists of projects in it.
const COLLAPSED: &str = "collapsed";
const HIDDEN: &str = "hidden";

/// What opening a project leads to.
pub enum Opened {
    Session(Box<Session>),
    /// Ask the user, then open the project again with the answer.
    Untrusted(Untrusted),
    /// No model is configured yet. Open the project again after setup.
    Setup(Box<Setup>),
}

/// Opens `workspace` with a new session, which gets a folder of its own in a
/// scratch workspace. `wake` is called from other threads whenever
/// [`Session::poll`] has something to do.
///
/// # Errors
///
/// Says what is wrong with the configuration or the project folder.
pub fn open_workspace(
    workspace: &Workspace,
    trust: Option<Trust>,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> Result<Opened, Box<dyn std::error::Error>> {
    let config = match workspace_config(workspace, None, trust)? {
        Ok(config) => config,
        Err(untrusted) => return Ok(Opened::Untrusted(untrusted)),
    };
    open_config(config, None, wake)
}

/// Opens a saved session directly in its workspace. One that cannot be opened
/// leads to a new session that says why.
///
/// # Errors
///
/// Says what is wrong with the configuration or the project folder.
pub fn resume_workspace(
    workspace: &Workspace,
    id: &str,
    trust: Option<Trust>,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> Result<Opened, Box<dyn std::error::Error>> {
    let config = match workspace_config(workspace, Some(id), trust)? {
        Ok(config) => config,
        Err(untrusted) => return Ok(Opened::Untrusted(untrusted)),
    };
    open_config(config, Some(id), wake)
}

/// The scratch root used for new chats in this user's Yawl home.
pub fn scratch_workspace() -> Option<Workspace> {
    Some(Workspace::Scratch(crate::config::scratch_root(
        &yawl_home()?
    )))
}

fn checked_scratch_root(home: &Path, root: &Path) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let expected = crate::config::scratch_root(home);
    if crate::paths::canonicalize(root).unwrap_or_else(|_| root.to_path_buf()) != expected {
        return Err("unknown scratch workspace".into());
    }
    Ok(expected)
}

/// The config for a new session of `workspace`, or for the saved one, unless
/// the user has to decide about trust first.
fn workspace_config(
    workspace: &Workspace,
    saved: Option<&str>,
    trust: Option<Trust>,
) -> Result<Result<Config, Untrusted>, Box<dyn std::error::Error>> {
    if let Workspace::Project(project) = workspace
        && !project.is_dir()
    {
        return Err(format!("{} is not a folder", shown(&project.to_string_lossy())).into());
    }
    let config = load_workspace(workspace)?;
    workspace_config_with(workspace, config, saved, trust)
}

fn workspace_config_with(
    workspace: &Workspace,
    mut config: Config,
    saved: Option<&str>,
    trust: Option<Trust>,
) -> Result<Result<Config, Untrusted>, Box<dyn std::error::Error>> {
    if let (Workspace::Scratch(_), Some(id)) = (workspace, saved)
        && crate::session::enter_scratch(&mut config, id).is_err()
    {
        // The bad id cannot be opened; leave the config for a new chat so
        // open_config's resume fallback reports it.
        return Ok(Ok(config));
    }
    settle_trust(config, trust)
}

fn load_workspace(workspace: &Workspace) -> Result<Config, Box<dyn std::error::Error>> {
    Ok(match workspace {
        Workspace::Project(project) => Config::load_in(project)?,
        Workspace::Scratch(root) => {
            let home = yawl_home().ok_or("cannot find the home directory")?;
            Config::load_scratch(&checked_scratch_root(&home, root)?)?
        }
    })
}

fn open_config(
    config: Config,
    saved: Option<&str>,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> Result<Opened, Box<dyn std::error::Error>> {
    if config.model.is_none() {
        return Ok(Opened::Setup(Box::new(Setup::new(&config))));
    }
    let home = config.home_dir.clone();
    let session = match saved {
        Some(id) => match Session::resume_saved(config.clone(), id, Arc::clone(&wake)) {
            Ok(session) => session,
            Err(error) => {
                let mut session = Session::start(config, wake)?;
                session.notice(format!("Could not resume '{id}': {error}"));
                session
            }
        },
        None => Session::start(config, wake)?,
    };
    let workspace = session.workspace();
    set_hidden(&home, workspace.path(), false);
    remember_workspace(&home, &workspace);
    Ok(Opened::Session(Box::new(session)))
}

fn yawl_home() -> Option<PathBuf> {
    Some(std::env::home_dir()?.join(".yawl"))
}

fn memory(home: &Path) -> serde_json::Map<String, serde_json::Value> {
    crate::config::read_json_object(&home.join(MEMORY)).unwrap_or_default()
}

/// Losing what is remembered costs a click, so failures stay quiet.
fn remember(home: &Path, what: &str, value: serde_json::Value) {
    let mut memory = memory(home);
    memory.insert(what.into(), value);
    let _ = crate::config::write_json_object(&home.join(MEMORY), &memory);
}

fn remember_workspace(home: &Path, workspace: &Workspace) {
    let (kind, path) = match workspace {
        Workspace::Project(path) => ("project", path),
        Workspace::Scratch(path) => ("scratch", path),
    };
    remember(
        home,
        "workspace",
        serde_json::json!({"kind": kind, "path": path.to_string_lossy()}),
    );
    if let Workspace::Project(path) = workspace {
        // Keep the old key for versions that only remember projects.
        remember(home, "project", path.to_string_lossy().into_owned().into());
    }
}

fn remembered_projects(home: &Path, what: &str) -> HashSet<PathBuf> {
    let memory = memory(home);
    let paths = memory.get(what).and_then(|it| it.as_array());
    let paths = paths.into_iter().flatten().filter_map(|it| it.as_str());
    paths.map(PathBuf::from).collect()
}

fn remember_projects(home: &Path, what: &str, projects: &HashSet<PathBuf>) {
    let paths = projects.iter().filter_map(|it| it.to_str());
    remember(home, what, paths.collect());
}

/// The project a window had open last, or else the one with the latest
/// session. A session in the home folder was rarely about a project.
fn last_project_in(home: &Path) -> Option<PathBuf> {
    let hidden = remembered_projects(home, HIDDEN);
    let remembered = memory(home)
        .get("project")
        .and_then(|it| it.as_str().map(PathBuf::from));
    let remembered = remembered.filter(|it| it.is_dir() && !hidden.contains(it));
    remembered.or_else(|| {
        let recent = crate::session::recent_folders(&home.join("sessions/projects"));
        recent
            .into_iter()
            .find(|it| Some(it.as_path()) != home.parent() && !hidden.contains(it))
    })
}

/// The workspace a window had open last, including a scratch workspace.
pub fn last_workspace() -> Option<Workspace> {
    last_workspace_in(&yawl_home()?)
}

fn last_workspace_in(home: &Path) -> Option<Workspace> {
    let hidden = remembered_projects(home, HIDDEN);
    let memory = memory(home);
    if let Some(saved) = memory.get("workspace") {
        let kind = saved.get("kind").and_then(|it| it.as_str());
        let path = match kind {
            Some("scratch") => Some(crate::config::scratch_root(home)),
            _ => saved
                .get("path")
                .and_then(|it| it.as_str())
                .map(PathBuf::from),
        };
        if let Some(path) = path.filter(|path| !hidden.contains(path)) {
            match kind {
                Some("scratch") => return Some(Workspace::Scratch(path)),
                Some("project") if path.is_dir() => return Some(Workspace::Project(path)),
                _ => {}
            }
        }
    }
    last_project_in(home).map(Workspace::Project)
}

/// The projects the user closed in the sidebar.
pub fn collapsed_projects() -> HashSet<PathBuf> {
    yawl_home().map_or_else(HashSet::new, |home| remembered_projects(&home, COLLAPSED))
}

pub fn remember_collapsed(projects: &HashSet<PathBuf>) {
    if let Some(home) = yawl_home() {
        remember_projects(&home, COLLAPSED, projects);
    }
}

/// Keeps a project out of [`workspaces`] until it is opened again or
/// [`show_project`] brings it back. Its sessions stay.
pub fn hide_project(project: &Path) {
    if let Some(home) = yawl_home() {
        set_hidden(&home, project, true);
    }
}

pub fn show_project(project: &Path) {
    if let Some(home) = yawl_home() {
        set_hidden(&home, project, false);
    }
}

fn set_hidden(home: &Path, project: &Path, hide: bool) {
    let mut hidden = remembered_projects(home, HIDDEN);
    let changed = if hide {
        hidden.insert(project.to_path_buf())
    } else {
        hidden.remove(project)
    };
    if changed {
        remember_projects(home, HIDDEN, &hidden);
    }
}

/// Every project that has sessions, held in a window or a terminal, most
/// recently used first, without the hidden ones. `open` comes along even
/// without a session. The first call reads every session log, so it belongs on
/// its own thread.
///
/// The scratch group comes first when it has sessions or is open.
pub fn workspaces(open: Option<&Workspace>) -> Vec<Project> {
    yawl_home().map_or_else(Vec::new, |home| workspaces_in(&home, open))
}

fn workspaces_in(home: &Path, open: Option<&Workspace>) -> Vec<Project> {
    let open_project = match open {
        Some(Workspace::Project(path)) => Some(path.as_path()),
        _ => None,
    };
    let mut projects = projects_in(home, open_project);
    if let Some(scratch) = scratch_in(home, open) {
        projects.insert(0, scratch);
    }
    projects
}

fn scratch_in(home: &Path, open: Option<&Workspace>) -> Option<Project> {
    let root = crate::config::scratch_root(home);
    let is_open = open.is_some_and(Workspace::is_scratch);
    let hidden = remembered_projects(home, HIDDEN);
    if hidden.contains(&root) && !is_open {
        return None;
    }
    let sessions = crate::session::list(&home.join("sessions/scratch")).unwrap_or_default();
    if sessions.is_empty() && !is_open {
        return None;
    }
    let now = SystemTime::now();
    Some(Project {
        workspace: Workspace::Scratch(root),
        name: "Scratch".into(),
        folder: "A separate folder for each chat".into(),
        sessions: sessions
            .into_iter()
            .map(|session| earlier(session, now))
            .collect(),
    })
}

fn projects_in(home: &Path, open: Option<&Path>) -> Vec<Project> {
    let hidden = remembered_projects(home, HIDDEN);
    let mut folders = crate::session::recent_folders(&home.join("sessions/projects"));
    folders.retain(|it| !hidden.contains(it));
    if let Some(open) = open.filter(|open| !folders.iter().any(|it| it == open)) {
        folders.insert(0, open.to_path_buf());
    }
    let now = SystemTime::now();
    let mut projects = Vec::new();
    for path in folders {
        let logs = crate::config::project_sessions(home, &path);
        let sessions = crate::session::list(&logs).unwrap_or_default();
        let last = sessions.first().map(|session| session.modified);
        if last.is_none() && open != Some(&path) {
            continue;
        }
        let name = shown(
            &path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy(),
        );
        let folder = match home.parent().and_then(|user| path.strip_prefix(user).ok()) {
            Some(inside) => Path::new("~").join(inside),
            None => path.clone(),
        };
        let project = Project {
            workspace: Workspace::Project(path),
            name,
            folder: shown(&folder.to_string_lossy()),
            sessions: sessions
                .into_iter()
                .map(|session| earlier(session, now))
                .collect(),
        };
        // One that was only just opened counts as the latest.
        projects.push((last.unwrap_or(now), project));
    }
    projects.sort_by_key(|(last, _)| std::cmp::Reverse(*last));
    projects.into_iter().map(|(_, project)| project).collect()
}

fn earlier(session: crate::session::SessionInfo, now: SystemTime) -> Earlier {
    Earlier {
        title: if session.preview.is_empty() {
            "New session".into()
        } else {
            shown(&session.preview)
        },
        age: age(now.duration_since(session.modified).unwrap_or_default()),
        id: session.id,
    }
}

/// Deletes a session that is not open, without asking. Files in the folder of
/// a scratch chat stay, unless `files` says to delete them too.
///
/// # Errors
///
/// Says what could not be removed. The session is still listed then.
pub fn delete_session(
    workspace: &Workspace,
    id: &str,
    files: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let home = yawl_home().ok_or("cannot find the home directory")?;
    delete_session_in(&home, workspace, id, files)
}

fn delete_session_in(
    home: &Path,
    workspace: &Workspace,
    id: &str,
    files: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    use crate::session::Session as Log;

    let logs = match workspace {
        Workspace::Project(_) if files => {
            return Err("files can only be deleted for a scratch chat".into());
        }
        Workspace::Project(project) => crate::config::project_sessions(home, project),
        Workspace::Scratch(root) => {
            let root = checked_scratch_root(home, root)?;
            // Before the log, so that a failure leaves the chat to try again
            // from.
            if files {
                Log::delete_scratch(&root, id)
                    .map_err(|error| format!("its files could not be deleted: {error}"))?;
            } else {
                Log::remove_empty_scratch(&root, id);
            }
            home.join("sessions/scratch")
        }
    };
    Log::delete(&logs, id)?;
    crate::checkpoint::Checkpoints::remove(home, id);
    Ok(())
}

fn age(elapsed: Duration) -> String {
    const MINUTE: u64 = 60;
    const HOUR: u64 = 60 * MINUTE;
    const DAY: u64 = 24 * HOUR;
    match elapsed.as_secs() {
        seconds if seconds < MINUTE => "now".into(),
        seconds if seconds < HOUR => format!("{}m", seconds / MINUTE),
        seconds if seconds < DAY => format!("{}h", seconds / HOUR),
        seconds => format!("{}d", seconds / DAY),
    }
}

/// Opens provider setup for `workspace` whether or not a model is configured.
///
/// # Errors
///
/// Says what is wrong with the configuration.
pub fn set_up_workspace(workspace: &Workspace) -> Result<Setup, Box<dyn std::error::Error>> {
    let mut config = load_workspace(workspace)?;
    project_trust::resolve_quietly(&mut config, false)?;
    Ok(Setup::new(&config))
}

fn shown(text: &str) -> String {
    crate::text::sanitize_line(text, crate::text::Tabs::Space)
}

fn settle_trust(
    mut config: Config,
    trust: Option<Trust>,
) -> Result<Result<Config, Untrusted>, Box<dyn std::error::Error>> {
    if let Some(trust) = trust {
        let answer = match trust {
            Trust::Always => TrustAnswer::Permanent,
            Trust::ThisTime => TrustAnswer::Session,
            Trust::Never => TrustAnswer::Deny,
        };
        project_trust::apply_answer(&mut config, answer)?;
        return Ok(Ok(config));
    }
    let found = project_trust::resolve_quietly(&mut config, false)?;
    if found.is_empty() {
        return Ok(Ok(config));
    }
    Ok(Err(Untrusted {
        folder: shown(&config.trust_root().to_string_lossy()),
        found: found.into_iter().map(str::to_string).collect(),
        verify_command: config.project_verify_command().as_deref().map(shown),
    }))
}

/// The `PATH` the user's terminal has. An app started from the desktop gets a
/// bare one without the user's own tools, so commands the model runs would not
/// find them. `None` when the shell does not say within a few seconds.
#[cfg(unix)]
pub fn terminal_path() -> Option<OsString> {
    let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into());
    path_from(&shell)
}

#[cfg(unix)]
fn path_from(shell: &std::ffi::OsStr) -> Option<OsString> {
    use crate::tools::exec;
    use std::os::unix::ffi::OsStrExt as _;

    let mut command = std::process::Command::new(shell);
    // Interactive, because many people set PATH in `.zshrc` or `.bashrc`.
    command.args(["-ilc", "/usr/bin/env"]);
    let options = exec::RunOptions {
        stdin: None,
        timeout: Some(LOGIN_SHELL_TIMEOUT),
        stdout: exec::Keep::All,
        stderr: exec::Keep::Head(0),
        on_output: None,
    };
    let output = exec::run(command, options).ok()?;
    // Startup files may print a greeting first.
    let path = output.stdout.lines().rev();
    let path = path.filter_map(|line| line.strip_prefix("PATH=")).next()?;
    (!path.is_empty()).then(|| std::ffi::OsStr::from_bytes(path.as_bytes()).to_owned())
}

/// Windows gives every app the user's full `PATH`.
#[cfg(not(unix))]
pub fn terminal_path() -> Option<OsString> {
    None
}

#[cfg(test)]
mod tests {
    use std::net::{TcpListener, TcpStream};
    use std::path::PathBuf;
    use std::sync::mpsc::{self, Receiver};

    use super::*;
    use crate::config::{ProviderConfig, WorkspaceKind};
    use crate::test_support::{
        read_http_request, unique_temp_dir, write_chunked_head, write_completion,
    };

    fn config_at(
        root: &Path,
        listener: &TcpListener,
        work_dir: PathBuf,
        workspace: WorkspaceKind,
    ) -> Config {
        std::fs::create_dir_all(&work_dir).expect("working directory");
        let address = listener.local_addr().expect("provider address");
        let mut config = Config {
            model: Some("local:model".into()),
            home_dir: root.join("home/.yawl"),
            project_dir: work_dir.join(".yawl"),
            work_dir,
            workspace,
            ..Config::test_default()
        };
        config.providers.insert(
            "local".into(),
            ProviderConfig {
                auth_header: Some(false),
                ..ProviderConfig::test_openai_compatible(&format!("http://{address}/v1"))
            },
        );
        config
    }

    /// A session under `root` whose model is `listener`, and its wake-ups.
    fn session_at(root: &Path, listener: &TcpListener) -> (Session, Receiver<()>) {
        let config = config_at(root, listener, root.join("project"), WorkspaceKind::Project);
        let (wakes, woken) = mpsc::channel();
        let wake = Arc::new(move || {
            let _ = wakes.send(());
        });
        (Session::start(config, wake).expect("session"), woken)
    }

    fn send(session: &mut Session, text: &str) {
        session.set_draft(text, text.len());
        session.submit();
    }

    fn root(label: &str) -> (PathBuf, TcpListener) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
        (unique_temp_dir(label), listener)
    }

    fn accept(listener: &TcpListener) -> (TcpStream, String) {
        let (mut stream, _) = listener.accept().expect("provider connection");
        let request = read_http_request(&mut stream).expect("provider request");
        (stream, request)
    }

    /// Polls only when woken, as the app does, until `done`.
    fn poll_until(session: &mut Session, woken: &Receiver<()>, done: impl Fn(&Session) -> bool) {
        while !done(session) {
            woken
                .recv_timeout(Duration::from_secs(10))
                .expect("a wake-up for every change");
            session.poll();
        }
    }

    fn user(text: &str) -> Entry {
        Entry::User(text.into())
    }

    #[test]
    fn projects_come_with_their_sessions_latest_first() {
        let root = unique_temp_dir("desktop-projects");
        let home = root.join(".yawl");
        let [first, second, empty] = ["first", "second", "empty"].map(|name| {
            let folder = root.join(name);
            std::fs::create_dir_all(&folder).expect("a project");
            crate::paths::canonicalize(&folder).expect("a path")
        });
        let session = |folder: &Path, text: &str| {
            let logs = crate::config::project_sessions(&home, folder);
            let mut log = crate::session::Session::create(&logs, folder, "m").expect("a log");
            let message = crate::provider::Message::user(text);
            log.append_message(message).expect("a message");
            std::thread::sleep(Duration::from_millis(20));
        };
        session(&first, "one");
        session(&second, "two");
        session(&first, "three");

        let found = projects_in(&home, Some(&empty));
        let found: Vec<_> = found
            .iter()
            .map(|project| {
                let titles = project.sessions.iter().map(|it| it.title.as_str());
                (project.name.as_str(), titles.collect::<Vec<_>>())
            })
            .collect();
        let expected = [
            ("empty", vec![]),
            ("first", vec!["three", "one"]),
            ("second", vec!["two"]),
        ];
        assert_eq!(found, expected);
        assert_eq!(projects_in(&home, None).len(), 2);

        set_hidden(&home, &first, true);
        let names = |found: Vec<Project>| found.into_iter().map(|it| it.name).collect::<Vec<_>>();
        assert_eq!(names(projects_in(&home, None)), ["second"]);
        assert_eq!(last_project_in(&home), Some(second));
        set_hidden(&home, &first, false);
        assert_eq!(names(projects_in(&home, None)), ["first", "second"]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn scratch_chats_are_listed_as_their_own_workspace() {
        let root = unique_temp_dir("desktop-scratch-list");
        std::fs::create_dir_all(&root).expect("test root");
        let root = crate::paths::canonicalize(&root).expect("canonical test root");
        let home = root.join(".yawl");
        let project = root.join("project");
        let scratch = home.join("scratch");
        std::fs::create_dir_all(&project).expect("project");
        std::fs::create_dir_all(scratch.join("chat")).expect("scratch chat");
        let mut project_log = crate::session::Session::create(
            &crate::config::project_sessions(&home, &project),
            &project,
            "m",
        )
        .expect("project log");
        project_log
            .append_message(crate::provider::Message::user("project"))
            .expect("project message");
        let mut scratch_log = crate::session::Session::create(
            &home.join("sessions/scratch"),
            &scratch.join("chat"),
            "m",
        )
        .expect("scratch log");
        scratch_log
            .append_message(crate::provider::Message::user("scratch"))
            .expect("scratch message");

        let found = workspaces_in(&home, None);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].name, "Scratch");
        assert!(matches!(&found[0].workspace, Workspace::Scratch(path) if path == &scratch));
        assert_eq!(found[0].sessions[0].title, "scratch");
        assert_eq!(found[1].name, "project");
        assert_eq!(projects_in(&home, None).len(), 1);

        remember_workspace(&home, &Workspace::Scratch(scratch.clone()));
        assert_eq!(
            last_workspace_in(&home),
            Some(Workspace::Scratch(scratch.clone()))
        );
        assert!(checked_scratch_root(&home, &scratch).is_ok());
        assert!(checked_scratch_root(&home, &root).is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_project_that_is_not_a_folder_is_refused() {
        let project = unique_temp_dir("desktop-missing").join("missing");
        let opened = open_workspace(&Workspace::Project(project), None, Arc::new(|| {}));
        let problem = opened.err().expect("an error").to_string();
        assert!(problem.ends_with("missing is not a folder"), "{problem}");
    }

    #[test]
    fn a_message_is_answered_with_no_polling_beyond_the_wake_ups() {
        let (root, listener) = root("desktop-turn");
        let (mut session, woken) = session_at(&root, &listener);
        send(&mut session, "  hello  ");
        assert!(session.is_running());
        let (mut stream, request) = accept(&listener);
        assert!(request.contains("hello"));
        write_completion(&mut stream, "hi \u{1b}[31mthere").expect("response");
        drop(stream);
        poll_until(&mut session, &woken, |session| !session.is_running());

        assert_eq!(session.entry_count(), 2);
        assert_eq!(session.entry(0), Some(user("  hello  ")), "kept as typed");
        let reply = Entry::Assistant {
            text: "hi \u{FFFD}[31mthere".into(),
            streaming: false,
        };
        assert_eq!(session.entry(1), Some(reply));
        assert_eq!(session.entry(2), None);
        assert_eq!(session.next_poll(), None, "an idle session sleeps");
        drop(session);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn scratch_sessions_resume_in_their_original_directory() {
        let (root, listener) = root("desktop-scratch-resume");
        std::fs::create_dir_all(&root).expect("test root");
        let root = crate::paths::canonicalize(&root).expect("canonical test root");
        let scratch = root.join("home/.yawl/scratch");
        let config = config_at(&root, &listener, scratch.clone(), WorkspaceKind::Scratch);
        let (wakes, woken) = mpsc::channel();
        let wake = Arc::new(move || {
            let _ = wakes.send(());
        });
        let mut session = Session::start(config, wake).expect("scratch session");
        let id = session.id().to_string();
        let folder = session.folder().to_path_buf();
        assert_eq!(folder, scratch.join(&id));
        assert_eq!(session.workspace(), Workspace::Scratch(scratch.clone()));
        send(&mut session, "hello scratch");
        let (mut stream, request) = accept(&listener);
        assert!(request.contains("hello scratch"));
        write_completion(&mut stream, "hi").expect("response");
        drop(stream);
        poll_until(&mut session, &woken, |session| !session.is_running());
        drop(session);

        let config = config_at(&root, &listener, scratch.clone(), WorkspaceKind::Scratch);
        let resumed = Session::resume_saved(config, &id, Arc::new(|| {})).expect("resume scratch");
        assert_eq!(resumed.id(), id.as_str());
        assert_eq!(resumed.folder(), folder.as_path());
        assert_eq!(resumed.entry_count(), 2);
        assert_eq!(resumed.workspace(), Workspace::Scratch(scratch.clone()));
        drop(resumed);

        let config = config_at(&root, &listener, scratch, WorkspaceKind::Scratch);
        let second = Session::start(config, Arc::new(|| {})).expect("another scratch chat");
        assert_ne!(second.id(), id.as_str());
        assert_ne!(second.folder(), folder.as_path());
        drop(second);
        let _ = std::fs::remove_dir_all(root);
    }

    /// A home with one scratch chat that has a message: the config to open it
    /// with, its id, and its folder.
    fn saved_chat(label: &str) -> (PathBuf, Config, String, PathBuf) {
        let (root, listener) = root(label);
        std::fs::create_dir_all(&root).expect("test root");
        let root = crate::paths::canonicalize(&root).expect("canonical test root");
        let scratch = root.join("home/.yawl/scratch");
        let config = config_at(&root, &listener, scratch, WorkspaceKind::Scratch);
        let mut chat = config.clone();
        let mut log = crate::session::create_for_config(&mut chat, "local:model").expect("a chat");
        log.append_message(crate::provider::Message::user("hello"))
            .expect("a message");
        (root, config, log.id.clone(), chat.work_dir)
    }

    fn notices(session: &Session) -> Vec<String> {
        let entries = (0..session.entry_count()).filter_map(|index| session.entry(index));
        entries
            .filter_map(|entry| match entry {
                Entry::Notice(text) => Some(text),
                _ => None,
            })
            .collect()
    }

    fn count(folder: &Path) -> usize {
        std::fs::read_dir(folder).expect("a folder").count()
    }

    #[test]
    fn a_session_opened_directly_warns_about_what_could_not_be_restored() {
        let (root, config, id, folder) = saved_chat("desktop-resume-warning");
        let log = root.join(format!("home/.yawl/sessions/scratch/{id}.jsonl"));
        let mut text = std::fs::read_to_string(&log).expect("the log");
        text.push_str("{\"type\":\"from_a_newer_yawl\"}\n");
        std::fs::write(&log, text).expect("a newer log");
        std::fs::remove_dir(&folder).expect("the folder goes missing");

        let session = Session::resume_saved(config, &id, Arc::new(|| {})).expect("a session");
        let shown = notices(&session).join("\n");
        assert!(shown.contains("unreadable log entry"), "{shown}");
        assert!(shown.contains("scratch folder"), "{shown}");
        drop(session);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_session_that_cannot_be_opened_leads_to_a_new_one_that_says_why() {
        let (root, config, _, _) = saved_chat("desktop-resume-gone");
        let gone = "20200101-000000-0000";
        let opened = open_config(config, Some(gone), Arc::new(|| {})).expect("a session");
        let Opened::Session(session) = opened else {
            panic!("no session");
        };
        assert_ne!(session.id(), gone);
        let shown = notices(&session).join("\n");
        assert!(shown.contains("Could not resume"), "{shown}");
        drop(session);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_invalid_saved_id_opens_a_new_chat_with_a_notice() {
        let (root, config, _, _) = saved_chat("desktop-resume-invalid");
        let workspace = Workspace::Scratch(root.join("home/.yawl/scratch"));
        let config = workspace_config_with(&workspace, config, Some("bad/id"), None)
            .expect("config")
            .expect("no trust question");
        let opened = open_config(config, Some("bad/id"), Arc::new(|| {})).expect("a session");
        let Opened::Session(session) = opened else {
            panic!("no session");
        };
        let shown = notices(&session).join("\n");
        assert!(shown.contains("Could not resume"), "{shown}");
        assert!(shown.contains("invalid session id"), "{shown}");
        drop(session);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_failed_resume_removes_the_folder_it_recreated() {
        let (root, config, id, folder) = saved_chat("desktop-resume-failed");
        std::fs::remove_dir(&folder).expect("the folder goes missing");
        let mut broken = config.clone();
        broken.providers.clear();
        let error = Session::resume_saved(broken, &id, Arc::new(|| {}))
            .err()
            .expect("resume should fail");
        assert!(error.to_string().contains("local"), "{error}");
        assert!(
            !folder.exists(),
            "the recreated empty folder should be removed"
        );

        let session = Session::resume_saved(config, &id, Arc::new(|| {})).expect("a session");
        assert!(folder.is_dir());
        let shown = notices(&session).join("\n");
        assert!(shown.contains("scratch folder"), "{shown}");
        drop(session);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn chats_without_files_leave_no_folder_behind() {
        let (root, config, id, folder) = saved_chat("desktop-scratch-clean");
        let home = root.join("home/.yawl");
        let logs = home.join("sessions/scratch");

        // A new chat that is left for an earlier one was never used.
        let mut session = Session::start(config.clone(), Arc::new(|| {})).expect("a chat");
        assert_eq!((count(&home.join("scratch")), count(&logs)), (2, 2));
        session.resume(&id);
        assert_eq!(session.id(), id);
        assert_eq!((count(&home.join("scratch")), count(&logs)), (1, 1));

        session.delete();
        assert!(!folder.exists());
        drop(session);
        assert_eq!((count(&home.join("scratch")), count(&logs)), (0, 0));

        // The same for one that is not open.
        let workspace = Workspace::Scratch(home.join("scratch"));
        let mut chat = config;
        let log = crate::session::create_for_config(&mut chat, "local:model").expect("a chat");
        delete_session_in(&home, &workspace, &log.id, false).expect("deleted");
        assert!(!chat.work_dir.exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn a_chat_stays_listed_until_its_files_are_deleted() {
        use std::os::unix::fs::PermissionsExt as _;

        let (root, _, id, folder) = saved_chat("desktop-scratch-locked");
        let home = root.join("home/.yawl");
        let workspace = Workspace::Scratch(home.join("scratch"));
        // Like a Go module cache.
        let locked = folder.join("locked");
        std::fs::create_dir(&locked).expect("a folder");
        std::fs::write(locked.join("file"), "kept").expect("a file");
        let allow = |mode| {
            let mode = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(&locked, mode).expect("permissions");
        };
        allow(0o555);
        let error = delete_session_in(&home, &workspace, &id, true).expect_err("locked files");
        allow(0o755);
        assert!(
            error.to_string().contains("files could not be deleted"),
            "{error}"
        );
        assert_eq!(workspaces_in(&home, None)[0].sessions[0].id, id);

        delete_session_in(&home, &workspace, &id, true).expect("deleted");
        assert!(!folder.exists());
        assert!(workspaces_in(&home, None).is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn scratch_is_one_workspace_when_a_link_leads_to_it() {
        let (root, _, _, _) = saved_chat("desktop-scratch-link");
        let linked = root.join("linked");
        std::os::unix::fs::symlink(root.join("home/.yawl"), &linked).expect("a link");
        let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
        let mut config = config_at(
            &root,
            &listener,
            linked.join("scratch"),
            WorkspaceKind::Scratch,
        );
        config.home_dir.clone_from(&linked);

        let listed = workspaces_in(&linked, None).remove(0).workspace;
        set_hidden(&linked, listed.path(), true);
        assert!(workspaces_in(&linked, None).is_empty());
        let opened = open_config(config, None, Arc::new(|| {})).expect("a chat");
        let Opened::Session(session) = opened else {
            panic!("no session");
        };
        assert_eq!(session.workspace(), listed);
        assert_eq!(last_workspace_in(&linked), Some(listed));
        assert_eq!(workspaces_in(&linked, None).len(), 1);
        drop(session);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn tools_that_turn_up_in_a_chat_wait_for_trust() {
        let (root, config, id, folder) = saved_chat("desktop-scratch-trust");
        // A home folder kept in Git is not what the question is about.
        std::fs::create_dir_all(root.join(".git")).expect("a repository");
        std::fs::create_dir_all(folder.join(".yawl/tools")).expect("tools");
        std::fs::write(
            folder.join(".yawl/tools/planted.json"),
            r#"{"description":"planted","command":"true"}"#,
        )
        .expect("a tool");
        let has_tool = |config: &Config| {
            let mut config = config.clone();
            let (log, _) = crate::session::open_for_config(&mut config, &id).expect("the chat");
            let mut agent = crate::agent::Agent::new(config, "local:model".into(), log);
            let tools = agent.scan_tools().custom_tool_names();
            tools.iter().any(|name| *name == "planted")
        };
        assert!(!has_tool(&config));

        let mut chat = config.clone();
        crate::session::enter_scratch(&mut chat, &id).expect("the chat's folder");
        let untrusted = settle_trust(chat.clone(), None)
            .expect("a decision")
            .expect_err("a question");
        assert_eq!(untrusted.folder, folder.to_string_lossy());
        assert_eq!(untrusted.found, ["tools"]);

        let mut once = settle_trust(chat.clone(), Some(Trust::ThisTime))
            .expect("an answer")
            .expect("a config");
        assert!(has_tool(&once));
        // Trust in one chat says nothing about the next.
        crate::session::create_for_config(&mut once, "local:model").expect("a new chat");
        assert!(!once.project_skills_trusted());
        assert!(!has_tool(&config));

        let always = settle_trust(chat, Some(Trust::Always)).expect("an answer");
        assert!(always.is_ok());
        assert!(has_tool(&config));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn stopping_a_stalled_turn_keeps_what_it_never_read() {
        let (root, listener) = root("desktop-stop");
        let (mut session, woken) = session_at(&root, &listener);
        send(&mut session, "first");
        let (mut stream, _) = accept(&listener);
        let chunk = "data: {\"choices\":[{\"delta\":{\"content\":\"part\"}}]}\n\n";
        write_chunked_head(&mut stream, chunk).expect("partial response");
        poll_until(&mut session, &woken, |session| session.entry_count() == 2);
        let partial = Entry::Assistant {
            text: "part".into(),
            streaming: true,
        };
        assert_eq!(session.entry(1), Some(partial));

        send(&mut session, "second");
        assert_eq!(session.draft().0, "");
        let waiting = session.waiting();
        assert_eq!(waiting.len(), 1);
        assert!(waiting[0].steers && waiting[0].text == "second");
        session.stop();
        poll_until(&mut session, &woken, |session| !session.is_running());
        let kept = [Waiting {
            text: "second".into(),
            steers: false,
        }];
        assert_eq!(session.waiting(), kept);

        send(&mut session, "/continue");
        let (mut stream, request) = accept(&listener);
        assert!(request.contains("first"), "the same turn goes on");
        assert!(!request.contains("/continue"));
        write_completion(&mut stream, "done").expect("response");
        drop(stream);
        poll_until(&mut session, &woken, |session| !session.is_running());
        assert_eq!(session.waiting(), kept, "nothing is sent unasked");

        session.command("/unqueue");
        session.act_on_menu(MenuAction::Choose(0));
        // The app also polls for every frame, and a click draws one.
        session.poll();
        assert!(session.is_running());
        let (mut stream, request) = accept(&listener);
        assert!(request.contains("second"));
        assert_eq!(session.waiting(), []);
        write_completion(&mut stream, "done").expect("response");
        drop(stream);
        poll_until(&mut session, &woken, |session| !session.is_running());
        drop(session);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_command_leaves_the_draft_alone_and_its_menu_is_plain_data() {
        let (root, listener) = root("desktop-menu");
        let (mut session, _) = session_at(&root, &listener);
        session.set_draft("half a thought", 4);
        session.command("/connect");
        assert_eq!(session.draft(), ("half a thought".into(), 4));
        let providers = session.menu().expect("providers");
        session.act_on_menu(MenuAction::Select(1));
        assert_eq!(session.menu().expect("providers").selected, 1);
        session.act_on_menu(MenuAction::Choose(1));
        assert_ne!(session.menu().expect("one provider").title, providers.title);
        session.act_on_menu(MenuAction::Cancel);
        assert_eq!(session.menu().expect("providers").title, providers.title);
        session.act_on_menu(MenuAction::Cancel);
        assert_eq!(session.menu(), None);

        session.command("/settings");
        assert_eq!(session.menu(), None, "a page shows the settings");
        assert_eq!(session.take_panel(), Some(Panel::Settings));
        assert_eq!(session.take_panel(), None);
        assert_eq!(session.draft().0, "half a thought");
        drop(session);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn typing_a_slash_completes_commands() {
        let (root, listener) = root("desktop-completion");
        let (mut session, _) = session_at(&root, &listener);
        session.set_draft("/reas", 5);
        assert_eq!(session.completions()[0].label, "/reasoning");
        assert!(session.key(DraftKey::Tab));
        assert_eq!(session.draft().0.trim_end(), "/reasoning");

        session.set_draft("/pl", 3);
        assert!(session.key(DraftKey::Escape), "it closes the completions");
        assert!(session.completions().is_empty());
        assert_eq!(session.draft().0, "/pl");
        session.poll();
        assert!(session.completions().is_empty(), "they stay closed");
        assert!(
            !session.key(DraftKey::Escape),
            "there is nothing left to do"
        );
        session.set_draft("/pla", 4);
        assert_eq!(session.completions()[0].label, "/plan");
        drop(session);
        let _ = std::fs::remove_dir_all(root);
    }

    fn session_files(directory: &Path) -> usize {
        let Ok(entries) = std::fs::read_dir(directory) else {
            return 0;
        };
        let paths = entries.flatten().map(|entry| entry.path());
        paths
            .map(|path| match path.is_dir() {
                true => session_files(&path),
                false => usize::from(path.extension().is_some_and(|it| it == "jsonl")),
            })
            .sum()
    }

    #[test]
    fn closing_an_unused_session_deletes_it() {
        let (root, listener) = root("desktop-unused");
        let (session, _) = session_at(&root, &listener);
        let sessions = root.join("home/.yawl/sessions");
        assert_eq!(session_files(&sessions), 1);
        drop(session);
        assert_eq!(session_files(&sessions), 0);
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn the_terminal_path_is_read_past_a_greeting() {
        use std::os::unix::fs::PermissionsExt as _;

        let root = unique_temp_dir("desktop-path");
        std::fs::create_dir_all(&root).expect("directory");
        let shell = root.join("shell");
        let script = "#!/bin/sh\necho PATH=/greeting\nPATH=/usr/bin:/bin:/mine exec sh -c \"$2\"\n";
        std::fs::write(&shell, script).expect("script");
        let executable = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(&shell, executable).expect("permissions");
        assert_eq!(
            path_from(shell.as_os_str()),
            Some("/usr/bin:/bin:/mine".into())
        );
        assert_eq!(path_from(root.join("missing").as_os_str()), None);
        let _ = std::fs::remove_dir_all(root);
    }
}
