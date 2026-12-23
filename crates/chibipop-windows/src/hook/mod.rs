//! Reads text from games with LunaHook.
//!
//! [`GameHook`] attaches to remembered games, finds the text stream with the
//! screen, and keeps the last line for lookup.

pub mod host;
mod inject;
mod reader;

use crate::foreground::Program;
use crate::plugin::host::Job;
use anyhow::{Context, Result};
use chibipop::hook::{same_path, Candidate, HookConfig, HookKey, Picker};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

const FILES: [&str; 3] = ["LunaHost64.dll", "LunaHook64.dll", "LunaHook32.dll"];
/// The time that a new line stays on the screen before a comparison.
const SETTLE: Duration = Duration::from_millis(700);
/// The longest wait for a game that sends text all the time.
const SETTLE_LIMIT: Duration = Duration::from_secs(3);
const COMPARE_EVERY: Duration = Duration::from_millis(1500);
/// The comparisons before the status says that OCR reads this game.
const COMPARE_PATIENCE: u32 = 8;
const COMPARE_LIMIT: u32 = 40;
/// The time in the game without a match before the next step of the search.
const SEARCH_TIME: Duration = Duration::from_secs(45);
const CONNECT_LIMIT: Duration = Duration::from_secs(30);
const RETRY_AFTER: Duration = Duration::from_secs(30);
const STATUS_EVERY: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToHost {
    Attach { process: u32, codepage: i32 },
    Detach { process: u32 },
    /// Adds the general hooks, which find text in more games but send more noise.
    MoreHooks { process: u32 },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FromHost {
    Attached { process: u32 },
    Gone { process: u32 },
    Stream { id: u64, key: HookKey, name: String },
    Removed { id: u64 },
    Text { id: u64, text: String },
    Log { text: String },
    Failed { process: u32, reason: String },
}

/// What happens with the counted characters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TrackerState {
    #[default]
    Off,
    Waiting,
    Sent,
    /// The tracker does not know this game.
    Unlinked,
    Offline,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameEntry {
    pub path: String,
    pub boxed: bool,
    pub ocr_only: bool,
}

/// The state that the settings window shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookStatus {
    /// `off`, `starting`, `choosing`, `reading`, `not-found`, or `failed`.
    pub phase: String,
    pub game: Option<String>,
    pub message: String,
    pub line: Option<String>,
    pub candidates: Vec<Candidate>,
    pub games: Vec<GameEntry>,
    /// The game of the character count.
    pub counted: Option<String>,
    pub characters: usize,
    pub tracker: TrackerState,
    /// The text window opens with a game.
    pub opens_window: bool,
    pub folder: String,
    pub files_ready: bool,
}

/// The folder beside the program that holds downloaded LunaHook files.
pub fn own_folder() -> PathBuf {
    crate::paths::beside_exe("lunahook")
}

/// Finds the LunaHook files in the chosen folder or beside the program.
pub fn find_files(folder: &str) -> Option<PathBuf> {
    let chosen = Path::new(folder);
    let mut places = Vec::new();
    if !folder.is_empty() {
        places.extend([chosen.to_path_buf(), chosen.join("files/LunaHook"), chosen.join("LunaHook")]);
    }
    places.push(own_folder());
    places.into_iter().find(|place| FILES.iter().all(|file| place.join(file).is_file()))
}

struct Client {
    child: Child,
    stdin: Option<ChildStdin>,
    events: mpsc::Receiver<FromHost>,
    _job: Job,
}

impl Client {
    fn spawn(folder: &Path) -> Result<Self> {
        let job = Job::create()?;
        let mut child = Command::new(std::env::current_exe().context("finding chibipop.exe")?)
            .arg("hook-host").arg("--folder").arg(folder)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn().context("starting the hook process")?;
        if let Err(error) = job.adopt(&child) {
            let _ = child.kill();
            return Err(error);
        }
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().context("reading the hook process")?;
        let (tx, events) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if let Ok(event) = serde_json::from_str(&line) {
                    if tx.send(event).is_err() {
                        break;
                    }
                }
            }
        });
        Ok(Client { child, stdin, events, _job: job })
    }

    fn send(&mut self, message: &ToHost) {
        let Ok(mut line) = serde_json::to_vec(message) else { return };
        line.push(b'\n');
        if let Some(stdin) = &mut self.stdin {
            let _ = stdin.write_all(&line).and_then(|()| stdin.flush());
        }
    }
}

