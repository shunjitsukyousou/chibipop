//! `chibipop-ui`: the settings window, drawn by the shared Svelte UI.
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
mod shortcuts;
#[cfg(target_os = "linux")]
mod settings {
        pub mod apply;
        pub mod autostart;
        pub mod rebuild;
        pub mod snippets;
}
#[cfg(target_os = "linux")]
#[path = "ui/commands.rs"]
mod commands;
#[cfg(target_os = "linux")]
#[path = "ui/diagnostics.rs"]
mod diagnostics;

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    // The daemon asks this first: it proves that WebKitGTK loads.
    if args.first().is_some_and(|a| a == "--check") {
        return std::process::ExitCode::SUCCESS;
    }
    let config = match args.as_slice() {
        [flag, path] if flag == "--config" => Some(path.into()),
        _ => None,
    };
    match commands::run(config) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("chibipop-ui: {e:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {}
