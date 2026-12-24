//! The popup and its content: Win32 windows and Direct2D/DirectWrite paint output.

pub mod analysis_overlay;
pub mod anki_editor;
pub mod console;
pub mod editor;
pub mod media;
pub mod log_window;
pub mod overlay;
pub mod placement;
pub mod render;
pub mod search_window;
mod search_popup;
pub mod static_overlay;
pub mod tray;
pub mod window;

/// Replaces the default Japanese font for Chinese text.
fn font_for<'a>(font: &'a str, language: &str) -> &'a str {
    let default = chibipop::config::Platform::Windows.default_font();
    if !chibipop::config::is_chinese(language) || !font.eq_ignore_ascii_case(default) {
        return font;
    }
    let tag = language.to_ascii_lowercase();
    if ["hant", "tw", "hk", "mo"].iter().any(|part| tag.split('-').any(|p| p == *part)) {
        "Microsoft JhengHei UI"
    } else {
        "Microsoft YaHei UI"
    }
}

// `theme` and the popup `layout` are core vocabulary
// (ARCHITECTURE.md#workspace-and-seams). Re-export them so these modules
// keep the `crate::ui::…` paths after the workspace split.
// `css` styles that vocabulary, so keep it beside them.
pub use chibipop::ui::{css, layout, theme};
