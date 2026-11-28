//! TV mode: Android TV and Fire TV, from the sofa with the remote alone.
//!
//! The app shows the same views, laid out for ten feet (`App::tv_screen`),
//! and the D-pad moves through them: an arrow moves the focus to the nearest
//! control in that direction, Select presses it, Back goes back, the media
//! keys play. egui's own arrow-key focus sees neither scroll areas nor
//! popups and stops when nothing has the focus, so the focus model here takes
//! over: it looks at every control drawn this frame, keeps the focus inside an
//! open popup, scrolls the content to the focused control and draws the ring.
//!
//! Typing: a NativeActivity offers the system keyboard no text field
//! (EditorInfo inputType 0), and Android TV's keyboard then does not show at
//! all. So text fields get a keyboard of our own, a grid of keys the D-pad
//! moves through (`App::tv_keyboard`). Typing from a hardware keyboard, or
//! `adb shell input text`, into the focused field still works.

use std::collections::HashMap;
use std::sync::Mutex;

use super::*;

/// The screen is this many points tall in TV mode, whatever the TV's pixels:
/// 2.25 pixels per point on a 1080p picture, so everything is an eighth
/// larger than on Android TV's 540 dp canvas.
pub const HEIGHT: f32 = 480.0;

/// Whether klang runs on a TV. `KLANG_TV=1` (or `0`) decides on any
/// platform, to try the TV layout on the desktop; on Android the system says
/// (the television UI mode, or the leanback feature every Android TV has).
pub fn detect() -> bool {
    match std::env::var("KLANG_TV").ok().as_deref() {
        Some("1" | "true" | "yes") => return true,
        Some("0" | "false" | "no") => return false,
        _ => {}
    }
    #[cfg(target_os = "android")]
    {
        android::is_tv()
    }
    #[cfg(not(target_os = "android"))]
    {
        false
    }
}

