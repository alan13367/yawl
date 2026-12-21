//! The Changes page: files, commit box, and history on the left, and the open
//! diff on the right.

use rune::{
    Color, El, GrowthSpec, Icon, Key, ScrollSpec, TextEdit, Tx, col, el, icon, row, spacer, text,
};
use rune_kit::diff::{DiffMode, DiffState, DiffView, parse};
use rune_kit::{
    Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, Menu, MenuItem,
    SegmentedControl, Spinner, Switch, TextArea, TextInput, glyphs,
};
use yawl::desktop::{Git, GitAction, GitCommit, GitDiff, GitFile, GitSection, Session};

use crate::transcript::{counts, file_name};
use crate::{App, Stage, buttons, icons};

/// The key of the page.
pub(crate) const PAGE: &str = "git";
/// The width of the list, and with little room.
const LIST_WIDTH: f32 = 320.0;
const NARROW_LIST_WIDTH: f32 = 236.0;
const ROW: f32 = 30.0;
/// A small icon button.
const ACTION: f32 = 24.0;
const COMMIT_ROW: f32 = 48.0;
/// Unchanged lines kept around a change. The rest opens with a click.
const CONTEXT: u32 = 4;

/// What the page remembers that the session does not.
#[derive(Default)]
pub(crate) struct Review {
    pub(crate) message: TextEdit,
    pub(crate) branch: TextEdit,
    pub(crate) history: bool,
    menu: bool,
    pub(crate) diff: DiffState,
    /// What `diff` was made from.
    source: Option<GitDiff>,
    /// Counts the diffs shown, so that rows of one are not kept for the next.
    shown: usize,
    /// Open this file as soon as it is listed, or else the first one.
    pub(crate) wanted: Option<String>,
    /// The files there were when one was last opened without being asked.
    offered: Option<Vec<String>>,
}

impl Review {
    /// Follows the session. Returns the file to open, if none is.
    pub(crate) fn follow(&mut self, git: &Git) -> Option<usize> {
        if self.source != git.diff {
            if let (Some(shown), Some(_)) = (&self.source, &git.branches) {
                // The session closes a file for the branches. It opens again.
                self.offered = None;
                self.wanted = (!shown.is_commit).then(|| shown.title.clone());
            }
            let (mode, wrap) = (self.diff.mode(), self.diff.wrap());
            let files = git.diff.as_ref().map(|diff| parse(&diff.patch));
            let files = files.into_iter().flatten();
            self.diff = DiffState::new(files.map(|file| file.fold(CONTEXT)).collect());
            self.diff.set_mode(mode);
            self.diff.set_wrap(wrap);
            self.shown += 1;
            self.source = git.diff.clone();
        }
        if git.busy.is_some() || git.branches.is_some() {
            return None;
        }
        if let Some(path) = self.wanted.take() {
            // What just changed is in the working copy, not yet staged.
            let find = |staged: bool| {
                git.files.iter().position(|file| {
                    (file.section == GitSection::Staged) == staged && same_file(&file.path, &path)
                })
            };
            let found = find(false).or_else(|| find(true));
            if found.is_some() {
                self.history = false;
                return found;
            }
        }
        let paths = || git.files.iter().map(|file| file.path.clone()).collect();
        let idle = git.diff.is_none() && !self.history && !git.files.is_empty();
        if !idle || self.offered.as_ref() == Some(&paths()) {
            return None;
        }
        self.offered = Some(paths());
        Some(0)
    }

    pub(crate) fn close(&mut self) {
        self.diff = DiffState::default();
        (self.source, self.offered, self.wanted) = (None, None, None);
        (self.menu, self.history) = (false, false);
    }
}

/// Git names files from the top of the repository, and tools from the project
/// folder, which may be below it.
fn same_file(listed: &str, path: &str) -> bool {
    listed == path
        || listed
            .strip_suffix(path)
            .is_some_and(|rest| rest.ends_with('/'))
}

