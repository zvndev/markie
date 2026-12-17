//! Floating objects for the page view: text boxes, shapes, groups of them,
//! floating pictures and the fallback pictures of charts and SmartArt
//! (ECMA-376 Part 1, 20.1 DrawingML and 20.4 WordprocessingML Drawing;
//! MS-ODRAWXML for `wps`, `wpg` and `wp14`; VML for files from older Word).
//!
//! Display only. These are locked (locks.rs), and nothing here is written
//! back: they are saved as the bytes they arrived with. Like the rest
//! of the display readers, it is lenient where the editing readers are
//! strict, since a wrong guess costs a look, not a file. Linked pictures are
//! never fetched, and only embedded PNG and JPEG pictures are shown.
//!
//! Word writes most text boxes and shapes twice, in `mc:Choice` for itself
//! and in `mc:Fallback` (VML) for older readers. The choice is read when it
//! holds drawings this reader understands; otherwise the fallback is, which
//! is how a chart or SmartArt that carries a fallback picture is drawn.

use super::State;
use super::edit::{digits, docx_page_layout, is_word, word_child};
use super::media::{InternalImage, inspect_docx_bitmap};
use super::parts::{DOCX_R, DOCX_R_STRICT, ThemeResolver, docx_part, docx_part_source, docx_relationships_part, resolve_relative};
use crate::error::Result;
use crate::model::{
    Block, DrawnShape, FloatTop, FloatWrap, FloatingObject, ImageType, PageLayout, PathStep, ShapeColor, ShapeFill, ShapeLine, ShapePath, ShapeText, TextAnchor,
};
use crate::xml::{XmlElement, parse_xml, xml_attribute, xml_descendants};
use std::collections::HashMap;

const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
const VML: &str = "urn:schemas-microsoft-com:vml";
const OFFICE: &str = "urn:schemas-microsoft-com:office:office";
const WORD_VML: &str = "urn:schemas-microsoft-com:office:word";
const WPS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
const WPG: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup";
const WP14: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingDrawing";
const EMU_PER_POINT: f64 = 12700.0;
/// The largest offset or size a float is drawn with, in points: the
/// 25,400,000 EMU a drawing's extent may have. A damaged or hostile file's
/// larger values are held to it, so the view's arithmetic stays finite.
const MAX_POINTS: f64 = 25_400_000.0 / EMU_PER_POINT;
/// Pictures a document shows at most, and their pixels together.
const MAX_PICTURES: usize = 200;
const MAX_PIXELS: u64 = 64_000_000;
/// Floating objects a document draws at most, and shapes in one group.
const MAX_FLOATS: usize = 500;
const MAX_SHAPES: usize = 2000;

/// The namespaces of a Transitional or Strict file.
struct Ns {
    a: &'static str,
    wp: &'static str,
    pic: &'static str,
    r: &'static str,
}

fn namespaces(word: &str) -> Ns {
    if word.contains("purl.oclc.org") {
        Ns {
            a: "http://purl.oclc.org/ooxml/drawingml/main",
            wp: "http://purl.oclc.org/ooxml/drawingml/wordprocessingDrawing",
            pic: "http://purl.oclc.org/ooxml/drawingml/picture",
            r: DOCX_R_STRICT,
        }
    } else {
        Ns {
            a: "http://schemas.openxmlformats.org/drawingml/2006/main",
            wp: "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing",
            pic: "http://schemas.openxmlformats.org/drawingml/2006/picture",
            r: DOCX_R,
        }
    }
}

/// What the body's drawings show: every picture, for `RichDocument::images`
/// and their bytes, and the floating objects.
pub(crate) struct Drawings {
    pub images: Vec<InternalImage>,
    pub floats: Vec<FloatingObject>,
    /// Where the copies Word wrote for other readers lie (the `mc:Fallback`
    /// or `mc:Choice` not read). Their paragraphs are not shown.
    pub skipped: Vec<(usize, usize)>,
}

impl Drawings {
    pub(crate) fn skips(&self, start: usize) -> bool {
        self.skipped.iter().any(|(a, b)| start > *a && start < *b)
    }
}

/// Every drawing in the main part, read once. `editable` are the pictures
/// the editor can change, which keep the identities they are edited by.
pub(crate) fn read_drawings(state: &State, root: &XmlElement, theme: &ThemeResolver, editable: &[InternalImage]) -> Result<Drawings> {
    let reader = Reader::new(state, root, Some(theme), editable)?;
    Ok(reader.read(root))
}

/// The pictures alone, as `read_drawings` names them: for a picture's bytes.
pub(crate) fn display_pictures(state: &State, root: &XmlElement, editable: &[InternalImage]) -> Result<Vec<InternalImage>> {
    let reader = Reader::new(state, root, None, editable)?;
    Ok(reader.read(root).images)
}

/// The page the anchors are measured on: the document's (last) section.
#[derive(Clone, Copy)]
struct Page {
    width: f64,
    height: f64,
    left: f64,
    right: f64,
    top: f64,
    bottom: f64,
}

impl From<PageLayout> for Page {
    fn from(l: PageLayout) -> Self {
        Page { width: l.width_points, height: l.height_points, left: l.margin_left_points, right: l.margin_right_points, top: l.margin_top_points, bottom: l.margin_bottom_points }
    }
}

impl Page {
    /// A horizontal reference area: its left edge and width, in points from the page's left edge.
    fn horizontal(&self, from: &str) -> (f64, f64) {
        match from {
            "page" => (0.0, self.width),
            "leftMargin" | "insideMargin" | "left-margin-area" | "inner-margin-area" => (0.0, self.left),
            "rightMargin" | "outsideMargin" | "right-margin-area" | "outer-margin-area" => (self.width - self.right, self.right),
            // margin, column, character and VML's text and char: the text column.
            _ => (self.left, (self.width - self.left - self.right).max(0.0)),
        }
    }
    /// A vertical reference area on the page: its top edge and height.
    fn vertical(&self, from: &str) -> (f64, f64) {
        match from {
            "page" => (0.0, self.height),
            "topMargin" | "insideMargin" | "top-margin-area" | "inner-margin-area" => (0.0, self.top),
            "bottomMargin" | "outsideMargin" | "bottom-margin-area" | "outer-margin-area" => (self.height - self.bottom, self.bottom),
            _ => (self.top, (self.height - self.top - self.bottom).max(0.0)),
        }
    }
}

/// An affine map from a group's child coordinates (EMU) to the object's points.
#[derive(Clone, Copy, Debug)]
struct Map {
    sx: f64,
    sy: f64,
    tx: f64,
    ty: f64,
}

impl Map {
    fn rect(&self, x: f64, y: f64, cx: f64, cy: f64) -> [f64; 4] {
        [self.tx + x * self.sx, self.ty + y * self.sy, cx * self.sx, cy * self.sy]
    }
    /// A child group's own child space, placed at `off`/`ext` in this one.
    fn then(&self, off: (f64, f64), ext: (f64, f64), ch_off: (f64, f64), ch_ext: (f64, f64)) -> Map {
        let kx = if ch_ext.0 > 0.0 { ext.0 / ch_ext.0 } else { 1.0 };
        let ky = if ch_ext.1 > 0.0 { ext.1 / ch_ext.1 } else { 1.0 };
        Map { sx: self.sx * kx, sy: self.sy * ky, tx: self.tx + (off.0 - ch_off.0 * kx) * self.sx, ty: self.ty + (off.1 - ch_off.1 * ky) * self.sy }
    }
}

struct Reader<'a> {
    state: &'a State,
    ns: Ns,
    page: Page,
    theme: Option<&'a ThemeResolver>,
    editable: &'a [InternalImage],
    rels: Vec<XmlElement>,
    manifest: XmlElement,
    /// Every paragraph, innermost last for a given position.
    paragraphs: Vec<(usize, usize)>,
}

/// The pictures and floats found so far.
#[derive(Default)]
struct Found {
    images: Vec<InternalImage>,
    floats: Vec<FloatingObject>,
    skipped: Vec<(usize, usize)>,
    picture_ids: Vec<String>,
    float_ids: Vec<String>,
    pixels: u64,
    shapes: usize,
}

impl Found {
    fn unique(list: &mut Vec<String>, base: String) -> String {
        let mut identity = base.clone();
        let mut n = 2;
        while list.contains(&identity) {
            identity = format!("{base}~{n}");
            n += 1;
        }
        list.push(identity.clone());
        identity
    }
}

fn attr_f64(node: Option<&XmlElement>, name: &str) -> Option<f64> {
    node?.plain(name).and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite())
}

/// A float with every offset, size and point held to `MAX_POINTS`, and any
/// value that is not a number drawn as 0.
fn held(mut float: FloatingObject) -> FloatingObject {
    let at = |v: f64| if v.is_nan() { 0.0 } else { v.clamp(-MAX_POINTS, MAX_POINTS) };
    let size = |v: f64| at(v).max(0.0);
    float.left_points = at(float.left_points);
    float.top = match float.top {
        FloatTop::Page(v) => FloatTop::Page(at(v)),
        FloatTop::Paragraph(v) => FloatTop::Paragraph(at(v)),
    };
    (float.width_points, float.height_points) = (size(float.width_points), size(float.height_points));
    float.distance_points = float.distance_points.map(size);
    for shape in &mut float.shapes {
        (shape.left_points, shape.top_points) = (at(shape.left_points), at(shape.top_points));
        (shape.width_points, shape.height_points) = (size(shape.width_points), size(shape.height_points));
        if let Some(line) = &mut shape.line {
            line.width_points = size(line.width_points);
        }
        if let Some(text) = &mut shape.text {
            text.insets_points = text.insets_points.map(size);
        }
        for step in shape.paths.iter_mut().flat_map(|p| &mut p.steps) {
            match step {
                PathStep::Move(x, y) | PathStep::Line(x, y) => (*x, *y) = (at(*x), at(*y)),
                PathStep::Cubic(p) => *p = p.map(at),
                PathStep::Close => {}
            }
        }
    }
    float
}

