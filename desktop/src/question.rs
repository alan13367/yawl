//! A question the model asks, in place of the composer.

use rune::{El, Key, KeyEvent, Tx, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, Kit, TextArea};
use yawl::desktop::{Choice, Question};

use crate::{App, Stage, buttons, card};

pub(crate) fn view(s: &App, question: &Question, k: &Kit) -> El {
    let mut title = row().w_full().items_center().gap(8.0);
    if question.count > 1 {
        title = title.child(
            text(format!("{} of {}", question.number, question.count))
                .font(k.ty.small)
                .color(k.c.text_faint),
        );
    }
    title = title.child(spacer());
    if let Some(remaining) = question.remaining {
        let note = format!("Takes the recommended answer in {}s", remaining.as_secs());
        title = title
            .child(text(note).font(k.ty.small).color(k.c.text_faint))
            .child(
                Button::new("Wait for me")
                    .variant(ButtonVariant::Ghost)
                    .on_press(attend)
                    .build(k)
                    .key("attend"),
            );
    }
    let body = col().w_full().padding(16.0).gap(10.0).child(title).child(
        text(question.text.clone())
            .font(k.ty.body_medium)
            .color(k.c.text_base)
            .w_full()
            .wrap()
            .selectable(true),
    );
    card(k).child(if question.typing {
        body.child(
            TextArea::new(&s.answer)
                .auto_grow(2, 8)
                .width(None)
                .label("Your answer")
                .placeholder("Type your answer")
                .autofocus()
                .on_edit(|s: &mut App| &mut s.answer)
                .on_submit(|s: &mut App, _| answer(s))
                .build(k)
                .key("answer"),
        )
        .child(buttons([
            Button::new("Back")
                .variant(ButtonVariant::Ghost)
                .on_press(back)
                .build(k)
                .key("answer-back"),
            Button::new("Answer")
                .variant(ButtonVariant::Contrast)
                .disabled(s.answer.text.trim().is_empty())
                .on_press(answer)
                .build(k)
                .key("answer-send"),
        ]))
    } else {
        let options = question.options.iter().enumerate();
        body.children(
            options
                .map(|(index, option)| choice(option, index, k))
                .collect::<Vec<_>>(),
        )
    })
}

fn choice(option: &Choice, index: usize, k: &Kit) -> El {
    let mut label = row().w_full().gap(8.0).items_center().child(
        text(option.label.clone())
            .font(k.ty.ui_medium)
            .color(k.c.text_base),
    );
    if option.recommended {
        label = label.child(text("Recommended").font(k.ty.small).color(k.c.text_accent));
    }
    let mut content = col().grow(1.0).min_w(0.0).gap(2.0).child(label);
    if !option.description.is_empty() {
        content = content.child(
            text(option.description.clone())
                .font(k.ty.small)
                .color(k.c.text_muted)
                .w_full()
                .wrap(),
        );
    }
    row()
        .key(format!("option-{index}"))
        .w_full()
        .gap(12.0)
        .items_center()
        .px(12.0)
        .py(8.0)
        .radius(k.radius.md)
        .fill(k.c.layer_02)
        .hover_fill(k.c.layer_03)
        .on_press(move |s: &mut App, _: &mut Tx| choose(s, index))
        .child(
            text((index + 1).to_string())
                .font(k.ty.mono)
                .color(k.c.text_faint),
        )
        .child(content)
}

fn choose(s: &mut App, index: usize) {
    if let Some(session) = s.session() {
        session.answer(index);
    }
}

fn answer(s: &mut App) {
    let answer = s.answer.text.trim().to_string();
    if let Some(session) = s.session()
        && !answer.is_empty()
    {
        session.answer_in_words(&answer);
    }
}

fn back(s: &mut App) {
    if let Some(session) = s.session() {
        session.show_options();
    }
}

fn attend(s: &mut App) {
    if let Some(session) = s.session() {
        session.attend_question();
    }
}

/// Number keys pick an option.
pub(crate) fn key(s: &mut App, event: &KeyEvent) -> bool {
    let Stage::Session(session) = &mut s.stage else {
        return false;
    };
    let Some(question) = session.question().filter(|question| !question.typing) else {
        return false;
    };
    let Key::Text(typed) = &event.key else {
        return false;
    };
    let number = typed.parse::<usize>().ok().and_then(|it| it.checked_sub(1));
    match number.filter(|index| *index < question.options.len()) {
        Some(index) => session.answer(index),
        None => return false,
    }
    true
}
