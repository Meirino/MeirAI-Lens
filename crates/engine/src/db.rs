//! SQLite catalog: schema, roots, light-weight metadata helpers.
//!
//! Connections are cheap; the Tauri layer opens short-lived readers while the
//! indexer owns the single writer. WAL keeps browsing responsive during scans.

use crate::model::{
    AppSettings, FolderTreeEntry, FolderVisibilityChange, RemovedRoot, RootFolderTree, RootInfo,
    SavedFilter, SortKey,
};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

pub const SCHEMA_VERSION: i64 = 4;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS roots (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    enabled INTEGER NOT NULL DEFAULT 1,
    online INTEGER NOT NULL DEFAULT 1,
    last_scan_at INTEGER,
    last_scan_ok INTEGER
);

CREATE TABLE IF NOT EXISTS images (
    id INTEGER PRIMARY KEY,
    root_id INTEGER NOT NULL REFERENCES roots(id) ON DELETE CASCADE,
    rel_path TEXT NOT NULL,
    filename TEXT NOT NULL,
    folder TEXT NOT NULL,
    ext TEXT NOT NULL,
    format TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    mtime_ns INTEGER NOT NULL,
    created_ns INTEGER,
    width INTEGER,
    height INTEGER,
    source TEXT,
    metadata_state TEXT NOT NULL,
    parser_version INTEGER NOT NULL,
    indexed_at INTEGER NOT NULL,
    missing INTEGER NOT NULL DEFAULT 0,
    hidden INTEGER NOT NULL DEFAULT 0,
    spoiled INTEGER NOT NULL DEFAULT 0,
    raw_blocks TEXT,
    prompt TEXT,
    negative TEXT,
    model TEXT,
    model_hash TEXT,
    vae TEXT,
    sampler TEXT,
    scheduler TEXT,
    steps INTEGER,
    cfg_scale REAL,
    seed_text TEXT,
    seed_num INTEGER,
    clip_skip INTEGER,
    extra TEXT,
    extra_json TEXT,
    generator TEXT NOT NULL DEFAULT 'unknown',
    generator_confidence TEXT NOT NULL DEFAULT 'none',
    generator_evidence TEXT NOT NULL DEFAULT '',
    UNIQUE(root_id, rel_path)
);