impl Drop for Client {
    /// Gives the hook process time to leave the game.
    fn drop(&mut self) {
        drop(self.stdin.take());
        let end = Instant::now() + Duration::from_millis(800);
        while Instant::now() < end && matches!(self.child.try_wait(), Ok(None)) {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Off,
    Starting,
    Choosing,
    Reading,
    NotFound,
    Failed,
}

struct Game {
    path: String,
    processes: BTreeSet<u32>,
    /// The processes that refused the hook.
    refused: BTreeSet<u32>,
}

/// The text hook of the current game.
pub struct GameHook {
    client: Option<Client>,
    game: Option<Game>,
    picker: Picker,
    line: Option<Arc<str>>,
    phase: Phase,
    message: String,
    notice: Option<String>,
    comparisons: u32,
    compared_at: Option<Instant>,
    text_at: Instant,
    /// The arrival of the first line that waits for a comparison.
    waiting_since: Option<Instant>,
    started_at: Instant,
    /// The time that the user spent in the game during this step.
    searched: Duration,
    polled_at: Instant,
    more_hooks: bool,
    retry: HashMap<String, Instant>,
    /// The games whose failure the user already saw.
    warned: HashSet<String>,
    failed: Option<String>,
    pub reader: reader::Reader,
    shown: Option<HookStatus>,
    shown_at: Option<Instant>,
}

impl Default for GameHook {
    fn default() -> Self {
        GameHook {
            client: None, game: None, picker: Picker::default(), line: None, phase: Phase::Off,
            message: String::new(), notice: None, comparisons: 0, compared_at: None,
            text_at: Instant::now(), waiting_since: None, started_at: Instant::now(),
            searched: Duration::ZERO, polled_at: Instant::now(), more_hooks: false, retry: HashMap::new(), warned: HashSet::new(),
            failed: None, reader: reader::Reader::default(), shown: None, shown_at: None,
        }
    }
}

impl GameHook {
    /// The last line of the chosen stream.
    pub fn line(&self) -> Option<Arc<str>> {
        self.line.clone()
    }

    pub fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }

    pub fn is_game(&self, path: &str) -> bool {
        self.game.as_ref().is_some_and(|game| same_path(&game.path, path))
    }

    pub fn boxed(&self, config: &HookConfig) -> bool {
        self.game.as_ref().and_then(|game| config.game(&game.path))
            .is_some_and(|game| game.text_box.is_some())
    }

    /// Returns true while the hook supplies the text of this game.
    pub fn reads(&self, path: &str) -> bool {
        self.phase == Phase::Reading && self.line.is_some() && self.is_game(path)
    }

    fn fail(&mut self, reason: String) {
        eprintln!("chibipop: text hook failed: {reason}");
        if let Some(game) = self.game.take() {
            let key = game.path.to_lowercase();
            self.retry.insert(key.clone(), Instant::now() + RETRY_AFTER);
            if self.warned.insert(key) {
                self.notice = Some(format!(
                    "The text hook did not start, so lookups use OCR. {reason}."));
            }
            self.failed = Some(game.path);
        }
        self.message = reason;
        self.phase = Phase::Failed;
        self.line = None;
        if let Some(client) = self.client.take() {
            // The end of the process must not delay the input hooks.
            std::thread::spawn(move || drop(client));
        }
    }

    /// Leaves the current game.
    pub fn stop(&mut self) {
        if let (Some(game), Some(client)) = (self.game.take(), &mut self.client) {
            for process in game.processes {
                client.send(&ToHost::Detach { process });
            }
        }
        self.phase = Phase::Off;
        self.message.clear();
        self.failed = None;
        self.line = None;
        self.picker = Picker::default();
    }

    /// Starts the hook for one game. A user request ignores the retry pause.
    pub fn start(&mut self, path: &str, config: &HookConfig, chinese: bool) {
        if self.is_game(path) {
            self.search_again();
            return;
        }
        self.stop();
        let key = path.to_lowercase();
        self.retry.remove(&key);
        self.game = Some(Game {
            path: path.to_string(), processes: BTreeSet::new(), refused: BTreeSet::new(),
        });
        let Some(folder) = find_files(&config.folder) else {
            return self.fail("The LunaHook files are missing. Open Settings, then Game Text".into());
        };
        if self.client.is_none() {
            match Client::spawn(&folder) {
                Ok(client) => self.client = Some(client),
                Err(error) => return self.fail(format!("{error:#}")),
            }
        }
        self.picker = Picker::new(config.game(path).and_then(|game| game.hook.clone()));
        self.phase = Phase::Starting;
        self.started_at = Instant::now();
        self.more_hooks = false;
        self.reset_search();
        for process in crate::foreground::processes_of(path) {
            self.attach(process, chinese);
        }
    }

    fn reset_search(&mut self) {
        self.comparisons = 0;
        self.searched = Duration::ZERO;
        self.waiting_since = None;
    }

    /// Goes to the next step when the game shows no matching text for too long.
    fn search(&mut self, in_game: bool, boxed: bool) {
        let passed = std::mem::replace(&mut self.polled_at, Instant::now()).elapsed();
        if self.phase == Phase::Starting && self.started_at.elapsed() >= CONNECT_LIMIT {
            return self.fail("The game did not connect to the hook".into());
        }
        if self.phase != Phase::Choosing {
            return;
        }
        if in_game {
            self.searched += passed.min(Duration::from_secs(1));
        }
        if self.searched < SEARCH_TIME && self.comparisons < COMPARE_PATIENCE {
            return;
        }
        self.reset_search();
        if !self.more_hooks {
            self.more_hooks = true;
            if let (Some(game), Some(client)) = (&self.game, &mut self.client) {
                for &process in &game.processes {
                    client.send(&ToHost::MoreHooks { process });
                }
            }
            return;
        }
        self.phase = Phase::NotFound;
        self.notice = (!boxed).then(|| "No text of the game matches the screen, so lookups use OCR. \
            To count what you read, open Settings, then Game Text, and draw the text box.".into());
    }

    fn attach(&mut self, process: u32, chinese: bool) {
        let (Some(game), Some(client)) = (&mut self.game, &mut self.client) else { return };
        if !game.refused.contains(&process) && game.processes.insert(process) {
            // Older games use the character set of their country.
            client.send(&ToHost::Attach { process, codepage: if chinese { 936 } else { 932 } });
        }
    }

    /// Follows the focused game and reads the hook process.
    pub fn poll(&mut self, focused: Option<&Program>, config: &HookConfig, chinese: bool) {
        self.reader.configure(config.tracker, &config.tracker_url);
        self.reader.settle();
        let known = focused.filter(|program| {
            config.game(&program.path).is_some_and(|game| !game.ocr_only)
        });
        if let Some(program) = known {
            let key = program.path.to_lowercase();
            let mut paused = self.retry.get(&key).is_some_and(|until| Instant::now() < *until);
            if !paused && !self.is_game(&program.path) && find_files(&config.folder).is_none() {
                self.retry.insert(key, Instant::now() + RETRY_AFTER);
                paused = true;
            }
            if self.is_game(&program.path) {
                self.attach(program.process, chinese);
            } else if !paused {
                self.start(&program.path, config, chinese);
            }
        }
        let in_game = focused.is_some_and(|program| self.is_game(&program.path));
        let boxed = self.boxed(config);
        self.search(in_game, boxed);
        loop {
            let Some(client) = &self.client else { return };
            match client.events.try_recv() {
                Ok(event) => self.handle(event),
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.fail("The hook process stopped".into());
                    return;
                }
            }
        }
    }

