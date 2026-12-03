//! Ctrl K: a search box over every action, each with its shortcut. Enter runs the highlighted one.

use egui::{Align2, Context, Id, Key, Order, ScrollArea, Sense, UiBuilder, vec2};

use super::commands::Command;
use super::widgets::chip::kbd;
use super::{Glass, Hud};
use crate::keymap::{Action, Scope};
use crate::theme;

const WIDTH: f32 = 520.0;
const ROWS: usize = 9;

/// One row of the palette: a keyboard action or a shortcut-less command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Entry {
    Action(Action),
    Command(Command),
}

/// State of the open palette.
#[derive(Debug, Default, Clone)]
pub(crate) struct CommandPalette {
    pub(crate) query: String,
    pub(crate) highlighted: usize,
}

/// Actions run from the palette, newest first; they head the list while the query is empty.
pub(crate) const RECENT_LIMIT: usize = 5;

/// How well `query` matches `text` as an in-order, case-insensitive subsequence; higher is better. Hits at the start
/// of a word and in a row score more. `None` when some letter is missing.
pub(crate) fn score(query: &str, text: &str) -> Option<i32> {
    let text: Vec<char> = text.to_lowercase().chars().collect();
    let mut at = 0;
    let mut total = 0;
    let mut previous: Option<usize> = None;
    for wanted in query.to_lowercase().chars().filter(|c| !c.is_whitespace()) {
        let found = (at..text.len()).find(|&i| text[i] == wanted)?;
        total += 1;
        if found == 0 || !text[found - 1].is_alphanumeric() {
            total += 6;
        }
        if previous.is_some_and(|p| p + 1 == found) {
            total += 4;
        }
        total -= i32::try_from(found - at).unwrap_or(0).min(3);
        previous = Some(found);
        at = found + 1;
    }
    Some(total)
}

/// Entries that match `query` in `scope`, best first; with an empty query all of them in Settings order, recent first.
pub(crate) fn matches(hud: &Hud<'_>, query: &str, scope: Scope) -> Vec<(Entry, String)> {
    let recent = &hud.ui.recent_actions;
    let actions = Action::all()
        .iter()
        .copied()
        .filter(|action| *action != Action::CommandPalette && action.scope().applies_in(scope))
        .map(|action| (Entry::Action(action), action_label(hud, action)));
    let commands = Command::all()
        .into_iter()
        .filter(|command| command.available(hud.ui.mode))
        .map(|command| (Entry::Command(command), command.label(hud)));
    let mut found: Vec<(i32, Entry, String)> = actions
        .chain(commands)
        .filter_map(|(entry, label)| {
            let points = if query.trim().is_empty() {
                recent
                    .iter()
                    .position(|r| *r == entry)
                    .map_or(0, |at| 100 - i32::try_from(at).unwrap_or(0))
            } else {
                score(query, &label)?
            };
            Some((points, entry, label))
        })
        .collect();
    found.sort_by_key(|(points, ..)| -points);
    found.into_iter().map(|(_, entry, label)| (entry, label)).collect()
}

pub(super) fn action_label(hud: &Hud<'_>, action: Action) -> String {
    match action.slot_number() {
        Some(slot) => hud.i18n.tr_args(
            action.message_key(),
            &[("slot", fluent_bundle::FluentValue::from(i64::from(slot)))],
        ),
        None => hud.tr(action.message_key()),
    }
}

/// Draws the palette when open and returns the action to run.
pub(crate) fn show(ctx: &Context, hud: &mut Hud<'_>, scope: Scope) -> Option<Entry> {
    let mut state = hud.ui.command_palette.take()?;
    let list = matches(hud, &state.query, scope);
    let total = matches(hud, "", scope).len();
    let screen = ctx.content_rect();
    hud.glass.push(Glass {
        rect: screen,
        radius: 0.0,
    });
    let (down, up, enter, escape) = ctx.input_mut(|i| {
        (
            i.consume_key(egui::Modifiers::NONE, Key::ArrowDown),
            i.consume_key(egui::Modifiers::NONE, Key::ArrowUp),
            i.consume_key(egui::Modifiers::NONE, Key::Enter),
            i.consume_key(egui::Modifiers::NONE, Key::Escape),
        )
    });
    if down && !list.is_empty() {
        state.highlighted = (state.highlighted + 1) % list.len();
    }
    if up && !list.is_empty() {
        state.highlighted = (state.highlighted + list.len() - 1) % list.len();
    }
    state.highlighted = state.highlighted.min(list.len().saturating_sub(1));
    let mut chosen = enter
        .then(|| list.get(state.highlighted).map(|(entry, _)| *entry))
        .flatten();
    let mut close = escape || (enter && chosen.is_none());

    egui::Area::new(Id::unique("command-palette"))
        .order(Order::Foreground)
        .anchor(Align2::CENTER_TOP, vec2(0.0, screen.height() * 0.14))
        .show(ctx, |ui| {
            theme::island().show(ui, |ui| {
                ui.set_width(WIDTH);
                let before = state.query.clone();
                let input = ui.add(
                    egui::TextEdit::singleline(&mut state.query)
                        .hint_text(hud.tr("command-palette-search"))
                        .desired_width(f32::INFINITY),
                );
                input.request_focus();
                if state.query != before {
                    state.highlighted = 0;
                }
                ui.add_space(6.0);
                ui.label(super::widgets::muted(format!("{} / {}", list.len(), total)));
                if list.is_empty() {
                    ui.label(super::widgets::muted(hud.tr("command-palette-empty")));
                }
                ScrollArea::vertical().max_height(ROWS as f32 * 30.0).show(ui, |ui| {
                    for (index, (entry, label)) in list.iter().enumerate() {
                        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
                        if index == state.highlighted {
                            ui.painter()
                                .rect_filled(rect, theme::metrics::RADIUS_CONTROL, theme::active());
                            ui.scroll_to_rect(rect, None);
                        } else if response.hovered() {
                            ui.painter()
                                .rect_filled(rect, theme::metrics::RADIUS_CONTROL, theme::hover());
                        }
                        ui.painter().text(
                            rect.left_center() + vec2(10.0, 0.0),
                            Align2::LEFT_CENTER,
                            label,
                            egui::FontId::proportional(13.0),
                            theme::text(),
                        );
                        if let Entry::Action(action) = entry
                            && let Some(chord) = hud.settings.keymap.chord(*action)
                        {
                            let mut inner = ui.new_child(
                                UiBuilder::new()
                                    .max_rect(rect.shrink2(vec2(8.0, 0.0)))
                                    .layout(egui::Layout::right_to_left(egui::Align::Center)),
                            );
                            for key in chord.to_string().split(' ').rev() {
                                kbd(&mut inner, key);
                            }
                        }
                        if response.clicked() {
                            chosen = Some(*entry);
                        }
                    }
                });
            });
        });
    if let Some(entry) = chosen {
        hud.ui.recent_actions.retain(|r| *r != entry);
        hud.ui.recent_actions.insert(0, entry);
        hud.ui.recent_actions.truncate(RECENT_LIMIT);
    }
    close |= chosen.is_some();
    if !close {
        hud.ui.command_palette = Some(state);
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::score;

    #[test]
    fn subsequence_matching() {
        assert!(score("sv", "Save").is_some());
        assert!(score("zz", "Save").is_none());
        assert!(score("", "Save").is_some());
    }

    #[test]
    fn word_starts_and_runs_win() {
        let start = score("se", "Settings").unwrap();
        let middle = score("se", "Close").unwrap();
        assert!(start > middle);
        assert!(score("sa", "Save as").unwrap() > score("sa", "Disable").unwrap());
    }
}
