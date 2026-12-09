//! aig-search: a tantivy-backed full-text index over claude-cli session
//! transcripts.
//!
//! One document per searchable text piece (user text, assistant text block,
//! tool result, tool call input) carries its session id, entry uuid, role,
//! project path, model and timestamp — enough for the GUI to filter by
//! project/date/model/role and to jump straight to the hit's entry.
//!
//! The index is in-memory (rebuilt at startup in one transcript pass) and
//! maintained incrementally: the owner calls [`SearchIndex::sync_session`]
//! when a transcript's size on disk changed, and [`SearchIndex::retire`] for
//! sessions that disappeared.

use std::collections::{HashMap, HashSet};
use std::ops::Bound;

use aig_core::{ContentBlock, SessionSummary, TranscriptContent, TranscriptEntry, UserContent};
use tantivy::collector::TopDocs;
use tantivy::query::{BooleanQuery, Occur, Query, QueryParser, RangeQuery, TermQuery};
use tantivy::schema::{
    Field, IndexRecordOption, OwnedValue, Schema, TantivyDocument, INDEXED, STORED, STRING, TEXT,
};
use tantivy::snippet::SnippetGenerator;
use tantivy::{doc, Index, IndexReader, IndexWriter, Term};

/// Filter + paging parameters for [`SearchIndex::search`].
#[derive(Debug, Default, Clone)]
pub struct SearchQuery {
    /// Free-text query, parsed with tantivy's query language (bare terms,
    /// `"phrases"`, `field:term`, wildcards…).
    pub text: String,
    /// Exact project path filter.
    pub project: Option<String>,
    /// `user` | `assistant` | `tool`.
    pub role: Option<String>,
    /// Exact model id filter (matches assistant entries carrying a model).
    pub model: Option<String>,
    /// Inclusive lower bound on the entry timestamp, epoch milliseconds.
    pub since_ms: Option<i64>,
    /// Inclusive upper bound on the entry timestamp, epoch milliseconds.
    pub until_ms: Option<i64>,
    /// Maximum total hits returned.
    pub limit: usize,
    /// Maximum hits returned per session.
    pub max_per_session: usize,
}

/// One search result.
#[derive(Debug, Clone)]
pub struct SearchDoc {
    pub session_id: String,
    pub entry_uuid: String,
    pub role: String,
    /// Matched line, trimmed, with the query terms highlighted as
    /// `<mark>…</mark>` (safe to strip or render).
    pub snippet: String,
    pub timestamp_ms: i64,
}

