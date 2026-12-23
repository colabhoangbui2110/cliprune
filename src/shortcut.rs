use std::process::Command;

pub const MEDIA_KEYS_SCHEMA: &str = "org.gnome.settings-daemon.plugins.media-keys";
pub const CUSTOM_KB_SCHEMA: &str = "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding";
pub const CLIPRUNE_KB_PATH: &str =
    "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/cliprune-toggle/";
pub const DEFAULT_BINDING: &str = "<Alt>v";

pub const PRESET_BINDINGS: &[(&str, &str, &str)] = &[
    ("alt-v", "Alt+V", "<Alt>v"),
    ("ctrl-alt-v", "Ctrl+Alt+V", "<Control><Alt>v"),
    ("ctrl-shift-v", "Ctrl+Shift+V", "<Control><Shift>v"),
    ("super-shift-v", "Super+Shift+V", "<Super><Shift>v"),
];

pub fn parse_to_gsettings_binding(input: &str) -> Result<String, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("phím tắt không được để trống".into());
    }

    let mut tokens: Vec<&str> = Vec::new();
    let mut rest = trimmed;
    while rest.starts_with('<') {
        let Some(end) = rest.find('>') else {
            return Err(format!("thiếu dấu '>' trong '{trimmed}'"));
        };
        let mod_tok = rest[1..end].trim();
        if !mod_tok.is_empty() {
            tokens.push(mod_tok);
        }
        rest = rest[end + 1..].trim_start();
    }

    if rest.contains('+') {
        for part in rest.split('+') {
            let p = part.trim();
            if !p.is_empty() {
                tokens.push(p);
            }
        }
    } else if !rest.is_empty() {
        tokens.push(rest);
    }

    if tokens.is_empty() {
        return Err("phím tắt không hợp lệ".into());
    }

    let mut has_ctrl = false;
    let mut has_alt = false;
    let mut has_shift = false;
    let mut has_super = false;
    let mut key_name: Option<String> = None;

    for tok in tokens {
        match tok.to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "primary" => has_ctrl = true,
            "alt" => has_alt = true,
            "shift" => has_shift = true,
            "super" | "win" | "meta" | "mod4" => has_super = true,
            other => {
                if key_name.is_some() {
                    return Err(format!("chỉ hỗ trợ 1 phím chính (gặp thừa '{tok}')"));
                }
                let normalized = normalize_key_token(other)
                    .ok_or_else(|| format!("phím không được hỗ trợ: '{tok}'"))?;
                key_name = Some(normalized);
            }
        }
    }

    let Some(key) = key_name else {
        return Err("thiếu phím chính (vd: Alt+V, Ctrl+Alt+V)".into());
    };

    let is_fn_key = key.starts_with('F') && key.len() >= 2 && key[1..].chars().all(|c| c.is_ascii_digit());
    let has_mod = has_ctrl || has_alt || has_shift || has_super;
    if !has_mod && !is_fn_key {
        return Err("cần ít nhất 1 phím bổ trợ (Alt, Ctrl, Shift hoặc Super) trừ F1–F12".into());
    }

    let mut out = String::new();
    if has_ctrl {
        out.push_str("<Control>");
    }
    if has_alt {
        out.push_str("<Alt>");
    }
    if has_super {
        out.push_str("<Super>");
    }
    if has_shift {
        out.push_str("<Shift>");
    }
    out.push_str(&key);
    Ok(out)
}

