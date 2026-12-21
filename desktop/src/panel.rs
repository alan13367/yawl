//! What the panels beside the conversation have in common.

use rune::{Color, El, Icon, Tx, col, el, icon, row, spacer, text};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, Kit, Spinner, glyphs};

use crate::App;

/// The space at the sides of a panel.
pub(crate) const MARGIN: f32 = 14.0;

/// The title line. `back` leads from one open item to the list.
pub(crate) fn header(
    title: &str,
    note: Option<String>,
    back: Option<fn(&mut App)>,
    actions: Vec<El>,
    k: &Kit,
) -> El {
    let button = |glyph, label: &str, key: &str, act: fn(&mut App)| {
        IconButton::new(glyph)
            .variant(IconButtonVariant::GhostMuted)
            .control_size(ControlSize::Small)
            .label(label)
            .help(label)
            .on_press(move |s: &mut App, _: &mut Tx| act(s))
            .build(k)
            .key(key.to_string())
    };
    row()
        .key("panel-header")
        .w_full()
        .min_w(0.0)
        .h(52.0)
        .items_center()
        .gap(6.0)
        .pl(if back.is_some() { 8.0 } else { MARGIN })
        .pr(8.0)
        .children(back.map(|act| button(&glyphs::CHEVRON_LEFT, "Back to the list", "back", act)))
        .child(
            text(title.to_string())
                .font(k.ty.body_medium)
                .color(k.c.text_base)
                .truncate()
                .min_w(0.0)
                .shrink(),
        )
        .children(note.map(|note| text(note).font(k.ty.ui).color(k.c.text_faint).pl(4.0)))
        .child(spacer())
        .children(actions)
        .child(button(
            &glyphs::CLOSE,
            "Close the panel",
            "close-panel",
            App::close_panel,
        ))
}

/// How something in a list is doing.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mark {
    Waiting,
    Busy,
    Done,
    Stopped,
    Failed,
}

pub(crate) fn mark(mark: Mark, k: &Kit) -> El {
    let still = |glyph: &'static Icon, color: Color| icon(glyph, 15.0).color(color);
    let shown = match mark {
        Mark::Busy => Spinner::new()
            .size(14.0)
            .color(k.c.text_accent)
            .build(k)
            .key("busy"),
        Mark::Waiting => still(&glyphs::CLOCK, k.c.icon_faint),
        Mark::Done => still(&glyphs::CIRCLE_CHECK, k.c.success.fg),
        Mark::Stopped => still(&glyphs::MINUS, k.c.icon_muted),
        Mark::Failed => still(&glyphs::CIRCLE_X, k.c.danger.fg),
    };
    el().size(16.0, 16.0).center().child(shown)
}

/// Said in the middle of an empty panel.
pub(crate) fn empty(title: &str, detail: &str, k: &Kit) -> El {
    let line = |content: &str| {
        text(content.to_string())
            .font(k.ty.ui)
            .color(k.c.text_muted)
            .align(rune::Align::Center)
            .wrap()
    };
    el().w_full().grow(1.0).px(32.0).center().child(
        col()
            .items_center()
            .gap(4.0)
            .child(line(title).font(k.ty.ui_medium).color(k.c.text_base))
            .child(line(detail)),
    )
}
