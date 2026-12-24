//! Converts Yomitan `kanji_bank_` rows to Entries.
//!
//! A kanji Entry has its own search key. A hover therefore never finds it, and a
//! click on a kanji does.

use super::archive::stream_rows;
use anyhow::Result;
use serde_json::{json, Value};
use std::collections::HashMap;

pub const BANK: &str = "kanji_bank_";

/// The description of each statistic that the popup shows.
pub type StatNames = HashMap<String, Option<String>>;

/// Returns the search key of one kanji.
pub fn key(kanji: &str) -> String {
    format!("kanji:{kanji}")
}

/// Reads one `tag_bank_` row: name, category, order, notes, score.
/// Dictionary index numbers and codes get no name.
pub fn stat_name(row: &Value) -> Option<(String, Option<String>)> {
    let name = row.get(0)?.as_str()?.to_string();
    let shown = !matches!(row.get(1).and_then(Value::as_str), Some("index" | "code"));
    let notes = row.get(3).and_then(Value::as_str).filter(|notes| !notes.is_empty());
    let label = notes.unwrap_or(&name).to_string();
    Some((name, shown.then_some(label)))
}

/// Passes each kanji and its structured content to the callback.
pub fn for_each(
    text: &str,
    name: &str,
    stats: &StatNames,
    mut on_kanji: impl FnMut(&str, &str) -> Result<()>,
) -> Result<()> {
    stream_rows(text, name, &mut |row: Value| {
        if let Some(kanji) = row.get(0).and_then(Value::as_str).filter(|k| !k.is_empty()) {
            on_kanji(kanji, &glossary(&row, stats).to_string())?;
        }
        Ok(true)
    })
    .map(|_| ())
}

fn glossary(row: &Value, stats: &StatNames) -> Value {
    let line = |label: &str, value: &str| json!({"tag": "div", "content": format!("{label}: {value}")});
    let mut content = Vec::new();
    for (at, label) in [(1, "On"), (2, "Kun")] {
        let readings = row.get(at).and_then(Value::as_str).unwrap_or_default();
        let readings: Vec<&str> = readings.split_whitespace().collect();
        if !readings.is_empty() {
            content.push(line(label, &readings.join("、")));
        }
    }
    let meanings: Vec<Value> = row.get(4).and_then(Value::as_array).into_iter().flatten()
        .filter(|meaning| meaning.is_string())
        .map(|meaning| json!({"tag": "li", "content": meaning}))
        .collect();
    if !meanings.is_empty() {
        content.push(json!({"tag": "ol", "content": meanings}));
    }
    for (name, value) in row.get(5).and_then(Value::as_object).into_iter().flatten() {
        let label = match stats.get(name) {
            Some(Some(label)) => label,
            Some(None) => continue,
            None => name,
        };
        let value = value.as_str().map_or_else(|| value.to_string(), str::to_string);
        content.push(line(label, &value));
    }
    json!([{"type": "structured-content", "content": content}])
}
