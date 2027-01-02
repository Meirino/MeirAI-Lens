use serde::{Deserialize, Serialize};

pub const CARD_VERSION: u32 = 1;
pub const THUMB_SPEC: &str = "t512";
pub const PREVIEW_SPEC: &str = "p1600";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ImageCard {
    pub id: i64,
    pub filename: String,
    pub folder: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub favorite: bool,
    pub spoiled: bool,
    pub source: Option<String>,
    pub size_bytes: i64,
    pub mtime_ms: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetaPair {
    pub key: String,
    pub value: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawBlockInfo {
    pub key: String,
    pub format: String,
    pub size_bytes: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageDetail {
    pub id: i64,
    pub root_id: i64,
    pub root_path: String,
    pub rel_path: String,
    pub abs_path: String,
    pub filename: String,
    pub folder: String,
    pub format: String,
    pub size_bytes: i64,
    pub mtime_ms: i64,
    pub created_ms: Option<i64>,
    pub indexed_ms: i64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub favorite: bool,
    pub spoiled: bool,
    pub missing: bool,
    pub metadata_state: String,
    pub source: Option<String>,
    pub prompt: Option<String>,
    pub negative_prompt: Option<String>,
    pub model: Option<String>,
    pub model_hash: Option<String>,
    pub vae: Option<String>,
    pub sampler: Option<String>,
    pub scheduler: Option<String>,
    pub steps: Option<i64>,
    pub cfg_scale: Option<f64>,
    pub seed: Option<String>,
    pub clip_skip: Option<i64>,
    pub generator: String,
    pub generator_confidence: String,
    pub generator_evidence: String,
    pub extras: Vec<MetaPair>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawBlock {
    pub key: String,
    pub format: String,
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawMetadataResponse {
    pub blocks: Vec<RawBlock>,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SortKey {
    Newest,
    Oldest,
    Relevance,
}

impl Default for SortKey {
    fn default() -> Self {
        SortKey::Newest
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct SearchRequest {
    pub query: String,
    pub sort: SortKey,
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResponse {
    pub items: Vec<ImageCard>,
    pub next_cursor: Option<String>,
    /// Exact for a plain browse; capped at `RESULT_COUNT_CAP` for filtered or
    /// text searches (check `total_capped`).
    pub total: u64,
    pub total_capped: bool,
    pub took_ms: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RootInfo {
    pub id: i64,
    pub path: String,
    pub online: bool,
    pub image_count: i64,
    pub indexed_count: i64,
}

/// Result of removing one folder root from the catalog. Original files on
/// disk are never touched; only catalog rows (images, favorites, FTS entries)
/// belonging to the root are deleted.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemovedRoot {
    pub id: i64,
    pub path: String,
    pub removed_images: u64,
}

/// Result of hiding or unhiding a root-relative subfolder subtree.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FolderVisibilityChange {
    pub root_id: i64,
    pub rel_path: String,
    pub hidden: bool,
    /// Number of image rows whose visibility changed in this operation.
    pub changed_images: u64,
}

/// One root-relative subfolder in the Settings -> Folders visibility tree.
/// Counts are direct images in this folder; the UI rolls up descendants.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FolderTreeEntry {
    pub rel_path: String,
    pub name: String,
    pub visible_images: i64,
    pub hidden_images: i64,
    /// An explicit hidden_folders rule exists on this exact path.
    pub direct_hidden: bool,
    /// An ancestor folder has a hidden rule (this path itself may also).
    pub inherited_hidden: bool,
    /// direct_hidden || inherited_hidden.
    pub effective_hidden: bool,
}

/// Folder visibility data for one root, fetched only when Settings opens.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RootFolderTree {
    pub root_id: i64,
    pub root_path: String,
    pub online: bool,
    pub visible_images: i64,
    pub hidden_images: i64,
    pub folders: Vec<FolderTreeEntry>,
    /// All explicit hidden_folders rules for this root (including empty/stale
    /// paths so the user can remove them from Settings).
    pub hidden_rules: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ScanStatus {
    pub running: bool,
    pub phase: String,
    pub roots_total: usize,
    pub files_seen: u64,
    pub files_total: u64,
    pub indexed: u64,
    pub unchanged: u64,
    pub errors: u64,
    pub thumbs_done: u64,
    pub thumbs_total: u64,
    pub message: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedFilter {
    pub id: i64,
    pub name: String,
    pub query: String,
    pub sort: SortKey,
    pub position: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    pub sidebar_expanded: bool,
    pub card_density: String,
    pub card_captions: Vec<String>,
    pub language: String,
    pub theme: String,
    pub scan_profile: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryStatus {
    pub roots: Vec<RootInfo>,
    pub scan: ScanStatus,
    pub total_images: i64,
    pub favorite_count: i64,
    pub parser_version: u32,
    /// Monotonic count of completed background scans; lets the UI detect even
    /// very fast watcher-triggered scans that finish between status polls.
    pub scan_seq: u64,
    pub db_path: String,
    pub cache_dir: String,
}
