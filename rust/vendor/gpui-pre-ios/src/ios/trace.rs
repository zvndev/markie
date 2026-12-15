//! Markie patch: an opt-in trace for iPad debugging on a headless simulator.
//!
//! Markie installs no logger on iOS, so `log` output goes nowhere. With
//! `MARKIE_IOS_TRACE` set in the app's environment (an XCUITest sets it with
//! `launchEnvironment`), lines are appended to `gpui-ios-trace.log` in the
//! app's temporary folder, where `xcrun simctl get_app_container` finds them.
//! Without it, nothing is written and the cost is one cached check.

use std::io::Write;
use std::sync::OnceLock;

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MARKIE_IOS_TRACE").is_some())
}

pub(crate) fn write(line: std::fmt::Arguments<'_>) {
    let path = std::env::temp_dir().join("gpui-ios-trace.log");
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{line}");
    }
}

/// `trace!("format", args)`: one line in the trace, when it is on.
macro_rules! trace {
    ($($arg:tt)*) => {
        if $crate::ios::trace::enabled() {
            $crate::ios::trace::write(format_args!($($arg)*));
        }
    };
}
pub(crate) use trace;
