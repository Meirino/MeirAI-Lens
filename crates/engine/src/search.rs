//! Query parser and SQL/FTS5 compiler.
//!
//! User text is never handed to FTS5 directly. A small tokenizer parses field
//! filters, quoted phrases, exclusions, numeric ranges and dates, then builds
//! bound SQL parameters and quoted FTS terms.

use crate::model::{ImageCard, SearchRequest, SearchResponse, SortKey};
use rusqlite::types::Value;
use rusqlite::Connection;
use std::fmt;
use std::time::Instant;

#[derive(Debug, Clone)]
pub struct SearchError {
    pub message: String,
}

impl SearchError {
    fn new(message: impl Into<String>) -> Self {
        SearchError {
            message: message.into(),
        }
    }
}

impl fmt::Display for SearchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for SearchError {}

impl From<rusqlite::Error> for SearchError {
    fn from(e: rusqlite::Error) -> Self {
        SearchError::new(format!("database error: {e}"))
    }
}

impl From<String> for SearchError {
    fn from(e: String) -> Self {
        SearchError::new(e)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextColumn {
    Prompt,
    Negative,
    Model,
    Sampler,
    Scheduler,
    Source,
    Filename,
    Folder,
    Extra,
}

impl TextColumn {
    fn fts_name(self) -> &'static str {
        match self {
            TextColumn::Prompt => "prompt",
            TextColumn::Negative => "negative",
            TextColumn::Model => "model",
            TextColumn::Sampler => "sampler",
            TextColumn::Scheduler => "scheduler",
            TextColumn::Source => "source",
            TextColumn::Filename => "filename",
            TextColumn::Folder => "folder",
            TextColumn::Extra => "extra",
        }
    }
}

#[derive(Clone, Debug)]
enum Scope {
    Free,
    Column(TextColumn),
}

impl Scope {
    fn colspec(&self) -> &'static str {
        match self {
            Scope::Free => "{prompt model filename folder extra}",
            Scope::Column(c) => c.fts_name(),
        }
    }
}

#[derive(Clone, Debug)]
struct TextCondition {
    scope: Scope,
    value: String,
    phrase: bool,
    /// Set by the parser only for the last, positive, unquoted text token.
    prefix_last: bool,
    /// The user wrote an explicit trailing `*` (useful on exclusions).
    explicit_prefix: bool,
    negated: bool,
}

#[derive(Clone, Debug)]
enum Clause {
    Text(TextCondition),
    Sql(String, Vec<Value>),
}

#[derive(Clone, Debug)]
pub struct ParsedQuery {
    clauses: Vec<Clause>,
}

