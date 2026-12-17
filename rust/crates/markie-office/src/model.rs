//! The document model the UI renders. Ported from `docx-types.ts`,
//! `rich-text-types.ts` and `rich-range-types.ts`. One shape serves DOCX, RTF
//! and ODT; each codec owns its source bytes separately.
//!
//! Text offsets (`format-range`, hyperlinks, page breaks, selections) are UTF-8
//! byte offsets into `Paragraph::text`. An offset inside a character is rejected.

use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Docx,
    Rtf,
    Odt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Info,
    Warning,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Diagnostic {
    pub code: String,
    pub message: String,
    pub severity: Severity,
    pub part: Option<String>,
}

impl Diagnostic {
    pub fn warning(code: &str, message: impl Into<String>) -> Self {
        Self { code: code.into(), message: message.into(), severity: Severity::Warning, part: None }
    }
    pub fn info(code: &str, message: impl Into<String>) -> Self {
        Self { code: code.into(), message: message.into(), severity: Severity::Info, part: None }
    }
    pub fn with_part(mut self, part: impl Into<String>) -> Self {
        self.part = Some(part.into());
        self
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunStyle {
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<String>,
    pub color: Option<String>,
    pub font_family: Option<String>,
    pub font_size_points: Option<f64>,
}

/// A formatting change. `None` leaves a property alone; `Some(None)` removes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunFormat {
    pub bold: Option<Option<bool>>,
    pub italic: Option<Option<bool>>,
    pub underline: Option<Option<String>>,
    pub color: Option<Option<String>>,
    pub font_family: Option<Option<String>>,
    pub font_size_points: Option<Option<f64>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunPageBreak {
    pub id: String,
    /// Byte offset in the run's text.
    pub offset: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerticalAlign {
    Superscript,
    Subscript,
}

/// How Word draws a run beyond the properties Markie edits (DOCX only).
/// Display only: it is never written back, so a file still saves its
/// original bytes unless the user edits it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunDisplay {
    pub strike: bool,
    pub double_strike: bool,
    /// Highlighter, or run shading when there is no highlight: six hex digits.
    pub background: Option<String>,
    pub vertical: Option<VerticalAlign>,
    /// `w:position`: text raised (positive) or lowered, in points.
    pub raise_points: f64,
    pub caps: bool,
    pub small_caps: bool,
    /// `w:vanish`: Word does not draw it.
    pub hidden: bool,
    /// A table of contents entry in the Hyperlink style. Word draws it in
    /// the entry's own look, not blue and underlined.
    pub plain_link: bool,
    /// `w:spacing`: points added after each character (negative condenses).
    pub spacing_points: f64,
    /// `w:w`: the characters' width as a percentage; `None` is 100.
    pub scale_percent: Option<f64>,
    /// `w:kern`: Word kerns the run's letter pairs at this size and above;
    /// `None` (or 0) means no kerning, Word's default.
    pub kern_points: Option<f64>,
    /// `w:u w:color`: the underline's own color, six hex digits.
    pub underline_color: Option<String>,
    /// Outline, shadow, emboss and imprint (`w:outline`, `w:shadow`,
    /// `w:emboss`, `w:imprint`).
    pub effect: Option<TextEffect>,
    /// A footnote or endnote mark this run draws: the note's number in the
    /// text (`w:footnoteReference`), or at the start of the note itself
    /// (`w:footnoteRef`). It is not part of the paragraph's text.
    pub note_mark: Option<String>,
}

/// Word's text effects that are not color or decoration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextEffect {
    Outline,
    Shadow,
    /// Outline with a shadow.
    OutlineShadow,
    Emboss,
    Imprint,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BorderStyle {
    Single,
    Double,
    Dotted,
    Dashed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Border {
    pub style: BorderStyle,
    pub width_points: f64,
    /// Gap between the border and the text.
    pub space_points: f64,
    /// Six hex digits; `None` is automatic (the text color).
    pub color: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Borders {
    pub top: Option<Border>,
    pub left: Option<Border>,
    pub bottom: Option<Border>,
    pub right: Option<Border>,
    /// Between paragraphs that share a border group, or inside a table.
    pub between: Option<Border>,
    pub vertical: Option<Border>,
}

impl Borders {
    pub fn is_empty(&self) -> bool {
        *self == Borders::default()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Indent {
    pub left_points: f64,
    pub right_points: f64,
    /// Positive for a first-line indent, negative for a hanging one.
    pub first_line_points: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineRule {
    Exact(f64),
    AtLeast(f64),
}

/// Where text after a tab lines up against its stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabAlign {
    Left,
    Center,
    Right,
    /// The first decimal point sits on the stop.
    Decimal,
}

/// The characters Word repeats across a tab's space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabLeader {
    Dot,
    Hyphen,
    Underscore,
    Heavy,
    MiddleDot,
}

/// A custom tab stop, measured from the left edge of the text column.
#[derive(Clone, Debug, PartialEq)]
pub struct TabStop {
    pub position_points: f64,
    pub align: TabAlign,
    pub leader: Option<TabLeader>,
}

/// A list marker as Word draws it: the level's own text and number format.
#[derive(Clone, Debug, PartialEq)]
pub struct ListMarker {
    pub text: String,
    pub font_family: Option<String>,
    pub bold: Option<bool>,
    pub color: Option<String>,
    pub size_points: Option<f64>,
}

/// How Word draws a paragraph beyond the properties Markie edits (DOCX
/// only). Display only, like `RunDisplay`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParagraphDisplay {
    /// `None` when no layer sets an indent: lists then keep the page view's own.
    pub indent: Option<Indent>,
    pub borders: Borders,
    /// Fill behind the paragraph, six hex digits.
    pub shading: Option<String>,
    /// Exact and minimum line heights; `auto` stays in `line_spacing_multiple`.
    pub line: Option<LineRule>,
    /// Space between paragraphs of one style is dropped.
    pub contextual_spacing: bool,
    pub page_break_before: bool,
    pub marker: Option<ListMarker>,
    /// Contextual spacing drops the space shared with a same-style neighbor.
    pub drop_before: bool,
    pub drop_after: bool,
    /// Neighbors with the same borders and shading share one box.
    pub joins_previous: bool,
    pub joins_next: bool,
    /// Word's own defaults apply where nothing is set: single lines and no
    /// space after, rather than the page view's 1.4 lines and 8 pt.
    pub word_defaults: bool,
    /// Custom tab stops, left to right, after style and direct layers merge.
    pub tabs: Vec<TabStop>,
    /// The document's default stop interval (`w:defaultTabStop`); 0 when the
    /// file is not a Word file.
    pub default_tab_points: f64,
    /// `w:keepNext`: on the same page as the paragraph after it.
    pub keep_next: bool,
    /// `w:keepLines`: never split across pages.
    pub keep_lines: bool,
    /// `w:widowControl` turned off: one line may be left alone at the top or
    /// bottom of a page. Word's default keeps two.
    pub widows_allowed: bool,
    /// Bar tabs (`w:tab w:val="bar"`): a vertical line at each position,
    /// measured like a stop. They are not stops.
    pub bar_tabs: Vec<f64>,
    /// A drop cap (`w:framePr w:dropCap`): this paragraph is the large
    /// letter, and the next paragraph's first lines wrap beside it.
    pub drop_cap: Option<DropCap>,
    /// `w:bidi`: a right-to-left paragraph. Its start is the right edge.
    pub right_to_left: bool,
}

/// A drop cap frame: the letter spans `lines` lines of the next paragraph.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropCap {
    pub lines: u32,
    /// `margin`: the letter sits in the margin, left of the text, which keeps its indent.
    pub in_margin: bool,
    /// `w:hSpace`: the gap between the letter and the text.
    pub gap_points: f64,
}

/// How Word draws a table cell (DOCX only). Display only.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CellDisplay {
    pub borders: Borders,
    pub shading: Option<String>,
    /// Grid columns this cell spans (`w:gridSpan`).
    pub span: u32,
    /// Continues the cell above (`w:vMerge` without `restart`).
    pub merged_up: bool,
    pub vertical_align: Option<String>,
}

/// How Word draws a table (DOCX only). Display only.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TableDisplay {
    /// `w:tblGrid` column widths.
    pub grid_points: Vec<f64>,
    pub alignment: Option<String>,
    pub indent_points: f64,
    /// Cell margins: top, left, bottom, right.
    pub cell_margins_points: [f64; 4],
    /// Rows from the top marked `w:tblHeader`: Word repeats them at the top
    /// of each page the table reaches.
    pub header_rows: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    /// Session identity, preserved across edits; reopening starts a new session.
    pub id: String,
    pub text: String,
    /// Direct formatting.
    pub style: RunStyle,
    /// Display formatting resolved from defaults, styles and theme (DOCX only).
    pub resolved_style: Option<RunStyle>,
    pub can_edit: bool,
    pub hyperlink_id: Option<String>,
    pub target: Option<String>,
    pub page_breaks: Vec<RunPageBreak>,
    /// Display-only looks (DOCX).
    pub display: RunDisplay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListKind {
    Bullet,
    Numbered,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Paragraph {
    pub id: String,
    pub text: String,
    pub style_id: Option<String>,
    pub alignment: Option<String>,
    pub spacing_before_points: Option<f64>,
    pub spacing_after_points: Option<f64>,
    pub line_spacing_multiple: Option<f64>,
    pub list_kind: Option<ListKind>,
    pub list_level: Option<u32>,
    pub list_number: Option<u32>,
    pub runs: Vec<Run>,
    /// Text with tracked insertions rejected (DOCX review view).
    pub original_text: Option<String>,
    pub original_runs: Option<Vec<Run>>,
    pub revision_ids: Vec<String>,
    /// Shown and kept, but not edited (DOCX): see `LockedContent`. A run in an
    /// editable paragraph can be locked on its own, with `Run::can_edit`.
    pub locked: bool,
    /// Display-only looks (DOCX).
    pub display: ParagraphDisplay,
}

/// A kind of content Markie shows and saves unchanged, but does not edit, in
/// a Word file whose other content it does (DOCX).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LockedContent {
    CoverPage,
    TableOfContents,
    TextBox,
    Shape,
    Picture,
    Chart,
    Diagram,
    EmbeddedObject,
    Note,
    Table,
    Equation,
    HiddenText,
    TrackedChange,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    Portrait,
    Landscape,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageLayout {
    pub width_points: f64,
    pub height_points: f64,
    pub orientation: Orientation,
    pub margin_top_points: f64,
    pub margin_right_points: f64,
    pub margin_bottom_points: f64,
    pub margin_left_points: f64,
}

impl Default for PageLayout {
    fn default() -> Self {
        DEFAULT_PAGE_LAYOUT
    }
}

pub const DEFAULT_PAGE_LAYOUT: PageLayout = PageLayout {
    width_points: 612.0,
    height_points: 792.0,
    orientation: Orientation::Portrait,
    margin_top_points: 72.0,
    margin_right_points: 72.0,
    margin_bottom_points: 72.0,
    margin_left_points: 72.0,
};

/// How Word lays a file out on pages (DOCX): its sections and their headers
/// and footers. Display only, like `ParagraphDisplay`: it is never written
/// back, and nothing that edits the document reads it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageSetup {
    /// The body's sections in order. Empty for a file with no Word
    /// sections (RTF, ODT): it has one, `RichDocument::page_layout`.
    pub sections: Vec<Section>,
    /// Headers and footers, which sections refer to by index.
    pub stories: Vec<Story>,
    /// `w:evenAndOddHeaders`: even pages take the even header and footer.
    pub even_and_odd: bool,
    /// `w:background`: the page color, six hex digits.
    pub color: Option<String>,
}

/// How a section starts (`w:type`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SectionStart {
    #[default]
    NextPage,
    Continuous,
    EvenPage,
    OddPage,
    NextColumn,
}

/// A section's columns (`w:cols`).
#[derive(Clone, Debug, PartialEq)]
pub struct Columns {
    /// Each column's width and the space after it, in points, when the
    /// file sets them one by one. Empty for equal columns.
    pub widths: Vec<(f64, f64)>,
    pub count: u32,
    pub space_points: f64,
    /// `w:sep`: a line between columns.
    pub separator: bool,
}

impl Default for Columns {
    fn default() -> Self {
        Self { widths: Vec::new(), count: 1, space_points: 36.0, separator: false }
    }
}

/// A section's headers or footers: the story for the default, first and
/// even pages, as indices into `PageSetup::stories`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StorySet {
    pub default: Option<usize>,
    pub first: Option<usize>,
    pub even: Option<usize>,
}

