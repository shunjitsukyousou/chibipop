//! The recommended Dictionary catalogue and its checked download.
//!
//! The catalogue, the final-URL rule, and the archive checks follow Hachidori
//! (<https://github.com/bee-san/hachidori>, GPL-3.0-or-later):
//! `extension/recommended-dictionaries.js` and
//! `extension/managed-dictionary-source.js`.
//!
//! A download starts only when the user asks for it
//! (ARCHITECTURE.md#dictionary-and-lookup).

use crate::dict::archive::read_index;
use crate::library::{roles_of, Role};
use anyhow::{bail, Context, Result};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use ureq::http::Uri;
use ureq::{Agent, ResponseExt};

const USER_AGENT: &str = concat!("chibipop/", env!("CARGO_PKG_VERSION"));
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(60);
const BODY_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
const ASSET_HOST: &str = "release-assets.githubusercontent.com";

/// The archive title that a source must declare.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Title {
    Exact(&'static str),
    /// The name, then a ` [YYYY-MM-DD]` release date.
    Dated(&'static str),
}

/// A GitHub repository. Asset hosts name it by `id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Repository {
    pub name: &'static str,
    pub id: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Source {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub publisher_url: &'static str,
    pub download_url: &'static str,
    pub index_url: &'static str,
    pub archive_name: &'static str,
    pub repository: Option<Repository>,
    pub role: Role,
    pub title: Title,
    pub chinese: bool,
}

pub const SOURCES: [Source; 6] = [
    Source {
        id: "jitendex",
        name: "Jitendex",
        description: "Japanese to English words",
        publisher_url: "https://jitendex.org/",
        download_url: "https://github.com/stephenmk/stephenmk.github.io/releases/latest/download/jitendex-yomitan.zip",
        index_url: "https://jitendex.org/static/yomitan.json",
        archive_name: "jitendex-yomitan.zip",
        repository: Some(Repository { name: "stephenmk/stephenmk.github.io", id: "744330420" }),
        role: Role::Terms,
        title: Title::Dated("Jitendex.org"),
        chinese: false,
    },
    Source {
        id: "jmnedict",
        name: "JMnedict for Yomitan",
        description: "Japanese proper names",
        publisher_url: "https://github.com/yomidevs/jmdict-yomitan",
        download_url: "https://github.com/yomidevs/jmdict-yomitan/releases/latest/download/JMnedict.zip",
        index_url: "https://github.com/yomidevs/jmdict-yomitan/releases/latest/download/JMnedict.json",
        archive_name: "JMnedict.zip",
        repository: Some(Repository { name: "yomidevs/jmdict-yomitan", id: "696075636" }),
        role: Role::Terms,
        title: Title::Dated("JMnedict"),
        chinese: false,
    },
    Source {
        id: "bees-ultimate-kanji-dictionary",
        name: "Bee's Ultimate Kanji Dictionary",
        description: "Single-kanji definitions",
        publisher_url: "https://github.com/bee-san/bees-ultimate-kanji-dictionary",
        download_url: "https://github.com/bee-san/bees-ultimate-kanji-dictionary/releases/latest/download/bees-ultimate-kanji-dictionary.zip",
        index_url: "https://raw.githubusercontent.com/bee-san/bees-ultimate-kanji-dictionary/main/dist/index.json",
        archive_name: "bees-ultimate-kanji-dictionary.zip",
        repository: Some(Repository { name: "bee-san/bees-ultimate-kanji-dictionary", id: "1335822804" }),
        role: Role::Terms,
        title: Title::Exact("Bee's Ultimate Kanji Dictionary"),
        chinese: false,
    },
    Source {
        id: "jiten",
        name: "Jiten Frequency Dictionary",
        description: "Word frequency ranks",
        publisher_url: "https://jiten.moe/frequency-dictionaries",
        download_url: "https://api.jiten.moe/api/frequency-list/download?downloadType=yomitan",
        index_url: "https://api.jiten.moe/api/frequency-list/index",
        archive_name: "jiten-frequency.zip",
        repository: None,
        role: Role::Frequency,
        title: Title::Exact("Jiten"),
        chinese: false,
    },
    Source {
        id: "bees-ultimate-grammar-dictionary",
        name: "Bee's Ultimate Grammar Dictionary",
        description: "Japanese grammar points",
        publisher_url: "https://github.com/bee-san/bees-ultimate-grammar-dictionary",
        download_url: "https://github.com/bee-san/bees-ultimate-grammar-dictionary/releases/latest/download/bees-ultimate-grammar-dictionary.zip",
        index_url: "https://raw.githubusercontent.com/bee-san/bees-ultimate-grammar-dictionary/main/dist/index.json",
        archive_name: "bees-ultimate-grammar-dictionary.zip",
        repository: Some(Repository { name: "bee-san/bees-ultimate-grammar-dictionary", id: "1363159785" }),
        role: Role::Terms,
        title: Title::Exact("Bee's Ultimate Grammar Dictionary"),
        chinese: false,
    },
    Source {
        id: "cc-cedict",
        name: "CC-CEDICT for Yomitan",
        description: "Chinese to English words",
        publisher_url: "https://github.com/MarvNC/cc-cedict-yomitan",
        download_url: "https://github.com/MarvNC/cc-cedict-yomitan/releases/latest/download/CC-CEDICT.zip",
        index_url: "https://github.com/MarvNC/cc-cedict-yomitan/releases/latest/download/term_index.json",
        archive_name: "CC-CEDICT.zip",
        repository: Some(Repository { name: "MarvNC/cc-cedict-yomitan", id: "733375075" }),
        role: Role::Terms,
        title: Title::Dated("CC-CEDICT"),
        chinese: true,
    },
];

/// Return the sources that `archives` supply, by their exact update index.
pub fn installed<'a>(archives: impl IntoIterator<Item = &'a Path>) -> Vec<&'static str> {
    let indexes: Vec<String> = archives
        .into_iter()
        .filter_map(|path| read_index(path).ok())
        .filter_map(|index| index["indexUrl"].as_str().map(str::to_string))
        .collect();
    SOURCES
        .iter()
        .filter(|source| indexes.iter().any(|url| url == source.index_url))
        .map(|source| source.id)
        .collect()
}

