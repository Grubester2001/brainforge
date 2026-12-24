//! Page layout for PDF export: blocks become lines of measured text, and lines are
//! placed top to bottom on A4 pages, starting a new page when one is full.
//!
//! Line breaking ([`Layout::break_lines`]) is separate from placing lines, so tables
//! can measure every cell of a row before drawing it.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use brainforge_markdown::{
    Alignment, Block, BlockKind, CodeTheme, Destination, HtmlRun, Inline, InlineKind, Link,
    Subpath, Table, highlight_code, html_runs, parse_document, render_mermaid,
};
use krilla::image::Image as PdfImage;
use resvg::{tiny_skia, usvg};

use super::fonts::{FaceId, Family, Fonts, PlacedGlyph};
use crate::{
    Image, ImageFormat, MAX_EMBED_DEPTH, Resolver, image_format_of, lone_embed, plain_text,
    property_text, slug, target_text,
};

/// A4 width in points.
pub const PAGE_WIDTH: f32 = 595.28;
/// A4 height in points.
pub const PAGE_HEIGHT: f32 = 841.89;
/// Page margin (2 cm) on every side.
const MARGIN: f32 = 56.7;
const BODY_SIZE: f32 = 11.0;
const CODE_SIZE: f32 = 9.0;
const SMALL_SIZE: f32 = 9.0;
const TITLE_SIZE: f32 = 22.0;
/// Heading sizes for levels 1 to 6.
const HEADING_SIZES: [f32; 6] = [19.0, 16.5, 14.5, 13.0, 12.0, 11.0];
/// Line height as a multiple of the font size.
const LINE_HEIGHT: f32 = 1.45;
const PARAGRAPH_GAP: f32 = 7.0;
/// Gap after paragraphs inside list items.
const LIST_GAP: f32 = 2.0;
/// Indent of list items, quotes and callouts.
const INDENT: f32 = 18.0;
/// Padding inside code blocks, callouts and table cells.
const PADDING: f32 = 5.0;
/// SVGs are drawn at three times their size, so diagrams stay sharp when printed.
const SVG_SCALE: f32 = 3.0;
/// Largest side of a drawn SVG, in pixels.
const MAX_SVG_PIXELS: f32 = 6000.0;
/// CSS pixels to points.
const PX_TO_PT: f32 = 0.75;

const TEXT: Rgb = Rgb(34, 34, 34);
const MUTED: Rgb = Rgb(110, 110, 110);
const ACCENT: Rgb = Rgb(90, 73, 214);
const CODE_BACKGROUND: Rgb = Rgb(244, 244, 244);
const HIGHLIGHT: Rgb = Rgb(255, 243, 163);
const RULE: Rgb = Rgb(205, 205, 205);
const HEADER_BACKGROUND: Rgb = Rgb(246, 246, 246);

/// A color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

/// Where a link goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    /// A web address.
    Url(Rc<str>),
    /// A heading of this note, by anchor.
    Heading(String),
}

/// A rectangle: left, top, width, height in points (y grows downwards).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width.
    pub width: f32,
    /// Height.
    pub height: f32,
}

/// Something drawn on a page.
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    /// Glyphs of one face on one baseline.
    Text {
        /// Left end of the baseline.
        x: f32,
        /// Baseline height.
        baseline: f32,
        /// Font size.
        size: f32,
        /// Face that draws the glyphs.
        face: FaceId,
        /// The glyphs, one per character of `text`.
        glyphs: Vec<PlacedGlyph>,
        /// The characters (for copying text out of the PDF).
        text: String,
        /// Fill color.
        color: Rgb,
        /// Drawn thicker (the fonts have no bold).
        bold: bool,
        /// Drawn slanted (the fonts have no italic).
        italic: bool,
    },
    /// A filled rectangle.
    Fill {
        /// Where.
        area: Area,
        /// Fill color.
        color: Rgb,
    },
    /// A straight line.
    Line {
        /// Start point.
        from: (f32, f32),
        /// End point.
        to: (f32, f32),
        /// Stroke width.
        width: f32,
        /// Stroke color.
        color: Rgb,
    },
    /// An image from [`Laid::images`].
    Image {
        /// Where.
        area: Area,
        /// Index in [`Laid::images`].
        image: usize,
    },
}

/// One page's content.
#[derive(Debug, Clone, Default)]
pub struct Page {
    /// Backgrounds, drawn first.
    pub under: Vec<Item>,
    /// Text, lines and images, drawn over the backgrounds.
    pub over: Vec<Item>,
    /// Clickable areas.
    pub links: Vec<(Area, LinkTarget)>,
}

/// A heading, for the PDF's outline (bookmarks).
#[derive(Debug, Clone, PartialEq)]
pub struct OutlineEntry {
    /// Heading level, 1 to 6.
    pub level: u8,
    /// Heading text.
    pub title: String,
    /// Page index.
    pub page: usize,
    /// Top of the heading on its page.
    pub y: f32,
}

/// A laid-out document.
pub struct Laid {
    /// The pages, in order.
    pub pages: Vec<Page>,
    /// Images the pages draw.
    pub images: Vec<PdfImage>,
    /// Headings in order.
    pub outline: Vec<OutlineEntry>,
    /// Heading anchors to their page and position.
    pub anchors: HashMap<String, (usize, f32)>,
}

/// How a run of text looks.
#[derive(Debug, Clone, PartialEq)]
struct Style {
    family: Family,
    size: f32,
    bold: bool,
    italic: bool,
    strike: bool,
    background: Option<Rgb>,
    color: Rgb,
    link: Option<LinkTarget>,
}

impl Style {
    fn body() -> Self {
        Self {
            family: Family::Sans,
            size: BODY_SIZE,
            bold: false,
            italic: false,
            strike: false,
            background: None,
            color: TEXT,
            link: None,
        }
    }

