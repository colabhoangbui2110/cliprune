use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipKind {
    Text,
    Code,
    Link,
    Color,
    Image,
    File,
}

impl ClipKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Code => "code",
            Self::Link => "link",
            Self::Color => "color",
            Self::Image => "image",
            Self::File => "file",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "code" => Self::Code,
            "link" => Self::Link,
            "color" => Self::Color,
            "image" => Self::Image,
            "file" => Self::File,
            _ => Self::Text,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Code => "Code",
            Self::Link => "Link",
            Self::Color => "Color",
            Self::Image => "Image",
            Self::File => "File",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Classification {
    pub kind: ClipKind,
    pub preview_meta: String,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

pub fn parse_color_rgba(input: &str) -> Option<[u8; 4]> {
    let trimmed = input.trim();
    if let Some(hex) = trimmed.strip_prefix('#') {
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        return match hex.len() {
            3 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                Some([r, g, b, 255])
            }
            6 => Some([
                u8::from_str_radix(&hex[0..2], 16).ok()?,
                u8::from_str_radix(&hex[2..4], 16).ok()?,
                u8::from_str_radix(&hex[4..6], 16).ok()?,
                255,
            ]),
            8 => Some([
                u8::from_str_radix(&hex[0..2], 16).ok()?,
                u8::from_str_radix(&hex[2..4], 16).ok()?,
                u8::from_str_radix(&hex[4..6], 16).ok()?,
                u8::from_str_radix(&hex[6..8], 16).ok()?,
            ]),
            _ => None,
        };
    }

    let lower = trimmed.to_ascii_lowercase();
    if let Some(inner) = lower
        .strip_prefix("rgb(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        if parts.len() != 3 {
            return None;
        }
        return Some([
            parts[0].parse::<u8>().ok()?,
            parts[1].parse::<u8>().ok()?,
            parts[2].parse::<u8>().ok()?,
            255,
        ]);
    }
    if let Some(inner) = lower
        .strip_prefix("rgba(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        if parts.len() != 4 {
            return None;
        }
        let a = parts[3].parse::<f32>().ok()?;
        if !(0.0..=1.0).contains(&a) {
            return None;
        }
        return Some([
            parts[0].parse::<u8>().ok()?,
            parts[1].parse::<u8>().ok()?,
            parts[2].parse::<u8>().ok()?,
            (a * 255.0).round() as u8,
        ]);
    }
    None
}

pub fn extract_domain(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.contains(char::is_whitespace) {
        return None;
    }
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))?;
    let host_port = rest.split(['/', '?', '#']).next()?;
    if host_port.is_empty() {
        return None;
    }
    let host = host_port
        .rsplit_once('@')
        .map_or(host_port, |(_, after)| after);
    let domain = if host.starts_with('[') {
        host
    } else {
        host.split(':').next()?
    };
    if domain.is_empty() || !(domain.contains('.') || domain == "localhost") {
        return None;
    }
    Some(domain.to_string())
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub const GNOME_COPIED_FILES_MIME: &str = "x-special/gnome-copied-files";
pub const URI_LIST_MIME: &str = "text/uri-list";

fn strip_local_file_uri_path(uri: &str) -> Option<&str> {
    if uri.len() < 8 || !uri[..7].eq_ignore_ascii_case("file://") {
        return None;
    }
    let rest = &uri[7..];
    if rest.starts_with('/') {
        Some(rest)
    } else if rest.len() > 9
        && rest[..9].eq_ignore_ascii_case("localhost")
        && rest.as_bytes()[9] == b'/'
    {
        Some(&rest[9..])
    } else {
        None
    }
}

pub fn normalize_file_uris(raw: &str) -> Vec<String> {
    raw.lines()
        .map(str::trim)
        .filter(|line| {
            !line.is_empty()
                && !line.starts_with('#')
                && !line.eq_ignore_ascii_case("copy")
                && !line.eq_ignore_ascii_case("cut")
        })
        .filter(|line| strip_local_file_uri_path(line).is_some())
        .map(|line| {
            if line.starts_with("file://") {
                line.to_string()
            } else {
                format!("file://{}", &line[7..])
            }
        })
        .collect()
}

pub fn decode_file_uri_paths(raw: &str) -> Vec<String> {
    normalize_file_uris(raw)
        .into_iter()
        .filter_map(|uri| {
            let path = strip_local_file_uri_path(&uri)?;
            let trimmed = if path.len() > 1 {
                path.trim_end_matches('/')
            } else {
                path
            };
            let decoded = percent_decode(trimmed);
            (!decoded.is_empty()).then_some(decoded)
        })
        .collect()
}