pub(crate) fn view(s: &App, git: &Git, narrow: bool, k: &Kit, layer: &mut Vec<El>) -> El {
    let width = if narrow {
        NARROW_LIST_WIDTH
    } else {
        LIST_WIDTH
    };
    // Choosing a branch takes the place of the lists.
    let lists = |side: El| {
        side.child(tabs(s, git, width, k))
            .child(if s.git.history {
                history(git, k)
            } else {
                files(git, width, k)
            })
            .children(notice(git, k))
            .children(match &git.confirm {
                Some(question) => Some(confirm(question, k)),
                None => (!s.git.history).then(|| commit_box(s, git, k)),
            })
    };
    let side = col()
        .key("git-side")
        .w(width)
        .h_full()
        .min_h(0.0)
        .border_sides([0.0, 1.0, 0.0, 0.0], k.c.border_muted)
        .child(branch_bar(s, git, k, layer));
    row()
        .key(PAGE)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .items_stretch()
        .child(match &git.branches {
            Some(all) => side.child(branches(s, git, all, k)),
            None => lists(side),
        })
        .child(
            col()
                .key("git-main")
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .min_h(0.0)
                .child(open_diff(s, git, narrow, k)),
        )
}

fn branch_bar(s: &App, git: &Git, k: &Kit, layer: &mut Vec<El>) -> El {
    let choosing = git.branches.is_some();
    let toggle = if choosing {
        GitAction::HideBranches
    } else {
        GitAction::ShowBranches
    };
    let chevron = if choosing {
        &glyphs::CHEVRON_UP
    } else {
        &glyphs::CHEVRON_DOWN
    };
    let branch = row()
        .key("git-branch")
        .min_w(0.0)
        .shrink()
        .items_center()
        .gap(7.0)
        .h(28.0)
        .px(8.0)
        .radius(k.radius.md)
        .hover_fill(k.c.hover)
        .help("Switch or create a branch")
        .on_press(move |s: &mut App, _: &mut Tx| s.git(toggle.clone()))
        .child(icon(&icons::BRANCH, 14.0).color(k.c.icon_muted))
        .child(
            text(git.branch.clone())
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .truncate()
                .min_w(0.0)
                .shrink(),
        )
        .child(icon(chevron, 11.0).color(k.c.icon_faint));
    let sync = |glyph, count: usize, key: &'static str, help: &str, action: GitAction| {
        let color = if count > 0 {
            k.c.text_accent
        } else {
            k.c.icon_muted
        };
        row()
            .key(key)
            .items_center()
            .gap(2.0)
            .h(28.0)
            .px(6.0)
            .radius(k.radius.md)
            .hover_fill(k.c.hover)
            .help(help)
            .on_press(move |s: &mut App, _: &mut Tx| s.git(action.clone()))
            .child(icon(glyph, 14.0).color(color))
            .children((count > 0).then(|| {
                text(count.to_string())
                    .key("count")
                    .font(k.ty.small_medium)
                    .color(color)
            }))
    };
    let more = IconButton::new(&icons::MORE)
        .variant(IconButtonVariant::GhostMuted)
        .label("More Git actions")
        .on_press(|s: &mut App| s.git.menu = !s.git.menu)
        .build(k)
        .key("git-more");
    let item = |label: &str, action: GitAction| {
        MenuItem::new(label).on_select(move |s: &mut App| {
            s.git.menu = false;
            s.git(action.clone());
        })
    };
    let menu = Menu::new("git-menu")
        .trigger(more)
        .open(s.git.menu)
        .on_close(|s: &mut App| s.git.menu = false)
        .item(item("Fetch", GitAction::Fetch))
        .item(item("Refresh", GitAction::Refresh))
        .separator()
        .item(item("Stash changes", GitAction::Stash))
        .item(item("Restore stash", GitAction::RestoreStash))
        .separator()
        .item(item("Commit and sync", GitAction::CommitAndSync))
        .item(item("Discard all changes…", GitAction::DiscardAll).danger(true))
        .build(k, layer);
    row()
        .key("git-bar")
        .w_full()
        .min_w(0.0)
        .items_center()
        .gap(2.0)
        .px(8.0)
        .pt(8.0)
        .child(branch)
        .child(spacer())
        .child(sync(
            &icons::DOWN,
            git.behind,
            "git-pull",
            "Pull",
            GitAction::Pull,
        ))
        .child(sync(
            &icons::UP,
            git.ahead,
            "git-push",
            "Push",
            GitAction::Push,
        ))
        .child(menu)
}

