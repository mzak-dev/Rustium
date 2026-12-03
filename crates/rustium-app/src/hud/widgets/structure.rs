//! Layout pieces of the Inspector: collapsible `PropertySection` and `PropertyRow`.

use egui::{Align, Layout, RichText, Ui};

use crate::theme;

/// Below this width a row stacks its label above the field.
pub(crate) const STACK_BELOW: f32 = 260.0;

/// Whether a row of `width` puts the label above the field.
pub(crate) fn stacked(width: f32) -> bool {
    width < STACK_BELOW
}

/// A titled section the user can fold; the open state lives in egui memory under `id`.
pub(crate) fn property_section<R>(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    title: &str,
    default_open: bool,
    body: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let header = egui::CollapsingHeader::new(RichText::new(title).font(theme::bold(12.0)).color(theme::soft()))
        .id_salt(id)
        .default_open(default_open);
    header.show(ui, body).body_returned
}

/// A label and its field: side by side when there is room, stacked otherwise.
pub(crate) fn property_row<R>(ui: &mut Ui, label: &str, field: impl FnOnce(&mut Ui) -> R) -> R {
    let label = RichText::new(label).color(theme::muted());
    if stacked(ui.available_width()) {
        ui.vertical(|ui| {
            ui.label(label);
            field(ui)
        })
        .inner
    } else {
        ui.horizontal(|ui| {
            ui.label(label);
            ui.with_layout(Layout::right_to_left(Align::Center), field).inner
        })
        .inner
    }
}

/// A floating panel in the DS island frame (the glass blur behind it is registered by the caller through `Hud::glass`).
pub(crate) fn island<R>(ui: &mut Ui, body: impl FnOnce(&mut Ui) -> R) -> R {
    theme::island().show(ui, body).inner
}

/// One item of a [`status_bar`]: a muted label and its value.
pub(crate) struct StatusItem<'a> {
    pub(crate) label: &'a str,
    pub(crate) value: String,
}

/// A single line of `label value` pairs separated by dividers (voxel count, selection size, samples).
pub(crate) fn status_bar(ui: &mut Ui, items: &[StatusItem<'_>]) {
    ui.horizontal(|ui| {
        for (index, item) in items.iter().enumerate() {
            if index > 0 {
                super::divider(ui, 14.0);
            }
            ui.label(super::muted(item.label).size(11.0));
            ui.label(super::mono(item.value.clone(), 11.0));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::stacked;

    #[test]
    fn narrow_rows_stack() {
        assert!(stacked(240.0));
        assert!(!stacked(260.0));
        assert!(!stacked(400.0));
    }
}