fn child<'a>(node: Option<&'a XmlElement>, namespace: &str, name: &str) -> Option<&'a XmlElement> {
    node?.children.iter().find(|c| c.namespace == namespace && c.local_name == name)
}

fn on(value: Option<&str>, default: bool) -> bool {
    match value.map(|v| v.trim().to_ascii_lowercase()) {
        None => default,
        Some(v) => matches!(v.as_str(), "1" | "t" | "true" | "on"),
    }
}

impl<'a> Reader<'a> {
    fn new(state: &'a State, root: &XmlElement, theme: Option<&'a ThemeResolver>, editable: &'a [InternalImage]) -> Result<Self> {
        let rel_source = docx_part_source(state, &docx_relationships_part(&state.main_part))?;
        let rels = rel_source.map(|s| parse_xml(&s)).transpose()?.map(|r| r.children).unwrap_or_default();
        let manifest = parse_xml(&docx_part_source(state, "[Content_Types].xml")?.unwrap_or_default())?;
        let paragraphs = xml_descendants(root).into_iter().filter(|n| is_word(n, "p")).map(|n| (n.start, n.end)).collect();
        Ok(Reader { state, ns: namespaces(&root.namespace), page: docx_page_layout(root).into(), theme, editable, rels, manifest, paragraphs })
    }

    fn read(&self, root: &XmlElement) -> Drawings {
        let mut found = Found::default();
        let body = word_child(Some(root), "body");
        if let Some(body) = body {
            self.walk(body, &mut found);
        }
        Drawings { images: found.images, floats: found.floats, skipped: found.skipped }
    }

    /// The innermost paragraph around a position.
    fn paragraph_at(&self, start: usize) -> Option<String> {
        let (p, _) = self.paragraphs.iter().rfind(|(a, b)| *a < start && start < *b)?;
        self.state.identities.get(p).cloned()
    }

    /// Visit the drawings under `node` in document order, taking one branch
    /// of each `mc:AlternateContent`.
    fn walk(&self, node: &XmlElement, found: &mut Found) {
        for c in &node.children {
            if c.namespace == MC && c.local_name == "AlternateContent" {
                let branch = self.branch(c);
                for other in c.children.iter().filter(|o| branch.is_none_or(|b| b.start != o.start)) {
                    found.skipped.push((other.start, other.end));
                }
                if let Some(branch) = branch {
                    self.walk(branch, found);
                }
            } else if let Some(image) = self.editable.iter().find(|i| i.drawing_start == c.start && is_word(c, "drawing")) {
                found.picture_ids.push(image.id.clone());
                found.images.push(image.clone());
            } else if is_word(c, "drawing") {
                self.drawing(c, found);
                self.walk(c, found);
            } else if is_word(c, "pict") || is_word(c, "object") {
                self.vml(c, found);
                self.walk(c, found);
            } else {
                self.walk(c, found);
            }
        }
    }