/// A page border (`w:pgBorders`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageBorders {
    pub borders: Borders,
    /// The borders' space is measured from the text, not the paper's edge.
    pub from_text: bool,
    /// Only on the first page (`w:display="firstPage"`), or on every page
    /// but the first (`notFirstPage`).
    pub first_only: bool,
    pub not_first: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Section {
    /// Body blocks before this index, after the previous section's end,
    /// are in this section.
    pub end: usize,
    pub layout: PageLayout,
    /// From the paper's edge to the header's top and the footer's bottom.
    pub header_points: f64,
    pub footer_points: f64,
    pub start: SectionStart,
    pub columns: Columns,
    /// `w:titlePg`: the first page takes the first-page header and footer.
    pub title_page: bool,
    /// `w:pgNumType`: where page numbers restart, and their format
    /// (`decimal`, `lowerRoman`, `upperLetter`...).
    pub number_start: Option<u32>,
    pub number_format: Option<String>,
    pub headers: StorySet,
    pub footers: StorySet,
    pub borders: Option<PageBorders>,
}

/// A field whose text depends on the page it is drawn on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageField {
    Page,
    NumPages,
    SectionPages,
}

/// Text drawn large and faint behind every page: Word's watermark.
#[derive(Clone, Debug, PartialEq)]
pub struct Watermark {
    pub text: String,
    pub font_family: Option<String>,
    /// Six hex digits.
    pub color: Option<String>,
    pub opacity: f64,
    /// Clockwise, in degrees.
    pub rotation: f64,
    pub width_points: f64,
    pub height_points: f64,
}

