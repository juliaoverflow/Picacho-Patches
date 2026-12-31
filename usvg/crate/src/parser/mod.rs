// Copyright 2018 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

mod clippath;
mod converter;
mod filter;
mod image;
mod marker;
mod mask;
mod options;
mod paint_server;
mod raster;
mod shapes;
mod style;
mod svgtree;
mod switch;
mod units;
mod use_node;

#[cfg(feature = "text")]
mod text;
#[cfg(feature = "text")]
pub(crate) use converter::Cache;
#[cfg(feature = "text")]
pub(crate) use paint_server::group_weight;
#[cfg(feature = "text")]
pub(crate) use shapes::measuring;
pub use image::{ImageHrefDataResolverFn, ImageHrefResolver, ImageHrefStringResolverFn};
pub use options::{DEFAULT_MAX_DEPTH, Options, Resolvers};
#[cfg(feature = "writer")]
pub(crate) use svgtree::{AId, EId};

/// List of all errors.
#[derive(Debug)]
pub enum Error {
    /// Only UTF-8 content are supported.
    NotAnUtf8Str,

    /// `svgz` feature is required to parse SVGZ data.
    SvgzFeatureNotEnabled,

    /// Compressed SVG must use the GZip algorithm.
    MalformedGZip,

    /// We do not allow SVG with more than 1_000_000 elements for security reasons.
    ElementsLimitReached,

    /// SVG doesn't have a valid size.
    ///
    /// Occurs when width and/or height are <= 0.
    ///
    /// Also occurs if width, height and viewBox are not set.
    InvalidSize,

    /// Failed to parse an SVG data.
    ParsingFailed(roxmltree::Error),

    /// Reading it takes more than the entered [`Budget`](crate::budget::Budget) allows.
    BudgetExceeded,
}

impl From<roxmltree::Error> for Error {
    fn from(e: roxmltree::Error) -> Self {
        Error::ParsingFailed(e)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match *self {
            Error::NotAnUtf8Str => {
                write!(f, "provided data has not an UTF-8 encoding")
            }
            Self::SvgzFeatureNotEnabled => {
                write!(f, "enable svgz cargo feature to decode SVGZ data")
            }
            Error::MalformedGZip => {
                write!(f, "provided data has a malformed GZip content")
            }
            Error::ElementsLimitReached => {
                write!(f, "the maximum number of SVG elements has been reached")
            }
            Error::InvalidSize => {
                write!(f, "SVG has an invalid size")
            }
            Error::ParsingFailed(ref e) => {
                write!(f, "SVG data parsing failed cause {}", e)
            }
            Error::BudgetExceeded => {
                write!(f, "reading the SVG takes too much work")
            }
        }
    }
}

impl std::error::Error for Error {}

pub(crate) trait OptionLog {
    fn log_none<F: FnOnce()>(self, f: F) -> Self;
}

impl<T> OptionLog for Option<T> {
    #[inline]
    fn log_none<F: FnOnce()>(self, f: F) -> Self {
        self.or_else(|| {
            f();
            None
        })
    }
}

impl crate::Tree {
    /// Parses `Tree` from an SVG data.
    ///
    /// Can contain an SVG string or a gzip compressed data.
    pub fn from_data(data: &[u8], opt: &Options, resolvers: &Resolvers) -> Result<Self, Error> {
        if data.starts_with(&[0x1f, 0x8b]) {
            #[cfg(feature = "svgz")]
            {
                let data = decompress_svgz(data)?;
                let text = std::str::from_utf8(&data).map_err(|_| Error::NotAnUtf8Str)?;
                Self::from_str(text, opt, resolvers)
            }

            #[cfg(not(feature = "svgz"))]
            Err(Error::SvgzFeatureNotEnabled)
        } else {
            let text = std::str::from_utf8(data).map_err(|_| Error::NotAnUtf8Str)?;
            Self::from_str(text, opt, resolvers)
        }
    }

