use blitz_traits::node_id::NodeId;
use selectors::context::QuirksMode;
use std::sync::atomic::Ordering as Ao;
use std::{
    io::Cursor,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, AtomicUsize},
        mpsc::Sender,
    },
};
use style::{
    font_face::{FontFaceSourceFormat, FontFaceSourceFormatKeyword, Source, SourceList},
    media_queries::MediaList,
    servo_arc::Arc as ServoArc,
    shared_lock::SharedRwLock,
    shared_lock::{Locked, SharedRwLockReadGuard},
    stylesheets::{
        CssRule, DocumentStyleSheet, ImportRule, Origin, Stylesheet, StylesheetInDocument,
        StylesheetLoader as ServoStylesheetLoader,
        import_rule::{ImportLayer, ImportSheet, ImportSupportsCondition},
    },
    values::{CssUrl, SourceLocation},
};

use blitz_traits::net::{AbortSignal, Bytes, NetHandler, NetProvider, Request};
use blitz_traits::shell::ShellProvider;

use parley::FontContext;
use url::Url;

use crate::text::FaceDescriptors;
pub use crate::text::FontFaceOverrides;
use crate::{document::DocumentEvent, util::ImageType};

pub(crate) fn stamped_request(url: Url, signal: Option<&AbortSignal>) -> Request {
    let mut req = Request::get(url);
    if let Some(sig) = signal {
        req = req.signal(sig.clone());
    }
    req
}

pub(crate) fn stylesheet_request(mut request: Request) -> Request {
    // Fetch's default Accept value for a request with the "style" destination.
    request
        .headers
        .insert("accept", "text/css,*/*;q=0.1".parse().unwrap());
    request
}

#[derive(Clone, Debug)]
pub enum Resource {
    Image(ImageType, crate::node::RasterImageData),
    #[cfg(feature = "svg")]
    Svg(ImageType, crate::node::SvgImageData),
    Css(DocumentStyleSheet),
    /// Stylesheet loaded for an `@import` rule, to be attached to the rule on the document thread
    ImportedCss(ServoArc<Locked<ImportRule>>, ServoArc<Stylesheet>),
    Font(Bytes, FontFaceOverrides),
    /// HTML fetched for an `<iframe>` element's `src`
    DocumentSrc(String),
    None,
}

pub(crate) struct ResourceHandler<T: Send + Sync + 'static> {
    doc_id: usize,
    request_id: usize,
    request_url: Url,
    node_id: Option<NodeId>,
    tx: Sender<DocumentEvent>,
    shell_provider: Arc<dyn ShellProvider>,
    data: T,
}

impl<T: Send + Sync + 'static> ResourceHandler<T> {
    pub(crate) fn new(
        tx: Sender<DocumentEvent>,
        doc_id: usize,
        node_id: Option<NodeId>,
        request_url: Url,
        shell_provider: Arc<dyn ShellProvider>,
        data: T,
    ) -> Self {
        static REQUEST_ID_COUNTER: AtomicUsize = AtomicUsize::new(0);
        Self {
            request_id: REQUEST_ID_COUNTER.fetch_add(1, Ao::Relaxed),
            doc_id,
            request_url,
            node_id,
            tx,
            shell_provider,
            data,
        }
    }

    pub(crate) fn boxed(
        tx: Sender<DocumentEvent>,
        doc_id: usize,
        node_id: Option<NodeId>,
        request_url: Url,
        shell_provider: Arc<dyn ShellProvider>,
        data: T,
    ) -> Box<dyn NetHandler>
    where
        ResourceHandler<T>: NetHandler,
    {
        Box::new(Self::new(
            tx,
            doc_id,
            node_id,
            request_url,
            shell_provider,
            data,
        )) as _
    }

    pub(crate) fn request_id(&self) -> usize {
        self.request_id
    }

    fn respond(&self, resolved_url: String, result: Result<Resource, String>) {
        let response = ResourceLoadResponse {
            request_id: self.request_id,
            node_id: self.node_id,
            request_url: self.request_url.to_string(),
            resolved_url: Some(resolved_url),
            result,
        };
        let _ = self.tx.send(DocumentEvent::ResourceLoad(response));
        self.shell_provider.request_redraw();
    }
}

#[allow(unused)]
pub struct ResourceLoadResponse {
    pub request_id: usize,
    pub node_id: Option<NodeId>,
    pub request_url: String,
    pub resolved_url: Option<String>,
    pub result: Result<Resource, String>,
}

pub struct StylesheetHandler {
    pub guard: SharedRwLock,
    pub net_provider: Arc<dyn NetProvider>,
    pub abort_signal: Option<AbortSignal>,
}

impl NetHandler for ResourceHandler<StylesheetHandler> {
    fn error(self: Box<Self>, url: String, error: String) {
        self.respond(url, Err(error));
    }