/// A header or footer: its own paragraphs and tables, in no list of the
/// body's. Display only.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Story {
    pub blocks: Vec<Block>,
    pub paragraphs: Vec<Paragraph>,
    pub tables: Vec<Table>,
    /// Runs whose text is a page-number field's result: the view draws the
    /// page's own number there.
    pub fields: Vec<(String, PageField)>,
    pub watermark: Option<Watermark>,
}

impl Story {
    pub fn paragraph(&self, id: &str) -> Option<&Paragraph> {
        self.paragraphs.iter().find(|p| p.id == id)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TableCell {
    /// Ids into `RichDocument::paragraphs`.
    pub paragraph_ids: Vec<String>,
    /// The cell's paragraphs and nested tables in order (DOCX); empty when
    /// the cell holds paragraphs only, which `paragraph_ids` lists. A nested
    /// table is in `RichDocument::tables` but in no list of body blocks.
    pub blocks: Vec<Block>,
    /// Display-only looks (DOCX).
    pub display: CellDisplay,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TableRow {
    pub cells: Vec<TableCell>,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    pub id: String,
    pub rows: Vec<TableRow>,
    /// Shown and kept, but not edited (DOCX): see `LockedContent`.
    pub locked: bool,
    /// Display-only looks (DOCX).
    pub display: TableDisplay,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Paragraph(String),
    Table(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comment {
    pub id: String,
    pub paragraph_id: String,
    pub text: String,
    pub author: String,
    pub date: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedStyle {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageType {
    Png,
    Jpeg,
}

impl ImageType {
    pub fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
        }
    }
    pub fn from_mime(mime: &str) -> Option<Self> {
        match mime {
            "image/png" => Some(Self::Png),
            "image/jpeg" => Some(Self::Jpeg),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub id: String,
    pub paragraph_id: String,
    pub width_points: f64,
    pub height_points: f64,
    pub alt_text: String,
    pub content_type: ImageType,
    /// An inline picture's place in its paragraph's text, as a byte offset:
    /// Word draws it there, on the baseline. `None` for a floating picture.
    pub inline_offset: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NoteKind {
    Footnote,
    Endnote,
}

/// A footnote or endnote (DOCX). Display only: its paragraphs are in
/// `RichDocument::paragraphs` but in no list of body blocks, and its mark in
/// the text is locked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub kind: NoteKind,
    /// The number Word draws for it, in the note's own format.
    pub mark: String,
    pub paragraph_ids: Vec<String>,
    /// Where its first mark sits in the body, for Page view's foot of the
    /// page. `None` when the mark is outside the body's paragraphs (in a
    /// text box).
    pub reference: Option<NoteReference>,
}

/// A note's mark in the body: its paragraph (a table cell's included) and
/// the byte of the paragraph's text the mark is drawn before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoteReference {
    pub paragraph_id: String,
    /// The run that holds the mark.
    pub run_id: String,
    pub offset: usize,
}

/// A drawing's color: six hex digits and an opacity from 0 to 1 (DOCX only).
#[derive(Clone, Debug, PartialEq)]
pub struct ShapeColor {
    pub rgb: String,
    pub alpha: f64,
}

/// How a shape is filled (DOCX only). Display only.
#[derive(Clone, Debug, PartialEq)]
pub enum ShapeFill {
    Solid(ShapeColor),
    /// Color stops from 0 to 1 along a line at `angle_degrees`: 0 runs left
    /// to right and the angle turns clockwise, as DrawingML's `a:lin` does.
    Gradient { angle_degrees: f64, stops: Vec<(f64, ShapeColor)> },
}

/// A shape's outline (DOCX only). Display only.
#[derive(Clone, Debug, PartialEq)]
pub struct ShapeLine {
    pub color: ShapeColor,
    pub width_points: f64,
    pub dashed: bool,
}

/// One step of a shape's outline, in points from the shape's top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathStep {
    Move(f64, f64),
    Line(f64, f64),
    /// Two control points, then the end point.
    Cubic([f64; 6]),
    Close,
}

/// One outline of a shape. A preset shape (`rect`, `ellipse`, `homePlate`)
/// and a custom one (`a:custGeom`) both come as paths.
#[derive(Clone, Debug, PartialEq)]
pub struct ShapePath {
    pub steps: Vec<PathStep>,
    pub filled: bool,
    pub stroked: bool,
}

/// Where a text box's text sits when it is shorter than the box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextAnchor {
    #[default]
    Top,
    Middle,
    Bottom,
}

/// The text inside a text box or shape (DOCX only).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShapeText {
    /// Paragraphs and tables, as ids into the document's own lists. They are
    /// not body blocks.
    pub blocks: Vec<Block>,
    /// Space between the box's edge and its text: left, top, right, bottom.
    pub insets_points: [f64; 4],
    pub anchor: TextAnchor,
    /// The box grows to fit its text (`a:spAutoFit`) instead of clipping it.
    pub grows: bool,
}

/// One drawn piece of a floating object: a shape with its fill and outline,
/// a picture, a text box, or any of them together. Measured in points from
/// the object's top left.
#[derive(Clone, Debug, PartialEq)]
pub struct DrawnShape {
    pub left_points: f64,
    pub top_points: f64,
    pub width_points: f64,
    pub height_points: f64,
    /// The outline is the shape's own box, so a view may draw it as one.
    pub rectangle: bool,
    pub paths: Vec<ShapePath>,
    pub fill: Option<ShapeFill>,
    pub line: Option<ShapeLine>,
    /// A picture from `RichDocument::images`, stretched over the shape's box.
    pub picture_id: Option<String>,
    pub text: Option<ShapeText>,
}

/// How text makes room for a floating object (`wp:wrap*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FloatWrap {
    None,
    Square,
    Tight,
    Through,
    TopAndBottom,
}

/// Where a floating object's top edge is measured from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FloatTop {
    /// Points below the top edge of the page that holds the anchor.
    Page(f64),
    /// Points below the top of the paragraph that holds the anchor.
    Paragraph(f64),
}

/// A drawing Word places at a position of its own rather than in a line of
/// text: a text box, a shape, a group of them, a floating picture, or a
/// chart's fallback picture (DOCX only). Display only: nothing here is ever
/// written back, and its anchor in the text is locked.
#[derive(Clone, Debug, PartialEq)]
pub struct FloatingObject {
    pub id: String,
    /// The paragraph that holds the anchor.
    pub paragraph_id: String,
    /// Points from the page's left edge.
    pub left_points: f64,
    pub top: FloatTop,
    pub width_points: f64,
    pub height_points: f64,
    /// Drawn under the text (`behindDoc`) rather than over it.
    pub behind_text: bool,
    /// Word's stacking order (`relativeHeight`): higher draws on top.
    pub z_order: u64,
    pub wrap: FloatWrap,
    /// The room Word keeps between the object and wrapped text: top, right,
    /// bottom, left.
    pub distance_points: [f64; 4],
    /// In the line of text (`wp:inline`) rather than at a position: a shape or
    /// a group drawn where its paragraph starts, as a picture is.
    pub inline: bool,
    pub shapes: Vec<DrawnShape>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hyperlink {
    pub id: String,
    pub paragraph_id: String,
    pub text: String,
    pub target: String,
    pub run_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageBreak {
    pub id: String,
    pub paragraph_id: String,
    pub run_id: String,
    /// Byte offset in the paragraph's visible text.
    pub offset: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RevisionKind {
    Insertion,
    Deletion,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Revision {
    pub id: String,
    pub paragraph_id: String,
    pub kind: RevisionKind,
    pub author: String,
    pub date: String,
    pub text: String,
}

/// The shared editor projection: what a UI renders for any rich format.
#[derive(Clone, Debug, PartialEq)]
pub struct RichDocument {
    pub format: Format,
    pub text: String,
    pub original_text: Option<String>,
    pub revisions: Vec<Revision>,
    pub paragraphs: Vec<Paragraph>,
    pub tables: Vec<Table>,
    pub blocks: Vec<Block>,
    pub page_layout: PageLayout,
    /// Sections, headers and footers (DOCX). Display only.
    pub pages: PageSetup,
    pub comments: Vec<Comment>,
    pub styles: Vec<NamedStyle>,
    pub images: Vec<Picture>,
    /// Text boxes, shapes and floating pictures at their anchors (DOCX).
    /// Display only. A floating picture is in `images` too, for its bytes.
    pub floats: Vec<FloatingObject>,
    pub hyperlinks: Vec<Hyperlink>,
    pub page_breaks: Vec<PageBreak>,
    /// Footnotes, then endnotes, in the order their marks appear (DOCX).
    pub notes: Vec<Note>,
    pub metadata: BTreeMap<String, String>,
    pub diagnostics: Vec<Diagnostic>,
    /// The kinds of content in the file that stay as they are while the rest
    /// is edited, each once (DOCX).
    pub locked: Vec<LockedContent>,
    pub can_edit: bool,
    pub revision: u64,
    pub modified: bool,
}

impl RichDocument {
    pub fn paragraph(&self, id: &str) -> Option<&Paragraph> {
        self.paragraphs.iter().find(|p| p.id == id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEdit {
    pub run_id: String,
    pub text: String,
}

/// A paragraph format change; `None` leaves a property, `Some(None)` clears it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParagraphFormat {
    pub style_id: Option<Option<String>>,
    pub alignment: Option<Option<String>>,
    pub spacing_before_points: Option<Option<f64>>,
    pub spacing_after_points: Option<Option<f64>>,
    pub line_spacing_multiple: Option<Option<f64>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paper {
    Letter,
    A4,
    Legal,
}

impl Paper {
    pub fn size(self) -> (f64, f64) {
        match self {
            Self::Letter => (612.0, 792.0),
            Self::A4 => (595.3, 841.9),
            Self::Legal => (612.0, 1008.0),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PageLayoutChange {
    pub paper: Option<Paper>,
    pub orientation: Option<Orientation>,
    pub margin_top_points: Option<f64>,
    pub margin_right_points: Option<f64>,
    pub margin_bottom_points: Option<f64>,
    pub margin_left_points: Option<f64>,
}

/// Where a new block goes. TypeScript spells these `undefined`, `null` and an id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InsertAt {
    /// Before the final section properties (the end of the body).
    End,
    /// At the very start of the body.
    Start,
    After(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImageInput {
    pub after_paragraph_id: InsertAt,
    pub bytes: Vec<u8>,
    pub content_type: ImageType,
    pub width_points: f64,
    pub height_points: f64,
    pub alt_text: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Operation {
    FormatRun { run_id: String, style: RunFormat },
    FormatRange { paragraph_id: String, start: usize, end: usize, style: RunFormat },
    ReplaceParagraph { paragraph_id: String, text: String },
    InsertParagraph { after_paragraph_id: InsertAt, text: String },
    DeleteParagraph { paragraph_id: String },
    FormatParagraph { paragraph_id: String, format: ParagraphFormat },
    SetPageLayout { layout: PageLayoutChange },
    InsertTable { after_paragraph_id: InsertAt, rows: usize, columns: usize, cells: Option<Vec<Vec<String>>> },
    DeleteTable { table_id: String },
    SetList { paragraph_id: String, kind: Option<ListKind> },
    InsertImage(ImageInput),
    DeleteImage { image_id: String },
    SetHyperlink { paragraph_id: String, start: usize, end: usize, target: String },
    UpdateHyperlink { hyperlink_id: String, target: String },
    RemoveHyperlink { hyperlink_id: String },
    InsertPageBreak { paragraph_id: String, offset: usize },
    RemovePageBreak { page_break_id: String },
    TrackParagraphText { paragraph_id: String, text: String, author: String },
    AcceptRevision { revision_id: String },
    RejectRevision { revision_id: String },
    AcceptAllRevisions,
    RejectAllRevisions,
    AddComment { paragraph_id: String, text: String, author: String },
    DeleteComment { comment_id: String },
}

impl Operation {
    pub fn name(&self) -> &'static str {
        match self {
            Self::FormatRun { .. } => "format-run",
            Self::FormatRange { .. } => "format-range",
            Self::ReplaceParagraph { .. } => "replace-paragraph",
            Self::InsertParagraph { .. } => "insert-paragraph",
            Self::DeleteParagraph { .. } => "delete-paragraph",
            Self::FormatParagraph { .. } => "format-paragraph",
            Self::SetPageLayout { .. } => "set-page-layout",
            Self::InsertTable { .. } => "insert-table",
            Self::DeleteTable { .. } => "delete-table",
            Self::SetList { .. } => "set-list",
            Self::InsertImage(_) => "insert-image",
            Self::DeleteImage { .. } => "delete-image",
            Self::SetHyperlink { .. } => "set-hyperlink",
            Self::UpdateHyperlink { .. } => "update-hyperlink",
            Self::RemoveHyperlink { .. } => "remove-hyperlink",
            Self::InsertPageBreak { .. } => "insert-page-break",
            Self::RemovePageBreak { .. } => "remove-page-break",
            Self::TrackParagraphText { .. } => "track-paragraph-text",
            Self::AcceptRevision { .. } => "accept-revision",
            Self::RejectRevision { .. } => "reject-revision",
            Self::AcceptAllRevisions => "accept-all-revisions",
            Self::RejectAllRevisions => "reject-all-revisions",
            Self::AddComment { .. } => "add-comment",
            Self::DeleteComment { .. } => "delete-comment",
        }
    }
}

/// A session-local caret position: byte offset on a grapheme boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextPosition {
    pub paragraph_id: String,
    pub offset: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextRange {
    pub anchor: TextPosition,
    pub focus: TextPosition,
}

/// JavaScript `Math.round`: halves round toward positive infinity.
pub(crate) fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

/// JavaScript `String(number)` for the finite values this crate writes.
pub(crate) fn js_number(value: f64) -> String {
    if value == value.trunc() && value.abs() < 1e21 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}
