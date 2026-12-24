//! Manual, Studio-initiated update engine.
//!
//! This module is deliberately only used by `arem-app`. Startup, tab switches,
//! the tray and the resident runtime never call into it: a network request is
//! made only after the user clicks **Check for updates** in Studio.
//!
//! The engine uses WinHTTP directly (no new crates), follows redirects itself
//! so every hop can be checked against a small allowlist, caps every response,
//! and hashes the downloaded installer with BCrypt before launching it.

use std::cmp::Ordering;
use std::ffi::c_void;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::ptr;

use arem_core::UiLocale;
use serde::Deserialize;
use windows::Win32::Foundation::NTSTATUS;
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE,
    WINHTTP_FLAG_SECURE, WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_LOCATION, WINHTTP_QUERY_STATUS_CODE,
    WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts,
};
use windows::Win32::Security::Cryptography::{
    BCRYPT_HANDLE, BCRYPT_HASH_HANDLE, BCRYPT_OBJECT_LENGTH, BCRYPT_SHA256_ALG_HANDLE,
    BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash, BCryptGetProperty, BCryptHashData,
};
use windows::core::{PCWSTR, w};

pub const RELEASES_LATEST_URL: &str = "https://api.github.com/repos/xmtlzzz/Arem/releases/latest";
pub const RELEASES_PAGE_URL: &str = "https://github.com/xmtlzzz/Arem/releases";
pub const MAX_JSON_BYTES: u64 = 512 * 1024;
pub const MAX_SHA256_BYTES: u64 = 4 * 1024;
pub const MAX_INSTALLER_BYTES: u64 = 96 * 1024 * 1024;
pub const MAX_REDIRECTS: usize = 5;

