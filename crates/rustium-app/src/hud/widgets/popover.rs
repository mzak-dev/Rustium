//! A popover: a floating island anchored to a point that fades and slides in when it opens and out when it closes.
//! Esc asks to close it. The caller owns the open flag, so what is inside can close the popover too.

use egui::{Align2, Context, Id, Key, Order, Pos2, Rect, Ui, vec2};

use crate::theme;

/// How far the island slides while it fades, in points.
const SLIDE: f32 = 10.0;

/// What a frame of a [`popover`] reports.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Outcome {
    /// The island's rectangle, for the glass pass; `None` while the popover is closed.
    pub rect: Option<Rect>,
    /// Esc was pressed while the popover was open: the caller should close it.
    pub escaped: bool,
}

/// Shows `body` in an island whose `pivot` corner sits at `anchor` while `open` is set. `seconds` is the length of the
/// fade (0 for none). The island is drawn above the HUD, and nothing is drawn once it has faded out.
pub(crate) fn popover(
    ctx: &Context,
    id: impl std::hash::Hash + std::fmt::Debug,
    open: bool,
    seconds: f32,
    anchor: Pos2,
    pivot: Align2,
    body: impl FnOnce(&mut Ui),
) -> Outcome {
    let escaped = open && ctx.input(|input| input.key_pressed(Key::Escape));
    let id = Id::unique(id);
    let openness = ctx.animate_bool_with_time(id.with("openness"), open && !escaped, seconds);
    if openness < 0.01 {
        return Outcome { rect: None, escaped };
    }
    let slide = SLIDE * (1.0 - openness);
    let shown = egui::Area::new(id.with("area"))
        .order(Order::Foreground)
        .pivot(pivot)
        .fixed_pos(anchor + vec2(0.0, slide))
        .show(ctx, |ui| {
            ui.multiply_opacity(openness);
            theme::island().inner_margin(10).show(ui, body);
        });
    Outcome {
        rect: Some(shown.response.rect),
        escaped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[expect(clippy::fn_params_excessive_bools, reason = "two independent inputs of a test frame")]
    fn frame(ctx: &Context, open: bool, escape: bool) -> Outcome {
        let mut input = egui::RawInput::default();
        if escape {
            input.events.push(egui::Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
        }
        let mut outcome = Outcome::default();
        let mut output = ctx.run_ui(input, |ui| {
            outcome = popover(
                ui.ctx(),
                "test",
                open,
                0.0,
                Pos2::new(100.0, 100.0),
                Align2::CENTER_BOTTOM,
                |ui| {
                    ui.label("inside");
                },
            );
        });
        output.textures_delta.clear();
        outcome
    }

    #[test]
    fn it_draws_only_while_open_and_reports_escape() {
        let ctx = Context::default();
        assert_eq!(frame(&ctx, false, false).rect, None);
        let open = frame(&ctx, true, false);
        let rect = open.rect.expect("open popover has a rectangle");
        assert!(rect.width() > 0.0 && !open.escaped);
        let closing = frame(&ctx, true, true);
        assert!(closing.escaped);
        assert_eq!(closing.rect, None, "with no fade it is gone at once");
    }
}
