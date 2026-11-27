//! klang - a fast native music client for Navidrome/Subsonic.
//!
//! Everything is one window: library on the left, content in the middle,
//! player at the bottom. Network and audio work happen on threads so the UI
//! never blocks.

mod api;
mod player;

#[cfg(test)]
mod preview_tests;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use api::{format_duration, Album, Artist, Client, Playlist, SearchHit, Settings, Song};
use player::Player;

// ---------------------------------------------------------------------------
// Design tokens: one palette, one type scale, one spacing scale.
// ---------------------------------------------------------------------------

/// The one accent: wordmark, play buttons, the playing track.
const ACCENT: egui::Color32 = egui::Color32::from_rgb(96, 200, 255);
/// Content area and the toolbar above it.
const BG: egui::Color32 = egui::Color32::from_rgb(18, 19, 22);
/// Sidebar and player bar.
const PANEL: egui::Color32 = egui::Color32::from_rgb(11, 12, 14);
/// Raised surfaces: tiles, selected navigation, text fields at rest.
const ELEVATED: egui::Color32 = egui::Color32::from_rgb(28, 30, 35);
/// One step up: hovered and focused controls.
const SURFACE: egui::Color32 = egui::Color32::from_rgb(42, 45, 51);
/// Primary text.
const TEXT: egui::Color32 = egui::Color32::from_rgb(242, 243, 245);
/// Secondary text: artists, durations, section labels.
const TEXT_WEAK: egui::Color32 = egui::Color32::from_rgb(150, 155, 164);
/// Text and icons drawn on the accent.
const ON_ACCENT: egui::Color32 = PANEL;
/// Failed requests.
const DANGER: egui::Color32 = egui::Color32::from_rgb(255, 108, 108);

/// Type scale in points.
const TEXT_CAPTION: f32 = 11.0;
const TEXT_SMALL: f32 = 12.5;
const TEXT_BODY: f32 = 14.0;
const TEXT_TITLE: f32 = 16.0;
const TEXT_HEADING: f32 = 24.0;
const TEXT_DISPLAY: f32 = 32.0;

/// Spacing scale in points.
const SPACE_XS: f32 = 4.0;
const SPACE_S: f32 = 8.0;
const SPACE_M: f32 = 12.0;
const SPACE_L: f32 = 16.0;
const SPACE_XL: f32 = 24.0;

const SIDEBAR_WIDTH: f32 = 232.0;
const TOP_BAR_HEIGHT: f32 = 56.0;
const PLAYER_BAR_HEIGHT: f32 = 84.0;
/// Height of buttons and text fields.
const CONTROL: f32 = 36.0;
/// Side of the icon inside a button or a navigation row.
const ICON: f32 = 18.0;
const NAV_ROW: f32 = 40.0;
const ROW_HEIGHT: f32 = 40.0;
const HEADER_ROW: f32 = 32.0;
const INDEX_WIDTH: f32 = 44.0;
const DURATION_WIDTH: f32 = 48.0;
const SEARCH_WIDTH: f32 = 320.0;
const PLAY_BUTTON: f32 = 40.0;
const COVER_THUMB: f32 = 56.0;
const COVER_PLAY: f32 = 44.0;
const HEADER_COVER: f32 = 168.0;
const HEADER_AVATAR: f32 = 104.0;
const LOGIN_WIDTH: f32 = 384.0;
const FIELD_WIDTH: f32 = 312.0;

const RADIUS_S: egui::CornerRadius = egui::CornerRadius::same(4);
const RADIUS_M: egui::CornerRadius = egui::CornerRadius::same(8);
const RADIUS_L: egui::CornerRadius = egui::CornerRadius::same(12);
const RADIUS_XL: egui::CornerRadius = egui::CornerRadius::same(16);
const PILL: egui::CornerRadius = egui::CornerRadius::same(20);

/// Hairlines between panels and under column headers.
fn border() -> egui::Color32 {
    TEXT.gamma_multiply(0.12)
}

/// Hovered rows and navigation entries.
fn hover_fill() -> egui::Color32 {
    TEXT.gamma_multiply(0.14)
}

/// Placeholder art and muted numbers, one step quieter than `TEXT_WEAK`.
fn text_faint() -> egui::Color32 {
    TEXT_WEAK.gamma_multiply(0.75)
}

/// The accent laid over a dark surface, e.g. behind the playing row.
fn accent_tint(strength: f32) -> egui::Color32 {
    ACCENT.gamma_multiply(strength)
}

fn accent_hover() -> egui::Color32 {
    ACCENT.lerp_to_gamma(TEXT, 0.2)
}

fn accent_pressed() -> egui::Color32 {
    ACCENT.lerp_to_gamma(PANEL, 0.2)
}

fn font(size: f32) -> egui::FontId {
    egui::FontId::proportional(size)
}

/// A line `width` points thick.
fn stroke(width: f32, color: egui::Color32) -> egui::Stroke {
    egui::Stroke::new(width, color)
}

/// The app theme: the palette above, the type scale, compact controls.
fn install_style(ctx: &egui::Context) {
    let mut style = egui::Style::default();
    let visuals = &mut style.visuals;
    visuals.override_text_color = Some(TEXT);
    visuals.weak_text_color = Some(TEXT_WEAK);
    visuals.panel_fill = BG;
    visuals.window_fill = ELEVATED;
    visuals.window_stroke = stroke(1.0, border());
    visuals.faint_bg_color = hover_fill();
    visuals.extreme_bg_color = SURFACE;
    visuals.hyperlink_color = ACCENT;
    visuals.error_fg_color = DANGER;
    visuals.text_cursor.stroke = stroke(2.0, ACCENT);
    visuals.selection.bg_fill = accent_tint(0.35);
    visuals.selection.stroke = stroke(1.0, ACCENT);
    visuals.image_loading_spinners = false;

    let widgets = &mut visuals.widgets;
    let resting = stroke(1.0, border());
    let hovered = stroke(1.0, TEXT.gamma_multiply(0.2));
    let focused = stroke(1.0, ACCENT);
    for (state, fill, outline) in [
        (&mut widgets.noninteractive, ELEVATED, resting),
        (&mut widgets.inactive, ELEVATED, resting),
        (&mut widgets.hovered, SURFACE, hovered),
        (&mut widgets.active, SURFACE, focused),
        (&mut widgets.open, SURFACE, resting),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = outline;
        state.fg_stroke = stroke(1.0, TEXT);
        state.corner_radius = RADIUS_M;
        state.expansion = 0.0;
    }

    style.spacing.item_spacing = egui::vec2(SPACE_S, SPACE_S);
    style.spacing.button_padding = egui::vec2(SPACE_M, SPACE_S);
    style.spacing.interact_size = egui::vec2(CONTROL, CONTROL);
    style.spacing.scroll.floating_width = 6.0;
    style.spacing.scroll.handle_min_length = 40.0;
    style.interaction.selectable_labels = false;
    style.text_styles = [
        (egui::TextStyle::Small, font(TEXT_SMALL)),
        (egui::TextStyle::Body, font(TEXT_BODY)),
        (egui::TextStyle::Button, font(TEXT_BODY)),
        (egui::TextStyle::Heading, font(TEXT_HEADING)),
        (egui::TextStyle::Monospace, egui::FontId::monospace(TEXT_SMALL)),
    ]
    .into();
    ctx.set_style(style);
}

// ---------------------------------------------------------------------------
// Icons and small building blocks shared by every screen.
// ---------------------------------------------------------------------------

/// Icons are drawn as shapes, so they stay sharp at any size.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Icon {
    /// The klang mark: three sound bars.
    Mark,
    Play,
    Pause,
    Stop,
    Reload,
    Search,
    Albums,
    Artists,
    Playlists,
    Note,
    Clock,
    /// Bars marking the track that is playing.
    Playing,
}