fn tabs(s: &App, git: &Git, width: f32, k: &Kit) -> El {
    let changes = match git.files.len() {
        0 => "Changes".to_string(),
        count => format!("Changes {count}"),
    };
    el().w_full().px(12.0).py(8.0).child(
        SegmentedControl::new(
            &[changes.as_str(), "History"],
            Some(usize::from(s.git.history)),
        )
        .key("git-tabs")
        .width(Some(width - 24.0))
        .on_pick(|s: &mut App, index, _| s.git.history = index == 1)
        .build(k),
    )
}

/// A row of the file list. Indexes are those of the session's files.
enum Listed {
    Section(GitSection, usize),
    File(usize),
}

fn listed(git: &Git) -> Vec<Listed> {
    let mut rows = Vec::new();
    for section in [GitSection::Staged, GitSection::Changed, GitSection::New] {
        let files = git.files.iter().enumerate();
        let files = files.filter(|(_, file)| file.section == section);
        let files = files.map(|(index, _)| index).collect::<Vec<_>>();
        if !files.is_empty() {
            rows.push(Listed::Section(section, files.len()));
            rows.extend(files.into_iter().map(Listed::File));
        }
    }
    rows
}

fn files(git: &Git, width: f32, k: &Kit) -> El {
    let rows = listed(git);
    if rows.is_empty() {
        return nothing(
            &glyphs::CIRCLE_CHECK,
            "No changes",
            "Your working tree is clean.",
            k,
        );
    }
    let kit = k.clone();
    list(
        "git-files",
        rows.len(),
        ROW,
        move |git, index| match listed(git).get(index) {
            Some(Listed::Section(section, count)) => section_row(*section, *count, &kit),
            Some(Listed::File(file)) => file_row(git, *file, width, &kit),
            None => el(),
        },
    )
}

/// A list that only builds what is on the screen.
fn list(
    key: &'static str,
    count: usize,
    height: f32,
    build: impl Fn(&Git, usize) -> El + 'static,
) -> El {
    col()
        .key(key)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(8.0)
        .scroll(ScrollSpec::default())
        .child(
            col()
                .key("rows")
                .w_full()
                .growth(GrowthSpec::default())
                .virtual_rows(
                    count,
                    height,
                    |_: &App, index| index.to_string().into(),
                    move |s: &App, index| match &s.stage {
                        Stage::Session(session) => session
                            .git()
                            .map_or_else(el, |git| build(&git, index).w_full()),
                        _ => el(),
                    },
                ),
        )
}

fn section_row(section: GitSection, count: usize, k: &Kit) -> El {
    let (title, label, glyph, action) = match section {
        GitSection::Staged => (
            "Staged",
            "Unstage all",
            &glyphs::MINUS,
            GitAction::UnstageAll,
        ),
        GitSection::Changed => ("Changed", "Stage all", &glyphs::PLUS, GitAction::StageAll),
        GitSection::New => ("New", "Stage all", &glyphs::PLUS, GitAction::StageAll),
    };
    row()
        .h(ROW)
        .items_center()
        .gap(6.0)
        .pl(8.0)
        .pr(4.0)
        .child(
            text(title)
                .font(k.ty.text_xsmall_medium)
                .color(k.c.text_muted),
        )
        .child(
            text(count.to_string())
                .font(k.ty.text_xsmall)
                .color(k.c.text_faint),
        )
        .child(spacer())
        .child(small(glyph, label, action, k))
}

fn small(glyph: &'static Icon, label: &str, action: GitAction, k: &Kit) -> El {
    IconButton::new(glyph)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .label(label)
        .help(label)
        .on_press(move |s: &mut App| s.git(action.clone()))
        .build(k)
        .key(label.to_string())
}

fn is_open(git: &Git, file: &GitFile) -> bool {
    git.diff.as_ref().is_some_and(|diff| {
        !diff.is_commit
            && diff.title == file.path
            && diff.staged == (file.section == GitSection::Staged)
    })
}