    fn code(&self) -> Self {
        Self {
            family: Family::Mono,
            size: self.size * CODE_SIZE / BODY_SIZE,
            ..self.clone()
        }
    }
}

/// A unit of inline content before line breaking.
#[derive(Debug, Clone)]
enum Atom {
    /// Text with no break opportunity inside.
    Word(String, Style),
    /// A space: lines may break here. `keep` spaces (in code) are never dropped.
    Space { style: Style, keep: bool },
    /// A forced line break.
    Break,
    /// An inline image: index, width, height.
    Image(usize, f32, f32),
}

/// What a placed piece of a line shows.
#[derive(Debug, Clone)]
enum PieceKind {
    Text(String, Style),
    Image(usize, f32),
}

/// A piece of a line at an offset from the line's start.
#[derive(Debug, Clone)]
struct Piece {
    x: f32,
    width: f32,
    kind: PieceKind,
}

/// A broken line: its pieces, width, height and baseline offset from its top.
#[derive(Debug, Clone, Default)]
struct LineBox {
    pieces: Vec<Piece>,
    width: f32,
    height: f32,
    baseline: f32,
}

impl LineBox {
    fn push(&mut self, width: f32, kind: PieceKind) {
        let (above, below) = match &kind {
            PieceKind::Text(_, style) => text_extent(style.size),
            PieceKind::Image(_, height) => (*height, 2.0),
        };
        self.baseline = self.baseline.max(above);
        self.height = self.height.max(self.baseline + below);
        self.pieces.push(Piece {
            x: self.width,
            width,
            kind,
        });
        self.width += width;
    }
}

/// Space a line of text at `size` needs above and below its baseline.
fn text_extent(size: f32) -> (f32, f32) {
    let leading = (size * LINE_HEIGHT - size) / 2.0;
    (leading + size * 0.8, size * 0.2 + leading)
}

/// Lay out a note.
///
/// # Arguments
///
/// * `title` - Shown at the top of the first page
/// * `markdown` - The note's text
/// * `resolver` - Finds embedded images and notes
/// * `fonts` - The document's fonts
pub fn lay_out(title: &str, markdown: &str, resolver: &dyn Resolver, fonts: &mut Fonts) -> Laid {
    let document = parse_document(markdown);
    let mut layout = Layout {
        fonts,
        resolver,
        pages: vec![Page::default()],
        y: MARGIN,
        left: MARGIN,
        right: PAGE_WIDTH - MARGIN,
        gap: PARAGRAPH_GAP,
        depth: 0,
        images: Vec::new(),
        outline: Vec::new(),
        anchors: HashMap::new(),
        slugs: HashMap::new(),
        svg_options: None,
    };
    let title_style = Style {
        size: TITLE_SIZE,
        bold: true,
        ..Style::body()
    };
    let mut atoms = Vec::new();
    push_text(title, &title_style, &mut atoms);
    layout.paragraph(&atoms, 10.0);
    if let Some(frontmatter) = document.frontmatter() {
        let small = Style {
            size: SMALL_SIZE,
            color: MUTED,
            ..Style::body()
        };
        for property in frontmatter.properties() {
            let mut atoms = Vec::new();
            push_text(
                &format!("{}: ", property.key()),
                &Style {
                    bold: true,
                    ..small.clone()
                },
                &mut atoms,
            );
            push_text(&property_text(property.value()), &small, &mut atoms);
            layout.paragraph(&atoms, 1.0);
        }
        layout.y += PARAGRAPH_GAP;
    }
    layout.blocks(document.blocks());
    Laid {
        pages: layout.pages,
        images: layout.images,
        outline: layout.outline,
        anchors: layout.anchors,
    }
}

/// Split text into words and spaces.
fn push_text(text: &str, style: &Style, atoms: &mut Vec<Atom>) {
    for (index, word) in text.split(char::is_whitespace).enumerate() {
        if index > 0 {
            atoms.push(Atom::Space {
                style: style.clone(),
                keep: false,
            });
        }
        if !word.is_empty() {
            atoms.push(Atom::Word(word.to_owned(), style.clone()));
        }
    }
}

/// Split code into words, kept spaces and line breaks (tabs are four spaces).
fn push_code(text: &str, style: &Style, atoms: &mut Vec<Atom>) {
    let mut word = String::new();
    let flush = |word: &mut String, atoms: &mut Vec<Atom>| {
        if !word.is_empty() {
            atoms.push(Atom::Word(std::mem::take(word), style.clone()));
        }
    };
    for character in text.chars() {
        match character {
            '\n' => {
                flush(&mut word, atoms);
                atoms.push(Atom::Break);
            }
            ' ' | '\t' => {
                flush(&mut word, atoms);
                let count = if character == '\t' { 4 } else { 1 };
                for _ in 0..count {
                    atoms.push(Atom::Space {
                        style: style.clone(),
                        keep: true,
                    });
                }
            }
            '\r' => {}
            other => word.push(other),
        }
    }
    flush(&mut word, atoms);
}

/// The colors of a callout type: bar and background.
fn callout_colors(kind: &str) -> (Rgb, Rgb) {
    match kind {
        "warning" | "caution" | "attention" => (Rgb(255, 145, 0), Rgb(255, 244, 229)),
        "danger" | "error" | "bug" | "failure" | "fail" | "missing" => {
            (Rgb(255, 82, 82), Rgb(255, 237, 237))
        }
        "tip" | "hint" | "important" | "success" | "check" | "done" => {
            (Rgb(0, 191, 165), Rgb(230, 248, 245))
        }
        "question" | "help" | "faq" => (Rgb(192, 144, 0), Rgb(253, 246, 221)),
        "quote" | "cite" | "example" => (Rgb(158, 158, 158), Rgb(244, 244, 244)),
        _ => (Rgb(68, 138, 255), Rgb(238, 244, 255)),
    }
}

