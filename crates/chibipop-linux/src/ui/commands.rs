//! The Tauri commands that the shared settings UI calls on Linux.
//!
//! The names and payloads match `chibipop-windows/src/settings_ui`.

use crate::control::{self, Verb};
use crate::lock::{self, LockError};
use crate::paths::{self, Paths};
use crate::settings::snippets::{self, Compositor};
use crate::settings::{apply, autostart, rebuild};
use crate::{diagnostics, search, shortcuts};
use anyhow::{Context, Result};
use chibipop::config::{self, Bind, ResolvedConfig};
use chibipop::library::{Library, Role};
use chibipop::present::DictInfo;
use chibipop::settings::{self, SettingsForm};
use chibipop::settings_view::{
    self as view, DraftUpdateDto, OcrLanguageDto, ProfileActionDto, RuntimeStatusDto,
    SettingsStateDto,
};
use chibipop::{anki, update};
use serde::Serialize;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Mutex, MutexGuard};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;

const MAX_LOG_BYTES: u64 = 256 * 1024;

pub type Reply<T> = Result<T, String>;

fn text(e: impl Into<anyhow::Error>) -> String {
    format!("{:#}", e.into())
}

pub struct AppState {
    config_path: PathBuf,
    pub db_path: PathBuf,
    library_dir: PathBuf,
    state_dir: PathBuf,
    runtime_dir: PathBuf,
    socket: PathBuf,
    log_path: PathBuf,
    autostart: Option<autostart::Target>,
    fonts: Vec<String>,
    languages: Vec<OcrLanguageDto>,
    /// Set when this window shows one search page.
    pub search: Option<search::SearchWindow>,
    inner: Mutex<Inner>,
}

pub struct Inner {
    pub form: SettingsForm,
    dicts: Vec<DictInfo>,
}

#[derive(Clone, Serialize)]
struct ProgressEvent {
    busy: bool,
    status: String,
}

#[derive(Clone, Serialize)]
struct LogEvent {
    revision: u64,
    text: String,
    snapshot: bool,
}

impl AppState {
    pub fn lock(&self) -> Reply<MutexGuard<'_, Inner>> {
        self.inner.lock().map_err(|_| "state lock poisoned".to_string())
    }

    fn live(&self) -> bool {
        std::os::unix::net::UnixStream::connect(&self.socket).is_ok()
    }

    fn dto(&self, inner: &Inner) -> SettingsStateDto {
        let live = self.live();
        view::build_state(view::View {
            mode: if live { "live" } else { "standalone" },
            initial_tab: self.search.as_ref().map(search::SearchWindow::tab),
            search_only: self.search.is_some(),
            form: &inner.form,
            dicts: &inner.dicts,
            dict_path: &self.db_path,
            library_dir: &self.library_dir,
            installed_fonts: &self.fonts,
            ocr_languages: &self.languages,
            plugins: Vec::new(),
            runtime_status: &RuntimeStatusDto {
                scanning: if live { "Active" } else { "Standalone" }.to_string(),
                ocr_backend: "meikiocr".to_string(),
                anki_enabled: inner.form.cfg.anki.enabled,
                fallback_notice: None,
            },
            logs: &read_log(&self.log_path),
            pending_sentence: None,
        })
    }

    /// Reads the form again and keeps the selected Profile and list.
    fn reload(&self) -> Reply<SettingsStateDto> {
        let (mut form, dicts) =
            load_form(&self.config_path, &self.db_path, &self.library_dir).map_err(text)?;
        let mut inner = self.lock()?;
        form.keep_language_list(&inner.form);
        let profile = inner.form.profile_id.clone();
        if form.catalog.profiles.iter().any(|p| p.id == profile) {
            form.select_profile(&profile, &dicts).map_err(text)?;
        }
        *inner = Inner { form, dicts };
        Ok(self.dto(&inner))
    }

    /// Builds the database and waits for the end of the build.
    fn rebuild(&self, app: &AppHandle, form: &SettingsForm) -> Reply<()> {
        let plan = rebuild::Plan {
            library_dir: self.library_dir.clone(),
            out: self.db_path.clone(),
            runtime_dir: self.runtime_dir.clone(),
            socket: self.socket.clone(),
        };
        let (tx, rx) = mpsc::channel();
        rebuild::spawn(form, plan, move |p| {
            let _ = tx.send(p);
        })
        .map_err(|e| self.library_busy(e))?;
        for step in rx {
            match step {
                rebuild::Progress::Failed(_) => return Err(rebuild::describe(&step)),
                rebuild::Progress::Done { .. } => return Ok(()),
                rebuild::Progress::Line(_) => {
                    let line = rebuild::describe(&step);
                    if !line.is_empty() {
                        progress(app, true, &line);
                    }
                }
            }
        }
        Err("The rebuild stopped without a result.".to_string())
    }

    fn library_busy(&self, e: LockError) -> String {
        match e {
            LockError::AlreadyRunning { path, pid } => {
                lock::rebuild_refusal(&self.library_dir, &path, pid)
            }
            LockError::Io(e) => text(e),
        }
    }
}

