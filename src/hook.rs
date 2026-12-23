//! This module joins text from a game hook with text on the screen.
//!
//! A hook reads the exact line but not its place. OCR finds the place but can
//! misread a character. This module finds the hook that shows the visible text
//! and maps an OCR position into the hooked line.

pub mod files;
pub mod pe;
pub mod reading;

pub use reading::TextBox;

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The characters on each side of the pointer that find a place in a line.
const ALIGN_REACH: usize = 20;
/// The characters outside an alignment that still have a place.
const END_REACH: usize = 2;
/// The lines that must match the screen before a hook is chosen.
const VOTES: u32 = 2;
/// The lines of other streams that end the trust in a silent choice.
const SILENT_LINES: u32 = 30;
/// The fewest text characters that can show a match with the screen.
const MIN_TEXT: usize = 4;
/// The longest line that a hook can supply.
const MAX_LINE: usize = 1000;

/// Names one text stream of a game across restarts.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct HookKey {
    pub code: String,
    /// The low 16 bits of each context. Address randomization keeps them.
    pub context: u16,
    pub subcontext: u16,
}

/// One game that the user hooked.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HookedGame {
    /// The full path of the executable.
    pub path: String,
    /// The chosen stream. `None` finds it again.
    pub hook: Option<HookKey>,
    /// The hook never enters this game.
    #[serde(rename = "ocr-only")]
    pub ocr_only: bool,
    /// The place of the text for OCR.
    #[serde(rename = "text-box")]
    pub text_box: Option<TextBox>,
}

/// The `[hook]` section.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct HookConfig {
    /// The folder that holds the LunaHook files.
    pub folder: String,
    /// Sends the characters that the user reads to NihongoTracker.
    pub tracker: bool,
    /// The address of NihongoTracker. Empty means this computer.
    pub tracker_url: String,
    /// Opens the text window only on request.
    pub keep_window_closed: bool,
    pub games: Vec<HookedGame>,
}

impl HookConfig {
    /// Windows paths ignore case.
    pub fn game(&self, path: &str) -> Option<&HookedGame> {
        self.games.iter().find(|game| same_path(&game.path, path))
    }

    /// Saves the stream of a game that the hook can enter.
    pub fn remember(&mut self, path: &str, hook: Option<HookKey>) {
        let game = self.entry(path);
        game.hook = hook;
        game.ocr_only = false;
    }

    /// Saves the text box. A new game then uses only OCR.
    pub fn set_text_box(&mut self, path: &str, text_box: TextBox) {
        let new = self.game(path).is_none();
        let game = self.entry(path);
        game.text_box = Some(text_box);
        game.ocr_only |= new;
    }

    fn entry(&mut self, path: &str) -> &mut HookedGame {
        let at = self.games.iter().position(|game| same_path(&game.path, path))
            .unwrap_or_else(|| {
                self.games.push(HookedGame { path: path.to_string(), ..Default::default() });
                self.games.len() - 1
            });
        &mut self.games[at]
    }

    pub fn forget(&mut self, path: &str) {
        self.games.retain(|game| !same_path(&game.path, path));
    }
}