/// TV mode is on (set once at the start), for code far from `App`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub static ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Make the screen `HEIGHT` points tall: large type and targets on any TV.
pub fn fit_zoom(ctx: &egui::Context) {
    let native = ctx.native_pixels_per_point().unwrap_or(1.0);
    let pixels = ctx.screen_rect().height() * ctx.pixels_per_point();
    let zoom = pixels / HEIGHT / native;
    if pixels > 0.0 && (zoom - ctx.zoom_factor()).abs() > 0.01 {
        ctx.set_zoom_factor(zoom);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dir {
    Up,
    Down,
    Left,
    Right,
}

/// Remote buttons egui has no keys for (only Android reports them).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub enum Media {
    PlayPause,
    Play,
    Pause,
    Stop,
    Next,
    Previous,
    FastForward,
    Rewind,
}

/// Media keys pressed since the last frame (filled by `Remote` on Android).
static MEDIA: Mutex<Vec<Media>> = Mutex::new(Vec::new());

pub fn take_media() -> Vec<Media> {
    MEDIA.lock().map(|mut keys| std::mem::take(&mut *keys)).unwrap_or_default()
}

/// Leave the app for the TV's home screen; the music plays on.
pub fn leave(ctx: &egui::Context) {
    #[cfg(target_os = "android")]
    {
        let _ = ctx;
        android::leave();
    }
    #[cfg(not(target_os = "android"))]
    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
}

/// A control that can take the focus, as drawn this frame.
#[derive(Clone, Copy)]
struct Target {
    id: egui::Id,
    layer: egui::LayerId,
    rect: egui::Rect,
    /// The part not cut off by its scroll area.
    visible: egui::Rect,
}

impl Target {
    fn on_screen(&self) -> bool {
        self.visible.is_positive()
    }

    fn clipped(&self) -> bool {
        !self.visible.expand(0.5).contains_rect(self.rect)
    }
}

/// The focus model's state; `App::tv` holds it while in TV mode.
#[derive(Default)]
pub struct Tv {
    /// Arrows pressed this frame, taken away from egui.
    moves: Vec<Dir>,
    /// Back (or Escape) was pressed.
    pub back: bool,
    /// Select was pressed on a text field (or the search opened): the
    /// keyboard comes up for the focused field.
    pub raise_keyboard: bool,
    /// The text field the on-screen keyboard types into, while it is open.
    pub typing: Option<egui::Id>,
    /// The keyboard's shift key is on.
    shift: bool,
    /// A text field has the focus (as of the last frame).
    editing: bool,
    /// The control the focus moved to lies outside the content's view: the
    /// content scrolls to it on the next frame.
    pub reveal: Option<egui::Rect>,
    /// The focused control on each view, by view key, to come back to.
    remembered: HashMap<String, egui::Id>,
    /// The view key of the last frame.
    view: String,
    /// The focus last frame, and the last one outside a popup.
    focused: Option<egui::Id>,
    outside: Option<egui::Id>,
    /// The focus went to the rail only because the view had nothing yet (an
    /// album whose tracks are on their way): it moves on once there is.
    parked: Option<egui::Id>,
    /// Content starts right of this x (the rail's edge).
    pub content_left: f32,
}

impl Tv {
    /// Take the remote's keys out of the input before egui sees them: the
    /// arrows (also in a text field: the on-screen keyboard types at its end,
    /// and the D-pad must not get stuck in a field), Back, and Select on a
    /// text field, which opens the keyboard. Enter from a
    /// hardware keyboard still submits; the D-pad's center has no physical
    /// key, which tells them apart.
    pub fn filter(&mut self, input: &mut egui::RawInput) {
        let editing = self.editing;
        let (moves, back, raise) = (&mut self.moves, &mut self.back, &mut self.raise_keyboard);
        input.events.retain(|event| {
            let egui::Event::Key { key, physical_key, pressed, .. } = event else {
                return true;
            };
            let dir = match key {
                egui::Key::ArrowUp => Some(Dir::Up),
                egui::Key::ArrowDown => Some(Dir::Down),
                egui::Key::ArrowLeft => Some(Dir::Left),
                egui::Key::ArrowRight => Some(Dir::Right),
                _ => None,
            };
            if let Some(dir) = dir {
                if *pressed {
                    moves.push(dir);
                }
                return false;
            }
            match key {
                egui::Key::Escape | egui::Key::BrowserBack => {
                    *back |= *pressed;
                    false
                }
                egui::Key::Enter if editing && physical_key.is_none() => {
                    *raise |= *pressed;
                    false
                }
                _ => true,
            }
        });
    }

    /// After the frame is drawn: move the focus as the arrows asked, give it
    /// a home when it has none, and draw the ring. `view` is the view key.
    pub fn end_frame(&mut self, ctx: &egui::Context, view: &str) {
        let targets = targets(ctx);
        let mut focused = ctx.memory(|m| m.focused());
        if view != self.view {
            let left = std::mem::replace(&mut self.view, view.to_owned());
            if let Some(id) = self.focused {
                self.remembered.insert(left, id);
            }
        }
        let find = |id: Option<egui::Id>| id.and_then(|id| targets.iter().find(|t| t.id == id).copied());
        let mut current = find(focused);
        let popup = targets.iter().any(|t| t.layer.order >= egui::Order::Foreground);
        if current.is_none_or(|t| popup && t.layer.order < egui::Order::Foreground) {
            // Into an open popup; back to where the focus was before it, to
            // the control last used on this view, or the first one.
            let content = first(targets.iter().filter(|t| t.rect.left() >= self.content_left));
            current = if popup {
                first(targets.iter())
            } else {
                find(self.outside).or_else(|| find(self.remembered.get(view).copied())).or(content)
            };
            if current.is_none() {
                current = first(targets.iter());
                self.parked = current.map(|t| t.id);
            }
            if let Some(target) = current {
                self.focus(ctx, target);
                focused = Some(target.id);
            }
        } else if self.parked.is_some() && self.parked == focused {
            if let Some(target) = first(targets.iter().filter(|t| t.rect.left() >= self.content_left)) {
                self.parked = None;
                self.focus(ctx, target);
                current = Some(target);
                focused = Some(target.id);
            }
        }
        if !self.moves.is_empty() {
            self.parked = None;
        }
        for dir in std::mem::take(&mut self.moves) {
            let Some(from) = current else { break };
            if let Some(target) = nearest(&targets, from.rect, dir, self.content_left) {
                self.focus(ctx, target);
                current = Some(target);
                focused = Some(target.id);
            }
        }
        self.focused = focused;
        if !popup {
            self.outside = focused;
        }
        self.editing = focused.is_some_and(|id| egui::TextEdit::load_state(ctx, id).is_some());
        if let Some(target) = current {
            paint_ring(ctx, target);
        }
        if std::mem::take(&mut self.raise_keyboard) && self.editing {
            self.typing = focused;
        }
        // The field went away (the view changed): so does the keyboard.
        if let Some(id) = self.typing {
            if !ctx.viewport(|viewport| viewport.this_pass.widgets.contains(id)) {
                self.typing = None;
            }
        }
        ctx.data_mut(|d| match self.typing {
            Some(id) => d.insert_temp(typing_key(), id),
            None => d.remove::<egui::Id>(typing_key()),
        });
    }

    fn focus(&mut self, ctx: &egui::Context, target: Target) {
        ctx.memory_mut(|m| m.request_focus(target.id));
        if target.clipped() {
            self.reveal = Some(target.rect);
        }
    }
}

/// Where the text field the keyboard types into is named, for `take_typed`.
fn typing_key() -> egui::Id {
    egui::Id::new("klang-tv-typing")
}

/// Keys typed on the on-screen keyboard for field `id`, not yet in it;
/// '\u{8}' deletes one character.
fn typed_key(id: egui::Id) -> egui::Id {
    egui::Id::new("klang-tv-typed").with(id)
}

/// What the field shows, for the keyboard's own line.
fn shown_key() -> egui::Id {
    egui::Id::new("klang-tv-shown")
}

/// For a text field with `id` and its `value`: put in what the on-screen
/// keyboard typed for it (if it types into this field). Returns `true` when
/// the value changed. `secret` shows dots on the keyboard's line.
/// (The iPhone types in a native field instead.)
#[cfg_attr(target_os = "ios", allow(dead_code))]
pub fn take_typed(ui: &egui::Ui, id: egui::Id, value: &mut String, secret: bool) -> bool {
    if ui.ctx().data(|d| d.get_temp::<egui::Id>(typing_key())) != Some(id) {
        return false;
    }
    let typed: String = ui.ctx().data_mut(|d| d.remove_temp(typed_key(id))).unwrap_or_default();
    for key in typed.chars() {
        if key == '\u{8}' {
            value.pop();
        } else {
            value.push(key);
        }
    }
    let shown = if secret { "•".repeat(value.chars().count()) } else { value.clone() };
    ui.ctx().data_mut(|d| d.insert_temp(shown_key(), shown));
    !typed.is_empty()
}

/// Every control drawn this frame that can be focused and pressed; a
/// control inside another (a track row's heart) is left to the pointer, the
/// D-pad stops on the row. A popup's own click area (egui's "bring to
/// front") and scroll bars are no controls.
fn targets(ctx: &egui::Context) -> Vec<Target> {
    let all: Vec<Target> = ctx.viewport(|viewport| {
        viewport
            .this_pass
            .widgets
            .layers()
            .flat_map(|(_, widgets)| widgets.iter())
            .filter(|w| w.enabled && w.sense.senses_click() && w.sense.is_focusable() && w.rect.is_positive())
            .filter(|w| w.id != w.layer_id.id.with("move"))
            // Scroll bars are no stop either; every control is wider than they are.
            .filter(|w| w.rect.width().min(w.rect.height()) >= 16.0)
            .map(|w| Target { id: w.id, layer: w.layer_id, rect: w.rect, visible: w.interact_rect })
            .collect()
    });
    // An open popup (a menu, the speakers) keeps the focus to itself.
    let top = all.iter().map(|t| t.layer.order).max().unwrap_or(egui::Order::Background);
    let floor = if top >= egui::Order::Foreground { egui::Order::Foreground } else { egui::Order::Background };
    let shown: Vec<Target> = all.into_iter().filter(|t| t.layer.order >= floor).collect();
    shown
        .iter()
        .filter(|t| !shown.iter().any(|outer| outer.id != t.id && outer.rect != t.rect && outer.rect.contains_rect(t.rect)))
        .copied()
        .collect()
}

/// The top left control, preferring one in view.
fn first<'a>(targets: impl Iterator<Item = &'a Target>) -> Option<Target> {
    let targets: Vec<&Target> = targets.collect();
    let in_view = targets.iter().any(|t| t.on_screen());
    targets
        .into_iter()
        .filter(|t| t.on_screen() || !in_view)
        .min_by(|a, b| (a.rect.top().round(), a.rect.left()).partial_cmp(&(b.rect.top().round(), b.rect.left())).unwrap_or(std::cmp::Ordering::Equal))
        .copied()
}

