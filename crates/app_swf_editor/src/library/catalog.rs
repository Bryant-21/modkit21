//! Read-only source catalogs, kept off the UI thread: a snapshot copies only searchable metadata, indexes it
//! once and pages it without loading BLOBs.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::UNIX_EPOCH;

use rusqlite::{Connection, OpenFlags, params_from_iter, types::Value as Sql};
use sha2::{Digest, Sha256};
use swf_native::library_assets::{MAX_ASSET_BYTES, decode_geometry};

pub const PAGE_SIZE: usize = 128;
const SNAPSHOT_VERSION: u32 = 1;
pub const CANCELLED: &str = "Cancelled";

/// `CREATE_TABLES_DDL` of the swf shapes index (`mk_index::swf`).
pub const SHAPES_DDL: &str = "
CREATE TABLE IF NOT EXISTS shapes (
    id INTEGER PRIMARY KEY, name TEXT, source_swf TEXT, source_tag INTEGER, bounds TEXT, fill_colors TEXT,
    path_count INTEGER, shape_data BLOB, svg_preview TEXT, tags TEXT, user_added INTEGER DEFAULT 0
);
CREATE VIRTUAL TABLE IF NOT EXISTS shapes_fts USING fts5(name, tags, source_swf, content=shapes, content_rowid=id);
";

fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// Size and mtime of the database and its WAL; an empty WAL (created by read-only opens) counts as absent.
pub fn source_stamp(path: &Path) -> String {
    let mut wal = path.as_os_str().to_owned();
    wal.push("-wal");
    let pieces: Vec<String> = [path.to_path_buf(), PathBuf::from(wal)]
        .iter()
        .enumerate()
        .map(|(i, p)| match std::fs::metadata(p) {
            Ok(m) if i > 0 && m.len() == 0 => "None".into(),
            Ok(m) => {
                let mtime = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
                format!("({}, {mtime})", m.len())
            }
            Err(_) => "None".into(),
        })
        .collect();
    sha256_hex(format!("[{}]", pieces.join(", ")).as_bytes())[..24].to_string()
}

pub fn readonly(path: &Path, cancel: Option<&Arc<AtomicBool>>) -> rusqlite::Result<Connection> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    conn.busy_timeout(std::time::Duration::from_secs(2))?;
    conn.pragma_update(None, "query_only", "ON")?;
    if let Some(cancel) = cancel {
        let cancel = Arc::clone(cancel);
        conn.progress_handler(1000, Some(move || cancel.load(Ordering::Relaxed)));
    }
    Ok(conn)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub key: String,
    pub source_path: PathBuf,
    pub source_stamp: String,
    pub source_id: i64,
    pub name: String,
    pub source_swf: String,
    pub source_tag: i64,
    pub tags: String,
    pub user_added: bool,
    pub personal: bool,
    pub geometry_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filters {
    pub query: String,
    pub category: String,
    /// `all`, `base` or `user`.
    pub origin: String,
    pub source: String,
}

impl Default for Filters {
    fn default() -> Self {
        Self { query: String::new(), category: String::new(), origin: "all".into(), source: String::new() }
    }
}

impl Filters {
    pub fn query(text: &str) -> Self {
        Self { query: text.into(), ..Self::default() }
    }
}

#[derive(Debug, Clone)]
pub struct Page {
    pub offset: usize,
    pub total: usize,
    pub assets: Vec<Asset>,
    pub categories: Vec<String>,
    pub sources: Vec<String>,
    pub revision: String,
}

fn cancelled_or(cancel: Option<&Arc<AtomicBool>>, e: impl ToString) -> String {
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) { CANCELLED.into() } else { e.to_string() }
}

pub struct Catalog {
    pub base: Option<PathBuf>,
    pub personal: PathBuf,
    pub cache_dir: PathBuf,
    pub game: String,
    ready: HashMap<PathBuf, String>,
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

impl Catalog {
    pub fn new(base: Option<&Path>, personal: &Path, cache_dir: &Path, game: &str) -> Self {
        Self {
            base: base.map(absolute),
            personal: absolute(personal),
            cache_dir: absolute(cache_dir),
            game: game.into(),
            ready: HashMap::new(),
        }
    }

    pub fn sources(&self) -> Vec<(PathBuf, bool)> {
        [(self.base.clone(), false), (Some(self.personal.clone()), true)]
            .into_iter()
            .filter_map(|(p, personal)| p.filter(|p| p.is_file()).map(|p| (p, personal)))
            .collect()
    }

    pub fn revision(&self) -> String {
        let data: Vec<String> =
            self.sources().iter().map(|(p, personal)| format!("({:?}, {:?}, {personal})", p, source_stamp(p))).collect();
        sha256_hex(format!("({SNAPSHOT_VERSION}, {:?}, [{}])", self.game, data.join(", ")).as_bytes())
    }

