//! Picacho patch: a dashed stroke in an SVG, held to the paint budget.
//!
//! A stroke is cut into its dashes, all of them, before anything is cut to the
//! part painted, so small messages could take gigabytes.

use std::any::Any;
use std::collections::HashMap;
use std::sync::Arc;

use anyrender::recording::RenderCommand;
use anyrender::{
    AntiAliasing, BoxShadowKind, Filter, Glyph, GlyphPixelSnap, MaskMode, NormalizedCoord, Paint,
    PaintRef, PaintScene, Pattern, RegisterResourceError, RenderContext, ResourceId, Scene,
};
use kurbo::{Affine, Shape, Stroke, Vec2};
use peniko::{BlendMode, Color, Fill, FontData, ImageBrushRef, StyleRef};

use crate::budget::Budget;

/// The most dashes one stroke is cut into; past that it is drawn solid.
const MOST_PIECES: f64 = 20_000.0;
/// Dashes a unit of the paint budget pays for.
const PIECES_PER_UNIT: usize = 4;

/// `scene`, with strokes dashed only as far as `budget` pays for.
pub(crate) struct Dashes<'a, S> {
    scene: &'a mut S,
    budget: &'a Budget,
    /// Patterns looked through already, by their id: what to paint with.
    patterns: HashMap<u64, Pattern>,
    /// Whether each holds a dashed stroke, in its patterns included: found
    /// once for each.
    holding: HashMap<u64, bool>,
}

impl<'a, S: PaintScene> Dashes<'a, S> {
    pub(crate) fn new(scene: &'a mut S, budget: &'a Budget) -> Self {
        Self {
            scene,
            budget,
            patterns: HashMap::new(),
            holding: HashMap::new(),
        }
    }

    /// Whether `shape` may be stroked dashed as `style` says.
    fn pay(&self, style: &Stroke, shape: &impl Shape) -> bool {
        let cycle: f64 = style.dash_pattern.iter().map(|dash| dash.abs()).sum();
        let pieces = shape.perimeter(1.0) / cycle * style.dash_pattern.len() as f64;
        // A length or a cycle that isn't a number fails here too.
        pieces <= MOST_PIECES && self.budget.take_if_there(pieces as usize / PIECES_PER_UNIT)
    }

    /// A pattern's scene is recorded apart, so its strokes haven't passed
    /// here yet.
    fn pattern(&mut self, pattern: &Pattern) -> Pattern {
        if let Some(known) = self.patterns.get(&pattern.id()) {
            return known.clone();
        }
        let painted = match holds_dashed(pattern, &mut self.holding) {
            false => pattern.clone(),
            true => {
                let mut scene = Scene::new();
                // One that several patterns hold stays one, with one id.
                let mut inner = Dashes {
                    scene: &mut scene,
                    budget: self.budget,
                    patterns: std::mem::take(&mut self.patterns),
                    holding: std::mem::take(&mut self.holding),
                };
                pattern.scene().replay(&mut inner, Affine::IDENTITY);
                self.patterns = inner.patterns;
                self.holding = inner.holding;
                Pattern::new(scene, pattern.tile())
            }
        };
        self.patterns.insert(pattern.id(), painted.clone());
        painted
    }
}

/// Whether anything in `pattern` is stroked dashed, in its patterns included.
fn holds_dashed(pattern: &Pattern, known: &mut HashMap<u64, bool>) -> bool {
    if let Some(&holds) = known.get(&pattern.id()) {
        return holds;
    }
    let holds = pattern.scene().commands.iter().any(|command| {
        let brush = match command {
            RenderCommand::Stroke(stroke) if !stroke.style.dash_pattern.is_empty() => return true,
            RenderCommand::Stroke(stroke) => &stroke.brush,
            RenderCommand::Fill(fill) => &fill.brush,
            _ => return false,
        };
        matches!(brush, Paint::Pattern(inner) if holds_dashed(inner, known))
    });
    known.insert(pattern.id(), holds);
    holds
}

impl<S: PaintScene> RenderContext for Dashes<'_, S> {
    fn try_register_custom_resource(
        &mut self,
        resource: Box<dyn Any>,
    ) -> Result<ResourceId, RegisterResourceError> {
        self.scene.try_register_custom_resource(resource)
    }

    fn unregister_resource(&mut self, resource_id: ResourceId) {
        self.scene.unregister_resource(resource_id);
    }

    fn renderer_specific_context(&self) -> Option<Box<dyn Any>> {
        self.scene.renderer_specific_context()
    }
}

