//! High-fidelity page rendering through the `sdocx` crate's SVG renderer.

use crate::Error;
use crate::i18n::{fill, tr};
use crate::model::{Element, Note};

/// What to include when rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderMode {
    /// Everything, exactly as the note would be saved.
    Full,
    /// Background, note text and objects this editor cannot edit. The editor
    /// draws strokes, text boxes and images on top of this itself.
    Underlay,
}

#[derive(Debug, Clone)]
pub struct PageSvg {
    /// Index into [`Note::pages`].
    pub page: usize,
    pub width: u32,
    pub height: u32,
    pub svg: String,
    /// Lines of typed text on this page.
    pub lines: Vec<BodyLine>,
}

/// A line of the note's typed text, in page units.
#[derive(Debug, Clone, PartialEq)]
pub struct BodyLine {
    /// Characters of [`Note::body`].
    pub characters: std::ops::Range<usize>,
    pub left: f32,
    pub top: f32,
    pub bottom: f32,
    pub font_size: f32,
}

/// Samsung text sizes are multiplied by this to get page units. Many notes do not store
/// the page size it is based on; the width of the note gives the size Samsung Notes uses.
pub(crate) fn density(meta: &sdocx::DocumentMetadata) -> f32 {
    match (meta.default_page_dimensions, meta.flow_dimensions) {
        (None, Some((width, _))) if width > 0 => width as f32 / 360.0,
        _ => meta.document_density(),
    }
}

fn parse_document(bytes: &[u8]) -> sdocx::Result<sdocx::Document> {
    let mut doc = sdocx::parse_bytes(bytes)?;
    let meta = &mut doc.metadata;
    if let (None, Some((width, height))) = (meta.default_page_dimensions, meta.flow_dimensions)
        && width > 0
    {
        // The width is used for upright notes and the height for the others.
        let side = if meta.orientation.unwrap_or(0) == 0 {
            (width, height)
        } else {
            (height, width)
        };
        meta.default_page_dimensions = Some(side);
    }
    Ok(doc)
}

/// Part of the page height that Samsung Notes fills with text.
const TEXT_AREA: f64 = 0.985;

/// Moves the lines that no longer fit on `page` to the next one, and so on, adding a
/// page at the end if needed. Returns whether anything moved.
pub fn settle_text(note: &mut Note, page: usize) -> Result<bool, Error> {
    let Some(stored) = note.stored_text().cloned() else {
        return Ok(false);
    };
    let Some(mut sections) = crate::text::sections(&stored).filter(|s| !s.is_empty()) else {
        return Ok(false);
    };
    let bytes = crate::save::write_bytes(&without_audio(note))?.0;
    let mut doc =
        parse_document(&bytes).map_err(|e| Error::Format(fill(tr().preview_failed, &[&e])))?;
    let options = sdocx::RenderOptions::default();
    let mut offsets = vec![0i32];
    for c in note.body.chars() {
        offsets.push(offsets[offsets.len() - 1] + c.len_utf16() as i32);
    }
    let mut moved = false;
    for page in page.. {
        let Some(&(start, len)) = sections.get(page) else {
            break;
        };
        let layout = sdocx::layout_document(&doc);
        let Some((index, shown)) = layout
            .pages
            .iter()
            .enumerate()
            .find(|(_, p)| p.source_page_index == page)
        else {
            break;
        };
        let limit = f64::from(shown.page.height) * TEXT_AREA;
        let Some(text) =
            sdocx::DocumentTextCache::default().body_lines(&doc, &layout, index, &options, fonts())
        else {
            break;
        };
        // A page always keeps its first line, even if it is too tall.
        let Some(cut) = text
            .lines
            .iter()
            .skip(1)
            .find(|l| l.bottom > limit)
            .map(|l| l.characters.start)
            .or(text.overflow)
            .and_then(|c| offsets.get(c).copied())
            .filter(|cut| *cut > start && *cut < start + len)
        else {
            break;
        };
        // Samsung Notes ends a note with an empty page that it does not show, so when
        // text reaches that one another has to follow.
        let next_is_empty = doc.pages.get(page + 1).is_none_or(|p| p.objects.is_empty())
            && sections.get(page + 1).is_none_or(|s| s.1 <= 0);
        while doc.pages.len() < page + 2 + usize::from(next_is_empty) {
            let last = &note.pages[note.pages.len() - 1];
            let blank = crate::Page::blank(last.width, last.height, last.background);
            let mut copy = doc.pages[page].clone();
            copy.uuid.clone_from(&blank.id);
            copy.objects.clear();
            doc.pages.push(copy);
            note.pages.push(blank);
        }
        let end = start + len;
        sections[page].1 = cut - start;
        while sections.len() < page + 2 {
            sections.push((-1, 0));
        }
        let next = &mut sections[page + 1];
        *next = if next.0 >= 0 && next.1 > 0 {
            (cut, next.0 + next.1 - cut)
        } else {
            (cut, end - cut)
        };
        if let Some(text) = &mut doc.metadata.note_text {
            text.text_sections = sections
                .iter()
                .map(|&(start_utf16, length_utf16)| sdocx::RichTextSection {
                    start_utf16,
                    length_utf16,
                })
                .collect();
        }
        moved = true;
    }
    if moved && let Ok(new) = crate::text::set_sections(&stored, sections) {
        note.text_bytes = Some(std::sync::Arc::new(new));
    }
    Ok(moved)
}

fn fonts() -> &'static sdocx::fonts::FontBook {
    static FONTS: std::sync::OnceLock<sdocx::fonts::FontBook> = std::sync::OnceLock::new();
    FONTS.get_or_init(sdocx::fonts::FontBook::default)
}

