//! Counts what the user reads in a remembered game.

use super::TrackerState;
use chibipop::geom::PhysRect;
use chibipop::hook::reading::{Journal, LineCounter, LineKind, LookupCounter, ScreenWatch, TextLine};
use chibipop::text::Frame;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

const LOOK_EVERY: Duration = Duration::from_millis(500);
const LOOK_AFTER_ERROR: Duration = Duration::from_secs(5);
const SEND_EVERY: Duration = Duration::from_secs(10);
/// The tracker ends a session after the same time.
const SEND_LIMIT: Duration = Duration::from_secs(10 * 60);

/// Captures the text box away from the thread of the input hooks.
struct Camera {
    asks: mpsc::Sender<PhysRect>,
    pictures: mpsc::Receiver<Option<Frame>>,
    busy: bool,
    asked_at: Instant,
    path: String,
    /// Reads the same picture again.
    again: Arc<AtomicBool>,
}

impl Camera {
    fn new() -> Self {
        let (asks, areas) = mpsc::channel::<PhysRect>();
        let (tx, pictures) = mpsc::channel();
        let again = Arc::new(AtomicBool::new(false));
        let shared = again.clone();
        std::thread::spawn(move || {
            let mut watch = ScreenWatch::default();
            for area in areas {
                if shared.swap(false, Ordering::Relaxed) {
                    watch = ScreenWatch::default();
                }
                let picture = crate::text::capture::capture_upscaled_by(area, 1)
                    .inspect_err(|error| eprintln!("chibipop: capturing the text box failed: {error:#}"))
                    .ok().filter(|frame| watch.ready(&frame.buf, Instant::now()));
                if tx.send(picture).is_err() {
                    break;
                }
            }
        });
        Camera { asks, pictures, busy: false, asked_at: Instant::now(), path: String::new(), again }
    }
}

/// The new counts of one game.
#[derive(Clone, Copy, Default)]
struct Counts {
    characters: usize,
    lookups: usize,
}

struct Sender {
    tx: Option<mpsc::Sender<(String, Counts)>>,
    thread: Option<std::thread::JoinHandle<()>>,
    url: String,
    state: Arc<Mutex<TrackerState>>,
}

impl Sender {
    fn new(url: &str) -> Self {
        let (tx, rx) = mpsc::channel();
        let state = Arc::new(Mutex::new(TrackerState::Waiting));
        let (address, shared) = (url.to_string(), state.clone());
        let thread = std::thread::spawn(move || send_all(&address, &rx, &shared));
        Sender { tx: Some(tx), thread: Some(thread), url: url.to_string(), state }
    }
}

