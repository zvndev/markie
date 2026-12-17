//! What Word draws that Markie shows but does not edit yet: run effects
//! (strike, highlight, raised text, capitals), paragraph indents, borders and
//! shading, list markers in the list's own format, and table grids, borders
//! and shading from table styles.
//!
//! Display only. Nothing here is written back: a file still saves its
//! original bytes unless the user edits it, and edits never read these
//! values. Each reader is lenient where the editing readers are strict, since
//! a wrong guess here costs a look, not a file.

use super::State;
use super::edit::{is_word, own, val, word_child};
use super::parts::{StyleResolver, ThemeResolver, docx_part_source, related_docx_part};
use crate::model::{Border, BorderStyle, Borders, CellDisplay, DropCap, Indent, LineRule, ListMarker, ParagraphDisplay, RunDisplay, TabAlign, TabLeader, TabStop, TableDisplay, TextEffect, VerticalAlign};
use crate::xml::{XmlElement, parse_xml};
use std::collections::HashMap;

/// A WordprocessingML measure in points: twentieths of a point, or a
/// universal measure (`12pt`, `0.5in`) in Strict files.
pub(crate) fn twips_points(raw: &str) -> Option<f64> {
    let raw = raw.trim();
    let units = [("pt", 1.0), ("in", 72.0), ("cm", 72.0 / 2.54), ("mm", 72.0 / 25.4), ("pc", 12.0), ("pi", 12.0)];
    for (suffix, scale) in units {
        if let Some(number) = raw.strip_suffix(suffix) {
            return number.parse::<f64>().ok().filter(|v| v.is_finite()).map(|v| v * scale);
        }
    }
    raw.parse::<f64>().ok().filter(|v| v.is_finite() && v.abs() < 1.0e7).map(|v| v / 20.0)
}

fn on(node: &XmlElement) -> bool {
    !["false", "0", "off"].contains(&val(Some(node)).unwrap_or("true"))
}

fn hex(raw: &str) -> Option<String> {
    (raw.len() == 6 && raw.bytes().all(|b| b.is_ascii_hexdigit())).then(|| raw.to_ascii_uppercase())
}

/// A color attribute pair (`w:color`/`w:themeColor`, `w:fill`/`w:themeFill`).
fn color_of(node: &XmlElement, literal: &str, theme_attr: &str, theme: &ThemeResolver) -> Option<String> {
    if let Some(token) = own(Some(node), theme_attr) {
        let tint = own(Some(node), &format!("{theme_attr}Tint"));
        let shade = own(Some(node), &format!("{theme_attr}Shade"));
        if let Some(color) = theme.scheme_color(token, tint, shade) {
            return Some(color.to_ascii_uppercase());
        }
    }
    own(Some(node), literal).and_then(hex)
}

/// `w:shd`: the fill Word paints, with pattern percentages mixed in.
pub(crate) fn shading(node: Option<&XmlElement>, theme: &ThemeResolver) -> Option<Option<String>> {
    let node = node?;
    let pattern = val(Some(node)).unwrap_or("clear");
    let fill = color_of(node, "fill", "themeFill", theme);
    let color = color_of(node, "color", "themeColor", theme).or_else(|| (own(Some(node), "color") == Some("auto")).then(|| "000000".to_string()));
    Some(match pattern {
        "nil" => None,
        "solid" => color,
        p if p.starts_with("pct") => {
            let percent: f64 = p[3..].parse().unwrap_or(0.0);
            let base = fill.clone().unwrap_or_else(|| "FFFFFF".into());
            let ink = color.unwrap_or_else(|| "000000".into());
            Some(mix(&base, &ink, percent / 100.0))
        }
        _ => fill,
    })
}

fn mix(base: &str, ink: &str, amount: f64) -> String {
    let channel = |s: &str, i: usize| u8::from_str_radix(&s[i..i + 2], 16).unwrap_or(0) as f64;
    (0..3).map(|c| format!("{:02X}", (channel(base, c * 2) * (1.0 - amount) + channel(ink, c * 2) * amount).round() as u8)).collect()
}

fn highlight(name: &str) -> Option<Option<String>> {
    let rgb = match name {
        "none" => return Some(None),
        "black" => "000000",
        "blue" => "0000FF",
        "cyan" => "00FFFF",
        "green" => "00FF00",
        "magenta" => "FF00FF",
        "red" => "FF0000",
        "yellow" => "FFFF00",
        "white" => "FFFFFF",
        "darkBlue" => "000080",
        "darkCyan" => "008080",
        "darkGreen" => "008000",
        "darkMagenta" => "800080",
        "darkRed" => "800000",
        "darkYellow" => "808000",
        "darkGray" => "808080",
        "lightGray" => "C0C0C0",
        _ => return None,
    };
    Some(Some(rgb.into()))
}

/// One border edge. `Some(None)` is an explicit `nil`/`none` that clears an
/// inherited edge.
fn border(node: Option<&XmlElement>, theme: &ThemeResolver) -> Option<Option<Border>> {
    let node = node?;
    let kind = val(Some(node)).unwrap_or("nil");
    if matches!(kind, "nil" | "none") {
        return Some(None);
    }
    let style = match kind {
        "double" | "triple" | "thinThickSmallGap" | "thickThinSmallGap" | "thinThickMediumGap" | "thickThinMediumGap" | "thinThickLargeGap" | "thickThinLargeGap" => BorderStyle::Double,
        "dotted" | "dotDash" | "dotDotDash" => BorderStyle::Dotted,
        "dashed" | "dashSmallGap" | "dashDotStroked" => BorderStyle::Dashed,
        _ => BorderStyle::Single,
    };
    // Eighths of a point, 2 to 96 (ECMA-376 17.3.4); art borders are wider.
    let size = own(Some(node), "sz").and_then(|s| s.parse::<f64>().ok()).unwrap_or(4.0).clamp(2.0, 96.0) / 8.0;
    let width_points = if style == BorderStyle::Double { (size * 3.0).max(1.5) } else { size };
    let space_points = own(Some(node), "space").and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0).clamp(0.0, 31.0);
    let color = color_of(node, "color", "themeColor", theme);
    Some(Some(Border { style, width_points, space_points, color }))
}

