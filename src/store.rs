use std::collections::HashSet;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::classify::{
    ClipKind, is_secret_source_app, is_sensitive_text, search_match_score, source_display_name,
};

#[derive(Debug)]
pub enum StoreError {
    Io(std::io::Error),
    Db(rusqlite::Error),
    Invalid(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "storage IO error: {e}"),
            Self::Db(e) => write!(f, "database error: {e}"),
            Self::Invalid(msg) => write!(f, "invalid input: {msg}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayoutKind {
    BottomStrip,
    Spotlight,
    FloatingDock,
}

impl LayoutKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::BottomStrip => "bottom_strip",
            Self::Spotlight => "spotlight",
            Self::FloatingDock => "floating_dock",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "spotlight" => Self::Spotlight,
            "floating_dock" => Self::FloatingDock,
            _ => Self::BottomStrip,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::BottomStrip => "Bottom Strip",
            Self::Spotlight => "Spotlight",
            Self::FloatingDock => "Floating Dock",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    System,
    Dark,
    Light,
}

impl ThemeMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "dark" => Self::Dark,
            "light" => Self::Light,
            _ => Self::System,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoPasteMode {
    Off,
    Ydotool,
}

impl AutoPasteMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Ydotool => "ydotool",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "ydotool" => Self::Ydotool,
            _ => Self::Off,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockEdge {
    #[default]
    Bottom,
    Top,
    Left,
    Right,
}

