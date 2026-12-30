use crate::node::{Node, NodeData};
use color::{AlphaColor, Srgb};
use keyboard_types::Modifiers;
use std::borrow::Cow;
use style::color::AbsoluteColor;

#[cfg(target_os = "macos")]
pub(crate) const ACTION_MOD: Modifiers = Modifiers::META;
#[cfg(not(target_os = "macos"))]
pub(crate) const ACTION_MOD: Modifiers = Modifiers::CONTROL;

pub type Color = AlphaColor<Srgb>;

/// Decode raw font bytes, decompressing WOFF/WOFF2 if the `woff` feature is enabled.
/// Returns the original slice unchanged for TTF/OTF input, and also on decompression
/// failure. With the `woff` feature disabled, all input passes through unchanged.
pub fn decode_font_bytes(bytes: &[u8]) -> Cow<'_, [u8]> {
    if bytes.len() < 4 {
        return Cow::Borrowed(bytes);
    }
    match &bytes[0..4] {
        #[cfg(feature = "woff")]
        b"wOFF" => wuff::decompress_woff1(bytes)
            .map(Cow::Owned)
            .unwrap_or_else(|_| {
                #[cfg(feature = "tracing")]
                tracing::warn!("Failed to decompress woff1 font");
                Cow::Borrowed(bytes)
            }),
        #[cfg(feature = "woff")]
        b"wOF2" => wuff::decompress_woff2(bytes)
            .map(Cow::Owned)
            .unwrap_or_else(|_| {
                #[cfg(feature = "tracing")]
                tracing::warn!("Failed to decompress woff2 font");
                Cow::Borrowed(bytes)
            }),
        _ => Cow::Borrowed(bytes),
    }
}

#[cfg(feature = "svg")]
use std::sync::{Arc, Mutex};

/// Which kind of CSS image layer list (`background-image` or `mask-image`) to
/// flush from style to dedicated storage on the node.
#[derive(Clone, Copy, Debug)]
pub enum ImageLayerKind {
    Background,
    Mask,
}