    /// The branch of an `mc:AlternateContent` to read: the first choice whose
    /// drawings this reader understands, else the fallback.
    fn branch<'n>(&self, alternate: &'n XmlElement) -> Option<&'n XmlElement> {
        let choices: Vec<&XmlElement> = alternate.children.iter().filter(|c| c.namespace == MC && c.local_name == "Choice").collect();
        let fallback = alternate.children.iter().find(|c| c.namespace == MC && c.local_name == "Fallback");
        let readable = |branch: &XmlElement| {
            let datas: Vec<&XmlElement> = xml_descendants(branch).into_iter().filter(|n| n.namespace == self.ns.a && n.local_name == "graphicData").collect();
            datas.iter().all(|d| [self.ns.pic, WPS, WPG].contains(&d.plain("uri").unwrap_or("")))
        };
        let shows = |branch: &XmlElement| xml_descendants(branch).iter().any(|n| is_word(n, "drawing") || is_word(n, "pict"));
        if let Some(&choice) = choices.iter().find(|c| readable(c))
            && (shows(choice) || fallback.is_none_or(|f| !shows(f)))
        {
            return Some(choice);
        }
        fallback.filter(|f| shows(f)).or(choices.first().copied())
    }

    // ---- DrawingML ----

    fn drawing(&self, drawing: &XmlElement, found: &mut Found) {
        let ns = &self.ns;
        let Some(frame) = drawing.children.iter().find(|c| c.namespace == ns.wp && (c.local_name == "inline" || c.local_name == "anchor")) else { return };
        let Some(paragraph_id) = self.paragraph_at(drawing.start) else { return };
        let anchored = frame.local_name == "anchor";
        let graphic = child(Some(frame), ns.a, "graphic");
        let Some(data) = child(graphic, ns.a, "graphicData") else { return };
        let uri = data.plain("uri").unwrap_or("");
        // A line is drawn with no height or no width; nothing is drawn with neither.
        let emu = |v: Option<f64>| v.filter(|v| *v >= 0.0 && *v <= 25_400_000.0);
        let extent = child(Some(frame), ns.wp, "extent");
        let (Some(cx), Some(cy)) = (emu(attr_f64(extent, "cx")), emu(attr_f64(extent, "cy"))) else { return };
        if cx == 0.0 && cy == 0.0 {
            return;
        }
        let doc_pr = child(Some(frame), ns.wp, "docPr");
        let base = doc_pr.and_then(|d| d.plain("id")).filter(|i| digits(i)).unwrap_or("0").to_string();
        let alt = doc_pr.and_then(|d| d.plain("descr")).unwrap_or("").to_string();
        if uri == ns.pic && !anchored {
            // An inline picture: the view draws it in its paragraph.
            let (w, h) = (cx / EMU_PER_POINT, cy / EMU_PER_POINT);
            if let Some(pic) = child(Some(data), ns.pic, "pic") {
                self.picture(pic, &format!("view-{base}"), &paragraph_id, w, h, &alt, drawing.start, drawing.end, found);
            }
            return;
        }
        if ![ns.pic, WPS, WPG].contains(&uri) || found.floats.len() >= MAX_FLOATS {
            return;
        }
        let (mut width, mut height) = (cx / EMU_PER_POINT, cy / EMU_PER_POINT);
        if anchored {
            if let Some(w) = self.relative_size(frame, "sizeRelH", "pctWidth", true) {
                width = w;
            }
            if let Some(h) = self.relative_size(frame, "sizeRelV", "pctHeight", false) {
                height = h;
            }
        }
        let mut shapes = Vec::new();
        let full = Map { sx: 0.0, sy: 0.0, tx: 0.0, ty: 0.0 };
        if uri == ns.pic {
            if let Some(pic) = child(Some(data), ns.pic, "pic") {
                let id = self.picture(pic, &format!("view-{base}"), &paragraph_id, width, height, &alt, drawing.start, drawing.end, found);
                if let Some(id) = id {
                    let line = self.line(child(Some(pic), ns.pic, "spPr"), None);
                    shapes.push(DrawnShape { left_points: 0.0, top_points: 0.0, width_points: width, height_points: height, rectangle: true, paths: vec![], fill: None, line, picture_id: Some(id), text: None });
                }
            }
        } else if uri == WPS {
            if let Some(wsp) = child(Some(data), WPS, "wsp") {
                shapes.extend(self.shape(wsp, [0.0, 0.0, width, height], None));
            }
        } else if let Some(group) = child(Some(data), WPG, "wgp") {
            let props = child(Some(group), WPG, "grpSpPr");
            let xfrm = child(props, ns.a, "xfrm");
            let pair = |name: &str, a: &str, b: &str| {
                let node = child(xfrm, ns.a, name);
                (attr_f64(node, a).unwrap_or(0.0), attr_f64(node, b).unwrap_or(0.0))
            };
            let (ch_off, mut ch_ext) = (pair("chOff", "x", "y"), pair("chExt", "cx", "cy"));
            if ch_ext.0 <= 0.0 || ch_ext.1 <= 0.0 {
                ch_ext = pair("ext", "cx", "cy");
            }
            let map = if ch_ext.0 > 0.0 && ch_ext.1 > 0.0 {
                Map { sx: width / ch_ext.0, sy: height / ch_ext.1, tx: -ch_off.0 * width / ch_ext.0, ty: -ch_off.1 * height / ch_ext.1 }
            } else {
                Map { sx: 1.0 / EMU_PER_POINT, sy: 1.0 / EMU_PER_POINT, ..full }
            };
            let fill = self.fill(props, None);
            self.group(group, map, fill.as_ref(), &paragraph_id, &base, found, &mut shapes);
        }
        if shapes.is_empty() {
            return;
        }
        let distance = |name: &str| attr_f64(Some(frame), name).filter(|v| *v >= 0.0).unwrap_or(0.0) / EMU_PER_POINT;
        let (left_points, top) = if anchored { self.position(frame, width, height) } else { (self.page.left, FloatTop::Paragraph(0.0)) };
        let wrap = if anchored { self.wrap(frame) } else { FloatWrap::TopAndBottom };
        let id = Found::unique(&mut found.float_ids, format!("float-{base}"));
        found.floats.push(held(FloatingObject {
            id,
            paragraph_id,
            left_points,
            top,
            width_points: width,
            height_points: height,
            behind_text: anchored && on(frame.plain("behindDoc"), false),
            z_order: attr_f64(Some(frame), "relativeHeight").filter(|v| *v >= 0.0).unwrap_or(0.0) as u64,
            wrap,
            distance_points: [distance("distT"), distance("distR"), distance("distB"), distance("distL")],
            inline: !anchored,
            shapes,
        }));
    }

    /// `wp14:sizeRelH` or `sizeRelV`: a size as a share of the page or its margins.
    fn relative_size(&self, frame: &XmlElement, name: &str, value: &str, horizontal: bool) -> Option<f64> {
        let node = self.position_node(frame, WP14, name)?;
        let share = attr_text(child(Some(node), WP14, value)).and_then(|t| t.trim().parse::<f64>().ok()).filter(|v| *v > 0.0 && v.is_finite())? / 100_000.0;
        let from = node.plain("relativeFrom").unwrap_or("margin");
        let (_, size) = if horizontal { self.page.horizontal(from) } else { self.page.vertical(from) };
        Some(size * share)
    }

    /// A position or size child of an anchor, directly or in Word's own
    /// `mc:AlternateContent` (a `wp14` choice with a `wp` fallback).
    fn position_node<'n>(&self, frame: &'n XmlElement, namespace: &str, name: &str) -> Option<&'n XmlElement> {
        if let Some(direct) = child(Some(frame), namespace, name) {
            return Some(direct);
        }
        for alternate in frame.children.iter().filter(|c| c.namespace == MC && c.local_name == "AlternateContent") {
            for branch in &alternate.children {
                if let Some(found) = child(Some(branch), namespace, name) {
                    return Some(found);
                }
            }
        }
        None
    }

    fn position(&self, frame: &XmlElement, width: f64, height: f64) -> (f64, FloatTop) {
        let ns = &self.ns;
        if on(frame.plain("simplePos"), false) {
            let simple = child(Some(frame), ns.wp, "simplePos");
            let (x, y) = (attr_f64(simple, "x").unwrap_or(0.0) / EMU_PER_POINT, attr_f64(simple, "y").unwrap_or(0.0) / EMU_PER_POINT);
            return (x, FloatTop::Page(y));
        }
        let place = |node: Option<&XmlElement>, start: f64, size: f64, extent: f64| -> f64 {
            let Some(node) = node else { return start };
            if let Some(align) = attr_text(child(Some(node), ns.wp, "align")) {
                return match align.trim() {
                    "center" => start + (size - extent) / 2.0,
                    "right" | "bottom" | "outside" => start + size - extent,
                    _ => start,
                };
            }
            if let Some(share) = attr_text(child(Some(node), WP14, "pctPosHOffset").or(child(Some(node), WP14, "pctPosVOffset"))).and_then(|t| t.trim().parse::<f64>().ok()) {
                return start + size * share / 100_000.0;
            }
            let offset = attr_text(child(Some(node), ns.wp, "posOffset")).and_then(|t| t.trim().parse::<f64>().ok()).unwrap_or(0.0);
            start + offset / EMU_PER_POINT
        };
        let horizontal = self.position_node(frame, ns.wp, "positionH");
        let (h_start, h_size) = self.page.horizontal(horizontal.and_then(|h| h.plain("relativeFrom")).unwrap_or("column"));
        let left = place(horizontal, h_start, h_size, width);
        let vertical = self.position_node(frame, ns.wp, "positionV");
        let from = vertical.and_then(|v| v.plain("relativeFrom")).unwrap_or("paragraph");
        let top = if matches!(from, "paragraph" | "line") {
            FloatTop::Paragraph(place(vertical.filter(|v| child(Some(v), ns.wp, "align").is_none()), 0.0, 0.0, height))
        } else {
            let (v_start, v_size) = self.page.vertical(from);
            FloatTop::Page(place(vertical, v_start, v_size, height))
        };
        (left, top)
    }

    fn wrap(&self, frame: &XmlElement) -> FloatWrap {
        for c in &frame.children {
            if c.namespace != self.ns.wp {
                continue;
            }
            match c.local_name.as_str() {
                "wrapSquare" => return FloatWrap::Square,
                "wrapTight" => return FloatWrap::Tight,
                "wrapThrough" => return FloatWrap::Through,
                "wrapTopAndBottom" => return FloatWrap::TopAndBottom,
                "wrapNone" => return FloatWrap::None,
                _ => {}
            }
        }
        FloatWrap::None
    }

    /// The shapes of a group, in its child space mapped by `map`.
    #[allow(clippy::too_many_arguments)]
    fn group(&self, group: &XmlElement, map: Map, group_fill: Option<&ShapeFill>, paragraph_id: &str, base: &str, found: &mut Found, out: &mut Vec<DrawnShape>) {
        let ns = &self.ns;
        for c in &group.children {
            if found.shapes >= MAX_SHAPES {
                return;
            }
            let pair = |xfrm: Option<&XmlElement>, name: &str, a: &str, b: &str| {
                let node = child(xfrm, ns.a, name);
                (attr_f64(node, a).unwrap_or(0.0), attr_f64(node, b).unwrap_or(0.0))
            };
            if c.namespace == WPS && c.local_name == "wsp" {
                let xfrm = child(child(Some(c), WPS, "spPr"), ns.a, "xfrm");
                let (off, ext) = (pair(xfrm, "off", "x", "y"), pair(xfrm, "ext", "cx", "cy"));
                let rect = map.rect(off.0, off.1, ext.0, ext.1);
                found.shapes += 1;
                out.extend(self.shape(c, rect, group_fill));
            } else if c.namespace == ns.pic && c.local_name == "pic" {
                let props = child(Some(c), ns.pic, "spPr");
                let xfrm = child(props, ns.a, "xfrm");
                let (off, ext) = (pair(xfrm, "off", "x", "y"), pair(xfrm, "ext", "cx", "cy"));
                let [x, y, w, h] = map.rect(off.0, off.1, ext.0, ext.1);
                let own = child(child(Some(c), ns.pic, "nvPicPr"), ns.pic, "cNvPr");
                let id = own.and_then(|n| n.plain("id")).filter(|i| digits(i)).map_or_else(|| format!("view-{base}-{}", found.shapes), |i| format!("view-{base}-{i}"));
                let alt = own.and_then(|n| n.plain("descr")).unwrap_or("").to_string();
                found.shapes += 1;
                if let Some(id) = self.picture(c, &id, paragraph_id, w, h, &alt, c.start, c.end, found) {
                    out.push(DrawnShape { left_points: x, top_points: y, width_points: w, height_points: h, rectangle: true, paths: vec![], fill: None, line: self.line(props, None), picture_id: Some(id), text: None });
                }
            } else if c.namespace == WPG && c.local_name == "grpSp" {
                let props = child(Some(c), WPG, "grpSpPr");
                let xfrm = child(props, ns.a, "xfrm");
                let inner = map.then(pair(xfrm, "off", "x", "y"), pair(xfrm, "ext", "cx", "cy"), pair(xfrm, "chOff", "x", "y"), pair(xfrm, "chExt", "cx", "cy"));
                let fill = self.fill(props, None);
                self.group(c, inner, fill.as_ref().or(group_fill), paragraph_id, base, found, out);
            }
        }
    }

    /// A `wps:wsp`: its outline, fill, line and text, in `rect` (points).
    fn shape(&self, wsp: &XmlElement, rect: [f64; 4], group_fill: Option<&ShapeFill>) -> Option<DrawnShape> {
        let ns = &self.ns;
        let [x, y, w, h] = rect;
        if !(w.is_finite() && h.is_finite() && x.is_finite() && y.is_finite()) || w < 0.0 || h < 0.0 {
            return None;
        }
        let props = child(Some(wsp), WPS, "spPr");
        let style = child(Some(wsp), WPS, "style");
        let fill_ref = child(style, ns.a, "fillRef");
        let line_ref = child(style, ns.a, "lnRef");
        let style_fill = fill_ref.filter(|r| attr_f64(Some(r), "idx").is_some_and(|i| i > 0.0)).and_then(|r| self.color_in(r, None)).map(ShapeFill::Solid);
        let fill = match self.fill_choice(props) {
            Some(FillChoice::None) => None,
            Some(FillChoice::Fill(f)) => Some(f),
            Some(FillChoice::Group) => group_fill.cloned(),
            None => style_fill,
        };
        let line = self.line(props, line_ref);
        let xfrm = child(props, ns.a, "xfrm");
        let rotation = attr_f64(xfrm, "rot").unwrap_or(0.0) / 60000.0;
        let (flip_h, flip_v) = (on(xfrm.and_then(|x| x.plain("flipH")), false), on(xfrm.and_then(|x| x.plain("flipV")), false));
        let (mut paths, rectangle) = match (child(props, ns.a, "prstGeom"), child(props, ns.a, "custGeom")) {
            (_, Some(custom)) => (custom_paths(custom, ns.a, w, h), false),
            (Some(preset), _) => preset_paths(preset.plain("prst").unwrap_or("rect"), w, h, &adjustments(child(Some(preset), ns.a, "avLst"), ns.a)),
            (None, None) => preset_paths("rect", w, h, &HashMap::new()),
        };
        let turned = rotation.rem_euclid(360.0) > 0.01 || flip_h || flip_v;
        if turned {
            for path in &mut paths {
                turn(path, w, h, rotation, flip_h, flip_v);
            }
        }
        let text = self.text(wsp);
        Some(DrawnShape { left_points: x, top_points: y, width_points: w, height_points: h, rectangle: rectangle && !turned, paths, fill, line, picture_id: None, text })
    }

    fn text(&self, wsp: &XmlElement) -> Option<ShapeText> {
        let ns = &self.ns;
        let content = child(Some(wsp), WPS, "txbx").and_then(|t| t.children.iter().find(|c| is_word(c, "txbxContent")))?;
        let body = child(Some(wsp), WPS, "bodyPr");
        let inset = |name: &str, default: f64| attr_f64(body, name).filter(|v| *v >= 0.0).unwrap_or(default) / EMU_PER_POINT;
        let anchor = match body.and_then(|b| b.plain("anchor")) {
            Some("ctr") => TextAnchor::Middle,
            Some("b") => TextAnchor::Bottom,
            _ => TextAnchor::Top,
        };
        Some(ShapeText {
            blocks: self.blocks(content),
            insets_points: [inset("lIns", 91440.0), inset("tIns", 45720.0), inset("rIns", 91440.0), inset("bIns", 45720.0)],
            anchor,
            grows: child(body, ns.a, "spAutoFit").is_some(),
        })
    }

    /// A text box's paragraphs and tables, with content controls unwrapped.
    fn blocks(&self, content: &XmlElement) -> Vec<Block> {
        super::display_blocks(content)
            .into_iter()
            .filter_map(|n| {
                let id = self.state.identities.get(&n.start)?.clone();
                Some(if is_word(n, "tbl") { Block::Table(id) } else { Block::Paragraph(id) })
            })
            .collect()
    }

    /// A picture's bytes, registered once under `base` (made unique).
    #[allow(clippy::too_many_arguments)]
    fn picture(&self, pic: &XmlElement, base: &str, paragraph_id: &str, width: f64, height: f64, alt: &str, start: usize, end: usize, found: &mut Found) -> Option<String> {
        let blip = xml_descendants(pic).into_iter().find(|n| n.namespace == self.ns.a && n.local_name == "blip")?;
        let rid = xml_attribute(blip, "embed", self.ns.r)?;
        self.register(rid, base, paragraph_id, width, height, alt, start, end, found)
    }

    /// An embedded PNG or JPEG part by relationship id, as a shown picture.
    #[allow(clippy::too_many_arguments)]
    fn register(&self, rid: &str, base: &str, paragraph_id: &str, width: f64, height: f64, alt: &str, start: usize, end: usize, found: &mut Found) -> Option<String> {
        if found.images.len() >= MAX_PICTURES || !(width.is_finite() && height.is_finite() && width >= 0.5 && height >= 0.5) {
            return None;
        }
        let image_type = format!("{}/image", self.ns.r);
        let relation = self.rels.iter().find(|n| n.plain("Id") == Some(rid) && n.plain("Type") == Some(image_type.as_str()) && n.plain("TargetMode").unwrap_or("Internal") == "Internal")?;
        let part_name = resolve_relative(&self.state.main_part, relation.plain("Target")?);
        let ext = part_name.rsplit('.').next().unwrap_or("").to_lowercase();
        let declared = self
            .manifest
            .children
            .iter()
            .find(|n| n.local_name == "Override" && n.plain("PartName") == Some(&format!("/{part_name}")))
            .or_else(|| self.manifest.children.iter().find(|n| n.local_name == "Default" && n.plain("Extension").map(str::to_lowercase).as_deref() == Some(ext.as_str())));
        let kind = declared.and_then(|d| d.plain("ContentType")).and_then(|t| ImageType::from_mime(&t.split(';').next().unwrap_or("").trim().to_lowercase()))?;
        let data = docx_part(self.state, &part_name)?;
        let bitmap = inspect_docx_bitmap(data, kind).ok()?;
        let pixels = bitmap.width as u64 * bitmap.height as u64;
        if found.pixels + pixels > MAX_PIXELS {
            return None;
        }
        found.pixels += pixels;
        let id = Found::unique(&mut found.picture_ids, base.to_string());
        found.images.push(InternalImage {
            id: id.clone(),
            paragraph_id: paragraph_id.to_string(),
            width_points: width.min(MAX_POINTS),
            height_points: height.min(MAX_POINTS),
            alt_text: alt.to_string(),
            content_type: kind,
            drawing_start: start,
            drawing_end: end,
            part_name,
            relationship_id: rid.to_string(),
        });
        Some(id)
    }

    // ---- colors, fills and lines ----

    /// The color inside a fill, line or style reference (its one color child).
    fn color_in(&self, holder: &XmlElement, placeholder: Option<&ShapeColor>) -> Option<ShapeColor> {
        holder.children.iter().find_map(|c| self.color(c, placeholder))
    }

    fn color(&self, node: &XmlElement, placeholder: Option<&ShapeColor>) -> Option<ShapeColor> {
        if node.namespace != self.ns.a {
            return None;
        }
        let base = match node.local_name.as_str() {
            "srgbClr" => node.plain("val").filter(|v| hex6(v)).map(|v| ShapeColor { rgb: v.to_lowercase(), alpha: 1.0 }),
            "sysClr" => node.plain("lastClr").filter(|v| hex6(v)).map(|v| ShapeColor { rgb: v.to_lowercase(), alpha: 1.0 }),
            "prstClr" => preset_color(node.plain("val").unwrap_or("")).map(|v| ShapeColor { rgb: v.to_string(), alpha: 1.0 }),
            "schemeClr" => {
                let token = node.plain("val").unwrap_or("");
                if token == "phClr" {
                    placeholder.cloned()
                } else {
                    let word = match token {
                        "tx1" => "text1",
                        "tx2" => "text2",
                        "bg1" => "background1",
                        "bg2" => "background2",
                        "dk1" => "dark1",
                        "dk2" => "dark2",
                        "lt1" => "light1",
                        "lt2" => "light2",
                        "hlink" => "hyperlink",
                        "folHlink" => "followedHyperlink",
                        other => other,
                    };
                    self.theme.and_then(|t| t.scheme_color(word, None, None)).filter(|rgb| hex6(rgb)).map(|rgb| ShapeColor { rgb: rgb.to_lowercase(), alpha: 1.0 })
                }
            }
            "scrgbClr" => {
                let channel = |name: &str| {
                    let linear = (attr_f64(Some(node), name).unwrap_or(0.0) / 100_000.0).clamp(0.0, 1.0);
                    let srgb = if linear <= 0.0031308 { linear * 12.92 } else { 1.055 * linear.powf(1.0 / 2.4) - 0.055 };
                    (srgb * 255.0).round() as u8
                };
                Some(ShapeColor { rgb: format!("{:02x}{:02x}{:02x}", channel("r"), channel("g"), channel("b")), alpha: 1.0 })
            }
            "hslClr" => {
                let (hue, sat, lum) = (attr_f64(Some(node), "hue").unwrap_or(0.0) / 60000.0, attr_f64(Some(node), "sat").unwrap_or(0.0) / 100_000.0, attr_f64(Some(node), "lum").unwrap_or(0.0) / 100_000.0);
                Some(ShapeColor { rgb: hsl_hex(hue, sat, lum), alpha: 1.0 })
            }
            _ => None,
        }?;
        Some(transform(base, &node.children))
    }

    /// A shape's own fill, from its properties: `None` when they name none.
    fn fill_choice(&self, props: Option<&XmlElement>) -> Option<FillChoice> {
        let a = self.ns.a;
        for c in props?.children.iter().filter(|c| c.namespace == a) {
            match c.local_name.as_str() {
                "noFill" => return Some(FillChoice::None),
                "grpFill" => return Some(FillChoice::Group),
                "solidFill" => return Some(self.color_in(c, None).map_or(FillChoice::None, |c| FillChoice::Fill(ShapeFill::Solid(c)))),
                "pattFill" => {
                    let fg = child(Some(c), a, "fgClr").and_then(|f| self.color_in(f, None));
                    return Some(fg.map_or(FillChoice::None, |c| FillChoice::Fill(ShapeFill::Solid(c))));
                }
                "gradFill" => {
                    let mut stops: Vec<(f64, ShapeColor)> = child(Some(c), a, "gsLst")
                        .map(|list| list.children.iter().filter_map(|gs| Some(((attr_f64(Some(gs), "pos")? / 100_000.0).clamp(0.0, 1.0), self.color_in(gs, None)?))).collect())
                        .unwrap_or_default();
                    stops.sort_by(|x, y| x.0.total_cmp(&y.0));
                    if stops.is_empty() {
                        return Some(FillChoice::None);
                    }
                    let angle = attr_f64(child(Some(c), a, "lin"), "ang").map_or(90.0, |v| v / 60000.0);
                    return Some(FillChoice::Fill(ShapeFill::Gradient { angle_degrees: angle, stops }));
                }
                // A picture fill shows as no fill rather than a wrong color.
                "blipFill" => return Some(FillChoice::None),
                _ => {}
            }
        }
        None
    }

    fn fill(&self, props: Option<&XmlElement>, group_fill: Option<&ShapeFill>) -> Option<ShapeFill> {
        match self.fill_choice(props) {
            Some(FillChoice::Fill(f)) => Some(f),
            Some(FillChoice::Group) => group_fill.cloned(),
            _ => None,
        }
    }

    /// A shape's outline: its own `a:ln`, else its style's line reference.
    fn line(&self, props: Option<&XmlElement>, style_ref: Option<&XmlElement>) -> Option<ShapeLine> {
        let a = self.ns.a;
        let index = style_ref.and_then(|r| attr_f64(Some(r), "idx")).unwrap_or(0.0);
        let style_color = style_ref.filter(|_| index > 0.0).and_then(|r| self.color_in(r, None));
        // Office themes' three line widths: 1/2, 1 and 1 1/2 points.
        let style_width = match index as u32 {
            1 => 0.5,
            2 => 1.0,
            3 => 1.5,
            _ => 0.75,
        };
        let ln = child(props, a, "ln");
        let width = attr_f64(ln, "w").filter(|w| *w >= 0.0).map_or(style_width, |w| w / EMU_PER_POINT);
        let dashed = child(ln, a, "prstDash").and_then(|d| d.plain("val")).is_some_and(|v| v != "solid");
        let mut color = style_color;
        if let Some(ln) = ln {
            for c in ln.children.iter().filter(|c| c.namespace == a) {
                match c.local_name.as_str() {
                    "noFill" => return None,
                    "solidFill" => color = self.color_in(c, None),
                    "gradFill" => color = child(Some(c), a, "gsLst").and_then(|l| l.children.first()).and_then(|gs| self.color_in(gs, None)),
                    _ => {}
                }
            }
        }
        color.map(|color| ShapeLine { color, width_points: width, dashed })
    }

    // ---- VML ----

    /// A VML shape (`w:pict`, or the picture of an embedded object): a text
    /// box, a rectangle, a rounded rectangle, an oval, a line or a picture.
    fn vml(&self, pict: &XmlElement, found: &mut Found) {
        let Some(paragraph_id) = self.paragraph_at(pict.start) else { return };
        if found.floats.len() >= MAX_FLOATS {
            return;
        }
        let Some(shape) = pict.children.iter().find(|c| c.namespace == VML && ["shape", "rect", "roundrect", "oval", "line"].contains(&c.local_name.as_str())) else { return };
        if on(xml_attribute(shape, "hr", OFFICE), false) {
            return;
        }
        let style = css(shape.plain("style").unwrap_or(""));
        let length = |key: &str| style.get(key).and_then(|v| css_points(v));
        let (mut width, mut height) = (length("width").unwrap_or(0.0), length("height").unwrap_or(0.0));
        if shape.local_name == "line" {
            let (from, to) = (points_pair(shape.plain("from").unwrap_or("0,0")), points_pair(shape.plain("to").unwrap_or("0,0")));
            width = (to.0 - from.0).abs();
            height = (to.1 - from.1).abs();
        }
        let percent = |key: &str| style.get(key).and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| *v > 0.0).map(|v| v / 1000.0);
        if let Some(share) = percent("mso-width-percent") {
            width = self.page.horizontal(vml_area(style.get("mso-width-relative").map_or("margin", String::as_str))).1 * share;
        }
        if let Some(share) = percent("mso-height-percent") {
            height = self.page.vertical(vml_area(style.get("mso-height-relative").map_or("margin", String::as_str))).1 * share;
        }
        if !(width > 0.0 && height >= 0.0 && width.is_finite() && height.is_finite()) || (height == 0.0 && shape.local_name != "line") {
            return;
        }
        let absolute = style.get("position").is_some_and(|p| p.trim() == "absolute");
        let picture = child(Some(shape), VML, "imagedata").and_then(|i| xml_attribute(i, "id", self.ns.r).or(xml_attribute(i, "pict", self.ns.r)));
        let textbox = child(Some(shape), VML, "textbox").and_then(|t| t.children.iter().find(|c| is_word(c, "txbxContent")));
        // A `v:shape` of any other kind (WordArt, a freeform) has a path this reader does not draw.
        if shape.local_name == "shape" && picture.is_none() && textbox.is_none() {
            return;
        }
        let index = found.floats.len();
        let picture_id = picture.and_then(|rid| self.register(rid, &format!("view-v{index}"), &paragraph_id, width, height, "", shape.start, shape.end, found));
        if picture.is_some() && textbox.is_none() && (picture_id.is_none() || !absolute) {
            // An inline VML picture is drawn in its line, like any inline picture.
            return;
        }
        let filled = on(shape.plain("filled"), true) && on(child(Some(shape), VML, "fill").and_then(|f| f.plain("on")), true);
        let fill_color = child(Some(shape), VML, "fill").and_then(|f| f.plain("color")).or(shape.plain("fillcolor")).map_or(Some("ffffff".to_string()), vml_color);
        let opacity = child(Some(shape), VML, "fill").and_then(|f| f.plain("opacity")).map_or(1.0, vml_fraction);
        let fill = (filled && picture_id.is_none()).then_some(()).and(fill_color).map(|rgb| ShapeFill::Solid(ShapeColor { rgb, alpha: opacity }));
        let stroke = child(Some(shape), VML, "stroke");
        let stroked = on(shape.plain("stroked"), picture.is_none()) && on(stroke.and_then(|s| s.plain("on")), true);
        let line_color = stroke.and_then(|s| s.plain("color")).or(shape.plain("strokecolor")).map_or(Some("000000".to_string()), vml_color);
        let weight = stroke.and_then(|s| s.plain("weight")).or(shape.plain("strokeweight")).and_then(css_points).unwrap_or(0.75);
        let dashed = stroke.and_then(|s| s.plain("dashstyle")).is_some_and(|d| d != "solid");
        let line = stroked.then_some(()).and(line_color).map(|rgb| ShapeLine { color: ShapeColor { rgb, alpha: 1.0 }, width_points: weight, dashed });
        let (paths, rectangle) = match shape.local_name.as_str() {
            "oval" => preset_paths("ellipse", width, height, &HashMap::new()),
            "roundrect" => {
                let arc = shape.plain("arcsize").map_or(0.2, vml_fraction);
                preset_paths("roundRect", width, height, &HashMap::from([("adj".to_string(), arc * 100_000.0)]))
            }
            "line" => preset_paths("line", width, height, &HashMap::new()),
            _ => preset_paths("rect", width, height, &HashMap::new()),
        };
        let text = textbox.map(|content| {
            let insets = child(Some(shape), VML, "textbox").and_then(|t| t.plain("inset")).map(vml_insets).unwrap_or([7.2, 3.6, 7.2, 3.6]);
            let anchor = match style.get("v-text-anchor").map(|s| s.trim()) {
                Some(a) if a.starts_with("middle") => TextAnchor::Middle,
                Some(a) if a.starts_with("bottom") => TextAnchor::Bottom,
                _ => TextAnchor::Top,
            };
            let grows = child(Some(shape), VML, "textbox").and_then(|t| t.plain("style")).is_some_and(|s| css(s).get("mso-fit-shape-to-text").is_some_and(|v| on(Some(v.as_str()), false)));
            ShapeText { blocks: self.blocks(content), insets_points: insets, anchor, grows }
        });
        let drawn = DrawnShape { left_points: 0.0, top_points: 0.0, width_points: width, height_points: height, rectangle, paths, fill, line, picture_id, text };
        let wrap = match child(Some(shape), WORD_VML, "wrap").and_then(|w| w.plain("type")) {
            Some("square") => FloatWrap::Square,
            Some("tight") => FloatWrap::Tight,
            Some("through") => FloatWrap::Through,
            Some("topAndBottom") => FloatWrap::TopAndBottom,
            _ if absolute => FloatWrap::None,
            _ => FloatWrap::TopAndBottom,
        };
        let z = style.get("z-index").and_then(|z| z.trim().parse::<i64>().ok()).unwrap_or(0);
        let (left_points, top) = if absolute { self.vml_position(&style, width, height) } else { (self.page.left, FloatTop::Paragraph(0.0)) };
        let base = shape.plain("id").map_or_else(|| format!("float-v{index}"), |id| format!("float-v-{id}"));
        let id = Found::unique(&mut found.float_ids, base);
        found.floats.push(held(FloatingObject {
            id,
            paragraph_id,
            left_points,
            top,
            width_points: width,
            height_points: height,
            behind_text: absolute && z < 0,
            z_order: z.saturating_add(1i64 << 40).max(0) as u64,
            wrap,
            distance_points: [0.0; 4],
            inline: !absolute,
            shapes: vec![drawn],
        }));
    }

    fn vml_position(&self, style: &HashMap<String, String>, width: f64, height: f64) -> (f64, FloatTop) {
        let get = |key: &str| style.get(key).map(|s| s.trim().to_string());
        let length = |a: &str, b: &str| style.get(a).or(style.get(b)).and_then(|v| css_points(v)).unwrap_or(0.0);
        let h_from = get("mso-position-horizontal-relative").unwrap_or_else(|| "text".into());
        let (h_start, h_size) = self.page.horizontal(vml_area(&h_from));
        let left = match get("mso-position-horizontal").as_deref() {
            Some("center") => h_start + (h_size - width) / 2.0,
            Some("right") | Some("outside") => h_start + h_size - width,
            Some("left") | Some("inside") => h_start,
            _ => h_start + length("margin-left", "left"),
        };
        let v_from = get("mso-position-vertical-relative").unwrap_or_else(|| "text".into());
        let offset = length("margin-top", "top");
        let top = if matches!(v_from.as_str(), "text" | "line") {
            FloatTop::Paragraph(offset)
        } else {
            let (v_start, v_size) = self.page.vertical(vml_area(&v_from));
            FloatTop::Page(match get("mso-position-vertical").as_deref() {
                Some("center") => v_start + (v_size - height) / 2.0,
                Some("bottom") | Some("outside") => v_start + v_size - height,
                Some("top") | Some("inside") => v_start,
                _ => v_start + offset,
            })
        };
        (left, top)
    }
}