/// Paint `icon` centered in a square with side `size`.
fn paint_icon(p: &egui::Painter, icon: Icon, center: egui::Pos2, size: f32, color: egui::Color32) {
    let at = |dx: f32, dy: f32| center + egui::vec2(dx * size, dy * size);
    let bar = |center: egui::Pos2, width: f32, height: f32, radius: f32| {
        let rect = egui::Rect::from_center_size(center, egui::vec2(width * size, height * size));
        let radius = (radius * size).round().clamp(1.0, 100.0) as u8;
        p.rect_filled(rect, egui::CornerRadius::same(radius), color);
    };
    let line = |a: egui::Pos2, b: egui::Pos2, stroke: egui::Stroke| {
        p.add(egui::Shape::line(vec![a, b], stroke));
    };
    let cap = |at: egui::Pos2, radius: f32| p.circle_filled(at, radius, color);
    let solid = |points: Vec<egui::Pos2>| {
        p.add(egui::Shape::convex_polygon(points, color, egui::epaint::PathStroke::NONE));
    };
    let stroke = egui::Stroke::new(0.1 * size, color);
    let round = stroke.width / 2.0;
    match icon {
        Icon::Mark => {
            for (dx, height) in [(-0.28, 0.45), (0.0, 0.9), (0.28, 0.65)] {
                bar(at(dx, 0.0), 0.18, height, 0.09);
            }
        }
        Icon::Play => solid(vec![at(-0.24, -0.36), at(-0.24, 0.36), at(0.4, 0.0)]),
        Icon::Pause => {
            for dx in [-0.17, 0.17] {
                bar(at(dx, 0.0), 0.24, 0.7, 0.07);
            }
        }
        Icon::Stop => bar(center, 0.6, 0.6, 0.1),
        Icon::Reload => {
            // Clockwise arrow with its gap at the top right.
            let (radius, from, to) = (0.31, -0.25, 5.0);
            let on_arc = |angle: f32| at(radius * angle.cos(), radius * angle.sin());
            let points = (0..=24)
                .map(|step| on_arc(egui::lerp(from..=to, step as f32 / 24.0)))
                .collect();
            p.add(egui::Shape::line(points, stroke));
            cap(on_arc(from), round);
            // Arrowhead at the other end, pointing along the arc.
            let end = on_arc(to);
            let ahead = egui::vec2(-to.sin(), to.cos());
            let outward = egui::vec2(to.cos(), to.sin());
            solid(vec![
                end + ahead * (0.24 * size),
                end + outward * (0.17 * size),
                end - outward * (0.17 * size),
            ]);
        }
        Icon::Search => {
            let lens = at(-0.05, -0.05);
            let rim = lens + egui::vec2(1.0, 1.0) * (0.26 * size * std::f32::consts::FRAC_1_SQRT_2);
            let grip = at(0.35, 0.35);
            p.circle_stroke(lens, 0.26 * size, stroke);
            line(rim, grip, stroke);
            cap(rim, round);
            cap(grip, round);
        }
        Icon::Albums => {
            for (dx, dy) in [(-0.21, -0.21), (0.21, -0.21), (-0.21, 0.21), (0.21, 0.21)] {
                bar(at(dx, dy), 0.34, 0.34, 0.07);
            }
        }
        Icon::Artists => {
            p.circle_filled(at(0.0, -0.2), 0.16 * size, color);
            // Shoulders: the upper half of a disc.
            let shoulders = at(0.0, 0.38);
            let points = (0..=16)
                .map(|step| {
                    let angle = std::f32::consts::PI + std::f32::consts::PI * step as f32 / 16.0;
                    shoulders + 0.3 * size * egui::vec2(angle.cos(), angle.sin())
                })
                .collect();
            solid(points);
        }
        Icon::Playlists => {
            for dy in [-0.27, 0.0, 0.27] {
                let (a, b) = (at(-0.34, dy), at(0.34, dy));
                line(a, b, stroke);
                cap(a, round);
                cap(b, round);
            }
        }
        Icon::Note => {
            // Two beamed eighth notes.
            for (dx, dy) in [(-0.13, 0.27), (0.27, 0.2)] {
                p.add(egui::Shape::ellipse_filled(
                    at(dx, dy),
                    egui::vec2(0.13, 0.1) * size,
                    color,
                ));
            }
            let stem = egui::Stroke::new(0.07 * size, color);
            let beam = egui::Stroke::new(0.11 * size, color);
            line(at(-0.06, 0.24), at(-0.06, -0.3), stem);
            line(at(0.34, 0.17), at(0.34, -0.37), stem);
            line(at(-0.06, -0.3), at(0.34, -0.37), beam);
        }
        Icon::Clock => {
            p.circle_stroke(center, 0.32 * size, egui::Stroke::new(0.09 * size, color));
            line(center, at(0.0, -0.17), stroke);
            line(center, at(0.13, 0.05), stroke);
        }
        Icon::Playing => {
            for (dx, height) in [(-0.22, 0.4), (0.0, 0.8), (0.22, 0.58)] {
                bar(at(dx, 0.0), 0.14, height, 0.07);
            }
        }
    }
}

/// A soft round light in the accent that fades out over `radius`.
fn glow(p: &egui::Painter, center: egui::Pos2, radius: f32, strength: f32) {
    // The font texture has a white pixel, so it doubles as "no texture".
    let clear = egui::epaint::Vertex {
        pos: center,
        uv: egui::epaint::WHITE_UV,
        color: egui::Color32::TRANSPARENT,
    };
    let fade = |reach: f32| accent_tint(strength * (1.0 - reach).powi(2));
    let on_ring = |reach: f32, step: i32, color: egui::Color32| {
        let angle = std::f32::consts::TAU * step as f32 / 120.0;
        egui::epaint::Vertex {
            pos: center + radius * reach * egui::vec2(angle.cos(), angle.sin()),
            color,
            ..clear
        }
    };
    let mut mesh = egui::Mesh::with_texture(egui::TextureId::Managed(0));
    // Rings follow a curve instead of a straight line, so the rim has no hard edge.
    for ring in 0..24 {
        let (inner, outer) = (ring as f32 / 24.0, (ring + 1) as f32 / 24.0);
        for step in 0..120 {
            let base = mesh.vertices.len() as u32;
            let (a, b) = (fade(inner), fade(outer));
            mesh.vertices.extend([
                on_ring(inner, step, a),
                on_ring(outer, step, b),
                on_ring(outer, step + 1, b),
                on_ring(inner, step + 1, a),
            ]);
            mesh.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    }
    p.add(egui::Shape::mesh(mesh));
}

/// A panel or card background.
fn surface(fill: egui::Color32, margin: egui::Margin) -> egui::Frame {
    egui::Frame {
        fill,
        inner_margin: margin,
        ..Default::default()
    }
}

/// Reserve `size` in `ui` and hand out a child that fills exactly that rect.
fn zone(ui: &mut egui::Ui, size: egui::Vec2, layout: egui::Layout) -> egui::Ui {
    let (_, rect) = ui.allocate_space(size);
    ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(layout))
}

/// A toolbar split into a left zone, a middle zone `center` points wide and a
/// right zone as wide as the left one, so the middle sits in the center
/// whatever the sides hold.
struct Bar {
    left: egui::Ui,
    middle: egui::Ui,
    right: egui::Ui,
}

impl Bar {
    fn new(ui: &mut egui::Ui, height: f32, center: f32) -> Self {
        let width = ui.available_width();
        let side = ((width - center) / 2.0).max(0.0);
        let mut row = zone(
            ui,
            egui::vec2(width, height),
            egui::Layout::left_to_right(egui::Align::Center),
        );
        let mut split = |width, layout| zone(&mut row, egui::vec2(width, height), layout);
        Self {
            left: split(side, egui::Layout::left_to_right(egui::Align::Center)),
            middle: split(width - 2.0 * side, egui::Layout::left_to_right(egui::Align::Center)),
            right: split(side, egui::Layout::right_to_left(egui::Align::Center)),
        }
    }
}

/// One line of `text`, cut with an ellipsis where it is wider than `width`.
fn text_line(
    ui: &egui::Ui,
    text: &str,
    width: f32,
    font: egui::FontId,
    color: egui::Color32,
    halign: egui::Align,
) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap.max_width = width.max(1.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.halign = halign;
    ui.painter().layout_job(job)
}

/// Paint `galley` vertically centered, starting at the left of `rect`.
fn galley_in(p: &egui::Painter, rect: egui::Rect, galley: Arc<egui::Galley>, color: egui::Color32) {
    let top = rect.center().y - galley.size().y / 2.0;
    p.galley(egui::pos2(rect.left(), top), galley, color);
}

/// A title over a quieter second line, each cut to `width` and centered in its row.
fn stacked_lines(ui: &mut egui::Ui, first: &str, second: &str, width: f32) {
    let first_line = text_line(ui, first, width, font(TEXT_BODY), TEXT, egui::Align::Min);
    let second_line = text_line(ui, second, width, font(TEXT_SMALL), TEXT_WEAK, egui::Align::Min);
    let height = first_line.size().y + SPACE_XS + second_line.size().y;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let p = ui.painter();
    p.galley(rect.min, first_line, TEXT);
    p.galley(
        egui::pos2(rect.left(), rect.bottom() - second_line.size().y),
        second_line,
        TEXT_WEAK,
    );
}

/// The first letter of `name`, uppercased, for artist avatars.
fn initial(name: &str) -> String {
    name.chars()
        .next()
        .and_then(|letter| letter.to_uppercase().next())
        .unwrap_or('?')
        .to_string()
}

/// "3 Alben" or "1 Album".
fn album_count(count: usize) -> String {
    format!("{count} {}", if count == 1 { "Album" } else { "Alben" })
}

/// "45 min" or "1 h 12 min" for a run of tracks.
fn minutes(seconds: u64) -> String {
    let minutes = seconds / 60;
    if minutes < 60 {
        format!("{minutes} min")
    } else {
        format!("{} h {:02} min", minutes / 60, minutes % 60)
    }
}

