//! Pairing with another device, and giving the window back its control.

use rune::{El, Pixels, SurfaceFit, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Kit};
use yawl::desktop::{QrCode, Remote};

use crate::{App, card};

/// Pixels per module, and modules of light border.
const MODULE: usize = 6;
const BORDER: usize = 3;

pub(crate) fn view(s: &App, remote: &Remote, k: &Kit) -> El {
    let (title, detail) = match (&remote.peer, remote.controlled) {
        (Some(peer), true) => (
            format!("{peer} controls this session"),
            "Both screens show the same conversation.",
        ),
        (None, true) => (
            "Another device controls this session".into(),
            "Both screens show the same conversation.",
        ),
        _ => (
            "Control this session from another device".into(),
            "Scan the code with a device on your Tailscale network.",
        ),
    };
    let stop = if remote.controlled {
        "Take back control"
    } else {
        "Stop"
    };
    let mut line = row().w_full().padding(16.0).gap(16.0).items_center();
    if let Some((_, pixels)) = &s.pairing {
        line = line.child(
            el().size(148.0, 148.0)
                .radius(k.radius.md)
                .pixels_fit(pixels, SurfaceFit::Fit),
        );
    }
    let invite = remote.invite.as_ref();
    let address = match invite {
        Some(invite) => format!(
            "Or open http://{} and enter {}.",
            remote.address, invite.code
        ),
        None => remote.address.clone(),
    };
    let copy = invite.map(|invite| {
        let link = invite.link.clone();
        Button::new("Copy link")
            .variant(ButtonVariant::Ghost)
            .help("Copy the link that opens and pairs in one step")
            .on_press(move |_: &mut App, tx: &mut Tx| tx.copy(link.clone()))
            .build(k)
            .key("copy-link")
    });
    let muted = |content: String| {
        text(content)
            .font(k.ty.ui)
            .color(k.c.text_muted)
            .w_full()
            .wrap()
            .selectable(true)
    };
    card(k).child(
        line.child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(8.0)
                .child(text(title).font(k.ty.body_medium).color(k.c.text_base))
                .child(muted(detail.into()))
                .child(muted(address)),
        )
        .children(copy)
        .child(
            Button::new(stop)
                .variant(ButtonVariant::Neutral)
                .on_press(|s: &mut App| {
                    if let Some(session) = s.session() {
                        session.stop_remote();
                    }
                })
                .build(k)
                .key("stop-remote"),
        ),
    )
}

/// The code as an image, black on white in both themes.
pub(crate) fn pixels(code: &QrCode) -> Pixels {
    let side = (code.size + 2 * BORDER) * MODULE;
    let mut rgba = vec![255; side * side * 4];
    for (index, pixel) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let module = |position: usize| {
            let module = (position / MODULE).checked_sub(BORDER)?;
            (module < code.size).then_some(module)
        };
        let dark = module(index / side)
            .zip(module(index % side))
            .and_then(|(row, column)| code.dark.get(row * code.size + column));
        if dark == Some(&true) {
            pixel[..3].fill(0);
        }
    }
    let side = side as u32;
    Pixels::from_rgba(side, side, rgba)
}
