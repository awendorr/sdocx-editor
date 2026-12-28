//! Editable note model.
//!
//! Coordinates are Samsung Notes page units (pixels of the page canvas, origin at
//! the page's top-left corner). Elements that came from a file keep their original
//! serialized record in [`RawObject`]; as long as an element is not changed it is
//! written back byte-for-byte, so pen types and features this editor does not
//! understand survive a save.

use crate::text::TextError;
use std::fmt;
use std::sync::Arc;

use crate::i18n::{fill, tr};

/// Colour as `0xAARRGGBB`.
pub type Argb = u32;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Rect {
    pub fn new(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            left: left.min(right),
            top: top.min(bottom),
            right: left.max(right),
            bottom: top.max(bottom),
        }
    }
    pub fn width(&self) -> f32 {
        self.right - self.left
    }
    pub fn height(&self) -> f32 {
        self.bottom - self.top
    }
    pub fn union(self, o: Rect) -> Rect {
        Rect {
            left: self.left.min(o.left),
            top: self.top.min(o.top),
            right: self.right.max(o.right),
            bottom: self.bottom.max(o.bottom),
        }
    }
    pub fn expand(self, d: f32) -> Rect {
        Rect {
            left: self.left - d,
            top: self.top - d,
            right: self.right + d,
            bottom: self.bottom + d,
        }
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.left && x <= self.right && y >= self.top && y <= self.bottom
    }
    pub fn intersects(&self, o: &Rect) -> bool {
        self.left <= o.right && o.left <= self.right && self.top <= o.bottom && o.top <= self.bottom
    }
    pub fn translate(self, dx: f32, dy: f32) -> Rect {
        Rect {
            left: self.left + dx,
            top: self.top + dy,
            right: self.right + dx,
            bottom: self.bottom + dy,
        }
    }
}

/// A serialized page object record copied verbatim from the source file
/// (type byte, child count, size, payload, hash and any child records).
#[derive(Debug, Clone)]
pub struct RawObject {
    pub bytes: Arc<Vec<u8>>,
    /// Integrity trailers of this record and its children in depth-first order.
    pub hashes: Vec<[u8; 32]>,
    /// Samsung object type id.
    pub object_type: u8,
}

#[derive(Debug, Clone)]
pub struct Stroke {
    pub points: Vec<[f32; 2]>,
    /// Pen pressure per point, 0..=1.
    pub pressures: Vec<f32>,
    pub color: Argb,
    /// Pen width in page units.
    pub width: f32,
    pub raw: Option<RawObject>,
}

impl Stroke {
    pub fn bounds(&self) -> Rect {
        let mut r = Rect {
            left: f32::MAX,
            top: f32::MAX,
            right: f32::MIN,
            bottom: f32::MIN,
        };
        for p in &self.points {
            r.left = r.left.min(p[0]);
            r.top = r.top.min(p[1]);
            r.right = r.right.max(p[0]);
            r.bottom = r.bottom.max(p[1]);
        }
        if self.points.is_empty() {
            return Rect::default();
        }
        r.expand(self.width / 2.0)
    }
}

#[derive(Debug, Clone)]
pub struct TextBox {
    pub rect: Rect,
    pub text: String,
    /// Font size in Samsung units (multiply by [`Note::density`] for page units).
    pub font_size: f32,
    pub color: Argb,
    pub raw: Option<RawObject>,
}

#[derive(Debug, Clone)]
pub struct Image {
    pub rect: Rect,
    pub data: Arc<Vec<u8>>,
    /// File name used inside the archive's `media/` folder (without the bind-id prefix).
    pub name: String,
    pub raw: Option<RawObject>,
    /// Media bind id of the original file, when the element came from a note.
    pub source_bind_id: Option<u32>,
}

/// A voice recording placed on a page.
#[derive(Debug, Clone)]
pub struct Voice {
    pub rect: Rect,
    pub title: String,
    /// Length in whole seconds, when the note says it.
    pub duration: Option<u32>,
    pub data: Arc<Vec<u8>>,
    /// File name used inside the archive's `media/` folder (without the bind-id prefix
    /// for a new recording).
    pub name: String,
    pub raw: Option<RawObject>,
    /// Media bind id of the original file, when the element came from a note.
    pub source_bind_id: Option<u32>,
}

/// Where a recording is found in a note.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingPlace {
    /// Page index and element index.
    Page(usize, usize),
    /// Inside the typed text.
    Text,
    /// The audio file is in the note but nothing visible refers to it.
    Unplaced,
}