const GITHUB_ACCEPT: &str = "application/vnd.github+json";
const USER_AGENT: &str = concat!("Arem/", env!("CARGO_PKG_VERSION"));
const HTTPS_PORT: u16 = 443;
const MAX_URL_BYTES: usize = 4096;
const PE_HEADER_LIMIT: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl Version {
    #[cfg(test)]
    pub const fn new(major: u64, minor: u64, patch: u64) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }

    /// Strict `MAJOR.MINOR.PATCH` parser. Leading zeroes and suffixes are
    /// rejected so a tag such as `v0.2.4-beta` is never treated as a release.
    pub fn parse(input: &str) -> Result<Self, UpdateError> {
        if input.is_empty()
            || input.trim() != input
            || !input.is_ascii()
            || input.contains(|c: char| !(c.is_ascii_digit() || c == '.'))
        {
            return Err(UpdateError::InvalidVersion(input.to_owned()));
        }
        let mut parts = input.split('.');
        let major = parse_version_part(parts.next(), input)?;
        let minor = parse_version_part(parts.next(), input)?;
        let patch = parse_version_part(parts.next(), input)?;
        if parts.next().is_some() {
            return Err(UpdateError::InvalidVersion(input.to_owned()));
        }
        Ok(Self {
            major,
            minor,
            patch,
        })
    }

    /// Release tags must be the exact `vMAJOR.MINOR.PATCH` form.
    pub fn parse_tag(tag: &str) -> Result<Self, UpdateError> {
        let raw = tag
            .strip_prefix('v')
            .ok_or_else(|| UpdateError::InvalidVersion(tag.to_owned()))?;
        Self::parse(raw)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

fn parse_version_part(part: Option<&str>, whole: &str) -> Result<u64, UpdateError> {
    let part = part.ok_or_else(|| UpdateError::InvalidVersion(whole.to_owned()))?;
    if part.is_empty()
        || !part.bytes().all(|byte| byte.is_ascii_digit())
        || (part.len() > 1 && part.starts_with('0'))
    {
        return Err(UpdateError::InvalidVersion(whole.to_owned()));
    }
    part.parse()
        .map_err(|_| UpdateError::InvalidVersion(whole.to_owned()))
}

pub fn current_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("CARGO_PKG_VERSION is a strict semver")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateCheck {
    UpToDate,
    Available(Box<AvailableUpdate>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AvailableUpdate {
    pub version: Version,
    pub summary: String,
    pub release_url: String,
    pub installer: Option<InstallerAsset>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallerAsset {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub checksum_name: String,
    pub checksum_url: String,
    pub api_digest: Option<[u8; 32]>,
}

#[derive(Clone, Debug)]
pub struct PreparedUpdate {
    pub version: Version,
    pub path: PathBuf,
    pub sha256: [u8; 32],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallMode {
    Installed,
    Portable,
}

#[derive(Debug)]
pub enum UpdateError {
    InvalidVersion(String),
    InvalidRelease(String),
    Network(String),
    HttpStatus(u16),
    UntrustedUrl(String),
    TooManyRedirects,
    ResponseTooLarge { what: &'static str, limit: u64 },
    InvalidChecksum(String),
    ChecksumMismatch { expected: String, actual: String },
    InvalidPeHeader(String),
    NoInstaller,
    InvalidSignature,
    Crypto(String),
    Io(String),
    Launch(String),
}

impl UpdateError {
    pub fn message(&self, locale: UiLocale) -> String {
        let zh = match self {
            Self::InvalidVersion(detail) => format!("版本号无效：{detail}"),
            Self::InvalidRelease(detail) => format!("GitHub Release 数据无效：{detail}"),
            Self::Network(detail) => format!("网络请求失败：{detail}"),
            Self::HttpStatus(code) => format!("服务器返回 HTTP {code}"),
            Self::UntrustedUrl(url) => {
                format!("拒绝访问不受信任的 HTTPS 地址：{url}")
            }
            Self::TooManyRedirects => "重定向次数超过上限，已停止更新。".to_owned(),
            Self::ResponseTooLarge { what, limit } => {
                format!("{what}超过 {limit} 字节上限，已停止更新。")
            }
            Self::InvalidChecksum(detail) => format!("SHA-256 校验文件无效：{detail}"),
            Self::ChecksumMismatch { expected, actual } => {
                format!("SHA-256 不匹配（期望 {expected}，实际 {actual}）。")
            }
            Self::InvalidPeHeader(detail) => format!("安装包 PE 头无效：{detail}"),
            Self::InvalidSignature => "更新签名缺失或与内置公钥不匹配，已停止安装。".to_owned(),
            Self::NoInstaller => "此版本未提供 Windows 安装包。".to_owned(),
            Self::Crypto(detail) => format!("SHA-256 校验失败：{detail}"),
            Self::Io(detail) => format!("文件操作失败：{detail}"),
            Self::Launch(detail) => format!("无法启动安装程序：{detail}"),
        };
        let en = match self {
            Self::InvalidVersion(detail) => format!("Invalid version: {detail}"),
            Self::InvalidRelease(detail) => format!("Invalid GitHub release data: {detail}"),
            Self::Network(detail) => format!("Network request failed: {detail}"),
            Self::HttpStatus(code) => format!("The server returned HTTP {code}"),
            Self::UntrustedUrl(url) => {
                format!("Refused an untrusted HTTPS URL: {url}")
            }
            Self::TooManyRedirects => "Too many redirects; the update was stopped.".to_owned(),
            Self::ResponseTooLarge { limit, .. } => {
                format!("The response exceeded the {limit}-byte limit; the update was stopped.")
            }
            Self::InvalidChecksum(detail) => format!("Invalid SHA-256 file: {detail}"),
            Self::ChecksumMismatch { expected, actual } => {
                format!("SHA-256 mismatch (expected {expected}, got {actual}).")
            }
            Self::InvalidPeHeader(detail) => format!("Invalid installer PE header: {detail}"),
            Self::InvalidSignature => {
                "Missing or invalid release signature. Installation stopped.".to_owned()
            }
            Self::NoInstaller => "This release does not provide a Windows installer.".to_owned(),
            Self::Crypto(detail) => format!("SHA-256 verification failed: {detail}"),
            Self::Io(detail) => format!("File operation failed: {detail}"),
            Self::Launch(detail) => format!("Could not launch the installer: {detail}"),
        };
        match locale {
            UiLocale::ZhCn => zh,
            UiLocale::EnUs => en,
        }
    }
}

impl fmt::Display for UpdateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message(UiLocale::EnUs))
    }
}

impl std::error::Error for UpdateError {}

#[derive(Debug, Deserialize)]
struct ReleaseJson {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<AssetJson>,
}

#[derive(Debug, Deserialize)]
struct AssetJson {
    name: String,
    #[serde(default)]
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

#[derive(Clone, Debug)]
struct Release {
    version: Version,
    name: String,
    body: String,
    html_url: Option<String>,
    draft: bool,
    prerelease: bool,
    assets: Vec<ReleaseAsset>,
}

#[derive(Clone, Debug)]
struct ReleaseAsset {
    name: String,
    url: String,
    size: u64,
    digest: Option<String>,
}

fn parse_release_json(text: &str) -> Result<Release, UpdateError> {
    let json: ReleaseJson =
        serde_json::from_str(text).map_err(|err| UpdateError::InvalidRelease(err.to_string()))?;
    let version = Version::parse_tag(&json.tag_name)?;
    let name = json
        .name
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| format!("Arem {version}"));
    Ok(Release {
        version,
        name,
        body: json.body.unwrap_or_default(),
        html_url: json.html_url,
        draft: json.draft,
        prerelease: json.prerelease,
        assets: json
            .assets
            .into_iter()
            .map(|asset| ReleaseAsset {
                name: asset.name,
                url: asset.browser_download_url,
                size: asset.size,
                digest: asset.digest,
            })
            .collect(),
    })
}

fn evaluate_release(release: &Release, current: Version) -> Result<UpdateCheck, UpdateError> {
    if release.draft || release.prerelease {
        return Ok(UpdateCheck::UpToDate);
    }
    if release.version.cmp(&current) != Ordering::Greater {
        return Ok(UpdateCheck::UpToDate);
    }

    let release_url = release
        .html_url
        .as_deref()
        .and_then(|url| HttpsUrl::parse(url).ok())
        .map(|url| url.original)
        .unwrap_or_else(|| format!("{RELEASES_PAGE_URL}/tag/v{}", release.version));
    let installer_name = installer_name(release.version);
    let checksum_name = format!("{installer_name}.sha256");
    let installer_asset = release
        .assets
        .iter()
        .find(|asset| asset.name == installer_name);
    let checksum_asset = release
        .assets
        .iter()
        .find(|asset| asset.name == checksum_name);

    let installer = match (installer_asset, checksum_asset) {
        (Some(asset), Some(checksum)) => {
            if asset.size > MAX_INSTALLER_BYTES {
                return Err(UpdateError::ResponseTooLarge {
                    what: "安装包",
                    limit: MAX_INSTALLER_BYTES,
                });
            }
            if checksum.size > MAX_SHA256_BYTES {
                return Err(UpdateError::ResponseTooLarge {
                    what: "SHA-256 文件",
                    limit: MAX_SHA256_BYTES,
                });
            }
            let installer_url = HttpsUrl::parse(&asset.url)?;
            let checksum_url = HttpsUrl::parse(&checksum.url)?;
            let api_digest = asset
                .digest
                .as_deref()
                .map(parse_sha256_digest)
                .transpose()?;
            Some(InstallerAsset {
                name: installer_name,
                url: installer_url.original,
                size: asset.size,
                checksum_name,
                checksum_url: checksum_url.original,
                api_digest,
            })
        }
        // A release without both the installer and its checksum is still
        // useful: the UI exposes the trusted release page for a manual install.
        _ => None,
    };

    Ok(UpdateCheck::Available(Box::new(AvailableUpdate {
        version: release.version,
        summary: summarize_release(release),
        release_url,
        installer,
    })))
}

fn summarize_release(release: &Release) -> String {
    let text = release.body.trim();
    let source = if text.is_empty() {
        release.name.as_str()
    } else {
        text
    };
    let mut summary = String::with_capacity(240);
    for word in source.split_whitespace() {
        if summary.len() + word.len() + 1 > 220 {
            summary.push('…');
            break;
        }
        if !summary.is_empty() {
            summary.push(' ');
        }
        summary.push_str(word);
    }
    if summary.is_empty() {
        format!("Arem {}", release.version)
    } else {
        summary
    }
}

fn installer_name(version: Version) -> String {
    format!("Arem-{version}-windows-x64-setup.exe")
}

pub fn check_for_updates() -> Result<UpdateCheck, UpdateError> {
    let body = https_get(
        RELEASES_LATEST_URL,
        "GitHub Release JSON",
        MAX_JSON_BYTES,
        Some(GITHUB_ACCEPT),
    )?;
    let text =
        std::str::from_utf8(&body).map_err(|err| UpdateError::InvalidRelease(err.to_string()))?;
    let release = parse_release_json(text)?;
    evaluate_release(&release, current_version())
}

pub fn download_and_verify(update: &AvailableUpdate) -> Result<PreparedUpdate, UpdateError> {
    let installer = update.installer.as_ref().ok_or(UpdateError::NoInstaller)?;
    let checksum_bytes = https_get(
        &installer.checksum_url,
        "SHA-256 file",
        MAX_SHA256_BYTES,
        None,
    )?;
    let checksum_text = std::str::from_utf8(&checksum_bytes)
        .map_err(|err| UpdateError::InvalidChecksum(err.to_string()))?;
    let expected = parse_checksum_file(checksum_text, &installer.name)?;
    // Derive the signed asset's canonical name from the parsed release version.
    let name = installer_name(update.version);
    let signature = https_get(
        &format!(
            "{RELEASES_PAGE_URL}/download/v{}/{name}.sha256.sig",
            update.version
        ),
        "ECDSA signature",
        64,
        None,
    )
    .map_err(|err| match err {
        UpdateError::HttpStatus(404) | UpdateError::ResponseTooLarge { .. } => {
            UpdateError::InvalidSignature
        }
        other => other,
    })?;
    verify_signature(&expected, &name, &signature)?;

    if let Some(api_digest) = installer.api_digest
        && api_digest != expected
    {
        return Err(UpdateError::ChecksumMismatch {
            expected: hex(&api_digest),
            actual: hex(&expected),
        });
    }

    let path = temp_installer_path(update.version, std::process::id());
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(io_error)?;
    }
    if path.exists() {
        fs::remove_file(&path).map_err(io_error)?;
    }

    let result = download_installer(installer, update.version, &path, expected);
    if result.is_err() {
        let _ = fs::remove_file(&path);
    }
    result
}

fn download_installer(
    installer: &InstallerAsset,
    version: Version,
    path: &Path,
    expected: [u8; 32],
) -> Result<PreparedUpdate, UpdateError> {
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(io_error)?;
    let mut writer = BufWriter::new(file);
    let mut hasher = Sha256Hasher::new()?;
    let written = https_download(&installer.url, MAX_INSTALLER_BYTES, |chunk| {
        writer.write_all(chunk).map_err(io_error)?;
        hasher.update(chunk)
    })?;
    writer.flush().map_err(io_error)?;
    drop(writer);

    if written == 0 {
        return Err(UpdateError::InvalidPeHeader("安装包为空".to_owned()));
    }
    let actual = hasher.finish()?;
    if actual != expected {
        return Err(UpdateError::ChecksumMismatch {
            expected: hex(&expected),
            actual: hex(&actual),
        });
    }
    if let Some(api_digest) = installer.api_digest
        && actual != api_digest
    {
        return Err(UpdateError::ChecksumMismatch {
            expected: hex(&api_digest),
            actual: hex(&actual),
        });
    }
    validate_pe_file(path)?;
    Ok(PreparedUpdate {
        version,
        path: path.to_owned(),
        sha256: actual,
    })
}

/// P-256 signature over a canonical SHA-256 line (lowercase, two spaces,
/// exact versioned filename, no BOM or newline). Never trust a downloaded key.
fn verify_signature(digest: &[u8; 32], name: &str, signature: &[u8]) -> Result<(), UpdateError> {
    use windows::Win32::Security::Cryptography::{
        BCRYPT_ECCPUBLIC_BLOB, BCRYPT_ECDSA_P256_ALG_HANDLE, BCRYPT_FLAGS, BCRYPT_KEY_HANDLE,
        BCryptDestroyKey, BCryptImportKeyPair, BCryptVerifySignature,
    };
    const KEY: &[u8; 72] = include_bytes!("../../../assets/update-p256.pub");
    if signature.len() != 64 {
        return Err(UpdateError::InvalidSignature);
    }
    let mut hash = Sha256Hasher::new()?;
    hash.update(format!("{}  {name}", hex(digest)).as_bytes())?;
    let hash = hash.finish()?;
    let mut key = BCRYPT_KEY_HANDLE(ptr::null_mut());
    // SAFETY: CNG reads the fixed-size public blob and writes one owned handle.
    let imported = unsafe {
        BCryptImportKeyPair(
            BCRYPT_ECDSA_P256_ALG_HANDLE,
            None,
            BCRYPT_ECCPUBLIC_BLOB,
            &mut key,
            KEY,
            0,
        )
    };
    check_bcrypt(imported, "BCryptImportKeyPair")?;
    // SAFETY: Both byte slices outlive verification. The successfully imported
    // handle is released exactly once, including on signature rejection.
    let status = unsafe {
        let result = BCryptVerifySignature(key, None, &hash, signature, BCRYPT_FLAGS(0));
        let _ = BCryptDestroyKey(key);
        result
    };
    if status.0 != 0 {
        return Err(UpdateError::InvalidSignature);
    }
    Ok(())
}

fn checked_installer(prepared: &PreparedUpdate) -> Result<File, UpdateError> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .open(&prepared.path)
        .map_err(io_error)?;
    if file.metadata().map_err(io_error)?.len() > MAX_INSTALLER_BYTES {
        return Err(UpdateError::ResponseTooLarge {
            what: "installer",
            limit: MAX_INSTALLER_BYTES,
        });
    }
    let mut hasher = Sha256Hasher::new()?;
    let mut buffer = [0u8; 32 * 1024];
    loop {
        let n = file.read(&mut buffer).map_err(io_error)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n])?;
    }
    let actual = hasher.finish()?;
    if actual != prepared.sha256 {
        return Err(UpdateError::ChecksumMismatch {
            expected: hex(&prepared.sha256),
            actual: hex(&actual),
        });
    }
    Ok(file)
}

