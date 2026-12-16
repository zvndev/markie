# iPad spike: Markie RS on GPUI's iOS backend

Written 2026-12-14, after a one-day spike on branch `t3/ipad-gpui-spike`. Estimates are agent wall-clock time, with agents working in parallel. Gates only Kirby can clear are named.

## Verdict: go, with caveats

The real Markie RS desktop app runs on an iPad simulator today. It builds, launches, opens a Markdown file from its sandbox, and renders it with the sidebar, rail and toolbar. Taps, scrolling, the on-screen keyboard, autocorrect and hardware-keyboard typing work. That took two dependency fixes and three small editor fixes.

Full desktop parity is about **3 to 4 weeks of agent time** this way. Rebuilding the same app in SwiftUI on the Rust core is about 5 to 7 weeks, and leaves two UIs to maintain forever.

The caveats:

1. We would own GPUI's iOS backend. It is young: about 3,600 lines, with no hardware key events, no menu bar, no file picker, no drag and drop and one window only. We vendor it, as we already vendor gpui-base, and fill those gaps.
2. The desktop UI is dense. Touch needs real work: bigger targets, no hover-only controls, long-press menus and iOS-style text selection.
3. GPUI exposes no accessibility tree on iOS. VoiceOver cannot read the app, and neither can UI tests.
4. Nothing has run on a real iPad or been through App Review yet. Both are Kirby gates.

## What was proven

| # | Item | Result |
|---|---|---|
| 1 | Build for `aarch64-apple-ios-sim` | Pass. The whole workspace builds. Two dependencies needed fixes |
| 2 | Launch on an iPad Pro 13-inch simulator, iOS 27.2 | Pass. Library, rail, toolbar and the open document all render |
| 3 | Interaction | Mostly pass after three small fixes. Arrow keys, shortcuts and iOS-style selection fail |
| 4 | Files | Sandbox: pass. Files app picker: fail, it is a stub. iCloud: feasible, not built |
| 5 | Mac-only inventory | 30 rows, below. None blocks the port |
| 6 | Touch fit | About 6 to 8 agent-days of UI work |

### 1. Build

The first `cargo check -p markie-app --target aarch64-apple-ios-sim` compiled GPUI, gpui-kit, gpui-pre-ios, wry, Typst and every Markie crate. Only two dependencies failed:

| Dependency | Why it failed | Fix in this branch |
|---|---|---|
| `trash` 5.4 | No iOS backend at all | New `markie_core::trash::delete`. It wraps `trash` on desktop and uses `NSFileManager trashItemAtURL` on iOS |
| `apple-native-keyring-store` 1.0 (through `keyring` 4) | On iOS it refuses to build without its `protected` feature | Enable `protected` for iOS in markie-cloud and markie-vault |

After those, `markie-app` compiled with one error, a type mismatch in the new trash wrapper. The existing `cfg(target_os = "macos")` sites (62 lines in 23 files) already have non-Mac fallbacks, built for the Windows plan. So they compile on iOS, as no-ops.

Other changes needed to run:

- `main.rs`: gpui-kit only builds an `Application` for desktop. On iOS the app now builds it from `gpui_ios::current_platform`.
- `markie-core/src/fonts/native.rs`: the Core Text font registration also runs on iOS. The calls are identical.
- `rust/ios/Info.plist`: an iPad-only bundle, `com.zvn.markie.rs.ipadspike`, with GPUI's scene delegate.
- `rust/scripts/ios-sim.sh`: builds, bundles, ad-hoc signs, installs and launches on a headless simulator.

The debug binary is 260 MB. A release build was not measured.

### 2. Launch

The simulator boots headless with `xcrun simctl boot`. Simulator.app never opened. Paths needed no change: `dirs` treats iOS like macOS, so data lands in the container's `Library/Application Support/Markie RS` and documents in `Documents/Markie`.

![Launch: the open document rendered](ipad-spike/01-launch.png)

![The library beside the open document](ipad-spike/02-library-and-document.png)