enum FillChoice {
    None,
    Group,
    Fill(ShapeFill),
}

fn attr_text(node: Option<&XmlElement>) -> Option<&str> {
    node.map(|n| n.text.as_str())
}

fn hex6(v: &str) -> bool {
    v.len() == 6 && v.bytes().all(|b| b.is_ascii_hexdigit())
}

fn preset_color(name: &str) -> Option<&'static str> {
    Some(match name {
        "black" => "000000",
        "white" => "ffffff",
        "red" => "ff0000",
        "green" => "008000",
        "lime" => "00ff00",
        "blue" => "0000ff",
        "yellow" => "ffff00",
        "gray" | "grey" => "808080",
        "silver" => "c0c0c0",
        "ltGray" | "lightGray" => "d3d3d3",
        "dkGray" | "darkGray" => "a9a9a9",
        "navy" => "000080",
        "orange" => "ffa500",
        "purple" => "800080",
        "maroon" => "800000",
        "teal" => "008080",
        "cyan" | "aqua" => "00ffff",
        "magenta" | "fuchsia" => "ff00ff",
        _ => return None,
    })
}

fn rgb_of(hex: &str) -> (f64, f64, f64) {
    if !hex6(hex) {
        return (0.0, 0.0, 0.0);
    }
    let c = |o: usize| u8::from_str_radix(&hex[o..o + 2], 16).unwrap_or(0) as f64 / 255.0;
    (c(0), c(2), c(4))
}