fn normalize_key_token(lower: &str) -> Option<String> {
    if lower.len() == 1 {
        let ch = lower.chars().next()?;
        if ch.is_ascii_alphanumeric() {
            return Some(ch.to_string());
        }
        return match ch {
            '`' => Some("grave".into()),
            '-' => Some("minus".into()),
            '=' => Some("equal".into()),
            '/' => Some("slash".into()),
            '\\' => Some("backslash".into()),
            '[' => Some("bracketleft".into()),
            ']' => Some("bracketright".into()),
            ';' => Some("semicolon".into()),
            '\'' => Some("apostrophe".into()),
            ',' => Some("comma".into()),
            '.' => Some("period".into()),
            _ => None,
        };
    }

    if let Some(num) = lower.strip_prefix('f')
        && let Ok(n) = num.parse::<u8>()
        && (1..=12).contains(&n)
    {
        return Some(format!("F{n}"));
    }

    match lower {
        "space" => Some("space".into()),
        "tab" => Some("Tab".into()),
        "insert" | "ins" => Some("Insert".into()),
        "grave" => Some("grave".into()),
        "minus" => Some("minus".into()),
        "equal" => Some("equal".into()),
        "slash" => Some("slash".into()),
        "backslash" => Some("backslash".into()),
        "bracketleft" => Some("bracketleft".into()),
        "bracketright" => Some("bracketright".into()),
        "semicolon" => Some("semicolon".into()),
        "apostrophe" => Some("apostrophe".into()),
        "comma" => Some("comma".into()),
        "period" => Some("period".into()),
        _ => None,
    }
}

pub fn format_binding_display(binding: &str) -> String {
    let trimmed = binding.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut parts: Vec<String> = Vec::new();
    let mut rest = trimmed;
    while rest.starts_with('<') {
        let Some(end) = rest.find('>') else {
            return trimmed.to_string();
        };
        let mod_lower = rest[1..end].trim().to_ascii_lowercase();
        let label = match mod_lower.as_str() {
            "control" | "ctrl" | "primary" => "Ctrl",
            "alt" => "Alt",
            "shift" => "Shift",
            "super" | "meta" | "mod4" | "win" => "Super",
            other => other,
        };
        parts.push(label.to_string());
        rest = rest[end + 1..].trim_start();
    }
    if !rest.is_empty() {
        let key_display = match rest.to_ascii_lowercase().as_str() {
            "space" => "Space".to_string(),
            s if s.len() == 1 => s.to_ascii_uppercase(),
            s if s.starts_with('f') && s[1..].chars().all(|c| c.is_ascii_digit()) => {
                s.to_ascii_uppercase()
            }
            _ => rest.to_string(),
        };
        parts.push(key_display);
    }
    parts.join("+")
}

pub fn parse_gsettings_strv(raw: &str) -> Vec<String> {
    let mut s = raw.trim();
    if let Some(after) = s.strip_prefix("@as") {
        s = after.trim();
    }
    let Some(inner) = s.strip_prefix('[').and_then(|v| v.strip_suffix(']')) else {
        return Vec::new();
    };
    let inner = inner.trim();
    if inner.is_empty() {
        return Vec::new();
    }
    inner
        .split(',')
        .map(|item| item.trim().trim_matches('\'').trim_matches('"').to_string())
        .filter(|item| !item.is_empty())
        .collect()
}

pub fn ensure_path_in_strv(mut items: Vec<String>, path: &str) -> Vec<String> {
    if !items.iter().any(|p| p == path) {
        items.push(path.to_string());
    }
    items
}

pub fn format_gsettings_strv(items: &[String]) -> String {
    if items.is_empty() {
        return "@as []".into();
    }
    let inner = items
        .iter()
        .map(|item| format!("'{item}'"))
        .collect::<Vec<_>>()
        .join(", ");
    format!("[{inner}]")
}

