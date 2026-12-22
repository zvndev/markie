//! The Library: every document the device index found, searchable and
//! filterable by type. Plain state owned by the workspace; no rendering here.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use markie_core::doc_text::{SearchResponse, SearchRow, search_pool};
use markie_core::formats::FormatKind;
use markie_core::index::{IndexSnapshot, IndexedDoc, Truncation};
use markie_core::registry::RecentFile;
use markie_core::search::{Hit, LibraryQuery, SearchIndex};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LibraryTab {
    #[default]
    All,
    Recent,
    Starred,
}

/// The Library panel's sort menu (`library-document-filters.tsx`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortOrder {
    #[default]
    Default,
    Recent,
    Name,
    Type,
    /// "Date created", newest first; Markie RS's own, on the Recent page.
    Created,
}

impl SortOrder {
    /// The Library panel's menu, as Electron's.
    pub const ALL: [SortOrder; 4] = [SortOrder::Default, SortOrder::Recent, SortOrder::Name, SortOrder::Type];
    /// The Recent page's menu: Electron's, then Date created.
    pub const RECENT_PAGE: [SortOrder; 5] = [SortOrder::Default, SortOrder::Recent, SortOrder::Name, SortOrder::Type, SortOrder::Created];

    pub fn label(self) -> &'static str {
        match self {
            SortOrder::Default => "Default order",
            SortOrder::Recent => "Most recent",
            SortOrder::Name => "Name",
            SortOrder::Type => "Type",
            SortOrder::Created => "Date created",
        }
    }
}

/// What the background body search needs (Electron's `doc-search`).
pub struct BodySearch {
    pub pool: Arc<Vec<SearchRow>>,
    pub text: String,
    pub formats: Vec<FormatKind>,
}

struct BodyResults {
    text: String,
    formats: Vec<FormatKind>,
    coverage: (usize, usize, bool),
    docs: Vec<IndexedDoc>,
    hits: Vec<Hit>,
}

#[derive(Default)]
pub struct Library {
    /// Index rows plus recent files the walk missed, for body search. Built
    /// once per index, shared like `docs`.
    pool: Arc<Vec<SearchRow>>,
    body: Option<BodyResults>,
    /// Bodies scanned, eligible rows, and whether results are incomplete for the current query.
    pub body_coverage: Option<(usize, usize, bool)>,
    pub sort: SortOrder,
    pub tab: LibraryTab,
    /// Shared between the Browse panel and search, never copied.
    docs: Rc<Vec<IndexedDoc>>,
    recent: Vec<IndexedDoc>,
    starred: Vec<IndexedDoc>,
    /// Lowercase keys for each list, built when the list changes (off the
    /// main thread for the index), not per query. Shared with `docs`.
    docs_index: Rc<SearchIndex>,
    query: LibraryQuery,
    hits: Vec<Hit>,
    revision: u64,
    pub scanning: bool,
    pub truncated: bool,
    /// Why the last walk stopped early, when it did.
    pub truncation: Option<Truncation>,
    /// When the index on show was walked, in ms since the epoch. 0 before any.
    pub scanned_at_ms: u128,
    /// Folders that hold at least one indexed document.
    pub folders: usize,
    /// When each Recent row was last opened, in ms (`lastOpenedAt`).
    opened_at: HashMap<PathBuf, f64>,
    /// Recent rows whose file is gone (`exists: false`): still listed,
    /// "Missing on disk".
    missing: std::collections::HashSet<PathBuf>,
    /// When each Recent row's file was made (its birth time), in ms. Absent
    /// when the file system does not say.
    created_at: HashMap<PathBuf, f64>,
}

/// A file's creation time (birth time on macOS), in ms; None when the file
/// system does not keep one or the file is gone.
pub fn birth_ms(path: &std::path::Path) -> Option<f64> {
    created_ms(&std::fs::metadata(path).ok()?)
}

fn created_ms(meta: &std::fs::Metadata) -> Option<f64> {
    let made = meta.created().ok()?;
    let ms = made.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as f64;
    (ms > 0.).then_some(ms)
}

/// A batch of registry rows ready for the UI. Reuse each file's stat for
/// both its row and its creation time; never read its contents here.
#[derive(Default)]
pub struct RecentRows {
    rows: Vec<IndexedDoc>,
    missing: std::collections::HashSet<PathBuf>,
    opened: HashMap<PathBuf, f64>,
    created: HashMap<PathBuf, f64>,
}

