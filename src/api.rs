//! Subsonic/Navidrome client: requests, auth and the small data model.
//!
//! Two auth layers are supported because the server may sit behind a reverse
//! proxy that asks for its own credentials:
//!   * the Subsonic token (`t`/`s` from the password) - Navidrome's own login,
//!   * an optional static header (`X-Api-Key`) and/or HTTP Basic for the proxy.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub base: String,
    pub user: String,
    pub password: String,
    /// Sent as `X-Api-Key` on every request (the auth gate in front of the server).
    pub api_key: String,
    /// Optional HTTP Basic pair for the same gate.
    pub basic_user: String,
    pub basic_password: String,
}

#[derive(Clone, Debug, Default)]
pub struct Artist {
    pub id: String,
    pub name: String,
    pub album_count: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Album {
    pub id: String,
    pub name: String,
    pub artist: String,
    pub cover_art: String,
    pub year: Option<i64>,
    pub song_count: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Song {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover_art: String,
    pub duration: u64,
    pub track: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub song_count: usize,
    pub cover_art: String,
}

#[derive(Clone, Debug, Default)]
pub struct SearchHit {
    pub artists: Vec<Artist>,
    pub albums: Vec<Album>,
    pub songs: Vec<Song>,
}

pub struct Client {
    http: reqwest::blocking::Client,
    settings: Settings,
}

fn text(value: Option<&Value>) -> String {
    value
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string()
}

fn number(value: Option<&Value>) -> u64 {
    value.and_then(|v| v.as_u64()).unwrap_or(0)
}

impl Client {
    pub fn new(settings: Settings) -> Result<Self, String> {
        let http = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(60))
            .connect_timeout(Duration::from_secs(10))
            .user_agent("klang/0.1")
            .build()
            .map_err(|error| format!("http client: {error}"))?;
        Ok(Self { http, settings })
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    fn request(&self, endpoint: &str, extra: &[(&str, String)]) -> Result<Value, String> {
        let salt = format!("{:x}", std::process::id());
        let token = format!("{:x}", md5::compute(format!("{}{}", self.settings.password, salt)));
        let mut url = format!(
            "{}/rest/{}.view?u={}&t={}&s={}&v=1.16.1&c=klang&f=json",
            self.settings.base.trim_end_matches('/'),
            endpoint,
            urlencode(&self.settings.user),
            token,
            salt
        );
        for (key, value) in extra {
            url.push('&');
            url.push_str(key);
            url.push('=');
            url.push_str(&urlencode(value));
        }

        let mut request = self.http.get(url);
        if !self.settings.api_key.is_empty() {
            request = request.header("X-Api-Key", &self.settings.api_key);
        }
        if !self.settings.basic_user.is_empty() {
            request = request.basic_auth(&self.settings.basic_user, Some(&self.settings.basic_password));
        }

        let response = request.send().map_err(|error| format!("{endpoint}: {error}"))?;
        let status = response.status();
        let body = response.bytes().map_err(|error| format!("{endpoint}: {error}"))?;
        if !status.is_success() {
            let snippet = String::from_utf8_lossy(&body[..body.len().min(200)]).to_string();
            return Err(format!("{endpoint}: HTTP {status} {snippet}"));
        }
        let payload: Value =
            serde_json::from_slice(&body).map_err(|error| format!("{endpoint}: {error}"))?;
        let root = payload
            .get("subsonic-response")
            .ok_or_else(|| format!("{endpoint}: unexpected response"))?;
        if root.get("status").and_then(|v| v.as_str()) != Some("ok") {
            let message = text(root.get("error").and_then(|e| e.get("message")));
            return Err(format!("{endpoint}: {message}"));
        }
        Ok(root.clone())
    }

    pub fn ping(&self) -> Result<String, String> {
        let root = self.request("ping", &[])?;
        Ok(text(root.get("version")))
    }

    pub fn artists(&self) -> Result<Vec<Artist>, String> {
        let root = self.request("getArtists", &[])?;
        let mut artists = Vec::new();
        if let Some(indexes) = root.pointer("/artists/index").and_then(|v| v.as_array()) {
            for index in indexes {
                if let Some(items) = index.get("artist").and_then(|v| v.as_array()) {
                    for item in items {
                        artists.push(Artist {
                            id: text(item.get("id")),
                            name: text(item.get("name")),
                            album_count: number(item.get("albumCount")) as usize,
                        });
                    }
                }
            }
        }
        artists.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        Ok(artists)
    }

    /// Albums of the whole library, newest or alphabetical, without walking
    /// every artist first.
    pub fn album_list(&self, kind: &str, size: u32) -> Result<Vec<Album>, String> {
        let root = self.request(
            "getAlbumList2",
            &[
                ("type", kind.to_string()),
                ("size", size.to_string()),
                ("offset", "0".into()),
            ],
        )?;
        Ok(albums_from(root.pointer("/albumList2/album")))
    }

    pub fn artist_albums(&self, artist_id: &str) -> Result<Vec<Album>, String> {
        let root = self.request("getArtist", &[("id", artist_id.to_string())])?;
        Ok(albums_from(root.pointer("/artist/album")))
    }

    pub fn album(&self, album_id: &str) -> Result<(Album, Vec<Song>), String> {
        let root = self.request("getAlbum", &[("id", album_id.to_string())])?;
        let node = root.get("album").cloned().unwrap_or(Value::Null);
        let album = Album {
            id: text(node.get("id")),
            name: text(node.get("name")),
            artist: text(node.get("artist")),
            cover_art: text(node.get("coverArt")),
            year: node.get("year").and_then(|v| v.as_i64()),
            song_count: number(node.get("songCount")) as usize,
        };
        let songs = songs_from(node.get("song"));
        Ok((album, songs))
    }

    pub fn playlists(&self) -> Result<Vec<Playlist>, String> {
        let root = self.request("getPlaylists", &[])?;
        let mut items = Vec::new();
        if let Some(list) = root.pointer("/playlists/playlist").and_then(|v| v.as_array()) {
            for item in list {
                items.push(Playlist {
                    id: text(item.get("id")),
                    name: text(item.get("name")),
                    song_count: number(item.get("songCount")) as usize,
                    cover_art: text(item.get("coverArt")),
                });
            }
        }
        Ok(items)
    }

    pub fn playlist_songs(&self, playlist_id: &str) -> Result<Vec<Song>, String> {
        let root = self.request("getPlaylist", &[("id", playlist_id.to_string())])?;
        Ok(songs_from(root.pointer("/playlist/entry")))
    }

    pub fn search(&self, query: &str) -> Result<SearchHit, String> {
        let root = self.request(
            "search3",
            &[
                ("query", query.to_string()),
                ("artistCount", "10".into()),
                ("albumCount", "20".into()),
                ("songCount", "40".into()),
            ],
        )?;
        let artists = root
            .pointer("/searchResult3/artist")
            .and_then(|v| v.as_array())
            .map(|items| {
                items
                    .iter()
                    .map(|item| Artist {
                        id: text(item.get("id")),
                        name: text(item.get("name")),
                        album_count: number(item.get("albumCount")) as usize,
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(SearchHit {
            artists,
            albums: albums_from(root.pointer("/searchResult3/album")),
            songs: songs_from(root.pointer("/searchResult3/song")),
        })
    }

    pub fn cover(&self, cover_id: &str, size: u32) -> Result<Vec<u8>, String> {
        self.binary(
            "getCoverArt",
            &[("id", cover_id.to_string()), ("size", size.to_string())],
        )
    }

    pub fn stream(&self, song_id: &str) -> Result<Vec<u8>, String> {
        self.binary("stream", &[("id", song_id.to_string())])
    }

    fn binary(&self, endpoint: &str, extra: &[(&str, String)]) -> Result<Vec<u8>, String> {
        let salt = format!("{:x}", std::process::id());
        let token = format!("{:x}", md5::compute(format!("{}{}", self.settings.password, salt)));
        let mut url = format!(
            "{}/rest/{}.view?u={}&t={}&s={}&v=1.16.1&c=klang",
            self.settings.base.trim_end_matches('/'),
            endpoint,
            urlencode(&self.settings.user),
            token,
            salt
        );
        for (key, value) in extra {
            url.push('&');
            url.push_str(key);
            url.push('=');
            url.push_str(&urlencode(value));
        }
        let mut request = self.http.get(url);
        if !self.settings.api_key.is_empty() {
            request = request.header("X-Api-Key", &self.settings.api_key);
        }
        if !self.settings.basic_user.is_empty() {
            request = request.basic_auth(&self.settings.basic_user, Some(&self.settings.basic_password));
        }
        let response = request.send().map_err(|error| format!("{endpoint}: {error}"))?;
        if !response.status().is_success() {
            return Err(format!("{endpoint}: HTTP {}", response.status()));
        }
        response
            .bytes()
            .map(|bytes| bytes.to_vec())
            .map_err(|error| format!("{endpoint}: {error}"))
    }
}

fn albums_from(value: Option<&Value>) -> Vec<Album> {
    value
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .map(|item| Album {
                    id: text(item.get("id")),
                    name: text(item.get("name")),
                    artist: text(item.get("artist")),
                    cover_art: text(item.get("coverArt")),
                    year: item.get("year").and_then(|v| v.as_i64()),
                    song_count: number(item.get("songCount")) as usize,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn songs_from(value: Option<&Value>) -> Vec<Song> {
    value
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .map(|item| Song {
                    id: text(item.get("id")),
                    title: text(item.get("title")),
                    artist: text(item.get("artist")),
                    album: text(item.get("album")),
                    cover_art: text(item.get("coverArt")),
                    duration: number(item.get("duration")),
                    track: number(item.get("track")),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn urlencode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub fn format_duration(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}
