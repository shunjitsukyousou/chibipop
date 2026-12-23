//! The checked download of the LunaHook files.
//!
//! LunaTranslator publishes these files in its release archive. A download
//! starts only when the user asks for it.

use crate::dict::build::hash_file;
use anyhow::{bail, Context, Result};
use std::fs::File;
use std::path::Path;
use ureq::Agent;

const NAME: &str = "LunaTranslator";
/// The host calls match the LunaHost interface of this release.
const URL: &str = "https://github.com/HIllya51/LunaTranslator/releases/download/v12.1.4.11/LunaTranslator_x64.zip";
const SHA256: &str = "732d5c6a667cccdca0fe39e63591879ae5c9afbf988eee6b127632ed9d037402";
/// The folder in the archive that holds the files.
const FOLDER: &str = "LunaTranslator_x64/files/LunaHook/";

/// Download the pinned archive into `work` and put its hook files in `dest`.
///
/// `on_progress` receives the bytes read and the declared total.
pub fn install(
    agent: &Agent,
    work: &Path,
    dest: &Path,
    mut on_progress: impl FnMut(u64, Option<u64>),
) -> Result<()> {
    std::fs::create_dir_all(work).with_context(|| format!("creating {}", work.display()))?;
    let archive = work.join("LunaTranslator.zip.part");
    // The digest identifies the archive, so any final URL is safe.
    let result = crate::recommended::fetch(agent, NAME, URL, &archive, |_| true, &mut on_progress)
        .and_then(|()| unpack(&archive, SHA256, dest));
    let _ = std::fs::remove_file(&archive);
    result
}

/// Check the digest of `archive`, then copy its hook files into `dest`.
fn unpack(archive: &Path, sha256: &str, dest: &Path) -> Result<()> {
    if hash_file(archive)? != sha256 {
        bail!("The {NAME} download did not match its expected digest");
    }
    let mut zip = zip::ZipArchive::new(File::open(archive).context("opening the download")?)
        .context("reading the download")?;
    std::fs::create_dir_all(dest).with_context(|| format!("creating {}", dest.display()))?;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).context("reading the download")?;
        let Some(name) = entry.name().strip_prefix(FOLDER).map(str::to_string) else { continue };
        if name.is_empty() || name.contains(['/', '\\', ':']) {
            continue;
        }
        let path = dest.join(&name);
        let part = dest.join(format!("{name}.part"));
        let written = File::create(&part)
            .and_then(|mut file| std::io::copy(&mut entry, &mut file))
            .and_then(|_| std::fs::rename(&part, &path));
        if let Err(error) = written {
            let _ = std::fs::remove_file(&part);
            return Err(error).with_context(|| format!("writing {}", path.display()));
        }
    }
    Ok(())
}

// Only Windows offers this download.
#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn only_the_hook_files_of_the_expected_archive_are_installed() {
        let dir = std::env::temp_dir().join(format!("chibipop-hook-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let archive = dir.join("luna.zip");
        let mut zip = zip::ZipWriter::new(File::create(&archive).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        let nested = format!("{FOLDER}sub/other.dll");
        let hook = format!("{FOLDER}LunaHook32.dll");
        for name in ["LunaTranslator_x64/LunaTranslator.exe", &nested, &hook] {
            zip.start_file(name, options).unwrap();
            zip.write_all(name.as_bytes()).unwrap();
        }
        zip.finish().unwrap();

        let dest = dir.join("lunahook");
        assert!(unpack(&archive, SHA256, &dest).is_err());
        assert!(!dest.exists());

        unpack(&archive, &hash_file(&archive).unwrap(), &dest).unwrap();
        let names: Vec<_> = std::fs::read_dir(&dest).unwrap()
            .map(|entry| entry.unwrap().file_name()).collect();
        assert_eq!(names, ["LunaHook32.dll"]);
        assert_eq!(std::fs::read(dest.join("LunaHook32.dll")).unwrap(), hook.as_bytes());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
