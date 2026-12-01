//! Downloads only native Rust release assets, never the legacy Go archives.
use anyhow::{Context, Result, bail, ensure};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

const API: &str = "https://api.github.com/repos/peterkure3/wmux/releases";
const MAX_ARCHIVE: u64 = 128 * 1024 * 1024;
const MAX_BINARY: u64 = 128 * 1024 * 1024;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}
impl Release {
    fn version(&self) -> Result<Version> {
        let tag = self
            .tag_name
            .strip_prefix("rust-")
            .unwrap_or(&self.tag_name);
        Version::parse(tag.strip_prefix('v').unwrap_or(tag))
            .context("invalid native release version")
    }
    fn native(&self) -> bool {
        !self.draft && self.assets.iter().any(|a| a.name.starts_with("wmux-rust-"))
    }
    fn asset(&self, name: &str) -> Result<&Asset> {
        let matching: Vec<_> = self.assets.iter().filter(|a| a.name == name).collect();
        ensure!(
            matching.len() == 1,
            "release {} must contain exactly one {name}",
            self.tag_name
        );
        let asset = matching[0];
        let url = reqwest::Url::parse(&asset.browser_download_url)?;
        ensure!(
            url.scheme() == "https"
                && url.host_str() == Some("github.com")
                && url.username().is_empty()
                && url.password().is_none()
                && url.port().is_none()
                && url
                    .path()
                    .starts_with("/peterkure3/wmux/releases/download/"),
            "release asset is outside the WMUX GitHub repository"
        );
        Ok(asset)
    }
}
struct Platform {
    name: &'static str,
    extension: &'static str,
    binaries: [&'static str; 2],
}
fn platform() -> Result<Platform> {
    let name = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "windows-x86_64",
        ("linux", "x86_64") => "linux-x86_64",
        ("linux", "aarch64") => "linux-aarch64",
        (os, arch) => bail!("native GitHub updates do not support {os}/{arch}"),
    };
    Ok(Platform {
        name,
        extension: if cfg!(windows) { "zip" } else { "tar.gz" },
        binaries: super::names(),
    })
}
fn download(client: &reqwest::blocking::Client, url: &str, limit: u64) -> Result<Vec<u8>> {
    let response = client
        .get(url)
        .send()
        .context("cannot reach GitHub")?
        .error_for_status()?;
    if let Some(size) = response.content_length() {
        ensure!(size <= limit, "GitHub response exceeds the download limit");
    }
    let mut bytes = Vec::new();
    response.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= limit,
        "GitHub response exceeds the download limit"
    );
    Ok(bytes)
}
fn latest(releases: Vec<Release>) -> Result<Option<Release>> {
    let mut best: Option<(Version, Release)> = None;
    for release in releases.into_iter().filter(Release::native) {
        let version = release.version()?;
        if best.as_ref().is_none_or(|(old, _)| version > *old) {
            best = Some((version, release));
        }
    }
    Ok(best.map(|(_, release)| release))
}
fn resolve(
    tag: Option<&str>,
    get: &mut impl FnMut(&str, u64) -> Result<Vec<u8>>,
) -> Result<Release> {
    if let Some(tag) = tag.filter(|tag| *tag != "latest") {
        let mut url = reqwest::Url::parse(&format!("{API}/tags/"))?;
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("invalid release URL"))?
            .pop_if_empty()
            .push(tag);
        let release: Release = serde_json::from_slice(&get(url.as_str(), 4 * 1024 * 1024)?)?;
        ensure!(
            release.native(),
            "{} is not a published native Rust release",
            release.tag_name
        );
        return Ok(release);
    }
    for page in 1..=10 {
        let releases: Vec<Release> = serde_json::from_slice(&get(
            &format!("{API}?per_page=100&page={page}"),
            8 * 1024 * 1024,
        )?)?;
        if releases.is_empty() {
            break;
        }
        if let Some(release) = latest(releases)? {
            return Ok(release);
        }
    }
    bail!("no native Rust release has been published on GitHub; no binaries were changed")
}
fn verify(archive: &[u8], checksum: &[u8], name: &str) -> Result<()> {
    let text = std::str::from_utf8(checksum)?
        .split_whitespace()
        .collect::<Vec<_>>();
    ensure!(
        text.len() == 2
            && text[1].trim_start_matches('*') == name
            && text[0].len() == 64
            && text[0].bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid SHA-256 checksum file"
    );
    let actual = format!("{:x}", Sha256::digest(archive));
    ensure!(
        actual.eq_ignore_ascii_case(text[0]),
        "GitHub archive SHA-256 mismatch; no binaries were changed"
    );
    Ok(())
}
fn write_binary(mut input: impl Read, size: u64, dest: &Path) -> Result<()> {
    ensure!(
        size > 0 && size <= MAX_BINARY,
        "invalid release binary size"
    );
    let mut bytes = Vec::new();
    input
        .by_ref()
        .take(MAX_BINARY + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 == size, "release binary size mismatch");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dest)?;
    file.write_all(&bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}
