# iPad audit: office files, platform, agents and web views (lane J)

Lane J, ENG-9449, 2026-12-15. Branch `ipad/audit-office-platform` on `rust/ipad` at 03740640 (after lane I, ENG-9448).
Every row of [AUDIT-OFFICE-PLATFORM.md](../AUDIT-OFFICE-PLATFORM.md) and
[AUDIT-AGENTS-WEB.md](../AUDIT-AGENTS-WEB.md), scored for Markie RS on iPad.
Checked on a headless 13-inch iPad Pro simulator of lane J's own ("Markie iPad J", iPadOS 26),
with made-up fixtures only. No Markie Cloud server or account was used.

## Summary

| Score | Office and platform | Agents and web | All |
|---|---|---|---|
| Works | 50 | 32 | 82 |
| Fixed by lane J | 10 | 4 | 14 |
| Gap | 0 | 0 | 0 |
| Not on iPad by design | 48 | 33 | 81 |
| Needs a real iPad or a real account | 5 | 0 | 5 |
| All rows | 113 | 69 | 182 |

"Works" rows carry their evidence: **Sim** means driven on the simulator by an XCUITest in
`rust/ios/UITests/Tests` (named), **Lane X** means an earlier iPad lane's test covers it, and
**Code** means the code path is shared with the Mac, has no iOS gate, and its Mac tests pass.
Code rows were not driven by hand on iPad.

No audit row is left as a gap. The gaps below are iPad problems the audit found outside the
rows, or pieces of a row that the Mac audit did not score.

### Fixes in this lane

| # | Fix | Rows | Proof |
|---|---|---|---|
| 1 | Saves to files outside Markie (Files app, other providers) are coordinated and swapped in whole; a kill mid-save leaves the old file intact; security-scoped access is refreshed after the save. | 17.309b, 20.347 | `SafeSaveJTests` J1 (old way cut a 230,006 byte file to 115,011) and J2 (killed mid-save, file byte-identical; recovered edit saves; Recent reopens; second save lands). `outside.rs` unit tests. J-1-1, J-2-1 to J-2-5 |
| 2 | Native alerts for every GPUI prompt. GPUI's fallback in-window prompt could not be tapped on iPad, so 19 confirmations (Word review comments before PDF and print, vault, Make Private, Cloud, untrusted share host, agent token revoke, account, overwrite, crash log) were dead ends. They now use `UIAlertController`. | 17.304, 23.6, 22.P2, 31.482 | `AuditJTests` K02, K03, K13; J-3-1, J-3-2 |
| 3 | Help › Reveal Crash Log did nothing: GPUI runs app-level action handlers inside the window update, so the handler's own window update failed silently. Deferred on iOS, and on the Mac too since [ENG-9513](https://gocircular.dev/s/vgbdje6), which had the same bug. | 27.429, 27.432 | `AuditJTests` K13 (alert text asserted, OK dismisses it); J-3-2. Mac: `logs.rs` unit test `reveal_runs_after_a_window_dispatch` |
| 4 | iPad words where the Mac's were wrong: "iPadOS didn't let Markie look inside", no "macOS will ask first", "Moving from another device?", "This iPad" in vault messages and Settings › Account, Remote agents intro without "agents on this computer". | 31.476, 22.375, 15.15 | `AuditJTests` K09, K14, K15, K16; J-4-1, J-4-2, J-4-3 |
| 5 | Links in web views (Darkmown preview, video player) did nothing on iPad: they were handed to `/usr/bin/open`, and iPadOS runs no child processes. They now go to `UIApplication openURL`. | 18.5, 18.7, 18.9, 31.483 | `AuditJTests` K19: the web link opens Safari; J-5-1, J-5-2 |

