//! Markie patch: the general pasteboard with the entries GPUI uses on the Mac.
//!
//! GPUI's clipboard item holds strings (with optional metadata), images and
//! file paths. On the Mac a string is written as `public.utf8-plain-text`
//! plus `zed-text-hash` and `zed-metadata`, and an image under its content
//! type; this writes the same types to `UIPasteboard`, as one pasteboard item
//! holding every representation.
//!
//! Reading follows the Mac's order: file URLs, then text, then images. Two
//! iOS differences:
//! - Text copied as rich text only (HTML or RTF, with no plain text beside
//!   it) is read as its plain text, through `NSAttributedString`.
//! - An image is returned beside the text when both are on the pasteboard
//!   (Safari puts an image's address beside the image), so an editor can
//!   choose. Photos often copies HEIC or a bare `UIImage`; anything GPUI has
//!   no format for is converted to PNG.
//!
//! [`read_rich_text`] and [`write_rich_text`] give an app the HTML and RTF
//! themselves, which GPUI's clipboard item has no entry for.

use gpui::{ClipboardEntry, ClipboardItem, ClipboardString, ExternalPaths, Image, ImageFormat};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, msg_send};
use objc2_foundation::{NSArray, NSAttributedString, NSData, NSDictionary, NSString, NSURL};
use objc2_ui_kit::UIPasteboard;
use std::path::PathBuf;

const PLAIN_TEXT: &str = "public.utf8-plain-text";
const TEXT_HASH: &str = "zed-text-hash";
const METADATA: &str = "zed-metadata";
const HTML: &str = "public.html";
const RTF: &str = "public.rtf";
const FILE_URL: &str = "public.file-url";

/// GPUI's image formats, most likely pasted first, as GPUI orders them.
const IMAGE_FORMATS: [ImageFormat; 9] = [
    ImageFormat::Png,
    ImageFormat::Jpeg,
    ImageFormat::Webp,
    ImageFormat::Gif,
    ImageFormat::Svg,
    ImageFormat::Bmp,
    ImageFormat::Tiff,
    ImageFormat::Ico,
    ImageFormat::Pnm,
];

/// The content type GPUI's Mac pasteboard uses for each image format.
pub(super) fn image_type(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Png => "public.png",
        ImageFormat::Jpeg => "public.jpeg",
        ImageFormat::Webp => "org.webmproject.webp",
        ImageFormat::Gif => "com.compuserve.gif",
        ImageFormat::Svg => "public.svg-image",
        ImageFormat::Bmp => "com.microsoft.bmp",
        ImageFormat::Tiff => "public.tiff",
        ImageFormat::Ico => "com.microsoft.ico",
        ImageFormat::Pnm => "public.pbm",
    }
}

fn ns(s: &str) -> Retained<NSString> {
    NSString::from_str(s)
}

fn data(pasteboard: &UIPasteboard, kind: &str) -> Option<Vec<u8>> {
    pasteboard
        .dataForPasteboardType(&ns(kind))
        .map(|data| data.to_vec())
}

fn has(pasteboard: &UIPasteboard, kind: &str) -> bool {
    pasteboard.containsPasteboardTypes(&NSArray::from_retained_slice(&[ns(kind)]))
}

/// The plain text of rich text data, through `NSAttributedString`.
fn plain_text_of(bytes: &[u8], document_type: &str) -> Option<String> {
    let data = NSData::with_bytes(bytes);
    // NSDocumentTypeDocumentAttribute: NSHTMLTextDocumentType / NSRTFTextDocumentType.
    let key = ns("DocumentType");
    let value = ns(document_type);
    let options: Retained<NSDictionary<NSString, AnyObject>> =
        NSDictionary::from_retained_objects(&[&*key], &[Retained::into_super(Retained::into_super(value))]);
    let text: Option<Retained<NSAttributedString>> = unsafe {
        msg_send![
            NSAttributedString::alloc(),
            initWithData: &*data,
            options: &*options,
            documentAttributes: std::ptr::null_mut::<*mut AnyObject>(),
            error: std::ptr::null_mut::<*mut AnyObject>()
        ]
    };
    let text = text?.string().to_string();
    // HTML conversion leaves a trailing newline for the closing block.
    let text = text.trim_end_matches('\n').to_string();
    (!text.is_empty()).then_some(text)
}

fn read_string(pasteboard: &UIPasteboard) -> Option<ClipboardEntry> {
    let text = data(pasteboard, PLAIN_TEXT)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .or_else(|| unsafe { pasteboard.string() }.map(|s| s.to_string()))
        .or_else(|| data(pasteboard, HTML).and_then(|html| plain_text_of(&html, "NSHTML")))
        .or_else(|| data(pasteboard, RTF).and_then(|rtf| plain_text_of(&rtf, "NSRTF")))?;
    let metadata = data(pasteboard, TEXT_HASH).and_then(|hash| {
        let hash = u64::from_be_bytes(hash.as_slice().try_into().ok()?);
        if hash != ClipboardString::text_hash(&text) {
            return None;
        }
        String::from_utf8(data(pasteboard, METADATA)?).ok()
    });
    Some(ClipboardEntry::String(ClipboardString { text, metadata }))
}

