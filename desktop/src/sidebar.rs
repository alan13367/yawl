//! Every workspace with its sessions, and the way to settings.

use rune::{Color, El, Icon, Transition, Tx, el, row, text};
use rune_kit::shell::{RowStatus, Sidebar, SidebarRow};
use rune_kit::{
    Button, ButtonSkin, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, MenuItem,
    context_menu, glyphs,
};
use yawl::desktop::{Earlier, Project, Workspace};

use crate::projects::{Deletion, Line, Mark, Notice};
use crate::{App, Stage, icons};

/// Puts the title of a session under the name of its project.
const SESSION_INSET: f32 = 30.0;
const ROW: f32 = 31.0;
const ACTION: f32 = 30.0;

/// What opens a folder in the system's own file manager.
const REVEAL: &str = if cfg!(target_os = "macos") {
    "Show in Finder"
} else {
    "Show in file manager"
};

pub(crate) fn view(s: &App, k: &Kit, layer: &mut Vec<El>) -> El {
    let action = |label: &str, icon: &'static Icon, shortcut: &str| {
        SidebarRow::new(label)
            .icon(icon)
            .detail(shortcut)
            .height(ACTION)
            .select_only()
    };
    let command = |label: &str, icon: &'static Icon, shortcut: &str, command: &'static str| {
        action(label, icon, shortcut)
            .on_select(move |s: &mut App, _| s.command(command))
            .build(k)
            .key(command)
    };
    let mut sidebar = Sidebar::new().label("Workspaces");
    if let Some(notice) = &s.projects.notice {
        sidebar = sidebar.footer(notice_line(notice, k));
    }
    if matches!(s.stage, Stage::Session(_)) {
        let new = action("New session", &glyphs::PLUS, "⌘N")
            .on_select(|s: &mut App, _| s.new_session())
            .build(k)
            .key("new-session");
        sidebar = sidebar
            .header(new)
            .footer(command("Connect a provider", &icons::PLUG, "", "/connect"))
            .footer(command(
                "Control from another device",
                &icons::DEVICE,
                "",
                "/remote",
            ))
            .footer(command("Settings", &icons::GEAR, "⌘,", "/settings"));
    }
    let new_chat = action("New chat", &icons::CHAT, "⇧⌘N")
        .on_select(|s: &mut App, _| s.new_chat())
        .build(k)
        .key("new-chat");
    let open = action("Open project…", &glyphs::FOLDER, "⌘O")
        .on_select(App::choose_project)
        .build(k)
        .key("open-project");
    sidebar = sidebar.header(new_chat).header(open);
    if s.projects.count() == 0 {
        return sidebar.build(k);
    }
    let heading = text("Workspaces")
        .key("workspaces")
        .font(k.ty.text_xsmall_medium)
        .color(k.c.text_faint)
        .px(8.0)
        .pt(12.0);
    let kit = k.clone();
    let list = sidebar
        .header(heading)
        .row_height(ROW)
        .virtual_rows(
            s.projects.count(),
            |s: &App, index| match s.sidebar_line(index) {
                Some(Line::Project { project, .. }) => format!("project-{}", project.folder).into(),
                Some(Line::Session { session, .. }) => format!("session-{}", session.id).into(),
                Some(Line::Fold { project, .. }) => format!("fold-{}", project.folder).into(),
                None => "".into(),
            },
            move |s: &App, index| {
                s.sidebar_line(index)
                    .map_or_else(el, |line| line_of(line, &kit))
            },
        )
        .build(k);
    // Left alone, the inner of the two triggers is as wide as the longest title.
    let list = project_menu(s, list, k, layer).w_full().min_w(0.0);
    session_menu(s, list, k, layer)
}