/// Build the HTTPS-only client for [`download`].
pub fn agent() -> Agent {
    Agent::config_builder()
        .https_only(true)
        .user_agent(USER_AGENT)
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_recv_response(Some(RESPONSE_TIMEOUT))
        .timeout_recv_body(Some(BODY_TIMEOUT))
        .build()
        .into()
}

/// Download one source into `dir` and check it.
///
/// `on_progress` receives the bytes read and the declared total. The archive
/// takes its final name only after every check passes.
pub fn download(
    agent: &Agent,
    source: &Source,
    dir: &Path,
    mut on_progress: impl FnMut(u64, Option<u64>),
) -> Result<PathBuf> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let part = dir.join(format!("{}.part", source.archive_name));
    let dest = dir.join(source.archive_name);
    let accept = |url: &Uri| final_url_matches(source, url);
    let result = fetch(agent, source.name, source.download_url, &part, accept, &mut on_progress)
        .and_then(|()| check_archive(source, &part))
        .and_then(|()| {
            std::fs::rename(&part, &dest)
                .with_context(|| format!("replacing {}", dest.display()))
        });
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result.map(|()| dest)
}

/// Stream `url` into `part` when `accept` allows the final URL.
pub(crate) fn fetch(
    agent: &Agent,
    name: &str,
    url: &str,
    part: &Path,
    accept: impl Fn(&Uri) -> bool,
    on_progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<()> {
    let resp = agent
        .get(url)
        .call()
        .with_context(|| format!("downloading {name}"))?;
    if !accept(resp.get_uri()) {
        bail!("{name} downloaded from an unexpected final URL");
    }
    let mut body = resp.into_body();
    let total = body.content_length();
    let mut reader = body.as_reader();
    let mut file = std::fs::File::create(part)
        .with_context(|| format!("creating {}", part.display()))?;
    let mut buffer = vec![0u8; 64 * 1024];
    let mut received = 0u64;
    let mut reported: Option<Instant> = None;
    loop {
        let read = reader
            .read(&mut buffer)
            .with_context(|| format!("downloading {name}"))?;
        if read == 0 {
            break;
        }
        file.write_all(&buffer[..read])
            .with_context(|| format!("writing {}", part.display()))?;
        received += read as u64;
        if reported.is_none_or(|at| at.elapsed() >= PROGRESS_INTERVAL) {
            reported = Some(Instant::now());
            on_progress(received, total);
        }
    }
    on_progress(received, total);
    Ok(())
}

/// Return true when redirects ended at the source's own archive.
fn final_url_matches(source: &Source, url: &Uri) -> bool {
    let https = url.scheme_str() == Some("https");
    let plain_host = url.authority().is_some_and(|a| a.as_str() == a.host());
    if !https || !plain_host {
        return false;
    }
    if source.download_url.parse::<Uri>().is_ok_and(|declared| declared == *url) {
        return true;
    }
    let Some(repository) = source.repository else {
        return false;
    };
    let host = url.host().unwrap_or_default();
    if host.eq_ignore_ascii_case("github.com") {
        return url
            .path()
            .strip_prefix(&format!("/{}/releases/download/", repository.name))
            .and_then(|rest| rest.split_once('/'))
            .is_some_and(|(_, asset)| decode(asset) == source.archive_name);
    }
    host.eq_ignore_ascii_case(ASSET_HOST)
        && url
            .path()
            .starts_with(&format!("/github-production-release-asset/{}/", repository.id))
        && attachment_name(url.query().unwrap_or_default()).as_deref() == Some(source.archive_name)
}

/// Read the file name that a signed asset URL declares.
fn attachment_name(query: &str) -> Option<String> {
    let value = |name: &str| {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(key, _)| *key == name)
            .map(|(_, value)| decode(&value.replace('+', " ")))
    };
    let disposition = value("response-content-disposition").or_else(|| value("rscd"))?;
    disposition.split(';').find_map(|part| {
        let (key, name) = part.trim().split_once('=')?;
        key.eq_ignore_ascii_case("filename").then(|| name.trim_matches('"').to_string())
    })
}

