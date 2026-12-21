//! Jobs on the worker thread. A job owns the [`Agent`] while it runs, so a
//! front end cannot reach the agent by construction: it works with the
//! handles and the config snapshot in [`RunningJob`], and gets the agent
//! back when the job settles.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::agent::{Agent, SteerInbox, TurnEvent, TurnRequest};
use crate::background::BackgroundProcessManager;
use crate::cancellation::{CancellationToken, native_thread_id, wake_thread};
use crate::config::Config;
use crate::error::Error;
use crate::provider::TurnInput;
use crate::tools::QuestionBroker;

use super::{Chat, Submission, Transcript, Update};

/// Called on the worker thread whenever a job has something to show or has
/// finished, for front ends that sleep until then.
pub(crate) type Wake = Arc<dyn Fn() + Send + Sync>;

/// Work that runs on the worker thread while the front end stays live.
pub(crate) enum Job {
    /// One agent turn. `displayed` is the user text added to the transcript.
    Turn {
        displayed: Option<String>,
        request: TurnRequest,
    },
    /// `/compact`.
    Compact,
    /// A follow-up turn on subagent results that arrived while idle.
    Deferred,
    /// Fetches a browser for the `browser` tool.
    DownloadBrowser,
    /// A command the user typed after `!`. The model replies once it is
    /// recorded, unless the user canceled it.
    Shell { script: String },
}

impl Job {
    /// The turn a typed message starts: a reply to the active plan if there
    /// is one, otherwise a prompt.
    pub(crate) fn message(agent: &Agent, displayed: String, input: TurnInput) -> Self {
        Self::Turn {
            displayed: Some(displayed),
            request: if agent.active_plan().is_some() {
                TurnRequest::PlanFollowUp(input)
            } else {
                TurnRequest::Prompt(Some(input))
            },
        }
    }
}

enum Outcome {
    Turn(Result<bool, Error>),
    Compact(Result<(), Error>),
    Deferred(Result<Option<bool>, Error>),
    DownloadBrowser(Result<std::path::PathBuf, String>),
    /// A recorded run's checkpoint warning, or why the run failed.
    Shell(Result<Option<String>, String>),
}

/// What a front end does once a job has settled, beyond showing the chat.
#[derive(Default)]
pub(crate) struct Settled {
    /// Messages are waiting, and a cancel keeps them from being sent unasked.
    pub(crate) paused: bool,
    /// Messages for the user, in order.
    pub(crate) notices: Vec<String>,
    /// The transcript was rebuilt from the session, so anything kept for
    /// its old entries is stale.
    pub(crate) rebuilt: bool,
    /// Nothing follows by itself, so a user who looked away should be told.
    pub(crate) announce: bool,
    /// The turn finished a plan that can now be implemented.
    pub(crate) plan_ready: bool,
    /// A job to start right away.
    pub(crate) follow_up: Option<Job>,
}

/// Where a worker reports what it is doing.
#[derive(Clone)]
pub(super) struct Progress {
    updates: Sender<Update>,
    wake: Option<Wake>,
}

impl Progress {
    pub(super) fn send(&self, update: Update) {
        let _ = self.updates.send(update);
        self.wake();
    }

    fn wake(&self) {
        if let Some(wake) = &self.wake {
            wake();
        }
    }
}

/// Marks a job finished once the worker drops it, also when it panics. The
/// thread itself ends a moment later, too late for the last wake.
struct Finish {
    done: Arc<AtomicBool>,
    progress: Progress,
}

impl Drop for Finish {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Release);
        self.progress.wake();
    }
}

/// A job in progress, with the handles that work without the agent.
/// Dropping it cancels the job and waits for the worker to stop.
pub(crate) struct RunningJob {
    /// `None` once the job was finished.
    worker: Option<JoinHandle<(Agent, Outcome)>>,
    thread: usize,
    done: Arc<AtomicBool>,
    updates: Receiver<Update>,
    cancellation: CancellationToken,
    steers: SteerInbox,
    pub(crate) background: BackgroundProcessManager,
    pub(crate) questions: QuestionBroker,
    /// The agent's config when the job started. Display and reasoning
    /// changes made to it while the job runs apply to the agent afterwards.
    pub(crate) config: Config,
    /// The reasoning effort last forwarded to the worker.
    sent_reasoning: Option<String>,
}