fn hex_of(r: f64, g: f64, b: f64) -> String {
    let c = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("{:02x}{:02x}{:02x}", c(r), c(g), c(b))
}

/// Map each channel in linear RGB, back to sRGB hex.
fn linear_map(r: f64, g: f64, b: f64, f: impl Fn(f64) -> f64) -> String {
    let to_linear = |c: f64| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    let to_srgb = |l: f64| {
        let l = l.clamp(0.0, 1.0);
        if l <= 0.0031308 { l * 12.92 } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 }
    };
    hex_of(to_srgb(f(to_linear(r))), to_srgb(f(to_linear(g))), to_srgb(f(to_linear(b))))
}

fn to_hsl(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    if d == 0.0 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    } * 60.0;
    (h, s, l)
}

fn hsl_hex(h: f64, s: f64, l: f64) -> String {
    let (s, l) = (s.clamp(0.0, 1.0), l.clamp(0.0, 1.0));
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = h.rem_euclid(360.0) / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    hex_of(r + m, g + m, b + m)
}

/// DrawingML's color transforms, in the order the file lists them.
fn transform(mut color: ShapeColor, steps: &[XmlElement]) -> ShapeColor {
    for step in steps {
        let value = attr_f64(Some(step), "val").unwrap_or(0.0) / 100_000.0;
        let (r, g, b) = rgb_of(&color.rgb);
        match step.local_name.as_str() {
            "alpha" => color.alpha = value.clamp(0.0, 1.0),
            "alphaMod" => color.alpha = (color.alpha * value).clamp(0.0, 1.0),
            "alphaOff" => color.alpha = (color.alpha + value).clamp(0.0, 1.0),
            // Office tints and shades in linear RGB, not in sRGB.
            "tint" => color.rgb = linear_map(r, g, b, |c| 1.0 - (1.0 - c) * value),
            "shade" => color.rgb = linear_map(r, g, b, |c| c * value),
            "lumMod" | "lumOff" | "satMod" | "satOff" | "hueMod" | "hueOff" => {
                let (h, s, l) = to_hsl(r, g, b);
                let (h, s, l) = match step.local_name.as_str() {
                    "lumMod" => (h, s, l * value),
                    "lumOff" => (h, s, l + value),
                    "satMod" => (h, s * value, l),
                    "satOff" => (h, s + value, l),
                    "hueMod" => (h * value, s, l),
                    _ => (h + attr_f64(Some(step), "val").unwrap_or(0.0) / 60000.0, s, l),
                };
                color.rgb = hsl_hex(h, s, l);
            }
            "gray" => {
                let y = 0.299 * r + 0.587 * g + 0.114 * b;
                color.rgb = hex_of(y, y, y);
            }
            "inv" => color.rgb = hex_of(1.0 - r, 1.0 - g, 1.0 - b),
            _ => {}
        }
    }
    color
}