/// How far apart two ranges are; 0 when they overlap.
fn gap(a: egui::Rangef, b: egui::Rangef) -> f32 {
    (a.min - b.max).max(b.min - a.max).max(0.0)
}

/// The control the arrow `dir` leads to from `from`: the nearest one beyond
/// it in that direction, where being off to the side counts double, and of
/// equals the one lined up with `from` (a row's first button, the tile below).
/// Up and down stay on their side of `split` (the rail's edge): down from the
/// rail's last entry goes nowhere, not into the albums.
fn nearest(targets: &[Target], from: egui::Rect, dir: Dir, split: f32) -> Option<Target> {
    let side = |rect: egui::Rect| rect.left() >= split;
    targets
        .iter()
        .filter(|t| t.rect != from)
        .filter(|t| matches!(dir, Dir::Left | Dir::Right) || side(t.rect) == side(from))
        .filter_map(|t| {
            let r = t.rect;
            let (main, cross, align) = match dir {
                Dir::Right => (r.left() - from.right(), gap(r.y_range(), from.y_range()), (r.top() - from.top()).abs()),
                Dir::Left => (from.left() - r.right(), gap(r.y_range(), from.y_range()), (r.top() - from.top()).abs()),
                Dir::Down => (r.top() - from.bottom(), gap(r.x_range(), from.x_range()), (r.left() - from.left()).abs()),
                Dir::Up => (from.top() - r.bottom(), gap(r.x_range(), from.x_range()), (r.left() - from.left()).abs()),
            };
            // Beyond `from`'s edge (a few points of overlap allowed), not just off to the side.
            let ahead = main > -4.0;
            ahead.then_some((main.max(0.0) + 2.0 * cross + 0.05 * align, *t))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, t)| t)
}

