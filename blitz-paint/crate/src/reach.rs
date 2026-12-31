//! Picacho patch: which lines of a block can't show, so that painting a strip
//! or a page of a long one records its lines near by, not all of them.

use std::collections::HashSet;

use blitz_dom::{BaseDocument, NodeId, node::TextBrush};
use kurbo::{Affine, Rect};
use parley::Line;
use style::values::computed::Length;
use style::values::generics::text::{GenericTextDecorationInset, GenericTextDecorationLength};

/// Kept above and below a line besides its own height, for glyphs that reach
/// far past it (stacked accents).
const GLYPH_SPARE: f64 = 192.0;
/// Past any page; keeps the arithmetic finite.
const FAR: f64 = 1e9;

/// How far a block's text shadows and decorations are painted from the lines
/// they belong to, in layout units.
#[derive(Clone, Copy, Default)]
pub(crate) struct Reach {
    x: f64,
    y: f64,
}

impl Reach {
    /// The most that the elements from each of `nodes` up to `inline_root`
    /// ask for.
    pub(crate) fn of(
        doc: &BaseDocument,
        nodes: impl Iterator<Item = NodeId>,
        inline_root: NodeId,
        scale: f64,
    ) -> Self {
        let mut seen = HashSet::new();
        let mut font_size = 0f64;
        let mut shadow = Reach::default();
        let mut decorations = Vec::new();
        for node_id in nodes {
            let mut at = Some(node_id);
            while let Some(id) = at {
                if !seen.insert(id) {
                    break;
                }
                let Some(node) = doc.get_node(id) else {
                    break;
                };
                if let Some(styles) = node.primary_styles() {
                    let size = styles.get_font().font_size.computed_size().px();
                    font_size = font_size.max(size as f64);
                    for one in styles.get_inherited_text().text_shadow.0.iter() {
                        let blur = 1.5 * one.blur.px() as f64;
                        shadow.x = shadow.x.max(one.horizontal.px().abs() as f64 + blur);
                        shadow.y = shadow.y.max(one.vertical.px().abs() as f64 + blur);
                    }
                    if !styles.get_text().text_decoration_line.is_empty() {
                        decorations.push(styles.clone());
                    }
                }
                if id == inline_root {
                    break;
                }
                at = node.parent;
            }
        }

        // Percentages are of the font a line is drawn with, which may be any
        // of the block's.
        let font = Length::new(font_size as f32);
        // Longer than a line is, so that no inset is taken for less than it is.
        let line = Length::new(1e7);
        let mut offset = 0f64;
        let mut thickness = (font_size / 10.0).max(1.0);
        let mut inset = 0f64;
        for styles in &decorations {
            let text = styles.get_text();
            if let Some(length) = styles.get_inherited_text().text_underline_offset.non_auto() {
                offset = offset.max(length.resolve(font).px().abs() as f64);
            }
            if let GenericTextDecorationLength::LengthPercentage(length) =
                &text.text_decoration_thickness
            {
                thickness = thickness.max(length.resolve(font).px() as f64);
            }
            if let GenericTextDecorationInset::LengthPercentage { start, end } =
                &text.text_decoration_inset
            {
                let start = start.resolve(line).px().min(0.0);
                let end = end.resolve(line).px().min(0.0);
                inset = inset.max(-(start + end) as f64);
            }
        }
        // A wave, or the second of two lines, is a few thicknesses away, and
        // an overline is above the font's ascent.
        let decoration = if decorations.is_empty() {
            0.0
        } else {
            offset + 4.0 * thickness + 2.0 * font_size + 2.0
        };
        Reach {
            x: ((shadow.x + inset) * scale).min(FAR),
            y: ((shadow.y + decoration) * scale).min(FAR),
        }
    }

    /// Whether nothing painted for `line` can show in `shown`.
    pub(crate) fn hides(&self, line: &Line<'_, TextBrush>, transform: Affine, shown: Rect) -> bool {
        let metrics = line.metrics();
        let top = metrics.block_min_coord.min(metrics.content_block_min_coord) as f64;
        let bottom = metrics.block_max_coord.max(metrics.content_block_max_coord) as f64;
        let spare = (bottom - top).abs() + GLYPH_SPARE;
        // Justified lines are wider than their advance.
        let start = (metrics.inline_min_coord + metrics.offset) as f64;
        let end = (start + metrics.advance as f64).max((metrics.inline_max_coord as f64).min(FAR));
        let painted = Rect::new(
            start.min(0.0) - spare - self.x,
            top - spare - self.y,
            end + spare + self.x,
            bottom + spare + self.y,
        );
        let at = transform.transform_rect_bbox(painted);
        at.x1 < shown.x0 || at.x0 > shown.x1 || at.y1 < shown.y0 || at.y0 > shown.y1
    }
}