![Recent documents](ipad-spike/03-recent.png)

It worked out of the box:

- the SQLite registry, drafts and snapshots;
- the 26 bundled fonts;
- syntax-highlighted code;
- tables and quotes;
- dark mode, which follows the system live;
- rotation to landscape, which lays the window out again.

![Dark mode](ipad-spike/14-dark-mode.png)

![Landscape](ipad-spike/13-landscape.png)

Defects seen at launch:

- The title bar draws under the iOS status bar. Its buttons, Open and Export among them, cannot be tapped. GPUI reports the safe area; Markie's title bar ignores it.
- The single-instance socket fails: its path in the container is too long. That is harmless, because iOS runs one copy anyway.

### 3. Interaction

The tests used real touches and keys from an XCUITest runner (`rust/ios/UITests`) and from idb. A plain SwiftUI text field in the test host was the control.

| Check | Result | Evidence |
|---|---|---|
| Tap buttons, rail and sidebar | Pass | 02, 03 |
| Scroll by dragging | Pass | 04 |
| Momentum after a fling | In GPUI's code; not visible in a screenshot | |
| Tap to place the caret | Pass | |
| On-screen keyboard appears | Failed, then pass after a fix | 06 |
| Typing on the on-screen keyboard | Pass | 06 |
| Autocorrect, auto-capitals, suggestion bar | Failed (all off), then pass after a fix | 06, 07 |
| Typing on a hardware keyboard | Pass | 08 |
| Return | Pass | |
| Backspace | Failed (it selected instead of deleting), then pass after a fix | 08 |
| Arrow keys and Escape | Fail. Nothing happens | 08 |
| Command shortcuts (Command-B) | Fail. Ignored | 09 |
| Double-tap selects a word | Pass, with a desktop highlight | 05 |
| Long press | Fail. It places the caret only: no word selection, loupe or menu | 10 |
| Drag to select | Fail. The drag scrolls | |
| Selection handles and the edit menu | Fail. None | |
| IME marked text (Japanese, Chinese) | Not measured: no input method could be driven headless. Both sides implement it | |
| Tooltips | Fail. A tap leaves the hover tooltip on screen | 02 |

![Autocorrect turned "thsi" into "this"](ipad-spike/06-autocorrect.png)

![The suggestion bar](ipad-spike/07-suggestions.png)

![Hardware keys: typing and Backspace work, arrow keys do not](ipad-spike/08-hardware-keys.png)

![Command-B ignored](ipad-spike/09-cmd-b-ignored.png)

![A long press only places the caret](ipad-spike/10-long-press.png)

The three editor fixes, all in `markie-editor/src/lib.rs` (`RichView`), with no effect on the Mac:

1. `text_length_utf16`. gpui_ios raises the keyboard only for an input handler that reports its text length. The Word view already did; the rich editor did not.
2. `text_input_configuration`. GPUI turns autocorrect, capitals and suggestions off unless the handler asks for them.
3. An empty replacement deletes the range. That is how iOS deletes. On the Mac, Backspace arrives as a key action instead.

Why keys fail: gpui_ios never sends key-down events to GPUI. It has no `pressesBegan` handler and no `UIKeyCommand`s. Text arrives through `UITextInput`, so typing works, but none of Markie's 183 key bindings can fire.

### 4. Files

| Need | Today | What it takes | Agent time |
|---|---|---|---|
| Open a file from the app's sandbox | Pass (01) | Nothing | 0 |
| Library paths across installs | Fail. iOS moves the app container on reinstall and update, and Markie stores absolute paths. Every earlier entry showed "Missing on disk" (11) | Store paths relative to the container. Store a bookmark for files outside it | 1 day |
| Files app picker | Fail. gpui_ios's `prompt_for_paths` and `prompt_for_new_path` return "not yet implemented". "Open file" does nothing | `UIDocumentPickerViewController` for open and export in the vendored gpui_ios | 2 days |
| Files outside the sandbox (security-scoped) | Not built | `startAccessingSecurityScopedResource` around reads and saves, and bookmark data saved in the registry, so Recent reopens them | 1 day |
| Markie's own folder in the Files app | Configured, not checked in Files | `UIFileSharingEnabled` and `LSSupportsOpeningDocumentsInPlace` are already in the spike's Info.plist | 0 |
| iCloud Drive | Not built | Through the picker it works like any security-scoped file. A "Markie" folder in iCloud Drive needs the iCloud Documents entitlement, `NSUbiquitousContainers`, and file coordination (`NSFileCoordinator`) around saves. Kirby creates the iCloud container | 2 to 3 days |

