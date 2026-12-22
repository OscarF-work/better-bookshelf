use serde::{Deserialize, Deserializer, Serialize};

/// Whole milliseconds. Numbers from the page can have a fraction, since
/// `audio.currentTime` and divisions do, so those are rounded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Millis(pub i64);

impl<'de> Deserialize<'de> for Millis {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        f64::deserialize(deserializer).map(|ms| Self(ms.round() as i64))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadRequest {
    pub book_id: i64,
    pub title: String,
    pub author: Option<String>,
    pub cover_path: Option<String>,
    pub tracks: Vec<Track>,
    pub chapters: Vec<Chapter>,
    /// Across the whole book, like every position here.
    pub position_ms: Millis,
    pub speed: f64,
    pub skip_back_ms: Millis,
    pub skip_forward_ms: Millis,
    pub play: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub path: String,
    pub duration_ms: Millis,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chapter {
    pub title: Option<String>,
    pub start_ms: Millis,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub book_id: Option<i64>,
    pub position_ms: i64,
    pub duration_ms: i64,
    pub playing: bool,
    pub buffering: bool,
    pub speed: f64,
    pub ended: bool,
    pub error: Option<String>,
    pub sleep: Sleep,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sleep {
    pub mode: SleepMode,
    pub remaining_ms: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SleepMode {
    Off,
    Time,
    Chapter,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedPositions {
    pub positions: Vec<SavedPosition>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedPosition {
    pub book_id: i64,
    pub position_ms: i64,
    pub duration_ms: i64,
    /// Epoch milliseconds.
    pub at: i64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_load_request_keeps_its_shape_on_the_way_to_kotlin() {
        let sent = json!({
            "bookId": 7, "title": "Dune", "author": "Frank Herbert", "coverPath": null,
            "tracks": [{ "path": "/data/a.mp3", "durationMs": 1000.6 }],
            "chapters": [{ "title": "One", "startMs": 0 }],
            "positionMs": 1234.5, "speed": 1.25, "skipBackMs": 15000, "skipForwardMs": 30000,
            "play": true
        });
        let request: LoadRequest = serde_json::from_value(sent.clone()).unwrap();
        let mut expected = sent;
        expected["tracks"][0]["durationMs"] = json!(1001);
        expected["positionMs"] = json!(1235);
        assert_eq!(serde_json::to_value(request).unwrap(), expected);
    }

    #[test]
    fn state_matches_the_contract_with_nulls_spelled_out() {
        let idle = json!({
            "bookId": null, "positionMs": 0, "durationMs": 0, "playing": false,
            "buffering": false, "speed": 1.0, "ended": false, "error": null,
            "sleep": { "mode": "off", "remainingMs": null }
        });
        let state: State = serde_json::from_value(idle.clone()).unwrap();
        assert_eq!(serde_json::to_value(state).unwrap(), idle);
    }
}