/// One border container on its own (`w:pgBorders`).
pub(crate) fn border_set(node: Option<&XmlElement>, theme: &ThemeResolver) -> Borders {
    let mut out = Borders::default();
    merge_borders(&mut out, node, theme);
    out
}

/// Layer one border container (`w:pBdr`, `w:tblBorders`, `w:tcBorders`).
fn merge_borders(into: &mut Borders, node: Option<&XmlElement>, theme: &ThemeResolver) {
    let Some(node) = node else { return };
    let sides: [(&[&str], &mut Option<Border>); 6] = [
        (&["top"], &mut into.top),
        (&["left", "start"], &mut into.left),
        (&["bottom"], &mut into.bottom),
        (&["right", "end"], &mut into.right),
        (&["between", "insideH"], &mut into.between),
        (&["bar", "insideV"], &mut into.vertical),
    ];
    for (names, slot) in sides {
        for name in names {
            if let Some(edge) = border(word_child(Some(node), name), theme) {
                *slot = edge;
            }
        }
    }
}

// ---- runs ----

const TOGGLES: [&str; 9] = ["strike", "dstrike", "caps", "smallCaps", "vanish", "outline", "shadow", "emboss", "imprint"];

#[derive(Default)]
struct RunLayer {
    toggles: [Option<bool>; 9],
    background: Option<Option<String>>,
    shading: Option<Option<String>>,
    vertical: Option<Option<VerticalAlign>>,
    raise: Option<f64>,
    spacing: Option<f64>,
    scale: Option<f64>,
    kern: Option<f64>,
    /// `w:u`'s own color; `Some(None)` is an underline in the text color.
    underline_color: Option<Option<String>>,
}

fn run_layer(props: Option<&XmlElement>, theme: &ThemeResolver) -> RunLayer {
    let mut layer = RunLayer::default();
    let Some(props) = props else { return layer };
    for (i, name) in TOGGLES.iter().enumerate() {
        layer.toggles[i] = word_child(Some(props), name).map(on);
    }
    layer.background = val(word_child(Some(props), "highlight")).and_then(highlight);
    layer.shading = shading(word_child(Some(props), "shd"), theme);
    layer.vertical = val(word_child(Some(props), "vertAlign")).map(|v| match v {
        "superscript" => Some(VerticalAlign::Superscript),
        "subscript" => Some(VerticalAlign::Subscript),
        _ => None,
    });
    layer.raise = val(word_child(Some(props), "position")).and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite()).map(|v| (v / 2.0).clamp(-200.0, 200.0));
    // Twentieths of a point (ECMA-376 17.3.2.35), or a universal measure in Strict files.
    layer.spacing = val(word_child(Some(props), "spacing")).and_then(twips_points).map(|v| v.clamp(-80.0, 80.0));
    // A percentage, 1 to 600 (17.3.2.43); Strict files may write "150%".
    layer.scale = val(word_child(Some(props), "w")).and_then(|v| v.trim_end_matches('%').parse::<f64>().ok()).filter(|v| v.is_finite()).map(|v| v.clamp(1.0, 600.0));
    // Half-points: kern at this size and above (17.3.2.19); 0 turns kerning off.
    layer.kern = val(word_child(Some(props), "kern")).and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite()).map(|v| (v / 2.0).max(0.0));
    layer.underline_color = word_child(Some(props), "u").map(|u| color_of(u, "color", "themeColor", theme));
    layer
}

