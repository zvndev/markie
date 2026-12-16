//! iPad replacements for the Mac-only system pieces (docs/rust-port/IPAD-SPIKE.md,
//! section 5): the print sheet, the web sign-in sheet and MetricKit's crash and
//! hang reports. The share sheet that stands in for Reveal in Finder lives in
//! the vendored gpui_ios (`gpui_ios::ios::share_paths`), because GPUI's
//! `reveal_path` reaches it from every call site.
pub mod keyboard;
pub mod metrics;
pub mod print;
pub mod probe;
pub mod web_auth;
