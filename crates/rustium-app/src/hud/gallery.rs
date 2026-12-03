//! `--ui-gallery`: every component in its states on one window, to check a theme change at a glance.

use egui::{Context, Id, Window};

use super::widgets::chip::{hud_chip, kbd, progress};
use super::widgets::color_field::color_field;
use super::widgets::number_field::{NumberSpec, number_field, vec3_field};
use super::widgets::select::select;
use super::widgets::slider::slider;
use super::widgets::structure::{StatusItem, island, property_row, property_section, status_bar};
use super::widgets::{self, Look};
use crate::icons::Icon;

/// Whether the process was started with `--ui-gallery`.
pub(crate) fn requested() -> bool {
    std::env::args().any(|argument| argument == "--ui-gallery")
}

#[derive(Clone)]
struct State {
    switch: bool,
    checkbox: bool,
    segment: u8,
    number: f64,
    vector: [f64; 3],
    slider: f32,
    choice: u8,
    colour: [u8; 3],
}

impl Default for State {
    fn default() -> Self {
        Self {
            switch: true,
            checkbox: false,
            segment: 1,
            number: 12.5,
            vector: [1.0, 2.0, 3.0],
            slider: 40.0,
            choice: 0,
            colour: [0x3b, 0x82, 0xf6],
        }
    }
}

pub(crate) fn show(ctx: &Context, open: &mut bool) {
    let id = Id::unique("ui-gallery-state");
    let mut state: State = ctx.data(|data| data.get_temp(id)).unwrap_or_default();
    Window::new("UI gallery")
        .open(open)
        .default_width(420.0)
        .show(ctx, |ui| {
            property_section(ui, "gallery-buttons", "Buttons", true, |ui| {
                ui.horizontal(|ui| {
                    for (look, name) in [(Look::Plain, "Plain"), (Look::On, "On"), (Look::Accent, "Accent")] {
                        widgets::text_button(ui, name, 32.0, look, true);
                    }
                    widgets::text_button(ui, "Disabled", 32.0, Look::Plain, false);
                    widgets::icon_button(ui, Icon::Menu, 32.0, Look::Plain, true);
                });
            });
            property_section(ui, "gallery-fields", "Fields", true, |ui| {
                property_row(ui, "Switch", |ui| widgets::switch(ui, &mut state.switch, true));
                property_row(ui, "Checkbox", |ui| {
                    widgets::checkbox(ui, &mut state.checkbox, "Enabled")
                });
                let segments = [(0, "One".to_owned()), (1, "Two".to_owned()), (2, "Three".to_owned())];
                property_row(ui, "Segmented", |ui| {
                    widgets::segmented(ui, &mut state.segment, &segments, true)
                });
                property_row(ui, "Number", |ui| {
                    number_field(
                        ui,
                        "gallery-number",
                        &mut state.number,
                        NumberSpec {
                            unit: " m",
                            ..NumberSpec::default()
                        },
                        96.0,
                    )
                });
                property_row(ui, "Vector", |ui| {
                    vec3_field(ui, "gallery-vector", &mut state.vector, NumberSpec::default())
                });
                property_row(ui, "Slider", |ui| {
                    slider(ui, &mut state.slider, 0.0..=100.0, 1.0, 140.0, "%")
                });
                let choices = [
                    (0, "Beauty".to_owned()),
                    (1, "Albedo".to_owned()),
                    (2, "Normal".to_owned()),
                ];
                property_row(ui, "Select", |ui| select(ui, &mut state.choice, &choices));
                property_row(ui, "Colour", |ui| color_field(ui, "gallery-colour", &mut state.colour));
            });
            property_section(ui, "gallery-readouts", "Read-outs", true, |ui| {
                ui.horizontal(|ui| {
                    kbd(ui, "Ctrl");
                    kbd(ui, "K");
                    hud_chip(ui, "1920 × 1080");
                });
                progress(ui, 0.6, Some("60 %"));
                island(ui, |ui| {
                    status_bar(
                        ui,
                        &[
                            StatusItem {
                                label: "Voxels",
                                value: "1 204".to_owned(),
                            },
                            StatusItem {
                                label: "Selection",
                                value: "4 × 2 × 1".to_owned(),
                            },
                        ],
                    );
                });
            });
        });
    ctx.data_mut(|data| data.insert_temp(id, state));
}

#[cfg(test)]
mod tests {
    use super::show;
    use crate::settings::Settings;
    use crate::theme::{self, Theme};

    /// Every component draws for a few frames in each theme without a panic (egui also asserts on clashing ids).
    #[test]
    fn the_gallery_draws_in_every_theme() {
        for theme_choice in [Theme::Dark, Theme::Amoled, Theme::Light] {
            let ctx = egui::Context::default();
            let settings = Settings {
                theme: theme_choice,
                ..Settings::default()
            };
            theme::install_fonts(&ctx);
            theme::apply_style(&ctx, &settings);
            let mut open = true;
            for _ in 0..3 {
                let mut output = ctx.run_ui(egui::RawInput::default(), |ui| show(ui.ctx(), &mut open));
                output.textures_delta.clear();
            }
            assert!(open);
        }
    }
}
