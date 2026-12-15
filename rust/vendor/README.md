# Patched dependencies

Crates here replace their crates.io release through `[patch.crates-io]` in `rust/Cargo.toml`. Each is the published source with the tests and benches folders left out, plus the patch below. Keep each at the version gpui-kit pins (`=0.10.0` today). When gpui-kit moves to a new version, take the new release, apply the patch again or drop it if upstream has an equivalent, then remove the old copy.

## gpui-base 0.10.0

Two changes. The first is in `src/input/editor/display_map/text_wrapper.rs` (`TextWrapper::update_lines`, marked "Markie patch"):

- Without soft wrap, the rows of a changed range are found in one pass over the rope's chunks with `memchr`, instead of one `slice_line` (a rope seek) per row. Markie opens files of 1 MB and more without soft wrap. At 100 MB (1.6 million lines) the old loop cost about one second on the first frame.
- The rows are the same as before. The test `unwrapped_rows_match_the_per_row_loop` checks them against the per-row loop, for line endings, empty lines, multibyte text, a text over many rope chunks, and edits.
- `memchr` is added to its dependencies. It was already in the lock file.

Run its test with `cargo test --manifest-path vendor/gpui-base/Cargo.toml --lib unwrapped_rows`.

A second change, for iOS text selection (lane C, ENG-9430), marked "Markie patch" in `src/input/base/state.rs` and `src/input/base/element.rs`. Nothing changes on the Mac:

- `InputBaseState` reports `text_length_utf16` (gpui_ios raises the keyboard only for a handler that does) and `selection_bounds_for_range`, one rectangle per visual line from `TextElement::layout_range_corners`, which is now `pub(super)`.
- On iOS only: the input no longer claims a long press, a double tap no longer opens gpui-base's own handles and menu, and the active selection is not painted. UIKit's text interaction does all three.

## gpui-pre-ios 0.3.12

GPUI's iOS backend (`gpui_ios`), pinned by markie-app at `=0.3.12`. It is vendored because the iPad app needs pieces upstream lacks: hardware key events, the menu bar, the Files picker, drag and drop, more than one window and iOS text selection. The plan is in `docs/rust-port/IPAD-SPIKE.md`.

Unlike gpui-base, this copy is ours to change. Mark each change with a "Markie patch" comment and list it here.

Left out of the published source: the `examples` and `tests` folders, their `[[example]]` and `[[test]]` tables, and the `staticlib` crate type, which only the upstream example app used.

Changes so far:

- Files picker (lane B, ENG-9429). `src/ios/picker.rs` and `src/ios/security_scope.rs` implement `prompt_for_paths` with `UIDocumentPickerViewController` opening files and folders in place, and keep security-scoped access for the session. `prompt_for_new_path` writes a placeholder in temp, exports it to Files by move, and returns the destination with security-scoped access held. `src/files_support.rs` keeps suggested and dropped file names inside their folder.
- Drag and drop (lane B). `src/ios/drag_drop.rs` adds a `UIDropInteraction` on the window's view. It delivers GPUI's `FileDropEvent`s, opening files in place where the source allows and copying them into temp otherwise. A `UIDragInteraction` offers selected text, and files GPUI hands over through `start_external_drag`. `src/ios/window.rs` installs both and implements `can_start_external_drag` and `start_external_drag`. `src/ios/test_drag_source.rs` adds a drag source the UI tests use, only when `GPUI_IOS_TEST_DRAG_SOURCE` is set.
- Rich clipboard (lane B). `src/ios/clipboard.rs` reads and writes plain text, GPUI's text hash and metadata, HTML and RTF as plain text, images in every GPUI format, and file URLs as `ExternalPaths`, matching GPUI's Mac pasteboard types. `src/ios/platform.rs` routes the clipboard calls there.
- Paste (lane B). `src/ios/text_input.rs` answers `paste:` and `canPerformAction:withSender:`. iOS hands pasteboard data only to a paste the user starts, so the keyboard's Paste button, the edit menu and Command-V read the pasteboard there and pass the whole item to the input handler's `paste`.
- `Cargo.toml` adds the objc2 features these need, `objc2-uniform-type-identifiers`, `smallvec`, and uuid's `v4` feature.
- iPad system services (lane E): `src/ios/system.rs` adds `key_window`, `top_view_controller`, `anchor_rect`, `share_paths` (a share sheet anchored as a popover) and `deliver_open_urls` (hands a `markie-rs://` callback URL to the app's open-URLs handler). `src/ios.rs` declares and re-exports it. In `src/ios/platform.rs`, `reveal_path` and `open_with_system` open the share sheet, since iOS has no Finder.
- iOS text selection (lane C, ENG-9430). New `src/ios/text_selection.rs`, with hooks in `window.rs`, `text_input.rs`, `ios.rs` and the `objc2-ui-kit` features in `Cargo.toml`:
  - A `UITextInteraction` in editable mode on the Metal view, with the hidden `TextInputView` as its `UITextInput`. UIKit draws the loupe, the handles, the highlight and the edit menu from the input handler's geometry.
  - `gestureRecognizerShouldBegin:` routes each recognizer to its own rule. The back gesture keeps its rule; the trackpad scroll recognizer always begins (the back gesture's rule used to refuse it); UIKit's text gestures begin only inside the focused input's element. A single tap goes to UIKit only on the selection or the caret, so other taps still place the caret, follow links and press buttons in GPUI. A drag that is not a long press or a handle drag still scrolls.
  - A long press or double tap in a paragraph other than the focused one first sends GPUI a tap there. Markie's rich editor and Word view expose only the focused paragraph to the input system.
  - UIKit's editable long press is a loupe that only moves the caret. A press that ends where it started selects the word under the caret and shows the edit menu, from a `UIEditMenuInteraction` on `TextInputView`. A tap on the caret shows the same menu, with Paste.
  - A touch that starts on the selection, a handle knob or the caret is UIKit's: GPUI does not see it, so a handle drag never scrolls the text under it. Touches whose view is one of UIKit's handle or loupe views are skipped too. The other touches still reach GPUI.
  - The edit menu: `canPerformAction:withSender:`, `cut:`, `copy:`, `paste:` and `selectAll:` on `TextInputView`, and the same on the Metal view, which `UITextInteraction` asks for its own menu. Each command is sent to GPUI as the keystroke the focused view binds it to (Command first, then Control for gpui-base), so each editor's own action runs. UIKit then hears that the text and selection changed.
  - The `UITextInput` methods take their position and range arguments as optional. UIKit passes nil to some of them, which used to panic.
  - `insertionPointColor` is clear: GPUI draws the caret.

Check it with `cargo check -p markie-app --target aarch64-apple-ios-sim`.
