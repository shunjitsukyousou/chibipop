//! Sends the characters and the number of lookups of a player to NihongoTracker.
//!
//! The tracker adds them to a play session. Only the user makes a log from it.

use anyhow::{Context, Result};
use std::time::Duration;

pub const DEFAULT_URL: &str = "http://127.0.0.1:3000";

/// Adds characters and lookups to the play session of the program at `path`.
/// Returns false when the tracker has no session for this program.
pub fn add_characters(url: &str, path: &str, characters: usize, lookups: usize) -> Result<bool> {
    let url = if url.is_empty() { DEFAULT_URL } else { url.trim_end_matches('/') };
    let mut answer = ureq::post(format!("{url}/api/play-sessions/characters"))
        .config().timeout_global(Some(Duration::from_secs(3))).build()
        .send_json(serde_json::json!({ "path": path, "characters": characters, "lookups": lookups }))
        .context("sending characters to NihongoTracker")?;
    let answer: serde_json::Value = answer.body_mut().read_json()
        .context("reading the answer of NihongoTracker")?;
    Ok(answer["added"] == true)
}