/// Run looks through Word's cascade: document defaults, table style,
/// paragraph style, character style, direct formatting. Toggle properties
/// flip between style kinds and are absolute in direct formatting.
pub(crate) fn run_display(resolver: &StyleResolver, table: &[&XmlElement], paragraph_style: Option<&str>, character_style: Option<&str>, direct: Option<&XmlElement>) -> RunDisplay {
    let theme = resolver.theme();
    let (defaults, paragraph_chain, character_chain) = resolver.run_layers(paragraph_style, character_style);
    let defaults = run_layer(defaults, theme);
    let groups: Vec<Vec<RunLayer>> = [table.to_vec(), paragraph_chain, character_chain].into_iter().map(|g| g.into_iter().map(|p| run_layer(Some(p), theme)).collect()).collect();
    let direct = run_layer(direct, theme);
    let mut toggles = [false; 9];
    for (i, value) in toggles.iter_mut().enumerate() {
        *value = defaults.toggles[i].unwrap_or(false);
        for group in &groups {
            // Within one style's basedOn chain the nearest value wins; across style kinds it flips.
            if group.iter().rev().find_map(|l| l.toggles[i]) == Some(true) {
                *value = !*value;
            }
        }
        if let Some(d) = direct.toggles[i] {
            *value = d;
        }
    }
    let layers: Vec<&RunLayer> = std::iter::once(&defaults).chain(groups.iter().flatten()).chain(std::iter::once(&direct)).collect();
    let last = |pick: &dyn Fn(&RunLayer) -> Option<Option<String>>| layers.iter().rev().find_map(|l| pick(l)).flatten();
    let highlight = last(&|l| l.background.clone());
    let shade = last(&|l| l.shading.clone());
    // Built-in style names are English in every copy of Word ("toc 1", "Hyperlink"); ids may be translated.
    let name = |kind: &str, id: Option<&str>| resolver.style_chain(kind, id).last().and_then(|d| val(word_child(Some(d), "name"))).map(str::to_ascii_lowercase);
    let toc_entry = name("paragraph", paragraph_style).is_some_and(|n| n.strip_prefix("toc ").is_some_and(|level| matches!(level, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")));
    RunDisplay {
        plain_link: toc_entry && name("character", character_style).as_deref() == Some("hyperlink"),
        strike: toggles[0],
        double_strike: toggles[1],
        caps: toggles[2],
        small_caps: toggles[3] && !toggles[2],
        hidden: toggles[4],
        background: highlight.or(shade),
        vertical: layers.iter().rev().find_map(|l| l.vertical).flatten(),
        raise_points: layers.iter().rev().find_map(|l| l.raise).unwrap_or(0.0),
        spacing_points: layers.iter().rev().find_map(|l| l.spacing).unwrap_or(0.0),
        scale_percent: layers.iter().rev().find_map(|l| l.scale).filter(|v| (*v - 100.0).abs() > 0.01),
        kern_points: layers.iter().rev().find_map(|l| l.kern).filter(|v| *v > 0.0),
        underline_color: layers.iter().rev().find_map(|l| l.underline_color.clone()).flatten(),
        // Word draws emboss and imprint in place of outline and shadow.
        effect: match (toggles[5], toggles[6], toggles[7], toggles[8]) {
            (_, _, true, _) => Some(TextEffect::Emboss),
            (_, _, _, true) => Some(TextEffect::Imprint),
            (true, true, _, _) => Some(TextEffect::OutlineShadow),
            (true, false, _, _) => Some(TextEffect::Outline),
            (false, true, _, _) => Some(TextEffect::Shadow),
            _ => None,
        },
        note_mark: None,
    }
}

// ---- paragraphs ----

/// Paragraph looks from property layers, lowest first: document defaults,
/// table style, paragraph style chain, list level, direct formatting.
pub(crate) fn paragraph_display(layers: &[&XmlElement], theme: &ThemeResolver) -> ParagraphDisplay {
    let mut out = ParagraphDisplay { word_defaults: true, default_tab_points: theme.default_tab_points(), ..Default::default() };
    let (mut left, mut right, mut first): (Option<f64>, Option<f64>, Option<f64>) = (None, None, None);
    let mut borders = Borders::default();
    // Stops by position in twentieths of a point; a later layer's `clear` removes an inherited stop.
    let mut tabs: std::collections::BTreeMap<i64, TabStop> = std::collections::BTreeMap::new();
    let mut bars: std::collections::BTreeMap<i64, f64> = std::collections::BTreeMap::new();
    for layer in layers {
        if let Some(list) = word_child(Some(layer), "tabs") {
            for tab in list.children.iter().filter(|n| is_word(n, "tab")) {
                let Some(position) = own(Some(tab), "pos").and_then(twips_points) else { continue };
                let key = (position * 20.0).round() as i64;
                let align = match own(Some(tab), "val") {
                    Some("clear") | None => {
                        tabs.remove(&key);
                        bars.remove(&key);
                        continue;
                    }
                    Some("center") => TabAlign::Center,
                    Some("right" | "end") => TabAlign::Right,
                    Some("decimal") => TabAlign::Decimal,
                    // A bar tab draws a rule and is no stop.
                    Some("bar") => {
                        bars.insert(key, position);
                        continue;
                    }
                    _ => TabAlign::Left,
                };
                let leader = match own(Some(tab), "leader") {
                    Some("dot") => Some(TabLeader::Dot),
                    Some("hyphen") => Some(TabLeader::Hyphen),
                    Some("underscore") => Some(TabLeader::Underscore),
                    Some("heavy") => Some(TabLeader::Heavy),
                    Some("middleDot") => Some(TabLeader::MiddleDot),
                    _ => None,
                };
                tabs.insert(key, TabStop { position_points: position, align, leader });
            }
        }
        if let Some(ind) = word_child(Some(layer), "ind") {
            let read = |names: &[&str]| names.iter().find_map(|n| own(Some(ind), n)).and_then(twips_points);
            if let Some(v) = read(&["left", "start"]) {
                left = Some(v);
            }
            if let Some(v) = read(&["right", "end"]) {
                right = Some(v);
            }
            if let Some(v) = read(&["hanging"]) {
                first = Some(-v);
            } else if let Some(v) = read(&["firstLine"]) {
                first = Some(v);
            }
        }
        if let Some(pbdr) = word_child(Some(layer), "pBdr") {
            merge_borders(&mut borders, Some(pbdr), theme);
        }
        if let Some(fill) = shading(word_child(Some(layer), "shd"), theme) {
            out.shading = fill;
        }
        if let Some(spacing) = word_child(Some(layer), "spacing")
            && let Some(line) = own(Some(spacing), "line").and_then(twips_points)
        {
            out.line = match own(Some(spacing), "lineRule") {
                Some("exact") => Some(LineRule::Exact(line.abs())),
                Some("atLeast") => Some(LineRule::AtLeast(line)),
                _ => None,
            };
        }
        if let Some(node) = word_child(Some(layer), "contextualSpacing") {
            out.contextual_spacing = on(node);
        }
        if let Some(node) = word_child(Some(layer), "pageBreakBefore") {
            out.page_break_before = on(node);
        }
        keep_rules(&mut out, layer);
        if let Some(node) = word_child(Some(layer), "bidi") {
            out.right_to_left = on(node);
        }
        if let Some(frame) = word_child(Some(layer), "framePr") {
            out.drop_cap = match own(Some(frame), "dropCap") {
                Some(kind @ ("drop" | "margin")) => Some(DropCap {
                    lines: own(Some(frame), "lines").and_then(|v| v.parse::<u32>().ok()).unwrap_or(1).clamp(1, 10),
                    in_margin: kind == "margin",
                    gap_points: own(Some(frame), "hSpace").and_then(twips_points).unwrap_or(0.0).clamp(0.0, 200.0),
                }),
                _ => None,
            };
        }
    }
    if left.is_some() || right.is_some() || first.is_some() {
        out.indent = Some(Indent { left_points: left.unwrap_or(0.0), right_points: right.unwrap_or(0.0), first_line_points: first.unwrap_or(0.0) });
    }
    out.borders = borders;
    out.tabs = tabs.into_values().collect();
    out.bar_tabs = bars.into_values().collect();
    out
}

/// The rows from the top that Word repeats on each page (`w:tblHeader`).
fn header_rows(rows: &[&XmlElement]) -> usize {
    rows.iter().take_while(|row| word_child(word_child(Some(row), "trPr"), "tblHeader").is_some_and(on)).count()
}

/// Word's rules for a paragraph at a page break (lane P, ENG-9525).
fn keep_rules(out: &mut ParagraphDisplay, layer: &XmlElement) {
    if let Some(node) = word_child(Some(layer), "keepNext") {
        out.keep_next = on(node);
    }
    if let Some(node) = word_child(Some(layer), "keepLines") {
        out.keep_lines = on(node);
    }
    if let Some(node) = word_child(Some(layer), "widowControl") {
        out.widows_allowed = !on(node);
    }
}

// ---- lists ----

#[derive(Clone, Debug)]
pub(crate) struct LevelDisplay {
    format: String,
    text: String,
    start: u32,
    legal: bool,
    restart: Option<u32>,
    pub(crate) properties: Option<XmlElement>,
    run_properties: Option<XmlElement>,
}

/// List levels by `numId`, leniently: a list Markie cannot edit still gets
/// its own markers.
#[derive(Clone, Debug, Default)]
pub(crate) struct ListDisplay {
    /// numId to (counter key, levels).
    nums: HashMap<String, (String, HashMap<u32, LevelDisplay>)>,
}

fn level_display(node: &XmlElement) -> Option<(u32, LevelDisplay)> {
    let ilvl: u32 = own(Some(node), "ilvl")?.parse().ok().filter(|l| *l <= 8)?;
    Some((
        ilvl,
        LevelDisplay {
            format: val(word_child(Some(node), "numFmt")).unwrap_or("decimal").to_string(),
            text: val(word_child(Some(node), "lvlText")).unwrap_or("").to_string(),
            start: val(word_child(Some(node), "start")).and_then(|s| s.parse().ok()).unwrap_or(1),
            legal: word_child(Some(node), "isLgl").is_some_and(on),
            restart: val(word_child(Some(node), "lvlRestart")).and_then(|s| s.parse().ok()),
            properties: word_child(Some(node), "pPr").cloned(),
            run_properties: word_child(Some(node), "rPr").cloned(),
        },
    ))
}

impl ListDisplay {
    pub(crate) fn read(state: &State, resolver: &StyleResolver) -> Self {
        let mut out = ListDisplay { nums: HashMap::new() };
        let Ok(Some(name)) = related_docx_part(state, "numbering") else { return out };
        let Ok(Some(source)) = docx_part_source(state, &name) else { return out };
        let Ok(root) = parse_xml(&source) else { return out };
        let mut abstracts: HashMap<String, (HashMap<u32, LevelDisplay>, Option<String>)> = HashMap::new();
        for node in root.children.iter().filter(|n| is_word(n, "abstractNum")) {
            let Some(id) = own(Some(node), "abstractNumId") else { continue };
            let levels = node.children.iter().filter(|n| is_word(n, "lvl")).filter_map(level_display).collect();
            let link = val(word_child(Some(node), "numStyleLink")).map(str::to_string);
            abstracts.insert(id.to_string(), (levels, link));
        }
        let num_abstract: HashMap<String, String> = root
            .children
            .iter()
            .filter(|n| is_word(n, "num"))
            .filter_map(|n| Some((own(Some(n), "numId")?.to_string(), val(word_child(Some(n), "abstractNumId"))?.to_string())))
            .collect();
        for node in root.children.iter().filter(|n| is_word(n, "num")) {
            let (Some(id), Some(mut abstract_id)) = (own(Some(node), "numId"), val(word_child(Some(node), "abstractNumId")).map(str::to_string)) else { continue };
            // A numStyleLink points at a numbering style whose numPr names the real list.
            for _ in 0..4 {
                let Some(link) = abstracts.get(&abstract_id).and_then(|(_, l)| l.clone()) else { break };
                let linked = resolver
                    .style_chain("numbering", Some(&link))
                    .into_iter()
                    .rev()
                    .find_map(|s| val(word_child(word_child(word_child(Some(s), "pPr"), "numPr"), "numId")).map(str::to_string))
                    .and_then(|n| num_abstract.get(&n).cloned());
                match linked {
                    Some(next) if next != abstract_id => abstract_id = next,
                    _ => break,
                }
            }
            let Some((base, _)) = abstracts.get(&abstract_id) else { continue };
            let mut levels = base.clone();
            let overrides: Vec<&XmlElement> = node.children.iter().filter(|n| is_word(n, "lvlOverride")).collect();
            for o in &overrides {
                let Some(ilvl) = own(Some(o), "ilvl").and_then(|l| l.parse::<u32>().ok()) else { continue };
                if let Some((l, level)) = word_child(Some(o), "lvl").and_then(level_display).filter(|(l, _)| *l == ilvl) {
                    levels.insert(l, level);
                }
                if let Some(start) = val(word_child(Some(o), "startOverride")).and_then(|s| s.parse().ok())
                    && let Some(level) = levels.get_mut(&ilvl)
                {
                    level.start = start;
                }
            }
            // Lists that share an abstract list continue one count unless a
            // list restarts it with an override.
            let key = if overrides.is_empty() { format!("a{abstract_id}") } else { format!("n{id}") };
            out.nums.insert(id.to_string(), (key, levels));
        }
        out
    }

    pub(crate) fn level(&self, num_id: &str, ilvl: u32) -> Option<&LevelDisplay> {
        self.nums.get(num_id).and_then(|(_, levels)| levels.get(&ilvl))
    }
}

/// Counts list items in document order and writes their markers.
#[derive(Default)]
pub(crate) struct ListCounter {
    counts: HashMap<String, [Option<u32>; 9]>,
}

impl ListCounter {
    pub(crate) fn next(&mut self, lists: &ListDisplay, num_id: &str, ilvl: u32, paragraph_mark: Option<&XmlElement>) -> Option<ListMarker> {
        let (key, levels) = lists.nums.get(num_id)?;
        let level = levels.get(&ilvl)?;
        let counts = self.counts.entry(key.clone()).or_insert([None; 9]);
        let i = ilvl as usize;
        counts[i] = Some(counts[i].map_or(level.start, |c| c.saturating_add(1)));
        for (deeper, count) in counts.iter_mut().enumerate().skip(i + 1) {
            let restart = levels.get(&(deeper as u32)).and_then(|l| l.restart);
            if restart.is_none_or(|r| r > 0 && (r as usize) > i) {
                *count = None;
            }
        }
        let snapshot = *counts;
        if level.format == "none" {
            return Some(marker(String::new(), level, paragraph_mark));
        }
        if level.format == "bullet" {
            let font = level.run_properties.as_ref().and_then(|r| word_child(Some(r), "rFonts")).and_then(|f| own(Some(f), "ascii").or_else(|| own(Some(f), "hAnsi")));
            return Some(marker(bullet_text(&level.text, font), level, paragraph_mark));
        }
        let mut text = String::new();
        let mut chars = level.text.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '%'
                && let Some(d) = chars.peek().and_then(|d| d.to_digit(10)).filter(|d| (1..=9).contains(d))
            {
                chars.next();
                let n = d as usize - 1;
                let other = levels.get(&(n as u32));
                let value = snapshot[n].or(other.map(|l| l.start)).unwrap_or(1);
                let format = if level.legal && n != i { "decimal" } else { other.map_or("decimal", |l| l.format.as_str()) };
                text.push_str(&format_number(value, format));
            } else {
                text.push(c);
            }
        }
        Some(marker(text, level, paragraph_mark))
    }
}

fn marker(text: String, level: &LevelDisplay, paragraph_mark: Option<&XmlElement>) -> ListMarker {
    // The marker draws in the paragraph mark's look, then the level's own run properties.
    let mark = super::parts::read_docx_run_style(paragraph_mark);
    let own_style = super::parts::read_docx_run_style(level.run_properties.as_ref());
    let symbol = level.format == "bullet" && own_style.font_family.as_deref().is_some_and(symbol_font);
    ListMarker {
        text,
        font_family: if symbol { None } else { own_style.font_family.or(mark.font_family) },
        bold: own_style.bold.or(mark.bold),
        color: own_style.color.or(mark.color).filter(|c| c.len() == 6),
        size_points: own_style.font_size_points.or(mark.font_size_points),
    }
}

fn symbol_font(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name == "symbol" || name.starts_with("wingdings") || name == "webdings"
}

/// Word's bullets are often private-use glyphs in Symbol or Wingdings; draw
/// the Unicode character they show.
fn bullet_text(text: &str, font: Option<&str>) -> String {
    let symbol = font.is_some_and(symbol_font);
    let wingdings = font.is_some_and(|f| f.to_ascii_lowercase().starts_with("wingdings"));
    let c = text.chars().next().unwrap_or('\u{2022}');
    let code = c as u32;
    let low = if (0xF000..=0xF0FF).contains(&code) { code - 0xF000 } else { code };
    let mapped = if wingdings {
        match low {
            0xA7 => '\u{25AA}',
            0xA8 => '\u{25FB}',
            0x76 => '\u{2756}',
            0xD8 => '\u{27A2}',
            0xFC => '\u{2714}',
            0x6C => '\u{25CF}',
            0x6E => '\u{25A0}',
            0x71 => '\u{2751}',
            _ => '\u{2022}',
        }
    } else if symbol {
        match low {
            0xB7 => '\u{2022}',
            0x2D => '\u{2013}',
            _ => '\u{2022}',
        }
    } else if (0xF000..=0xF0FF).contains(&code) || text.is_empty() {
        '\u{2022}'
    } else {
        return text.to_string();
    };
    mapped.to_string()
}

fn roman(mut n: u32) -> String {
    const TABLE: [(u32, &str); 13] = [(1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"), (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i")];
    let mut out = String::new();
    for (value, letters) in TABLE {
        while n >= value {
            out.push_str(letters);
            n -= value;
        }
    }
    out
}

pub(crate) fn format_number(n: u32, format: &str) -> String {
    // Letters and Roman numerals grow with the number: a file's huge number
    // would build a mark megabytes long, so they stop at 32767.
    let short = n.min(32767);
    match format {
        "lowerLetter" | "upperLetter" if n > 0 => {
            // a..z, then aa..zz: Word repeats the letter.
            let letter = (b'a' + ((short - 1) % 26) as u8) as char;
            let s: String = std::iter::repeat_n(letter, ((short - 1) / 26 + 1) as usize).collect();
            if format == "upperLetter" { s.to_ascii_uppercase() } else { s }
        }
        "lowerRoman" if n > 0 => roman(short),
        "upperRoman" if n > 0 => roman(short).to_ascii_uppercase(),
        "decimalZero" => format!("{n:02}"),
        "ordinal" => {
            let suffix = match (n % 10, n % 100) {
                (_, 11..=13) => "th",
                (1, _) => "st",
                (2, _) => "nd",
                (3, _) => "rd",
                _ => "th",
            };
            format!("{n}{suffix}")
        }
        _ => n.to_string(),
    }
}

/// The list a paragraph is in, by its own `w:numPr` or its style's.
pub(crate) fn paragraph_numbering<'a>(direct: Option<&'a XmlElement>, style_chain: &[&'a XmlElement]) -> Option<(String, u32)> {
    let from = |ppr: Option<&'a XmlElement>| word_child(ppr, "numPr");
    let direct_pr = from(direct);
    let style_pr = style_chain.iter().rev().find_map(|s| from(word_child(Some(s), "pPr")));
    let num_id = val(word_child(direct_pr, "numId")).or_else(|| val(word_child(style_pr, "numId")))?;
    if num_id == "0" {
        return None;
    }
    let ilvl = val(word_child(direct_pr, "ilvl")).or_else(|| val(word_child(style_pr, "ilvl"))).and_then(|l| l.parse().ok()).unwrap_or(0).min(8);
    Some((num_id.to_string(), ilvl))
}

// ---- tables ----

/// The conditional parts of a table style a cell takes, in Word's order.
fn conditions(row: usize, rows: usize, col: usize, cols: usize, look: Look, band_rows: usize, band_cols: usize) -> Vec<&'static str> {
    let mut out = vec!["wholeTable"];
    let first_row = look.first_row && row == 0;
    let last_row = look.last_row && row + 1 == rows;
    let first_col = look.first_column && col == 0;
    let last_col = look.last_column && col + 1 == cols;
    if look.vertical_bands && !first_col && !last_col {
        let index = col - usize::from(look.first_column);
        out.push(if (index / band_cols.max(1)) % 2 == 0 { "band1Vert" } else { "band2Vert" });
    }
    if look.horizontal_bands && !first_row && !last_row {
        let index = row - usize::from(look.first_row);
        out.push(if (index / band_rows.max(1)) % 2 == 0 { "band1Horz" } else { "band2Horz" });
    }
    if first_col {
        out.push("firstCol");
    }
    if last_col {
        out.push("lastCol");
    }
    if first_row {
        out.push("firstRow");
    }
    if last_row {
        out.push("lastRow");
    }
    for (on, name) in [(first_row && first_col, "nwCell"), (first_row && last_col, "neCell"), (last_row && first_col, "swCell"), (last_row && last_col, "seCell")] {
        if on {
            out.push(name);
        }
    }
    out
}

#[derive(Clone, Copy)]
struct Look {
    first_row: bool,
    last_row: bool,
    first_column: bool,
    last_column: bool,
    horizontal_bands: bool,
    vertical_bands: bool,
}

fn table_look(node: Option<&XmlElement>) -> Look {
    // Word's default when tblLook is missing: header row, first column, row bands.
    let mut look = Look { first_row: true, last_row: false, first_column: true, last_column: false, horizontal_bands: true, vertical_bands: false };
    let Some(node) = node else { return look };
    if let Some(bits) = val(Some(node)).and_then(|v| u32::from_str_radix(v, 16).ok()) {
        look = Look {
            first_row: bits & 0x20 != 0,
            last_row: bits & 0x40 != 0,
            first_column: bits & 0x80 != 0,
            last_column: bits & 0x100 != 0,
            horizontal_bands: bits & 0x200 == 0,
            vertical_bands: bits & 0x400 == 0,
        };
    }
    let flag = |name: &str| own(Some(node), name).map(|v| ["1", "true", "on"].contains(&v));
    if let Some(v) = flag("firstRow") {
        look.first_row = v;
    }
    if let Some(v) = flag("lastRow") {
        look.last_row = v;
    }
    if let Some(v) = flag("firstColumn") {
        look.first_column = v;
    }
    if let Some(v) = flag("lastColumn") {
        look.last_column = v;
    }
    if let Some(v) = flag("noHBand") {
        look.horizontal_bands = !v;
    }
    if let Some(v) = flag("noVBand") {
        look.vertical_bands = !v;
    }
    look
}

/// A table's look and, per cell, the look and the table-style layers its
/// paragraphs and runs take.
pub(crate) struct TableLayout<'a> {
    pub table: TableDisplay,
    /// Rows of cells: the cell's look, its table-style paragraph layers and run layers.
    pub cells: Vec<Vec<(CellDisplay, Vec<&'a XmlElement>, Vec<&'a XmlElement>)>>,
}