CREATE INDEX IF NOT EXISTS idx_images_browse_new ON images(missing, mtime_ns DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_images_browse_old ON images(missing, mtime_ns ASC, id ASC);
CREATE INDEX IF NOT EXISTS idx_images_browse_new_visible ON images(missing, hidden, mtime_ns DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_images_browse_old_visible ON images(missing, hidden, mtime_ns ASC, id ASC);
CREATE INDEX IF NOT EXISTS idx_images_root ON images(root_id);
CREATE INDEX IF NOT EXISTS idx_images_root_folder ON images(root_id, folder);
CREATE INDEX IF NOT EXISTS idx_images_root_folder_visibility ON images(root_id, missing, folder, hidden);
CREATE INDEX IF NOT EXISTS idx_images_steps ON images(steps) WHERE missing = 0;
CREATE INDEX IF NOT EXISTS idx_images_seed ON images(seed_num) WHERE missing = 0;
CREATE INDEX IF NOT EXISTS idx_images_width ON images(width) WHERE missing = 0;
CREATE INDEX IF NOT EXISTS idx_images_height ON images(height) WHERE missing = 0;
CREATE INDEX IF NOT EXISTS idx_images_generator ON images(generator);

CREATE VIRTUAL TABLE IF NOT EXISTS images_fts USING fts5(
    prompt,
    negative,
    model,
    sampler,
    scheduler,
    source,
    filename,
    folder,
    extra,
    content='images',
    content_rowid='id',
    tokenize='unicode61 remove_diacritics 2',
    prefix='2 3'
);

CREATE TRIGGER IF NOT EXISTS images_ai AFTER INSERT ON images BEGIN
    INSERT INTO images_fts(rowid, prompt, negative, model, sampler, scheduler, source, filename, folder, extra)
    VALUES (new.id, coalesce(new.prompt,''), coalesce(new.negative,''), coalesce(new.model,''), coalesce(new.sampler,''), coalesce(new.scheduler,''), coalesce(new.source,''), new.filename, new.folder, coalesce(new.extra,''));
END;

CREATE TRIGGER IF NOT EXISTS images_ad AFTER DELETE ON images BEGIN
    INSERT INTO images_fts(images_fts, rowid, prompt, negative, model, sampler, scheduler, source, filename, folder, extra)
    VALUES ('delete', old.id, coalesce(old.prompt,''), coalesce(old.negative,''), coalesce(old.model,''), coalesce(old.sampler,''), coalesce(old.scheduler,''), coalesce(old.source,''), old.filename, old.folder, coalesce(old.extra,''));
END;

CREATE TRIGGER IF NOT EXISTS images_au AFTER UPDATE OF prompt, negative, model, sampler, scheduler, source, filename, folder, extra ON images BEGIN
    INSERT INTO images_fts(images_fts, rowid, prompt, negative, model, sampler, scheduler, source, filename, folder, extra)
    VALUES ('delete', old.id, coalesce(old.prompt,''), coalesce(old.negative,''), coalesce(old.model,''), coalesce(old.sampler,''), coalesce(old.scheduler,''), coalesce(old.source,''), old.filename, old.folder, coalesce(old.extra,''));
    INSERT INTO images_fts(rowid, prompt, negative, model, sampler, scheduler, source, filename, folder, extra)
    VALUES (new.id, coalesce(new.prompt,''), coalesce(new.negative,''), coalesce(new.model,''), coalesce(new.sampler,''), coalesce(new.scheduler,''), coalesce(new.source,''), new.filename, new.folder, coalesce(new.extra,''));
END;

CREATE TABLE IF NOT EXISTS favorites (
    image_id INTEGER PRIMARY KEY REFERENCES images(id) ON DELETE CASCADE,
    favorited_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS hidden_folders (
    root_id INTEGER NOT NULL REFERENCES roots(id) ON DELETE CASCADE,
    rel_path TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY(root_id, rel_path)
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS saved_filters (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    query TEXT NOT NULL,
    sort TEXT NOT NULL DEFAULT 'newest',
    position INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
"#;

pub fn open_catalog(path: &Path) -> rusqlite::Result<Connection> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let conn = Connection::open(path)?;
    configure(&conn)?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    // Schema v2 added FTS5 prefix indexes (`prefix='2 3'`) for fast
    // prefix-as-you-type matching. Older catalogs are migrated in place by
    // rebuilding the FTS index; image rows and user data are untouched.
    let needs_fts_rebuild = version > 0 && version < 2;
    if needs_fts_rebuild {
        conn.execute_batch(
            "DROP TRIGGER IF EXISTS images_ai;
             DROP TRIGGER IF EXISTS images_ad;
             DROP TRIGGER IF EXISTS images_au;
             DROP TABLE IF EXISTS images_fts;",
        )?;
    }
    // Schema v3 added generator-origin columns and their index. Schema v4 adds
    // visible/spoiler flags on images, the hidden_folders rule table and
    // hidden-aware browse indexes. Existing catalogs get the columns through
    // ALTER TABLE before SCHEMA creates the new table/indexes; rows, FTS
    // content, favorites and settings are preserved in place.
    let has_images_table: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='images')",
        [],
        |r| r.get(0),
    )?;
    if has_images_table {
        ensure_column(
            &conn,
            "images",
            "generator",
            "TEXT NOT NULL DEFAULT 'unknown'",
        )?;
        ensure_column(
            &conn,
            "images",
            "generator_confidence",
            "TEXT NOT NULL DEFAULT 'none'",
        )?;
        ensure_column(
            &conn,
            "images",
            "generator_evidence",
            "TEXT NOT NULL DEFAULT ''",
        )?;
        ensure_column(&conn, "images", "hidden", "INTEGER NOT NULL DEFAULT 0")?;
        ensure_column(&conn, "images", "spoiled", "INTEGER NOT NULL DEFAULT 0")?;
    }
    conn.execute_batch(SCHEMA)?;
    if needs_fts_rebuild {
        conn.execute_batch("INSERT INTO images_fts(images_fts) VALUES('rebuild');")?;
    }
    if version < SCHEMA_VERSION {
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    }
    Ok(conn)
}

/// Add a column to an existing table when it is missing (idempotent, used by
/// in-place schema migrations). Table/column/definition are compile-time
/// constants at the call site, never user input.
fn ensure_column(
    conn: &Connection,
    table: &str,
    column: &str,
    definition: &str,
) -> rusqlite::Result<()> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)",
        params![table, column],
        |r| r.get(0),
    )?;
    if !exists {
        conn.execute_batch(&format!(
            "ALTER TABLE {table} ADD COLUMN {column} {definition}"
        ))?;
    }
    Ok(())
}