/// A preset shape's `a:avLst` overrides: `adj`, `adj1` and so on, by name.
fn adjustments(list: Option<&XmlElement>, a: &str) -> HashMap<String, f64> {
    let mut out = HashMap::new();
    for gd in list.map_or(&[][..], |l| l.children.as_slice()).iter().filter(|g| g.namespace == a && g.local_name == "gd") {
        let (Some(name), Some(formula)) = (gd.plain("name"), gd.plain("fmla")) else { continue };
        if let Some(v) = formula.trim().strip_prefix("val ").and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite()) {
            out.insert(name.to_string(), v);
        }
    }
    out
}

fn polygon(points: &[(f64, f64)]) -> ShapePath {
    let mut steps = Vec::with_capacity(points.len() + 1);
    for (i, (x, y)) in points.iter().enumerate() {
        steps.push(if i == 0 { PathStep::Move(*x, *y) } else { PathStep::Line(*x, *y) });
    }
    steps.push(PathStep::Close);
    ShapePath { steps, filled: true, stroked: true }
}

/// Bezier handles for a quarter of a circle.
const KAPPA: f64 = 0.552_284_749_8;

fn ellipse(x: f64, y: f64, w: f64, h: f64) -> ShapePath {
    let (rx, ry) = (w / 2.0, h / 2.0);
    let (cx, cy) = (x + rx, y + ry);
    let (kx, ky) = (rx * KAPPA, ry * KAPPA);
    ShapePath {
        steps: vec![
            PathStep::Move(cx + rx, cy),
            PathStep::Cubic([cx + rx, cy + ky, cx + kx, cy + ry, cx, cy + ry]),
            PathStep::Cubic([cx - kx, cy + ry, cx - rx, cy + ky, cx - rx, cy]),
            PathStep::Cubic([cx - rx, cy - ky, cx - kx, cy - ry, cx, cy - ry]),
            PathStep::Cubic([cx + kx, cy - ry, cx + rx, cy - ky, cx + rx, cy]),
            PathStep::Close,
        ],
        filled: true,
        stroked: true,
    }
}

/// A rectangle with rounded corners of radius `r` at the corners `round`
/// lists: top left, top right, bottom right, bottom left.
fn rounded(w: f64, h: f64, radii: [f64; 4]) -> ShapePath {
    let [tl, tr, br, bl] = radii.map(|r| r.clamp(0.0, w.min(h) / 2.0));
    let k = 1.0 - KAPPA;
    ShapePath {
        steps: vec![
            PathStep::Move(tl, 0.0),
            PathStep::Line(w - tr, 0.0),
            PathStep::Cubic([w - tr * k, 0.0, w, tr * k, w, tr]),
            PathStep::Line(w, h - br),
            PathStep::Cubic([w, h - br * k, w - br * k, h, w - br, h]),
            PathStep::Line(bl, h),
            PathStep::Cubic([bl * k, h, 0.0, h - bl * k, 0.0, h - bl]),
            PathStep::Line(0.0, tl),
            PathStep::Cubic([0.0, tl * k, tl * k, 0.0, tl, 0.0]),
            PathStep::Close,
        ],
        filled: true,
        stroked: true,
    }
}

/// The outline of one of DrawingML's preset shapes, at `w` by `h` points.
/// The common ones are drawn exactly; any other is its bounding box.
/// Returns whether the outline is the plain rectangle.
fn preset_paths(name: &str, w: f64, h: f64, adjust: &HashMap<String, f64>) -> (Vec<ShapePath>, bool) {
    let ss = w.min(h);
    let adj = |key: &str, default: f64| adjust.get(key).copied().unwrap_or(default) / 100_000.0;
    let path = match name {
        "line" | "straightConnector1" | "bentConnector2" | "bentConnector3" | "curvedConnector3" => {
            ShapePath { steps: vec![PathStep::Move(0.0, 0.0), PathStep::Line(w, h)], filled: false, stroked: true }
        }
        "ellipse" | "flowChartConnector" => ellipse(0.0, 0.0, w, h),
        "roundRect" | "flowChartAlternateProcess" => {
            let r = ss * adj("adj", 16667.0);
            rounded(w, h, [r; 4])
        }
        "flowChartTerminator" => rounded(w, h, [ss / 2.0; 4]),
        "round1Rect" => rounded(w, h, [0.0, ss * adj("adj", 16667.0), 0.0, 0.0]),
        "round2SameRect" => {
            let (top, bottom) = (ss * adj("adj1", 16667.0), ss * adj("adj2", 0.0));
            rounded(w, h, [top, top, bottom, bottom])
        }
        "round2DiagRect" => {
            let (a, b) = (ss * adj("adj1", 16667.0), ss * adj("adj2", 0.0));
            rounded(w, h, [a, b, a, b])
        }
        "triangle" | "flowChartExtract" => {
            let x = w * adj("adj", 50000.0);
            polygon(&[(x, 0.0), (w, h), (0.0, h)])
        }
        "rtTriangle" => polygon(&[(0.0, 0.0), (w, h), (0.0, h)]),
        "diamond" | "flowChartDecision" => polygon(&[(w / 2.0, 0.0), (w, h / 2.0), (w / 2.0, h), (0.0, h / 2.0)]),
        "parallelogram" | "flowChartInputOutput" => {
            let x = (ss * adj("adj", 25000.0)).min(w);
            polygon(&[(x, 0.0), (w, 0.0), (w - x, h), (0.0, h)])
        }
        "trapezoid" => {
            let x = (ss * adj("adj", 25000.0)).min(w / 2.0);
            polygon(&[(0.0, h), (x, 0.0), (w - x, 0.0), (w, h)])
        }
        "pentagon" => polygon(&[(w / 2.0, 0.0), (w, h * 0.382), (w * 0.809, h), (w * 0.191, h), (0.0, h * 0.382)]),
        "hexagon" => {
            let x = (ss * adj("adj", 25000.0)).min(w / 2.0);
            polygon(&[(x, 0.0), (w - x, 0.0), (w, h / 2.0), (w - x, h), (x, h), (0.0, h / 2.0)])
        }
        "octagon" => {
            let x = (ss * adj("adj", 29289.0)).min(w / 2.0).min(h / 2.0);
            polygon(&[(x, 0.0), (w - x, 0.0), (w, x), (w, h - x), (w - x, h), (x, h), (0.0, h - x), (0.0, x)])
        }
        "homePlate" | "flowChartOffpageConnector" => {
            let x = w - (ss * adj("adj", 50000.0)).min(w);
            polygon(&[(0.0, 0.0), (x, 0.0), (w, h / 2.0), (x, h), (0.0, h)])
        }
        "chevron" => {
            let d = (ss * adj("adj", 50000.0)).min(w);
            polygon(&[(0.0, 0.0), (w - d, 0.0), (w, h / 2.0), (w - d, h), (0.0, h), (d, h / 2.0)])
        }
        "snip1Rect" => {
            let d = ss * adj("adj", 16667.0);
            polygon(&[(0.0, 0.0), (w - d, 0.0), (w, d), (w, h), (0.0, h)])
        }
        "snip2SameRect" => {
            let d = ss * adj("adj1", 16667.0);
            polygon(&[(d, 0.0), (w - d, 0.0), (w, d), (w, h), (0.0, h), (0.0, d)])
        }
        "plus" | "flowChartSummingJunction" => {
            let d = ss * adj("adj", 25000.0);
            polygon(&[(d, 0.0), (w - d, 0.0), (w - d, d), (w, d), (w, h - d), (w - d, h - d), (w - d, h), (d, h), (d, h - d), (0.0, h - d), (0.0, d), (d, d)])
        }
        "rightArrow" | "leftArrow" | "upArrow" | "downArrow" => {
            let horizontal = name == "rightArrow" || name == "leftArrow";
            let (long, short) = if horizontal { (w, h) } else { (h, w) };
            let shaft = short * adj("adj1", 50000.0);
            let head = (ss * adj("adj2", 50000.0)).min(long);
            let (a, b) = ((short - shaft) / 2.0, (short + shaft) / 2.0);
            // Pointing to +x in (long, short) space, then turned.
            let points = [(0.0, a), (long - head, a), (long - head, 0.0), (long, short / 2.0), (long - head, short), (long - head, b), (0.0, b)];
            let placed: Vec<(f64, f64)> = points
                .iter()
                .map(|&(u, v)| match name {
                    "rightArrow" => (u, v),
                    "leftArrow" => (w - u, v),
                    "downArrow" => (v, u),
                    _ => (v, h - u),
                })
                .collect();
            polygon(&placed)
        }
        "star5" => {
            let inner = adj("adj", 19098.0) * 2.0;
            let points: Vec<(f64, f64)> = (0..10)
                .map(|i| {
                    let angle = -std::f64::consts::FRAC_PI_2 + i as f64 * std::f64::consts::PI / 5.0;
                    let r = if i % 2 == 0 { 1.0 } else { inner.clamp(0.05, 1.0) };
                    (w / 2.0 + r * w / 2.0 * angle.cos(), h / 2.0 + r * h / 2.0 * angle.sin())
                })
                .collect();
            polygon(&points)
        }
        _ => return (vec![polygon(&[(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)])], true),
    };
    (vec![path], false)
}