/// Clears the progress line however a command ends.
struct Busy<'a>(&'a AppHandle);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        progress(self.0, false, "");
    }
}

fn progress(app: &AppHandle, busy: bool, status: &str) {
    let _ = app.emit("settings://progress", ProgressEvent { busy, status: status.to_string() });
}

fn load_form(config: &Path, db: &Path, library: &Path) -> Result<(SettingsForm, Vec<DictInfo>)> {
    Ok(form_of(&config::load_or_create(config)?, db, library))
}

fn form_of(cfg: &config::Config, db: &Path, library: &Path) -> (SettingsForm, Vec<DictInfo>) {
    let dicts = view::load_dict_infos(db);
    let form = settings::from_config(cfg, &dicts);
    let form = match Library::load(library) {
        Ok(lib) => settings::with_library(form, &lib),
        Err(_) => form,
    };
    (form, dicts)
}

/// Returns the last part of the daemon log.
fn read_log(path: &Path) -> String {
    let read = || -> std::io::Result<Vec<u8>> {
        let mut file = std::fs::File::open(path)?;
        let from = file.metadata()?.len().saturating_sub(MAX_LOG_BYTES);
        file.seek(SeekFrom::Start(from))?;
        let mut bytes = Vec::new();
        file.take(MAX_LOG_BYTES).read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    String::from_utf8_lossy(&read().unwrap_or_default()).into_owned()
}

/// Sends the log to the window each time that the file changes.
fn watch_log(app: AppHandle, path: PathBuf) {
    let mut seen = std::fs::metadata(&path).ok().map(|m| m.len());
    let mut revision = 0;
    loop {
        std::thread::sleep(Duration::from_millis(700));
        let now = std::fs::metadata(&path).ok().map(|m| m.len());
        if now != seen {
            seen = now;
            revision += 1;
            let event = LogEvent { revision, text: read_log(&path), snapshot: true };
            let _ = app.emit("settings://log-update", event);
        }
    }
}

fn font_families() -> Vec<String> {
    let mut db = fontdb::Database::new();
    db.load_system_fonts();
    let mut names: Vec<String> =
        db.faces().filter_map(|f| f.families.first()).map(|f| f.0.clone()).collect();
    names.sort();
    names.dedup();
    names
}

/// Opens the window and returns when the user closes it.
pub fn run(paths: Paths, session: Option<search::Session>) -> Result<()> {
    let env = paths::Env::from_process();
    let display = paths::display_name()?;
    let runtime_dir = paths.runtime_dir()?.to_path_buf();
    if let Some(parent) = paths.config_file.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    let db_path = paths.data_dir.join("chibipop.sqlite");
    let library_dir = paths.data_dir.join("library");
    let (_lock, server, search, (form, dicts)) = match session {
        Some(session) => {
            let (mut form, dicts) = form_of(&session.catalog, &db_path, &library_dir);
            form.select_profile(&session.profile_id, &dicts)?;
            (session.lock, Some(session.server), Some(session.window), (form, dicts))
        }
        None => match lock::acquire_at(&runtime_dir, &lock::settings_file_name(&display)) {
            Ok(lock) => {
                (lock, None, None, load_form(&paths.config_file, &db_path, &library_dir)?)
            }
            Err(LockError::AlreadyRunning { .. }) => {
                println!("chibipop settings is already open for WAYLAND_DISPLAY={display}");
                return Ok(());
            }
            Err(LockError::Io(e)) => return Err(e).context("acquiring the settings lock"),
        },
    };
    let log_path = paths.log_file();
    let state = AppState {
        socket: runtime_dir.join(control::file_name(&display)),
        config_path: paths.config_file.clone(),
        db_path,
        library_dir,
        state_dir: paths.state_dir.clone(),
        runtime_dir,
        log_path: log_path.clone(),
        autostart: autostart::Target::resolve(&env),
        fonts: font_families(),
        languages: vec![OcrLanguageDto {
            tag: "ja".to_string(),
            label: "Japanese (ja)".to_string(),
            available: true,
        }],
        search,
        inner: Mutex::new(Inner { form, dicts }),
    };
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(state)
        .setup(move |app| {
            if let Some(window) = app.get_webview_window("main") {
                match &app.state::<AppState>().search {
                    Some(search) => {
                        window.set_title(search.title())?;
                        window.set_min_size(Some(tauri::LogicalSize::new(420.0, 320.0)))?;
                        window.set_size(tauri::LogicalSize::new(760.0, 640.0))?;
                    }
                    None => {
                        window.set_title(&format!("Chibipop v{}", env!("CARGO_PKG_VERSION")))?;
                    }
                }
                window.show()?;
            }
            let handle = app.handle().clone();
            if let Some(server) = server {
                std::thread::Builder::new()
                    .name("search-ipc".to_string())
                    .spawn(move || search::listen(handle, server))?;
                return Ok(());
            }
            std::thread::Builder::new()
                .name("chibipop-log".to_string())
                .spawn(move || watch_log(handle, log_path))?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Focused(focused) = event {
                if let Some(search) = &window.state::<AppState>().search {
                    search.set_presence(Some(*focused), None);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_initial_state,
            reload_from_disk,
            apply_settings,
            profile_action,
            pick_dictionary_archives,
            download_recommended_dictionaries,
            dictionary_stage_add,
            dictionary_stage_remove,
            dictionary_show_language,
            repair_dictionary_db,
            hard_reset_dictionaries,
            anki_test_and_refresh,
            anki_fetch_fields,
            load_popup_css,
            save_popup_css,
            reset_popup_css,
            load_popup_assets,
            save_popup_assets,
            reset_popup_assets,
            search::take_pending_sentence,
            search::linux_pointer,
            search::search_dictionary,
            search::search_add_to_anki,
            search::write_edited_anki_card,
            check_for_updates,
            clear_lookup_cache,
            quit_app,
            get_system_diagnostics,
            linux_binds,
            linux_autostart,
            linux_set_autostart,
            open_link,
        ])
        .run(tauri::generate_context!())
        .context("running the settings window")
}

#[tauri::command(rename_all = "snake_case")]
fn get_initial_state(state: State<'_, AppState>) -> Reply<SettingsStateDto> {
    let inner = state.lock()?;
    Ok(state.dto(&inner))
}

#[tauri::command(async, rename_all = "snake_case")]
fn reload_from_disk(state: State<'_, AppState>) -> Reply<SettingsStateDto> {
    state.reload()
}

#[derive(Serialize)]
struct ApplyResultDto {
    state: SettingsStateDto,
    status: String,
    warnings: Vec<String>,
}

#[tauri::command(async, rename_all = "snake_case")]
fn apply_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    draft: DraftUpdateDto,
) -> Reply<ApplyResultDto> {
    let mut form = {
        let mut inner = state.lock()?;
        view::sync_draft(&mut inner.form, draft);
        if let Some(rows) = inner.form.field_map.as_mut() {
            for row in rows.iter_mut() {
                row.source = row.source.trim().to_string();
                row.anki_field = row.anki_field.trim().to_string();
            }
            rows.retain(|r| !r.source.is_empty() && !r.anki_field.is_empty());
        }
        let save_dir = inner.form.cfg.actions.screenshot.save_dir.trim().to_string();
        inner.form.cfg.actions.screenshot.save_dir = if save_dir.is_empty() {
            ResolvedConfig::default().actions.screenshot.save_dir
        } else {
            save_dir
        };
        inner.form.clone()
    };
    // Refuse a bad chord before the build moves any archive.
    let saved = config::load_or_create(&state.config_path).map_err(text)?;
    settings::apply_to(&form, &saved)
        .config
        .validate_hotkeys(config::Platform::Linux)
        .map_err(text)?;

    let staged = form.has_staged();
    let unbuilt = !state.db_path.is_file()
        && Library::load(&state.library_dir)
            .is_ok_and(|lib| lib.entries.iter().any(|e| e.roles.has(Role::Terms)));
    let _busy = Busy(&app);
    if staged || unbuilt {
        progress(&app, true, "Building dictionary database...");
        state.rebuild(&app, &form)?;
        let dicts = view::load_dict_infos(&state.db_path);
        form.set_dicts(dicts.clone());
        // The archives are in the library now, even if a later step fails.
        let mut inner = state.lock()?;
        inner.form.clear_staged();
        inner.dicts = dicts;
        let _ = std::fs::remove_dir_all(recommended_dir());
    }
    let linux = apply::LinuxFields { show_lookup_log: form.cfg.debug.show_lookup_log };
    let applied =
        apply::apply(&form, &linux, &state.config_path, &state.socket, &state.db_path)
            .map_err(text)?;
    let status = apply::describe(&applied);
    let mut inner = state.lock()?;
    let dicts = inner.dicts.clone();
    inner.form.accept_applied(applied.settings, &dicts).map_err(text)?;
    if let Ok(lib) = Library::load(&state.library_dir) {
        inner.form = settings::with_library(inner.form.clone(), &lib);
    }
    Ok(ApplyResultDto { state: state.dto(&inner), status, warnings: applied.notices })
}

#[tauri::command(async, rename_all = "snake_case")]
fn profile_action(
    state: State<'_, AppState>,
    draft: DraftUpdateDto,
    action: ProfileActionDto,
) -> Reply<SettingsStateDto> {
    let mut inner = state.lock()?;
    view::sync_draft(&mut inner.form, draft);
    let dicts = inner.dicts.clone();
    view::act_on_profile(&mut inner.form, action, &dicts).map_err(text)?;
    Ok(state.dto(&inner))
}

#[tauri::command(async, rename_all = "snake_case")]
fn pick_dictionary_archives(app: AppHandle) -> Vec<String> {
    app.dialog()
        .file()
        .add_filter("Yomitan dictionary archive", &["zip"])
        .blocking_pick_files()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|f| f.into_path().ok())
        .map(|p| p.to_string_lossy().into_owned())
        .collect()
}

/// Returns the folder that holds downloads until Apply copies them.
fn recommended_dir() -> PathBuf {
    std::env::temp_dir().join("chibipop-recommended")
}

#[tauri::command(async, rename_all = "snake_case")]
fn download_recommended_dictionaries(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Reply<view::RecommendedResultDto> {
    let (installed, chinese) = {
        let inner = state.lock()?;
        let library = Library::load(&state.library_dir).map_err(text)?;
        (
            view::installed_recommended(&state.library_dir, &inner.form, Some(&library)),
            config::is_chinese(&inner.form.dict_list_language),
        )
    };
    Ok(view::download_recommended(&installed, chinese, &recommended_dir(), |event| {
        let _ = app.emit("settings://recommended-progress", event);
    }))
}

#[tauri::command(async, rename_all = "snake_case")]
fn dictionary_stage_add(
    state: State<'_, AppState>,
    draft: DraftUpdateDto,
    paths: Vec<String>,
) -> Reply<view::StageAddResultDto> {
    let mut inner = state.lock()?;
    view::sync_draft(&mut inner.form, draft);
    let refused = view::stage_archives(&mut inner.form, &paths);
    Ok(view::StageAddResultDto { state: state.dto(&inner), refused })
}

#[tauri::command(async, rename_all = "snake_case")]
fn dictionary_stage_remove(
    state: State<'_, AppState>,
    draft: DraftUpdateDto,
    name: String,
) -> Reply<SettingsStateDto> {
    let mut inner = state.lock()?;
    view::sync_draft(&mut inner.form, draft);
    inner.form.stage_remove(&name);
    Ok(state.dto(&inner))
}

#[tauri::command(async, rename_all = "snake_case")]
fn dictionary_show_language(
    state: State<'_, AppState>,
    draft: DraftUpdateDto,
    chinese: bool,
) -> Reply<SettingsStateDto> {
    let languages = view::load_languages(&state.db_path);
    let mut inner = state.lock()?;
    view::sync_draft(&mut inner.form, draft);
    inner.form.show_language_list(chinese, &languages).map_err(text)?;
    Ok(state.dto(&inner))
}

#[tauri::command(async, rename_all = "snake_case")]
fn repair_dictionary_db(app: AppHandle, state: State<'_, AppState>) -> Reply<SettingsStateDto> {
    let _busy = Busy(&app);
    progress(&app, true, "Repairing dictionary database...");
    let (form, _) =
        load_form(&state.config_path, &state.db_path, &state.library_dir).map_err(text)?;
    state.rebuild(&app, &form)?;
    state.reload()
}

#[tauri::command(async, rename_all = "snake_case")]
fn hard_reset_dictionaries(app: AppHandle, state: State<'_, AppState>) -> Reply<SettingsStateDto> {
    let _busy = Busy(&app);
    progress(&app, true, "Resetting dictionaries...");
    let _library =
        lock::acquire_at(&state.runtime_dir, &lock::library_file_name(&state.library_dir))
            .map_err(|e| state.library_busy(e))?;
    view::wipe_library_and_db(&state.library_dir, &state.db_path).map_err(text)?;
    let mut cfg = config::load_or_create(&state.config_path).map_err(text)?;
    view::forget_dictionaries(&mut cfg);
    cfg.save(&state.config_path).map_err(text)?;
    let _ = control::send_to(&state.socket, Verb::Reload);
    state.reload()
}

#[tauri::command(async, rename_all = "snake_case")]
fn anki_test_and_refresh(url: String, model: String) -> view::AnkiDetectDto {
    view::detect_anki(&url, &model)
}

#[tauri::command(async, rename_all = "snake_case")]
fn anki_fetch_fields(url: String, model: String) -> Reply<Vec<String>> {
    if model.trim().is_empty() {
        return Ok(Vec::new());
    }
    anki::model_field_names(&url, &model).map_err(text)
}

#[derive(Serialize)]
struct CssDto {
    path: String,
    content: String,
    status: String,
}

#[derive(Clone, Serialize)]
struct AssetsDto {
    css_path: String,
    html_path: String,
    js_path: String,
    css: String,
    html: String,
    js: String,
    status: String,
}

impl AppState {
    fn asset(&self, name: &str) -> PathBuf {
        self.config_path.with_file_name(name)
    }

    fn assets(&self, status: &str) -> AssetsDto {
        let read = |name: &str| std::fs::read_to_string(self.asset(name)).ok();
        let path = |name: &str| self.asset(name).to_string_lossy().into_owned();
        AssetsDto {
            css_path: path("popup.css"),
            html_path: path("popup.html"),
            js_path: path("popup.js"),
            css: read("popup.css").unwrap_or_else(|| view::default_popup_css("dark")),
            html: read("popup.html").unwrap_or_default(),
            js: read("popup.js").unwrap_or_default(),
            status: status.to_string(),
        }
    }

    fn write_asset(&self, name: &str, content: &str) -> Reply<()> {
        std::fs::write(self.asset(name), content).map_err(|e| format!("writing {name}: {e}"))
    }

    fn assets_changed(&self, app: &AppHandle, status: &str) -> AssetsDto {
        let assets = self.assets(status);
        let _ = app.emit("popup://css-updated", assets.css.clone());
        let _ = app.emit("popup://assets-updated", assets.clone());
        let _ = control::send_to(&self.socket, Verb::Reload);
        assets
    }
}

impl From<AssetsDto> for CssDto {
    fn from(a: AssetsDto) -> Self {
        CssDto { path: a.css_path, content: a.css, status: a.status }
    }
}

#[tauri::command(async, rename_all = "snake_case")]
fn load_popup_css(state: State<'_, AppState>) -> CssDto {
    state.assets("Loaded popup.css.").into()
}

#[tauri::command(async, rename_all = "snake_case")]
fn save_popup_css(app: AppHandle, state: State<'_, AppState>, content: String) -> Reply<CssDto> {
    state.write_asset("popup.css", &content)?;
    Ok(state.assets_changed(&app, "Saved popup.css.").into())
}

#[tauri::command(async, rename_all = "snake_case")]
fn reset_popup_css(app: AppHandle, state: State<'_, AppState>, theme: String) -> Reply<CssDto> {
    state.write_asset("popup.css", &view::default_popup_css(&theme))?;
    Ok(state.assets_changed(&app, &format!("Reset popup.css to {theme} theme.")).into())
}

#[tauri::command(async, rename_all = "snake_case")]
fn load_popup_assets(state: State<'_, AppState>) -> AssetsDto {
    state.assets("Loaded popup assets.")
}

#[tauri::command(async, rename_all = "snake_case")]
fn save_popup_assets(
    app: AppHandle,
    state: State<'_, AppState>,
    css: String,
    html: String,
    js: String,
) -> Reply<AssetsDto> {
    state.write_asset("popup.css", &css)?;
    state.write_asset("popup.html", &html)?;
    state.write_asset("popup.js", &js)?;
    Ok(state.assets_changed(&app, "Saved popup assets."))
}

#[tauri::command(async, rename_all = "snake_case")]
fn reset_popup_assets(
    app: AppHandle,
    state: State<'_, AppState>,
    theme: String,
    reset_html: bool,
    reset_js: bool,
) -> Reply<AssetsDto> {
    state.write_asset("popup.css", &view::default_popup_css(&theme))?;
    if reset_html {
        state.write_asset("popup.html", "")?;
    }
    if reset_js {
        state.write_asset("popup.js", "")?;
    }
    Ok(state.assets_changed(&app, &format!("Reset popup assets to {theme} theme.")))
}

#[tauri::command(async, rename_all = "snake_case")]
fn check_for_updates() -> Reply<view::UpdateCheckDto> {
    let current = env!("CARGO_PKG_VERSION");
    let news = update::news(current).map_err(text)?;
    Ok(view::UpdateCheckDto::from_news(current, news))
}

#[tauri::command(async, rename_all = "snake_case")]
fn clear_lookup_cache(state: State<'_, AppState>) -> Reply<String> {
    match control::send_to(&state.socket, Verb::Reload) {
        Ok(_) => Ok("The daemon reloaded its settings and dictionaries.".to_string()),
        Err(_) => Ok("The daemon is not running, so there is no cache to clear.".to_string()),
    }
}

/// Closes this window. The daemon keeps running.
#[tauri::command(rename_all = "snake_case")]
fn quit_app(app: AppHandle) {
    app.exit(0);
}

#[tauri::command(async, rename_all = "snake_case")]
fn get_system_diagnostics() -> diagnostics::DiagnosticsDto {
    diagnostics::collect()
}

#[derive(Serialize)]
struct BindRow {
    id: String,
    /// The text to copy, or `None` when nothing can be pasted.
    snippet: Option<String>,
    note: String,
}

#[derive(Serialize)]
struct BindsDto {
    compositor: String,
    help: String,
    capture_text: String,
    capture_rule: Option<String>,
    rows: Vec<BindRow>,
}

/// Describes how the desktop must send each Bind to the daemon.
#[tauri::command(async, rename_all = "snake_case")]
fn linux_binds(state: State<'_, AppState>, binds: Vec<Bind>) -> BindsDto {
    let compositor = Compositor::detect();
    let portal = shortcuts::state::read(&state.state_dir).filter(|p| p.portal);
    let exe = paths::exec_name();
    let rows = binds
        .iter()
        .filter(|b| b.enabled && !b.linux.trim().is_empty())
        .map(|b| {
            let bind = snippets::Bind { id: &b.id, mode: b.mode };
            let text = || snippets::bind_snippet(compositor, &b.linux, &exe, bind);
            let (snippet, note) = match &portal {
                Some(p) if p.contains(&b.id) => {
                    let key = p.description(&b.id).unwrap_or_else(|| b.linux.clone());
                    (None, format!("Your desktop registered this shortcut as {key}."))
                }
                _ if compositor.supports_bind(&b.linux, bind) => (Some(text()), String::new()),
                _ => (None, text()),
            };
            BindRow { id: b.id.clone(), snippet, note }
        })
        .collect();
    let (capture_text, capture_rule) = snippets::capture_rule(compositor);
    BindsDto {
        compositor: compositor.to_string(),
        help: compositor.bind_help().to_string(),
        capture_text,
        capture_rule,
        rows,
    }
}

#[tauri::command(async, rename_all = "snake_case")]
fn linux_autostart(state: State<'_, AppState>) -> Option<bool> {
    state.autostart.as_ref().map(autostart::Target::is_enabled)
}

#[tauri::command(async, rename_all = "snake_case")]
fn linux_set_autostart(state: State<'_, AppState>, on: bool) -> Reply<()> {
    let target = state.autostart.as_ref().ok_or("No config folder was found for autostart.")?;
    target.set(on).map_err(text)
}

/// Opens a web page in the user's browser.
#[tauri::command(async, rename_all = "snake_case")]
fn open_link(url: String) -> Reply<()> {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err(format!("Not a web link: {url}"));
    }
    let mut child = std::process::Command::new("xdg-open")
        .arg(&url)
        .spawn()
        .map_err(|e| format!("starting xdg-open: {e}"))?;
    let _ = child.wait();
    Ok(())
}