fn file_row(git: &Git, index: usize, width: f32, k: &Kit) -> El {
    let file = &git.files[index];
    let mut line = row()
        .key("file")
        .h(ROW)
        .min_w(0.0)
        .items_center()
        .gap(7.0)
        .pl(8.0)
        .pr(4.0)
        .radius(k.radius.md)
        .hover_group()
        .on_press(move |s: &mut App, _: &mut Tx| s.git(GitAction::OpenFile(index)))
        .child(badge(file, k))
        .child(file_name(&file.path, k))
        .child(spacer())
        .child(
            row()
                .key("file-lines")
                .gap(6.0)
                .pr(4.0)
                .group_opacity(1.0, 0.0)
                .children(counts(file.lines, k)),
        );
    line = if is_open(git, file) {
        line.fill(k.c.pressed)
    } else {
        line.hover_fill(k.c.hover)
    };
    let actions = if file.section == GitSection::Staged {
        vec![small(
            &glyphs::MINUS,
            "Unstage",
            GitAction::Unstage(index),
            k,
        )]
    } else {
        vec![
            small(&icons::UNDO, "Discard", GitAction::Discard(index), k),
            small(&glyphs::PLUS, "Stage", GitAction::Stage(index), k),
        ]
    };
    // They take the place of the line counts under the pointer.
    let room = width - 16.0 - 4.0 - ACTION * actions.len() as f32;
    line.child(
        row()
            .key("file-actions")
            .absolute(room, (ROW - ACTION) / 2.0)
            .group_opacity(0.0, 1.0)
            .children(actions),
    )
}

/// The letter Git gives the change, in its color.
fn badge(file: &GitFile, k: &Kit) -> El {
    let (letter, color) = status(file, k);
    el().size(16.0, 16.0)
        .center()
        .radius(4.0)
        .fill(k.alpha(color, 0.16))
        .child(text(letter).font(k.ty.small_medium).color(color))
}

fn status(file: &GitFile, k: &Kit) -> (&'static str, Color) {
    if file.section == GitSection::New {
        return ("N", k.c.success.fg);
    }
    match file.status.chars().next() {
        Some('A') => ("A", k.c.success.fg),
        Some('D') => ("D", k.c.danger.fg),
        Some('R' | 'C') => ("R", k.c.info.fg),
        Some('U') => ("!", k.c.danger.fg),
        _ => ("M", k.c.warning.fg),
    }
}

fn notice(git: &Git, k: &Kit) -> Option<El> {
    if let Some(busy) = &git.busy {
        return Some(
            row()
                .key("git-busy")
                .w_full()
                .min_w(0.0)
                .items_center()
                .gap(8.0)
                .px(16.0)
                .py(6.0)
                .child(Spinner::new().size(12.0).build(k).key("spinner"))
                .child(
                    text(busy.clone())
                        .font(k.ty.ui)
                        .color(k.c.text_muted)
                        .truncate()
                        .min_w(0.0)
                        .grow(1.0),
                )
                .child(
                    Button::new("Stop")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut App| s.git(GitAction::Stop))
                        .build(k)
                        .key("git-stop"),
                ),
        );
    }
    if git.notice.is_empty() {
        return None;
    }
    let color = if git.notice_is_error {
        k.c.danger.fg
    } else {
        k.c.text_muted
    };
    Some(
        el().key("git-notice").w_full().px(16.0).py(8.0).child(
            text(git.notice.clone())
                .font(k.ty.ui)
                .color(color)
                .w_full()
                .wrap()
                .selectable(true),
        ),
    )
}

fn commit_box(s: &App, git: &Git, k: &Kit) -> El {
    let staged = git
        .files
        .iter()
        .filter(|file| file.section == GitSection::Staged)
        .count();
    let commit = match (git.amend, staged) {
        (true, _) => "Amend commit".to_string(),
        (false, 0) => "Commit".to_string(),
        (false, 1) => "Commit 1 file".to_string(),
        (false, count) => format!("Commit {count} files"),
    };
    let ready = git.amend || (staged > 0 && !s.git.message.text.trim().is_empty());
    let submit = |label: &str, variant, action: GitAction, key: &'static str| {
        Button::new(label)
            .variant(variant)
            .disabled(!ready || git.busy.is_some())
            .on_press(move |s: &mut App| s.git(action.clone()))
            .build(k)
            .key(key)
            .grow(1.0)
    };
    col()
        .key("git-commit")
        .w_full()
        .gap(8.0)
        .padding(12.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_muted)
        .child(
            el().key("git-message-box")
                .w_full()
                .padding(2.0)
                .radius(k.radius.lg)
                .fill(k.c.layer_01)
                .border(1.0, k.c.border_base)
                .child(
                    TextArea::new(&s.git.message)
                        .plain()
                        .auto_grow(2, 8)
                        .width(None)
                        .label("Commit message")
                        .placeholder(if git.amend {
                            "New message, or empty to keep the old one"
                        } else {
                            "Describe the change"
                        })
                        .on_edit(|s: &mut App| &mut s.git.message)
                        .on_submit(|s: &mut App, _| s.git(GitAction::Commit))
                        .build(k)
                        .key("git-message"),
                ),
        )
        .child(
            row()
                .key("git-submit")
                .w_full()
                .gap(8.0)
                .child(submit(
                    &commit,
                    ButtonVariant::Contrast,
                    GitAction::Commit,
                    "commit",
                ))
                .child(submit(
                    "Commit & push",
                    ButtonVariant::Neutral,
                    GitAction::CommitAndPush,
                    "commit-push",
                )),
        )
        .child(
            Switch::new(git.amend)
                .key("amend")
                .label("Amend the last commit")
                .on_toggle(|s: &mut App| s.git(GitAction::ToggleAmend))
                .build(k),
        )
}