/// The focus ring: an accent ring around the control and a lighter wash
/// over it, on the control's own layer so popups stay above it. Round
/// buttons get a round ring.
fn paint_ring(ctx: &egui::Context, target: Target) {
    if !target.on_screen() {
        return;
    }
    let ring = target.rect.expand(3.0);
    let side = target.rect.width();
    let round = (side - target.rect.height()).abs() < 1.0 && side <= 72.0;
    let radius = if round { egui::CornerRadius::same((ring.width() / 2.0).min(255.0) as u8) } else { egui::CornerRadius::same(11) };
    let painter = ctx.layer_painter(target.layer).with_clip_rect(target.visible.expand(8.0));
    painter.rect_filled(ring, radius, egui::Color32::from_white_alpha(16));
    painter.rect_stroke(ring, radius, stroke(3.0, ACCENT), egui::StrokeKind::Outside);
}

/// The rail's width, without the safe area left of it.
const RAIL: f32 = 196.0;
/// Round buttons on the TV's player, and its play button.
const BUTTON: f32 = 52.0;
const PLAY: f32 = 68.0;
/// Seconds the fast-forward and rewind keys jump.
const JUMP: u64 = 15;

/// A round button: the accent when `filled` (play), else a raised disc with
/// the icon in the accent when `lit` (shuffle on, a heart).
fn round_button(ui: &mut egui::Ui, icon: Icon, size: f32, filled: bool, lit: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::click());
    let p = ui.painter();
    let (fill, color) = match (filled, lit) {
        (true, _) => (ACCENT, ON_ACCENT),
        (false, true) => (ELEVATED, ACCENT),
        (false, false) => (ELEVATED, TEXT),
    };
    p.circle_filled(rect.center(), size / 2.0, fill);
    paint_icon(p, icon, rect.center(), size * 0.4, color);
    response
}

impl App {
    /// Before drawing: the media keys and Back.
    pub(crate) fn tv_input(&mut self, ctx: &egui::Context) {
        for key in take_media() {
            self.media_key(ctx, key);
        }
        if self.tv.as_mut().is_some_and(|tv| std::mem::take(&mut tv.back)) {
            self.tv_back(ctx);
        }
    }

    /// After drawing: the focus moves and its ring.
    pub(crate) fn tv_end_frame(&mut self, ctx: &egui::Context) {
        let view = if self.logged_in && self.client.is_some() { self.view_key() } else { "login".to_owned() };
        if let Some(tv) = &mut self.tv {
            tv.end_frame(ctx, &view);
        }
    }

