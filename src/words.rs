//! Counts the days on which the user looked up each word.
//!
//! The counts have their own file. A rebuild replaces the dictionary database.

use anyhow::{Context, Result};
use rusqlite::{params, Connection};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

/// The file name of the counts, beside the dictionary database.
pub const FILE: &str = "lookups.sqlite";
/// A popup counts only after this time on screen.
const DWELL: Duration = Duration::from_secs(1);
const LIST_LIMIT: u32 = 500;

/// One word that a popup defined.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Word {
    pub expression: String,
    pub reading: String,
    pub sentence: String,
}

/// One word and the number of days with a lookup.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Counted {
    #[serde(flatten)]
    pub word: Word,
    pub days: u32,
}

fn open(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
    conn.busy_timeout(Duration::from_secs(2))?;
    conn.execute_batch(
        "PRAGMA secure_delete = ON;
         CREATE TABLE IF NOT EXISTS word (
             expression TEXT NOT NULL,
             reading    TEXT NOT NULL,
             sentence   TEXT NOT NULL,
             days       INTEGER NOT NULL,
             last_day   TEXT NOT NULL,
             PRIMARY KEY (expression, reading)
         ) WITHOUT ROWID;",
    )
    .context("preparing the lookup counts")?;
    Ok(conn)
}

/// Counts a word one time for each local day.
fn count(path: &Path, word: &Word) -> Result<()> {
    open(path)?.execute(
        "INSERT INTO word VALUES (?1, ?2, ?3, 1, date('now', 'localtime'))
         ON CONFLICT DO UPDATE SET
             days = days + (last_day <> excluded.last_day),
             last_day = excluded.last_day,
             sentence = iif(excluded.sentence = '', sentence, excluded.sentence)",
        params![word.expression, word.reading, word.sentence],
    )?;
    Ok(())
}

/// Returns the words with at least `min_days`, the most frequent first.
pub fn list(path: &Path, min_days: u32) -> Result<Vec<Counted>> {
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let conn = open(path)?;
    let mut stmt = conn.prepare(
        "SELECT expression, reading, sentence, days FROM word WHERE days >= ?1
         ORDER BY days DESC, last_day DESC, expression LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![min_days, LIST_LIMIT], |row| {
        Ok(Counted {
            word: Word { expression: row.get(0)?, reading: row.get(1)?, sentence: row.get(2)? },
            days: row.get(3)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Removes the count of one word.
pub fn forget(path: &Path, expression: &str, reading: &str) -> Result<()> {
    open(path)?.execute(
        "DELETE FROM word WHERE expression = ?1 AND reading = ?2",
        params![expression, reading],
    )?;
    Ok(())
}

/// Removes every count.
pub fn clear(path: &Path) -> Result<()> {
    if path.is_file() {
        open(path)?.execute_batch("DELETE FROM word; VACUUM;")?;
    }
    Ok(())
}

/// Writes counts on its own thread, away from the message pump.
pub struct Recorder {
    tx: mpsc::Sender<Option<Word>>,
}

impl Recorder {
    pub fn spawn(path: PathBuf) -> Recorder {
        let (tx, rx) = mpsc::channel::<Option<Word>>();
        std::thread::spawn(move || {
            let mut shown = None;
            loop {
                let next = match shown {
                    Some(_) => rx.recv_timeout(DWELL),
                    None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                };
                match next {
                    Ok(word) => shown = word,
                    Err(RecvTimeoutError::Timeout) => {
                        if let Some(Err(error)) = shown.take().map(|word| count(&path, &word)) {
                            eprintln!("chibipop: a lookup was not counted: {error:#}");
                        }
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        });
        Recorder { tx }
    }

    /// Starts the wait for a word that a popup shows.
    pub fn shown(&self, word: Word) {
        let _ = self.tx.send(Some(word));
    }

    /// Drops the word when the popup closed before the wait ended.
    pub fn hidden(&self) {
        let _ = self.tx.send(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_counts_once_each_day_and_can_be_removed() {
        let path = std::env::temp_dir().join(format!("chibipop-words-{}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let word = Word {
            expression: "猫".into(), reading: "ねこ".into(), sentence: "猫がいる。".into(),
        };
        count(&path, &word).unwrap();
        count(&path, &Word { sentence: String::new(), ..word.clone() }).unwrap();
        assert_eq!(vec![Counted { word: word.clone(), days: 1 }], list(&path, 1).unwrap());

        open(&path).unwrap().execute("UPDATE word SET last_day = '2000-01-01'", []).unwrap();
        count(&path, &word).unwrap();
        assert_eq!(vec![Counted { word, days: 2 }], list(&path, 2).unwrap());

        forget(&path, "猫", "ねこ").unwrap();
        assert!(list(&path, 1).unwrap().is_empty());
        std::fs::remove_file(&path).unwrap();
    }
}