fn history(git: &Git, k: &Kit) -> El {
    if git.history.is_empty() {
        return nothing(
            &glyphs::CLOCK,
            "No commits yet",
            "They show up here once you commit.",
            k,
        );
    }
    let kit = k.clone();
    let count = git.history.len() + usize::from(git.more_history);
    list(
        "git-history",
        count,
        COMMIT_ROW,
        move |git, index| match git.history.get(index) {
            Some(commit) => commit_row(git, commit, index, &kit),
            None => Button::new("Load older commits")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut App| s.git(GitAction::MoreHistory))
                .build(&kit)
                .key("more-history"),
        },
    )
}

fn commit_row(git: &Git, commit: &GitCommit, index: usize, k: &Kit) -> El {
    let open = git
        .diff
        .as_ref()
        .is_some_and(|diff| diff.is_commit && diff.title.starts_with(&commit.short));
    let mut line = col()
        .key("commit")
        .h(COMMIT_ROW - 2.0)
        .min_w(0.0)
        .justify_center()
        .gap(1.0)
        .px(8.0)
        .radius(k.radius.md)
        .on_press(move |s: &mut App, _: &mut Tx| s.git(GitAction::OpenCommit(index)));
    line = if open {
        line.fill(k.c.pressed)
    } else {
        line.hover_fill(k.c.hover)
    };
    let mut detail = row()
        .w_full()
        .min_w(0.0)
        .items_center()
        .gap(6.0)
        .child(
            text(commit.short.clone())
                .font(k.ty.mono)
                .color(k.c.text_faint),
        )
        .child(
            text(format!("{} · {}", commit.author, commit.date))
                .font(k.ty.text_xsmall)
                .color(k.c.text_muted)
                .truncate()
                .min_w(0.0)
                .shrink(),
        );
    if !commit.refs.is_empty() {
        detail = detail.child(
            el().px(5.0)
                .max_w(110.0)
                .radius(4.0)
                .fill(k.alpha(k.c.text_accent, 0.14))
                .child(
                    text(commit.refs.clone())
                        .font(k.ty.small_medium)
                        .color(k.c.text_accent)
                        .truncate(),
                ),
        );
    }
    line.child(
        text(commit.subject.clone())
            .font(k.ty.ui)
            .color(k.c.text_base)
            .truncate(),
    )
    .child(detail)
}

fn open_diff(s: &App, git: &Git, narrow: bool, k: &Kit) -> El {
    let Some(diff) = &git.diff else {
        let (title, detail) = if git.files.is_empty() && !s.git.history {
            (
                "Nothing to review",
                "Changes show up here as they are made.",
            )
        } else if s.git.history {
            ("No commit open", "Choose one to see what it changed.")
        } else {
            ("No file open", "Choose one to see what changed.")
        };
        return nothing(&icons::BRANCH, title, detail, k);
    };
    let state = &s.git.diff;
    let body = if diff.binary {
        nothing(
            &glyphs::FILE,
            "Binary file",
            "There is no text to compare.",
            k,
        )
    } else if state.files().is_empty() {
        nothing(
            &glyphs::FILE,
            "No text changes",
            "Only its name, mode, or whitespace settings changed.",
            k,
        )
    } else {
        el().key("diff-body").w_full().grow(1.0).min_h(0.0).child(
            DiffView::new(|s: &App| &s.git.diff, |s: &mut App| &mut s.git.diff)
                .key(format!("diff-{}", s.git.shown))
                .scroll_bar(true)
                .header_height(if diff.is_commit { 40.0 } else { 0.0 })
                .build(s, k),
        )
    };
    col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(diff_head(s, git, diff, narrow, k))
        .child(body)
        .children(diff.truncated.then(|| {
            text("This diff is too long to show in full.")
                .key("diff-cut")
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .px(16.0)
                .py(8.0)
        }))
}

