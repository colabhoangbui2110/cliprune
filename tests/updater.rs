use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use cliprune::classify::sha256_hex;
use cliprune::updater::{
    DEFAULT_REPO, ExtensionEntry, PatchEntry, TarballEntry, UpdateInfo, UpdateManifest,
    UpdateMethod, UpdatePlan, UpdateStatus, apply_patch, atomic_replace_executable,
    choose_update_plan, extract_and_apply_tarball_bytes, generate_patch, hash_extension_dir,
    parse_semver, parse_sha256sums, releases_url, validate_changelog_url, validate_release_url,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "cliprune-updater-{prefix}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fake_elf(tag: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(64 * 1024);
    out.extend_from_slice(b"\x7fELF\x02\x01\x01\x00");
    out.extend_from_slice(tag);
    for i in 0..4096u32 {
        out.extend_from_slice(&i.to_le_bytes());
    }
    out.extend_from_slice(tag);
    out
}

#[test]
fn semver_parses_and_orders_stable_and_prerelease() {
    let v16 = parse_semver("v0.1.6").unwrap();
    let v17_alpha = parse_semver("0.1.7-alpha.2").unwrap();
    let v17_beta = parse_semver("v0.1.7-beta.1").unwrap();
    let v17 = parse_semver("v0.1.7+build.42").unwrap();
    let v100 = parse_semver("V1.0.0").unwrap();

    assert!(v16 < v17_alpha);
    assert!(v17_alpha < v17_beta);
    assert!(v17_beta < v17);
    assert!(v17 < v100);
    assert!(parse_semver("0.1").is_none());
    assert!(parse_semver("v1.2.3-").is_none());
}

#[test]
fn validate_release_url_enforces_https_and_repo_allowlist() {
    assert!(validate_release_url(
        &format!("https://api.github.com/repos/{DEFAULT_REPO}/releases/latest"),
        DEFAULT_REPO
    )
    .is_ok());
    assert!(validate_release_url(
        &format!(
            "https://github.com/{DEFAULT_REPO}/releases/download/v0.1.7/cliprune-v0.1.7-linux-x86_64.tar.gz"
        ),
        DEFAULT_REPO
    )
    .is_ok());

    assert!(validate_release_url(
        &format!("http://github.com/{DEFAULT_REPO}/releases/download/v0.1.7/a.tar.gz"),
        DEFAULT_REPO
    )
    .is_err());
    assert!(validate_release_url(
        "https://evil.example/colabhoangbui2110/cliprune/releases/download/v0.1.7/a.tar.gz",
        DEFAULT_REPO
    )
    .is_err());
    assert!(validate_release_url(
        &format!("https://github.com/{DEFAULT_REPO}/releases/download/../evil"),
        DEFAULT_REPO
    )
    .is_err());
}

#[test]
fn parse_sha256sums_finds_matching_asset() {
    let h1 = "a".repeat(64);
    let h2 = "b".repeat(64);
    let text = format!("{h1}  cliprune-v0.1.6-linux-x86_64.tar.gz\n{h2} *dir/other.patch\n");
    assert_eq!(
        parse_sha256sums(&text, "cliprune-v0.1.6-linux-x86_64.tar.gz").as_deref(),
        Some(h1.as_str())
    );
    assert_eq!(
        parse_sha256sums(&text, "other.patch").as_deref(),
        Some(h2.as_str())
    );
    assert!(parse_sha256sums(&text, "missing.tar.gz").is_none());
}

#[test]
fn delta_patch_round_trip_and_tamper_rejection() {
    let old_bin = fake_elf(b"cliprune-0.1.6");
    let mut new_bin = fake_elf(b"cliprune-0.1.7");
    new_bin.extend_from_slice(b"extra-payload-for-0.1.7");
    let expected_sha = sha256_hex(&new_bin);

    let patch = generate_patch(&old_bin, &new_bin).unwrap();
    let patched = apply_patch(&old_bin, &patch, &expected_sha).unwrap();
    assert_eq!(patched, new_bin);

    // Wrong source binary must fail SHA-256 verification.
    let wrong_src = fake_elf(b"cliprune-0.0.1");
    assert!(apply_patch(&wrong_src, &patch, &expected_sha).is_err());

    // Wrong expected hash must fail integrity check.
    let wrong_sha = "0".repeat(64);
    assert!(apply_patch(&old_bin, &patch, &wrong_sha).is_err());

    // Corrupted patch must fail cleanly.
    let mut bad_patch = patch.clone();
    let mid = bad_patch.len() / 2;
    bad_patch[mid] ^= 0xff;
    assert!(apply_patch(&old_bin, &bad_patch, &expected_sha).is_err());
}

