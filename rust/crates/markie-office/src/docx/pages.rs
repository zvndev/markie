//! How a Word file lays out on pages, for the Word view's Page view
//! (ENG-9525, lane P): each section's paper, margins, columns and start, its
//! page numbers and borders, and its headers and footers with the fields
//! that show the page number.
//!
//! Display only, like display.rs: nothing here is written back, and nothing
//! that edits the document reads it. Each reader is lenient: a header part
//! that does not parse costs that header, not the file.

use super::display::{border_set, format_number, paragraph_display, run_display, table_layout, twips_points};
use super::edit::{docx_inline_text, is_word, own, section_page_layout, val, word_child};
use super::parts::{DOCX_R, DOCX_R_STRICT, StyleResolver, docx_part_source, docx_relationship_targets, read_docx_run_style, related_docx_part};
use super::{State, display_blocks, runs_once};
use crate::model::*;
use crate::xml::{XmlElement, parse_xml, xml_descendants};
use std::collections::{HashMap, HashSet};

const VML: &str = "urn:schemas-microsoft-com:vml";

/// The page number as Word draws it in `format` (`w:pgNumType w:fmt`).
pub fn format_page_number(n: u32, format: Option<&str>) -> String {
    format_number(n, format.unwrap_or("decimal"))
}

/// The body's sections, their headers and footers, and the page color.
/// `body_blocks` are the body's blocks as `RichDocument::blocks` lists them.
pub(crate) fn read_page_setup(state: &State, root: &XmlElement, body_blocks: &[&XmlElement], resolver: &StyleResolver) -> PageSetup {
    let targets = docx_relationship_targets(state);
    let mut setup = PageSetup::default();
    let mut parts: HashMap<String, usize> = HashMap::new();
    let mut headers = StorySet::default();
    let mut footers = StorySet::default();
    let mut read = |properties: &XmlElement, end: usize, setup: &mut PageSetup| {
        // Headers and footers a section leaves out are the previous section's.
        for reference in properties.children.iter().filter(|n| is_word(n, "headerReference") || is_word(n, "footerReference")) {
            let set = if is_word(reference, "headerReference") { &mut headers } else { &mut footers };
            let id = reference.attributes.iter().find(|a| a.local_name == "id" && (a.namespace == DOCX_R || a.namespace == DOCX_R_STRICT)).map(|a| a.value.as_str());
            let story = id.and_then(|id| targets.get(id)).and_then(|part| match parts.get(part) {
                Some(&index) => Some(index),
                None => {
                    let story = read_story(state, part, resolver)?;
                    setup.stories.push(story);
                    parts.insert(part.clone(), setup.stories.len() - 1);
                    Some(setup.stories.len() - 1)
                }
            });
            match own(Some(reference), "type") {
                Some("first") => set.first = story,
                Some("even") => set.even = story,
                _ => set.default = story,
            }
        }
        setup.sections.push(section(properties, end, headers, footers, resolver));
    };
    for (i, block) in body_blocks.iter().enumerate() {
        if let Some(properties) = word_child(word_child(Some(block), "pPr"), "sectPr").filter(|_| is_word(block, "p")) {
            read(properties, i + 1, &mut setup);
        }
    }
    let last = word_child(word_child(Some(root), "body"), "sectPr");
    match last {
        Some(properties) => read(properties, body_blocks.len(), &mut setup),
        // A body with no final section properties is one Letter page section.
        None => setup.sections.push(Section { end: body_blocks.len(), layout: DEFAULT_PAGE_LAYOUT, header_points: 36.0, footer_points: 36.0, ..Default::default() }),
    }
    if let Some(last) = setup.sections.last_mut() {
        last.end = body_blocks.len();
    }
    let settings = related_docx_part(state, "settings").ok().flatten().and_then(|name| docx_part_source(state, &name).ok().flatten()).and_then(|s| parse_xml(&s).ok());
    setup.even_and_odd = word_child(settings.as_ref(), "evenAndOddHeaders").is_some_and(|n| !matches!(val(Some(n)), Some("0" | "false" | "off")));
    setup.color = own(word_child(Some(root), "background"), "color").filter(|c| c.len() == 6 && c.bytes().all(|b| b.is_ascii_hexdigit())).map(str::to_ascii_uppercase);
    setup
}

/// Word's most columns, and the narrowest it lets one be.
const MOST_COLUMNS: u32 = 45;
const LEAST_COLUMN_POINTS: f64 = 36.0;
/// The largest page number a section may start at, as lane R holds note
/// numbers: a file's start near `u32::MAX` would leave no room to count.
const LARGEST_PAGE_START: u32 = 32767;

fn twips(node: Option<&XmlElement>, name: &str) -> Option<f64> {
    own(node, name).and_then(twips_points)
}