impl RecentRows {
    pub fn read(files: impl IntoIterator<Item = RecentFile>) -> Self {
        let mut batch = Self::default();
        batch.extend(files);
        batch
    }

    pub fn extend(&mut self, files: impl IntoIterator<Item = RecentFile>) {
        for RecentFile { path, last_opened_at, .. } in files {
            self.push(&path);
            self.opened.insert(path, markie_core::clock::parse_iso(&last_opened_at).map_or(0., |ms| ms as f64));
        }
    }

    fn push(&mut self, path: &std::path::Path) {
        if let Some((row, created)) = row_for(path) {
            if let Some(time) = created {
                self.created.insert(path.to_path_buf(), time);
            }
            self.rows.push(row);
        } else {
            self.missing.insert(path.to_path_buf());
            self.rows.push(missing_row(path));
        }
    }
}

impl Library {
    /// Takes an `IndexSnapshot` (its search keys built here) or a
    /// [`PreparedSnapshot`] built off the main thread.
    pub fn set_snapshot(&mut self, prepared: impl Into<PreparedSnapshot>) {
        let PreparedSnapshot { snapshot, index, folders } = prepared.into();
        self.truncated = snapshot.truncated.is_some();
        self.truncation = snapshot.truncated;
        self.scanned_at_ms = snapshot.scanned_at_ms;
        self.folders = folders;
        self.docs = Rc::new(snapshot.files);
        self.docs_index = Rc::new(index);
        self.pool = Arc::new(Vec::new());
        self.body = None;
        self.refresh();
    }

    /// Build the body-search pool: the index plus `recent` files outside it.
    pub fn build_pool(&mut self, recent: &[PathBuf]) {
        self.pool = Arc::new(search_pool(&self.docs, recent));
    }

    /// The body search to run for the current text, when one is owed.
    pub fn body_search(&self) -> Option<BodySearch> {
        if self.tab != LibraryTab::All || self.current_body().is_some() {
            return None;
        }
        Some(BodySearch { pool: self.pool.clone(), text: self.query.text.clone(), formats: self.query.formats.clone() })
    }

    /// Ranked hits from `markie_core::doc_text::search_documents`. Dropped when
    /// the query moved on while it ran.
    pub fn set_body_results(&mut self, text: &str, formats: &[FormatKind], resp: SearchResponse) {
        if resp.superseded || text != self.query.text || formats != self.query.formats.as_slice() {
            return;
        }
        let by_path: HashMap<&std::path::Path, &IndexedDoc> = self.docs.iter().map(|d| (d.path.as_path(), d)).collect();
        let mut docs = Vec::with_capacity(resp.results.len());
        let mut hits = Vec::with_capacity(resp.results.len());
        for (index, r) in resp.results.into_iter().enumerate() {
            docs.push(by_path.get(r.path.as_path()).map(|d| (*d).clone()).unwrap_or(IndexedDoc {
                path: r.path,
                name: r.name,
                dir: r.dir,
                mtime_ms: r.mtime_ms,
                size: 0,
                format: r.format,
                snippet: None,
            }));
            let (excerpt, marks) = r.excerpt.map_or((None, Vec::new()), |e| (Some(e.text), e.marks));
            hits.push(Hit { index, score: 0, excerpt, marks });
        }
        let coverage = (resp.scanned, resp.total, resp.partial);
        self.body = Some(BodyResults { text: text.into(), formats: formats.to_vec(), coverage, docs, hits });
        self.refresh();
    }

    fn current_body(&self) -> Option<&BodyResults> {
        self.body.as_ref().filter(|b| {
            self.tab == LibraryTab::All && b.text == self.query.text && b.formats == self.query.formats
        })
    }

    /// Use another Library's index without copying it.
    pub fn share_docs_from(&mut self, other: &Library) {
        self.truncated = other.truncated;
        self.docs = other.docs.clone();
        self.docs_index = other.docs_index.clone();
        self.pool = other.pool.clone();
        self.body = None;
        self.refresh();
    }

    pub fn set_tab(&mut self, tab: LibraryTab) {
        self.tab = tab;
        self.refresh();
    }

    /// The registry's `last_opened_at` per path, for "Most recent".
    #[cfg(test)]
    pub fn set_opened_at(&mut self, opened: impl IntoIterator<Item = (PathBuf, String)>) {
        self.opened_at = opened.into_iter().map(|(p, at)| (p, markie_core::clock::parse_iso(&at).map_or(0., |ms| ms as f64))).collect();
    }