    fn bytes(self: Box<Self>, resolved_url: String, bytes: Bytes) {
        // NOTE(Nico): I don't *think* external stylesheets should have HTML entities escaped
        // let escaped_css = html_escape::decode_html_entities(css);

        let sheet = Stylesheet::from_bytes(
            &bytes,
            self.request_url.clone().into(),
            None,
            None,
            Origin::Author,
            ServoArc::new(self.data.guard.wrap(MediaList::empty())),
            self.data.guard.clone(),
            Some(&StylesheetLoader {
                tx: self.tx.clone(),
                doc_id: self.doc_id,
                net_provider: self.data.net_provider.clone(),
                shell_provider: self.shell_provider.clone(),
                abort_signal: self.data.abort_signal.clone(),
                import_depth: 0,
            }),
            None, // error_reporter
            QuirksMode::NoQuirks,
        );

        self.respond(
            resolved_url,
            Ok(Resource::Css(DocumentStyleSheet(ServoArc::new(sheet)))),
        );
    }
}

/// Maximum depth of nested `@import` rules. Imports nested deeper than this
/// are refused, preventing unbounded recursion (e.g. a stylesheet whose
/// resolved `@import` URL yields another stylesheet importing in turn, with
/// the URL growing geometrically at each level).
const MAX_IMPORT_DEPTH: usize = 16;

#[derive(Clone)]
pub(crate) struct StylesheetLoader {
    pub(crate) tx: Sender<DocumentEvent>,
    pub(crate) doc_id: usize,
    pub(crate) net_provider: Arc<dyn NetProvider>,
    pub(crate) shell_provider: Arc<dyn ShellProvider>,
    pub(crate) abort_signal: Option<AbortSignal>,
    /// Depth of `@import` nesting for the stylesheet this loader is parsing
    /// (0 for a top-level stylesheet)
    pub(crate) import_depth: usize,
}
impl ServoStylesheetLoader for StylesheetLoader {
    fn request_stylesheet(
        &self,
        url: CssUrl,
        location: SourceLocation,
        lock: &SharedRwLock,
        media: ServoArc<Locked<MediaList>>,
        supports: Option<ImportSupportsCondition>,
        layer: ImportLayer,
    ) -> ServoArc<Locked<ImportRule>> {
        // An `@import` whose URL does not parse (`url("http://[::1")`) has
        // nothing to fetch.
        let resolved = url.url().cloned();
        if self.import_depth >= MAX_IMPORT_DEPTH
            || !supports.as_ref().is_none_or(|s| s.enabled)
            || resolved.is_none()
        {
            return ServoArc::new(lock.wrap(ImportRule {
                url,
                stylesheet: ImportSheet::new_refused(),
                supports,
                layer,
                source_location: location,
            }));
        }

        let import = ImportRule {
            url,
            stylesheet: ImportSheet::new_pending(),
            supports,
            layer,
            source_location: location,
        };

        let url = resolved.expect("checked above");
        let import = ServoArc::new(lock.wrap(import));
        self.net_provider.fetch(
            self.doc_id,
            stylesheet_request(stamped_request(
                url.as_ref().clone(),
                self.abort_signal.as_ref(),
            )),
            ResourceHandler::boxed(
                self.tx.clone(),
                self.doc_id,
                None, // node_id
                url.as_ref().clone(),
                self.shell_provider.clone(),
                NestedStylesheetHandler {
                    loader: StylesheetLoader {
                        import_depth: self.import_depth + 1,
                        ..self.clone()
                    },
                    lock: lock.clone(),
                    media,
                    import_rule: import.clone(),
                    net_provider: self.net_provider.clone(),
                },
            ),
        );

        import
    }
}

struct NestedStylesheetHandler {
    loader: StylesheetLoader,
    lock: SharedRwLock,
    media: ServoArc<Locked<MediaList>>,
    import_rule: ServoArc<Locked<ImportRule>>,
    net_provider: Arc<dyn NetProvider>,
}

impl NetHandler for ResourceHandler<NestedStylesheetHandler> {
    fn bytes(self: Box<Self>, resolved_url: String, bytes: Bytes) {
        // NOTE(Nico): I don't *think* external stylesheets should have HTML entities escaped
        // let escaped_css = html_escape::decode_html_entities(css);

        let sheet = ServoArc::new(Stylesheet::from_bytes(
            &bytes,
            self.request_url.clone().into(),
            None,
            None,
            Origin::Author,
            self.data.media.clone(),
            self.data.lock.clone(),
            Some(&self.data.loader),
            None, // error_reporter
            QuirksMode::NoQuirks,
        ));

        // Fetch @font-face fonts
        fetch_font_face(
            self.tx.clone(),
            self.doc_id,
            self.node_id,
            &sheet,
            &self.data.net_provider,
            &self.shell_provider,
            &self.data.lock.read(),
            self.data.loader.abort_signal.as_ref(),
        );

        let import_rule = self.data.import_rule.clone();
        self.respond(resolved_url, Ok(Resource::ImportedCss(import_rule, sheet)))
    }
}