/// What is open and what to do with it, in two lines when there is little room.
fn diff_head(s: &App, git: &Git, diff: &GitDiff, narrow: bool, k: &Kit) -> El {
    let files = s.git.diff.files();
    let total = files.iter().fold((0, 0), |(added, removed), file| {
        (added + file.additions(), removed + file.deletions())
    });
    let title = if diff.is_commit {
        text(diff.title.clone())
            .font(k.ty.ui_medium)
            .color(k.c.text_base)
            .truncate()
            .min_w(0.0)
            .shrink()
    } else {
        file_name(&diff.title, k)
    };
    let name = row()
        .key("diff-name")
        .min_w(0.0)
        .shrink()
        .items_center()
        .gap(10.0)
        .child(title)
        .children(counts(Some(total), k));
    let mut line = row().key("diff-actions").items_center().gap(10.0);
    let open = git.files.iter().position(|file| is_open(git, file));
    if let Some(index) = open {
        let button = |label: &str, variant, action: GitAction| {
            Button::new(label)
                .variant(variant)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut App| s.git(action.clone()))
                .build(k)
                .key(format!("open-{label}"))
        };
        line = if git.files[index].section == GitSection::Staged {
            line.child(button(
                "Unstage",
                ButtonVariant::Neutral,
                GitAction::Unstage(index),
            ))
        } else {
            line.child(button(
                "Discard",
                ButtonVariant::Ghost,
                GitAction::Discard(index),
            ))
            .child(button(
                "Stage",
                ButtonVariant::Neutral,
                GitAction::Stage(index),
            ))
        };
    }
    let split = s.git.diff.mode() == DiffMode::Split;
    let ink = if s.git.diff.wrap() {
        k.c.text_accent
    } else {
        k.c.icon_muted
    };
    let wrap = el()
        .key("wrap")
        .size(28.0, 28.0)
        .center()
        .radius(k.radius.md)
        .hover_fill(k.c.hover)
        .help("Wrap long lines")
        .on_press(|s: &mut App, _: &mut Tx| {
            let wrap = s.git.diff.wrap();
            s.git.diff.set_wrap(!wrap);
        })
        .child(icon(&icons::WRAP, 15.0).color(ink));
    let head = |head: El| {
        head.key("diff-head")
            .w_full()
            .min_w(0.0)
            .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_muted)
    };
    line = line.child(wrap);
    if narrow {
        // Two columns of code would not fit either.
        return head(col().px(12.0).py(8.0).gap(6.0))
            .child(name)
            .child(line);
    }
    line = line.child(
        SegmentedControl::new(&["Unified", "Split"], Some(usize::from(split)))
            .key("diff-mode")
            .width(Some(136.0))
            .on_pick(|s: &mut App, index, _| {
                s.git.diff.set_mode(if index == 1 {
                    DiffMode::Split
                } else {
                    DiffMode::Unified
                });
            })
            .build(k),
    );
    head(row().h(48.0).items_center().gap(10.0).px(16.0))
        .child(name)
        .child(spacer())
        .child(line)
}

fn nothing(glyph: &'static Icon, title: &str, detail: &str, k: &Kit) -> El {
    el().key(title.to_string())
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .padding(16.0)
        .center()
        .child(
            col()
                .max_w_full()
                .items_center()
                .gap(4.0)
                .child(icon(glyph, 22.0).color(k.c.icon_faint))
                .child(
                    text(title.to_string())
                        .font(k.ty.ui_medium)
                        .color(k.c.text_base)
                        .pt(6.0),
                )
                .child(
                    text(detail.to_string())
                        .font(k.ty.ui)
                        .color(k.c.text_muted)
                        .align(rune::Align::Center)
                        .wrap(),
                ),
        )
}