impl RunningJob {
    /// Shows `job` in `chat` and starts it. `wake` runs whenever
    /// [`Self::sync`] or [`Self::is_finished`] has news.
    ///
    /// # Errors
    ///
    /// Fails when the system cannot start a thread; the agent is lost then.
    pub(crate) fn start(
        mut agent: Agent,
        job: Job,
        chat: &mut Chat,
        wake: Option<Wake>,
    ) -> Result<Self, Error> {
        chat.begin_job(&agent, &job);
        let config = agent.config().clone();
        let cancellation = agent.cancellation_token();
        let steers = agent.steer_inbox();
        let background = agent.background_processes();
        let questions = agent.question_broker();
        agent.clear_cancellation();
        let (updates_tx, updates) = mpsc::channel();
        let progress = Progress {
            updates: updates_tx,
            wake,
        };
        let done = Arc::new(AtomicBool::new(false));
        let finish = Finish {
            done: Arc::clone(&done),
            progress: progress.clone(),
        };
        let (thread_tx, thread_rx) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("yawl-agent".into())
            .spawn(move || {
                let _finish = finish;
                let _ = thread_tx.send(native_thread_id());
                let outcome = run(&mut agent, job, &progress);
                (agent, outcome)
            })?;
        let thread = thread_rx
            .recv()
            .map_err(|_| Error::Protocol("agent worker did not start".into()))?;
        Ok(Self {
            worker: Some(worker),
            thread,
            done,
            updates,
            cancellation,
            steers,
            background,
            questions,
            sent_reasoning: config.reasoning_effort.clone(),
            config,
        })
    }

    /// Applies the progress made since the last call. Returns whether there
    /// was any.
    pub(crate) fn sync(&self, chat: &mut Chat) -> bool {
        let mut changed = false;
        while let Ok(update) = self.updates.try_recv() {
            chat.apply(update);
            changed = true;
        }
        changed
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.worker.is_none() || self.done.load(Ordering::Acquire)
    }

    /// Takes the agent back, waiting for the job if it still runs, and
    /// settles `chat`.
    ///
    /// # Errors
    ///
    /// Fails when the worker panicked; the agent is lost then.
    pub(crate) fn finish(mut self, chat: &mut Chat) -> Result<(Agent, Settled), Error> {
        let (mut agent, outcome) = self
            .worker
            .take()
            .and_then(|worker| worker.join().ok())
            .ok_or_else(|| Error::Protocol("agent worker stopped unexpectedly".into()))?;
        self.sync(chat);
        // Tool time is recorded after the last request of an interrupted turn.
        chat.usage = agent.usage();
        let mut settled = Settled::default();
        if let Err(error) = hand_back(&mut agent, chat, &self.config) {
            settled
                .notices
                .push(format!("Could not save reasoning effort: {error}"));
        }
        settled.paused = chat.queue_paused && !chat.queued_inputs.is_empty();
        settle(
            chat,
            &agent,
            outcome,
            self.cancellation.is_canceled(),
            &mut settled,
        );
        Ok((agent, settled))
    }

    /// Asks the job to stop. It still has to settle, and [`Self::nudge`]
    /// makes sure that it does.
    pub(crate) fn cancel(&self, chat: &mut Chat) {
        self.request_stop();
        chat.begin_cancel();
    }

    /// Wakes a canceled worker again. A wake that lands just before the
    /// worker blocks in a read is lost, so front ends call this regularly
    /// while a job runs.
    pub(crate) fn nudge(&self) {
        if self.cancellation.is_canceled() && self.worker.is_some() {
            wake_thread(self.thread);
        }
    }

    /// Sends a message to the running turn. `text` is what the model reads;
    /// `input` is what the transcript shows once the turn accepts it.
    ///
    /// # Errors
    ///
    /// Says why the message was not sent.
    pub(crate) fn steer(
        &self,
        chat: &mut Chat,
        input: Submission,
        text: String,
    ) -> Result<(), String> {
        let agent_input = input
            .turn_input(text)
            .map_err(|error| format!("Could not prepare images: {error}."))?;
        if !agent_input.images.is_empty()
            && !crate::model::supports_images(&self.config, &chat.model)
        {
            return Err(format!(
                "Model '{}' does not accept image input.",
                chat.model
            ));
        }
        self.steers.push(agent_input);
        chat.pending_steers.push_back(input);
        Ok(())
    }