/// The menu of the workspace that was clicked with the other button.
fn project_menu(s: &App, list: El, k: &Kit, layer: &mut Vec<El>) -> El {
    let menu = s.projects.menu.as_ref();
    let shown = context_menu("project-menu", list, menu.map(|(_, point)| *point));
    let Some((workspace, _)) = menu else {
        return shown.build(k, layer);
    };
    let item = |label: &str, icon: &'static Icon, act: fn(&mut App, &Workspace, &mut Tx)| {
        let workspace = workspace.clone();
        MenuItem::new(label)
            .key(label)
            .icon(icon)
            .on_select_tx(move |s: &mut App, tx| {
                s.projects.menu = None;
                act(s, &workspace, tx);
            })
    };
    let mut remove = item(
        "Remove from sidebar",
        &glyphs::EYE_OFF,
        App::remove_workspace,
    );
    if s.is_at_work(workspace) {
        remove = remove
            .aria_disabled(true)
            .description("A session is still at work");
    }
    let new = if workspace.is_scratch() {
        "New chat"
    } else {
        "New session"
    };
    let reveal = if workspace.is_scratch() {
        "Show scratch folder"
    } else {
        REVEAL
    };
    shown
        .min_width(190.0)
        .item(item(new, &glyphs::PLUS, |s, workspace, _| {
            s.start_in(workspace);
        }))
        .item(item(reveal, &glyphs::FOLDER, |_, workspace, tx| {
            let _ = tx.reveal_path(workspace.path());
        }))
        .separator()
        .item(remove)
        .on_close(|s: &mut App| s.projects.menu = None)
        .build(k, layer)
}

/// Actions for one scratch chat, including explicit file deletion.
fn session_menu(s: &App, list: El, k: &Kit, layer: &mut Vec<El>) -> El {
    let menu = s.projects.session_menu.as_ref();
    let shown = context_menu(
        "scratch-session-menu",
        list,
        menu.map(|(_, _, point)| *point),
    );
    let Some((workspace, id, _)) = menu else {
        return shown.build(k, layer);
    };
    let folder = workspace.session_folder(id);
    let id = id.clone();
    shown
        .min_width(210.0)
        .item(
            MenuItem::new("Show scratch folder")
                .icon(&glyphs::FOLDER)
                .on_select_tx(move |s: &mut App, tx: &mut Tx| {
                    s.projects.session_menu = None;
                    let _ = tx.reveal_path(&folder);
                }),
        )
        .item(
            MenuItem::new("Delete chat and files…")
                .icon(&glyphs::CLOSE)
                .on_select_tx(move |s: &mut App, _: &mut Tx| {
                    s.projects.session_menu = None;
                    s.ask_to_delete_files(&id);
                }),
        )
        .on_close(|s: &mut App| s.projects.session_menu = None)
        .build(k, layer)
}