pub fn launch_installer(prepared: &PreparedUpdate, mode: InstallMode) -> Result<(), UpdateError> {
    // Deny writes/deletion through process creation, including the UI handoff.
    let _verified = checked_installer(prepared)?;
    tracing::info!(
        version = %prepared.version,
        sha256 = %hex(&prepared.sha256),
        path = %prepared.path.display(),
        "Launching a verified Arem update"
    );
    let mut command = std::process::Command::new(&prepared.path);
    command.args(launch_args(mode, std::process::id()));
    if let Some(parent) = prepared.path.parent() {
        command.current_dir(parent);
    }
    command
        .spawn()
        .map(|_| ())
        .map_err(|err| UpdateError::Launch(format!("{}: {err}", prepared.path.display())))
}

pub fn launch_args(mode: InstallMode, pid: u32) -> Vec<String> {
    let wait = format!("/AREM_WAIT_PID={pid}");
    match mode {
        InstallMode::Installed => vec![
            "/SP-".to_owned(),
            "/SILENT".to_owned(),
            "/NORESTART".to_owned(),
            wait,
            "/AREM_RELAUNCH=1".to_owned(),
        ],
        InstallMode::Portable => vec!["/SP-".to_owned(), wait],
    }
}

pub fn detect_install_mode() -> InstallMode {
    std::env::current_exe()
        .ok()
        .map_or(InstallMode::Portable, |exe| {
            detect_install_mode_for(
                &exe,
                arem_win::registry::arem_install_directory().as_deref(),
            )
        })
}

