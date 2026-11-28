//! Speakers: Echos (or other speakers) through the optional `/klang-echo/`
//! extension beside the music server, behind the same gate as Navidrome.
//! klang hands it the song ids; the speaker then streams from the server
//! itself, so the music does not go through this device. No extra login: the
//! server's gate credentials go along. The HTTP contract is in the README.

use serde_json::{json, Value};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Speaker {
    pub id: String,
    pub name: String,
    /// "alexa" for now.
    pub kind: String,
}

/// What a speaker that already plays can be told.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Control {
    Pause,
    Resume,
    Volume(f32),
}

pub struct Echos {
    base: String,
    client: std::sync::Arc<crate::api::Client>,
}

impl Echos {
    pub fn new(client: std::sync::Arc<crate::api::Client>) -> Self {
        Self { base: client.base(), client }
    }

    fn url(&self, path: &str) -> String {
        format!("{}/klang-echo/{path}", self.base)
    }

    /// The Echos the server knows.
    pub fn speakers(&self) -> Result<Vec<Speaker>, String> {
        let value = self.client.gate_json(self.client.get(&self.url("speakers")))?;
        Ok(value
            .as_array()
            .into_iter()
            .flatten()
            .map(|speaker| Speaker {
                id: string(speaker, "id"),
                name: string(speaker, "name"),
                kind: string(speaker, "kind"),
            })
            .filter(|speaker| !speaker.id.is_empty())
            .collect())
    }

    /// Play these songs, in order, on `speaker`; the first from `offset_ms`.
    pub fn play(&self, speaker: &Speaker, song_ids: &[String], offset_ms: u64) -> Result<(), String> {
        let body = json!({ "device": speaker.id, "song_ids": song_ids, "offset_ms": offset_ms });
        self.client.gate_json(self.client.post(&self.url("play")).json(&body)).map(|_| ())
    }

    /// What `speaker` plays now: song id, milliseconds in, playing; None when idle.
    pub fn status(&self, speaker: &Speaker) -> Result<Option<(String, u64, bool)>, String> {
        let url = format!("{}?device={}", self.url("status"), speaker.id);
        let value = self.client.gate_json(self.client.get(&url))?;
        let id = string(&value, "song_id");
        if id.is_empty() {
            return Ok(None);
        }
        let position = value.get("position_ms").and_then(Value::as_u64).unwrap_or(0);
        let playing = value.get("playing").and_then(Value::as_bool).unwrap_or(false);
        Ok(Some((id, position, playing)))
    }

    pub fn control(&self, speaker: &Speaker, control: Control) -> Result<(), String> {
        let (action, volume) = match control {
            Control::Pause => ("pause", None),
            Control::Resume => ("resume", None),
            Control::Volume(level) => ("volume", Some(level)),
        };
        let body = json!({ "device": speaker.id, "action": action, "volume": volume });
        self.client.gate_json(self.client.post(&self.url("control")).json(&body)).map(|_| ())
    }
}

fn string(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or_default().to_owned()
}
