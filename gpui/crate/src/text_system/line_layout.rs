use crate::{
    FontId, GlyphId, Pixels, PlatformTextSystem, Point, SharedString, Size, TextAlign, point, px,
};
use gpui_util::collections::{FxHashMap, FxHashSet};
use itertools::Itertools;
use smallvec::SmallVec;
use std::{
    borrow::Borrow,
    cell::RefCell,
    cmp,
    hash::{Hash, Hasher},
    ops::Range,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

use super::LineWrapper;

/// A laid out and styled line of text
#[derive(Default, Debug)]
pub struct LineLayout {
    /// The font size for this line
    pub font_size: Pixels,
    /// The width of the line
    pub width: Pixels,
    /// The ascent of the line
    pub ascent: Pixels,
    /// The descent of the line
    pub descent: Pixels,
    /// The shaped runs that make up this line
    pub runs: Vec<ShapedRun>,
    /// The length of the line in utf-8 bytes
    pub len: usize,
}

/// A run of text that has been shaped .
#[derive(Debug, Clone)]
pub struct ShapedRun {
    /// The font id for this run
    pub font_id: FontId,
    /// The glyphs that make up this run
    pub glyphs: ShapedGlyphs,
}

/// Glyphs in paint order, with the order of their source byte indices recorded.
#[derive(Clone, Debug, Default)]
pub struct ShapedGlyphs {
    glyphs: Vec<ShapedGlyph>,
    order: GlyphIndexOrder,
    /// On a line's first run, the line's [`LineCarets`], once asked for.
    carets: OnceLock<Arc<LineCarets>>,
}

/// The caret positions of a whole line with right-to-left text.
#[derive(Debug)]
struct LineCarets {
    /// The width, length and glyph count of the line they were made for.
    of: (Pixels, usize, usize),
    carets: BidiCarets,
}

/// Order of source byte indices when visiting glyphs in paint order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum GlyphIndexOrder {
    /// The sequence is empty or all indices are equal.
    #[default]
    Constant,
    /// Indices never decrease, and at least one pair increases.
    Ascending,
    /// Indices never increase, and at least one pair decreases.
    Descending,
    /// Indices both increase and decrease.
    Unordered,
}

impl GlyphIndexOrder {
    fn between(first: usize, second: usize) -> Self {
        match first.cmp(&second) {
            cmp::Ordering::Less => Self::Ascending,
            cmp::Ordering::Equal => Self::Constant,
            cmp::Ordering::Greater => Self::Descending,
        }
    }

    fn combine(self, other: Self) -> Self {
        use GlyphIndexOrder::{Ascending, Constant, Descending, Unordered};
        match (self, other) {
            (Constant, order) | (order, Constant) => order,
            (Ascending, Ascending) => Ascending,
            (Descending, Descending) => Descending,
            (Ascending, Descending | Unordered)
            | (Descending, Ascending | Unordered)
            | (Unordered, Ascending | Descending | Unordered) => Unordered,
        }
    }
}

impl ShapedGlyphs {
    /// Reuse a glyph buffer, scanning its indices in paint order to classify their order.
    pub fn from_vec(glyphs: Vec<ShapedGlyph>) -> Self {
        let mut order = GlyphIndexOrder::Constant;
        for pair in glyphs.windows(2) {
            order = order.combine(GlyphIndexOrder::between(pair[0].index, pair[1].index));
            if order == GlyphIndexOrder::Unordered {
                break;
            }
        }
        Self {
            glyphs,
            order,
            carets: OnceLock::new(),
        }
    }

    /// Create an empty sequence with room for at least `capacity` glyphs.
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            glyphs: Vec::with_capacity(capacity),
            order: GlyphIndexOrder::Constant,
            carets: OnceLock::new(),
        }
    }

    /// Recover the glyph buffer for edits that may change its order.
    pub fn into_vec(self) -> Vec<ShapedGlyph> {
        self.glyphs
    }

    pub(crate) fn positions_mut(&mut self) -> impl Iterator<Item = &mut Point<Pixels>> {
        self.carets.take();
        self.glyphs.iter_mut().map(|glyph| &mut glyph.position)
    }

    /// Append a glyph in paint order.
    pub fn push(&mut self, glyph: ShapedGlyph) {
        if let Some(last) = self.last() {
            self.order = self
                .order
                .combine(GlyphIndexOrder::between(last.index, glyph.index));
        }
        self.carets.take();
        self.glyphs.push(glyph);
    }

    /// Move another sequence of glyphs onto the end of this one.
    pub fn append(&mut self, other: &mut Self) {
        if let (Some(last), Some(first)) = (self.last(), other.first()) {
            self.order = self
                .order
                .combine(GlyphIndexOrder::between(last.index, first.index));
        }
        self.order = self.order.combine(std::mem::take(&mut other.order));
        self.carets.take();
        other.carets.take();
        self.glyphs.append(&mut other.glyphs);
    }

    /// Move a segment's glyphs into the coordinate space of its containing line.
    pub fn translate(&mut self, text_offset: usize, x_offset: Pixels) {
        self.carets.take();
        for glyph in &mut self.glyphs {
            glyph.index += text_offset;
            glyph.position.x += x_offset;
        }
    }

    fn split_at_index(&self, byte_index: usize, x_offset: Pixels) -> (Self, Self) {
        let rebase = |glyph: &ShapedGlyph| ShapedGlyph {
            index: glyph.index - byte_index,
            position: point(glyph.position.x - x_offset, glyph.position.y),
            ..*glyph
        };
        let (left, right) = match self.order {
            GlyphIndexOrder::Constant | GlyphIndexOrder::Ascending => {
                self.split_at(self.partition_point(|glyph| glyph.index < byte_index))
            }
            GlyphIndexOrder::Descending => {
                let (right, left) =
                    self.split_at(self.partition_point(|glyph| glyph.index >= byte_index));
                (left, right)
            }
            GlyphIndexOrder::Unordered => {
                let mut left = Self::default();
                let mut right = Self::default();
                for glyph in self.iter() {
                    if glyph.index < byte_index {
                        left.push(glyph.clone());
                    } else {
                        right.push(rebase(glyph));
                    }
                }
                return (left, right);
            }
        };
        let order = |slice: &[ShapedGlyph]| {
            if slice.first().map(|g| g.index) == slice.last().map(|g| g.index) {
                GlyphIndexOrder::Constant
            } else {
                self.order
            }
        };
        (
            Self {
                glyphs: left.to_vec(),
                order: order(left),
                carets: OnceLock::new(),
            },
            Self {
                glyphs: right.iter().map(rebase).collect(),
                order: order(right),
                carets: OnceLock::new(),
            },
        )
    }
}

impl std::ops::Deref for ShapedGlyphs {
    type Target = [ShapedGlyph];

    fn deref(&self) -> &Self::Target {
        &self.glyphs
    }
}

impl FromIterator<ShapedGlyph> for ShapedGlyphs {
    fn from_iter<T: IntoIterator<Item = ShapedGlyph>>(iter: T) -> Self {
        let iter = iter.into_iter();
        let mut result = Self::with_capacity(iter.size_hint().0);
        for glyph in iter {
            result.push(glyph);
        }
        result
    }
}

impl<'a> IntoIterator for &'a ShapedGlyphs {
    type Item = &'a ShapedGlyph;
    type IntoIter = std::slice::Iter<'a, ShapedGlyph>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl IntoIterator for ShapedGlyphs {
    type Item = ShapedGlyph;
    type IntoIter = std::vec::IntoIter<ShapedGlyph>;

    fn into_iter(self) -> Self::IntoIter {
        self.glyphs.into_iter()
    }
}

/// A single glyph, ready to paint.
#[derive(Clone, Debug)]
pub struct ShapedGlyph {
    /// The ID for this glyph, as determined by the text system.
    pub id: GlyphId,

    /// The position of this glyph in its containing line.
    pub position: Point<Pixels>,

    /// The index of this glyph in the original text.
    pub index: usize,

    /// Whether this glyph is an emoji
    pub is_emoji: bool,
}

impl LineLayout {
    /// The index for the character at the given x coordinate
    pub fn index_for_x(&self, x: Pixels) -> Option<usize> {
        if x >= self.width {
            None
        } else {
            for run in self.runs.iter().rev() {
                for glyph in run.glyphs.iter().rev() {
                    if glyph.position.x <= x {
                        return Some(glyph.index);
                    }
                }
            }
            Some(0)
        }
    }

    /// closest_index_for_x returns the character boundary closest to the given x coordinate
    /// (e.g. to handle aligning up/down arrow keys)
    pub fn closest_index_for_x(&self, x: Pixels) -> usize {
        if !self.is_in_logical_order() {
            return self.carets().carets.closest_index_for_x(x);
        }
        let mut prev_index = 0;
        let mut prev_x = px(0.);

        for run in self.runs.iter() {
            for glyph in run.glyphs.iter() {
                if glyph.position.x >= x {
                    if glyph.position.x - x < x - prev_x {
                        return glyph.index;
                    } else {
                        return prev_index;
                    }
                }
                prev_index = glyph.index;
                prev_x = glyph.position.x;
            }
        }

        if self.len == 1 {
            if x > self.width / 2. {
                return 1;
            } else {
                return 0;
            }
        }

        self.len
    }

    /// The x position of the character at the given index
    pub fn x_for_index(&self, index: usize) -> Pixels {
        if !self.is_in_logical_order() {
            return self.carets().carets.x_for_index(index);
        }
        for run in &self.runs {
            if run.glyphs.last().is_some_and(|glyph| glyph.index >= index) {
                let found = run.glyphs.partition_point(|glyph| glyph.index < index);
                return run.glyphs[found].position.x;
            }
        }
        self.width
    }

    /// Making these reads and sorts the whole line, so they are kept: a
    /// long paragraph is asked for two positions on every row in view, on
    /// every frame.
    fn carets(&self) -> Arc<LineCarets> {
        let count = self.runs.iter().map(|run| run.glyphs.len()).sum();
        let of = (self.width, self.len, count);
        let make = || {
            let glyphs = self.glyphs().collect::<Vec<_>>();
            let rtl = infer_right_to_left(&glyphs);
            let carets = BidiCarets::new(&glyphs, Pixels::ZERO, self.width, self.len, rtl);
            Arc::new(LineCarets { of, carets })
        };
        if let Some(first) = self.runs.first() {
            let kept = first.glyphs.carets.get_or_init(make);
            // `runs` is public: a line put together differently has its own.
            if kept.of == of {
                return kept.clone();
            }
        }
        make()
    }

    /// The glyphs of every run, in the order they're laid out (left to
    /// right, as painted).
    pub fn glyphs(&self) -> impl Iterator<Item = &ShapedGlyph> {
        self.runs.iter().flat_map(|run| run.glyphs.iter())
    }

