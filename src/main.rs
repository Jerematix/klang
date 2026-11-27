//! klang - a fast native music client for Navidrome/Subsonic.
//!
//! Everything is one window: library on the left, content in the middle,
//! player at the bottom. Network and audio work happen on threads so the UI
//! never blocks.

mod api;
mod player;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use api::{format_duration, Album, Artist, Client, Playlist, SearchHit, Settings, Song};
use player::Player;

const ACCENT: egui::Color32 = egui::Color32::from_rgb(96, 200, 255);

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
}

fn settings_path() -> PathBuf {
    let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    base.join("klang").join("settings.json")
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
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
        };
        if app.logged_in {
            app.connect(&cc.egui_ctx);
        }
        app
    }

    fn connect(&mut self, ctx: &egui::Context) {
        match std::fs::create_dir_all(settings_path().parent().unwrap_or(PathBuf::from(".").as_path())) {
            _ => {}
        }
        if let Ok(raw) = serde_json::to_string_pretty(&self.settings) {
            let _ = std::fs::write(settings_path(), raw);
        }
        match Client::new(self.settings.clone()) {
            Ok(client) => {
                self.client = Some(Arc::new(client));
                self.login_error = None;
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
        let kind = kind.to_string();
        self.spawn(ctx, move |client| match client.album_list(&kind, 500) {
            Ok(albums) => Msg::Albums(albums),
            Err(error) => Msg::Error(error),
        });
    }

    fn load_artists(&mut self, ctx: &egui::Context) {
        self.spawn(ctx, move |client| match client.artists() {
            Ok(artists) => Msg::Artists(artists),
            Err(error) => Msg::Error(error),
        });
    }

    fn load_playlists(&mut self, ctx: &egui::Context) {
        self.spawn(ctx, move |client| match client.playlists() {
            Ok(playlists) => Msg::Playlists(playlists),
            Err(error) => Msg::Error(error),
        });
    }

    fn open_album(&mut self, ctx: &egui::Context, album: &Album) {
        let id = album.id.clone();
        let known = album.clone();
        self.view = View::Album { id: id.clone() };
        self.album = Some(known);
        self.songs.clear();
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
        self.spawn(ctx, move |client| match client.search(&query) {
            Ok(hit) => Msg::Search(hit),
            Err(error) => Msg::Error(error),
        });
    }

    fn play(&mut self, ctx: &egui::Context, song: &Song) {
        let song = song.clone();
        self.now_playing = Some(song.clone());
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

    /// Cover as a clickable widget; a grey tile until the image arrives.
    fn cover(&self, ui: &mut egui::Ui, cover_id: &str, size: f32) -> egui::Response {
        match self.textures.get(cover_id) {
            Some(texture) => ui.add(
                egui::ImageButton::new(egui::Image::new((texture.id(), egui::vec2(size, size)))),
            ),
            None => {
                let (rect, response) =
                    ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::click());
                ui.painter().rect_filled(rect, 6.0, egui::Color32::from_gray(38));
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "♪",
                    egui::FontId::proportional(size * 0.3),
                    egui::Color32::from_gray(90),
                );
                response
            }
        }
    }

    fn pump(&mut self, ctx: &egui::Context) {
        while let Ok(message) = self.rx.try_recv() {
            self.loading = self.loading.saturating_sub(1);
            match message {
                Msg::Version(version) => self.status = Some(format!("Server {version}")),
                Msg::Artists(artists) => self.artists = artists,
                Msg::Albums(albums) => self.albums = albums,
                Msg::AlbumTracks(album, songs) => {
                    self.album = Some(*album);
                    self.songs = songs;
                }
                Msg::Playlists(playlists) => self.playlists = playlists,
                Msg::PlaylistTracks(songs) => self.songs = songs,
                Msg::Search(hit) => self.search_hit = hit,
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
                }
                Msg::Error(error) => self.status = Some(error),
            }
        }
        if self.loading > 0 {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
    }

    fn login_ui(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(80.0);
                ui.heading(egui::RichText::new("klang").size(34.0).color(ACCENT));
                ui.label("Navidrome / Subsonic verbinden");
                ui.add_space(18.0);
            });
            let width = 520.0;
            ui.allocate_ui_with_layout(
                egui::vec2(width, 0.0),
                egui::Layout::top_down(egui::Align::Center),
                |ui| {
                    egui::Grid::new("login").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                        ui.label("Server");
                        ui.add(egui::TextEdit::singleline(&mut self.settings.base).hint_text("https://music.example.org").desired_width(340.0));
                        ui.end_row();
                        ui.label("Benutzer");
                        ui.add(egui::TextEdit::singleline(&mut self.settings.user).desired_width(340.0));
                        ui.end_row();
                        ui.label("Passwort");
                        ui.add(egui::TextEdit::singleline(&mut self.settings.password).password(true).desired_width(340.0));
                        ui.end_row();
                        ui.label("API-Key");
                        ui.add(egui::TextEdit::singleline(&mut self.settings.api_key).hint_text("X-Api-Key des Gateways (optional)").desired_width(340.0));
                        ui.end_row();
                        ui.label("Basic Auth");
                        ui.add(egui::TextEdit::singleline(&mut self.settings.basic_user).hint_text("Benutzer (optional)").desired_width(340.0));
                        ui.end_row();
                        ui.label("");
                        ui.add(egui::TextEdit::singleline(&mut self.settings.basic_password).password(true).hint_text("Passwort (optional)").desired_width(340.0));
                        ui.end_row();
                    });
                    ui.add_space(12.0);
                    if ui.button(egui::RichText::new("Verbinden").size(16.0)).clicked() {
                        self.logged_in = true;
                        self.connect(ctx);
                    }
                    if let Some(error) = &self.login_error {
                        ui.add_space(6.0);
                        ui.colored_label(egui::Color32::from_rgb(240, 120, 120), error);
                    }
                },
            );
        });
    }

    fn sidebar(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("nav")
            .resizable(false)
            .exact_width(232.0)
            .show(ctx, |ui| {
                ui.add_space(10.0);
                ui.label(egui::RichText::new("klang").size(22.0).color(ACCENT));
                ui.add_space(10.0);

                let entries = [
                    ("Alben", View::Albums),
                    ("Künstler", View::Artists),
                    ("Playlists", View::Playlists),
                ];
                for (label, target) in entries {
                    let selected = std::mem::discriminant(&self.view) == std::mem::discriminant(&target);
                    if ui.selectable_label(selected, egui::RichText::new(label).size(15.0)).clicked() {
                        self.view = target;
                    }
                }

                ui.add_space(12.0);
                ui.separator();
                ui.add_space(6.0);
                ui.label(egui::RichText::new("Meine Playlists").weak());
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    let playlists = self.playlists.clone();
                    for playlist in playlists {
                        if ui.selectable_label(false, &playlist.name).clicked() {
                            self.open_playlist(ctx, &playlist);
                        }
                    }
                });
            });
    }

    fn top_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button("⟳").on_hover_text("Neu laden").clicked() {
                    self.refresh(ctx);
                }
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text("Suchen…")
                        .desired_width(320.0),
                );
                if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    self.run_search(ctx);
                }
                if ui.button("Suchen").clicked() {
                    self.run_search(ctx);
                }
                if self.loading > 0 {
                    ui.spinner();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(status) = &self.status {
                        ui.label(egui::RichText::new(status.clone()).weak().small());
                    }
                });
            });
            ui.add_space(4.0);
        });
    }

    fn player_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("player").show(ctx, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let state = self.player.state();
                let label = if state.active && !state.paused { "⏸" } else { "▶" };
                if ui.add(egui::Button::new(egui::RichText::new(label).size(18.0))).clicked() {
                    self.player.toggle();
                }
                if ui.button("⏹").clicked() {
                    self.player.stop();
                }
                ui.add_space(8.0);
                match &self.now_playing {
                    Some(song) => {
                        ui.label(egui::RichText::new(song.title.clone()).strong());
                        ui.label(egui::RichText::new(format!("— {}", song.artist)).weak());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(egui::RichText::new(format_duration(song.duration)).weak());
                        });
                    }
                    None => {
                        ui.label(egui::RichText::new("nichts läuft").weak());
                    }
                }
            });
            ui.add_space(6.0);
        });
    }

    fn album_grid(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let albums = self.albums.clone();
        if albums.is_empty() {
            ui.label(egui::RichText::new("keine Alben").weak());
            return;
        }
        let card = 168.0;
        ui.horizontal_wrapped(|ui| {
            for album in albums {
                self.ensure_cover(ctx, &album.cover_art);
                ui.allocate_ui(egui::vec2(card, card + 46.0), |ui| {
                    ui.vertical(|ui| {
                        if self.cover(ui, &album.cover_art, card).clicked() {
                            self.open_album(ctx, &album);
                        }
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new(truncate(&album.name, 24)).strong());
                        ui.label(egui::RichText::new(truncate(&album.artist, 24)).weak().small());
                    });
                });
            }
        });
    }

    fn song_list(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, songs: &[Song]) {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for song in songs {
                ui.horizontal(|ui| {
                    if ui.button("▶").clicked() {
                        self.play(ctx, song);
                    }
                    ui.label(egui::RichText::new(format!("{:02}", song.track)).weak().monospace());
                    ui.label(truncate(&song.title, 60));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(egui::RichText::new(format_duration(song.duration)).weak().monospace());
                        if !song.album.is_empty() {
                            ui.label(egui::RichText::new(truncate(&song.album, 28)).weak().small());
                        }
                    });
                });
            }
        });
    }

    fn content(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        match &self.view {
            View::Albums => {
                ui.heading("Alben");
                ui.add_space(6.0);
                self.album_grid(ctx, ui);
            }
            View::Artists => {
                ui.heading("Künstler");
                ui.add_space(6.0);
                let artists = self.artists.clone();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for artist in artists {
                        if ui
                            .selectable_label(false, format!("{}  ({})", artist.name, artist.album_count))
                            .clicked()
                        {
                            self.open_artist(ctx, &artist);
                        }
                    }
                });
            }
            View::Playlists => {
                ui.heading("Playlists");
                ui.add_space(6.0);
                let playlists = self.playlists.clone();
                for playlist in playlists {
                    if ui
                        .selectable_label(false, format!("{}  ({} Titel)", playlist.name, playlist.song_count))
                        .clicked()
                    {
                        self.open_playlist(ctx, &playlist);
                    }
                }
            }
            View::Search => {
                ui.heading("Suche");
                ui.add_space(6.0);
                let hit = self.search_hit.clone();
                if !hit.artists.is_empty() {
                    ui.label(egui::RichText::new("Künstler").strong());
                    for artist in &hit.artists {
                        if ui.selectable_label(false, &artist.name).clicked() {
                            self.open_artist(ctx, artist);
                        }
                    }
                    ui.add_space(8.0);
                }
                if !hit.albums.is_empty() {
                    ui.label(egui::RichText::new("Alben").strong());
                    let albums = hit.albums.clone();
                    self.albums = albums;
                    self.album_grid(ctx, ui);
                    ui.add_space(8.0);
                }
                if !hit.songs.is_empty() {
                    ui.label(egui::RichText::new("Titel").strong());
                    let songs = hit.songs.clone();
                    self.song_list(ctx, ui, &songs);
                }
            }
            View::ArtistAlbums { name, .. } => {
                ui.heading(name.clone());
                ui.add_space(6.0);
                self.album_grid(ctx, ui);
            }
            View::Album { .. } => {
                let album = self.album.clone();
                let songs = self.songs.clone();
                if let Some(album) = album {
                    ui.horizontal(|ui| {
                        self.ensure_cover(ctx, &album.cover_art);
                        self.cover(ui, &album.cover_art, 160.0);
                        ui.vertical(|ui| {
                            ui.heading(album.name.clone());
                            ui.label(egui::RichText::new(album.artist.clone()).weak());
                            if let Some(year) = album.year {
                                ui.label(egui::RichText::new(year.to_string()).weak().small());
                            }
                            ui.add_space(8.0);
                            if ui.button("Alles abspielen").clicked() {
                                if let Some(first) = songs.first() {
                                    self.play(ctx, first);
                                }
                            }
                        });
                    });
                    ui.add_space(10.0);
                }
                self.song_list(ctx, ui, &songs);
            }
            View::Playlist { name, .. } => {
                ui.heading(name.clone());
                ui.add_space(6.0);
                let songs = self.songs.clone();
                self.song_list(ctx, ui, &songs);
            }
        }
    }
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.pump(ctx);
        if !self.logged_in || self.client.is_none() {
            self.login_ui(ctx);
            return;
        }
        self.top_bar(ctx);
        self.sidebar(ctx);
        self.player_bar(ctx);
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::Frame::NONE.inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                self.content(ctx, ui);
            });
        });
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
