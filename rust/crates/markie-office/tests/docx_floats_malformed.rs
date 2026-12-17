//! Damaged or hostile floating objects (docx/drawing.rs): a file that holds
//! one opens, read-only, with every value it draws finite and bounded, and
//! nothing it holds is lost.
#[path = "common/docx_fixture.rs"]
mod docx_fixture;
use docx_fixture::*;

const WP: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const WPS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
const V: &str = "urn:schemas-microsoft-com:vml";
const O: &str = "urn:schemas-microsoft-com:office:office";
/// The 25,400,000 EMU a drawing's extent may have, in points.
const MAX_POINTS: f64 = 2000.0;

fn document(paragraphs: &str) -> String {
    format!(r#"<w:document xmlns:w="{W}" xmlns:r="{R}" xmlns:wp="{WP}" xmlns:a="{A}" xmlns:wps="{WPS}" xmlns:v="{V}" xmlns:o="{O}"><w:body>{paragraphs}</w:body></w:document>"#)
}
fn with_body(paragraphs: &str) -> DocxDocument {
    open(&fixture(|e| change_xml(e, "word/document.xml", |_| document(paragraphs))))
}

/// A paragraph holding a `wps` shape anchored to it, with `frame` placing it
/// and `geometry` drawing it.
fn anchored_shape(frame: &str, wrap: &str, geometry: &str) -> String {
    format!(
        r#"<w:p><w:r><w:t>Anchor</w:t></w:r><w:r><w:drawing><wp:anchor distT="0" distB="0" distL="0" distR="0" simplePos="0" relativeHeight="1" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/>{frame}<wp:extent cx="914400" cy="457200"/><wp:effectExtent l="0" t="0" r="0" b="0"/>{wrap}<wp:docPr id="1" name="Shape 1"/><wp:cNvGraphicFramePr/><a:graphic><a:graphicData uri="{WPS}"><wps:wsp><wps:cNvSpPr/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="457200"/></a:xfrm>{geometry}<a:solidFill><a:srgbClr val="4472C4"/></a:solidFill></wps:spPr><wps:bodyPr/></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r></w:p><w:p><w:r><w:t>After</w:t></w:r></w:p>"#
    )
}
const AT_ORIGIN: &str = r#"<wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>"#;
/// A custom shape with `guides` and the path `steps` after a move to its corner.
fn custom(guides: &str, steps: &str) -> String {
    format!(r#"<a:custGeom><a:avLst/><a:gdLst>{guides}</a:gdLst><a:pathLst><a:path w="100" h="100"><a:moveTo><a:pt x="0" y="0"/></a:moveTo>{steps}<a:close/></a:path></a:pathLst></a:custGeom>"#)
}
/// A plain DrawingML rectangle, so the file's drawings are read whatever else it holds.
fn shape() -> String {
    anchored_shape(AT_ORIGIN, "<wp:wrapNone/>", r#"<a:prstGeom prst="rect"><a:avLst/></a:prstGeom>"#)
}
fn vml_box(style: &str, text: &str) -> String {
    format!(r#"<w:p><w:r><w:t>Anchor</w:t></w:r><w:r><w:pict><v:shape id="Box1" style="{style}"><v:textbox><w:txbxContent><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:txbxContent></v:textbox></v:shape></w:pict></w:r></w:p>"#)
}

/// Every number a float draws with is finite and within Word's own limit.
fn assert_bounded(d: &DocxDocument) {
    let ok = |v: f64| v.is_finite() && v.abs() <= MAX_POINTS;
    for f in &d.floats {
        let (FloatTop::Page(top) | FloatTop::Paragraph(top)) = f.top;
        assert!(ok(f.left_points) && ok(top) && ok(f.width_points) && ok(f.height_points), "{f:?}");
        assert!(f.distance_points.iter().all(|v| ok(*v)), "{:?}", f.distance_points);
        for s in &f.shapes {
            assert!(ok(s.left_points) && ok(s.top_points) && ok(s.width_points) && ok(s.height_points), "{s:?}");
            for step in s.paths.iter().flat_map(|p| &p.steps) {
                let values: Vec<f64> = match *step {
                    PathStep::Move(x, y) | PathStep::Line(x, y) => vec![x, y],
                    PathStep::Cubic(p) => p.to_vec(),
                    PathStep::Close => vec![],
                };
                assert!(values.iter().all(|v| ok(*v)), "{step:?}");
            }
        }
    }
}

#[test]
fn a_guide_that_is_not_a_number_does_not_stop_the_file_opening() {
    // `pin` clamps its middle value between the other two; NaN as a bound panicked.
    for formula in ["pin NaN 5 10", "pin 0 5 NaN", "pin NaN NaN NaN", "pin -inf 5 inf", "*/ inf 1 1", "+- NaN 0 0"] {
        let guides = format!(r#"<a:gd name="g" fmla="{formula}"/>"#);
        let d = with_body(&anchored_shape(AT_ORIGIN, "<wp:wrapNone/>", &custom(&guides, r#"<a:lnTo><a:pt x="g" y="100"/></a:lnTo>"#)));
        assert_eq!(d.floats.len(), 1, "{formula}");
        assert_eq!(d.locked, [LockedContent::Shape]);
        assert_bounded(&d);
    }
}

#[test]
fn an_arc_of_many_turns_draws_its_last_turn_once() {
    // 100 full turns of a circle: one turn is drawn, in four quarter pieces.
    let d = with_body(&anchored_shape(AT_ORIGIN, "<wp:wrapNone/>", &custom("", r#"<a:arcTo wR="50" hR="50" stAng="0" swAng="2160000000"/>"#)));
    let steps = &d.floats[0].shapes[0].paths[0].steps;
    assert!(steps.len() <= 2 + 8, "{} steps", steps.len());
    assert_bounded(&d);
}

#[test]
fn a_huge_or_broken_arc_sweep_opens_at_once() {
    // A sweep of 1e20 sixty-thousandths of a degree ran its unwinding loop
    // trillions of times; 6e13 asked for about 11 million pieces.
    for (start, sweep) in [("0", "1e20"), ("0", "-6e13"), ("1e300", "5400000"), ("0", "inf"), ("0", "NaN"), ("NaN", "5400000")] {
        let arc = format!(r#"<a:arcTo wR="50" hR="50" stAng="{start}" swAng="{sweep}"/>"#);
        let d = with_body(&anchored_shape(AT_ORIGIN, "<wp:wrapNone/>", &custom("", &arc)));
        assert_eq!(d.floats.len(), 1, "{start} {sweep}");
        let steps: usize = d.floats[0].shapes[0].paths.iter().map(|p| p.steps.len()).sum();
        assert!(steps <= 2 + 8, "{start} {sweep}: {steps} steps");
        assert_bounded(&d);
    }
}

#[test]
fn huge_or_broken_positions_and_points_are_held_to_words_limit() {
    let frames = [
        // A top far below the paragraph made the room kept above it infinite.
        (r#"<wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>1e300</wp:posOffset></wp:positionV>"#, "<wp:wrapTopAndBottom/>"),
        (r#"<wp:positionH relativeFrom="page"><wp:posOffset>-1e300</wp:posOffset></wp:positionH><wp:positionV relativeFrom="page"><wp:posOffset>1e400</wp:posOffset></wp:positionV>"#, "<wp:wrapNone/>"),
        (r#"<wp:positionH relativeFrom="margin"><wp14:pctPosHOffset xmlns:wp14="http://schemas.microsoft.com/office/word/2010/wordprocessingDrawing">1e300</wp14:pctPosHOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>"#, "<wp:wrapSquare wrapText=\"bothSides\"/>"),
    ];
    for (frame, wrap) in frames {
        let d = with_body(&anchored_shape(frame, wrap, r#"<a:prstGeom prst="rect"><a:avLst/></a:prstGeom>"#));
        assert_eq!(d.floats.len(), 1, "{frame}");
        assert_bounded(&d);
    }
    // Points and distances far outside the shape.
    let far = anchored_shape(AT_ORIGIN, "<wp:wrapTopAndBottom/>", &custom("", r#"<a:lnTo><a:pt x="1e300" y="-1e300"/></a:lnTo><a:cubicBezTo><a:pt x="1e308" y="0"/><a:pt x="0" y="1e308"/><a:pt x="100" y="100"/></a:cubicBezTo>"#))
        .replace(r#"distB="0""#, r#"distB="1e300""#);
    let d = with_body(&far);
    assert_eq!(d.floats.len(), 1);
    assert_bounded(&d);
    // A preset shape's adjustment.
    let d = with_body(&anchored_shape(AT_ORIGIN, "<wp:wrapNone/>", r#"<a:prstGeom prst="roundRect"><a:avLst><a:gd name="adj" fmla="val 1e300"/></a:avLst></a:prstGeom>"#));
    assert_bounded(&d);
    // A Word 2007 box placed far off its paragraph, beside a DrawingML shape.
    let d = with_body(&format!("{}{}", vml_box("position:absolute;margin-left:1e300pt;margin-top:1e300pt;width:144pt;height:72pt;z-index:1", "Far"), shape()));
    assert_eq!(d.floats.len(), 2);
    assert_bounded(&d);
}

#[test]
fn a_word_2007_z_order_at_the_ends_of_its_range_opens() {
    // Word adds 2^40 to a VML z-index to order it among DrawingML objects.
    let d = with_body(&format!(
        "{}{}{}",
        vml_box("position:absolute;margin-left:0;margin-top:0;width:144pt;height:72pt;z-index:9223372036854775807", "Front"),
        vml_box("position:absolute;margin-left:0;margin-top:0;width:144pt;height:72pt;z-index:-9223372036854775808", "Back"),
        shape()
    ));
    let by_text = |t: &str| d.floats.iter().find(|f| f.shapes[0].text.is_some() && float_text(&d, f) == [t]).unwrap_or_else(|| panic!("no box {t:?}"));
    let (front, back) = (by_text("Front"), by_text("Back"));
    assert!(!front.behind_text && back.behind_text);
    assert!(front.z_order > back.z_order);
}

/// The text of a float's first shape's box.
fn float_text(d: &DocxDocument, f: &FloatingObject) -> Vec<String> {
    let text = f.shapes[0].text.as_ref().expect("a text box");
    text.blocks.iter().map(|b| if let Block::Paragraph(id) = b { d.paragraph(id).expect("a box paragraph").text.clone() } else { "<table>".into() }).collect()
}

#[test]
fn a_word_2007_text_box_with_no_drawingml_in_the_file_keeps_its_text() {
    // No w:drawing at all: the picture reader finds nothing amiss, yet the
    // box's text is not the paragraph's.
    let d = with_body(&vml_box("position:absolute;margin-left:0;margin-top:0;width:144pt;height:72pt;z-index:1", "Inside the box"));
    assert_eq!(d.locked, [LockedContent::TextBox]);
    assert_eq!(d.floats.len(), 1);
    assert_eq!(float_text(&d, &d.floats[0]), ["Inside the box"]);
    assert_eq!(d.paragraphs.iter().filter(|p| p.text.contains("Inside the box")).count(), 1);
    // An inline box (no absolute position) too.
    let d = with_body(&vml_box("width:144pt;height:72pt", "Inline box"));
    assert_eq!(d.floats.len(), 1);
    assert_eq!(float_text(&d, &d.floats[0]), ["Inline box"]);
}

#[test]
fn a_word_2007_text_box_beside_an_editable_inline_picture_keeps_its_text_and_the_picture() {
    let pictured = apply(&create_docx("Hello\nWorld").unwrap(), &[image(InsertAt::Start, 40.0, 20.0)]);
    let bytes = export(&pictured);
    let boxed = swap_part(&bytes, "word/document.xml", |x| {
        let at = x.rfind("<w:sectPr").unwrap();
        let x = format!("{}{}{}", &x[..at], vml_box("position:absolute;margin-left:0;margin-top:0;width:144pt;height:72pt;z-index:1", "Beside a picture"), &x[at..]);
        x.replacen("<w:document ", &format!(r#"<w:document xmlns:v="{V}" xmlns:o="{O}" "#), 1)
    });
    let d = open(&boxed);
    assert!(d.can_edit);
    assert_eq!(d.floats.len(), 1);
    assert_eq!(float_text(&d, &d.floats[0]), ["Beside a picture"]);
    // The picture is still shown under the identity it is edited by, which finds its bytes.
    assert_eq!(d.images.iter().map(|i| &i.id).collect::<Vec<_>>(), open(&bytes).images.iter().map(|i| &i.id).collect::<Vec<_>>());
    assert!(reopen(&apply(&d, &[Operation::DeleteImage { image_id: d.images[0].id.clone() }])).images.is_empty());
    assert!(!get_docx_image_bytes(&d, &d.images[0].id).unwrap().is_empty());
    assert_eq!(export(&d), boxed);
}

#[test]
fn an_editable_file_with_a_horizontal_rule_stays_editable_and_unchanged() {
    // A VML horizontal rule is the one w:pict an editable file may hold.
    let pictured = apply(&create_docx("Hello\nWorld").unwrap(), &[image(InsertAt::Start, 40.0, 20.0)]);
    let bytes = export(&pictured);
    let ruled = swap_part(&bytes, "word/document.xml", |x| {
        let at = x.rfind("<w:sectPr").unwrap();
        let rule = r#"<w:p><w:r><w:pict><v:rect o:hr="t" o:hralign="center" o:hrstd="t" style="width:100%"/></w:pict></w:r></w:p>"#;
        let x = format!("{}{}{}", &x[..at], rule, &x[at..]);
        x.replacen("<w:document ", &format!(r#"<w:document xmlns:v="{V}" xmlns:o="{O}" "#), 1)
    });
    let d = open(&ruled);
    let editable = open(&bytes);
    assert!(d.can_edit && editable.can_edit, "{:?}", d.diagnostics);
    assert!(d.floats.is_empty());
    assert_eq!(d.images.iter().map(|i| &i.id).collect::<Vec<_>>(), editable.images.iter().map(|i| &i.id).collect::<Vec<_>>());
}