    pub fn snapshot(&mut self, cancel: Option<&Arc<AtomicBool>>) -> Result<(PathBuf, String), String> {
        let revision = self.revision();
        std::fs::create_dir_all(&self.cache_dir).map_err(|e| e.to_string())?;
        let destination = self.cache_dir.join(format!("catalog-{revision}.sqlite"));
        if destination.is_file() && self.ready.get(&destination) == Some(&source_stamp(&destination)) {
            return Ok((destination, revision));
        }
        if destination.is_file() {
            let valid = readonly(&destination, None)
                .and_then(|c| c.query_row("SELECT value FROM header WHERE name='version'", [], |r| r.get::<_, String>(0)))
                .is_ok_and(|v| v == SNAPSHOT_VERSION.to_string());
            if valid {
                self.ready.insert(destination.clone(), source_stamp(&destination));
                return Ok((destination, revision));
            }
            let _ = std::fs::remove_file(&destination);
        }
        let temp = tempfile::Builder::new()
            .prefix("catalog-build-")
            .suffix(".sqlite")
            .tempfile_in(&self.cache_dir)
            .map_err(|e| e.to_string())?
            .into_temp_path();
        self.build_snapshot(&temp, cancel).map_err(|e| cancelled_or(cancel, e))?;
        if revision != self.revision() {
            return Err("Cancelled: library changed during metadata load".into());
        }
        temp.persist(&destination).map_err(|e| e.to_string())?;
        self.ready.insert(destination.clone(), source_stamp(&destination));
        // Only our fingerprinted sidecars are removed, never source catalogs.
        let mut older: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(&self.cache_dir)
            .map(|d| {
                d.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("catalog-") && n.ends_with(".sqlite") && !n.starts_with("catalog-build-")))
                    .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
                    .collect()
            })
            .unwrap_or_default();
        older.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, item) in older.into_iter().skip(4) {
            if item != destination {
                let _ = std::fs::remove_file(item); // Another toolkit instance may still be reading it.
            }
        }
        Ok((destination, revision))
    }

    fn build_snapshot(&self, temp: &Path, cancel: Option<&Arc<AtomicBool>>) -> Result<(), String> {
        let is_cancelled = || cancel.is_some_and(|c| c.load(Ordering::Relaxed));
        let mut output = Connection::open(temp).map_err(|e| e.to_string())?;
        output
            .execute_batch(
                "CREATE TABLE header(name TEXT PRIMARY KEY,value TEXT);
                 CREATE TABLE assets(seq INTEGER PRIMARY KEY,key TEXT UNIQUE,source_path TEXT,source_stamp TEXT,
                    source_id INTEGER,name TEXT,source_swf TEXT,source_tag INTEGER,tags TEXT,user_added INTEGER,
                    personal INTEGER,geometry_bytes INTEGER);
                 CREATE VIRTUAL TABLE assets_fts USING fts5(name,tags,source_swf,content='assets',content_rowid='seq');
                 CREATE INDEX assets_order ON assets(source_swf,source_tag,key);
                 CREATE INDEX assets_origin ON assets(user_added);
                 CREATE INDEX assets_tags ON assets(tags);",
            )
            .map_err(|e| e.to_string())?;
        let tx = output.transaction().map_err(|e| e.to_string())?;
        for (path, personal) in self.sources() {
            let stamp = source_stamp(&path);
            let namespace = sha256_hex(path.to_string_lossy().to_lowercase().as_bytes())[..20].to_string();
            let source = readonly(&path, cancel).map_err(|e| e.to_string())?;
            let columns: BTreeSet<String> = source
                .prepare("PRAGMA table_info(shapes)")
                .and_then(|mut s| s.query_map([], |r| r.get::<_, String>(1))?.collect())
                .map_err(|e| format!("{} is not a supported indexed vector library ({e})", file_name(&path)))?;
            if !["id", "name", "source_swf", "source_tag", "tags", "shape_data"].iter().all(|c| columns.contains(*c)) {
                return Err(format!("{} is not a supported indexed vector library", file_name(&path)));
            }
            let user = if columns.contains("user_added") { "coalesce(user_added,0)" } else { "0" };
            let filter = if personal { " WHERE game=? AND deleted=0" } else { "" };
            let sql = format!(
                "SELECT id,coalesce(name,''),coalesce(source_swf,''),coalesce(source_tag,0),coalesce(tags,''),{user},length(shape_data) FROM shapes{filter}"
            );
            let mut statement = source.prepare(&sql).map_err(|e| e.to_string())?;
            let game_param: Vec<Sql> = if personal { vec![Sql::Text(self.game.clone())] } else { Vec::new() };
            let mut rows = statement.query(params_from_iter(game_param)).map_err(|e| cancelled_or(cancel, e))?;
            let mut insert = tx
                .prepare("INSERT INTO assets(key,source_path,source_stamp,source_id,name,source_swf,source_tag,tags,user_added,personal,geometry_bytes) VALUES (?,?,?,?,?,?,?,?,?,?,?)")
                .map_err(|e| e.to_string())?;
            let path_text = path.to_string_lossy().into_owned();
            let mut count = 0usize;
            while let Some(row) = rows.next().map_err(|e| cancelled_or(cancel, e))? {
                count += 1;
                if count % 512 == 0 && is_cancelled() {
                    return Err(CANCELLED.into());
                }
                let id: i64 = row.get(0).map_err(|e| e.to_string())?;
                let user_added: i64 = row.get(5).unwrap_or(0);
                let bytes: Option<i64> = row.get(6).unwrap_or(None);
                insert
                    .execute(rusqlite::params![
                        format!("{namespace}:{stamp}:{id}"),
                        path_text,
                        stamp,
                        id,
                        row.get::<_, String>(1).unwrap_or_default(),
                        row.get::<_, String>(2).unwrap_or_default(),
                        row.get::<_, i64>(3).unwrap_or(0),
                        row.get::<_, String>(4).unwrap_or_default(),
                        i64::from(personal || user_added != 0),
                        i64::from(personal),
                        bytes.unwrap_or(0),
                    ])
                    .map_err(|e| e.to_string())?;
            }
        }
        if is_cancelled() {
            return Err(CANCELLED.into());
        }
        tx.execute("INSERT INTO assets_fts(assets_fts) VALUES ('rebuild')", []).map_err(|e| e.to_string())?;
        tx.execute("INSERT INTO header VALUES ('version',?)", [SNAPSHOT_VERSION.to_string()]).map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    }

    pub fn query(&mut self, filters: &Filters, offset: usize, limit: usize, cancel: Option<&Arc<AtomicBool>>) -> Result<Page, String> {
        let (path, revision) = self.snapshot(cancel)?;
        let mut clauses: Vec<String> = Vec::new();
        let mut parameters: Vec<Sql> = Vec::new();
        if !filters.query.trim().is_empty() {
            let tokens: Vec<&str> = filters.query.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|t| !t.is_empty()).collect();
            if tokens.is_empty() {
                clauses.push("(name LIKE ? ESCAPE '\\' OR source_swf LIKE ? ESCAPE '\\' OR tags LIKE ? ESCAPE '\\')".into());
                let escaped = filters.query.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
                parameters.extend(std::iter::repeat_n(Sql::Text(format!("%{escaped}%")), 3));
            } else {
                clauses.push("seq IN (SELECT rowid FROM assets_fts WHERE assets_fts MATCH ?)".into());
                let terms: Vec<String> = tokens.iter().map(|w| format!("\"{}\"*", w.replace('"', "\"\""))).collect();
                parameters.push(Sql::Text(terms.join(" AND ")));
            }
        }
        if !filters.category.is_empty() {
            clauses.push("(tags=? OR substr(tags,1,length(?)+1)=?||'/')".into());
            parameters.extend(std::iter::repeat_n(Sql::Text(filters.category.clone()), 3));
        }
        if filters.origin == "base" || filters.origin == "user" {
            clauses.push("user_added=?".into());
            parameters.push(Sql::Integer(i64::from(filters.origin == "user")));
        }
        if !filters.source.is_empty() {
            clauses.push("source_swf=?".into());
            parameters.push(Sql::Text(filters.source.clone()));
        }
        let filter = if clauses.is_empty() { String::new() } else { format!(" WHERE {}", clauses.join(" AND ")) };
        let run = || -> rusqlite::Result<Page> {
            let conn = readonly(&path, cancel)?;
            let total: i64 = conn.query_row(&format!("SELECT count(*) FROM assets{filter}"), params_from_iter(parameters.iter()), |r| r.get(0))?;
            let mut paged = parameters.clone();
            paged.push(Sql::Integer(limit.clamp(1, PAGE_SIZE) as i64));
            paged.push(Sql::Integer(offset as i64));
            let mut statement = conn.prepare(&format!(
                "SELECT key,source_path,source_stamp,source_id,name,source_swf,source_tag,tags,user_added,personal,geometry_bytes FROM assets{filter} ORDER BY source_swf,source_tag,key LIMIT ? OFFSET ?"
            ))?;
            let assets = statement
                .query_map(params_from_iter(paged.iter()), |r| {
                    Ok(Asset {
                        key: r.get(0)?,
                        source_path: PathBuf::from(r.get::<_, String>(1)?),
                        source_stamp: r.get(2)?,
                        source_id: r.get(3)?,
                        name: r.get(4)?,
                        source_swf: r.get(5)?,
                        source_tag: r.get(6)?,
                        tags: r.get(7)?,
                        user_added: r.get::<_, i64>(8)? != 0,
                        personal: r.get::<_, i64>(9)? != 0,
                        geometry_bytes: r.get::<_, i64>(10)?.max(0) as usize,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let (mut categories, mut sources) = (Vec::new(), Vec::new());
            if offset == 0 {
                let tags: Vec<String> = conn
                    .prepare("SELECT DISTINCT tags FROM assets WHERE tags != '' ORDER BY tags")?
                    .query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                let set: BTreeSet<String> = tags.iter().cloned().chain(tags.iter().map(|t| t.split('/').next().unwrap_or("").to_string())).collect();
                categories = set.into_iter().collect();
                sources = conn
                    .prepare("SELECT DISTINCT source_swf FROM assets ORDER BY source_swf")?
                    .query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
            }
            Ok(Page { offset, total: total.max(0) as usize, assets, categories, sources, revision: revision.clone() })
        };
        run().map_err(|e| cancelled_or(cancel, e))
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The asset's stored geometry blob and SVG preview, refusing a changed source.
pub fn payload(asset: &Asset) -> Result<(Vec<u8>, String), String> {
    if asset.geometry_bytes > MAX_ASSET_BYTES {
        return Err("Library geometry exceeds the 16 MB asset limit".into());
    }
    let changed = || source_stamp(&asset.source_path) != asset.source_stamp;
    if changed() {
        return Err("Library source changed; refresh before using this asset".into());
    }
    let row = (|| -> rusqlite::Result<Option<(Vec<u8>, String)>> {
        let conn = readonly(&asset.source_path, None)?;
        let columns: BTreeSet<String> = conn.prepare("PRAGMA table_info(shapes)")?.query_map([], |r| r.get(1))?.collect::<rusqlite::Result<_>>()?;
        let svg = if columns.contains("svg_preview") { "svg_preview" } else { "''" };
        let mut statement = conn.prepare(&format!("SELECT shape_data,{svg} FROM shapes WHERE id=?"))?;
        let mut rows = statement.query([asset.source_id])?;
        Ok(match rows.next()? {
            Some(r) => Some((r.get::<_, Option<Vec<u8>>>(0)?.unwrap_or_default(), r.get::<_, Option<String>>(1)?.unwrap_or_default())),
            None => None,
        })
    })()
    .map_err(|e| e.to_string())?;
    match row {
        Some(row) if !changed() => Ok(row),
        _ => Err("Library asset changed or was removed; refresh before using it".into()),
    }
}

/// `(name, geometry JSON, source file, tags)` copied into the personal library.
pub type Entry = (String, Vec<u8>, String, String);

/// Stores copied, validated geometry in one transaction; never alters the imported file or base index.
pub fn add_personal(path: &Path, game: &str, entries: &[Entry], cancelled: &dyn Fn() -> bool) -> Result<usize, String> {
    let mut checked = Vec::new();
    for (name, blob, source, tags) in entries {
        if cancelled() {
            return Err(CANCELLED.into());
        }
        let (shape, _) = decode_geometry(blob, "")?;
        let b = shape.bounds_px();
        let bounds = format!("[{}]", b.map(mk_core::py_json::float_repr).join(", "));
        checked.push((name.clone(), source.clone(), shape.shape_id, bounds, blob.clone(), tags.clone(), sha256_hex(blob)));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut conn = Connection::open(path).map_err(|e| e.to_string())?;
    // The schema commits on its own (as a script execution does); only the rows are transactional.
    conn.execute_batch(SHAPES_DDL).map_err(|e| e.to_string())?;
    let columns: BTreeSet<String> = conn
        .prepare("PRAGMA table_info(shapes)")
        .and_then(|mut s| s.query_map([], |r| r.get(1))?.collect())
        .map_err(|e: rusqlite::Error| e.to_string())?;
    for (name, declaration) in [("game", "TEXT"), ("digest", "TEXT"), ("deleted", "INTEGER DEFAULT 0")] {
        if !columns.contains(name) {
            conn.execute(&format!("ALTER TABLE shapes ADD COLUMN {name} {declaration}"), []).map_err(|e| e.to_string())?;
        }
    }
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    for (name, source, shape_id, bounds, blob, tags, digest) in &checked {
        tx.execute(
            "INSERT INTO shapes(name,source_swf,source_tag,bounds,fill_colors,path_count,shape_data,svg_preview,tags,user_added,game,digest) VALUES (?,?,?,?,'[]',1,?,'',?,1,?,?)",
            rusqlite::params![name, source, shape_id, bounds, blob, tags, game, digest],
        )
        .map_err(|e| e.to_string())?;
    }
    tx.execute("INSERT INTO shapes_fts(shapes_fts) VALUES ('rebuild')", []).map_err(|e| e.to_string())?;
    if cancelled() {
        return Err(CANCELLED.into()); // dropping the transaction rolls every row back
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(checked.len())
}