impl DockEdge {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Bottom => "bottom",
            Self::Top => "top",
            Self::Left => "left",
            Self::Right => "right",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "top" => Self::Top,
            "left" => Self::Left,
            "right" => Self::Right,
            _ => Self::Bottom,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Bottom => "Dưới",
            Self::Top => "Trên",
            Self::Left => "Trái",
            Self::Right => "Phải",
        }
    }

    pub fn is_vertical(&self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub layout: LayoutKind,
    pub dock_edge: DockEdge,
    pub theme: ThemeMode,
    pub max_history: usize,
    pub auto_paste: AutoPasteMode,
    pub auto_mask: bool,
    pub auto_update: bool,
    pub paused: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            layout: LayoutKind::BottomStrip,
            dock_edge: DockEdge::Bottom,
            theme: ThemeMode::System,
            max_history: 500,
            auto_paste: AutoPasteMode::Off,
            auto_mask: true,
            auto_update: false,
            paused: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct NewClip {
    pub hash: String,
    pub kind: ClipKind,
    pub text_content: Option<String>,
    pub html_content: Option<String>,
    pub image_bytes: Option<Vec<u8>>,
    pub image_width: Option<u32>,
    pub image_height: Option<u32>,
    pub source_app: Option<String>,
    pub source_app_id: Option<String>,
    pub preview_meta: String,
    pub copied_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clip {
    pub id: i64,
    pub hash: String,
    pub kind: ClipKind,
    pub text_content: Option<String>,
    pub html_content: Option<String>,
    pub image_path: Option<String>,
    pub image_width: Option<u32>,
    pub image_height: Option<u32>,
    pub byte_size: usize,
    pub source_app: Option<String>,
    pub source_app_id: Option<String>,
    pub preview_meta: String,
    pub copied_at: i64,
    pub pinboard_ids: Vec<i64>,
    pub stack_position: Option<i64>,
    pub secret_override: Option<bool>,
}

impl Clip {
    pub fn is_secret(&self) -> bool {
        if let Some(forced) = self.secret_override {
            return forced;
        }
        if self.kind == ClipKind::Image {
            return false;
        }
        self.text_content.as_deref().is_some_and(|t| {
            !t.trim().is_empty()
                && (is_sensitive_text(t)
                    || is_secret_source_app(
                        self.source_app.as_deref(),
                        self.source_app_id.as_deref(),
                    ))
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pinboard {
    pub id: i64,
    pub name: String,
    pub color: String,
    pub position: i64,
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryTab {
    History,
    Pinboard(i64),
    Stack,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SecretFilter {
    #[default]
    All,
    OnlySecret,
    HideSecret,
}

impl SecretFilter {
    pub fn label(&self) -> &'static str {
        match self {
            Self::All => "Tất cả",
            Self::OnlySecret => "🔒 Chỉ secret",
            Self::HideSecret => "Ẩn secret",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TimeFilter {
    #[default]
    All,
    Today,
    Week,
}

impl TimeFilter {
    pub fn label(&self) -> &'static str {
        match self {
            Self::All => "Mọi lúc",
            Self::Today => "24 giờ",
            Self::Week => "7 ngày",
        }
    }

    pub fn duration_ms(&self) -> Option<i64> {
        match self {
            Self::All => None,
            Self::Today => Some(86_400_000),
            Self::Week => Some(7 * 86_400_000),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ClipQuery {
    pub tab: QueryTab,
    pub kind: Option<ClipKind>,
    pub source_app: Option<String>,
    pub pinboard_id: Option<i64>,
    pub pinned_only: bool,
    pub secret: SecretFilter,
    pub since_ms: Option<i64>,
    pub search: String,
}

impl Default for ClipQuery {
    fn default() -> Self {
        Self {
            tab: QueryTab::History,
            kind: None,
            source_app: None,
            pinboard_id: None,
            pinned_only: false,
            secret: SecretFilter::All,
            since_ms: None,
            search: String::new(),
        }
    }
}

pub struct Store {
    conn: Connection,
    data_dir: PathBuf,
    images_dir: PathBuf,
}

fn chmod(path: &Path, mode: u32) -> Result<(), std::io::Error> {
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

fn non_empty(opt: Option<&str>) -> Option<&str> {
    opt.map(str::trim).filter(|s| !s.is_empty())
}

fn write_private_file(path: &Path, bytes: &[u8]) -> Result<(), std::io::Error> {
    let tmp = path.with_extension("tmp");
    {
        let mut f = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&tmp)?;
        chmod(&tmp, 0o600)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    chmod(path, 0o600)?;
    Ok(())
}

fn row_to_clip(row: &rusqlite::Row<'_>, stack_position: Option<i64>) -> rusqlite::Result<Clip> {
    let kind_str: String = row.get(2)?;
    let byte_size: i64 = row.get(8)?;
    Ok(Clip {
        id: row.get(0)?,
        hash: row.get(1)?,
        kind: ClipKind::from_str_lossy(&kind_str),
        text_content: row.get(3)?,
        html_content: row.get(4)?,
        image_path: row.get(5)?,
        image_width: row.get::<_, Option<i64>>(6)?.map(|v| v as u32),
        image_height: row.get::<_, Option<i64>>(7)?.map(|v| v as u32),
        byte_size: byte_size.max(0) as usize,
        source_app: row.get(9)?,
        source_app_id: row.get(10)?,
        preview_meta: row.get(11)?,
        copied_at: row.get(12)?,
        pinboard_ids: Vec::new(),
        stack_position,
        secret_override: row.get::<_, Option<i64>>(13)?.map(|v| v != 0),
    })
}

const CLIP_COLS: &str = "c.id, c.hash, c.kind, c.text_content, c.html_content, c.image_path, \
    c.image_width, c.image_height, c.byte_size, c.source_app, c.source_app_id, c.preview_meta, c.copied_at, c.secret_override";

impl Store {
    pub fn open(data_dir: &Path) -> Result<Self, StoreError> {
        let images_dir = data_dir.join("images");
        fs::create_dir_all(&images_dir)?;
        chmod(data_dir, 0o700)?;
        chmod(&images_dir, 0o700)?;

        let db_path = data_dir.join("cliprune.db");
        if !db_path.exists() {
            let _ = OpenOptions::new().create(true).write(true).open(&db_path)?;
        }
        chmod(&db_path, 0o600)?;

        let conn = Connection::open(&db_path)?;
        conn.busy_timeout(std::time::Duration::from_millis(5000))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;
             CREATE TABLE IF NOT EXISTS clips (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 hash TEXT NOT NULL UNIQUE,
                 kind TEXT NOT NULL,
                 text_content TEXT,
                 html_content TEXT,
                 image_path TEXT,
                 image_width INTEGER,
                 image_height INTEGER,
                 byte_size INTEGER NOT NULL,
                 source_app TEXT,
                 source_app_id TEXT,
                 preview_meta TEXT NOT NULL DEFAULT '',
                 copied_at INTEGER NOT NULL,
                 secret_override INTEGER
             );
             CREATE INDEX IF NOT EXISTS idx_clips_copied_at ON clips(copied_at DESC);
             CREATE INDEX IF NOT EXISTS idx_clips_kind ON clips(kind);
             CREATE TABLE IF NOT EXISTS pinboards (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 name TEXT NOT NULL UNIQUE,
                 color TEXT NOT NULL,
                 position INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS clip_pinboards (
                 clip_id INTEGER NOT NULL REFERENCES clips(id) ON DELETE CASCADE,
                 pinboard_id INTEGER NOT NULL REFERENCES pinboards(id) ON DELETE CASCADE,
                 pinned_at INTEGER NOT NULL,
                 PRIMARY KEY (clip_id, pinboard_id)
             );
             CREATE TABLE IF NOT EXISTS stack_items (
                 position INTEGER PRIMARY KEY AUTOINCREMENT,
                 clip_id INTEGER NOT NULL REFERENCES clips(id) ON DELETE CASCADE
             );
             CREATE TABLE IF NOT EXISTS settings (
                 key TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );",
        )?;

        let store = Self {
            conn,
            data_dir: data_dir.to_path_buf(),
            images_dir,
        };
        store.migrate_schema()?;
        store.seed_defaults_once()?;
        let _ = store.data_dir.as_path();
        Ok(store)
    }

    fn migrate_schema(&self) -> Result<(), StoreError> {
        let mut stmt = self.conn.prepare("PRAGMA table_info(clips)")?;
        let cols: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?;
        if !cols.iter().any(|c| c == "secret_override") {
            self.conn
                .execute("ALTER TABLE clips ADD COLUMN secret_override INTEGER", [])?;
        }
        Ok(())
    }

    fn seed_defaults_once(&self) -> Result<(), StoreError> {
        let seeded: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'initialized_pinboards'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        if seeded.is_none() {
            let count: i64 = self
                .conn
                .query_row("SELECT COUNT(*) FROM pinboards", [], |row| row.get(0))?;
            if count == 0 {
                self.conn.execute(
                    "INSERT INTO pinboards (name, color, position) VALUES (?1, ?2, ?3)",
                    params!["Code", "#8b5cf6", 0],
                )?;
                self.conn.execute(
                    "INSERT INTO pinboards (name, color, position) VALUES (?1, ?2, ?3)",
                    params!["Links", "#10b981", 1],
                )?;
            }
            self.set_setting_raw("initialized_pinboards", "1")?;
        }
        Ok(())
    }

    pub fn images_dir(&self) -> PathBuf {
        self.images_dir.clone()
    }

    pub fn data_dir(&self) -> PathBuf {
        self.data_dir.clone()
    }

    fn set_setting_raw(&self, key: &str, value: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    fn get_setting_raw(&self, key: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT value FROM settings WHERE key = ?1", params![key], |r| {
                r.get(0)
            })
            .optional()?)
    }

    fn load_pinboard_ids(&self, clip_id: i64) -> Result<Vec<i64>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT pinboard_id FROM clip_pinboards WHERE clip_id = ?1 ORDER BY pinned_at ASC")?;
        let rows = stmt.query_map(params![clip_id], |r| r.get(0))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    fn get_clip_by_id(&self, clip_id: i64) -> Result<Clip, StoreError> {
        let sql = format!("SELECT {CLIP_COLS} FROM clips c WHERE c.id = ?1");
        let mut clip = self
            .conn
            .query_row(&sql, params![clip_id], |r| row_to_clip(r, None))?;
        clip.pinboard_ids = self.load_pinboard_ids(clip.id)?;
        Ok(clip)
    }

    pub fn insert_or_bump_clip(&self, clip: NewClip) -> Result<(Clip, bool), StoreError> {
        if clip.hash.is_empty() {
            return Err(StoreError::Invalid("clip hash cannot be empty".into()));
        }

        let existing_id: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM clips WHERE hash = ?1",
                params![clip.hash],
                |r| r.get(0),
            )
            .optional()?;

        if let Some(id) = existing_id {
            let new_app = non_empty(clip.source_app.as_deref());
            let new_app_id = non_empty(clip.source_app_id.as_deref());
            self.conn.execute(
                "UPDATE clips
                 SET copied_at = ?1,
                     source_app = COALESCE(?2, source_app),
                     source_app_id = COALESCE(?3, source_app_id),
                     html_content = COALESCE(?4, html_content)
                 WHERE id = ?5",
                params![clip.copied_at, new_app, new_app_id, clip.html_content, id],
            )?;
            let updated = self.get_clip_by_id(id)?;
            return Ok((updated, false));
        }

        let (image_path, byte_size) = if let Some(bytes) = clip.image_bytes.as_deref() {
            let filename = format!("{}.png", clip.hash);
            let full = self.images_dir.join(&filename);
            write_private_file(&full, bytes)?;
            (Some(filename), bytes.len())
        } else {
            let sz = clip.text_content.as_ref().map_or(0, String::len)
                + clip.html_content.as_ref().map_or(0, String::len);
            (None, sz)
        };

        self.conn.execute(
            "INSERT INTO clips (
                hash, kind, text_content, html_content, image_path, image_width, image_height,
                byte_size, source_app, source_app_id, preview_meta, copied_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                clip.hash,
                clip.kind.as_str(),
                clip.text_content,
                clip.html_content,
                image_path,
                clip.image_width.map(i64::from),
                clip.image_height.map(i64::from),
                byte_size as i64,
                non_empty(clip.source_app.as_deref()),
                non_empty(clip.source_app_id.as_deref()),
                clip.preview_meta,
                clip.copied_at,
            ],
        )?;
        let id = self.conn.last_insert_rowid();

        let max_history = self.load_settings()?.max_history;
        self.prune_retention(max_history)?;
        self.gc_orphan_images()?;

        let inserted = self.get_clip_by_id(id)?;
        Ok((inserted, true))
    }

    pub fn bump_clip(&self, clip_id: i64, copied_at: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE clips SET copied_at = ?1 WHERE id = ?2",
            params![copied_at, clip_id],
        )?;
        Ok(())
    }

    fn prune_retention(&self, max_history: usize) -> Result<usize, StoreError> {
        let deleted = self.conn.execute(
            "DELETE FROM clips
             WHERE id IN (
                 SELECT c.id FROM clips c
                 WHERE NOT EXISTS (SELECT 1 FROM clip_pinboards cp WHERE cp.clip_id = c.id)
                   AND NOT EXISTS (SELECT 1 FROM stack_items si WHERE si.clip_id = c.id)
                 ORDER BY c.copied_at DESC, c.id DESC
                 LIMIT -1 OFFSET ?1
             )",
            params![max_history as i64],
        )?;
        Ok(deleted)
    }

    pub fn gc_orphan_images(&self) -> Result<usize, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT image_path FROM clips WHERE image_path IS NOT NULL")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut keep = HashSet::new();
        for r in rows {
            keep.insert(r?);
        }

        let mut removed = 0usize;
        for entry in fs::read_dir(&self.images_dir)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !keep.contains(name) && name.ends_with(".png") {
                fs::remove_file(&path)?;
                removed += 1;
            }
        }
        Ok(removed)
    }

    pub fn list_clips(&self, query: &ClipQuery) -> Result<Vec<Clip>, StoreError> {
        let mut clips = match query.tab {
            QueryTab::History => {
                let sql = format!(
                    "SELECT {CLIP_COLS} FROM clips c ORDER BY c.copied_at DESC, c.id DESC"
                );
                let mut stmt = self.conn.prepare(&sql)?;
                let rows = stmt.query_map([], |r| row_to_clip(r, None))?;
                let mut out = Vec::new();
                for r in rows {
                    out.push(r?);
                }
                out
            }
            QueryTab::Pinboard(pinboard_id) => {
                let sql = format!(
                    "SELECT {CLIP_COLS} FROM clips c
                     INNER JOIN clip_pinboards cp ON cp.clip_id = c.id
                     WHERE cp.pinboard_id = ?1
                     ORDER BY cp.pinned_at DESC, c.copied_at DESC"
                );
                let mut stmt = self.conn.prepare(&sql)?;
                let rows = stmt.query_map(params![pinboard_id], |r| row_to_clip(r, None))?;
                let mut out = Vec::new();
                for r in rows {
                    out.push(r?);
                }
                out
            }
            QueryTab::Stack => self.stack_list()?,
        };

        for clip in &mut clips {
            clip.pinboard_ids = self.load_pinboard_ids(clip.id)?;
        }

        if let Some(kind) = query.kind {
            clips.retain(|c| c.kind == kind);
        }

        if let Some(src) = query
            .source_app
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            clips.retain(|c| {
                source_display_name(c.source_app.as_deref(), c.source_app_id.as_deref())
                    .is_some_and(|disp| disp.eq_ignore_ascii_case(src))
                    || c.source_app_id
                        .as_deref()
                        .is_some_and(|id| id.eq_ignore_ascii_case(src))
            });
        }

        if let Some(pid) = query.pinboard_id {
            clips.retain(|c| c.pinboard_ids.contains(&pid));
        }

        if query.pinned_only {
            clips.retain(|c| !c.pinboard_ids.is_empty());
        }

        match query.secret {
            SecretFilter::All => {}
            SecretFilter::OnlySecret => {
                clips.retain(Clip::is_secret);
            }
            SecretFilter::HideSecret => {
                clips.retain(|c| !c.is_secret());
            }
        }

        if let Some(cutoff) = query.since_ms {
            clips.retain(|c| c.copied_at >= cutoff);
        }

        let q = query.search.trim();
        if !q.is_empty() {
            let mut scored: Vec<(u32, Clip)> = clips
                .into_iter()
                .filter_map(|c| {
                    let score = search_match_score(
                        q,
                        &[
                            c.text_content.as_deref().unwrap_or(""),
                            c.preview_meta.as_str(),
                            c.source_app.as_deref().unwrap_or(""),
                            c.source_app_id.as_deref().unwrap_or(""),
                        ],
                    )?;
                    Some((score, c))
                })
                .collect();
            if query.tab != QueryTab::Stack {
                scored.sort_by(|a, b| b.0.cmp(&a.0));
            }
            clips = scored.into_iter().map(|(_, c)| c).collect();
        }
        Ok(clips)
    }

    pub fn list_source_apps(&self) -> Result<Vec<String>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT source_app, source_app_id, MAX(copied_at) AS latest
             FROM clips
             WHERE source_app IS NOT NULL OR source_app_id IS NOT NULL
             GROUP BY source_app, source_app_id
             ORDER BY latest DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, Option<String>>(1)?,
            ))
        })?;
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for row in rows {
            let (app, app_id) = row?;
            if let Some(disp) = source_display_name(app.as_deref(), app_id.as_deref()) {
                let key = disp.to_lowercase();
                if seen.insert(key) {
                    out.push(disp);
                    if out.len() >= 16 {
                        break;
                    }
                }
            }
        }
        Ok(out)
    }

    pub fn get_clip(&self, clip_id: i64) -> Result<Option<Clip>, StoreError> {
        let sql = format!("SELECT {CLIP_COLS} FROM clips c WHERE c.id = ?1");
        let clip = self
            .conn
            .query_row(&sql, params![clip_id], |r| row_to_clip(r, None))
            .optional()?;
        match clip {
            Some(mut c) => {
                c.pinboard_ids = self.load_pinboard_ids(c.id)?;
                Ok(Some(c))
            }
            None => Ok(None),
        }
    }

    pub fn delete_clip(&self, clip_id: i64) -> Result<(), StoreError> {
        self.conn
            .execute("DELETE FROM clips WHERE id = ?1", params![clip_id])?;
        self.gc_orphan_images()?;
        Ok(())
    }

    pub fn set_clip_secret(&self, clip_id: i64, secret: Option<bool>) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE clips SET secret_override = ?1 WHERE id = ?2",
            params![secret.map(i64::from), clip_id],
        )?;
        Ok(())
    }

    pub fn clear_unpinned_history(&self) -> Result<usize, StoreError> {
        let deleted = self.conn.execute(
            "DELETE FROM clips
             WHERE NOT EXISTS (SELECT 1 FROM clip_pinboards cp WHERE cp.clip_id = clips.id)
               AND NOT EXISTS (SELECT 1 FROM stack_items si WHERE si.clip_id = clips.id)",
            [],
        )?;
        self.gc_orphan_images()?;
        Ok(deleted)
    }

    pub fn counts(&self) -> Result<(usize, usize, usize), StoreError> {
        let total: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM clips", [], |r| r.get(0))?;
        let pinned: i64 = self.conn.query_row(
            "SELECT COUNT(DISTINCT clip_id) FROM clip_pinboards",
            [],
            |r| r.get(0),
        )?;
        let stack: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM stack_items", [], |r| r.get(0))?;
        Ok((total as usize, pinned as usize, stack as usize))
    }

    pub fn list_pinboards(&self) -> Result<Vec<Pinboard>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT p.id, p.name, p.color, p.position, COUNT(cp.clip_id)
             FROM pinboards p
             LEFT JOIN clip_pinboards cp ON cp.pinboard_id = p.id
             GROUP BY p.id
             ORDER BY p.position ASC, p.id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Pinboard {
                id: r.get(0)?,
                name: r.get(1)?,
                color: r.get(2)?,
                position: r.get(3)?,
                count: r.get::<_, i64>(4)?.max(0) as usize,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn create_pinboard(&self, name: &str, color: &str) -> Result<Pinboard, StoreError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(StoreError::Invalid("pinboard name cannot be empty".into()));
        }
        let next_pos: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(position) + 1, 0) FROM pinboards",
            [],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO pinboards (name, color, position) VALUES (?1, ?2, ?3)",
            params![trimmed, color, next_pos],
        )?;
        let id = self.conn.last_insert_rowid();
        Ok(Pinboard {
            id,
            name: trimmed.to_string(),
            color: color.to_string(),
            position: next_pos,
            count: 0,
        })
    }

    pub fn rename_pinboard(&self, id: i64, name: &str, color: &str) -> Result<(), StoreError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(StoreError::Invalid("pinboard name cannot be empty".into()));
        }
        self.conn.execute(
            "UPDATE pinboards SET name = ?1, color = ?2 WHERE id = ?3",
            params![trimmed, color, id],
        )?;
        Ok(())
    }

    pub fn delete_pinboard(&self, id: i64) -> Result<(), StoreError> {
        self.conn
            .execute("DELETE FROM pinboards WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn set_clip_pinboard(
        &self,
        clip_id: i64,
        pinboard_id: i64,
        pinned: bool,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        if pinned {
            self.conn.execute(
                "INSERT INTO clip_pinboards (clip_id, pinboard_id, pinned_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(clip_id, pinboard_id) DO UPDATE SET pinned_at = excluded.pinned_at",
                params![clip_id, pinboard_id, now_ms],
            )?;
        } else {
            self.conn.execute(
                "DELETE FROM clip_pinboards WHERE clip_id = ?1 AND pinboard_id = ?2",
                params![clip_id, pinboard_id],
            )?;
        }
        Ok(())
    }

    pub fn stack_push(&self, clip_id: i64) -> Result<i64, StoreError> {
        self.conn.execute(
            "INSERT INTO stack_items (clip_id) VALUES (?1)",
            params![clip_id],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn stack_list(&self) -> Result<Vec<Clip>, StoreError> {
        let sql = format!(
            "SELECT {CLIP_COLS}, si.position
             FROM stack_items si
             INNER JOIN clips c ON c.id = si.clip_id
             ORDER BY si.position ASC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], |r| {
            let pos: i64 = r.get(14)?;
            row_to_clip(r, Some(pos))
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn stack_pop_head(&self) -> Result<Option<Clip>, StoreError> {
        let head_pos: Option<i64> = self
            .conn
            .query_row(
                "SELECT position FROM stack_items ORDER BY position ASC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?;
        match head_pos {
            Some(pos) => self.stack_pop_position(pos),
            None => Ok(None),
        }
    }

    pub fn stack_pop_position(&self, position: i64) -> Result<Option<Clip>, StoreError> {
        let sql = format!(
            "SELECT {CLIP_COLS}, si.position
             FROM stack_items si
             INNER JOIN clips c ON c.id = si.clip_id
             WHERE si.position = ?1"
        );
        let clip = self
            .conn
            .query_row(&sql, params![position], |r| {
                let pos: i64 = r.get(14)?;
                row_to_clip(r, Some(pos))
            })
            .optional()?;
        if let Some(mut c) = clip {
            self.conn.execute(
                "DELETE FROM stack_items WHERE position = ?1",
                params![position],
            )?;
            c.pinboard_ids = self.load_pinboard_ids(c.id)?;
            return Ok(Some(c));
        }
        Ok(None)
    }

    pub fn stack_reorder(&self, position: i64, delta: i32) -> Result<(), StoreError> {
        if delta == 0 {
            return Ok(());
        }
        let current_clip: Option<i64> = self
            .conn
            .query_row(
                "SELECT clip_id FROM stack_items WHERE position = ?1",
                params![position],
                |r| r.get(0),
            )
            .optional()?;
        let Some(current_clip_id) = current_clip else {
            return Ok(());
        };

        let neighbor: Option<(i64, i64)> = if delta < 0 {
            self.conn
                .query_row(
                    "SELECT position, clip_id FROM stack_items
                     WHERE position < ?1 ORDER BY position DESC LIMIT 1",
                    params![position],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
        } else {
            self.conn
                .query_row(
                    "SELECT position, clip_id FROM stack_items
                     WHERE position > ?1 ORDER BY position ASC LIMIT 1",
                    params![position],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
        };

        let Some((neighbor_pos, neighbor_clip_id)) = neighbor else {
            return Ok(());
        };

        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE stack_items SET clip_id = ?1 WHERE position = ?2",
            params![neighbor_clip_id, position],
        )?;
        tx.execute(
            "UPDATE stack_items SET clip_id = ?1 WHERE position = ?2",
            params![current_clip_id, neighbor_pos],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn stack_clear(&self) -> Result<(), StoreError> {
        self.conn.execute("DELETE FROM stack_items", [])?;
        Ok(())
    }

    pub fn load_settings(&self) -> Result<Settings, StoreError> {
        let mut s = Settings::default();
        if let Some(v) = self.get_setting_raw("layout")? {
            s.layout = LayoutKind::from_str_lossy(&v);
        }
        if let Some(v) = self.get_setting_raw("dock_edge")? {
            s.dock_edge = DockEdge::from_str_lossy(&v);
        }
        if let Some(v) = self.get_setting_raw("theme")? {
            s.theme = ThemeMode::from_str_lossy(&v);
        }
        if let Some(v) = self.get_setting_raw("max_history")?
            && let Ok(n) = v.parse::<usize>()
        {
            s.max_history = n.clamp(1, 50_000);
        }
        if let Some(v) = self.get_setting_raw("auto_paste")? {
            s.auto_paste = AutoPasteMode::from_str_lossy(&v);
        }
        if let Some(v) = self.get_setting_raw("auto_mask")? {
            s.auto_mask = !(v == "false" || v == "0");
        }
        if let Some(v) = self.get_setting_raw("auto_update")? {
            s.auto_update = v == "true" || v == "1";
        }
        if let Some(v) = self.get_setting_raw("paused")? {
            s.paused = v == "true" || v == "1";
        }
        Ok(s)
    }

    pub fn save_settings(&self, settings: &Settings) -> Result<(), StoreError> {
        self.set_setting_raw("layout", settings.layout.as_str())?;
        self.set_setting_raw("dock_edge", settings.dock_edge.as_str())?;
        self.set_setting_raw("theme", settings.theme.as_str())?;
        self.set_setting_raw("max_history", &settings.max_history.to_string())?;
        self.set_setting_raw("auto_paste", settings.auto_paste.as_str())?;
        self.set_setting_raw("auto_mask", if settings.auto_mask { "true" } else { "false" })?;
        self.set_setting_raw(
            "auto_update",
            if settings.auto_update { "true" } else { "false" },
        )?;
        self.set_setting_raw("paused", if settings.paused { "true" } else { "false" })?;
        Ok(())
    }
}