    /// Whether the glyphs' text indices never decrease from left to right:
    /// false where right-to-left text was reordered for display.
    fn is_in_logical_order(&self) -> bool {
        let mut previous = 0;
        self.runs.iter().all(|run| {
            let (Some(first), Some(last)) = (run.glyphs.first(), run.glyphs.last()) else {
                return true;
            };
            let in_order = matches!(
                run.glyphs.order,
                GlyphIndexOrder::Constant | GlyphIndexOrder::Ascending
            ) && first.index >= previous;
            previous = last.index;
            in_order
        })
    }

    /// The corresponding Font at the given index
    pub fn font_id_for_index(&self, index: usize) -> Option<FontId> {
        for run in &self.runs {
            for glyph in &run.glyphs {
                if glyph.index >= index {
                    return Some(run.font_id);
                }
            }
        }
        None
    }

    /// Split this layout at a byte index, returning `(prefix, suffix)`.
    ///
    /// - `prefix` contains glyphs for bytes `[0, byte_index)` with original positions.
    ///   Its width equals the x-advance up to the split point.
    /// - `suffix` contains glyphs for bytes `[byte_index, len)` with positions
    ///   shifted left so the first glyph starts at x=0, and byte indices rebased to 0.
    /// - `font_size`, `ascent`, and `descent` are copied to both halves.
    pub fn split_at(&self, byte_index: usize) -> (LineLayout, LineLayout) {
        let x_offset = self.x_for_index(byte_index);

        // Partition glyph runs. A single run may contribute glyphs to both halves.
        let mut left_runs = Vec::new();
        let mut right_runs = Vec::new();

        for run in &self.runs {
            let (left_glyphs, right_glyphs) = run.glyphs.split_at_index(byte_index, x_offset);

            if !left_glyphs.is_empty() {
                left_runs.push(ShapedRun {
                    font_id: run.font_id,
                    glyphs: left_glyphs,
                });
            }

            if !right_glyphs.is_empty() {
                right_runs.push(ShapedRun {
                    font_id: run.font_id,
                    glyphs: right_glyphs,
                });
            }
        }

        let left = LineLayout {
            font_size: self.font_size,
            width: x_offset,
            ascent: self.ascent,
            descent: self.descent,
            runs: left_runs,
            len: byte_index,
        };

        let right = LineLayout {
            font_size: self.font_size,
            width: self.width - x_offset,
            ascent: self.ascent,
            descent: self.descent,
            runs: right_runs,
            len: self.len - byte_index,
        };

        (left, right)
    }

    fn compute_wrap_boundaries(
        &self,
        text: &str,
        wrap_width: Pixels,
        max_lines: Option<usize>,
        scratch: &mut WrapScratch,
    ) -> SmallVec<[WrapBoundary; 1]> {
        let mut boundaries = SmallVec::new();
        let mut current_segment: Option<Range<usize>> = None;
        let mut last_candidate_ix = None;
        let mut last_candidate_x = px(0.);
        let mut last_boundary = WrapBoundary {
            run_ix: 0,
            glyph_ix: 0,
        };
        let mut last_boundary_x = px(0.);
        // Shaping can combine characters across a line break opportunity, so we ignore those
        // break opportunities that would separate them.
        let WrapScratch {
            glyph_indices,
            break_indices,
        } = scratch;
        glyph_indices.clear();
        glyph_indices.extend(
            self.runs
                .iter()
                .flat_map(|run| run.glyphs.iter().map(|glyph| glyph.index)),
        );
        break_indices.clear();
        break_indices
            .extend(LineWrapper::break_indices(text).filter(|index| glyph_indices.contains(index)));
        let mut glyphs = self
            .runs
            .iter()
            .enumerate()
            .flat_map(move |(run_ix, run)| {
                run.glyphs.iter().enumerate().map(move |(glyph_ix, glyph)| {
                    (
                        WrapBoundary { run_ix, glyph_ix },
                        glyph.index,
                        glyph.position.x,
                    )
                })
            })
            .dedup_by(|(_, previous_index, ..), (_, index, ..)| previous_index == index)
            .peekable();

        while let Some((boundary, index, x)) = glyphs.next() {
            let byte = text.as_bytes()[index];
            if byte == b'\n' {
                continue;
            }

            if byte != b' '
                && current_segment
                    .as_ref()
                    .is_none_or(|segment| !segment.contains(&index))
            {
                // Detect transitions between line-break segments rather than matching glyph
                // indices directly, to accommodate RTL text. Workaround for the lack of complete
                // UAX #9 support.
                let segment = break_indices.partition_point(|break_index| *break_index <= index);
                if current_segment.is_some() {
                    last_candidate_ix = Some(boundary);
                    last_candidate_x = x;
                }
                let start = segment
                    .checked_sub(1)
                    .and_then(|previous| break_indices.get(previous))
                    .copied()
                    .unwrap_or(0);
                let end = break_indices.get(segment).copied().unwrap_or(text.len());
                current_segment = Some(start..end);
            }

            let next_x = glyphs.peek().map_or(self.width, |(_, _, x)| *x);
            let width = next_x - last_boundary_x;

            if width > wrap_width && boundary > last_boundary {
                // When used line_clamp, we should limit the number of lines.
                if let Some(max_lines) = max_lines
                    && boundaries.len() >= max_lines.saturating_sub(1)
                {
                    break;
                }

                if let Some(last_candidate_ix) = last_candidate_ix.take() {
                    last_boundary = last_candidate_ix;
                    last_boundary_x = last_candidate_x;
                } else {
                    last_boundary = boundary;
                    last_boundary_x = x;
                }
                boundaries.push(last_boundary);
            }
        }

        boundaries
    }
}

/// A line of text that has been wrapped to fit a given width
#[derive(Default, Debug)]
pub struct WrappedLineLayout {
    /// The line layout, pre-wrapping.
    pub unwrapped_layout: Arc<LineLayout>,

    /// The boundaries at which the line was wrapped
    pub wrap_boundaries: SmallVec<[WrapBoundary; 1]>,

    /// The width of the line, if it was wrapped
    pub wrap_width: Option<Pixels>,

    /// Where its rows start in the text, when it has right-to-left text
    /// and was wrapped: each row was then laid out on its own, so the
    /// glyphs of the unwrapped layout are those of each row in turn.
    pub(crate) bidi_rows: Option<BidiRows>,
}

/// The rows of a wrapped line with right-to-left text. Such a line is
/// wrapped in logical order (the text's), then each row is reordered for
/// display on its own (UAX #9, rule L2), so a right-to-left paragraph's
/// first row holds its first words, at the right.
#[derive(Clone, Debug, Default)]
pub(crate) struct BidiRows {
    /// Where each row after the first starts in the text.
    starts: SmallVec<[usize; 1]>,
    /// Whether the paragraph reads right to left.
    rtl: bool,
    /// Each row's caret positions, once asked for.
    carets: OnceLock<Box<[OnceLock<BidiCarets>]>>,
}

/// One row of a wrapped line: the text it shows, and where it starts and
/// ends in the line's unwrapped layout (whose glyphs are each row's in
/// turn).
#[derive(Clone, Debug, PartialEq)]
pub struct WrappedRow {
    /// The range of the line's text the row holds.
    pub text: Range<usize>,
    /// Where the row starts in the unwrapped layout.
    pub start_x: Pixels,
    /// Where the row ends in the unwrapped layout.
    pub end_x: Pixels,
}

/// A boundary at which a line was wrapped
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct WrapBoundary {
    /// The index in the run just before the line was wrapped
    pub run_ix: usize,
    /// The index of the glyph just before the line was wrapped
    pub glyph_ix: usize,
}

impl WrappedLineLayout {
    /// The length of the underlying text, in utf8 bytes.
    pub fn len(&self) -> usize {
        self.unwrapped_layout.len
    }

    /// The width of this line, in pixels, whether or not it was wrapped.
    pub fn width(&self) -> Pixels {
        self.wrap_width
            .unwrap_or(Pixels::MAX)
            .min(self.unwrapped_layout.width)
    }

    /// The size of the whole wrapped text, for the given line_height.
    /// can span multiple lines if there are multiple wrap boundaries.
    pub fn size(&self, line_height: Pixels) -> Size<Pixels> {
        Size {
            width: self.width(),
            height: line_height * (self.wrap_boundaries.len() + 1),
        }
    }

    /// The ascent of a line in this layout
    pub fn ascent(&self) -> Pixels {
        self.unwrapped_layout.ascent
    }

    /// The descent of a line in this layout
    pub fn descent(&self) -> Pixels {
        self.unwrapped_layout.descent
    }

    /// The wrap boundaries in this layout
    pub fn wrap_boundaries(&self) -> &[WrapBoundary] {
        &self.wrap_boundaries
    }

    /// The font size of this layout
    pub fn font_size(&self) -> Pixels {
        self.unwrapped_layout.font_size
    }

    /// The runs in this layout, sans wrapping
    pub fn runs(&self) -> &[ShapedRun] {
        &self.unwrapped_layout.runs
    }

    /// The index corresponding to a given position in this layout for the given line height.
    ///
    /// See also [`Self::closest_index_for_position`].
    pub fn index_for_position(
        &self,
        position: Point<Pixels>,
        line_height: Pixels,
    ) -> Result<usize, usize> {
        self._index_for_position(position, line_height, false)
    }

    /// The closest index to a given position in this layout for the given line height.
    ///
    /// Closest means the character boundary closest to the given position.
    ///
    /// See also [`LineLayout::closest_index_for_x`].
    pub fn closest_index_for_position(
        &self,
        position: Point<Pixels>,
        line_height: Pixels,
    ) -> Result<usize, usize> {
        self._index_for_position(position, line_height, true)
    }

    fn _index_for_position(
        &self,
        position: Point<Pixels>,
        line_height: Pixels,
        closest: bool,
    ) -> Result<usize, usize> {
        let wrapped_line_ix = (position.y / line_height) as usize;
        if let Some(bidi) = &self.bidi_rows {
            return self.bidi_index_for_position(bidi, wrapped_line_ix, position.x, closest);
        }

        let wrapped_line_start_index;
        let wrapped_line_start_x;
        if wrapped_line_ix > 0 {
            let Some(line_start_boundary) = self.wrap_boundaries.get(wrapped_line_ix - 1) else {
                return Err(0);
            };
            let run = &self.unwrapped_layout.runs[line_start_boundary.run_ix];
            let glyph = &run.glyphs[line_start_boundary.glyph_ix];
            wrapped_line_start_index = glyph.index;
            wrapped_line_start_x = glyph.position.x;
        } else {
            wrapped_line_start_index = 0;
            wrapped_line_start_x = Pixels::ZERO;
        };

        let wrapped_line_end_index;
        let wrapped_line_end_x;
        if wrapped_line_ix < self.wrap_boundaries.len() {
            let next_wrap_boundary_ix = wrapped_line_ix;
            let next_wrap_boundary = self.wrap_boundaries[next_wrap_boundary_ix];
            let run = &self.unwrapped_layout.runs[next_wrap_boundary.run_ix];
            let glyph = &run.glyphs[next_wrap_boundary.glyph_ix];
            wrapped_line_end_index = glyph.index;
            wrapped_line_end_x = glyph.position.x;
        } else {
            wrapped_line_end_index = self.unwrapped_layout.len;
            wrapped_line_end_x = self.unwrapped_layout.width;
        };

        let mut position_in_unwrapped_line = position;
        position_in_unwrapped_line.x += wrapped_line_start_x;
        if position_in_unwrapped_line.x < wrapped_line_start_x {
            Err(wrapped_line_start_index)
        } else if position_in_unwrapped_line.x >= wrapped_line_end_x {
            Err(wrapped_line_end_index)
        } else {
            if closest {
                Ok(self
                    .unwrapped_layout
                    .closest_index_for_x(position_in_unwrapped_line.x))
            } else {
                // The shaper can place a trailing zero-width wrap boundary glyph slightly past
                // the line's width, so the row can extend past where `index_for_x` has glyphs.
                self.unwrapped_layout
                    .index_for_x(position_in_unwrapped_line.x)
                    .ok_or(wrapped_line_end_index)
            }
        }
    }