fn extract(archive: &[u8], platform: &Platform, directory: &Path) -> Result<()> {
    fs::create_dir(directory)?;
    if platform.extension == "zip" {
        let mut zip = zip::ZipArchive::new(Cursor::new(archive))?;
        for index in 0..zip.len() {
            let entry = zip.by_index(index)?;
            if let Some(name) = platform.binaries.iter().find(|name| **name == entry.name()) {
                ensure!(
                    !entry.is_dir()
                        && entry
                            .unix_mode()
                            .is_none_or(|mode| matches!(mode & 0o170000, 0 | 0o100000)),
                    "release binary is not a regular file"
                );
                let size = entry.size();
                write_binary(entry, size, &directory.join(name))?;
            }
        }
    } else {
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(Cursor::new(archive)));
        let mut total = 0u64;
        for entry in tar.entries()? {
            let entry = entry?;
            total = total
                .checked_add(entry.size())
                .context("invalid archive size")?;
            ensure!(
                total <= MAX_BINARY * 2 + 1024 * 1024,
                "unpacked release exceeds the size limit"
            );
            if let Some(name) = platform.binaries.iter().find(|name| {
                entry
                    .path()
                    .is_ok_and(|path| path.as_ref() == Path::new(name))
            }) {
                ensure!(
                    entry.header().entry_type().is_file(),
                    "release binary is not a regular file"
                );
                let size = entry.size();
                write_binary(entry, size, &directory.join(name))?;
            }
        }
    }
    for name in platform.binaries {
        ensure!(
            directory.join(name).is_file(),
            "GitHub archive is missing {name}"
        );
    }
    Ok(())
}
pub(super) fn fetch(tag: Option<&str>, directory: &Path) -> Result<Option<(PathBuf, String)>> {
    let platform = platform()?;
    let client = reqwest::blocking::Client::builder()
        .https_only(true)
        .user_agent(concat!("wmux/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(180))
        .build()?;
    fetch_with(
        tag,
        directory,
        &platform,
        Version::parse(env!("CARGO_PKG_VERSION"))?,
        |url, limit| download(&client, url, limit),
    )
}
fn fetch_with(
    tag: Option<&str>,
    directory: &Path,
    platform: &Platform,
    current: Version,
    mut get: impl FnMut(&str, u64) -> Result<Vec<u8>>,
) -> Result<Option<(PathBuf, String)>> {
    let release = resolve(tag, &mut get)?;
    let version = release.version()?;
    ensure!(
        version >= current,
        "GitHub version {version} is older than installed {current}; refusing to downgrade"
    );
    if version == current {
        println!(
            "Already up to date (wmux {version}, GitHub {}).",
            release.tag_name
        );
        return Ok(None);
    }
    let name = format!(
        "wmux-rust-{version}-{}.{}",
        platform.name, platform.extension
    );
    let archive = release.asset(&name)?;
    let checksum = release.asset(&format!("{name}.sha256"))?;
    eprintln!(
        "wmux update: downloading {} for {} from GitHub Releases",
        release.tag_name, platform.name
    );
    let checksum = get(&checksum.browser_download_url, 4096)?;
    let bytes = get(&archive.browser_download_url, MAX_ARCHIVE)?;
    verify(&bytes, &checksum, &name)?;
    extract(&bytes, platform, directory)?;
    Ok(Some((directory.to_owned(), version.to_string())))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn metadata(tag: &str, name: &str) -> Release {
        Release {
            tag_name: tag.into(),
            draft: false,
            assets: vec![Asset {
                name: name.into(),
                browser_download_url: format!(
                    "https://github.com/peterkure3/wmux/releases/download/{tag}/{name}"
                ),
            }],
        }
    }
    #[test]
    fn github_download_verifies_and_extracts_without_using_local_source() {
        use zip::write::SimpleFileOptions;
        let scratch = super::super::Scratch::new(&std::env::temp_dir()).unwrap();
        let directory = scratch.0.join("download");
        let platform = Platform {
            name: "windows-x86_64",
            extension: "zip",
            binaries: ["wmux.exe", "wmuxd.exe"],
        };
        let name = "wmux-rust-0.3.2-windows-x86_64.zip";
        let archive_url =
            format!("https://github.com/peterkure3/wmux/releases/download/rust-v0.3.2/{name}");
        let checksum_url = format!("{archive_url}.sha256");
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for name in platform.binaries {
            writer
                .start_file(name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(b"binary").unwrap();
        }
        let archive = writer.finish().unwrap().into_inner();
        let checksum = format!("{:x}  {name}\n", Sha256::digest(&archive)).into_bytes();
        let metadata = serde_json::to_vec(&serde_json::json!([{
            "tag_name":"rust-v0.3.2", "assets":[
                {"name":name,"browser_download_url":archive_url},
                {"name":format!("{name}.sha256"),"browser_download_url":checksum_url}]
        }]))
        .unwrap();
        let mut requests = Vec::new();
        let fetched = fetch_with(
            None,
            &directory,
            &platform,
            Version::new(0, 3, 1),
            |url, _| {
                requests.push(url.to_owned());
                Ok(if url == archive_url {
                    archive.clone()
                } else if url == checksum_url {
                    checksum.clone()
                } else {
                    assert!(url.starts_with(API));
                    metadata.clone()
                })
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(fetched.1, "0.3.2");
        assert_eq!(requests.len(), 3);
        for name in platform.binaries {
            assert_eq!(fs::read(directory.join(name)).unwrap(), b"binary");
        }
        assert!(
            fetch_with(
                None,
                &scratch.0.join("old"),
                &platform,
                Version::new(0, 4, 0),
                |_, _| Ok(metadata.clone())
            )
            .is_err()
        );
        assert!(
            fetch_with(
                None,
                &scratch.0.join("same"),
                &platform,
                Version::new(0, 3, 2),
                |_, _| Ok(metadata.clone())
            )
            .unwrap()
            .is_none()
        );
    }
    #[test]
    fn selects_native_versions_and_excludes_go_and_drafts() {
        let mut draft = metadata("rust-v99.0.0", "wmux-rust-99.0.0-windows-x86_64.zip");
        draft.draft = true;
        let selected = latest(vec![
            metadata("v99.0.0", "wmux_v99.0.0_windows-amd64.zip"),
            draft,
            metadata("rust-v0.3.2", "wmux-rust-0.3.2-windows-x86_64.zip"),
            metadata("rust-v0.3.10", "wmux-rust-0.3.10-windows-x86_64.zip"),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(selected.tag_name, "rust-v0.3.10");
        assert!(
            selected
                .asset("wmux-rust-0.3.10-windows-x86_64.zip")
                .is_ok()
        );
        assert!(
            latest(vec![metadata("v0.5.0", "wmux_v0.5.0_windows-amd64.zip")])
                .unwrap()
                .is_none()
        );
        let mut foreign = metadata("rust-v1.0.0", "wmux-rust-1.0.0-windows-x86_64.zip");
        foreign.assets[0].browser_download_url = "https://example.com/binary.zip".into();
        assert!(foreign.asset(&foreign.assets[0].name).is_err());
    }
    #[test]
    fn checksum_rejects_corruption_and_wrong_filenames() {
        let bytes = b"native binary archive";
        let checksum = format!("{:x}  native.zip\n", Sha256::digest(bytes));
        verify(bytes, checksum.as_bytes(), "native.zip").unwrap();
        assert!(verify(b"corrupt", checksum.as_bytes(), "native.zip").is_err());
        assert!(verify(bytes, checksum.as_bytes(), "other.zip").is_err());
        assert!(verify(bytes, b"malformed", "native.zip").is_err());
    }
    #[test]
    fn archives_extract_only_the_pair_and_reject_duplicate_or_link_binaries() {
        use zip::write::SimpleFileOptions;
        let scratch = super::super::Scratch::new(&std::env::temp_dir()).unwrap();
        let platform = Platform {
            name: "windows-x86_64",
            extension: "zip",
            binaries: ["wmux.exe", "wmuxd.exe"],
        };
        let make_zip = || {
            let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
            for name in ["wmux.exe", "wmuxd.exe", "../outside.exe"] {
                writer
                    .start_file(name, SimpleFileOptions::default())
                    .unwrap();
                writer.write_all(b"binary").unwrap();
            }
            writer.finish().unwrap().into_inner()
        };
        extract(&make_zip(), &platform, &scratch.0.join("zip")).unwrap();
        assert!(!scratch.0.join("outside.exe").exists());
        let mut tar = tar::Builder::new(Vec::new());
        for name in ["wmux", "wmuxd"] {
            let mut header = tar::Header::new_gnu();
            header.set_size(6);
            header.set_mode(0o755);
            header.set_cksum();
            tar.append_data(&mut header, name, &b"binary"[..]).unwrap();
        }
        let bytes = tar.into_inner().unwrap();
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gzip.write_all(&bytes).unwrap();
        let bytes = gzip.finish().unwrap();
        let platform = Platform {
            name: "linux-x86_64",
            extension: "tar.gz",
            binaries: ["wmux", "wmuxd"],
        };
        extract(&bytes, &platform, &scratch.0.join("tar")).unwrap();
        let mut duplicate = tar::Builder::new(Vec::new());
        for _ in 0..2 {
            let mut header = tar::Header::new_gnu();
            header.set_size(6);
            header.set_mode(0o755);
            header.set_cksum();
            duplicate
                .append_data(&mut header, "wmux", &b"binary"[..])
                .unwrap();
        }
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gzip.write_all(&duplicate.into_inner().unwrap()).unwrap();
        assert!(
            extract(
                &gzip.finish().unwrap(),
                &platform,
                &scratch.0.join("duplicate")
            )
            .is_err()
        );
        let mut tar = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o755);
        header.set_cksum();
        tar.append_link(&mut header, "wmux", "../outside").unwrap();
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gzip.write_all(&tar.into_inner().unwrap()).unwrap();
        assert!(extract(&gzip.finish().unwrap(), &platform, &scratch.0.join("link")).is_err());
    }
}