/// Open a strictly read-only reader for a catalog that has already been
/// initialized by [`open_catalog`].
pub fn open_reader(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open(path)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    conn.pragma_update(None, "query_only", true)?;
    conn.execute_batch("PRAGMA cache_size=-65536; PRAGMA mmap_size=134217728;")?;
    Ok(conn)
}

pub fn configure(conn: &Connection) -> rusqlite::Result<()> {
    conn.busy_timeout(std::time::Duration::from_secs(10))?;
    conn.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA synchronous=NORMAL;
         PRAGMA temp_store=MEMORY;
         PRAGMA cache_size=-131072;
         PRAGMA mmap_size=268435456;
         PRAGMA foreign_keys=ON;",
    )?;
    Ok(())
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn add_root(conn: &Connection, path: &str) -> rusqlite::Result<i64> {
    conn.query_row(
        "INSERT INTO roots(path) VALUES (?1) ON CONFLICT(path) DO UPDATE SET enabled=1 RETURNING id",
        params![path],
        |r| r.get(0),
    )
}

pub fn list_roots(conn: &Connection) -> rusqlite::Result<Vec<RootInfo>> {
    let mut stmt = conn.prepare(
        "SELECT r.id, r.path, r.online,
                (SELECT COUNT(*) FROM images i WHERE i.root_id=r.id AND i.missing=0 AND i.hidden=0),
                (SELECT COUNT(*) FROM images i WHERE i.root_id=r.id AND i.missing=0 AND i.hidden=0 AND i.metadata_state='ok')
         FROM roots r WHERE r.enabled=1 ORDER BY r.id",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(RootInfo {
            id: r.get(0)?,
            path: r.get(1)?,
            online: r.get::<_, i64>(2)? != 0,
            image_count: r.get(3)?,
            indexed_count: r.get(4)?,
        })
    })?;
    rows.collect()
}

/// Remove a folder root and every catalog row belonging to it in one atomic
/// transaction: favorites, images (which fires the FTS delete trigger), then
/// the root itself. Original files on disk are never touched. Returns the
/// removed root path and image count for UI confirmation.
pub fn remove_root(conn: &Connection, id: i64) -> rusqlite::Result<Option<RemovedRoot>> {
    let tx = conn.unchecked_transaction()?;
    let Some(path) = tx
        .query_row("SELECT path FROM roots WHERE id=?1", params![id], |r| {
            r.get::<_, String>(0)
        })
        .optional()?
    else {
        return Ok(None);
    };
    tx.execute(
        "DELETE FROM favorites WHERE image_id IN (SELECT id FROM images WHERE root_id=?1)",
        params![id],
    )?;
    let removed_images = tx.execute("DELETE FROM images WHERE root_id=?1", params![id])? as u64;
    tx.execute("DELETE FROM hidden_folders WHERE root_id=?1", params![id])?;
    tx.execute("DELETE FROM roots WHERE id=?1", params![id])?;
    tx.commit()?;
    Ok(Some(RemovedRoot {
        id,
        path,
        removed_images,
    }))
}

/// Image IDs belonging to a root; used before removal to cancel queued
/// thumbnail/preview jobs for those images.
pub fn image_ids_for_root(conn: &Connection, root_id: i64) -> rusqlite::Result<Vec<i64>> {
    let mut stmt = conn.prepare("SELECT id FROM images WHERE root_id=?1")?;
    let rows = stmt.query_map(params![root_id], |r| r.get(0))?;
    rows.collect()
}

