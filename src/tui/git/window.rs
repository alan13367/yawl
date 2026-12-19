//! The Git dashboard as plain data for a window, which draws it itself. Its
//! actions are the dashboard's own, so both front ends do the same.

use super::{
    CommitMenuState, Confirm, GitFocus, GitSection, GitView, LoadedDiff, input, jobs,
    sanitize_plain,
};
use crate::desktop as plain;
use crate::desktop::GitAction;
use crate::tui::ViewState;
use crate::tui::events::{Event, Key};

pub(in crate::tui) fn panel(state: &ViewState) -> Option<plain::Git> {
    let view = state.git_view.as_ref()?;
    let status = &view.status;
    let files = view.flat.iter().map(|file| plain::GitFile {
        path: sanitize_plain(&file.path),
        renamed_from: file.renamed_from.as_deref().map(sanitize_plain),
        status: file.status_label(),
        section: match file.section {
            GitSection::Staged => plain::GitSection::Staged,
            GitSection::Unstaged => plain::GitSection::Changed,
            GitSection::Untracked => plain::GitSection::New,
        },
        lines: view
            .line_counts
            .get(&(file.section == GitSection::Staged, file.path.clone()))
            .copied(),
    });
    let history = view.history.iter().map(|entry| plain::GitCommit {
        short: entry.short.clone(),
        refs: sanitize_plain(&entry.refs),
        author: sanitize_plain(&entry.author),
        date: sanitize_plain(&entry.date),
        subject: sanitize_plain(&entry.subject),
    });
    Some(plain::Git {
        branch: sanitize_plain(&status.branch),
        upstream: status.upstream.as_deref().map(sanitize_plain),
        ahead: status.ahead,
        behind: status.behind,
        files: files.collect(),
        amend: view.amend,
        diff: view.diff.as_ref().map(diff),
        history: history.collect(),
        more_history: view.history_has_more,
        branches: view.show_branches.then(|| {
            view.branches
                .iter()
                .map(|name| sanitize_plain(name))
                .collect()
        }),
        confirm: view.confirm.as_ref().map(question),
        notice: crate::text::sanitize_block(&view.notice).into_owned(),
        notice_is_error: view.notice_error,
        busy: busy(state),
    })
}

/// What Git is doing. Background refreshes have nothing to say.
fn busy(state: &ViewState) -> Option<String> {
    let label = state.git_job.as_ref()?.label;
    (!label.is_empty()).then(|| label.to_string())
}

fn diff(diff: &LoadedDiff) -> plain::GitDiff {
    plain::GitDiff {
        title: sanitize_plain(&diff.path),
        is_commit: diff.commit.is_some(),
        staged: diff.staged,
        patch: diff.patch.clone(),
        binary: diff.binary,
        truncated: diff.truncated,
    }
}

fn question(confirm: &Confirm) -> String {
    match confirm {
        Confirm::DiscardFile {
            path,
            untracked: true,
            ..
        } => format!(
            "Delete {}? It is not in Git, so this cannot be undone.",
            sanitize_plain(path)
        ),
        Confirm::DiscardFile { path, .. } => {
            format!(
                "Discard the changes to {}? This cannot be undone.",
                sanitize_plain(path)
            )
        }
        Confirm::DiscardAll => {
            "Discard every change and delete new files? This cannot be undone.".into()
        }
    }
}

/// The message the next commit uses.
pub(in crate::tui) fn set_message(state: &mut ViewState, message: &str) {
    if let Some(view) = &mut state.git_view {
        view.commit = message.to_string();
        view.commit_cursor = message.chars().count();
    }
}

/// The message, which a successful commit or stash clears.
pub(in crate::tui) fn message(state: &ViewState) -> &str {
    state.git_view.as_ref().map_or("", |view| &view.commit)
}