#[test]
fn choose_update_plan_uses_delta_when_matching_and_falls_back_on_mismatch_or_ext_change() {
    let manifest = UpdateManifest {
        schema: 1,
        version: "0.1.7".into(),
        tag: "v0.1.7".into(),
        arch: "linux-x86_64".into(),
        binary_sha256: "2".repeat(64),
        binary_size: 1000,
        tarball: TarballEntry {
            asset: "cliprune-v0.1.7-linux-x86_64.tar.gz".into(),
            sha256: "3".repeat(64),
            size: 500,
        },
        extension: ExtensionEntry {
            sha256: "e".repeat(64),
        },
        patches: vec![PatchEntry {
            from_version: "0.1.6".into(),
            from_sha256: "1".repeat(64),
            asset: "cliprune-v0.1.6-to-v0.1.7-linux-x86_64.patch".into(),
            sha256: "4".repeat(64),
            size: 50,
        }],
    };

    let (plan, ext_changed) =
        choose_update_plan(&"1".repeat(64), Some(&"e".repeat(64)), &manifest);
    assert!(!ext_changed);
    assert!(matches!(plan, UpdatePlan::DeltaPatch(_)));

    // No extension installed still qualifies for delta patch.
    let (plan_no_ext, ext_changed) = choose_update_plan(&"1".repeat(64), None, &manifest);
    assert!(!ext_changed);
    assert!(matches!(plan_no_ext, UpdatePlan::DeltaPatch(_)));

    // Mismatched binary hash falls back to full tarball.
    let (plan_mismatch, ext_changed) =
        choose_update_plan(&"9".repeat(64), Some(&"e".repeat(64)), &manifest);
    assert!(!ext_changed);
    assert_eq!(plan_mismatch, UpdatePlan::FullTarball);

    // Changed extension forces full tarball with extension_changed = true.
    let (plan_ext, ext_changed) =
        choose_update_plan(&"1".repeat(64), Some(&"f".repeat(64)), &manifest);
    assert!(ext_changed);
    assert_eq!(plan_ext, UpdatePlan::FullTarball);
}

#[test]
fn hash_extension_dir_is_deterministic_and_detects_edits() {
    let tmp = TempDir::new("ext-hash");
    assert_eq!(hash_extension_dir(&tmp.0).unwrap(), None);

    fs::write(tmp.0.join("extension.js"), "console.log('v1');\n").unwrap();
    fs::write(tmp.0.join("metadata.json"), "{\"uuid\":\"cliprune@cliprune.local\"}\n").unwrap();
    let h1 = hash_extension_dir(&tmp.0).unwrap().unwrap();
    let h2 = hash_extension_dir(&tmp.0).unwrap().unwrap();
    assert_eq!(h1, h2);

    fs::write(tmp.0.join("extension.js"), "console.log('v2');\n").unwrap();
    let h3 = hash_extension_dir(&tmp.0).unwrap().unwrap();
    assert_ne!(h1, h3);
}

#[test]
fn atomic_replace_executable_sets_0755_and_rejects_non_elf() {
    let tmp = TempDir::new("atomic-replace");
    let exe = tmp.0.join("cliprune");
    let orig = fake_elf(b"old");
    fs::write(&exe, &orig).unwrap();

    assert!(atomic_replace_executable(&exe, b"not-an-elf-payload").is_err());
    assert_eq!(fs::read(&exe).unwrap(), orig);

    let next = fake_elf(b"new");
    atomic_replace_executable(&exe, &next).unwrap();
    assert_eq!(fs::read(&exe).unwrap(), next);
    let mode = fs::metadata(&exe).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o755);
}

