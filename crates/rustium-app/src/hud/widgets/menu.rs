//! A popup menu with keyboard use: the arrow keys, Home and End move the highlight, Enter or Space picks it, and typing
//! the start of a label jumps to it (type-ahead). Each item can carry a `hint`, such as its shortcut, on the right.

use std::time::{Duration, Instant};

use egui::{Align2, FontId, Id, Key, Sense, Stroke, Ui, vec2};

use super::roving;
use crate::theme;

/// How long a pause ends one typed word and starts the next.
const TYPE_AHEAD_RESET: Duration = Duration::from_millis(900);

/// One row of a [`show`]n menu.
#[derive(Debug, Clone)]
pub(crate) struct Item {
    /// The text of the row.
    pub label: String,
    /// Shown at the right edge, usually a key chord.
    pub hint: Option<String>,
    /// Whether the row carries a check mark.
    pub selected: bool,
    /// Whether the row can be picked.
    pub enabled: bool,
    /// Whether a thin divider follows the row, to group the items.
    pub divider_after: bool,
}

impl Item {
    /// An enabled row without hint or check mark.
    pub(crate) fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            hint: None,
            selected: false,
            enabled: true,
            divider_after: false,
        }
    }

    /// The same row with a hint at its right edge.
    #[must_use]
    pub(crate) fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// The same row with the check mark on or off.
    #[must_use]
    pub(crate) fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// The same row followed by a divider.
    #[must_use]
    pub(crate) fn divider(mut self) -> Self {
        self.divider_after = true;
        self
    }

    /// The same row enabled or not.
    #[must_use]
    pub(crate) fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// The item a typed `buffer` selects: the first enabled one whose label starts with it, ignoring case. A buffer of one
/// letter typed again and again cycles through the items with that initial, starting after `from`.
#[must_use]
pub(crate) fn type_ahead(items: &[Item], buffer: &str, from: Option<usize>) -> Option<usize> {
    let wanted = buffer.to_lowercase();
    let first = wanted.chars().next()?;
    let repeated = wanted.chars().all(|letter| letter == first) && wanted.chars().count() > 1;
    let (prefix, start) = if repeated {
        (first.to_string(), from.map_or(0, |from| from + 1))
    } else {
        (wanted, 0)
    };
    let matches = |index: usize| items[index].enabled && items[index].label.to_lowercase().starts_with(&prefix);
    let count = items.len();
    (0..count)
        .map(|offset| (start + offset) % count.max(1))
        .find(|index| matches(*index))
}

#[derive(Clone, Default)]
struct State {
    highlighted: Option<usize>,
    typed: String,
    last_typed: Option<Instant>,
    /// The row under the pointer in the last frame the menu was drawn, and that frame's number.
    hovered: Option<(usize, u64)>,
}

/// The row of the menu `id` under the pointer, or `None` when the pointer is elsewhere or the menu is closed. Lets
/// a caller preview a choice before it is made.
pub(crate) fn hovered(ui: &Ui, id: Id) -> Option<usize> {
    let now = ui.ctx().cumulative_pass_nr();
    let (index, pass) = ui.data(|data| data.get_temp::<State>(id))?.hovered?;
    (now.saturating_sub(pass) <= 1).then_some(index)
}

