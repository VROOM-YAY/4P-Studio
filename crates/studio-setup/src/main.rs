//! 4P Studio setup & uninstaller (single self-contained executable, per-user, no admin rights).
//!
//! * `4P Studio Setup.exe`              — setup wizard (also reinstalls over an existing install)
//! * `4P Studio Setup.exe --update`     — silently refresh an existing install (used by update.bat)
//! * `4P Studio Setup.exe --silent`     — silent install to the default / existing location
//! * `Uninstall 4P Studio.exe` (copy placed in the install folder) — uninstall wizard
//! * `Uninstall 4P Studio.exe --silent` — silent uninstall
//!
//! The wizard follows the classic page flow: Welcome -> Options -> Installing -> Finish, with
//! an artwork sidebar on the first and last page and a title strip on the pages in between.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod install;

use eframe::egui::{
    self, emath::GuiRounding, Align, Align2, Color32, CornerRadius, FontFamily, FontId, Layout, Pos2, Rect, RichText,
    Sense, Stroke, Vec2,
};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::sync::Mutex;

const ICON_PNG: &[u8] = include_bytes!("../../../assets/icon.png");

// "4P Violet" palette, shared with the app (see daw-ui theme.rs) and taken from the icon.
const BG: Color32 = Color32::from_rgb(0x13, 0x12, 0x1A);
const SIDEBAR: Color32 = Color32::from_rgb(0x0B, 0x0A, 0x10);
const PANEL: Color32 = Color32::from_rgb(0x18, 0x16, 0x20);
const SURFACE: Color32 = Color32::from_rgb(0x1C, 0x1A, 0x26);
const RAISED: Color32 = Color32::from_rgb(0x26, 0x23, 0x33);
const LINE: Color32 = Color32::from_rgb(0x33, 0x2E, 0x43);
const TEXT: Color32 = Color32::from_rgb(0xF5, 0xF0, 0xF6);
const MUTED: Color32 = Color32::from_rgb(0xA0, 0x98, 0xB2);
const DIM: Color32 = Color32::from_rgb(0x6E, 0x66, 0x80);
const ACCENT: Color32 = Color32::from_rgb(0xCE, 0x79, 0xFF);
const ACCENT_SOFT: Color32 = Color32::from_rgb(0xFF, 0xE2, 0xD0);
const RED: Color32 = Color32::from_rgb(0xFF, 0x4D, 0x6D);
const INK: Color32 = Color32::from_rgb(0x14, 0x10, 0x1C);

const WINDOW_SIZE: [f32; 2] = [660.0, 470.0];
const SIDEBAR_W: f32 = 196.0;
const HEADER_H: f32 = 68.0;
const FOOTER_H: f32 = 58.0;

/// Set by an uninstall that ran from inside the install folder; handled when the process exits.
static SELF_DELETE: Mutex<Option<install::SelfDelete>> = Mutex::new(None);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Install,
    Uninstall,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Welcome,
    Options,
    Working,
    Finish,
}

enum JobMsg {
    Progress(f32, String),
    Done(Result<(), String>),
}

struct SetupApp {
    mode: Mode,
    page: Page,
    install_dir: String,
    existing: Option<PathBuf>,
    desktop_shortcut: bool,
    start_menu_shortcut: bool,
    launch_after: bool,
    icon: Option<egui::TextureHandle>,
    job: Option<Receiver<JobMsg>>,
    progress: f32,
    shown_progress: f32,
    status: String,
    result: Option<Result<(), String>>,
    dark_titlebar_set: bool,
}

fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

fn regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

impl SetupApp {
    fn new(mode: Mode) -> Self {
        let existing = install::installed_dir();
        let install_dir = existing
            .clone()
            .unwrap_or_else(install::default_install_dir)
            .display()
            .to_string();
        Self {
            mode,
            page: Page::Welcome,
            install_dir,
            existing,
            desktop_shortcut: true,
            start_menu_shortcut: true,
            launch_after: true,
            icon: None,
            job: None,
            progress: 0.0,
            shown_progress: 0.0,
            status: String::new(),
            result: None,
            dark_titlebar_set: false,
        }
    }

