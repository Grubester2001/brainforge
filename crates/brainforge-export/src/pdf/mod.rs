//! PDF export: the note is laid out on A4 pages (the `layout` module) and the pages are
//! written with krilla, with clickable links and an outline of the headings.

mod fonts;
mod layout;

use krilla::Document;
use krilla::action::{Action, LinkAction};
use krilla::annotation::{Annotation, LinkAnnotation, Target};
use krilla::color::rgb;
use krilla::destination::XyzDestination;
use krilla::geom::{PathBuilder, Point, Rect, Size, Transform};
use krilla::metadata::Metadata;
use krilla::outline::{Outline, OutlineNode};
use krilla::page::PageSettings;
use krilla::paint::{Fill, Stroke};
use krilla::surface::Surface;

use self::fonts::{Fonts, pdf_glyphs};
use self::layout::{Area, Item, Laid, LinkTarget, OutlineEntry, PAGE_HEIGHT, PAGE_WIDTH, Rgb};
use crate::{ExportError, Resolver};

/// Horizontal slant of synthetic italics (the bundled fonts have no italic).
const ITALIC_SLANT: f32 = 0.2;
/// Outline width of synthetic bold, as a fraction of the font size.
const BOLD_STROKE: f32 = 0.035;

/// Export a note as a PDF document.
///
/// # Arguments
///
/// * `title` - The note's name: the document title and the first line
/// * `markdown` - The note's text
/// * `resolver` - Finds embedded images and notes
///
/// # Returns
///
/// The PDF file's bytes
///
/// # Errors
///
/// Returns [`ExportError::Font`] if a bundled font cannot be read, or
/// [`ExportError::Pdf`] if the PDF cannot be written.
///
/// # Examples
///
/// ```
/// use brainforge_export::{NoResolver, pdf::to_pdf};
///
/// let bytes = to_pdf("Plan", "# Goals\n\nShip it.", &NoResolver)?;
/// assert!(bytes.starts_with(b"%PDF"));
/// # Ok::<(), brainforge_export::ExportError>(())
/// ```
pub fn to_pdf(
    title: &str,
    markdown: &str,
    resolver: &dyn Resolver,
) -> Result<Vec<u8>, ExportError> {
    let mut fonts = Fonts::load()?;
    let laid = layout::lay_out(title, markdown, resolver, &mut fonts);
    write(title, &laid, &fonts)
}

/// Write laid-out pages as a PDF.
fn write(title: &str, laid: &Laid, fonts: &Fonts) -> Result<Vec<u8>, ExportError> {
    let settings = PageSettings::from_wh(PAGE_WIDTH, PAGE_HEIGHT)
        .ok_or_else(|| ExportError::Pdf("invalid page size".to_owned()))?;
    let mut document = Document::new();
    document.set_metadata(
        Metadata::new()
            .title(title.to_owned())
            .creator("BrainForge".to_owned()),
    );
    for page in &laid.pages {
        let mut pdf_page = document.start_page_with(settings.clone());
        let mut surface = pdf_page.surface();
        for item in page.under.iter().chain(&page.over) {
            draw(&mut surface, item, laid, fonts);
        }
        surface.finish();
        for (area, target) in &page.links {
            let target = match target {
                LinkTarget::Url(url) => {
                    Target::Action(Action::Link(LinkAction::new(url.to_string())))
                }
                LinkTarget::Heading(anchor) => match laid.anchors.get(anchor) {
                    Some(&(index, y)) => Target::Destination(
                        XyzDestination::new(index, Point::from_xy(0.0, y)).into(),
                    ),
                    None => continue,
                },
            };
            if let Some(rect) = rect(area) {
                pdf_page.add_annotation(Annotation::new_link(
                    LinkAnnotation::new(rect, target),
                    None,
                ));
            }
        }
        pdf_page.finish();
    }
    document.set_outline(outline(&laid.outline));
    document
        .finish()
        .map_err(|error| ExportError::Pdf(format!("{error:?}")))
}

fn rect(area: &Area) -> Option<Rect> {
    Rect::from_xywh(area.x, area.y, area.width, area.height)
}

fn color(color: Rgb) -> rgb::Color {
    rgb::Color::new(color.0, color.1, color.2)
}

fn fill(paint: Rgb) -> Fill {
    Fill {
        paint: color(paint).into(),
        ..Fill::default()
    }
}