    /// Returns the pixel position for the given byte index.
    pub fn position_for_index(&self, index: usize, line_height: Pixels) -> Option<Point<Pixels>> {
        if let Some(bidi) = &self.bidi_rows {
            if index > self.len() {
                return None;
            }
            // An index where a row starts is the end of the row before, as
            // below.
            let row = bidi.starts.partition_point(|start| *start < index);
            let carets = self.row_carets(bidi, row);
            let x = carets.x_for_index(index) - carets.start_x;
            return Some(point(x, row as f32 * line_height));
        }
        let boundaries = &self.wrap_boundaries;
        let index_at = |boundary: &WrapBoundary| {
            self.unwrapped_layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix].index
        };
        // The first row ending at or after `index`.
        let row = if self.unwrapped_layout.is_in_logical_order() {
            boundaries.partition_point(|boundary| index_at(boundary) < index)
        } else {
            boundaries
                .iter()
                .position(|boundary| index_at(boundary) >= index)
                .unwrap_or(boundaries.len())
        };
        if row == boundaries.len() && index > self.len() {
            return None;
        }
        let line_start_ix = row
            .checked_sub(1)
            .map_or(0, |previous| index_at(&boundaries[previous]));
        let line_start_x = self.unwrapped_layout.x_for_index(line_start_ix);
        let x = self.unwrapped_layout.x_for_index(index) - line_start_x;
        Some(point(x, row as f32 * line_height))
    }

    /// The rows this line is shown in, top to bottom. Right-to-left text
    /// is reordered within each row, so where a row starts in the text
    /// isn't its first glyph's index: ask here rather than of the glyph at
    /// a wrap boundary.
    pub fn rows(&self) -> Vec<WrappedRow> {
        let starts: SmallVec<[usize; 4]> = match &self.bidi_rows {
            Some(bidi) => bidi.starts.iter().copied().collect(),
            None => self
                .wrap_boundaries
                .iter()
                .map(|boundary| {
                    self.unwrapped_layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix].index
                })
                .collect(),
        };
        (0..=self.wrap_boundaries.len())
            .map(|row| {
                let start = row.checked_sub(1).map_or(0, |previous| starts[previous]);
                let end = starts.get(row).copied().unwrap_or(self.len());
                let (start_x, end_x) = self.row_x_range(row);
                WrappedRow {
                    text: start..end.max(start),
                    start_x,
                    end_x,
                }
            })
            .collect()
    }

    /// [`Self::index_for_position`] for a line painted with `align` within
    /// `align_width` (see [`TextAlign`]), each row placed as it's painted.
    pub fn aligned_index_for_position(
        &self,
        mut position: Point<Pixels>,
        line_height: Pixels,
        align: TextAlign,
        align_width: Pixels,
    ) -> Result<usize, usize> {
        let row = ((position.y / line_height).max(0.) as usize).min(self.wrap_boundaries.len());
        position.x -= self.row_alignment_offset(row, align, align_width);
        self.index_for_position(position, line_height)
    }

    /// [`Self::position_for_index`] for a line painted with `align` within
    /// `align_width` (see [`TextAlign`]).
    pub fn aligned_position_for_index(
        &self,
        index: usize,
        line_height: Pixels,
        align: TextAlign,
        align_width: Pixels,
    ) -> Option<Point<Pixels>> {
        let mut position = self.position_for_index(index, line_height)?;
        let row =
            ((position.y / line_height).round().max(0.) as usize).min(self.wrap_boundaries.len());
        position.x += self.row_alignment_offset(row, align, align_width);
        Some(position)
    }

    /// How far `align` moves row `row` from the left, as painting does.
    fn row_alignment_offset(&self, row: usize, align: TextAlign, align_width: Pixels) -> Pixels {
        let (start_x, end_x) = self.row_x_range(row);
        let row_width = end_x - start_x;
        match align {
            TextAlign::Left => Pixels::ZERO,
            TextAlign::Center => (align_width - row_width) / 2.,
            TextAlign::Right => align_width - row_width,
        }
    }

    /// The glyph at `boundary`, counted over every run.
    #[cfg(test)]
    fn flat_glyph_index(&self, boundary: WrapBoundary) -> usize {
        self.unwrapped_layout.runs[..boundary.run_ix]
            .iter()
            .map(|run| run.glyphs.len())
            .sum::<usize>()
            + boundary.glyph_ix
    }

    fn boundary_x(&self, boundary: WrapBoundary) -> Pixels {
        self.unwrapped_layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix]
            .position
            .x
    }

    /// Where row `row` starts and ends in the unwrapped layout.
    fn row_x_range(&self, row: usize) -> (Pixels, Pixels) {
        let start = match row.checked_sub(1) {
            Some(previous) => self
                .wrap_boundaries
                .get(previous)
                .map_or(self.unwrapped_layout.width, |b| self.boundary_x(*b)),
            None => Pixels::ZERO,
        };
        let end = self
            .wrap_boundaries
            .get(row)
            .map_or(self.unwrapped_layout.width, |b| self.boundary_x(*b));
        (start, end.max(start))
    }

    /// Caret positions within row `row` of a line with right-to-left text,
    /// kept with the line.
    fn row_carets<'a>(&self, bidi: &'a BidiRows, row: usize) -> &'a BidiCarets {
        let rows = bidi.carets.get_or_init(|| {
            (0..=self.wrap_boundaries.len())
                .map(|_| OnceLock::new())
                .collect()
        });
        rows[row].get_or_init(|| {
            let runs = &self.unwrapped_layout.runs;
            let from = row.checked_sub(1).map_or((0, 0), |previous| {
                let boundary = self.wrap_boundaries[previous];
                (boundary.run_ix, boundary.glyph_ix)
            });
            let to = self
                .wrap_boundaries
                .get(row)
                .map_or((runs.len(), 0), |b| (b.run_ix, b.glyph_ix));
            // Only the row's runs are read: a long line has many rows.
            let glyphs = runs
                .iter()
                .enumerate()
                .take(to.0 + 1)
                .skip(from.0)
                .flat_map(|(ix, run)| {
                    let start = if ix == from.0 { from.1 } else { 0 };
                    let end = if ix == to.0 { to.1 } else { run.glyphs.len() };
                    &run.glyphs[start..end.max(start)]
                })
                .collect::<Vec<_>>();
            let (start_x, end_x) = self.row_x_range(row);
            let logical_end = bidi.starts.get(row).copied().unwrap_or(self.len());
            BidiCarets::new(&glyphs, start_x, end_x, logical_end, bidi.rtl)
        })
    }

    fn bidi_index_for_position(
        &self,
        bidi: &BidiRows,
        row: usize,
        x: Pixels,
        closest: bool,
    ) -> Result<usize, usize> {
        if row > self.wrap_boundaries.len() {
            return Err(self.len());
        }
        let row_start = match row.checked_sub(1) {
            Some(previous) => bidi.starts.get(previous).copied().unwrap_or(self.len()),
            None => 0,
        };
        let row_end = bidi.starts.get(row).copied().unwrap_or(self.len());
        let carets = self.row_carets(bidi, row);
        let x = x + carets.start_x;
        // Before a row's left edge is its end in right-to-left text.
        let (left, right) = if bidi.rtl {
            (row_end, row_start)
        } else {
            (row_start, row_end)
        };
        if x < carets.start_x {
            Err(left)
        } else if x >= carets.end_x {
            Err(right)
        } else if closest {
            Ok(carets.closest_index_for_x(x))
        } else {
            carets.index_for_x(x).ok_or(right)
        }
    }
}

/// Where a caret goes between the characters of text laid out in visual
/// order, which right-to-left runs reverse: a character's leading edge is
/// its left in left-to-right runs and its right in right-to-left runs.
#[derive(Clone, Debug)]
struct BidiCarets {
    /// Each character (cluster) laid out, by its index in the text.
    clusters: Vec<Cluster>,
    start_x: Pixels,
    end_x: Pixels,
    /// The index after the last character.
    end_index: usize,
    rtl: bool,
}

#[derive(Clone, Copy, Debug)]
struct Cluster {
    index: usize,
    left: Pixels,
    right: Pixels,
    rtl: bool,
}

impl BidiCarets {
    /// `glyphs` in the order they're laid out, between `start_x` and
    /// `end_x`, in a paragraph that reads right to left if `rtl`.
    fn new(
        glyphs: &[&ShapedGlyph],
        start_x: Pixels,
        end_x: Pixels,
        end_index: usize,
        rtl: bool,
    ) -> Self {
        // Consecutive glyphs of one character (a base and its marks) are
        // one cluster, as wide as the space up to the next.
        let mut groups: Vec<(usize, Pixels)> = Vec::with_capacity(glyphs.len());
        for glyph in glyphs {
            match groups.last_mut() {
                Some((index, left)) if *index == glyph.index => {
                    *left = (*left).min(glyph.position.x)
                }
                _ => groups.push((glyph.index, glyph.position.x)),
            }
        }
        let mut clusters = Vec::with_capacity(groups.len());
        for (k, &(index, left)) in groups.iter().enumerate() {
            let next = groups.get(k + 1);
            let previous = k.checked_sub(1).map(|k| groups[k]);
            let right = next.map_or(end_x, |next| next.1).max(left);
            // A character is in a right-to-left run if the text's order runs
            // backwards around it.
            let cluster_rtl = match (previous, next) {
                (_, Some(next)) if next.0 != index => next.0 < index,
                (Some(previous), _) if previous.0 != index => previous.0 > index,
                _ => rtl,
            };
            clusters.push(Cluster {
                index,
                left,
                right,
                rtl: cluster_rtl,
            });
        }
        clusters.sort_by_key(|cluster| cluster.index);
        clusters.dedup_by(|later, earlier| {
            if later.index == earlier.index {
                earlier.left = earlier.left.min(later.left);
                earlier.right = earlier.right.max(later.right);
                true
            } else {
                false
            }
        });
        Self {
            clusters,
            start_x,
            end_x,
            end_index,
            rtl,
        }
    }

