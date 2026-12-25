//! How notes are laid out in the editor and the reading view: text size, line spacing
//! and readable line length.
//!
//! The app publishes the current [`NoteLayout`] into the egui context each time it
//! changes, so every view reads the same values without passing them around.

use egui::{Context, Id, Rect, Ui, UiBuilder, pos2};
use serde::{Deserialize, Serialize};

/// Where the layout is kept in the egui context's data.
fn layout_id() -> Id {
    Id::unique("brainforge-note-layout")
}

/// Text size and line layout of notes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NoteLayout {
    /// Body text size in points (before UI zoom).
    pub text_size: f32,
    /// Height of a text line as a multiple of the text size.
    pub line_spacing: f32,
    /// Keep lines at most [`NoteLayout::line_width`] wide, centered in the pane.
    pub readable_line_length: bool,
    /// Widest a text line may be with readable line length on, in points.
    pub line_width: f32,
}

impl Default for NoteLayout {
    fn default() -> Self {
        Self {
            text_size: 16.0,
            line_spacing: 1.4,
            readable_line_length: true,
            line_width: 720.0,
        }
    }
}

impl NoteLayout {
    /// Smallest and largest text size offered in settings.
    pub const TEXT_SIZES: std::ops::RangeInclusive<f32> = 10.0..=32.0;
    /// Smallest and largest line spacing offered in settings.
    pub const LINE_SPACINGS: std::ops::RangeInclusive<f32> = 1.0..=2.5;
    /// Narrowest and widest readable line offered in settings.
    pub const LINE_WIDTHS: std::ops::RangeInclusive<f32> = 400.0..=1600.0;

    /// The layout with every value inside its allowed range (a hand-edited settings
    /// file may hold anything).
    pub fn clamped(self) -> Self {
        let clamp = |value: f32, range: &std::ops::RangeInclusive<f32>, fallback: f32| {
            if value.is_finite() {
                value.clamp(*range.start(), *range.end())
            } else {
                fallback
            }
        };
        let default = Self::default();
        Self {
            text_size: clamp(self.text_size, &Self::TEXT_SIZES, default.text_size),
            line_spacing: clamp(
                self.line_spacing,
                &Self::LINE_SPACINGS,
                default.line_spacing,
            ),
            readable_line_length: self.readable_line_length,
            line_width: clamp(self.line_width, &Self::LINE_WIDTHS, default.line_width),
        }
    }

    /// Height of one line of body text, in points.
    pub fn line_height(self) -> f32 {
        self.text_size * self.line_spacing
    }

    /// Make this the layout every view uses from the next frame on.
    ///
    /// # Arguments
    ///
    /// * `ctx` - The egui context
    pub fn publish(self, ctx: &Context) {
        ctx.data_mut(|data| data.insert_temp(layout_id(), self.clamped()));
    }

    /// The published layout (the default before anything was published).
    ///
    /// # Arguments
    ///
    /// * `ctx` - The egui context
    pub fn of(ctx: &Context) -> Self {
        ctx.data(|data| data.get_temp(layout_id()))
            .unwrap_or_default()
    }

    /// The left and right edges of the text column in a pane spanning `left..right`:
    /// the whole width, or a centered column of [`NoteLayout::line_width`] (plus
    /// `padding` on each side) with readable line length on.
    pub fn column_span(self, left: f32, right: f32, padding: f32) -> (f32, f32) {
        let widest = self.line_width + 2.0 * padding;
        let width = right - left;
        if !self.readable_line_length || width <= widest {
            return (left, right);
        }
        let margin = (width - widest) / 2.0;
        (left + margin, right - margin)
    }

    /// Show `add` in the text column of `ui` (see [`NoteLayout::column_span`]).
    ///
    /// # Arguments
    ///
    /// * `ui` - The pane's ui
    /// * `padding` - Space the content keeps on each side of its text
    /// * `add` - Draws the content
    ///
    /// # Returns
    ///
    /// What `add` returns
    pub fn column<R>(self, ui: &mut Ui, padding: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
        let available = ui.available_rect_before_wrap();
        let (left, right) = self.column_span(available.left(), available.right(), padding);
        if (left, right) == (available.left(), available.right()) {
            return add(ui);
        }
        let rect = Rect::from_min_max(pos2(left, available.top()), pos2(right, available.bottom()));
        ui.scope_builder(UiBuilder::new().max_rect(rect), add).inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readable_columns_center_only_in_wide_panes() {
        // Arrange
        let layout = NoteLayout {
            line_width: 600.0,
            ..NoteLayout::default()
        };
        let off = NoteLayout {
            readable_line_length: false,
            ..layout
        };

        // Act and assert
        assert_eq!(layout.column_span(0.0, 1000.0, 10.0), (190.0, 810.0));
        assert_eq!(layout.column_span(0.0, 500.0, 10.0), (0.0, 500.0));
        assert_eq!(off.column_span(0.0, 1000.0, 10.0), (0.0, 1000.0));
    }

    #[test]
    fn layouts_are_clamped_and_published() {
        // Arrange
        let ctx = Context::default();
        let wild = NoteLayout {
            text_size: 500.0,
            line_spacing: f32::NAN,
            readable_line_length: false,
            line_width: 1.0,
        };

        // Act
        let before = NoteLayout::of(&ctx);
        wild.publish(&ctx);

        // Assert
        assert_eq!(before, NoteLayout::default());
        let published = NoteLayout::of(&ctx);
        assert_eq!(published.text_size, 32.0);
        assert_eq!(published.line_spacing, NoteLayout::default().line_spacing);
        assert_eq!(published.line_width, 400.0);
        assert_eq!(published.line_height(), 32.0 * 1.4);
    }
}