fn detect_install_mode_for(exe: &Path, installed_dir: Option<&Path>) -> InstallMode {
    let Some(directory) = exe.parent() else {
        return InstallMode::Portable;
    };
    // A copied installation can still contain a complete uninstaller. Only
    // use /SILENT if Setup would actually update this running copy.
    if installed_dir.is_some_and(|path| arem_win::registry::same_windows_path(path, directory))
        && has_inno_uninstaller(directory)
    {
        InstallMode::Installed
    } else {
        InstallMode::Portable
    }
}

fn has_inno_uninstaller(directory: &Path) -> bool {
    let Ok(entries) = fs::read_dir(directory) else {
        return false;
    };
    entries.flatten().any(|entry| {
        is_inno_uninstaller_name(&entry.file_name().to_string_lossy())
            && entry.path().is_file()
            && entry.path().with_extension("dat").is_file()
    })
}

fn is_inno_uninstaller_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let Some(stem) = lower.strip_suffix(".exe") else {
        return false;
    };
    let Some(digits) = stem.strip_prefix("unins") else {
        return false;
    };
    digits.len() == 3 && digits.bytes().all(|byte| byte.is_ascii_digit())
}

fn temp_update_dir(version: Version, pid: u32) -> PathBuf {
    std::env::temp_dir().join(format!("Arem-update-{version}-{pid}"))
}

fn temp_installer_path(version: Version, pid: u32) -> PathBuf {
    temp_update_dir(version, pid).join(installer_name(version))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct HttpsUrl {
    host: String,
    path: String,
    original: String,
}

impl HttpsUrl {
    fn parse(raw: &str) -> Result<Self, UpdateError> {
        if raw.len() > MAX_URL_BYTES
            || raw.chars().any(|c| c.is_control() || c.is_whitespace())
            || raw.contains('#')
        {
            return Err(UpdateError::UntrustedUrl(raw.to_owned()));
        }
        let rest = raw
            .strip_prefix("https://")
            .ok_or_else(|| UpdateError::UntrustedUrl(raw.to_owned()))?;
        let authority_end = rest.find(['/', '?']).unwrap_or(rest.len());
        let authority = &rest[..authority_end];
        if authority.is_empty() || authority.contains('@') || authority.contains('\\') {
            return Err(UpdateError::UntrustedUrl(raw.to_owned()));
        }
        let host = if let Some((host, port)) = authority.rsplit_once(':') {
            if host.is_empty() || port != "443" {
                return Err(UpdateError::UntrustedUrl(raw.to_owned()));
            }
            host
        } else {
            authority
        };
        let host = host.to_ascii_lowercase();
        if host.is_empty() || host.ends_with('.') || !host.is_ascii() || !is_allowed_host(&host) {
            return Err(UpdateError::UntrustedUrl(raw.to_owned()));
        }
        let path = &rest[authority_end..];
        if !path.is_empty() && !path.starts_with('/') {
            return Err(UpdateError::UntrustedUrl(raw.to_owned()));
        }
        let path = if path.is_empty() {
            "/".to_owned()
        } else {
            path.to_owned()
        };
        let original = format!("https://{host}{path}");
        Ok(Self {
            host,
            path,
            original,
        })
    }
}

fn is_allowed_host(host: &str) -> bool {
    host == "api.github.com" || host == "github.com" || host.ends_with(".githubusercontent.com")
}

fn resolve_redirect(base: &HttpsUrl, location: &str) -> Result<HttpsUrl, UpdateError> {
    let location = location.trim();
    if location.is_empty() {
        return Err(UpdateError::UntrustedUrl("empty redirect".to_owned()));
    }
    if location.starts_with("https://") {
        return HttpsUrl::parse(location);
    }
    if location.starts_with("//") || location.starts_with("http://") {
        return Err(UpdateError::UntrustedUrl(location.to_owned()));
    }
    if location.starts_with('/') {
        return HttpsUrl::parse(&format!("https://{}{location}", base.host));
    }
    if location.starts_with('?') {
        let path = base.path.split('?').next().unwrap_or(&base.path);
        return HttpsUrl::parse(&format!("https://{}{path}{location}", base.host));
    }
    Err(UpdateError::UntrustedUrl(location.to_owned()))
}

fn parse_checksum_file(text: &str, expected_name: &str) -> Result<[u8; 32], UpdateError> {
    let mut lines = text.lines();
    let line = lines
        .next()
        .ok_or_else(|| UpdateError::InvalidChecksum("文件为空".to_owned()))?;
    if lines.any(|line| !line.trim().is_empty()) {
        return Err(UpdateError::InvalidChecksum(
            "只允许一行校验记录".to_owned(),
        ));
    }
    let (hash, name) = line.split_once("  ").ok_or_else(|| {
        UpdateError::InvalidChecksum("应为 64 位十六进制、两个空格和文件名".to_owned())
    })?;
    if name != expected_name {
        return Err(UpdateError::InvalidChecksum(format!(
            "文件名不匹配：{name}"
        )));
    }
    parse_hex32(hash)
}

fn parse_sha256_digest(raw: &str) -> Result<[u8; 32], UpdateError> {
    let hex = raw
        .strip_prefix("sha256:")
        .ok_or_else(|| UpdateError::InvalidChecksum("digest 不是 sha256:<hex>".to_owned()))?;
    parse_hex32(hex)
}

fn parse_hex32(raw: &str) -> Result<[u8; 32], UpdateError> {
    if raw.len() != 64 || !raw.is_ascii() {
        return Err(UpdateError::InvalidChecksum(
            "SHA-256 必须是 64 位十六进制".to_owned(),
        ));
    }
    let mut bytes = [0u8; 32];
    let source = raw.as_bytes();
    for index in 0..32 {
        let high = hex_value(source[index * 2])
            .ok_or_else(|| UpdateError::InvalidChecksum(raw.to_owned()))?;
        let low = hex_value(source[index * 2 + 1])
            .ok_or_else(|| UpdateError::InvalidChecksum(raw.to_owned()))?;
        bytes[index] = (high << 4) | low;
    }
    Ok(bytes)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(DIGITS[(byte >> 4) as usize] as char);
        text.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    text
}

fn validate_pe_file(path: &Path) -> Result<u16, UpdateError> {
    let mut file = File::open(path).map_err(io_error)?;
    validate_pe_reader(&mut file)
}

fn validate_pe_reader(reader: &mut (impl Read + Seek)) -> Result<u16, UpdateError> {
    let mut dos_header = [0u8; 64];
    reader.read_exact(&mut dos_header).map_err(io_error)?;
    if &dos_header[..2] != b"MZ" {
        return Err(UpdateError::InvalidPeHeader("缺少 MZ 头".to_owned()));
    }
    let pe_offset = u32::from_le_bytes(
        dos_header[0x3c..0x40]
            .try_into()
            .expect("fixed DOS header slice"),
    ) as u64;
    if !(64..=PE_HEADER_LIMIT).contains(&pe_offset) {
        return Err(UpdateError::InvalidPeHeader(
            "e_lfanew 超出合理范围".to_owned(),
        ));
    }
    reader.seek(SeekFrom::Start(pe_offset)).map_err(io_error)?;
    let mut pe_header = [0u8; 6];
    reader.read_exact(&mut pe_header).map_err(io_error)?;
    if &pe_header[..4] != b"PE\0\0" {
        return Err(UpdateError::InvalidPeHeader("缺少 PE 签名".to_owned()));
    }
    let machine = u16::from_le_bytes(pe_header[4..6].try_into().expect("fixed PE header slice"));
    if !matches!(machine, 0x014c | 0x8664) {
        return Err(UpdateError::InvalidPeHeader(format!(
            "不支持的机器类型 0x{machine:04x}"
        )));
    }
    Ok(machine)
}

fn https_get(
    url: &str,
    what: &'static str,
    limit: u64,
    accept: Option<&str>,
) -> Result<Vec<u8>, UpdateError> {
    let mut target = HttpsUrl::parse(url)?;
    for _ in 0..=MAX_REDIRECTS {
        let response = open_response(&target, accept)?;
        if (300..400).contains(&response.status) {
            let location = response
                .location
                .as_deref()
                .ok_or_else(|| UpdateError::Network("重定向缺少 Location 头".to_owned()))?;
            target = resolve_redirect(&target, location)?;
            continue;
        }
        if response.status != 200 {
            return Err(UpdateError::HttpStatus(response.status));
        }
        return response.read_all(what, limit);
    }
    Err(UpdateError::TooManyRedirects)
}

fn https_download(
    url: &str,
    limit: u64,
    mut sink: impl FnMut(&[u8]) -> Result<(), UpdateError>,
) -> Result<u64, UpdateError> {
    let mut target = HttpsUrl::parse(url)?;
    for _ in 0..=MAX_REDIRECTS {
        let mut response = open_response(&target, None)?;
        if (300..400).contains(&response.status) {
            let location = response
                .location
                .as_deref()
                .ok_or_else(|| UpdateError::Network("重定向缺少 Location 头".to_owned()))?;
            target = resolve_redirect(&target, location)?;
            continue;
        }
        if response.status != 200 {
            return Err(UpdateError::HttpStatus(response.status));
        }
        return response.read_body("安装包", limit, &mut sink);
    }
    Err(UpdateError::TooManyRedirects)
}

struct Response {
    request: WinHttpHandle,
    _connection: WinHttpHandle,
    _session: WinHttpHandle,
    status: u16,
    location: Option<String>,
}

impl Response {
    fn read_all(mut self, what: &'static str, limit: u64) -> Result<Vec<u8>, UpdateError> {
        let mut body = Vec::new();
        self.read_body(what, limit, |chunk| {
            body.extend_from_slice(chunk);
            Ok(())
        })?;
        Ok(body)
    }

    fn read_body(
        &mut self,
        what: &'static str,
        limit: u64,
        mut sink: impl FnMut(&[u8]) -> Result<(), UpdateError>,
    ) -> Result<u64, UpdateError> {
        let mut total = 0u64;
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let mut read = 0u32;
            unsafe {
                WinHttpReadData(
                    self.request.0,
                    buffer.as_mut_ptr().cast(),
                    buffer.len() as u32,
                    &mut read,
                )
            }
            .map_err(|err| UpdateError::Network(format!("读取响应失败：{err}")))?;
            if read == 0 {
                break;
            }
            total = total
                .checked_add(u64::from(read))
                .ok_or(UpdateError::ResponseTooLarge { what, limit })?;
            if total > limit {
                return Err(UpdateError::ResponseTooLarge { what, limit });
            }
            sink(&buffer[..read as usize])?;
        }
        Ok(total)
    }
}