pub fn parse_file_uris(uri_list: &str) -> Vec<String> {
    decode_file_uri_paths(uri_list)
        .into_iter()
        .map(|decoded| {
            decoded
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or(&decoded)
                .to_string()
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileClipboardPayloads {
    pub canonical_uris: String,
    pub canonical_hash: String,
    pub gnome_copied_files: Vec<u8>,
    pub uri_list: Vec<u8>,
    pub plain_paths: String,
    pub plain_hash: String,
}

pub fn build_file_clipboard_payloads(raw: &str) -> Option<FileClipboardPayloads> {
    let uris = normalize_file_uris(raw);
    if uris.is_empty() {
        return None;
    }
    let canonical_uris = uris.join("\n");
    let canonical_hash = sha256_hex(canonical_uris.as_bytes());
    let gnome_copied_files = format!("copy\n{canonical_uris}").into_bytes();
    let uri_list = format!("{}\r\n", uris.join("\r\n")).into_bytes();
    let plain_paths = decode_file_uri_paths(&canonical_uris).join("\n");
    let plain_hash = sha256_hex(plain_paths.as_bytes());
    Some(FileClipboardPayloads {
        canonical_uris,
        canonical_hash,
        gnome_copied_files,
        uri_list,
        plain_paths,
        plain_hash,
    })
}

fn looks_like_json(trimmed: &str) -> bool {
    let paired = (trimmed.starts_with('{') && trimmed.ends_with('}'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']'));
    paired && serde_json::from_str::<serde_json::Value>(trimmed).is_ok()
}

fn looks_like_code(trimmed: &str) -> bool {
    if looks_like_json(trimmed) {
        return true;
    }
    let mut signals = 0u32;
    let lines: Vec<&str> = trimmed.lines().collect();
    if trimmed.contains('{') && trimmed.contains('}') {
        signals += 1;
    }
    if [
        "fn ", "pub ", "def ", "const ", "let ", "var ", "import ", "class ", "SELECT ", "INSERT ",
        "UPDATE ", "DELETE ", "FROM ", "WHERE ", "return ", "func ", "package ", "#include",
    ]
    .iter()
    .any(|kw| trimmed.contains(kw))
    {
        signals += 1;
    }
    if ["=>", "::", "->", "==", "!=", "&&", "||"]
        .iter()
        .any(|op| trimmed.contains(op))
    {
        signals += 1;
    }
    if lines.iter().any(|l| l.trim_end().ends_with(';')) {
        signals += 1;
    }
    if lines
        .iter()
        .filter(|l| l.starts_with("  ") || l.starts_with('\t'))
        .count()
        >= 1
        && lines.len() >= 2
    {
        signals += 1;
    }
    signals >= 2
}

pub fn classify_text(text: &str) -> Classification {
    let trimmed = text.trim();
    if parse_color_rgba(trimmed).is_some() {
        return Classification {
            kind: ClipKind::Color,
            preview_meta: trimmed.to_string(),
        };
    }
    if !trimmed.contains('\n')
        && let Some(domain) = extract_domain(trimmed)
    {
        return Classification {
            kind: ClipKind::Link,
            preview_meta: domain,
        };
    }
    if looks_like_code(trimmed) {
        let lines = text.lines().count().max(1);
        return Classification {
            kind: ClipKind::Code,
            preview_meta: format!("{lines} dòng"),
        };
    }
    let lines = text.lines().count().max(1);
    let chars = text.chars().count();
    let preview_meta = if lines > 1 {
        format!("{lines} dòng · {chars} ký tự")
    } else {
        format!("{chars} ký tự")
    };
    Classification {
        kind: ClipKind::Text,
        preview_meta,
    }
}

pub fn classify_file_uris(uri_list: &str) -> Classification {
    let names = parse_file_uris(uri_list);
    let count = names.len();
    let preview_meta = match names.first() {
        Some(first) if count == 1 => format!("1 file · {first}"),
        Some(first) => format!("{count} files · {first}"),
        None => "0 files".to_string(),
    };
    Classification {
        kind: ClipKind::File,
        preview_meta,
    }
}

pub fn format_bytes(byte_size: usize) -> String {
    if byte_size >= 1024 * 1024 {
        format!("{:.1} MB", byte_size as f64 / (1024.0 * 1024.0))
    } else if byte_size >= 1024 {
        format!("{} KB", (byte_size + 512) / 1024)
    } else {
        format!("{byte_size} B")
    }
}

pub fn source_display_name(source_app: Option<&str>, source_app_id: Option<&str>) -> Option<String> {
    if let Some(name) = source_app.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(name.to_string());
    }
    let id = source_app_id.map(str::trim).filter(|s| !s.is_empty())?;
    let stripped = id.strip_suffix(".desktop").unwrap_or(id);
    Some(stripped.to_string())
}

const SECRET_PREFIXES: &[&str] = &[
    "sk_live_",
    "sk_test_",
    "sk-proj-",
    "sk-ant-",
    "sk-",
    "github_pat_",
    "ghp_",
    "gho_",
    "ghs_",
    "ghr_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "xapp-",
    "AKIA",
    "AIza",
    "ya29.",
];

const SECRET_KV_KEYS: &[&str] = &[
    "password",
    "passwd",
    "pwd",
    "secret",
    "api_key",
    "apikey",
    "access_token",
    "auth_token",
    "refresh_token",
    "private_key",
    "client_secret",
    "bot_token",
];

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+' | '/')
}

fn luhn_valid(digits: &str) -> bool {
    let mut sum = 0u32;
    let mut dbl = false;
    for b in digits.bytes().rev() {
        if !b.is_ascii_digit() {
            return false;
        }
        let mut d = (b - b'0') as u32;
        if dbl {
            d *= 2;
            if d > 9 {
                d -= 9;
            }
        }
        sum += d;
        dbl = !dbl;
    }
    sum.is_multiple_of(10)
}

fn looks_like_card_number(trimmed: &str) -> bool {
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_digit() || c == ' ' || c == '-')
    {
        return false;
    }
    let digits: String = trimmed.chars().filter(char::is_ascii_digit).collect();
    (13..=19).contains(&digits.len()) && luhn_valid(&digits)
}