/// "12 Titel · 45 min" for a list of tracks.
fn track_meta(songs: &[Song]) -> String {
    let total: u64 = songs.iter().map(|song| song.duration).sum();
    format!("{} Titel · {}", songs.len(), minutes(total))
}

/// Keyboard-focus ring, so a button reached with Tab is visible.
fn focus_ring(ui: &egui::Ui, rect: egui::Rect, radius: egui::CornerRadius, response: &egui::Response) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            radius,
            stroke(2.0, ACCENT),
            egui::StrokeKind::Inside,
        );
    }
}

/// A square icon button that lights up under the pointer, e.g. reload.
fn icon_button(ui: &mut egui::Ui, icon: Icon, tooltip: &str) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(CONTROL, CONTROL), egui::Sense::click());
    let hovered = response.hovered();
    if hovered {
        ui.painter().rect_filled(rect, RADIUS_M, hover_fill());
    }
    paint_icon(
        ui.painter(),
        icon,
        rect.center(),
        ICON,
        if hovered { TEXT } else { TEXT_WEAK },
    );
    focus_ring(ui, rect, RADIUS_M, &response);
    response.on_hover_text(tooltip)
}

/// A round, frameless button for a second-tier action, e.g. stop.
fn round_icon_button(ui: &mut egui::Ui, icon: Icon) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(CONTROL, CONTROL), egui::Sense::click());
    let hovered = response.hovered();
    if hovered {
        ui.painter().circle_filled(rect.center(), CONTROL / 2.0, hover_fill());
    }
    paint_icon(
        ui.painter(),
        icon,
        rect.center(),
        ICON * 0.8,
        if hovered { TEXT } else { TEXT_WEAK },
    );
    response
}

/// A quiet outlined button for a second-tier action, e.g. "Suchen".
fn quiet_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let text = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font(TEXT_BODY), TEXT);
    let width = text.size().x + SPACE_XL;
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, CONTROL), egui::Sense::click());
    let hovered = response.hovered();
    ui.painter().rect(
        rect,
        RADIUS_M,
        if hovered { SURFACE } else { ELEVATED },
        stroke(1.0, border()),
        egui::StrokeKind::Inside,
    );
    galley_in(ui.painter(), rect, text, TEXT);
    focus_ring(ui, rect, RADIUS_M, &response);
    response
}

/// The one filled button of the app: the accent, `width` points wide.
fn accent_button(ui: &mut egui::Ui, icon: Option<Icon>, label: &str, width: f32) -> egui::Response {
    let text = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font(TEXT_BODY), ON_ACCENT);
    let icon_width = if icon.is_some() { ICON + SPACE_S } else { 0.0 };
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, CONTROL), egui::Sense::click());
    let fill = if response.is_pointer_button_down_on() {
        accent_pressed()
    } else if response.hovered() {
        accent_hover()
    } else {
        ACCENT
    };
    let p = ui.painter();
    p.rect_filled(rect, PILL, fill);
    let left = rect.center().x - (icon_width + text.size().x) / 2.0;
    if let Some(icon) = icon {
        paint_icon(p, icon, egui::pos2(left + ICON / 2.0, rect.center().y), ICON, ON_ACCENT);
    }
    let text_rect = egui::Rect::from_min_size(egui::pos2(left + icon_width, rect.top()), rect.size());
    galley_in(p, text_rect, text, ON_ACCENT);
    focus_ring(ui, rect, PILL, &response);
    response
}

/// Small uppercase label above a group of entries or results.
fn section_label(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(
        egui::RichText::new(text.to_uppercase())
            .size(TEXT_CAPTION)
            .color(TEXT_WEAK),
    ));
}

/// The title of a view, e.g. "Alben".
fn view_heading(ui: &mut egui::Ui, title: &str) {
    ui.add(egui::Label::new(
        egui::RichText::new(title)
            .size(TEXT_HEADING)
            .color(TEXT),
    ));
    ui.add_space(SPACE_S);
}

/// One line of the sidebar; returns `true` when it was clicked.
fn nav_entry(ui: &mut egui::Ui, icon: Option<Icon>, label: &str, selected: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), NAV_ROW),
        egui::Sense::click(),
    );
    let hovered = response.hovered();
    let color = if selected || hovered { TEXT } else { TEXT_WEAK };
    let p = ui.painter();
    if selected {
        p.rect_filled(rect, RADIUS_M, ELEVATED);
    } else if hovered {
        p.rect_filled(rect, RADIUS_M, hover_fill());
    }
    let mut left = rect.left() + SPACE_M;
    if let Some(icon) = icon {
        paint_icon(
            p,
            icon,
            egui::pos2(left + ICON / 2.0, rect.center().y),
            ICON,
            if selected { ACCENT } else { color },
        );
        left += ICON + SPACE_M;
    }
    let text = egui::Rect::from_min_max(
        egui::pos2(left, rect.top()),
        egui::pos2(rect.right() - SPACE_M, rect.bottom()),
    );
    let galley = text_line(ui, label, text.width(), font(TEXT_BODY), color, egui::Align::Min);
    galley_in(p, text, galley, color);
    response.clicked()
}

/// How wide a tile is when tiles around `ideal` points wide, `gap` apart, fill `width`.
fn tile_width(width: f32, gap: f32, ideal: f32, max: f32) -> f32 {
    let columns = ((width + gap) / (ideal + gap)).round().max(1.0);
    ((width - gap * (columns - 1.0)) / columns)
        .floor()
        .min(max)
        .max(0.0)
}

/// Icon, title and hint in the middle of the space a list left empty.
fn empty_state(ui: &mut egui::Ui, icon: Icon, title: &str, hint: &str) {
    let (_, rect) = ui.allocate_space(ui.available_size());
    let center = rect.center() - egui::vec2(0.0, SPACE_XL);
    let p = ui.painter();
    let badge = center - egui::vec2(0.0, 52.0);
    p.circle_filled(badge, 32.0, ELEVATED);
    paint_icon(&p, icon, badge, 32.0, TEXT_WEAK);
    p.text(center, egui::Align2::CENTER_CENTER, title, font(TEXT_TITLE), TEXT);
    if !hint.is_empty() {
        p.text(
            center + egui::vec2(0.0, SPACE_XL),
            egui::Align2::CENTER_CENTER,
            hint,
            font(TEXT_BODY),
            TEXT_WEAK,
        );
    }
}

/// Spinner and label in the middle of the space a list is about to fill.
fn loading_state(ui: &mut egui::Ui, text: &str) {
    let (_, rect) = ui.allocate_space(ui.available_size());
    let center = rect.center() - egui::vec2(0.0, SPACE_XL);
    let spinner = egui::Rect::from_center_size(center - egui::vec2(0.0, 26.0), egui::vec2(28.0, 28.0));
    egui::Spinner::new().size(28.0).color(ACCENT).paint_at(ui, spinner);
    ui.painter().text(
        center + egui::vec2(0.0, 10.0),
        egui::Align2::CENTER_CENTER,
        text,
        font(TEXT_BODY),
        TEXT_WEAK,
    );
}

/// The "loading" or "nothing here" block of a list that has no rows yet.
fn list_state(ui: &mut egui::Ui, ready: bool, icon: Icon, loading: &str, empty: &str) {
    if ready {
        empty_state(ui, icon, empty, "");
    } else {
        loading_state(ui, loading);
    }
}

/// A round avatar with the first letter of `name` on it.
fn paint_avatar(p: &egui::Painter, center: egui::Pos2, radius: f32, name: &str) {
    p.circle_filled(center, radius, ELEVATED);
    let letter = p.layout_no_wrap(initial(name), font(radius * 0.8), ACCENT);
    p.galley(center - letter.size() / 2.0, letter, ACCENT);
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

#[derive(Clone)]
enum View {
    Albums,
    Artists,
    Playlists,
    Search,
    ArtistAlbums { id: String, name: String },
    Album { id: String },
    Playlist { id: String, name: String },
}

enum Msg {
    Version(String),
    Artists(Vec<Artist>),
    Albums(Vec<Album>),
    AlbumTracks(Box<Album>, Vec<Song>),
    Playlists(Vec<Playlist>),
    PlaylistTracks(Vec<Song>),
    Search(SearchHit),
    Cover(String, Vec<u8>),
    Stream(Box<Song>, Vec<u8>),
    Error(String),
}

/// What the player is doing, read once per frame so bar and rows agree.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Playback {
    /// The stream of the chosen song is still on its way.
    loading: bool,
    /// Sound is coming out.
    playing: bool,
}

impl Playback {
    fn of(player: &Player, stream_pending: bool) -> Self {
        let state = player.state();
        Self {
            loading: stream_pending && !state.active,
            playing: state.active && !state.paused,
        }
    }
}

/// Which lists have answered since they were last requested.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Ready {
    albums: bool,
    artists: bool,
    playlists: bool,
    songs: bool,
    search: bool,
}