pub fn same_path(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Returns true for kana and Chinese characters.
fn is_text(c: char) -> bool {
    matches!(c, '\u{3041}'..='\u{30FF}' | '\u{3400}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}'
        | '々' | '〆' | '\u{20000}'..='\u{323AF}') && c != '・'
}

/// Counts the characters that a reader reads.
pub fn count_text(text: &str) -> usize {
    text.chars().filter(|&c| is_text(c)).count()
}

/// Cleans one hooked line.
///
/// Some games draw each character several times. Others send a line several times.
pub fn clean(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().filter(|c| !c.is_control()).collect();
    let mut chars = unrepeat_characters(&chars);
    while let Some(half) = repeated_unit(&chars) {
        chars.truncate(half);
    }
    chars.into_iter().collect::<String>().trim().to_string()
}

/// Divides every run of equal characters by the factor that all runs share.
fn unrepeat_characters(chars: &[char]) -> Vec<char> {
    let runs: Vec<(char, usize)> = chars.chunk_by(|a, b| a == b)
        .map(|run| (run[0], run.len())).collect();
    let factor = runs.iter().fold(0, |factor, &(_, len)| gcd(factor, len));
    if factor < 2 || runs.len() < 2 {
        return chars.to_vec();
    }
    runs.into_iter().flat_map(|(c, len)| std::iter::repeat_n(c, len / factor)).collect()
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// Returns the length of the unit when the text is that unit two or more times.
fn repeated_unit(chars: &[char]) -> Option<usize> {
    (MIN_TEXT..=chars.len() / 2)
        .filter(|unit| chars.len().is_multiple_of(*unit))
        .find(|&unit| chars.chunks(unit).all(|part| part == &chars[..unit]))
}

/// Returns the share of `line` that `screen` shows, from character pairs.
fn shown_share(line: &str, screen: &str) -> f32 {
    let pairs = |text: &str| {
        let chars: Vec<char> = text.chars().filter(|&c| is_text(c)).collect();
        chars.windows(2).map(|pair| (pair[0], pair[1])).collect::<Vec<_>>()
    };
    let wanted = pairs(line);
    if wanted.is_empty() {
        return 0.0;
    }
    let shown: std::collections::HashSet<_> = pairs(screen).into_iter().collect();
    wanted.iter().filter(|pair| shown.contains(pair)).count() as f32 / wanted.len() as f32
}

#[derive(Debug, Clone)]
struct Stream {
    key: HookKey,
    name: String,
    latest: String,
    /// The stream sent this line without repeats.
    plain: bool,
    compared: bool,
    votes: u32,
}

/// One stream that the user can choose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub id: u64,
    pub name: String,
    pub sample: String,
    pub chosen: bool,
}

/// Finds the stream that carries the text of a game.
#[derive(Debug, Default)]
pub struct Picker {
    streams: BTreeMap<u64, Stream>,
    chosen: Option<u64>,
    saved: Option<HookKey>,
    /// The lines that others sent while the chosen stream sent nothing.
    missed: u32,
}

impl Picker {
    pub fn new(saved: Option<HookKey>) -> Self {
        Picker { saved, ..Default::default() }
    }

    pub fn created(&mut self, id: u64, key: HookKey, name: String) {
        if self.chosen.is_none() && self.saved.as_ref() == Some(&key) {
            self.chosen = Some(id);
        }
        self.streams.insert(id, Stream {
            key, name, latest: String::new(), plain: true, compared: true, votes: 0,
        });
    }

    pub fn removed(&mut self, id: u64) {
        self.streams.remove(&id);
        if self.chosen == Some(id) {
            self.chosen = None;
        }
    }

    /// Takes one line. Returns it when the chosen stream sent something new.
    pub fn text(&mut self, id: u64, raw: &str) -> Option<String> {
        let stream = self.streams.get_mut(&id)?;
        if raw.chars().count() > MAX_LINE {
            return None;
        }
        let line = clean(raw);
        if count_text(&line) == 0 || line == stream.latest {
            return None;
        }
        stream.plain = line.chars().count() == raw.trim().chars().filter(|c| !c.is_control()).count();
        stream.compared = count_text(&line) < MIN_TEXT;
        stream.latest = line.clone();
        let compared = stream.compared;
        if self.chosen == Some(id) {
            self.missed = 0;
        } else if !compared && self.latest().is_none() && self.chosen.is_some() {
            // An update of the game can leave the saved stream without text.
            self.missed += 1;
            if self.missed >= SILENT_LINES {
                self.restart();
            }
        }
        (self.chosen == Some(id)).then_some(line)
    }

    pub fn chosen(&self) -> Option<u64> {
        self.chosen
    }

    /// Returns true when a comparison with the screen can help the choice.
    pub fn needs_screen(&self) -> bool {
        self.chosen.is_none() && self.streams.values().any(|stream| !stream.compared)
    }

    /// Compares new lines with the visible text.
    /// Returns the key after enough lines of one stream match.
    pub fn compare(&mut self, screen: &str) -> Option<HookKey> {
        if self.chosen.is_some() {
            return None;
        }
        let mut best: Option<((u32, usize, bool), u64)> = None;
        for (&id, stream) in &mut self.streams {
            if std::mem::replace(&mut stream.compared, true) {
                continue;
            }
            let share = shown_share(&stream.latest, screen);
            if share < 0.6 {
                continue;
            }
            // A longer line carries more of the message.
            let rank = ((share * 5.0) as u32, count_text(&stream.latest), stream.plain);
            if best.is_none_or(|(other, _)| rank > other) {
                best = Some((rank, id));
            }
        }
        let (_, id) = best?;
        let stream = self.streams.get_mut(&id)?;
        stream.votes += 1;
        (stream.votes >= VOTES).then(|| self.choose(id)).flatten()
    }

    /// Chooses one stream. A user choice also uses this method.
    pub fn choose(&mut self, id: u64) -> Option<HookKey> {
        let key = self.streams.get(&id)?.key.clone();
        self.chosen = Some(id);
        self.saved = Some(key.clone());
        Some(key)
    }

    /// Drops the choice and compares again.
    pub fn restart(&mut self) {
        self.chosen = None;
        self.saved = None;
        self.missed = 0;
        for stream in self.streams.values_mut() {
            stream.votes = 0;
        }
    }

    pub fn latest(&self) -> Option<&str> {
        self.streams.get(&self.chosen?).map(|stream| stream.latest.as_str())
            .filter(|line| !line.is_empty())
    }

    /// Lists the streams with text. The likely ones come first.
    pub fn candidates(&self) -> Vec<Candidate> {
        let mut found: Vec<_> = self.streams.iter()
            .filter(|(_, stream)| count_text(&stream.latest) > 0).collect();
        found.sort_by_key(|(id, stream)| std::cmp::Reverse((
            self.chosen == Some(**id), stream.votes, stream.plain, count_text(&stream.latest),
        )));
        found.into_iter().map(|(&id, stream)| Candidate {
            id,
            name: stream.name.clone(),
            sample: stream.latest.chars().take(80).collect(),
            chosen: self.chosen == Some(id),
        }).collect()
    }
}

/// Finds the character of `line` that OCR shows at character `at` of `seen`.
///
/// Returns `None` when the text around the pointer is not in the line.
pub fn place_in_line(seen: &str, at: usize, line: &str) -> Option<usize> {
    let seen: Vec<char> = seen.chars().collect();
    let line: Vec<char> = line.chars().collect();
    seen.get(at)?;
    let from = at.saturating_sub(ALIGN_REACH);
    let near = &seen[from..(at + ALIGN_REACH + 1).min(seen.len())];
    let at = at - from;
    let width = line.len() + 1;

    // This table scores the best alignment that ends at each pair.
    let mut score = vec![0i32; (near.len() + 1) * width];
    let mut best = (0, 0, 0);
    for (i, a) in near.iter().enumerate() {
        for (j, b) in line.iter().enumerate() {
            let pair = score[i * width + j] + if a == b { 2 } else { -1 };
            let gap = score[i * width + j + 1].max(score[(i + 1) * width + j]) - 1;
            let value = pair.max(gap).max(0);
            score[(i + 1) * width + j + 1] = value;
            if value > best.0 {
                best = (value, i + 1, j + 1);
            }
        }
    }

    let (_, last, line_last) = best;
    let (mut i, mut j) = (last, line_last);
    let (mut place, mut matches) = (None, 0);
    while i > 0 && j > 0 && score[i * width + j] > 0 {
        let here = score[i * width + j];
        let equal = near[i - 1] == line[j - 1];
        if here == score[(i - 1) * width + j - 1] + if equal { 2 } else { -1 } {
            (i, j) = (i - 1, j - 1);
            if equal && is_text(near[i]) {
                matches += 1;
            }
            if i == at {
                place = Some(j);
            }
        } else if here == score[(i - 1) * width + j] - 1 {
            i -= 1;
        } else {
            j -= 1;
        }
    }
    // A misread character at an end stays outside the alignment.
    if at < i && i - at <= END_REACH {
        place = j.checked_sub(i - at);
    } else if at >= last && at - last < END_REACH {
        place = Some(line_last + at - last).filter(|&place| place < line.len());
    }
    let wanted = near.iter().filter(|&&c| is_text(c)).count().min(count_text(&line.iter().collect::<String>()));
    place.filter(|_| matches >= 2 && matches * 2 >= wanted)
}