/// Flip, then turn by `degrees` clockwise about the shape's center.
fn turn(path: &mut ShapePath, w: f64, h: f64, degrees: f64, flip_h: bool, flip_v: bool) {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (cx, cy) = (w / 2.0, h / 2.0);
    let map = |x: f64, y: f64| {
        let x = if flip_h { w - x } else { x };
        let y = if flip_v { h - y } else { y };
        let (dx, dy) = (x - cx, y - cy);
        (cx + dx * cos - dy * sin, cy + dx * sin + dy * cos)
    };
    for step in &mut path.steps {
        match step {
            PathStep::Move(x, y) | PathStep::Line(x, y) => (*x, *y) = map(*x, *y),
            PathStep::Cubic(p) => {
                for i in 0..3 {
                    (p[2 * i], p[2 * i + 1]) = map(p[2 * i], p[2 * i + 1]);
                }
            }
            PathStep::Close => {}
        }
    }
}

/// DrawingML's shape guide formulas (20.1.9.11): the operands are numbers
/// or names of guides already evaluated; angles are 60000ths of a degree.
fn guide(formula: &str, values: &HashMap<String, f64>) -> Option<f64> {
    let mut parts = formula.split_whitespace();
    let op = parts.next()?;
    // A number that is not finite (`NaN`, `inf`) fails the formula: `pin`
    // with a NaN bound would panic in `clamp`.
    let args: Vec<f64> = parts.map(|p| p.parse::<f64>().ok().or_else(|| values.get(p).copied()).filter(|v| v.is_finite())).collect::<Option<_>>()?;
    let arg = |i: usize| args.get(i).copied();
    let rad = |v: f64| (v / 60000.0).to_radians();
    let value = match op {
        "val" => arg(0)?,
        "*/" => arg(0)? * arg(1)? / arg(2).filter(|d| *d != 0.0)?,
        "+-" => arg(0)? + arg(1)? - arg(2)?,
        "+/" => (arg(0)? + arg(1)?) / arg(2).filter(|d| *d != 0.0)?,
        "?:" => {
            if arg(0)? > 0.0 {
                arg(1)?
            } else {
                arg(2)?
            }
        }
        "abs" => arg(0)?.abs(),
        "at2" => arg(1)?.atan2(arg(0)?).to_degrees() * 60000.0,
        "cat2" => arg(0)? * arg(2)?.atan2(arg(1)?).cos(),
        "sat2" => arg(0)? * arg(2)?.atan2(arg(1)?).sin(),
        "cos" => arg(0)? * rad(arg(1)?).cos(),
        "sin" => arg(0)? * rad(arg(1)?).sin(),
        "tan" => arg(0)? * rad(arg(1)?).tan(),
        "max" => arg(0)?.max(arg(1)?),
        "min" => arg(0)?.min(arg(1)?),
        "mod" => (arg(0)?.powi(2) + arg(1)?.powi(2) + arg(2)?.powi(2)).sqrt(),
        "pin" => arg(1)?.clamp(arg(0)?, arg(2)?.max(arg(0)?)),
        "sqrt" => arg(0)?.max(0.0).sqrt(),
        _ => return None,
    };
    value.is_finite().then_some(value)
}

/// A custom shape's paths (`a:custGeom`), at `w` by `h` points.
fn custom_paths(geometry: &XmlElement, a: &str, w: f64, h: f64) -> Vec<ShapePath> {
    let Some(list) = child(Some(geometry), a, "pathLst") else { return vec![] };
    let mut out = Vec::new();
    for path in list.children.iter().filter(|p| p.namespace == a && p.local_name == "path") {
        let (pw, ph) = (attr_f64(Some(path), "w").filter(|v| *v > 0.0), attr_f64(Some(path), "h").filter(|v| *v > 0.0));
        // The guides see the path's own size, in its own units.
        let (gw, gh) = (pw.unwrap_or(w * EMU_PER_POINT), ph.unwrap_or(h * EMU_PER_POINT));
        let mut values: HashMap<String, f64> = HashMap::new();
        let builtins = [
            ("w", gw),
            ("h", gh),
            ("l", 0.0),
            ("t", 0.0),
            ("r", gw),
            ("b", gh),
            ("hc", gw / 2.0),
            ("vc", gh / 2.0),
            ("wd2", gw / 2.0),
            ("hd2", gh / 2.0),
            ("wd4", gw / 4.0),
            ("hd4", gh / 4.0),
            ("ss", gw.min(gh)),
            ("ls", gw.max(gh)),
            ("cd2", 10_800_000.0),
            ("cd4", 5_400_000.0),
            ("3cd4", 16_200_000.0),
            ("cd8", 2_700_000.0),
        ];
        for (k, v) in builtins {
            values.insert(k.to_string(), v);
        }
        for list in ["avLst", "gdLst"] {
            for gd in child(Some(geometry), a, list).map_or(&[][..], |l| l.children.as_slice()).iter().filter(|g| g.local_name == "gd") {
                if let (Some(name), Some(v)) = (gd.plain("name"), gd.plain("fmla").and_then(|f| guide(f, &values))) {
                    values.insert(name.to_string(), v);
                }
            }
        }
        let (sx, sy) = (w / gw, h / gh);
        let number = |raw: Option<&str>| raw.and_then(|r| r.trim().parse::<f64>().ok().or_else(|| values.get(r.trim()).copied())).filter(|v| v.is_finite());
        let point = |node: &XmlElement| -> Option<(f64, f64)> { Some((number(node.plain("x"))? * sx, number(node.plain("y"))? * sy)) };
        let points = |node: &XmlElement| -> Option<Vec<(f64, f64)>> { node.children.iter().filter(|p| p.local_name == "pt").map(point).collect() };
        let mut steps = Vec::new();
        let mut current = (0.0, 0.0);
        let mut start = (0.0, 0.0);
        let mut ok = true;
        for step in path.children.iter().filter(|s| s.namespace == a) {
            match step.local_name.as_str() {
                "moveTo" | "lnTo" => {
                    let Some(&p) = points(step).as_deref().and_then(|p| p.first()) else {
                        ok = false;
                        break;
                    };
                    steps.push(if step.local_name == "moveTo" { PathStep::Move(p.0, p.1) } else { PathStep::Line(p.0, p.1) });
                    if step.local_name == "moveTo" {
                        start = p;
                    }
                    current = p;
                }
                "cubicBezTo" => match points(step).filter(|p| p.len() == 3) {
                    Some(p) => {
                        steps.push(PathStep::Cubic([p[0].0, p[0].1, p[1].0, p[1].1, p[2].0, p[2].1]));
                        current = p[2];
                    }
                    None => {
                        ok = false;
                        break;
                    }
                },
                "quadBezTo" => match points(step).filter(|p| p.len() == 2) {
                    Some(p) => {
                        let (c, e) = (p[0], p[1]);
                        let c1 = (current.0 + 2.0 / 3.0 * (c.0 - current.0), current.1 + 2.0 / 3.0 * (c.1 - current.1));
                        let c2 = (e.0 + 2.0 / 3.0 * (c.0 - e.0), e.1 + 2.0 / 3.0 * (c.1 - e.1));
                        steps.push(PathStep::Cubic([c1.0, c1.1, c2.0, c2.1, e.0, e.1]));
                        current = e;
                    }
                    None => {
                        ok = false;
                        break;
                    }
                },
                "arcTo" => {
                    let (Some(wr), Some(hr), Some(st), Some(sw)) = (number(step.plain("wR")), number(step.plain("hR")), number(step.plain("stAng")), number(step.plain("swAng"))) else {
                        ok = false;
                        break;
                    };
                    current = arc(&mut steps, current, wr * sx, hr * sy, st / 60000.0, sw / 60000.0);
                }
                "close" => {
                    steps.push(PathStep::Close);
                    current = start;
                }
                _ => {}
            }
        }
        if ok && !steps.is_empty() {
            let filled = path.plain("fill") != Some("none");
            let stroked = on(path.plain("stroke"), true);
            out.push(ShapePath { steps, filled, stroked });
        }
    }
    out
}