![After reinstalling, old library entries point at the old container](ipad-spike/11-recent-missing-after-reinstall.png)

### 5. Mac-only inventory

| Mac piece | Where | On iOS today | iOS replacement | Agent time |
|---|---|---|---|---|
| Print | markie-app `workspace/export.rs` (NSPrintOperation, PDFKit) | "Printing is not available" | `UIPrintInteractionController` with the PDF markie-export already makes | 0.5 day |
| PDF export | markie-export (Typst, plain Rust) | Builds | Save through the Files picker | 0 |
| Spell check | markie-editor `spell.rs` (NSSpellChecker) | No misspellings found | `UITextChecker` | 0.5 day |
| Touch ID for the vault | markie-vault `device.rs`, markie-app `workspace/vault.rs` | Password only | The same `LAContext` API (Face ID), plus `NSFaceIDUsageDescription` | 0.5 day |
| Keychain | markie-cloud, markie-vault and markie-google `tokens.rs` (keyring v1) | keyring v1 has no iOS store, so every read and write fails | keyring-core with the `protected` store, plus a keychain access group | 0.5 day |
| Secret clipboard | markie-vault `clipboard.rs` (concealed pasteboard type) | Vault copies go nowhere | `UIPasteboard` with `localOnly` and an expiry | 0.25 day |
| Clipboard | GPUI platform | Plain text works | Rich text and images in gpui_ios | 0.5 day |
| Fonts | markie-core `fonts/native.rs` (Core Text) | Works: fixed in this spike | Done | 0 |
| Self-update | markie-update, markie-app `updates.rs` | Off: it is nightly-only | Remove. The App Store updates the app | 0.25 day |
| URL scheme `markie-rs://` | markie-app `open_urls.rs` | No-op | `CFBundleURLTypes`. gpui_ios already passes scene URLs to `on_open_urls` | 0.25 day |
| Default apps and file types | markie-app `default_apps.rs` (LaunchServices) | Returns nothing | `CFBundleDocumentTypes` and type declarations. iOS has no "make default"; hide the setting | 0.25 day |
| Menu bar | markie-app `menus.rs` | gpui_ios `set_menus` is a no-op | `UIMenuBuilder` and `UIKeyCommand` in gpui_ios. iPadOS 26 and later shows a real menu bar | 2 days |
| Keyboard shortcuts | 183 bindings | No key reaches GPUI | `pressesBegan` and `pressesEnded` in gpui_ios, turned into GPUI key events | 1.5 days |
| Multiple windows | GPUI windows | One scene only | A scene per GPUI window, `UIApplicationSupportsMultipleScenes`, Stage Manager sizes | 2 to 3 days |
| Drag and drop | 5 file-drop sites, 9 drag sites | Nothing delivered | `UIDropInteraction` and `UIDragInteraction` in gpui_ios | 1.5 days |
| Darkmown web view | markie-web (wry) | Renders in a WKWebView, but covers the whole window (12) | Give the WKWebView the island's frame on iOS | 1 day |
| Live Docs runner | markie-web `live_docs/runner.rs` (shell, node) | iOS apps cannot start processes | Drop on iPad | 0 |
| Cloud sign-in | markie-cloud, markie-app `workspace/account.rs` | Opens an in-app Safari sheet; the return link needs the URL scheme | `ASWebAuthenticationSession` | 0.5 day |
| Google Docs import | markie-google | Not tried | `ASWebAuthenticationSession`, then the same token flow | 0.5 day |
| Crash reports, Rust panics | markie-app `logs.rs`, `reports.rs` | Plain Rust: should work | Keep | 0 |
| Crash reports, native | markie-app `reports.rs` (DiagnosticReports) | Off | MetricKit crash diagnostics | 1 day |
| Hang watchdog | markie-app `watchdog.rs` (`/usr/bin/sample`) | Off: no processes | MetricKit hang diagnostics | 0.5 day |
| Legacy .doc reader | markie-app `doc_worker.rs` (child process) | Fails: no processes | Run on a thread with the same limits | 0.5 day |
| Reveal in Finder | markie-app `logs.rs`, `menus.rs`, `skills.rs` | No Finder | The share sheet | 0.5 day |
| About panel | markie-app `workspace/shortcuts.rs` | No-op | A small About page | 0.25 day |
| Agent consent sheet | markie-app `workspace/agents.rs` (NSAlert) | GPUI's in-window prompt, already built for Windows | Keep | 0 |
| Local MCP bridge | markie-agent | No local agents on iPad | Drop on iPad. Cloud agents still work | 0 |
| Trash | markie-app `file_ops.rs`, `skills.rs` | Works: fixed in this spike | Done | 0 |
| Accessibility | GPUI | None on iOS | An accessibility tree from GPUI to UIKit. The Mac has the same gap | Not sized |
| Signing | scripts | Ad-hoc, simulator only | App Store signing and provisioning | Kirby gates |