    /// Where the caret before the character at `index` goes.
    fn x_for_index(&self, index: usize) -> Pixels {
        match self
            .clusters
            .binary_search_by_key(&index, |cluster| cluster.index)
        {
            Ok(found) => {
                let cluster = self.clusters[found];
                if cluster.rtl {
                    cluster.right
                } else {
                    cluster.left
                }
            }
            // After the character before it (or inside its cluster).
            Err(0) => {
                if self.rtl {
                    self.end_x
                } else {
                    self.start_x
                }
            }
            Err(after) => {
                let cluster = self.clusters[after - 1];
                if cluster.rtl {
                    cluster.left
                } else {
                    cluster.right
                }
            }
        }
    }

    /// The index whose caret position is closest to `x`.
    fn closest_index_for_x(&self, x: Pixels) -> usize {
        let mut best = (Pixels::MAX, if self.rtl { self.end_index } else { 0 });
        let mut consider = |position: Pixels, index: usize| {
            let distance = (position - x).abs();
            if distance < best.0 {
                best = (distance, index);
            }
        };
        for (k, cluster) in self.clusters.iter().enumerate() {
            let next_index = self
                .clusters
                .get(k + 1)
                .map_or(self.end_index, |next| next.index);
            let (leading, trailing) = if cluster.rtl {
                (cluster.right, cluster.left)
            } else {
                (cluster.left, cluster.right)
            };
            consider(leading, cluster.index);
            consider(trailing, next_index);
        }
        best.1
    }

    /// The index of the character drawn at `x`.
    fn index_for_x(&self, x: Pixels) -> Option<usize> {
        self.clusters
            .iter()
            .find(|cluster| cluster.left <= x && x < cluster.right)
            .map(|cluster| cluster.index)
    }
}

/// Whether `glyphs` (in the order laid out) belong to a right-to-left
/// paragraph: one whose leftmost character comes after its rightmost.
fn infer_right_to_left(glyphs: &[&ShapedGlyph]) -> bool {
    match (glyphs.first(), glyphs.last()) {
        (Some(first), Some(last)) => first.index > last.index,
        _ => false,
    }
}

/// Bidirectional formatting characters: the marks (LRM, RLM, ALM),
/// embeddings, overrides and isolates. They have no appearance, but a font
/// without them draws them as boxes.
pub(crate) fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{200E}' | '\u{200F}' | '\u{061C}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// Whether `text` has anything the Unicode Bidirectional Algorithm
/// reorders: right-to-left letters, Arabic digits, or right-to-left
/// embeddings, overrides and isolates.
pub(crate) fn has_right_to_left(text: &str) -> bool {
    use unicode_bidi::BidiClass::*;
    !text.is_ascii()
        && text
            .chars()
            .any(|c| matches!(unicode_bidi::bidi_class(c), R | AL | AN | RLE | RLO | RLI))
}

/// Removes the glyphs whose text index `remove` picks from `layout`, with
/// the space they took, so what follows them moves back. Linear but for
/// sorting, however many there are (mail can be full of them).
fn remove_glyphs(layout: &mut LineLayout, mut remove: impl FnMut(usize) -> bool) {
    let mut removed: Vec<Pixels> = Vec::new();
    for run in &mut layout.runs {
        let mut glyphs = std::mem::take(&mut run.glyphs).into_vec();
        glyphs.retain(|glyph| {
            let keep = !remove(glyph.index);
            if !keep {
                removed.push(glyph.position.x);
            }
            keep
        });
        run.glyphs = ShapedGlyphs::from_vec(glyphs);
    }
    if removed.is_empty() {
        return;
    }
    layout.runs.retain(|run| !run.glyphs.is_empty());
    let mut kept: Vec<Pixels> = layout.glyphs().map(|glyph| glyph.position.x).collect();
    kept.sort_by(|a, b| a.0.total_cmp(&b.0));
    removed.sort_by(|a, b| a.0.total_cmp(&b.0));
    removed.dedup();
    // Each removed glyph took the space up to the next glyph (removed or
    // kept) on its right; none where a kept glyph sits at the same place.
    // `shifts` holds where each space starts and how much space is taken
    // up to and including it, left to right.
    let mut shifts: Vec<(Pixels, Pixels)> = Vec::with_capacity(removed.len());
    let mut total = Pixels::ZERO;
    for (k, &x) in removed.iter().enumerate() {
        let next_kept = kept.partition_point(|kept_x| *kept_x <= x);
        if next_kept > 0 && kept[next_kept - 1] == x {
            continue;
        }
        let next = kept
            .get(next_kept)
            .copied()
            .into_iter()
            .chain(removed.get(k + 1).copied())
            .reduce(Pixels::min)
            .unwrap_or(layout.width);
        if next > x {
            total += next - x;
            shifts.push((x, total));
        }
    }
    if shifts.is_empty() {
        return;
    }
    for run in &mut layout.runs {
        for position in run.glyphs.positions_mut() {
            // Everything removed left of it moves it back.
            let before = shifts.partition_point(|(x, _)| *x < position.x);
            if before > 0 {
                position.x -= shifts[before - 1].1;
            }
        }
    }
    layout.width = (layout.width - total).max(Pixels::ZERO);
}

/// Removes the glyphs of `text`'s bidirectional formatting characters
/// from its layout: some fonts draw them.
fn remove_bidi_controls(layout: &mut LineLayout, text: &str) {
    if text.is_ascii() || !text.contains(is_bidi_control) {
        return;
    }
    remove_glyphs(layout, |index| {
        text.get(index..)
            .and_then(|rest| rest.chars().next())
            .is_some_and(is_bidi_control)
    });
}

/// Puts `layout`'s glyphs in the order they're placed, left to right, as
/// painting and measuring expect: some platforms give a right-to-left
/// run's glyphs in the text's order.
fn sort_glyphs_left_to_right(layout: &mut LineLayout) {
    let mut previous = Pixels::MIN;
    let in_order = layout.glyphs().all(|glyph| {
        let in_order = glyph.position.x >= previous;
        previous = glyph.position.x;
        in_order
    });
    if in_order {
        return;
    }
    let mut glyphs: Vec<(FontId, ShapedGlyph)> = layout
        .runs
        .drain(..)
        .flat_map(|run| {
            let font_id = run.font_id;
            run.glyphs.into_iter().map(move |glyph| (font_id, glyph))
        })
        .collect();
    glyphs.sort_by(|a, b| a.1.position.x.0.total_cmp(&b.1.position.x.0));
    for (font_id, glyph) in glyphs {
        match layout.runs.last_mut() {
            Some(run) if run.font_id == font_id => run.glyphs.push(glyph),
            _ => layout.runs.push(ShapedRun {
                font_id,
                glyphs: ShapedGlyphs::from_vec(vec![glyph]),
            }),
        }
    }
}

/// The font runs of `runs` that fall within `range` of the text.
fn clip_font_runs(runs: &[FontRun], range: Range<usize>) -> SmallVec<[FontRun; 4]> {
    let mut clipped = SmallVec::new();
    let mut offset = 0;
    for run in runs {
        #[cfg(test)]
        super::line::count_run_step();
        let run_start = offset;
        offset += run.len;
        let start = run_start.max(range.start);
        let end = offset.min(range.end);
        if start < end {
            clipped.push(FontRun {
                len: end - start,
                font_id: run.font_id,
            });
        }
        if offset >= range.end {
            break;
        }
    }
    clipped
}

/// Moves the layouts in `unused` that are held outside the cache into `cache`, and drops
/// the rest. The two never share a key, so only the smaller map's entries are moved.
fn keep_held_layouts<V>(
    cache: &mut FxHashMap<Arc<CacheKey>, Arc<V>>,
    unused: &mut FxHashMap<Arc<CacheKey>, Arc<V>>,
) {
    unused.retain(|_, layout| Arc::strong_count(layout) > 1);
    if unused.len() > cache.len() {
        std::mem::swap(cache, unused);
    }
    cache.extend(unused.drain());
}

pub(crate) struct LineLayoutCache {
    state: RefCell<LineLayoutCacheState>,
    wrap_scratch: RefCell<WrapScratch>,
    platform_text_system: Arc<dyn PlatformTextSystem>,
    /// Advances when [`TextSystem::add_fonts`] successfully changes the font database.
    font_generation: Arc<AtomicUsize>,
    /// Records the generation represented by both frame caches.
    cached_font_generation: AtomicUsize,
}

#[derive(Default)]
struct WrapScratch {
    glyph_indices: FxHashSet<usize>,
    break_indices: Vec<usize>,
}

#[derive(Default)]
struct LineLayoutCacheState {
    previous_frame: FrameCache,
    current_frame: FrameCache,
}

#[derive(Default)]
struct FrameCache {
    lines: FxHashMap<Arc<CacheKey>, Arc<LineLayout>>,
    wrapped_lines: FxHashMap<Arc<CacheKey>, Arc<WrappedLineLayout>>,
    used_lines: Vec<Arc<CacheKey>>,
    used_wrapped_lines: Vec<Arc<CacheKey>>,
}

#[derive(Clone, Default)]
pub(crate) struct LineLayoutIndex {
    font_generation: usize,
    lines_index: usize,
    wrapped_lines_index: usize,
}

impl LineLayoutCache {
    pub fn new(
        platform_text_system: Arc<dyn PlatformTextSystem>,
        font_generation: Arc<AtomicUsize>,
    ) -> Self {
        let cached_font_generation = font_generation.load(Ordering::Acquire);
        Self {
            state: RefCell::default(),
            wrap_scratch: RefCell::default(),
            platform_text_system,
            font_generation,
            cached_font_generation: AtomicUsize::new(cached_font_generation),
        }
    }

    pub fn layout_index(&self) -> LineLayoutIndex {
        let font_generation = self.clear_if_font_generation_changed();
        let state = self.state.borrow();
        let frame = &state.current_frame;
        LineLayoutIndex {
            font_generation,
            lines_index: frame.used_lines.len(),
            wrapped_lines_index: frame.used_wrapped_lines.len(),
        }
    }

    pub fn reuse_layouts(&self, range: Range<LineLayoutIndex>) {
        let font_generation = self.clear_if_font_generation_changed();
        if range.start.font_generation != font_generation
            || range.end.font_generation != font_generation
        {
            return;
        }
        let mut state = self.state.borrow_mut();
        let LineLayoutCacheState {
            previous_frame,
            current_frame,
        } = &mut *state;

        for key in &previous_frame.used_lines[range.start.lines_index..range.end.lines_index] {
            if let Some((key, line)) = previous_frame.lines.remove_entry(key) {
                current_frame.lines.insert(key, line);
            }
            current_frame.used_lines.push(key.clone());
        }

        for key in &previous_frame.used_wrapped_lines
            [range.start.wrapped_lines_index..range.end.wrapped_lines_index]
        {
            if let Some((key, line)) = previous_frame.wrapped_lines.remove_entry(key) {
                current_frame.wrapped_lines.insert(key, line);
            }
            current_frame.used_wrapped_lines.push(key.clone());
        }
    }

