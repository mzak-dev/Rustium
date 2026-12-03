//! A modal dialog: a scrim over the window, a card with a title and a close button, Esc or a click outside closes it.

use egui::{Align2, Context, Id, Key, Order, Sense, Ui, vec2};

use super::{Look, icon_button};
use crate::icons::Icon;
use crate::theme;

/// Shows `body` in a centred card of `width` while `open` is set. Returns the card's rectangle so the caller can
/// register it with the glass pass, or `None` when the dialog is closed.
pub(crate) fn dialog(
    ctx: &Context,
    id: impl std::hash::Hash + std::fmt::Debug,
    title: &str,
    width: f32,
    open: &mut bool,
    body: impl FnOnce(&mut Ui),
) -> Option<egui::Rect> {
    if !*open {
        return None;
    }
    if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Escape)) {
        *open = false;
        return None;
    }
    let id = Id::unique(id);
    let screen = ctx.content_rect();
    let scrim = egui::Area::new(id.with("scrim"))
        .order(Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, response) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(rect, 0, theme::scrim());
            response
        })
        .inner;
    let mut close = scrim.clicked();
    let card = egui::Area::new(id.with("card"))
        .order(Order::Tooltip)
        .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            theme::island().show(ui, |ui| {
                ui.set_width(width);
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(title)
                            .font(theme::bold(15.0))
                            .color(theme::text_strong()),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if icon_button(ui, Icon::Close, 24.0, Look::Plain, true).clicked() {
                            close = true;
                        }
                    });
                });
                ui.add_space(6.0);
                body(ui);
            });
        });
    if close {
        *open = false;
    }
    Some(card.response.rect)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(ctx: &Context, input: egui::RawInput, open: &mut bool) -> Option<egui::Rect> {
        let mut rect = None;
        let mut output = ctx.run_ui(input, |ui| {
            rect = dialog(ui.ctx(), "test", "Title", 200.0, open, |ui| {
                ui.label("body");
            });
        });
        output.textures_delta.clear();
        rect
    }

    #[test]
    fn open_dialog_has_a_card_and_closed_one_has_none() {
        let ctx = Context::default();
        let mut open = false;
        assert!(frame(&ctx, egui::RawInput::default(), &mut open).is_none());
        open = true;
        let rect = frame(&ctx, egui::RawInput::default(), &mut open);
        assert!(rect.is_some_and(|rect| rect.width() >= 200.0));
        assert!(open);
    }

    #[test]
    fn escape_closes_it() {
        let ctx = Context::default();
        let mut open = true;
        let mut input = egui::RawInput::default();
        input.events.push(egui::Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        frame(&ctx, input, &mut open);
        assert!(!open);
    }
}
