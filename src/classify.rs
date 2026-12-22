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

pub fn parse_file_uris(uri_list: &str) -> Vec<String> {
    uri_list
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| line.strip_prefix("file://"))
        .map(|path| {
            let decoded = percent_decode(path.trim_end_matches('/'));
            decoded
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or(&decoded)
                .to_string()
        })
        .collect()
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