    pub fn truncate_layouts(&self, index: LineLayoutIndex) {
        let font_generation = self.clear_if_font_generation_changed();
        if index.font_generation != font_generation {
            return;
        }
        let mut state = self.state.borrow_mut();
        let current_frame = &mut state.current_frame;
        current_frame.used_lines.truncate(index.lines_index);
        current_frame
            .used_wrapped_lines
            .truncate(index.wrapped_lines_index);
    }

    pub fn finish_frame(&self) {
        let _font_generation = self.clear_if_font_generation_changed();
        let LineLayoutCacheState {
            previous_frame,
            current_frame,
        } = &mut *self.state.borrow_mut();
        std::mem::swap(previous_frame, current_frame);
        // Text that kept its measurement isn't shaped again, so the layouts it holds must
        // stay cached. Wrapped lines go first, since they hold their unwrapped lines.
        keep_held_layouts(
            &mut previous_frame.wrapped_lines,
            &mut current_frame.wrapped_lines,
        );
        keep_held_layouts(&mut previous_frame.lines, &mut current_frame.lines);
        current_frame.used_lines.clear();
        current_frame.used_wrapped_lines.clear();
    }

    #[cfg(test)]
    pub(crate) fn last_frame_wrapped_line_count(&self) -> usize {
        self.state.borrow().previous_frame.used_wrapped_lines.len()
    }

    pub fn layout_wrapped_line<Text>(
        &self,
        text: Text,
        font_size: Pixels,
        runs: &[FontRun],
        wrap_width: Option<Pixels>,
        max_lines: Option<usize>,
    ) -> Arc<WrappedLineLayout>
    where
        Text: AsRef<str>,
        SharedString: From<Text>,
    {
        let _font_generation = self.clear_if_font_generation_changed();
        let key = &CacheKeyRef {
            text: text.as_ref(),
            font_size,
            runs,
            wrap_width,
            max_lines,
            force_width: None,
        } as &dyn AsCacheKeyRef;

        let state = self.state.borrow();
        if let Some(layout) = state.current_frame.wrapped_lines.get(key) {
            return layout.clone();
        }
        drop(state);

        let mut state = self.state.borrow_mut();
        let previous_frame_entry = state.previous_frame.wrapped_lines.remove_entry(key);
        if let Some((key, layout)) = previous_frame_entry {
            state
                .current_frame
                .wrapped_lines
                .insert(key.clone(), layout.clone());
            state.current_frame.used_wrapped_lines.push(key);
            layout
        } else {
            drop(state);
            let text = SharedString::from(text);
            let mut unwrapped_layout =
                self.layout_line::<&SharedString>(&text, font_size, runs, None);
            let mut bidi_rows = None;
            let wrap_boundaries = match wrap_width {
                Some(wrap_width) if has_right_to_left(&text) => {
                    match self.wrap_bidi(
                        &text,
                        font_size,
                        runs,
                        &unwrapped_layout,
                        wrap_width,
                        max_lines,
                    ) {
                        Some((rows_layout, boundaries, rows)) => {
                            unwrapped_layout = Arc::new(rows_layout);
                            bidi_rows = Some(rows);
                            boundaries
                        }
                        None => SmallVec::new(),
                    }
                }
                Some(wrap_width) => unwrapped_layout.compute_wrap_boundaries(
                    text.as_ref(),
                    wrap_width,
                    max_lines,
                    &mut self.wrap_scratch.borrow_mut(),
                ),
                None => SmallVec::new(),
            };
            let layout = Arc::new(WrappedLineLayout {
                unwrapped_layout,
                wrap_boundaries,
                wrap_width,
                bidi_rows,
            });
            let key = Arc::new(CacheKey {
                text,
                font_size,
                runs: SmallVec::from(runs),
                wrap_width,
                max_lines,
                force_width: None,
            });

            let mut state = self.state.borrow_mut();
            state
                .current_frame
                .wrapped_lines
                .insert(key.clone(), layout.clone());
            state.current_frame.used_wrapped_lines.push(key);

            layout
        }
    }

    pub fn layout_line<Text>(
        &self,
        text: Text,
        font_size: Pixels,
        runs: &[FontRun],
        force_width: Option<Pixels>,
    ) -> Arc<LineLayout>
    where
        Text: AsRef<str>,
        SharedString: From<Text>,
    {
        let _font_generation = self.clear_if_font_generation_changed();
        let key = &CacheKeyRef {
            text: text.as_ref(),
            font_size,
            runs,
            wrap_width: None,
            max_lines: None,
            force_width,
        } as &dyn AsCacheKeyRef;

        let state = self.state.borrow();
        if let Some(layout) = state.current_frame.lines.get(key) {
            return layout.clone();
        }
        drop(state);

        let mut state = self.state.borrow_mut();
        let LineLayoutCacheState {
            previous_frame,
            current_frame,
        } = &mut *state;
        if let Some((key, layout)) = previous_frame.lines.remove_entry(key) {
            current_frame.lines.insert(key.clone(), layout.clone());
            current_frame.used_lines.push(key);
            layout
        } else {
            let text = SharedString::from(text);
            let mut layout = self
                .platform_text_system
                .layout_line(&text, font_size, runs);
            remove_bidi_controls(&mut layout, &text);
            if has_right_to_left(&text) {
                sort_glyphs_left_to_right(&mut layout);
            }

            if let Some(force_width) = force_width {
                apply_force_width_to_layout(&mut layout, force_width);
            }

            let key = Arc::new(CacheKey {
                text,
                font_size,
                runs: SmallVec::from(runs),
                wrap_width: None,
                max_lines: None,
                force_width,
            });
            let layout = Arc::new(layout);
            current_frame.lines.insert(key.clone(), layout.clone());
            current_frame.used_lines.push(key);
            layout
        }
    }

    /// Wraps a line with right-to-left text at `wrap_width`: by its
    /// characters' widths in `unwrapped` (laid out whole), in the text's
    /// order, at its line break opportunities; then lays each row out on
    /// its own, reordered for display in the paragraph's direction. The
    /// rows' glyphs follow one another in the layout returned, as a wrapped
    /// line's do. `None` when the line fits.
    fn wrap_bidi(
        &self,
        text: &str,
        font_size: Pixels,
        runs: &[FontRun],
        unwrapped: &LineLayout,
        wrap_width: Pixels,
        max_lines: Option<usize>,
    ) -> Option<(LineLayout, SmallVec<[WrapBoundary; 1]>, BidiRows)> {
        // Each character's width: the space up to the glyph on its right.
        let mut placed: Vec<(Pixels, usize)> = unwrapped
            .glyphs()
            .map(|glyph| (glyph.position.x, glyph.index))
            .collect();
        placed.sort_by(|a, b| a.0.0.total_cmp(&b.0.0));
        let mut widths: Vec<(usize, Pixels)> = placed
            .iter()
            .enumerate()
            .map(|(k, &(x, index))| {
                let next = placed.get(k + 1).map_or(unwrapped.width, |next| next.0);
                (index, (next - x).max(Pixels::ZERO))
            })
            .collect();
        widths.sort_by_key(|(index, _)| *index);
        widths.dedup_by(|later, earlier| {
            if later.0 == earlier.0 {
                earlier.1 += later.1;
                true
            } else {
                false
            }
        });

        let breaks: Vec<usize> = LineWrapper::break_indices(text).collect();
        let breaks_at = |index: usize| breaks.binary_search(&index).is_ok();
        let mut starts: SmallVec<[usize; 4]> = SmallVec::new();
        let mut row_start = 0;
        let mut row_width = Pixels::ZERO;
        let mut candidate = None;
        for k in 0..widths.len() {
            let (index, width) = widths[k];
            if k > row_start && breaks_at(index) {
                candidate = Some(k);
            }
            // Spaces at a row's end hang past it.
            let hangs = text[index..]
                .chars()
                .next()
                .is_some_and(char::is_whitespace);
            if !hangs && k > row_start && row_width + width > wrap_width {
                if max_lines.is_some_and(|max| starts.len() + 1 >= max) {
                    break;
                }
                let start = candidate.take().unwrap_or(k);
                starts.push(start);
                row_start = start;
                row_width = widths[start..k].iter().map(|(_, width)| *width).sum();
                if k > row_start && breaks_at(index) {
                    candidate = Some(k);
                }
            }
            row_width += width;
        }
        if starts.is_empty() {
            return None;
        }

        let rtl = unicode_bidi::get_base_direction(text) == unicode_bidi::Direction::Rtl;
        // Each row starts with a mark of the paragraph's direction, so it
        // is laid out in that direction whatever its own first letter.
        let mark = if rtl { '\u{200F}' } else { '\u{200E}' };
        let mark_len = mark.len_utf8();
        let row_starts: SmallVec<[usize; 4]> = starts.iter().map(|&k| widths[k].0).collect();
        let mut layout = LineLayout {
            font_size,
            len: text.len(),
            ascent: unwrapped.ascent,
            descent: unwrapped.descent,
            ..Default::default()
        };
        let mut boundaries = SmallVec::new();
        let mut rows = BidiRows {
            starts: SmallVec::new(),
            rtl,
            carets: OnceLock::new(),
        };
        let mut shaped = String::new();
        let ends = row_starts.iter().copied().chain([text.len()]);
        let row_ranges = std::iter::once(0)
            .chain(row_starts.iter().copied())
            .zip(ends)
            .collect::<SmallVec<[(usize, usize); 4]>>();
        // The rows follow one another: each looks for its font runs from where
        // the last one's began, not from the first.
        let (mut first_run_ix, mut first_run_start) = (0, 0);
        for (row, &(start, end)) in row_ranges.iter().enumerate() {
            while let Some(run) = runs.get(first_run_ix)
                && first_run_start + run.len <= start
            {
                #[cfg(test)]
                super::line::count_run_step();
                first_run_start += run.len;
                first_run_ix += 1;
            }
            let mut row_runs = clip_font_runs(
                &runs[first_run_ix..],
                start - first_run_start..end - first_run_start,
            );
            let Some(first_run) = row_runs.first_mut() else {
                continue;
            };
            first_run.len += mark_len;
            shaped.clear();
            shaped.push(mark);
            shaped.push_str(&text[start..end]);
            let mut row_layout = self
                .platform_text_system
                .layout_line(&shaped, font_size, &row_runs);
            remove_glyphs(&mut row_layout, |index| {
                index < mark_len
                    || shaped
                        .get(index..)
                        .and_then(|rest| rest.chars().next())
                        .is_some_and(is_bidi_control)
            });

            let mut glyphs: Vec<(FontId, ShapedGlyph)> = row_layout
                .runs
                .iter()
                .flat_map(|run| {
                    run.glyphs.iter().map(|glyph| {
                        let mut glyph = glyph.clone();
                        glyph.index = glyph.index - mark_len + start;
                        glyph.position.x += layout.width;
                        (run.font_id, glyph)
                    })
                })
                .collect();
            // Left to right, so a row's first glyph is its leftmost.
            glyphs.sort_by(|a, b| a.1.position.x.0.total_cmp(&b.1.position.x.0));
            for (k, (font_id, glyph)) in glyphs.into_iter().enumerate() {
                if layout.runs.last().is_none_or(|run| run.font_id != font_id) {
                    layout.runs.push(ShapedRun {
                        font_id,
                        glyphs: ShapedGlyphs::default(),
                    });
                }
                let run_ix = layout.runs.len() - 1;
                let after_glyphs = layout.runs.iter().any(|run| !run.glyphs.is_empty());
                if k == 0 && row > 0 && after_glyphs {
                    boundaries.push(WrapBoundary {
                        run_ix,
                        glyph_ix: layout.runs[run_ix].glyphs.len(),
                    });
                    rows.starts.push(start);
                }
                layout.runs[run_ix].glyphs.push(glyph);
            }
            layout.width += row_layout.width;
            layout.ascent = layout.ascent.max(row_layout.ascent);
            layout.descent = layout.descent.max(row_layout.descent);
        }
        if boundaries.is_empty() {
            return None;
        }
        Some((layout, boundaries, rows))
    }