pub fn set_root_online(conn: &Connection, id: i64, online: bool) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE roots SET online=?1 WHERE id=?2",
        params![if online { 1 } else { 0 }, id],
    )?;
    Ok(())
}

pub fn total_images(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT COUNT(*) FROM images WHERE missing=0 AND hidden=0",
        [],
        |r| r.get(0),
    )
}

pub fn favorite_count(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT COUNT(*) FROM favorites f JOIN images i ON i.id=f.image_id
         WHERE i.missing=0 AND i.hidden=0",
        [],
        |r| r.get(0),
    )
}

/// Normalize a root-relative folder path stored in hidden_folders/image.folder.
/// Returns None for empty/root paths, traversal components, or invalid input;
/// root-level hiding is intentionally not supported.
pub fn normalize_relative_folder(input: &str) -> Option<String> {
    let replaced = input.trim().replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for part in replaced.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return None;
        }
        parts.push(part);
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/"))
}

fn root_exists(conn: &Connection, root_id: i64) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM roots WHERE id=?1)",
        params![root_id],
        |r| r.get(0),
    )
}

fn hidden_count_for_subtree(
    conn: &Connection,
    root_id: i64,
    folder: &str,
) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT COUNT(*) FROM images
         WHERE root_id=?1 AND hidden=1
           AND (folder=?2 OR substr(folder, 1, length(?2) + 1) = ?2 || '/')",
        params![root_id, folder],
        |r| r.get(0),
    )
}

/// Hide a root-relative folder and all of its descendants. The explicit rule
/// is stored in hidden_folders and every image row in the subtree gets
/// hidden=1 in one transaction; no FTS rows, files metadata or caches change.
pub fn hide_folder(
    conn: &Connection,
    root_id: i64,
    rel_path: &str,
) -> rusqlite::Result<FolderVisibilityChange> {
    let folder = normalize_relative_folder(rel_path).ok_or_else(|| {
        rusqlite::Error::InvalidParameterName(
            "folder path must be a non-empty relative path".into(),
        )
    })?;
    let tx = conn.unchecked_transaction()?;
    if !root_exists(&tx, root_id)? {
        return Err(rusqlite::Error::QueryReturnedNoRows);
    }
    let before = hidden_count_for_subtree(&tx, root_id, &folder)?;
    tx.execute(
        "INSERT INTO hidden_folders(root_id, rel_path, created_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(root_id, rel_path) DO NOTHING",
        params![root_id, &folder, now_ms()],
    )?;
    tx.execute(
        "UPDATE images SET hidden=1
         WHERE root_id=?1 AND hidden=0
           AND (folder=?2 OR substr(folder, 1, length(?2) + 1) = ?2 || '/')",
        params![root_id, &folder],
    )?;
    let after = hidden_count_for_subtree(&tx, root_id, &folder)?;
    tx.commit()?;
    Ok(FolderVisibilityChange {
        root_id,
        rel_path: folder,
        hidden: true,
        changed_images: (after - before).max(0) as u64,
    })
}

/// Remove one explicit hidden-folder rule and recompute visibility for rows in
/// that subtree from remaining rules. Ancestor rules keep rows hidden; an
/// explicitly hidden child stays hidden when its parent is unhidden.
pub fn unhide_folder(
    conn: &Connection,
    root_id: i64,
    rel_path: &str,
) -> rusqlite::Result<FolderVisibilityChange> {
    let folder = normalize_relative_folder(rel_path).ok_or_else(|| {
        rusqlite::Error::InvalidParameterName(
            "folder path must be a non-empty relative path".into(),
        )
    })?;
    let tx = conn.unchecked_transaction()?;
    if !root_exists(&tx, root_id)? {
        return Err(rusqlite::Error::QueryReturnedNoRows);
    }
    let before = hidden_count_for_subtree(&tx, root_id, &folder)?;
    tx.execute(
        "DELETE FROM hidden_folders WHERE root_id=?1 AND rel_path=?2",
        params![root_id, &folder],
    )?;
    tx.execute(
        "UPDATE images SET hidden = CASE WHEN EXISTS (
                SELECT 1 FROM hidden_folders hf
                WHERE hf.root_id = images.root_id
                  AND (hf.rel_path = images.folder
                       OR substr(images.folder, 1, length(hf.rel_path) + 1) = hf.rel_path || '/')
            ) THEN 1 ELSE 0 END
         WHERE root_id=?1 AND hidden=1
           AND (folder=?2 OR substr(folder, 1, length(?2) + 1) = ?2 || '/')",
        params![root_id, &folder],
    )?;
    let after = hidden_count_for_subtree(&tx, root_id, &folder)?;
    tx.commit()?;
    Ok(FolderVisibilityChange {
        root_id,
        rel_path: folder,
        hidden: false,
        changed_images: (before - after).max(0) as u64,
    })
}