fn open_response(url: &HttpsUrl, accept: Option<&str>) -> Result<Response, UpdateError> {
    let agent = wide(USER_AGENT);
    let session = WinHttpHandle::new(
        unsafe {
            WinHttpOpen(
                PCWSTR(agent.as_ptr()),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            )
        },
        "WinHttpOpen",
    )?;
    unsafe { WinHttpSetTimeouts(session.0, 5_000, 10_000, 15_000, 30_000) }
        .map_err(|err| UpdateError::Network(format!("设置超时失败：{err}")))?;

    let host = wide(&url.host);
    let connection = WinHttpHandle::new(
        unsafe { WinHttpConnect(session.0, PCWSTR(host.as_ptr()), HTTPS_PORT, 0) },
        "WinHttpConnect",
    )?;
    let path = wide(&url.path);
    let request = WinHttpHandle::new(
        unsafe {
            WinHttpOpenRequest(
                connection.0,
                w!("GET"),
                PCWSTR(path.as_ptr()),
                None,
                None,
                ptr::null(),
                WINHTTP_FLAG_SECURE,
            )
        },
        "WinHttpOpenRequest",
    )?;

    // Redirects are followed manually so each new host can be allowlisted.
    let redirect_policy = WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes();
    unsafe {
        WinHttpSetOption(
            Some(request.0.cast_const()),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(redirect_policy.as_slice()),
        )
    }
    .map_err(|err| UpdateError::Network(format!("设置重定向策略失败：{err}")))?;

    let headers = request_headers(accept);
    unsafe {
        WinHttpAddRequestHeaders(
            request.0,
            &headers,
            WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
        )
    }
    .map_err(|err| UpdateError::Network(format!("设置请求头失败：{err}")))?;
    unsafe { WinHttpSendRequest(request.0, None, None, 0, 0, 0) }
        .map_err(|err| UpdateError::Network(format!("发送请求失败：{err}")))?;
    unsafe { WinHttpReceiveResponse(request.0, ptr::null_mut()) }
        .map_err(|err| UpdateError::Network(format!("接收响应失败：{err}")))?;

    let status = query_status(&request)?;
    let location = query_location(&request);
    Ok(Response {
        request,
        _connection: connection,
        _session: session,
        status,
        location,
    })
}

fn request_headers(accept: Option<&str>) -> Vec<u16> {
    let mut headers = format!("User-Agent: {USER_AGENT}\r\n");
    if let Some(accept) = accept {
        headers.push_str("Accept: ");
        headers.push_str(accept);
        headers.push_str("\r\n");
    }
    headers.encode_utf16().collect()
}

fn query_status(request: &WinHttpHandle) -> Result<u16, UpdateError> {
    let mut status = 0u32;
    let mut length = std::mem::size_of::<u32>() as u32;
    unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status as *mut u32).cast()),
            &mut length,
            ptr::null_mut(),
        )
    }
    .map_err(|err| UpdateError::Network(format!("读取状态码失败：{err}")))?;
    Ok(u16::try_from(status).unwrap_or(0))
}