impl<S: PaintScene> PaintScene for Dashes<'_, S> {
    fn reset(&mut self) {
        self.scene.reset();
    }

    fn push_layer(
        &mut self,
        fill: Fill,
        blend: impl Into<BlendMode>,
        alpha: f32,
        transform: Affine,
        clip: &impl Shape,
        filter: Option<Arc<Filter>>,
        backdrop_filter: Option<Arc<Filter>>,
    ) {
        self.scene
            .push_layer(fill, blend, alpha, transform, clip, filter, backdrop_filter);
    }

    fn push_clip_layer(&mut self, fill: Fill, transform: Affine, clip: &impl Shape) {
        self.scene.push_clip_layer(fill, transform, clip);
    }

    fn push_mask_layer(
        &mut self,
        fill: Fill,
        mode: MaskMode,
        transform: Affine,
        clip: &impl Shape,
    ) {
        self.scene.push_mask_layer(fill, mode, transform, clip);
    }

    fn pop_layer(&mut self) {
        self.scene.pop_layer();
    }

    fn stroke<'b>(
        &mut self,
        style: &Stroke,
        transform: Affine,
        brush: impl Into<PaintRef<'b>>,
        brush_transform: Option<Affine>,
        shape: &impl Shape,
        anti_aliasing: AntiAliasing,
    ) {
        let solid;
        let style = if style.dash_pattern.is_empty() || self.pay(style, shape) {
            style
        } else {
            solid = Stroke {
                dash_pattern: Default::default(),
                ..style.clone()
            };
            &solid
        };
        let brush = brush.into();
        match brush {
            Paint::Pattern(pattern) => {
                let pattern = self.pattern(pattern);
                self.scene.stroke(
                    style,
                    transform,
                    PaintRef::Pattern(&pattern),
                    brush_transform,
                    shape,
                    anti_aliasing,
                );
            }
            brush => self.scene.stroke(
                style,
                transform,
                brush,
                brush_transform,
                shape,
                anti_aliasing,
            ),
        }
    }

    fn fill<'b>(
        &mut self,
        style: Fill,
        transform: Affine,
        brush: impl Into<PaintRef<'b>>,
        brush_transform: Option<Affine>,
        shape: &impl Shape,
        anti_aliasing: AntiAliasing,
    ) {
        match brush.into() {
            Paint::Pattern(pattern) => {
                let pattern = self.pattern(pattern);
                self.scene.fill(
                    style,
                    transform,
                    PaintRef::Pattern(&pattern),
                    brush_transform,
                    shape,
                    anti_aliasing,
                );
            }
            brush => self.scene.fill(
                style,
                transform,
                brush,
                brush_transform,
                shape,
                anti_aliasing,
            ),
        }
    }

    fn draw_glyphs<'b, 's: 'b>(
        &'s mut self,
        font: &'b FontData,
        font_size: f32,
        pixel_snap: GlyphPixelSnap,
        normalized_coords: &'b [NormalizedCoord],
        embolden: Vec2,
        style: impl Into<StyleRef<'b>>,
        brush: impl Into<PaintRef<'b>>,
        brush_alpha: f32,
        transform: Affine,
        glyph_transform: Option<Affine>,
        glyphs: impl Iterator<Item = Glyph> + Clone,
        anti_aliasing: AntiAliasing,
    ) {
        self.scene.draw_glyphs(
            font,
            font_size,
            pixel_snap,
            normalized_coords,
            embolden,
            style,
            brush,
            brush_alpha,
            transform,
            glyph_transform,
            glyphs,
            anti_aliasing,
        );
    }

    fn draw_box_shadow(
        &mut self,
        transform: Affine,
        box_shape: &anyrender::NonUniformRoundedRect,
        offset: Vec2,
        spread: f64,
        std_dev: f64,
        color: Color,
        kind: BoxShadowKind,
    ) {
        self.scene
            .draw_box_shadow(transform, box_shape, offset, spread, std_dev, color, kind);
    }

    fn draw_image(&mut self, image: ImageBrushRef, transform: Affine) {
        self.scene.draw_image(image, transform);
    }
}