pub fn list_hidden_folders(conn: &Connection, root_id: i64) -> rusqlite::Result<Vec<String>> {
    let mut stmt =
        conn.prepare("SELECT rel_path FROM hidden_folders WHERE root_id=?1 ORDER BY rel_path")?;
    let rows = stmt.query_map(params![root_id], |r| r.get(0))?;
    rows.collect()
}

/// All image IDs in a root-relative folder (optionally including descendants).
/// Used by the Tauri hide command to cancel queued thumbnail jobs for newly
/// hidden images while keeping cached thumbnail files for instant unhide.
pub fn image_ids_for_folder(
    conn: &Connection,
    root_id: i64,
    rel_folder: &str,
    include_descendants: bool,
) -> rusqlite::Result<Vec<i64>> {
    let Some(folder) = normalize_relative_folder(rel_folder) else {
        return Ok(Vec::new());
    };
    let sql = if include_descendants {
        "SELECT id FROM images
         WHERE root_id=?1
           AND (folder=?2 OR substr(folder, 1, length(?2) + 1) = ?2 || '/')"
    } else {
        "SELECT id FROM images WHERE root_id=?1 AND folder=?2"
    };
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(params![root_id, folder], |r| r.get(0))?;
    rows.collect()
}

/// Clear every hidden-folder rule and restore all hidden rows to visible.
pub fn unhide_all_folders(conn: &Connection) -> rusqlite::Result<u64> {
    let tx = conn.unchecked_transaction()?;
    let before: i64 = tx.query_row("SELECT COUNT(*) FROM images WHERE hidden=1", [], |r| {
        r.get(0)
    })?;
    tx.execute("DELETE FROM hidden_folders", [])?;
    tx.execute("UPDATE images SET hidden=0 WHERE hidden=1", [])?;
    tx.commit()?;
    Ok(before.max(0) as u64)
}

fn push_folder_ancestors(folders: &mut BTreeSet<String>, path: &str) {
    let mut current = String::new();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        if !current.is_empty() {
            current.push('/');
        }
        current.push_str(part);
        folders.insert(current.clone());
    }
}

fn is_folder_under_or_equal(folder: &str, rule: &str) -> bool {
    folder == rule
        || (folder.len() > rule.len()
            && folder.starts_with(rule)
            && folder.as_bytes().get(rule.len()) == Some(&b'/'))
}

