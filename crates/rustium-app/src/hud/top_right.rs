//! Top-right island: Undo/Redo, grid and shading, and the window buttons of the frameless window.

use egui::{Align2, Context, vec2};
use rustium_render::RenderPass;

use super::widgets::{self, Look};
use super::{AppCommand, Hud, Intro, MARGIN, Mode, Place, TOP_BAR_HEIGHT, island};
use crate::camera::Projection;
use crate::icons::Icon;
use crate::keymap::Action;
use crate::theme;

fn pass_key(pass: RenderPass) -> &'static str {
    match pass {
        RenderPass::Beauty => "pass-beauty",
        RenderPass::Albedo => "pass-albedo",
        RenderPass::Normal => "pass-normal",
        RenderPass::Depth => "pass-depth",
        RenderPass::Steps => "pass-steps",
    }
}

pub(crate) fn show(ctx: &Context, hud: &mut Hud<'_>) {
    island(
        ctx,
        hud,
        "top-right",
        Place::Anchor(Align2::RIGHT_TOP, vec2(-MARGIN, MARGIN + super::TITLE_HEIGHT)),
        Intro {
            delay: 0.12,
            from: vec2(0.0, -16.0),
        },
        theme::island(),
        |ui, hud| {
            ui.set_height(TOP_BAR_HEIGHT - 8.0);
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if widgets::icon_button(ui, Icon::Search, 32.0, Look::Plain, true)
                    .on_hover_text(format!(
                        "{}{}",
                        hud.tr("command-palette"),
                        hud.settings.keymap.hint(Action::CommandPalette)
                    ))
                    .clicked()
                {
                    hud.ui.command_palette = Some(super::command_palette::CommandPalette::default());
                }
                export_menu(ui, hud);
                widgets::divider(ui, 32.0);
                let can_undo = hud.editor.history.can_undo();
                let can_redo = hud.editor.history.can_redo();
                if widgets::icon_button(ui, Icon::Undo, 32.0, Look::Plain, can_undo)
                    .on_hover_text(format!("{}{}", hud.tr("undo"), hud.settings.keymap.hint(Action::Undo)))
                    .clicked()
                {
                    hud.editor.undo();
                }
                if widgets::icon_button(ui, Icon::Redo, 32.0, Look::Plain, can_redo)
                    .on_hover_text(format!("{}{}", hud.tr("redo"), hud.settings.keymap.hint(Action::Redo)))
                    .clicked()
                {
                    hud.editor.redo();
                }
                widgets::divider(ui, 32.0);
                if hud.ui.mode == Mode::Render {
                    let look = if hud.ui.render.guides { Look::On } else { Look::Plain };
                    if widgets::icon_button(ui, Icon::Guides, 32.0, look, true)
                        .on_hover_text(hud.tr("frame-guides"))
                        .clicked()
                    {
                        hud.ui.render.guides = !hud.ui.render.guides;
                    }
                    let pass_options: Vec<(RenderPass, String)> = RenderPass::ALL
                        .iter()
                        .map(|pass| (*pass, hud.tr(pass_key(*pass))))
                        .collect();
                    widgets::select::select(ui, &mut hud.ui.render.pass, &pass_options);
                } else if hud.ui.mode == Mode::Effects {
                    let look = if hud.ui.effects.snap { Look::On } else { Look::Plain };
                    if widgets::icon_button(ui, Icon::Grid, 32.0, look, true)
                        .on_hover_text(hud.tr("snap-nodes"))
                        .clicked()
                    {
                        hud.ui.effects.snap = !hud.ui.effects.snap;
                    }
                } else {
                    let grid_look = if hud.settings.show_grid { Look::On } else { Look::Plain };
                    if widgets::icon_button(ui, Icon::Grid, 32.0, grid_look, true)
                        .on_hover_text(hud.tr("grid"))
                        .clicked()
                    {
                        hud.settings.show_grid = !hud.settings.show_grid;
                        hud.send(AppCommand::SettingsChanged);
                    }
                    let shading = widgets::dropdown_button(ui, &hud.tr("shading-shaded"));
                    let options = [
                        (None, hud.tr("shading-shaded")),
                        (Some(Projection::Perspective), hud.tr("projection-perspective")),
                        (Some(Projection::Orthographic), hud.tr("projection-orthographic")),
                    ];
                    let items: Vec<widgets::menu::Item> = options
                        .iter()
                        .map(|(projection, label)| match projection {
                            None => widgets::menu::Item::new(label.clone()).selected(true).divider(),
                            Some(projection) => {
                                widgets::menu::Item::new(label.clone()).selected(hud.camera.projection == *projection)
                            }
                        })
                        .collect();
                    egui::Popup::menu(&shading).show(|ui| {
                        ui.set_min_width(170.0);
                        if let Some(picked) = widgets::menu::show(ui, egui::Id::unique("shading-menu"), &items) {
                            if let Some(projection) = options[picked].0 {
                                hud.camera.projection = projection;
                            }
                            ui.close();
                        }
                    });
                }
                widgets::divider(ui, 32.0);
                if widgets::icon_button(ui, Icon::Settings, 32.0, Look::Plain, true)
                    .on_hover_text(hud.tr("menu-settings"))
                    .clicked()
                {
                    hud.ui.settings_section = Some(crate::settings_window::Section::General);
                }
            });
        },
    );
}

/// "Export ▾": the two export formats.
fn export_menu(ui: &mut egui::Ui, hud: &mut Hud<'_>) {
    let button = widgets::dropdown_button(ui, &hud.tr("export"));
    let rows: [(String, fn() -> AppCommand); 2] = [
        (hud.tr("menu-export-vox"), || AppCommand::ExportVox),
        (hud.tr("menu-export-palette"), || AppCommand::ExportPalette),
    ];
    let items: Vec<widgets::menu::Item> = rows
        .iter()
        .map(|(label, _)| widgets::menu::Item::new(label.clone()))
        .collect();
    egui::Popup::menu(&button).show(|ui| {
        ui.set_min_width(240.0);
        if let Some(picked) = widgets::menu::show(ui, egui::Id::unique("export-menu"), &items) {
            hud.send(rows[picked].1());
            ui.close();
        }
    });
}
