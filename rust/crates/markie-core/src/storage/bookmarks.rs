//! Files from outside the app on iOS: security-scoped bookmarks.
//!
//! A file picked in the Files app is reachable only while its
//! security-scoped access is held, and only through the URL the picker gave.
//! The picker (gpui_ios, `prompt_for_paths`) starts that access and hands the
//! app a plain path. When the file is opened, the registry calls [`remember`]:
//! while the picker's access is still held, it makes bookmark data for the
//! file, stores it in `rs_bookmarks`, resolves it straight back to a URL of
//! Markie's own and starts access on that URL.
//!
//! At the next launch, [`restore`] resolves every stored bookmark, starts
//! access, follows a file that moved or was renamed (the registry row moves
//! with it) and replaces stale bookmark data. Access is held for the rest of
//! the run, so the Library, reads and saves all reach the file through its
//! plain path. [`ensure`] starts it again for a path whose access was lost.
//!
//! The table and its rows build on every platform for the tests. Only iOS
//! creates the table and calls the rest.

use std::path::{Path, PathBuf};

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};

pub fn ensure_table(db: &Connection) -> Result<()> {
    // `path` is the column name every path-keyed table uses, so a moved,
    // forgotten or purged file takes its bookmark along (`Registry::move_path`).
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS rs_bookmarks (
           path TEXT PRIMARY KEY,
           data BLOB NOT NULL,
           updated_at TEXT NOT NULL
         );",
    )?;
    Ok(())
}

pub fn store(db: &Connection, path: &Path, data: &[u8], at: &str) -> Result<()> {
    db.execute(
        "INSERT INTO rs_bookmarks (path, data, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(path) DO UPDATE SET data = excluded.data, updated_at = excluded.updated_at",
        params![path.to_string_lossy(), data, at],
    )?;
    Ok(())
}

pub fn get(db: &Connection, path: &Path) -> Result<Option<Vec<u8>>> {
    Ok(db
        .query_row("SELECT data FROM rs_bookmarks WHERE path = ?1", [path.to_string_lossy()], |r| r.get(0))
        .optional()?)
}