/// Build the folder visibility tree for all enabled roots. Fetched only when
/// Settings opens; folders with only hidden images and empty ancestor nodes
/// are included so hidden rules remain addressable.
pub fn list_folder_tree(conn: &Connection) -> rusqlite::Result<Vec<RootFolderTree>> {
    let mut root_stmt =
        conn.prepare("SELECT id, path, online FROM roots WHERE enabled=1 ORDER BY id")?;
    let roots: Vec<(i64, String, bool)> = root_stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0)))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(root_stmt);

    let mut out = Vec::with_capacity(roots.len());
    for (root_id, root_path, online) in roots {
        let rules = list_hidden_folders(conn, root_id)?;
        let rule_set: std::collections::HashSet<&str> = rules.iter().map(String::as_str).collect();
        let mut counts: HashMap<String, (i64, i64)> = HashMap::new();
        let mut visible_total = 0i64;
        let mut hidden_total = 0i64;
        {
            let mut stmt = conn.prepare(
                "SELECT folder, hidden, COUNT(*) FROM images
                 WHERE root_id=?1 AND missing=0
                 GROUP BY folder, hidden",
            )?;
            let rows = stmt.query_map(params![root_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })?;
            for row in rows {
                let (folder, hidden, count) = row?;
                if hidden != 0 {
                    hidden_total += count;
                    counts.entry(folder).or_default().1 += count;
                } else {
                    visible_total += count;
                    counts.entry(folder).or_default().0 += count;
                }
            }
        }
        let mut folders: BTreeSet<String> = BTreeSet::new();
        for folder in counts.keys() {
            if !folder.is_empty() {
                push_folder_ancestors(&mut folders, folder);
            }
        }
        for rule in &rules {
            push_folder_ancestors(&mut folders, rule);
        }
        let entries = folders
            .into_iter()
            .map(|rel_path| {
                let (visible_images, hidden_images) =
                    counts.get(&rel_path).copied().unwrap_or((0, 0));
                let direct_hidden = rule_set.contains(rel_path.as_str());
                let inherited_hidden = rules
                    .iter()
                    .any(|rule| rule != &rel_path && is_folder_under_or_equal(&rel_path, rule));
                let name = rel_path
                    .rsplit('/')
                    .next()
                    .unwrap_or(rel_path.as_str())
                    .to_string();
                FolderTreeEntry {
                    rel_path,
                    name,
                    visible_images,
                    hidden_images,
                    direct_hidden,
                    inherited_hidden,
                    effective_hidden: direct_hidden || inherited_hidden,
                }
            })
            .collect();
        out.push(RootFolderTree {
            root_id,
            root_path,
            online,
            visible_images: visible_total,
            hidden_images: hidden_total,
            folders: entries,
            hidden_rules: rules,
        });
    }
    Ok(out)
}

/// Persist a per-image spoiler flag. Returns false when the image is not in
/// the catalog. Rescans preserve this user flag; root removal deletes it with
/// the image row.
pub fn set_spoiler(conn: &Connection, image_id: i64, spoiled: bool) -> rusqlite::Result<bool> {
    let exists: Option<i64> = conn
        .query_row(
            "SELECT id FROM images WHERE id=?1",
            params![image_id],
            |r| r.get(0),
        )
        .optional()?;
    if exists.is_none() {
        return Ok(false);
    }
    conn.execute(
        "UPDATE images SET spoiled=?1 WHERE id=?2",
        params![if spoiled { 1 } else { 0 }, image_id],
    )?;
    Ok(true)
}

pub fn set_favorite(conn: &Connection, image_id: i64, favorite: bool) -> rusqlite::Result<bool> {
    if favorite {
        let exists: Option<i64> = conn
            .query_row(
                "SELECT id FROM images WHERE id=?1",
                params![image_id],
                |r| r.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Ok(false);
        }
        conn.execute(
            "INSERT INTO favorites(image_id, favorited_at) VALUES (?1, ?2) ON CONFLICT(image_id) DO NOTHING",
            params![image_id, now_ms()],
        )?;
    } else {
        conn.execute("DELETE FROM favorites WHERE image_id=?1", params![image_id])?;
    }
    Ok(true)
}

pub fn list_saved_filters(conn: &Connection) -> rusqlite::Result<Vec<SavedFilter>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, query, sort, position FROM saved_filters ORDER BY position, id",
    )?;
    let rows = stmt.query_map([], |r| {
        let sort: String = r.get(3)?;
        Ok(SavedFilter {
            id: r.get(0)?,
            name: r.get(1)?,
            query: r.get(2)?,
            sort: match sort.as_str() {
                "oldest" => SortKey::Oldest,
                "relevance" => SortKey::Relevance,
                _ => SortKey::Newest,
            },
            position: r.get(4)?,
        })
    })?;
    rows.collect()
}

