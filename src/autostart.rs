use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

pub fn default_autostart_dir() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg).join("autostart");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".config/autostart");
    }
    PathBuf::from(".config/autostart")
}

pub fn desktop_file_path(autostart_dir: &Path) -> PathBuf {
    autostart_dir.join("cliprune.desktop")
}

pub fn is_enabled(autostart_dir: &Path) -> bool {
    desktop_file_path(autostart_dir).is_file()
}

fn escape_exec_arg(arg: &str) -> String {
    let needs_quote = arg.is_empty()
        || arg.chars().any(|c| {
            c.is_whitespace()
                || matches!(
                    c,
                    '"' | '\'' | '\\' | '$' | '`' | '>' | '<' | '~' | '|' | '&' | ';' | '*' | '?'
                        | '#' | '(' | ')'
                )
        });
    if !needs_quote {
        return arg.to_string();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    for ch in arg.chars() {
        if matches!(ch, '"' | '`' | '$' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

pub fn render_desktop_entry(exe_path: &Path) -> String {
    let exec = escape_exec_arg(&exe_path.to_string_lossy());
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=ClipRune\n\
         Comment=Native Linux clipboard manager\n\
         Exec={exec} daemon\n\
         Icon=edit-paste\n\
         Terminal=false\n\
         Categories=Utility;\n\
         X-GNOME-Autostart-enabled=true\n"
    )
}

pub fn set_enabled(autostart_dir: &Path, exe_path: &Path, enabled: bool) -> io::Result<()> {
    let path = desktop_file_path(autostart_dir);
    if !enabled {
        return match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        };
    }

    fs::create_dir_all(autostart_dir)?;
    let content = render_desktop_entry(exe_path);
    let tmp = path.with_extension("desktop.tmp");
    {
        let mut f = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&tmp)?;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o644))?;
        f.write_all(content.as_bytes())?;
        f.sync_all()?;
    }
    fs::rename(&tmp, &path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "cliprune-autostart-{}-{n}",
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

    #[test]
    fn enables_quotes_spaces_and_disables_idempotently() {
        let tmp = TempDir::new();
        assert!(!is_enabled(&tmp.0));

        let plain_exe = Path::new("/usr/local/bin/cliprune");
        set_enabled(&tmp.0, plain_exe, true).unwrap();
        assert!(is_enabled(&tmp.0));
        let body = fs::read_to_string(desktop_file_path(&tmp.0)).unwrap();
        assert!(body.contains("Exec=/usr/local/bin/cliprune daemon\n"));
        assert!(body.contains("X-GNOME-Autostart-enabled=true\n"));

        let spaced_exe = Path::new("/home/user/My Apps/cliprune");
        set_enabled(&tmp.0, spaced_exe, true).unwrap();
        let body2 = fs::read_to_string(desktop_file_path(&tmp.0)).unwrap();
        assert!(body2.contains("Exec=\"/home/user/My Apps/cliprune\" daemon\n"));

        set_enabled(&tmp.0, spaced_exe, false).unwrap();
        assert!(!is_enabled(&tmp.0));
        // Disabling again is a safe no-op.
        set_enabled(&tmp.0, spaced_exe, false).unwrap();
    }
}