/// Draws `items` as menu rows inside a popup `ui` and returns the index of the one picked by click or keyboard.
/// `id` keeps the highlight and the typed text between frames; use one per menu.
pub(crate) fn show(ui: &mut Ui, id: Id, items: &[Item]) -> Option<usize> {
    let mut state = ui.data_mut(|data| data.get_temp::<State>(id)).unwrap_or_default();
    let available: Vec<bool> = items.iter().map(|item| item.enabled).collect();
    if state.highlighted.is_none() {
        state.highlighted = items.iter().position(|item| item.selected && item.enabled);
    }
    let mut picked = None;
    state.hovered = None;

    if let Some(key) = roving::pressed(ui.ctx()) {
        let from = state.highlighted;
        state.highlighted = match (from, key) {
            (None, Key::ArrowDown | Key::Home) => available.iter().position(|ok| *ok),
            (None, Key::ArrowUp | Key::End) => available.iter().rposition(|ok| *ok),
            (Some(from), key) => roving::target(from, &available, key).or(Some(from)),
            _ => None,
        };
    }
    let typed: String = ui.ctx().input(|input| {
        input
            .events
            .iter()
            .filter_map(|event| match event {
                egui::Event::Text(text) if !text.trim().is_empty() => Some(text.as_str()),
                _ => None,
            })
            .collect()
    });
    if !typed.is_empty() {
        let now = Instant::now();
        if state
            .last_typed
            .is_none_or(|then| now.duration_since(then) > TYPE_AHEAD_RESET)
        {
            state.typed.clear();
        }
        state.typed.push_str(&typed);
        state.last_typed = Some(now);
        if let Some(index) = type_ahead(items, &state.typed, state.highlighted) {
            state.highlighted = Some(index);
        }
    }
    let activate = ui.ctx().input_mut(|input| {
        input.consume_key(egui::Modifiers::NONE, Key::Enter) || input.consume_key(egui::Modifiers::NONE, Key::Space)
    });
    if activate
        && let Some(index) = state
            .highlighted
            .filter(|index| items.get(*index).is_some_and(|item| item.enabled))
    {
        picked = Some(index);
    }

    let width = items
        .iter()
        .map(|item| {
            let hint = item
                .hint
                .as_deref()
                .map_or(0.0, |hint| hint.chars().count() as f32 * 7.0 + 24.0);
            item.label.chars().count() as f32 * 7.0 + 44.0 + hint
        })
        .fold(160.0_f32, f32::max);
    for (index, item) in items.iter().enumerate() {
        let sense = if item.enabled { Sense::click() } else { Sense::hover() };
        let (rect, response) = ui.allocate_exact_size(vec2(width, 28.0), sense);
        if response.hovered() && item.enabled {
            state.highlighted = Some(index);
            state.hovered = Some((index, ui.ctx().cumulative_pass_nr()));
        }
        let lit = state.highlighted == Some(index);
        if lit {
            ui.painter().rect_filled(rect, 6, theme::hover());
        } else if item.selected {
            ui.painter().rect_filled(rect, 6, theme::active());
        }
        if item.selected {
            let origin = rect.left_center() + vec2(10.0, 0.0);
            let check = [vec2(0.0, 0.0), vec2(3.0, 3.5), vec2(8.0, -3.5)].map(|offset| origin + offset);
            ui.painter()
                .add(egui::Shape::line(check.to_vec(), Stroke::new(1.6, theme::text())));
        }
        let color = if !item.enabled {
            theme::disabled()
        } else if lit || item.selected {
            theme::text_strong()
        } else {
            theme::text()
        };
        ui.painter().text(
            rect.left_center() + vec2(28.0, 0.0),
            Align2::LEFT_CENTER,
            &item.label,
            FontId::proportional(12.0),
            color,
        );
        if let Some(hint) = &item.hint {
            ui.painter().text(
                rect.right_center() - vec2(10.0, 0.0),
                Align2::RIGHT_CENTER,
                hint,
                FontId::monospace(11.0),
                theme::muted(),
            );
        }
        if response.clicked() {
            picked = Some(index);
        }
        if item.divider_after && index + 1 < items.len() {
            ui.separator();
        }
    }
    ui.data_mut(|data| data.insert_temp(id, state));
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(labels: &[&str]) -> Vec<Item> {
        labels.iter().map(|label| Item::new(*label)).collect()
    }

    #[test]
    fn typing_the_start_of_a_label_jumps_to_it_ignoring_case() {
        let menu = items(&["Clear", "Overcast", "Sunset", "Night"]);
        assert_eq!(type_ahead(&menu, "su", None), Some(2));
        assert_eq!(type_ahead(&menu, "N", Some(0)), Some(3));
        assert_eq!(type_ahead(&menu, "x", None), None);
        assert_eq!(type_ahead(&menu, "", None), None);
    }

    #[test]
    fn disabled_items_are_skipped() {
        let menu = vec![
            Item::new("Save"),
            Item::new("Save as").enabled(false),
            Item::new("Settings"),
        ];
        assert_eq!(type_ahead(&menu, "sa", None), Some(0));
        assert_eq!(type_ahead(&menu, "save a", None), None);
    }

    #[test]
    fn one_letter_typed_again_cycles_through_the_items_with_that_initial() {
        let menu = items(&["Open", "Save", "Settings", "Share"]);
        assert_eq!(type_ahead(&menu, "s", None), Some(1));
        assert_eq!(type_ahead(&menu, "ss", Some(1)), Some(2));
        assert_eq!(type_ahead(&menu, "sss", Some(2)), Some(3));
        assert_eq!(type_ahead(&menu, "ssss", Some(3)), Some(1), "it wraps around");
    }

    #[test]
    fn the_menu_draws_and_keyboard_picks_the_highlighted_item() {
        let ctx = egui::Context::default();
        let menu = vec![
            Item::new("First").hint("Ctrl+1").divider(),
            Item::new("Second").selected(true),
            Item::new("Third").enabled(false),
        ];
        let id = Id::unique("test-menu");
        let frame = |events: Vec<egui::Event>| {
            let mut picked = None;
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                picked = show(ui, id, &menu);
            });
            output.textures_delta.clear();
            picked
        };
        assert_eq!(frame(Vec::new()), None);
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        // The selected item starts highlighted; Up goes to the first, Enter picks it.
        assert_eq!(frame(vec![key(Key::ArrowUp)]), None);
        assert_eq!(frame(vec![key(Key::Enter)]), Some(0));
        // Down stops at the last enabled item, so Enter picks the second.
        assert_eq!(frame(vec![key(Key::ArrowDown), key(Key::ArrowDown)]), None);
        assert_eq!(frame(vec![key(Key::Enter)]), Some(1));
    }

    #[test]
    fn the_row_under_the_pointer_is_reported_while_the_menu_is_drawn() {
        let ctx = egui::Context::default();
        let rows = items(&["One", "Two", "Three"]);
        let frame = |pointer: Option<egui::Pos2>| {
            let mut input = egui::RawInput::default();
            if let Some(pos) = pointer {
                input.events.push(egui::Event::PointerMoved(pos));
            }
            let mut seen = None;
            let mut output = ctx.run_ui(input, |ui| {
                show(ui, Id::unique("hover-test"), &rows);
                seen = hovered(ui, Id::unique("hover-test"));
            });
            output.textures_delta.clear();
            seen
        };
        assert_eq!(frame(None), None);
        // The rows are 28 points tall and stack from the top left of the area.
        let mut found = None;
        for y in (0..90).step_by(4) {
            frame(Some(egui::pos2(40.0, y as f32)));
            if let Some(index) = frame(Some(egui::pos2(40.0, y as f32))) {
                found = Some(found.map_or(vec![index], |mut all: Vec<usize>| {
                    if !all.contains(&index) {
                        all.push(index);
                    }
                    all
                }));
            }
        }
        let all = found.expect("the pointer was over a row at some height");
        assert!(all.len() >= 2, "different heights hit different rows ({all:?})");
    }
}