fn draw(surface: &mut Surface<'_>, item: &Item, laid: &Laid, fonts: &Fonts) {
    match item {
        Item::Fill { area, color: paint } => {
            let Some(rect) = rect(area) else {
                return;
            };
            let mut builder = PathBuilder::new();
            builder.push_rect(rect);
            if let Some(path) = builder.finish() {
                surface.set_stroke(None);
                surface.set_fill(Some(fill(*paint)));
                surface.draw_path(&path);
            }
        }
        Item::Line {
            from,
            to,
            width,
            color: paint,
        } => {
            let mut builder = PathBuilder::new();
            builder.move_to(from.0, from.1);
            builder.line_to(to.0, to.1);
            if let Some(path) = builder.finish() {
                surface.set_fill(None);
                surface.set_stroke(Some(Stroke {
                    paint: color(*paint).into(),
                    width: *width,
                    ..Stroke::default()
                }));
                surface.draw_path(&path);
            }
        }
        Item::Text {
            x,
            baseline,
            size,
            face,
            glyphs,
            text,
            color: paint,
            bold,
            italic,
        } => {
            surface.set_fill(Some(fill(*paint)));
            surface.set_stroke(bold.then(|| Stroke {
                paint: color(*paint).into(),
                width: size * BOLD_STROKE,
                ..Stroke::default()
            }));
            // Italic: shear around the baseline, so letters lean right from it.
            let (start, sheared) = if *italic {
                surface.push_transform(&Transform::from_row(
                    1.0,
                    0.0,
                    -ITALIC_SLANT,
                    1.0,
                    *x,
                    *baseline,
                ));
                (Point::from_xy(0.0, 0.0), true)
            } else {
                (Point::from_xy(*x, *baseline), false)
            };
            surface.draw_glyphs(
                start,
                &pdf_glyphs(glyphs),
                fonts.pdf_font(*face),
                text,
                *size,
                false,
            );
            if sheared {
                surface.pop();
            }
        }
        Item::Image { area, image } => {
            let (Some(image), Some(size)) = (
                laid.images.get(*image),
                Size::from_wh(area.width, area.height),
            ) else {
                return;
            };
            surface.push_transform(&Transform::from_translate(area.x, area.y));
            surface.draw_image(image.clone(), size);
            surface.pop();
        }
    }
}

/// The headings as a nested outline: each heading holds the deeper ones after it.
fn outline(entries: &[OutlineEntry]) -> Outline {
    /// Turn `entries` starting at `*index` into nodes, stopping at a heading of
    /// `level` or higher (a sibling of the caller).
    fn children(entries: &[OutlineEntry], index: &mut usize, level: u8) -> Vec<OutlineNode> {
        let mut nodes = Vec::new();
        while let Some(entry) = entries.get(*index) {
            if entry.level <= level {
                break;
            }
            *index += 1;
            let destination = XyzDestination::new(entry.page, Point::from_xy(0.0, entry.y));
            let mut node = OutlineNode::new(entry.title.clone(), destination);
            for child in children(entries, index, entry.level) {
                node.push_child(child);
            }
            nodes.push(node);
        }
        nodes
    }
    let mut outline = Outline::new();
    let mut index = 0;
    for node in children(entries, &mut index, 0) {
        outline.push_child(node);
    }
    outline
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use hayro::hayro_interpret::InterpreterSettings;
    use hayro::hayro_syntax::Pdf;
    use hayro::vello_cpu::color::palette::css::WHITE;
    use hayro::{PixmapSettings, RenderCache, RenderSettings};

    use super::*;
    use crate::NoResolver;

    #[test]
    fn exported_pdfs_open_and_show_text() {
        // Arrange
        let markdown = "# Heading\n\n**Bold** and *italic* text with a [link](https://x.y).\n\n\
                        - item\n\n```\ncode\n```\n";

        // Act
        let bytes = to_pdf("Note", markdown, &NoResolver).expect("PDF export");
        let pdf = Pdf::new(Arc::new(bytes)).expect("readable PDF");
        let pixmap = hayro::render(
            &pdf.pages()[0],
            &RenderCache::new(),
            &InterpreterSettings::default(),
            &RenderSettings::default(),
            &PixmapSettings {
                x_scale: 1.0,
                y_scale: 1.0,
                bg_color: WHITE,
            },
        );

        // Assert
        assert_eq!(pdf.pages().len(), 1);
        let dark = pixmap
            .data_as_u8_slice()
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[0] < 128)
            .count();
        assert!(dark > 200, "only {dark} dark pixels");
    }

    #[test]
    fn nested_headings_nest_in_the_outline() {
        // Arrange
        let entry = |level: u8, title: &str| OutlineEntry {
            level,
            title: title.to_owned(),
            page: 0,
            y: 0.0,
        };
        let entries = [
            entry(1, "A"),
            entry(2, "A.1"),
            entry(3, "A.1.a"),
            entry(2, "A.2"),
            entry(1, "B"),
        ];

        // Act
        let mut index = 0;
        let top = outline_levels(&entries, &mut index, 0);

        // Assert
        assert_eq!(top, [("A".to_owned(), 2), ("B".to_owned(), 0)]);
    }

    /// Titles of the top-level outline nodes with their child counts.
    fn outline_levels(
        entries: &[OutlineEntry],
        index: &mut usize,
        level: u8,
    ) -> Vec<(String, usize)> {
        let mut nodes = Vec::new();
        while let Some(entry) = entries.get(*index) {
            if entry.level <= level {
                break;
            }
            *index += 1;
            let children = outline_levels(entries, index, entry.level);
            nodes.push((entry.title.clone(), children.len()));
        }
        nodes
    }
}