Lane K ([ENG-9510](https://gocircular.dev/s/vyc3dus)) later fixed the keyboard gap this lane listed: the window lays out above the docked keyboard, so Agents and Account stay hittable, and opening a document no longer raises the keyboard. See `IpadKKeyboardTests` K1 to K4 and `K-2-rail-above-keyboard.png`.

### Gaps left, with estimates (agent time)

| Gap | Where | Estimate |
|---|---|---|
| Local agents on iPad. See "Agents on iPad" below. | new work | 3 to 5 days |
| Fixed by lane L ([ENG-9511](https://gocircular.dev/s/g85j63t)). Now and then a launch showed a black window that never drew: 4 times in about 80 test launches, failing K13, K16 and J2 in full runs. The cause was not a leftover scene. After a kill, iPadOS reports the killed scene session discarded and connects the next launch's scene under the same identifier. When the report came after the connect, gpui_ios closed the new launch window. A connected session is now never closed by a discard, the launch window opens only in a scene on screen, and an extra scene no window claims is destroyed. With the late discard forced: 10 of 10 launches black before, 0 of 10 after, and 0 of 100 in LaunchLTests' L2. See `docs/rust-port/IPAD-SPIKE.md`, "Testing". | scene sessions in `gpui-pre-ios` | Done |

Fixed since, in [ENG-9513](https://gocircular.dev/s/vgbdje6):

- Help › Reveal Crash Log did nothing on the Mac either, for the same reason as fix 3. Both platforms now share the deferred handler (`logs::bind_reveal_actions`).
- Darkmown trust was per window: a `.wd` trusted in one window opened untrusted in a second. Trust, Reset state and Revoke trust now reach every window showing the same text (`darkmown.rs`). Trust still lasts only while Markie runs. `AuditJTests` K20; N-1, N-2.

### Needs a real iPad or a real account

| Item | Why the simulator can't settle it |
|---|---|
| Touch ID and Face ID vault unlock (22.377, 22.386a, 22.387a) | LocalAuthentication needs real biometric hardware |
| Sign-in return and account deep links (20.343a, 20.343c) | Needs a Markie Cloud account; the brief forbids real accounts |
| Safe save against a real third-party File Provider (iCloud Drive, Dropbox) and its security-scope enforcement | The simulator's "On My iPad" provider is local; coordination with a syncing provider and sandbox enforcement need a device |
| Stage Manager, external display and Apple Pencil with Darkmown and the video player | Simulator only approximates them |

### Agents on iPad

What an iPad user can do today:

- Open Agents (Settings › Agents, or "Connect an Agent (MCP)…" in the command palette). It opens straight on Remote agents.
- Sign in to Markie Cloud and make agent tokens. An agent running anywhere else (Claude on a Mac, a phone, or in the cloud) uses a token to create documents in the user's Cloud and to read and edit only the documents that token made. Those documents open in Markie on the iPad.
- Browse agent instruction files and skills in the Skills view, from folders the user adds.

What an iPad user can't do:

- Connect a local agent (Claude Code, Codex) to Markie on the iPad. There is no local agent bridge, no Unix socket, no bundled Node MCP server, and no `open -a Markie`. iPadOS gives an app no way to run a child process or let another app connect to a socket in its sandbox.
- Let an agent find, search, read or write local iPad documents, check `.md` and `.wd` files, or use the Cloud sync and public-link tools through the bridge (15.2 to 15.14).
- Run Live Docs (`darkmown dev` and the live site), which needs Node and a child process.

What closing it would take: a hosted relay in Markie Cloud that gives remote agents the bridge's
tool set (find, read, write, check) over documents the user chooses to share with them, with the
iPad holding the session open and answering requests. The MCP server already exists; it would
gain a remote transport, and the iPad would answer bridge requests over the Cloud connection
instead of a socket. Estimate 3 to 5 days of agent time, plus Kirby's call on which documents an
agent may reach. An on-device MCP server is not possible on iPadOS.

## Web views

| View | Portrait | Landscape | Second window | Notes |
|---|---|---|---|---|
| Darkmown preview (`.wd`) | Works | Works, relaid out | Works | Untrusted preview runs no scripts; Trust, Reset state and Revoke trust work, in every window showing the same text ([ENG-9513](https://gocircular.dev/s/vgbdje6)). `AuditJTests` K07, K20; J-6-1 to J-6-3, N-1, N-2 |
| Darkmown pictures and web links | Works (fixed) | not separately | not separately | Super-nightly features on the Mac too (`MARKIE_RS_NIGHTLY=1`). With them on, a picture beside the file shows on its `markie-asset://` scope, and a web link opens Safari (fix 5). `AuditJTests` K19 |
| Inline MP4 (`markie-video://`) | Works | follows the document | not separately | Plays with WebKit controls; time advances. `AuditJTests` K08; J-6-4 |
| Live Docs site preview | Not on iPad by design | | | Needs a dev server child process |
| YouTube and Vimeo frames | Code | | | Same allowlist as the Mac (31.480) |

## Office and platform rows

Scores: **W** works, **F** fixed by lane J, **G** gap, **D** not on iPad by design, **R** needs a real iPad or account.

### 0. Cross-cutting state

| ID | Item | Mac | iPad | Evidence or reason |
|---|---|---|---|---|
| 0.17 | Chromium localStorage container | EXCLUDED | D | Electron Markie never ran on iPad: nothing to move |
| 0.18 | Primary and per-origin bearer token keys | EXCLUDED | D | As 0.17 |
| 0.19 | Principal, server and auth nonce keys | EXCLUDED | D | As 0.17 |
| 0.20 | Theme, color mode, sync, cloud sources and library tab keys | EXCLUDED | D | As 0.17 |
| 0.21 | Left panel width, Browse, Skills and Search keys | EXCLUDED | D | As 0.17 |
| 0.22 | Zoom, link previews, first run, default-app hint, Touch ID offer | EXCLUDED | D | As 0.17 |
| 0.23 | Per-document consent and appearance | EXCLUDED | D | As 0.17 |
| 0.24 | Chromium IndexedDB container | EXCLUDED | D | As 0.17 |
| 0.25 | Encrypted vault records | EXCLUDED | D | As 0.17; a vault moves by backup and restore (22.379) |
| 0.26 | Imported and recovered document records | EXCLUDED | D | As 0.17 |
| 0.27 | One-time migration without loss | EXCLUDED | D | As 0.17 |
| 0.28 | Plain userData files | EXCLUDED | D | As 0.17 |
| 0.29 | Registry and servers file | EXCLUDED | D | As 0.17 |
| 0.30 | Snapshots, metadata, drafts, asset cache | EXCLUDED | D | As 0.17 |
| 0.31 | Agent permissions, live projects, examples, crash log, release credential | EXCLUDED | D | As 0.17 |
| 0.32 | Per-vault Touch ID secrets | EXCLUDED | D | As 0.17 |
| 0.33 | Error-reporting consent and update opt-in | EXCLUDED | D | As 0.17 |
| 0.34 | Home-folder agent socket and discovery files | EXCLUDED | D | No local agent bridge on iPad (see Agents) |
| 0.35 | Custom schemes | PASS | W | Sim: `markie-video` plays (K08), `markie-asset` pictures show (K19) |
| 0.36 | Bundle origin and CSP | PASS | W | Sim: untrusted Darkmown preview runs nothing (K07) |
| 0.37 | Local picture and Darkmown picture scope transport | PASS | W | Sim: K19 shows a picture on its scope |
| 0.38 | Claim the legacy `markie://` scheme | EXCLUDED | D | The legacy scheme belongs to the Mac app |

### 17. Office

| ID | Item | Mac | iPad | Evidence or reason |
|---|---|---|---|---|
| 17.298 | Office workspace behavior | PASS | W | Sim: K01 opens `report.docx` in page view |
| 17.299 | DOCX editing, formatting, page setup, views, objects, review; Find | PASS | W | Sim: K01 types and saves ("Saved"); toolbar and menus as Mac |
| 17.300 | DOC extraction to TXT | PASS | W | Lane D: D-08 |
| 17.301 | RTF and ODT bounded same-format save | PASS | W | Sim: K04 edits and saves `simple.rtf`; K05 opens a LibreOffice ODT read-only to protect unsupported features, as on the Mac |
| 17.302 | HTML consent and UTF-8 TXT copy | PASS | W | Sim: K06 shows the "Import a text copy?" consent |
| 17.303 | Native Format, Insert, Layout and Review menus | PASS | W | Lane A: iPad menu bar |
| 17.304 | Light paper for Word PDF export and print | PASS | F | Fix 2: the review-comments question is a native alert; OK leads to the Files save sheet as "document". Sim: K02, K03; J-3-1 |
| 17.305 | Source surfaces | PASS | W | Code |
| 17.306 | Codec and import equivalents | PASS | W | Code |
| 17.307 | Document workspace and sessions | PASS | W | Sim: K01; lane A windows |
| 17.308 | Command IDs and session menu mapping | PASS | W | Lane A |
| 17.309a | Menu-state and action compatibility | PASS | W | Lane A |
| 17.309b | Unchanged bytes and edited reopen | PASS | F | Fix 1: SafeSaveJ J2 reopens the saved file byte for byte; K01 |
| 17.310 | Native port placement | PASS | W | Code |
| 17.311 | Original codecs and provenance | PASS | W | Code |
| 17.312 | Native Word page layout appearance | PASS | W | Sim: K01 page view |
| 17.F1 | Office stand-in fonts | PASS | W | Sim: K01 renders with the stand-ins; Code |
| 17.F2 | Embedded Word fonts shown and kept | PASS | W | Code |

### 20. OS integration

| ID | Item | Mac | iPad | Evidence or reason |
|---|---|---|---|---|
| 20.342 | OS integration behavior | PASS | W | Lanes B and E: open in place from Files, drag and drop, share sheet |
| 20.342w | On Windows | EXCLUDED-PLATFORM | D | Windows only |
| 20.343a | Sign-in return on the native scheme | PASS | R | Needs a Cloud account |
| 20.343b | Anonymous public link and confirmation | PASS | W | Code; the confirmation is a native alert (fix 2, 31.482) |
| 20.343c | Account document ID with own session | PASS | R | Needs a Cloud account |
| 20.344 | Claim file types in Settings | PASS | D | iPadOS has no default-app setting for files; lane E hid it |
| 20.345 | Single instance, OS events, argv | PASS | W | Lanes B and E: scene URL contexts open files and callbacks |
| 20.345w | Windows second-instance handoff | EXCLUDED-PLATFORM | D | Windows only |
| 20.346a | Hidden inset title bar and traffic lights | PASS | D | iPad windows have no title bar; scenes carry the window controls |
| 20.346b | Linux desktop integration | EXCLUDED-PLATFORM | D | Linux only |
| 20.347 | Open passive local files, reveal others | PASS | F | Fix 1 keeps security-scoped access after an outside save; "Share…" stands in for Show in Finder (lane E) |
| 20.348 | Source inventory | PASS | W | Code |
| 20.349 | Compatibility surfaces | PASS | W | Code |
| 20.350 | Default-app status, links, deep links | PASS | D | The default-app half has no iPad equivalent (lane E hid it); web-view links open in Safari (fix 5, K19) |
| 20.351 | Raw route and Downloads landing | PASS | W | Lane I: lands in `Documents/Downloads`, visible in Files |
| 20.352 | Packaging claims for the production bundle | EXCLUDED | D | iPad packaging is the App Store build, out of scope |

### 22. Vault and clipboard

| ID | Item | Mac | iPad | Evidence or reason |
|---|---|---|---|---|
| 22.374 | Vault behavior | IMPROVEMENT | W | Sim: K14; lane E vault probe |
| 22.375 | Passphrase vault creation, unlock, generator | IMPROVEMENT | F | Fix 4: iPad words ("encrypted on this iPad", "Moving from another device?"). Sim: K14; J-4-1 |
| 22.376 | Encrypted documents and env editor | IMPROVEMENT | W | Code |
| 22.377 | Real Touch ID unlock | NEEDS-KIRBY | R | Biometric hardware |
| 22.378 | Copy a secret, clear only if unchanged | IMPROVEMENT | W | Lane E: pasteboard |
| 22.378w | Secret clipboard on Windows and Linux | EXCLUDED-PLATFORM | D | Windows and Linux only |
| 22.379 | Vault backup and restore | PASS | W | Sim: "Restore a backup…" on K14; Files picker (lane B) |
| 22.380 | Vault source surfaces | PASS | W | Code |
| 22.381 | Exact vault wire format | PASS | W | Code |
| 22.382 | Header crypto | PASS | W | Code |
| 22.383 | Document envelope and device slot | PASS | W | Code |
| 22.384 | 8 MiB content and 128 records | PASS | W | Code |
| 22.385 | IndexedDB store and cutover | EXCLUDED | D | As 0.17 |
| 22.386a | Touch ID transport | NEEDS-KIRBY | R | Biometric hardware |
| 22.386b | Clipboard copy and clear transport | PASS | W | Lane E |
| 22.386bw | On Windows and Linux | EXCLUDED-PLATFORM | D | Windows and Linux only |
| 22.387a | RustCrypto, LocalAuthentication, separate Keychain | NEEDS-KIRBY | R | Keychain works (lane E probes); LocalAuthentication needs hardware |
| 22.387b | IndexedDB migration | EXCLUDED | D | As 0.17 |
| 22.P1 | Make Private from every place | IMPROVEMENT | W | Code; its confirmations are native alerts now (fix 2) |
| 22.P2 | Encrypt, verify, remove plaintext | IMPROVEMENT | F | Fix 2: the confirmation could not be answered before |
| 22.P3 | Open and edit a private file only in the vault | IMPROVEMENT | W | Code |
| 22.P4 | Make Not Private and Export | IMPROVEMENT | W | Code; native alert (fix 2) |
| 22.P5 | Private files need the passphrase | IMPROVEMENT | W | Code |
| 22.P6 | Backups carry private files | IMPROVEMENT | W | Code |
| 22.A | Window hiding and idle lock | PASS | W | Lane E: scene background locks |
| 22.B | Locked and unlocked appearance | PASS | W | Sim: K14 shows "Locked" |

### 25. Hidden terminal

| ID | Item | Mac | iPad | Evidence or reason |
|---|---|---|---|---|
| 25.409 | PTY tabs and external terminal | EXCLUDED | D | iPadOS allows no child processes or PTYs |
| 25.410 | Terminal sources | EXCLUDED | D | As 25.409 |
| 25.411 | Terminal IPC and events | EXCLUDED | D | As 25.409 |
| 25.412 | Native PTY and emulator | EXCLUDED | D | As 25.409 |

### 26. Auto-update

| ID | Item | Mac | iPad | Evidence or reason |
|---|---|---|---|---|
| 26.416 | Update behavior | EXCLUDED | D | The App Store updates iPad apps; lane E hid the updater |
| 26.417 | Manual and six-hour checks | EXCLUDED | D | As 26.416 |
| 26.418 | Beta opt-in and latest default | PASS | D | Betas go through TestFlight |
| 26.419 | Ready notice and restart to install | EXCLUDED | D | As 26.416 |
| 26.420 | Private and preview updater | EXCLUDED | D | As 26.416 |
| 26.421 | Update sources and feed | EXCLUDED | D | As 26.416 |
| 26.422 | Update IPC and feeds | EXCLUDED | D | As 26.416 |
| 26.423 | New updater and feed migration | EXCLUDED | D | As 26.416 |

### 27. Crash reporting and logs

| ID | Item | Mac | iPad | Evidence or reason |
|---|---|---|---|---|
| 27.427 | Crash reporting behavior | EXCLUDED | D | Same exclusion as the Mac (report format) |
| 27.428 | Consent honoured; off stops every report | PASS | W | Code; lane E MetricKit |
| 27.429 | Reveal Crash Log in Help | PASS | F | Fix 3. Sim: K13; J-3-2 |
| 27.430 | Error boundary and logging | PASS | W | Code |
| 27.431 | Reporter sources, envelope, DSN | EXCLUDED | D | Same exclusion as the Mac |
| 27.432 | Consent, reveal and renderer-error operations | PASS | F | Fix 3 (reveal) |
| 27.433 | Panic hook and scrubbed envelope | PASS | W | Code; lane E |

### 31. Miscellany

| ID | Item | Mac | iPad | Evidence or reason |
|---|---|---|---|---|
| 31.472 | Private release gate | EXCLUDED | D | iPad builds ship through TestFlight and the App Store |
| 31.473 | Suppress UI until authorization | EXCLUDED | D | As 31.472 |
| 31.474 | Private release status and hand-back | EXCLUDED | D | As 31.472 |
| 31.475 | Private-release and preview CLI flags | EXCLUDED | D | No command line on iPad |
| 31.476 | One-time welcome; bring your documents | PASS | F | Fix 4: no "macOS will ask first"; lane I named the folder and dropped the lock. Sim: K15; J-4-2 |
| 31.477 | Inline MP4; link dropped attachments | PASS | W | Sim: K08; lane B drop |
| 31.478 | Hash media cache | PASS | W | Code |
| 31.479 | Security posture | PASS | W | Code; Sim K07, K19 |
| 31.480 | Only YouTube and Vimeo frames | PASS | W | Code |
| 31.481 | Origin allowlist before a bearer token | PASS | W | Code |
| 31.482 | Native confirmation for untrusted share host | PASS | F | Fix 2 |
| 31.483 | Never launch scripts or apps from links | PASS | F | Fix 5: web links go to `openURL`, never a process. Sim: K19 |

## Agents and web rows

### 15. Agent bridge, MCP server and remote agents

| ID | Item | Mac | iPad | Evidence or reason |
|---|---|---|---|---|
| 15.1 | Connect Claude, Codex; `claude mcp add` and Codex snippet | PASS | D | Local agents can't reach an iPad app; the dialog opens on Remote agents |
| 15.2 | Find documents | PASS | D | Local bridge tool (see Agents) |
| 15.3 | Search documents | PASS | D | As 15.2 |
| 15.4 | Read documents | PASS | D | As 15.2 |
| 15.5 | Write documents | PASS | D | As 15.2 |
| 15.6 | List skills | PASS | D | As 15.2 |
| 15.7 | Open files in Markie | PASS | D | As 15.2 |
| 15.8 | Check `.md` files | PASS | D | As 15.2 |
| 15.9 | Check `.wd` files | PASS | D | As 15.2 |
| 15.10 | Read the guide | PASS | D | As 15.2 |
| 15.11 | Cloud status | PASS | D | As 15.2 |
| 15.12 | Cloud sync, with consent | PASS | D | As 15.2 |
| 15.13 | Public links, with consent | PASS | D | As 15.2 |
| 15.14 | Comments | PASS | D | As 15.2 |
| 15.14n | Comments that save | EXCLUDED-NIGHTLY | D | As 15.2 |
| 15.15 | Remote agents use Cloud agent tokens | PASS | F | Fix 4 (intro words). Sim: K16 opens the panel; making a token needs a Cloud account, not run |
| 15.16 | Main files: bridge, cloud, history, comments | PASS | D | The bridge is not built on iOS; the token client is (15.25) |
| 15.17 | MCP server stays Node | PASS | D | No Node on iPad |
| 15.18 | Agents dialog, remote panel, tokens UI | PASS | W | Sim: K16 |
| 15.19 | Unix socket and discovery file | PASS | D | No socket another app can reach |
| 15.20 | Newline-delimited JSON | PASS | D | As 15.19 |
| 15.21 | Methods `cloud_*`, history, comments | PASS | D | As 15.19 |
| 15.22 | Consent in `agent-permissions.json` | PASS | D | As 15.19 |
| 15.23 | `open -a Markie` | PASS | D | No `open` on iPad |
| 15.24 | IPC `mcp-info`, `agent-permissions` | PASS | D | As 15.19 |
| 15.25 | REST agent tokens | PASS | W | Code (same client); needs an account to drive |
| 15.26 | Keep the socket protocol | PASS | D | As 15.19 |
| 15.27 | Bundle Node and `mcp/` | PASS | D | As 15.17 |
| 15.28 | Bridge on Windows | EXCLUDED-PLATFORM | D | Windows only |

### 16. Skills and agent files

| ID | Item | Mac | iPad | Evidence or reason |
|---|---|---|---|---|
| 16.1 | Grouped by tool | IMPROVEMENT | W | Sim: K17 opens the view (J-8-1) (turned on in Settings › Agents); empty until the user adds a folder |
| 16.2 | Descriptions from front matter | PASS | W | Code |
| 16.3 | Move a skill to the Trash | PASS | W | Code; lane D's iOS trash |
| 16.4 | Files | PASS | W | Code |
| 16.5 | IPC `skills-trash` | PASS | W | Code |
| 16.6 | Only direct skill folders, realpath-checked | PASS | W | Code |
| 16.7 | Registry tables | PASS | W | Code |

### 18. Darkmown

| ID | Item | Mac | iPad | Evidence or reason |
|---|---|---|---|---|
| 18.1 | Source, Preview or Split | PASS | W | Sim: K07 |
| 18.2 | Preview runs only after trust | PASS | W | Sim: K07 |
| 18.3 | Reset to authored defaults | PASS | W | Sim: K07 shows Reset state |
| 18.4 | Make Interactive | EXCLUDED-NIGHTLY | W | Code |
| 18.5 | Pictures beside the file, links in the browser | EXCLUDED-NIGHTLY | F | Fix 5. Sim: K19 with `MARKIE_RS_NIGHTLY=1`, as on the Mac; J-5-1, J-5-2 |
| 18.6 | Files and policies | PASS | W | Code |
| 18.7 | IPC picture scope and open link | EXCLUDED-NIGHTLY | F | Fix 5 (open link). Sim: K19 |
| 18.8 | `markie:preview-theme` | PASS | W | Code |
| 18.9 | `markie:wd-link` | EXCLUDED-NIGHTLY | F | Fix 5. Sim: K19 |
| 18.10 | `markie-asset://` pictures | EXCLUDED-NIGHTLY | W | Sim: K19 shows `pic.png` beside the `.wd` |
| 18.11 | Isolation | PASS | W | Code; Sim K07 |
| 18.12 | Source limits | PASS | W | Code |
| 18.13 | Preview look | PASS | W | Sim: K07 light, portrait and landscape; J-6-1, J-6-2 |

### 19. Live Docs

| ID | Item | Mac | iPad | Evidence or reason |
|---|---|---|---|---|
| 19.1 | Projects, tree, tabs, revision checks | EXCLUDED-NIGHTLY | D | Live Docs needs a dev server child process; lane E hid it |
| 19.2 | `darkmown dev` and live site | EXCLUDED-NIGHTLY | D | As 19.1 |
| 19.3 | Files | EXCLUDED-NIGHTLY | D | As 19.1 |
| 19.4 | IPC projects | EXCLUDED-NIGHTLY | D | As 19.1 |
| 19.5 | IPC preview | EXCLUDED-NIGHTLY | D | As 19.1 |
| 19.6 | List file; Node via login shell | EXCLUDED-NIGHTLY | D | No shell on iPad |
| 19.7 | Embedded web view for the dev server | EXCLUDED-NIGHTLY | D | As 19.1 |

### 23. Export, print and converted copies

| ID | Item | Mac | iPad | Evidence or reason |
|---|---|---|---|---|
| 23.1 | Export PDF dark or light | PASS | W | Sim: K11 opens the Files save sheet |
| 23.2 | Print | PASS | W | Lane E print sheet |
| 23.3 | Standalone HTML | PASS | W | Sim: K10 |
| 23.4 | Converted copy | PASS | W | Sim: K18 "Export as Word (.docx)", run from the command palette with the on-screen Return (lane I), opens the save sheet; J-8-2 |
| 23.5 | Tables as tab rows in RTF and ODT | PASS | W | Code |
| 23.6 | Word's own PDF and print path | PASS | W | Sim: K02, K03 (fix 2 made its question answerable) |
| 23.7 | Files | PASS | W | Code |
| 23.8 | IPC export | PASS | W | Code |
| 23.9 | Menu events | PASS | W | Lane A |
| 23.10 | Shared sanitize schema | PASS | W | Code |
| 23.11 | PDF and print through native layout | PASS | W | Code |
| 23.S1 | HTML in the on-screen style | PASS | W | Code |
| 23.S2 | PDF and print in the style | PASS | W | Code |

## How it was checked

- Mac: `cargo build -p markie-app` and `cargo test -p markie-core -p markie-app` on the Mac host pass (400 and 242 tests). Every lane J change is behind `cfg(target_os = "ios")` or in the iOS-only `gpui-pre-ios` crate.
- iOS: `cargo check` for `aarch64-apple-ios-sim`, then `scripts/ios-sim.sh run` on "Markie iPad J".
- UI tests: `scripts/ios-uitest-safe-save.sh` (SafeSaveJTests J0 to J2) and `scripts/ios-uitest-audit.sh` (AuditJTests K01 to K19). Each test passes alone. In the last full runs, 18 of 19 K tests and 2 of 3 J tests passed; K16 and J2 landed on the black-window launch described in the gaps.
- Every lane's suite in one run (`scripts/ios-uitest-all.sh`, lane I's) on the rebased branch: 45 passed, 22 skipped (lane J's suites skip there unless their own scripts run them, as lane I's Cloud test does), 4 failed. All four (B4, G4, G5, I2) pass or skip as designed when rerun alone on the same build. Their one-run failures were order effects on a simulator that had run hundreds of launches; the black-window launch is one of them.
- Since lane L ([ENG-9511](https://gocircular.dev/s/g85j63t)): lane J's suites run in `scripts/ios-uitest-all.sh` too, seeded by the same scripts as their own (`ios-seed-audit.sh`, `ios-seed-safe-save.sh`), and the black-window launch is fixed. `ios-uitest-audit.sh` and `ios-uitest-safe-save.sh` still run them alone. Current counts and times are in `docs/rust-port/IPAD-SPIKE.md`, under "Testing".
- Screenshots: `docs/rust-port/ipad/J-*.png`.