/// Asks before changes are thrown away, where a commit is written otherwise.
fn confirm(question: &str, k: &Kit) -> El {
    let button = |label: &str, variant, action: GitAction| {
        Button::new(label)
            .variant(variant)
            .on_press(move |s: &mut App| s.git(action.clone()))
            .build(k)
            .key(format!("confirm-{label}"))
    };
    col()
        .key("git-confirm")
        .w_full()
        .padding(12.0)
        .gap(10.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_muted)
        .child(
            text(question.to_string())
                .font(k.ty.ui)
                .color(k.c.text_base)
                .w_full()
                .wrap()
                .wrap_anywhere(),
        )
        .child(buttons([
            button("Keep", ButtonVariant::Ghost, GitAction::Keep),
            button("Discard", ButtonVariant::Danger, GitAction::Confirm),
        ]))
}

/// The branches to switch to, with a field that finds one or names a new one.
fn branches(s: &App, git: &Git, all: &[String], k: &Kit) -> El {
    let branch = |(index, name): (usize, &String)| {
        let current = *name == git.branch;
        row()
            .key(format!("branch-{index}"))
            .w_full()
            .min_w(0.0)
            .h(ROW)
            .items_center()
            .gap(8.0)
            .px(8.0)
            .radius(k.radius.md)
            .hover_fill(k.c.hover)
            .on_press(move |s: &mut App, _: &mut Tx| s.git(GitAction::SwitchBranch(index)))
            .child(icon(&icons::BRANCH, 14.0).color(k.c.icon_muted))
            .child(
                text(name.clone())
                    .font(k.ty.ui)
                    .color(k.c.text_base)
                    .truncate()
                    .min_w(0.0)
                    .grow(1.0),
            )
            .children(current.then(|| {
                icon(&glyphs::CHECK, 14.0)
                    .color(k.c.text_accent)
                    .key("current")
            }))
    };
    let typed = s.git.branch.text.trim();
    let rows = all
        .iter()
        .enumerate()
        .filter(|(_, name)| name.contains(typed));
    let rows = rows.map(branch).collect::<Vec<_>>();
    let is_new = !typed.is_empty() && !all.iter().any(|name| name == typed);
    let create = is_new.then(|| {
        row()
            .key("create-branch")
            .w_full()
            .min_w(0.0)
            .h(ROW)
            .items_center()
            .gap(8.0)
            .px(8.0)
            .radius(k.radius.md)
            .hover_fill(k.c.hover)
            .on_press(|s: &mut App, _: &mut Tx| create_branch(s))
            .child(icon(&glyphs::PLUS, 14.0).color(k.c.text_accent))
            .child(
                text(format!("Create “{typed}”"))
                    .font(k.ty.ui)
                    .color(k.c.text_accent)
                    .truncate()
                    .min_w(0.0)
                    .shrink(),
            )
    });
    col()
        .key("git-branches")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(
            el().w_full().px(12.0).py(8.0).child(
                TextInput::new(&s.git.branch)
                    .label("Branch")
                    .placeholder("Find or name a branch")
                    .width(None)
                    .on_edit(|s: &mut App| &mut s.git.branch)
                    .on_submit(|s: &mut App, _| create_branch(s))
                    .on_key_preview(|s: &mut App, event, _| {
                        event.key == Key::Escape && s.leave_git_choice()
                    })
                    .build(k)
                    .key("branch-name"),
            ),
        )
        .child(
            col()
                .key("branch-list")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .px(8.0)
                .pb(8.0)
                .scroll(ScrollSpec::default())
                .children(create)
                .children(rows),
        )
}

/// Creates the branch that was typed, or switches to it when it exists.
fn create_branch(s: &mut App) {
    let name = s.git.branch.text.trim().to_string();
    let branches = match &s.stage {
        Stage::Session(session) => session.git().and_then(|git| git.branches),
        _ => None,
    };
    let known = branches.and_then(|all| all.iter().position(|branch| *branch == name));
    match known {
        Some(index) => s.git(GitAction::SwitchBranch(index)),
        None if name.is_empty() => {}
        None => s.git(GitAction::CreateBranch(name)),
    }
}

/// How many files have changes, for the tab that leads here.
pub(crate) fn changed(session: &Session) -> Option<usize> {
    Some(session.git()?.files.len())
}