pub fn save_filter(
    conn: &Connection,
    name: &str,
    query: &str,
    sort: SortKey,
) -> rusqlite::Result<i64> {
    let next: i64 = conn.query_row(
        "SELECT COALESCE(MAX(position), -1) + 1 FROM saved_filters",
        [],
        |r| r.get(0),
    )?;
    let sort_str = match sort {
        SortKey::Newest => "newest",
        SortKey::Oldest => "oldest",
        SortKey::Relevance => "relevance",
    };
    conn.execute(
        "INSERT INTO saved_filters(name, query, sort, position, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![name, query, sort_str, next, now_ms()],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn delete_saved_filter(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM saved_filters WHERE id=?1", params![id])?;
    Ok(())
}

pub const DEFAULT_THEME: &str = "catppuccin-mocha";

/// Explicit theme IDs from the approved Milestone 5 reference chart.
pub const THEME_IDS: &[&str] = &[
    "catppuccin-latte",
    "catppuccin-mocha",
    "solarized-light",
    "solarized-dark",
    "rose-pine-dawn",
    "rose-pine-main",
    "gruvbox-light",
    "gruvbox-dark",
    "tokyo-night-day",
    "tokyo-night-night",
    "github-light",
    "github-dark",
    "nord-snow-storm",
    "nord-polar-night",
];

pub fn is_valid_theme(theme: &str) -> bool {
    THEME_IDS.contains(&theme)
}

/// Normalize/validate a typed settings record before it is persisted or
/// returned to the UI. Unknown values fall back to safe defaults instead of
/// propagating arbitrary preference data.
pub fn normalize_settings(mut settings: AppSettings) -> AppSettings {
    settings.card_density = match settings.card_density.trim() {
        "small" | "medium" | "large" => settings.card_density.trim().to_string(),
        _ => "medium".into(),
    };
    settings.card_captions = settings
        .card_captions
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .take(16)
        .collect();
    let language = settings.language.trim();
    settings.language = if language.is_empty() || language.len() > 16 {
        "en".into()
    } else {
        language.to_string()
    };
    let theme = settings.theme.trim();
    settings.theme = if is_valid_theme(theme) {
        theme.to_string()
    } else {
        DEFAULT_THEME.into()
    };
    settings.scan_profile = match settings.scan_profile.trim() {
        "ssd" => "ssd".into(),
        "hdd" => "hdd".into(),
        _ => "auto".into(),
    };
    settings
}

pub fn load_settings(conn: &Connection) -> AppSettings {
    let mut settings = normalize_settings(AppSettings {
        sidebar_expanded: true,
        card_density: "medium".into(),
        card_captions: Vec::new(),
        language: "en".into(),
        theme: DEFAULT_THEME.into(),
        scan_profile: "auto".into(),
    });
    if let Ok(mut stmt) = conn.prepare("SELECT key, value FROM settings") {
        if let Ok(rows) =
            stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        {
            for (key, value) in rows.flatten() {
                match key.as_str() {
                    "sidebar_expanded" => {
                        settings.sidebar_expanded = value == "true" || value == "1"
                    }
                    "card_density" => settings.card_density = value,
                    "card_captions" => {
                        settings.card_captions = value
                            .split(',')
                            .filter(|s| !s.is_empty())
                            .map(String::from)
                            .collect()
                    }
                    "language" => settings.language = value,
                    "theme" => settings.theme = value,
                    "scan_profile" => settings.scan_profile = value,
                    _ => {}
                }
            }
        }
    }
    normalize_settings(settings)
}

/// Persist a complete typed settings record atomically and return the
/// normalized values that were stored.
pub fn store_settings(conn: &Connection, settings: &AppSettings) -> rusqlite::Result<AppSettings> {
    let normalized = normalize_settings(settings.clone());
    let tx = conn.unchecked_transaction()?;
    let rows: [(&str, String); 6] = [
        (
            "sidebar_expanded",
            if normalized.sidebar_expanded {
                "true".into()
            } else {
                "false".into()
            },
        ),
        ("card_density", normalized.card_density.clone()),
        ("card_captions", normalized.card_captions.join(",")),
        ("language", normalized.language.clone()),
        ("theme", normalized.theme.clone()),
        ("scan_profile", normalized.scan_profile.clone()),
    ];
    for (key, value) in rows {
        tx.execute(
            "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )?;
    }
    tx.commit()?;
    Ok(normalized)
}

pub fn store_setting(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![key, value],
    )?;
    Ok(())
}