/// A field's extracted searchable pieces.
fn entry_pieces(e: &TranscriptEntry) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    match &e.content {
        Some(TranscriptContent::User(UserContent::Text(t))) => out.push(("user", t.clone())),
        Some(TranscriptContent::User(UserContent::Blocks(blocks))) => {
            for b in blocks {
                match b {
                    ContentBlock::Text(t) => out.push(("user", t.clone())),
                    ContentBlock::ToolResult { content, .. } => out.push(("tool", content.clone())),
                    _ => {}
                }
            }
        }
        Some(TranscriptContent::Assistant(blocks)) => {
            for b in blocks {
                match b {
                    ContentBlock::Text(t) => out.push(("assistant", t.clone())),
                    // Tool calls index the tool name plus raw input JSON:
                    // that is where file paths and commands live.
                    ContentBlock::ToolUse { name, input, .. } => {
                        out.push(("tool", format!("{name} {}", input)));
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
    out
}

/// Parse claude-cli's ISO-8601 timestamps (`2026-11-27T14:27:45.123Z`) to
/// epoch milliseconds. Fractional seconds and trailing `Z` are handled;
/// explicit offsets are treated as UTC (they don't occur in transcripts).
fn iso_to_epoch_ms(s: &str) -> Option<i64> {
    let s = s.trim();
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || (b[10] != b'T' && b[10] != b' ') {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<i64> { s.get(r)?.parse::<i64>().ok() };
    let year = num(0..4)?;
    let month = num(5..7)?;
    let day = num(8..10)?;
    let hour = num(11..13)?;
    let min = num(14..16)?;
    let sec = num(17..19)?;
    let mut millis = 0;
    if b.len() > 20 && b[19] == b'.' {
        let frac = s[20..]
            .trim_end_matches('Z')
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>();
        if !frac.is_empty() {
            let scaled: String = frac.chars().take(3).collect();
            millis = scaled.parse::<i64>().unwrap_or(0) * 10i64.pow(3 - scaled.len() as u32);
        }
    }
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Days from civil (Howard Hinnant's algorithm), valid for proleptic
    // Gregorian calendars.
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = month;
    let d = day;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 24 + hour) * 60 * 60 + min * 60 + sec) * 1000 + millis)
}

struct Fields {
    session_id: Field,
    entry_uuid: Field,
    role: Field,
    project: Field,
    model: Field,
    timestamp_ms: Field,
    text: Field,
}

pub struct SearchIndex {
    index: Index,
    writer: IndexWriter,
    reader: IndexReader,
    fields: Fields,
    /// session_id -> staleness key (transcript size, or the
    /// service-side mtime for file-less backends) at last index time.
    indexed: HashMap<String, u64>,
    /// Set when the last commit failed; surfaced on the next search.
    commit_error: Option<String>,
}

/// Staleness key for one session: the number that changes when its
/// transcript changed. Claude transcripts are files — the byte size.
/// opencode sessions have no file (§15.4 step 5): their `size_bytes`
/// is 0 and their service-side modification time serves as the key
/// (set to "now" while a turn runs, so live sessions re-index).
fn staleness_key(summary: &SessionSummary) -> u64 {
    if summary.size_bytes > 0 {
        summary.size_bytes
    } else {
        summary
            .modified
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }
}

impl SearchIndex {
    /// Fresh in-memory index.
    pub fn in_memory() -> Self {
        let mut builder = Schema::builder();
        let session_id = builder.add_text_field("session_id", STRING | STORED);
        let entry_uuid = builder.add_text_field("entry_uuid", STRING | STORED);
        let role = builder.add_text_field("role", STRING | STORED);
        let project = builder.add_text_field("project", STRING | STORED);
        let model = builder.add_text_field("model", STRING | STORED);
        let timestamp_ms = builder.add_i64_field("timestamp_ms", INDEXED | STORED);
        let text = builder.add_text_field("text", TEXT | STORED);
        let schema = builder.build();

        let index = Index::create_in_ram(schema.clone());
        // Manual reload: tantivy's OnCommit policy reloads in a background
        // thread, so a search right after commit races it. We reload
        // synchronously in [`Self::commit`] instead.
        let reader = index
            .reader_builder()
            .reload_policy(tantivy::ReloadPolicy::Manual)
            .try_into()
            .expect("ram index reader");
        let writer = index.writer(15_000_000).expect("ram index writer");
        Self {
            index,
            writer,
            reader,
            fields: Fields {
                session_id,
                entry_uuid,
                role,
                project,
                model,
                timestamp_ms,
                text,
            },
            indexed: HashMap::new(),
            commit_error: None,
        }
    }

    /// True when the session's transcript changed since it was last
    /// indexed (or was never indexed).
    pub fn needs_reindex(&self, summary: &SessionSummary) -> bool {
        self.indexed.get(&summary.session_id) != Some(&staleness_key(summary))
    }

    /// (Re)index one session's transcript. The caller is responsible for
    /// only calling this when [`Self::needs_reindex`] says so (loading the
    /// transcript is the expensive part). Changes are visible after
    /// [`Self::commit`].
    pub fn sync_session(&mut self, summary: &SessionSummary, entries: &[TranscriptEntry]) {
        self.writer.delete_term(Term::from_field_text(
            self.fields.session_id,
            &summary.session_id,
        ));
        let project = summary
            .project_path
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned());
        for e in entries {
            let ts = e
                .timestamp
                .as_deref()
                .and_then(iso_to_epoch_ms)
                .unwrap_or(0);
            for (role, text) in entry_pieces(e) {
                if text.trim().is_empty() {
                    continue;
                }
                let mut doc = doc!(
                    self.fields.session_id => summary.session_id.as_str(),
                    self.fields.entry_uuid => e.uuid.as_str(),
                    self.fields.role => role,
                    self.fields.text => text.as_str(),
                    self.fields.timestamp_ms => ts,
                );
                if let Some(p) = &project {
                    doc.add_field_value(self.fields.project, p.as_str());
                }
                if let Some(m) = e.model_or_usertype.as_deref() {
                    doc.add_field_value(self.fields.model, m);
                }
                if let Err(e) = self.writer.add_document(doc) {
                    // Keep indexing (a single bad document must not break the
                    // session); the count in `indexed` still advances.
                    self.commit_error = Some(format!("add_document failed: {e}"));
                }
            }
        }
        self.indexed
            .insert(summary.session_id.clone(), staleness_key(summary));
    }

    /// Delete every document of sessions not in `keep` (e.g. transcripts
    /// removed from disk). Visible after [`Self::commit`].
    pub fn retire(&mut self, keep: &HashSet<String>) {
        let gone: Vec<String> = self
            .indexed
            .keys()
            .filter(|id| !keep.contains(*id))
            .cloned()
            .collect();
        for id in gone {
            self.writer
                .delete_term(Term::from_field_text(self.fields.session_id, &id));
            self.indexed.remove(&id);
        }
    }

    /// Make staged changes searchable. Call once after a batch of
    /// sync/retire operations.
    pub fn commit(&mut self) {
        if let Err(e) = self.writer.commit() {
            self.commit_error = Some(e.to_string());
            return;
        }
        if let Err(e) = self.reader.reload() {
            self.commit_error = Some(format!("reload failed: {e}"));
        }
    }

    /// Number of documents in the index (after the last commit).
    pub fn num_docs(&self) -> usize {
        self.reader.searcher().num_docs() as usize
    }

    /// Number of sessions currently indexed.
    pub fn indexed_sessions(&self) -> usize {
        self.indexed.len()
    }

    /// Run a query. Snippets carry `<mark>` highlights around the matched
    /// terms; results are ordered by relevance, capped by `limit` and
    /// `max_per_session`.
    pub fn search(&self, q: &SearchQuery) -> Result<Vec<SearchDoc>, String> {
        if q.text.trim().is_empty() || q.limit == 0 {
            return Ok(Vec::new());
        }
        if let Some(err) = &self.commit_error {
            return Err(format!("index commit failed: {err}"));
        }
        let searcher = self.reader.searcher();

        let parser = QueryParser::for_index(&self.index, vec![self.fields.text]);
        let text_query = parser
            .parse_query(q.text.trim())
            .map_err(|e| format!("bad query: {e}"))?;

        let mut subqueries: Vec<(Occur, Box<dyn Query>)> = vec![(Occur::Must, text_query)];
        let term_filter = |field: Field, value: &Option<String>| {
            value.as_deref().filter(|v| !v.is_empty()).map(|v| {
                Box::new(TermQuery::new(
                    Term::from_field_text(field, v),
                    IndexRecordOption::Basic,
                )) as Box<dyn Query>
            })
        };
        for (field, value) in [
            (self.fields.project, &q.project),
            (self.fields.role, &q.role),
            (self.fields.model, &q.model),
        ] {
            if let Some(f) = term_filter(field, value) {
                subqueries.push((Occur::Must, f));
            }
        }
        if q.since_ms.is_some() || q.until_ms.is_some() {
            subqueries.push((
                Occur::Must,
                Box::new(RangeQuery::new(
                    q.since_ms
                        .map(|v| Bound::Included(Term::from_field_i64(self.fields.timestamp_ms, v)))
                        .unwrap_or(Bound::Unbounded),
                    q.until_ms
                        .map(|v| Bound::Included(Term::from_field_i64(self.fields.timestamp_ms, v)))
                        .unwrap_or(Bound::Unbounded),
                )),
            ));
        }
        let query = BooleanQuery::new(subqueries);

        // Over-fetch so per-session capping can still fill the limit.
        let fetch = q.limit.saturating_mul(4).clamp(q.limit, 500);
        let top = searcher
            .search(&query, &TopDocs::with_limit(fetch))
            .map_err(|e| format!("search failed: {e}"))?;

        let snipper = SnippetGenerator::create(&searcher, &query, self.fields.text)
            .map_err(|e| format!("snippet setup failed: {e}"))?;

        let mut per_session: HashMap<String, usize> = HashMap::new();
        let mut out = Vec::new();
        for (_score, addr) in top {
            if out.len() >= q.limit {
                break;
            }
            let doc: TantivyDocument = searcher
                .doc(addr)
                .map_err(|e| format!("doc fetch failed: {e}"))?;
            let session_id = doc_str(&doc, self.fields.session_id);
            let count = per_session.entry(session_id.clone()).or_insert(0);
            if *count >= q.max_per_session {
                continue;
            }
            *count += 1;

            let text = doc_str(&doc, self.fields.text);
            let snip = snipper.snippet_from_doc(&doc);
            // First highlighted term's offset inside the fragment; 0 when
            // the generator produced no explicit range (rare).
            let pos_in_fragment = snip.highlighted().first().map(|r| r.start).unwrap_or(0);
            out.push(SearchDoc {
                session_id,
                entry_uuid: doc_str(&doc, self.fields.entry_uuid),
                role: doc_str(&doc, self.fields.role),
                snippet: oneline_snippet(&text, snip.fragment(), pos_in_fragment),
                timestamp_ms: match doc.get_first(self.fields.timestamp_ms) {
                    Some(v) => match OwnedValue::from(v) {
                        OwnedValue::I64(ms) => ms,
                        OwnedValue::U64(ms) => ms as i64,
                        _ => 0,
                    },
                    None => 0,
                },
            });
        }
        Ok(out)
    }
}

/// First stored string value of a field, or "".
fn doc_str(doc: &TantivyDocument, field: Field) -> String {
    match doc.get_first(field).map(OwnedValue::from) {
        Some(OwnedValue::Str(s)) => s,
        _ => String::new(),
    }
}

/// Collapse the match to the source line containing it, trimmed and capped
/// (the way a transcript hit reads best in a one-line result list).
/// `fragment` is a window of `source_text` around the match;
/// `pos_in_fragment` points at the first matched term inside it.
fn oneline_snippet(source_text: &str, fragment: &str, pos_in_fragment: usize) -> String {
    let cap = |line: &str| -> String {
        let trimmed = line.trim();
        let mut s: String = trimmed.chars().take(120).collect();
        if trimmed.chars().count() > 120 {
            s.push('…');
        }
        s
    };
    // Locate the fragment inside the source, then the line around the
    // match position.
    if let Some(at) = source_text.find(fragment) {
        let match_at = at + pos_in_fragment.min(fragment.len().saturating_sub(1));
        let start = source_text[..match_at]
            .rfind('\n')
            .map(|p| p + 1)
            .unwrap_or(0);
        let end = source_text[match_at..]
            .find('\n')
            .map(|p| match_at + p)
            .unwrap_or(source_text.len());
        return cap(&source_text[start..end]);
    }
    // Fragment not found verbatim (shouldn't happen); show it directly.
    cap(fragment)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(id: &str, size: u64, project: Option<&str>) -> SessionSummary {
        SessionSummary {
            file_path: format!("/tmp/{id}.jsonl").into(),
            session_id: id.into(),
            backend: Default::default(),
            project_path: project.map(std::path::PathBuf::from),
            title: id.into(),
            first_timestamp: None,
            last_timestamp: None,
            size_bytes: size,
            line_count: 0,
            models: Vec::new(),
            git_branch: None,
            modified: None,
            stats: Default::default(),
        }
    }

    fn entry(uuid: &str, ts: &str, json_content: &str) -> TranscriptEntry {
        let line = format!(
            r#"{{"type":"user","uuid":"{uuid}","timestamp":"{ts}","message":{{"role":"user","content":{json_content}}}}}"#
        );
        aig_core::sessions::parse_line(&line)
    }

    fn assistant_entry(uuid: &str, ts: &str, text: &str, model: &str) -> TranscriptEntry {
        let line = format!(
            r#"{{"type":"assistant","uuid":"{uuid}","timestamp":"{ts}","message":{{"role":"assistant","model":"{model}","content":[{{"type":"text","text":"{text}"}}]}}}}"#
        );
        aig_core::sessions::parse_line(&line)
    }

    fn query(text: &str) -> SearchQuery {
        SearchQuery {
            text: text.into(),
            limit: 100,
            max_per_session: 5,
            ..Default::default()
        }
    }

    /// File-less backends (opencode, §15.4 step 5) carry no size; their
    /// service-side modification time is the staleness key. A summary
    /// with size 0 + a modified time must index, stay stable while the
    /// time is unchanged, and re-index when the service reports a new
    /// modification time (a running turn bumps it continuously).
    #[test]
    fn file_less_sessions_reindex_on_mtime() {
        let mut idx = SearchIndex::in_memory();
        let base = summary("oc1", 0, Some("/home/u/proj"));
        let t0 = std::time::UNIX_EPOCH + std::time::Duration::from_millis(1_700_000_000_000);
        let mut s = base.clone();
        s.backend = aig_core::Backend::Opencode;
        s.modified = Some(t0);

        assert!(idx.needs_reindex(&s), "never indexed");
        idx.sync_session(
            &s,
            &[entry(
                "u1",
                "2026-11-26T10:00:00.000Z",
                r#""oc needle one""#,
            )],
        );
        idx.commit();
        assert!(!idx.needs_reindex(&s), "same mtime: stable");

        let mut newer = s.clone();
        newer.modified = Some(t0 + std::time::Duration::from_secs(60));
        assert!(idx.needs_reindex(&newer), "new mtime: re-index");

        // An old-style summary (size 0, no mtime) still indexes and
        // stays stable rather than re-indexing on every sync.
        let mut bare = base;
        bare.session_id = "bare".into();
        idx.sync_session(&bare, &[]);
        idx.commit();
        assert!(!idx.needs_reindex(&bare));
    }

    #[test]
    fn search_finds_roles_and_snippets() {
        let mut idx = SearchIndex::in_memory();
        let s = summary("s1", 10, Some("/home/u/proj"));
        idx.sync_session(
            &s,
            &[
                entry(
                    "u1",
                    "2026-11-26T10:00:00.000Z",
                    r#""first question about flaky tests""#,
                ),
                assistant_entry(
                    "a1",
                    "2026-11-26T10:00:05.000Z",
                    "the flaky test sleeps too long",
                    "sonnet-4-5",
                ),
            ],
        );
        idx.commit();

        let hits = idx.search(&query("flaky")).unwrap();
        assert_eq!(hits.len(), 2);
        assert!(hits
            .iter()
            .any(|h| h.role == "user" && h.entry_uuid == "u1"));
        assert!(hits
            .iter()
            .any(|h| h.role == "assistant" && h.entry_uuid == "a1" && h.snippet.contains("flaky")));

        // Filters: role, project, model.
        let by_role = SearchQuery {
            role: Some("user".into()),
            ..query("flaky")
        };
        assert_eq!(idx.search(&by_role).unwrap().len(), 1);
        let by_project = SearchQuery {
            project: Some("/home/u/proj".into()),
            ..query("flaky")
        };
        assert_eq!(idx.search(&by_project).unwrap().len(), 2);
        let wrong_project = SearchQuery {
            project: Some("/nope".into()),
            ..query("flaky")
        };
        assert!(idx.search(&wrong_project).unwrap().is_empty());
        let by_model = SearchQuery {
            model: Some("sonnet-4-5".into()),
            ..query("flaky")
        };
        assert_eq!(idx.search(&by_model).unwrap().len(), 1);

        // Date range: everything is after 2026-11-27.
        let none = SearchQuery {
            since_ms: Some(iso_to_epoch_ms("2026-11-27T00:00:00Z").unwrap()),
            ..query("flaky")
        };
        assert!(idx.search(&none).unwrap().is_empty());
        let all = SearchQuery {
            until_ms: Some(iso_to_epoch_ms("2026-11-27T00:00:00Z").unwrap()),
            ..query("flaky")
        };
        assert_eq!(idx.search(&all).unwrap().len(), 2);

        // Phrase query like the old substring search.
        assert_eq!(idx.search(&query("\"first question\"")).unwrap().len(), 1);

        assert_eq!(idx.search(&query("")).unwrap().len(), 0);
    }

    #[test]
    fn incremental_resync_and_retire() {
        let mut idx = SearchIndex::in_memory();
        let s = summary("s1", 10, None);
        idx.sync_session(&s, &[entry("u1", "2026-11-26T10:00:00Z", r#""needle v1""#)]);
        idx.commit();
        assert!(idx.search(&query("needle")).unwrap().len() == 1);
        assert!(!idx.needs_reindex(&s));

        // Same size on disk -> not resynced (no reload needed).
        let changed = summary("s1", 42, None);
        assert!(idx.needs_reindex(&changed));
        idx.sync_session(
            &changed,
            &[entry("u1", "2026-11-26T10:00:00Z", r#""needle v2 only""#)],
        );
        idx.commit();
        let hits = idx.search(&query("needle")).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(
            hits[0].snippet.contains("v2"),
            "old content must be gone: {:?}",
            hits[0].snippet
        );

        // Retire removes the session entirely.
        idx.retire(&HashSet::new());
        idx.commit();
        assert!(idx.search(&query("needle")).unwrap().is_empty());
        assert_eq!(idx.indexed_sessions(), 0);
        // A stale reference to a retired session is re-indexed on demand.
        assert!(idx.needs_reindex(&changed));
    }

    #[test]
    fn per_session_cap_and_limit() {
        let mut idx = SearchIndex::in_memory();
        let s = summary("s1", 1, None);
        let entries: Vec<_> = (0..10)
            .map(|i| entry(&format!("u{i}"), "2026-11-26T10:00:00Z", r#""needle here""#))
            .collect();
        idx.sync_session(&s, &entries);
        idx.commit();

        let capped = idx.search(&query("needle")).unwrap();
        assert_eq!(capped.len(), 5, "max_per_session");
        let tight = SearchQuery {
            limit: 2,
            max_per_session: 5,
            ..query("needle")
        };
        assert_eq!(idx.search(&tight).unwrap().len(), 2);
    }

    #[test]
    fn tool_inputs_are_searchable() {
        let mut idx = SearchIndex::in_memory();
        let s = summary("s1", 1, None);
        let line = r#"{"type":"assistant","uuid":"a1","timestamp":"2026-11-26T10:00:00Z","message":{"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"Edit","input":{"file_path":"/home/u/src/main.rs"}}]}}"#;
        idx.sync_session(&s, &[aig_core::sessions::parse_line(line)]);
        idx.commit();
        let hits = idx.search(&query("main.rs")).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].role, "tool");
        assert_eq!(hits[0].entry_uuid, "a1");
    }

    #[test]
    fn iso_timestamps_parse() {
        assert_eq!(
            iso_to_epoch_ms("2026-11-27T14:27:45.123Z"),
            Some(1_795_789_665_123)
        );
        assert_eq!(iso_to_epoch_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            iso_to_epoch_ms("2024-02-29T12:00:00.5Z"),
            Some(1_709_208_000_500)
        );
        assert_eq!(iso_to_epoch_ms("garbage"), None);
        assert_eq!(iso_to_epoch_ms("2026-13-40T99:99:99Z"), None);
    }
}