fn margins(into: &mut [f64; 4], node: Option<&XmlElement>) {
    let Some(node) = node else { return };
    for (i, names) in [["top", "top"], ["left", "start"], ["bottom", "bottom"], ["right", "end"]].iter().enumerate() {
        if let Some(w) = names.iter().find_map(|n| word_child(Some(node), n)).and_then(|m| own(Some(m), "w")).and_then(twips_points) {
            into[i] = w;
        }
    }
}

/// The text width of a US Letter page with 1 inch margins, Word's default.
/// Sizes a table that gives no widths at all; the view still fits it to the page.
const DEFAULT_TEXT_WIDTH_POINTS: f64 = 468.0;
/// The most grid columns Word allows in a table.
const MAX_GRID_COLUMNS: usize = 63;

/// A `w:tblW`, `w:tcW`, `w:wBefore` or `w:wAfter` width in points. `pct` is a
/// share of `whole`, in fiftieths of a percent or as `50%`; `auto` and `nil`
/// give no width.
fn measure_points(node: Option<&XmlElement>, whole: Option<f64>) -> Option<f64> {
    let raw = own(node, "w")?.trim();
    let points = match own(node, "type").unwrap_or("dxa") {
        "dxa" => twips_points(raw),
        "pct" => {
            let share = match raw.strip_suffix('%') {
                Some(percent) => percent.trim().parse::<f64>().ok().map(|v| v / 100.0),
                None => raw.parse::<f64>().ok().map(|v| v / 5000.0),
            };
            share.zip(whole).map(|(share, whole)| share * whole)
        }
        _ => None,
    };
    points.filter(|p| p.is_finite() && *p > 0.0)
}