/// Every stored bookmark, newest first.
pub fn all(db: &Connection) -> Result<Vec<(PathBuf, Vec<u8>)>> {
    let mut stmt = db.prepare("SELECT path, data FROM rs_bookmarks ORDER BY updated_at DESC")?;
    let rows = stmt
        .query_map([], |r| Ok((PathBuf::from(r.get::<_, String>(0)?), r.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// At most this many outside files are reopened at launch. iOS limits how
/// many security-scoped resources one process may hold.
pub const MAX_RESTORED: usize = 200;

#[cfg(target_os = "ios")]
pub use ios::{ensure, held, refresh, remember, restore};

#[cfg(target_os = "ios")]
mod ios {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    use objc2::rc::Retained;
    use objc2::runtime::Bool;
    use objc2_foundation::{NSData, NSString, NSURL, NSURLBookmarkCreationOptions, NSURLBookmarkResolutionOptions};

    use crate::registry::Registry;

    /// A URL whose security-scoped access Markie holds, and its bookmark.
    struct Held {
        url: Option<Retained<NSURL>>,
        data: Vec<u8>,
    }

    // SAFETY: NSURL is immutable and may be used from any thread; the
    // retained pointers only ever leave this table to be released or asked
    // for access.
    unsafe impl Send for Held {}

    static HELD: Mutex<Option<HashMap<PathBuf, Held>>> = Mutex::new(None);

    fn with_table<T>(f: impl FnOnce(&mut HashMap<PathBuf, Held>) -> T) -> T {
        let mut guard = HELD.lock().unwrap_or_else(|e| e.into_inner());
        f(guard.get_or_insert_with(HashMap::new))
    }

    fn url_for(path: &Path) -> Option<Retained<NSURL>> {
        Some(NSURL::fileURLWithPath(&NSString::from_str(path.to_str()?)))
    }

    fn create(path: &Path) -> Option<Vec<u8>> {
        let url = url_for(path)?;
        let data = url
            .bookmarkDataWithOptions_includingResourceValuesForKeys_relativeToURL_error(NSURLBookmarkCreationOptions(0), None, None)
            .map_err(|e| eprintln!("markie-rs: no bookmark for {}: {}", path.display(), e.localizedDescription()))
            .ok()?;
        Some(data.to_vec())
    }

    /// The URL a bookmark points at now, with access started, and whether
    /// the bookmark data is stale.
    fn resolve(data: &[u8]) -> Option<(Retained<NSURL>, PathBuf, bool)> {
        let ns = NSData::with_bytes(data);
        let mut stale = Bool::NO;
        // SAFETY: `stale` outlives the call.
        let url = unsafe {
            NSURL::URLByResolvingBookmarkData_options_relativeToURL_bookmarkDataIsStale_error(
                &ns,
                NSURLBookmarkResolutionOptions::WithoutUI,
                None,
                &mut stale,
            )
        }
        .ok()?;
        // SAFETY: balanced by `stopAccessingSecurityScopedResource` when the
        // entry leaves the table. A plain file URL, which needs no access
        // (the simulator, a file Markie can already reach), answers false.
        let _ = unsafe { url.startAccessingSecurityScopedResource() };
        let path = PathBuf::from(url.path()?.to_string());
        Some((url, path, stale.as_bool()))
    }

    fn hold(path: PathBuf, url: Option<Retained<NSURL>>, data: Vec<u8>) {
        let previous = with_table(|t| t.insert(path, Held { url, data }));
        if let Some(Held { url: Some(old), .. }) = previous {
            // SAFETY: this entry started it.
            unsafe { old.stopAccessingSecurityScopedResource() };
        }
    }

    /// Whether Markie holds access to `path` this run.
    pub fn held(path: &Path) -> bool {
        with_table(|t| t.get(path).is_some_and(|h| h.url.is_some()))
    }

    /// Called when a file outside the container is opened. Makes and stores
    /// its bookmark while the picker's access is held, then holds access of
    /// Markie's own. A file that already has a held bookmark is left alone.
    pub fn remember(reg: &Registry, path: &Path) {
        if held(path) || super::super::is_ours(path) {
            return;
        }
        let Some(data) = create(path) else { return };
        let _ = super::store(reg.conn(), path, &data, &crate::registry::now_iso());
        let url = resolve(&data).map(|(url, ..)| url);
        hold(path.to_path_buf(), url, data);
    }

    /// Resolves every stored bookmark at launch and holds access to each.
    /// A file that moved takes its registry rows to its new path; stale
    /// bookmark data is made again while access is held.
    pub fn restore(reg: &Registry) {
        let Ok(rows) = super::all(reg.conn()) else { return };
        for (stored, data) in rows.into_iter().take(super::MAX_RESTORED) {
            let Some((url, path, stale)) = resolve(&data) else {
                // The file is gone, or its provider is offline. The row stays,
                // so the Library shows it as missing and a later launch can
                // still find it.
                with_table(|t| t.insert(stored, Held { url: None, data }));
                continue;
            };
            if path != stored {
                let _ = reg.move_path(&stored, &path);
            }
            let data = if stale {
                match create(&path) {
                    Some(fresh) => {
                        let _ = super::store(reg.conn(), &path, &fresh, &crate::registry::now_iso());
                        fresh
                    }
                    None => data,
                }
            } else {
                data
            };
            hold(path, Some(url), data);
        }
    }

    /// Called after a save swapped a new file in for an outside file
    /// (`storage::outside`). The new file has a new identity, so its bookmark
    /// is made again, access is held through it, and the stored row is
    /// replaced, so Recent keeps reaching it at the next launch.
    pub fn refresh(path: &Path) {
        let Some(data) = create(path) else { return };
        let url = resolve(&data).map(|(url, ..)| url);
        hold(path.to_path_buf(), url, data.clone());
        let db = crate::paths::data_dir().join("registry.db");
        let stored = rusqlite::Connection::open(&db).and_then(|conn| {
            conn.busy_timeout(std::time::Duration::from_secs(3))?;
            Ok(conn)
        });
        if let Ok(conn) = stored
            && super::get(&conn, path).ok().flatten().is_some()
        {
            let _ = super::store(&conn, path, &data, &crate::registry::now_iso());
        }
    }

    /// Starts access to `path` again from its bookmark, if Markie knows one
    /// and does not hold access already. True when access is held after.
    pub fn ensure(path: &Path) -> bool {
        if held(path) {
            return true;
        }
        let Some(data) = with_table(|t| t.get(path).map(|h| h.data.clone())) else { return false };
        match resolve(&data) {
            Some((url, ..)) => {
                hold(path.to_path_buf(), Some(url), data);
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::Registry;

    #[test]
    fn bookmarks_are_stored_by_path_and_follow_a_moved_file() {
        let reg = Registry::in_memory().unwrap();
        ensure_table(reg.conn()).unwrap();
        let (a, b) = (Path::new("/outside/a.md"), Path::new("/outside/b.md"));
        store(reg.conn(), a, b"one", "2026-12-14T10:00:00Z").unwrap();
        store(reg.conn(), b, b"two", "2026-12-14T11:00:00Z").unwrap();
        store(reg.conn(), a, b"three", "2026-12-14T12:00:00Z").unwrap();
        assert_eq!(get(reg.conn(), a).unwrap().as_deref(), Some(&b"three"[..]));
        assert_eq!(all(reg.conn()).unwrap(), vec![(a.to_path_buf(), b"three".to_vec()), (b.to_path_buf(), b"two".to_vec())]);
        // The registry's path-keyed tables carry it along.
        reg.move_path(a, Path::new("/outside/renamed.md")).unwrap();
        assert!(get(reg.conn(), a).unwrap().is_none());
        assert!(get(reg.conn(), Path::new("/outside/renamed.md")).unwrap().is_some());
        reg.purge_path(b).unwrap();
        assert!(get(reg.conn(), b).unwrap().is_none());
    }
}