![Darkmown renders in a WKWebView, but covers Markie's window](ipad-spike/12-darkmown-webview.png)

### 6. Touch fit

The desktop UI works by touch today, but it is built for a pointer. Counted in the Rust sources:

| Pattern | Sites | Work on iPad |
|---|---|---|
| Click handlers | 511 | Most are fine. The toolbar and title bar buttons are about 22 to 28 points, under Apple's 44-point minimum |
| Small fixed sizes (10 to 23 px) and small buttons | 177 | Grow hit areas on touch, without changing the look on the Mac |
| Hover styles and handlers | 232 | Audit for controls that only appear on hover, such as row actions. Show them always on touch |
| Tooltips | 58 | Turn off on touch, as gpui-base already does for its own tooltips |
| Right-click menus | 7 | Long press. gpui-component's context menu already handles it; Markie's own handlers do not |
| Key bindings | 183 | Work once gpui_ios sends keys, then appear in the menu bar and the Command-hold overlay |
| Text selection | 2 editors and the Source view | iOS selection: long press selects a word, drag handles, and the edit menu |

Agent time: about 6 to 8 agent-days, which is 3 to 4 days with two agents.

Status (lane F, ENG-9433). `markie-editor/src/touch.rs` holds the helpers. Each one is a no-op on the Mac:

- `touch_target()` grows a control's hit area to 44 points without changing how it is drawn. A tap inside a control stays with it. A tap beside two controls goes to the nearer one. It is on the title bar, toolbars, format rail, library rows and tabs, cards, settings, switches and dialog buttons.
- Hover-only controls (row and card ⋯, the select circle, stars, kebabs, the CSV sort arrow) always show on iOS. Hover labels on the rail are off.
- `pointer_tooltip()` replaces `.tooltip()`. Tooltips are off on iOS.
- `on_secondary_press()` adds a long press to Markie's own right-click menus: library rows, cards, project rows, the projects background, browse rows and skills. A file row that can be dragged out gets its long press from the drag lift in gpui_ios (see `rust/vendor/README.md`).
- The 7-point panel resize edge takes a finger drag 24 points wide.

Still pointer-only: the editor's right-click (lane G owns it), the image resize corners, CSV column resize, and moving files between folders by drag inside the app. Rows keep their drawn height, and a hit area is clipped by a parent that clips its content. `rust/ios/UITests/Tests/IpadFTouchFitTests.swift` walks it, with screenshots in `docs/rust-port/ipad/F-*.png`.

## Plan to full desktop parity on iPad

| Phase | Work | Agents | Wall clock |
|---|---|---|---|
| 0. Spike | This branch | 1 | Done |
| 1. Backend | Vendor gpui-pre-ios under `rust/vendor` like gpui-base. Add hardware keys, the menu bar, the document picker, the safe area, rich clipboard, drag and drop, multiple scenes and iOS text selection | 3 | 4 to 5 days |
| 2. App | Container-relative paths and bookmarks, then every inventory row above: print, spell check, Face ID, Keychain, sign-in, MetricKit, .doc reader, the web view frame, iCloud Drive | 2 | 4 to 5 days, alongside phase 1 |
| 3. Touch fit | Targets, hover, tooltips, long-press menus, selection polish | 2 | 3 to 4 days, after phase 1's selection work |
| 4. Parity audit | Run the five parity audits from PARITY.md on the simulator, and fix what they find | 3 | 3 to 4 days |
| 5. Device and store | A proper Xcode wrapper with icons and entitlements, a release build, then TestFlight | 1 | 1 to 2 days, plus Kirby's gates |

Total: 11 to 15 working days of wall clock on this plan. Budget 3 to 4 weeks, because gpui_ios is young and a real iPad will find more.

Gates only Kirby can clear:

1. An App ID, and its capabilities: iCloud Documents, keychain sharing, associated domains if sign-in returns over HTTPS.
2. An iCloud container for the Markie folder in iCloud Drive.
3. A real iPad session: typing feel, Pencil, a hardware keyboard, Stage Manager, Face ID.
4. The App Store Connect record, TestFlight testers, and the first upload.
5. App Review. The risk: a custom-drawn UI with no VoiceOver support.
6. The product call: does the iPad build replace Markie Docs (Capacitor) on iPad, or ship as a separate app?

## The alternative: SwiftUI on the Rust core

The same parity in SwiftUI, measured against what exists today:

| Work | Why | Agent time |
|---|---|---|
| A Swift bridge (UniFFI) over the core crates | markie-core, markie-rich, markie-office, markie-cloud, markie-vault, markie-export and markie-google are UI-free, but much of the app's logic lives in markie-app next to its views. It must be moved out first | 6 to 9 days |
| The rich editor | markie-editor is 12,000 lines: a custom GPUI text engine over the TipTap and Yjs model, byte-exact Markdown. SwiftUI has no equivalent. It means a TextKit 2 editor written from scratch | 10 to 15 days |
| The Word page view | markie-office-view: paginated pages, about 6,000 lines | 7 to 10 days |
| The Source editor and the CSV table | Syntax highlighting, tree-sitter, a grid editor | 5 to 7 days |
| Every other screen | markie-app holds about 59,000 lines in files that use GPUI, including 71 workspace files: library, recent, projects, settings, Cloud, sharing, comments, collaboration, history, vault, agents, palette, export | 15 to 25 days |
| Parity audit and device and store | As in phases 4 and 5 | 5 to 6 days |

That is about 50 to 70 agent-days. Spread over 4 or 5 agents, the critical path still runs bridge, then rich editor, then audit: 21 to 30 working days. With integration margin, about 5 to 7 weeks of wall clock.

What drives the number:

- About 71,000 lines of view code, written once for GPUI, would be written again in Swift.
- Three custom editors are the long pole.
- After that, every Mac feature is built twice, in GPUI and in SwiftUI, and the two drift apart.

What SwiftUI buys in return: native text selection and IME for free, VoiceOver, standard controls, and a UI Apple's reviewers know. It is the lower-risk path for an App Store app. It is not the cheaper one.

## How to reproduce

```sh
cd rust
scripts/ios-sim.sh run ios/iPad-spike.md   # build, install on a headless iPad simulator, launch
scripts/ios-sim.sh shot out.png             # screenshot
scripts/ios-uitest.sh <out-dir>             # the XCUITest steps, one screenshot per step
```

`ios-uitest.sh` needs `xcodegen`. On Xcode 27, idb can only send touches and keys if it finds SimulatorKit, which moved to `Contents/SharedFrameworks`. The XCUITest runner needs nothing extra.

## Testing

The whole iPad UI suite runs with one command. It seeds every lane's files on the simulator, then runs every test class in one xcodebuild run.

```sh
cd rust
export MARKIE_SIM_DEVICE="Markie iPad X"   # a headless simulator of your own
scripts/ios-sim.sh run                     # build, create and boot the simulator if needed, install
scripts/ios-uitest-all.sh <out-dir>        # every lane's tests
```

The out dir gets `summary.txt`, with one line per test and the totals, beside `xcodebuild.log`, the screenshots and each lane's log. The script exits non-zero when a test fails or the export check finds no PDF in On My iPad. It sets the simulator to light appearance first, since LaunchLTests counts a launch as drawn by the screen's brightness.

Six tests skip by design:

- I2, the Cloud sign-in, unless `I_CLOUD`, `I_EMAIL` and `I_PASSWORD` name a scratch server and a made-up account on it. `ios-uitest-library-cloud.sh` says how to start one.
- Lane H's large-file perf test. Only `scripts/ios-perf-large.sh` runs it.
- Lane H's two manual probes, which run only with `H_PROBE` set.
- Lane O's Word fidelity shots, `WordFidelityOTests`. Only `scripts/ios-word-fidelity.sh` runs them, with its list of Word files.
- Lane M's Word view pixel shots, `testMWordPixels`. Only `scripts/ios-word-pixels.sh` runs them, with the Word file it names.

Each lane's own script still runs that lane's tests alone, seeded the same way:

| Script | Tests |
|---|---|
| `ios-uitest.sh <out-dir> [Class/test]` | The spike's steps, or any one test |
| `ios-uitest-files.sh` | Lane B, `LaneBFilesTests` |
| `ios-uitest-selection.sh` | Lane G, G1 to G9 |
| `ios-uitest-editors.sh` | Lane H, H1 to H7 and the editor walks; lane N's `testNTypeAfterOutsideChange` when named |
| `ios-uitest-library-cloud.sh` | Lane I, `IpadILibraryCloudTests` |
| `ios-uitest-audit.sh` | Lane J, `AuditJTests` |
| `ios-uitest-safe-save.sh` | Lane J, `SafeSaveJTests` |
| `MARKIE_UITEST_CLASS=IpadKKeyboardTests ios-uitest.sh <out-dir>` | Lane K, `IpadKKeyboardTests`; K17 needs `ios-uitest-selection.sh`'s files seeded first |
| `ios-perf-large.sh <out-dir> <fixture>...` | Lane H's perf test |
| `ios-word-fidelity.sh <list> <out-dir>` | Lane O, `WordFidelityOTests` |
| `ios-word-pixels.sh <out-dir> <fixture.docx>` | Lane M, `testMWordPixels` |

`L_LAUNCHES=<n>` makes LaunchLTests' L2 relaunch Markie n times instead of 4. Lane L ([ENG-9511](https://gocircular.dev/s/g85j63t)) ran it with 100.

### The black launch

Now and then a launch used to show a black window that never drew. It made different tests fail in each full run: B4, G4, G5, K13, K16 and J2 among them, each passing alone.

The cause was in `gpui-pre-ios`'s scene handling. When XCUITest or the system kills Markie, iPadOS reports the killed scene session discarded at the next launch, and connects that launch's scene under the same identifier. When the report arrived after the connect, gpui_ios matched it by identifier and closed the window that had just opened. Nothing was left to draw the scene. Lane L fixed it, with the rest of the scene rules, in `vendor/gpui-pre-ios/src/scene_support.rs` and `src/ios/application.rs`; `rust/vendor/README.md` lists each change.

`LaunchLTests` proves it. `GPUI_IOS_TEST_LATE_DISCARD` makes gpui_ios deliver that late discard on purpose, so the bad order happens every time. L1 launches with it once. L2 relaunches Markie over and over: odd launches follow a background kill (Home, then the kill, which leaves every scene session over) and get the late discard, even launches follow a plain kill, and every fifth launch opens a second window.

| Launches | Old rule | Fixed |
|---|---|---|
| Relaunches by `simctl` with the late discard forced | 10 of 10 black | 0 of 10 black |
| L2, 100 launches, the committed test | not run | 0 of 100 black |
| L2, 100 launches, an earlier version with plain kills only | not run | 0 of 100 black |

In the committed L2's 100 launches, every launch window opened in the scene on screen. 12 launches began with another window's session left over, which iPadOS kept and did not hand the launch. Each launch drew 5.7 s after it started on average, 9.6 s at most, on a Mac busy with other lanes' builds. With the old rule, the failures were rarer without the forced discard: about 4 in 80 launches in lane J's full runs, and 0 in a 30-launch XCUITest loop by lane L.

### Runs

Lane L's runs of `ios-uitest-all.sh`. The pass bar was two full runs in a row on a simulator just created, and one on a simulator with hundreds of launches behind it. "Stall waits" counts XCTest's 60-second waits described under "Idle stalls" below.

| Code | Simulator | Result | Time | Stall waits |
|---|---|---|---|---|
| Before merging the latest `rust/ipad` | "Markie iPad L2", just created | 83 passed, 0 failed, 4 skipped | 80 min | 39 |
| `31c1662a`, with `rust/ipad` at `85755b00` | "Markie iPad L7", just created | 85 passed, 0 failed, 6 skipped | 44 min | 0 |
| The same | "Markie iPad L7", straight after | 85 passed, 0 failed, 6 skipped | 94 min | 51, all in A1 |
| The same | "Markie iPad L", 431 XCUITest launches before | 85 passed, 0 failed, 6 skipped | 90 min | 47, all in HSourceKeys |
| `b697030f`, after the review fix and lane K's merge | "Markie iPad L8", just created | 102 passed, 0 failed, 6 skipped | 49 min | 0 |

Every run's L2 drew all its launches, with none black and none out of sight. The export check found a PDF in On My iPad each time.

Lane K's keyboard work (#218) and lane Q's Word floats (#219) merged into `rust/ipad` after the first four runs. They change keyboard, focus and Word view code, not scene sessions or launch. On that merge, `8628f10a`, H5, HSourceKeys and L1 passed on "Markie iPad L4" with no stall waits.

The review of #215 then found one more launch gap. iPadOS can restore a scene out of sight before the launch, and that scene stayed free until it came on screen, so the next new window could open in it, out of sight. `b697030f` fills such a scene right after the launch. The last run is on that commit, with lane K's 17 `IpadKKeyboardTests` in the suite for the first time. All 17 passed. Its K10 and K12 skip when XCUITest does not deliver their shortcut to the app; neither did here.

### Idle stalls

Now and then XCTest waits 60 seconds at every step of a test for app animations that never finish, and logs "App animations complete notification not received". The test still passes, but one stalled test can take 52 minutes. The stall ends when the next test relaunches Markie.

- In the stuck app, XCTest's count of running animations stays at 1 or 2, yet no UIView animation is alive. A UIKit animation reported its start and was freed without reporting its stop.
- The only animations left are the keyboard's own glass element in `UIRemoteKeyboardWindow`, which never report to XCTest.
- In the pass-bar runs, both stalls began with a key pressed within 3 seconds of a tap into the text, while the keyboard came up: ⌘2 in HSourceKeys, and typing in A1. Earlier runs had it after ⌥⌘G in H5, and lane K saw it after ⌥⌘T.
- It never happened with lldb attached, with a test alone, or in a scratch loop of HSourceKeys' opening run five times under heavy load.

It is still open. The animation is UIKit's, and no change in Markie has been shown to cause or avoid it.
