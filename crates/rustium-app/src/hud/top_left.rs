//! Top-left island: the Mode switch. Dragging it moves the window.

use egui::{Align2, Context, PopupCloseBehavior, vec2};

use super::widgets::{self, Look};
use super::{AppCommand, Hud, Intro, MARGIN, Mode, Place, TOP_BAR_HEIGHT, island};
use crate::keymap::Action;
use crate::settings_window::Section;
use crate::theme;

pub(crate) fn show(ctx: &Context, hud: &mut Hud<'_>) {
    let response = island(
        ctx,
        hud,
        "top-left",
        Place::Anchor(Align2::LEFT_TOP, vec2(MARGIN, MARGIN + super::TITLE_HEIGHT)),
        Intro {
            delay: 0.0,
            from: vec2(0.0, -16.0),
        },
        theme::island(),
        |ui, hud| {
            ui.set_height(TOP_BAR_HEIGHT - 8.0);
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let current = hud.ui.mode;
                let look = |mode| if current == mode { Look::On } else { Look::Plain };
                if widgets::text_button(ui, &hud.tr("mode-model"), 32.0, look(Mode::Model), true).clicked() {
                    hud.editor.release();
                    // Coming from World, edit the Model that is selected.
                    if hud.ui.mode == Mode::World
                        && let [node] = hud.editor.node_selection[..]
                    {
                        hud.editor.step_in(node);
                    }
                    hud.editor.tool = crate::editor::Tool::Attach;
                    hud.ui.mode = Mode::Model;
                }
                if widgets::text_button(ui, &hud.tr("mode-world"), 32.0, look(Mode::World), true).clicked() {
                    hud.editor.release();
                    // World works on whole Models: leave the Model that has the Focus and pick Select.
                    while hud.editor.focus_is_model() && hud.editor.step_out() {}
                    hud.editor.tool = crate::editor::Tool::SelectBox;
                    hud.ui.mode = Mode::World;
                }
                // The node editor is advanced: it only shows in the switch while open, and opens from the command
                // palette ("Material nodes…").
                if current == Mode::Effects {
                    widgets::text_button(ui, &hud.tr("mode-effects"), 32.0, Look::On, true);
                }
                if widgets::text_button(ui, &hud.tr("mode-render"), 32.0, look(Mode::Render), true).clicked()
                    && hud.ui.mode != Mode::Render
                {
                    hud.editor.release();
                    hud.ui.render.enter(hud.camera);
                    hud.ui.mode = Mode::Render;
                }
            });
        },
    );
    // Empty parts of the island act as the title bar (of the desktop window; a page cannot be moved).
    let drag = response.response;
    if !crate::DESKTOP {
        return;
    }
    if drag.double_clicked() {
        hud.send(AppCommand::ToggleMaximize);
    } else if drag.drag_started() {
        hud.send(AppCommand::DragWindow);
    }
}

/// What a row of the main menu does.
#[derive(Clone, Copy)]
enum Entry {
    Send(fn() -> AppCommand),
    Settings,
    StartScreen,
}

pub(super) fn main_menu(button: &egui::Response, hud: &mut Hud<'_>) {
    let key = |action: Action| hud.settings.keymap.label(action);
    let mut rows: Vec<(widgets::menu::Item, Entry)> = vec![
        (
            widgets::menu::Item::new(hud.tr("menu-new")).hint(key(Action::NewScene)),
            Entry::Send(|| AppCommand::NewScene),
        ),
        (
            widgets::menu::Item::new(hud.tr("menu-open")).hint(key(Action::OpenFile)),
            Entry::Send(|| AppCommand::Open(None)),
        ),
        (
            widgets::menu::Item::new(hud.tr("menu-save")).hint(key(Action::SaveFile)),
            Entry::Send(|| AppCommand::Save),
        ),
        (
            widgets::menu::Item::new(hud.tr("menu-save-as"))
                .hint(key(Action::SaveFileAs))
                .divider(),
            Entry::Send(|| AppCommand::SaveAs),
        ),
        (
            widgets::menu::Item::new(hud.tr("menu-import-vox")),
            Entry::Send(|| AppCommand::ImportVox),
        ),
        (
            widgets::menu::Item::new(hud.tr("menu-import-palette")),
            Entry::Send(|| AppCommand::ImportPalette),
        ),
        (
            widgets::menu::Item::new(hud.tr("menu-export-vox")),
            Entry::Send(|| AppCommand::ExportVox),
        ),
        (
            widgets::menu::Item::new(hud.tr("menu-export-palette")).divider(),
            Entry::Send(|| AppCommand::ExportPalette),
        ),
    ];
    // Luau scripts are desktop only.
    if crate::DESKTOP {
        rows.push((
            widgets::menu::Item::new(hud.tr("menu-run-script")).divider(),
            Entry::Send(|| AppCommand::RunScript),
        ));
    }
    let start_screen = widgets::menu::Item::new(hud.tr("menu-start-screen"));
    rows.push((
        widgets::menu::Item::new(hud.tr("menu-settings")).hint(key(Action::OpenSettings)),
        Entry::Settings,
    ));
    // A page is closed with its tab.
    if crate::DESKTOP {
        rows.push((start_screen.divider(), Entry::StartScreen));
        rows.push((
            widgets::menu::Item::new(hud.tr("menu-quit")).hint("Alt F4"),
            Entry::Send(|| AppCommand::Quit),
        ));
    } else {
        rows.push((start_screen, Entry::StartScreen));
    }
    let items: Vec<widgets::menu::Item> = rows.iter().map(|(item, _)| item.clone()).collect();
    egui::Popup::menu(button)
        .close_behavior(PopupCloseBehavior::CloseOnClick)
        .show(|ui| {
            ui.set_min_width(240.0);
            let Some(picked) = widgets::menu::show(ui, egui::Id::unique("main-menu"), &items) else {
                return;
            };
            match rows[picked].1 {
                Entry::Send(command) => hud.send(command()),
                Entry::Settings => hud.ui.settings_section = Some(Section::General),
                Entry::StartScreen => {
                    hud.ui.splash_open = true;
                    hud.ui.splash_opened_at = None;
                }
            }
            ui.close();
        });
}