struct FontFaceHandler {
    format: FontFaceSourceFormatKeyword,
    overrides: FontFaceOverrides,
}
impl NetHandler for ResourceHandler<FontFaceHandler> {
    fn bytes(mut self: Box<Self>, resolved_url: String, bytes: Bytes) {
        let result = self.data.parse(bytes);
        self.respond(resolved_url, result)
    }
}
impl FontFaceHandler {
    fn parse(&mut self, bytes: Bytes) -> Result<Resource, String> {
        if self.format == FontFaceSourceFormatKeyword::None && bytes.len() >= 4 {
            self.format = match &bytes.as_ref()[0..4] {
                // WOFF (v1) files begin with 0x774F4646 ('wOFF' in ascii)
                // See: <https://w3c.github.io/woff/woff1/spec/Overview.html#WOFFHeader>
                #[cfg(feature = "woff")]
                b"wOFF" => FontFaceSourceFormatKeyword::Woff,
                // WOFF2 files begin with 0x774F4632 ('wOF2' in ascii)
                // See: <https://w3c.github.io/woff/woff2/#woff20Header>
                #[cfg(feature = "woff")]
                b"wOF2" => FontFaceSourceFormatKeyword::Woff2,
                // Opentype fonts with CFF data begin with 0x4F54544F ('OTTO' in ascii)
                // See: <https://learn.microsoft.com/en-us/typography/opentype/spec/otff#organization-of-an-opentype-font>
                b"OTTO" => FontFaceSourceFormatKeyword::Opentype,
                // Opentype fonts truetype outlines begin with 0x00010000
                // See: <https://learn.microsoft.com/en-us/typography/opentype/spec/otff#organization-of-an-opentype-font>
                &[0x00, 0x01, 0x00, 0x00] => FontFaceSourceFormatKeyword::Truetype,
                // Truetype fonts begin with 0x74727565 ('true' in ascii)
                // See: <https://developer.apple.com/fonts/TrueType-Reference-Manual/RM06/Chap6.html#ScalerTypeNote>
                b"true" => FontFaceSourceFormatKeyword::Truetype,
                _ => FontFaceSourceFormatKeyword::None,
            }
        }

        // Satisfy rustc's mutability linting with woff feature both enabled/disabled
        #[cfg(feature = "woff")]
        let mut bytes = bytes;

        match self.format {
            #[cfg(feature = "woff")]
            FontFaceSourceFormatKeyword::Woff => {
                #[cfg(feature = "tracing")]
                tracing::info!("Decompressing woff1 font");

                // Use wuff crate to decompress font
                let decompressed = wuff::decompress_woff1(&bytes).ok();

                if let Some(decompressed) = decompressed {
                    bytes = Bytes::from(decompressed);
                } else {
                    #[cfg(feature = "tracing")]
                    tracing::warn!("Failed to decompress woff1 font");
                }
            }
            #[cfg(feature = "woff")]
            FontFaceSourceFormatKeyword::Woff2 => {
                #[cfg(feature = "tracing")]
                tracing::info!("Decompressing woff2 font");

                // Use wuff crate to decompress font
                let decompressed = wuff::decompress_woff2(&bytes).ok();

                if let Some(decompressed) = decompressed {
                    bytes = Bytes::from(decompressed);
                } else {
                    #[cfg(feature = "tracing")]
                    tracing::warn!("Failed to decompress woff2 font");
                }
            }
            FontFaceSourceFormatKeyword::None => {
                // Should this be an error?
                return Ok(Resource::None);
            }
            _ => {}
        }

        Ok(Resource::Font(bytes, std::mem::take(&mut self.overrides)))
    }
}

/// Fetch the fonts of all `@font-face` rules in `sheet`
#[allow(clippy::too_many_arguments)]
pub(crate) fn fetch_font_face(
    tx: Sender<DocumentEvent>,
    doc_id: usize,
    node_id: Option<NodeId>,
    sheet: &Stylesheet,
    network_provider: &Arc<dyn NetProvider>,
    shell_provider: &Arc<dyn ShellProvider>,
    read_guard: &SharedRwLockReadGuard,
    abort_signal: Option<&AbortSignal>,
) {
    fetch_font_face_rules(
        sheet.contents(read_guard).rules(read_guard).iter(),
        tx,
        doc_id,
        node_id,
        network_provider,
        shell_provider,
        read_guard,
        abort_signal,
    )
}