    /// Hands a reasoning change in [`Self::config`] to the worker, which
    /// applies it before its next request.
    pub(crate) fn forward_reasoning(&mut self) {
        if self.config.reasoning_effort != self.sent_reasoning {
            self.sent_reasoning
                .clone_from(&self.config.reasoning_effort);
            self.steers
                .set_reasoning_effort(self.sent_reasoning.clone());
        }
    }

    fn request_stop(&self) {
        self.questions.cancel_pending();
        self.cancellation.cancel();
        self.nudge();
    }
}

impl Drop for RunningJob {
    fn drop(&mut self) {
        if self.worker.is_none() {
            return;
        }
        self.request_stop();
        while !self.is_finished() {
            self.nudge();
            std::thread::sleep(Duration::from_millis(10));
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Runs `job` on the worker thread.
fn run(agent: &mut Agent, job: Job, progress: &Progress) -> Outcome {
    let mut sink = |event: TurnEvent<'_>| {
        progress.send(Update::from_event(event));
    };
    match job {
        Job::Turn { request, .. } => Outcome::Turn(agent.run(request, &mut sink)),
        Job::Compact => Outcome::Compact(agent.compact(&mut sink)),
        Job::Deferred => Outcome::Deferred(agent.run_deferred_subagent_results(&mut sink)),
        Job::DownloadBrowser => {
            let home = agent.config().home_dir.clone();
            Outcome::DownloadBrowser(crate::cancellation::scope(
                &agent.cancellation_token(),
                || {
                    crate::tools::browser::install(&home, &mut |percent| {
                        progress.send(Update::DownloadingBrowser(percent));
                    })
                },
            ))
        }
        Job::Shell { script } => Outcome::Shell(super::shell::run(agent, &script, progress)),
    }
}

/// Gives the agent what changed while it was busy: steers it never took
/// become queued messages, and display and reasoning settings changed
/// against the job's config snapshot apply to it. Fails when the reasoning
/// effort could not be saved, which reverts it.
fn hand_back(agent: &mut Agent, chat: &mut Chat, config: &Config) -> Result<(), Error> {
    let leftover = agent.take_unaccepted_steers();
    let mut recovered = std::mem::take(&mut chat.pending_steers);
    if recovered.len() < leftover.len() {
        for input in leftover.into_iter().skip(recovered.len()) {
            recovered.push_back(input.text.into());
        }
    }
    chat.queued_inputs.extend(recovered);
    agent.sync_display_config(config);
    agent
        .set_reasoning_effort(config.reasoning_effort.clone())
        .inspect_err(|_| {
            chat.reasoning_effort =
                crate::model::effective_reasoning_effort(agent.config(), agent.model())
                    .map(str::to_string);
        })
}

fn settle(chat: &mut Chat, agent: &Agent, outcome: Outcome, canceled: bool, settled: &mut Settled) {
    match outcome {
        Outcome::Turn(result) => {
            chat.sync_modes(agent);
            chat.transcript.finish_streaming_response();
            // Only a turn that ended through plan_complete offers the
            // handoff; follow-up turns replying to unrelated requests must
            // not.
            settled.plan_ready = matches!(result, Ok(true)) && agent.plan_ready_this_turn();
            settled.announce = true;
            match result {
                Ok(true) => {}
                Ok(false) | Err(Error::Interrupted) if agent.can_continue() => settled
                    .notices
                    .push("Turn interrupted. Type /continue to pick it up again.".into()),
                Ok(false) | Err(Error::Interrupted) => {
                    settled.notices.push("Turn interrupted.".into());
                }
                Err(error) => {
                    chat.continue_offered = agent.can_continue();
                    let hint = if chat.continue_offered {
                        "\nPress Enter to continue where it stopped, or type a new message."
                    } else {
                        ""
                    };
                    settled
                        .notices
                        .push(format!("Request failed: {error}{hint}"));
                }
            }
            chat.turn_started = None;
            chat.goal_running = false;
        }
        Outcome::Compact(result) => match result {
            Ok(()) => {}
            Err(Error::Interrupted) => settled.notices.push("Compaction interrupted.".into()),
            Err(error) => settled.notices.push(format!("Compaction failed: {error}")),
        },
        Outcome::DownloadBrowser(result) => settled.notices.push(match result {
            Ok(path) => format!(
                "Browser installed at `{}`. The model can now test local pages.",
                path.display()
            ),
            Err(error) => format!("Browser not installed: {error}."),
        }),
        Outcome::Shell(result) => {
            // The model replies to the recorded run, so a failed command gets
            // an explanation without the user asking. That reply announces
            // itself when it settles.
            if super::shell::wants_reply(&result, canceled) {
                settled.follow_up = Some(Job::Turn {
                    displayed: None,
                    request: TurnRequest::Prompt(None),
                });
            } else {
                settled.announce = true;
            }
            match result {
                Ok(None) => {}
                Ok(Some(warning)) => settled.notices.push(warning),
                Err(error) => settled.notices.push(format!("{error}.")),
            }
            chat.transcript = Transcript::from_messages(agent.messages());
            settled.rebuilt = true;
            chat.context_tokens = agent.context_tokens();
        }
        Outcome::Deferred(result) => {
            match result {
                Ok(Some(true) | None) => {}
                Ok(Some(false)) | Err(Error::Interrupted) => settled
                    .notices
                    .push("Subagent result follow-up interrupted.".into()),
                Err(error) => settled
                    .notices
                    .push(format!("Subagent result follow-up failed: {error}")),
            }
            // The results and the reply are shown already, as in any turn.
            chat.transcript.finish_streaming_response();
            settled.announce = true;
            chat.turn_started = None;
        }
    }
    chat.activity.clear();
    // A queued message starts another turn immediately.
    settled.announce &= chat.queued_inputs.is_empty();
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::net::{TcpListener, TcpStream};
    use std::path::{Path, PathBuf};
    use std::time::Instant;

    use super::*;
    use crate::chat::Entry;
    use crate::config::ProviderConfig;
    use crate::session::Session;
    use crate::test_support::{read_http_request, unique_temp_dir, write_completion};

    /// An agent in its own project under `root`, talking to `listener`.
    fn agent_at(root: &Path, listener: &TcpListener) -> Agent {
        let work_dir = root.join("project");
        std::fs::create_dir_all(&work_dir).expect("project directory");
        let address = listener.local_addr().expect("provider address");
        let mut config = Config {
            model: Some("local:model".into()),
            home_dir: root.join("home/.yawl"),
            project_dir: work_dir.join(".yawl"),
            work_dir: work_dir.clone(),
            ..Config::test_default()
        };
        config.providers.insert(
            "local".into(),
            ProviderConfig {
                auth_header: Some(false),
                ..ProviderConfig::test_openai_compatible(&format!("http://{address}/v1"))
            },
        );
        let session = Session::create(
            &config.session_dirs(&work_dir).project,
            &work_dir,
            "local:model",
        )
        .expect("session");
        Agent::new(config, "local:model".into(), session)
    }

    fn listener() -> TcpListener {
        TcpListener::bind("127.0.0.1:0").expect("provider listener")
    }

    fn accept(listener: &TcpListener) -> (TcpStream, String) {
        let (mut stream, _) = listener.accept().expect("provider connection");
        let request = read_http_request(&mut stream).expect("provider request");
        (stream, request)
    }

    fn prompt(agent: &Agent, text: &str) -> Job {
        Job::message(agent, text.into(), text.to_string().into())
    }

    fn texts(inputs: &std::collections::VecDeque<Submission>) -> Vec<&str> {
        inputs.iter().map(|input| input.text.as_str()).collect()
    }

    #[test]
    fn two_projects_run_their_turns_at_the_same_time() {
        let roots: Vec<PathBuf> = ["one", "two"].map(unique_temp_dir).into();
        let listener = listener();
        let mut running = Vec::new();
        for root in &roots {
            let agent = agent_at(root, &listener);
            let mut chat = Chat::from_agent(&agent);
            let job = prompt(&agent, &format!("in {}", root.display()));
            let job = RunningJob::start(agent, job, &mut chat, None).expect("the turn starts");
            assert!(chat.turn_started.is_some());
            running.push((job, chat));
        }
        // Neither request is answered before both arrived, so this only
        // finishes when the turns overlap.
        let requests = [accept(&listener), accept(&listener)];
        for (mut stream, request) in requests {
            let own = roots
                .iter()
                .position(|root| request.contains(&format!("in {}", root.display())))
                .expect("a request from one of the projects");
            let directory = format!(
                "Current working directory: {}",
                roots[own].join("project").display()
            );
            assert!(request.contains(&directory), "{request}");
            write_completion(&mut stream, &format!("answer {own}")).expect("response");
        }
        for (index, (job, mut chat)) in running.into_iter().enumerate() {
            let (agent, settled) = job.finish(&mut chat).expect("the turn settles");
            assert_eq!(
                chat.transcript.entries(),
                [
                    Entry::User(format!("in {}", roots[index].display())),
                    Entry::Assistant(format!("answer {index}")),
                ]
            );
            assert_eq!(agent.messages().len(), 2);
            assert!(settled.announce && settled.notices.is_empty());
            assert!(chat.turn_started.is_none() && chat.activity.is_empty());
        }
        for root in roots {
            let _ = std::fs::remove_dir_all(root);
        }
    }

    #[test]
    fn subagent_results_show_before_the_reply_and_leave_the_rest_alone() {
        let root = unique_temp_dir("deferred-results");
        let listener = listener();
        let agent = agent_at(&root, &listener);
        let outcome = crate::subagent::RunOutcome::Completed;
        let manager = agent.subagents();
        manager.push_test_deferred(1, "scout", outcome, "found it");
        let mut chat = Chat::from_agent(&agent);
        chat.transcript.notice("Said before.".into());
        let job = RunningJob::start(agent, Job::Deferred, &mut chat, None).expect("a job");

        let (mut stream, request) = accept(&listener);
        assert!(request.contains("found it"), "{request}");
        job.sync(&mut chat);
        let result = Entry::SubagentResult {
            id: "sa-1".into(),
            name: "scout".into(),
            status: "completed".into(),
            content: "found it".into(),
        };
        let mut shown = vec![Entry::Notice("Said before.".into()), result];
        assert_eq!(chat.transcript.entries(), shown, "while the model reads it");

        write_completion(&mut stream, "Thanks").expect("response");
        let (agent, settled) = job.finish(&mut chat).expect("the job settles");
        shown.push(Entry::Assistant("Thanks".into()));
        assert_eq!(chat.transcript.entries(), shown);
        assert!(settled.announce && settled.notices.is_empty());
        let replayed = Transcript::from_messages(agent.messages());
        assert_eq!(replayed.entries(), &shown[1..], "a resumed session agrees");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn canceling_a_stalled_turn_settles_it_and_pauses_what_was_waiting() {
        let root = unique_temp_dir("job-cancel");
        let listener = listener();
        let agent = agent_at(&root, &listener);
        let mut chat = Chat::from_agent(&agent);
        let job = prompt(&agent, "hello");
        let job = RunningJob::start(agent, job, &mut chat, None).expect("the turn starts");
        let stalled = accept(&listener);
        chat.queued_inputs.push_back("queued".into());
        job.steer(&mut chat, "steer".into(), "steer".into())
            .expect("text steers");
        assert_eq!(texts(&chat.pending_steers), ["steer"]);

        let asked = Instant::now();
        job.cancel(&mut chat);
        assert_eq!(chat.activity, "canceling turn");
        let (_agent, settled) = job.finish(&mut chat).expect("the turn settles");
        assert!(asked.elapsed() < Duration::from_secs(10));
        assert!(chat.queue_paused);
        assert_eq!(texts(&chat.queued_inputs), ["queued", "steer"]);
        assert!(chat.pending_steers.is_empty());
        assert!(settled.paused);
        assert!(settled.notices[0].starts_with("Turn interrupted."));
        assert!(!settled.announce, "messages are still waiting");
        drop(stalled);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn dropping_a_running_job_stops_the_turn() {
        let root = unique_temp_dir("job-drop");
        let listener = listener();
        let agent = agent_at(&root, &listener);
        let mut chat = Chat::from_agent(&agent);
        let job = prompt(&agent, "hello");
        let job = RunningJob::start(agent, job, &mut chat, None).expect("the turn starts");
        let (mut stream, _) = accept(&listener);
        let dropped = Instant::now();
        drop(job);
        assert!(dropped.elapsed() < Duration::from_secs(10));
        // The worker is gone, so its connection is closed.
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("read timeout");
        match stream.read(&mut [0; 16]) {
            Ok(0) => {}
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
            other => panic!("the turn still holds its connection: {other:?}"),
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_failed_turn_offers_to_continue_and_returns_a_usable_agent() {
        let root = unique_temp_dir("job-fail");
        let listener = listener();
        let agent = agent_at(&root, &listener);
        let mut chat = Chat::from_agent(&agent);
        let job = prompt(&agent, "hello");
        let job = RunningJob::start(agent, job, &mut chat, None).expect("the turn starts");
        let (mut stream, _) = accept(&listener);
        std::io::Write::write_all(
            &mut stream,
            b"HTTP/1.1 400 Bad Request\r\nContent-Length: 2\r\nConnection: close\r\n\r\nno",
        )
        .expect("response");
        let (agent, settled) = job.finish(&mut chat).expect("the turn settles");
        assert!(settled.notices[0].contains("Press Enter to continue"));
        assert!(chat.continue_offered);

        let job = Job::Turn {
            displayed: None,
            request: TurnRequest::Continue,
        };
        let job = RunningJob::start(agent, job, &mut chat, None).expect("the turn restarts");
        assert!(!chat.continue_offered);
        let (mut stream, _) = accept(&listener);
        write_completion(&mut stream, "done").expect("response");
        job.finish(&mut chat).expect("the turn settles");
        assert_eq!(
            chat.transcript.entries(),
            [Entry::User("hello".into()), Entry::Assistant("done".into())]
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn a_recorded_shell_command_is_followed_by_a_reply_unless_canceled() {
        for canceled in [false, true] {
            let root = unique_temp_dir("job-shell");
            let agent = agent_at(&root, &listener());
            let mut chat = Chat::from_agent(&agent);
            let script = if canceled {
                "echo hi; sleep 60"
            } else {
                "echo hi"
            };
            let job = Job::Shell {
                script: script.into(),
            };
            let job = RunningJob::start(agent, job, &mut chat, None).expect("the command starts");
            if canceled {
                job.cancel(&mut chat);
            }
            let (agent, settled) = job.finish(&mut chat).expect("the command settles");
            assert!(settled.rebuilt);
            assert_eq!(settled.follow_up.is_some(), !canceled);
            assert_eq!(settled.announce, canceled);
            assert_eq!(chat.transcript.entries().len(), 1);
            assert_eq!(agent.messages().len(), 1);
            let _ = std::fs::remove_dir_all(root);
        }
    }

    #[test]
    fn reasoning_save_failure_is_reported_and_reverts_the_chat() {
        let root = unique_temp_dir("job-reasoning-save");
        let work_dir = root.join("project");
        let config = Config {
            home_dir: root.join("home"),
            project_dir: work_dir.join(".yawl"),
            reasoning_effort: Some("low".into()),
            ..Config::test_default()
        };
        let model = "openai-codex:gpt-5.4";
        let sessions = config.session_dirs(&work_dir).project;
        let mut session = Session::create(&sessions, &work_dir, model).expect("session");
        session.fail_append_after(0);
        let mut agent = Agent::new(config, model.into(), session);
        let mut chat = Chat::from_agent(&agent);
        chat.reasoning_effort = Some("high".into());
        let mut changed = agent.config().clone();
        changed.reasoning_effort = Some("high".into());
        hand_back(&mut agent, &mut chat, &changed).expect_err("the append fails");
        assert_eq!(agent.config().reasoning_effort.as_deref(), Some("low"));
        assert_eq!(chat.reasoning_effort.as_deref(), Some("low"));
        let _ = std::fs::remove_dir_all(root);
    }
}