fn section(properties: &XmlElement, end: usize, headers: StorySet, footers: StorySet, resolver: &StyleResolver) -> Section {
    let margins = word_child(Some(properties), "pgMar");
    let columns = word_child(Some(properties), "cols");
    let on = |node: Option<&XmlElement>| node.is_some_and(|n| !matches!(val(Some(n)), Some("0" | "false" | "off")));
    let count = own(columns, "num").and_then(|n| n.parse::<u32>().ok()).unwrap_or(1).clamp(1, MOST_COLUMNS);
    let equal = !matches!(own(columns, "equalWidth"), Some("0" | "false" | "off"));
    // Word allows 45 columns, each at least half an inch: a file's longer
    // list, or a column of no width, would lay text out a pixel wide.
    let widths: Vec<(f64, f64)> = if equal {
        Vec::new()
    } else {
        columns.map_or(Vec::new(), |c| {
            c.children
                .iter()
                .filter(|n| is_word(n, "col"))
                .take(MOST_COLUMNS as usize)
                .map(|n| (twips(Some(n), "w").unwrap_or(0.0).max(LEAST_COLUMN_POINTS), twips(Some(n), "space").unwrap_or(0.0).max(0.0)))
                .collect()
        })
    };
    let borders = word_child(Some(properties), "pgBorders").map(|node| PageBorders {
        borders: border_set(Some(node), resolver.theme()),
        from_text: own(Some(node), "offsetFrom") == Some("text"),
        first_only: own(Some(node), "display") == Some("firstPage"),
        not_first: own(Some(node), "display") == Some("notFirstPage"),
    });
    let numbers = word_child(Some(properties), "pgNumType");
    Section {
        end,
        layout: section_page_layout(Some(properties)),
        header_points: twips(margins, "header").unwrap_or(36.0).max(0.0),
        footer_points: twips(margins, "footer").unwrap_or(36.0).max(0.0),
        start: match val(word_child(Some(properties), "type")) {
            Some("continuous") => SectionStart::Continuous,
            Some("evenPage") => SectionStart::EvenPage,
            Some("oddPage") => SectionStart::OddPage,
            Some("nextColumn") => SectionStart::NextColumn,
            _ => SectionStart::NextPage,
        },
        columns: Columns {
            count: if widths.is_empty() { count } else { widths.len() as u32 },
            space_points: twips(columns, "space").unwrap_or(36.0).max(0.0),
            separator: own(columns, "sep").is_some_and(|v| !matches!(v, "0" | "false" | "off")),
            widths,
        },
        title_page: on(word_child(Some(properties), "titlePg")),
        number_start: own(numbers, "start").and_then(|n| n.parse::<u32>().ok()).map(|n| n.min(LARGEST_PAGE_START)),
        number_format: own(numbers, "fmt").map(str::to_string),
        headers,
        footers,
        borders: borders.filter(|b| !b.borders.is_empty()),
    }
}

/// A header or footer part, read for display.
fn read_story(state: &State, part: &str, resolver: &StyleResolver) -> Option<Story> {
    let source = docx_part_source(state, part).ok().flatten()?;
    let root = parse_xml(&source).ok()?;
    if !is_word(&root, "hdr") && !is_word(&root, "ftr") {
        return None;
    }
    let key = part.rsplit('/').next().unwrap_or(part).trim_end_matches(".xml").to_string();
    let mut story = Story { watermark: watermark(&root), ..Default::default() };
    let mut count = 0;
    let mut next_id = |kind: &str| {
        count += 1;
        format!("story~{key}~{kind}{count}")
    };
    for block in display_blocks(&root) {
        if is_word(block, "p") {
            let paragraph = story_paragraph(resolver, block, next_id("p"), &[], &[], &mut story.fields);
            story.blocks.push(Block::Paragraph(paragraph.id.clone()));
            story.paragraphs.push(paragraph);
        } else if is_word(block, "tbl") {
            let layout = table_layout(resolver, block);
            let id = next_id("t");
            let rows = block
                .children
                .iter()
                .filter(|n| is_word(n, "tr"))
                .zip(&layout.cells)
                .map(|(row, cells)| TableRow {
                    cells: row
                        .children
                        .iter()
                        .filter(|n| is_word(n, "tc"))
                        .zip(cells)
                        .map(|(cell, (display, paragraph_layers, run_layers))| {
                            let mut ids = Vec::new();
                            for p in cell.children.iter().filter(|n| is_word(n, "p")) {
                                let paragraph = story_paragraph(resolver, p, next_id("p"), paragraph_layers, run_layers, &mut story.fields);
                                ids.push(paragraph.id.clone());
                                story.paragraphs.push(paragraph);
                            }
                            TableCell { paragraph_ids: ids, display: display.clone(), ..Default::default() }
                        })
                        .collect(),
                })
                .collect();
            story.blocks.push(Block::Table(id.clone()));
            story.tables.push(Table { id, rows, locked: true, display: layout.table.clone() });
        }
    }
    Some(story)
}