    /// The on-screen keyboard, at the bottom while a field is typed into: what
    /// the field holds on top, keys in rows below, all within the D-pad's reach.
    pub(crate) fn tv_keyboard(&mut self, ctx: &egui::Context) {
        let Some(tv) = &mut self.tv else { return };
        let Some(field) = tv.typing else { return };
        const ROWS: [&str; 5] = ["1234567890", "qwertyuiop", "asdfghjkl@", "zxcvbnm.-_", "/:?&=#+!'"];
        const KEY: egui::Vec2 = egui::vec2(46.0, 38.0);
        let screen = ctx.screen_rect();
        let width = KEY.x * 10.0 + SPACE_XS * 9.0;
        let mut typed = String::new();
        let mut close = false;
        egui::Area::new(egui::Id::new("tv-keyboard"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::CENTER_BOTTOM)
            .fixed_pos(egui::pos2(screen.center().x, screen.bottom() - (screen.height() * 0.05).round()))
            .show(ctx, |ui| {
                egui::Frame {
                    fill: ELEVATED,
                    stroke: stroke(1.0, border()),
                    corner_radius: RADIUS_XL,
                    inner_margin: egui::Margin::same(16),
                    shadow: egui::Shadow { offset: [0, 12], blur: 32, spread: 0, color: egui::Color32::from_black_alpha(140) },
                    ..Default::default()
                }
                .show(ui, |ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing = egui::vec2(SPACE_XS, SPACE_XS);
                    let shown: String = ctx.data(|d| d.get_temp(shown_key())).unwrap_or_default();
                    let (line, _) = ui.allocate_exact_size(egui::vec2(width, KEY.y), egui::Sense::hover());
                    ui.painter().rect_filled(line, BUTTON_RADIUS, SURFACE);
                    // The start of the text, or its end once it is longer than the line.
                    let room = width - 2.0 * SPACE_M;
                    let shown = format!("{shown}|");
                    let fits = ui.painter().layout_no_wrap(shown.clone(), font(TEXT_TITLE + 2.0), TEXT).size().x <= room;
                    let text = text_line(ui, &shown, room, font(TEXT_TITLE + 2.0), TEXT, if fits { egui::Align::Min } else { egui::Align::Max });
                    galley_in(ui.painter(), line.shrink2(egui::vec2(SPACE_M, 0.0)), text, TEXT);
                    ui.add_space(SPACE_XS);
                    let key = |ui: &mut egui::Ui, label: &str, size: egui::Vec2, accent: bool| {
                        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
                        ui.painter().rect_filled(rect, RADIUS_M, if accent { ACCENT } else { SURFACE });
                        let color = if accent { ON_ACCENT } else { TEXT };
                        // Delete is the arrow back; Inter has no ⌫.
                        if label == "\u{8}" {
                            paint_icon(ui.painter(), Icon::Back, rect.center(), ICON, color);
                        } else {
                            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, label, strong(TEXT_TITLE), color);
                        }
                        response.clicked()
                    };
                    for row in ROWS {
                        ui.horizontal(|ui| {
                            for letter in row.chars() {
                                let letter = if tv.shift { letter.to_ascii_uppercase() } else { letter };
                                if key(ui, &letter.to_string(), KEY, false) {
                                    typed.push(letter);
                                }
                            }
                        });
                    }
                    ui.horizontal(|ui| {
                        let wide = |keys: f32| egui::vec2(KEY.x * keys + SPACE_XS * (keys - 1.0), KEY.y);
                        if key(ui, if tv.shift { "abc" } else { "ABC" }, wide(2.0), false) {
                            tv.shift = !tv.shift;
                        }
                        if key(ui, "", wide(4.0), false) {
                            typed.push(' ');
                        }
                        if key(ui, "\u{8}", wide(2.0), false) {
                            typed.push('\u{8}');
                        }
                        if key(ui, t(Key::Done), wide(2.0), true) {
                            close = true;
                        }
                    });
                });
            });
        if !typed.is_empty() {
            ctx.data_mut(|d| d.get_temp_mut_or_default::<String>(typed_key(field)).push_str(&typed));
        }
        if close {
            tv.typing = None;
        }
    }

    fn media_key(&mut self, ctx: &egui::Context, key: Media) {
        let sounding = self.sounding();
        match key {
            Media::PlayPause => self.toggle_play(ctx),
            Media::Play if !sounding => self.toggle_play(ctx),
            Media::Pause | Media::Stop if sounding => self.toggle_play(ctx),
            Media::Next => self.step(ctx, 1),
            // As on a CD player: back to the start first, then the song before.
            Media::Previous if self.playback.elapsed > 3 => self.seek_to(ctx, 0),
            Media::Previous => self.step(ctx, -1),
            Media::FastForward | Media::Rewind => {
                let Some(song) = &self.now_playing else { return };
                let at = if key == Media::FastForward {
                    (self.playback.elapsed + JUMP).min(song.duration.saturating_sub(1))
                } else {
                    self.playback.elapsed.saturating_sub(JUMP)
                };
                self.seek_to(ctx, at);
            }
            _ => {}
        }
    }

    /// Back closes a popup or the keyboard, then walks the history; on the
    /// start screen it leaves the app.
    fn tv_back(&mut self, ctx: &egui::Context) {
        if self.settings_open || self.speakers_open {
            self.settings_open = false;
            self.speakers_open = false;
        } else if let Some(tv) = self.tv.as_mut().filter(|tv| tv.typing.is_some()) {
            tv.typing = None;
        } else if self.logged_in && self.client.is_some() && !self.back.is_empty() {
            self.travel(ctx, -1);
        } else {
            leave(ctx);
        }
    }

    /// The TV layout: a rail on the left, the content beside it, all inside
    /// the 5 % margin a TV may cut off. The player takes the whole screen.
    pub(crate) fn tv_screen(&mut self, ctx: &egui::Context) {
        let screen = ctx.screen_rect();
        let (side, top) = ((screen.width() * 0.05).round(), (screen.height() * 0.05).round());
        let content_left = if matches!(self.view, View::NowPlaying) { screen.left() } else { self.tv_rail(ctx, side, top) };
        if let Some(tv) = &mut self.tv {
            tv.content_left = content_left;
        }
        self.content_panel(ctx);
    }

    /// The rail: logo, the library's views, search, the player, settings,
    /// and the server's state at the bottom. Returns its right edge.
    fn tv_rail(&mut self, ctx: &egui::Context, side: f32, top: f32) -> f32 {
        egui::SidePanel::left("tv-rail")
            .resizable(false)
            .exact_width(side + RAIL)
            .frame(surface(PANEL, egui::Margin { left: side as i8, right: SPACE_M as i8, top: top as i8, bottom: top as i8 }))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(SPACE_S, SPACE_XS);
                let (_, brand) = ui.allocate_space(egui::vec2(ui.available_width(), TOP_BAR_HEIGHT));
                let time = self.playback.playing.then(|| ui.input(|i| i.time));
                paint_logo_dancing(ui.painter(), brand.left_center() + egui::vec2(SPACE_S, 0.0), 26.0, time);
                ui.add_space(SPACE_M);
                let entries = [
                    (Icon::Albums, t(Key::Albums), View::Albums),
                    (Icon::Artists, t(Key::Artists), View::Artists),
                    (Icon::Playlists, "Playlists", View::Playlists),
                    (Icon::Heart, t(Key::Favorites), View::Favorites),
                    (Icon::Search, t(Key::Search), View::Search),
                    (Icon::Note, t(Key::NowPlaying), View::NowPlaying),
                ];
                for (icon, label, target) in entries {
                    let selected = std::mem::discriminant(&self.view) == std::mem::discriminant(&target);
                    if nav_entry(ui, Some(icon), None, label, selected) {
                        // Search opens the keyboard right away, as on any TV.
                        if matches!(target, View::Search) {
                            self.focus_search = true;
                        }
                        self.navigate(ctx, target);
                    }
                }
                let entry = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), NAV_ROW));
                if nav_entry(ui, Some(Icon::Settings), None, t(Key::Settings), self.settings_open) {
                    self.settings_open = !self.settings_open;
                }
                if self.settings_open {
                    // Right of the rail, its bottom level with the entry's (the
                    // popover stands on its anchor's right end).
                    let right = ui.max_rect().right() + SPACE_L + 320.0 + 32.0;
                    let bottom = entry.bottom() + SPACE_S;
                    let anchor = egui::Rect::from_min_max(egui::pos2(right - 1.0, bottom), egui::pos2(right, bottom + 1.0));
                    self.settings_panel(ctx, anchor, true);
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    ui.horizontal(|ui| self.status_ui(ui));
                });
                ui.max_rect().right() + SPACE_M
            })
            .inner
    }

    /// The player on a TV: the big cover on the left; title, progress, the
    /// buttons and the words on the right.
    pub(crate) fn tv_now_playing(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let Some(song) = self.now_playing.clone() else {
            empty_state(ui, Icon::Note, t(Key::NothingPlaying), t(Key::SelectToPlay));
            return;
        };
        self.ensure_cover(ctx, &song.cover_art);
        self.ensure_lyrics(ctx);
        let area = ui.max_rect();
        if let Some(tint) = self.tints.get(&song.cover_art).copied() {
            header_glow(ui, tint, area.height() * 0.5);
        }
        let side = (area.height() * 0.86).min(area.width() * 0.42).floor();
        let cover = egui::Rect::from_min_size(egui::pos2(area.left(), area.center().y - side / 2.0), egui::vec2(side, side));
        ui.painter().add(
            egui::Shadow { offset: [0, 16], blur: 40, spread: 0, color: egui::Color32::from_black_alpha(140) }.as_shape(cover, RADIUS_L),
        );
        self.paint_cover(ui, &song.cover_art, cover, RADIUS_L);
        let info = egui::Rect::from_min_max(egui::pos2(cover.right() + 40.0, cover.top()), area.right_bottom());
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(info).layout(egui::Layout::top_down(egui::Align::Min)));
        let width = info.width();
        ui.spacing_mut().item_spacing = egui::vec2(SPACE_L, SPACE_XS);

        let kind = match &self.casting {
            Some(speaker) => i18n::playing_on(&speaker.name),
            None => t(Key::NowPlaying).to_owned(),
        };
        ui.add(egui::Label::new(egui::RichText::new(kind.to_uppercase()).font(strong(TEXT_CAPTION + 1.0)).color(ACCENT)));
        let mut job = egui::text::LayoutJob::simple(song.title.clone(), strong(TEXT_DISPLAY), TEXT, width);
        job.wrap.max_rows = 2;
        ui.add(egui::Label::new(job));
        let second = if song.album.is_empty() { song.artist.clone() } else { format!("{} · {}", song.artist, song.album) };
        let line = text_line(&ui, &second, width, font(TEXT_TITLE + 2.0), TEXT_WEAK, egui::Align::Min);
        ui.add(egui::Label::new(line));

        // Progress: the line, elapsed on the left, the length on the right.
        ui.add_space(SPACE_XL);
        let (bar, _) = ui.allocate_exact_size(egui::vec2(width, 28.0), egui::Sense::hover());
        let track = egui::Rect::from_min_size(bar.left_top(), egui::vec2(width, 6.0));
        let elapsed = self.playback.elapsed.min(song.duration);
        let done = elapsed as f32 / song.duration.max(1) as f32;
        let p = ui.painter();
        p.rect_filled(track, PILL, SURFACE);
        let mut played = track;
        played.set_width(track.width() * done);
        p.rect_filled(played, PILL, ACCENT);
        for (text, align) in [(format_duration(elapsed), egui::Align2::LEFT_BOTTOM), (format_duration(song.duration), egui::Align2::RIGHT_BOTTOM)] {
            let at = if align == egui::Align2::LEFT_BOTTOM { bar.left_bottom() } else { bar.right_bottom() };
            p.text(at, align, text, font(TEXT_SMALL + 1.0), TEXT_WEAK);
        }

        // The buttons, all within reach of the D-pad.
        ui.add_space(SPACE_L);
        ui.allocate_ui_with_layout(egui::vec2(width, PLAY), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = SPACE_M;
            let position = self.queue_position();
            let casting = self.casting.is_some();
            if round_button(ui, Icon::Shuffle, BUTTON, false, self.shuffle).clicked() {
                self.toggle_shuffle();
            }
            let has_previous = casting || position.is_some_and(|index| index > 0) || self.playback.elapsed > 3;
            if round_button(ui, Icon::Previous, BUTTON, false, false).clicked() && has_previous {
                self.media_key(ctx, Media::Previous);
            }
            let play = round_button(ui, if self.sounding() { Icon::Pause } else { Icon::Play }, PLAY, true, false);
            if self.playback.loading {
                ui.painter().circle_filled(play.rect.center(), PLAY / 2.0, ACCENT);
                egui::Spinner::new().size(PLAY / 2.0).color(ON_ACCENT).paint_at(ui, play.rect.shrink(PLAY / 4.0));
            }
            if play.clicked() {
                self.toggle_play(ctx);
            }
            let has_next = casting || position.is_some_and(|index| index + 1 < self.queue.len());
            if round_button(ui, Icon::Next, BUTTON, false, false).clicked() && has_next {
                self.step(ctx, 1);
            }
            ui.add_space(SPACE_M);
            let hearted = self.hearts.contains(&song.id);
            if round_button(ui, if hearted { Icon::Heart } else { Icon::HeartOutline }, BUTTON, false, hearted).clicked() {
                self.toggle_heart(ctx, &song.id);
            }
            if self.extensions.echo {
                let cast = round_button(ui, Icon::Cast, BUTTON, false, casting);
                if cast.clicked() {
                    self.speakers_open = !self.speakers_open;
                    if self.speakers_open {
                        self.load_speakers();
                    }
                }
                if self.speakers_open {
                    self.speaker_picker(ctx, cast.rect);
                }
            }
        });

        // The words: the line being sung bright, the next ones after it.
        ui.add_space(SPACE_XL);
        let words = self.lyrics.as_ref().filter(|(id, _)| *id == song.id).and_then(|(_, words)| words.clone());
        let Some(words) = words.filter(|words| !words.is_empty()) else { return };
        let room = ui.available_height();
        let lines: Vec<(String, bool)> = if words.synced.is_empty() {
            words.plain.iter().filter(|line| !line.trim().is_empty()).map(|line| (line.clone(), false)).collect()
        } else {
            // A little ahead, so the line lights up as it starts.
            let now = self.playback.position_ms + 250;
            let current = words.synced.iter().rposition(|(at, _)| *at <= now).unwrap_or(0);
            // A pause shows as a note while it lasts; the lines after skip the gaps.
            let (_, now_sung) = &words.synced[current];
            let first = if now_sung.trim().is_empty() { "♪".to_owned() } else { now_sung.clone() };
            std::iter::once((first, true))
                .chain(words.synced[current + 1..].iter().filter(|(_, line)| !line.trim().is_empty()).map(|(_, line)| (line.clone(), false)))
                .collect()
        };
        let mut used = 0.0;
        for (line, current) in lines {
            let (size, color) = if current { (TEXT_HEADING - 4.0, TEXT) } else { (TEXT_TITLE + 2.0, TEXT_WEAK.gamma_multiply(0.8)) };
            let galley = text_line(&ui, &line, width, strong(size), color, egui::Align::Min);
            used += galley.size().y + SPACE_S;
            if used > room {
                break;
            }
            ui.add(egui::Label::new(galley));
            ui.add_space(SPACE_XS);
        }
    }
}

