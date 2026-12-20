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

pub use crate::tui::{Session, Setup};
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

/// Opens `project` with a new session. `wake` is called from other threads
/// whenever [`Session::poll`] has something to do.
///
/// # Errors
///
/// Says what is wrong with the configuration or the project folder.
pub fn open(
    project: &Path,
    trust: Option<Trust>,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> Result<Opened, Box<dyn std::error::Error>> {
    if !project.is_dir() {
        return Err(format!("{} is not a folder", shown(&project.to_string_lossy())).into());
    }
    let config = match trusted_config(project, trust)? {
        Ok(config) => config,
        Err(untrusted) => return Ok(Opened::Untrusted(untrusted)),
    };
    if config.model.is_none() {
        return Ok(Opened::Setup(Box::new(Setup::new(&config))));
    }
    let home = config.home_dir.clone();
    let folder = config.work_dir.to_str().map(str::to_string);
    let session = Session::start(config, wake)?;
    if let Some(folder) = folder {
        set_hidden(&home, Path::new(&folder), false);
        remember(&home, "project", folder.into());
    }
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
pub fn last_project() -> Option<PathBuf> {
    last_project_in(&yawl_home()?)
}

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

/// The projects the user closed in the sidebar.
pub fn collapsed_projects() -> HashSet<PathBuf> {
    yawl_home().map_or_else(HashSet::new, |home| remembered_projects(&home, COLLAPSED))
}

pub fn remember_collapsed(projects: &HashSet<PathBuf>) {
    if let Some(home) = yawl_home() {
        remember_projects(&home, COLLAPSED, projects);
    }
}

/// Keeps a project out of [`projects`] until it is opened again or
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
pub fn projects(open: Option<&Path>) -> Vec<Project> {
    yawl_home().map_or_else(Vec::new, |home| projects_in(&home, open))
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
        let name = path.file_name().unwrap_or(path.as_os_str());
        let folder = match home.parent().and_then(|user| path.strip_prefix(user).ok()) {
            Some(inside) => Path::new("~").join(inside),
            None => path.clone(),
        };
        let earlier = |session: crate::session::SessionInfo| Earlier {
            title: if session.preview.is_empty() {
                "New session".into()
            } else {
                shown(&session.preview)
            },
            age: age(now.duration_since(session.modified).unwrap_or_default()),
            id: session.id,
        };
        let project = Project {
            name: shown(&name.to_string_lossy()),
            folder: shown(&folder.to_string_lossy()),
            sessions: sessions.into_iter().map(earlier).collect(),
            path,
        };
        // One that was only just opened counts as the latest.
        projects.push((last.unwrap_or(now), project));
    }
    projects.sort_by_key(|(last, _)| std::cmp::Reverse(*last));
    projects.into_iter().map(|(_, project)| project).collect()
}

/// Deletes a session that is not open, without asking.
///
/// # Errors
///
/// Says why its log could not be removed.
pub fn delete_session(project: &Path, id: &str) -> Result<(), Box<dyn std::error::Error>> {
    let home = yawl_home().ok_or("cannot find the home directory")?;
    crate::session::Session::delete(&crate::config::project_sessions(&home, project), id)?;
    crate::checkpoint::Checkpoints::remove(&home, id);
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

/// Opens provider setup for `project` whether or not a model is configured.
///
/// # Errors
///
/// Says what is wrong with the configuration.
pub fn set_up(project: &Path) -> Result<Setup, Box<dyn std::error::Error>> {
    let mut config = Config::load_in(project)?;
    project_trust::resolve_quietly(&mut config, false)?;
    Ok(Setup::new(&config))
}

fn shown(text: &str) -> String {
    crate::text::sanitize_line(text, crate::text::Tabs::Space)
}

fn trusted_config(
    project: &Path,
    trust: Option<Trust>,
) -> Result<Result<Config, Untrusted>, Box<dyn std::error::Error>> {
    let mut config = Config::load_in(project)?;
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
        folder: shown(&crate::trust::project_root(&config.work_dir).to_string_lossy()),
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
    use crate::config::ProviderConfig;
    use crate::test_support::{
        read_http_request, unique_temp_dir, write_chunked_head, write_completion,
    };

    /// A session under `root` whose model is `listener`, and its wake-ups.
    fn session_at(root: &Path, listener: &TcpListener) -> (Session, Receiver<()>) {
        let work_dir = root.join("project");
        std::fs::create_dir_all(&work_dir).expect("project directory");
        let address = listener.local_addr().expect("provider address");
        let mut config = Config {
            model: Some("local:model".into()),
            home_dir: root.join("home/.yawl"),
            project_dir: work_dir.join(".yawl"),
            work_dir,
            ..Config::test_default()
        };
        config.providers.insert(
            "local".into(),
            ProviderConfig {
                auth_header: Some(false),
                ..ProviderConfig::test_openai_compatible(&format!("http://{address}/v1"))
            },
        );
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
    fn a_project_that_is_not_a_folder_is_refused() {
        let project = unique_temp_dir("desktop-missing").join("missing");
        let opened = open(&project, None, Arc::new(|| {}));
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