fn query_location(request: &WinHttpHandle) -> Option<String> {
    let mut buffer = [0u16; 2048];
    let mut length = (buffer.len() * 2) as u32;
    unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_LOCATION,
            PCWSTR::null(),
            Some(buffer.as_mut_ptr().cast()),
            &mut length,
            ptr::null_mut(),
        )
    }
    .ok()?;
    let units = (length as usize / 2).min(buffer.len());
    let end = buffer[..units]
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(units);
    String::from_utf16(&buffer[..end]).ok()
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

struct WinHttpHandle(*mut c_void);

impl WinHttpHandle {
    fn new(handle: *mut c_void, operation: &'static str) -> Result<Self, UpdateError> {
        if handle.is_null() {
            Err(UpdateError::Network(format!(
                "{operation} 失败：{}",
                std::io::Error::last_os_error()
            )))
        } else {
            Ok(Self(handle))
        }
    }
}

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

struct Sha256Hasher {
    hash: BCRYPT_HASH_HANDLE,
    _object: Vec<u8>,
}

impl Sha256Hasher {
    fn new() -> Result<Self, UpdateError> {
        let mut object_length_bytes = [0u8; 4];
        let mut result_length = 0u32;
        let status = unsafe {
            BCryptGetProperty(
                BCRYPT_HANDLE(BCRYPT_SHA256_ALG_HANDLE.0),
                BCRYPT_OBJECT_LENGTH,
                Some(&mut object_length_bytes),
                &mut result_length,
                0,
            )
        };
        if status.0 < 0 || result_length != 4 {
            return Err(UpdateError::Crypto(format!(
                "BCryptGetProperty 失败（NTSTATUS 0x{:08X}）",
                status.0 as u32
            )));
        }
        let object_length = u32::from_ne_bytes(object_length_bytes);
        if object_length == 0 {
            return Err(UpdateError::Crypto(
                "BCryptGetProperty 返回了空对象长度".to_owned(),
            ));
        }

        let mut object = vec![0u8; object_length as usize];
        let mut hash = BCRYPT_HASH_HANDLE(ptr::null_mut());
        let status = unsafe {
            BCryptCreateHash(
                BCRYPT_SHA256_ALG_HANDLE,
                &mut hash,
                Some(&mut object),
                None,
                0,
            )
        };
        if status.0 < 0 {
            return Err(UpdateError::Crypto(format!(
                "BCryptCreateHash 失败（NTSTATUS 0x{:08X}）",
                status.0 as u32
            )));
        }
        Ok(Self {
            hash,
            _object: object,
        })
    }

    fn update(&mut self, data: &[u8]) -> Result<(), UpdateError> {
        check_bcrypt(
            unsafe { BCryptHashData(self.hash, data, 0) },
            "BCryptHashData",
        )
    }

    fn finish(self) -> Result<[u8; 32], UpdateError> {
        let mut digest = [0u8; 32];
        check_bcrypt(
            unsafe { BCryptFinishHash(self.hash, &mut digest, 0) },
            "BCryptFinishHash",
        )?;
        Ok(digest)
    }
}

impl Drop for Sha256Hasher {
    fn drop(&mut self) {
        unsafe {
            if !self.hash.0.is_null() {
                let _ = BCryptDestroyHash(self.hash);
            }
        }
    }
}

fn check_bcrypt(status: NTSTATUS, operation: &'static str) -> Result<(), UpdateError> {
    if status.0 < 0 {
        Err(UpdateError::Crypto(format!(
            "{operation} 失败（NTSTATUS 0x{:08X}）",
            status.0 as u32
        )))
    } else {
        Ok(())
    }
}