impl ParsedQuery {
    pub fn is_empty(&self) -> bool {
        self.clauses.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NumColumn {
    Steps,
    Width,
    Height,
    Cfg,
    Seed,
}

#[derive(Clone, Debug)]
enum NumValue {
    Int(i64),
    Float(f64),
}

impl NumValue {
    fn into_sql(self) -> Value {
        match self {
            NumValue::Int(v) => Value::Integer(v),
            NumValue::Float(v) => Value::Real(v),
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum NumOp {
    Eq,
    Gt,
    Gte,
    Lt,
    Lte,
    Between,
}

fn split_fields(s: &str) -> Vec<String> {
    // Tokenize free text into FTS terms: Unicode alphanumerics, folded by the
    // unicode61 tokenizer later. Underscores and punctuation split terms.
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in s.chars() {
        if ch.is_alphanumeric() {
            cur.push(ch);
        } else if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn quote_fts(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

/// Read a double-quoted string starting at `chars[*pos] == '"'`.
/// Supports backslash escapes for `\"` and `\\`.
fn read_quoted(chars: &[char], pos: &mut usize) -> Result<String, SearchError> {
    debug_assert_eq!(chars[*pos], '"');
    *pos += 1;
    let mut out = String::new();
    while *pos < chars.len() {
        let ch = chars[*pos];
        *pos += 1;
        if ch == '"' {
            return Ok(out);
        }
        if ch == '\\' && *pos < chars.len() {
            let next = chars[*pos];
            *pos += 1;
            out.push(next);
        } else {
            out.push(ch);
        }
    }
    Err(SearchError::new("Unterminated quoted phrase"))
}

struct RawClause {
    negated: bool,
    field: Option<String>,
    value: String,
    quoted: bool,
}

fn scan_clauses(query: &str) -> Result<Vec<RawClause>, SearchError> {
    let chars: Vec<char> = query.chars().collect();
    let mut i = 0usize;
    let mut out = Vec::new();
    while i < chars.len() {
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        let mut negated = false;
        if chars[i] == '-' && i + 1 < chars.len() && !chars[i + 1].is_whitespace() {
            negated = true;
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        if chars[i] == '"' {
            let value = read_quoted(&chars, &mut i)?;
            out.push(RawClause {
                negated,
                field: None,
                value,
                quoted: true,
            });
            continue;
        }

        // Read a potential field name: identifier characters followed by ':'.
        let start = i;
        while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '-')
        {
            i += 1;
        }
        if i < chars.len() && chars[i] == ':' && i > start {
            let field = chars[start..i].iter().collect::<String>();
            let field_l = field.to_ascii_lowercase();
            if field_is_known(&field_l) {
                i += 1; // colon
                if i >= chars.len() || chars[i].is_whitespace() {
                    return Err(SearchError::new(format!("Field '{field}:' needs a value")));
                }
                if chars[i] == '"' {
                    let value = read_quoted(&chars, &mut i)?;
                    out.push(RawClause {
                        negated,
                        field: Some(field_l),
                        value,
                        quoted: true,
                    });
                } else {
                    let vstart = i;
                    while i < chars.len() && !chars[i].is_whitespace() {
                        i += 1;
                    }
                    let value: String = chars[vstart..i].iter().collect();
                    out.push(RawClause {
                        negated,
                        field: Some(field_l),
                        value,
                        quoted: false,
                    });
                }
                continue;
            }
            // Unknown but identifier-shaped field: report instead of silently
            // treating it as free text.
            let ident_only = chars[start..i]
                .iter()
                .all(|c| c.is_ascii_alphanumeric() || *c == '_');
            if ident_only {
                return Err(SearchError::new(format!("Unknown field '{field}:'")));
            }
            // Otherwise fall through and treat as plain text token (e.g. a URL).
            i = start;
        } else {
            i = start;
        }

        // Bare token: read until whitespace.
        let vstart = i;
        while i < chars.len() && !chars[i].is_whitespace() {
            i += 1;
        }
        let value: String = chars[vstart..i].iter().collect();
        out.push(RawClause {
            negated,
            field: None,
            value,
            quoted: false,
        });
    }
    Ok(out)
}

fn field_is_known(field: &str) -> bool {
    matches!(
        field,
        "prompt"
            | "negative"
            | "negative_prompt"
            | "model"
            | "model_name"
            | "sampler"
            | "scheduler"
            | "schedule_type"
            | "source"
            | "agent"
            | "generator"
            | "file"
            | "filename"
            | "folder"
            | "extra"
            | "steps"
            | "cfg"
            | "cfg_scale"
            | "width"
            | "height"
            | "seed"
            | "is"
            | "after"
            | "before"
    )
}

fn text_condition(scope: Scope, clause: &RawClause) -> Result<TextCondition, SearchError> {
    let raw_value = clause.value.trim();
    let explicit_prefix = !clause.quoted && raw_value.ends_with('*');
    let value = if explicit_prefix {
        raw_value.trim_end_matches('*').trim().to_string()
    } else {
        raw_value.to_string()
    };
    if value.is_empty() {
        return Err(SearchError::new("Empty search value"));
    }
    if split_fields(&value).is_empty() {
        if clause.quoted {
            return Err(SearchError::new(format!(
                "Phrase '{}' contains no searchable words",
                value
            )));
        }
        return Err(SearchError::new(format!(
            "'{}' contains no searchable words",
            value
        )));
    }
    Ok(TextCondition {
        scope,
        value,
        phrase: clause.quoted,
        prefix_last: false,
        explicit_prefix,
        negated: clause.negated,
    })
}

fn parse_num(column: NumColumn, raw: &str) -> Result<NumValue, SearchError> {
    match column {
        NumColumn::Cfg => raw
            .parse::<f64>()
            .map(NumValue::Float)
            .map_err(|_| SearchError::new(format!("Expected a number, got '{raw}'"))),
        _ => raw
            .parse::<i64>()
            .map(NumValue::Int)
            .map_err(|_| SearchError::new(format!("Expected an integer, got '{raw}'"))),
    }
}

fn numeric_clause(column: NumColumn, clause: &RawClause) -> Result<Clause, SearchError> {
    let raw = clause.value.trim();
    let col_sql = match column {
        NumColumn::Steps => "i.steps",
        NumColumn::Width => "i.width",
        NumColumn::Height => "i.height",
        NumColumn::Cfg => "i.cfg_scale",
        NumColumn::Seed => "i.seed_num",
    };
    let (op, val_str) = if let Some(v) = raw.strip_prefix(">=") {
        (NumOp::Gte, v)
    } else if let Some(v) = raw.strip_prefix("<=") {
        (NumOp::Lte, v)
    } else if let Some(v) = raw.strip_prefix('>') {
        (NumOp::Gt, v)
    } else if let Some(v) = raw.strip_prefix('<') {
        (NumOp::Lt, v)
    } else if let Some(v) = raw.strip_prefix('=') {
        (NumOp::Eq, v)
    } else if raw.contains("..") {
        (NumOp::Between, raw)
    } else {
        (NumOp::Eq, raw)
    };

    // A non-numeric seed is still valid for exact text matching.
    if column == NumColumn::Seed && matches!(op, NumOp::Eq) {
        if let Ok(seed_num) = val_str.parse::<i64>() {
            return Ok(Clause::Sql(
                "(i.seed_num = ? OR i.seed_text = ?)".into(),
                vec![Value::Integer(seed_num), Value::Text(val_str.to_string())],
            ));
        }
        return Ok(Clause::Sql(
            "i.seed_text = ?".into(),
            vec![Value::Text(val_str.to_string())],
        ));
    }

    let (clause_sql, params) = match op {
        NumOp::Between => {
            let Some((a, b)) = val_str.split_once("..") else {
                return Err(SearchError::new(format!(
                    "Expected a range like 20..40, got '{raw}'"
                )));
            };
            if a.trim().is_empty() || b.trim().is_empty() {
                return Err(SearchError::new(format!(
                    "Expected a range like 20..40, got '{raw}'"
                )));
            }
            let lo = parse_num(column, a.trim())?;
            let hi = parse_num(column, b.trim())?;
            (
                format!("({col_sql} BETWEEN ? AND ?)"),
                vec![lo.into_sql(), hi.into_sql()],
            )
        }
        _ => {
            let val = parse_num(column, val_str.trim())?;
            let sql_op = match op {
                NumOp::Eq => "=",
                NumOp::Gt => ">",
                NumOp::Gte => ">=",
                NumOp::Lt => "<",
                NumOp::Lte => "<=",
                NumOp::Between => unreachable!(),
            };
            (format!("({col_sql} {sql_op} ?)"), vec![val.into_sql()])
        }
    };
    let clause_sql = if clause.negated {
        format!("NOT {clause_sql}")
    } else {
        clause_sql
    };
    Ok(Clause::Sql(clause_sql, params))
}

fn parse_date_ms(raw: &str, end_of_day: bool) -> Result<i64, SearchError> {
    // Accept YYYY-MM-DD (UTC). `after:` is inclusive from 00:00:00, `before:`
    // is inclusive through the end of the given UTC day.
    let parts: Vec<&str> = raw.split('-').collect();
    if parts.len() != 3 {
        return Err(SearchError::new(format!(
            "Expected a date like 2025-06-30, got '{raw}'"
        )));
    }
    let y: i64 = parts[0]
        .parse()
        .map_err(|_| SearchError::new(format!("Bad year in date '{raw}'")))?;
    let m: i64 = parts[1]
        .parse()
        .map_err(|_| SearchError::new(format!("Bad month in date '{raw}'")))?;
    let d: i64 = parts[2]
        .parse()
        .map_err(|_| SearchError::new(format!("Bad day in date '{raw}'")))?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return Err(SearchError::new(format!("Invalid date '{raw}'")));
    }
    // Civil date -> days since epoch (Howard Hinnant's algorithm).
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = if y2 >= 0 { y2 } else { y2 - 399 } / 400;
    let yoe = y2 - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let secs = days * 86400 + if end_of_day { 86399 } else { 0 };
    Ok(secs * 1000)
}

pub fn parse_query(query: &str) -> Result<ParsedQuery, SearchError> {
    let raw = scan_clauses(query)?;
    let mut clauses: Vec<Clause> = Vec::new();
    let total = raw.len();
    for (idx, rc) in raw.iter().enumerate() {
        let Some(field) = rc.field.as_deref() else {
            let cond = text_condition(Scope::Free, rc)?;
            clauses.push(Clause::Text(cond));
            if idx + 1 == total && !rc.negated && !rc.quoted {
                if let Some(Clause::Text(c)) = clauses.last_mut() {
                    c.prefix_last = true;
                }
            }
            continue;
        };
        match field {
            "prompt" | "negative" | "negative_prompt" | "model" | "model_name" | "sampler"
            | "scheduler" | "schedule_type" | "source" | "agent" | "file" | "filename"
            | "folder" | "extra" => {
                let col = match field {
                    "prompt" => TextColumn::Prompt,
                    "negative" | "negative_prompt" => TextColumn::Negative,
                    "model" | "model_name" => TextColumn::Model,
                    "sampler" => TextColumn::Sampler,
                    "scheduler" | "schedule_type" => TextColumn::Scheduler,
                    "source" | "agent" => TextColumn::Source,
                    "file" | "filename" => TextColumn::Filename,
                    "folder" => TextColumn::Folder,
                    _ => TextColumn::Extra,
                };
                let cond = text_condition(Scope::Column(col), rc)?;
                clauses.push(Clause::Text(cond));
            }
            "generator" => {
                // Exact indexed SQL predicate (M1-05): generators are not part
                // of FTS5. Unknown names are rejected so typos do not silently
                // return an empty result set.
                let raw = rc.value.trim();
                let Some(generator) = crate::generator::Generator::parse(raw) else {
                    let choices = crate::generator::Generator::ALL
                        .iter()
                        .map(|g| format!("generator:{}", g.as_str()))
                        .collect::<Vec<_>>()
                        .join(", ");
                    return Err(SearchError::new(format!(
                        "Unknown generator '{}'. Try one of: {}",
                        raw, choices
                    )));
                };
                let sql = if rc.negated {
                    "i.generator != ?"
                } else {
                    "i.generator = ?"
                };
                clauses.push(Clause::Sql(
                    sql.to_string(),
                    vec![Value::Text(generator.as_str().to_string())],
                ));
            }
            "steps" | "cfg" | "cfg_scale" | "width" | "height" | "seed" => {
                let col = match field {
                    "steps" => NumColumn::Steps,
                    "cfg" | "cfg_scale" => NumColumn::Cfg,
                    "width" => NumColumn::Width,
                    "height" => NumColumn::Height,
                    _ => NumColumn::Seed,
                };
                clauses.push(numeric_clause(col, rc)?);
            }
            "is" => {
                let v = rc.value.trim().to_ascii_lowercase();
                let condition = match v.as_str() {
                    "favorite" | "favorite=true" | "fav" => {
                        "EXISTS (SELECT 1 FROM favorites fv WHERE fv.image_id=i.id)"
                    }
                    "favorite=false" | "notfavorite" => {
                        "NOT EXISTS (SELECT 1 FROM favorites fv WHERE fv.image_id=i.id)"
                    }
                    _ => {
                        return Err(SearchError::new(format!(
                            "Unknown 'is' filter '{}'. Try is:favorite",
                            rc.value
                        )))
                    }
                };
                clauses.push(Clause::Sql(
                    if rc.negated {
                        format!("NOT ({condition})")
                    } else {
                        condition.to_string()
                    },
                    Vec::new(),
                ));
            }
            "after" | "before" => {
                let ms = parse_date_ms(rc.value.trim(), field == "before")?;
                let ns = ms.saturating_mul(1_000_000);
                let base = if field == "after" {
                    "i.mtime_ns >= ?".to_string()
                } else {
                    "i.mtime_ns <= ?".to_string()
                };
                let sql = if rc.negated {
                    format!("NOT ({base})")
                } else {
                    base
                };
                clauses.push(Clause::Sql(sql, vec![Value::Integer(ns)]));
            }
            _ => return Err(SearchError::new(format!("Unknown field '{field}:'"))),
        }
        // Mark the trailing text token for prefix matching only when it is the
        // final clause, is not negated, and was not quoted.
        if idx + 1 == total && !rc.negated && !rc.quoted {
            if let Some(Clause::Text(cond)) = clauses.last_mut() {
                cond.prefix_last = true;
            }
        }
    }
    Ok(ParsedQuery { clauses })
}

fn compile_fts_expr(conditions: &[&TextCondition]) -> Option<String> {
    let mut parts = Vec::new();
    for cond in conditions {
        let inner = if cond.phrase {
            quote_fts(&cond.value)
        } else {
            let fields = split_fields(&cond.value);
            if fields.is_empty() {
                continue;
            }
            let mut terms: Vec<String> = Vec::new();
            for (i, f) in fields.iter().enumerate() {
                let mut t = quote_fts(f);
                if cond.prefix_last && i + 1 == fields.len() {
                    t.push('*');
                }
                terms.push(t);
            }
            terms.join(" AND ")
        };
        parts.push(format!("{} : ({})", cond.scope.colspec(), inner));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" AND "))
    }
}

fn compile_exclude_expr(conditions: &[&TextCondition]) -> Option<String> {
    let mut parts = Vec::new();
    for cond in conditions {
        let inner = if cond.phrase {
            quote_fts(&cond.value)
        } else {
            let fields = split_fields(&cond.value);
            if fields.is_empty() {
                continue;
            }
            // Excluded bare terms are ANDed: excluding "bad hands" means rows
            // containing both terms are excluded rather than any row with one.
            fields
                .iter()
                .enumerate()
                .map(|(i, f)| {
                    let mut t = quote_fts(f);
                    if cond.explicit_prefix && i + 1 == fields.len() {
                        t.push('*');
                    }
                    t
                })
                .collect::<Vec<_>>()
                .join(" AND ")
        };
        parts.push(format!("{} : ({})", cond.scope.colspec(), inner));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" OR "))
    }
}

/// Filtered/text result counts stop here. The library total (from
/// `library_status`) stays exact; filtered result counts are lower bounds with
/// a `+` in the UI once they cross the cap. Counting every match was the single
/// largest cost in the Phase 0 500k-row benchmark (hundreds of ms for broad
/// terms), while this cap costs 1–10 ms.
pub const RESULT_COUNT_CAP: u64 = 1000;

/// Version string of the bundled SQLite library (useful in benchmark output).
pub fn sqlite_version() -> &'static str {
    rusqlite::version()
}

const CARD_COLUMNS: &str = "i.id, i.filename, i.folder, i.width, i.height, \
     CASE WHEN f.image_id IS NULL THEN 0 ELSE 1 END, i.source, i.size_bytes, i.mtime_ns, i.spoiled";

const BM25_ORDER: &str =
    "bm25(images_fts, 8.0, 0.0, 4.0, 2.0, 1.0, 1.0, 2.5, 1.5, 1.0) ASC, i.id DESC";

#[derive(Clone, Debug)]
enum Cursor {
    Keyset { mtime_ns: i64, id: i64 },
    Offset(u64),
}

fn encode_keyset(mtime_ns: i64, id: i64) -> String {
    format!("k:{mtime_ns}:{id}")
}

fn encode_offset(n: u64) -> String {
    format!("o:{n}")
}

fn decode_cursor(raw: &str, expect_offset: bool) -> Result<Cursor, SearchError> {
    if let Some(rest) = raw.strip_prefix("o:") {
        if !expect_offset {
            return Err(SearchError::new("Cursor does not match the selected sort"));
        }
        let n: u64 = rest
            .parse()
            .map_err(|_| SearchError::new("Invalid cursor"))?;
        return Ok(Cursor::Offset(n));
    }
    if let Some(rest) = raw.strip_prefix("k:") {
        if expect_offset {
            return Err(SearchError::new("Cursor does not match the selected sort"));
        }
        let mut it = rest.splitn(2, ':');
        let m = it
            .next()
            .and_then(|s| s.parse::<i64>().ok())
            .ok_or_else(|| SearchError::new("Invalid cursor"))?;
        let id = it
            .next()
            .and_then(|s| s.parse::<i64>().ok())
            .ok_or_else(|| SearchError::new("Invalid cursor"))?;
        return Ok(Cursor::Keyset { mtime_ns: m, id });
    }
    Err(SearchError::new("Invalid cursor"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum KeysetOrder {
    Newest,
    Oldest,
}

impl KeysetOrder {
    fn order_sql(self) -> &'static str {
        match self {
            KeysetOrder::Newest => "i.mtime_ns DESC, i.id DESC",
            KeysetOrder::Oldest => "i.mtime_ns ASC, i.id ASC",
        }
    }
}

/// Parsed clauses compiled into the three pieces the planner needs: SQL
/// filters, one FTS5 MATCH expression (with negatives folded in via NOT), or an
/// exclusion-only expression for queries such as `-negative:blurry`.
struct CompiledQuery {
    sql_clauses: Vec<String>,
    sql_params: Vec<Value>,
    /// True when an exact `generator:` predicate is present. The SQL-filter
    /// planner then uses `INDEXED BY idx_images_generator` so the selective
    /// generator lookup is not traded away for an ordered browse scan.
    generator_filter: bool,
    /// Present when at least one positive text condition exists:
    /// `(positive_expr)` or `(positive_expr) NOT (negative_expr)`.
    required_fts: Option<String>,
    /// Only for exclude-only queries (`-blurry` with no positive terms).
    exclude_only_fts: Option<String>,
    pure_browse: bool,
    order_sql: String,
    keyset_order: Option<KeysetOrder>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PageMode {
    /// No FTS match (plain browse, numeric/date/favorite filters, or
    /// exclude-only queries). Uses the browse index for ordering.
    Sql,
    /// Selective FTS: sort IDs only in FTS-driven order, then fetch the page's
    /// card rows by primary key.
    FtsTwoPhase,
}

fn compile_query(parsed: &ParsedQuery, sort: SortKey) -> CompiledQuery {
    let mut positives: Vec<TextCondition> = Vec::new();
    let mut negatives: Vec<TextCondition> = Vec::new();
    let mut sql_clauses: Vec<String> = Vec::new();
    let mut sql_params: Vec<Value> = Vec::new();
    let mut generator_filter = false;
    for clause in &parsed.clauses {
        match clause {
            Clause::Text(c) => {
                if c.negated {
                    negatives.push(c.clone());
                } else {
                    positives.push(c.clone());
                }
            }
            Clause::Sql(sql, params) => {
                if sql.starts_with("i.generator ") {
                    generator_filter = true;
                }
                sql_clauses.push(sql.clone());
                sql_params.extend(params.iter().cloned());
            }
        }
    }
    let pos_refs: Vec<&TextCondition> = positives.iter().collect();
    let neg_refs: Vec<&TextCondition> = negatives.iter().collect();
    let pos_expr = compile_fts_expr(&pos_refs);
    let neg_expr = compile_exclude_expr(&neg_refs);
    let (required_fts, exclude_only_fts) = match (pos_expr, neg_expr) {
        (Some(p), Some(n)) => (Some(format!("({p}) NOT ({n})")), None),
        (Some(p), None) => (Some(p), None),
        (None, Some(n)) => (None, Some(n)),
        (None, None) => (None, None),
    };
    let pure_browse = positives.is_empty() && negatives.is_empty() && sql_clauses.is_empty();
    let has_positive_fts = required_fts.is_some();
    let effective_sort = if sort == SortKey::Relevance && !has_positive_fts {
        SortKey::Newest
    } else {
        sort
    };
    let (order_sql, keyset_order) = match effective_sort {
        SortKey::Newest => (
            KeysetOrder::Newest.order_sql().to_string(),
            Some(KeysetOrder::Newest),
        ),
        SortKey::Oldest => (
            KeysetOrder::Oldest.order_sql().to_string(),
            Some(KeysetOrder::Oldest),
        ),
        SortKey::Relevance => (BM25_ORDER.to_string(), None),
    };
    CompiledQuery {
        sql_clauses,
        sql_params,
        generator_filter,
        required_fts,
        exclude_only_fts,
        pure_browse,
        order_sql,
        keyset_order,
    }
}

/// `images` alias with an index hint for selective `generator:` filters.
fn sql_filter_from(compiled: &CompiledQuery) -> &'static str {
    if compiled.generator_filter {
        "images i INDEXED BY idx_images_generator"
    } else {
        "images i"
    }
}

fn choose_page_mode(compiled: &CompiledQuery) -> PageMode {
    if compiled.required_fts.is_some() {
        PageMode::FtsTwoPhase
    } else {
        PageMode::Sql
    }
}

// ---------------------------------------------------------------------------
// SQL builders
// ---------------------------------------------------------------------------

struct PageSql {
    sql: String,
    params: Vec<Value>,
}

fn push_keyset_cursor(
    compiled: &CompiledQuery,
    cursor: Option<&str>,
    where_sql: &mut Vec<String>,
    params: &mut Vec<Value>,
) -> Result<i64, SearchError> {
    // Returns the offset for offset-paged (relevance) queries; keyset cursors
    // contribute a WHERE predicate instead.
    let Some(raw) = cursor else {
        return Ok(0);
    };
    match decode_cursor(raw, compiled.keyset_order.is_none())? {
        Cursor::Offset(n) => Ok(n.min(i64::MAX as u64) as i64),
        Cursor::Keyset { mtime_ns, id } => {
            let key_order = compiled
                .keyset_order
                .ok_or_else(|| SearchError::new("Cursor requires a keyset sort"))?;
            match key_order {
                KeysetOrder::Newest => {
                    where_sql.push("(i.mtime_ns < ? OR (i.mtime_ns = ? AND i.id < ?))".into());
                }
                KeysetOrder::Oldest => {
                    where_sql.push("(i.mtime_ns > ? OR (i.mtime_ns = ? AND i.id > ?))".into());
                }
            }
            params.push(Value::Integer(mtime_ns));
            params.push(Value::Integer(mtime_ns));
            params.push(Value::Integer(id));
            Ok(0)
        }
    }
}

/// Plain browse / SQL-filter mode: drive directly from `images` and stop after
/// filling the page. The browse indexes already satisfy the ORDER BY.
fn build_sql_page(
    compiled: &CompiledQuery,
    cursor: Option<&str>,
    limit: i64,
) -> Result<PageSql, SearchError> {
    let mut where_sql = vec!["i.missing = 0 AND i.hidden = 0".to_string()];
    let mut params: Vec<Value> = Vec::new();
    if let Some(ex) = &compiled.exclude_only_fts {
        where_sql.push(
            "i.id NOT IN (SELECT rowid FROM images_fts WHERE images_fts MATCH ?)".to_string(),
        );
        params.push(Value::Text(ex.clone()));
    }
    where_sql.extend(compiled.sql_clauses.iter().cloned());
    params.extend(compiled.sql_params.iter().cloned());
    let offset = push_keyset_cursor(compiled, cursor, &mut where_sql, &mut params)?;
    let mut sql = format!(
        "SELECT {CARD_COLUMNS}
         FROM {}
         LEFT JOIN favorites f ON f.image_id = i.id
         WHERE {}
         ORDER BY {} LIMIT ?",
        sql_filter_from(compiled),
        where_sql.join(" AND "),
        compiled.order_sql
    );
    params.push(Value::Integer(limit + 1));
    if compiled.keyset_order.is_none() {
        sql.push_str(" OFFSET ?");
        params.push(Value::Integer(offset));
    }
    Ok(PageSql { sql, params })
}

/// Phase one of the selective-FTS page: sort only `(id, sort key)` in FTS
/// order. The wide card columns are fetched afterwards for the page's IDs.
fn build_fts_ids_page(
    compiled: &CompiledQuery,
    fts: &str,
    cursor: Option<&str>,
    limit: i64,
) -> Result<PageSql, SearchError> {
    let mut where_sql = vec![
        "i.missing = 0 AND i.hidden = 0".to_string(),
        "images_fts MATCH ?".to_string(),
    ];
    let mut params: Vec<Value> = vec![Value::Text(fts.to_string())];
    where_sql.extend(compiled.sql_clauses.iter().cloned());
    params.extend(compiled.sql_params.iter().cloned());
    let offset = push_keyset_cursor(compiled, cursor, &mut where_sql, &mut params)?;
    let mut sql = format!(
        "SELECT i.id FROM images_fts JOIN images i ON i.id = images_fts.rowid
         WHERE {}
         ORDER BY {} LIMIT ?",
        where_sql.join(" AND "),
        compiled.order_sql
    );
    params.push(Value::Integer(limit + 1));
    if compiled.keyset_order.is_none() {
        sql.push_str(" OFFSET ?");
        params.push(Value::Integer(offset));
    }
    Ok(PageSql { sql, params })
}

fn card_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ImageCard> {
    let id: i64 = row.get(0)?;
    let filename: String = row.get(1)?;
    let folder: String = row.get(2)?;
    let width: Option<u32> = row.get(3)?;
    let height: Option<u32> = row.get(4)?;
    let favorite: i64 = row.get(5)?;
    let source: Option<String> = row.get(6)?;
    let size_bytes: i64 = row.get(7)?;
    let mtime_ns: i64 = row.get(8)?;
    let spoiled: i64 = row.get(9)?;
    Ok(ImageCard {
        id,
        filename,
        folder,
        width,
        height,
        favorite: favorite != 0,
        spoiled: spoiled != 0,
        source,
        size_bytes,
        mtime_ms: mtime_ns / 1_000_000,
    })
}

fn query_cards(
    conn: &Connection,
    sql: &str,
    params: &[Value],
) -> Result<Vec<ImageCard>, SearchError> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(params.iter()), card_from_row)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn fetch_cards_by_ids(conn: &Connection, ids: &[i64]) -> Result<Vec<ImageCard>, SearchError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let placeholders = vec!["?"; ids.len()].join(",");
    let sql = format!(
        "SELECT {CARD_COLUMNS}
         FROM images i
         LEFT JOIN favorites f ON f.image_id = i.id
         WHERE i.id IN ({placeholders})"
    );
    let params: Vec<Value> = ids.iter().map(|&id| Value::Integer(id)).collect();
    let cards = query_cards(conn, &sql, &params)?;
    let mut by_id: std::collections::HashMap<i64, ImageCard> =
        cards.into_iter().map(|c| (c.id, c)).collect();
    Ok(ids.iter().filter_map(|id| by_id.remove(id)).collect())
}

/// Compute `(total, total_capped)`. A plain unfiltered browse uses an exact
/// count; every filtered or text query uses a `RESULT_COUNT_CAP` lower bound.
fn compute_count(conn: &Connection, compiled: &CompiledQuery) -> Result<(u64, bool), SearchError> {
    if compiled.pure_browse {
        let n: i64 = conn.query_row(
            "SELECT COUNT(*) FROM images WHERE missing = 0 AND hidden = 0",
            [],
            |r| r.get(0),
        )?;
        return Ok((n.max(0) as u64, false));
    }
    let cap = RESULT_COUNT_CAP as i64;
    let (sql, params): (String, Vec<Value>) = if let Some(fts) = &compiled.required_fts {
        let mut where_sql = vec![
            "i.missing = 0 AND i.hidden = 0".to_string(),
            "images_fts MATCH ?".to_string(),
        ];
        let mut params: Vec<Value> = vec![Value::Text(fts.clone())];
        where_sql.extend(compiled.sql_clauses.iter().cloned());
        params.extend(compiled.sql_params.iter().cloned());
        (
            format!(
                "SELECT COUNT(*) FROM (
                    SELECT 1 FROM images_fts JOIN images i ON i.id = images_fts.rowid
                    WHERE {} LIMIT {}
                )",
                where_sql.join(" AND "),
                cap + 1
            ),
            params,
        )
    } else {
        let mut where_sql = vec!["i.missing = 0 AND i.hidden = 0".to_string()];
        let mut params: Vec<Value> = Vec::new();
        if let Some(ex) = &compiled.exclude_only_fts {
            where_sql.push(
                "i.id NOT IN (SELECT rowid FROM images_fts WHERE images_fts MATCH ?)".to_string(),
            );
            params.push(Value::Text(ex.clone()));
        }
        where_sql.extend(compiled.sql_clauses.iter().cloned());
        params.extend(compiled.sql_params.iter().cloned());
        (
            format!(
                "SELECT COUNT(*) FROM (
                    SELECT 1 FROM {} WHERE {} LIMIT {}
                )",
                sql_filter_from(compiled),
                where_sql.join(" AND "),
                cap + 1
            ),
            params,
        )
    };
    let n: i64 = conn.query_row(&sql, rusqlite::params_from_iter(params.iter()), |r| {
        r.get(0)
    })?;
    if n > cap {
        Ok((cap as u64, true))
    } else {
        Ok((n.max(0) as u64, false))
    }
}