    /// Similar to the `from_data` method, except that it ignores all `image` elements linking to
    /// external files, as required by the SVG specification when SVG files are loaded
    /// for `<image href="..." />` tags.
    pub fn from_data_nested(
        data: &[u8],
        opt: &Options,
        resolvers: &Resolvers,
    ) -> Result<Self, Error> {
        let nested_opt = Options {
            resources_dir: None,
            dpi: opt.dpi,
            font_size: opt.font_size,
            languages: opt.languages.clone(),
            shape_rendering: opt.shape_rendering,
            text_rendering: opt.text_rendering,
            image_rendering: opt.image_rendering,
            default_size: opt.default_size,
            max_depth: opt.max_depth,
            ..Options::default()
        };
        let nested_resolvers = Resolvers {
            image_href: ImageHrefResolver {
                resolve_data: Box::new(|a, b, c, d| {
                    (resolvers.image_href.resolve_data)(a, b, c, d)
                }),
                // External images should be ignored.
                resolve_string: Box::new(|_, _, _| None),
            },
            #[cfg(feature = "text")]
            font: resolvers.font,
        };

        Self::from_data(data, &nested_opt, &nested_resolvers)
    }

    /// Parses `Tree` from an SVG string.
    pub fn from_str(text: &str, opt: &Options, resolvers: &Resolvers) -> Result<Self, Error> {
        let xml_opt = roxmltree::ParsingOptions {
            allow_dtd: true,
            ..Default::default()
        };

        // Picacho patch: the XML tree takes several times the text.
        if !crate::budget::work(text.len() as u64 / 16) {
            return Err(Error::BudgetExceeded);
        }

        // The XML document is no longer needed once `svgtree` is built, so drop it
        // before the conversion to lower the peak memory usage.
        let doc = {
            let xml = roxmltree::Document::parse_with_options(text, xml_opt)
                .map_err(Error::ParsingFailed)?;
            svgtree::Document::parse_tree(&xml, opt.style_sheet.as_deref(), opt.max_depth)
        };

        Self::from_svgtree(doc, opt, resolvers)
    }

    /// Parses `Tree` from `roxmltree::Document`.
    pub fn from_xmltree(
        doc: &roxmltree::Document,
        opt: &Options,
        resolvers: &Resolvers,
    ) -> Result<Self, Error> {
        let doc = svgtree::Document::parse_tree(doc, opt.style_sheet.as_deref(), opt.max_depth);
        Self::from_svgtree(doc, opt, resolvers)
    }

    // A spent budget leaves the document and the tree cut short, whatever else
    // they then seem to lack: neither is converted or returned.
    fn from_svgtree(
        doc: Result<svgtree::Document, roxmltree::Error>,
        opt: &Options,
        resolvers: &Resolvers,
    ) -> Result<Self, Error> {
        if crate::budget::exceeded() {
            return Err(Error::BudgetExceeded);
        }
        let tree = self::converter::convert_doc(&doc?, opt, resolvers);
        if crate::budget::exceeded() {
            return Err(Error::BudgetExceeded);
        }
        tree
    }
}

/// The most an SVGZ may inflate to under a budget.
#[cfg(feature = "svgz")]
const MOST_INFLATED: u64 = 32 << 20;

/// Decompresses an SVGZ file.
#[cfg(feature = "svgz")]
pub fn decompress_svgz(data: &[u8]) -> Result<Vec<u8>, Error> {
    use std::io::Read;

    // A few bytes can stand for any amount of text.
    let most = if crate::budget::active() {
        MOST_INFLATED
    } else {
        u64::MAX - 1
    };
    let mut decoder = flate2::read::GzDecoder::new(data).take(most + 1);
    let mut decoded = Vec::with_capacity(data.len() * 2);
    decoder
        .read_to_end(&mut decoded)
        .map_err(|_| Error::MalformedGZip)?;
    if decoded.len() as u64 > most {
        crate::budget::exceed();
        return Err(Error::BudgetExceeded);
    }
    Ok(decoded)
}

#[inline]
pub(crate) fn f32_bound(min: f32, val: f32, max: f32) -> f32 {
    debug_assert!(min.is_finite());
    debug_assert!(max.is_finite());

    if val > max {
        max
    } else if val >= min {
        val
    } else {
        // Catches `val < min` as well as a NaN `val`.
        min
    }
}

// Picacho patch.
/// As `NonZeroRect::bbox_transform`, which panics on a result that overflows.
fn bbox_transform(rect: crate::NonZeroRect, bbox: crate::NonZeroRect) -> Option<crate::NonZeroRect> {
    crate::NonZeroRect::from_xywh(
        rect.x() * bbox.width() + bbox.x(),
        rect.y() * bbox.height() + bbox.y(),
        rect.width() * bbox.width(),
        rect.height() * bbox.height(),
    )
}
