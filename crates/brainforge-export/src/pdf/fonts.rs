//! The fonts PDFs are set in (egui's bundled sans, monospace and emoji fonts), with
//! per-character fallback and cached advance widths for line breaking.

use std::collections::HashMap;

use krilla::text::{Font, GlyphId as PdfGlyphId, KrillaGlyph};
use skrifa::charmap::Charmap;
use skrifa::instance::{LocationRef, Size};
use skrifa::metrics::GlyphMetrics;
use skrifa::{FontRef, MetadataProvider};

use crate::ExportError;

/// Which typeface a run of text asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Family {
    /// Body text.
    Sans,
    /// Code.
    Mono,
}

/// Index of a face in [`Fonts`].
pub type FaceId = u8;

const SANS: FaceId = 0;
const MONO: FaceId = 1;
const EMOJI: FaceId = 2;

/// One font file: what krilla embeds, and what line breaking measures.
struct Face {
    pdf: Font,
    charmap: Charmap<'static>,
    metrics: GlyphMetrics<'static>,
    /// Font units per em, to turn advances into fractions of the font size.
    units_per_em: f32,
}

impl Face {
    fn load(name: &'static str, data: &'static [u8]) -> Result<Self, ExportError> {
        let font = FontRef::new(data).map_err(|_| ExportError::Font(name))?;
        let pdf = Font::new(data.into(), 0).ok_or(ExportError::Font(name))?;
        let units_per_em = f32::from(
            font.metrics(Size::unscaled(), LocationRef::default())
                .units_per_em,
        );
        Ok(Self {
            pdf,
            charmap: font.charmap(),
            metrics: font.glyph_metrics(Size::unscaled(), LocationRef::default()),
            units_per_em,
        })
    }
}

/// A glyph placed in a run: its id and advance as a fraction of the font size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlacedGlyph {
    /// Glyph id in its face.
    pub id: u32,
    /// Advance width divided by the font size.
    pub advance: f32,
    /// Byte length of the character it draws.
    pub len: u8,
}

/// The faces of a document and a cache of glyph lookups.
pub struct Fonts {
    faces: [Face; 3],
    /// `(face, char)` to the face that draws it and its glyph; filled as text is
    /// measured, so each character is looked up once.
    glyphs: HashMap<(Family, char), (FaceId, PlacedGlyph)>,
}

impl Fonts {
    /// Load the bundled fonts.
    ///
    /// # Errors
    ///
    /// Returns [`ExportError::Font`] if a bundled font cannot be read.
    pub fn load() -> Result<Self, ExportError> {
        Ok(Self {
            faces: [
                Face::load("Ubuntu Light", epaint_default_fonts::UBUNTU_LIGHT)?,
                Face::load("Hack", epaint_default_fonts::HACK_REGULAR)?,
                Face::load("Noto Emoji", epaint_default_fonts::NOTO_EMOJI_REGULAR)?,
            ],
            glyphs: HashMap::new(),
        })
    }

    /// The krilla font of a face, for drawing.
    pub fn pdf_font(&self, face: FaceId) -> Font {
        self.faces[usize::from(face)].pdf.clone()
    }

    /// The face that draws `character` in `family` and its glyph: the family's own
    /// face, else the emoji face, else the other family's face; characters no face has
    /// are drawn by the family's face (as its "missing glyph" box).
    pub fn glyph(&mut self, family: Family, character: char) -> (FaceId, PlacedGlyph) {
        if let Some(found) = self.glyphs.get(&(family, character)) {
            return *found;
        }
        let order = match family {
            Family::Sans => [SANS, EMOJI, MONO],
            Family::Mono => [MONO, SANS, EMOJI],
        };
        let found = order
            .iter()
            .find_map(|&face| {
                let id = self.faces[usize::from(face)].charmap.map(character)?;
                Some((face, id))
            })
            .unwrap_or((order[0], skrifa::GlyphId::NOTDEF));
        let (face_id, id) = found;
        let face = &self.faces[usize::from(face_id)];
        let advance = face.metrics.advance_width(id).unwrap_or(0.0) / face.units_per_em;
        // `as u8` is lossless: a UTF-8 character is one to four bytes.
        let placed = PlacedGlyph {
            id: id.to_u32(),
            advance,
            len: character.len_utf8() as u8,
        };
        self.glyphs.insert((family, character), (face_id, placed));
        (face_id, placed)
    }

    /// Width of `text` in `family` at `size` points.
    pub fn width(&mut self, family: Family, text: &str, size: f32) -> f32 {
        text.chars()
            .map(|character| self.glyph(family, character).1.advance)
            .sum::<f32>()
            * size
    }
}

/// krilla glyphs for `glyphs`, which draw consecutive characters of one text.
pub fn pdf_glyphs(glyphs: &[PlacedGlyph]) -> Vec<KrillaGlyph> {
    let mut start = 0;
    glyphs
        .iter()
        .map(|glyph| {
            let end = start + usize::from(glyph.len);
            let placed = KrillaGlyph::new(
                PdfGlyphId::new(glyph.id),
                glyph.advance,
                0.0,
                0.0,
                0.0,
                start..end,
                None,
            );
            start = end;
            placed
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn characters_fall_back_to_a_face_that_has_them() {
        // Arrange
        let mut fonts = Fonts::load().expect("bundled fonts");

        // Act
        let latin = fonts.glyph(Family::Sans, 'a');
        let code = fonts.glyph(Family::Mono, 'a');
        let emoji = fonts.glyph(Family::Sans, '\u{1F600}');

        // Assert
        assert_eq!(latin.0, SANS);
        assert_eq!(code.0, MONO);
        assert_eq!(emoji.0, EMOJI);
        assert!(latin.1.advance > 0.0);
    }

    #[test]
    fn widths_scale_with_size_and_monospace_is_even() {
        // Arrange
        let mut fonts = Fonts::load().expect("bundled fonts");

        // Act
        let small = fonts.width(Family::Sans, "Hello", 10.0);
        let large = fonts.width(Family::Sans, "Hello", 20.0);
        let narrow = fonts.width(Family::Mono, "iii", 10.0);
        let wide = fonts.width(Family::Mono, "WWW", 10.0);

        // Assert
        assert!((large - 2.0 * small).abs() < 1e-3);
        assert!((narrow - wide).abs() < 1e-3);
    }
}