    fn clear_if_font_generation_changed(&self) -> usize {
        let font_generation = self.font_generation.load(Ordering::Acquire);
        if self.cached_font_generation.load(Ordering::Acquire) == font_generation {
            return font_generation;
        }

        let mut state = self.state.borrow_mut();
        if self.cached_font_generation.load(Ordering::Acquire) == font_generation {
            return font_generation;
        }

        *state = LineLayoutCacheState::default();
        self.cached_font_generation
            .store(font_generation, Ordering::Release);
        font_generation
    }
}

// Combining marks (e.g. Thai vowel signs, Arabic diacritics) are shaped by
// HarfBuzz at the same x position as their base character. The force-width
// loop must not advance the cell counter for these zero-advance glyphs,
// otherwise they get displaced into the next cell. We detect them by checking
// whether shaped x has advanced by at least half a cell beyond the last base.
fn apply_force_width_to_layout(layout: &mut LineLayout, force_width: Pixels) {
    let mut glyph_pos: usize = 0;
    // NEG_INFINITY ensures the first glyph is always classified as a base.
    let mut last_base_shaped_x = px(f32::NEG_INFINITY);
    let mut last_base_actual_x = px(0.);

    for run in layout.runs.iter_mut() {
        for position in run.glyphs.positions_mut() {
            let shaped_x = position.x;

            if shaped_x > last_base_shaped_x + force_width * 0.5 {
                let forced_x = glyph_pos * force_width;
                if (shaped_x - forced_x).abs() > px(1.) {
                    position.x = forced_x;
                }
                last_base_shaped_x = shaped_x;
                last_base_actual_x = position.x;
                glyph_pos += 1;
            } else {
                position.x = last_base_actual_x + (shaped_x - last_base_shaped_x);
            }
        }
    }
}

/// A run of text with a single font.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
#[expect(missing_docs)]
pub struct FontRun {
    pub len: usize,
    pub font_id: FontId,
}

trait AsCacheKeyRef {
    fn as_cache_key_ref(&self) -> CacheKeyRef<'_>;
}

#[derive(Clone, Debug, Eq)]
struct CacheKey {
    text: SharedString,
    font_size: Pixels,
    runs: SmallVec<[FontRun; 1]>,
    wrap_width: Option<Pixels>,
    max_lines: Option<usize>,
    force_width: Option<Pixels>,
}

#[derive(Copy, Clone, PartialEq, Eq, Hash)]
struct CacheKeyRef<'a> {
    text: &'a str,
    font_size: Pixels,
    runs: &'a [FontRun],
    wrap_width: Option<Pixels>,
    max_lines: Option<usize>,
    force_width: Option<Pixels>,
}

impl PartialEq for dyn AsCacheKeyRef + '_ {
    fn eq(&self, other: &dyn AsCacheKeyRef) -> bool {
        self.as_cache_key_ref() == other.as_cache_key_ref()
    }
}

impl Eq for dyn AsCacheKeyRef + '_ {}

impl Hash for dyn AsCacheKeyRef + '_ {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_cache_key_ref().hash(state)
    }
}

impl AsCacheKeyRef for CacheKey {
    fn as_cache_key_ref(&self) -> CacheKeyRef<'_> {
        CacheKeyRef {
            text: &self.text,
            font_size: self.font_size,
            runs: self.runs.as_slice(),
            wrap_width: self.wrap_width,
            max_lines: self.max_lines,
            force_width: self.force_width,
        }
    }
}

impl PartialEq for CacheKey {
    fn eq(&self, other: &Self) -> bool {
        self.as_cache_key_ref().eq(&other.as_cache_key_ref())
    }
}

impl Hash for CacheKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_cache_key_ref().hash(state);
    }
}

impl<'a> Borrow<dyn AsCacheKeyRef + 'a> for Arc<CacheKey> {
    fn borrow(&self) -> &(dyn AsCacheKeyRef + 'a) {
        self.as_ref() as &dyn AsCacheKeyRef
    }
}