/// Android: the winit event loop with media keys picked out of the key
/// events; egui has no keys for them and drops them.
#[cfg(target_os = "android")]
pub struct Remote<'a>(pub eframe::EframeWinitApplication<'a>);

#[cfg(target_os = "android")]
impl winit::application::ApplicationHandler<eframe::UserEvent> for Remote<'_> {
    fn resumed(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
        self.0.resumed(event_loop);
    }

    fn window_event(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        window_id: winit::window::WindowId,
        event: winit::event::WindowEvent,
    ) {
        use winit::keyboard::{Key, NamedKey};
        if let winit::event::WindowEvent::KeyboardInput { event: key, .. } = &event {
            let media = match &key.logical_key {
                Key::Named(NamedKey::MediaPlayPause) => Some(Media::PlayPause),
                Key::Named(NamedKey::MediaPlay) => Some(Media::Play),
                Key::Named(NamedKey::MediaPause) => Some(Media::Pause),
                Key::Named(NamedKey::MediaStop) => Some(Media::Stop),
                Key::Named(NamedKey::MediaTrackNext) => Some(Media::Next),
                Key::Named(NamedKey::MediaTrackPrevious) => Some(Media::Previous),
                Key::Named(NamedKey::MediaFastForward) => Some(Media::FastForward),
                Key::Named(NamedKey::MediaRewind) => Some(Media::Rewind),
                _ => None,
            };
            if let (Some(media), true) = (media, key.state.is_pressed()) {
                if let Ok(mut keys) = MEDIA.lock() {
                    keys.push(media);
                }
            }
        }
        self.0.window_event(event_loop, window_id, event);
    }

    fn new_events(&mut self, event_loop: &winit::event_loop::ActiveEventLoop, cause: winit::event::StartCause) {
        self.0.new_events(event_loop, cause);
    }

    fn user_event(&mut self, event_loop: &winit::event_loop::ActiveEventLoop, event: eframe::UserEvent) {
        self.0.user_event(event_loop, event);
    }

    fn device_event(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        device_id: winit::event::DeviceId,
        event: winit::event::DeviceEvent,
    ) {
        self.0.device_event(event_loop, device_id, event);
    }

    fn about_to_wait(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
        self.0.about_to_wait(event_loop);
    }

    fn suspended(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
        self.0.suspended(event_loop);
    }

    fn exiting(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
        self.0.exiting(event_loop);
    }

    fn memory_warning(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
        self.0.memory_warning(event_loop);
    }
}

