//! The title strip above the top islands: logo and main menu, the document tab, the window title and the window
//! buttons. It has no panel of its own (the mockup draws it straight on the viewport).

use egui::load::SizedTexture;
use egui::{Align2, Context, Image, vec2};

use super::widgets::{self, Look};
use super::{AppCommand, Glass, Hud, Intro, MARGIN, Place, TITLE_HEIGHT, island};
use crate::icons::Icon;
use crate::theme;

pub(crate) fn show(ctx: &Context, hud: &mut Hud<'_>) {
    let bare = egui::Frame::new();
    let left = island(
        ctx,
        hud,
        "title-left",
        Place::Anchor(Align2::LEFT_TOP, vec2(MARGIN, 4.0)),
        Intro {
            delay: 0.0,
            from: vec2(0.0, -16.0),
        },
        bare,
        |ui, hud| {
            ui.set_height(TITLE_HEIGHT - 8.0);
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let logo = SizedTexture::new(hud.logo.id(), vec2(26.0, 26.0));
                let brand = ui
                    .add(egui::Button::image(Image::from_texture(logo)).frame(false))
                    .on_hover_text(hud.tr("start-screen"));
                if brand.clicked() {
                    hud.ui.splash_open = true;
                    hud.ui.splash_opened_at = None;
                }
                let menu_button =
                    widgets::icon_button(ui, Icon::Menu, 28.0, Look::Plain, true).on_hover_text(hud.tr("main-menu"));
                super::top_left::main_menu(&menu_button, hud);
                document_tab(ui, hud);
            });
        },
    );
    bare_glass(hud, &left);

    // The window title, centred; empty strip around it moves the window.
    let name = if hud.ui.document_name.is_empty() {
        hud.tr("untitled")
    } else {
        hud.ui.document_name.clone()
    };
    let screen = ctx.content_rect();
    ctx.layer_painter(egui::LayerId::new(
        egui::Order::Background,
        egui::Id::unique("window-title"),
    ))
    .text(
        egui::pos2(screen.center().x, screen.top() + TITLE_HEIGHT / 2.0),
        Align2::CENTER_CENTER,
        format!("{name} \u{2014} Rustium"),
        theme::bold(12.0),
        theme::soft(),
    );

    // In the browser the page is the window: the tab has its own buttons.
    if !crate::DESKTOP {
        return;
    }
    let right = island(
        ctx,
        hud,
        "title-right",
        Place::Anchor(Align2::RIGHT_TOP, vec2(-MARGIN, 4.0)),
        Intro {
            delay: 0.0,
            from: vec2(0.0, -16.0),
        },
        egui::Frame::new(),
        |ui, hud| {
            ui.set_height(TITLE_HEIGHT - 8.0);
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if widgets::icon_button(ui, Icon::Minimize, 28.0, Look::Plain, true)
                    .on_hover_text(hud.tr("window-minimize"))
                    .clicked()
                {
                    hud.send(AppCommand::Minimize);
                }
                let maximize = widgets::icon_button(ui, Icon::Maximize, 28.0, Look::Plain, true)
                    .on_hover_text(hud.tr("window-maximize"));
                hud.ui.maximize_button = Some(maximize.rect);
                if maximize.clicked() {
                    hud.send(AppCommand::ToggleMaximize);
                }
                if widgets::icon_button(ui, Icon::Close, 28.0, Look::Plain, true)
                    .on_hover_text(hud.tr("window-close"))
                    .clicked()
                {
                    hud.send(AppCommand::Quit);
                }
            });
        },
    );
    bare_glass(hud, &right);
}

/// A panel-less cluster still takes clicks (the window does not drag from it) but must not blur the viewport.
fn bare_glass(hud: &mut Hud<'_>, response: &egui::InnerResponse<()>) {
    hud.glass.pop();
    hud.glass.push(Glass {
        rect: response.response.rect,
        radius: -1.0,
    });
}

/// The open document as a tab (name and a dot while it has unsaved changes) and a `+` that starts a new one.
/// ponytail: one document at a time, so one tab; several tabs need several open scenes.
fn document_tab(ui: &mut egui::Ui, hud: &mut Hud<'_>) {
    let name = if hud.ui.document_name.is_empty() {
        hud.tr("untitled")
    } else {
        hud.ui.document_name.clone()
    };
    let galley = ui
        .painter()
        .layout_no_wrap(name, egui::FontId::monospace(12.0), theme::text_strong());
    let dot = if hud.ui.document_dirty { 14.0 } else { 0.0 };
    let width = (galley.size().x + 40.0 + dot).min(260.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 30.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 7, theme::hover());
    Icon::Cube.paint(
        ui.painter(),
        egui::Rect::from_center_size(rect.left_center() + vec2(15.0, 0.0), egui::Vec2::splat(14.0)),
        theme::soft(),
    );
    ui.painter().galley(
        rect.left_center() + vec2(30.0, -galley.size().y / 2.0),
        galley,
        theme::text_strong(),
    );
    if hud.ui.document_dirty {
        ui.painter()
            .circle_filled(rect.right_center() - vec2(12.0, 0.0), 3.0, hud.accent());
        response.on_hover_text(hud.tr("unsaved-changes"));
    }
    if widgets::icon_button(ui, Icon::Plus, 28.0, Look::Plain, true)
        .on_hover_text(hud.tr("menu-new"))
        .clicked()
    {
        hud.send(AppCommand::NewScene);
    }
}