    /// Recent and starred lists come from the registry as paths.
    /// Both lists at once, stat on the calling thread. The window uses
    /// [`RecentRows::read`] off the main thread instead.
    #[cfg(test)]
    pub fn set_lists(&mut self, recent: Vec<std::path::PathBuf>, starred: Vec<std::path::PathBuf>) {
        let mut batch = RecentRows::default();
        for path in recent {
            batch.push(&path);
        }
        self.set_rows(batch.rows, batch.missing, Self::rows_for(starred));
    }

    /// Rows for registry paths. Each needs a stat, so the window calls this
    /// off the main thread and hands the result to [`Self::set_rows`].
    pub fn rows_for(paths: Vec<std::path::PathBuf>) -> Vec<IndexedDoc> {
        paths.into_iter().filter_map(|p| row_for(&p).map(|(row, _)| row)).collect()
    }

    pub fn set_history(&mut self, batch: RecentRows, starred: Vec<IndexedDoc>) {
        self.opened_at = batch.opened;
        self.created_at = batch.created;
        self.set_rows(batch.rows, batch.missing, starred);
    }

    /// The filter or sort may have changed while older files were checked.
    pub fn append_history(&mut self, batch: RecentRows) {
        self.recent.extend(batch.rows);
        self.missing.extend(batch.missing);
        self.opened_at.extend(batch.opened);
        self.created_at.extend(batch.created);
        if self.tab != LibraryTab::All {
            self.refresh();
        }
    }

    /// When a row's file was created, in ms; None when unknown.
    pub fn created_ms(&self, path: &std::path::Path) -> Option<f64> {
        self.created_at.get(path).copied().filter(|t| t.is_finite() && *t > 0.)
    }

    pub fn set_rows(&mut self, recent: Vec<IndexedDoc>, missing: std::collections::HashSet<PathBuf>, starred: Vec<IndexedDoc>) {
        self.recent = recent;
        self.missing = missing;
        self.starred = starred;
        // The All tab's hits do not depend on these lists.
        if self.tab != LibraryTab::All {
            self.refresh();
        }
    }

    /// When a row was last opened, in ms; 0 when it never was here.
    pub fn opened_ms(&self, path: &std::path::Path) -> f64 {
        self.opened_at.get(path).copied().filter(|t| t.is_finite() && *t > 0.).unwrap_or(0.)
    }

    /// The row's file is gone from disk.
    pub fn is_missing(&self, path: &std::path::Path) -> bool {
        self.missing.contains(path)
    }

    pub fn set_text(&mut self, text: &str) {
        if self.query.text != text {
            self.query.text = text.to_string();
            self.refresh();
        }
    }

    pub fn toggle_format(&mut self, kind: FormatKind) {
        if let Some(i) = self.query.formats.iter().position(|k| *k == kind) {
            self.query.formats.remove(i);
        } else {
            self.query.formats.push(kind);
        }
        self.refresh();
    }

    /// One type or every type, as the Library's type menu picks.
    pub fn set_only_format(&mut self, kind: Option<FormatKind>) {
        self.query.formats = kind.into_iter().collect();
        self.refresh();
    }

    pub fn only_format(&self) -> Option<FormatKind> {
        match self.query.formats.as_slice() {
            [k] => Some(*k),
            _ => None,
        }
    }

    pub fn set_sort(&mut self, sort: SortOrder) {
        self.sort = sort;
        self.refresh();
    }

    pub fn text(&self) -> &str {
        &self.query.text
    }

    pub fn query_active(&self) -> bool {
        !self.query.text.trim().is_empty() || !self.query.formats.is_empty() || self.sort != SortOrder::Default
    }

    pub fn clear_query(&mut self) {
        self.query = LibraryQuery::default();
        self.sort = SortOrder::Default;
        self.refresh();
    }

    pub fn clear_formats(&mut self) {
        self.query.formats.clear();
        self.refresh();
    }

    pub fn is_filtered(&self, kind: FormatKind) -> bool {
        self.query.formats.contains(&kind)
    }

    pub fn has_filters(&self) -> bool {
        !self.query.formats.is_empty()
    }

    pub fn total(&self) -> usize {
        self.source().len()
    }

