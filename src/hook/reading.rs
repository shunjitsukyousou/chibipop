//! Counts the characters that a player reads.
//!
//! Lines come from a hook or from OCR of one box in the game window.

use super::{count_text, shown_share};
use crate::geom::PhysRect;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// A line that disappears faster than this speed was skipped.
const SKIP_SPEED: f32 = 25.0;
/// The longest time that a line must stay to count.
const LONGEST_WAIT: f32 = 3.0;
/// The share of a line that shows it again despite misread characters.
const SAME: f32 = 0.8;
/// The old lines that do not count again, such as lines in a backlog.
const REMEMBERED: usize = 50;
/// A shorter line is often a true repeat, such as a short answer.
const REMEMBER_FROM: usize = 6;

#[derive(Debug)]
struct Waiting {
    characters: usize,
    since: Instant,
    needed: Duration,
}

/// The relation of new text to the visible line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Same,
    /// The game added text to the line.
    Grown,
    New,
}

/// Counts each line one time.
#[derive(Debug, Default)]
pub struct LineCounter {
    last: String,
    waiting: Option<Waiting>,
    recent: VecDeque<String>,
}

impl LineCounter {
    /// Takes the visible text. Returns the characters that now count.
    /// `exact` is true for text without OCR mistakes.
    pub fn read(&mut self, text: &str, exact: bool, now: Instant) -> usize {
        let count = count_text(text);
        let done = self.settle(now);
        match self.kind(text, exact) {
            LineKind::Same => return done,
            LineKind::Grown => {
                let old = count_text(&self.last);
                self.last = text.to_string();
                self.wait(count - old, count, now);
                return done;
            }
            LineKind::New => {}
        }
        self.waiting = None;
        let known = count >= REMEMBER_FROM
            && self.recent.iter().any(|line| line == text || shown_share(text, line) >= 0.95);
        if !known {
            self.wait(count, count, now);
        }
        self.last = text.to_string();
        done
    }

    pub fn kind(&self, text: &str, exact: bool) -> LineKind {
        let (count, old) = (count_text(text), count_text(&self.last));
        if count == 0 || text == self.last {
            LineKind::Same
        } else if exact {
            let grown = count > old && !self.last.is_empty() && text.starts_with(&self.last);
            if grown { LineKind::Grown } else { LineKind::New }
        } else if count > old && shown_share(&self.last, text) >= SAME {
            LineKind::Grown
        } else if count * 5 >= old * 3 && shown_share(text, &self.last) >= SAME {
            LineKind::Same
        } else {
            LineKind::New
        }
    }

    /// Returns the characters of a line that stayed long enough.
    pub fn settle(&mut self, now: Instant) -> usize {
        let Some(line) = self.waiting.take_if(|line| now.duration_since(line.since) >= line.needed)
        else {
            return 0;
        };
        self.recent.push_back(self.last.clone());
        if self.recent.len() > REMEMBERED {
            self.recent.pop_front();
        }
        line.characters
    }

    fn wait(&mut self, added: usize, total: usize, now: Instant) {
        let line = self.waiting.get_or_insert(Waiting {
            characters: 0, since: now, needed: Duration::ZERO,
        });
        line.characters += added;
        let seconds = (total as f32 / SKIP_SPEED).min(LONGEST_WAIT);
        line.needed = Duration::from_secs_f32(seconds);
    }
}

/// A popup that closes sooner does not count, such as one that the pointer passed.
const LOOKUP_STAYS: Duration = Duration::from_millis(500);

/// Counts the words that the user looks up. A word counts one time for each line.
#[derive(Debug, Default)]
pub struct LookupCounter {
    counted: Vec<String>,
    shown: Option<(String, Instant)>,
}

impl LookupCounter {
    /// Takes the word of the open popup. Returns true when it now counts.
    pub fn see(&mut self, word: Option<&str>, now: Instant) -> bool {
        let Some(word) = word else {
            self.shown = None;
            return false;
        };
        let since = match &self.shown {
            Some((shown, since)) if shown == word => *since,
            _ => {
                self.shown = Some((word.to_string(), now));
                now
            }
        };
        if now.duration_since(since) < LOOKUP_STAYS || self.counted.iter().any(|old| old == word) {
            return false;
        }
        self.counted.push(word.to_string());
        true
    }

    /// A new line can count the same words again.
    pub fn next_line(&mut self) {
        self.counted.clear();
    }
}

/// The longest time that one line adds to the reading time.
const LONGEST_READ: Duration = Duration::from_secs(90);
/// The lines that the text window keeps.
const KEPT_LINES: usize = 2000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextLine {
    pub id: u64,
    pub text: String,
}

