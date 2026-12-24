//! This module reads text with Google Lens over the network.
//!
//! The message fields follow the Lens overlay protocol of Chromium.
//! The module writes and reads only the fields that OCR needs.

use crate::geom::PhysRect;
use crate::text::layout::{OcrLine, OcrWord};
use crate::text::OcrEngine;
use anyhow::{Context, Result};
use std::cell::Cell;
use std::time::{Duration, Instant};

/// The engine name in the configuration.
pub const ENGINE: &str = "google-lens";

const URL: &str = "https://lensfrontend-pa.googleapis.com/v1/crupload";
/// The public key that Chromium sends to this service.
const KEY: &str = "AIzaSyDr2UxVnv_U85AbhhY8XSHSIavUW0DC-sY";
const AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
    (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";
const TIMEOUT: Duration = Duration::from_secs(8);
const PAUSE: Duration = Duration::from_secs(5);
/// The pause after the service refuses a request.
const REFUSED_PAUSE: Duration = Duration::from_secs(60);
const MAX_SIDE: u32 = 2560;
const JPEG_QUALITY: u8 = 90;
const MAX_REPLY: u64 = 16 * 1024 * 1024;
const TOP_TO_BOTTOM: u64 = 2;
const IMAGE_COORDINATES: u64 = 2;

/// Reads a full display with one request.
pub struct LensOcr {
    agent: ureq::Agent,
    paused_until: Cell<Option<Instant>>,
    requests: Cell<u64>,
}

impl Default for LensOcr {
    fn default() -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            .build()
            .into();
        LensOcr { agent, paused_until: Cell::new(None), requests: Cell::new(0) }
    }
}

impl LensOcr {
    fn request(&self, body: &[u8]) -> Result<Vec<u8>> {
        if self.paused_until.get().is_some_and(|until| Instant::now() < until) {
            anyhow::bail!("Google Lens is paused after a failed request");
        }
        let pause = |time| self.paused_until.set(Some(Instant::now() + time));
        let mut reply = self.agent.post(URL)
            .header("Content-Type", "application/x-protobuf")
            .header("X-Goog-Api-Key", KEY)
            .header("User-Agent", AGENT)
            .send(body)
            .inspect_err(|error| pause(match error {
                ureq::Error::StatusCode(403 | 429) => REFUSED_PAUSE,
                _ => PAUSE,
            }))
            .context("sending the screen to Google Lens")?;
        self.paused_until.set(None);
        reply.body_mut().with_config().limit(MAX_REPLY).read_to_vec()
            .context("reading the Google Lens reply")
    }
}

impl OcrEngine for LensOcr {
    fn recognise(&self, bgra: &[u8], w: i32, h: i32) -> Result<Vec<OcrLine>> {
        let small = crate::image::shrink_bgra(bgra, w, h, MAX_SIDE);
        let (pixels, sent_w, sent_h) = small.as_ref()
            .map_or((bgra, w, h), |(pixels, w, h)| (pixels.as_slice(), *w, *h));
        let jpeg = crate::image::encode_bgra_to_jpeg(pixels, sent_w, sent_h, JPEG_QUALITY)?;
        let count = self.requests.get() + 1;
        self.requests.set(count);
        let clock = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos() as u64);
        let id = clock.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ count;
        let reply = self.request(&encode_request(id, &jpeg, sent_w, sent_h))?;
        decode_lines(&reply, (sent_w, sent_h), (w, h))
    }

    /// Lens finds the language of each line.
    fn set_language(&mut self, _tag: &str) {}

    fn name(&self) -> &str {
        ENGINE
    }

    fn provides_geometry(&self) -> bool {
        true
    }

    fn reads_page(&self) -> bool {
        true
    }
}

fn put_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn number(field: u64, value: u64) -> Vec<u8> {
    let mut out = Vec::new();
    put_varint(&mut out, field << 3);
    put_varint(&mut out, value);
    out
}

fn message(field: u64, parts: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    put_varint(&mut out, field << 3 | 2);
    put_varint(&mut out, parts.iter().map(|part| part.len() as u64).sum());
    for part in parts {
        out.extend_from_slice(part);
    }
    out
}

fn encode_request(id: u64, jpeg: &[u8], w: i32, h: i32) -> Vec<u8> {
    let context = message(1, &[&message(3, &[&number(1, id)])]);
    let payload = message(1, &[&message(1, &[jpeg])]);
    let size = message(3, &[&number(1, w as u64), &number(2, h as u64)]);
    message(1, &[&context, &message(3, &[&payload, &size])])
}

enum Value<'a> {
    Number(u64),
    Float(f32),
    Bytes(&'a [u8]),
    Other,
}

/// Walks the fields of one message.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn varint(&mut self) -> Option<u64> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let (&byte, rest) = self.0.split_first()?;
            self.0 = rest;
            value |= u64::from(byte & 0x7F) << shift;
            if byte < 0x80 {
                return Some(value);
            }
        }
        None
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(taken)
    }

    fn read(&mut self) -> Result<Option<(u64, Value<'a>)>> {
        if self.0.is_empty() {
            return Ok(None);
        }
        let mut field = || {
            let key = self.varint()?;
            let value = match key & 7 {
                0 => Value::Number(self.varint()?),
                1 => self.take(8).map(|_| Value::Other)?,
                2 => {
                    let len = usize::try_from(self.varint()?).ok()?;
                    Value::Bytes(self.take(len)?)
                }
                5 => Value::Float(f32::from_le_bytes(self.take(4)?.try_into().ok()?)),
                _ => return None,
            };
            Some((key >> 3, value))
        };
        field().map(Some).context("the Google Lens reply is damaged")
    }

    fn all(bytes: &'a [u8]) -> Result<Vec<(u64, Value<'a>)>> {
        let mut fields = Fields(bytes);
        let mut out = Vec::new();
        while let Some(field) = fields.read()? {
            out.push(field);
        }
        Ok(out)
    }
}

