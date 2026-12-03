//! The DS Select: a button with the current choice that opens a list, with type-ahead.

use egui::{Response, Ui};

use super::dropdown_button;

/// Draws the select over `options` (value, label); returns true when `value` changed.
pub(crate) fn select<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, String)]) -> bool {
    select_previewing(ui, value, options, &mut None)
}

/// [`select`] that also sets `hovered` to the option under the pointer while the list is open (and to `None`
/// otherwise), so the caller can preview it.
pub(crate) fn select_previewing<T: PartialEq + Copy>(
    ui: &mut Ui,
    value: &mut T,
    options: &[(T, String)],
    hovered: &mut Option<T>,
) -> bool {
    let current = options.iter().position(|(candidate, _)| candidate == value);
    let label = current.map_or("", |index| options[index].1.as_str());
    let button: Response = dropdown_button(ui, label);
    let items: Vec<super::menu::Item> = options
        .iter()
        .map(|(candidate, label)| super::menu::Item::new(label.clone()).selected(candidate == value))
        .collect();
    let menu = button.id.with("select-menu");
    let mut changed = false;
    egui::Popup::menu(&button).show(|ui| {
        ui.set_min_width(button.rect.width().max(160.0));
        if let Some(index) = super::menu::show(ui, menu, &items) {
            *value = options[index].0;
            changed = true;
            ui.close();
        }
    });
    *hovered = super::menu::hovered(ui, menu)
        .and_then(|index| options.get(index))
        .map(|(candidate, _)| *candidate);
    changed
}