fn looks_like_jwt(token: &str) -> bool {
    if token.len() < 24 || !token.starts_with("eyJ") {
        return false;
    }
    let parts: Vec<&str> = token.split('.').collect();
    parts.len() == 3 && parts.iter().all(|p| p.len() >= 4 && p.chars().all(is_token_char))
}

fn is_secret_token(tok: &str) -> bool {
    let cleaned = tok.trim_matches(|c: char| !is_token_char(c));
    if looks_like_jwt(cleaned) {
        return true;
    }
    SECRET_PREFIXES.iter().any(|pref| {
        cleaned
            .strip_prefix(pref)
            .is_some_and(|rest| rest.len() >= 12 && rest.chars().all(is_token_char))
    })
}

fn split_secret_kv(line: &str) -> Option<(&str, &str)> {
    let (sep_idx, sep_len) = match (line.find('='), line.find(':')) {
        (Some(a), Some(b)) => {
            if a < b {
                (a, 1)
            } else {
                (b, 1)
            }
        }
        (Some(a), None) => (a, 1),
        (None, Some(b)) => (b, 1),
        (None, None) => return None,
    };
    let lhs = &line[..sep_idx];
    let rhs = &line[sep_idx + sep_len..];
    let key_norm = lhs
        .trim()
        .trim_matches(|c| matches!(c, '"' | '\''))
        .to_ascii_lowercase();
    let matches_key = SECRET_KV_KEYS
        .iter()
        .any(|k| key_norm == *k || key_norm.ends_with(&format!("_{k}")) || key_norm.ends_with(&format!("-{k}")));
    if !matches_key {
        return None;
    }
    let val_trimmed = rhs.trim().trim_matches(|c| matches!(c, '"' | '\'' | ',' | ';'));
    if val_trimmed.len() >= 4 {
        Some((&line[..sep_idx + sep_len], rhs))
    } else {
        None
    }
}

fn mask_token(tok: &str) -> String {
    let chars: Vec<char> = tok.chars().collect();
    if chars.len() <= 6 {
        return "••••••".to_string();
    }
    let head: String = chars.iter().take(4).collect();
    let tail: String = chars.iter().skip(chars.len() - 2).collect();
    format!("{head}••••••••{tail}")
}

