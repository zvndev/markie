# Patched dependencies

Crates here replace their crates.io release through `[patch.crates-io]` in `rust/Cargo.toml`. Each is the published source with the tests and benches folders left out, plus the patch below. Keep each at the version gpui-kit pins (`=0.10.0` today). When gpui-kit moves to a new version, take the new release, apply the patch again or drop it if upstream has an equivalent, then remove the old copy.

## gpui-base 0.10.0

One change, in `src/input/editor/display_map/text_wrapper.rs` (`TextWrapper::update_lines`, marked "Markie patch"):

- Without soft wrap, the rows of a changed range are found in one pass over the rope's chunks with `memchr`, instead of one `slice_line` (a rope seek) per row. Markie opens files of 1 MB and more without soft wrap. At 100 MB (1.6 million lines) the old loop cost about one second on the first frame.
- The rows are the same as before. The test `unwrapped_rows_match_the_per_row_loop` checks them against the per-row loop, for line endings, empty lines, multibyte text, a text over many rope chunks, and edits.
- `memchr` is added to its dependencies. It was already in the lock file.

Run its test with `cargo test --manifest-path vendor/gpui-base/Cargo.toml --lib unwrapped_rows`.

## gpui-pre-ios 0.3.12

GPUI's iOS backend (`gpui_ios`), pinned by markie-app at `=0.3.12`. It is vendored because the iPad app needs pieces upstream lacks: hardware key events, the menu bar, the Files picker, drag and drop, more than one window and iOS text selection. The plan is in `docs/rust-port/IPAD-SPIKE.md`.

Unlike gpui-base, this copy is ours to change. Mark each change with a "Markie patch" comment and list it here.

Left out of the published source: the `examples` and `tests` folders, their `[[example]]` and `[[test]]` tables, and the `staticlib` crate type, which only the upstream example app used.

Changes so far:

- iPad system services (lane E): `src/ios/system.rs` adds `key_window`, `top_view_controller`, `anchor_rect`, `share_paths` (a share sheet anchored as a popover) and `deliver_open_urls` (hands a `markie-rs://` callback URL to the app's open-URLs handler). `src/ios.rs` declares and re-exports it. In `src/ios/platform.rs`, `reveal_path` and `open_with_system` open the share sheet, since iOS has no Finder.

Check it with `cargo check -p markie-app --target aarch64-apple-ios-sim`.
