//! One headless browser process and its DevTools connection.
//!
//! Chromium speaks the DevTools protocol over two inherited pipes as JSON
//! messages that end in a NUL byte, so there is no port for another program
//! to find and no WebSocket to implement. The browser exits when its pipes
//! close, so it cannot outlive Yawl.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};

use crate::background::Group;

/// Longest wait before cancellation is checked again.
const POLL: Duration = Duration::from_millis(50);
const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;
/// What is kept of the log, for errors and for the rest.
const MAX_LOG_BYTES: usize = 2 * 1024 * 1024;
/// Entries beyond that in one call before the browser is closed. A worker that
/// logs without end fills gigabytes inside Chromium within seconds, and unlike
/// the page it goes on between two calls.
const MAX_DROPPED: usize = 100_000;
const MAX_STDERR_CHARS: usize = 1_000;
const ABANDONED_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// Some switches only matter to a full Chrome, which would otherwise update
/// components, sync, and ask for the keychain. The headless shell ignores them.
const SWITCHES: &[&str] = &[
    "--headless",
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-background-networking",
    "--disable-component-update",
    "--disable-sync",
    "--use-mock-keychain",
    "--password-store=basic",
    "--hide-scrollbars",
    "--mute-audio",
    // Scroll at once, so the next step sees where the page ends up.
    "--disable-smooth-scrolling",
    // WebGL is off without these. The second draws it in software on machines
    // without a usable GPU, several times slower.
    "--enable-gpu",
    "--enable-unsafe-swiftshader",
];

pub(super) struct Connection {
    commands: Box<dyn Write + Send>,
    messages: Receiver<Vec<u8>>,
    log: Arc<Mutex<Pending>>,
    next_id: u64,
    deadline: Instant,
    process: Arc<Mutex<Process>>,
}

impl Connection {
    /// Starts `browser` with an empty temporary profile. No wait on this
    /// connection passes `deadline`.
    pub(super) fn start(browser: &Path, deadline: Instant) -> Result<Self, String> {
        let failed = |error: io::Error| format!("could not start {}: {error}", browser.display());
        let profile = Profile::create().map_err(failed)?;
        let stderr = File::create(profile.stderr()).map_err(failed)?;
        let mut data_dir = std::ffi::OsString::from("--user-data-dir=");
        data_dir.push(&profile.0);
        let mut command = browser_command(browser).map_err(failed)?;
        command.args(SWITCHES).arg(data_dir).stderr(stderr);
        let spawned = spawn(&mut command).map_err(failed)?;
        let (sender, messages) = channel();
        let log = Arc::new(Mutex::new(Pending::default()));
        let replies = BufReader::with_capacity(64 * 1024, spawned.replies);
        let process = Arc::new(Mutex::new(Process {
            child: spawned.child,
            group: spawned.group,
            profile,
            closed: None,
        }));
        let (pending, running) = (log.clone(), Arc::downgrade(&process));
        std::thread::spawn(move || {
            let overflowed = read_messages(replies, &sender, &pending);
            if overflowed && let Some(process) = running.upgrade() {
                lock(&process).close("a script of the page logs without end, so the browser was closed; fix that and open the page again");
            }
        });
        Ok(Self {
            commands: spawned.commands,
            messages,
            log,
            next_id: 0,
            deadline,
            process,
        })
    }

    /// Sends a command to `session`, or to the browser itself, and returns
    /// the id its reply will carry.
    pub(super) fn send(
        &mut self,
        session: Option<&str>,
        method: &str,
        params: Value,
    ) -> Result<u64, String> {
        self.next_id += 1;
        let mut message = json!({"id": self.next_id, "method": method, "params": params});
        if let Some(session) = session {
            message["sessionId"] = session.into();
        }
        let mut bytes = message.to_string().into_bytes();
        bytes.push(0);
        self.commands
            .write_all(&bytes)
            .and_then(|()| self.commands.flush())
            .map_err(|_| lock(&self.process).exit_report())?;
        Ok(self.next_id)
    }