pub fn search_images(
    conn: &Connection,
    request: &SearchRequest,
) -> Result<SearchResponse, SearchError> {
    let started = Instant::now();
    let parsed = parse_query(&request.query)?;
    let limit = request.limit.unwrap_or(120).clamp(1, 500) as i64;
    let compiled = compile_query(&parsed, request.sort);
    let mode = choose_page_mode(&compiled);
    let (total, total_capped) = compute_count(conn, &compiled)?;
    let cursor = request.cursor.as_deref();

    let mut items: Vec<ImageCard>;
    let has_more: bool;
    let mut next_cursor: Option<String> = None;

    match mode {
        PageMode::Sql => {
            let page = build_sql_page(&compiled, cursor, limit)?;
            items = query_cards(conn, &page.sql, &page.params)?;
            has_more = items.len() as i64 > limit;
            if has_more {
                items.truncate(limit as usize);
            }
            if has_more {
                next_cursor = match compiled.keyset_order {
                    Some(_) => items
                        .last()
                        .map(|c| encode_keyset(c.mtime_ms * 1_000_000, c.id)),
                    None => {
                        let offset = match cursor {
                            Some(raw) => match decode_cursor(raw, true)? {
                                Cursor::Offset(n) => n,
                                _ => 0,
                            },
                            None => 0,
                        };
                        Some(encode_offset(offset + limit as u64))
                    }
                };
            }
        }
        PageMode::FtsTwoPhase => {
            let fts = compiled.required_fts.as_deref().unwrap_or_default();
            let ids_page = build_fts_ids_page(&compiled, fts, cursor, limit)?;
            let mut stmt = conn.prepare(&ids_page.sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(ids_page.params.iter()), |r| {
                r.get::<_, i64>(0)
            })?;
            let mut ids = Vec::with_capacity((limit + 1) as usize);
            for row in rows {
                ids.push(row?);
            }
            has_more = ids.len() as i64 > limit;
            if has_more {
                ids.truncate(limit as usize);
            }
            items = fetch_cards_by_ids(conn, &ids)?;
            if has_more {
                next_cursor = match compiled.keyset_order {
                    Some(_) => items
                        .last()
                        .map(|c| encode_keyset(c.mtime_ms * 1_000_000, c.id)),
                    None => {
                        let offset = match cursor {
                            Some(raw) => match decode_cursor(raw, true)? {
                                Cursor::Offset(n) => n,
                                _ => 0,
                            },
                            None => 0,
                        };
                        Some(encode_offset(offset + limit as u64))
                    }
                };
            }
        }
    }

    Ok(SearchResponse {
        items,
        next_cursor,
        total,
        total_capped,
        took_ms: started.elapsed().as_secs_f64() * 1000.0,
    })
}