    /// True when setup runs over an existing install: every page then says "Reinstall".
    fn is_reinstall(&self) -> bool {
        self.mode == Mode::Install && self.existing.is_some()
    }

    fn uninstall_dir(&self) -> Option<PathBuf> {
        self.existing.clone().or_else(install::dir_of_current_exe)
    }

    fn icon_texture(&mut self, ctx: &egui::Context) -> Option<egui::TextureHandle> {
        if self.icon.is_none() {
            if let Ok(icon) = eframe::icon_data::from_png_bytes(ICON_PNG) {
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [icon.width as usize, icon.height as usize],
                    &icon.rgba,
                );
                self.icon = Some(ctx.load_texture("setup_icon", image, egui::TextureOptions::LINEAR));
            }
        }
        self.icon.clone()
    }

    /// Starts the install / uninstall on a worker thread so the progress page stays alive.
    fn start_job(&mut self, ctx: &egui::Context) {
        let (tx, rx) = mpsc::channel();
        let mode = self.mode;
        let dir = PathBuf::from(self.install_dir.trim());
        let uninstall_dir = self.uninstall_dir();
        let desktop = self.desktop_shortcut;
        let start_menu = self.start_menu_shortcut;
        let repaint = ctx.clone();

        std::thread::spawn(move || {
            let progress_tx = tx.clone();
            let progress_ctx = repaint.clone();
            let report = move |fraction: f32, what: &str| {
                let _ = progress_tx.send(JobMsg::Progress(fraction, what.to_string()));
                progress_ctx.request_repaint();
            };
            let result = match mode {
                Mode::Install => install::install(&dir, desktop, start_menu, &report),
                Mode::Uninstall => match uninstall_dir {
                    Some(dir) => install::uninstall(&dir, &report).map(|pending| {
                        if let Ok(mut slot) = SELF_DELETE.lock() {
                            *slot = pending;
                        }
                    }),
                    None => Err(format!("{} is not installed.", install::APP_NAME)),
                },
            };
            let _ = tx.send(JobMsg::Done(result));
            repaint.request_repaint();
        });

        self.job = Some(rx);
        self.progress = 0.0;
        self.shown_progress = 0.0;
        self.status = "Preparing...".to_string();
        self.result = None;
        self.page = Page::Working;
    }

    fn poll_job(&mut self, ctx: &egui::Context) {
        let mut finished = None;
        if let Some(rx) = &self.job {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    JobMsg::Progress(fraction, what) => {
                        self.progress = fraction.clamp(0.0, 1.0);
                        self.status = what;
                    }
                    JobMsg::Done(result) => finished = Some(result),
                }
            }
        }
        if let Some(result) = finished {
            self.job = None;
            if result.is_ok() {
                self.progress = 1.0;
            }
            self.result = Some(result);
        }

        // Ease the bar toward the reported progress, then leave the page once it has caught up.
        if self.page == Page::Working {
            let dt = ctx.input(|i| i.stable_dt).min(0.05);
            let gap = self.progress - self.shown_progress;
            self.shown_progress += gap * (dt * 9.0).min(1.0);
            let caught_up = gap.abs() < 0.01;
            match &self.result {
                Some(Ok(())) if caught_up => self.page = Page::Finish,
                Some(Err(_)) => self.page = Page::Finish,
                _ => ctx.request_repaint(),
            }
        }
    }

    // ------------------------------------------------------------------ footer

    fn footer(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("footer")
            .exact_height(FOOTER_H)
            .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::symmetric(16, 0)))
            .show(ctx, |ui| {
                let top = ui.max_rect().top();
                ui.painter().line_segment(
                    [Pos2::new(0.0, top), Pos2::new(WINDOW_SIZE[0], top)],
                    Stroke::new(1.0_f32, LINE),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    self.footer_buttons(ctx, ui);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.label(RichText::new(install::APP_NAME).font(regular(12.5)).color(DIM));
                    });
                });
            });
    }

    /// Buttons are laid out right-to-left: Cancel, then the primary action, then Back.
    fn footer_buttons(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let close = |ctx: &egui::Context| ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        match self.page {
            Page::Welcome => {
                if nav_button(ui, "Cancel", ButtonKind::Plain, true).clicked() {
                    close(ctx);
                }
                match self.mode {
                    Mode::Install => {
                        if nav_button(ui, "Next  >", ButtonKind::Primary, true).clicked() {
                            self.page = Page::Options;
                        }
                    }
                    Mode::Uninstall => {
                        let can = self.uninstall_dir().is_some();
                        if nav_button(ui, "Uninstall", ButtonKind::Danger, can).clicked() {
                            self.start_job(ctx);
                        }
                    }
                }
                nav_button(ui, "<  Back", ButtonKind::Plain, false);
            }
            Page::Options => {
                if nav_button(ui, "Cancel", ButtonKind::Plain, true).clicked() {
                    close(ctx);
                }
                let label = if self.is_reinstall() { "Reinstall" } else { "Install" };
                let can = !self.install_dir.trim().is_empty();
                if nav_button(ui, label, ButtonKind::Primary, can).clicked() {
                    self.start_job(ctx);
                }
                if nav_button(ui, "<  Back", ButtonKind::Plain, true).clicked() {
                    self.page = Page::Welcome;
                }
            }
            Page::Working => {
                nav_button(ui, "Cancel", ButtonKind::Plain, false);
                nav_button(ui, "Next  >", ButtonKind::Primary, false);
                nav_button(ui, "<  Back", ButtonKind::Plain, false);
            }
            Page::Finish => {
                let ok = matches!(self.result, Some(Ok(())));
                if ok {
                    nav_button(ui, "Cancel", ButtonKind::Plain, false);
                    if nav_button(ui, "Finish", ButtonKind::Primary, true).clicked() {
                        if self.mode == Mode::Install && self.launch_after {
                            install::launch_app(&PathBuf::from(self.install_dir.trim()));
                        }
                        close(ctx);
                    }
                    nav_button(ui, "<  Back", ButtonKind::Plain, false);
                } else {
                    if nav_button(ui, "Close", ButtonKind::Plain, true).clicked() {
                        close(ctx);
                    }
                    if nav_button(ui, "<  Back", ButtonKind::Plain, true).clicked() {
                        self.result = None;
                        self.page = match self.mode {
                            Mode::Install => Page::Options,
                            Mode::Uninstall => Page::Welcome,
                        };
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------- page frames

    /// Welcome / Finish layout: artwork sidebar on the left, content on the right.
    fn sidebar_page(
        &mut self,
        ctx: &egui::Context,
        icon: Option<&egui::TextureHandle>,
        content: impl FnOnce(&mut Self, &mut egui::Ui),
    ) {
        let caption = match self.mode {
            Mode::Install if self.is_reinstall() => "Reinstall",
            Mode::Install => "Setup",
            Mode::Uninstall => "Uninstall",
        };
        egui::SidePanel::left("sidebar")
            .exact_width(SIDEBAR_W)
            .resizable(false)
            .frame(egui::Frame::new().fill(SIDEBAR))
            .show(ctx, |ui| paint_sidebar(ui, icon, caption));
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::symmetric(26, 24)))
            .show(ctx, |ui| content(self, ui));
    }

    /// Options / Installing layout: title strip on top, content below.
    fn header_page(
        &mut self,
        ctx: &egui::Context,
        icon: Option<&egui::TextureHandle>,
        title: &str,
        subtitle: &str,
        content: impl FnOnce(&mut Self, &mut egui::Ui),
    ) {
        egui::TopBottomPanel::top("header")
            .exact_height(HEADER_H)
            .frame(egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::symmetric(22, 0)))
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                ui.painter().line_segment(
                    [Pos2::new(0.0, rect.bottom()), Pos2::new(WINDOW_SIZE[0], rect.bottom())],
                    Stroke::new(1.0_f32, LINE),
                );
                ui.painter().text(
                    Pos2::new(rect.left(), rect.top() + 15.0),
                    Align2::LEFT_TOP,
                    title,
                    bold(16.0),
                    TEXT,
                );
                ui.painter().text(
                    Pos2::new(rect.left(), rect.top() + 39.0),
                    Align2::LEFT_TOP,
                    subtitle,
                    regular(12.5),
                    MUTED,
                );
                if let Some(tex) = icon {
                    let size = 40.0;
                    let image_rect = Rect::from_min_size(
                        Pos2::new(rect.right() - size, rect.center().y - size * 0.5),
                        Vec2::splat(size),
                    );
                    egui::Image::new(tex).paint_at(ui, image_rect);
                }
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::symmetric(22, 20)))
            .show(ctx, |ui| content(self, ui));
    }

    // -------------------------------------------------------------------- pages

    fn welcome_install(&mut self, ui: &mut egui::Ui) {
        let reinstall = self.is_reinstall();
        hero(ui, if reinstall { "Reinstall 4P Studio" } else { "Welcome to 4P Studio" });
        ui.add_space(8.0);
        body(
            ui,
            "A music studio for beats, melodies and full songs, with an interface anyone can pick up.",
        );
        ui.add_space(16.0);
        feature_card(ui, "Beats, melodies and songs", "Step sequencer, piano roll and an arrangement timeline.");
        feature_card(ui, "Instruments and effects built in", "Synths, drum kit, sampler, EQ, compressor, delay and reverb.");
        feature_card(ui, "Light and fast", "A native app with low-latency audio. No account needed.");
        ui.add_space(10.0);
        ui.label(
            RichText::new(if reinstall {
                "Click Next to reinstall 4P Studio."
            } else {
                "Click Next to configure your installation."
            })
            .font(regular(12.5))
            .color(DIM),
        );
    }

    fn welcome_uninstall(&mut self, ui: &mut egui::Ui) {
        hero(ui, "Welcome to 4P Studio Uninstall");
        ui.add_space(8.0);
        body(
            ui,
            "Setup will guide you through the uninstallation of 4P Studio.\n\n\
             Before starting, make sure 4P Studio is not running.",
        );
        ui.add_space(16.0);
        let location = self
            .uninstall_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "4P Studio was not found on this PC.".to_string());
        info_box(ui, "Uninstalling from", &location);
        ui.add_space(4.0);
        info_box(
            ui,
            "Your music is safe",
            "Projects and exported audio are not touched.",
        );
        ui.add_space(10.0);
        ui.label(RichText::new("Click Uninstall to start.").font(regular(12.5)).color(DIM));
    }

    fn options_page(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Destination folder").font(bold(13.0)).color(TEXT));
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let browse_w = 92.0;
            ui.add(
                egui::TextEdit::singleline(&mut self.install_dir)
                    .font(regular(13.0))
                    .margin(egui::Margin::symmetric(8, 7))
                    .desired_width(ui.available_width() - browse_w - 8.0),
            );
            let browse = egui::Button::new(RichText::new("Browse...").font(regular(13.0)).color(TEXT))
                .fill(SURFACE)
                .stroke(Stroke::new(1.0_f32, LINE))
                .corner_radius(CornerRadius::same(6))
                .min_size(Vec2::new(browse_w, 32.0));
            if ui.add(browse).clicked() {
                if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                    let already_named = folder
                        .file_name()
                        .is_some_and(|n| n.eq_ignore_ascii_case(install::APP_NAME));
                    let target = if already_named { folder } else { folder.join(install::APP_NAME) };
                    self.install_dir = target.display().to_string();
                }
            }
        });

        ui.add_space(14.0);
        if option_card(ui, self.desktop_shortcut, "Desktop shortcut", "Put a 4P Studio icon on your desktop.") {
            self.desktop_shortcut = !self.desktop_shortcut;
        }
        if option_card(ui, self.start_menu_shortcut, "Start menu", "Find 4P Studio from the Start menu and search.") {
            self.start_menu_shortcut = !self.start_menu_shortcut;
        }

        ui.add_space(4.0);
        let space = "Installs for the current user only, no administrator rights needed.";
        let note = match &self.existing {
            Some(dir) => format!("{space}\nAn existing installation in {} will be replaced.", dir.display()),
            None => space.to_string(),
        };
        ui.label(RichText::new(note).font(regular(12.0)).color(MUTED));
    }

    fn working_page(&mut self, ui: &mut egui::Ui) {
        ui.add_space(26.0);
        ui.label(RichText::new(&self.status).font(bold(13.0)).color(TEXT));
        ui.add_space(8.0);
        let (track, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 14.0), Sense::hover());
        ui.painter().rect_filled(track, 3.0, SURFACE);
        ui.painter().rect_stroke(track, 3.0, Stroke::new(1.0_f32, LINE), egui::StrokeKind::Inside);
        let fill_w = (track.width() - 4.0) * self.shown_progress.clamp(0.0, 1.0);
        if fill_w > 1.0 {
            let fill = Rect::from_min_size(track.min + Vec2::splat(2.0), Vec2::new(fill_w, track.height() - 4.0));
            let color = if self.mode == Mode::Uninstall { RED } else { ACCENT };
            ui.painter().rect_filled(fill, 2.0, color);
        }
        ui.add_space(8.0);
        ui.label(
            RichText::new(format!("{:.0}%", self.shown_progress * 100.0))
                .font(regular(12.0))
                .color(MUTED),
        );
    }

    fn finish_page(&mut self, ui: &mut egui::Ui) {
        match self.result.clone() {
            Some(Err(err)) => {
                let title = match self.mode {
                    Mode::Install => "Setup could not finish",
                    Mode::Uninstall => "Uninstall could not finish",
                };
                ui.label(RichText::new(title).font(bold(22.0)).color(RED));
                ui.add_space(8.0);
                body(ui, &err);
                ui.add_space(12.0);
                ui.label(
                    RichText::new("Click Back to try again, or Close to exit.")
                        .font(regular(12.5))
                        .color(DIM),
                );
            }
            _ => match self.mode {
                Mode::Install => {
                    let reinstall = self.is_reinstall();
                    hero(ui, if reinstall { "4P Studio Reinstalled" } else { "Completing 4P Studio Setup" });
                    ui.add_space(8.0);
                    body(
                        ui,
                        if reinstall {
                            "4P Studio has been reinstalled on your computer.\n\nClick Finish to close Setup."
                        } else {
                            "4P Studio has been installed on your computer.\n\nClick Finish to close Setup."
                        },
                    );
                    ui.add_space(18.0);
                    if option_card(ui, self.launch_after, "Launch 4P Studio now", "Open the studio as soon as Setup closes.") {
                        self.launch_after = !self.launch_after;
                    }
                }
                Mode::Uninstall => {
                    hero(ui, "Completing 4P Studio Uninstall");
                    ui.add_space(8.0);
                    body(
                        ui,
                        "4P Studio has been uninstalled from your computer.\n\nClick Finish to close Setup.",
                    );
                }
            },
        }
    }
}