    fn handle(&mut self, event: FromHost) {
        match event {
            FromHost::Attached { .. } => {
                if self.phase == Phase::Starting {
                    self.phase = Phase::Choosing;
                }
            }
            FromHost::Gone { process } => {
                // Windows can give the number to a new process of the game.
                if let Some(client) = &mut self.client {
                    client.send(&ToHost::Detach { process });
                }
                let ended = self.game.as_mut().is_some_and(|game| {
                    game.processes.remove(&process) && game.processes.is_empty()
                });
                if ended {
                    self.reader.game_ended();
                    self.stop();
                }
            }
            FromHost::Stream { id, key, name } => {
                self.picker.created(id, key, name);
                if self.picker.chosen().is_some() && self.phase != Phase::Reading {
                    self.phase = Phase::Reading;
                }
            }
            FromHost::Removed { id } => {
                self.picker.removed(id);
                if self.picker.chosen().is_none() && self.phase == Phase::Reading {
                    self.phase = Phase::Choosing;
                    self.line = None;
                }
            }
            FromHost::Text { id, text } => {
                self.text_at = Instant::now();
                if let Some(line) = self.picker.text(id, &text) {
                    if let Some(game) = &self.game {
                        self.reader.line(&game.path, &line, true);
                    }
                    self.line = Some(line.into());
                }
                if self.phase == Phase::Reading && self.picker.chosen().is_none() {
                    self.search_again();
                }
                if self.picker.needs_screen() {
                    self.waiting_since.get_or_insert_with(Instant::now);
                }
            }
            FromHost::Log { text } => eprintln!("chibipop: LunaHook: {}", text.trim()),
            FromHost::Failed { process, reason } => {
                eprintln!("chibipop: hooking process {process} failed: {reason}");
                // A helper process can refuse while the game accepts.
                let last = self.game.as_mut().is_some_and(|game| {
                    game.refused.insert(process);
                    game.processes.remove(&process) && game.processes.is_empty()
                });
                if process == 0 || last {
                    self.fail(reason);
                }
            }
        }
    }

