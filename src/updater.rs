use std::cmp::Ordering;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Cursor, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use qbsdiff::{Bsdiff, Bspatch, ParallelScheme};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::classify::sha256_hex;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_REPO: &str = "colabhoangbui2110/cliprune";
pub const CHECK_INTERVAL_MS: i64 = 6 * 60 * 60 * 1000;
pub const MAX_PATCH_BYTES: usize = 128 * 1024 * 1024;
pub const MAX_TARBALL_BYTES: usize = 128 * 1024 * 1024;
pub const MAX_BINARY_BYTES: usize = 256 * 1024 * 1024;
const MAX_METADATA_BYTES: usize = 2 * 1024 * 1024;
const EXT_UUID: &str = "cliprune@cliprune.local";
const EXT_FILES: &[&str] = &["extension.js", "metadata.json"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateError {
    Io(String),
    Network(String),
    Invalid(String),
    Integrity(String),
    Patch(String),
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(m) => write!(f, "{m}"),
            Self::Network(m) => write!(f, "{m}"),
            Self::Invalid(m) => write!(f, "{m}"),
            Self::Integrity(m) => write!(f, "{m}"),
            Self::Patch(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for UpdateError {}

impl From<io::Error> for UpdateError {
    fn from(e: io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Option<String>,
}

pub fn parse_semver(raw: &str) -> Option<SemVer> {
    let trimmed = raw.trim();
    let no_v = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let core_and_pre = no_v.split('+').next()?;
    let (core, pre) = match core_and_pre.split_once('-') {
        Some((c, p)) => {
            if p.is_empty()
                || p.split('.').any(|id| {
                    id.is_empty()
                        || !id
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                })
            {
                return None;
            }
            (c, Some(p.to_string()))
        }
        None => (core_and_pre, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(SemVer {
        major,
        minor,
        patch,
        pre,
    })
}

fn cmp_prerelease(a: &str, b: &str) -> Ordering {
    let mut ia = a.split('.');
    let mut ib = b.split('.');
    loop {
        match (ia.next(), ib.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(pa), Some(pb)) => {
                let a_num = pa.bytes().all(|c| c.is_ascii_digit());
                let b_num = pb.bytes().all(|c| c.is_ascii_digit());
                let ord = match (a_num, b_num) {
                    (true, true) => {
                        let na = pa.parse::<u64>().unwrap_or(0);
                        let nb = pb.parse::<u64>().unwrap_or(0);
                        na.cmp(&nb)
                    }
                    (true, false) => Ordering::Less,
                    (false, true) => Ordering::Greater,
                    (false, false) => pa.cmp(pb),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.pre, &other.pre) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => cmp_prerelease(a, b),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TarballEntry {
    pub asset: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionEntry {
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchEntry {
    pub from_version: String,
    pub from_sha256: String,
    pub asset: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateManifest {
    pub schema: u32,
    pub version: String,
    pub tag: String,
    pub arch: String,
    pub binary_sha256: String,
    pub binary_size: u64,
    pub tarball: TarballEntry,
    pub extension: ExtensionEntry,
    #[serde(default)]
    pub patches: Vec<PatchEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateMethod {
    DeltaPatch,
    FullTarball,
}

impl UpdateMethod {
    pub fn label(&self) -> &'static str {
        match self {
            Self::DeltaPatch => "Delta patch",
            Self::FullTarball => "Bản đầy đủ",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub tag: String,
    pub release_url: String,
    pub notes_summary: String,
    pub method: UpdateMethod,
    pub download_size: u64,
    pub extension_changed: bool,
    pub manifest: Option<UpdateManifest>,
    pub fallback_tarball_url: Option<String>,
    pub fallback_tarball_sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate {
        checked_at_ms: i64,
    },
    Available(UpdateInfo),
    Applying {
        version: String,
        stage: String,
    },
    Restarting {
        version: String,
        method: UpdateMethod,
        extension_changed: bool,
    },
    Error(String),
}

impl UpdateStatus {
    pub fn changelog_url(&self, repo: &str) -> String {
        if let Self::Available(info) = self
            && validate_changelog_url(&info.release_url, repo).is_ok()
        {
            return info.release_url.clone();
        }
        releases_url(repo)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdatePlan {
    DeltaPatch(PatchEntry),
    FullTarball,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyOutcome {
    pub version: String,
    pub method: UpdateMethod,
    pub extension_updated: bool,
    pub extension_symlink_skipped: bool,
}

pub fn current_arch() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "linux-aarch64",
        _ => "linux-x86_64",
    }
}

pub fn default_extension_dir() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME")
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg)
            .join("gnome-shell/extensions")
            .join(EXT_UUID);
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home)
            .join(".local/share/gnome-shell/extensions")
            .join(EXT_UUID);
    }
    PathBuf::from(EXT_UUID)
}

pub fn releases_url(repo: &str) -> String {
    format!("https://github.com/{repo}/releases")
}

pub fn validate_changelog_url(url: &str, repo: &str) -> Result<(), UpdateError> {
    if url.is_empty()
        || url.contains("..")
        || url.contains('\\')
        || url.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(UpdateError::Invalid(format!("URL changelog không hợp lệ: {url}")));
    }
    let exact = releases_url(repo);
    let prefix = format!("{exact}/");
    if url == exact || url.starts_with(&prefix) {
        Ok(())
    } else {
        Err(UpdateError::Invalid(format!(
            "URL changelog ngoài GitHub releases của {repo}: {url}"
        )))
    }
}

pub fn open_changelog_url(url: &str, repo: &str) -> Result<(), UpdateError> {
    validate_changelog_url(url, repo)?;
    Command::new("xdg-open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| UpdateError::Io(format!("không mở được trình duyệt: {e}")))?;
    Ok(())
}

pub fn validate_release_url(url: &str, repo: &str) -> Result<(), UpdateError> {
    if url.is_empty()
        || url.contains("..")
        || url.contains('\\')
        || url.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(UpdateError::Invalid(format!("URL không hợp lệ: {url}")));
    }
    let dl_prefix = format!("https://github.com/{repo}/releases/download/");
    let api_prefix = format!("https://api.github.com/repos/{repo}/");
    if url.starts_with(&dl_prefix) || url.starts_with(&api_prefix) {
        Ok(())
    } else {
        Err(UpdateError::Invalid(format!(
            "URL ngoài GitHub releases của {repo}: {url}"
        )))
    }
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn parse_sha256sums(content: &str, filename: &str) -> Option<String> {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let hash = parts.next()?.trim();
        let rest = parts.next()?.trim().trim_start_matches('*');
        if !is_sha256_hex(hash) {
            continue;
        }
        let base = Path::new(rest)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(rest);
        if rest == filename || base == filename {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

pub fn sha256_file(path: &Path) -> Result<String, UpdateError> {
    let mut f = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    Ok(out)
}

pub fn hash_extension_dir(dir: &Path) -> Result<Option<String>, UpdateError> {
    if !dir.exists() {
        return Ok(None);
    }
    let mut hasher = Sha256::new();
    let mut found = false;
    for name in EXT_FILES {
        let p = dir.join(name);
        if !p.is_file() {
            continue;
        }
        let bytes = fs::read(&p)?;
        hasher.update(name.as_bytes());
        hasher.update([0u8]);
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update([0u8]);
        hasher.update(&bytes);
        found = true;
    }
    if !found {
        return Ok(None);
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    Ok(Some(out))
}

pub fn generate_patch(old_bytes: &[u8], new_bytes: &[u8]) -> Result<Vec<u8>, UpdateError> {
    let mut patch = Vec::new();
    Bsdiff::new(old_bytes, new_bytes)
        .parallel_scheme(ParallelScheme::Auto)
        .compare(Cursor::new(&mut patch))
        .map_err(|e| UpdateError::Patch(format!("không thể tạo patch: {e}")))?;
    Ok(patch)
}

pub fn generate_patch_file(
    old_path: &Path,
    new_path: &Path,
    out_patch: &Path,
) -> Result<(usize, String), UpdateError> {
    let old_bytes = fs::read(old_path)?;
    let new_bytes = fs::read(new_path)?;
    if new_bytes.len() > MAX_BINARY_BYTES {
        return Err(UpdateError::Invalid("binary mới vượt quá 256 MB".into()));
    }
    let patch = generate_patch(&old_bytes, &new_bytes)?;
    let digest = sha256_hex(&patch);
    fs::write(out_patch, &patch)?;
    Ok((patch.len(), digest))
}

pub fn apply_patch(
    old_bytes: &[u8],
    patch_bytes: &[u8],
    expected_target_sha256: &str,
) -> Result<Vec<u8>, UpdateError> {
    if patch_bytes.len() > MAX_PATCH_BYTES {
        return Err(UpdateError::Invalid("file patch vượt quá 128 MB".into()));
    }
    if !is_sha256_hex(expected_target_sha256) {
        return Err(UpdateError::Invalid(
            "expected_target_sha256 không hợp lệ".into(),
        ));
    }
    let patcher = Bspatch::new(patch_bytes)
        .map_err(|e| UpdateError::Patch(format!("patch không hợp lệ: {e}")))?;
    let target_len = patcher.hint_target_size();
    if target_len > MAX_BINARY_BYTES as u64 {
        return Err(UpdateError::Invalid(
            "kích thước binary sau khi vá vượt quá 256 MB".into(),
        ));
    }
    let mut target = Vec::with_capacity(target_len as usize);
    patcher
        .apply(old_bytes, Cursor::new(&mut target))
        .map_err(|e| UpdateError::Patch(format!("áp dụng patch thất bại: {e}")))?;
    let actual = sha256_hex(&target);
    if !actual.eq_ignore_ascii_case(expected_target_sha256) {
        return Err(UpdateError::Integrity(format!(
            "SHA-256 sau khi vá không khớp (cần {expected_target_sha256}, thực tế {actual})"
        )));
    }
    Ok(target)
}

pub fn choose_update_plan(
    current_exe_sha256: &str,
    local_ext_sha256: Option<&str>,
    manifest: &UpdateManifest,
) -> (UpdatePlan, bool) {
    let extension_changed = match local_ext_sha256 {
        Some(local) => !local.eq_ignore_ascii_case(&manifest.extension.sha256),
        None => false,
    };
    if !extension_changed
        && let Some(entry) = manifest
            .patches
            .iter()
            .find(|p| p.from_sha256.eq_ignore_ascii_case(current_exe_sha256))
    {
        return (UpdatePlan::DeltaPatch(entry.clone()), false);
    }
    (UpdatePlan::FullTarball, extension_changed)
}

pub fn check_dir_writable(exe_path: &Path) -> Result<(), UpdateError> {
    let dir = exe_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let probe = dir.join(format!(".cliprune-write-probe-{}", std::process::id()));
    match OpenOptions::new().create_new(true).write(true).open(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            Ok(())
        }
        Err(e) => Err(UpdateError::Io(format!(
            "không có quyền ghi vào {} ({e})",
            dir.display()
        ))),
    }
}

pub fn atomic_replace_executable(exe_path: &Path, new_bytes: &[u8]) -> Result<(), UpdateError> {
    if new_bytes.len() > MAX_BINARY_BYTES {
        return Err(UpdateError::Invalid("binary mới vượt quá 256 MB".into()));
    }
    if !new_bytes.starts_with(b"\x7fELF") {
        return Err(UpdateError::Integrity(
            "dữ liệu cập nhật không phải binary ELF hợp lệ".into(),
        ));
    }
    let dir = exe_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let tmp = dir.join(format!(".cliprune-update-{}.tmp", std::process::id()));
    let write_res = (|| -> io::Result<()> {
        let mut f = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&tmp)?;
        f.write_all(new_bytes)?;
        f.sync_all()?;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755))?;
        fs::rename(&tmp, exe_path)?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(UpdateError::Io(format!(
            "không thể ghi đè binary {}: {e}",
            exe_path.display()
        )));
    }
    Ok(())
}

fn find_extracted_binary(stage: &Path) -> Option<PathBuf> {
    let direct = stage.join("cliprune");
    if let Ok(m) = fs::symlink_metadata(&direct)
        && m.file_type().is_file()
    {
        return Some(direct);
    }
    let entries = fs::read_dir(stage).ok()?;
    for entry in entries.flatten() {
        let sub = entry.path().join("cliprune");
        if let Ok(m) = fs::symlink_metadata(&sub)
            && m.file_type().is_file()
        {
            return Some(sub);
        }
    }
    None
}

fn find_extracted_extension_dir(stage: &Path) -> Option<PathBuf> {
    let direct = stage.join("gnome-extension").join(EXT_UUID);
    if direct.is_dir() {
        return Some(direct);
    }
    let entries = fs::read_dir(stage).ok()?;
    for entry in entries.flatten() {
        let sub = entry.path().join("gnome-extension").join(EXT_UUID);
        if sub.is_dir() {
            return Some(sub);
        }
    }
    None
}

pub fn extract_and_apply_tarball_bytes(
    tarball_bytes: &[u8],
    expected_tarball_sha256: &str,
    expected_binary_sha256: Option<&str>,
    exe_path: &Path,
    ext_dir: &Path,
    update_extension: bool,
) -> Result<(bool, bool), UpdateError> {
    if tarball_bytes.len() > MAX_TARBALL_BYTES {
        return Err(UpdateError::Invalid("gói tarball vượt quá 128 MB".into()));
    }
    if !is_sha256_hex(expected_tarball_sha256) {
        return Err(UpdateError::Invalid(
            "expected_tarball_sha256 không hợp lệ".into(),
        ));
    }
    let actual_tar = sha256_hex(tarball_bytes);
    if !actual_tar.eq_ignore_ascii_case(expected_tarball_sha256) {
        return Err(UpdateError::Integrity(format!(
            "SHA-256 tarball không khớp (cần {expected_tarball_sha256}, thực tế {actual_tar})"
        )));
    }

    let stage = std::env::temp_dir().join(format!(
        "cliprune-update-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    fs::create_dir_all(&stage)?;
    let _ = fs::set_permissions(&stage, fs::Permissions::from_mode(0o700));
    let cleanup = || {
        let _ = fs::remove_dir_all(&stage);
    };

    let result = (|| -> Result<(bool, bool), UpdateError> {
        let tar_path = stage.join("release.tar.gz");
        fs::write(&tar_path, tarball_bytes)?;

        let extract_dir = stage.join("extracted");
        fs::create_dir_all(&extract_dir)?;
        let output = Command::new("tar")
            .args(["-xzf"])
            .arg(&tar_path)
            .args(["-C"])
            .arg(&extract_dir)
            .arg("--no-same-owner")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| UpdateError::Io(format!("không chạy được tar: {e}")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(UpdateError::Invalid(format!(
                "giải nén tarball thất bại: {}",
                stderr.trim()
            )));
        }

        let bin_path = find_extracted_binary(&extract_dir).ok_or_else(|| {
            UpdateError::Invalid("không tìm thấy binary cliprune trong tarball".into())
        })?;
        let new_bytes = fs::read(&bin_path)?;
        if let Some(expected_bin) = expected_binary_sha256 {
            let actual_bin = sha256_hex(&new_bytes);
            if !actual_bin.eq_ignore_ascii_case(expected_bin) {
                return Err(UpdateError::Integrity(format!(
                    "SHA-256 binary trong tarball không khớp (cần {expected_bin}, thực tế {actual_bin})"
                )));
            }
        }
        atomic_replace_executable(exe_path, &new_bytes)?;

        let mut ext_updated = false;
        let mut ext_symlink_skipped = false;
        if update_extension
            && let Ok(meta) = fs::symlink_metadata(ext_dir)
        {
            if meta.file_type().is_symlink() {
                ext_symlink_skipped = true;
            } else if meta.is_dir()
                && let Some(src_ext) = find_extracted_extension_dir(&extract_dir)
            {
                for name in EXT_FILES {
                    let src_file = src_ext.join(name);
                    if src_file.is_file() {
                        let dst_file = ext_dir.join(name);
                        let tmp_file = ext_dir.join(format!(".{name}.update-tmp"));
                        let data = fs::read(&src_file)?;
                        fs::write(&tmp_file, &data)?;
                        let _ = fs::set_permissions(&tmp_file, fs::Permissions::from_mode(0o644));
                        fs::rename(&tmp_file, &dst_file)?;
                    }
                }
                ext_updated = true;
            }
        }
        Ok((ext_updated, ext_symlink_skipped))
    })();

    cleanup();
    result
}

fn curl_download(url: &str, repo: &str, max_bytes: usize, max_time_secs: u32) -> Result<Vec<u8>, UpdateError> {
    validate_release_url(url, repo)?;
    let ua = format!("ClipRune/{CURRENT_VERSION}");
    let mut child = Command::new("curl")
        .args([
            "--proto",
            "=https",
            "--tlsv1.2",
            "--proto-redir",
            "=https",
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--connect-timeout",
            "10",
            "--max-time",
            &max_time_secs.to_string(),
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            &format!("User-Agent: {ua}"),
            url,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| UpdateError::Network(format!("không chạy được curl: {e}")))?;

    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| UpdateError::Network("không đọc được stdout của curl".into()))?;
    let mut buf = Vec::new();
    stdout
        .by_ref()
        .take((max_bytes + 1) as u64)
        .read_to_end(&mut buf)?;
    drop(stdout);
    if buf.len() > max_bytes {
        let _ = child.kill();
        let _ = child.wait();
        return Err(UpdateError::Invalid(format!(
            "phản hồi vượt giới hạn {} bytes",
            max_bytes
        )));
    }
    let output = child.wait_with_output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(UpdateError::Network(format!(
            "tải thất bại: {}",
            stderr.trim()
        )));
    }
    Ok(buf)
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    size: u64,
    browser_download_url: String,
}

fn summarize_notes(body: &str) -> String {
    body.lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with('>'))
        .unwrap_or("")
        .to_string()
}

pub fn check_for_update(
    exe_path: &Path,
    ext_dir: &Path,
    repo: &str,
) -> Result<Option<UpdateInfo>, UpdateError> {
    let api_url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let raw = curl_download(&api_url, repo, MAX_METADATA_BYTES, 20)?;
    let release: GhRelease = serde_json::from_slice(&raw)
        .map_err(|e| UpdateError::Invalid(format!("JSON release không hợp lệ: {e}")))?;

    let current = parse_semver(CURRENT_VERSION)
        .ok_or_else(|| UpdateError::Invalid(format!("phiên bản hiện tại lạ: {CURRENT_VERSION}")))?;
    let latest = parse_semver(&release.tag_name).ok_or_else(|| {
        UpdateError::Invalid(format!("tag release không hợp lệ: {}", release.tag_name))
    })?;
    if latest <= current {
        return Ok(None);
    }

    let arch = current_arch();
    let expected_tarball = format!("cliprune-{}-{arch}.tar.gz", release.tag_name);
    let tarball_asset = release
        .assets
        .iter()
        .find(|a| a.name == expected_tarball)
        .ok_or_else(|| {
            UpdateError::Invalid(format!("release {} thiếu file {expected_tarball}", release.tag_name))
        })?;
    validate_release_url(&tarball_asset.browser_download_url, repo)?;

    let exe_sha = sha256_file(exe_path)?;
    let ext_sha = hash_extension_dir(ext_dir)?;

    if let Some(manifest_asset) = release
        .assets
        .iter()
        .find(|a| a.name == "update-manifest.json")
        && let Ok(m_bytes) =
            curl_download(&manifest_asset.browser_download_url, repo, MAX_METADATA_BYTES, 20)
        && let Ok(manifest) = serde_json::from_slice::<UpdateManifest>(&m_bytes)
        && manifest.schema == 1
        && manifest.arch == arch
    {
        let (plan, extension_changed) =
            choose_update_plan(&exe_sha, ext_sha.as_deref(), &manifest);
        let (method, download_size) = match plan {
            UpdatePlan::DeltaPatch(ref p) => (UpdateMethod::DeltaPatch, p.size),
            UpdatePlan::FullTarball => (UpdateMethod::FullTarball, manifest.tarball.size),
        };
        return Ok(Some(UpdateInfo {
            current_version: CURRENT_VERSION.to_string(),
            latest_version: release
                .tag_name
                .trim_start_matches(['v', 'V'])
                .to_string(),
            tag: release.tag_name,
            release_url: release.html_url,
            notes_summary: summarize_notes(&release.body),
            method,
            download_size,
            extension_changed,
            manifest: Some(manifest),
            fallback_tarball_url: Some(tarball_asset.browser_download_url.clone()),
            fallback_tarball_sha256: None,
        }));
    }

    let sums_asset = release
        .assets
        .iter()
        .find(|a| a.name == "SHA256SUMS.txt")
        .ok_or_else(|| {
            UpdateError::Invalid(format!(
                "release {} thiếu cả update-manifest.json lẫn SHA256SUMS.txt",
                release.tag_name
            ))
        })?;
    let sums_bytes = curl_download(&sums_asset.browser_download_url, repo, MAX_METADATA_BYTES, 20)?;
    let sums_text = String::from_utf8_lossy(&sums_bytes);
    let tar_sha = parse_sha256sums(&sums_text, &expected_tarball).ok_or_else(|| {
        UpdateError::Integrity(format!(
            "không tìm thấy SHA-256 cho {expected_tarball} trong SHA256SUMS.txt"
        ))
    })?;

    Ok(Some(UpdateInfo {
        current_version: CURRENT_VERSION.to_string(),
        latest_version: release
            .tag_name
            .trim_start_matches(['v', 'V'])
            .to_string(),
        tag: release.tag_name,
        release_url: release.html_url,
        notes_summary: summarize_notes(&release.body),
        method: UpdateMethod::FullTarball,
        download_size: tarball_asset.size,
        extension_changed: false,
        manifest: None,
        fallback_tarball_url: Some(tarball_asset.browser_download_url.clone()),
        fallback_tarball_sha256: Some(tar_sha),
    }))
}

pub fn apply_update(
    info: &UpdateInfo,
    exe_path: &Path,
    ext_dir: &Path,
    repo: &str,
    on_stage: impl Fn(&str),
) -> Result<ApplyOutcome, UpdateError> {
    check_dir_writable(exe_path)?;

    if info.method == UpdateMethod::DeltaPatch
        && let Some(ref manifest) = info.manifest
    {
        let exe_sha = sha256_file(exe_path)?;
        let ext_sha = hash_extension_dir(ext_dir)?;
        let (plan, _) = choose_update_plan(&exe_sha, ext_sha.as_deref(), manifest);
        if let UpdatePlan::DeltaPatch(patch_entry) = plan {
            let patch_url = format!(
                "https://github.com/{repo}/releases/download/{}/{}",
                info.tag, patch_entry.asset
            );
            on_stage(&format!("Tải delta patch ({})...", patch_entry.asset));
            let delta_res = (|| -> Result<ApplyOutcome, UpdateError> {
                let patch_bytes = curl_download(&patch_url, repo, MAX_PATCH_BYTES, 90)?;
                let actual_patch_sha = sha256_hex(&patch_bytes);
                if !actual_patch_sha.eq_ignore_ascii_case(&patch_entry.sha256) {
                    return Err(UpdateError::Integrity(format!(
                        "SHA-256 patch không khớp (cần {}, thực tế {actual_patch_sha})",
                        patch_entry.sha256
                    )));
                }
                on_stage("Đang áp dụng delta patch...");
                let old_bytes = fs::read(exe_path)?;
                let new_bytes = apply_patch(&old_bytes, &patch_bytes, &manifest.binary_sha256)?;
                on_stage("Đang thay thế binary...");
                atomic_replace_executable(exe_path, &new_bytes)?;
                Ok(ApplyOutcome {
                    version: info.latest_version.clone(),
                    method: UpdateMethod::DeltaPatch,
                    extension_updated: false,
                    extension_symlink_skipped: false,
                })
            })();
            match delta_res {
                Ok(outcome) => return Ok(outcome),
                Err(err) => {
                    on_stage(&format!("Patch lỗi ({err}), chuyển sang tải bản đầy đủ..."));
                }
            }
        }
    }

    let (tar_url, tar_sha, bin_sha) = if let Some(ref manifest) = info.manifest {
        (
            format!(
                "https://github.com/{repo}/releases/download/{}/{}",
                info.tag, manifest.tarball.asset
            ),
            manifest.tarball.sha256.clone(),
            Some(manifest.binary_sha256.clone()),
        )
    } else if let (Some(url), Some(sha)) = (
        info.fallback_tarball_url.clone(),
        info.fallback_tarball_sha256.clone(),
    ) {
        (url, sha, None)
    } else {
        return Err(UpdateError::Invalid(
            "thiếu URL hoặc SHA-256 của gói cài đặt".into(),
        ));
    };

    on_stage("Đang tải bản đầy đủ...");
    let tar_bytes = curl_download(&tar_url, repo, MAX_TARBALL_BYTES, 120)?;
    on_stage("Đang kiểm tra SHA-256 & giải nén...");
    let (ext_updated, ext_symlink_skipped) = extract_and_apply_tarball_bytes(
        &tar_bytes,
        &tar_sha,
        bin_sha.as_deref(),
        exe_path,
        ext_dir,
        info.extension_changed,
    )?;
    Ok(ApplyOutcome {
        version: info.latest_version.clone(),
        method: UpdateMethod::FullTarball,
        extension_updated: ext_updated,
        extension_symlink_skipped: ext_symlink_skipped,
    })
}