/// Fetch the fonts of the `@font-face` rules among `rules`
#[allow(clippy::too_many_arguments)]
pub(crate) fn fetch_font_face_rules<'a>(
    rules: impl Iterator<Item = &'a CssRule>,
    tx: Sender<DocumentEvent>,
    doc_id: usize,
    node_id: Option<NodeId>,
    network_provider: &Arc<dyn NetProvider>,
    shell_provider: &Arc<dyn ShellProvider>,
    read_guard: &SharedRwLockReadGuard,
    abort_signal: Option<&AbortSignal>,
) {
    rules
        .filter_map(|rule| match rule {
            CssRule::FontFace(font_face) => {
                let descriptor = &font_face.read_with(read_guard).descriptors;
                let family = descriptor.font_family.as_ref()?;
                let src = descriptor.src.as_ref()?;
                // Capture the @font-face descriptors so the text backend can
                // register the font under the CSS-declared family name (and
                // weight / style) rather than whatever metadata the TTF reports.
                let overrides = FontFaceOverrides {
                    family_name: Some(family.name.to_string()),
                    descriptors: FaceDescriptors::from_rule(descriptor),
                };
                Some((src, overrides))
            }
            _ => None,
        })
        .for_each(|(source_list, overrides)| {
            if let Some((url, format)) = preferred_font_source(source_list) {
                network_provider.fetch(
                    doc_id,
                    stamped_request(url.clone(), abort_signal),
                    ResourceHandler::boxed(
                        tx.clone(),
                        doc_id,
                        node_id,
                        url,
                        shell_provider.clone(),
                        FontFaceHandler { format, overrides },
                    ),
                );
            }
        })
}

/// The first source in an `@font-face` `src` list that is in a format we
/// support, with its resolved url and format.
fn preferred_font_source(source_list: &SourceList) -> Option<(Url, FontFaceSourceFormatKeyword)> {
    source_list.0.iter().find_map(|source| {
        let url_source = match source {
            Source::Url(url_source) => url_source,
            // TODO: support local fonts in @font-face
            Source::Local(_) => return None,
        };

        // A relative url with no base url to resolve against
        // yields None; skip the source instead of panicking
        let Some(url) = url_source.url.url() else {
            #[cfg(feature = "tracing")]
            tracing::warn!("Skipping @font-face source with unresolvable url");
            return None;
        };

        let format = match &url_source.format_hint {
            Some(FontFaceSourceFormat::Keyword(keyword)) => *keyword,
            Some(FontFaceSourceFormat::String(string)) => font_format_from_string(string),
            None => font_format_from_extension(url),
        };

        let supported = match format {
            FontFaceSourceFormatKeyword::None
            | FontFaceSourceFormatKeyword::Collection
            | FontFaceSourceFormatKeyword::Opentype
            | FontFaceSourceFormatKeyword::Truetype => true,
            FontFaceSourceFormatKeyword::Woff | FontFaceSourceFormatKeyword::Woff2 => {
                cfg!(feature = "woff")
            }
            FontFaceSourceFormatKeyword::EmbeddedOpentype
            | FontFaceSourceFormatKeyword::Svg
            | FontFaceSourceFormatKeyword::Unknown => false,
        };
        if !supported {
            #[cfg(feature = "tracing")]
            tracing::warn!("Skipping unsupported font of type {:?}", format);
            return None;
        }

        Some((url.as_ref().clone(), format))
    })
}

/// Map a `format("...")` string hint to a format. Besides the keywords, this
/// accepts the legacy `-variations` strings and the `ttf`/`otf` extensions.
fn font_format_from_string(format: &str) -> FontFaceSourceFormatKeyword {
    const FORMATS: &[(&str, FontFaceSourceFormatKeyword)] = &[
        ("collection", FontFaceSourceFormatKeyword::Collection),
        (
            "embedded-opentype",
            FontFaceSourceFormatKeyword::EmbeddedOpentype,
        ),
        ("opentype", FontFaceSourceFormatKeyword::Opentype),
        ("opentype-variations", FontFaceSourceFormatKeyword::Opentype),
        ("otf", FontFaceSourceFormatKeyword::Opentype),
        ("svg", FontFaceSourceFormatKeyword::Svg),
        ("truetype", FontFaceSourceFormatKeyword::Truetype),
        ("truetype-variations", FontFaceSourceFormatKeyword::Truetype),
        ("ttf", FontFaceSourceFormatKeyword::Truetype),
        ("woff", FontFaceSourceFormatKeyword::Woff),
        ("woff-variations", FontFaceSourceFormatKeyword::Woff),
        ("woff2", FontFaceSourceFormatKeyword::Woff2),
        ("woff2-variations", FontFaceSourceFormatKeyword::Woff2),
    ];
    FORMATS
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(format))
        .map_or(FontFaceSourceFormatKeyword::Unknown, |(_, format)| *format)
}