    /// The next message other than log entries, or `None` when none arrives
    /// before `until` or the connection's deadline.
    pub(super) fn next(&mut self, until: Instant) -> Result<Option<Value>, String> {
        let until = until.min(self.deadline);
        loop {
            if crate::cancellation::interrupted() {
                return Err("interrupted by user".into());
            }
            // Checked first, because messages may never stop coming.
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            match self.messages.recv_timeout(left.min(POLL)) {
                Ok(message) => {
                    return parse(message)
                        .map(Some)
                        .map_err(|error| format!("the browser sent invalid JSON: {error}"));
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(lock(&self.process).exit_report());
                }
            }
        }
    }

    pub(super) fn set_deadline(&mut self, deadline: Instant) {
        self.deadline = deadline;
    }

    pub(super) fn expired(&self) -> bool {
        Instant::now() >= self.deadline
    }

    /// The log entries since the last time, and how many more there were.
    pub(super) fn take_log(&self) -> (Vec<Value>, usize) {
        let pending = std::mem::take(&mut *lock(&self.log));
        let entries = pending.entries.into_iter().filter_map(|e| parse(e).ok());
        (entries.collect(), pending.dropped)
    }
}

/// Log entries, kept apart from the other messages so that any number of them
/// delays no reply.
#[derive(Default)]
struct Pending {
    entries: Vec<Vec<u8>>,
    /// Their size, for errors and for the rest.
    bytes: [usize; 2],
    dropped: usize,
}

impl Pending {
    /// Keeps `message` if it is a log entry, and returns it otherwise. One that
    /// says where the page went is both, so the log knows what came after it.
    fn take(&mut self, message: Vec<u8>) -> Option<Vec<u8>> {
        const CONSOLE: &[u8] = br#"{"method":"Runtime.consoleAPICalled","params":{"type":""#;
        const OTHERS: [&[u8]; 2] = [
            br#"{"method":"Runtime.exceptionThrown""#,
            br#"{"method":"Log.entryAdded""#,
        ];
        if message.starts_with(br#"{"method":"Page.frameNavigated""#) {
            self.entries.push(message.clone());
            return Some(message);
        }
        let console = message.strip_prefix(CONSOLE);
        if console.is_none() && !OTHERS.iter().any(|start| message.starts_with(start)) {
            return Some(message);
        }
        let is_error = console.is_none_or(|kind| kind.starts_with(b"error"));
        let bytes = &mut self.bytes[usize::from(is_error)];
        if *bytes > MAX_LOG_BYTES {
            self.dropped += 1;
        } else {
            *bytes += message.len();
            self.entries.push(message);
        }
        None
    }
}

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Reads a message. Scripts can split an emoji into halves, which JavaScript
/// may keep in a string and Rust may not.
fn parse(mut message: Vec<u8>) -> serde_json::Result<Value> {
    serde_json::from_slice(&message).or_else(|_| {
        replace_half_characters(&mut message);
        serde_json::from_slice(&message)
    })
}

/// Puts the replacement character where one half of a surrogate pair, such as
/// `\ud83d`, stands alone.
fn replace_half_characters(json: &mut [u8]) {
    let unit = |json: &[u8], at: usize| {
        let digits = json.get(at..at + 6)?.strip_prefix(b"\\u")?;
        u16::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()
    };
    let mut at = 0;
    while at < json.len() {
        at += match unit(json, at) {
            Some(0xD800..0xDC00) if matches!(unit(json, at + 6), Some(0xDC00..0xE000)) => 12,
            Some(0xD800..0xE000) => {
                json[at + 2..at + 6].copy_from_slice(b"fffd");
                6
            }
            // An escaped backslash may stand before a plain `u`.
            None if json[at] == b'\\' => 2,
            _ => 1,
        };
    }
}

