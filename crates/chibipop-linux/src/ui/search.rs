//! The search window: one search page, driven by the daemon.

use super::commands::{AppState, Reply};
use crate::lock::{self, InstanceLock, LockError};
use crate::paths::{self, Paths};
use crate::search_session::{self as session, focus, IpcRequest, SearchIpcServer};
use anyhow::{Context, Result};
use chibipop::config::{self, Config};
use chibipop::search::{SearchIdentity, SearchMode};
use chibipop::search_view::{self as view, SearchResultDto};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State};

/// What the command line asked for.
pub struct Launch {
    pub mode: SearchMode,
    pub text: Option<String>,
    pub catalog: Option<PathBuf>,
    pub profile_id: Option<String>,
}

/// The parts that must live as long as the window.
pub struct Session {
    pub catalog: Config,
    pub profile_id: String,
    pub window: SearchWindow,
    pub server: SearchIpcServer,
    pub lock: InstanceLock,
}

pub struct SearchWindow {
    mode: SearchMode,
    /// Text that the page has not read yet.
    pending: Mutex<Option<String>>,
    focus_path: PathBuf,
    presence: Mutex<Presence>,
}

#[derive(Default)]
struct Presence {
    focused: bool,
    hovered: bool,
    lease: Option<focus::Lease>,
}

#[derive(Clone, Serialize)]
struct OpenText {
    sentence: String,
}

/// Claims this search, or hands the text to the window that owns it.
pub fn open(paths: &Paths, launch: Launch) -> Result<Option<Session>> {
    if let Some(text) = &launch.text {
        session::validate_search_text(text)?;
    }
    let catalog = match &launch.catalog {
        Some(path) => session::take_snapshot(paths, path)?,
        None => config::load_or_create(&paths.config_file)?,
    };
    let profile_id = launch.profile_id.unwrap_or_else(|| catalog.default_profile.clone());
    let display = paths::display_name()?;
    let identity = SearchIdentity::new(launch.mode, profile_id.clone());
    let name = session::search_lock_name(&identity, &display);
    let lock = match lock::acquire_at(paths.runtime_dir()?, &name) {
        Ok(lock) => lock,
        Err(LockError::AlreadyRunning { .. }) => {
            session::activate_existing(paths, &identity, launch.text.as_deref())?;
            return Ok(None);
        }
        Err(LockError::Io(e)) => return Err(e).context("acquiring the search lock"),
    };
    let server = SearchIpcServer::bind(paths, &identity, &display)?;
    let focus_path = session::focus_path(paths)?;
    focus::prepare(&focus_path).context("creating the search focus lock")?;
    let window = SearchWindow {
        mode: launch.mode,
        pending: Mutex::new(launch.text),
        focus_path,
        presence: Mutex::default(),
    };
    Ok(Some(Session { catalog, profile_id, window, server, lock }))
}

impl SearchWindow {
    pub fn tab(&self) -> &'static str {
        match self.mode {
            SearchMode::Dictionary => "dictionary-search",
            SearchMode::Sentence => "sentence-search",
        }
    }

    pub fn title(&self) -> &'static str {
        match self.mode {
            SearchMode::Dictionary => "Dictionary search",
            SearchMode::Sentence => "Sentence search",
        }
    }

    pub fn take_text(&self) -> Option<String> {
        self.pending.lock().ok()?.take()
    }

    /// Holds the focus lock while the user works here.
    ///
    /// The daemon does no lookups under the pointer while it is held.
    pub fn set_presence(&self, focused: Option<bool>, hovered: Option<bool>) {
        let Ok(mut presence) = self.presence.lock() else { return };
        presence.focused = focused.unwrap_or(presence.focused);
        presence.hovered = hovered.unwrap_or(presence.hovered);
        if !presence.focused && !presence.hovered {
            presence.lease = None;
        } else if presence.lease.is_none() {
            match focus::Lease::acquire(&self.focus_path) {
                Ok(lease) => presence.lease = Some(lease),
                Err(e) => eprintln!("chibipop-ui: cannot hold the search focus lock: {e}"),
            }
        }
    }
}

/// Answers the daemon until the process ends.
pub fn listen(app: AppHandle, server: SearchIpcServer) {
    let mut bytes = vec![0u8; session::MAX_SEARCH_TEXT_BYTES + 2];
    loop {
        let length = match server.socket.recv(&mut bytes) {
            Ok(length) => length,
            Err(e) => match e.kind() {
                std::io::ErrorKind::WouldBlock
                | std::io::ErrorKind::TimedOut
                | std::io::ErrorKind::Interrupted => continue,
                _ => {
                    eprintln!("chibipop-ui: search messages stopped: {e}");
                    return;
                }
            },
        };
        match session::decode_ipc_request(&bytes[..length]) {
            Some(IpcRequest::Activate(text)) => {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.unminimize();
                    let _ = window.set_focus();
                }
                if let Some(sentence) = text {
                    let _ = app.emit("settings://open-sentence-search", OpenText { sentence });
                }
            }
            // The page reads the saved settings again.
            Some(IpcRequest::Invalidate) => {
                let _ = app.emit("settings://external-config-updated", ());
            }
            None => {}
        }
    }
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn search_dictionary(state: State<'_, AppState>, query: String) -> Reply<SearchResultDto> {
    let cfg = state.lock()?.form.cfg.clone();
    view::search_dictionary(&state.db_path, &cfg, query)
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn search_add_to_anki(
    state: State<'_, AppState>,
    expression: String,
    reading: Option<String>,
    sentence: Option<String>,
    glossary: String,
    glossary_html: String,
) -> Reply<String> {
    let cfg = state.lock()?.form.cfg.anki.clone();
    if !cfg.enabled {
        return Err("Anki integration is disabled in Settings.".to_string());
    }
    let fields = view::card_fields(&expression, reading, sentence, glossary, glossary_html);
    view::describe_write(chibipop::anki::write_note(
        &cfg.url,
        &cfg.deck,
        &cfg.model,
        &fields,
        &cfg.field_map,
        None,
        cfg.overwrite_duplicates,
    ))
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn write_edited_anki_card(
    state: State<'_, AppState>,
    expression: String,
    fields: Vec<(String, String)>,
) -> Reply<String> {
    let cfg = state.lock()?.form.cfg.anki.clone();
    if !cfg.enabled {
        return Err("Anki integration is disabled in Settings.".to_string());
    }
    view::describe_write(chibipop::anki::write_mapped_note(
        &cfg.url,
        &cfg.deck,
        &cfg.model,
        &fields,
        None,
        cfg.overwrite_duplicates,
        &expression,
    ))
}

#[tauri::command(rename_all = "snake_case")]
pub fn take_pending_sentence(state: State<'_, AppState>) -> Option<String> {
    state.search.as_ref()?.take_text()
}

/// Tells the window whether the pointer is over the page.
#[tauri::command(rename_all = "snake_case")]
pub fn linux_pointer(state: State<'_, AppState>, inside: bool) {
    if let Some(search) = &state.search {
        search.set_presence(None, Some(inside));
    }
}
