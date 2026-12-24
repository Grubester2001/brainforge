//! Export notes to standalone HTML files and PDF documents.
//!
//! Both exporters read the same [`brainforge_markdown::Document`] tree. What lives in
//! the vault (embedded images and notes) comes through an [`Resolver`], so the
//! exporters never touch the file system and are easy to test.
//!
//! - [`html::to_html`] writes one self-contained file: styles inline, images as data
//!   URIs, Mermaid diagrams as SVG.
//! - [`pdf::to_pdf`] lays the note out on A4 pages with the fonts egui ships, so a PDF
//!   looks the same on every platform.

pub mod html;
pub mod pdf;

use brainforge_markdown::{Inline, InlineKind, Link, PropertyValue, Subpath};
use thiserror::Error;

/// How deep notes embedded in notes are followed (deeper embeds show as links).
pub const MAX_EMBED_DEPTH: usize = 4;

/// The encoding of an embedded image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    /// PNG.
    Png,
    /// JPEG.
    Jpeg,
    /// GIF (the first frame in PDFs).
    Gif,
    /// WebP.
    Webp,
    /// SVG.
    Svg,
}

impl ImageFormat {
    /// The format of a file with this extension (any case), if it is an image.
    ///
    /// # Arguments
    ///
    /// * `extension` - File extension without the dot, e.g. `png`
    pub fn from_extension(extension: &str) -> Option<Self> {
        match extension.to_ascii_lowercase().as_str() {
            "png" => Some(Self::Png),
            "jpg" | "jpeg" => Some(Self::Jpeg),
            "gif" => Some(Self::Gif),
            "webp" => Some(Self::Webp),
            "svg" => Some(Self::Svg),
            _ => None,
        }
    }

    /// The MIME type, for data URIs.
    pub fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Gif => "image/gif",
            Self::Webp => "image/webp",
            Self::Svg => "image/svg+xml",
        }
    }
}

/// An embedded image's bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    /// How the bytes are encoded.
    pub format: ImageFormat,
    /// The file's contents.
    pub bytes: Vec<u8>,
}

/// Looks up what a note embeds.
pub trait Resolver {
    /// The image an embed points at (`![[photo.png]]`), if it exists.
    fn image(&self, target: &str) -> Option<Image>;

    /// The Markdown of an embedded note (`![[Note]]` or `![[Note#Heading]]`: only that
    /// section), if it exists. `target` includes the `#subpath`.
    fn note(&self, target: &str) -> Option<String>;
}

/// A resolver that finds nothing, for notes exported on their own.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoResolver;

impl Resolver for NoResolver {
    fn image(&self, _target: &str) -> Option<Image> {
        None
    }

    fn note(&self, _target: &str) -> Option<String> {
        None
    }
}

/// Why an export failed.
#[derive(Debug, Error)]
pub enum ExportError {
    /// The bundled fonts could not be read (a build problem, not the note's fault).
    #[error("cannot load the bundled font {0}")]
    Font(&'static str),
    /// The PDF writer failed.
    #[error("cannot write the PDF: {0}")]
    Pdf(String),
}

/// The text of inlines with all formatting dropped, for titles, slugs and alt text.
///
/// # Arguments
///
/// * `inlines` - Inline content
///
/// # Returns
///
/// The visible text
pub fn plain_text(inlines: &[Inline]) -> String {
    let mut text = String::new();
    push_plain(inlines, &mut text);
    text
}

fn push_plain(inlines: &[Inline], text: &mut String) {
    for inline in inlines {
        match inline.kind() {
            InlineKind::Text(content) | InlineKind::Code(content) => text.push_str(content),
            InlineKind::Emphasis(children)
            | InlineKind::Strong(children)
            | InlineKind::Strikethrough(children)
            | InlineKind::Highlight(children) => push_plain(children, text),
            InlineKind::Link(link) => push_plain(link.content(), text),
            InlineKind::Tag(tag) => {
                text.push('#');
                text.push_str(tag);
            }
            InlineKind::Math { tex, .. } => text.push_str(tex),
            InlineKind::FootnoteRef(label) => text.push_str(label),
            InlineKind::SoftBreak | InlineKind::HardBreak => text.push(' '),
            InlineKind::Html(_) => {}
        }
    }
}

/// A property value as one line of text (list items joined by commas).
///
/// # Arguments
///
/// * `value` - A frontmatter property's value
pub fn property_text(value: &PropertyValue) -> String {
    match value {
        PropertyValue::Empty => String::new(),
        PropertyValue::Text(text) | PropertyValue::Date(text) | PropertyValue::DateTime(text) => {
            text.clone()
        }
        PropertyValue::List(items) => items.join(", "),
        PropertyValue::Number(number) => number.to_string(),
        PropertyValue::Checkbox(checked) => checked.to_string(),
    }
}

/// A heading's anchor: lowercase words joined by `-`, as most Markdown tools make them.
///
/// # Arguments
///
/// * `heading` - Heading text
///
/// # Examples
///
/// ```
/// assert_eq!(brainforge_export::slug("Hello, World 2!"), "hello-world-2");
/// ```
pub fn slug(heading: &str) -> String {
    let mut slug = String::with_capacity(heading.len());
    for word in heading
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
    {
        if !slug.is_empty() {
            slug.push('-');
        }
        slug.extend(word.chars().flat_map(char::to_lowercase));
    }
    slug
}

/// The single embed a paragraph consists of, if that is all it holds.
pub(crate) fn lone_embed(inlines: &[Inline]) -> Option<&Link> {
    match inlines {
        [inline] => match inline.kind() {
            InlineKind::Link(link) if link.is_embed() => Some(link),
            _ => None,
        },
        _ => None,
    }
}

/// The `target#subpath` text of an internal destination.
pub(crate) fn target_text(target: &str, subpath: Option<&Subpath>) -> String {
    match subpath {
        None => target.to_owned(),
        Some(Subpath::Heading(heading)) => format!("{target}#{heading}"),
        Some(Subpath::Block(block)) => format!("{target}#^{block}"),
    }
}

/// The image format of an embed target, from its extension.
pub(crate) fn image_format_of(target: &str) -> Option<ImageFormat> {
    let name = target.split(['#', '|']).next().unwrap_or(target);
    let (_, extension) = name.rsplit_once('.')?;
    ImageFormat::from_extension(extension)
}

#[cfg(test)]
mod tests {
    use brainforge_markdown::{BlockKind, parse_document};

    use super::*;

    #[test]
    fn plain_text_drops_formatting() {
        // Arrange
        let document = parse_document("# A **bold** `x` [[Note|link]] #tag");
        let BlockKind::Heading { content, .. } = document.blocks()[0].kind() else {
            panic!("expected a heading");
        };

        // Act
        let text = plain_text(content);

        // Assert
        assert_eq!(text, "A bold x link #tag");
    }

    #[test]
    fn slugs_and_image_formats() {
        assert_eq!(slug("  Ünïcode  Heading "), "ünïcode-heading");
        assert_eq!(image_format_of("folder/Photo.JPG"), Some(ImageFormat::Jpeg));
        assert_eq!(image_format_of("diagram.svg|200"), Some(ImageFormat::Svg));
        assert_eq!(image_format_of("Note"), None);
    }
}
