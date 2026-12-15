//! Paths inside the iOS app container, kept valid when iOS moves it.
//!
//! iOS gives the app's container a new folder on every reinstall and update:
//! `…/Containers/Data/Application/<UUID>/` gets a new UUID, and the files move
//! with it. Markie's registry stores absolute paths, read by a dozen modules,
//! so every earlier Library and Recent row pointed at the old folder.
//!
//! The registry remembers the container root it last ran in
//! (`ios_container_root` in `rs_settings`). At the first open after a move,
//! every stored text naming the old root is rewritten to the new one, in one
//! transaction, in every table (Recents, stars, roots, Projects, metadata,
//! cloud records, the Library snapshot, settings). The JSON files beside the
//! database get the same rewrite. Databases from before the root was
//! remembered are found by their default root, `<container>/Documents/Markie`,
//! which Markie always registers.
//!
//! Keys derived from a path (`clock::slug_for`, which names History and
//! draft folders) use the container-relative form instead, so they never move.
//!
//! The pure parts here build on every platform, so the Mac runs their tests.
//! Only iOS calls them: the Mac keeps absolute paths exactly as before.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::Result;
use rusqlite::{Connection, Transaction, TransactionBehavior, params};

/// What every iOS app container path holds, before the container's UUID.
pub const MARKER: &str = "/Containers/Data/Application/";

/// The `rs_settings` key for the container root the registry last ran in.
pub const ROOT_SETTING: &str = "ios_container_root";

/// The prefix of a path stored relative to the container, in derived keys.
pub const RELATIVE_PREFIX: &str = "~container/";

/// This app's container on iOS: its home folder. `None` on every other
/// platform, where nothing in this module applies.
pub fn current_root() -> Option<PathBuf> {
    if cfg!(target_os = "ios") { dirs::home_dir() } else { None }
}

/// `path` relative to `root`, trying `root` with and without the `/private`
/// that the device's `/var` symlink adds or drops.
pub fn relative_to<'a>(path: &'a Path, root: &Path) -> Option<&'a Path> {
    if let Ok(rest) = path.strip_prefix(root) {
        return Some(rest);
    }
    let alt = match root.strip_prefix("/private") {
        Ok(bare) => Path::new("/").join(bare),
        Err(_) => Path::new("/private").join(root.strip_prefix("/").unwrap_or(root)),
    };
    path.strip_prefix(alt).ok()
}

/// Whether `path` is inside this app's container. Always true off iOS, where
/// there is no container to be outside of.
pub fn is_inside(path: &Path) -> bool {
    match current_root() {
        Some(root) => relative_to(path, &root).is_some(),
        None => true,
    }
}

/// The text a derived key hashes: on iOS, a path in the container as
/// `~container/<rest>`, so the key survives the container moving. Every other
/// path, and every path on the Mac, is itself.
pub fn stable_text(path: &Path) -> String {
    stable_text_in(path, current_root().as_deref())
}

pub fn stable_text_in(path: &Path, root: Option<&Path>) -> String {
    if let Some(rest) = root.and_then(|root| relative_to(path, root)) {
        return format!("{RELATIVE_PREFIX}{}", rest.to_string_lossy());
    }
    path.to_string_lossy().into_owned()
}

fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.char_indices().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { c == '-' } else { c.is_ascii_hexdigit() })
}

/// Every iOS app container root named in `text`: each
/// `/…/Containers/Data/Application/<UUID>`, in a plain path or inside JSON.
pub fn roots_in(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find(MARKER).map(|i| i + from) {
        let id_start = at + MARKER.len();
        from = id_start;
        let Some(id) = text.get(id_start..id_start + 36) else { continue };
        if !is_uuid(id) {
            continue;
        }
        let end = id_start + 36;
        if !matches!(text[end..].chars().next(), None | Some('/' | '"' | '\'' | '\n')) {
            continue;
        }
        // The path starts after the nearest quote or line break before it.
        let start = text[..at].rfind(['"', '\'', '\n', '\t']).map_or(0, |i| i + 1);
        let root = &text[start..end];
        if root.starts_with('/') && !found.iter().any(|f| f == root) {
            found.push(root.to_string());
        }
    }
    found
}