#[cfg(target_os = "android")]
mod android {
    use super::super::with_activity;

    /// UiModeManager says television, or the device has the leanback feature.
    pub fn is_tv() -> bool {
        with_activity(|env, activity| {
            let service = env.new_string("uimode")?;
            let manager = env
                .call_method(activity, "getSystemService", "(Ljava/lang/String;)Ljava/lang/Object;", &[(&service).into()])?
                .l()?;
            // Configuration.UI_MODE_TYPE_TELEVISION
            let television = !manager.is_null() && env.call_method(&manager, "getCurrentModeType", "()I", &[])?.i()? == 4;
            let packages = env
                .call_method(activity, "getPackageManager", "()Landroid/content/pm/PackageManager;", &[])?
                .l()?;
            let feature = env.new_string("android.software.leanback")?;
            let leanback = env
                .call_method(&packages, "hasSystemFeature", "(Ljava/lang/String;)Z", &[(&feature).into()])?
                .z()?;
            log::info!("klang: television mode {television}, leanback {leanback}");
            Ok(television || leanback)
        })
        .unwrap_or(false)
    }

    /// To the home screen, as Back on a TV app's start screen does; the
    /// activity stays, so the music plays on.
    pub fn leave() {
        let _ = with_activity(|env, activity| env.call_method(activity, "moveTaskToBack", "(Z)Z", &[true.into()]).map(|_| ()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(id: &str, x: f32, y: f32, w: f32, h: f32) -> Target {
        let rect = egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h));
        Target { id: egui::Id::new(id), layer: egui::LayerId::background(), rect, visible: rect }
    }

    #[test]
    fn arrows_move_through_a_grid_and_into_the_rail() {
        // A rail entry on the left, a 3x2 grid of tiles beside it.
        let mut all = vec![target("rail", 0.0, 100.0, 150.0, 40.0)];
        for row in 0..2 {
            for column in 0..3 {
                let name = format!("tile-{row}-{column}");
                all.push(target(&name, 200.0 + column as f32 * 120.0, 100.0 + row as f32 * 140.0, 100.0, 100.0));
            }
        }
        let at = |name: &str| all.iter().find(|t| t.id == egui::Id::new(name)).unwrap().rect;
        let go = |from: &str, dir| nearest(&all, at(from), dir, 180.0).map(|t| t.id);
        assert_eq!(go("tile-0-0", Dir::Right), Some(egui::Id::new("tile-0-1")));
        assert_eq!(go("tile-0-1", Dir::Down), Some(egui::Id::new("tile-1-1")));
        assert_eq!(go("tile-1-2", Dir::Up), Some(egui::Id::new("tile-0-2")));
        assert_eq!(go("tile-0-0", Dir::Left), Some(egui::Id::new("rail")));
        assert_eq!(go("rail", Dir::Right), Some(egui::Id::new("tile-0-0")));
        assert_eq!(go("tile-0-2", Dir::Right), None);
        assert_eq!(go("tile-0-0", Dir::Up), None);
        assert_eq!(go("rail", Dir::Down), None);
    }

    #[test]
    fn remote_keys_go_to_the_focus_model() {
        let key = |key, physical_key| egui::Event::Key { key, physical_key, pressed: true, repeat: false, modifiers: Default::default() };
        let mut tv = Tv::default();
        let mut input = egui::RawInput {
            events: vec![key(egui::Key::ArrowDown, None), key(egui::Key::BrowserBack, None), key(egui::Key::Enter, None)],
            ..Default::default()
        };
        tv.filter(&mut input);
        assert_eq!(tv.moves, vec![Dir::Down]);
        assert!(tv.back);
        // Select on a button is a click: egui gets the Enter.
        assert_eq!(input.events.len(), 1);

        tv.editing = true;
        let mut input = egui::RawInput {
            events: vec![key(egui::Key::ArrowLeft, None), key(egui::Key::Enter, None), key(egui::Key::Enter, Some(egui::Key::Enter))],
            ..Default::default()
        };
        tv.filter(&mut input);
        // Left leaves the field; Select raises the keyboard; a keyboard's Enter submits.
        assert_eq!(tv.moves, vec![Dir::Down, Dir::Left]);
        assert!(tv.raise_keyboard);
        assert_eq!(input.events.len(), 1);
    }
}
