//! Fetches the recording of a term from the address that the user set.
//!
//! An empty address turns the feature off. Only a play or an add makes a request.

use crate::config::{AnkiConfig, FieldMapping};
use anyhow::{Context, Result};
use base64::Engine;
use std::collections::HashMap;
use std::time::Duration;

/// The field value that receives the recording.
pub const SOURCE: &str = "audio";
/// Stands for the recording while the user edits a card.
pub const PLACEHOLDER: &str = "[audio]";

const TIMEOUT: Duration = Duration::from_secs(4);
const MAX_CLIP: u64 = 8 * 1024 * 1024;
const MAX_SOURCES: usize = 3;

/// One recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clip {
    pub bytes: Vec<u8>,
    pub extension: &'static str,
    pub mime: &'static str,
}

impl Clip {
    pub fn data_url(&self) -> String {
        let data = base64::engine::general_purpose::STANDARD.encode(&self.bytes);
        format!("data:{};base64,{data}", self.mime)
    }
}

fn encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len() * 3);
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Fills `{term}` and `{reading}` in the address.
fn expand(address: &str, term: &str, reading: &str) -> Result<String> {
    let address = address.trim();
    anyhow::ensure!(
        address.starts_with("http://") || address.starts_with("https://"),
        "the audio address must start with http:// or https://"
    );
    let reading = if reading.is_empty() { term } else { reading };
    // Encoded values hold no brace, so no value is filled twice.
    Ok(address
        .replace("{term}", &encode_component(term))
        .replace("{reading}", &encode_component(reading)))
}

/// Finds the format from the first bytes. A web page is not a recording.
fn identify(bytes: Vec<u8>) -> Option<Clip> {
    let (extension, mime) = match bytes.as_slice() {
        [b'I', b'D', b'3', ..] => ("mp3", "audio/mpeg"),
        [b'O', b'g', b'g', b'S', ..] => ("ogg", "audio/ogg"),
        [b'f', b'L', b'a', b'C', ..] => ("flac", "audio/flac"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'A', b'V', b'E', ..] => ("wav", "audio/wav"),
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => ("m4a", "audio/mp4"),
        [0x1A, 0x45, 0xDF, 0xA3, ..] => ("webm", "audio/webm"),
        [0xFF, second, ..] if second & 0xF6 == 0xF0 => ("aac", "audio/aac"),
        [0xFF, second, ..] if second & 0xE0 == 0xE0 => ("mp3", "audio/mpeg"),
        _ => return None,
    };
    Some(Clip { bytes, extension, mime })
}

/// Reads one address. Returns `None` when the server has no such file.
fn get(agent: &ureq::Agent, url: &str) -> Result<Option<Vec<u8>>> {
    let mut reply = match agent.get(url).call() {
        Ok(reply) => reply,
        Err(ureq::Error::StatusCode(404)) => return Ok(None),
        // This error text holds the full address with the word.
        Err(ureq::Error::BadUri(_) | ureq::Error::Http(_)) => {
            anyhow::bail!("the audio address is not valid")
        }
        Err(error) => return Err(error).context("requesting the recording"),
    };
    let bytes = reply.body_mut().with_config().limit(MAX_CLIP).read_to_vec()
        .context("reading the recording")?;
    Ok(Some(bytes))
}

/// Returns the addresses of a Yomitan `audioSourceList`.
fn listed_sources(bytes: &[u8]) -> Option<Vec<String>> {
    let list: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let sources = list.get("audioSources")?.as_array()?;
    Some(sources.iter()
        .filter_map(|source| source.get("url")?.as_str())
        .filter(|url| url.starts_with("http://") || url.starts_with("https://"))
        .take(MAX_SOURCES)
        .map(str::to_string)
        .collect())
}

/// Fetches the recording of a term. Returns `None` when no source has one.
///
/// The address returns a recording, or a Yomitan `audioSourceList`.
pub fn fetch(address: &str, term: &str, reading: &str) -> Result<Option<Clip>> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .build()
        .into();
    let Some(bytes) = get(&agent, &expand(address, term, reading)?)? else {
        return Ok(None);
    };
    let Some(sources) = listed_sources(&bytes) else {
        return identify(bytes).map(Some).context("the audio address did not return a recording");
    };
    for url in sources {
        match get(&agent, &url) {
            Ok(Some(bytes)) => {
                if let Some(clip) = identify(bytes) {
                    return Ok(Some(clip));
                }
            }
            Ok(None) => {}
            Err(error) => eprintln!("chibipop: one audio source failed: {error:#}"),
        }
    }
    Ok(None)
}

/// Returns `true` when a source or a template uses the recording.
pub fn is_audio_source(source: &str) -> bool {
    source == SOURCE || source.contains("{audio}")
}

fn routes_audio(field_map: &[FieldMapping]) -> bool {
    field_map.iter().any(|mapping| is_audio_source(&mapping.source))
}