// ------------------------------------------------------------------ widgets

#[derive(Clone, Copy, PartialEq, Eq)]
enum ButtonKind {
    Plain,
    Primary,
    Danger,
}

fn nav_button(ui: &mut egui::Ui, label: &str, kind: ButtonKind, enabled: bool) -> egui::Response {
    let (fill, text) = match (kind, enabled) {
        (_, false) => (PANEL, DIM),
        (ButtonKind::Plain, true) => (SURFACE, TEXT),
        (ButtonKind::Primary, true) => (ACCENT, INK),
        (ButtonKind::Danger, true) => (RED, INK),
    };
    let font = if kind == ButtonKind::Plain { regular(13.5) } else { bold(13.5) };
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(96.0, 32.0), sense);
    let rect = rect.round_to_pixels(ui.pixels_per_point());
    let hovered = enabled && response.hovered();
    let fill = match (kind, hovered) {
        (ButtonKind::Plain, true) => RAISED,
        (_, true) => lighten(fill),
        _ => fill,
    };
    let stroke = match (kind, enabled, hovered) {
        (ButtonKind::Plain, true, true) => Stroke::new(1.0_f32, ACCENT),
        (ButtonKind::Plain, _, _) | (_, false, _) => Stroke::new(1.0_f32, LINE),
        _ => Stroke::NONE,
    };
    let painter = ui.painter();
    painter.rect(rect, 6.0, fill, stroke, egui::StrokeKind::Inside);
    paint_text_centered(painter, rect.center(), label, font, text);
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