impl ImageLayerKind {
    pub fn image_type(self, idx: usize) -> ImageType {
        match self {
            Self::Background => ImageType::Background(idx),
            Self::Mask => ImageType::Mask(idx),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImageType {
    Image,
    Background(usize),
    Mask(usize),
}

/// A point
#[derive(Clone, Debug, Copy, Eq, PartialEq)]
pub struct Point<T> {
    /// The x coordinate
    pub x: T,
    /// The y coordinate
    pub y: T,
}

impl Point<f64> {
    pub const ZERO: Self = Point { x: 0.0, y: 0.0 };
}

// Debug print an RcDom
pub fn walk_tree(indent: usize, node: &Node) {
    // Skip all-whitespace text nodes entirely
    if let NodeData::Text(data) = &node.data {
        if data.content.chars().all(|c| c.is_ascii_whitespace()) {
            return;
        }
    }

    print!("{}", " ".repeat(indent));
    let id = node.id;
    match &node.data {
        NodeData::Document(_) => println!("#Document {id}"),

        NodeData::Text(data) => {
            if data.content.chars().all(|c| c.is_ascii_whitespace()) {
                println!("{id} #text: <whitespace>");
            } else {
                let content = data.content.trim();
                if content.len() > 10 {
                    println!(
                        "#text {id}: {}...",
                        content
                            .split_at(content.char_indices().take(10).last().unwrap().0)
                            .0
                            .escape_default()
                    )
                } else {
                    println!("#text {id}: {}", data.content.trim().escape_default())
                }
            }
        }

        NodeData::Comment { .. } => println!("<!-- COMMENT {id} -->"),

        NodeData::AnonymousBlock(_) => println!("{id} AnonymousBlock"),

        NodeData::Element(data) => {
            print!("<{} {id}", data.name.local);
            for attr in data.attrs.iter() {
                print!(" {}=\"{}\"", attr.name.local, attr.value);
            }
            if !node.children.is_empty() {
                println!(">");
            } else {
                println!("/>");
            }
        } // NodeData::Doctype {
          //     ref name,
          //     ref public_id,
          //     ref system_id,
          // } => println!("<!DOCTYPE {} \"{}\" \"{}\">", name, public_id, system_id),
          // NodeData::ProcessingInstruction { .. } => unreachable!(),
    }

    if !node.children.is_empty() {
        for child_id in node.children.iter() {
            walk_tree(indent + 2, node.with(*child_id));
        }

        if let NodeData::Element(data) = &node.data {
            println!("{}</{}>", " ".repeat(indent), data.name.local);
        }
    }
}

/// Parse an SVG from its serialized `source`.
///
/// Pass `images` (the document URL and image cache) for an inline `<svg>` or
/// the root of an SVG document. The mutator loads the hrefs of its `<image>`
/// and `<feImage>` elements like `<img src>`, so usvg resolves them from the
/// image cache. Images still loading are left out until they arrive and
/// reconstruct the `<svg>`.
///
/// Pass `None` for SVG images (`<img src="x.svg">`, CSS images), which don't
/// load external resources, as browsers render them in "secure animated mode".
///
/// Either way usvg never reads a local file.
///
/// Picacho patch: nor does an SVG inside (a `data:` URL) inflate gzip, which
/// usvg does to its end.
///
/// Text uses the fonts of `font_ctx`, the document's font context.
#[cfg(feature = "svg")]
pub(crate) fn parse_svg(
    source: &[u8],
    font_ctx: &Mutex<parley::FontContext>,
    images: Option<(
        &crate::url::DocumentUrl,
        &std::collections::HashMap<String, crate::node::ImageData>,
    )>,
) -> Result<crate::node::SvgImageData, usvg::Error> {
    // Picacho patch: every picture an SVG holds (its own and those of SVGs
    // inside it, which usvg reads with the same resolvers) is paid for from
    // one budget of pixels, so that many pictures each within the limit
    // can't add up to gigabytes once decoded.
    let budget = Arc::new(std::sync::atomic::AtomicU64::new(SVG_MAX_TOTAL_PIXELS));
    let data_budget = Arc::clone(&budget);
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            resolve_data: Box::new(move |mime, data, options, resolvers| {
                if data.starts_with(&[0x1f, 0x8b]) || data.len() > SVG_MAX_DATA_BYTES {
                    return None;
                }
                let raster = match mime {
                    "image/jpg" | "image/jpeg" | "image/png" | "image/gif" | "image/webp" => true,
                    "text/plain" => matches!(
                        imagesize::image_type(&data),
                        Ok(imagesize::ImageType::Gif
                            | imagesize::ImageType::Jpeg
                            | imagesize::ImageType::Png
                            | imagesize::ImageType::Webp)
                    ),
                    _ => false,
                };
                if raster {
                    // A picture whose size can't be read isn't decoded.
                    let size = imagesize::blob_size(&data).ok()?;
                    let pixels = (size.width as u64).saturating_mul(size.height as u64);
                    if !take_pixels(&data_budget, pixels) {
                        return None;
                    }
                }
                (usvg::ImageHrefResolver::default_data_resolver())(mime, data, options, resolvers)
            }),
            resolve_string: Box::new(move |href, _, _| {
                let (base_url, image_cache) = images?;
                let image = image_cache.get(base_url.resolve_relative(href)?.as_str())?;
                if let crate::node::ImageData::Raster(raster) = image {
                    let pixels = u64::from(raster.width) * u64::from(raster.height);
                    if !take_pixels(&budget, pixels) {
                        return None;
                    }
                }
                svg_image_kind(image)
            }),
        },
        font: &crate::text::svg_fonts::SvgFontResolver::new(font_ctx),
    };
    crate::node::SvgImageData::from_data(source, &usvg::Options::default(), &resolvers)
}

/// Picacho patch: the most pixels one picture inside an SVG may have.
#[cfg(feature = "svg")]
const SVG_MAX_IMAGE_PIXELS: u64 = 40_000_000;
/// Picacho patch: the most pixels all the pictures inside one SVG may have
/// together.
#[cfg(feature = "svg")]
const SVG_MAX_TOTAL_PIXELS: u64 = 160_000_000;
/// Picacho patch: the largest `data:` picture (decoded) handed to usvg.
#[cfg(feature = "svg")]
const SVG_MAX_DATA_BYTES: usize = 8 * 1024 * 1024;

/// Takes `pixels` from `budget`: `false` (and nothing taken) if the picture
/// is over `SVG_MAX_IMAGE_PIXELS` or the budget hasn't that many left.
#[cfg(feature = "svg")]
fn take_pixels(budget: &std::sync::atomic::AtomicU64, pixels: u64) -> bool {
    use std::sync::atomic::Ordering;
    if pixels > SVG_MAX_IMAGE_PIXELS {
        return false;
    }
    // A compare-and-swap loop rather than the deprecated `fetch_update`.
    let mut left = budget.load(Ordering::Relaxed);
    loop {
        let Some(rest) = left.checked_sub(pixels) else {
            return false;
        };
        match budget.compare_exchange_weak(left, rest, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return true,
            Err(now) => left = now,
        }
    }
}

/// A loaded image as an image usvg can render
#[cfg(feature = "svg")]
fn svg_image_kind(image: &crate::node::ImageData) -> Option<usvg::ImageKind> {
    use crate::node::ImageData;
    match image {
        // TODO: hand usvg the decoded pixels instead of re-encoding them once
        // usvg supports that: https://github.com/linebender/resvg/issues/1096
        ImageData::Raster(raster) => {
            encode_png(raster).map(|png| usvg::ImageKind::PNG(Arc::new(png)))
        }
        ImageData::Svg(svg) => Some(usvg::ImageKind::SVG((*svg.tree).clone())),
        ImageData::None => None,
    }
}

#[cfg(feature = "svg")]
fn encode_png(image: &crate::node::RasterImageData) -> Option<Vec<u8>> {
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, image.pixels.0, image.pixels.1);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fastest);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(image.data.data()).ok()?;
    writer.finish().ok()?;
    Some(png)
}

