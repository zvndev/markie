# iPad audit: library, settings and Markie Cloud (lane I)

Lane I of the iPad work ([ENG-9448](https://gocircular.dev/s/8vwgp8x), under [ENG-9427](https://gocircular.dev/s/76fv2ca)). Every row of `docs/rust-port/AUDIT-LIBRARY-SETTINGS.md` and `docs/rust-port/AUDIT-CLOUD.md`, scored for Markie RS on an iPad, on branch `rust/ipad` at 4ac5cc89 plus this lane's changes. Run on a 13-inch iPad Pro simulator (iPadOS 26) of this lane's own, "Markie iPad I". Cloud ran against a scratch server on localhost port 19461 with made-up accounts; no mail left the machine.

## Summary

| Score | Rows |
|---|---|
| Works | 41 |
| Works (shared code) | 136 |
| Fixed by lane I | 9 |
| Gap | 1 |
| Not on iPad by design | 5 |
| Needs a real iPad | 17 |
| Excluded on the Mac too | 8 |
| Total | 217 |

"Works" was seen on the simulator. "Works (shared code)" is the Mac's own Rust code, compiled unchanged for iOS, with its tests passing on the Mac; the row was not driven on the iPad. Most of those rows are files, IPC, schemas and REST lists, which have nothing iPad-specific to see.

### Fixed in this lane

Each fix is gated on iOS. The Mac build compiles and the Mac tests pass. Each has an XCUITest in `rust/ios/UITests/Tests/IpadILibraryCloudTests.swift` and a screenshot.

| Fix | Rows | Test | Screenshot |
|---|---|---|---|
| The on-screen keyboard's return key works in one-line fields. UIKit sends it as the text `"\n"` with no key press, and a one-line field dropped it, so a new folder's name, the sign-in form and search fields never heard Return. gpui_ios now sends GPUI a press of Enter for fields whose return key is Done, Go, Next, Search, Send or Previous. | 4.P2 | I1 | `I-01-folder-name-on-screen-return.png` |
| A Projects folder lifts by finger. UIKit lifts a row only when it offers files, so a folder now offers the files it holds; inside Markie the drag stays the folder. | 4.P3 | I1 | `I-02-projects-folder-drag.png` |
| Bring your documents names Markie's folder as Files does ("Markie's folder in Files · On My iPad › Markie RS") and drops the macOS permission lock. | 28.B1, 28.B2 | I3 | `I-03-bring-your-documents.png` |
| Browse starts at "This iPad", with Markie RS, each folder added from Files and iCloud Drive as its places. The header and empty states say iPad. | 3.1 | I3, I4 | `I-04-browse-this-ipad.png` |
| Paths in Browse, search and the library read "On My iPad/Markie RS/Markie" and "iCloud Drive/…", not `~/Documents/Markie`. Opening Browse no longer raises the keyboard over half the page. | 3.1, 5.1 | host test `ipad_folders_are_named_as_the_files_app_names_them` | `I-05-browse-files-paths.png`, `I-10-search-all.png` |
| A folder added from Files keeps a security-scoped bookmark, so Markie can still read it after a relaunch. | 1.8, 2.6 | I4 | `I-06-add-folder-from-files.png` |
| Shared documents open into Documents/Downloads, which Files shows as On My iPad › Markie RS › Downloads. They used to land in the container's hidden Downloads. | 10.1.6 | I2 | `I-08-shared-document-opened.png` |
| The sign-in form, the account slot, the Cloud page and the share gate say "this iPad". | 21.1.2 | I2 | `I-07-sign-in-this-ipad.png` |

### Fixed later by lane K

Lane K ([ENG-9510](https://gocircular.dev/s/vyc3dus)) fixed two gaps this lane left: the keyboard and the last "this Mac" wording. Each change is gated on iOS. Tests are in `rust/ios/UITests/Tests/IpadKKeyboardTests.swift`.

| Fix | Rows | Test | Screenshot |
|---|---|---|---|
| Opening a document no longer raises the on-screen keyboard, the welcome document included. A tap in the text raises it. With a hardware keyboard, the document still takes focus on open and typing goes in at once. A new blank document still takes the keyboard. | none of these audits | K1, K2, K7, K9 | `K-1-open-no-keyboard.png` |
| The window lays out above the docked keyboard, so the rail's Account, Agents and Keys buttons stay hittable. A floating or split keyboard takes no room. | none of these audits | K3 | `K-2-rail-above-keyboard.png` |
| The caret stays above the keyboard while typing at the foot of a long document. | none of these audits | K4 | `K-3-caret-above-keyboard.png` |
| "this Mac" now reads "this iPad" in the document footer, the Word status strip, the Agents switch, the vault, the Google Docs notices, the empty rail and Browse. | 28.A1, 28.A2 and others | K5 | `K-4-footer-this-ipad.png` |

### Gaps left

| Gap | Rows | Estimate (agent time) |
|---|---|---|
| An empty Projects folder cannot be lifted by finger: it offers no files, and gpui_ios lifts only rows that do. Its long-press menu has Move to…. A fix lets gpui_ios start an in-window drag with no files, which touches lane B's and G's drag code. | 4.P3 | About 1 day, with tests |
| Google Docs import is hidden on iPad, as on any build without a Google client id. It needs an iOS sign-in for Google (ASWebAuthenticationSession and an iOS OAuth client) before the rest can be tried. | 28.G1 to 28.G13, 28.B6 | 1 to 2 days, then a real iPad and a Google account |

### Needs a real iPad

- Google and Apple sign-in (21.1.1, 21.3.1). They are blocked on the Mac too until the server update, and need a real account.
- Google Docs import, after its iOS sign-in exists (28.G2 to 28.G13).
- Browse's iCloud Drive place and iCloud paths. The simulator has no iCloud account, so its iCloud folder never appeared.
- Bookmarks for folders from other file providers (iCloud Drive, Dropbox and others). The simulator only has On My iPad.
- How the finger lifts feel: the 12-point in-place lift, Pencil, a trackpad pointer.

### Not on iPad by design

The Mac pieces lane E hid on iPad, and why:

| Piece | Rows | Why |
|---|---|---|
| Self-update, "Get new versions early", Check for Updates | 28.2a, 29.6 | The App Store updates an iPad app. |
| Default apps for file types | 29.6 | iPadOS picks the app that opens a type; an app cannot set it. |
| Live Docs and the Darkmown project preview | not in these audits | They run a local process (`darkmown dev`); an iPad app cannot start one. |
| The local agent bridge, the Skills sidebar switch and its tool folders | 28.A1, 28.A2, 3.7 | No `~/.claude`, `~/.codex` or local agent processes exist in an iPad app's sandbox. Cloud agents still work. |

### Dragging between folders with a finger

The leftover from lane F, that dragging files between folders inside the app still needs a pointer, is scored here. Files already moved by finger: a held row lifts through UIKit, and dropped inside the window it stays a GPUI drag. Folders did not lift, as they offered no files. They do now. Only an empty folder still cannot lift; its long-press menu has Move to….

### The UI suite in one run

The whole iPad UI suite (49 tests: lanes A, B, C, D, E, F, G, I and the spike) now runs in one xcodebuild run with `rust/scripts/ios-uitest-all.sh`, which seeds every lane's files first. Since then it has taken in lane H's editor tests, lane J's audit and safe-save suites and lane L's launch tests ([ENG-9511](https://gocircular.dev/s/g85j63t)). The current count, times and how to run it are in `docs/rust-port/IPAD-SPIKE.md`, under "Testing".

The test that failed in one run is G8, dragging selected text out of Markie into another app's drop target (the stand-in for Files). It runs straight after G7, which types "CHARLIE" over "charlie" in `selection.md`. Markie saves that edit, so G8 opened a file that no longer had "charlie" and the drop target received "CHARLIE". Lane G's own script copies the fixtures fresh before each test, which hid it. The fix: `open()` in `SelectionTests.swift` now copies a clean fixture over the old one before each launch, from `tmp/selection-fixtures`, which `ios-uitest-all.sh` seeds. Lane C's and G's own scripts work as before.

One more clean-up, found while looking: A5 opens a second window and left it up, and iPadOS brings both scenes back at every later launch. A5 now ends by relaunching with a new test action, `one-window`, which closes every window but the oldest and with it its scene. The Files tests passed straight after A5 even with two scenes, so this was not the failure; it keeps later tests starting from one window, as they assume.


## Library, registry, Browse, Projects, search, open and save, settings, menus

Rows of `docs/rust-port/AUDIT-LIBRARY-SETTINGS.md`. Mac is that audit's score.

| Row | Item | Mac | iPad | Notes |
|---|---|---|---|---|
| 1.1 | What the user can do | PASS | Works | Library panel, Recent, Projects, Browse and Cloud pages all draw and answer touch. |
| 1.2 | Library lists recent and opened files with their sync state | IMPROVEMENT | Works | Recent cards show the cloud mark after Sync to cloud and the shared mark on a shared document. |
| 1.3 | Filter by type; sort by name, recency or type | PASS | Works | Type filter and sort menus on Recent; Name and Updated on Browse. |
| 1.4 | Create new documents (Markdown, Word, text, Darkmown, Locked vault) | PASS | Works | Recent has New document, and the palette lists New Markdown, Word, text and Darkmown documents. Creating each type is the editors' (lanes H and J). |
| 1.5 | Drop files to import them | PASS | Works | Lane B's drop test (B3) opens a dropped .md, in this lane's one-run pass too. |
| 1.6 | Per-row menu: rename, move, Trash (optionally the cloud copy), reveal, sync on/off | PASS | Works | Row menu: Copy path, Sync to cloud, Make Private, Delete file. Rename, Move and Trash are palette commands, as on the Mac. Reveal is Share on iPad (lane E). |
| 1.7 | Pick a cloud upload destination ("area") | PASS | Works (shared code) | The All areas menu shows on the Cloud page; picking an area on upload was not driven. |
| 1.8 | Projects tab, Files workspace roots, Settings › Files (default folder `~/Documents/Markie`) | PASS | Fixed by lane I | A folder added from Files now keeps a security-scoped bookmark, so it survives a relaunch (I4). Markie's own folder is Documents in the container, On My iPad › Markie RS in Files. |
| 1.9 | Files | PASS | Works (shared code) |  |
| 1.10 | Renderer components | PASS | Works (shared code) |  |
| 1.11 | Renderer libs | PASS | Works (shared code) |  |
| 1.12 | Main: workspace.js, examples.js | PASS | Works (shared code) |  |
| 1.13 | Compatibility | PASS | Works (shared code) |  |
| 1.14 | IPC ws-* | PASS | Works (shared code) |  |
| 1.15 | IPC library-state, library-trash-file, registry-track, registry-get, registry-set-role, events | PASS | Works (shared code) |  |
| 1.16 | Data: `files`, `workspace_roots`, IndexedDB recovery records | PASS | Works (shared code) |  |
| 1.17 | Cloud areas REST | PASS | Works (shared code) |  |
| 1.18 | Rust port note: recovery records out of IndexedDB | EXCLUDED | Excluded on the Mac too |  |
| 2.1 | Files: registry.js, WAL, `registry.db`, `PRAGMA user_version` 2 | PASS | Works (shared code) | The registry is the same SQLite file under Library/Application Support/Markie RS; the lane I tests read it. |
| 2.2 | Schema to keep exactly | EXCLUDED | Excluded on the Mac too |  |
| 2.3 | `files(…)` with all columns | EXCLUDED | Excluded on the Mac too |  |
| 2.4 | `sync_state` values | PASS | Works (shared code) | The registry is the same SQLite file under Library/Application Support/Markie RS; the lane I tests read it. |
| 2.5 | `cloud_origin` NULL is Markie Cloud; legacy aliases rewritten | PASS | Works (shared code) | The registry is the same SQLite file under Library/Application Support/Markie RS; the lane I tests read it. |
| 2.6 | `workspace_roots(path, added_at)` | PASS | Fixed by lane I | Roots outside the container get a bookmark row (rs_bookmarks) beside workspace_roots; checked by I4. |
| 2.7 | `md_stars(path, kind, added_at)` | PASS | Works (shared code) | The registry is the same SQLite file under Library/Application Support/Markie RS; the lane I tests read it. |
| 2.8 | `md_index_cache(path, name, mtime_ms)` | EXCLUDED | Excluded on the Mac too |  |
| 2.9 | `skill_sources` | PASS | Works (shared code) | The registry is the same SQLite file under Library/Application Support/Markie RS; the lane I tests read it. |
| 2.10 | `skill_installs` | PASS | Works (shared code) | The registry is the same SQLite file under Library/Application Support/Markie RS; the lane I tests read it. |
| 2.11 | v1 tables | PASS | Works (shared code) | The registry is the same SQLite file under Library/Application Support/Markie RS; the lane I tests read it. |
| 2.12 | v2 `projects` | PASS | Works (shared code) | The registry is the same SQLite file under Library/Application Support/Markie RS; the lane I tests read it. |
| 2.13 | Windows paths lowercased (`canonicalPath`) | EXCLUDED-PLATFORM | Excluded on the Mac too |  |
| 2.14 | Rust port note: PRAGMA-guarded, idempotent migrations | PASS | Works (shared code) | The registry is the same SQLite file under Library/Application Support/Markie RS; the lane I tests read it. |
| 3.1 | Browse every document, star, filter, sort, full paths, refresh, rescan on focus at most every 5 min | IMPROVEMENT | Fixed by lane I | Header says this iPad; the tree starts at This iPad with Markie RS, each folder added from Files and iCloud Drive; paths read On My iPad/Markie RS/Markie, not ~/Documents; the filter no longer raises the keyboard on open. Star, filter, sort and Rescan work. |
| 3.2 | Files | PASS | Works (shared code) |  |
| 3.3 | Compatibility | PASS | Works (shared code) |  |
| 3.4 | IPC mdindex-*, `MdRow` | PASS | Works (shared code) |  |
| 3.5 | Walk budget 200k, 30 s, depth 24, 4000 snippets, 8 KB, under 256 KB | PASS | Works (shared code) |  |
| 3.6 | Exclusions | PASS | Works (shared code) |  |
| 3.7 | Always-scanned tool folders | PASS | Not on iPad by design | No ~/.claude, ~/.codex or other tool folders exist in an iPad app's sandbox. |
| 3.8 | Front matter `markie: { project, block }` | PASS | Works (shared code) |  |
| 3.9 | Rust port note: extension list in step with section 6 | PASS | Works (shared code) |  |
| 4.1 | Auto-cluster; pin, rename, merge, create; write overview | PASS | Works (shared code) | Automatic grouping is off by default (4.P4). |
| 4.2 | Files | PASS | Works (shared code) | Automatic grouping is off by default (4.P4). |
| 4.3 | IPC projects-*, config rewritten below the marker, YAML rules | PASS | Works (shared code) | Automatic grouping is off by default (4.P4). |
| 4.4 | Rust port note | PASS | Works (shared code) | Automatic grouping is off by default (4.P4). |
| 4.P1 | Markie's own folders: nested to any depth, a manual order for subfolders and files, a file in at most one f… | IMPROVEMENT | Works | Folders nest by drag (I1: Plans into Archive). |
| 4.P2 | Organize by hand: New Folder (top level or inside), rename inline (double-click or Return), Delete Folder w… | IMPROVEMENT | Fixed by lane I | New Folder's name now commits with the on-screen keyboard's return key (gpui_ios: the key sends "\n", which a one-line field dropped). I1 checks the names in the database. |
| 4.P3 | Drag and drop: a file or folder into a folder, reordering with an insertion line, back out to Unsorted, sev… | IMPROVEMENT | Fixed by lane I | A folder now lifts by finger: it offers the files it holds, and inside Markie the drag stays the folder. A file into a folder, a folder into a folder and a file back to Unsorted pass in I1. Left: an empty folder cannot lift (see gaps); its long-press menu has Move to…. |
| 4.P4 | Automatic grouping off by default, one switch in Settings › Agents since 28.A1 ("Organize files into projec… | IMPROVEMENT | Works (shared code) | Off by default; the switch is in Settings › Agents. |
| 4.P5 | Recent and Cloud pages: select several documents (⌘-click, ⇧-click, ⌘A, ⇧-arrows, Space, a checkbox on hove… | IMPROVEMENT | Works (shared code) | Cards show the selection circle; multi-select by touch and keys was not driven (keys are lane A's). |
| 5.1 | ⇧⌘F, type chips, term highlighting | PASS | Fixed by lane I | Search all documents, type chips and highlighting work. Result paths now read On My iPad/Markie RS/Markie. |
| 5.2 | Files: doc-text.cjs shared with the MCP | PASS | Works (shared code) |  |
| 5.3 | IPC doc-search → DocumentSearchResponse | PASS | Works (shared code) |  |
| 5.4 | Rust port note: parity tests if search moves to Rust | PASS | Works (shared code) |  |
| 6.1 | What the user can do | PASS | Works |  |
| 6.2 | Open from dialog, drop, Finder or `open -a`, command line, second instance | PASS | Works | Open from the Files picker and by drop (lane B, B1 and B3). There is no command line or second instance on iPad; New Window is lane A's. |
| 6.3 | Save ⌘S, Save As ⇧⌘S, rename, duplicate ⇧⌘D, reveal ⌥⌘R | PASS | Works (shared code) | The palette and menus list Save, Save As, Rename and Duplicate; the keys are lane A's. Reveal is the share sheet (lane E). |
| 6.4 | Copy the file path or the whole contents | PASS | Works | Copy path from the row menu. |
| 6.5 | 1 s polling watcher for outside edits | PASS | Works (shared code) |  |
| 6.6 | Files | PASS | Works (shared code) |  |
| 6.7 | Main files | PASS | Works (shared code) |  |
| 6.8 | Renderer files | PASS | Works (shared code) |  |
| 6.9 | Format table, identical in three places | PASS | Works (shared code) |  |
| 6.10 | md, markdown, mdx → markdown | PASS | Works (shared code) |  |
| 6.11 | wd → darkmown | PASS | Works (shared code) |  |
| 6.12 | txt, text, log → text | PASS | Works (shared code) |  |
| 6.13 | csv, json, yaml, yml, xml → literal text | PASS | Works (shared code) |  |
| 6.14 | docx, doc, rtf, odt → byte engine | PASS | Works (shared code) |  |
| 6.15 | html, htm → TXT copy with consent | PASS | Works (shared code) |  |
| 6.16 | Size tiers 1 MB source only, 100 MB refused | PASS | Works (shared code) |  |
| 6.17 | Text decoding: BOMs, newline style, refuse UTF-32 and binary | PASS | Works (shared code) |  |
| 6.18 | IPC | PASS | Works (shared code) |  |
| 6.19 | Text-file IPC | PASS | Works (shared code) |  |
| 6.20 | Byte-document IPC | PASS | Works (shared code) |  |
| 6.21 | Sync IPC grant-file-path, attach-file-path | PASS | Works (shared code) |  |
| 6.22 | Rust port note: own write is not a foreign change | PASS | Works (shared code) |  |
| 28.1 | What the user can do | PASS | Works |  |
| 28.2 | Sections: account, appearance, files, advanced (servers, updates, error reporting, links) | PASS | Works | Account, Appearance, Files, Agents and Advanced. Updates are hidden on iPad (lane E). |
| 28.2a | Advanced: "Get new versions early" and "Preview links on hover" show their checkbox | PASS | Not on iPad by design | Preview links on hover shows. Get new versions early is hidden: the App Store updates an iPad app. |
| 28.2b | Advanced: the descriptions wrap inside the panel | PASS | Works |  |
| 28.3 | Eight templates, light and dark | PASS | Works | Templates and light, dark or system switch, in Appearance and the title bar. |
| 28.4 | Light, dark or system | PASS | Works | Templates and light, dark or system switch, in Appearance and the title bar. |
| 28.5 | Custom presets: colours plus typography | PASS | Works |  |
| 28.6 | Themes follow the account; owner pins a theme to a shared document | PASS | Works (shared code) | The share dialog's Appearance row (Readers see my look) shows; theme sync between devices was not driven. |
| 28.7 | Files | PASS | Works (shared code) |  |
| 28.8 | Compatibility | PASS | Works (shared code) |  |
| 28.9 | `ThemeTokens` fields | PASS | Works (shared code) |  |
| 28.10 | Store in `markie.themes.v1` | PASS | Works (shared code) |  |
| 28.11 | REST `/api/me/themes`, `/api/docs/:id/theme` | PASS | Works (shared code) |  |
| 28.12 | Rust port note: tokens onto GPUI; JSON shape kept | PASS | Works (shared code) |  |
| 29.1 | What the user can do | PASS | Works |  |
| 29.2 | Native menus | PASS | Works | The iPadOS menu bar and keys are lane A's (IpadAKeysMenusWindowsTests). |
| 29.3 | File menu | PASS | Works | The iPadOS menu bar and keys are lane A's (IpadAKeysMenusWindowsTests). |
| 29.4 | Edit: Undo/Redo, Find ⌘F, Replace ⌥⌘F, Format Tables ⌥⌘T | PASS | Works | The iPadOS menu bar and keys are lane A's (IpadAKeysMenusWindowsTests). |
| 29.5 | View: modes, zoom, page width, Command Palette, Theme, Shortcuts, Statistics | PASS | Works | The iPadOS menu bar and keys are lane A's (IpadAKeysMenusWindowsTests). |
| 29.6 | Settings ⌘,; Default Apps; Check for Updates | PASS | Not on iPad by design | Settings opens. Default Apps and Check for Updates are hidden: iPadOS picks default apps and the App Store updates. |
| 29.7 | The document menus from section 17 | PASS | Works (shared code) | Office menus are lane J's. |
| 29.8 | Palette: about 40 commands, fuzzy ranking | PASS | Works | The palette opens and lists the File commands. |
| 29.9 | Shortcuts help sheet | PASS | Works |  |
| 29.10 | Files | PASS | Works (shared code) |  |
| 29.11 | Events `menu-*`, `set-mode`, `toggle-stats` | PASS | Works (shared code) |  |
| 29.12 | Back and Forward between places | IMPROVEMENT | Works | Back and Forward buttons in the title bar. |
| 28.S1 | Six presets with Electron's choices, numbers and type pairings; stored styles cleaned and resolved the same… | PASS | Works (shared code) |  |
| 28.S2 | Every style option drawn in View: headings, paragraphs, lists, tasks, tables, quotes, code, dividers, links | PASS | Works (shared code) |  |
| 28.S3 | Picture placement, frame, corner radius and captions | IMPROVEMENT | Works (shared code) |  |
| 28.S4 | Settings › Markdown style: cards drawn by the renderer, In use, Delete, Rename, Duplicate, Customize | NEEDS-CAPTURE | Works | The Markdown style cards draw in Settings › Appearance. |
| 28.S5 | Style editor: start from, thirteen elements, reset an element, save as, save to, discard, live sample | NEEDS-CAPTURE | Works (shared code) | The style editor was not opened on iPad. |
| 28.S6 | Spacious is unchanged | PASS | Works (shared code) |  |
| 28.F1 | Font library: the same 26 families, ids and files, licenses shipped | PASS | Works (shared code) | Fonts load from the app bundle. |
| 28.F2 | Body, heading and code menus with every face under its group, drawn in itself; fonts on this computer; the… | NEEDS-CAPTURE | Works (shared code) | Fonts load from the app bundle. |
| 28.F4 | Fonts layered template, then style, then the person's own | PASS | Works (shared code) | Fonts load from the app bundle. |
| 28.G1 | Settings › Files › Google Docs: connect, disconnect, account, import folder, progress with Cancel, synced D… | IMPROVEMENT | Gap | Hidden on iPad, as on any build without a Google client id. An iOS sign-in for Google (ASWebAuthenticationSession and an iOS client) is needed first. |
| 28.G2 | File › Import from Google Docs… and the palette's Import, Refresh, Refresh All and Save as Word | IMPROVEMENT | Needs a real iPad | Waits on 28.G1, then needs a real iPad and a Google account. |
| 28.G3 | A picked Doc becomes `<title>.md`: headings, lists with nesting and checkboxes, tables, code, rules, footno… | IMPROVEMENT | Needs a real iPad | Waits on 28.G1, then needs a real iPad and a Google account. |
| 28.G4 | Refresh from Google, per file and for all; local edits kept as a dated conflict copy | IMPROVEMENT | Needs a real iPad | Waits on 28.G1, then needs a real iPad and a Google account. |
| 28.G5 | Save as Word beside the Markdown file | IMPROVEMENT | Needs a real iPad | Waits on 28.G1, then needs a real iPad and a Google account. |
| 28.G6 | A Google mark on synced files in Recents | IMPROVEMENT | Needs a real iPad | Waits on 28.G1, then needs a real iPad and a Google account. |
| 28.G7 | Two-way sync for picked one-tab Docs: local edits go back as a three-way block diff, as insert, delete, par… | IMPROVEMENT | Needs a real iPad | Waits on 28.G1, then needs a real iPad and a Google account. |
| 28.G8 | No ping-pong: normalized blocks, the file's own spelling kept, no empty or repeated write; a collaborator's… | IMPROVEMENT | Needs a real iPad | Waits on 28.G1, then needs a real iPad and a Google account. |
| 28.G9 | Conflicts: the same paragraph on both sides keeps Google's text in the Doc and the file, Markie's version a… | IMPROVEMENT | Needs a real iPad | Waits on 28.G1, then needs a real iPad and a Google account. |
| 28.G10 | Change detection and timing: `changes.list` with a per-Doc `version` fallback chosen at run time, polling e… | IMPROVEMENT | Needs a real iPad | Waits on 28.G1, then needs a real iPad and a Google account. |
| 28.G11 | Lifecycle: trashed or unshared Docs stop and keep the file; a file deleted here unlinks and never touches D… | IMPROVEMENT | Needs a real iPad | Waits on 28.G1, then needs a real iPad and a Google account. |
| 28.G12 | Suggestion mode: "Send my edits as suggestions", on by default for Docs this account doesn't own, written w… | IMPROVEMENT | Needs a real iPad | Waits on 28.G1, then needs a real iPad and a Google account. |
| 28.G13 | The UI: the import choice "Keep these Docs in sync both ways", each Doc's state in plain words with Sync bo… | IMPROVEMENT | Needs a real iPad | Waits on 28.G1, then needs a real iPad and a Google account. |
| 28.A1 | Settings › Agents, between Files and Advanced: "Show Skills & agent files in the sidebar" (off), Projects'… | IMPROVEMENT | Not on iPad by design | No agent folders exist on an iPad; the local agent bridge is hidden (lane E). The switch says this iPad since lane K. |
| 28.A2 | The rail's Skills button (sparkle) hidden unless 28.A1 turns it on; while off, the palette's entry reads "T… | IMPROVEMENT | Not on iPad by design | No agent folders exist on an iPad; the local agent bridge is hidden (lane E). The switch says this iPad since lane K. |
| 1.P1 | Recent, Cloud and Browse share one centred column at most 1200 pt wide: header, toolbar, bulk bar, group la… | IMPROVEMENT | Works |  |
| 1.P2 | Created date: "Created Nov 3" as a line on each card and a column in list view, on Recent and Cloud; "Date… | IMPROVEMENT | Works |  |
| 29.P1 | The title bar fits a narrow window: below 900 pt the wordmark steps aside, the file name truncates, and Sha… | IMPROVEMENT | Works (shared code) | Split View and Stage Manager widths were not driven. |
| 28.B1 | "Bring your documents" after the welcome on a new install, once; never on its own for an install that has s… | IMPROVEMENT | Fixed by lane I | Bring your documents now names Markie's folder as Files does (Markie's folder in Files · On My iPad › Markie RS) and no longer locks it with a macOS prompt note (I3). |
| 28.B2 | Candidates: Documents, Desktop, iCloud Drive, Obsidian vaults, Notion exports, the folders Markie already k… | IMPROVEMENT | Fixed by lane I | On iPad the only candidate is Markie's own folder; Desktop, Obsidian and Notion folders do not exist there. Folders in Files come through Choose another folder. |
| 28.B3 | Live counts by type (Markdown, Word, text, CSV) through the index walk, in the background, "10,000+" past t… | IMPROVEMENT | Works | Counts by type show (4 documents: 4 Markdown). |
| 28.B4 | Bring in: each ticked folder becomes a Library root and one Projects folder with its document subfolders, n… | IMPROVEMENT | Works | Bring in adds the root (I3 checks workspace_roots). |
| 28.B5 | Also from Settings › Files, the empty Projects tab and the empty Recent page; nothing found shows an empty… | IMPROVEMENT | Works | From the empty Recent page, the empty Projects tab and Settings › Files. |
| 28.B6 | Google Docs imports land in one "Google Docs" Projects folder, made once; re-imports never duplicate; a mov… | IMPROVEMENT | Needs a real iPad | Google Docs import (28.G1). |

## Markie Cloud

Rows of `docs/rust-port/AUDIT-CLOUD.md`.

| Row | Item | Mac | iPad | Notes |
|---|---|---|---|---|
| 10.1 | What the user can do | PASS | Works |  |
| 10.1.1 | Turn sync on or off per document | PASS | Works | Sync to cloud from a row menu; the document then shows on the Cloud page as Only you. |
| 10.1.2 | Push, retry and pull; check for updates; open shared documents | PASS | Works | Push and opening a shared document seen; retry, pull and the update strip are shared code. |
| 10.1.3 | Resolve conflicts: keep both, take the cloud copy, or overwrite | PASS | Works (shared code) |  |
| 10.1.4 | Media and document links travel with the document | PASS | Works (shared code) |  |
| 10.1.5 | A background reconcile repairs pushes that never landed | PASS | Works (shared code) |  |
| 10.1.6 | Shared-to-me documents land in `~/Documents/Markie/Cloud/` | PASS | Fixed by lane I | Shared documents opened into the container's hidden Downloads. They now land in Documents/Downloads, which Files shows as On My iPad › Markie RS › Downloads (I2 checks the file). Owned arrivals land in Documents/Markie RS/Cloud. |
| 10.1.7 | Multiple servers: Markie Cloud plus self-hosted servers | PASS | Works | Settings › Advanced › Servers lists Markie Cloud and Add a server…; adding a second server was not driven on iPad. |
| 10.2 | Files | PASS | Works (shared code) | Exercised under the sign-in, sync and share steps against a scratch server. |
| 10.2.1 | Sync engine: `sync.js`, `asset-sync.js`, `asset-cache.js`, `link-sync.js`, `doc-links.js`, `doc-assets.js`,… | PASS | Works (shared code) | Exercised under the sign-in, sync and share steps against a scratch server. |
| 10.2.2 | Servers and origins: `servers.js`, `server-request.js`, `share-origin.js`, `cloud-origin.json` | PASS | Works (shared code) | Exercised under the sign-in, sync and share steps against a scratch server. |
| 10.2.3 | Renderer: `cloud-view.tsx`, `servers-setting.tsx`, `server-sessions.ts`, `line-diff.ts` | PASS | Works (shared code) | Exercised under the sign-in, sync and share steps against a scratch server. |
| 10.3 | IPC | PASS | Works (shared code) | Exercised under the sign-in, sync and share steps against a scratch server. |
| 10.3.1 | Sessions and servers: `sync-config`, `sync-session`, `servers-list`, `servers-probe`, `servers-add`, `serve… | PASS | Works (shared code) | Exercised under the sign-in, sync and share steps against a scratch server. |
| 10.3.2 | Documents: `doc-sync-on`, `doc-sync-off`, `doc-push`, `doc-resolve`, `doc-retry-push`, `doc-check-updates`,… | PASS | Works (shared code) | Exercised under the sign-in, sync and share steps against a scratch server. |
| 10.3.3 | Links and assets: `asset-reconcile`, `resolve-doc-links`, `open-doc-link` | PASS | Works (shared code) | Exercised under the sign-in, sync and share steps against a scratch server. |
| 10.4 | REST endpoints | PASS | Works (shared code) | Exercised under the sign-in, sync and share steps against a scratch server. |
| 10.4.1 | Documents | PASS | Works (shared code) | Exercised under the sign-in, sync and share steps against a scratch server. |
| 10.4.1.1 | `GET /api/docs` | PASS | Works (shared code) | Exercised under the sign-in, sync and share steps against a scratch server. |
| 10.4.1.2 | `GET`, `PUT {name, content, hash, baseVersion, areaId?}` (409), `DELETE /api/docs/:id`; new documents use a… | PASS | Works (shared code) | Exercised under the sign-in, sync and share steps against a scratch server. |
| 10.4.2 | Links: `GET`/`PUT /api/docs/:id/links` | PASS | Works (shared code) | Exercised under the sign-in, sync and share steps against a scratch server. |
| 10.4.3 | Assets: `PUT /api/assets/:sha256`, `POST …/assets/missing`, `PUT /api/docs/:id/assets`, `GET …/assets/file?… | PASS | Works (shared code) | Exercised under the sign-in, sync and share steps against a scratch server. |
| 10.4.4 | Server probe: `GET /api/server-info` | PASS | Works (shared code) | Exercised under the sign-in, sync and share steps against a scratch server. |
| 10.5 | Rust port note: native HTTP, origin pinning, token per origin | PASS | Works | Native HTTP to a localhost scratch server from the simulator. |
| 11.1 | Edit together in real time, with peer cursors and avatars, in synced rich Markdown and plain text | PASS | Works | A shared document opens Live (the LIVE badge); a second editor was not connected. |
| 11.2 | Files: `collab.ts`, `collab-runtime.ts`, `collab-loader.ts`, `text-collab.ts`, `live-snapshot.ts`, `live-sn… | IMPROVEMENT | Works (shared code) |  |
| 11.3 | Wire protocol | PASS | Works (shared code) |  |
| 11.3.1 | `wss://<server>/collab/<docId>?ticket=<t>`; message 0 sync, 1 awareness | PASS | Works (shared code) |  |
| 11.3.2 | Ticket `POST …/collab-ticket {schema: 2}` → `{ticket, expiresAt}`, 5 minutes, refreshed in place; legacy se… | PASS | Works (shared code) |  |
| 11.3.3 | Close codes 4403 (access revoked) and 4426 (room too new) | PASS | Works (shared code) |  |
| 11.3.4 | One seeder per empty room; `SEED_SETTLE_MS = 150`; claim given up after 15 s | PASS | Works (shared code) |  |
| 11.4 | Yjs document schema | PASS | Works (shared code) |  |
| 11.4.1 | Rich room: `XmlFragment("default")` | PASS | Works (shared code) |  |
| 11.4.2 | Text room: `Text("content")` | PASS | Works (shared code) |  |
| 11.4.3 | Map `meta`: `schemaVersion`, `editorModel = 2`, `contentKind = "text"`, `storedCopy` | PASS | Works (shared code) |  |
| 11.4.4 | Awareness: `user {name, color}`, `markieSnapshotWriter: true`; lowest clientID writes the stored copy | PASS | Works (shared code) |  |
| 11.4.5 | Peer colours from `colorForName` | PASS | Works (shared code) |  |
| 11.5 | Rust port note | PASS | Works (shared code) |  |
| 11.5.1 | `yrs` with a y-sync implementation | PASS | Works (shared code) |  |
| 11.5.2 | Native editor-to-XmlFragment binding, byte-compatible with y-prosemirror | PASS | Works (shared code) |  |
| 12.1 | Cloud comments | PASS | Works (shared code) | Comments were not driven on iPad. |
| 12.1.1 | Threads on synced and collaborative documents: add, reply, resolve or reopen, delete | PASS | Works (shared code) | Comments were not driven on iPad. |
| 12.1.2 | Files: `comments.ts`, `comment-anchors.ts`, `comment-target.ts`; `comments.tsx` | PASS | Works (shared code) | Comments were not driven on iPad. |
| 12.1.3 | REST: threads, comments, status, delete | PASS | Works (shared code) | Comments were not driven on iPad. |
| 12.1.4 | Anchor: `{from, to}` as Y.RelativePosition JSON into the XmlFragment | PASS | Works (shared code) | Comments were not driven on iPad. |
| 12.1.5 | Rust: `yrs` StickyIndex positions compatible with y-prosemirror's mapping | PASS | Works (shared code) | Comments were not driven on iPad. |
| 12.2 | Local comments [nightly] | EXCLUDED-NIGHTLY | Excluded on the Mac too |  |
| 12.2.1 | Comments on local Markdown files; agents add them through MCP | EXCLUDED-NIGHTLY | Excluded on the Mac too |  |
| 12.2.2 | Files: `local-comments.js`, `doc-meta.js`, `text-anchor.mjs`, `agent-comments.js`; `local-comments.tsx`, `l… | PASS | Works (shared code) |  |
| 12.2.3 | IPC: `local-comments-{list, add, reply, status, delete}`, event `local-comments-changed` | PASS | Works (shared code) |  |
| 12.2.4 | On disk: `doc-meta/<sha256(abs)[:8]>-<basename>/comments.json` and `doc.json`; detached threads | PASS | Works (shared code) |  |
| 14.1 | What the user can do | PASS | Works |  |
| 14.1.1 | Share dialog: invite as viewer or editor, remove people, general access, public link, copy links | PASS | Works | Share dialog as the owner (invite, general access, appearance, Copy link) and as an editor (people with access). |
| 14.1.2 | Accept, decline, block or unblock share requests | IMPROVEMENT | Works | Accepted people with Remove and Block, in the account sheet. |
| 14.1.3 | "Shared by me" and "Shared with me" in the Cloud page | IMPROVEMENT | Works | Shared by me and Shared with me filters on the Cloud page. |
| 14.1.4 | View-only banner without edit rights; role remembered offline per account | PASS | Works (shared code) |  |
| 14.1.5 | Hosted Live Doc address for a cloud `.wd` | PASS | Works (shared code) |  |
| 14.2 | Files: `share-dialog.tsx`, `share-gate.tsx`, `share-people.tsx`, `share-banner.tsx`, `cloud-view.tsx`; `aut… | PASS | Works (shared code) |  |
| 14.3 | REST endpoints | PASS | Works (shared code) |  |
| 14.3.1 | Access and listings: `access`, `shared-by-me`, `share-contacts` | PASS | Works (shared code) |  |
| 14.3.2 | Members: `GET`/`POST …/shares`, `DELETE …/shares/:idOrEmail` | PASS | Works (shared code) |  |
| 14.3.3 | Public link: `GET`/`POST`/`DELETE …/public-link` | PASS | Works (shared code) |  |
| 14.3.4 | Live Doc: `GET …/live-doc` → `{url, access, network}` | PASS | Works (shared code) |  |
| 14.3.5 | People: requests, list, accept, block, unblock, decline, remove | PASS | Works (shared code) |  |
| 14.4 | Web pages: `/d/:id`, `/s/:token`, `/raw` | PASS | Works (shared code) |  |
| 21.1 | What the user can do | FAIL | Needs a real iPad | Email and password work; Google and Apple are blocked on the Mac too. |
| 21.1.1 | Sign in with Google or Apple through the system browser and a deep link | FAIL-BLOCKED | Needs a real iPad | Blocked on the Mac until the server update. On iPad it goes through ASWebAuthenticationSession (lane E) and needs a real account. |
| 21.1.2 | Email and password, sign up, email code, verify email, reset password, sign out | PASS | Works | Password sign-in and sign-out against a scratch server (I2). The form now says this iPad. |
| 21.1.3 | Link identities (Google, Apple, email) with step-up verification | PASS | Works (shared code) | Manage linked sign-ins shows. |
| 21.1.4 | A separate account per added server | PASS | Works (shared code) | Per-server accounts were not driven on iPad. |
| 21.2 | Files: `sign-in.tsx`, `linked-identities.tsx`, `private-release-gate.tsx`; `auth-client.ts`, `auth-state.ts… | PASS | Works (shared code) |  |
| 21.3 | REST endpoints | FAIL | Needs a real iPad | As 21.1: Google and Apple only. |
| 21.3.1 | Browser starts `GET /auth/google-start`, `/auth/apple-start` → `/auth/desktop-bridge` → `markie://auth` | FAIL-BLOCKED | Needs a real iPad |  |
| 21.3.2 | Session: `GET /api/me` | PASS | Works (shared code) | Used by the password sign-in in I2. |
| 21.3.3 | Email: `sign-in/email`, `sign-up/email`, `sign-out` | PASS | Works (shared code) | Used by the password sign-in in I2. |
| 21.3.4 | One-time codes: send, sign in, verify email, forget password, reset password | PASS | Works (shared code) | Used by the password sign-in in I2. |
| 21.3.5 | Account: capabilities, identities sign-in start and verify, identities and step-up | PASS | Works (shared code) | Used by the password sign-in in I2. |
| 21.3.6 | Document platform: `/api/document-platform/*` | PASS | Works (shared code) | Used by the password sign-in in I2. |
| 21.3.7 | Token in the `set-auth-token` header | PASS | Works (shared code) | Used by the password sign-in in I2. |
| 21.4 | Rust port note: tokens in the Keychain; migrate the existing ones from localStorage | EXCLUDED | Excluded on the Mac too |  |
| 30.1 | Upload or replace an office snapshot, list cloud documents, manage members and download links | IMPROVEMENT | Works (shared code) | The Snapshots section shows on the Cloud page; uploading an office snapshot was not driven. |
| 30.2 | Files: `document-cloud.ts`; `document-cloud-dialog.tsx`, `document-cloud-library.tsx`, `cloud-document-edit… | PASS | Works (shared code) |  |

## How this was checked

- Mac: `cargo build -p markie-app` and `cargo test -p markie-core -p markie-app` pass (markie-rs 403, markie-core 236 and the rest). The only warnings are ones the Mac build already had, plus one more unused UI-test function in the same iOS-only file. Nothing in the Mac build changed: every change is behind `cfg(target_os = "ios")` or `cfg!(target_os = "ios")`, in the iOS-only `gpui_ios` backend, or in the iOS UI tests and scripts.
- gpui_ios host tests: `cargo test --manifest-path vendor/gpui-pre-ios/Cargo.toml --lib`, 16 passed.
- iOS: `rust/scripts/ios-sim.sh build` for the simulator, installed on "Markie iPad I".
- UI tests: the whole suite in one run, `rust/scripts/ios-uitest-all.sh`: 49 passed, 0 failed, 0 skipped, in about 21 minutes, with the exported PDF found in On My iPad (the run before the fixture fix: 48 passed, G8 failed). Lane I's tests alone: `rust/scripts/ios-uitest-library-cloud.sh`. The one-run suite now runs every lane's tests; see `docs/rust-port/IPAD-SPIKE.md`, "Testing", for the current numbers.
- Cloud: a scratch Markie Cloud server from `server/` on localhost port 19461, with made-up accounts (Alice, Bob, Carol) whose mail goes to `success@simulator.amazonses.com` addresses. A second one on 19465 stood ready, but adding a second server was not driven. No production server and no real account was used.

## Running lane I's tests

```
cd rust
I_CLOUD=http://localhost:19461 I_EMAIL=<a made-up account> I_PASSWORD=<its password> \
  MARKIE_SIM_DEVICE="Markie iPad I" scripts/ios-uitest-library-cloud.sh ../.autoloop/runs/ipad-i/lane-i
```

Without `I_CLOUD`, I2 (Cloud sign-in and a shared document) is skipped and the rest run. The same variables work on `scripts/ios-uitest-all.sh`, which runs lane I's tests with every other lane's. GPUI draws everything itself, so it has no accessibility tree; the tests assert on Markie's registry database instead (folders, folder items, roots and bookmarks), and on files in the app's container.