/// Layout state while pages are filled.
struct Layout<'a> {
    fonts: &'a mut Fonts,
    resolver: &'a dyn Resolver,
    pages: Vec<Page>,
    /// Top of the next line on the last page.
    y: f32,
    /// Left edge of the current column (moves in for lists and quotes).
    left: f32,
    right: f32,
    /// Gap after paragraphs (smaller inside list items).
    gap: f32,
    /// How many embedded notes deep layout is.
    depth: usize,
    images: Vec<PdfImage>,
    outline: Vec<OutlineEntry>,
    anchors: HashMap<String, (usize, f32)>,
    /// Anchors used so far, to number repeated headings like the HTML export.
    slugs: HashMap<String, usize>,
    /// SVG settings with the bundled font, made on first use.
    svg_options: Option<usvg::Options<'static>>,
}

impl Layout<'_> {
    fn page(&mut self) -> &mut Page {
        let last = self.pages.len() - 1;
        &mut self.pages[last]
    }

    fn width(&self) -> f32 {
        self.right - self.left
    }

    /// Start a new page if `height` does not fit below the current position.
    fn ensure(&mut self, height: f32) {
        if self.y + height > PAGE_HEIGHT - MARGIN && self.y > MARGIN + 0.5 {
            self.pages.push(Page::default());
            self.y = MARGIN;
        }
    }

    /// The vertical stretches from `(page, top)` to the current position, one per
    /// page, for bars and backgrounds that span page breaks.
    fn stretches(&self, page: usize, top: f32) -> Vec<(usize, f32, f32)> {
        let last = self.pages.len() - 1;
        (page..=last)
            .map(|index| {
                let start = if index == page { top } else { MARGIN };
                let end = if index == last {
                    self.y
                } else {
                    PAGE_HEIGHT - MARGIN
                };
                (index, start, end)
            })
            .filter(|(_, start, end)| end > start)
            .collect()
    }

    /// Lay out `content` indented by `inset`, with a bar at its left and an optional
    /// background, both following it across page breaks.
    fn framed(&mut self, bar: Rgb, background: Option<Rgb>, content: impl FnOnce(&mut Self)) {
        let (page, top) = (self.pages.len() - 1, self.y);
        let left = self.left;
        self.left += INDENT;
        self.right -= if background.is_some() { PADDING } else { 0.0 };
        if background.is_some() {
            self.y += PADDING;
        }
        content(self);
        if background.is_some() {
            self.y += PADDING - self.gap.min(PADDING);
            self.right += PADDING;
        }
        self.left = left;
        for (index, start, end) in self.stretches(page, top) {
            let target = &mut self.pages[index];
            if let Some(color) = background {
                target.under.push(Item::Fill {
                    area: Area {
                        x: left,
                        y: start,
                        width: self.right - left,
                        height: end - start,
                    },
                    color,
                });
            }
            target.over.push(Item::Line {
                from: (left + 1.5, start),
                to: (left + 1.5, end),
                width: 3.0,
                color: bar,
            });
        }
        self.y += self.gap;
    }

    fn blocks(&mut self, blocks: &[Block]) {
        for block in blocks {
            self.block(block);
        }
    }

    fn block(&mut self, block: &Block) {
        match block.kind() {
            BlockKind::Paragraph(inlines) => match lone_embed(inlines) {
                Some(link) => self.block_embed(link),
                None => {
                    let atoms = self.atoms(inlines, &Style::body());
                    self.paragraph(&atoms, self.gap);
                }
            },
            BlockKind::Heading { level, content } => self.heading(*level, content),
            BlockKind::Quote(children) => self.framed(RULE, None, |layout| layout.blocks(children)),
            BlockKind::Callout(callout) => {
                let (bar, background) = callout_colors(callout.kind());
                self.framed(bar, Some(background), |layout| {
                    let style = Style {
                        bold: true,
                        color: bar,
                        ..Style::body()
                    };
                    let atoms = if callout.title().is_empty() {
                        let mut name = callout.kind().to_owned();
                        if let Some(first) = name.get_mut(0..1) {
                            first.make_ascii_uppercase();
                        }
                        let mut atoms = Vec::new();
                        push_text(&name, &style, &mut atoms);
                        atoms
                    } else {
                        layout.atoms(callout.title(), &style)
                    };
                    layout.paragraph(&atoms, 3.0);
                    layout.blocks(callout.body());
                });
            }
            BlockKind::List { start, items } => {
                let gap = self.gap;
                self.gap = LIST_GAP;
                for (number, item) in (start.unwrap_or(1)..).zip(items) {
                    self.ensure(BODY_SIZE * LINE_HEIGHT);
                    self.list_marker(start.map(|_| number), item.checked());
                    self.left += INDENT;
                    self.blocks(item.blocks());
                    self.left -= INDENT;
                }
                self.gap = gap;
                self.y += self.gap - LIST_GAP;
            }
            BlockKind::Code { language, code } => {
                let diagram = (language.as_deref() == Some("mermaid"))
                    .then(|| render_mermaid(code, CodeTheme::Light).ok())
                    .flatten()
                    .and_then(|svg| self.rasterize(svg.as_bytes()));
                match diagram {
                    Some((index, width, height)) => self.image_block(index, width, height),
                    None => self.code_block(language.as_deref(), code),
                }
            }
            BlockKind::Table(table) => self.table(table),
            BlockKind::Rule => {
                self.ensure(14.0);
                let y = self.y + 7.0;
                let (left, right) = (self.left, self.right);
                self.page().over.push(Item::Line {
                    from: (left, y),
                    to: (right, y),
                    width: 0.75,
                    color: RULE,
                });
                self.y += 14.0;
            }
            BlockKind::Html(html) => {
                let atoms = self.html_atoms(html, &Style::body());
                self.paragraph(&atoms, self.gap);
            }
            BlockKind::Footnote { label, blocks } => {
                let style = Style {
                    size: SMALL_SIZE,
                    color: MUTED,
                    ..Style::body()
                };
                let mut atoms = Vec::new();
                push_text(&format!("[{label}]"), &style, &mut atoms);
                self.paragraph(&atoms, 0.0);
                self.framed(RULE, None, |layout| layout.blocks(blocks));
            }
        }
    }

    fn heading(&mut self, level: u8, content: &[Inline]) {
        let index = usize::from(level.clamp(1, 6)) - 1;
        let style = Style {
            size: HEADING_SIZES[index],
            bold: true,
            ..Style::body()
        };
        if self.y > MARGIN + 0.5 {
            self.y += style.size * 0.5;
        }
        // Keep a heading with the first lines after it.
        self.ensure(style.size * LINE_HEIGHT + 2.0 * BODY_SIZE * LINE_HEIGHT);
        let title = plain_text(content);
        let base = slug(&title);
        let count = self.slugs.entry(base.clone()).or_insert(0);
        let anchor = if *count == 0 {
            base
        } else {
            format!("{base}-{count}")
        };
        *count += 1;
        let page = self.pages.len() - 1;
        self.anchors.entry(anchor).or_insert((page, self.y));
        self.outline.push(OutlineEntry {
            level,
            title,
            page,
            y: self.y,
        });
        let atoms = self.atoms(content, &style);
        self.paragraph(&atoms, 4.0);
    }

    /// Draw a list item's bullet, number or checkbox at the current line.
    fn list_marker(&mut self, number: Option<u64>, checked: Option<bool>) {
        let (above, _) = text_extent(BODY_SIZE);
        let baseline = self.y + above;
        let left = self.left;
        match (checked, number) {
            (Some(done), _) => {
                let box_size = BODY_SIZE * 0.72;
                let area = Area {
                    x: left + INDENT - box_size - 5.0,
                    y: baseline - box_size,
                    width: box_size,
                    height: box_size,
                };
                let page = self.page();
                if done {
                    page.over.push(Item::Fill {
                        area,
                        color: ACCENT,
                    });
                } else {
                    let (x0, y0, x1, y1) =
                        (area.x, area.y, area.x + area.width, area.y + area.height);
                    for (from, to) in [
                        ((x0, y0), (x1, y0)),
                        ((x1, y0), (x1, y1)),
                        ((x1, y1), (x0, y1)),
                        ((x0, y1), (x0, y0)),
                    ] {
                        page.over.push(Item::Line {
                            from,
                            to,
                            width: 0.8,
                            color: MUTED,
                        });
                    }
                }
            }
            (None, Some(number)) => {
                let text = format!("{number}.");
                let width = self.fonts.width(Family::Sans, &text, BODY_SIZE);
                self.text(left + INDENT - width - 4.0, baseline, &text, &Style::body());
            }
            (None, None) => self.text(left + INDENT - 10.0, baseline, "\u{2022}", &Style::body()),
        }
    }

    /// Break `atoms` into lines and place them, then leave `gap` below.
    fn paragraph(&mut self, atoms: &[Atom], gap: f32) {
        let width = self.width();
        for line in self.break_lines(atoms, width) {
            self.ensure(line.height);
            let (x, y) = (self.left, self.y);
            self.place_line(&line, x, y);
            self.y += line.height;
        }
        self.y += gap;
    }

    /// Greedy line breaking: words go on the line until the next one does not fit;
    /// a word wider than a whole line is split between characters.
    fn break_lines(&mut self, atoms: &[Atom], width: f32) -> Vec<LineBox> {
        let mut lines = Vec::new();
        let mut line = LineBox::default();
        let mut pending: Option<(f32, Style)> = None;
        let mut index = 0;
        while index < atoms.len() {
            match &atoms[index] {
                Atom::Break => {
                    if line.pieces.is_empty() {
                        line.push(0.0, PieceKind::Text(String::new(), Style::body()));
                    }
                    lines.push(std::mem::take(&mut line));
                    pending = None;
                    index += 1;
                }
                Atom::Space { style, keep } => {
                    let space = self.fonts.width(style.family, " ", style.size);
                    if *keep {
                        if !line.pieces.is_empty() && line.width + space > width {
                            lines.push(std::mem::take(&mut line));
                        }
                        line.push(space, PieceKind::Text(" ".to_owned(), style.clone()));
                    } else if !line.pieces.is_empty() {
                        pending = Some((space, style.clone()));
                    }
                    index += 1;
                }
                Atom::Word(..) | Atom::Image(..) => {
                    // A chunk: the words and images up to the next break opportunity.
                    let end = atoms[index..]
                        .iter()
                        .position(|atom| matches!(atom, Atom::Space { .. } | Atom::Break))
                        .map_or(atoms.len(), |offset| index + offset);
                    let chunk = &atoms[index..end];
                    let chunk_width: f32 = chunk.iter().map(|atom| self.atom_width(atom)).sum();
                    let space = pending.as_ref().map_or(0.0, |(space, _)| *space);
                    if !line.pieces.is_empty() && line.width + space + chunk_width > width {
                        lines.push(std::mem::take(&mut line));
                        pending = None;
                    }
                    if let Some((space, style)) = pending.take() {
                        line.push(space, PieceKind::Text(" ".to_owned(), style));
                    }
                    for atom in chunk {
                        self.push_atom(atom, width, &mut line, &mut lines);
                    }
                    index = end;
                }
            }
        }
        if !line.pieces.is_empty() {
            lines.push(line);
        }
        lines
    }

    fn atom_width(&mut self, atom: &Atom) -> f32 {
        match atom {
            Atom::Word(text, style) => self.fonts.width(style.family, text, style.size),
            Atom::Image(_, width, _) => *width,
            Atom::Space { .. } | Atom::Break => 0.0,
        }
    }

    /// Put one word or image on the line, splitting a word that is too wide.
    fn push_atom(&mut self, atom: &Atom, width: f32, line: &mut LineBox, lines: &mut Vec<LineBox>) {
        match atom {
            Atom::Image(index, image_width, height) => {
                if !line.pieces.is_empty() && line.width + image_width > width {
                    lines.push(std::mem::take(line));
                }
                line.push(*image_width, PieceKind::Image(*index, *height));
            }
            Atom::Word(text, style) => {
                let word_width = self.fonts.width(style.family, text, style.size);
                if line.width + word_width <= width
                    || (line.pieces.is_empty() && word_width <= width)
                {
                    line.push(word_width, PieceKind::Text(text.clone(), style.clone()));
                    return;
                }
                let mut part = String::new();
                let mut part_width = 0.0;
                for character in text.chars() {
                    let advance = self.fonts.glyph(style.family, character).1.advance * style.size;
                    if line.width + part_width + advance > width
                        && !(line.pieces.is_empty() && part.is_empty())
                    {
                        if !part.is_empty() {
                            line.push(
                                part_width,
                                PieceKind::Text(std::mem::take(&mut part), style.clone()),
                            );
                        }
                        lines.push(std::mem::take(line));
                        part_width = 0.0;
                    }
                    part.push(character);
                    part_width += advance;
                }
                if !part.is_empty() {
                    line.push(part_width, PieceKind::Text(part, style.clone()));
                }
            }
            Atom::Space { .. } | Atom::Break => {}
        }
    }

    /// Draw a broken line with its top-left at `(x, top)`.
    fn place_line(&mut self, line: &LineBox, x: f32, top: f32) {
        let baseline = top + line.baseline;
        for piece in &line.pieces {
            let left = x + piece.x;
            match &piece.kind {
                PieceKind::Text(text, style) => {
                    if let Some(color) = style.background {
                        self.page().under.push(Item::Fill {
                            area: Area {
                                x: left,
                                y: baseline - style.size * 0.88,
                                width: piece.width,
                                height: style.size * 1.15,
                            },
                            color,
                        });
                    }
                    if style.strike {
                        let y = baseline - style.size * 0.28;
                        self.page().over.push(Item::Line {
                            from: (left, y),
                            to: (left + piece.width, y),
                            width: style.size * 0.06,
                            color: style.color,
                        });
                    }
                    if let Some(target) = &style.link {
                        let area = Area {
                            x: left,
                            y: baseline - style.size * 0.9,
                            width: piece.width,
                            height: style.size * 1.15,
                        };
                        self.page().links.push((area, target.clone()));
                    }
                    self.text(left, baseline, text, style);
                }
                PieceKind::Image(image, height) => {
                    let area = Area {
                        x: left,
                        y: baseline - height,
                        width: piece.width,
                        height: *height,
                    };
                    self.page().over.push(Item::Image {
                        area,
                        image: *image,
                    });
                }
            }
        }
    }

    /// Draw one run of text, split where the face changes (font fallback).
    fn text(&mut self, x: f32, baseline: f32, text: &str, style: &Style) {
        let mut x = x;
        let mut run: Option<(FaceId, String, Vec<PlacedGlyph>)> = None;
        let mut items = Vec::new();
        let flush =
            |run: (FaceId, String, Vec<PlacedGlyph>), x: &mut f32, items: &mut Vec<Item>| {
                let (face, text, glyphs) = run;
                let width: f32 = glyphs.iter().map(|glyph| glyph.advance).sum::<f32>() * style.size;
                items.push(Item::Text {
                    x: *x,
                    baseline,
                    size: style.size,
                    face,
                    glyphs,
                    text,
                    color: style.color,
                    bold: style.bold,
                    italic: style.italic,
                });
                *x += width;
            };
        for character in text.chars() {
            let (face, glyph) = self.fonts.glyph(style.family, character);
            match &mut run {
                Some((current, text, glyphs)) if *current == face => {
                    text.push(character);
                    glyphs.push(glyph);
                }
                _ => {
                    if let Some(done) = run.take() {
                        flush(done, &mut x, &mut items);
                    }
                    run = Some((face, character.to_string(), vec![glyph]));
                }
            }
        }
        if let Some(done) = run {
            flush(done, &mut x, &mut items);
        }
        self.page().over.extend(items);
    }

    fn code_block(&mut self, language: Option<&str>, code: &str) {
        let code = code.strip_suffix('\n').unwrap_or(code);
        let base = Style::body().code();
        let mut atoms = Vec::new();
        match language.and_then(|language| highlight_code(code, language, CodeTheme::Light)) {
            Some(spans) => {
                for span in spans {
                    let Some(text) = code.get(span.range()) else {
                        continue;
                    };
                    let [red, green, blue, _] = span.color();
                    let style = Style {
                        color: Rgb(red, green, blue),
                        bold: span.is_bold(),
                        italic: span.is_italic(),
                        ..base.clone()
                    };
                    push_code(text, &style, &mut atoms);
                }
            }
            None => push_code(code, &base, &mut atoms),
        }
        let width = self.width() - 2.0 * PADDING;
        let lines = self.break_lines(&atoms, width);
        let (page, top) = (self.pages.len() - 1, self.y);
        self.y += PADDING;
        for line in &lines {
            self.ensure(line.height + PADDING);
            let (x, y) = (self.left + PADDING, self.y);
            self.place_line(line, x, y);
            self.y += line.height;
        }
        self.y += PADDING;
        let (left, right) = (self.left, self.right);
        for (index, start, end) in self.stretches(page, top) {
            self.pages[index].under.push(Item::Fill {
                area: Area {
                    x: left,
                    y: start,
                    width: right - left,
                    height: end - start,
                },
                color: CODE_BACKGROUND,
            });
        }
        self.y += self.gap;
    }

    fn table(&mut self, table: &Table) {
        let columns = table
            .rows()
            .iter()
            .map(Vec::len)
            .chain([table.header().len()])
            .max()
            .unwrap_or(0);
        if columns == 0 {
            return;
        }
        let header_style = Style {
            bold: true,
            ..Style::body()
        };
        // Natural column widths, shrunk in proportion when the table is too wide.
        let mut widths = vec![24.0_f32; columns];
        for row in std::iter::once(table.header()).chain(table.rows().iter().map(Vec::as_slice)) {
            for (column, cell) in row.iter().enumerate() {
                let natural = self.fonts.width(Family::Sans, &plain_text(cell), BODY_SIZE)
                    + 2.0 * PADDING
                    + 2.0;
                widths[column] = widths[column].max(natural);
            }
        }
        let total: f32 = widths.iter().sum();
        if total > self.width() {
            let scale = self.width() / total;
            widths
                .iter_mut()
                .for_each(|width| *width = (*width * scale).max(24.0));
        }
        let rows = std::iter::once((table.header(), true))
            .chain(table.rows().iter().map(|row| (row.as_slice(), false)));
        for (row, header) in rows {
            let style = if header {
                &header_style
            } else {
                &Style::body()
            };
            let cells: Vec<Vec<LineBox>> = (0..columns)
                .map(|column| {
                    let atoms = row
                        .get(column)
                        .map(|cell| self.atoms(cell, style))
                        .unwrap_or_default();
                    self.break_lines(&atoms, widths[column] - 2.0 * PADDING)
                })
                .collect();
            let height = cells
                .iter()
                .map(|lines| lines.iter().map(|line| line.height).sum::<f32>())
                .fold(BODY_SIZE * LINE_HEIGHT, f32::max)
                + 2.0 * PADDING;
            self.ensure(height);
            let top = self.y;
            let mut x = self.left;
            for (column, lines) in cells.iter().enumerate() {
                let width = widths[column];
                let area = Area {
                    x,
                    y: top,
                    width,
                    height,
                };
                if header {
                    self.page().under.push(Item::Fill {
                        area,
                        color: HEADER_BACKGROUND,
                    });
                }
                let (x0, y0, x1, y1) = (x, top, x + width, top + height);
                for (from, to) in [
                    ((x0, y0), (x1, y0)),
                    ((x1, y0), (x1, y1)),
                    ((x1, y1), (x0, y1)),
                    ((x0, y1), (x0, y0)),
                ] {
                    self.page().over.push(Item::Line {
                        from,
                        to,
                        width: 0.5,
                        color: RULE,
                    });
                }
                let mut y = top + PADDING;
                for line in lines {
                    let free = width - 2.0 * PADDING - line.width;
                    let shift = match table.alignments().get(column) {
                        Some(Alignment::Center) => free / 2.0,
                        Some(Alignment::Right) => free,
                        Some(Alignment::Left | Alignment::None) | None => 0.0,
                    };
                    self.place_line(line, x + PADDING + shift.max(0.0), y);
                    y += line.height;
                }
                x += width;
            }
            self.y += height;
        }
        self.y += self.gap;
    }

    fn image_block(&mut self, index: usize, width: f32, height: f32) {
        self.ensure(height);
        let area = Area {
            x: self.left,
            y: self.y,
            width,
            height,
        };
        self.page().over.push(Item::Image { area, image: index });
        self.y += height + self.gap;
    }

    /// An embed alone in its paragraph: an image, or a note laid out in place.
    fn block_embed(&mut self, link: &Link) {
        if let Destination::Internal {
            target, subpath, ..
        } = link.destination()
        {
            if image_format_of(target).is_some() {
                if let Some((index, width, height)) = self
                    .resolver
                    .image(target)
                    .and_then(|image| self.load_image(&image))
                {
                    self.image_block(index, width, height);
                    return;
                }
            } else if self.depth < MAX_EMBED_DEPTH
                && let Some(markdown) = self.resolver.note(&target_text(target, subpath.as_ref()))
            {
                let document = parse_document(&markdown);
                self.depth += 1;
                self.framed(RULE, None, |layout| layout.blocks(document.blocks()));
                self.depth -= 1;
                return;
            }
        }
        // Missing or too deeply nested: the link's text, as a link would show.
        let style = Style {
            color: ACCENT,
            ..Style::body()
        };
        let atoms = self.atoms(link.content(), &style);
        self.paragraph(&atoms, self.gap);
    }

    /// Inline content as atoms.
    fn atoms(&mut self, inlines: &[Inline], style: &Style) -> Vec<Atom> {
        let mut atoms = Vec::new();
        self.push_inlines(inlines, style, &mut atoms);
        atoms
    }

    fn push_inlines(&mut self, inlines: &[Inline], style: &Style, atoms: &mut Vec<Atom>) {
        for inline in inlines {
            match inline.kind() {
                InlineKind::Text(text) => push_text(text, style, atoms),
                InlineKind::Code(code) => {
                    let code_style = Style {
                        background: Some(CODE_BACKGROUND),
                        ..style.code()
                    };
                    push_text(code, &code_style, atoms);
                }
                InlineKind::Emphasis(children) => {
                    self.push_inlines(
                        children,
                        &Style {
                            italic: true,
                            ..style.clone()
                        },
                        atoms,
                    );
                }
                InlineKind::Strong(children) => {
                    self.push_inlines(
                        children,
                        &Style {
                            bold: true,
                            ..style.clone()
                        },
                        atoms,
                    );
                }
                InlineKind::Strikethrough(children) => {
                    self.push_inlines(
                        children,
                        &Style {
                            strike: true,
                            ..style.clone()
                        },
                        atoms,
                    );
                }
                InlineKind::Highlight(children) => {
                    let marked = Style {
                        background: Some(HIGHLIGHT),
                        ..style.clone()
                    };
                    self.push_inlines(children, &marked, atoms);
                }
                InlineKind::Link(link) => self.push_link(link, style, atoms),
                InlineKind::Tag(tag) => {
                    atoms.push(Atom::Word(
                        format!("#{tag}"),
                        Style {
                            color: ACCENT,
                            ..style.clone()
                        },
                    ));
                }
                InlineKind::Math { tex, .. } => {
                    push_text(
                        tex,
                        &Style {
                            italic: true,
                            ..style.code()
                        },
                        atoms,
                    );
                }
                InlineKind::FootnoteRef(label) => {
                    atoms.push(Atom::Word(
                        format!("[{label}]"),
                        Style {
                            color: ACCENT,
                            ..style.clone()
                        },
                    ));
                }
                InlineKind::SoftBreak => atoms.push(Atom::Space {
                    style: style.clone(),
                    keep: false,
                }),
                InlineKind::HardBreak => atoms.push(Atom::Break),
                InlineKind::Html(html) => {
                    let html_atoms = self.html_atoms(html, style);
                    atoms.extend(html_atoms);
                }
            }
        }
    }

    fn push_link(&mut self, link: &Link, style: &Style, atoms: &mut Vec<Atom>) {
        let target = match link.destination() {
            Destination::External(url) => Some(LinkTarget::Url(Rc::from(url.as_str()))),
            Destination::Internal {
                target, subpath, ..
            } => {
                if link.is_embed()
                    && image_format_of(target).is_some()
                    && let Some((index, width, height)) = self
                        .resolver
                        .image(target)
                        .and_then(|image| self.load_image(&image))
                {
                    atoms.push(Atom::Image(index, width, height));
                    return;
                }
                match (target.is_empty(), subpath) {
                    (true, Some(Subpath::Heading(heading))) => {
                        Some(LinkTarget::Heading(slug(heading)))
                    }
                    _ => None,
                }
            }
        };
        let linked = Style {
            color: ACCENT,
            link: target,
            ..style.clone()
        };
        self.push_inlines(link.content(), &linked, atoms);
    }

    fn html_atoms(&mut self, html: &str, style: &Style) -> Vec<Atom> {
        let mut atoms = Vec::new();
        for run in html_runs(html) {
            match run {
                HtmlRun::Text { text, style: html } => {
                    let mut run_style = Style {
                        bold: style.bold || html.bold || html.heading.is_some(),
                        italic: style.italic || html.italic,
                        strike: style.strike || html.strikethrough,
                        background: html.highlight.then_some(HIGHLIGHT).or(style.background),
                        link: html
                            .link
                            .as_deref()
                            .map(|url| LinkTarget::Url(Rc::from(url))),
                        ..style.clone()
                    };
                    if html.link.is_some() {
                        run_style.color = ACCENT;
                    }
                    if html.code {
                        run_style = run_style.code();
                    }
                    if html.small {
                        run_style.size = SMALL_SIZE;
                    }
                    push_text(&text, &run_style, &mut atoms);
                }
                HtmlRun::Break => atoms.push(Atom::Break),
                HtmlRun::Image { src, alt } => {
                    match self
                        .resolver
                        .image(&src)
                        .and_then(|image| self.load_image(&image))
                    {
                        Some((index, width, height)) => {
                            atoms.push(Atom::Image(index, width, height))
                        }
                        None => push_text(&alt, style, &mut atoms),
                    }
                }
            }
        }
        atoms
    }

    /// Add an image; returns its index and size, fitted to the column and page.
    fn load_image(&mut self, image: &Image) -> Option<(usize, f32, f32)> {
        let data = || image.bytes.clone().into();
        let pdf = match image.format {
            ImageFormat::Png => PdfImage::from_png(data(), true).ok(),
            ImageFormat::Jpeg => PdfImage::from_jpeg(data(), true).ok(),
            ImageFormat::Gif => PdfImage::from_gif(data(), true).ok(),
            ImageFormat::Webp => PdfImage::from_webp(data(), true).ok(),
            ImageFormat::Svg => return self.rasterize(&image.bytes),
        }?;
        let (width, height) = pdf.size();
        // `as f32` is exact for any realistic image size (below 16 million pixels).
        Some(self.add_image(pdf, width as f32 * PX_TO_PT, height as f32 * PX_TO_PT))
    }

    /// Draw an SVG into an image at [`SVG_SCALE`] times its size.
    fn rasterize(&mut self, svg: &[u8]) -> Option<(usize, f32, f32)> {
        let options = self.svg_options.get_or_insert_with(|| {
            let mut fonts = usvg::fontdb::Database::new();
            fonts.load_font_data(epaint_default_fonts::UBUNTU_LIGHT.to_vec());
            usvg::Options {
                font_family: "Ubuntu".to_owned(),
                fontdb: Arc::new(fonts),
                ..usvg::Options::default()
            }
        });
        let tree = usvg::Tree::from_data(svg, options).ok()?;
        let size = tree.size();
        let scale = SVG_SCALE.min(MAX_SVG_PIXELS / size.width().max(size.height()).max(1.0));
        // `as u32` after `ceil` is exact: the size is capped above.
        let pixels_wide = (size.width() * scale).ceil().max(1.0) as u32;
        let pixels_high = (size.height() * scale).ceil().max(1.0) as u32;
        let mut pixmap = tiny_skia::Pixmap::new(pixels_wide, pixels_high)?;
        resvg::render(
            &tree,
            tiny_skia::Transform::from_scale(scale, scale),
            &mut pixmap.as_mut(),
        );
        // tiny-skia stores premultiplied alpha; images in PDFs are straight alpha.
        let rgba: Vec<u8> = pixmap
            .pixels()
            .iter()
            .flat_map(|pixel| {
                let color = pixel.demultiply();
                [color.red(), color.green(), color.blue(), color.alpha()]
            })
            .collect();
        let image = PdfImage::from_rgba8(rgba, pixels_wide, pixels_high);
        Some(self.add_image(image, size.width() * PX_TO_PT, size.height() * PX_TO_PT))
    }

    /// Store an image and fit `width` x `height` into the column and 80% of a page.
    fn add_image(&mut self, image: PdfImage, width: f32, height: f32) -> (usize, f32, f32) {
        let max_height = (PAGE_HEIGHT - 2.0 * MARGIN) * 0.8;
        let scale = (self.width() / width).min(max_height / height).min(1.0);
        self.images.push(image);
        (self.images.len() - 1, width * scale, height * scale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NoResolver;

    /// A resolver with one SVG image.
    struct Pictures;

    impl Resolver for Pictures {
        fn image(&self, target: &str) -> Option<Image> {
            (target == "box.svg").then(|| Image {
                format: ImageFormat::Svg,
                bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><rect width="200" height="100" fill="red"/></svg>"#.to_vec(),
            })
        }

        fn note(&self, _target: &str) -> Option<String> {
            None
        }
    }

    fn lay(markdown: &str, resolver: &dyn Resolver) -> Laid {
        let mut fonts = Fonts::load().expect("bundled fonts");
        lay_out("Title", markdown, resolver, &mut fonts)
    }

    /// Every text item's right end.
    fn text_ends(laid: &Laid) -> Vec<f32> {
        laid.pages
            .iter()
            .flat_map(|page| &page.over)
            .filter_map(|item| match item {
                Item::Text {
                    x, size, glyphs, ..
                } => Some(x + glyphs.iter().map(|glyph| glyph.advance).sum::<f32>() * size),
                _ => None,
            })
            .collect()
    }

    fn texts(laid: &Laid) -> String {
        laid.pages
            .iter()
            .flat_map(|page| &page.over)
            .filter_map(|item| match item {
                Item::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("|")
    }

    #[test]
    fn long_text_wraps_inside_the_margins_and_fills_pages() {
        // Arrange
        let paragraph = "Lorem ipsum dolor sit amet, consectetur adipiscing elit. ".repeat(8);
        let unbreakable = "x".repeat(400);
        let markdown = format!("{}\n\n{unbreakable}", [paragraph.as_str(); 40].join("\n\n"));

        // Act
        let laid = lay(&markdown, &NoResolver);

        // Assert
        assert!(laid.pages.len() > 3, "{} pages", laid.pages.len());
        let limit = PAGE_WIDTH - MARGIN + 0.01;
        assert!(text_ends(&laid).iter().all(|end| *end <= limit));
        let lowest = laid
            .pages
            .iter()
            .flat_map(|page| &page.over)
            .filter_map(|item| match item {
                Item::Text { baseline, .. } => Some(*baseline),
                _ => None,
            })
            .fold(0.0, f32::max);
        assert!(lowest <= PAGE_HEIGHT - MARGIN);
    }

    #[test]
    fn headings_make_an_outline_and_internal_links_find_them() {
        // Act
        let laid = lay(
            "# One\n\nSee [[#Two|below]] and [web](https://example.com).\n\n## Two\n",
            &NoResolver,
        );

        // Assert
        let titles: Vec<(u8, &str)> = laid
            .outline
            .iter()
            .map(|entry| (entry.level, entry.title.as_str()))
            .collect();
        assert_eq!(titles, [(1, "One"), (2, "Two")]);
        assert!(laid.anchors.contains_key("two"));
        let targets: Vec<&LinkTarget> = laid.pages[0]
            .links
            .iter()
            .map(|(_, target)| target)
            .collect();
        assert_eq!(targets[0], &LinkTarget::Heading("two".to_owned()));
        assert_eq!(
            targets[1],
            &LinkTarget::Url(Rc::from("https://example.com"))
        );
    }

    #[test]
    fn blocks_draw_their_decorations() {
        // Arrange
        let markdown = "- [x] done\n- [ ] open\n1. first\n\n> [!warning] Careful\n> text\n\n\
                        ```rust\nfn main() {\n    let x = 1;\n}\n```\n\n| A | B |\n|---|--:|\n| 1 | 2 |\n\n---\n\n\
                        ==marked== ~~gone~~ `code` \u{1F600}";

        // Act
        let laid = lay(markdown, &NoResolver);

        // Assert
        let page = &laid.pages[0];
        let fills = |color: Rgb| {
            page.under
                .iter()
                .chain(&page.over)
                .filter(|item| matches!(item, Item::Fill { color: found, .. } if *found == color))
                .count()
        };
        assert_eq!(fills(ACCENT), 1, "one checked box");
        assert!(fills(CODE_BACKGROUND) >= 2, "code block and inline code");
        assert_eq!(fills(HIGHLIGHT), 1);
        assert_eq!(fills(HEADER_BACKGROUND), 2);
        let all = texts(&laid);
        assert!(all.contains("1.") && all.contains("Careful") && all.contains("main"));
        // Indentation in code is kept: `let` starts four spaces in.
        assert!(all.contains(" | | | |let") || all.contains("    let") || all.contains(" |let"));
        let emoji_faces = page
            .over
            .iter()
            .filter(|item| matches!(item, Item::Text { face: 2, .. }))
            .count();
        assert_eq!(emoji_faces, 1);
    }

    #[test]
    fn images_and_diagrams_are_fitted_to_the_column() {
        // Act
        let laid = lay(
            "![[box.svg]]\n\n```mermaid\ngraph TD\nA-->B\n```\n\n![[missing.png]]",
            &Pictures,
        );

        // Assert
        let areas: Vec<Area> = laid.pages[0]
            .over
            .iter()
            .filter_map(|item| match item {
                Item::Image { area, .. } => Some(*area),
                _ => None,
            })
            .collect();
        assert_eq!(laid.images.len(), 2);
        assert_eq!((areas[0].width, areas[0].height), (150.0, 75.0));
        assert!(areas[1].width <= PAGE_WIDTH - 2.0 * MARGIN);
        assert!(texts(&laid).contains("missing.png"));
    }
}
