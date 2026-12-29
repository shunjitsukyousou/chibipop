//! The state and draft types that the settings window exchanges with each bin.

use crate::anki;
use crate::config::{self, Bind, Config, FieldMapping, ProfileData, ResolvedConfig};
use crate::library::{Library, Role};
use crate::lookup::model::Dictionary;
use crate::lookup::sqlite::SqliteDictionary;
use crate::present::DictInfo;
use crate::recommended;
use crate::settings::{self, DictRow, SettingsForm};
use crate::ui::css;
use crate::ui::theme::Theme;
use crate::update::News;
use anyhow::{Context, Result};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const REPO_URL: &str = "https://github.com/stellarie/chibipop";

const FIELD_SOURCES: &[&str] = &[
    "expression",
    "reading",
    "glossary",
    "glossary_html",
    "main_definition",
    "main_definition_html",
    "furigana",
    "pitch_html",
    "pitch_positions",
    "pitch_categories",
    "frequency",
    "sentence",
    "screenshot",
    "audio",
];

/// Shared runtime status from the daemon.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeStatusDto {
    pub scanning: String,
    pub ocr_backend: String,
    pub anki_enabled: bool,
    pub fallback_notice: Option<String>,
}

impl Default for RuntimeStatusDto {
    fn default() -> Self {
        Self {
            scanning: "Standalone".to_string(),
            ocr_backend: "Built-in".to_string(),
            anki_enabled: false,
            fallback_notice: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileSummaryDto {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub parent: Option<String>,
    pub overridden_fields: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DictRowDto {
    pub name: String,
    pub enabled: bool,
    /// A disabled Dictionary of the other language.
    #[serde(default)]
    pub hidden: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StagedAddDto {
    pub source: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecommendedDto {
    pub id: String,
    pub name: String,
    pub description: String,
    pub url: String,
    pub installed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OcrLanguageDto {
    pub tag: String,
    pub label: String,
    pub available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginInfoDto {
    pub name: String,
    pub version: String,
    pub description: String,
    pub enabled: bool,
    pub is_text_provider: bool,
    pub meikiocr_ready: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetupWarningsDto {
    pub no_dictionaries: bool,
    pub ocr_language_unavailable: bool,
    pub anki_unmapped: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingsStateDto {
    /// `windows` or `linux`. The UI hides what the platform lacks.
    pub platform: String,
    pub mode: String,
    pub version: String,
    pub repo_url: String,
    pub initial_tab: Option<String>,
    /// True for a window that shows one search page and no settings.
    pub search_only: bool,
    pub profile_id: String,
    pub default_profile_id: String,
    pub profiles: Vec<ProfileSummaryDto>,
    pub cfg: ResolvedConfig,
    pub binds: Vec<Bind>,
    pub terms: Vec<DictRowDto>,
    pub frequency: Vec<DictRowDto>,
    pub pitch: Vec<DictRowDto>,
    pub staged_adds: Vec<StagedAddDto>,
    pub staged_removes: Vec<String>,
    pub recommended: Vec<RecommendedDto>,
    /// The visible terms list is the Chinese one.
    pub chinese_list: bool,
    pub unreadable: Vec<String>,
    pub library_empty: bool,
    pub db_exists: bool,
    pub stale_entries: Vec<String>,
    pub drift_notice: Option<String>,
    pub field_map: Vec<FieldMapping>,
    pub field_sources: Vec<String>,
    pub installed_fonts: Vec<String>,
    pub ocr_languages: Vec<OcrLanguageDto>,
    pub plugins: Vec<PluginInfoDto>,
    pub runtime_status: RuntimeStatusDto,
    pub logs: String,
    pub setup_warnings: SetupWarningsDto,
    #[serde(default)]
    pub pending_sentence: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DraftUpdateDto {
    pub cfg: ResolvedConfig,
    pub binds: Vec<Bind>,
    pub terms: Vec<DictRowDto>,
    pub frequency: Vec<DictRowDto>,
    pub pitch: Vec<DictRowDto>,
    pub field_map: Option<Vec<FieldMapping>>,
    pub background_on_close: Option<bool>,
    #[serde(default)]
    pub screenshot_reset_targets: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProfileActionDto {
    CreateFull { name: String },
    CreateDerived { name: String, parent: String },
    Duplicate { name: String },
    Rename { name: String },
    Delete { id: String },
    Select { id: String },
    SetDefault { id: String },
    ResetOverride { path: String },
}

/// Copies UI draft values into `SettingsForm`.
pub fn sync_draft(form: &mut SettingsForm, draft: DraftUpdateDto) {
    form.cfg = draft.cfg;
    form.catalog.binds = draft.binds;
    form.terms = draft
        .terms
        .into_iter()
        .map(|r| DictRow { name: r.name, enabled: r.enabled })
        .collect();
    form.frequency = draft
        .frequency
        .into_iter()
        .map(|r| DictRow { name: r.name, enabled: r.enabled })
        .collect();
    form.pitch = draft
        .pitch
        .into_iter()
        .map(|r| DictRow { name: r.name, enabled: r.enabled })
        .collect();
    form.field_map = draft.field_map;
    form.background_on_close = draft.background_on_close;
    form.screenshot_reset_targets = draft.screenshot_reset_targets;
}

/// The inputs of one [`build_state`] call.
pub struct View<'a> {
    pub mode: &'a str,
    pub initial_tab: Option<&'a str>,
    pub search_only: bool,
    pub form: &'a SettingsForm,
    pub dicts: &'a [DictInfo],
    pub dict_path: &'a Path,
    pub library_dir: &'a Path,
    pub installed_fonts: &'a [String],
    pub ocr_languages: &'a [OcrLanguageDto],
    pub plugins: Vec<PluginInfoDto>,
    pub runtime_status: &'a RuntimeStatusDto,
    pub logs: &'a str,
    pub pending_sentence: Option<&'a str>,
}

/// Builds the state that the settings window shows.
pub fn build_state(view: View<'_>) -> SettingsStateDto {
    let form = view.form;
    let profiles: Vec<ProfileSummaryDto> = form
        .catalog
        .profiles
        .iter()
        .map(|p| match &p.data {
            ProfileData::Full { .. } => ProfileSummaryDto {
                id: p.id.clone(),
                name: p.name.clone(),
                kind: "full".to_string(),
                parent: None,
                overridden_fields: Vec::new(),
            },
            ProfileData::Derived { parent, overrides } => ProfileSummaryDto {
                id: p.id.clone(),
                name: p.name.clone(),
                kind: "derived".to_string(),
                parent: Some(parent.clone()),
                overridden_fields: overrides.keys().cloned().collect(),
            },
        })
        .collect();

    let to_rows = |rows: &[DictRow]| -> Vec<DictRowDto> {
        rows.iter()
            .map(|r| DictRowDto { name: r.name.clone(), enabled: r.enabled, hidden: false })
            .collect()
    };
    let chinese_list = config::is_chinese(&form.dict_list_language);
    let languages = load_languages(view.dict_path);
    let mut terms = to_rows(&form.terms);
    for row in terms.iter_mut().filter(|row| !row.enabled) {
        row.hidden = match languages.get(&row.name) {
            Some(known) => known.is_some_and(|chinese| chinese != chinese_list),
            None => form.is_staged_add(&row.name)
                && form.cfg.dictionaries.per_language.iter().any(|(tag, names)| {
                    config::is_chinese(tag) != chinese_list && names.contains(&row.name)
                }),
        };
    }
    let staged_adds: Vec<StagedAddDto> = form
        .staged_adds
        .iter()
        .map(|a| StagedAddDto {
            source: a.source.to_string_lossy().into_owned(),
            name: a.name.clone(),
        })
        .collect();

    let db_exists = view.dict_path.is_file();
    let stale_entries = settings::stale_order_entries(&form.catalog, view.dicts);
    let sources = load_sources(view.dict_path);
    let library = Library::load(view.library_dir).ok();
    let drift_notice = library
        .as_ref()
        .and_then(|lib| clean_drift_notice(sources.as_deref(), lib));
    let installed = installed_recommended(view.library_dir, form, library.as_ref());
    let recommended = recommended::SOURCES
        .iter()
        .filter(|source| source.chinese == chinese_list)
        .map(|source| RecommendedDto {
            id: source.id.to_string(),
            name: source.name.to_string(),
            description: source.description.to_string(),
            url: source.publisher_url.to_string(),
            installed: installed.contains(&source.id),
        })
        .collect();

    let field_map = form
        .field_map
        .clone()
        .unwrap_or_else(|| form.cfg.anki.field_map.clone());

    let no_dictionaries = (form.library_empty && form.staged_adds.is_empty())
        || (!form.library_empty
            && if form.dict_list_language == form.cfg.ocr.language {
                form.terms.iter().all(|r| !r.enabled)
            } else {
                form.cfg.present_config().terms.is_empty()
            });
    let ocr_language_unavailable = form.cfg.ocr.engine == "builtin"
        && view
            .ocr_languages
            .iter()
            .find(|l| l.tag.eq_ignore_ascii_case(&form.cfg.ocr.language))
            .is_some_and(|l| !l.available);
    let anki_unmapped =
        form.cfg.anki.enabled && !anki::field_map_routes_expression(&field_map);

    SettingsStateDto {
        platform: std::env::consts::OS.to_string(),
        mode: view.mode.to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        repo_url: REPO_URL.to_string(),
        initial_tab: view.initial_tab.map(str::to_string),
        search_only: view.search_only,
        profile_id: form.profile_id.clone(),
        default_profile_id: form.catalog.default_profile.clone(),
        profiles,
        cfg: form.cfg.clone(),
        binds: form.catalog.binds.clone(),
        terms,
        frequency: to_rows(&form.frequency),
        pitch: to_rows(&form.pitch),
        staged_adds,
        staged_removes: form.staged_removes.clone(),
        recommended,
        chinese_list,
        unreadable: form.unreadable.clone(),
        library_empty: form.library_empty,
        db_exists,
        stale_entries,
        drift_notice,
        field_map,
        field_sources: FIELD_SOURCES.iter().map(|s| (*s).to_string()).collect(),
        installed_fonts: view.installed_fonts.to_vec(),
        ocr_languages: view.ocr_languages.to_vec(),
        plugins: view.plugins,
        runtime_status: view.runtime_status.clone(),
        logs: view.logs.to_string(),
        setup_warnings: SetupWarningsDto {
            no_dictionaries,
            ocr_language_unavailable,
            anki_unmapped,
        },
        pending_sentence: view.pending_sentence.map(str::to_string),
    }
}

/// Returns the recommended sources in the library or staged for it.
pub fn installed_recommended(
    library_dir: &Path,
    form: &SettingsForm,
    library: Option<&Library>,
) -> Vec<&'static str> {
    let archives: Vec<PathBuf> = library
        .into_iter()
        .flat_map(|lib| lib.entries.iter())
        .map(|entry| library_dir.join(&entry.file))
        .chain(form.staged_adds.iter().map(|add| add.source.clone()))
        .collect();
    recommended::installed(archives.iter().map(PathBuf::as_path))
}

/// Returns the style sheet of a preset theme.
pub fn default_popup_css(theme: &str) -> String {
    if let Some(preset) = crate::ui::theme::preset_theme_css(theme) {
        preset.to_string()
    } else if theme.eq_ignore_ascii_case("light") {
        css::to_css(&Theme::light())
    } else {
        css::to_css(&Theme::dark())
    }
}

/// Applies one Profile action to the form.
pub fn act_on_profile(
    form: &mut SettingsForm,
    action: ProfileActionDto,
    dicts: &[DictInfo],
) -> Result<()> {
    match action {
        ProfileActionDto::CreateFull { name } => {
            form.create_profile(name, None, dicts)?;
        }
        ProfileActionDto::CreateDerived { name, parent } => {
            form.create_profile(name, Some(&parent), dicts)?;
        }
        ProfileActionDto::Duplicate { name } => {
            form.duplicate_profile(name, dicts)?;
        }
        ProfileActionDto::Rename { name } => {
            form.rename_profile(name)?;
        }
        ProfileActionDto::Delete { id } => {
            form.delete_profile(&id, dicts)?;
        }
        ProfileActionDto::Select { id } => {
            form.select_profile(&id, dicts)?;
        }
        ProfileActionDto::SetDefault { id } => {
            form.set_default_profile(&id)?;
        }
        ProfileActionDto::ResetOverride { path } => {
            form.reset_profile_override(&path, dicts)?;
        }
    }
    Ok(())
}

/// Loads the installed dictionary metadata from `db_path` if it exists.
pub fn load_dict_infos(db_path: &Path) -> Vec<DictInfo> {
    if !db_path.is_file() {
        return Vec::new();
    }
    SqliteDictionary::open(db_path)
        .and_then(|dict| dict.dicts())
        .unwrap_or_default()
}

/// Reads whether each installed terms Dictionary is Chinese.
pub fn load_languages(db_path: &Path) -> BTreeMap<String, Option<bool>> {
    if !db_path.is_file() {
        return BTreeMap::new();
    }
    SqliteDictionary::open(db_path)
        .and_then(|dict| dict.chinese_dictionaries())
        .unwrap_or_default()
}

/// Reads the recorded `source_hashes` metadata string from `db_path`.
pub fn load_sources(db_path: &Path) -> Option<String> {
    if !db_path.is_file() {
        return None;
    }
    let conn = Connection::open(db_path).ok()?;
    conn.query_row("SELECT v FROM meta WHERE k = 'source_hashes'", [], |r| r.get(0))
        .ok()
}

/// Differences between library archives and the database source list.
#[derive(Debug, Default)]
pub struct Drift {
    pub unbuilt: Vec<String>,
    pub orphaned: Vec<String>,
}

/// Compares readable library archives against recorded `source_hashes`.
pub fn detect_drift(sources: Option<&str>, lib: &Library) -> Drift {
    let Some(raw) = sources else {
        return Drift::default();
    };
    let Ok(listed) = serde_json::from_str::<Vec<serde_json::Value>>(raw) else {
        return Drift::default();
    };
    let recorded: Vec<String> = listed
        .iter()
        .filter_map(|rec| rec["name"].as_str())
        .map(str::to_string)
        .collect();
    let built: Vec<String> = lib
        .entries
        .iter()
        .filter(|e| !e.roles.is_empty())
        .map(|e| e.file.clone())
        .collect();
    Drift {
        unbuilt: built.iter().filter(|n| !recorded.contains(n)).cloned().collect(),
        orphaned: recorded.iter().filter(|n| !built.contains(n)).cloned().collect(),
    }
}

/// Builds a concise drift notice without terminal commands.
pub fn clean_drift_notice(sources: Option<&str>, lib: &Library) -> Option<String> {
    if !lib.entries.iter().any(|e| e.roles.has(Role::Terms)) {
        return None;
    }
    let drift = detect_drift(sources, lib);
    let mut parts = Vec::new();
    if !drift.unbuilt.is_empty() {
        parts.push(format!("in library but not indexed: {}", drift.unbuilt.join(", ")));
    }
    if !drift.orphaned.is_empty() {
        parts.push(format!("indexed but removed from library: {}", drift.orphaned.join(", ")));
    }
    if parts.is_empty() {
        return None;
    }
    Some(format!(
        "Library and dictionary database are out of sync ({}). Click 'Repair & Sync' to rebuild automatically.",
        parts.join("; ")
    ))
}

/// Removes the database file and any SQLite WAL/SHM sidecars.
pub fn remove_db_files(db_path: &Path) {
    for suffix in ["", "-wal", "-shm"] {
        let mut os = db_path.as_os_str().to_os_string();
        os.push(suffix);
        let path = PathBuf::from(os);
        if path.is_file() {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// Clears all entries in `lib_dir` and removes DB files.
pub fn wipe_library_and_db(lib_dir: &Path, db_path: &Path) -> Result<()> {
    if lib_dir.is_dir() {
        for entry in std::fs::read_dir(lib_dir)
            .with_context(|| format!("reading {}", lib_dir.display()))?
        {
            let entry = entry.with_context(|| format!("reading {}", lib_dir.display()))?;
            let path = entry.path();
            if path.is_dir() {
                std::fs::remove_dir_all(&path)
                    .with_context(|| format!("removing {}", path.display()))?;
            } else {
                std::fs::remove_file(&path)
                    .with_context(|| format!("removing {}", path.display()))?;
            }
        }
    }
    remove_db_files(db_path);
    Ok(())
}

/// Removes every Dictionary order from the global lists and each Profile.
pub fn forget_dictionaries(cfg: &mut Config) {
    cfg.dictionaries.frequency.clear();
    cfg.dictionaries.frequency_disabled.clear();
    for profile in &mut cfg.profiles {
        match &mut profile.data {
            ProfileData::Full { settings } => {
                settings.dictionaries.terms.enabled.clear();
                settings.dictionaries.terms.disabled.clear();
                settings.dictionaries.pitch.enabled.clear();
                settings.dictionaries.pitch.disabled.clear();
                settings.dictionaries.per_language.clear();
            }
            ProfileData::Derived { overrides, .. } => {
                overrides.retain(|k, _| !k.starts_with("dictionaries."));
            }
        }
    }
}

/// Reports the state of one recommended download.
#[derive(Debug, Clone, Serialize)]
pub struct RecommendedProgressEvent {
    pub id: String,
    pub phase: &'static str,
    pub received: u64,
    pub total: Option<u64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RecommendedResultDto {
    pub paths: Vec<String>,
    pub failed: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StageAddResultDto {
    pub state: SettingsStateDto,
    /// File names of the archives that the form refused.
    pub refused: Vec<String>,
}

/// Stages each archive and returns the refused file names.
pub fn stage_archives(form: &mut SettingsForm, paths: &[String]) -> Vec<String> {
    let mut refused = Vec::new();
    for path in paths {
        let source = Path::new(path);
        if form.stage_add(source).is_none() {
            refused.push(source.file_name().map_or(path.clone(), |n| n.to_string_lossy().into_owned()));
        }
    }
    refused
}

#[derive(Debug, Clone, Serialize)]
pub struct AnkiDetectDto {
    pub reachable: bool,
    pub message: String,
    pub decks: Vec<String>,
    pub models: Vec<String>,
    pub fields: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateCheckDto {
    pub available: bool,
    pub current_version: String,
    pub tag: Option<String>,
    pub changelog: String,
    pub release_url: Option<String>,
    pub message: String,
}

/// Asks AnkiConnect for its decks, note types, and the fields of one type.
pub fn detect_anki(url: &str, model: &str) -> AnkiDetectDto {
    if !anki::check_connection(url) {
        return AnkiDetectDto {
            reachable: false,
            message: format!("Could not reach AnkiConnect at {url}."),
            decks: Vec::new(),
            models: Vec::new(),
            fields: Vec::new(),
        };
    }
    let decks = anki::deck_names(url).unwrap_or_default();
    let models = anki::model_names(url).unwrap_or_default();
    let target_model = if model.trim().is_empty() {
        models.first().cloned().unwrap_or_default()
    } else {
        model.to_string()
    };
    let fields = if target_model.is_empty() {
        Vec::new()
    } else {
        anki::model_field_names(url, &target_model).unwrap_or_default()
    };
    AnkiDetectDto {
        reachable: true,
        message: format!("Connected ({} decks, {} note types).", decks.len(), models.len()),
        decks,
        models,
        fields,
    }
}

/// Downloads the missing recommended archives of one list, one at a time.
///
/// A failure does not stop the others.
pub fn download_recommended(
    installed: &[&'static str],
    chinese_list: bool,
    dir: &Path,
    report: impl Fn(RecommendedProgressEvent),
) -> RecommendedResultDto {
    let missing: Vec<_> = recommended::SOURCES
        .iter()
        .filter(|source| source.chinese == chinese_list && !installed.contains(&source.id))
        .collect();
    let emit = |id: &str, phase, received, total, error| {
        report(RecommendedProgressEvent { id: id.to_string(), phase, received, total, error });
    };
    for source in &missing {
        emit(source.id, "waiting", 0, None, None);
    }
    let agent = recommended::agent();
    let mut result = RecommendedResultDto { paths: Vec::new(), failed: Vec::new() };
    for source in missing {
        emit(source.id, "downloading", 0, None, None);
        let downloaded = recommended::download(&agent, source, dir, |received, total| {
            emit(source.id, "downloading", received, total, None);
        });
        match downloaded {
            Ok(path) => {
                emit(source.id, "downloaded", 0, None, None);
                result.paths.push(path.to_string_lossy().into_owned());
            }
            Err(e) => {
                emit(source.id, "failed", 0, None, Some(format!("{e:#}")));
                result.failed.push(source.name.to_string());
            }
        }
    }
    result
}

impl UpdateCheckDto {
    /// Describes the news for a platform that does not update itself.
    pub fn from_news(current: &str, news: Option<News>) -> Self {
        let message = match &news {
            None => format!("Up to date (v{current})."),
            Some(news) if news.asset.is_some() => format!("Update {} is available.", news.tag),
            Some(news) => {
                format!("{} is available, but it has no download for this platform.", news.tag)
            }
        };
        UpdateCheckDto {
            available: news.is_some(),
            current_version: current.to_string(),
            tag: news.as_ref().map(|n| n.tag.clone()),
            changelog: news.as_ref().map(|n| n.body.clone()).unwrap_or_default(),
            release_url: news.and_then(|n| n.html_url),
            message,
        }
    }
}