/// Any recording of a note, for listing and playing.
#[derive(Debug, Clone)]
pub struct Recording {
    pub title: String,
    pub duration: Option<u32>,
    pub data: Arc<Vec<u8>>,
    pub name: String,
    pub place: RecordingPlace,
}

impl Recording {
    /// The media id that the note puts before the file name.
    fn media_id(&self) -> Option<u32> {
        self.name.split_once('@')?.0.parse().ok()
    }
}

/// An object this editor cannot edit (shapes, tables, formulas, web cards…).
/// It is drawn by the high-fidelity renderer and written back unchanged.
#[derive(Debug, Clone)]
pub struct Opaque {
    pub bounds: Rect,
    pub kind: ObjectKind,
    pub raw: RawObject,
    /// Hidden objects (e.g. on inactive layers) are kept but not selectable.
    pub hidden: bool,
}

#[derive(Debug, Clone)]
pub enum Element {
    Stroke(Stroke),
    Text(TextBox),
    Image(Image),
    Voice(Voice),
    Opaque(Opaque),
}

impl Element {
    pub fn bounds(&self) -> Rect {
        match self {
            Element::Stroke(s) => s.bounds(),
            Element::Text(t) => t.rect,
            Element::Image(i) => i.rect,
            Element::Voice(v) => v.rect,
            Element::Opaque(o) => o.bounds,
        }
    }
    pub fn raw(&self) -> Option<&RawObject> {
        match self {
            Element::Stroke(s) => s.raw.as_ref(),
            Element::Text(t) => t.raw.as_ref(),
            Element::Image(i) => i.raw.as_ref(),
            Element::Voice(v) => v.raw.as_ref(),
            Element::Opaque(o) => Some(&o.raw),
        }
    }
    /// Marks the element as changed so it is re-encoded on save.
    pub fn touch(&mut self) {
        match self {
            Element::Stroke(s) => s.raw = None,
            Element::Text(t) => t.raw = None,
            Element::Image(i) => i.raw = None,
            Element::Voice(v) => v.raw = None,
            Element::Opaque(_) => {}
        }
    }
    pub fn translate(&mut self, dx: f32, dy: f32) {
        match self {
            Element::Stroke(s) => {
                for p in &mut s.points {
                    p[0] += dx;
                    p[1] += dy;
                }
            }
            Element::Text(t) => t.rect = t.rect.translate(dx, dy),
            Element::Image(i) => i.rect = i.rect.translate(dx, dy),
            Element::Voice(v) => {
                let to = v.rect.translate(dx, dy);
                // Keep the original record when only its position has to change.
                if v.raw
                    .as_mut()
                    .is_some_and(|raw| !crate::voice::move_raw(raw, v.rect, to))
                {
                    v.raw = None;
                }
                v.rect = to;
                return;
            }
            Element::Opaque(_) => return,
        }
        self.touch();
    }
    pub fn is_movable(&self) -> bool {
        !matches!(self, Element::Opaque(_))
    }
}

/// The original bytes of a page, kept so an untouched page is saved unchanged.
#[derive(Debug, Clone)]
pub struct PageSource {
    pub bytes: Arc<Vec<u8>>,
    /// Hash recorded for this page in `pageIdInfo.dat` (or its own trailer).
    pub page_hash: [u8; 32],
    pub layer_offset: usize,
    /// Byte ranges of the layers that were not decoded into elements, with their
    /// header offsets, re-emitted unchanged after the edited layer.
    pub layer_count: usize,
    pub current_layer: usize,
    /// (start, end) byte range of every layer record.
    pub layer_ranges: Vec<(usize, usize)>,
    /// Layer identity (uuid, time) of the current layer when decodable.
    pub current_layer_identity: Option<(String, u64)>,
    /// Page identity (uuid, modified time).
    pub identity: (String, u64),
}

#[derive(Debug, Clone)]
pub struct Page {
    pub id: String,
    pub width: u32,
    pub height: u32,
    pub background: Argb,
    pub elements: Vec<Element>,
    pub source: Option<PageSource>,
    /// Set once any element on the page is added, removed or changed.
    pub dirty: bool,
    /// The page has content this editor cannot draw itself (PDF paper, template).
    pub has_special_background: bool,
}

impl Page {
    pub fn blank(width: u32, height: u32, background: Argb) -> Self {
        Self {
            id: crate::bin::samsung_uuid(),
            width,
            height,
            background,
            elements: Vec::new(),
            source: None,
            dirty: true,
            has_special_background: false,
        }
    }
}