/// The text columns of every table, as (table, column).
fn columns(db: &Connection) -> Result<Vec<(String, String)>> {
    let mut stmt = db.prepare(
        "SELECT m.name, p.name FROM sqlite_master m JOIN pragma_table_info(m.name) p
         WHERE m.type = 'table' AND m.name NOT LIKE 'sqlite_%'",
    )?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// The container roots this registry's own data lived in before `current`:
/// the remembered one, and the roots of registered `…/Documents/Markie`
/// folders, Markie's default root. Another app's container, reached through
/// the Files picker, is never one of them.
fn old_roots(tx: &Transaction, remembered: Option<String>, current: &str) -> Result<BTreeSet<String>> {
    let mut old: BTreeSet<String> = remembered.into_iter().collect();
    let mut stmt = tx.prepare("SELECT path FROM workspace_roots")?;
    for path in stmt.query_map([], |r| r.get::<_, String>(0))? {
        let path = path?;
        if path.ends_with("/Documents/Markie") || path.ends_with("/Documents/Markie/") {
            old.extend(roots_in(&path).into_iter().filter(|root| path.starts_with(&format!("{root}/Documents/"))));
        }
    }
    old.remove(current);
    Ok(old)
}

/// Moves every stored path from the container roots this registry last ran
/// in to `current`. Returns the old roots it moved from; empty when the
/// container did not move. A stale row already at a new path loses to the
/// moved one, as in `Registry::move_path`.
pub fn rebase(db: &Connection, current: &str) -> Result<Vec<String>> {
    let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
    let remembered: Option<String> = tx
        .query_row("SELECT value FROM rs_settings WHERE key = ?1", [ROOT_SETTING], |r| r.get(0))
        .ok();
    if remembered.as_deref() == Some(current) {
        return Ok(Vec::new());
    }
    let old = old_roots(&tx, remembered, current)?;
    if !old.is_empty() {
        let columns = columns(&tx)?;
        for root in &old {
            for (table, column) in &columns {
                tx.execute(
                    &format!(
                        "UPDATE OR REPLACE \"{table}\" SET \"{column}\" = replace(\"{column}\", ?1, ?2)
                         WHERE typeof(\"{column}\") = 'text' AND instr(\"{column}\", ?1) > 0"
                    ),
                    params![root, current],
                )?;
            }
        }
    }
    tx.execute(
        "INSERT INTO rs_settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![ROOT_SETTING, current],
    )?;
    tx.commit()?;
    Ok(old.into_iter().collect())
}

/// The same rewrite for the JSON files Markie keeps beside its database:
/// `*.json` in `data_dir` and the drafts index. Each file is replaced whole.
pub fn rebase_files(data_dir: &Path, old: &[String], current: &str) {
    if old.is_empty() {
        return;
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(data_dir)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect())
        .unwrap_or_default();
    files.push(data_dir.join("drafts").join("index.json"));
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        let next = old.iter().fold(text.clone(), |t, root| t.replace(root.as_str(), current));
        if next != text {
            let _ = crate::save::atomic_write(&file, next.as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::Registry;

    const SIM: &str = "/Users/me/Library/Developer/CoreSimulator/Devices/0B7E5D1C-AAAA-4BBB-8CCC-123456789ABC/data";
    const OLD: &str = "11111111-2222-4333-8444-555555555555";
    const NEW: &str = "99999999-8888-4777-8666-555555555555";
    const OTHER_APP: &str = "ABCDEFAB-CDEF-4ABC-8DEF-ABCDEFABCDEF";
    const THIRD: &str = "12121212-3434-4565-8787-909090909090";

    fn root(id: &str) -> String {
        format!("{SIM}{MARKER}{id}")
    }

    #[test]
    fn finds_container_roots_in_paths_and_json() {
        let old = root(OLD);
        let json = format!(r#"{{"files":[{{"path":"{old}/Documents/Markie/a.md"}}],"x":"/private/var/mobile{MARKER}{NEW}"}}"#);
        assert_eq!(roots_in(&json), vec![old.clone(), format!("/private/var/mobile{MARKER}{NEW}")]);
        assert_eq!(roots_in(&format!("{old}/Library")), vec![old]);
        // Not a UUID, or a longer name that only starts like one.
        assert!(roots_in(&format!("/x{MARKER}not-a-uuid/Documents")).is_empty());
        assert!(roots_in(&format!("/x{MARKER}{OLD}0/Documents")).is_empty());
    }

    #[test]
    fn stable_text_is_relative_inside_the_container_only() {
        let r = PathBuf::from(root(NEW));
        assert_eq!(stable_text_in(&r.join("Documents/Markie/a.md"), Some(&r)), "~container/Documents/Markie/a.md");
        assert_eq!(stable_text_in(Path::new("/elsewhere/a.md"), Some(&r)), "/elsewhere/a.md");
        assert_eq!(stable_text_in(&r.join("a.md"), None), r.join("a.md").to_string_lossy());
        // The device's /var symlink: either spelling of the root matches.
        let dev = PathBuf::from(format!("/var/mobile{MARKER}{NEW}"));
        let file = PathBuf::from(format!("/private/var/mobile{MARKER}{NEW}/Documents/a.md"));
        assert_eq!(relative_to(&file, &dev), Some(Path::new("Documents/a.md")));
    }

    #[test]
    fn a_moved_container_moves_every_stored_path_and_leaves_other_apps_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (root(OLD), root(NEW));
        let doc = |r: &str| PathBuf::from(format!("{r}/Documents/Markie/plan.md"));
        let other = PathBuf::from(format!("{SIM}{MARKER}{OTHER_APP}/Documents/theirs.md"));
        {
            let reg = Registry::open(&dir.path().join("registry.db")).unwrap();
            reg.add_root(Path::new(&format!("{old}/Documents/Markie"))).unwrap();
            reg.track_opened(&doc(&old)).unwrap();
            reg.track_opened(&other).unwrap();
            reg.toggle_star(&doc(&old), "file").unwrap();
            reg.set_setting("last", &format!(r#"{{"path":"{}"}}"#, doc(&old).display())).unwrap();
            crate::projects::store::pin_set(reg.conn(), &doc(&old).to_string_lossy(), "Plans", None).unwrap();
        }
        let reg = Registry::open(&dir.path().join("registry.db")).unwrap();
        assert_eq!(rebase(reg.conn(), &new).unwrap(), vec![old.clone()]);
        let recent: Vec<PathBuf> = reg.recent(10).unwrap().into_iter().map(|r| r.path).collect();
        assert!(recent.contains(&doc(&new)) && recent.contains(&other), "{recent:?}");
        assert!(reg.is_starred(&doc(&new)).unwrap());
        assert_eq!(reg.roots().unwrap(), vec![PathBuf::from(format!("{new}/Documents/Markie"))]);
        assert!(reg.setting("last").unwrap().unwrap().contains(&new));
        assert_eq!(crate::projects::store::pins_all(reg.conn()).unwrap().len(), 1);
        assert_eq!(reg.setting(ROOT_SETTING).unwrap().as_deref(), Some(new.as_str()));
        // The next launch in the same container changes nothing.
        assert!(rebase(reg.conn(), &new).unwrap().is_empty());
        // The next move goes from the remembered root.
        let third = root(THIRD);
        assert_eq!(rebase(reg.conn(), &third).unwrap(), vec![new.clone()]);
        assert!(reg.recent(10).unwrap().iter().any(|r| r.path == doc(&third)));
    }

    #[test]
    fn json_files_beside_the_database_follow() {
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (root(OLD), root(NEW));
        std::fs::create_dir_all(dir.path().join("drafts")).unwrap();
        std::fs::write(dir.path().join("seeded.json"), format!(r#"["{old}/Documents/a.md"]"#)).unwrap();
        std::fs::write(dir.path().join("drafts/index.json"), format!(r#"{{"k":{{"path":"{old}/b.md"}}}}"#)).unwrap();
        rebase_files(dir.path(), std::slice::from_ref(&old), &new);
        assert!(std::fs::read_to_string(dir.path().join("seeded.json")).unwrap().contains(&new));
        assert!(!std::fs::read_to_string(dir.path().join("drafts/index.json")).unwrap().contains(&old));
    }
}