fn read_image(pasteboard: &UIPasteboard) -> Option<ClipboardEntry> {
    for format in IMAGE_FORMATS {
        if let Some(bytes) = data(pasteboard, image_type(format)) {
            let id = gpui::hash(&bytes);
            return Some(ClipboardEntry::Image(Image { format, bytes, id }));
        }
    }
    // HEIC from Photos, or an image only UIKit can read: hand GPUI a PNG.
    if !unsafe { pasteboard.hasImages() } {
        return None;
    }
    let image = unsafe { pasteboard.image() }?;
    let bytes = image.png_representation()?.to_vec();
    let id = gpui::hash(&bytes);
    Some(ClipboardEntry::Image(Image {
        format: ImageFormat::Png,
        bytes,
        id,
    }))
}

fn read_paths(pasteboard: &UIPasteboard) -> Option<ExternalPaths> {
    if !has(pasteboard, FILE_URL) {
        return None;
    }
    let urls = unsafe { pasteboard.URLs() }?;
    let paths: Vec<PathBuf> = urls
        .iter()
        .filter(|url| url.isFileURL())
        .filter_map(|url: Retained<NSURL>| url.path().map(|p| PathBuf::from(p.to_string())))
        .collect();
    (!paths.is_empty()).then(|| ExternalPaths(paths.into()))
}

pub(super) fn read() -> Option<ClipboardItem> {
    let pasteboard = UIPasteboard::generalPasteboard();
    if let Some(paths) = read_paths(&pasteboard) {
        let mut entries = vec![ClipboardEntry::ExternalPaths(paths)];
        entries.extend(read_string(&pasteboard));
        return Some(ClipboardItem { entries });
    }
    let mut entries: Vec<ClipboardEntry> = read_string(&pasteboard).into_iter().collect();
    // Keep a lone string with metadata a single entry, as GPUI's
    // `ClipboardItem::metadata` expects.
    let has_metadata = matches!(
        entries.first(),
        Some(ClipboardEntry::String(ClipboardString { metadata: Some(_), .. }))
    );
    if !has_metadata {
        entries.extend(read_image(&pasteboard));
    }
    (!entries.is_empty()).then_some(ClipboardItem { entries })
}

/// One pasteboard item: content type to bytes.
type Representations = Vec<(String, Vec<u8>)>;

fn representations(item: &ClipboardItem) -> Representations {
    let mut reps = Representations::new();
    let mut text = String::new();
    let mut metadata = None;
    let mut any_string = false;
    for entry in item.entries() {
        match entry {
            ClipboardEntry::String(string) => {
                any_string = true;
                text.push_str(&string.text);
                if metadata.is_none() {
                    metadata = string.metadata.clone();
                }
            }
            ClipboardEntry::Image(image) => {
                let kind = image_type(image.format).to_string();
                if !reps.iter().any(|(k, _)| *k == kind) {
                    reps.push((kind, image.bytes.clone()));
                }
            }
            // As on the Mac, GPUI never writes file paths to the pasteboard.
            ClipboardEntry::ExternalPaths(_) => {}
        }
    }
    if any_string {
        if let Some(metadata) = metadata {
            reps.insert(0, (METADATA.into(), metadata.into_bytes()));
            reps.insert(
                0,
                (
                    TEXT_HASH.into(),
                    ClipboardString::text_hash(&text).to_be_bytes().to_vec(),
                ),
            );
        }
        reps.insert(0, (PLAIN_TEXT.into(), text.into_bytes()));
    }
    reps
}

fn set_item(pasteboard: &UIPasteboard, reps: Representations) {
    let keys: Vec<Retained<NSString>> = reps.iter().map(|(kind, _)| ns(kind)).collect();
    let values: Vec<Retained<AnyObject>> = reps
        .iter()
        .map(|(_, bytes)| Retained::into_super(Retained::into_super(NSData::with_bytes(bytes))))
        .collect();
    let key_refs: Vec<&NSString> = keys.iter().map(|k| &**k).collect();
    let item = NSDictionary::from_retained_objects(&key_refs, &values);
    let items = if reps.is_empty() {
        NSArray::new()
    } else {
        NSArray::from_retained_slice(&[item])
    };
    unsafe { pasteboard.setItems(&items) };
}

pub(super) fn write(item: ClipboardItem) {
    set_item(&UIPasteboard::generalPasteboard(), representations(&item));
}

/// Rich text on the general pasteboard, for apps that paste formatting.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RichText {
    /// The plain text, always present.
    pub plain: String,
    /// `public.html`, when the source offered it.
    pub html: Option<String>,
    /// `public.rtf`, when the source offered it.
    pub rtf: Option<Vec<u8>>,
}

/// Reads the pasteboard's text with its HTML and RTF representations.
pub fn read_rich_text() -> Option<RichText> {
    let pasteboard = UIPasteboard::generalPasteboard();
    let html = data(&pasteboard, HTML).map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    let rtf = data(&pasteboard, RTF);
    let Some(ClipboardEntry::String(plain)) = read_string(&pasteboard) else {
        return None;
    };
    Some(RichText {
        plain: plain.text,
        html,
        rtf,
    })
}

/// Writes text with HTML and RTF representations, so Notes, Mail and Pages
/// paste it with its formatting and plain text fields paste the text.
pub fn write_rich_text(rich: &RichText) {
    let mut reps: Representations = vec![(PLAIN_TEXT.into(), rich.plain.clone().into_bytes())];
    if let Some(html) = &rich.html {
        reps.push((HTML.into(), html.clone().into_bytes()));
    }
    if let Some(rtf) = &rich.rtf {
        reps.push((RTF.into(), rtf.clone()));
    }
    set_item(&UIPasteboard::generalPasteboard(), reps);
}