fn lighten(c: Color32) -> Color32 {
    let mix = |v: u8| (v as f32 + (255.0 - v as f32) * 0.14).round() as u8;
    Color32::from_rgb(mix(c.r()), mix(c.g()), mix(c.b()))
}

/// Paints one line of text with the middle of its capital letters on `center`
/// (measured from the ink of an "H", so it is exact for any font and size).
fn paint_text_centered(painter: &egui::Painter, center: Pos2, text: &str, font: FontId, color: Color32) {
    let cap = painter.layout_no_wrap("H".to_owned(), font.clone(), color);
    let mid = cap
        .rows
        .first()
        .and_then(|r| r.glyphs.first())
        .map(|g| g.pos.y + g.uv_rect.offset.y + g.uv_rect.size.y * 0.5);
    let galley = painter.layout_no_wrap(text.to_owned(), font, color);
    let mid = mid.unwrap_or(galley.size().y * 0.5);
    let pos = Pos2::new(center.x - galley.size().x * 0.5, center.y - mid);
    painter.galley(pos.round_to_pixels(painter.pixels_per_point()), galley, color);
}

fn hero(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).font(bold(22.0)).color(TEXT));
}

fn body(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).font(regular(13.0)).color(MUTED));
}

/// Bordered card with a bold title and a muted second line.
fn card_frame(ui: &mut egui::Ui, selected: bool, height: f32, sense: Sense) -> (Rect, egui::Response) {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), sense);
    let hovered = response.hovered() && sense != Sense::hover();
    let fill = if selected || hovered { RAISED } else { PANEL };
    let border = if selected { ACCENT } else { LINE };
    ui.painter().rect_filled(rect, 8.0, fill);
    ui.painter().rect_stroke(rect, 8.0, Stroke::new(1.0_f32, border), egui::StrokeKind::Inside);
    (rect, response)
}