impl Drop for Sender {
    /// Sends the last characters.
    fn drop(&mut self) {
        drop(self.tx.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn send_all(url: &str, rx: &mpsc::Receiver<(String, Counts)>, state: &Mutex<TrackerState>) {
    let mut kept: Vec<(String, Instant, Counts)> = Vec::new();
    let mut next = Instant::now() + SEND_EVERY;
    loop {
        let ended = match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok((path, counts)) => {
                kept.push((path, Instant::now(), counts));
                false
            }
            Err(mpsc::RecvTimeoutError::Timeout) => false,
            Err(mpsc::RecvTimeoutError::Disconnected) => true,
        };
        if !ended && Instant::now() < next {
            continue;
        }
        next = Instant::now() + SEND_EVERY;
        kept.retain(|(_, at, _)| at.elapsed() < SEND_LIMIT);
        let mut sums: HashMap<String, Counts> = HashMap::new();
        for (path, _, counts) in &kept {
            let sum = sums.entry(path.clone()).or_default();
            sum.characters += counts.characters;
            sum.lookups += counts.lookups;
        }
        for (path, Counts { characters, lookups }) in sums {
            let now = match chibipop::tracker::add_characters(url, &path, characters, lookups) {
                Ok(true) => {
                    kept.retain(|(other, _, _)| *other != path);
                    TrackerState::Sent
                }
                Ok(false) => TrackerState::Unlinked,
                // An older tracker refuses lookups without characters.
                Err(_) if characters == 0 => continue,
                Err(error) => {
                    eprintln!("chibipop: {error:#}");
                    TrackerState::Offline
                }
            };
            if let Ok(mut state) = state.lock() {
                *state = now;
            }
        }
        if ended {
            return;
        }
    }
}

/// The character count of the current game.
#[derive(Default)]
pub struct Reader {
    path: String,
    counter: LineCounter,
    lookups: LookupCounter,
    total: usize,
    camera: Option<Camera>,
    sender: Option<Sender>,
    journal: Journal,
    added: Vec<TextLine>,
    /// The text window needs all lines again.
    replaced: bool,
    /// This game already opened the text window.
    opened: bool,
    wants_window: bool,
}

impl Reader {
    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn total(&self) -> usize {
        self.total
    }

    pub fn tracker_state(&self) -> TrackerState {
        self.sender.as_ref().and_then(|sender| sender.state.lock().ok().map(|state| *state))
            .unwrap_or(TrackerState::Off)
    }

    /// Starts or stops the sender after a change of the settings.
    pub fn configure(&mut self, on: bool, url: &str) {
        let fits = self.sender.as_ref().map(|sender| sender.url.as_str()) == on.then_some(url);
        if !fits {
            if let Some(old) = self.sender.take() {
                // The last request must not delay the input hooks.
                std::thread::spawn(move || drop(old));
            }
            self.sender = on.then(|| Sender::new(url));
        }
    }

    fn follow(&mut self, path: &str) {
        if !chibipop::hook::same_path(&self.path, path) {
            self.settle();
            self.path = path.to_string();
            self.counter = LineCounter::default();
            self.lookups = LookupCounter::default();
            self.clear();
            self.opened = false;
        }
    }

    /// Removes the lines and starts a new count. The tracker keeps its characters.
    pub fn clear(&mut self) {
        self.total = 0;
        self.journal.clear();
        self.added.clear();
        self.replaced = true;
    }

    /// The next line of this game opens the text window again.
    pub fn game_ended(&mut self) {
        self.opened = false;
    }

    /// Returns true one time for each start of a game.
    pub fn take_wants_window(&mut self) -> bool {
        std::mem::take(&mut self.wants_window)
    }

    /// Returns all lines after a change of the game, else the new lines.
    pub fn take_lines(&mut self) -> (bool, Vec<TextLine>) {
        let added = std::mem::take(&mut self.added);
        if std::mem::take(&mut self.replaced) {
            (true, self.journal.lines())
        } else {
            (false, added)
        }
    }

    pub fn send_all_lines(&mut self) {
        self.replaced = true;
    }

    pub fn seconds(&self) -> u64 {
        self.journal.read_time(Instant::now()).as_secs()
    }

    /// Takes one line of the game at `path`. `exact` is false for OCR text.
    pub fn line(&mut self, path: &str, text: &str, exact: bool) {
        self.follow(path);
        if !std::mem::replace(&mut self.opened, true) {
            self.wants_window = true;
        }
        let now = Instant::now();
        let kind = self.counter.kind(text, exact);
        if kind == LineKind::New {
            self.lookups.next_line();
        }
        self.added.extend(self.journal.add(kind, text, now));
        let characters = self.counter.read(text, exact, now);
        self.add(characters);
    }

    /// Counts the last line after the user had time to read it.
    pub fn settle(&mut self) {
        let characters = self.counter.settle(Instant::now());
        self.add(characters);
    }

    fn add(&mut self, characters: usize) {
        if characters == 0 {
            return;
        }
        self.total += characters;
        self.send(Counts { characters, lookups: 0 });
    }

    /// Takes the word of the popup over the game or the text window.
    pub fn look_up(&mut self, word: Option<&str>) {
        if self.lookups.see(word, Instant::now()) {
            self.send(Counts { characters: 0, lookups: 1 });
        }
    }

    fn send(&self, counts: Counts) {
        if self.path.is_empty() {
            return;
        }
        if let Some(tx) = self.sender.as_ref().and_then(|sender| sender.tx.as_ref()) {
            let _ = tx.send((self.path.clone(), counts));
        }
    }

    /// Reads the text box again after OCR gave no answer.
    pub fn look_again(&mut self) {
        if let Some(camera) = &mut self.camera {
            camera.again.store(true, Ordering::Relaxed);
            camera.asked_at = Instant::now() + LOOK_AFTER_ERROR;
        }
    }

    /// Looks at the text box of a game. Returns its path and a picture with new text.
    pub fn look(&mut self, area: Option<(&str, PhysRect)>) -> Option<(String, Frame)> {
        if area.is_none() && self.camera.is_none() {
            return None;
        }
        let camera = self.camera.get_or_insert_with(Camera::new);
        let picture = camera.pictures.try_recv().ok();
        camera.busy &= picture.is_none();
        let found = picture.flatten().map(|frame| (camera.path.clone(), frame));
        if let Some((path, area)) = area {
            if !camera.busy && camera.asked_at.elapsed() >= LOOK_EVERY {
                camera.busy = camera.asks.send(area).is_ok();
                camera.asked_at = Instant::now();
                if camera.path != path {
                    camera.path = path.to_string();
                }
            }
        }
        found
    }
}
