//! Embeds the shared Svelte UI into `chibipop-ui`.

fn main() {
    #[cfg(all(target_os = "linux", feature = "shared-ui"))]
    {
        // A placeholder lets checks run before `pnpm build`.
        let dist = std::path::Path::new("../chibipop-windows/ui/dist");
        let index = dist.join("index.html");
        if !index.exists() {
            let _ = std::fs::create_dir_all(dist);
            let _ = std::fs::write(&index, "<!doctype html><title>chibipop</title>\n");
        }
        tauri_build::build();
    }
}