/// Media file carried over from the source archive.
#[derive(Debug, Clone)]
pub struct MediaFile {
    pub bind_id: u32,
    pub file_name: String,
    pub data: Arc<Vec<u8>>,
    /// Original `mediaInfo.dat` entry body (after the size field), re-emitted unchanged.
    pub raw_entry: Option<Vec<u8>>,
}

/// Everything from the source archive needed to save with minimal changes.
#[derive(Debug, Clone, Default)]
pub struct NoteSource {
    /// All archive entries by name (relative to the note root).
    pub entries: Vec<(String, Arc<Vec<u8>>)>,
    pub note_bytes: Option<Arc<Vec<u8>>>,
    pub end_tag: Option<Arc<Vec<u8>>>,
    pub media: Vec<MediaFile>,
    pub media_info_version: Option<u32>,
    pub original_title: String,
    pub original_body: String,
    /// `note.note` header width, height and vertical page padding.
    pub note_dims: Option<(u32, u32, u32)>,
    pub encrypted: bool,
    /// Recordings that are not on a page: in the typed text, or not placed anywhere.
    pub loose_recordings: Vec<Recording>,
    /// Media ids of the recordings placed on the pages.
    pub page_voice_ids: Vec<u32>,
    /// Pictures, recordings and other objects inside the typed text.
    pub text_objects: usize,
    /// The text can be changed without losing its formatting (see [`crate::text`]).
    pub text_in_place: bool,
}

/// What an item is that is kept but cannot be edited. Displayed in the current language.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ObjectKind {
    Shape,
    Line,
    Group,
    Voice,
    Formula,
    Table,
    CodeBlock,
    Link,
    Video,
    Painting,
    Attachment,
    TextBox,
    Image,
    Drawing,
    Other(u32),
}

impl fmt::Display for ObjectKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let t = tr();
        f.write_str(match self {
            Self::Shape => t.kind_shape,
            Self::Line => t.kind_line,
            Self::Group => t.kind_group,
            Self::Voice => t.kind_voice,
            Self::Formula => t.kind_formula,
            Self::Table => t.kind_table,
            Self::CodeBlock => t.kind_code,
            Self::Link => t.kind_link,
            Self::Video => t.kind_video,
            Self::Painting => t.kind_painting,
            Self::Attachment => t.kind_attachment,
            Self::TextBox => t.kind_text_box,
            Self::Image => t.kind_image,
            Self::Drawing => t.kind_drawing,
            Self::Other(id) => return f.write_str(&fill(t.kind_other, &[id])),
        })
    }
}

/// Something the user should know about a note. Displayed in the current language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Warning {
    /// The raw data of the page with this id is missing.
    MissingPageData(String),
    /// A page has this many layers.
    Layers(usize),
    /// Items that are kept but cannot be edited, with how many there are of each.
    NotEditable(Vec<(ObjectKind, usize)>),
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&match self {
            Self::MissingPageData(id) => fill(tr().warn_page_data, &[id]),
            Self::Layers(n) => fill(tr().warn_layers, &[n]),
            Self::NotEditable(items) => {
                let mut list: Vec<String> = items
                    .iter()
                    .map(|(kind, n)| fill(tr().object_count, &[n, kind]))
                    .collect();
                list.sort();
                fill(tr().warn_objects, &[&list.join(", ")])
            }
        })
    }
}

#[derive(Debug, Clone)]
pub struct Note {
    pub title: String,
    /// Keyboard text of the note body (flows over the pages in Samsung Notes).
    pub body: String,
    /// `note.note` with the edits made to the title and body so far.
    pub text_bytes: Option<Arc<Vec<u8>>>,
    pub pages: Vec<Page>,
    /// Samsung text sizes are multiplied by this (page width / 360) to get page units.
    pub density: f32,
    /// Added to every Samsung text size of this note.
    pub size_delta: f32,
    pub source: Option<Arc<NoteSource>>,
    /// Things the user should know about this note.
    pub warnings: Vec<Warning>,
    /// Technical parser diagnostics.
    pub diagnostics: Vec<String>,
}

impl Default for Note {
    fn default() -> Self {
        Self::new()
    }
}

impl Note {
    pub const DEFAULT_WIDTH: u32 = 1080;
    pub const DEFAULT_HEIGHT: u32 = 1527;
    pub const DEFAULT_BACKGROUND: Argb = 0xFFFC_FCFC;

    pub fn new() -> Self {
        Self {
            title: String::new(),
            body: String::new(),
            text_bytes: None,
            pages: vec![Page::blank(
                Self::DEFAULT_WIDTH,
                Self::DEFAULT_HEIGHT,
                Self::DEFAULT_BACKGROUND,
            )],
            density: Self::DEFAULT_WIDTH as f32 / 360.0,
            size_delta: 0.0,
            source: None,
            warnings: Vec::new(),
            diagnostics: Vec::new(),
        }
    }