    fn source(&self) -> &[IndexedDoc] {
        match self.tab {
            LibraryTab::All => &self.docs,
            LibraryTab::Recent => &self.recent,
            LibraryTab::Starred => &self.starred,
        }
    }

    pub fn hits(&self) -> &[Hit] {
        &self.hits
    }

    /// Invalidates derived layouts even when a new query has the same count.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn doc(&self, hit: &Hit) -> &IndexedDoc {
        match self.current_body() {
            Some(b) => &b.docs[hit.index],
            None => &self.source()[hit.index],
        }
    }

    /// The index rows (for the Projects pass).
    pub fn docs(&self) -> &[IndexedDoc] {
        &self.docs
    }

    fn refresh(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.body_coverage = self.current_body().map(|b| b.coverage);
        if self.tab != LibraryTab::All {
            // The Library panel's lists filter and sort like Electron's
            // `queryLibraryDocuments`, never ranking or reading bodies.
            self.hits = query_rows_created(self.source(), &self.query, self.sort, &self.opened_at, &self.created_at);
            return;
        }
        let (mut hits, docs) = match self.current_body() {
            Some(b) => (b.hits.clone(), b.docs.as_slice()),
            None => (self.docs_index.search(self.source(), &self.query), self.source()),
        };
        match self.sort {
            SortOrder::Default => {}
            SortOrder::Recent => hits.sort_by(|a, b| docs[b.index].mtime_ms.total_cmp(&docs[a.index].mtime_ms)),
            SortOrder::Name => hits.sort_by_key(|h| docs[h.index].name.to_lowercase()),
            SortOrder::Type => hits.sort_by_key(|h| (docs[h.index].format.label(), docs[h.index].name.to_lowercase())),
            // The index keeps no birth times: Browse never offers this order.
            SortOrder::Created => {}
        }
        self.hits = hits;
    }
}

/// `LibraryFormat` ids, which Electron's Type sort compares as text.
pub fn library_format_id(kind: FormatKind) -> &'static str {
    match kind {
        FormatKind::Markdown => "markdown",
        FormatKind::Darkmown => "darkmown",
        FormatKind::Text => "text",
        FormatKind::Csv => "csv",
        FormatKind::Json => "json",
        FormatKind::Yaml => "yaml",
        FormatKind::Xml => "xml",
        FormatKind::Docx => "docx",
        FormatKind::Doc => "doc",
        FormatKind::Rtf => "rtf",
        FormatKind::Html => "html",
        FormatKind::Odt => "odt",
        FormatKind::Unsupported => "other",
    }
}

/// `matchesLibraryDocument` for a native row: the type, then every word in
/// the name or the path. Native rows carry no body, so none is searched.
fn matches_row(doc: &IndexedDoc, query: &LibraryQuery) -> bool {
    if !query.formats.is_empty() && !query.formats.contains(&doc.format) {
        return false;
    }
    let words: Vec<String> = query.text.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return true;
    }
    let fields = [doc.name.to_lowercase(), doc.path.to_string_lossy().to_lowercase()];
    words.iter().all(|w| fields.iter().any(|f| f.contains(w.as_str())))
}

/// `queryLibraryDocuments` over rows in the panel's order (newest open
/// first): filter, then a stable sort by `compareLibraryDocuments`. Its key
/// is the path; "Most recent" compares `lastOpenedAt` (0 when unknown).
#[cfg(test)]
pub fn query_rows(docs: &[IndexedDoc], query: &LibraryQuery, sort: SortOrder, opened_at: &HashMap<PathBuf, f64>) -> Vec<Hit> {
    query_rows_created(docs, query, sort, opened_at, &HashMap::new())
}