fn mask_line(line: &str) -> (String, bool) {
    let trimmed = line.trim();
    if looks_like_card_number(trimmed) {
        let digits: String = trimmed.chars().filter(char::is_ascii_digit).collect();
        let last4 = &digits[digits.len() - 4..];
        return (format!("•••• •••• •••• {last4}"), true);
    }

    if let Some((prefix, _rhs)) = split_secret_kv(line) {
        return (format!("{prefix} ••••••••"), true);
    }

    // Handle "Bearer <token>" (case-insensitive)
    let lower = line.to_ascii_lowercase();
    if let Some(pos) = lower.find("bearer ") {
        let after = &line[pos + 7..];
        let tok_len = after
            .find(|c: char| !is_token_char(c))
            .unwrap_or(after.len());
        if tok_len >= 12 {
            let masked = format!(
                "{}{}{}",
                &line[..pos + 7],
                mask_token(&after[..tok_len]),
                &after[tok_len..]
            );
            return (masked, true);
        }
    }

    let mut changed = false;
    let mut out = String::with_capacity(line.len());
    let mut idx = 0;
    while idx < line.len() {
        let rest = &line[idx..];
        let ch = rest.chars().next().unwrap();
        if is_token_char(ch) {
            let end = rest
                .find(|c: char| !is_token_char(c))
                .unwrap_or(rest.len());
            let tok = &rest[..end];
            if is_secret_token(tok) {
                out.push_str(&mask_token(tok));
                changed = true;
            } else {
                out.push_str(tok);
            }
            idx += end;
        } else {
            out.push(ch);
            idx += ch.len_utf8();
        }
    }
    (out, changed)
}

const VAULT_SOURCE_TOKENS: &[&str] = &[
    "keepass",
    "bitwarden",
    "1password",
    "protonpass",
    "proton pass",
    "proton-pass",
    "enpass",
    "dashlane",
    "lastpass",
    "nordpass",
    "authy",
    "ente auth",
    "ente-auth",
    "seahorse",
    "world.secrets",
    "gnome-secrets",
];

pub fn is_secret_source_app(source_app: Option<&str>, source_app_id: Option<&str>) -> bool {
    for raw in [source_app, source_app_id].into_iter().flatten() {
        let lower = raw.trim().to_ascii_lowercase();
        if lower.is_empty() {
            continue;
        }
        let stripped = lower.strip_suffix(".desktop").unwrap_or(&lower);
        if matches!(stripped, "secrets" | "passwords and keys") {
            return true;
        }
        if VAULT_SOURCE_TOKENS.iter().any(|tok| lower.contains(tok)) {
            return true;
        }
    }
    false
}

fn shannon_entropy(s: &str) -> f64 {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return 0.0;
    }
    let mut freq = [0u32; 128];
    for &b in bytes {
        if (b as usize) < 128 {
            freq[b as usize] += 1;
        }
    }
    let len = bytes.len() as f64;
    let mut h = 0.0;
    for &count in &freq {
        if count > 0 {
            let p = count as f64 / len;
            h -= p * p.log2();
        }
    }
    h
}

fn looks_like_email(s: &str) -> bool {
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    if domain.contains('@') || local.is_empty() || domain.is_empty() {
        return false;
    }
    if !local
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'))
    {
        return false;
    }
    if !domain
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
    {
        return false;
    }
    let Some((_, tld)) = domain.rsplit_once('.') else {
        return false;
    };
    (2..=12).contains(&tld.len()) && tld.bytes().all(|b| b.is_ascii_alphabetic())
}

fn looks_like_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 36 {
        return false;
    }
    for (i, &ch) in b.iter().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            if ch != b'-' {
                return false;
            }
        } else if !ch.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