/// Explain the actual page query plan chosen for a search. Used by the Phase 0
/// benchmark report and tests to verify index usage.
pub fn explain_search(
    conn: &Connection,
    request: &SearchRequest,
) -> Result<Vec<String>, SearchError> {
    let parsed = parse_query(&request.query)?;
    let compiled = compile_query(&parsed, request.sort);
    let mode = choose_page_mode(&compiled);
    let page = match mode {
        PageMode::Sql => build_sql_page(&compiled, None, 100)?,
        PageMode::FtsTwoPhase => build_fts_ids_page(
            &compiled,
            compiled.required_fts.as_deref().unwrap_or_default(),
            None,
            100,
        )?,
    };
    let sql = format!("EXPLAIN QUERY PLAN {}", page.sql);
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query_map(rusqlite::params_from_iter(page.params.iter()), |r| {
        let detail: String = r.get(3)?;
        Ok(detail)
    })?;
    let mut out = Vec::new();
    while let Some(r) = rows.next() {
        out.push(r?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{add_root, open_catalog};
    use rusqlite::params;

    fn insert(
        conn: &Connection,
        root: i64,
        name: &str,
        mtime_s: i64,
        prompt: &str,
        negative: &str,
        model: &str,
        sampler: &str,
        steps: i64,
        seed: i64,
        width: i64,
    ) -> i64 {
        conn.execute(
            "INSERT INTO images(root_id, rel_path, filename, folder, ext, format, size_bytes, mtime_ns, width, height,
                source, metadata_state, parser_version, indexed_at, prompt, negative, model, sampler, steps, cfg_scale,
                seed_text, seed_num, extra)
             VALUES (?1, ?2, ?2, '', 'png', 'png', 123, ?3, ?4, 100, 'automatic1111', 'ok', 1, 0, ?5, ?6, ?7, ?8, ?9, 7.0, ?10, ?11, '')",
            params![root, name, mtime_s * 1_000_000_000i64, width, prompt, negative, model, sampler, steps, seed.to_string(), seed],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn setup() -> (tempfile::TempDir, Connection, i64) {
        let dir = tempfile::tempdir().unwrap();
        let conn = open_catalog(&dir.path().join("test.sqlite")).unwrap();
        let root = add_root(&conn, "C:/fake").unwrap();
        (dir, conn, root)
    }

    #[test]
    fn folds_spanish_accents_and_case_and_supports_prefix() {
        let (_dir, conn, root) = setup();
        insert(
            &conn,
            root,
            "a.png",
            10,
            "Una niña con globo en acción",
            "manos raras",
            "sdxl",
            "Euler a",
            30,
            1,
            1024,
        );
        insert(
            &conn,
            root,
            "b.png",
            20,
            "A cat in the snow",
            "blurry",
            "sd15",
            "Euler",
            20,
            2,
            512,
        );
        insert(
            &conn,
            root,
            "c.png",
            30,
            "Un gato dormido",
            "lowres",
            "sdxl",
            "DPM++ 2M",
            40,
            3,
            1024,
        );

        let run = |q: &str| {
            search_images(
                &conn,
                &SearchRequest {
                    query: q.into(),
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let r = run("nina accion");
        assert_eq!(r.total, 1);
        assert_eq!(r.items[0].filename, "a.png");
        let r = run("NIÑA ACCIÓN");
        assert_eq!(r.total, 1);
        // Final unquoted term is a prefix while typing.
        let r = run("nina glob");
        assert_eq!(r.total, 1);
        assert_eq!(r.items[0].filename, "a.png");
        let r = run("\"nina con globo\"");
        assert_eq!(r.total, 1);
        // No translation: Spanish "gato" must not find English "cat".
        assert_eq!(run("gato").total, 1);
        assert_eq!(run("gato cat").total, 0);
        // Negative prompt is not in free search; explicit field works.
        assert_eq!(run("manos").total, 0);
        assert_eq!(run("negative:manos").total, 1);
    }

    #[test]
    fn filters_combine_with_text_and_exclusions() {
        let (_dir, conn, root) = setup();
        let a = insert(
            &conn,
            root,
            "a.png",
            10,
            "red fox in snow",
            "blurry, lowres",
            "sdxl",
            "Euler a",
            30,
            111,
            1024,
        );
        insert(
            &conn,
            root,
            "b.png",
            20,
            "red fox at night",
            "lowres",
            "sd15",
            "Euler a",
            20,
            222,
            512,
        );
        insert(
            &conn,
            root,
            "c.png",
            30,
            "blue fox in snow",
            "blurry",
            "sdxl",
            "DPM++ 2M",
            40,
            333,
            2048,
        );
        crate::db::set_favorite(&conn, a, true).unwrap();

        let run = |q: &str| {
            search_images(
                &conn,
                &SearchRequest {
                    query: q.into(),
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let r = run("model:sdxl steps:>=30 -blurry is:favorite");
        assert_eq!(r.total, 1);
        assert_eq!(r.items[0].filename, "a.png");
        assert!(r.items[0].favorite);

        assert_eq!(
            run("red fox -negative:blurry")
                .items
                .iter()
                .map(|c| c.filename.as_str())
                .collect::<Vec<_>>(),
            vec!["b.png"]
        );
        assert_eq!(run("steps:20..30").total, 2);
        assert_eq!(run("seed:111").total, 1);
        assert_eq!(run("width:>1024").total, 1);
        assert_eq!(run("sampler:\"Euler a\" steps:<25").total, 1);
        // Free text never includes the negative prompt, so excluding a prefix
        // there only removes rows whose positive/searchable fields match it.
        assert_eq!(run("red -blur*").total, 2);
        assert_eq!(run("red -negative:blur*").total, 1);
        assert_eq!(run("red -night*").total, 1);
        assert_eq!(run("is:notfavorite").total, 2);
        assert_eq!(run("after:1970-01-01 before:2100-01-01").total, 3);
    }

    #[test]
    fn generator_filter_is_exact_sql_and_uses_generator_index() {
        let (_dir, conn, root) = setup();
        let rows = [
            ("a.png", "red fox", "openai"),
            ("b.png", "green hills", "google_gemini"),
            ("c.png", "blue whale", "xai"),
            ("d.png", "red dragon", "comfyui"),
            ("e.png", "red panda", "automatic1111"),
            ("f.png", "red apple", "unknown"),
        ];
        for (i, (name, prompt, generator)) in rows.iter().enumerate() {
            let id = insert(
                &conn,
                root,
                name,
                10 + i as i64,
                prompt,
                "",
                "model",
                "sampler",
                20,
                i as i64,
                512,
            );
            conn.execute(
                "UPDATE images SET generator=?1 WHERE id=?2",
                params![generator, id],
            )
            .unwrap();
        }
        let run = |q: &str| {
            search_images(
                &conn,
                &SearchRequest {
                    query: q.into(),
                    ..Default::default()
                },
            )
            .unwrap()
        };
        for (q, expected) in [
            ("generator:openai", "a.png"),
            ("generator:google_gemini", "b.png"),
            ("generator:xai", "c.png"),
            ("generator:comfyui", "d.png"),
            ("generator:automatic1111", "e.png"),
            ("generator:unknown_ai_claim", ""),
            ("generator:unknown", "f.png"),
        ] {
            let r = run(q);
            let names: Vec<&str> = r.items.iter().map(|c| c.filename.as_str()).collect();
            if expected.is_empty() {
                assert!(names.is_empty(), "{q} should have no matches: {names:?}");
            } else {
                assert_eq!(names, vec![expected], "{q}");
            }
        }
        // Case-insensitive canonical names and quoted values.
        assert_eq!(run("generator:OpenAI").items[0].filename, "a.png");
        assert_eq!(
            run("generator:\"Google_Gemini\"").items[0].filename,
            "b.png"
        );
        // Combines with text and other SQL predicates; excludes work too.
        assert_eq!(run("red generator:comfyui").total, 1);
        assert_eq!(run("generator:comfyui red").total, 1);
        assert_eq!(run("red -generator:openai").total, 3);
        // Generator is not in FTS: free-text search must not match it.
        assert_eq!(run("openai").total, 0);
        // Invalid values are rejected instead of silently matching nothing.
        let err = search_images(
            &conn,
            &SearchRequest {
                query: "generator:midjourney".into(),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.message.contains("Unknown generator"), "{}", err.message);
        assert!(parse_query("generator:").is_err());

        // The SQL-filter planner must use idx_images_generator for the exact
        // predicate (M1-05 acceptance).
        let parsed = parse_query("generator:google_gemini").unwrap();
        let compiled = compile_query(&parsed, SortKey::Newest);
        assert_eq!(choose_page_mode(&compiled), PageMode::Sql);
        let page = build_sql_page(&compiled, None, 120).unwrap();
        let mut stmt = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {}", page.sql))
            .unwrap();
        let plans: Vec<String> = stmt
            .query_map(rusqlite::params_from_iter(page.params.iter()), |r| {
                r.get::<_, String>(3)
            })
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert!(
            plans.iter().any(|p| p.contains("idx_images_generator")),
            "generator query plan did not use idx_images_generator: {plans:?}\nSQL: {}",
            page.sql
        );
    }

    #[test]
    fn parser_rejects_bad_input() {
        assert!(parse_query("wat:1").is_err());
        assert!(parse_query("steps:>=abc").is_err());
        assert!(parse_query("prompt:\"unterminated").is_err());
        assert!(parse_query("is:something").is_err());
        assert!(parse_query("prompt:").is_err());
        assert!(parse_query("red 123").is_ok());
        assert!(parse_query("   ").unwrap().is_empty());
    }

    #[test]
    fn keyset_pagination_visits_every_row_once() {
        let (_dir, conn, root) = setup();
        for i in 0..11 {
            insert(
                &conn,
                root,
                &format!("{i}.png"),
                100 + i,
                "same prompt",
                "",
                "m",
                "s",
                20,
                i,
                512,
            );
        }
        let mut cursor = None;
        let mut seen = Vec::new();
        let mut pages = 0;
        loop {
            let r = search_images(
                &conn,
                &SearchRequest {
                    query: "same".into(),
                    sort: SortKey::Newest,
                    cursor: cursor.clone(),
                    limit: Some(3),
                },
            )
            .unwrap();
            assert_eq!(r.total, 11);
            seen.extend(r.items.iter().map(|c| c.id));
            pages += 1;
            if r.next_cursor.is_none() {
                break;
            }
            cursor = r.next_cursor;
        }
        assert_eq!(pages, 4);
        assert_eq!(seen.len(), 11);
        let mut unique = seen.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), 11);
        // Newest first.
        let names: Vec<_> = seen
            .iter()
            .map(|id| {
                conn.query_row(
                    "SELECT filename FROM images WHERE id=?1",
                    params![id],
                    |r| r.get::<_, String>(0),
                )
                .unwrap()
            })
            .collect();
        assert_eq!(names[0], "10.png");
        assert_eq!(names[10], "0.png");
    }

    #[test]
    fn relevance_sort_and_offset_cursor() {
        let (_dir, conn, root) = setup();
        insert(&conn, root, "one.png", 10, "cat", "", "m", "s", 20, 1, 512);
        insert(
            &conn,
            root,
            "two.png",
            20,
            "cat cat cat dog",
            "",
            "m",
            "s",
            20,
            2,
            512,
        );
        insert(
            &conn,
            root,
            "three.png",
            30,
            "dog",
            "",
            "m",
            "s",
            20,
            3,
            512,
        );
        let r1 = search_images(
            &conn,
            &SearchRequest {
                query: "cat".into(),
                sort: SortKey::Relevance,
                limit: Some(1),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(r1.total, 2);
        assert_eq!(r1.items[0].filename, "two.png");
        let r2 = search_images(
            &conn,
            &SearchRequest {
                query: "cat".into(),
                sort: SortKey::Relevance,
                limit: Some(1),
                cursor: r1.next_cursor.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(r2.items[0].filename, "one.png");
        assert!(r2.next_cursor.is_none());
    }

    fn bulk_insert(conn: &Connection, root: i64, n: usize, prompt: &str, neg: &str) {
        conn.execute_batch("BEGIN").unwrap();
        for i in 0..n {
            conn.execute(
                "INSERT INTO images(root_id, rel_path, filename, folder, ext, format, size_bytes, mtime_ns, width, height,
                    source, metadata_state, parser_version, indexed_at, prompt, negative, model, sampler, steps, cfg_scale,
                    seed_text, seed_num, extra)
                 VALUES (?1, ?2, ?2, '', 'png', 'png', 123, ?3, 512, 512, 'automatic1111', 'ok', 1, 0, ?4, ?5, 'm', 's', 20, 7.0, ?6, ?7, '')",
                params![root, format!("bulk_{i:05}.png"), (1000 + i as i64) * 1_000_000_000i64, prompt, neg, i.to_string(), i as i64],
            )
            .unwrap();
        }
        conn.execute_batch("COMMIT").unwrap();
    }

    #[test]
    fn common_terms_return_ordered_pages() {
        let (_dir, conn, root) = setup();
        bulk_insert(&conn, root, 30, "ubiquitous landscape term", "");
        let resp = search_images(
            &conn,
            &SearchRequest {
                query: "ubiquitous".into(),
                limit: Some(5),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(resp.total, 30);
        assert!(!resp.total_capped);
        assert_eq!(resp.items.len(), 5);
        // Newest first: bulk rows have increasing mtime with index.
        assert_eq!(resp.items[0].filename, "bulk_00029.png");
        assert_eq!(resp.items[4].filename, "bulk_00025.png");
        // Second page through the keyset cursor continues in order.
        let page2 = search_images(
            &conn,
            &SearchRequest {
                query: "ubiquitous".into(),
                limit: Some(5),
                cursor: resp.next_cursor.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(page2.items[0].filename, "bulk_00024.png");
        assert_eq!(page2.total, 30);
    }

    #[test]
    fn filtered_counts_are_capped_while_plain_browse_stays_exact() {
        let (_dir, conn, root) = setup();
        bulk_insert(
            &conn,
            root,
            1005,
            "same searchable prompt",
            "negative words",
        );
        let filtered = search_images(
            &conn,
            &SearchRequest {
                query: "same".into(),
                limit: Some(120),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(filtered.total, RESULT_COUNT_CAP);
        assert!(filtered.total_capped);
        assert_eq!(filtered.items.len(), 120);
        let capped_with_filter = search_images(
            &conn,
            &SearchRequest {
                query: "is:notfavorite".into(),
                limit: Some(10),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(capped_with_filter.total, RESULT_COUNT_CAP);
        assert!(capped_with_filter.total_capped);
        let browse = search_images(
            &conn,
            &SearchRequest {
                query: String::new(),
                limit: Some(10),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(browse.total, 1005);
        assert!(!browse.total_capped);
        // A small filtered result keeps its exact count and is not marked capped.
        let small = search_images(
            &conn,
            &SearchRequest {
                query: "steps:20 seed:1004".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(small.total, 1);
        assert!(!small.total_capped);
        assert_eq!(small.items.len(), 1);
    }
}
