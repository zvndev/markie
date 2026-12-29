//! Plain text for an explicit Paste in either Markdown editor.

pub const NO_TEXT: &str = "Markie couldn't read text from the clipboard. Copy the text again and try Edit → Paste.";

pub fn read_text(cx: &gpui_kit::App) -> Option<String> {
    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
        return Some(text);
    }
    // The test platform has its own clipboard. Never read the Mac's instead.
    #[cfg(target_os = "macos")]
    if !cx.is_test() {
        return plain_text(&objc2_app_kit::NSPasteboard::generalPasteboard());
    }
    None
}

#[cfg(target_os = "macos")]
fn plain_text(board: &objc2_app_kit::NSPasteboard) -> Option<String> {
    use objc2_foundation::NSString;
    // Some writers provide a Markdown or generic text type instead of the
    // UTF-8 type GPUI requests. Never treat HTML, RTF or custom data as text.
    let types = board.types()?;
    ["public.utf8-plain-text", "public.plain-text", "net.daringfireball.markdown", "public.markdown", "text/markdown", "text/plain"]
        .into_iter()
        .map(NSString::from_str)
        .filter(|ty| types.containsObject(ty))
        .find_map(|ty| board.stringForType(&ty).map(|s| s.to_string()).filter(|s| !s.is_empty()))
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::plain_text;
    use objc2_app_kit::NSPasteboard;
    use objc2_foundation::NSString;

    #[test]
    fn text_from_a_private_pasteboard_never_treats_html_as_markdown() {
        let board = NSPasteboard::pasteboardWithUniqueName();
        let plain = "> First line\n>\n> Last line: café";
        for flavor in ["public.utf8-plain-text", "net.daringfireball.markdown", "public.markdown", "text/markdown", "public.plain-text", "text/plain"] {
            board.clearContents();
            assert!(board.setString_forType(&NSString::from_str("<b>formatted</b>"), &NSString::from_str("public.html")));
            assert_eq!(plain_text(&board), None);
            assert!(board.setString_forType(&NSString::from_str(plain), &NSString::from_str(flavor)));
            assert_eq!(plain_text(&board).as_deref(), Some(plain), "{flavor}");
        }
        board.clearContents();
        assert_eq!(plain_text(&board), None);
    }
}