/// The same note with empty recordings.
fn without_audio(note: &Note) -> Note {
    let empty = std::sync::Arc::new(Vec::new());
    let mut n = note.clone();
    for e in n.pages.iter_mut().flat_map(|p| &mut p.elements) {
        if let Element::Voice(v) = e {
            v.data = empty.clone();
        }
    }
    if let Some(src) = &note.source
        && src
            .media
            .iter()
            .any(|m| crate::voice::is_audio(&m.file_name, &m.data))
    {
        let mut s = crate::model::NoteSource::clone(src);
        for m in &mut s.media {
            if crate::voice::is_audio(&m.file_name, &m.data) {
                m.data = empty.clone();
            }
        }
        for (name, data) in &mut s.entries {
            if crate::voice::is_audio(name, data) {
                *data = empty.clone();
            }
        }
        n.source = Some(std::sync::Arc::new(s));
    }
    n
}

/// Renders the note's pages to standalone SVG documents.
pub fn render_svgs(note: &Note, mode: RenderMode) -> Result<Vec<PageSvg>, Error> {
    render_pages(note, mode, None, None)
}

/// Renders only the pages whose indices are listed (all when `None`). The typed text is
/// left out of the page `without_text`, for an editor that draws it itself.
pub fn render_pages(
    note: &Note,
    mode: RenderMode,
    pages: Option<&[usize]>,
    without_text: Option<usize>,
) -> Result<Vec<PageSvg>, Error> {
    // Recordings can be over 100 MB and are never drawn, so leave their audio out.
    let note = &without_audio(note);
    let bytes = match mode {
        RenderMode::Full => crate::save::write_bytes(note)?.0,
        RenderMode::Underlay => {
            // Untouched original objects are drawn faithfully by the sdocx
            // renderer; the editor paints new and changed ones itself.
            let mut n = note.clone();
            for p in &mut n.pages {
                let before = p.elements.len();
                p.elements
                    .retain(|e| e.raw().is_some() && !matches!(e, Element::Opaque(o) if o.hidden));
                p.dirty |= p.elements.len() != before;
            }
            crate::save::write_bytes(&n)?.0
        }
    };
    let doc =
        parse_document(&bytes).map_err(|e| Error::Format(fill(tr().preview_failed, &[&e])))?;
    let options = sdocx::RenderOptions::default();
    let mut layout = sdocx::layout_document(&doc);
    let mut cache = sdocx::DocumentTextCache::default();
    let mut out = Vec::new();
    for visible in 0..layout.pages.len() {
        let index = layout.pages[visible].source_page_index;
        if index >= note.pages.len() || pages.is_some_and(|p| !p.contains(&index)) {
            continue;
        }
        let lines = cache
            .body_lines(&doc, &layout, visible, &options, fonts())
            .map(|t| t.lines)
            .unwrap_or_default()
            .into_iter()
            .map(|l| BodyLine {
                characters: l.characters,
                left: l.left as f32,
                top: l.top as f32,
                bottom: l.bottom as f32,
                font_size: l.font_size as f32,
            })
            .collect();
        if without_text == Some(index)
            && let Some(text) = layout.pages[visible].body_text.take()
        {
            layout.pages[visible].page.objects.remove(text.object_index);
        }
        if let Some(r) = cache.render_layout_page_svg(&doc, &layout, visible, &options, fonts()) {
            out.push(PageSvg {
                page: index,
                width: r.width,
                height: r.height,
                svg: r.svg,
                lines,
            });
        }
    }
    Ok(out)
}

/// Rasterises SVG pages with the fonts bundled in the `sdocx` crate.
pub struct Rasterizer {
    options: resvg::usvg::Options<'static>,
}

impl Default for Rasterizer {
    fn default() -> Self {
        let fonts = sdocx::fonts::FontBook::default();
        Self {
            options: resvg::usvg::Options {
                font_resolver: sdocx::fonts::svg_font_resolver(&fonts.database()),
                fontdb: fonts.database(),
                ..Default::default()
            },
        }
    }
}

/// An RGBA image (premultiplied alpha converted to straight alpha).
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Rasterizer {
    /// Renders `svg` scaled by `scale`; sides are capped at `max_side` pixels.
    pub fn rasterize(&self, svg: &str, scale: f32, max_side: u32) -> Result<RgbaImage, Error> {
        let tree = resvg::usvg::Tree::from_str(svg, &self.options)
            .map_err(|e| Error::Format(fill(tr().svg_failed, &[&e])))?;
        let size = tree.size();
        let fit = (max_side as f32 / size.width().max(size.height())).min(scale);
        let w = (size.width() * fit).ceil().max(1.0) as u32;
        let h = (size.height() * fit).ceil().max(1.0) as u32;
        let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)
            .ok_or_else(|| Error::Format(tr().out_of_memory.into()))?;
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::from_scale(fit, fit),
            &mut pixmap.as_mut(),
        );
        let mut pixels = pixmap.take();
        for px in pixels.chunks_exact_mut(4) {
            let a = px[3] as u32;
            if a > 0 && a < 255 {
                for c in &mut px[..3] {
                    *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
        Ok(RgbaImage {
            width: w,
            height: h,
            pixels,
        })
    }
}

/// Exports the note to a vector PDF with the `sdocx` crate's PDF renderer.
pub fn export_pdf(note: &Note) -> Result<Vec<u8>, Error> {
    let (bytes, _) = crate::save_bytes(note)?;
    let doc = parse_document(&bytes).map_err(|e| Error::Format(fill(tr().pdf_failed, &[&e])))?;
    sdocx::render_document_pdf(
        &doc,
        &sdocx::RenderOptions::default(),
        &sdocx::PdfOptions::default(),
    )
    .map_err(|e| Error::Format(fill(tr().pdf_failed, &[&e])))
}
