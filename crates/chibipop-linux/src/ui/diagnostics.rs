//! CPU and memory of the chibipop processes, read from `/proc`.

use serde::Serialize;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

#[derive(Debug, Clone, Serialize)]
pub struct ProcessDto {
    pid: u32,
    name: String,
    role: String,
    cpu_percent: f64,
    ram_mb: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiagnosticsDto {
    cpu_percent: f64,
    ram_mb: f64,
    gpu_percent: Option<f64>,
    gpu_mem_mb: Option<f64>,
    process_count: usize,
    processes: Vec<ProcessDto>,
}

static LAST: Mutex<Option<(Instant, HashMap<u32, u64>)>> = Mutex::new(None);

/// Returns the command line of a chibipop process of this user.
fn command_line(pid: u32) -> Option<Vec<String>> {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let words: Vec<String> = raw
        .split(|b| *b == 0)
        .filter(|w| !w.is_empty())
        .map(|w| String::from_utf8_lossy(w).into_owned())
        .collect();
    let name = words.first()?.rsplit('/').next()?;
    matches!(name, "chibipop" | "chibipop-ui").then_some(words)
}

fn role(words: &[String]) -> &'static str {
    if words[0].ends_with("chibipop-ui") {
        return "Settings";
    }
    match words.get(1).map(String::as_str) {
        None | Some("run") => "Daemon",
        Some("search" | "sentence-search") => "Search",
        Some("settings") => "Settings",
        Some(_) => "Worker",
    }
}

/// Returns the used CPU ticks and the resident memory in MiB.
fn usage(pid: u32) -> Option<(u64, f64)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The name field can hold spaces, so count from its closing bracket.
    let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    let ticks = fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?;
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let kib = status
        .lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))
        .and_then(|v| v.split_whitespace().next())
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(0.0);
    Some((ticks, kib / 1024.0))
}

pub fn collect() -> DiagnosticsDto {
    // USER_HZ is 100 on every Linux target that chibipop ships for.
    const TICKS_PER_SECOND: f64 = 100.0;
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZero::get) as f64;
    let now = Instant::now();
    let mut last = LAST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut ticks_now = HashMap::new();
    let mut processes = Vec::new();
    let pids = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    for pid in pids.filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok()) {
        let Some(words) = command_line(pid) else { continue };
        let Some((ticks, ram_mb)) = usage(pid) else { continue };
        let cpu_percent = last
            .as_ref()
            .and_then(|(at, old)| {
                let elapsed = now.duration_since(*at).as_secs_f64();
                let used = ticks.saturating_sub(*old.get(&pid)?) as f64 / TICKS_PER_SECOND;
                (elapsed > 0.0).then(|| (used / elapsed / cores * 100.0).clamp(0.0, 100.0))
            })
            .unwrap_or(0.0);
        ticks_now.insert(pid, ticks);
        let name = words[0].rsplit('/').next().unwrap_or("chibipop").to_string();
        processes.push(ProcessDto { pid, name, role: role(&words).into(), cpu_percent, ram_mb });
    }
    *last = Some((now, ticks_now));
    processes.sort_by(|a, b| b.ram_mb.total_cmp(&a.ram_mb));
    DiagnosticsDto {
        cpu_percent: processes.iter().map(|p| p.cpu_percent).sum(),
        ram_mb: processes.iter().map(|p| p.ram_mb).sum(),
        gpu_percent: None,
        gpu_mem_mb: None,
        process_count: processes.len(),
        processes,
    }
}