/// [`query_rows`] with birth times, for "Date created": newest first, rows
/// with no known time last.
pub fn query_rows_created(
    docs: &[IndexedDoc],
    query: &LibraryQuery,
    sort: SortOrder,
    opened_at: &HashMap<PathBuf, f64>,
    created_at: &HashMap<PathBuf, f64>,
) -> Vec<Hit> {
    let mut hits: Vec<Hit> = (0..docs.len())
        .filter(|&i| matches_row(&docs[i], query))
        .map(|index| Hit { index, score: 0, excerpt: None, marks: Vec::new() })
        .collect();
    let lower = |i: usize| docs[i].name.to_lowercase();
    let key = |i: usize| docs[i].path.to_string_lossy().into_owned();
    let tie = |a: usize, b: usize| lower(a).cmp(&lower(b)).then_with(|| key(a).to_lowercase().cmp(&key(b).to_lowercase())).then_with(|| key(a).cmp(&key(b)));
    match sort {
        SortOrder::Default => {}
        SortOrder::Recent => {
            let at = |i: usize| opened_at.get(&docs[i].path).copied().filter(|t| t.is_finite() && *t > 0.).unwrap_or(0.);
            hits.sort_by(|a, b| at(b.index).total_cmp(&at(a.index)).then_with(|| tie(a.index, b.index)))
        }
        SortOrder::Name => hits.sort_by(|a, b| tie(a.index, b.index)),
        SortOrder::Type => hits.sort_by(|a, b| {
            library_format_id(docs[a.index].format).cmp(library_format_id(docs[b.index].format)).then_with(|| tie(a.index, b.index))
        }),
        SortOrder::Created => {
            let made = |i: usize| created_at.get(&docs[i].path).copied().filter(|t| t.is_finite() && *t > 0.).unwrap_or(0.);
            hits.sort_by(|a, b| made(b.index).total_cmp(&made(a.index)).then_with(|| tie(a.index, b.index)))
        }
    }
    hits
}

/// A registry row whose file is no longer on disk.
fn missing_row(path: &std::path::Path) -> IndexedDoc {
    IndexedDoc {
        path: path.to_path_buf(),
        name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        dir: path.parent().map(|p| p.to_path_buf()).unwrap_or_default(),
        mtime_ms: 0.0,
        size: 0,
        format: markie_core::formats::classify(&path.to_string_lossy()),
        snippet: None,
    }
}

/// A snapshot with its search keys built, off the main thread.
pub struct PreparedSnapshot {
    snapshot: IndexSnapshot,
    index: SearchIndex,
    folders: usize,
}

impl PreparedSnapshot {
    pub fn new(snapshot: IndexSnapshot) -> Self {
        let index = SearchIndex::new(&snapshot.files);
        let folders = snapshot.files.iter().map(|f| f.dir.as_path()).collect::<std::collections::HashSet<_>>().len();
        Self { snapshot, index, folders }
    }

    pub fn elapsed_ms(&self) -> u128 {
        self.snapshot.elapsed_ms
    }

    pub fn len(&self) -> usize {
        self.snapshot.files.len()
    }

    pub fn files(&self) -> &[IndexedDoc] {
        &self.snapshot.files
    }
}

impl From<IndexSnapshot> for PreparedSnapshot {
    fn from(snapshot: IndexSnapshot) -> Self {
        Self::new(snapshot)
    }
}