/// Guess a font's format from the file extension of its url's path. Urls
/// with no known extension, such as `data:` urls, get
/// `FontFaceSourceFormatKeyword::None` and are sniffed from their bytes once
/// fetched.
fn font_format_from_extension(url: &Url) -> FontFaceSourceFormatKeyword {
    const EXTENSIONS: &[(&str, FontFaceSourceFormatKeyword)] = &[
        ("eot", FontFaceSourceFormatKeyword::EmbeddedOpentype),
        ("otf", FontFaceSourceFormatKeyword::Opentype),
        ("svg", FontFaceSourceFormatKeyword::Svg),
        ("ttc", FontFaceSourceFormatKeyword::Collection),
        ("ttf", FontFaceSourceFormatKeyword::Truetype),
        ("woff", FontFaceSourceFormatKeyword::Woff),
        ("woff2", FontFaceSourceFormatKeyword::Woff2),
    ];
    if url.cannot_be_a_base() {
        return FontFaceSourceFormatKeyword::None;
    }
    let file_name = url.path().rsplit('/').next().unwrap_or_default();
    let Some((_, extension)) = file_name.rsplit_once('.') else {
        return FontFaceSourceFormatKeyword::None;
    };
    EXTENSIONS
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(extension))
        .map_or(FontFaceSourceFormatKeyword::None, |(_, format)| *format)
}

/// Handles HTML fetched for an `<iframe>` element's `src`
pub(crate) struct DocumentSrcHandler;

impl NetHandler for ResourceHandler<DocumentSrcHandler> {
    fn bytes(self: Box<Self>, resolved_url: String, bytes: Bytes) {
        let html = String::from_utf8_lossy(&bytes).into_owned();
        self.respond(resolved_url, Ok(Resource::DocumentSrc(html)));
    }
}

pub struct ImageHandler {
    kind: ImageType,
    /// The document's font context, which SVG text uses
    #[cfg_attr(not(feature = "svg"), allow(dead_code))]
    font_ctx: Arc<Mutex<FontContext>>,
    /// See [`BaseDocument::set_picture_limit`](crate::BaseDocument::set_picture_limit),
    /// read as the picture is decoded.
    limit: Arc<AtomicU32>,
}
impl ImageHandler {
    pub fn new(kind: ImageType, font_ctx: Arc<Mutex<FontContext>>) -> Self {
        Self {
            kind,
            font_ctx,
            limit: Arc::default(),
        }
    }

    pub(crate) fn with_limit(mut self, limit: Arc<AtomicU32>) -> Self {
        self.limit = limit;
        self
    }
}

impl NetHandler for ResourceHandler<ImageHandler> {
    fn error(self: Box<Self>, url: String, error: String) {
        self.respond(url, Err(error));
    }

    fn bytes(self: Box<Self>, resolved_url: String, bytes: Bytes) {
        let result = self.data.parse(bytes);
        self.respond(resolved_url, result)
    }
}

impl ImageHandler {
    fn parse(&self, bytes: Bytes) -> Result<Resource, String> {
        // Only a picture in the page is shrunk: a background's size is its
        // tiles'.
        let limit = match self.kind {
            ImageType::Image => self.limit.load(Ao::Relaxed),
            _ => 0,
        };
        let image_err = match decode_picture(&bytes, limit) {
            Ok(image) => return Ok(Resource::Image(self.kind, image)),
            Err(e) => e.to_string(),
        };

        #[cfg(feature = "svg")]
        let svg_err = {
            use crate::util::parse_svg;
            match parse_svg(&bytes, &self.font_ctx, None) {
                Ok(svg) => return Ok(Resource::Svg(self.kind, svg)),
                Err(e) => e.to_string(),
            }
        };
        #[cfg(not(feature = "svg"))]
        let svg_err = "svg feature disabled";

        Err(format!(
            "Could not parse image ({} bytes): image-crate error: {image_err}; svg fallback error: {svg_err}",
            bytes.len()
        ))
    }
}

/// The size to keep the pixels of a `width` × `height` picture at, when no
/// more than `limit` of them across are ever shown (0: all are). `None` to
/// keep them all.
///
/// A picture wider than it is shown is made as narrow as that, but not so low
/// that one cropped into a tall box (`object-fit: cover`) is stretched far.
pub(crate) fn kept_size(width: u32, height: u32, limit: u32) -> Option<(u32, u32)> {
    if limit == 0 || width == 0 || height == 0 {
        return None;
    }
    let factor =
        (f64::from(limit) / f64::from(width)).max(f64::from(limit) / 2.0 / f64::from(height));
    // A little over isn't worth resampling.
    (factor < 0.75).then(|| {
        let side = |n: u32| (f64::from(n) * factor).round().max(1.0) as u32;
        (side(width), side(height))
    })
}

/// [`kept_size`], unless the file of `file` octets kept beside the pixels
/// would take what shrinking saves.
pub(crate) fn kept_of_file(width: u32, height: u32, limit: u32, file: usize) -> Option<(u32, u32)> {
    kept_size(width, height, limit).filter(|(w, h)| {
        (file as u64) < (u64::from(width) * u64::from(height) - u64::from(*w) * u64::from(*h)) * 4
    })
}