fn gsettings_get(schema_path: &str, key: &str) -> Result<String, String> {
    let out = Command::new("gsettings")
        .args(["get", schema_path, key])
        .output()
        .map_err(|e| format!("không gọi được gsettings: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn gsettings_set(schema_path: &str, key: &str, value: &str) -> Result<(), String> {
    let out = Command::new("gsettings")
        .args(["set", schema_path, key, value])
        .output()
        .map_err(|e| format!("không gọi được gsettings: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(())
}

pub fn read_gnome_binding() -> Option<String> {
    let schema_path = format!("{CUSTOM_KB_SCHEMA}:{CLIPRUNE_KB_PATH}");
    let raw = gsettings_get(&schema_path, "binding").ok()?;
    let val = raw.trim().trim_matches('\'').trim();
    if val.is_empty() || val.eq_ignore_ascii_case("disabled") {
        None
    } else {
        Some(val.to_string())
    }
}

pub fn apply_gnome_binding(input: &str, toggle_cmd: &str) -> Result<String, String> {
    let canonical = parse_to_gsettings_binding(input)?;
    let existing_raw = gsettings_get(MEDIA_KEYS_SCHEMA, "custom-keybindings")?;
    let updated = ensure_path_in_strv(parse_gsettings_strv(&existing_raw), CLIPRUNE_KB_PATH);
    gsettings_set(
        MEDIA_KEYS_SCHEMA,
        "custom-keybindings",
        &format_gsettings_strv(&updated),
    )?;

    let schema_path = format!("{CUSTOM_KB_SCHEMA}:{CLIPRUNE_KB_PATH}");
    gsettings_set(&schema_path, "name", "ClipRune Toggle")?;
    gsettings_set(&schema_path, "command", toggle_cmd)?;
    gsettings_set(&schema_path, "binding", &canonical)?;
    Ok(canonical)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_human_and_gnome_bindings_and_rejects_unsafe_inputs() {
        assert_eq!(parse_to_gsettings_binding("Alt+V").unwrap(), "<Alt>v");
        assert_eq!(
            parse_to_gsettings_binding("Ctrl + Alt + V").unwrap(),
            "<Control><Alt>v"
        );
        assert_eq!(
            parse_to_gsettings_binding("Win+Shift+V").unwrap(),
            "<Super><Shift>v"
        );
        assert_eq!(
            parse_to_gsettings_binding("<Primary><Shift>v").unwrap(),
            "<Control><Shift>v"
        );
        assert_eq!(parse_to_gsettings_binding("<Alt>v").unwrap(), "<Alt>v");
        assert_eq!(parse_to_gsettings_binding("f9").unwrap(), "F9");
        assert_eq!(
            parse_to_gsettings_binding("Ctrl+Space").unwrap(),
            "<Control>space"
        );

        assert!(parse_to_gsettings_binding("").is_err());
        assert!(parse_to_gsettings_binding("v").is_err());
        assert!(parse_to_gsettings_binding("Alt+").is_err());
        assert!(parse_to_gsettings_binding("Alt+UnknownKey").is_err());
        assert!(parse_to_gsettings_binding("Alt+V+C").is_err());
    }

    #[test]
    fn formats_bindings_for_display() {
        assert_eq!(format_binding_display("<Alt>v"), "Alt+V");
        assert_eq!(format_binding_display("<Control><Alt>v"), "Ctrl+Alt+V");
        assert_eq!(format_binding_display("<Primary><Shift>v"), "Ctrl+Shift+V");
        assert_eq!(format_binding_display("<Super><Shift>h"), "Super+Shift+H");
        assert_eq!(format_binding_display("<Control>space"), "Ctrl+Space");
    }

    #[test]
    fn preserves_existing_custom_keybindings_in_strv() {
        assert!(parse_gsettings_strv("@as []").is_empty());
        assert!(parse_gsettings_strv("[]").is_empty());
        let existing = parse_gsettings_strv(
            "['/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/shutter-select/', \
              '/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/copyq-toggle/']",
        );
        let updated = ensure_path_in_strv(existing, CLIPRUNE_KB_PATH);
        assert_eq!(updated.len(), 3);
        let updated_again = ensure_path_in_strv(updated, CLIPRUNE_KB_PATH);
        assert_eq!(updated_again.len(), 3);
        let serialized = format_gsettings_strv(&updated_again);
        assert!(serialized.contains("shutter-select/"));
        assert!(serialized.contains("copyq-toggle/"));
        assert!(serialized.contains("cliprune-toggle/"));
    }
}