/// The lines and the reading time of one game.
#[derive(Debug, Default)]
pub struct Journal {
    lines: VecDeque<TextLine>,
    next: u64,
    read: Duration,
    line_at: Option<Instant>,
}

impl Journal {
    /// Adds a line. Text that grew replaces the last line and keeps its number.
    pub fn add(&mut self, kind: LineKind, text: &str, now: Instant) -> Option<TextLine> {
        match (kind, self.lines.back_mut()) {
            (LineKind::Same, _) => return None,
            (LineKind::Grown, Some(last)) => last.text = text.to_string(),
            _ => {
                self.read = self.read_time(now);
                self.line_at = Some(now);
                self.next += 1;
                self.lines.push_back(TextLine { id: self.next, text: text.to_string() });
                if self.lines.len() > KEPT_LINES {
                    self.lines.pop_front();
                }
            }
        }
        self.lines.back().cloned()
    }

    /// Returns the reading time. A long pause counts only up to a limit.
    pub fn read_time(&self, now: Instant) -> Duration {
        self.read + self.line_at.map_or(Duration::ZERO, |at| now.duration_since(at).min(LONGEST_READ))
    }

    pub fn lines(&self) -> Vec<TextLine> {
        self.lines.iter().cloned().collect()
    }

    /// Removes the lines and starts a new reading time.
    pub fn clear(&mut self) {
        *self = Journal { next: self.next, ..Default::default() };
    }
}

/// The place of the game text as parts of 10,000 of the window.
///
/// The box then follows the window when its size changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextBox {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

const PARTS: i64 = 10_000;
/// The shortest side of a useful box in pixels.
const SMALLEST: i32 = 16;

impl TextBox {
    /// Keeps the part of `drawn` that is inside the window.
    pub fn from_drawing(drawn: PhysRect, window: PhysRect) -> Option<Self> {
        let left = drawn.x.max(window.x);
        let top = drawn.y.max(window.y);
        let right = (drawn.x + drawn.w).min(window.x + window.w);
        let bottom = (drawn.y + drawn.h).min(window.y + window.h);
        if right - left < SMALLEST || bottom - top < SMALLEST {
            return None;
        }
        let part = |value: i32, whole: i32| (i64::from(value) * PARTS / i64::from(whole)) as u16;
        Some(TextBox {
            x: part(left - window.x, window.w),
            y: part(top - window.y, window.h),
            w: part(right - left, window.w),
            h: part(bottom - top, window.h),
        })
    }

    /// Returns the box on the screen.
    pub fn on_screen(self, window: PhysRect) -> PhysRect {
        let pixels = |part: u16, whole: i32| (i64::from(part) * i64::from(whole) / PARTS) as i32;
        PhysRect {
            x: window.x + pixels(self.x, window.w),
            y: window.y + pixels(self.y, window.h),
            w: pixels(self.w, window.w).max(1),
            h: pixels(self.h, window.h).max(1),
        }
    }
}

/// The time between two OCR reads of a box that never stops moving.
const MOVING_EVERY: Duration = Duration::from_secs(4);
/// The brightness change that shows a different pixel.
const PIXEL_CHANGE: u8 = 40;

/// Decides when a picture of the box needs OCR.
#[derive(Debug, Default)]
pub struct ScreenWatch {
    last: Vec<u8>,
    read: Vec<u8>,
    read_at: Option<Instant>,
}

impl ScreenWatch {
    /// Returns true for new text that stopped changing.
    pub fn ready(&mut self, bgra: &[u8], now: Instant) -> bool {
        let picture: Vec<u8> = bgra.as_chunks::<4>().0.iter()
            .map(|&[b, g, r, _]| ((u32::from(b) + 2 * u32::from(g) + u32::from(r)) / 4) as u8)
            .collect();
        let moving = differs(&self.last, &picture);
        let new = differs(&self.read, &picture);
        self.last = picture;
        let waited = self.read_at.is_none_or(|at| now.duration_since(at) >= MOVING_EVERY);
        let started = *self.read_at.get_or_insert(now);
        // An animated background can move all the time.
        if !new || moving && (!waited || started == now) {
            return false;
        }
        self.read.clone_from(&self.last);
        self.read_at = Some(now);
        true
    }
}

/// Ignores small changes, such as a blinking arrow.
fn differs(a: &[u8], b: &[u8]) -> bool {
    a.len() != b.len()
        || a.iter().zip(b).filter(|(a, b)| a.abs_diff(**b) > PIXEL_CHANGE).count() * 300 > b.len()
}
