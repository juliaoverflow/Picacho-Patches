//! Picacho patch: what drawing an SVG picture again records.
//!
//! Every use of a picture puts its whole tree into the scene again.

use std::collections::HashSet;

use anyrender_svg::usvg;

/// Shapes a unit of the paint budget pays for: each is recorded with its path.
const SHAPES_PER_UNIT: usize = 4;
/// Path segments, gradient stops and dashes that weigh as much as a shape.
const PARTS_PER_SHAPE: usize = 16;
/// Pixels that weigh as much as a shape: an embedded picture is decoded anew
/// each time.
const PIXELS_PER_SHAPE: usize = 64;

/// The units for drawing `tree` once more, or `most` if they come to more.
/// Looks at no more of the tree than that.
pub(crate) fn units(tree: &usvg::Tree, most: usize) -> usize {
    let mut count = Count {
        shapes: 0,
        most: most.saturating_mul(SHAPES_PER_UNIT),
        patterns: HashSet::new(),
    };
    count.group(tree.root());
    (count.shapes / SHAPES_PER_UNIT).min(most)
}

struct Count {
    shapes: usize,
    most: usize,
    /// A pattern is made once for a drawing.
    patterns: HashSet<*const usvg::Pattern>,
}

impl Count {
    fn add(&mut self, shapes: usize) {
        self.shapes = self.shapes.saturating_add(shapes);
    }

    fn group(&mut self, group: &usvg::Group) {
        for node in group.children() {
            if self.shapes > self.most {
                return;
            }
            self.add(1);
            match node {
                usvg::Node::Group(group) => {
                    for filter in group.filters() {
                        self.add(filter.nodes().len());
                    }
                    for mask in std::iter::successors(group.mask(), |mask| mask.mask()) {
                        if self.shapes > self.most {
                            return;
                        }
                        self.add(1);
                        self.group(mask.root());
                    }
                    for clip in std::iter::successors(group.clip_path(), |clip| clip.clip_path()) {
                        if self.shapes > self.most {
                            return;
                        }
                        self.add(1);
                        self.group(clip.root());
                    }
                    self.group(group);
                }
                usvg::Node::Path(path) => self.path(path),
                usvg::Node::Image(image) => match image.kind() {
                    usvg::ImageKind::SVG(tree) => self.group(tree.root()),
                    _ => {
                        let size = image.size();
                        let pixels = size.width() as usize * size.height() as usize;
                        self.add(pixels / PIXELS_PER_SHAPE);
                    }
                },
                usvg::Node::Text(text) => self.group(text.flattened()),
            }
        }
    }

    fn path(&mut self, path: &usvg::Path) {
        self.add(path.data().len() / PARTS_PER_SHAPE);
        if let Some(stroke) = path.stroke() {
            let dashes = stroke.dasharray().map_or(0, <[f32]>::len);
            self.add(dashes / PARTS_PER_SHAPE);
        }
        let paints = [
            path.fill().map(usvg::Fill::paint),
            path.stroke().map(usvg::Stroke::paint),
        ];
        for paint in paints.into_iter().flatten() {
            match paint {
                usvg::Paint::Color(_) => {}
                usvg::Paint::LinearGradient(gradient) => {
                    self.add(gradient.stops().len() / PARTS_PER_SHAPE);
                }
                usvg::Paint::RadialGradient(gradient) => {
                    self.add(gradient.stops().len() / PARTS_PER_SHAPE);
                }
                usvg::Paint::Pattern(pattern) => {
                    if self.patterns.insert(std::sync::Arc::as_ptr(pattern)) {
                        self.group(pattern.root());
                    }
                }
            }
        }
    }
}