/// DrawingML's `a:arcTo` from `current`, as cubic pieces of at most 90
/// degrees. Its angles are visual angles on the ellipse, turned clockwise.
fn arc(steps: &mut Vec<PathStep>, current: (f64, f64), rx: f64, ry: f64, start: f64, sweep: f64) -> (f64, f64) {
    if !(rx > 0.0 && ry > 0.0 && start.is_finite() && sweep.is_finite()) || sweep == 0.0 {
        return current;
    }
    // A sweep past a full turn draws that turn once and ends where the whole
    // sweep ends, so a hostile sweep is never unwound turn by turn.
    let sweep = if sweep.abs() > 360.0 { sweep.signum() * (360.0 + sweep.abs() % 360.0) } else { sweep };
    let start = start % 360.0;
    // The parametric angle of a visual angle on an ellipse.
    let parametric = |degrees: f64| {
        let t = degrees.to_radians();
        (t.sin() * rx).atan2(t.cos() * ry)
    };
    let mut t0 = parametric(start);
    // The parametric sweep nearest the visual one, in its direction.
    let target = sweep.to_radians();
    let mut delta = parametric(start + sweep) - t0;
    while delta - target > std::f64::consts::PI {
        delta -= std::f64::consts::TAU;
    }
    while target - delta > std::f64::consts::PI {
        delta += std::f64::consts::TAU;
    }
    let t1 = t0 + delta;
    let center = (current.0 - rx * t0.cos(), current.1 - ry * t0.sin());
    let pieces = ((t1 - t0).abs() / std::f64::consts::FRAC_PI_2).ceil().max(1.0) as usize;
    let step = (t1 - t0) / pieces as f64;
    let k = 4.0 / 3.0 * (step / 4.0).tan();
    let mut at = current;
    for _ in 0..pieces {
        let t2 = t0 + step;
        let (c0, s0, c2, s2) = (t0.cos(), t0.sin(), t2.cos(), t2.sin());
        let p1 = (center.0 + rx * (c0 - k * s0), center.1 + ry * (s0 + k * c0));
        let p2 = (center.0 + rx * (c2 + k * s2), center.1 + ry * (s2 - k * c2));
        let p3 = (center.0 + rx * c2, center.1 + ry * s2);
        steps.push(PathStep::Cubic([p1.0, p1.1, p2.0, p2.1, p3.0, p3.1]));
        at = p3;
        t0 = t2;
    }
    at
}

// ---- VML values ----

/// A VML `style` attribute: CSS declarations by lower-case name.
fn css(style: &str) -> HashMap<String, String> {
    style
        .split(';')
        .filter_map(|d| d.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect()
}

/// A CSS or VML length in points: `pt`, `in`, `cm`, `mm`, `px` or `emu`;
/// a bare number is pixels, as CSS has it.
fn css_points(raw: &str) -> Option<f64> {
    let raw = raw.trim();
    let units = [("pt", 1.0), ("in", 72.0), ("cm", 72.0 / 2.54), ("mm", 72.0 / 25.4), ("px", 0.75), ("pc", 12.0), ("emu", 1.0 / EMU_PER_POINT)];
    for (suffix, scale) in units {
        if let Some(n) = raw.strip_suffix(suffix) {
            return n.trim().parse::<f64>().ok().filter(|v| v.is_finite()).map(|v| v * scale);
        }
    }
    raw.parse::<f64>().ok().filter(|v| v.is_finite()).map(|v| v * 0.75)
}

fn points_pair(raw: &str) -> (f64, f64) {
    let mut parts = raw.split(',').map(|p| css_points(p).unwrap_or(0.0));
    (parts.next().unwrap_or(0.0), parts.next().unwrap_or(0.0))
}

/// VML's text box insets: left, top, right and bottom.
fn vml_insets(raw: &str) -> [f64; 4] {
    let defaults = [7.2, 3.6, 7.2, 3.6];
    let mut out = defaults;
    for (i, part) in raw.split(',').take(4).enumerate() {
        if let Some(v) = css_points(part).filter(|v| *v >= 0.0) {
            out[i] = v;
        }
    }
    out
}

/// A VML fraction: `0.5`, `50%`, or a fixed-point `32768f` (of 65536).
fn vml_fraction(raw: &str) -> f64 {
    let raw = raw.trim();
    let value = if let Some(f) = raw.strip_suffix('f') {
        f.trim().parse::<f64>().ok().map(|v| v / 65536.0)
    } else if let Some(p) = raw.strip_suffix('%') {
        p.trim().parse::<f64>().ok().map(|v| v / 100.0)
    } else {
        raw.parse::<f64>().ok()
    };
    value.filter(|v| v.is_finite()).unwrap_or(1.0).clamp(0.0, 1.0)
}

/// A VML color: `#rrggbb`, `#rgb` or a CSS name, with Word's `[index]` suffix ignored.
fn vml_color(raw: &str) -> Option<String> {
    let raw = raw.split('[').next().unwrap_or("").trim();
    if let Some(hex) = raw.strip_prefix('#') {
        if hex6(hex) {
            return Some(hex.to_lowercase());
        }
        if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(hex.chars().flat_map(|c| [c, c]).collect::<String>().to_lowercase());
        }
        return None;
    }
    preset_color(&raw.to_ascii_lowercase()).map(str::to_string)
}

/// A VML reference area, in the names the page uses.
fn vml_area(raw: &str) -> &str {
    match raw.trim() {
        "page" => "page",
        "margin" => "margin",
        "left-margin-area" => "leftMargin",
        "right-margin-area" => "rightMargin",
        "top-margin-area" => "topMargin",
        "bottom-margin-area" => "bottomMargin",
        "inner-margin-area" => "insideMargin",
        "outer-margin-area" => "outsideMargin",
        _ => "column",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_take_drawingml_transforms_in_order() {
        let root = parse_xml("<a:c xmlns:a=\"a\"><a:lumMod val=\"20000\"/><a:lumOff val=\"80000\"/><a:shade val=\"50000\"/><a:alpha val=\"30000\"/><a:tint val=\"0\"/></a:c>").unwrap();
        let node = |i: usize| root.children[i].clone();
        let base = || ShapeColor { rgb: "4472c4".into(), alpha: 1.0 };
        // Word's "lighter 80%": lumMod 20000, lumOff 80000.
        let light = transform(base(), &[node(0), node(1)]);
        assert_eq!(light.rgb, "dae3f3");
        assert_eq!(transform(base(), &[node(2)]).rgb, "2f528f");
        assert_eq!(transform(base(), &[node(3)]).alpha, 0.3);
        assert_eq!(transform(base(), &[node(4)]).rgb, "ffffff");
    }

    #[test]
    fn guides_evaluate_word_formulas() {
        let values = HashMap::from([("w".to_string(), 720.0), ("h".to_string(), 700.0)]);
        assert_eq!(guide("*/ 113 w 720", &values), Some(113.0));
        assert_eq!(guide("+- w 0 h", &values), Some(20.0));
        assert_eq!(guide("val 5", &values), Some(5.0));
        assert_eq!(guide("pin 0 900 720", &values), Some(720.0));
        assert_eq!(guide("*/ 1 2 0", &values), None);
        // Numbers that are not finite fail the formula; NaN as a `pin` bound panicked.
        assert_eq!(guide("pin NaN 5 10", &values), None);
        assert_eq!(guide("pin -inf 5 inf", &values), None);
        assert_eq!(guide("val NaN", &values), None);
    }

    #[test]
    fn presets_draw_their_outlines() {
        let (rect, plain) = preset_paths("rect", 10.0, 20.0, &HashMap::new());
        assert!(plain);
        assert_eq!(rect[0].steps[2], PathStep::Line(10.0, 20.0));
        let (plate, plain) = preset_paths("homePlate", 100.0, 20.0, &HashMap::new());
        assert!(!plain);
        // The point is half the height from the right edge.
        assert_eq!(plate[0].steps[1], PathStep::Line(90.0, 0.0));
        assert_eq!(plate[0].steps[2], PathStep::Line(100.0, 10.0));
        let (line, _) = preset_paths("line", 50.0, 0.0, &HashMap::new());
        assert!(!line[0].filled && line[0].stroked);
        // An unknown preset is its bounding box.
        assert!(preset_paths("wave", 5.0, 5.0, &HashMap::new()).1);
    }

    #[test]
    fn an_arc_ends_where_drawingml_puts_it() {
        let mut steps = vec![];
        // A quarter circle of radius 10 from the right of its center, clockwise.
        let end = arc(&mut steps, (20.0, 10.0), 10.0, 10.0, 0.0, 90.0);
        assert!((end.0 - 10.0).abs() < 1e-9 && (end.1 - 20.0).abs() < 1e-9, "{end:?}");
        assert_eq!(steps.len(), 1);
        // A hostile sweep draws one turn and ends where the whole sweep ends:
        // 1e20 degrees is a turn and 280 degrees more, at most eight pieces.
        for (sweep, pieces) in [(36_000.0, 4), (450.0, 5), (-1e20, 8)] {
            let mut steps = vec![];
            let end = arc(&mut steps, (20.0, 10.0), 10.0, 10.0, 0.0, sweep);
            assert_eq!(steps.len(), pieces, "{sweep}");
            let mut once = vec![];
            let expected = arc(&mut once, (20.0, 10.0), 10.0, 10.0, 0.0, sweep % 360.0);
            assert!((end.0 - expected.0).abs() < 1e-6 && (end.1 - expected.1).abs() < 1e-6, "{sweep}: {end:?} {expected:?}");
        }
        assert!(arc(&mut vec![], (1.0, 2.0), 10.0, 10.0, 0.0, f64::NAN) == (1.0, 2.0));
    }

    #[test]
    fn vml_values_read_as_word_writes_them() {
        assert_eq!(css_points("72pt"), Some(72.0));
        assert_eq!(css_points("1in"), Some(72.0));
        assert_eq!(css_points("96"), Some(72.0));
        assert_eq!(vml_color("#4f81bd [3204]").as_deref(), Some("4f81bd"));
        assert_eq!(vml_color("white").as_deref(), Some("ffffff"));
        assert_eq!(vml_fraction("32768f"), 0.5);
        assert_eq!(vml_insets("0,0,0,0"), [0.0; 4]);
        let style = css("position:absolute;margin-left:10pt; Z-INDEX:-5");
        assert_eq!(style.get("z-index").map(String::as_str), Some("-5"));
    }
}