impl AsCacheKeyRef for CacheKeyRef<'_> {
    fn as_cache_key_ref(&self) -> CacheKeyRef<'_> {
        *self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GlyphId, NoopTextSystem, TextRun, TextSystem, WindowTextSystem, font};

    #[test]
    fn shape_line_shares_its_text_with_the_layout_cache() {
        let text_system =
            WindowTextSystem::new(Arc::new(TextSystem::new(Arc::new(NoopTextSystem::new()))));
        // Long enough to be stored on the heap rather than inline.
        let text = SharedString::from("let value = compute_something(argument_one, argument_two);");
        let runs = [TextRun {
            len: text.len(),
            font: font(".ZedMono"),
            ..Default::default()
        }];

        text_system.shape_line(text.clone(), px(14.), &runs, None);
        let state = text_system.line_layout_cache.state.borrow();
        let (key, _) = state.current_frame.lines.iter().next().unwrap();
        assert_eq!(key.text.as_ptr(), text.as_ptr());
    }

    #[test]
    fn layouts_held_outside_the_cache_outlive_frames_that_dont_use_them() {
        let text_system =
            WindowTextSystem::new(Arc::new(TextSystem::new(Arc::new(NoopTextSystem::new()))));
        let shape = |text: &'static str| {
            let runs = [TextRun {
                len: text.len(),
                font: font(".ZedMono"),
                ..Default::default()
            }];
            text_system
                .shape_text(text.into(), px(14.), &runs, Some(px(100.)), None)
                .unwrap()
                .remove(0)
                .layout
        };

        let held = shape("held");
        let dropped = Arc::downgrade(&shape("dropped").unwrapped_layout);
        for _ in 0..3 {
            text_system.finish_frame();
        }

        assert!(Arc::ptr_eq(&shape("held"), &held));
        assert!(dropped.upgrade().is_none());
    }

    fn glyph_at(x: f32, index: usize) -> ShapedGlyph {
        ShapedGlyph {
            id: GlyphId(0),
            position: point(px(x), px(0.)),
            index,
            is_emoji: false,
        }
    }

    #[test]
    fn split_preserves_glyph_order_across_run_joins() {
        for indices in [
            [1, 1, 1, 1],
            [0, 0, 2, 3],
            [3, 1, 1, 0],
            [1, 3, 0, 2],
            [0, 2, 1, 0],
        ] {
            let source: Vec<_> = indices
                .iter()
                .enumerate()
                .map(|(x, &index)| glyph_at(x as f32, index))
                .collect();
            for join in 0..=source.len() {
                let mut glyphs = ShapedGlyphs::from_vec(source[..join].to_vec());
                let mut suffix = source[join..].iter().cloned().collect();
                glyphs.append(&mut suffix);
                assert_eq!(glyphs.order, ShapedGlyphs::from_vec(source.clone()).order);
                assert_eq!(suffix.order, GlyphIndexOrder::Constant);
                for split in 0..=4 {
                    let (left, right) = glyphs.split_at_index(split, px(10.));
                    for (half, is_right) in [(left, false), (right, true)] {
                        assert_eq!(half.order, ShapedGlyphs::from_vec(half.to_vec()).order);
                        let actual = half.iter().map(|g| (g.index, g.position.x));
                        let expected = source
                            .iter()
                            .filter(|g| (g.index >= split) == is_right)
                            .map(|g| {
                                if is_right {
                                    (g.index - split, g.position.x - px(10.))
                                } else {
                                    (g.index, g.position.x)
                                }
                            });
                        assert!(
                            actual.eq(expected),
                            "indices={indices:?}, join={join}, split={split}"
                        );
                    }
                }
            }
        }
    }

    fn make_layout(glyphs: Vec<ShapedGlyph>) -> LineLayout {
        LineLayout {
            font_size: px(16.),
            width: px(100.),
            ascent: px(12.),
            descent: px(4.),
            runs: vec![ShapedRun {
                font_id: FontId(0),
                glyphs: ShapedGlyphs::from_vec(glyphs),
            }],
            len: 0,
        }
    }

    fn glyph_x_positions(layout: &LineLayout) -> Vec<f32> {
        layout.runs[0]
            .glyphs
            .iter()
            .map(|g| f32::from(g.position.x))
            .collect()
    }

    #[test]
    fn test_wrap_preserves_shaped_clusters() {
        let mut layout = make_layout(vec![
            glyph_at(0., 0),
            glyph_at(5., 0),
            glyph_at(10., 3),
            glyph_at(15., 3),
        ]);
        layout.width = px(20.);
        layout.len = "你好".len();
        assert_eq!(
            layout
                .compute_wrap_boundaries("你好", px(15.), None, &mut WrapScratch::default())
                .as_slice(),
            &[WrapBoundary {
                run_ix: 0,
                glyph_ix: 2
            }],
        );

        let mut layout = make_layout(vec![glyph_at(0., 0), glyph_at(10., 0)]);
        layout.width = px(20.);
        layout.len = 1;
        assert!(
            layout
                .compute_wrap_boundaries("a", px(10.), None, &mut WrapScratch::default())
                .is_empty()
        );
    }

    #[test]
    fn test_wrap_right_to_left_text() {
        for (text, indices, expected_boundaries) in [
            ("אבג דהו", vec![11, 9, 7, 6, 4, 2, 0], vec![4]),
            ("a אבג b", vec![0, 1, 6, 4, 2, 8, 9], vec![2, 6]),
        ] {
            let mut layout = make_layout(
                indices
                    .iter()
                    .enumerate()
                    .map(|(position, index)| glyph_at(position as f32 * 10., *index))
                    .collect(),
            );
            layout.width = px(indices.len() as f32 * 10.);
            layout.len = text.len();
            assert_eq!(
                layout.compute_wrap_boundaries(text, px(40.), None, &mut WrapScratch::default()),
                expected_boundaries
                    .into_iter()
                    .map(|glyph_ix| WrapBoundary {
                        run_ix: 0,
                        glyph_ix
                    })
                    .collect::<SmallVec<[WrapBoundary; 1]>>(),
                "{text:?}",
            );
        }
    }

    #[test]
    fn test_wrap_ignores_breaks_inside_shaped_clusters() {
        let text = "x a-bcde";
        let mut layout = make_layout(
            [0, 1, 2, 5, 6, 7]
                .into_iter()
                .map(|index| glyph_at(index as f32 * 10., index))
                .collect(),
        );
        layout.width = px(80.);
        layout.len = text.len();
        assert_eq!(
            layout
                .compute_wrap_boundaries(text, px(60.), None, &mut WrapScratch::default())
                .as_slice(),
            &[WrapBoundary {
                run_ix: 0,
                glyph_ix: 2
            }],
        );
    }

    #[test]
    fn test_force_width_latin_unchanged() {
        let cell_width = px(8.);
        let mut layout = make_layout(vec![glyph_at(0., 0), glyph_at(8., 1), glyph_at(16., 2)]);

        apply_force_width_to_layout(&mut layout, cell_width);

        let positions = glyph_x_positions(&layout);
        assert_eq!(positions, vec![0., 8., 16.]);
    }

    #[test]
    fn test_force_width_combining_marks_not_advanced() {
        let cell_width = px(8.);
        // Simulates Thai "กี" — base consonant at x=0, combining vowel also at x=0
        let mut layout = make_layout(vec![
            glyph_at(0., 0), // ก (base)
            glyph_at(0., 3), // ี (combining mark, same x)
        ]);

        apply_force_width_to_layout(&mut layout, cell_width);

        let positions = glyph_x_positions(&layout);
        assert_eq!(positions, vec![0., 0.]);
    }

    #[test]
    fn test_force_width_base_after_combining_mark() {
        let cell_width = px(8.);
        let mut layout = make_layout(vec![glyph_at(0., 0), glyph_at(0., 3), glyph_at(8., 6)]);

        apply_force_width_to_layout(&mut layout, cell_width);

        let positions = glyph_x_positions(&layout);
        assert_eq!(positions, vec![0., 0., 8.]);
    }

    #[test]
    fn test_force_width_multiple_combining_marks() {
        let cell_width = px(8.);
        // Simulates "ก้" — base + vowel + tone mark (two combining marks stacked)
        let mut layout = make_layout(vec![
            glyph_at(0., 0), // ก (base)
            glyph_at(0., 3), // vowel (combining)
            glyph_at(0., 6), // tone mark (combining)
            glyph_at(8., 9), // next base
        ]);

        apply_force_width_to_layout(&mut layout, cell_width);

        let positions = glyph_x_positions(&layout);
        assert_eq!(positions, vec![0., 0., 0., 8.]);
    }

    #[test]
    fn test_force_width_corrects_drifted_base_positions() {
        let cell_width = px(8.);
        // Font metrics don't perfectly match cell grid — glyphs drift >1px from cell boundary
        let mut layout = make_layout(vec![
            glyph_at(0.5, 0),  // within 1px tolerance, kept as-is
            glyph_at(10.2, 1), // >1px off from 8.0, corrected
            glyph_at(19.8, 2), // >1px off from 16.0, corrected
        ]);

        apply_force_width_to_layout(&mut layout, cell_width);

        let positions = glyph_x_positions(&layout);
        assert_eq!(positions, vec![0.5, 8., 16.]);
    }

    #[test]
    fn test_force_width_combining_mark_after_within_tolerance_base() {
        let cell_width = px(8.);
        // Base glyph is within 1px of grid so it keeps its shaped position.
        // The combining mark must align to the base's actual position, not the grid slot.
        let mut layout = make_layout(vec![glyph_at(0.5, 0), glyph_at(0.5, 3)]);

        apply_force_width_to_layout(&mut layout, cell_width);

        let positions = glyph_x_positions(&layout);
        assert_eq!(positions, vec![0.5, 0.5]);
    }

    #[test]
    fn test_wrap_ignores_the_sign_of_a_zero_wrap_width_in_the_cache() {
        let runs = [FontRun {
            len: 2,
            font_id: FontId(1),
        }];

        let cold_cache = LineLayoutCache::new(Arc::new(NoopTextSystem::new()), Arc::default());
        let cold = cold_cache.layout_wrapped_line("ab", px(0.), &runs, Some(px(0.)), None);

        let warm_cache = LineLayoutCache::new(Arc::new(NoopTextSystem::new()), Arc::default());
        warm_cache.layout_wrapped_line("ab", px(0.), &runs, Some(-px(0.)), None);
        let warm = warm_cache.layout_wrapped_line("ab", px(0.), &runs, Some(px(0.)), None);

        assert_eq!(warm.wrap_boundaries, cold.wrap_boundaries);
    }

    #[test]
    fn test_wrap_cache_distinguishes_max_lines() {
        let text = "one two three four five six";
        let runs = [FontRun {
            len: text.len(),
            font_id: FontId(1),
        }];
        let cache = LineLayoutCache::new(Arc::new(NoopTextSystem::new()), Arc::default());

        let unclamped = cache.layout_wrapped_line(text, px(14.), &runs, Some(px(50.)), None);
        assert!(unclamped.wrap_boundaries.len() > 1);

        let clamped = cache.layout_wrapped_line(text, px(14.), &runs, Some(px(50.)), Some(1));
        assert!(clamped.wrap_boundaries.is_empty());
    }

    /// A text system that lays every character out 10 pixels wide, in the
    /// order the Unicode Bidirectional Algorithm displays it (each line's
    /// direction from its first strong character), as the platforms do.
    struct BidiTextSystem;

    impl PlatformTextSystem for BidiTextSystem {
        fn add_fonts(&self, _: Vec<std::borrow::Cow<'static, [u8]>>) -> anyhow::Result<()> {
            Ok(())
        }
        fn all_font_names(&self) -> Vec<String> {
            Vec::new()
        }
        fn font_id(&self, _: &crate::Font) -> anyhow::Result<FontId> {
            Ok(FontId(0))
        }
        fn font_metrics(&self, font_id: FontId) -> crate::FontMetrics {
            NoopTextSystem.font_metrics(font_id)
        }
        fn typographic_bounds(
            &self,
            font_id: FontId,
            glyph_id: GlyphId,
        ) -> anyhow::Result<crate::Bounds<f32>> {
            NoopTextSystem.typographic_bounds(font_id, glyph_id)
        }
        fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> anyhow::Result<Size<f32>> {
            NoopTextSystem.advance(font_id, glyph_id)
        }
        fn glyph_for_char(&self, _: FontId, _: char) -> Option<GlyphId> {
            Some(GlyphId(1))
        }
        fn glyph_raster_bounds(
            &self,
            params: &crate::RenderGlyphParams,
        ) -> anyhow::Result<crate::Bounds<crate::DevicePixels>> {
            NoopTextSystem.glyph_raster_bounds(params)
        }
        fn rasterize_glyph(
            &self,
            params: &crate::RenderGlyphParams,
            raster_bounds: crate::Bounds<crate::DevicePixels>,
        ) -> anyhow::Result<(Size<crate::DevicePixels>, Vec<u8>)> {
            NoopTextSystem.rasterize_glyph(params, raster_bounds)
        }
        fn recommended_rendering_mode(
            &self,
            font_id: FontId,
            font_size: Pixels,
        ) -> crate::TextRenderingMode {
            NoopTextSystem.recommended_rendering_mode(font_id, font_size)
        }
        fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
            let bidi = unicode_bidi::BidiInfo::new(text, None);
            let mut glyphs = Vec::new();
            if let Some(paragraph) = bidi.paragraphs.first() {
                let line = paragraph.range.clone();
                let (levels, visual_runs) = bidi.visual_runs(paragraph, line);
                for run in visual_runs {
                    let mut indices: Vec<usize> = text[run.clone()]
                        .char_indices()
                        .map(|(i, _)| run.start + i)
                        .collect();
                    if levels[run.start].is_rtl() {
                        indices.reverse();
                    }
                    glyphs.extend(indices);
                }
            }
            let font_id = runs.first().map_or(FontId(0), |run| run.font_id);
            LineLayout {
                font_size,
                width: px(10. * glyphs.len() as f32),
                ascent: px(12.),
                descent: px(4.),
                runs: vec![ShapedRun {
                    font_id,
                    glyphs: glyphs
                        .into_iter()
                        .enumerate()
                        .map(|(k, index)| glyph_at(10. * k as f32, index))
                        .collect(),
                }],
                len: text.len(),
            }
        }
    }

    fn bidi_cache() -> LineLayoutCache {
        LineLayoutCache::new(Arc::new(BidiTextSystem), Arc::new(AtomicUsize::new(0)))
    }

    fn rows(layout: &WrappedLineLayout) -> Vec<Vec<usize>> {
        let glyphs: Vec<usize> = layout.unwrapped_layout.glyphs().map(|g| g.index).collect();
        let mut starts: Vec<usize> = layout
            .wrap_boundaries
            .iter()
            .map(|b| layout.flat_glyph_index(*b))
            .collect();
        starts.insert(0, 0);
        starts.push(glyphs.len());
        starts
            .windows(2)
            .map(|w| glyphs[w[0]..w[1]].to_vec())
            .collect()
    }

    fn one_run(text: &str) -> [FontRun; 1] {
        [FontRun {
            len: text.len(),
            font_id: FontId(0),
        }]
    }

    #[test]
    fn wrapping_many_runs_doesnt_start_over_for_each_row() {
        const WORDS: usize = 200;
        let word = "אבג ";
        let text = word.repeat(WORDS);
        let runs: Vec<FontRun> = (0..WORDS)
            .map(|k| FontRun {
                len: word.len(),
                font_id: FontId(k % 2),
            })
            .collect();
        super::super::line::RUN_STEPS.set(0);
        let layout = bidi_cache().layout_wrapped_line(&text, px(16.), &runs, Some(px(45.)), None);
        assert_eq!(layout.wrap_boundaries.len(), WORDS - 1);
        let steps = super::super::line::RUN_STEPS.get();
        assert!(steps < 4 * WORDS, "{steps} steps");
    }

    #[test]
    fn right_to_left_paragraphs_wrap_in_reading_order() {
        // Three Hebrew words of three letters (two bytes each).
        let text = "אבג דהו זחט";
        let layout =
            bidi_cache().layout_wrapped_line(text, px(16.), &one_run(text), Some(px(45.)), None);
        // The first row holds the first word, read from the right: its
        // space (which ends the row) on the left.
        assert_eq!(
            rows(&layout),
            vec![vec![6, 4, 2, 0], vec![13, 11, 9, 7], vec![18, 16, 14]]
        );
        assert_eq!(
            layout.bidi_rows.as_ref().unwrap().starts.as_slice(),
            &[7, 14]
        );
        assert!(layout.bidi_rows.as_ref().unwrap().rtl);
        assert_eq!(layout.unwrapped_layout.width, px(110.));
    }

    #[test]
    fn left_to_right_paragraphs_keep_right_to_left_words_whole() {
        let text = "ab אבג cd ef";
        let layout =
            bidi_cache().layout_wrapped_line(text, px(16.), &one_run(text), Some(px(75.)), None);
        assert!(!layout.bidi_rows.as_ref().unwrap().rtl);
        // "ab אבג " then "cd ef": the Hebrew word reversed in place.
        assert_eq!(
            rows(&layout),
            vec![vec![0, 1, 2, 7, 5, 3, 9], vec![10, 11, 12, 13, 14]]
        );
    }

    #[test]
    fn a_right_to_left_line_that_fits_is_left_as_laid_out() {
        let text = "אבג דהו";
        let layout =
            bidi_cache().layout_wrapped_line(text, px(16.), &one_run(text), Some(px(500.)), None);
        assert!(layout.bidi_rows.is_none());
        assert!(layout.wrap_boundaries.is_empty());
    }

    #[test]
    fn right_to_left_wrapping_honors_line_clamps() {
        let text = "אבג דהו זחט";
        let layout =
            bidi_cache().layout_wrapped_line(text, px(16.), &one_run(text), Some(px(45.)), Some(2));
        assert_eq!(layout.wrap_boundaries.len(), 1);
        assert_eq!(rows(&layout)[1], vec![18, 16, 14, 13, 11, 9, 7]);
    }

    #[test]
    fn rows_say_where_they_start_in_the_text() {
        let text = "אבג דהו זחט";
        let layout =
            bidi_cache().layout_wrapped_line(text, px(16.), &one_run(text), Some(px(45.)), None);
        let rows = layout.rows();
        assert_eq!(
            rows.iter().map(|r| r.text.clone()).collect::<Vec<_>>(),
            vec![0..7, 7..14, 14..20]
        );
        assert_eq!((rows[1].start_x, rows[1].end_x), (px(40.), px(80.)));
        let latin = bidi_cache().layout_wrapped_line(
            "ab cd",
            px(16.),
            &one_run("ab cd"),
            Some(px(35.)),
            None,
        );
        assert_eq!(
            latin
                .rows()
                .iter()
                .map(|r| r.text.clone())
                .collect::<Vec<_>>(),
            vec![0..3, 3..5]
        );
    }

    #[test]
    fn carets_in_right_to_left_rows() {
        let text = "אבג דהו זחט";
        let layout =
            bidi_cache().layout_wrapped_line(text, px(16.), &one_run(text), Some(px(45.)), None);
        let line_height = px(20.);
        // The text's start is at the first row's right edge, each letter's
        // caret before it on its right.
        assert_eq!(
            layout.position_for_index(0, line_height),
            Some(point(px(40.), px(0.)))
        );
        assert_eq!(
            layout.position_for_index(2, line_height),
            Some(point(px(30.), px(0.)))
        );
        // A row's end (its space's far side) is its left edge.
        assert_eq!(
            layout.position_for_index(7, line_height),
            Some(point(px(0.), px(0.)))
        );
        assert_eq!(
            layout.position_for_index(9, line_height),
            Some(point(px(30.), px(20.)))
        );
        // The text's end, on the last row's left.
        assert_eq!(
            layout.position_for_index(text.len(), line_height),
            Some(point(px(0.), px(40.)))
        );

        // Clicking a letter's right half puts the caret before it.
        assert_eq!(
            layout.closest_index_for_position(point(px(38.), px(5.)), line_height),
            Ok(0)
        );
        assert_eq!(
            layout.closest_index_for_position(point(px(32.), px(5.)), line_height),
            Ok(2)
        );
        assert_eq!(
            layout.index_for_position(point(px(25.), px(25.)), line_height),
            Ok(9)
        );
        // Past a right-to-left row's right edge is its start; left of it, its end.
        assert_eq!(
            layout.index_for_position(point(px(60.), px(25.)), line_height),
            Err(7)
        );
        assert_eq!(
            layout.index_for_position(point(px(-5.), px(25.)), line_height),
            Err(14)
        );
    }

    #[test]
    fn aligned_positions_follow_the_painted_rows() {
        let text = "אבג דהו זחט";
        let layout =
            bidi_cache().layout_wrapped_line(text, px(16.), &one_run(text), Some(px(45.)), None);
        let line_height = px(20.);
        // Right aligned in 100 pixels, the last row (30 wide) starts at 70:
        // its second letter's caret, on that letter's right, at 90.
        assert_eq!(
            layout.aligned_position_for_index(16, line_height, TextAlign::Right, px(100.)),
            Some(point(px(90.), px(40.)))
        );
        assert_eq!(
            layout.aligned_index_for_position(
                point(px(95.), px(45.)),
                line_height,
                TextAlign::Right,
                px(100.)
            ),
            Ok(14)
        );
    }

    #[test]
    fn the_carets_of_a_line_are_made_once() {
        let line = |indices: &[usize]| {
            make_layout(
                indices
                    .iter()
                    .enumerate()
                    .map(|(column, &index)| ShapedGlyph {
                        id: GlyphId(0),
                        position: point(px(column as f32 * 10.), px(0.)),
                        index,
                        is_emoji: false,
                    })
                    .collect(),
            )
        };
        let mut layout = line(&[2, 1, 0]);
        layout.len = 3;
        layout.width = px(30.);
        assert!(!layout.is_in_logical_order());
        let carets = layout.carets();
        assert!(Arc::ptr_eq(&carets, &layout.carets()));
        assert_eq!(layout.x_for_index(0), px(30.));
        // A line changed since is measured as it is now.
        for position in layout.runs[0].glyphs.positions_mut() {
            position.x += px(5.);
        }
        assert!(!Arc::ptr_eq(&carets, &layout.carets()));
        // Its leading edge, on the right.
        assert_eq!(layout.x_for_index(2), px(15.));
    }

    #[test]
    fn unwrapped_right_to_left_carets() {
        let text = "אבג";
        let layout = BidiTextSystem.layout_line(text, px(16.), &one_run(text));
        assert_eq!(layout.x_for_index(0), px(30.));
        assert_eq!(layout.x_for_index(2), px(20.));
        assert_eq!(layout.x_for_index(text.len()), px(0.));
        assert_eq!(layout.closest_index_for_x(px(29.)), 0);
        assert_eq!(layout.closest_index_for_x(px(1.)), text.len());
        // Left-to-right text is unchanged.
        let latin = BidiTextSystem.layout_line("abc", px(16.), &one_run("abc"));
        assert_eq!(latin.x_for_index(1), px(10.));
        assert_eq!(latin.closest_index_for_x(px(14.)), 1);
    }

    #[test]
    fn bidi_controls_take_no_space() {
        let cache = LineLayoutCache::new(
            Arc::new(NoopTextSystem::new()),
            Arc::new(AtomicUsize::new(0)),
        );
        let text = "a\u{2068}b\u{2069}c";
        let isolated = cache.layout_line(text, px(16.), &one_run(text), None);
        let plain = cache.layout_line("abc", px(16.), &one_run("abc"), None);
        let close = |a: Pixels, b: Pixels| (a - b).abs() < px(0.01);
        assert!(close(isolated.width, plain.width));
        let indices: Vec<usize> = isolated.glyphs().map(|g| g.index).collect();
        assert_eq!(indices, vec![0, 4, 8]);
        let xs = isolated.glyphs().map(|g| g.position.x);
        let plain_xs = plain.glyphs().map(|g| g.position.x);
        assert!(xs.zip(plain_xs).all(|(a, b)| close(a, b)));
    }

    #[test]
    fn removing_a_zero_width_glyph_moves_nothing() {
        let mut layout = make_layout(vec![glyph_at(0., 0), glyph_at(10., 1), glyph_at(10., 4)]);
        layout.width = px(20.);
        remove_glyphs(&mut layout, |index| index == 1);
        assert_eq!(glyph_x_positions(&layout), vec![0., 10.]);
        assert_eq!(layout.width, px(20.));
    }

    #[test]
    fn right_to_left_glyphs_are_put_left_to_right() {
        let mut layout = make_layout(vec![glyph_at(20., 0), glyph_at(10., 2), glyph_at(0., 4)]);
        sort_glyphs_left_to_right(&mut layout);
        assert_eq!(glyph_x_positions(&layout), vec![0., 10., 20.]);
        let indices: Vec<usize> = layout.glyphs().map(|g| g.index).collect();
        assert_eq!(indices, vec![4, 2, 0]);
    }

    #[test]
    fn removing_glyphs_moves_back_what_follows_them() {
        // Boxes drawn for controls at 10 and 30 (10 wide each).
        let mut layout = make_layout(vec![
            glyph_at(0., 0),
            glyph_at(10., 1),
            glyph_at(20., 4),
            glyph_at(30., 5),
            glyph_at(40., 8),
        ]);
        layout.width = px(50.);
        remove_glyphs(&mut layout, |index| index == 1 || index == 5);
        assert_eq!(glyph_x_positions(&layout), vec![0., 10., 20.]);
        assert_eq!(layout.width, px(30.));
    }

    #[test]
    fn removing_many_glyphs_stays_fast() {
        // Hostile text: every other character a control.
        let count = 200_000;
        let glyphs = (0..count).map(|k| glyph_at(k as f32, k)).collect();
        let mut layout = make_layout(glyphs);
        layout.width = px(count as f32);
        let started = std::time::Instant::now();
        remove_glyphs(&mut layout, |index| index % 2 == 1);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(layout.width, px(count as f32 / 2.));
        let xs = glyph_x_positions(&layout);
        assert_eq!(&xs[..3], &[0., 1., 2.]);
    }

    #[test]
    fn detects_right_to_left_text() {
        assert!(!has_right_to_left("plain ascii"));
        assert!(!has_right_to_left("Ünïcödé 日本語"));
        assert!(has_right_to_left("שלום"));
        assert!(has_right_to_left("مرحبا"));
        assert!(has_right_to_left("a\u{202B}b"));
        assert!(is_bidi_control('\u{2068}'));
        assert!(!is_bidi_control('a'));
    }

    #[test]
    fn font_runs_are_clipped() {
        let runs = [
            FontRun {
                len: 3,
                font_id: FontId(1),
            },
            FontRun {
                len: 4,
                font_id: FontId(2),
            },
        ];
        let clipped = clip_font_runs(&runs, 2..5);
        assert_eq!(clipped.len(), 2);
        assert_eq!((clipped[0].len, clipped[0].font_id), (1, FontId(1)));
        assert_eq!((clipped[1].len, clipped[1].font_id), (2, FontId(2)));
    }
}
