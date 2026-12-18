//! Runs a command the user typed after `!` in the composer. The TUI decides
//! when; this owns how: the shell, the deadline, live output, and the
//! bounded text the conversation records.

use std::path::Path;
use std::time::Duration;

use super::exec::{self, Keep, OutputSink, RunOptions};
use super::output;

/// Long enough for a full build or test suite; `Esc` stops a run sooner.
pub(crate) const TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Runs `script` in `work_dir` with `sh -c` (Git Bash on Windows), handing each output
/// chunk to `on_output` as it arrives, and returns the text to record:
/// everything the command printed, even before an interrupt or a timeout,
/// then how it ended. Long output is saved under `output_dir` and recorded
/// as an excerpt with the saved file's path, as the `shell` tool does.
///
/// # Errors
///
/// Returns the I/O error when the shell cannot start.
pub(crate) fn run(
    script: &str,
    work_dir: &Path,
    timeout: Duration,
    output_dir: &Path,
    on_output: OutputSink,
) -> std::io::Result<String> {
    let result = exec::run(
        exec::shell_command(script, work_dir, None)?,
        RunOptions {
            stdin: None,
            timeout: Some(timeout),
            stdout: Keep::HeadAndTail,
            stderr: Keep::HeadAndTail,
            on_output: Some(on_output),
        },
    )?;
    let ending = if result.interrupted {
        Some("[interrupted by user]".to_string())
    } else if result.timed_out {
        Some(format!("[timed out after {}s]", timeout.as_secs()))
    } else {
        exec::exit_note(result.status)
    };
    let mut text = exec::render_streams(&result, ending.as_deref());
    if text.trim().is_empty() {
        text = "(no output)".into();
    }
    output::prepare(output_dir, &mut text);
    Ok(text)
}

#[cfg(all(test, unix))]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn ignore_output() -> OutputSink {
        Arc::new(|_, _| {})
    }

    fn run_in(name: &str, script: &str, timeout: Duration) -> String {
        let directory = crate::test_support::unique_temp_dir(name);
        let text = run(script, Path::new("."), timeout, &directory, ignore_output())
            .expect("the shell starts");
        let _ = std::fs::remove_dir_all(directory);
        text
    }

    #[test]
    fn records_output_and_how_the_command_ended() {
        let ok = run_in("user-command-ok", "echo built; echo warn >&2", TIMEOUT);
        assert_eq!(ok, "built\n[stderr]\nwarn");
        let failed = run_in("user-command-failed", "echo broken; exit 3", TIMEOUT);
        assert_eq!(failed, "broken\n[exit code: 3]");
        assert_eq!(
            run_in("user-command-silent", "true", TIMEOUT),
            "(no output)"
        );
    }

    #[test]
    fn an_interrupted_command_keeps_what_it_printed() {
        let token = crate::cancellation::CancellationToken::default();
        let trigger = token.clone();
        // Cancel once the command has printed, as a user watching it would.
        let on_output: OutputSink = Arc::new(move |_, bytes: &[u8]| {
            if bytes.windows(7).any(|window| window == b"started") {
                trigger.cancel();
            }
        });
        let directory = crate::test_support::unique_temp_dir("user-command-interrupt");
        let text = crate::cancellation::scope(&token, || {
            run(
                "echo started; sleep 30",
                Path::new("."),
                TIMEOUT,
                &directory,
                on_output,
            )
        })
        .expect("the shell starts");
        let _ = std::fs::remove_dir_all(directory);
        assert_eq!(text, "started\n[interrupted by user]");
    }

    #[test]
    fn a_timed_out_command_keeps_what_it_printed() {
        let text = run_in(
            "user-command-timeout",
            "echo progress; sleep 30",
            Duration::from_secs(1),
        );
        assert_eq!(text, "progress\n[timed out after 1s]");
    }

    #[test]
    fn long_output_is_saved_and_recorded_as_an_excerpt() {
        let directory = crate::test_support::unique_temp_dir("user-command-long");
        let text = run(
            "echo FIRST; head -c 40000 /dev/zero | tr '\\0' x; echo; echo LAST",
            Path::new("."),
            TIMEOUT,
            &directory,
            ignore_output(),
        )
        .expect("the shell starts");
        assert!(text.starts_with("Full captured output ("), "{text}");
        assert!(text.contains("FIRST") && text.contains("LAST"), "{text}");
        assert!(text.len() < 6 * 1024, "{} bytes recorded", text.len());
        let _ = std::fs::remove_dir_all(directory);
    }
}
