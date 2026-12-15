//! Markie RS core. Everything here is UI-free and testable without a window.
//!
//! Each module mirrors one piece of the Electron app so the two stay in step:
//!
//! | Module      | Mirrors                                              |
//! | ----------- | ---------------------------------------------------- |
//! | `formats`   | `src/lib/document-formats.ts`                        |
//! | `index`     | `electron/mdindex.js` (the device-wide walk)         |
//! | `search`    | `src/lib/doc-search.ts` / global search              |
//! | `save`      | `electron/atomic-write.js`                           |
//! | `outline`   | `src/lib/section-outline.ts`                         |
//! | `stats`     | `src/lib/stats.ts`                                   |
//! | `paths`     | Electron `app.getPath("userData")`, but a separate   |
//! |             | "Markie RS" folder so this build never touches the   |
//! |             | shipping app's registry or settings.                 |
//! | `registry`  | `electron/registry.js` (recents and sync state)      |
//! | `history`   | `electron/history.js` + `snapshots.js` (versions)    |
//! | `drafts`    | `electron/drafts.js` (crash drafts)                  |
//! | `autosave`  | `src/lib/autosave.ts` (when to save)                 |
//! | `disk`      | `electron/disk-memory.js` (own write or outside edit)|

pub mod autosave;
pub mod bring_docs;
pub mod clock;
pub mod csv;
pub mod csv_table;
pub mod format_tables;
pub mod disk;
pub mod doc_text;
pub mod document;
pub mod drafts;
pub mod fonts;
pub mod formats;
pub mod history;
pub mod import;
pub mod link_preview;
pub mod line_diff;
pub mod markdown_style;
pub mod links;
pub mod index;
pub mod office_recovery;
pub mod outline;
pub mod path_display;
pub mod paths;
pub mod projects;
pub mod registry;
pub mod render_boundary;
pub mod save;
pub mod search;
pub mod stats;
pub mod storage;
pub mod theme;
pub mod trash;
pub mod version_diff;
pub mod version_list;
pub mod workspace_ops;