#[test]
fn extract_and_apply_tarball_updates_binary_and_respects_extension_symlink() {
    let tmp = TempDir::new("tarball-apply");
    let pkg = tmp.0.join("cliprune-v0.1.7-linux-x86_64");
    let pkg_ext = pkg.join("gnome-extension/cliprune@cliprune.local");
    fs::create_dir_all(&pkg_ext).unwrap();

    let new_bin = fake_elf(b"tarball-0.1.7");
    let bin_sha = sha256_hex(&new_bin);
    fs::write(pkg.join("cliprune"), &new_bin).unwrap();
    fs::write(pkg_ext.join("extension.js"), "ext-v2").unwrap();
    fs::write(pkg_ext.join("metadata.json"), "{\"version\":2}").unwrap();

    let tar_path = tmp.0.join("release.tar.gz");
    let status = Command::new("tar")
        .args(["-czf"])
        .arg(&tar_path)
        .args(["-C"])
        .arg(&tmp.0)
        .arg("cliprune-v0.1.7-linux-x86_64")
        .status()
        .unwrap();
    assert!(status.success());
    let tar_bytes = fs::read(&tar_path).unwrap();
    let tar_sha = sha256_hex(&tar_bytes);

    // Real directory extension gets updated.
    let target_exe = tmp.0.join("installed-cliprune");
    fs::write(&target_exe, fake_elf(b"old")).unwrap();
    let real_ext = tmp.0.join("real-ext");
    fs::create_dir_all(&real_ext).unwrap();
    fs::write(real_ext.join("extension.js"), "ext-v1").unwrap();

    let (ext_updated, symlink_skipped) = extract_and_apply_tarball_bytes(
        &tar_bytes,
        &tar_sha,
        Some(&bin_sha),
        &target_exe,
        &real_ext,
        true,
    )
    .unwrap();
    assert!(ext_updated);
    assert!(!symlink_skipped);
    assert_eq!(fs::read(&target_exe).unwrap(), new_bin);
    assert_eq!(fs::read_to_string(real_ext.join("extension.js")).unwrap(), "ext-v2");

    // Symlinked extension is preserved untouched.
    let sym_target = tmp.0.join("repo-ext");
    fs::create_dir_all(&sym_target).unwrap();
    fs::write(sym_target.join("extension.js"), "repo-dev").unwrap();
    let sym_ext = tmp.0.join("link-ext");
    std::os::unix::fs::symlink(&sym_target, &sym_ext).unwrap();

    let (ext_updated2, symlink_skipped2) = extract_and_apply_tarball_bytes(
        &tar_bytes,
        &tar_sha,
        Some(&bin_sha),
        &target_exe,
        &sym_ext,
        true,
    )
    .unwrap();
    assert!(!ext_updated2);
    assert!(symlink_skipped2);
    assert_eq!(fs::read_to_string(sym_target.join("extension.js")).unwrap(), "repo-dev");
}

#[test]
fn validate_changelog_url_and_status_url_work() {
    let base = releases_url(DEFAULT_REPO);
    let tag_url = format!("{base}/tag/v0.1.7");
    assert!(validate_changelog_url(&base, DEFAULT_REPO).is_ok());
    assert!(validate_changelog_url(&tag_url, DEFAULT_REPO).is_ok());

    assert!(validate_changelog_url("http://github.com/colabhoangbui2110/cliprune/releases", DEFAULT_REPO).is_err());
    assert!(validate_changelog_url("https://evil.example/releases/tag/v0.1.7", DEFAULT_REPO).is_err());
    assert!(validate_changelog_url(&format!("{base}/../admin"), DEFAULT_REPO).is_err());
    assert!(validate_changelog_url(&format!("{base}-evil"), DEFAULT_REPO).is_err());

    assert_eq!(UpdateStatus::Idle.changelog_url(DEFAULT_REPO), base);
    let avail = UpdateStatus::Available(UpdateInfo {
        current_version: "0.1.6".into(),
        latest_version: "0.1.7".into(),
        tag: "v0.1.7".into(),
        release_url: tag_url.clone(),
        notes_summary: String::new(),
        method: UpdateMethod::DeltaPatch,
        download_size: 100,
        extension_changed: false,
        manifest: None,
        fallback_tarball_url: None,
        fallback_tarball_sha256: None,
    });
    assert_eq!(avail.changelog_url(DEFAULT_REPO), tag_url);
}