    /// Returns true when the visible text can help the choice.
    pub fn wants_screen(&self) -> bool {
        self.picker.needs_screen()
            && self.comparisons < COMPARE_LIMIT
            && (self.text_at.elapsed() >= SETTLE
                || self.waiting_since.is_some_and(|at| at.elapsed() >= SETTLE_LIMIT))
            && self.compared_at.is_none_or(|at| at.elapsed() >= COMPARE_EVERY)
    }

    pub fn screen_requested(&mut self) {
        self.compared_at = Some(Instant::now());
        self.waiting_since = None;
        self.comparisons += 1;
    }

    /// Compares the streams with OCR text. Returns a new choice to save.
    pub fn screen(&mut self, text: &str) -> Option<(String, HookKey)> {
        let key = self.picker.compare(text)?;
        self.chose(key)
    }

    /// Uses the stream that the user chose.
    pub fn choose(&mut self, id: u64) -> Option<(String, HookKey)> {
        let key = self.picker.choose(id)?;
        self.chose(key)
    }

    fn chose(&mut self, key: HookKey) -> Option<(String, HookKey)> {
        self.phase = Phase::Reading;
        self.line = self.picker.latest().map(Arc::from);
        let path = self.game.as_ref()?.path.clone();
        // Only OCR of the text box can have counted this line.
        if let Some(line) = &self.line {
            self.reader.line(&path, line, false);
        }
        self.notice = Some(format!("Reading text from {}.", file_name(&path)));
        Some((path, key))
    }

    /// Searches for the text stream again.
    pub fn search_again(&mut self) -> Option<String> {
        let path = self.game.as_ref()?.path.clone();
        self.picker.restart();
        self.line = None;
        self.reset_search();
        self.phase = Phase::Choosing;
        Some(path)
    }

    /// Returns the status when it changed since the last call.
    pub fn status(&mut self, config: &HookConfig) -> Option<HookStatus> {
        if self.shown_at.is_some_and(|at| at.elapsed() < STATUS_EVERY) {
            return None;
        }
        self.shown_at = Some(Instant::now());
        let status = HookStatus {
            phase: match self.phase {
                Phase::Off => "off",
                Phase::Starting => "starting",
                Phase::Choosing => "choosing",
                Phase::Reading => "reading",
                Phase::NotFound => "not-found",
                Phase::Failed => "failed",
            }.into(),
            game: self.game.as_ref().map(|game| game.path.clone()).or_else(|| self.failed.clone()),
            message: self.message.clone(),
            line: self.line.as_deref().map(str::to_string),
            candidates: self.picker.candidates().into_iter().take(12).collect(),
            games: config.games.iter().map(|game| GameEntry {
                path: game.path.clone(),
                boxed: game.text_box.is_some(),
                ocr_only: game.ocr_only,
            }).collect(),
            counted: Some(self.reader.path().to_string()).filter(|path| !path.is_empty()),
            characters: self.reader.total(),
            tracker: self.reader.tracker_state(),
            opens_window: !config.keep_window_closed,
            folder: config.folder.clone(),
            files_ready: find_files(&config.folder).is_some(),
        };
        if self.shown.as_ref() == Some(&status) {
            return None;
        }
        self.shown = Some(status.clone());
        Some(status)
    }

    /// Sends the full status to a new settings window.
    pub fn forget_status(&mut self) {
        self.shown = None;
        self.shown_at = None;
    }
}

/// Returns true for a program of Windows, which the hook must not enter.
pub fn is_system_program(path: &str) -> bool {
    let windows = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    path.to_lowercase().starts_with(&format!("{}\\", windows.to_lowercase()))
}

fn file_name(path: &str) -> &str {
    path.rsplit('\\').next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hook_messages_keep_their_line_format() {
        let line = serde_json::to_string(&ToHost::Attach { process: 7, codepage: 932 }).unwrap();
        assert_eq!(r#"{"type":"attach","process":7,"codepage":932}"#, line);
        let text = r#"{"type":"text","id":3,"text":"宿舎"}"#;
        assert!(matches!(serde_json::from_str(text).unwrap(), FromHost::Text { id: 3, .. }));
    }
}