/// Stores the recording in Anki and returns its `[sound:]` tag.
/// A failure never stops the add, so it returns `None`.
fn sound_tag(address: &str, anki_url: &str, term: &str, reading: &str) -> Option<String> {
    if address.trim().is_empty() || term.is_empty() {
        return None;
    }
    let stored = fetch(address, term, reading).and_then(|clip| {
        let Some(clip) = clip else { return Ok(None) };
        let name = crate::shot::sanitize_filename(&format!("{term}_{reading}"))
            .replace(['[', ']'], "_");
        let name = format!("chibipop-audio-{name}.{}", clip.extension);
        let data = base64::engine::general_purpose::STANDARD.encode(&clip.bytes);
        crate::anki::store_media(anki_url, &name, &data).map(Some)
    });
    match stored {
        Ok(name) => name.map(|name| format!("[sound:{name}]")),
        Err(error) => {
            eprintln!("chibipop: the card has no audio: {error:#}");
            None
        }
    }
}

/// Adds the `audio` value when the field map uses it.
pub fn attach(address: &str, anki: &AnkiConfig, fields: &mut HashMap<String, String>) {
    if !routes_audio(&anki.field_map) {
        return;
    }
    let value = |key: &str| fields.get(key).map(String::as_str).unwrap_or_default();
    if let Some(tag) = sound_tag(address, &anki.url, value("expression"), value("reading")) {
        fields.insert(SOURCE.to_string(), tag);
    }
}

/// Replaces the placeholder of an edited card.
///
/// Without a recording, a field that holds only the placeholder is left out.
/// An update then keeps the audio that the card has.
pub fn fill(
    address: &str,
    anki: &AnkiConfig,
    term: &str,
    reading: &str,
    mapped: &mut Vec<(String, String)>,
) {
    if !mapped.iter().any(|(_, value)| value.contains(PLACEHOLDER)) {
        return;
    }
    let tag = sound_tag(address, &anki.url, term, reading);
    if tag.is_none() {
        mapped.retain(|(_, value)| value.trim() != PLACEHOLDER);
    }
    let tag = tag.unwrap_or_default();
    for (_, value) in mapped {
        *value = value.replace(PLACEHOLDER, &tag);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// Serves an audio list, one recording, and AnkiConnect.
    fn server(requests: usize) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let base = url.clone();
        let thread = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for _ in 0..requests {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut request = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let n = stream.read(&mut chunk).unwrap();
                    request.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&request).to_ascii_lowercase();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else { continue };
                    let length = head.lines()
                        .find_map(|line| line.strip_prefix("content-length: "))
                        .map_or(0, |length| length.trim().parse().unwrap());
                    if n == 0 || body.len() >= length {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&request).into_owned();
                let line = text.lines().next().unwrap().to_string();
                let reply = if line.starts_with("POST") {
                    br#"{"result":"stored.mp3","error":null}"#.to_vec()
                } else if line.contains("/clip") {
                    b"ID3clip".to_vec()
                } else if line.contains("/page") {
                    b"<html>".to_vec()
                } else {
                    format!(r#"{{"type":"audioSourceList","audioSources":[{{"url":"{base}/page"}},{{"url":"{base}/clip"}}]}}"#)
                        .into_bytes()
                };
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", reply.len());
                stream.write_all(head.as_bytes()).unwrap();
                stream.write_all(&reply).unwrap();
                seen.push(line);
            }
            seen
        });
        (url, thread)
    }

    #[test]
    fn an_add_stores_the_first_real_recording_and_a_missing_one_changes_nothing() {
        let (url, thread) = server(4);
        let mut anki = AnkiConfig { url: url.clone(), ..AnkiConfig::default() };
        let mut fields = HashMap::from([
            ("expression".to_string(), "食べる".to_string()),
            ("reading".to_string(), "たべる".to_string()),
        ]);
        let address = format!("{url}/?term={{term}}&reading={{reading}}");

        // No request leaves without a mapped field.
        attach(&address, &anki, &mut fields);
        assert!(!fields.contains_key(SOURCE));

        anki.field_map.push(FieldMapping { anki_field: "Audio".into(), source: "audio".into() });
        attach(&address, &anki, &mut fields);
        assert_eq!("[sound:stored.mp3]", fields[SOURCE]);
        let seen = thread.join().unwrap();
        assert!(seen[0].contains("term=%E9%A3%9F%E3%81%B9%E3%82%8B&reading=%E3%81%9F"), "{seen:?}");
        assert!(seen[3].starts_with("POST"), "{seen:?}");

        // The card keeps its other fields without audio.
        let mut mapped = vec![
            ("Word".to_string(), "食べる".to_string()),
            ("Audio".to_string(), PLACEHOLDER.to_string()),
        ];
        fill("", &anki, "食べる", "たべる", &mut mapped);
        assert_eq!(vec![("Word".to_string(), "食べる".to_string())], mapped);
    }
}