fn feature_card(ui: &mut egui::Ui, title: &str, subtitle: &str) {
    let (rect, _) = card_frame(ui, false, 50.0, Sense::hover());
    let x = rect.left() + 14.0;
    ui.painter().text(Pos2::new(x, rect.top() + 9.0), Align2::LEFT_TOP, title, bold(13.0), TEXT);
    ui.painter().text(Pos2::new(x, rect.top() + 28.0), Align2::LEFT_TOP, subtitle, regular(12.0), MUTED);
    ui.add_space(2.0);
}

fn info_box(ui: &mut egui::Ui, title: &str, text: &str) {
    let (rect, _) = card_frame(ui, false, 50.0, Sense::hover());
    let x = rect.left() + 14.0;
    ui.painter().text(Pos2::new(x, rect.top() + 9.0), Align2::LEFT_TOP, title, bold(13.0), TEXT);
    let galley = ui.painter().layout_no_wrap(text.to_string(), regular(12.0), ACCENT_SOFT);
    let clip = Rect::from_min_max(Pos2::new(x, rect.top()), Pos2::new(rect.right() - 12.0, rect.bottom()));
    ui.painter().with_clip_rect(clip).galley(Pos2::new(x, rect.top() + 28.0), galley, ACCENT_SOFT);
    ui.add_space(2.0);
}