/// Column widths for a table whose `w:tblGrid` is missing or gives no widths,
/// rebuilt the way Word rebuilds a grid: each column takes the width of a cell
/// that sits in it alone, a merged cell shares what is left of its width among
/// its other columns, and any column still without a width shares the rest of the
/// table's width. Empty when the rows place no columns or more than Word allows.
fn derived_grid(table: &XmlElement, tbl_pr: Option<&XmlElement>) -> Vec<f64> {
    let table_width = measure_points(word_child(tbl_pr, "tblW"), Some(DEFAULT_TEXT_WIDTH_POINTS));
    let count = |node: Option<&XmlElement>| val(node).and_then(|v| v.trim().parse::<usize>().ok()).filter(|n| *n <= MAX_GRID_COLUMNS);
    // Every placed stretch of columns: (first column, columns spanned, width).
    let mut placed: Vec<(usize, usize, Option<f64>)> = Vec::new();
    let mut columns = 0;
    for row in table.children.iter().filter(|n| is_word(n, "tr")) {
        let tr_pr = word_child(Some(row), "trPr");
        let mut at = 0;
        let mut place = |span: usize, width: Option<&XmlElement>| {
            if span > 0 {
                placed.push((at, span, measure_points(width, table_width)));
                at += span;
            }
        };
        place(count(word_child(tr_pr, "gridBefore")).unwrap_or(0), word_child(tr_pr, "wBefore"));
        for cell in row.children.iter().filter(|c| is_word(c, "tc")) {
            let tc_pr = word_child(Some(cell), "tcPr");
            place(count(word_child(tc_pr, "gridSpan")).unwrap_or(1).max(1), word_child(tc_pr, "tcW"));
        }
        place(count(word_child(tr_pr, "gridAfter")).unwrap_or(0), word_child(tr_pr, "wAfter"));
        columns = columns.max(at);
    }
    if columns == 0 || columns > MAX_GRID_COLUMNS {
        return Vec::new();
    }
    let mut widths: Vec<Option<f64>> = vec![None; columns];
    for &(start, _, width) in placed.iter().filter(|p| p.1 == 1) {
        if widths[start].is_none() {
            widths[start] = width;
        }
    }
    for &(start, span, width) in placed.iter().filter(|p| p.1 > 1) {
        let Some(width) = width else { continue };
        let span = start..(start + span).min(columns);
        let open: Vec<usize> = span.clone().filter(|c| widths[*c].is_none()).collect();
        let left = width - span.filter_map(|c| widths[c]).sum::<f64>();
        if !open.is_empty() && left > 0.0 {
            for c in &open {
                widths[*c] = Some(left / open.len() as f64);
            }
        }
    }
    let open = widths.iter().filter(|w| w.is_none()).count();
    if open > 0 {
        let sized: f64 = widths.iter().flatten().sum();
        let share = match table_width {
            Some(total) if total > sized => (total - sized) / open as f64,
            _ if open < columns => sized / (columns - open) as f64,
            _ => DEFAULT_TEXT_WIDTH_POINTS / columns as f64,
        };
        for width in widths.iter_mut().filter(|w| w.is_none()) {
            *width = Some(share);
        }
    }
    widths.into_iter().map(|w| w.unwrap_or(0.0)).collect()
}