/// Decode the percent escapes in one URL component.
fn decode(text: &str) -> String {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.as_bytes();
    while let Some((&byte, rest)) = bytes.split_first() {
        let hex = rest.get(..2).and_then(|pair| std::str::from_utf8(pair).ok());
        match hex.and_then(|pair| u8::from_str_radix(pair, 16).ok()) {
            Some(value) if byte == b'%' => {
                out.push(value);
                bytes = &rest[2..];
            }
            _ => {
                out.push(byte);
                bytes = rest;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Compare the archive with the title, index, revision, and role of `source`.
fn check_archive(source: &Source, archive: &Path) -> Result<()> {
    let index = read_index(archive)
        .with_context(|| format!("{} is not a readable dictionary archive", source.name))?;
    if !title_matches(source.title, index["title"].as_str().unwrap_or_default()) {
        bail!("{} archive did not match its expected title", source.name);
    }
    if index["indexUrl"].as_str() != Some(source.index_url) {
        bail!("{} archive did not match its expected update source", source.name);
    }
    if index["revision"].as_str().unwrap_or_default().is_empty() {
        bail!("{} archive did not declare a revision", source.name);
    }
    if !roles_of(archive).has(source.role) {
        bail!("{} archive did not contain its expected data", source.name);
    }
    Ok(())
}

fn title_matches(expected: Title, title: &str) -> bool {
    match expected {
        Title::Exact(name) => title == name,
        Title::Dated(name) => title
            .strip_prefix(name)
            .and_then(|rest| rest.strip_prefix(" ["))
            .and_then(|rest| rest.strip_suffix(']'))
            .is_some_and(is_date),
    }
}

fn is_date(text: &str) -> bool {
    text.len() == 10
        && text.bytes().enumerate().all(|(i, byte)| match i {
            4 | 7 => byte == b'-',
            _ => byte.is_ascii_digit(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(source: &Source, url: &str) -> bool {
        final_url_matches(source, &url.parse().unwrap())
    }

    #[test]
    fn a_download_must_end_at_its_own_release_asset() {
        let [jitendex, jmnedict, _, jiten, ..] = &SOURCES;
        let asset = "https://release-assets.githubusercontent.com/github-production-release-asset/744330420/d4b3?sp=r&rscd=attachment%3B+filename%3Djitendex-yomitan.zip&sig=x";
        assert!(matches(jitendex, asset));
        assert!(matches(jitendex, "https://github.com/stephenmk/stephenmk.github.io/releases/download/2026.11.23.0/jitendex-yomitan.zip"));
        assert!(matches(jiten, jiten.download_url));

        assert!(!matches(jmnedict, asset));
        assert!(!matches(jitendex, &asset.replace("jitendex-yomitan.zip", "other.zip")));
        assert!(!matches(jitendex, &asset.replace("https:", "http:")));
        assert!(!matches(jitendex, &asset.replace("githubusercontent.com", "githubusercontent.com.example")));
        assert!(!matches(jitendex, &asset.replace("https://", "https://user@")));
        assert!(!matches(jitendex, "https://github.com/someone/else/releases/download/1/jitendex-yomitan.zip"));
        assert!(!matches(jiten, "https://api.jiten.moe/other"));
    }

    #[test]
    fn an_archive_must_carry_the_identity_of_its_source() {
        let dir = std::env::temp_dir().join(format!("chibipop-recommended-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let archive = dir.join("jitendex-yomitan.zip");
        let source = &SOURCES[0];
        let write = |title: &str, index_url: &str, revision: &str, bank: &str| {
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
            let options = zip::write::SimpleFileOptions::default();
            zip.start_file("index.json", options).unwrap();
            let index = serde_json::json!({
                "title": title, "format": 3, "indexUrl": index_url, "revision": revision,
            });
            zip.write_all(index.to_string().as_bytes()).unwrap();
            zip.start_file(bank, options).unwrap();
            zip.write_all(b"[]").unwrap();
            zip.finish().unwrap();
            check_archive(source, &archive).is_ok()
        };
        let title = "Jitendex.org [2026-11-23]";
        assert!(write(title, source.index_url, "1", "term_bank_1.json"));
        assert_eq!(installed([archive.as_path()]), ["jitendex"]);

        assert!(!write("Jitendex.org", source.index_url, "1", "term_bank_1.json"));
        assert!(!write("Jitendex.org [2026-11-2x]", source.index_url, "1", "term_bank_1.json"));
        assert!(!write(title, "https://example.com/index.json", "1", "term_bank_1.json"));
        assert!(!write(title, source.index_url, "", "term_bank_1.json"));
        assert!(!write(title, source.index_url, "1", "term_meta_bank_1.json"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
