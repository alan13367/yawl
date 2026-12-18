//! `!` shell mode on the worker thread: runs the command typed in the
//! composer, streams its output into the live transcript entry, and records
//! the run so the model can reply to it.

use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, PoisonError};

use crate::agent::Agent;
use crate::tools::exec::OutputKind;
use crate::tools::user_command;

use super::Update;

/// Runs `script` and records it. Output goes to `progress` as it arrives.
/// `Ok` carries a warning when the run's `/undo` checkpoint failed; `Err`
/// means the shell did not start or the run could not be saved.
pub(super) fn run(
    agent: &mut Agent,
    script: &str,
    progress: &Sender<Update>,
) -> Result<Option<String>, String> {
    let output_dir = agent.config().home_dir.join("artifacts/tool-output");
    let work_dir = agent.config().work_dir.clone();
    let streams = Mutex::new(Streams::default());
    let live = progress.clone();
    let on_output = Arc::new(move |kind: OutputKind, bytes: &[u8]| {
        let text = streams
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .decode(kind, bytes);
        if !text.is_empty() {
            let _ = live.send(Update::ShellOutput(text));
        }
    });
    let output = crate::cancellation::scope(&agent.cancellation_token(), || {
        user_command::run(
            script,
            &work_dir,
            user_command::TIMEOUT,
            &output_dir,
            on_output,
        )
    })
    .map_err(|error| format!("Could not start the shell: {error}"))?;
    agent
        .record_shell_run(script, &output)
        .map_err(|error| format!("Could not save the command's output: {error}"))
}

/// Whether the model replies to a settled run: only to one that was
/// recorded and not canceled. A failing command is recorded, so it gets a
/// reply; a cancel means the user stopped it and wants no reply.
pub(super) fn wants_reply(outcome: &Result<Option<String>, String>, canceled: bool) -> bool {
    outcome.is_ok() && !canceled
}

/// A decoder per output stream. Each pipe has its own reader thread, so a
/// character split across one stream's chunks must not meet the other
/// stream's bytes.
#[derive(Default)]
struct Streams {
    stdout: Utf8Stream,
    stderr: Utf8Stream,
}

impl Streams {
    fn decode(&mut self, kind: OutputKind, bytes: &[u8]) -> String {
        match kind {
            OutputKind::Stdout => self.stdout.decode(bytes),
            OutputKind::Stderr => self.stderr.decode(bytes),
        }
    }
}

/// Turns one stream's chunks into text. A character split across chunks
/// waits for the rest; bytes that can never form one become U+FFFD, so
/// binary output cannot stall the live view.
#[derive(Default)]
struct Utf8Stream {
    pending: Vec<u8>,
}

impl Utf8Stream {
    fn decode(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let mut text = String::new();
        let mut rest = self.pending.as_slice();
        loop {
            match std::str::from_utf8(rest) {
                Ok(valid) => {
                    text.push_str(valid);
                    rest = &[];
                    break;
                }
                Err(error) => {
                    let (valid, after) = rest.split_at(error.valid_up_to());
                    text.push_str(&String::from_utf8_lossy(valid));
                    let Some(invalid) = error.error_len() else {
                        // The rest is the start of a character split
                        // across chunks.
                        rest = after;
                        break;
                    };
                    text.push(char::REPLACEMENT_CHARACTER);
                    rest = &after[invalid..];
                }
            }
        }
        let consumed = self.pending.len() - rest.len();
        self.pending.drain(..consumed);
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_character_split_across_chunks_waits_for_the_rest() {
        let mut stream = Utf8Stream::default();
        assert_eq!(stream.decode(b"caf\xc3"), "caf");
        assert_eq!(stream.decode(b"\xa9 ok"), "\u{e9} ok");
        assert!(stream.pending.is_empty());
    }

    #[test]
    fn invalid_bytes_become_replacement_characters_and_output_continues() {
        let mut stream = Utf8Stream::default();
        assert_eq!(stream.decode(b"ok \xff tail"), "ok \u{fffd} tail");
        assert_eq!(stream.decode(b" more"), " more");
        assert_eq!(stream.decode(b"\xc3("), "\u{fffd}(");
        assert!(stream.pending.is_empty());
    }

    #[test]
    fn streams_decode_apart() {
        let mut streams = Streams::default();
        assert_eq!(streams.decode(OutputKind::Stdout, b"\xc3"), "");
        assert_eq!(streams.decode(OutputKind::Stderr, b"warn"), "warn");
        assert_eq!(streams.decode(OutputKind::Stdout, b"\xa9"), "\u{e9}");
    }

    #[test]
    fn only_a_recorded_run_that_was_not_canceled_gets_a_reply() {
        let recorded = Ok(None);
        let not_started = Err("Could not start the shell: not found".to_string());
        assert!(wants_reply(&recorded, false));
        assert!(!wants_reply(&recorded, true));
        assert!(!wants_reply(&not_started, false));
    }
}