/// A Library row for a path that is not necessarily in the device index.
fn row_for(path: &std::path::Path) -> Option<(IndexedDoc, Option<f64>)> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let row = IndexedDoc {
        path: path.to_path_buf(),
        name: path.file_name()?.to_string_lossy().into_owned(),
        dir: path.parent()?.to_path_buf(),
        mtime_ms: meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0.0, |d| d.as_secs_f64() * 1000.0),
        size: meta.len(),
        format: markie_core::formats::classify(&path.to_string_lossy()),
        snippet: None,
    };
    Some((row, created_ms(&meta)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn doc(name: &str, ms: f64, format: FormatKind) -> IndexedDoc {
        IndexedDoc {
            path: PathBuf::from(format!("/x/{name}")),
            name: name.into(),
            dir: PathBuf::from("/x"),
            mtime_ms: ms,
            size: 1,
            format,
            snippet: None,
        }
    }

    #[test]
    fn date_created_sorts_newest_first_and_unknown_last() {
        let docs = vec![doc("a.md", 1., FormatKind::Markdown), doc("b.md", 1., FormatKind::Markdown), doc("c.md", 1., FormatKind::Markdown)];
        let created: HashMap<PathBuf, f64> = [(PathBuf::from("/x/a.md"), 100.), (PathBuf::from("/x/c.md"), 300.)].into();
        let hits = query_rows_created(&docs, &LibraryQuery::default(), SortOrder::Created, &HashMap::new(), &created);
        let names: Vec<&str> = hits.iter().map(|h| docs[h.index].name.as_str()).collect();
        assert_eq!(names, ["c.md", "a.md", "b.md"]);
        // The Library panel keeps Electron's four orders; the Recent page adds this one.
        assert!(!SortOrder::ALL.contains(&SortOrder::Created));
        assert_eq!(SortOrder::RECENT_PAGE.last(), Some(&SortOrder::Created));
        assert_eq!(SortOrder::Created.label(), "Date created");
    }

    #[test]
    fn a_file_has_a_birth_time_and_a_missing_one_has_none() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Garden plan.md");
        std::fs::write(&file, "beds").unwrap();
        assert!(birth_ms(&file).is_some_and(|ms| ms > 0.));
        assert_eq!(birth_ms(&dir.path().join("gone.md")), None);
    }

    #[test]
    fn sorts_and_filters_one_type() {
        let mut lib = Library::default();
        lib.set_snapshot(IndexSnapshot {
            files: vec![doc("b.md", 1.0, FormatKind::Markdown), doc("a.txt", 3.0, FormatKind::Text), doc("c.md", 2.0, FormatKind::Markdown)],
            ..Default::default()
        });
        lib.set_sort(SortOrder::Name);
        let names: Vec<_> = lib.hits().iter().map(|h| lib.doc(h).name.clone()).collect();
        assert_eq!(names, ["a.txt", "b.md", "c.md"]);
        lib.set_sort(SortOrder::Recent);
        assert_eq!(lib.doc(&lib.hits()[0].clone()).name, "a.txt");
        lib.set_only_format(Some(FormatKind::Markdown));
        assert_eq!(lib.hits().len(), 2);
        assert_eq!(lib.only_format(), Some(FormatKind::Markdown));
        assert!(lib.query_active());
        lib.clear_query();
        assert_eq!(lib.hits().len(), 3);
        assert!(!lib.query_active());
    }

    #[test]
    fn a_snapshot_says_when_it_was_walked_and_how_many_folders_it_found() {
        let mut lib = Library::default();
        assert_eq!((lib.scanned_at_ms, lib.folders), (0, 0));
        let mut far = doc("far.md", 1.0, FormatKind::Markdown);
        far.dir = PathBuf::from("/y");
        lib.set_snapshot(IndexSnapshot {
            files: vec![doc("a.md", 1.0, FormatKind::Markdown), doc("b.md", 1.0, FormatKind::Markdown), far],
            scanned_at_ms: 42,
            truncated: Some(Truncation::Time),
            ..Default::default()
        });
        assert_eq!((lib.scanned_at_ms, lib.folders), (42, 2));
        assert_eq!(lib.truncation, Some(Truncation::Time));
    }

    #[test]
    fn body_results_replace_the_instant_filter_until_the_query_moves() {
        let mut lib = Library::default();
        lib.set_snapshot(IndexSnapshot { files: vec![doc("a.md", 1.0, FormatKind::Markdown)], ..Default::default() });
        lib.set_text("zebra");
        assert!(lib.hits().is_empty());
        let req = lib.body_search().unwrap();
        assert_eq!(req.text, "zebra");
        let resp = SearchResponse {
            results: vec![markie_core::doc_text::SearchHit::for_test("/far/away.docx", FormatKind::Docx, "…a zebra…")],
            scanned: 4,
            total: 20,
            partial: true,
            ..Default::default()
        };
        lib.set_body_results("stale", &[], resp.clone());
        assert!(lib.hits().is_empty(), "a stale answer is dropped");
        lib.set_body_results("zebra", &[], resp);
        assert_eq!(lib.hits().len(), 1);
        assert_eq!(lib.doc(&lib.hits()[0].clone()).name, "away.docx");
        assert!(lib.body_search().is_none(), "already answered");
        lib.set_sort(SortOrder::Name);
        assert_eq!(lib.body_coverage, Some((4, 20, true)));
        assert_eq!(lib.doc(&lib.hits()[0]).name, "away.docx");
        assert!(lib.body_search().is_none());
        lib.set_text("zebr");
        assert_eq!(lib.body_coverage, None);
        assert!(lib.body_search().is_some());
    }

    /// Electron's `queryLibraryDocuments`, run by
    /// rust/scripts/parity/library-settings-parity.mjs on the same rows.
    #[test]
    fn recent_query_matches_electrons_query_library_documents() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!("fixtures/library-settings-parity.json")).unwrap();
        let opened: HashMap<PathBuf, f64> = fixture["library"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (PathBuf::from(r["path"].as_str().unwrap()), r["at"].as_f64().unwrap()))
            .collect();
        let rows: Vec<IndexedDoc> = fixture["library"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                let path = PathBuf::from(r["path"].as_str().unwrap());
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                IndexedDoc { dir: path.parent().unwrap().into(), format: markie_core::formats::classify(&name), name, path, mtime_ms: 0., size: 1, snippet: None }
            })
            .collect();
        let format_of = |id: &str| match id {
            "all" => None,
            "markdown" => Some(FormatKind::Markdown),
            "other" => Some(FormatKind::Unsupported),
            "doc" => Some(FormatKind::Doc),
            other => panic!("{other}"),
        };
        let sort_of = |id: &str| match id {
            "default" => SortOrder::Default,
            "recent" => SortOrder::Recent,
            "name" => SortOrder::Name,
            _ => SortOrder::Type,
        };
        let cases = fixture["library"]["cases"].as_array().unwrap();
        assert_eq!(cases.len(), 112);
        for case in cases {
            let query = LibraryQuery { text: case["search"].as_str().unwrap().into(), formats: format_of(case["format"].as_str().unwrap()).into_iter().collect() };
            let got: Vec<String> = query_rows(&rows, &query, sort_of(case["sort"].as_str().unwrap()), &opened).iter().map(|h| rows[h.index].path.to_string_lossy().into_owned()).collect();
            let want: Vec<String> = case["paths"].as_array().unwrap().iter().map(|p| p.as_str().unwrap().to_string()).collect();
            assert_eq!(got, want, "{case}");
        }
    }

    #[test]
    fn older_history_refreshes_an_active_filter_and_retains_missing_entries() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old notes.txt");
        std::fs::write(&old, "notes").unwrap();
        let gone = dir.path().join("old missing.txt");
        let entry = |path| markie_core::registry::RecentFile {
            path,
            name: String::new(),
            last_opened_at: "2026-11-23T08:00:00Z".into(),
        };
        let mut lib = Library::default();
        lib.set_tab(LibraryTab::Recent);
        let first = (0..200).map(|i| entry(dir.path().join(format!("{i}.md"))));
        lib.set_history(RecentRows::read(first), vec![]);
        lib.set_text("old");
        lib.set_only_format(Some(FormatKind::Text));
        let before = lib.revision();
        assert!(lib.hits().is_empty());
        lib.append_history(RecentRows::read([entry(old.clone()), entry(gone.clone())]));
        assert_ne!(before, lib.revision());
        assert_eq!(lib.total(), 202);
        assert_eq!(lib.hits().len(), 2);
        assert_eq!(lib.doc(&lib.hits()[0]).path, old);
        assert!(lib.opened_ms(&gone) > 0.);
        assert!(lib.is_missing(&gone) && !lib.is_missing(&old));
        assert_eq!(lib.created_ms(&old), birth_ms(&old));
        assert_eq!(lib.created_ms(&gone), None);
        lib.set_sort(SortOrder::Name);
        assert_eq!(lib.doc(&lib.hits()[0]).path, gone);
    }

    #[test]
    fn recent_files_that_are_gone_stay_listed_as_missing() {
        let dir = tempfile::tempdir().unwrap();
        let here = dir.path().join("here.md");
        std::fs::write(&here, "x").unwrap();
        let gone = dir.path().join("gone.md");
        let mut lib = Library::default();
        lib.set_lists(vec![gone.clone(), here.clone()], Vec::new());
        lib.set_tab(LibraryTab::Recent);
        let names: Vec<_> = lib.hits().iter().map(|h| lib.doc(h).name.clone()).collect();
        assert_eq!(names, ["gone.md", "here.md"]);
        assert!(lib.is_missing(&gone) && !lib.is_missing(&here));
    }

    #[test]
    fn the_recent_tab_filters_without_ranking_or_reading_bodies() {
        let mut lib = Library::default();
        let mut with_body = doc("z.md", 1.0, FormatKind::Markdown);
        with_body.snippet = Some("alpha inside".into());
        lib.recent = vec![doc("b alpha.md", 1.0, FormatKind::Markdown), doc("alpha.md", 2.0, FormatKind::Markdown), with_body];
        lib.set_tab(LibraryTab::Recent);
        lib.set_text("alpha");
        let names: Vec<_> = lib.hits().iter().map(|h| lib.doc(h).name.clone()).collect();
        assert_eq!(names, ["b alpha.md", "alpha.md"], "panel order kept, the body is not searched");
    }
}
