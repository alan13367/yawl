//! What the desktop app in `desktop/` uses of Yawl: one live session as plain
//! data and a few actions, with none of the types behind it. It is the only
//! public module, so everything else stays free to change.

mod types;

use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;
#[cfg(unix)]
use std::time::Duration;

use crate::config::Config;
use crate::project_trust;
use crate::tui::TrustAnswer;

pub use crate::tui::{Session, Setup};
pub use types::*;

#[cfg(unix)]
const LOGIN_SHELL_TIMEOUT: Duration = Duration::from_secs(3);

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
    let config = match trusted_config(project, trust)? {
        Ok(config) => config,
        Err(untrusted) => return Ok(Opened::Untrusted(untrusted)),
    };
    if config.model.is_none() {
        return Ok(Opened::Setup(Box::new(Setup::new(&config))));
    }
    Ok(Opened::Session(Box::new(Session::start(config, wake)?)))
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
    let line = |text: &str| crate::text::sanitize_line(text, crate::text::Tabs::Space);
    Ok(Err(Untrusted {
        folder: line(&crate::trust::project_root(&config.work_dir).to_string_lossy()),
        found: found.into_iter().map(str::to_string).collect(),
        verify_command: config.project_verify_command().as_deref().map(line),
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
        assert_eq!(session.entry(0), Some(user("hello")));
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
    fn stopping_a_stalled_turn_hands_back_what_it_never_read() {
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
        assert_eq!(session.waiting(), []);
        assert_eq!(session.draft().0, "second", "what was not read comes back");

        send(&mut session, "/continue");
        let (mut stream, request) = accept(&listener);
        assert!(request.contains("first"), "the same turn goes on");
        assert!(!request.contains("/continue"));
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
        session.command("/settings");
        assert_eq!(session.draft(), ("half a thought".into(), 4));
        let menu = session.menu().expect("settings");
        assert_eq!(menu.title, "Settings");
        session.act_on_menu(MenuAction::Select(1));
        assert_eq!(session.menu().expect("settings").selected, 1);
        session.act_on_menu(MenuAction::Choose(1));
        assert_ne!(session.menu().expect("one category").title, "Settings");
        session.act_on_menu(MenuAction::Cancel);
        session.act_on_menu(MenuAction::Cancel);
        assert_eq!(session.menu(), None);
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