impl Ready {
    /// A request failed: stop the spinners, the error is on screen instead.
    const SETTLED: Self = Self {
        albums: true,
        artists: true,
        playlists: true,
        songs: true,
        search: true,
    };
}

/// What a click on a grid tile asked for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TileAction {
    None,
    Open,
    Play,
}

/// Which optional columns a track list shows next to number, title and duration.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Columns {
    artist: bool,
    album: bool,
}

impl Columns {
    const NONE: Self = Self {
        artist: false,
        album: false,
    };
    const BOTH: Self = Self {
        artist: true,
        album: true,
    };
}

/// Left edge and width of each cell of a track row, in points from the row's left.
#[derive(Clone, Copy)]
struct Cells {
    title: (f32, f32),
    artist: Option<(f32, f32)>,
    album: Option<(f32, f32)>,
    duration: (f32, f32),
}

/// Lay the cells of a track row out from right to left; the title takes what is left.
fn cells(width: f32, columns: Columns) -> Cells {
    let duration = (width - SPACE_M - DURATION_WIDTH, DURATION_WIDTH);
    let mut end = duration.0 - SPACE_L;
    let mut take = |cell_width: f32| {
        end -= cell_width;
        let cell = (end, cell_width);
        end -= SPACE_L;
        cell
    };
    let album = columns
        .album
        .then(|| take((width * 0.26).clamp(96.0, 280.0)));
    let artist = columns
        .artist
        .then(|| take((width * 0.22).clamp(88.0, 240.0)));
    Cells {
        title: (INDEX_WIDTH, (end - INDEX_WIDTH).max(0.0)),
        artist,
        album,
        duration,
    }
}

/// Column captions above a track list.
fn song_header(ui: &mut egui::Ui, cells: &Cells) {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), HEADER_ROW),
        egui::Sense::hover(),
    );
    let p = ui.painter();
    let cell = |(x, width): (f32, f32)| {
        egui::Rect::from_min_size(
            egui::pos2(rect.left() + x, rect.top()),
            egui::vec2(width, rect.height()),
        )
    };
    let caption = |text: &str, rect: egui::Rect, halign: egui::Align| {
        let galley = text_line(ui, text, rect.width(), font(TEXT_CAPTION), TEXT_WEAK, halign);
        galley_in(p, rect, galley, TEXT_WEAK);
    };
    caption("#", cell((0.0, INDEX_WIDTH - SPACE_S)), egui::Align::Max);
    caption("Titel", cell(cells.title), egui::Align::Min);
    for (column, label) in [(cells.artist, "Künstler"), (cells.album, "Album")] {
        if let Some(column) = column {
            caption(label, cell(column), egui::Align::Min);
        }
    }
    paint_icon(
        p,
        Icon::Clock,
        cell(cells.duration).right_center() - egui::vec2(8.0, 0.0),
        16.0,
        TEXT_WEAK,
    );
    p.hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        stroke(1.0, border()),
    );
}

/// One artist: avatar, name and album count; returns `true` when clicked.
fn artist_row(ui: &mut egui::Ui, artist: &Artist, width: f32) -> bool {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(width, ROW_HEIGHT + SPACE_M),
        egui::Sense::click(),
    );
    let hovered = response.hovered();
    let p = ui.painter();
    if hovered {
        p.rect_filled(rect, RADIUS_M, hover_fill());
    }
    paint_avatar(p, rect.left_center() + egui::vec2(SPACE_XS + 20.0, 0.0), 20.0, &artist.name);
    let count = album_count(artist.album_count);
    let count_width = p
        .layout_no_wrap(count.clone(), font(TEXT_SMALL), TEXT_WEAK)
        .size()
        .x;
    let name = egui::Rect::from_min_max(
        rect.min + egui::vec2(SPACE_XL * 2.0, 0.0),
        egui::pos2(rect.right() - SPACE_L - count_width, rect.bottom()),
    );
    let galley = text_line(ui, &artist.name, name.width(), font(TEXT_BODY), TEXT, egui::Align::Min);
    galley_in(p, name, galley, TEXT);
    p.text(
        rect.right_center() - egui::vec2(SPACE_L, 0.0),
        egui::Align2::RIGHT_CENTER,
        count,
        font(TEXT_SMALL),
        TEXT_WEAK,
    );
    response.clicked()
}

/// Big avatar, artist name and album count above the artist's albums.
fn artist_header(ui: &mut egui::Ui, name: &str, count: Option<usize>) {
    let (_, rect) = ui.allocate_space(egui::vec2(ui.available_width(), HEADER_AVATAR));
    let p = ui.painter();
    let avatar = rect.left_center() + egui::vec2(HEADER_AVATAR / 2.0, 0.0);
    paint_avatar(p, avatar, HEADER_AVATAR / 2.0, name);
    let title = p.layout_no_wrap(name.to_owned(), font(TEXT_HEADING), TEXT);
    let count = count.map(|count| {
        let count = p.layout_no_wrap(album_count(count), font(TEXT_BODY), TEXT_WEAK);
        (count.size().y, count)
    });
    let left = rect.left() + HEADER_AVATAR + SPACE_XL;
    let above = count.as_ref().map_or(0.0, |(height, _)| height + SPACE_XS);
    p.galley(
        egui::pos2(left, rect.bottom() - above - title.size().y),
        title,
        TEXT,
    );
    if let Some((_, count)) = count {
        p.galley(egui::pos2(left, rect.bottom() - count.size().y), count, TEXT_WEAK);
    }
}

/// Left cell of a row of the login form: the field's name, centered beside it.
fn login_label(ui: &mut egui::Ui, label: &str) {
    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.add(egui::Label::new(
            egui::RichText::new(label).color(TEXT_WEAK),
        ));
    });
}

/// Text input of the login form; returns `true` when Enter was pressed in it.
fn login_input(ui: &mut egui::Ui, value: &mut String, secret: bool, hint: &str, width: f32) -> bool {
    let response = ui.add(
        egui::TextEdit::singleline(value)
            .password(secret)
            .hint_text(hint)
            .desired_width(width)
            .min_size(egui::vec2(width, CONTROL))
            .margin(egui::Margin::symmetric(SPACE_M as i8, 8)),
    );
    response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
}

/// Label and text field of one row of the login form.
fn login_field(ui: &mut egui::Ui, label: &str, value: &mut String, secret: bool, hint: &str) -> bool {
    login_label(ui, label);
    let submitted = login_input(ui, value, secret, hint, FIELD_WIDTH);
    ui.end_row();
    submitted
}

struct App {
    settings: Settings,
    logged_in: bool,
    client: Option<Arc<Client>>,
    view: View,
    artists: Vec<Artist>,
    albums: Vec<Album>,
    album: Option<Album>,
    songs: Vec<Song>,
    playlists: Vec<Playlist>,
    search: String,
    search_hit: SearchHit,
    now_playing: Option<Song>,
    textures: HashMap<String, egui::TextureHandle>,
    pending_covers: HashSet<String>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    player: Player,
    loading: usize,
    status: Option<String>,
    login_error: Option<String>,
    ready: Ready,
    /// The stream of the chosen song has not arrived yet.
    stream_pending: bool,
    /// Album whose first track starts as soon as its track list arrives.
    autoplay: Option<String>,
    /// The player's state at the start of this frame.
    playback: Playback,
}