fn io_error(error: std::io::Error) -> UpdateError {
    UpdateError::Io(error.to_string())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    const SHA_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const SHA_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn test_release(assets: &str) -> Release {
        parse_release_json(&format!(
            r#"{{
                "tag_name": "v0.2.4",
                "name": "Arem 0.2.4",
                "body": "A small, focused update.",
                "html_url": "https://github.com/xmtlzzz/Arem/releases/tag/v0.2.4",
                "draft": false,
                "prerelease": false,
                "assets": [{assets}]
            }}"#
        ))
        .expect("valid release")
    }

    fn asset(name: &str, url: &str, size: u64, digest: Option<&str>) -> String {
        format!(
            r#"{{"name":"{name}","browser_download_url":"{url}","size":{size},"digest":{}}}"#,
            digest.map_or_else(|| "null".to_owned(), |digest| format!("\"{digest}\""))
        )
    }

    fn pe_bytes(machine: u16) -> Vec<u8> {
        let mut bytes = vec![0u8; 0x100];
        bytes[0] = b'M';
        bytes[1] = b'Z';
        bytes[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        bytes[0x80..0x84].copy_from_slice(b"PE\0\0");
        bytes[0x84..0x86].copy_from_slice(&machine.to_le_bytes());
        bytes
    }

    fn unique_test_dir(label: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "arem-updater-test-{label}-{}-{stamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ))
    }

    #[test]
    fn parses_and_orders_strict_versions() {
        assert_eq!(Version::parse("0.2.3").unwrap(), Version::new(0, 2, 3));
        assert_eq!(
            Version::parse_tag("v10.0.12").unwrap(),
            Version::new(10, 0, 12)
        );
        assert!(Version::parse("0.2.3").unwrap() < Version::parse("0.2.10").unwrap());
        assert!(Version::parse("1.0.0").unwrap() > Version::parse("0.99.99").unwrap());
    }

    #[test]
    fn rejects_malformed_versions_and_tags() {
        for invalid in [
            "",
            "v0.2.3",
            "0.2",
            "0.2.3.4",
            "0.02.3",
            "0.2.03",
            "0.2.-3",
            " 0.2.3",
            "0.2.3 ",
            "0.2.3-beta",
            "1..2",
            ".1.2",
            "1.2.",
            "1.2.3x",
            "18446744073709551616.0.0",
        ] {
            assert!(Version::parse(invalid).is_err(), "{invalid:?}");
        }
        assert!(Version::parse_tag("0.2.3").is_err());
        assert!(Version::parse_tag("v0.2.3-beta").is_err());
        assert!(Version::parse_tag("V0.2.3").is_err());
    }

    #[test]
    fn parses_github_release_assets_and_digest() {
        let release = test_release(&format!(
            "{},{}",
            asset(
                "Arem-0.2.4-windows-x64-setup.exe",
                "https://github.com/xmtlzzz/Arem/releases/download/v0.2.4/Arem-0.2.4-windows-x64-setup.exe",
                12_345,
                Some(&format!("sha256:{SHA_A}")),
            ),
            asset(
                "Arem-0.2.4-windows-x64-setup.exe.sha256",
                "https://github.com/xmtlzzz/Arem/releases/download/v0.2.4/Arem-0.2.4-windows-x64-setup.exe.sha256",
                76,
                None,
            ),
        ));
        let UpdateCheck::Available(update) =
            evaluate_release(&release, Version::new(0, 2, 3)).unwrap()
        else {
            panic!("expected an available update");
        };
        assert_eq!(update.version, Version::new(0, 2, 4));
        assert_eq!(update.summary, "A small, focused update.");
        assert!(update.release_url.ends_with("/tag/v0.2.4"));
        let installer = update.installer.expect("installer");
        assert_eq!(installer.name, "Arem-0.2.4-windows-x64-setup.exe");
        assert_eq!(
            installer.checksum_name,
            "Arem-0.2.4-windows-x64-setup.exe.sha256"
        );
        assert_eq!(installer.size, 12_345);
        assert_eq!(installer.api_digest, Some(parse_hex32(SHA_A).unwrap()));
    }

    #[test]
    fn ignores_draft_prerelease_and_older_releases() {
        for (draft, prerelease) in [(true, false), (false, true), (true, true)] {
            let release = parse_release_json(&format!(
                r#"{{"tag_name":"v9.0.0","draft":{draft},"prerelease":{prerelease},"assets":[]}}"#
            ))
            .unwrap();
            assert_eq!(
                evaluate_release(&release, Version::new(0, 2, 3)).unwrap(),
                UpdateCheck::UpToDate
            );
        }
        let release = test_release("");
        assert_eq!(
            evaluate_release(&release, Version::new(0, 2, 4)).unwrap(),
            UpdateCheck::UpToDate
        );
        assert_eq!(
            evaluate_release(&release, Version::new(1, 0, 0)).unwrap(),
            UpdateCheck::UpToDate
        );
    }

    #[test]
    fn missing_installer_assets_keep_the_release_page_visible() {
        let release = test_release(&asset(
            "Arem-0.2.4-windows-x64.zip",
            "https://github.com/xmtlzzz/Arem/releases/download/v0.2.4/Arem-0.2.4-windows-x64.zip",
            100,
            None,
        ));
        let UpdateCheck::Available(update) =
            evaluate_release(&release, Version::new(0, 2, 3)).unwrap()
        else {
            panic!("expected an available update");
        };
        assert!(update.installer.is_none());
        assert_eq!(
            update.release_url,
            "https://github.com/xmtlzzz/Arem/releases/tag/v0.2.4"
        );
    }

    #[test]
    fn untrusted_release_page_falls_back_to_the_trusted_tag_url() {
        let release = parse_release_json(
            r#"{"tag_name":"v0.2.4","html_url":"http://evil.example/release","assets":[]}"#,
        )
        .unwrap();
        let UpdateCheck::Available(update) =
            evaluate_release(&release, Version::new(0, 2, 3)).unwrap()
        else {
            panic!("expected an available update");
        };
        assert_eq!(
            update.release_url,
            "https://github.com/xmtlzzz/Arem/releases/tag/v0.2.4"
        );
    }

    #[test]
    fn rejects_untrusted_asset_and_html_urls() {
        let release = test_release(&format!(
            "{},{}",
            asset(
                "Arem-0.2.4-windows-x64-setup.exe",
                "https://evil.example/Arem-0.2.4-windows-x64-setup.exe",
                10,
                None,
            ),
            asset(
                "Arem-0.2.4-windows-x64-setup.exe.sha256",
                "https://github.com/xmtlzzz/Arem/releases/download/v0.2.4/Arem-0.2.4-windows-x64-setup.exe.sha256",
                76,
                None,
            ),
        ));
        assert!(matches!(
            evaluate_release(&release, Version::new(0, 2, 3)),
            Err(UpdateError::UntrustedUrl(_))
        ));
    }

    #[test]
    fn enforces_strict_https_hosts_and_redirects() {
        for valid in [
            "https://api.github.com/repos/xmtlzzz/Arem/releases/latest",
            "https://github.com/xmtlzzz/Arem/releases/download/v0.2.4/file.exe",
            "https://objects.githubusercontent.com/github-production-release-asset/file",
            "https://a.b.githubusercontent.com/file",
            "https://github.com:443/x",
        ] {
            assert!(HttpsUrl::parse(valid).is_ok(), "{valid}");
        }
        for invalid in [
            "http://api.github.com/x",
            "https://evil.example/x",
            "https://github.com.evil.example/x",
            "https://evilgithubusercontent.com/x",
            "https://github.com@evil.example/x",
            "https://api.github.com:444/x",
            "https://api.github.com/x#fragment",
            "https://api.github.com/ x",
            "https:///x",
            "ftp://github.com/x",
            "",
        ] {
            assert!(HttpsUrl::parse(invalid).is_err(), "{invalid}");
        }

        let base = HttpsUrl::parse("https://api.github.com/a/b?c=d").unwrap();
        assert_eq!(
            resolve_redirect(&base, "https://objects.githubusercontent.com/x")
                .unwrap()
                .host,
            "objects.githubusercontent.com"
        );
        assert_eq!(
            resolve_redirect(&base, "/repos/x/y").unwrap().original,
            "https://api.github.com/repos/x/y"
        );
        assert_eq!(
            resolve_redirect(&base, "?page=2").unwrap().original,
            "https://api.github.com/a/b?page=2"
        );
        assert!(resolve_redirect(&base, "//evil.example/x").is_err());
        assert!(resolve_redirect(&base, "http://github.com/x").is_err());
        assert!(resolve_redirect(&base, "https://evil.example/x").is_err());
        assert!(resolve_redirect(&base, "relative/path").is_err());
    }

    #[test]
    fn parses_checksum_files_strictly() {
        let name = "Arem-0.2.4-windows-x64-setup.exe";
        assert_eq!(
            parse_checksum_file(&format!("{SHA_A}  {name}\n"), name).unwrap(),
            parse_hex32(SHA_A).unwrap()
        );
        assert_eq!(
            parse_checksum_file(&format!("{SHA_A}  {name}\r\n"), name).unwrap(),
            parse_hex32(SHA_A).unwrap()
        );
        assert_eq!(
            parse_checksum_file(&format!("{}  {name}", SHA_A.to_uppercase()), name).unwrap(),
            parse_hex32(SHA_A).unwrap()
        );
        for invalid in [
            format!("{SHA_A} {name}"),
            format!("{SHA_A}  {name}.other"),
            format!("{}  {name}", &SHA_A[..63]),
            format!("{}z  {name}", &SHA_A[..63]),
            format!("{SHA_A}  {name}\n{SHA_B}  {name}"),
            String::new(),
        ] {
            assert!(parse_checksum_file(&invalid, name).is_err(), "{invalid:?}");
        }
        assert!(parse_sha256_digest(&format!("sha256:{SHA_A}")).is_ok());
        assert!(parse_sha256_digest(&format!("sha512:{SHA_A}")).is_err());
        assert!(parse_sha256_digest(SHA_A).is_err());
    }

    #[test]
    fn validates_pe_headers_and_machine_types() {
        assert_eq!(
            validate_pe_reader(&mut Cursor::new(pe_bytes(0x8664))).unwrap(),
            0x8664
        );
        assert_eq!(
            validate_pe_reader(&mut Cursor::new(pe_bytes(0x014c))).unwrap(),
            0x014c
        );

        let mut no_mz = pe_bytes(0x8664);
        no_mz[0] = b'X';
        assert!(validate_pe_reader(&mut Cursor::new(no_mz)).is_err());

        let mut no_pe = pe_bytes(0x8664);
        no_pe[0x80] = b'X';
        assert!(validate_pe_reader(&mut Cursor::new(no_pe)).is_err());

        assert!(validate_pe_reader(&mut Cursor::new(pe_bytes(0xaa64))).is_err());
        assert!(validate_pe_reader(&mut Cursor::new(vec![0u8; 16])).is_err());

        let mut bad_offset = pe_bytes(0x8664);
        bad_offset[0x3c..0x40].copy_from_slice(&0xffff_ffffu32.to_le_bytes());
        assert!(validate_pe_reader(&mut Cursor::new(bad_offset)).is_err());
    }

    #[test]
    fn detects_inno_uninstallers_and_install_modes() {
        for name in ["unins000.exe", "UNINS001.EXE", "unins999.exe"] {
            assert!(is_inno_uninstaller_name(name), "{name}");
        }
        for name in [
            "unins00.exe",
            "unins0000.exe",
            "uninsabc.exe",
            "uninstall.exe",
            "unins000.dat",
        ] {
            assert!(!is_inno_uninstaller_name(name), "{name}");
        }

        let directory = unique_test_dir("mode");
        fs::create_dir_all(&directory).unwrap();
        let exe = directory.join("arem-app.exe");
        fs::write(&exe, b"MZ").unwrap();
        let mode = || detect_install_mode_for(&exe, Some(&directory));
        assert_eq!(mode(), InstallMode::Portable);
        fs::write(directory.join("unins000.exe"), b"MZ").unwrap();
        assert_eq!(mode(), InstallMode::Portable);
        fs::write(directory.join("unins001.dat"), b"data").unwrap();
        assert_eq!(mode(), InstallMode::Portable);
        fs::write(directory.join("unins000.dat"), b"data").unwrap();
        assert_eq!(mode(), InstallMode::Installed);
        assert_eq!(detect_install_mode_for(&exe, None), InstallMode::Portable);
        assert_eq!(
            detect_install_mode_for(&exe, directory.parent()),
            InstallMode::Portable
        );
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn builds_installed_and_portable_installer_arguments() {
        assert_eq!(
            launch_args(InstallMode::Installed, 4242).join(" "),
            "/SP- /SILENT /NORESTART /AREM_WAIT_PID=4242 /AREM_RELAUNCH=1"
        );
        assert_eq!(
            launch_args(InstallMode::Portable, 4242).join(" "),
            "/SP- /AREM_WAIT_PID=4242"
        );
    }

    #[test]
    fn temp_path_matches_the_installer_contract() {
        let version = Version::new(0, 2, 4);
        let directory = temp_update_dir(version, 99);
        assert!(directory.ends_with("Arem-update-0.2.4-99"));
        let path = temp_installer_path(version, 99);
        assert!(path.ends_with("Arem-0.2.4-windows-x64-setup.exe"));
        assert_eq!(path.parent(), Some(directory.as_path()));
    }

    #[test]
    fn current_version_is_the_workspace_version() {
        assert_eq!(current_version(), Version::new(0, 2, 9));
    }

    #[test]
    fn signature_binds_the_digest_and_exact_asset_name() {
        let sig = include_bytes!("../../../assets/update-test.sig");
        let name = "Arem-signature-test.bin";
        let mut hasher = Sha256Hasher::new().unwrap();
        hasher.update(b"abc").unwrap();
        let digest = hasher.finish().unwrap();
        verify_signature(&digest, name, sig).unwrap();
        assert!(verify_signature(&digest, "Arem-9.9.9-windows-x64-setup.exe", sig).is_err());
        assert!(verify_signature(&[0; 32], name, sig).is_err());
        assert!(verify_signature(&digest, name, &sig[..63]).is_err());
        let mut changed = *sig;
        changed[7] ^= 1;
        assert!(verify_signature(&digest, name, &changed).is_err());
    }

    #[test]
    fn recheck_prevents_replacement_between_download_and_launch() {
        let path = std::env::temp_dir().join(format!("arem-launch-{}.bin", std::process::id()));
        fs::write(&path, b"abc").unwrap();
        let mut hash = Sha256Hasher::new().unwrap();
        hash.update(b"abc").unwrap();
        let prepared = PreparedUpdate {
            version: current_version(),
            path,
            sha256: hash.finish().unwrap(),
        };
        let locked = checked_installer(&prepared).unwrap();
        assert!(fs::write(&prepared.path, b"bad").is_err());
        drop(locked);
        fs::write(&prepared.path, b"bad").unwrap();
        assert!(checked_installer(&prepared).is_err());
        fs::remove_file(prepared.path).unwrap();
    }

    #[test]
    fn verifies_sha256_with_bcrypt() {
        let mut hasher = Sha256Hasher::new().unwrap();
        hasher.update(b"abc").unwrap();
        assert_eq!(
            hex(&hasher.finish().unwrap()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn predefined_sha256_handle_is_usable() {
        use windows::Win32::Security::Cryptography::BCRYPT_SHA256_ALG_HANDLE;

        let mut length_bytes = [0u8; 4];
        let mut result_length = 0u32;
        let status = unsafe {
            BCryptGetProperty(
                BCRYPT_HANDLE(BCRYPT_SHA256_ALG_HANDLE.0),
                BCRYPT_OBJECT_LENGTH,
                Some(&mut length_bytes),
                &mut result_length,
                0,
            )
        };
        assert!(status.0 >= 0);
        let mut object = vec![0u8; u32::from_ne_bytes(length_bytes) as usize];
        let mut hash = BCRYPT_HASH_HANDLE(ptr::null_mut());
        let status = unsafe {
            BCryptCreateHash(
                BCRYPT_SHA256_ALG_HANDLE,
                &mut hash,
                Some(&mut object),
                None,
                0,
            )
        };
        assert!(status.0 >= 0, "NTSTATUS 0x{:08X}", status.0 as u32);
        unsafe {
            let _ = BCryptDestroyHash(hash);
        }
    }
}