/// Says what happened to the list, where the eye already is.
fn notice_line(notice: &Notice, k: &Kit) -> El {
    let undo = notice.removal.as_ref().map(|_| {
        Button::new("Undo")
            .variant(ButtonVariant::Neutral)
            .control_size(ControlSize::Small)
            .on_press(App::undo_removal)
            .build(k)
            .key("undo")
    });
    let color = if notice.failed {
        k.c.danger.fg
    } else {
        k.c.text_muted
    };
    row()
        .key("notice")
        .role("status")
        .w_full()
        .min_h(ACTION)
        .pl(8.0)
        .pr(4.0)
        .py(4.0)
        .gap(8.0)
        .items_center()
        .on_hover_change(App::hold_notice)
        .child(
            text(notice.text.clone())
                .font(k.ty.ui)
                .color(color)
                .wrap()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
        .children(undo)
}

fn line_of(line: Line, k: &Kit) -> El {
    match line {
        Line::Project {
            project,
            collapsed,
            mark,
            chosen,
        } => project_row(project, collapsed, mark, chosen, k),
        Line::Session {
            project,
            session,
            open,
            mark,
            deleting,
        } => match deleting {
            Some(deleting) => deletion_row(&project.workspace, session, open, mark, &deleting, k),
            None => session_row(project, session, open, mark, k),
        },
        Line::Fold { project, all } => {
            let label = if all {
                "Show fewer".into()
            } else {
                format!("Show all {}", project.sessions.len())
            };
            let path = project.path().to_path_buf();
            SidebarRow::new(label)
                .title_style(k.ty.small)
                .height(ROW)
                .select_only()
                .on_select(move |s: &mut App, _: &mut Tx| s.toggle_all_sessions(&path))
                .build(k)
                .pl(SESSION_INSET)
        }
    }
}

/// The name opens and closes the project. Its button starts a session there.
fn project_row(
    project: &Project,
    collapsed: bool,
    mark: Option<Mark>,
    chosen: bool,
    k: &Kit,
) -> El {
    let path = project.path().to_path_buf();
    let row = SidebarRow::new(project.name.clone())
        .icon(if collapsed {
            &glyphs::CHEVRON_RIGHT
        } else {
            &glyphs::CHEVRON_DOWN
        })
        .title_style(k.ty.ui_medium)
        .detail(project.sessions.len().to_string())
        .height(ROW)
        .selected(chosen)
        .select_only()
        .on_select(move |s: &mut App, _: &mut Tx| s.toggle_project(&path));
    let workspace = project.workspace.clone();
    let new_label = if workspace.is_scratch() {
        "New chat here"
    } else {
        "New session here"
    };
    let row = match mark {
        Some(mark) => row.status(status(mark, k)),
        None => row.trailing(
            IconButton::new(&glyphs::PLUS)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .label(new_label)
                .help(new_label)
                .on_press(move |s: &mut App| s.start_in(&workspace))
                .build(k)
                .group_opacity(0.0, 1.0),
        ),
    };
    let workspace = project.workspace.clone();
    row.build(k)
        .help(project.folder.clone())
        .on_secondary_press(move |s: &mut App, point, _| {
            s.projects.session_menu = None;
            s.projects.menu = Some((workspace.clone(), point));
        })
}

fn session_row(
    project: &Project,
    session: &Earlier,
    open: bool,
    mark: Option<Mark>,
    k: &Kit,
) -> El {
    let (workspace, id) = (project.workspace.clone(), session.id.clone());
    let row = SidebarRow::new(session.title.clone())
        .detail(session.age.clone())
        .height(ROW)
        .selected(open)
        .select_only()
        .on_select(move |s: &mut App, _: &mut Tx| s.go_to(&workspace, &id));
    let row = match mark {
        Some(mark) => row.status(status(mark, k)),
        None => row,
    };
    let id = session.id.clone();
    let mut shown = row
        .on_close(move |s: &mut App, _: &mut Tx| s.ask_to_delete(&id))
        .build(k)
        .pl(SESSION_INSET);
    if project.workspace.is_scratch() {
        let workspace = project.workspace.clone();
        let id = session.id.clone();
        shown = shown
            .help(workspace.session_folder(&id).to_string_lossy().into_owned())
            .on_secondary_press(move |s: &mut App, point, _| {
                s.projects.menu = None;
                s.projects.session_menu = Some((workspace.clone(), id.clone(), point));
            });
    }
    shown
}

/// A session's line that asks before it deletes. The button comes out of the ✕,
/// which stays where it is and now means no, as do the rest of the line and
/// leaving it. So a double click on the ✕ deletes nothing.
fn deletion_row(
    workspace: &Workspace,
    session: &Earlier,
    open: bool,
    mark: Option<Mark>,
    deletion: &Deletion,
    k: &Kit,
) -> El {
    let working = matches!(mark, Some(Mark::Alive | Mark::Running | Mark::Asking));
    let label = match (working, deletion.files, workspace.is_scratch()) {
        (true, true, _) => "Stop & delete chat and files",
        (false, true, _) => "Delete chat and files",
        (true, false, true) => "Stop & delete chat",
        (false, false, true) => "Delete chat",
        (true, false, false) => "Stop & delete",
        (false, false, false) => "Delete",
    };
    let (workspace, id) = (workspace.clone(), session.id.clone());
    let files = deletion.files;
    // Solid, because this one cannot be taken back.
    let skin = ButtonSkin::for_variant(k, ButtonVariant::Danger)
        .fill(Color::srgb_u8(204, 44, 48))
        .ink(Color::WHITE);
    let delete = Button::new(label)
        .skin(skin)
        .control_size(ControlSize::Small)
        .on_press(move |s: &mut App, tx: &mut Tx| {
            if files {
                s.delete_session_and_files(&workspace, &id, tx);
            } else {
                s.delete_session(&workspace, &id, tx);
            }
        })
        .build(k)
        .key("delete")
        .transition(Transition::offset(14.0, 0.0).combined(Transition::opacity()));
    SidebarRow::new(session.title.clone())
        .height(ROW)
        .selected(open)
        .select_only()
        .trailing(delete)
        .on_select(|s: &mut App, _: &mut Tx| {
            s.keep_session();
        })
        .on_close(|s: &mut App, _: &mut Tx| {
            s.keep_session();
        })
        .build(k)
        .pl(SESSION_INSET)
        .on_hover_change(|s: &mut App, inside, _| {
            if !inside {
                s.keep_session();
            }
        })
}

fn status(mark: Mark, k: &Kit) -> RowStatus {
    match mark {
        Mark::Alive => RowStatus::Other(el().size(6.0, 6.0).radius(3.0).fill(k.c.icon_faint)),
        Mark::Running => RowStatus::Busy,
        Mark::Done => RowStatus::Unread,
        Mark::Asking => RowStatus::Attention,
    }
}
