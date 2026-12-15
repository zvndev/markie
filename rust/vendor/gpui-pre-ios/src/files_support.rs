//! Markie patch: platform-neutral helpers for the iOS Files picker, drops and
//! clipboard. They hold no UIKit code, so `cargo test` runs them on the Mac.

#![cfg_attr(not(target_os = "ios"), allow(dead_code))]

/// The last path component of a name a caller or another app suggested, safe
/// to create inside a folder of ours. Never empty, never `.` or `..`.
pub(crate) fn safe_file_name(suggested: Option<&str>, fallback: &str) -> String {
    let name = suggested
        .map(|name| name.rsplit(['/', '\\']).next().unwrap_or(name).trim())
        .filter(|name| !name.is_empty() && *name != "." && *name != "..")
        .unwrap_or(fallback);
    name.replace('\0', "")
}

/// The file name for a dropped item: the name the source suggested, with the
/// extension of its content type when the name lacks one.
pub(crate) fn dropped_file_name(
    suggested: Option<&str>,
    extension: Option<&str>,
    index: usize,
) -> String {
    let fallback = format!("Dropped item {}", index + 1);
    let name = safe_file_name(suggested, &fallback);
    match extension.filter(|ext| !ext.is_empty()) {
        Some(ext)
            if !name
                .to_ascii_lowercase()
                .ends_with(&format!(".{}", ext.to_ascii_lowercase())) =>
        {
            format!("{name}.{ext}")
        }
        _ => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggested_names_stay_inside_the_folder() {
        assert_eq!(
            safe_file_name(Some("document.pdf"), "Untitled"),
            "document.pdf"
        );
        assert_eq!(
            safe_file_name(Some("../../etc/passwd"), "Untitled"),
            "passwd"
        );
        assert_eq!(safe_file_name(Some("a\\b.md"), "Untitled"), "b.md");
        assert_eq!(safe_file_name(Some(".."), "Untitled"), "Untitled");
        assert_eq!(safe_file_name(Some("  "), "Untitled"), "Untitled");
        assert_eq!(safe_file_name(None, "Untitled"), "Untitled");
    }

    #[test]
    fn dropped_names_get_their_type_extension_once() {
        assert_eq!(dropped_file_name(Some("Notes"), Some("md"), 0), "Notes.md");
        assert_eq!(
            dropped_file_name(Some("Notes.MD"), Some("md"), 0),
            "Notes.MD"
        );
        assert_eq!(
            dropped_file_name(None, Some("png"), 2),
            "Dropped item 3.png"
        );
        assert_eq!(dropped_file_name(Some("x/../photo"), None, 0), "photo");
    }
}