fn looks_like_iso_timestamp(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() < 19 {
        return false;
    }
    b[0..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-'
        && b[8..10].iter().all(u8::is_ascii_digit)
        && matches!(b[10], b'T' | b't')
        && b[11..13].iter().all(u8::is_ascii_digit)
        && b[13] == b':'
        && b[14..16].iter().all(u8::is_ascii_digit)
        && b[16] == b':'
        && b[17..19].iter().all(u8::is_ascii_digit)
}

fn looks_like_all_caps_env(s: &str) -> bool {
    let Some((lhs, rhs)) = s.split_once('=') else {
        return false;
    };
    !rhs.is_empty()
        && lhs.len() >= 2
        && lhs.as_bytes()[0].is_ascii_uppercase()
        && lhs
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

fn looks_like_simple_call(s: &str) -> bool {
    if !s.ends_with(')') {
        return false;
    }
    let Some((ident, rest)) = s.split_once('(') else {
        return false;
    };
    if ident.is_empty() || rest.is_empty() {
        return false;
    }
    let first = ident.as_bytes()[0];
    (first.is_ascii_alphabetic() || first == b'_')
        && ident
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.'))
}

fn is_password_symbol(b: u8) -> bool {
    !b.is_ascii_alphanumeric() && !matches!(b, b'-' | b'_' | b'.' | b':' | b'/')
}

pub fn looks_like_standalone_password(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.contains('\n')
        || trimmed.chars().any(char::is_whitespace)
        || !trimmed.is_ascii()
        || !(8..=64).contains(&trimmed.len())
        || !trimmed.bytes().all(|b| (0x21..=0x7e).contains(&b))
    {
        return false;
    }
    if parse_color_rgba(trimmed).is_some()
        || trimmed.contains("://")
        || extract_domain(trimmed).is_some()
        || looks_like_email(trimmed)
        || looks_like_uuid(trimmed)
        || looks_like_iso_timestamp(trimmed)
        || looks_like_all_caps_env(trimmed)
        || looks_like_simple_call(trimmed)
        || trimmed.starts_with('/')
        || trimmed.starts_with("./")
        || trimmed.starts_with("../")
        || trimmed.starts_with("~/")
        || trimmed.starts_with("--")
        || trimmed.contains('\\')
        || trimmed.bytes().filter(|&b| b == b'/').count() >= 2
        || trimmed.ends_with(';')
        || trimmed.contains("::")
        || trimmed.contains("=>")
        || trimmed.contains("->")
        || trimmed.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return false;
    }

    let mut has_lower = false;
    let mut has_upper = false;
    let mut has_digit = false;
    let mut has_pwd_sym = false;
    let mut alpha_count = 0usize;
    for &b in trimmed.as_bytes() {
        if b.is_ascii_lowercase() {
            has_lower = true;
            alpha_count += 1;
        } else if b.is_ascii_uppercase() {
            has_upper = true;
            alpha_count += 1;
        } else if b.is_ascii_digit() {
            has_digit = true;
        } else if is_password_symbol(b) {
            has_pwd_sym = true;
        }
    }
    let h = shannon_entropy(trimmed);
    let classes =
        usize::from(has_lower) + usize::from(has_upper) + usize::from(has_digit) + usize::from(has_pwd_sym);

    if has_pwd_sym {
        return alpha_count >= 2 && classes >= 3 && h >= 2.7;
    }

    if trimmed.bytes().all(|b| b.is_ascii_alphanumeric()) {
        if trimmed.len() < 10 || !(has_lower && has_upper && has_digit) || h < 3.25 {
            return false;
        }
        let no_trailing_digits = trimmed.trim_end_matches(|c: char| c.is_ascii_digit());
        if !no_trailing_digits.bytes().any(|b| b.is_ascii_digit()) {
            return false;
        }
        let mut transitions = 0usize;
        let class_of = |b: u8| {
            if b.is_ascii_lowercase() {
                0u8
            } else if b.is_ascii_uppercase() {
                1u8
            } else {
                2u8
            }
        };
        let mut prev = class_of(trimmed.as_bytes()[0]);
        for &b in &trimmed.as_bytes()[1..] {
            let cur = class_of(b);
            if cur != prev {
                transitions += 1;
                prev = cur;
            }
        }
        return transitions >= 5;
    }

    false
}

pub fn is_sensitive_text(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.contains("-----BEGIN ") && trimmed.contains("PRIVATE KEY-----") {
        return true;
    }
    if trimmed.lines().any(|line| mask_line(line).1) {
        return true;
    }
    !trimmed.contains('\n') && looks_like_standalone_password(trimmed)
}

pub fn mask_sensitive_text(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.contains("-----BEGIN ") && trimmed.contains("PRIVATE KEY-----") {
        let header = trimmed
            .lines()
            .find(|l| l.contains("-----BEGIN "))
            .unwrap_or("-----BEGIN PRIVATE KEY-----");
        return format!("{header}\n•••••••••••• (đã che private key)");
    }
    if !trimmed.contains('\n') && !mask_line(trimmed).1 && looks_like_standalone_password(trimmed) {
        return "••••••••".to_string();
    }
    text.lines()
        .map(|line| mask_line(line).0)
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn classify_image(
    width: Option<u32>,
    height: Option<u32>,
    byte_size: usize,
) -> Classification {
    let size = format_bytes(byte_size);
    let preview_meta = match (width, height) {
        (Some(w), Some(h)) => format!("PNG · {w}×{h} · {size}"),
        _ => format!("PNG · {size}"),
    };
    Classification {
        kind: ClipKind::Image,
        preview_meta,
    }
}

pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    if max_chars == 1 {
        return "…".to_string();
    }
    let mut out: String = text.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

pub fn fold_vietnamese(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.to_lowercase().chars() {
        if ('\u{0300}'..='\u{036f}').contains(&ch) {
            continue;
        }
        let mapped = match ch {
            'à' | 'á' | 'ả' | 'ã' | 'ạ' | 'ă' | 'ằ' | 'ắ' | 'ẳ' | 'ẵ' | 'ặ' | 'â' | 'ầ' | 'ấ'
            | 'ẩ' | 'ẫ' | 'ậ' => 'a',
            'è' | 'é' | 'ẻ' | 'ẽ' | 'ẹ' | 'ê' | 'ề' | 'ế' | 'ể' | 'ễ' | 'ệ' => 'e',
            'ì' | 'í' | 'ỉ' | 'ĩ' | 'ị' => 'i',
            'ò' | 'ó' | 'ỏ' | 'õ' | 'ọ' | 'ô' | 'ồ' | 'ố' | 'ổ' | 'ỗ' | 'ộ' | 'ơ' | 'ờ' | 'ớ'
            | 'ở' | 'ỡ' | 'ợ' => 'o',
            'ù' | 'ú' | 'ủ' | 'ũ' | 'ụ' | 'ư' | 'ừ' | 'ứ' | 'ử' | 'ữ' | 'ự' => 'u',
            'ỳ' | 'ý' | 'ỷ' | 'ỹ' | 'ỵ' => 'y',
            'đ' => 'd',
            other => other,
        };
        out.push(mapped);
    }
    out
}

fn best_token_score(haystack: &str, needle: &str) -> u32 {
    if needle.is_empty() {
        return 0;
    }
    let mut best = 0;
    for (start, matched) in haystack.match_indices(needle) {
        let end = start + matched.len();
        let left_ok = start == 0
            || !haystack[..start]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric);
        let right_ok = end == haystack.len()
            || !haystack[end..]
                .chars()
                .next()
                .is_some_and(char::is_alphanumeric);
        let score = if left_ok && right_ok {
            40
        } else if left_ok {
            25
        } else {
            10
        };
        if score > best {
            best = score;
            if best == 40 {
                break;
            }
        }
    }
    best
}

pub fn search_match_score(query: &str, fields: &[&str]) -> Option<u32> {
    let q_lower = query.trim().to_lowercase();
    if q_lower.is_empty() {
        return Some(0);
    }
    let tokens: Vec<(&str, String, bool)> = q_lower
        .split_whitespace()
        .map(|tok| {
            let folded = fold_vietnamese(tok);
            let has_diacritics = tok != folded;
            (tok, folded, has_diacritics)
        })
        .collect();
    if tokens.is_empty() {
        return Some(0);
    }

    let prepared: Vec<(String, String)> = fields
        .iter()
        .filter(|f| !f.is_empty())
        .map(|f| {
            let lower = f.to_lowercase();
            let folded = fold_vietnamese(&lower);
            (lower, folded)
        })
        .collect();

    let mut total = 0u32;
    for (tok_lower, tok_folded, has_diacritics) in &tokens {
        let mut best = 0u32;
        for (lower, folded) in &prepared {
            let score = if *has_diacritics {
                best_token_score(lower, tok_lower)
            } else {
                let folded_score = best_token_score(folded, tok_folded);
                if folded_score > 0 {
                    let exact_bonus = if best_token_score(lower, tok_lower) > 0 {
                        5
                    } else {
                        0
                    };
                    folded_score + exact_bonus
                } else {
                    0
                }
            };
            if score > best {
                best = score;
            }
        }
        if best == 0 {
            return None;
        }
        total += best;
    }

    if tokens.len() > 1 {
        let q_folded = fold_vietnamese(&q_lower);
        let q_has_diacritics = q_lower != q_folded;
        if prepared.iter().any(|(lower, _)| lower.contains(&q_lower)) {
            total += 120;
        } else if !q_has_diacritics
            && prepared
                .iter()
                .any(|(_, folded)| folded.contains(&q_folded))
        {
            total += 100;
        }
    }
    Some(total)
}