pub(crate) fn table_layout<'a>(resolver: &'a StyleResolver, table: &'a XmlElement) -> TableLayout<'a> {
    let theme = resolver.theme();
    let tbl_pr = word_child(Some(table), "tblPr");
    let style_id = val(word_child(tbl_pr, "tblStyle"));
    let chain = resolver.style_chain("table", style_id);
    let mut display = TableDisplay { cell_margins_points: [0.0, 5.4, 0.0, 5.4], ..Default::default() };
    display.grid_points = word_child(Some(table), "tblGrid")
        .map(|g| g.children.iter().filter(|c| is_word(c, "gridCol")).map(|c| own(Some(c), "w").and_then(twips_points).unwrap_or(0.0).max(0.0)).collect())
        .unwrap_or_default();
    if display.grid_points.iter().sum::<f64>() <= 0.0 {
        display.grid_points = derived_grid(table, tbl_pr);
    }
    let mut table_borders = Borders::default();
    let mut table_shading: Option<String> = None;
    let mut band_rows = 1;
    let mut band_cols = 1;
    for props in chain.iter().filter_map(|s| word_child(Some(s), "tblPr")).chain(tbl_pr) {
        merge_borders(&mut table_borders, word_child(Some(props), "tblBorders"), theme);
        margins(&mut display.cell_margins_points, word_child(Some(props), "tblCellMar"));
        if let Some(fill) = shading(word_child(Some(props), "shd"), theme) {
            table_shading = fill;
        }
        if let Some(jc) = val(word_child(Some(props), "jc")) {
            display.alignment = Some(jc.to_string());
        }
        if let Some(w) = own(word_child(Some(props), "tblInd"), "w").and_then(twips_points) {
            display.indent_points = w;
        }
        if let Some(n) = val(word_child(Some(props), "tblStyleRowBandSize")).and_then(|v| v.parse().ok()) {
            band_rows = n;
        }
        if let Some(n) = val(word_child(Some(props), "tblStyleColBandSize")).and_then(|v| v.parse().ok()) {
            band_cols = n;
        }
    }
    // Whole-table cell shading in the style's own tcPr.
    for props in chain.iter().filter_map(|s| word_child(Some(s), "tcPr")) {
        if let Some(fill) = shading(word_child(Some(props), "shd"), theme) {
            table_shading = fill;
        }
    }
    let look = table_look(word_child(tbl_pr, "tblLook"));
    let conditional = |kind: &str| -> Vec<&'a XmlElement> {
        chain.iter().flat_map(|s| s.children.iter().filter(|c| is_word(c, "tblStylePr") && own(Some(c), "type") == Some(kind))).collect()
    };
    let rows: Vec<&XmlElement> = table.children.iter().filter(|n| is_word(n, "tr")).collect();
    let row_count = rows.len();
    display.header_rows = header_rows(&rows);
    let mut cells_out = Vec::new();
    for (r, row) in rows.iter().enumerate() {
        let cells: Vec<&XmlElement> = row.children.iter().filter(|n| is_word(n, "tc")).collect();
        let spans: Vec<u32> = cells.iter().map(|c| val(word_child(word_child(Some(c), "tcPr"), "gridSpan")).and_then(|s| s.parse().ok()).unwrap_or(1).max(1)).collect();
        let grid_cols = display.grid_points.len().max(spans.iter().sum::<u32>() as usize);
        let mut column = 0usize;
        let mut row_out = Vec::new();
        for (c, cell) in cells.iter().enumerate() {
            let span = spans[c];
            let last_column = column + span as usize >= grid_cols;
            // Edge borders come from the table's outer edges or its inside lines.
            let mut borders = Borders {
                top: if r == 0 { table_borders.top.clone() } else { table_borders.between.clone() },
                bottom: if r + 1 == row_count { table_borders.bottom.clone() } else { table_borders.between.clone() },
                left: if column == 0 { table_borders.left.clone() } else { table_borders.vertical.clone() },
                right: if last_column { table_borders.right.clone() } else { table_borders.vertical.clone() },
                ..Default::default()
            };
            let mut fill = table_shading.clone();
            // The style's own paragraph and run properties apply to every cell, below its conditional parts.
            let mut paragraph_layers: Vec<&XmlElement> = chain.iter().filter_map(|s| word_child(Some(s), "pPr")).collect();
            let mut run_layers: Vec<&XmlElement> = chain.iter().filter_map(|s| word_child(Some(s), "rPr")).collect();
            let last_row = r + 1 == row_count;
            for kind in conditions(r, row_count, column.min(grid_cols.saturating_sub(1)), grid_cols.max(1), look, band_rows, band_cols) {
                for part in conditional(kind) {
                    if let Some(p) = word_child(Some(part), "pPr") {
                        paragraph_layers.push(p);
                    }
                    if let Some(p) = word_child(Some(part), "rPr") {
                        run_layers.push(p);
                    }
                    let edge = region_edges(kind, r == 0, last_row, column == 0, last_column);
                    if let Some(tc) = word_child(Some(part), "tcPr") {
                        if let Some(edges) = word_child(Some(tc), "tcBorders") {
                            let mut region = Borders::default();
                            merge_borders(&mut region, Some(edges), theme);
                            apply_region(&mut borders, edges, &region, edge);
                        }
                        if let Some(f) = shading(word_child(Some(tc), "shd"), theme) {
                            fill = f;
                        }
                    }
                    if let Some(tp) = word_child(Some(part), "tblPr")
                        && let Some(edges) = word_child(Some(tp), "tblBorders")
                    {
                        let mut region = Borders::default();
                        merge_borders(&mut region, Some(edges), theme);
                        apply_region(&mut borders, edges, &region, edge);
                    }
                }
            }
            let tc_pr = word_child(Some(cell), "tcPr");
            if let Some(edges) = word_child(tc_pr, "tcBorders") {
                let mut direct = Borders::default();
                merge_borders(&mut direct, Some(edges), theme);
                for (name, slot, value) in [("top", &mut borders.top, direct.top), ("bottom", &mut borders.bottom, direct.bottom)] {
                    if word_child(Some(edges), name).is_some() {
                        *slot = value;
                    }
                }
                for (names, slot, value) in [(["left", "start"], &mut borders.left, direct.left), (["right", "end"], &mut borders.right, direct.right)] {
                    if names.iter().any(|n| word_child(Some(edges), n).is_some()) {
                        *slot = value;
                    }
                }
            }
            if let Some(f) = shading(word_child(tc_pr, "shd"), theme) {
                fill = f;
            }
            let merge = word_child(tc_pr, "vMerge");
            let cell_display = CellDisplay {
                borders,
                shading: fill,
                span,
                merged_up: merge.is_some_and(|m| val(Some(m)) != Some("restart")),
                vertical_align: val(word_child(tc_pr, "vAlign")).map(str::to_string),
            };
            row_out.push((cell_display, paragraph_layers, run_layers));
            column += span as usize;
        }
        cells_out.push(row_out);
    }
    TableLayout { table: display, cells: cells_out }
}