fn page_field(instruction: &str) -> Option<PageField> {
    match instruction.split_whitespace().next()?.to_ascii_uppercase().as_str() {
        "PAGE" => Some(PageField::Page),
        "NUMPAGES" => Some(PageField::NumPages),
        "SECTIONPAGES" => Some(PageField::SectionPages),
        _ => None,
    }
}

/// The runs that hold a page-number field's result, each with its field and
/// whether it is the field's first run with text. Complex fields
/// (`w:fldChar`, `w:instrText`) and simple ones (`w:fldSimple`).
fn field_runs(paragraph: &XmlElement, runs: &[&XmlElement]) -> HashMap<usize, (PageField, bool)> {
    let mut out = HashMap::new();
    let mut seen: HashSet<usize> = HashSet::new();
    for simple in xml_descendants(paragraph).into_iter().filter(|n| is_word(n, "fldSimple")) {
        let Some(field) = own(Some(simple), "instr").and_then(page_field) else { continue };
        let mut first = true;
        for run in xml_descendants(simple).into_iter().filter(|n| is_word(n, "r")) {
            out.insert(run.start, (field, first));
            first = false;
        }
    }
    // A stack of open fields: the instruction so far, and whether the result has started.
    let mut stack: Vec<(String, bool, bool)> = Vec::new();
    for run in runs {
        let mut texts = false;
        for child in &run.children {
            if is_word(child, "fldChar") {
                match own(Some(child), "fldCharType") {
                    Some("begin") => stack.push((String::new(), false, true)),
                    Some("separate") => {
                        if let Some(top) = stack.last_mut() {
                            top.1 = true;
                        }
                    }
                    Some("end") => {
                        stack.pop();
                    }
                    _ => {}
                }
            } else if is_word(child, "instrText") {
                if let Some(top) = stack.last_mut().filter(|t| !t.1) {
                    top.0.push_str(&child.text);
                }
            } else if is_word(child, "t") {
                texts = true;
            }
        }
        if let Some(top) = stack.last_mut().filter(|t| t.1)
            && texts
            && let Some(field) = page_field(&top.0)
            && seen.insert(run.start)
        {
            out.insert(run.start, (field, top.2));
            top.2 = false;
        }
    }
    out
}

/// One paragraph of a header or footer, with its looks. A page-number
/// field's first run is listed in `fields`; its later runs are emptied, so
/// the view writes the number once.
fn story_paragraph(resolver: &StyleResolver, p: &XmlElement, id: String, table_paragraph: &[&XmlElement], table_run: &[&XmlElement], fields: &mut Vec<(String, PageField)>) -> Paragraph {
    let ppr = word_child(Some(p), "pPr");
    let style_id = val(word_child(ppr, "pStyle")).map(str::to_string);
    let inherited = if table_paragraph.is_empty() { resolver.paragraph(style_id.as_deref()) } else { resolver.paragraph_in_table(style_id.as_deref(), table_paragraph) };
    let nodes = runs_once(p);
    let marked = field_runs(p, &nodes);
    let runs: Vec<Run> = nodes
        .iter()
        .enumerate()
        .map(|(j, r)| {
            let props = word_child(Some(r), "rPr");
            let character = val(word_child(props, "rStyle"));
            let mut text = docx_inline_text(r, false);
            let run_id = format!("{id}:r{j}");
            match marked.get(&r.start) {
                Some((field, true)) => fields.push((run_id.clone(), *field)),
                Some((_, false)) => text.clear(),
                None => {}
            }
            let style = read_docx_run_style(props);
            let resolved = resolver.run_with(table_run, style_id.as_deref(), character, &style, props, &text);
            let display = run_display(resolver, table_run, style_id.as_deref(), character, props);
            Run { id: run_id, text, style, resolved_style: Some(resolved), can_edit: false, hyperlink_id: None, target: None, page_breaks: vec![], display }
        })
        .collect();
    let mut layers = resolver.paragraph_layers(style_id.as_deref(), table_paragraph);
    layers.extend(ppr);
    let spacing = word_child(ppr, "spacing");
    let number = |name: &str, divisor: f64| own(spacing, name).and_then(|t| t.parse::<f64>().ok()).filter(|v| v.is_finite() && *v >= 0.0).map(|v| v / divisor);
    let rule = own(spacing, "lineRule");
    Paragraph {
        id,
        text: runs.iter().map(|r| r.text.as_str()).collect(),
        alignment: val(word_child(ppr, "jc")).map(str::to_string).or(inherited.alignment.flatten()),
        spacing_before_points: number("before", 20.0).or(inherited.spacing_before_points.flatten()),
        spacing_after_points: number("after", 20.0).or(inherited.spacing_after_points.flatten()),
        line_spacing_multiple: if rule.is_none_or(|r| r == "auto") { number("line", 240.0).or(inherited.line_spacing_multiple.flatten()) } else { None },
        style_id,
        runs,
        locked: true,
        display: paragraph_display(&layers, resolver.theme()),
        ..Default::default()
    }
}