pub(in crate::tui) fn act(state: &mut ViewState, action: GitAction) {
    if action == GitAction::Stop {
        jobs::cancel(state);
        return;
    }
    let Some(view) = &mut state.git_view else {
        return;
    };
    match action {
        GitAction::Confirm => return input::confirm_action(state),
        GitAction::Keep => {
            view.confirm = None;
            return;
        }
        GitAction::SwitchBranch(index) => {
            view.branch_selected = index;
            return input::handle_key(state, Key::Enter);
        }
        GitAction::CreateBranch(name) => return create_branch(state, name),
        _ => rest(view),
    }
    let key = match action {
        GitAction::OpenFile(index) => {
            view.selected = index;
            view.diff = None;
            Key::Enter
        }
        GitAction::OpenCommit(index) => {
            view.history_selected = index;
            view.focus = GitFocus::History;
            Key::Enter
        }
        GitAction::MoreHistory => {
            view.history_selected = view.history.len().saturating_sub(1);
            view.focus = GitFocus::History;
            Key::Down
        }
        GitAction::CloseDiff => {
            view.diff = None;
            return;
        }
        GitAction::Stage(index) => return input::set_file_staged(state, index, true),
        GitAction::Unstage(index) => return input::set_file_staged(state, index, false),
        GitAction::Discard(index) => {
            view.selected = index;
            Key::Char('d')
        }
        GitAction::CommitAndPush => {
            view.commit_menu = Some(CommitMenuState { selected: 1 });
            Key::Enter
        }
        GitAction::CommitAndSync => {
            view.commit_menu = Some(CommitMenuState { selected: 2 });
            Key::Enter
        }
        GitAction::Close => {
            jobs::cancel(state);
            state.git_view = None;
            return;
        }
        GitAction::StageAll => Key::Char('a'),
        GitAction::UnstageAll => Key::Char('u'),
        GitAction::DiscardAll => Key::Char('D'),
        GitAction::Commit => Key::Char('C'),
        GitAction::ToggleAmend => Key::Char('m'),
        GitAction::Push => Key::Char('p'),
        GitAction::Pull => Key::Char('F'),
        GitAction::Fetch => Key::Char('f'),
        GitAction::Stash => Key::Char('s'),
        GitAction::RestoreStash => Key::Char('S'),
        GitAction::ShowBranches => Key::Char('b'),
        GitAction::Refresh => Key::Char('r'),
        GitAction::HideBranches
        | GitAction::Confirm
        | GitAction::Keep
        | GitAction::SwitchBranch(_)
        | GitAction::CreateBranch(_)
        | GitAction::Stop => return,
    };
    input::handle_key(state, key);
}

/// Puts the dashboard where every key below means the same.
fn rest(view: &mut GitView) {
    view.confirm = None;
    view.commit_menu = None;
    view.show_branches = false;
    view.show_log = false;
    view.focus = GitFocus::Files;
}

/// The dashboard reads the name from the commit message.
fn create_branch(state: &mut ViewState, name: String) {
    let Some(view) = &mut state.git_view else {
        return;
    };
    view.show_branches = true;
    view.commit = name;
    input::handle_key(state, Key::Char('n'));
}

pub(in crate::tui) fn setup_panel(state: &ViewState) -> Option<plain::GitSetup> {
    let flow = state.git_init.as_ref()?;
    Some(plain::GitSetup {
        folder: sanitize_plain(&flow.dir.to_string_lossy()),
        error: flow
            .error
            .as_deref()
            .map(|error| crate::text::sanitize_block(error).into_owned()),
        busy: state.git_job.is_some(),
    })
}

/// Creates the repository and, with a `remote`, pushes the first commit.
pub(in crate::tui) fn set_up(state: &mut ViewState, remote: &str) {
    if let Some(flow) = &mut state.git_init {
        flow.remote = remote.trim().to_string();
        flow.cursor = flow.remote.chars().count();
    }
    super::handle_init_event(state, Event::Key(Key::Enter));
}

pub(in crate::tui) fn close_setup(state: &mut ViewState) {
    super::handle_init_event(state, Event::Key(Key::Escape));
}