/// Clickable card with a check box square; returns true when it was clicked.
fn option_card(ui: &mut egui::Ui, checked: bool, title: &str, subtitle: &str) -> bool {
    let (rect, response) = card_frame(ui, checked, 50.0, Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let box_rect = Rect::from_center_size(Pos2::new(rect.left() + 24.0, rect.center().y), Vec2::splat(16.0))
        .round_to_pixels(ui.pixels_per_point());
    if checked {
        ui.painter().rect_filled(box_rect, 4.0, ACCENT);
        // Tick bounding box is centered on the box (same shape as the app's check box).
        let c = box_rect.center();
        let s = box_rect.width();
        let tick = vec![
            Pos2::new(c.x - 0.30 * s, c.y + 0.01 * s),
            Pos2::new(c.x - 0.08 * s, c.y + 0.21 * s),
            Pos2::new(c.x + 0.31 * s, c.y - 0.21 * s),
        ];
        ui.painter().add(egui::Shape::line(tick, Stroke::new(2.0_f32, INK)));
    } else {
        ui.painter().rect_stroke(box_rect, 4.0, Stroke::new(1.5_f32, DIM), egui::StrokeKind::Inside);
    }
    let x = rect.left() + 44.0;
    let title_color = if checked { TEXT } else { MUTED };
    ui.painter().text(Pos2::new(x, rect.top() + 9.0), Align2::LEFT_TOP, title, bold(13.0), title_color);
    ui.painter().text(Pos2::new(x, rect.top() + 28.0), Align2::LEFT_TOP, subtitle, regular(12.0), MUTED);
    ui.add_space(2.0);
    response.clicked()
}

/// Artwork column: icon, wordmark and a 4x4 pad grid (the "four pads" the app is named after).
fn paint_sidebar(ui: &mut egui::Ui, icon: Option<&egui::TextureHandle>, caption: &str) {
    let rect = ui.max_rect();
    let p = ui.painter();
    p.line_segment([rect.right_top(), rect.right_bottom()], Stroke::new(1.0_f32, LINE));

    let cx = rect.center().x;
    if let Some(tex) = icon {
        let image_rect = Rect::from_center_size(Pos2::new(cx, rect.top() + 78.0), Vec2::splat(88.0));
        egui::Image::new(tex).paint_at(ui, image_rect);
    }
    p.text(Pos2::new(cx, rect.top() + 140.0), Align2::CENTER_TOP, install::APP_NAME, bold(20.0), TEXT);
    p.text(Pos2::new(cx, rect.top() + 168.0), Align2::CENTER_TOP, caption, regular(12.5), MUTED);

    // A little beat drawn on a step grid.
    const PATTERN: [[u8; 4]; 4] = [[1, 0, 0, 1], [0, 2, 0, 0], [1, 0, 1, 0], [0, 0, 2, 1]];
    let pad = 27.0;
    let gap = 7.0;
    let grid = 4.0 * pad + 3.0 * gap;
    let origin = Pos2::new(cx - grid * 0.5, rect.bottom() - grid - 30.0);
    for (row, cells) in PATTERN.iter().enumerate() {
        for (col, cell) in cells.iter().enumerate() {
            let min = origin + Vec2::new(col as f32 * (pad + gap), row as f32 * (pad + gap));
            let pad_rect = Rect::from_min_size(min, Vec2::splat(pad));
            let fill = match cell {
                1 => ACCENT,
                 2 => ACCENT_SOFT,
                _ => SURFACE,
            };
            p.rect_filled(pad_rect, 5.0, fill);
            if *cell == 0 {
                p.rect_stroke(pad_rect, 5.0, Stroke::new(1.0_f32, LINE), egui::StrokeKind::Inside);
            }
        }
    }
}

impl eframe::App for SetupApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.dark_titlebar_set {
            ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(egui::SystemTheme::Dark));
            self.dark_titlebar_set = true;
        }
        self.poll_job(ctx);

        // The window cannot be closed half way through copying files.
        if self.page == Page::Working && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }

        let icon = self.icon_texture(ctx);
        self.footer(ctx);

        let reinstall = self.is_reinstall();
        match (self.page, self.mode) {
            (Page::Welcome, Mode::Install) => {
                self.sidebar_page(ctx, icon.as_ref(), |app, ui| app.welcome_install(ui));
            }
            (Page::Welcome, Mode::Uninstall) => {
                self.sidebar_page(ctx, icon.as_ref(), |app, ui| app.welcome_uninstall(ui));
            }
            (Page::Options, _) => {
                self.header_page(
                    ctx,
                    icon.as_ref(),
                    "Choose Install Location",
                    "Choose the folder in which to install 4P Studio.",
                    |app, ui| app.options_page(ui),
                );
            }
            (Page::Working, Mode::Install) => {
                let (title, subtitle) = if reinstall {
                    ("Reinstalling", "Please wait while 4P Studio is being reinstalled.")
                } else {
                    ("Installing", "Please wait while 4P Studio is being installed.")
                };
                self.header_page(ctx, icon.as_ref(), title, subtitle, |app, ui| app.working_page(ui));
            }
            (Page::Working, Mode::Uninstall) => {
                self.header_page(
                    ctx,
                    icon.as_ref(),
                    "Uninstalling",
                    "Please wait while 4P Studio is being uninstalled.",
                    |app, ui| app.working_page(ui),
                );
            }
            (Page::Finish, _) => {
                self.sidebar_page(ctx, icon.as_ref(), |app, ui| app.finish_page(ui));
            }
        }
    }
}