/// A VML length in points: `468pt`, `6.5in`, `2cm`, `100px` or a bare number of points.
fn vml_points(raw: &str) -> Option<f64> {
    let raw = raw.trim();
    let (number, scale) = [("pt", 1.0), ("in", 72.0), ("cm", 72.0 / 2.54), ("mm", 72.0 / 25.4), ("px", 0.75)]
        .iter()
        .find_map(|(unit, scale)| raw.strip_suffix(unit).map(|n| (n, *scale)))
        .unwrap_or((raw, 1.0));
    number.trim().parse::<f64>().ok().filter(|v| v.is_finite()).map(|v| v * scale)
}

/// VML's named colors Word writes for watermarks, and `#rrggbb`.
fn vml_color(raw: &str) -> Option<String> {
    let raw = raw.split_whitespace().next()?.trim_start_matches('#');
    let named = match raw.to_ascii_lowercase().as_str() {
        "silver" => "C0C0C0",
        "gray" | "grey" => "808080",
        "black" => "000000",
        "white" => "FFFFFF",
        "red" => "FF0000",
        "blue" => "0000FF",
        "navy" => "000080",
        "green" => "008000",
        _ => "",
    };
    if !named.is_empty() {
        return Some(named.to_string());
    }
    let hex = match raw.len() {
        3 => raw.chars().flat_map(|c| [c, c]).collect(),
        6 => raw.to_string(),
        _ => return None,
    };
    hex.bytes().all(|b| b.is_ascii_hexdigit()).then(|| hex.to_ascii_uppercase())
}

/// Word's text watermark: a VML WordArt shape (`v:textpath`) in a header.
fn watermark(root: &XmlElement) -> Option<Watermark> {
    let shape = xml_descendants(root).into_iter().find(|n| n.namespace == VML && n.children.iter().any(|c| c.namespace == VML && c.local_name == "textpath" && c.plain("string").is_some()))?;
    let path = shape.children.iter().find(|c| c.namespace == VML && c.local_name == "textpath")?;
    let style: HashMap<&str, &str> = shape.plain("style").unwrap_or("").split(';').filter_map(|p| p.split_once(':')).map(|(k, v)| (k.trim(), v.trim())).collect();
    let font = path.plain("style").unwrap_or("").split(';').filter_map(|p| p.split_once(':')).find(|(k, _)| k.trim() == "font-family").map(|(_, v)| v.trim().trim_matches(|c| c == '"' || c == '\'').to_string());
    let opacity = shape
        .children
        .iter()
        .find(|c| c.namespace == VML && c.local_name == "fill")
        .and_then(|f| f.plain("opacity"))
        .and_then(|o| match o.strip_suffix('f') {
            Some(fixed) => fixed.parse::<f64>().ok().map(|v| v / 65536.0),
            None => o.parse::<f64>().ok(),
        })
        .filter(|o| o.is_finite())
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);
    Some(Watermark {
        text: path.plain("string")?.to_string(),
        font_family: font.filter(|f| !f.is_empty()),
        color: shape.plain("fillcolor").and_then(vml_color),
        opacity,
        rotation: style.get("rotation").and_then(|r| r.parse::<f64>().ok()).filter(|r| r.is_finite()).unwrap_or(0.0),
        width_points: style.get("width").and_then(|w| vml_points(w)).unwrap_or(0.0),
        height_points: style.get("height").and_then(|h| vml_points(h)).unwrap_or(0.0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vml_lengths_and_colors() {
        assert_eq!(vml_points("468pt"), Some(468.0));
        assert_eq!(vml_points("1in"), Some(72.0));
        assert_eq!(vml_points("12"), Some(12.0));
        assert_eq!(vml_color("silver"), Some("C0C0C0".into()));
        assert_eq!(vml_color("#d8d8d8 [2732]"), Some("D8D8D8".into()));
        assert_eq!(vml_color("#abc"), Some("AABBCC".into()));
        assert_eq!(vml_color("fill darken(118)"), None);
    }

    #[test]
    fn page_fields_by_their_instruction() {
        assert_eq!(page_field(" PAGE   \\* MERGEFORMAT "), Some(PageField::Page));
        assert_eq!(page_field("NUMPAGES"), Some(PageField::NumPages));
        assert_eq!(page_field(" sectionpages "), Some(PageField::SectionPages));
        assert_eq!(page_field("DATE"), None);
        assert_eq!(format_page_number(4, Some("lowerRoman")), "iv");
        assert_eq!(format_page_number(4, None), "4");
    }
}