/// Returns every sub-message with this field number.
fn children(bytes: &[u8], wanted: u64) -> Result<Vec<&[u8]>> {
    Ok(Fields::all(bytes)?.into_iter().filter_map(|(field, value)| match value {
        Value::Bytes(bytes) if field == wanted => Some(bytes),
        _ => None,
    }).collect())
}

fn number_of(bytes: &[u8], wanted: u64) -> Result<u64> {
    Ok(Fields::all(bytes)?.into_iter().find_map(|(field, value)| match value {
        Value::Number(number) if field == wanted => Some(number),
        _ => None,
    }).unwrap_or(0))
}

/// Follows single sub-messages and stops at a missing one.
fn descend<'a>(bytes: &'a [u8], path: &[u64]) -> Result<Option<&'a [u8]>> {
    let mut at = bytes;
    for &field in path {
        let Some(&next) = children(at, field)?.first() else { return Ok(None) };
        at = next;
    }
    Ok(Some(at))
}

/// Reads a center-based box as pixels of the captured image.
fn word_box(word: &[u8], sent: (i32, i32), full: (i32, i32)) -> Result<Option<PhysRect>> {
    let Some(bytes) = descend(word, &[4, 1])? else { return Ok(None) };
    let mut sides = [0f32; 4];
    let mut scale = (full.0 as f32, full.1 as f32);
    for (field, value) in Fields::all(bytes)? {
        match (field, value) {
            (1..=4, Value::Float(side)) => sides[field as usize - 1] = side,
            (6, Value::Number(IMAGE_COORDINATES)) => {
                scale = (scale.0 / sent.0 as f32, scale.1 / sent.1 as f32);
            }
            _ => {}
        }
    }
    let [x, y, w, h] = sides;
    let rect = PhysRect {
        x: ((x - w / 2.0) * scale.0).round() as i32,
        y: ((y - h / 2.0) * scale.1).round() as i32,
        w: (w * scale.0).round() as i32,
        h: (h * scale.1).round() as i32,
    };
    Ok((rect.w > 0 && rect.h > 0).then_some(rect))
}

/// Gives each character of a word its own share of the word box.
fn split_word(text: &str, rect: PhysRect, vertical: bool, out: &mut Vec<OcrWord>) {
    let chars: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    let count = chars.len() as i32;
    let length = if vertical { rect.h } else { rect.w };
    if count == 0 {
        return;
    }
    if chars.iter().all(char::is_ascii) || length < count {
        out.push(OcrWord { text: chars.into_iter().collect(), rect, candidates: Vec::new() });
        return;
    }
    for (index, c) in (0..count).zip(chars) {
        let (from, to) = (length * index / count, length * (index + 1) / count);
        let rect = if vertical {
            PhysRect { y: rect.y + from, h: to - from, ..rect }
        } else {
            PhysRect { x: rect.x + from, w: to - from, ..rect }
        };
        out.push(OcrWord { text: c.to_string(), rect, candidates: Vec::new() });
    }
}

fn decode_lines(reply: &[u8], sent: (i32, i32), full: (i32, i32)) -> Result<Vec<OcrLine>> {
    if let Some(error) = descend(reply, &[1])? {
        anyhow::bail!("Google Lens reported error {}", number_of(error, 1)?);
    }
    let Some(layout) = descend(reply, &[2, 3, 1])? else { return Ok(Vec::new()) };
    let mut lines = Vec::new();
    for paragraph in children(layout, 1)? {
        let vertical = number_of(paragraph, 4)? == TOP_TO_BOTTOM;
        for line in children(paragraph, 2)? {
            let mut words = Vec::new();
            for word in children(line, 1)? {
                let text = descend(word, &[2])?.map(String::from_utf8_lossy);
                if let (Some(text), Some(rect)) = (text, word_box(word, sent, full)?) {
                    split_word(&text, rect, vertical, &mut words);
                }
            }
            if !words.is_empty() {
                lines.push(OcrLine { words });
            }
        }
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn float(field: u64, value: f32) -> Vec<u8> {
        let mut out = Vec::new();
        put_varint(&mut out, field << 3 | 5);
        out.extend_from_slice(&value.to_le_bytes());
        out
    }

    #[test]
    fn a_reply_gives_each_character_its_place_in_the_captured_image() {
        let area = message(1, &[
            &float(1, 0.5), &float(2, 0.25), &float(3, 0.2), &float(4, 0.1), &number(6, 1),
        ]);
        let word = message(1, &[&message(2, &["宿舎".as_bytes()]), &message(4, &[&area])]);
        let paragraph = |direction| message(1, &[&message(2, &[&word]), &number(4, direction)]);
        let reply = message(2, &[&message(3, &[&message(1, &[&paragraph(0), &paragraph(2)])])]);
        let lines = decode_lines(&reply, (500, 200), (1000, 400)).unwrap();
        let found: Vec<_> = lines.iter().flat_map(|line| &line.words)
            .map(|word| (word.text.as_str(), word.rect)).collect();
        let rect = |x, y, w, h| PhysRect { x, y, w, h };
        assert_eq!(vec![
            ("宿", rect(400, 80, 100, 40)), ("舎", rect(500, 80, 100, 40)),
            ("宿", rect(400, 80, 200, 20)), ("舎", rect(400, 100, 200, 20)),
        ], found);
        assert!(decode_lines(&reply[..reply.len() - 3], (500, 200), (1000, 400)).is_err());
    }
}