/// Which edges of a conditional region a cell sits on: top, bottom, left, right.
fn region_edges(kind: &str, first_row: bool, last_row: bool, first_col: bool, last_col: bool) -> [bool; 4] {
    match kind {
        "wholeTable" => [first_row, last_row, first_col, last_col],
        "firstRow" | "lastRow" | "band1Horz" | "band2Horz" => [true, true, first_col, last_col],
        "firstCol" | "lastCol" | "band1Vert" | "band2Vert" => [first_row, last_row, true, true],
        _ => [true, true, true, true],
    }
}

/// Apply a conditional region's borders to one cell: outer edges where the
/// cell meets the region's edge, inside lines elsewhere.
fn apply_region(into: &mut Borders, edges: &XmlElement, region: &Borders, [top, bottom, left, right]: [bool; 4]) {
    let has = |names: &[&str]| names.iter().any(|n| word_child(Some(edges), n).is_some());
    if has(&["top"]) && top {
        into.top = region.top.clone();
    }
    if has(&["bottom"]) && bottom {
        into.bottom = region.bottom.clone();
    }
    if has(&["insideH"]) {
        if !top {
            into.top = region.between.clone();
        }
        if !bottom {
            into.bottom = region.between.clone();
        }
    }
    if has(&["left", "start"]) && left {
        into.left = region.left.clone();
    }
    if has(&["right", "end"]) && right {
        into.right = region.right.clone();
    }
    if has(&["insideV"]) {
        if !left {
            into.left = region.vertical.clone();
        }
        if !right {
            into.right = region.vertical.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_twips_and_universal_measures() {
        assert_eq!(twips_points("720"), Some(36.0));
        assert_eq!(twips_points("-360"), Some(-18.0));
        assert_eq!(twips_points("0.5in"), Some(36.0));
        assert_eq!(twips_points("12pt"), Some(12.0));
        assert_eq!(twips_points("wide"), None);
    }

    #[test]
    fn formats_list_numbers_as_word_does() {
        assert_eq!(format_number(3, "lowerLetter"), "c");
        assert_eq!(format_number(28, "lowerLetter"), "bb");
        assert_eq!(format_number(4, "upperRoman"), "IV");
        assert_eq!(format_number(14, "lowerRoman"), "xiv");
        assert_eq!(format_number(7, "decimalZero"), "07");
        assert_eq!(format_number(12, "ordinal"), "12th");
        assert_eq!(format_number(22, "ordinal"), "22nd");
    }

    #[test]
    fn maps_symbol_font_bullets_to_unicode() {
        assert_eq!(bullet_text("\u{F0B7}", Some("Symbol")), "\u{2022}");
        assert_eq!(bullet_text("\u{F0A7}", Some("Wingdings")), "\u{25AA}");
        assert_eq!(bullet_text("o", Some("Courier New")), "o");
        assert_eq!(bullet_text("\u{2013}", None), "\u{2013}");
    }

    #[test]
    fn mixes_pattern_shading() {
        assert_eq!(mix("FFFFFF", "000000", 0.25), "BFBFBF");
    }
}