pub trait ToColorColor {
    /// Converts a color into the `AlphaColor<Srgb>` type from the `color` crate
    fn as_color_color(&self) -> Color;
}
impl ToColorColor for AbsoluteColor {
    fn as_color_color(&self) -> Color {
        Color::new(
            *self
                .to_color_space(style::color::ColorSpace::Srgb)
                .raw_components(),
        )
    }
}

#[cfg(all(test, feature = "svg"))]
mod svg_tests {
    use super::parse_svg;

    /// A PNG header claiming `width` × `height` (what imagesize reads).
    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&width.to_be_bytes());
        png.extend_from_slice(&height.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        png
    }

    fn data_url(bytes: &[u8]) -> String {
        const B64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::from("data:image/png;base64,");
        for chunk in bytes.chunks(3) {
            let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
            for i in 0..4 {
                if i <= chunk.len() {
                    out.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    fn images_in(tree: &usvg::Group) -> usize {
        tree.children()
            .iter()
            .map(|node| match node {
                usvg::Node::Image(_) => 1,
                usvg::Node::Group(group) => images_in(group),
                _ => 0,
            })
            .sum()
    }

    /// Pictures each within the limit are refused once together they're over
    /// the SVG's budget; one over the limit is refused on its own.
    #[test]
    fn pictures_share_a_budget() {
        let big = data_url(&png_header(6000, 6000));
        let images: String = (0..10)
            .map(|_| format!(r#"<image href="{big}" width="1" height="1"/>"#))
            .collect();
        let src = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2">{images}</svg>"#);
        let svg = parse_svg(src.as_bytes(), &Default::default(), None).unwrap();
        // 36 megapixels each: four fit in 160.
        assert_eq!(images_in(svg.tree.root()), 4);
        let huge = data_url(&png_header(10000, 10000));
        let src = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><image href="{huge}" width="1" height="1"/></svg>"#
        );
        let svg = parse_svg(src.as_bytes(), &Default::default(), None).unwrap();
        assert_eq!(images_in(svg.tree.root()), 0);
    }

    /// An `<image>` naming a file loads nothing: usvg's default would read it.
    #[test]
    fn images_naming_files_are_not_read() {
        let path = std::env::temp_dir().join(format!("blitz-svg-{}.png", std::process::id()));
        // A 1×1 PNG.
        const PNG: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
            0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
            0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
            0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
            0x42, 0x60, 0x82,
        ];
        std::fs::write(&path, PNG).unwrap();
        let src = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><image href="{}" width="2" height="2"/></svg>"#,
            path.display()
        );
        let svg = parse_svg(src.as_bytes(), &Default::default(), None).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(!svg.tree.root().has_children(), "the file was read");
    }

    #[test]
    fn svg_without_xmlns_parses() {
        let src = br#"<svg viewBox="0 0 24 24"><path d="M0 0h24v24H0z"/></svg>"#;
        let svg = parse_svg(src, &Default::default(), None).unwrap();
        assert!(!svg.tree.root().children().is_empty());
    }

    #[test]
    fn missing_height_is_computed_from_width_and_viewbox_ratio() {
        let src = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="200"><rect width="100%" height="100%" fill="green"/></svg>"#;
        let svg = parse_svg(src, &Default::default(), None).unwrap();
        assert_eq!(svg.intrinsic_width(), Some(200.0));
        assert_eq!(svg.intrinsic_height(), None);
        assert_eq!(svg.viewbox_aspect_ratio(), Some(1.0));
        assert_eq!(svg.tree.size().width(), 200.0);
        assert_eq!(svg.intrinsic_size(), (200.0, 200.0));
    }

    #[test]
    fn viewbox_only_has_no_intrinsic_dimensions() {
        let src = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 485 58"></svg>"#;
        let svg = parse_svg(src, &Default::default(), None).unwrap();
        assert_eq!(svg.intrinsic_width(), None);
        assert_eq!(svg.intrinsic_height(), None);
        // The aspect ratio is still available from the viewBox.
        assert!((svg.aspect_ratio() - (485.0 / 58.0)).abs() < 1e-3);
    }

    #[test]
    fn absolute_dimensions_are_intrinsic() {
        let src = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="16" viewBox="0 0 48 32"></svg>"#;
        let svg = parse_svg(src, &Default::default(), None).unwrap();
        assert_eq!(svg.intrinsic_width(), Some(24.0));
        assert_eq!(svg.intrinsic_height(), Some(16.0));
    }

    #[test]
    fn percentage_dimensions_are_not_intrinsic() {
        let src = br#"<svg xmlns="http://www.w3.org/2000/svg" width="100%" height="50%" viewBox="0 0 200 100"></svg>"#;
        let svg = parse_svg(src, &Default::default(), None).unwrap();
        assert_eq!(svg.intrinsic_width(), None);
        assert_eq!(svg.intrinsic_height(), None);
    }

    #[test]
    fn unit_lengths_are_intrinsic() {
        let src = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24px" height="1.5em" viewBox="0 0 48 32"></svg>"#;
        let svg = parse_svg(src, &Default::default(), None).unwrap();
        assert!(svg.intrinsic_width().is_some());
        assert!(svg.intrinsic_height().is_some());
    }

    #[test]
    fn non_numeric_dimensions_are_not_intrinsic() {
        let src = br#"<svg xmlns="http://www.w3.org/2000/svg" width="auto" height="foo" viewBox="0 0 200 100"></svg>"#;
        let svg = parse_svg(src, &Default::default(), None).unwrap();
        assert_eq!(svg.intrinsic_width(), None);
        assert_eq!(svg.intrinsic_height(), None);
    }
}

/// Creates an markup5ever::QualName.
/// Given a local name and an optional namespace
#[macro_export]
macro_rules! qual_name {
    ($local:tt $(, $ns:ident)?) => {
        $crate::QualName {
            prefix: None,
            ns: $crate::ns!($($ns)?),
            local: $crate::local_name!($local),
        }
    };
}

/// Creates an [`ExpandedName`](crate::ExpandedName) for use in expressions or patterns.
///
/// Use `nsname!(html:"img")` or `nsname!(svg:"a")` to specify a namespace,
/// and `nsname!("src")` for the empty namespace.
#[macro_export]
macro_rules! nsname {
    ($ns:ident : $local:tt) => {
        $crate::ExpandedName {
            ns: &$crate::ns!($ns),
            local: &$crate::local_name!($local),
        }
    };
    ($local:tt) => {
        $crate::ExpandedName {
            ns: &$crate::ns!(),
            local: &$crate::local_name!($local),
        }
    };
}

/// Whether the referenced local name is one of the listed names.
#[macro_export]
macro_rules! matches_tag {
    ($tag:expr, $($name:tt)|+) => {
        ::core::matches!(*$tag, $($crate::local_name!($name))|+)
    };
}