/// Segoe UI (regular + bold) when Windows has it, with the bundled fonts as fallback.
fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let fallback = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let windows_fonts = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("Fonts");

    let mut regular_stack = fallback.clone();
    let mut bold_stack = fallback;
    if let Ok(bytes) = std::fs::read(windows_fonts.join("segoeui.ttf")) {
        fonts.font_data.insert("segoe".into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
        regular_stack.insert(0, "segoe".into());
        bold_stack.insert(0, "segoe".into());
    }
    if let Ok(bytes) = std::fs::read(windows_fonts.join("segoeuib.ttf")) {
        fonts.font_data.insert("segoe_bold".into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
        bold_stack.insert(0, "segoe_bold".into());
    }
    fonts.families.insert(FontFamily::Proportional, regular_stack);
    fonts.families.insert(FontFamily::Name("bold".into()), bold_stack);
    ctx.set_fonts(fonts);
}

fn apply_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = SURFACE;
    visuals.override_text_color = Some(TEXT);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, LINE);
    visuals.widgets.inactive.bg_fill = SURFACE;
    visuals.widgets.inactive.weak_bg_fill = SURFACE;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, LINE);
    visuals.widgets.hovered.bg_fill = RAISED;
    visuals.widgets.hovered.weak_bg_fill = RAISED;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);
    visuals.widgets.active.corner_radius = CornerRadius::same(6);
    visuals.widgets.hovered.expansion = 0.0;
    visuals.widgets.active.expansion = 0.0;
    visuals.widgets.active.bg_fill = RAISED;
    visuals.widgets.active.weak_bg_fill = RAISED;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(0xCE, 0x79, 0xFF, 150);
    visuals.selection.stroke = Stroke::new(1.0_f32, TEXT);
    let mut style = (*ctx.style()).clone();
    style.visuals = visuals;
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    ctx.set_style(style);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a.eq_ignore_ascii_case(flag));
    let quiet = |_: f32, _: &str| {};

    let mode = if has("--uninstall") || install::launched_as_uninstaller() {
        Mode::Uninstall
    } else {
        Mode::Install
    };

    // Silent / scripted paths: no window, the exit code tells the caller what happened.
    if has("--update") {
        let code = match install::installed_dir() {
            Some(dir) => match install::install(&dir, false, false, &quiet) {
                Ok(()) => 0,
                Err(_) => 1,
            },
            None => 2, // nothing installed yet
        };
        std::process::exit(code);
    }
    if has("--silent") {
        let ok = match mode {
            Mode::Install => {
                let dir = install::installed_dir().unwrap_or_else(install::default_install_dir);
                install::install(&dir, true, true, &quiet).is_ok()
            }
            Mode::Uninstall => match install::installed_dir().or_else(install::dir_of_current_exe) {
                Some(dir) => match install::uninstall(&dir, &quiet) {
                    Ok(pending) => {
                        if let Some(job) = pending {
                            install::finish_self_delete(&job);
                        }
                        true
                    }
                    Err(_) => false,
                },
                None => false,
            },
        };
        std::process::exit(if ok { 0 } else { 1 });
    }

    let title = match mode {
        Mode::Install if install::installed_dir().is_some() => "4P Studio Reinstall",
        Mode::Install => "4P Studio Setup",
        Mode::Uninstall => "4P Studio Uninstall",
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size(WINDOW_SIZE)
        .with_resizable(false)
        .with_maximize_button(false)
        .with_title(title);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(ICON_PNG) {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        centered: true,
        ..Default::default()
    };
    let _ = eframe::run_native(
        title,
        options,
        Box::new(move |cc| {
            install_fonts(&cc.egui_ctx);
            apply_style(&cc.egui_ctx);
            Ok(Box::new(SetupApp::new(mode)))
        }),
    );

    // The uninstaller removes its own exe (and the then-empty folder) once it has exited.
    let pending = SELF_DELETE.lock().ok().and_then(|mut slot| slot.take());
    if let Some(job) = pending {
        install::finish_self_delete(&job);
    }
}