    /// The typed text holds pictures, recordings or other objects and is stored in an
    /// unknown way: it would have to be written again without them, so it cannot be edited.
    pub fn text_locked(&self) -> bool {
        self.source
            .as_ref()
            .is_some_and(|s| s.text_objects > 0 && !s.text_in_place)
    }

    /// Saving an edited text simplifies its formatting.
    pub fn text_simplifies(&self) -> bool {
        self.source.as_ref().is_some_and(|s| !s.text_in_place)
    }

    /// The stored text, with its formatting, as last updated by [`Note::text_edited`].
    pub fn stored_text(&self) -> Option<&Arc<Vec<u8>>> {
        self.text_bytes
            .as_ref()
            .or_else(|| self.source.as_ref()?.note_bytes.as_ref())
    }

    /// Call after each change to `title` or `body`, so that the formatting around it is
    /// kept. `cursor` is the UTF-16 position in `body` where the change ended, if known.
    pub fn text_edited(&mut self, cursor: Option<usize>) -> Result<(), TextError> {
        let Some(bytes) = self.stored_text() else {
            return Ok(());
        };
        match crate::text::set_note_text(bytes, &self.title, &self.body, cursor) {
            Ok(new) => self.text_bytes = Some(Arc::new(new)),
            // The text is written again when saving.
            Err(TextError::Unsupported) if !self.text_locked() => {}
            Err(e) => return Err(e),
        }
        Ok(())
    }

    /// Which part of the body each page shows, in UTF-16 positions, when stored.
    pub fn text_on_page(&self, page: usize) -> Option<std::ops::Range<usize>> {
        let (start, len) = *crate::text::sections(self.stored_text()?)?.get(page)?;
        let start = usize::try_from(start).ok()?;
        Some(start..start + usize::try_from(len).ok()?)
    }

    /// A Samsung text size in page units.
    pub fn text_size(&self, size: f32) -> f32 {
        (size + self.size_delta).max(1.0) * self.density
    }

    /// Every recording: those on pages first, in page order.
    pub fn recordings(&self) -> Vec<Recording> {
        let mut out = Vec::new();
        for (pi, page) in self.pages.iter().enumerate() {
            for (ei, e) in page.elements.iter().enumerate() {
                if let Element::Voice(v) = e {
                    out.push(Recording {
                        title: v.title.clone(),
                        duration: v.duration,
                        data: v.data.clone(),
                        name: v.name.clone(),
                        place: RecordingPlace::Page(pi, ei),
                    });
                }
            }
        }
        if let Some(s) = &self.source {
            let first = out.len();
            out.extend(s.loose_recordings.iter().cloned());
            // Titles inside the text may have been edited.
            if out[first..].iter().any(|r| r.place == RecordingPlace::Text)
                && let Some(bytes) = self.stored_text()
            {
                let titles = crate::text::voice_titles(bytes);
                for r in &mut out[first..] {
                    if r.place == RecordingPlace::Text
                        && let Some((_, t)) =
                            titles.iter().find(|(id, _)| Some(*id) == r.media_id())
                    {
                        r.title.clone_from(t);
                    }
                }
            }
        }
        out
    }

    /// Gives a recording another title. Returns false if the note cannot store it.
    pub fn rename_recording(&mut self, r: &Recording, title: &str) -> bool {
        match r.place {
            RecordingPlace::Page(pi, ei) => {
                let Some(page) = self.pages.get_mut(pi) else {
                    return false;
                };
                let Some(Element::Voice(v)) = page.elements.get_mut(ei) else {
                    return false;
                };
                if v.raw
                    .as_mut()
                    .is_some_and(|raw| !crate::voice::rename_raw(raw, title))
                {
                    v.raw = None;
                }
                title.clone_into(&mut v.title);
                page.dirty = true;
                true
            }
            RecordingPlace::Text => {
                let (Some(id), Some(bytes)) = (r.media_id(), self.stored_text()) else {
                    return false;
                };
                let Ok(new) = crate::text::rename_voice(bytes, id, title) else {
                    return false;
                };
                self.text_bytes = Some(Arc::new(new));
                true
            }
            RecordingPlace::Unplaced => false,
        }
    }

    pub fn text_changed(&self) -> bool {
        match &self.source {
            Some(s) => {
                s.original_title != self.title
                    || s.original_body != self.body
                    || (self.text_bytes.is_some() && self.text_bytes != s.note_bytes)
            }
            None => true,
        }
    }
}
