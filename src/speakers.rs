//! Speakers through Music Assistant: Alexa (via its Alexa provider), Sonos,
//! Chromecast, AirPlay, whatever it has set up. klang hands it the queue; the
//! speaker then streams from Navidrome through Music Assistant's own Subsonic
//! provider, so the music does not go through this laptop.
//!
//! Music Assistant's HTTP API: POST {url}/api with {"command", "args"} and a
//! long-lived token (Music Assistant → Settings → Profile → Tokens).

use serde_json::{json, Value};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Speaker {
    pub id: String,
    pub name: String,
    /// "alexa", "sonos", "chromecast", … (Music Assistant's provider).
    pub kind: String,
}

pub struct MusicAssistant {
    url: String,
    token: String,
    /// The gate in front of it (the same as Navidrome's): headers and Basic.
    headers: Vec<(String, String)>,
    basic: Option<(String, String)>,
    http: reqwest::blocking::Client,
}

impl MusicAssistant {
    pub fn new(settings: &crate::api::Settings) -> Self {
        Self {
            url: settings.speakers_url.trim().trim_end_matches('/').to_owned(),
            token: settings.speakers_token.trim().to_owned(),
            // Its own headers if it has any, else the music server's (often the same gate).
            headers: if settings.speakers_headers.iter().any(|h| !h.value.is_empty()) {
                &settings.speakers_headers
            } else {
                &settings.headers
            }
                .iter()
                .filter(|h| !h.name.trim().is_empty() && !h.value.is_empty())
                .map(|h| (h.name.trim().to_owned(), h.value.trim().to_owned()))
                .collect(),
            basic: (!settings.basic_user.is_empty())
                .then(|| (settings.basic_user.clone(), settings.basic_password.clone())),
            http: crate::api::http_builder()
                .timeout(std::time::Duration::from_secs(15))
                .build()
                .unwrap_or_default(),
        }
    }

    fn command(&self, command: &str, args: Value) -> Result<Value, String> {
        // The gate reads X-Api-Key or Basic; Music Assistant reads the bearer token.
        let mut request = self.http.post(format!("{}/api", self.url));
        for (name, value) in &self.headers {
            request = request.header(name, value);
        }
        if let Some((user, password)) = &self.basic {
            request = request.basic_auth(user, Some(password));
        }
        let response = request
            .bearer_auth(&self.token)
            .json(&json!({ "message_id": "klang", "command": command, "args": args }))
            .send()
            .map_err(|error| format!("Music Assistant: {error}"))?;
        let status = response.status();
        let body = response.text().map_err(|error| format!("Music Assistant: {error}"))?;
        if !status.is_success() {
            let hint = match status.as_u16() {
                401 | 403 => " (Gateway-Header und Music-Assistant-Token prüfen)",
                503 => " (noch nicht eingerichtet?)",
                _ => "",
            };
            return Err(format!("Music Assistant: HTTP {status}{hint}"));
        }
        let value: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        // Some versions wrap the answer as {"result": …}.
        Ok(value.get("result").cloned().unwrap_or(value))
    }

    /// The speakers that are switched on and reachable.
    pub fn speakers(&self) -> Result<Vec<Speaker>, String> {
        let players = self.command("players/all", json!({}))?;
        let mut speakers: Vec<Speaker> = players
            .as_array()
            .into_iter()
            .flatten()
            .filter(|player| player.get("available").and_then(Value::as_bool).unwrap_or(true))
            .filter(|player| !player.get("hidden").and_then(Value::as_bool).unwrap_or(false))
            .map(|player| Speaker {
                id: string(player, "player_id"),
                name: [string(player, "display_name"), string(player, "name")]
                    .into_iter()
                    .find(|name| !name.is_empty())
                    .unwrap_or_else(|| string(player, "player_id")),
                kind: string(player, "provider"),
            })
            .filter(|speaker| !speaker.id.is_empty())
            .collect();
        speakers.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        Ok(speakers)
    }

    /// Music Assistant's name for the Navidrome connection, e.g. "opensubsonic--x1y2".
    fn library(&self) -> Result<String, String> {
        let providers = self.command("providers", json!({}))?;
        providers
            .as_array()
            .into_iter()
            .flatten()
            .find(|provider| {
                let domain = string(provider, "domain");
                domain.contains("subsonic") || domain.contains("navidrome")
            })
            .map(|provider| string(provider, "instance_id"))
            .filter(|id| !id.is_empty())
            .ok_or_else(|| "Music Assistant kennt Navidrome noch nicht (Subsonic-Provider fehlt)".to_owned())
    }

    /// Replace what `speaker` plays with these Navidrome songs, in order.
    pub fn play(&self, speaker: &str, song_ids: &[String]) -> Result<(), String> {
        let library = self.library()?;
        let media: Vec<String> = song_ids.iter().map(|id| format!("{library}://track/{id}")).collect();
        self.command(
            "player_queues/play_media",
            json!({ "queue_id": speaker, "media": media, "option": "replace" }),
        )
        .map(|_| ())
    }
}

fn string(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or_default().to_owned()
}