/// The reply to give instead of one over the limit, whose `head` is left.
fn oversized_reply(head: &[u8]) -> Option<Vec<u8>> {
    let id = head.strip_prefix(br#"{"id":"#)?;
    let id = id.split(|byte| !byte.is_ascii_digit()).next()?;
    let id = std::str::from_utf8(id).ok()?;
    let reply = format!(r#"{{"id":{id},"error":{{"message":"the answer is larger than 64 MB"}}}}"#);
    Some(reply.into_bytes())
}

/// Forwards each NUL-terminated message until either side goes away, or until
/// the log overflows, which returns `true`.
fn read_messages(
    mut replies: impl BufRead,
    sender: &Sender<Vec<u8>>,
    log: &Mutex<Pending>,
) -> bool {
    loop {
        let mut message = Vec::new();
        let mut limited = replies.by_ref().take(MAX_MESSAGE_BYTES as u64);
        if limited.read_until(0, &mut message).is_err() {
            return false;
        }
        let mut message = match message.pop() {
            Some(0) => Some(message),
            // The rest of one over the limit is skipped.
            Some(_) if limited.limit() == 0 && replies.skip_until(0).is_ok() => {
                oversized_reply(&message)
            }
            _ => return false,
        };
        let mut pending = lock(log);
        message = message.and_then(|message| pending.take(message));
        let overflows = pending.dropped > MAX_DROPPED;
        drop(pending);
        if overflows || message.is_some_and(|message| sender.send(message).is_err()) {
            return overflows;
        }
    }
}

/// The running browser. Dropping it kills the whole process tree, which is
/// quicker than asking it to close and loses nothing: the profile goes too.
struct Process {
    child: Child,
    group: Group,
    profile: Profile,
    /// Why Yawl closed it, if it did.
    closed: Option<&'static str>,
}

impl Process {
    fn close(&mut self, why: &'static str) {
        if self.closed.is_none() {
            self.closed = Some(why);
            self.group.kill(&mut self.child);
        }
    }

    /// Why the browser is gone, in its own words when it left any.
    fn exit_report(&self) -> String {
        if let Some(why) = self.closed {
            return why.into();
        }
        let mut stderr = String::new();
        if let Ok(file) = File::open(self.profile.stderr()) {
            let _ = file.take(16 * 1024).read_to_string(&mut stderr);
        }
        let stderr = stderr.trim();
        if stderr.is_empty() {
            return "the browser exited unexpectedly".into();
        }
        let shown = stderr.chars().take(MAX_STDERR_CHARS).collect::<String>();
        let hint = if cfg!(target_os = "linux") && stderr.contains("sandbox") {
            "\nThis system does not allow Chromium's sandbox. Yawl's README explains the options under \"Headless browser\"."
        } else {
            ""
        };
        format!("the browser exited unexpectedly:\n{shown}{hint}")
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.close("the call is over");
    }
}

/// An empty, private browser profile, removed when dropped.
struct Profile(PathBuf);

impl Profile {
    const PREFIX: &str = "yawl-browser-";

    fn create() -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let now = SystemTime::now();
        let directory = std::env::temp_dir();
        Self::remove_abandoned(&directory, now);
        let started = now
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = directory.join(format!(
            "{}{}-{started}-{}",
            Self::PREFIX,
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        #[cfg_attr(windows, expect(unused_mut, reason = "only Unix sets a mode"))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&path)?;
        Ok(Self(path))
    }

    /// Removes the profiles a killed Yawl left in `directory`. No turn keeps a
    /// page for a day, so older ones are not in use.
    fn remove_abandoned(directory: &Path, now: SystemTime) {
        for entry in std::fs::read_dir(directory).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let numbers = name
                .to_str()
                .and_then(|name| name.strip_prefix(Self::PREFIX))
                .unwrap_or_default();
            let is_profile = numbers.split('-').count() == 3
                && numbers
                    .split('-')
                    .all(|number| number.parse::<u128>().is_ok());
            let is_old = || {
                let changed = entry.metadata().and_then(|metadata| metadata.modified());
                changed.is_ok_and(|changed| {
                    now.duration_since(changed)
                        .is_ok_and(|age| age > ABANDONED_AFTER)
                })
            };
            if is_profile && is_old() {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }

    fn stderr(&self) -> PathBuf {
        self.0.join("yawl-stderr.txt")
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        // Killed helper processes can hold or delete files for a moment longer,
        // and either can make this fail halfway.
        for _ in 0..20 {
            if std::fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

struct Spawned {
    child: Child,
    group: Group,
    commands: Box<dyn Write + Send>,
    replies: Box<dyn Read + Send>,
}

/// On Unix the browser reads commands from descriptor 3 and replies on 4. The
/// shell moves its standard streams there and then becomes the browser.
#[cfg(unix)]
fn browser_command(browser: &Path) -> io::Result<Command> {
    let mut command = crate::tools::exec::shell_command(
        r#"exec "$0" "$@" 3<&0 4>&1 </dev/null >/dev/null"#,
        // Every path the browser gets is absolute, so any directory does.
        Path::new("."),
        None,
    )?;
    command.arg(browser).arg("--remote-debugging-pipe");
    Ok(command)
}

#[cfg(unix)]
fn spawn(command: &mut Command) -> io::Result<Spawned> {
    use std::process::Stdio;

    command.stdin(Stdio::piped()).stdout(Stdio::piped());
    let (mut child, group) = Group::spawn(command)?;
    let (Some(commands), Some(replies)) = (child.stdin.take(), child.stdout.take()) else {
        group.kill(&mut child);
        return Err(io::Error::other("browser pipes were not created"));
    };
    Ok(Spawned {
        child,
        group,
        commands: Box::new(commands),
        replies: Box::new(replies),
    })
}

#[cfg(windows)]
fn browser_command(browser: &Path) -> io::Result<Command> {
    Ok(Command::new(browser))
}

/// On Windows the browser is told the numbers of two handles it inherits.
#[cfg(windows)]
fn spawn(command: &mut Command) -> io::Result<Spawned> {
    use std::os::windows::io::{AsHandle, AsRawHandle};
    use std::process::Stdio;

    let (browser_reads, commands) = io::pipe()?;
    let (replies, browser_writes) = io::pipe()?;
    let pipes = format!(
        "--remote-debugging-io-pipes={},{}",
        browser_reads.as_raw_handle() as usize,
        browser_writes.as_raw_handle() as usize
    );
    command
        .arg("--remote-debugging-pipe")
        .arg(pipes)
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    // The browser's ends close here when this returns, so its exit ends the
    // reply pipe.
    let inherited = [browser_reads.as_handle(), browser_writes.as_handle()];
    let (child, group) = Group::spawn_inheriting(command, &inherited)?;
    Ok(Spawned {
        child,
        group,
        commands: Box::new(commands),
        replies: Box::new(replies),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_split_at_nul_bytes_whatever_the_read_size() {
        for capacity in [1, 3, 64] {
            let (sender, messages) = channel();
            let input = b"{\"a\":1}\0{}\0unfinished".as_slice();
            let replies = BufReader::with_capacity(capacity, input);
            read_messages(replies, &sender, &Mutex::default());
            drop(sender);
            let received = messages.iter().collect::<Vec<_>>();
            assert_eq!(received, [b"{\"a\":1}".to_vec(), b"{}".to_vec()]);
        }
    }

    #[test]
    fn log_entries_are_kept_apart_and_bounded() {
        let entry = |start: &str| {
            let text = "x".repeat(MAX_LOG_BYTES / 2);
            format!("{{\"method\":\"{start},\"args\":\"{text}\"}}}}\0")
        };
        let line = entry("Runtime.consoleAPICalled\",\"params\":{\"type\":\"log\"");
        let error = entry("Runtime.exceptionThrown\",\"params\":{\"a\":1");
        let went = "{\"method\":\"Page.frameNavigated\"}";
        let input = format!("{}{{\"id\":1}}\0{went}\0{error}", line.repeat(5));
        let (sender, messages) = channel();
        let log = Mutex::default();
        read_messages(BufReader::new(input.as_bytes()), &sender, &log);
        drop(sender);
        let messages = messages.iter().collect::<Vec<_>>();
        assert_eq!(messages, [b"{\"id\":1}".as_slice(), went.as_bytes()]);
        // The lines before it leave room for the error.
        let log = log.into_inner().unwrap();
        assert_eq!((log.entries.len(), log.dropped), (4, 3));
        assert_eq!(log.entries[2], went.as_bytes());
        let last = parse(log.entries.last().unwrap().clone()).unwrap();
        assert_eq!(last["method"], "Runtime.exceptionThrown");
    }

    #[test]
    fn a_reply_over_the_limit_becomes_an_error() {
        let huge = "x".repeat(MAX_MESSAGE_BYTES);
        let input = format!("{{\"id\":7,\"result\":\"{huge}\"}}\0{{\"event\":\"{huge}\"}}\0");
        let (sender, messages) = channel();
        read_messages(BufReader::new(input.as_bytes()), &sender, &Mutex::default());
        drop(sender);
        let replies = messages.iter().collect::<Vec<_>>();
        let [reply] = replies.as_slice() else {
            panic!("{} replies", replies.len());
        };
        let reply = parse(reply.clone()).unwrap();
        assert_eq!(reply["id"], 7);
        assert!(reply["error"]["message"].is_string(), "{reply}");
    }

    #[test]
    fn half_characters_are_replaced_and_whole_ones_kept() {
        for (json, expected) in [
            (r#""\ud83d\udc4d""#, "\u{1f44d}"),
            (r#""a\ud83d b\udc4d""#, "a\u{fffd} b\u{fffd}"),
            (r#""\ud83d\ud83d\udc4d""#, "\u{fffd}\u{1f44d}"),
            (r#""\\ud83d \ud83d""#, "\\ud83d \u{fffd}"),
        ] {
            assert_eq!(parse(json.into()).unwrap(), expected, "{json}");
        }
        assert!(parse(b"{".to_vec()).is_err());
    }

    #[test]
    fn only_old_profiles_are_removed() {
        let root = crate::test_support::unique_temp_dir("profiles");
        let names = ["yawl-browser-1-2-0", "yawl-browser-run-1-2", "other-1-2-0"];
        for name in names {
            std::fs::create_dir_all(root.join(name).join("Default")).unwrap();
        }
        let left = || names.map(|name| root.join(name).exists());
        let now = SystemTime::now();
        Profile::remove_abandoned(&root, now);
        assert_eq!(left(), [true, true, true]);
        Profile::remove_abandoned(&root, now + 2 * ABANDONED_AFTER);
        assert_eq!(left(), [false, true, true]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    mod fake_browser {
        use std::os::unix::fs::PermissionsExt;

        use super::*;

        fn script(body: &str) -> (PathBuf, PathBuf) {
            let directory = crate::test_support::unique_temp_dir("fake-browser");
            std::fs::create_dir_all(&directory).unwrap();
            let path = directory.join("browser");
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            (directory, path)
        }

        fn soon() -> Instant {
            Instant::now() + Duration::from_secs(5)
        }

        #[test]
        fn messages_travel_over_descriptors_three_and_four() {
            // It echoes each command back, still ending in a NUL byte.
            let (directory, path) = script("exec cat <&3 >&4");
            let mut connection = Connection::start(&path, soon()).unwrap();
            let id = connection
                .send(Some("page"), "Page.enable", json!({"a": 1}))
                .unwrap();
            let echoed = connection.next(soon()).unwrap().unwrap();
            assert_eq!(
                echoed,
                json!({"id": id, "method": "Page.enable", "params": {"a": 1}, "sessionId": "page"})
            );
            let profile = lock(&connection.process).profile.0.clone();
            assert!(profile.is_dir());
            drop(connection);
            assert!(!profile.exists(), "the profile is removed");
            std::fs::remove_dir_all(directory).unwrap();
        }

        #[test]
        fn an_exit_reports_what_the_browser_printed() {
            let (directory, path) = script("echo 'missing libnss3.so' >&2; exit 1");
            let mut connection = Connection::start(&path, soon()).unwrap();
            let error = connection.next(soon()).unwrap_err();
            assert!(error.contains("missing libnss3.so"), "{error}");
            std::fs::remove_dir_all(directory).unwrap();
        }

        #[test]
        fn waits_end_at_the_deadline_and_on_cancellation() {
            let (directory, path) = script("exec sleep 30");
            let started = Instant::now();
            let mut connection =
                Connection::start(&path, started + Duration::from_millis(100)).unwrap();
            assert_eq!(connection.next(soon()), Ok(None));
            assert!(connection.expired());

            let mut connection = Connection::start(&path, soon()).unwrap();
            let token = crate::cancellation::CancellationToken::default();
            token.cancel();
            let error = crate::cancellation::scope(&token, || connection.next(soon())).unwrap_err();
            assert_eq!(error, "interrupted by user");
            drop(connection);
            assert!(started.elapsed() < Duration::from_secs(4));
            std::fs::remove_dir_all(directory).unwrap();
        }
    }
}