/// Decodes a raster picture, keeping no more of its pixels than `limit` asks
/// (see [`kept_of_file`]).
pub(crate) fn decode_picture(
    bytes: &Bytes,
    limit: u32,
) -> image::ImageResult<crate::node::RasterImageData> {
    let image = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .expect("IO errors impossible with Cursor")
        .decode()?;
    let (width, height) = (image.width(), image.height());
    let kept = kept_of_file(width, height, limit, bytes.len());
    let mut data = match kept {
        Some((w, h)) => {
            crate::node::RasterImageData::new(width, height, Arc::new(shrink(image, w, h)))
        }
        None => crate::node::RasterImageData::new(
            width,
            height,
            Arc::new(image.into_rgba8().into_raw()),
        ),
    };
    if let Some(kept) = kept {
        data.pixels = kept;
        data.source = Some(bytes.clone());
    }
    Ok(data)
}

/// The RGBA pixels of `image` made `width` × `height`.
fn shrink(image: image::DynamicImage, width: u32, height: u32) -> Vec<u8> {
    let from = (image.width() as usize, image.height() as usize);
    let to = (width as usize, height as usize);
    let full = match image {
        // What most photos decode to, shrunk without being made RGBA first.
        image::DynamicImage::ImageRgb8(rgb) => return area_average::<3>(&rgb, from, to),
        image::DynamicImage::ImageLuma8(grey) => return area_average::<1>(&grey, from, to),
        image => image,
    };
    if !full.color().has_alpha() {
        return area_average::<4>(&full.into_rgba8(), from, to);
    }
    // Colors are averaged by their alpha: the color of what is see-through,
    // black as often as not, would darken the edges.
    let mut full = full.into_rgba8();
    for pixel in full.pixels_mut() {
        let alpha = u32::from(pixel.0[3]);
        for c in &mut pixel.0[..3] {
            *c = ((u32::from(*c) * alpha + 127) / 255) as u8;
        }
    }
    let mut small = area_average::<4>(&full, from, to);
    drop(full);
    for pixel in small.as_chunks_mut::<4>().0 {
        let alpha = u32::from(pixel[3]);
        if alpha > 0 {
            for c in &mut pixel[..3] {
                *c = ((u32::from(*c) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    small
}

/// The source pixels each of `m` output pixels covers out of `n`: the first,
/// and the weight of each, which add up to `one`.
fn spans(n: usize, m: usize, one: u64) -> Vec<(usize, Vec<u32>)> {
    (0..m)
        .map(|o| {
            // In units of which a source pixel has `m` and an output one `n`.
            let (a, b) = (o * n, (o + 1) * n);
            let first = a / m;
            // By the running total, so that rounding never adds up.
            let upto = |x: usize| (x - a) as u64 * one / n as u64;
            let weights = (first..=(b - 1) / m)
                .map(|i| (upto(b.min((i + 1) * m)) - upto(a.max(i * m))) as u32)
                .collect();
            (first, weights)
        })
        .collect()
}

/// `src`, rows of `N` channels, made smaller: each output pixel the mean of
/// the area it covers, parts of pixels by their share. RGBA out.
fn area_average<const N: usize>(
    src: &[u8],
    (w, h): (usize, usize),
    (nw, nh): (usize, usize),
) -> Vec<u8> {
    // The rows' weights add up to 256: a steeper shrink goes in two, or rows
    // would weigh nothing.
    if h > nh.saturating_mul(256) {
        let mid = h.div_ceil(256);
        let halfway = area_average::<N>(src, (w, h), (w, mid));
        return area_average::<4>(&halfway, (w, mid), (nw, nh));
    }
    let across = spans(w, nw, 1 << 15);
    let mut row = vec![0u16; w * N];
    let mut out = Vec::with_capacity(nw * nh * 4);
    // Down first: whole rows are added up, which the compiler vectorizes.
    for (first, weights) in spans(h, nh, 1 << 8) {
        row.fill(0);
        for (line, &weight) in src[first * w * N..].chunks_exact(w * N).zip(&weights) {
            // The weights add up to 256, so a sum fits.
            for (sum, &v) in row.iter_mut().zip(line) {
                *sum += u16::from(v) * weight as u16;
            }
        }
        for (first, weights) in &across {
            let mut sum = [0u32; N];
            for (pixel, &weight) in row[first * N..].as_chunks::<N>().0.iter().zip(weights) {
                for (sum, &v) in sum.iter_mut().zip(pixel) {
                    *sum += (u32::from(v) * weight) >> 7;
                }
            }
            let v = sum.map(|s| ((s + (1 << 15)) >> 16) as u8);
            // One channel is grey: the same three times.
            let alpha = if N == 4 { v[3 % N] } else { 255 };
            out.extend_from_slice(&[v[0], v[1 % N], v[2 % N], alpha]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grey_row(values: &[u8]) -> image::DynamicImage {
        image::RgbImage::from_fn(values.len() as u32, 1, |x, _| {
            image::Rgb([values[x as usize]; 3])
        })
        .into()
    }

    #[test]
    fn a_shrunk_pixel_is_the_mean_of_the_area_it_covers() {
        // Three into two: the middle one is half in each.
        assert_eq!(
            shrink(grey_row(&[0, 90, 180]), 2, 1),
            [30, 30, 30, 255, 150, 150, 150, 255]
        );
    }

    #[test]
    fn shrinking_keeps_a_color_at_any_ratio_and_shape() {
        for (from, to) in [((1, 2000), (1, 1)), ((2000, 3), (3, 1)), ((7, 5), (5, 4))] {
            let white = image::RgbImage::from_pixel(from.0, from.1, image::Rgb([255; 3]));
            let grey = image::GrayImage::from_pixel(from.0, from.1, image::Luma([255]));
            for picture in [white.into(), grey.into()] {
                let small = shrink(picture, to.0, to.1);
                assert_eq!(small.len(), (to.0 * to.1 * 4) as usize);
                assert!(small.iter().all(|&v| v == 255), "{from:?}");
            }
        }
    }

    #[test]
    fn every_row_of_a_very_steep_shrink_weighs() {
        let striped = image::GrayImage::from_fn(1, 1024, |_, y| {
            image::Luma([if y % 4 == 0 { 255 } else { 0 }])
        });
        let small = shrink(striped.into(), 1, 1);
        assert!(small[0].abs_diff(64) <= 1, "{small:?}");
    }

    #[test]
    fn what_is_see_through_lends_no_color() {
        let pixels = [[0, 0, 0, 0], [200, 100, 50, 255]];
        let half = image::RgbaImage::from_fn(2, 1, |x, _| image::Rgba(pixels[x as usize]));
        assert_eq!(shrink(half.into(), 1, 1), [199, 100, 50, 128]);
    }
    use style::stylesheets::{AllowImportRules, UrlExtraData};

    /// The source picked from the `src` list of each `@font-face` rule in `css`
    fn preferred_sources(css: &str) -> Vec<Option<(String, FontFaceSourceFormatKeyword)>> {
        let lock = SharedRwLock::new();
        let base_url = Url::parse("https://example.com/css/style.css").unwrap();
        let sheet = Stylesheet::from_str(
            css,
            UrlExtraData(ServoArc::new(base_url)),
            Origin::Author,
            ServoArc::new(lock.wrap(MediaList::empty())),
            lock.clone(),
            None,
            None,
            QuirksMode::NoQuirks,
            AllowImportRules::No,
        );
        let guard = lock.read();
        sheet
            .contents(&guard)
            .rules(&guard)
            .iter()
            .filter_map(|rule| match rule {
                CssRule::FontFace(font_face) => font_face.read_with(&guard).descriptors.src.clone(),
                _ => None,
            })
            .map(|src| preferred_font_source(&src).map(|(url, format)| (url.to_string(), format)))
            .collect()
    }

    /// Counts the requests it is asked to make, and makes none.
    #[derive(Default)]
    struct CountingNetProvider(AtomicUsize);
    impl NetProvider for CountingNetProvider {
        fn fetch(&self, _doc_id: usize, _request: Request, _handler: Box<dyn NetHandler>) {
            self.0.fetch_add(1, Ao::SeqCst);
        }
    }

    #[test]
    fn linked_and_imported_stylesheets_advertise_css() {
        use crate::{Attribute, BaseDocument, DocumentConfig, qual_name};
        use std::sync::Mutex;

        #[derive(Default)]
        struct RecordingNetProvider(Mutex<Vec<Request>>);

        impl NetProvider for RecordingNetProvider {
            fn fetch(&self, _doc_id: usize, request: Request, _handler: Box<dyn NetHandler>) {
                self.0.lock().unwrap().push(request);
            }
        }

        let net = Arc::new(RecordingNetProvider::default());
        let mut doc = BaseDocument::new(DocumentConfig {
            base_url: Some("https://example.com/".into()),
            net_provider: Some(net.clone()),
            ..Default::default()
        });
        let root = doc.root_node().id;
        {
            let mut mutator = doc.mutate();
            let html = mutator.create_element(qual_name!("html", html), vec![]);
            let link = mutator.create_element(
                qual_name!("link", html),
                vec![
                    Attribute {
                        name: qual_name!("rel"),
                        value: "stylesheet".into(),
                    },
                    Attribute {
                        name: qual_name!("href"),
                        value: "linked.css".into(),
                    },
                ],
            );
            mutator.append_children(root, &[html]);
            mutator.append_children(html, &[link]);
        }
        doc.make_stylesheet(r#"@import "imported.css";"#, Origin::Author);

        let requests = net.0.lock().unwrap();
        assert_eq!(requests.len(), 2);
        for (request, path) in requests.iter().zip(["/linked.css", "/imported.css"]) {
            assert_eq!(request.url.path(), path);
            assert_eq!(
                request
                    .headers
                    .get("accept")
                    .map(|value| value.to_str().unwrap()),
                Some("text/css,*/*;q=0.1"),
            );
        }
    }

    #[test]
    fn import_with_unparsable_url_is_refused() {
        // `http://[::1` does not parse, so the rule has no resolved URL.
        let net = Arc::new(CountingNetProvider::default());
        let (tx, _rx) = std::sync::mpsc::channel();
        let loader = StylesheetLoader {
            tx,
            doc_id: 0,
            net_provider: net.clone(),
            shell_provider: Arc::new(blitz_traits::shell::DummyShellProvider),
            abort_signal: None,
            import_depth: 0,
        };
        let lock = SharedRwLock::new();
        let base_url = Url::parse("https://example.com/style.css").unwrap();
        Stylesheet::from_str(
            r#"@import url("http://[::1"); @import "ok.css";"#,
            UrlExtraData(ServoArc::new(base_url)),
            Origin::Author,
            ServoArc::new(lock.wrap(MediaList::empty())),
            lock.clone(),
            Some(&loader),
            None,
            QuirksMode::NoQuirks,
            AllowImportRules::Yes,
        );
        assert_eq!(
            net.0.load(Ao::SeqCst),
            1,
            "only the valid import is fetched"
        );
    }

    #[test]
    fn bootstrap_glyphicons_skip_eot_source() {
        let sources = preferred_sources(
            "@font-face {
                font-family: 'Glyphicons Halflings';
                src: url('../fonts/glyphicons-halflings-regular.eot');
                src: url('../fonts/glyphicons-halflings-regular.eot?#iefix') format('embedded-opentype'),
                    url('../fonts/glyphicons-halflings-regular.woff2') format('woff2'),
                    url('../fonts/glyphicons-halflings-regular.woff') format('woff'),
                    url('../fonts/glyphicons-halflings-regular.ttf') format('truetype'),
                    url('../fonts/glyphicons-halflings-regular.svg#glyphicons_halflingsregular') format('svg');
            }",
        );
        let expected = if cfg!(feature = "woff") {
            (
                "https://example.com/fonts/glyphicons-halflings-regular.woff2",
                FontFaceSourceFormatKeyword::Woff2,
            )
        } else {
            (
                "https://example.com/fonts/glyphicons-halflings-regular.ttf",
                FontFaceSourceFormatKeyword::Truetype,
            )
        };
        assert_eq!(sources, [Some((expected.0.to_string(), expected.1))]);
    }

    #[test]
    fn format_strings_map_to_formats() {
        use FontFaceSourceFormatKeyword as Kw;
        for (string, format) in [
            ("collection", Kw::Collection),
            ("embedded-opentype", Kw::EmbeddedOpentype),
            ("opentype", Kw::Opentype),
            ("OpenType", Kw::Opentype),
            ("opentype-variations", Kw::Opentype),
            ("otf", Kw::Opentype),
            ("svg", Kw::Svg),
            ("truetype", Kw::Truetype),
            ("truetype-variations", Kw::Truetype),
            ("ttf", Kw::Truetype),
            ("woff", Kw::Woff),
            ("woff-variations", Kw::Woff),
            ("woff2", Kw::Woff2),
            ("woff2-variations", Kw::Woff2),
            ("x-unknown", Kw::Unknown),
        ] {
            assert_eq!(font_format_from_string(string), format, "{string}");
        }
    }

    #[test]
    fn extension_ignores_query_and_fragment() {
        use FontFaceSourceFormatKeyword as Kw;
        for (url, format) in [
            ("https://example.com/a.eot?#iefix", Kw::EmbeddedOpentype),
            ("https://example.com/a.svg#font", Kw::Svg),
            ("https://example.com/a.TTF?v=4.7.0", Kw::Truetype),
            ("https://example.com/a.otf", Kw::Opentype),
            ("https://example.com/a.woff2?v=1#x", Kw::Woff2),
            ("https://example.com/fonts.v2/font", Kw::None),
            ("https://example.com/font?name=a.ttf", Kw::None),
            ("data:font/ttf;base64,AAEAAA.ttf", Kw::None),
        ] {
            let url = Url::parse(url).unwrap();
            assert_eq!(font_format_from_extension(&url), format, "{url}");
        }
    }

    #[test]
    fn unsupported_sources_are_skipped() {
        use FontFaceSourceFormatKeyword as Kw;
        let sources = preferred_sources(
            "@font-face { font-family: a; src: url(a.ttf) format('x-unknown'), url(a.otf); }
            @font-face { font-family: b; src: url(b.svg#b), url(b.eot), url(b.ttf?v=1#x); }
            @font-face { font-family: c; src: url(c.eot) format(embedded-opentype); }
            @font-face { font-family: d; src: url(d.eot) format(truetype); }",
        );
        assert_eq!(
            sources,
            [
                Some(("https://example.com/css/a.otf".to_string(), Kw::Opentype)),
                Some((
                    "https://example.com/css/b.ttf?v=1#x".to_string(),
                    Kw::Truetype
                )),
                None,
                Some(("https://example.com/css/d.eot".to_string(), Kw::Truetype)),
            ]
        );
    }
}