fn settings_path() -> PathBuf {
    let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    base.join("klang").join("settings.json")
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        install_style(&cc.egui_ctx);
        let settings: Settings = std::fs::read_to_string(settings_path())
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        let (tx, rx) = channel();
        let mut app = Self {
            logged_in: !settings.base.is_empty(),
            settings,
            client: None,
            view: View::Albums,
            artists: Vec::new(),
            albums: Vec::new(),
            album: None,
            songs: Vec::new(),
            playlists: Vec::new(),
            search: String::new(),
            search_hit: SearchHit::default(),
            now_playing: None,
            textures: HashMap::new(),
            pending_covers: HashSet::new(),
            tx,
            rx,
            player: Player::spawn(),
            loading: 0,
            status: None,
            login_error: None,
            ready: Ready::default(),
            stream_pending: false,
            autoplay: None,
            playback: Playback::default(),
        };
        if app.logged_in {
            app.connect(&cc.egui_ctx);
        }
        app
    }

    fn connect(&mut self, ctx: &egui::Context) {
        let _ = std::fs::create_dir_all(settings_path().parent().unwrap_or(PathBuf::from(".").as_path()));
        if let Ok(raw) = serde_json::to_string_pretty(&self.settings) {
            let _ = std::fs::write(settings_path(), raw);
        }
        match Client::new(self.settings.clone()) {
            Ok(client) => {
                self.client = Some(Arc::new(client));
                self.login_error = None;
                // Prove the credentials work instead of failing later on an
                // empty library, and show which server answered.
                self.spawn(ctx, |client| match client.ping() {
                    Ok(version) => Msg::Version(version),
                    Err(error) => Msg::Error(error),
                });
                self.refresh(ctx);
            }
            Err(error) => {
                self.client = None;
                self.login_error = Some(error);
            }
        }
    }

    fn refresh(&mut self, ctx: &egui::Context) {
        self.load_albums(ctx, "alphabeticalByName");
        self.load_artists(ctx);
        self.load_playlists(ctx);
    }

    fn spawn<F>(&mut self, ctx: &egui::Context, work: F)
    where
        F: FnOnce(Arc<Client>) -> Msg + Send + 'static,
    {
        let Some(client) = self.client.clone() else { return };
        let tx = self.tx.clone();
        self.loading += 1;
        ctx.request_repaint();
        std::thread::spawn(move || {
            let message = work(client);
            let _ = tx.send(message);
        });
    }

    fn load_albums(&mut self, ctx: &egui::Context, kind: &str) {
        self.ready.albums = false;
        let kind = kind.to_string();
        self.spawn(ctx, move |client| match client.album_list(&kind, 500) {
            Ok(albums) => Msg::Albums(albums),
            Err(error) => Msg::Error(error),
        });
    }

    fn load_artists(&mut self, ctx: &egui::Context) {
        self.ready.artists = false;
        self.spawn(ctx, move |client| match client.artists() {
            Ok(artists) => Msg::Artists(artists),
            Err(error) => Msg::Error(error),
        });
    }

    fn load_playlists(&mut self, ctx: &egui::Context) {
        self.ready.playlists = false;
        self.spawn(ctx, move |client| match client.playlists() {
            Ok(playlists) => Msg::Playlists(playlists),
            Err(error) => Msg::Error(error),
        });
    }

    fn open_album(&mut self, ctx: &egui::Context, album: &Album, autoplay: bool) {
        let id = album.id.clone();
        let known = album.clone();
        self.view = View::Album { id: id.clone() };
        self.album = Some(known);
        self.songs.clear();
        self.ready.songs = false;
        self.autoplay = autoplay.then_some(id.clone());
        self.spawn(ctx, move |client| match client.album(&id) {
            Ok((album, songs)) => Msg::AlbumTracks(Box::new(album), songs),
            Err(error) => Msg::Error(error),
        });
    }

    fn open_playlist(&mut self, ctx: &egui::Context, playlist: &Playlist) {
        let id = playlist.id.clone();
        self.view = View::Playlist {
            id: id.clone(),
            name: playlist.name.clone(),
        };
        self.songs.clear();
        self.ready.songs = false;
        self.autoplay = None;
        self.spawn(ctx, move |client| match client.playlist_songs(&id) {
            Ok(songs) => Msg::PlaylistTracks(songs),
            Err(error) => Msg::Error(error),
        });
    }

    fn open_artist(&mut self, ctx: &egui::Context, artist: &Artist) {
        let id = artist.id.clone();
        let name = artist.name.clone();
        self.view = View::ArtistAlbums {
            id: id.clone(),
            name: name.clone(),
        };
        self.albums.clear();
        self.ready.albums = false;
        self.spawn(ctx, move |client| match client.artist_albums(&id) {
            Ok(albums) => Msg::Albums(albums),
            Err(error) => Msg::Error(error),
        });
    }

    fn run_search(&mut self, ctx: &egui::Context) {
        let query = self.search.trim().to_string();
        if query.is_empty() {
            return;
        }
        self.view = View::Search;
        self.search_hit = SearchHit::default();
        self.ready.search = false;
        self.spawn(ctx, move |client| match client.search(&query) {
            Ok(hit) => Msg::Search(hit),
            Err(error) => Msg::Error(error),
        });
    }

    fn play(&mut self, ctx: &egui::Context, song: &Song) {
        let song = song.clone();
        self.now_playing = Some(song.clone());
        self.stream_pending = true;
        self.spawn(ctx, move |client| match client.stream(&song.id) {
            Ok(bytes) => Msg::Stream(Box::new(song), bytes),
            Err(error) => Msg::Error(error),
        });
    }

    fn ensure_cover(&mut self, ctx: &egui::Context, cover_id: &str) {
        if cover_id.is_empty()
            || self.textures.contains_key(cover_id)
            || self.pending_covers.contains(cover_id)
        {
            return;
        }
        self.pending_covers.insert(cover_id.to_string());
        let id = cover_id.to_string();
        self.spawn(ctx, move |client| match client.cover(&id, 400) {
            Ok(bytes) => Msg::Cover(id, bytes),
            Err(error) => Msg::Error(error),
        });
    }

    /// Stable identity of the current view, so each one keeps its own scroll position.
    fn view_key(&self) -> String {
        match &self.view {
            View::Albums => "albums".to_owned(),
            View::Artists => "artists".to_owned(),
            View::Playlists => "playlists".to_owned(),
            View::Search => "search".to_owned(),
            View::ArtistAlbums { id, .. } => format!("artist/{id}"),
            View::Album { id } => format!("album/{id}"),
            View::Playlist { id, .. } => format!("playlist/{id}"),
        }
    }

    fn pump(&mut self, ctx: &egui::Context) {
        while let Ok(message) = self.rx.try_recv() {
            self.loading = self.loading.saturating_sub(1);
            match message {
                Msg::Version(version) => self.status = Some(format!("Server {version}")),
                Msg::Artists(artists) => {
                    self.artists = artists;
                    self.ready.artists = true;
                }
                Msg::Albums(albums) => {
                    self.albums = albums;
                    self.ready.albums = true;
                }
                Msg::AlbumTracks(album, songs) => {
                    self.album = Some(*album);
                    self.songs = songs;
                    self.ready.songs = true;
                    // The play button on an album's tile was clicked: start it now.
                    let starts = self.autoplay.as_deref()
                        == self.album.as_ref().map(|album| album.id.as_str());
                    self.autoplay = None;
                    if starts {
                        if let Some(first) = self.songs.first().cloned() {
                            self.play(ctx, &first);
                        }
                    }
                }
                Msg::Playlists(playlists) => {
                    self.playlists = playlists;
                    self.ready.playlists = true;
                }
                Msg::PlaylistTracks(songs) => {
                    self.songs = songs;
                    self.ready.songs = true;
                }
                Msg::Search(hit) => {
                    self.search_hit = hit;
                    self.ready.search = true;
                }
                Msg::Cover(id, bytes) => {
                    self.pending_covers.remove(&id);
                    if let Ok(image) = image::load_from_memory(&bytes) {
                        let rgba = image.to_rgba8();
                        let size = [rgba.width() as usize, rgba.height() as usize];
                        let pixels = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                        let texture = ctx.load_texture(id.clone(), pixels, Default::default());
                        self.textures.insert(id, texture);
                    }
                }
                Msg::Stream(song, bytes) => {
                    self.player.play(bytes);
                    self.now_playing = Some(*song);
                    self.stream_pending = false;
                }
                Msg::Error(error) => {
                    self.status = Some(error);
                    self.ready = Ready::SETTLED;
                    self.autoplay = None;
                    // A stream that never arrives leaves nothing to play.
                    if self.stream_pending && !self.player.state().active {
                        self.now_playing = None;
                    }
                    self.stream_pending = false;
                }
            }
        }
        if self.loading > 0 {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
    }

    // -- frame --------------------------------------------------------------

    /// One frame: the login card until the client is up, then the three-pane layout.
    fn draw(&mut self, ctx: &egui::Context) {
        if !self.logged_in || self.client.is_none() {
            self.login_ui(ctx);
            return;
        }
        self.sidebar(ctx);
        self.top_bar(ctx);
        self.player_bar(ctx);
        self.content_panel(ctx);
    }

    // -- login --------------------------------------------------------------

    fn login_ui(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default()
            .frame(surface(BG, egui::Margin::same(0)))
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                let (center, reach) = (rect.center(), rect.size().max_elem() * 0.6);
                glow(ui.painter(), center, reach, 0.055);
                glow(ui.painter(), center, reach * 0.45, 0.07);
            });
        let card = egui::Frame {
            fill: ELEVATED,
            stroke: stroke(1.0, border()),
            corner_radius: RADIUS_XL,
            shadow: egui::Shadow {
                offset: [0, 24],
                blur: 48,
                spread: 0,
                color: egui::Color32::from_black_alpha(110),
            },
            inner_margin: egui::Margin::same(32),
            ..Default::default()
        };
        egui::Area::new(egui::Id::new("login"))
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                card.show(ui, |ui| self.login_form(ui, ctx));
            });
    }

    fn login_form(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Settings {
            base,
            user,
            password,
            api_key,
            basic_user,
            basic_password,
        } = &mut self.settings;
        ui.set_width(LOGIN_WIDTH);
        ui.spacing_mut().item_spacing = egui::vec2(SPACE_L, SPACE_S);
        ui.visuals_mut().text_edit_bg_color = Some(SURFACE);

        // Wordmark and subtitle.
        let (_, brand) = ui.allocate_space(egui::vec2(LOGIN_WIDTH, TEXT_DISPLAY * 1.3));
        let word = ui
            .painter()
            .layout_no_wrap("klang".to_owned(), font(TEXT_DISPLAY), ACCENT);
        let mark = ICON * 1.5;
        let left = brand.center().x - (mark + SPACE_M + word.size().x) / 2.0;
        paint_icon(
            ui.painter(),
            Icon::Mark,
            egui::pos2(left + mark / 2.0, brand.center().y),
            mark,
            ACCENT,
        );
        ui.painter().galley(
            egui::pos2(left + mark + SPACE_M, brand.center().y - word.size().y / 2.0),
            word,
            ACCENT,
        );
        ui.add(
            egui::Label::new(egui::RichText::new("Navidrome / Subsonic verbinden").color(TEXT_WEAK))
                .halign(egui::Align::Center),
        );

        #[cfg(test)]
        eprintln!("PROBE after-brand min={:?} max={:?} avail={:?}", ui.min_rect(), ui.max_rect(), ui.available_rect_before_wrap());
        let mut submit = false;
        ui.add_space(SPACE_XL);
        section_label(ui, "Server");
        ui.add_space(SPACE_XS);
        egui::Grid::new("login-server")
            .num_columns(2)
            .spacing([SPACE_M, SPACE_S])
            .show(ui, |ui| {
                submit |= login_field(ui, "Server", base, false, "https://music.example.org");
                submit |= login_field(ui, "Benutzer", user, false, "");
                submit |= login_field(ui, "Passwort", password, true, "");
            });
        #[cfg(test)]
        eprintln!("PROBE after-grid1 min={:?} max={:?} avail={:?}", ui.min_rect(), ui.max_rect(), ui.available_rect_before_wrap());
        ui.add_space(SPACE_XL);
        section_label(ui, "Gateway (optional)");
        ui.add_space(SPACE_XS);
        egui::Grid::new("login-gateway")
            .num_columns(2)
            .spacing([SPACE_M, SPACE_S])
            .show(ui, |ui| {
                submit |= login_field(ui, "API-Key", api_key, false, "X-Api-Key des Gateways");
                login_label(ui, "Basic Auth");
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = SPACE_M;
                    let half = (FIELD_WIDTH - SPACE_M) / 2.0;
                    submit |= login_input(ui, basic_user, false, "Benutzer", half);
                    submit |= login_input(ui, basic_password, true, "Passwort", half);
                });
                ui.end_row();
            });

        #[cfg(test)]
        eprintln!("PROBE after-grid2 min={:?} max={:?} avail={:?}", ui.min_rect(), ui.max_rect(), ui.available_rect_before_wrap());
        ui.add_space(SPACE_XL);
        submit |= accent_button(ui, None, "Verbinden", LOGIN_WIDTH).clicked();
        if let Some(error) = &self.login_error {
            ui.add_space(SPACE_M);
            egui::Frame {
                fill: DANGER.gamma_multiply(0.14),
                stroke: stroke(1.0, DANGER.gamma_multiply(0.35)),
                corner_radius: RADIUS_M,
                inner_margin: egui::Margin::symmetric(12, 8),
                ..Default::default()
            }
            .show(ui, |ui| {
                ui.add(egui::Label::new(egui::RichText::new(error.clone()).color(DANGER)).wrap());
            });
        }
        #[cfg(test)]
        eprintln!("PROBE end min={:?} max={:?} avail={:?}", ui.min_rect(), ui.max_rect(), ui.available_rect_before_wrap());
        if submit {
            self.logged_in = true;
            self.connect(ctx);
        }
    }

    // -- sidebar ------------------------------------------------------------

    fn sidebar(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("nav")
            .resizable(false)
            .exact_width(SIDEBAR_WIDTH)
            .frame(surface(PANEL, egui::Margin::symmetric(12, 0)))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(SPACE_S, SPACE_XS);

                // The wordmark sits level with the toolbar next to it.
                let (_, brand) = ui.allocate_space(egui::vec2(ui.available_width(), TOP_BAR_HEIGHT));
                let mark = brand.left_center() + egui::vec2(SPACE_M + ICON / 2.0, 0.0);
                paint_icon(ui.painter(), Icon::Mark, mark, ICON, ACCENT);
                ui.painter().text(
                    mark + egui::vec2(ICON / 2.0 + SPACE_M, 0.0),
                    egui::Align2::LEFT_CENTER,
                    "klang",
                    font(TEXT_TITLE + 2.0),
                    TEXT,
                );

                ui.add_space(SPACE_M);
                section_label(ui, "Bibliothek");
                ui.add_space(SPACE_XS);
                let entries = [
                    (Icon::Albums, "Alben", View::Albums),
                    (Icon::Artists, "Künstler", View::Artists),
                    (Icon::Playlists, "Playlists", View::Playlists),
                ];
                for (icon, label, target) in entries {
                    let selected =
                        std::mem::discriminant(&self.view) == std::mem::discriminant(&target);
                    if nav_entry(ui, Some(icon), label, selected) {
                        self.view = target;
                    }
                }

                ui.add_space(SPACE_L);
                section_label(ui, "Meine Playlists");
                ui.add_space(SPACE_XS);
                let playlists = self.playlists.clone();
                let (ready, view) = (self.ready.playlists, self.view.clone());
                egui::ScrollArea::vertical()
                    .id_salt("nav-playlists")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for playlist in &playlists {
                            let selected = matches!(&view, View::Playlist { id, .. } if *id == playlist.id);
                            if nav_entry(ui, None, &playlist.name, selected) {
                                self.open_playlist(ctx, playlist);
                            }
                        }
                        if ready && playlists.is_empty() {
                            ui.add_space(SPACE_XS);
                            ui.add(egui::Label::new(
                                egui::RichText::new("keine Playlists")
                                    .size(TEXT_SMALL)
                                    .color(text_faint()),
                            ));
                        }
                    });
            });
    }

    // -- toolbar ------------------------------------------------------------

    fn top_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("top")
            .exact_height(TOP_BAR_HEIGHT)
            .frame(surface(BG, egui::Margin::symmetric(16, 0)))
            .show(ctx, |ui| {
                // Reload on the left, status on the right, search in the middle.
                let mut bar = Bar::new(ui, ui.available_height(), SEARCH_WIDTH);
                if icon_button(&mut bar.left, Icon::Reload, "Neu laden").clicked() {
                    self.refresh(ctx);
                }
                self.search_field(ctx, &mut bar.middle);
                self.status_ui(&mut bar.right);
            });
    }

    fn search_field(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.x = SPACE_S;
        ui.visuals_mut().text_edit_bg_color = Some(ELEVATED);
        let widgets = &mut ui.visuals_mut().widgets;
        for state in [&mut widgets.inactive, &mut widgets.hovered, &mut widgets.active] {
            state.corner_radius = PILL;
        }

        let button = ui
            .painter()
            .layout_no_wrap("Suchen".to_owned(), font(TEXT_BODY), TEXT)
            .size()
            .x
            + SPACE_XL;
        let width = SEARCH_WIDTH - button - SPACE_S;
        let response = ui.add(
            egui::TextEdit::singleline(&mut self.search)
                .hint_text("Suchen…")
                .desired_width(width)
                .min_size(egui::vec2(width, CONTROL))
                .margin(egui::Margin {
                    left: 34,
                    right: 12,
                    top: 8,
                    bottom: 8,
                }),
        );
        paint_icon(
            ui.painter(),
            Icon::Search,
            response.rect.left_center() + egui::vec2(17.0, 0.0),
            16.0,
            TEXT_WEAK,
        );
        let enter = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if enter || quiet_button(ui, "Suchen").clicked() {
            self.run_search(ctx);
        }
    }

    fn status_ui(&self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.x = SPACE_M;
        if self.loading > 0 {
            ui.add(egui::Spinner::new().size(ICON).color(ACCENT));
        }
        if let Some(status) = &self.status {
            // "Server <version>" is good news; everything else is a failed request.
            let color = if status.starts_with("Server ") { TEXT_WEAK } else { DANGER };
            ui.add(
                egui::Label::new(egui::RichText::new(status.clone()).size(TEXT_SMALL).color(color))
                    .truncate(),
            );
        }
    }

    // -- player bar ---------------------------------------------------------

    fn player_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("player")
            .exact_height(PLAYER_BAR_HEIGHT)
            .frame(surface(PANEL, egui::Margin::symmetric(16, 0)))
            .show(ctx, |ui| {
                // Equal side zones keep the transport controls centered.
                let mut bar = Bar::new(ui, ui.available_height(), PLAY_BUTTON + SPACE_S + CONTROL);
                self.now_playing_ui(ctx, &mut bar.left);
                self.transport_ui(&mut bar.middle);
                if let Some(song) = &self.now_playing {
                    bar.right.add(egui::Label::new(
                        egui::RichText::new(format_duration(song.duration))
                            .size(TEXT_SMALL)
                            .color(TEXT_WEAK),
                    ));
                }
            });
    }

    fn now_playing_ui(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.x = SPACE_M;
        let Some(song) = self.now_playing.clone() else {
            self.cover_thumb(ui, "", COVER_THUMB);
            ui.add(egui::Label::new(
                egui::RichText::new("nichts läuft").color(TEXT_WEAK),
            ));
            return;
        };
        self.ensure_cover(ctx, &song.cover_art);
        self.cover_thumb(ui, &song.cover_art, COVER_THUMB);
        stacked_lines(ui, &song.title, &song.artist, ui.available_width());
    }

    fn transport_ui(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.x = SPACE_S;
        let loaded = self.now_playing.is_some();
        // Play and pause share the one accent button; it spins while the stream loads.
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(PLAY_BUTTON, PLAY_BUTTON),
            egui::Sense::click(),
        );
        let fill = match (loaded, response.is_pointer_button_down_on(), response.hovered()) {
            (false, _, _) => ELEVATED,
            (_, true, _) => accent_pressed(),
            (_, _, true) => accent_hover(),
            _ => ACCENT,
        };
        let p = ui.painter();
        p.circle_filled(rect.center(), PLAY_BUTTON / 2.0, fill);
        if self.playback.loading {
            let spinner = egui::Rect::from_center_size(rect.center(), egui::vec2(PLAY_BUTTON / 2.0, PLAY_BUTTON / 2.0));
            egui::Spinner::new()
                .size(PLAY_BUTTON / 2.0)
                .color(ON_ACCENT)
                .paint_at(ui, spinner);
        } else {
            let icon = if self.playback.playing { Icon::Pause } else { Icon::Play };
            paint_icon(
                p,
                icon,
                rect.center(),
                PLAY_BUTTON * 0.6,
                if loaded { ON_ACCENT } else { text_faint() },
            );
        }
        focus_ring(ui, rect, PILL, &response);
        if loaded && response.clicked() {
            self.player.toggle();
        }
        if round_icon_button(ui, Icon::Stop).clicked() {
            self.player.stop();
            self.now_playing = None;
            self.stream_pending = false;
        }
    }

    // -- content ------------------------------------------------------------

    fn content_panel(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default()
            .frame(surface(BG, egui::Margin { right: SPACE_S as i8, ..Default::default() }))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(self.view_key())
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(SPACE_S, SPACE_S);
                        surface(egui::Color32::TRANSPARENT, egui::Margin::symmetric(24, 16))
                            .show(ui, |ui| self.content(ctx, ui));
                    });
            });
    }

    fn content(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let view = self.view.clone();
        match &view {
            View::Albums => {
                view_heading(ui, "Alben");
                self.album_grid(ctx, ui);
            }
            View::Artists => {
                view_heading(ui, "Künstler");
                self.artist_list(ctx, ui);
            }
            View::Playlists => {
                view_heading(ui, "Playlists");
                self.playlist_grid(ctx, ui);
            }
            View::Search => self.search_view(ctx, ui),
            View::ArtistAlbums { name, .. } => {
                artist_header(ui, name, self.ready.albums.then_some(self.albums.len()));
                ui.add_space(SPACE_XL);
                self.album_grid(ctx, ui);
            }
            View::Album { .. } => self.album_view(ctx, ui),
            View::Playlist { id, name } => self.playlist_view(ctx, ui, id, name),
        }
    }

    fn album_grid(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let albums = self.albums.clone();
        if albums.is_empty() {
            list_state(
                ui,
                self.ready.albums,
                Icon::Albums,
                "Alben werden geladen…",
                "keine Alben",
            );
            return;
        }
        self.album_tiles(ctx, ui, &albums);
    }

    /// A grid of album covers that fills the width.
    fn album_tiles(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, albums: &[Album]) {
        let card = tile_width(ui.available_width(), SPACE_XL, 176.0, 208.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(SPACE_XL, SPACE_XL);
            for album in albums {
                self.ensure_cover(ctx, &album.cover_art);
                let action = self.tile(
                    ui,
                    &album.id,
                    &album.cover_art,
                    &album.name,
                    &album.artist,
                    card,
                    true,
                );
                match action {
                    TileAction::Play => self.open_album(ctx, album, true),
                    TileAction::Open => self.open_album(ctx, album, false),
                    TileAction::None => {}
                }
            }
        });
    }

    fn playlist_grid(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let playlists = self.playlists.clone();
        if playlists.is_empty() {
            list_state(
                ui,
                self.ready.playlists,
                Icon::Playlists,
                "Playlists werden geladen…",
                "keine Playlists",
            );
            return;
        }
        let card = tile_width(ui.available_width(), SPACE_XL, 176.0, 208.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(SPACE_XL, SPACE_XL);
            for playlist in &playlists {
                self.ensure_cover(ctx, &playlist.cover_art);
                let second = format!("{} Titel", playlist.song_count);
                if self.tile(
                    ui,
                    &playlist.id,
                    &playlist.cover_art,
                    &playlist.name,
                    &second,
                    card,
                    false,
                ) != TileAction::None
                {
                    self.open_playlist(ctx, playlist);
                }
            }
        });
    }

    fn artist_list(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let artists = self.artists.clone();
        if artists.is_empty() {
            list_state(
                ui,
                self.ready.artists,
                Icon::Artists,
                "Künstler werden geladen…",
                "keine Künstler",
            );
            return;
        }
        self.artist_tiles(ctx, ui, &artists);
    }

    /// Artist rows in as many columns as fit.
    fn artist_tiles(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, artists: &[Artist]) {
        let width = tile_width(ui.available_width(), SPACE_L, 250.0, 420.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(SPACE_L, SPACE_XS);
            for artist in artists {
                if artist_row(ui, artist, width) {
                    self.open_artist(ctx, artist);
                }
            }
        });
    }

    fn search_view(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        view_heading(ui, "Suche");
        let hit = self.search_hit.clone();
        if !self.ready.search {
            loading_state(ui, "Es wird gesucht…");
            return;
        }
        if hit.artists.is_empty() && hit.albums.is_empty() && hit.songs.is_empty() {
            empty_state(
                ui,
                Icon::Search,
                "Nichts gefunden",
                "Versuch es mit einem anderen Suchbegriff.",
            );
            return;
        }
        if !hit.artists.is_empty() {
            section_label(ui, "Künstler");
            ui.add_space(SPACE_XS);
            self.artist_tiles(ctx, ui, &hit.artists);
            ui.add_space(SPACE_M);
        }
        if !hit.albums.is_empty() {
            section_label(ui, "Alben");
            ui.add_space(SPACE_XS);
            self.album_tiles(ctx, ui, &hit.albums);
            ui.add_space(SPACE_M);
        }
        if !hit.songs.is_empty() {
            section_label(ui, "Titel");
            ui.add_space(SPACE_XS);
            self.song_list(ctx, ui, &hit.songs, Columns::BOTH);
        }
    }

    fn album_view(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let album = self.album.clone();
        let songs = self.songs.clone();
        if let Some(album) = album {
            // Artist and year are known from the grid; count and length once the tracks are.
            let mut meta = vec![album.artist.clone()];
            if let Some(year) = album.year {
                meta[0].push_str(&format!(" · {year}"));
            }
            // Count and length once the tracks are in; until then what the grid already knew.
            meta.push(if songs.is_empty() {
                format!("{} Titel", album.song_count)
            } else {
                track_meta(&songs)
            });
            self.detail_header(
                ctx,
                ui,
                &album.cover_art,
                "Album",
                &album.name,
                &meta,
                songs.first().cloned(),
            );
            ui.add_space(SPACE_S);
        }
        if songs.is_empty() {
            list_state(ui, self.ready.songs, Icon::Note, "Titel werden geladen…", "Keine Titel");
            return;
        }
        self.song_list(ctx, ui, &songs, Columns::NONE);
    }

    fn playlist_view(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, id: &str, name: &str) {
        let songs = self.songs.clone();
        let playlist = self.playlists.iter().find(|playlist| playlist.id == id).cloned();
        let cover = playlist.as_ref().map_or("", |playlist| playlist.cover_art.as_str());
        let count = playlist.as_ref().map_or(songs.len(), |playlist| playlist.song_count);
        let meta = if songs.is_empty() {
            vec![format!("{count} Titel")]
        } else {
            vec![track_meta(&songs)]
        };
        self.detail_header(ctx, ui, cover, "Playlist", name, &meta, None);
        ui.add_space(SPACE_S);
        if songs.is_empty() {
            list_state(ui, self.ready.songs, Icon::Note, "Titel werden geladen…", "Keine Titel");
            return;
        }
        self.song_list(ctx, ui, &songs, Columns::BOTH);
    }

    /// Cover on the left; kind, name, meta lines and an optional play button on the right.
    fn detail_header(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        cover_id: &str,
        kind: &str,
        title: &str,
        meta: &[String],
        play_first: Option<Song>,
    ) {
        self.ensure_cover(ctx, cover_id);
        let mut row = zone(
            ui,
            egui::vec2(ui.available_width(), HEADER_COVER),
            egui::Layout::left_to_right(egui::Align::Min),
        );
        row.spacing_mut().item_spacing.x = SPACE_XL;
        self.cover_thumb(&mut row, cover_id, HEADER_COVER);
        let width = row.available_width().max(0.0);
        let mut info = zone(
            &mut row,
            egui::vec2(width, HEADER_COVER),
            egui::Layout::bottom_up(egui::Align::Min),
        );
        info.spacing_mut().item_spacing.y = SPACE_XS;
        // Bottom-up, so the first widget added sits at the bottom of the cover.
        if let Some(first) = play_first {
            if accent_button(&mut info, Some(Icon::Play), "Alles abspielen", 168.0).clicked() {
                self.play(ctx, &first);
            }
            info.add_space(SPACE_L);
        }
        for line in meta.iter().rev() {
            info.add(egui::Label::new(
                egui::RichText::new(line).size(TEXT_BODY).color(TEXT_WEAK),
            ));
        }
        info.add(egui::Label::new(
            egui::RichText::new(title)
                .size(TEXT_HEADING)
                .color(TEXT),
        ));
        info.add(egui::Label::new(
            egui::RichText::new(kind.to_uppercase())
                .size(TEXT_CAPTION)
                .color(TEXT_WEAK),
        ));
    }

    fn song_list(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, songs: &[Song], columns: Columns) {
        let cells = cells(ui.available_width(), columns);
        song_header(ui, &cells);
        ui.spacing_mut().item_spacing.y = 0.0;
        for song in songs {
            self.song_row(ctx, ui, song, &cells);
        }
    }

    fn song_row(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, song: &Song, cells: &Cells) {
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), ROW_HEIGHT),
            egui::Sense::click(),
        );
        let current = self.now_playing.as_ref().is_some_and(|now| now.id == song.id);
        let playing = current && self.playback.playing;
        let hovered = response.hovered();
        let p = ui.painter();
        let cell = |(x, width): (f32, f32)| {
            egui::Rect::from_min_size(
                egui::pos2(rect.left() + x, rect.top()),
                egui::vec2(width, rect.height()),
            )
        };
        let text = |text: &str, rect: egui::Rect, font: egui::FontId, color: egui::Color32, halign: egui::Align| {
            let galley = text_line(ui, text, rect.width(), font, color, halign);
            galley_in(p, rect, galley, color);
        };

        if current {
            p.rect_filled(rect, RADIUS_S, accent_tint(if hovered { 0.28 } else { 0.18 }));
        } else if hovered {
            p.rect_filled(rect, RADIUS_S, hover_fill());
        }

        // The number gives way to a play control under the pointer, and to
        // bars while the track is playing.
        let number = cell((0.0, INDEX_WIDTH - SPACE_S));
        let control = number.right_center() - egui::vec2(ICON / 2.0 - 2.0, 0.0);
        if hovered && (playing || !current) {
            let (icon, color) = if playing { (Icon::Pause, ACCENT) } else { (Icon::Play, TEXT) };
            paint_icon(p, icon, control, ICON, color);
        } else if playing {
            paint_icon(p, Icon::Playing, control, ICON, ACCENT);
        } else if song.track > 0 {
            text(&song.track.to_string(), number, font(TEXT_SMALL), text_faint(), egui::Align::Max);
        }
        text(&song.title, cell(cells.title), font(TEXT_BODY), if current { ACCENT } else { TEXT }, egui::Align::Min);
        for (column, value) in [(cells.artist, &song.artist), (cells.album, &song.album)] {
            if let Some(column) = column {
                text(value, cell(column), font(TEXT_SMALL), TEXT_WEAK, egui::Align::Min);
            }
        }
        text(
            &format_duration(song.duration),
            cell(cells.duration),
            font(TEXT_SMALL),
            TEXT_WEAK,
            egui::Align::Max,
        );

        if response.clicked() {
            if playing {
                self.player.toggle();
            } else {
                self.play(ctx, song);
            }
        }
    }

    // -- covers -------------------------------------------------------------

    /// Cover as a clickable widget; a placeholder tile until the image arrives.
    fn cover(&self, ui: &mut egui::Ui, cover_id: &str, size: f32) -> egui::Response {
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::click());
        self.paint_cover(ui, cover_id, rect, RADIUS_L);
        response
    }

    /// A cover that only decorates, e.g. the thumbnail in the player bar.
    fn cover_thumb(&self, ui: &mut egui::Ui, cover_id: &str, size: f32) {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
        self.paint_cover(ui, cover_id, rect, RADIUS_M);
    }

    /// The cover texture if it is cached, else a quiet placeholder of the same size.
    fn paint_cover(&self, ui: &egui::Ui, cover_id: &str, rect: egui::Rect, radius: egui::CornerRadius) {
        let p = ui.painter_at(rect.expand(1.0));
        match self.textures.get(cover_id) {
            Some(texture) => {
                egui::Image::new(egui::load::SizedTexture::new(texture.id(), rect.size()))
                    .corner_radius(radius)
                    .paint_at(ui, rect);
                p.rect_stroke(rect, radius, stroke(1.0, border()), egui::StrokeKind::Inside);
            }
            None => {
                p.rect_filled(rect, radius, ELEVATED);
                paint_icon(&p, Icon::Note, rect.center(), rect.width() * 0.26, text_faint());
            }
        }
    }

    /// Cover, title and a quieter second line under it. The whole tile opens the
    /// item; a playable one grows an accent play button over the cover on hover.
    fn tile(
        &self,
        ui: &mut egui::Ui,
        id: &str,
        cover_id: &str,
        title: &str,
        second: &str,
        size: f32,
        playable: bool,
    ) -> TileAction {
        let tile_id = egui::Id::new(("klang-tile", id));
        let title_line = text_line(ui, title, size, font(TEXT_BODY), TEXT, egui::Align::Min);
        let second_line = text_line(ui, second, size, font(TEXT_SMALL), TEXT_WEAK, egui::Align::Min);
        let text_height = SPACE_S + title_line.size().y + second_line.size().y;
        let mut card = zone(
            ui,
            egui::vec2(size, size + text_height),
            egui::Layout::top_down(egui::Align::Min),
        );
        card.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);

        let cover = self.cover(&mut card, cover_id, size);
        let text_rect = egui::Rect::from_min_size(
            cover.rect.left_bottom() + egui::vec2(0.0, SPACE_S),
            egui::vec2(size, text_height - SPACE_S),
        );
        let title_hit = card.interact(text_rect, tile_id.with("title"), egui::Sense::click());
        // Hovering anywhere on the tile counts, so the play button never flickers away.
        let hover = card
            .interact(cover.rect.union(text_rect), tile_id.with("hover"), egui::Sense::hover())
            .contains_pointer();

        let p = card.painter();
        p.galley(text_rect.min, title_line.clone(), TEXT);
        p.galley(
            text_rect.min + egui::vec2(0.0, title_line.size().y),
            second_line,
            TEXT_WEAK,
        );

        let hover = ui.ctx().animate_bool_with_time(tile_id.with("fade"), hover, 0.12);
        let mut action = TileAction::None;
        if hover > 0.01 {
            p.rect_filled(cover.rect, RADIUS_L, TEXT.gamma_multiply(0.22 * hover));
            if playable {
                let button = COVER_PLAY * (0.8 + 0.2 * hover);
                let inset = egui::vec2(SPACE_M + button / 2.0, SPACE_M + button / 2.0);
                let center = cover.rect.right_bottom() - inset;
                let hit = card.interact(
                    egui::Rect::from_center_size(center, egui::vec2(COVER_PLAY, COVER_PLAY)),
                    tile_id.with("play"),
                    egui::Sense::click(),
                );
                p.circle_filled(center, button / 2.0, accent_tint(hover));
                paint_icon(p, Icon::Play, center, button * 0.5, ON_ACCENT.gamma_multiply(hover));
                if hit.hovered() {
                    p.circle_stroke(center, button / 2.0 + 2.0, stroke(2.0, accent_tint(0.35)));
                }
                if hit.clicked() {
                    action = TileAction::Play;
                }
            }
        }
        if action == TileAction::None && (cover.clicked() || title_hit.clicked()) {
            action = TileAction::Open;
        }
        if title_line.elided {
            title_hit.on_hover_text(title.to_owned());
        }
        action
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.pump(ctx);
        self.playback = Playback::of(&self.player, self.stream_pending);
        self.draw(ctx);
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([820.0, 560.0])
            .with_title("klang"),
        ..Default::default()
    };
    eframe::run_native(
        "klang",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
}
