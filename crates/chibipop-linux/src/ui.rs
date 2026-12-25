//! `chibipop-ui`: the settings and search windows, drawn by the shared Svelte UI.
//!
//! A separate program, so the daemon never links WebKitGTK.

#![warn(unsafe_op_in_unsafe_fn)]
#![allow(dead_code)]

#[cfg(target_os = "linux")]
mod control;
#[cfg(target_os = "linux")]
mod lock;
#[cfg(target_os = "linux")]
mod paths;
#[cfg(target_os = "linux")]
mod portal_request;
#[cfg(target_os = "linux")]
mod search_session;
#[cfg(target_os = "linux")]
mod settings {
    pub mod apply;
    pub mod autostart;
    pub mod rebuild;
    pub mod snippets;
}
#[cfg(target_os = "linux")]
mod shortcuts;
#[cfg(target_os = "linux")]
#[path = "ui/commands.rs"]
mod commands;
#[cfg(target_os = "linux")]
#[path = "ui/diagnostics.rs"]
mod diagnostics;
#[cfg(target_os = "linux")]
#[path = "ui/search.rs"]
mod search;

/// `chibipop` starts this program. The flags are not a user interface.
#[cfg(target_os = "linux")]
#[derive(clap::Parser)]
struct Args {
    /// Exit at once. This proves that WebKitGTK loads.
    #[arg(long)]
    check: bool,
    #[arg(long)]
    config: Option<std::path::PathBuf>,
    /// Open a search window instead of the settings.
    #[arg(long, value_parser = ["dictionary", "sentence"])]
    search: Option<String>,
    #[arg(long, allow_hyphen_values = true)]
    text: Option<String>,
    #[arg(long)]
    read_stdin: bool,
    #[arg(long)]
    data_dir: Option<std::path::PathBuf>,
    #[arg(long)]
    profile_catalog: Option<std::path::PathBuf>,
    #[arg(long)]
    profile_id: Option<String>,
}

#[cfg(target_os = "linux")]
fn start(args: Args) -> anyhow::Result<()> {
    let mut paths = paths::resolve(&paths::Env::from_process(), args.config);
    if let Some(data_dir) = args.data_dir {
        paths.data_dir = data_dir;
    }
    let Some(mode) = args.search else {
        return commands::run(paths, None);
    };
    let text = if args.read_stdin {
        Some(search_session::read_search_stdin(std::io::stdin().lock())?)
    } else {
        args.text
    };
    let mode = match mode.as_str() {
        "sentence" => chibipop::search::SearchMode::Sentence,
        _ => chibipop::search::SearchMode::Dictionary,
    };
    let launch = search::Launch {
        mode,
        text,
        catalog: args.profile_catalog,
        profile_id: args.profile_id,
    };
    match search::open(&paths, launch)? {
        Some(session) => commands::run(paths, Some(session)),
        None => Ok(()),
    }
}

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    let args = <Args as clap::Parser>::parse();
    if args.check {
        return std::process::ExitCode::SUCCESS;
    }
    match start(args) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("chibipop-ui: {e:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {}
