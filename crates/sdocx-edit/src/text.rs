//! Changing the typed text of an existing `note.note` in place.
//!
//! The title and body are rich text: styles by character range, paragraph records,
//! page sections and objects anchored to a character. Only the edited range is
//! replaced and everything after it is moved, so the rest is kept as it was.

use std::ops::Range;

use crate::bin::{now_us, rd_str16, rd_u16, rd_u32, sha256};

/// How a run of characters looks. Sizes are in Samsung units (see [`crate::Note::density`]).
#[derive(Debug, Clone, PartialEq)]
pub struct TextStyle {
    pub size: f32,
    pub color: Option<crate::Argb>,
    pub background: Option<crate::Argb>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            size: 17.0,
            color: None,
            background: None,
            bold: false,
            italic: false,
            underline: false,
            strikethrough: false,
        }
    }
}

/// Why a text could not be changed in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextError {
    /// The record has a layout this code does not know.
    Unsupported,
    /// The edit would delete a picture, recording or other object inside the text.
    RemovesObject,
}

type Result<T> = std::result::Result<T, TextError>;

const BAD: TextError = TextError::Unsupported;

/// Styles that belong to exact characters: text typed next to them is not included.
const LINK_LIKE: [u32; 3] = [9, 19, 23];
const FONT_SIZE: u32 = 3;

/// A style or paragraph record: type, start, end and the unread rest.
#[derive(Debug, Clone, PartialEq)]
struct Record {
    kind: u32,
    start: u32,
    end: u32,
    rest: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq)]
struct Object {
    /// Stored record; its text index is at `8 + object size`.
    bytes: Vec<u8>,
    at: usize,
}

impl Object {
    /// The object itself, when it is a recording.
    fn data(&self) -> Option<&[u8]> {
        let size = rd_u32(&self.bytes, 0)? as usize;
        (rd_u32(&self.bytes, 4)? == u32::from(crate::voice::OBJECT_TYPE))
            .then(|| self.bytes.get(8..size.checked_add(8)?))?
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Common {
    units: Vec<u16>,
    spans: Vec<Record>,
    paragraphs: Vec<Record>,
    /// Four margins and the gravity.
    margins: Vec<u8>,
    sections: Option<Vec<(i32, i32)>>,
    object_flags: Option<[u8; 8]>,
    objects: Vec<Object>,
    tail: Vec<u8>,
}

fn take(b: &[u8], at: &mut usize, n: usize) -> Result<Vec<u8>> {
    let end = at.checked_add(n).ok_or(BAD)?;
    let out = b.get(*at..end).ok_or(BAD)?.to_vec();
    *at = end;
    Ok(out)
}

fn read_u32(b: &[u8], at: &mut usize) -> Result<u32> {
    let v = rd_u32(b, *at).ok_or(BAD)?;
    *at += 4;
    Ok(v)
}

fn read_u16(b: &[u8], at: &mut usize) -> Result<u16> {
    let v = rd_u16(b, *at).ok_or(BAD)?;
    *at += 2;
    Ok(v)
}

fn records(b: &[u8], at: &mut usize) -> Result<Vec<Record>> {
    let n = read_u32(b, at)?;
    let mut out = Vec::new();
    for _ in 0..n {
        let size = usize::from(read_u16(b, at)?);
        let r = take(b, at, size)?;
        out.push(Record {
            kind: rd_u32(&r, 0).ok_or(BAD)?,
            start: rd_u32(&r, 4).ok_or(BAD)?,
            end: rd_u32(&r, 8).ok_or(BAD)?,
            rest: r[12..].to_vec(),
        });
    }
    Ok(out)
}

fn write_records(out: &mut Vec<u8>, list: &[Record]) {
    out.extend((list.len() as u32).to_le_bytes());
    for r in list {
        out.extend((12 + r.rest.len() as u16).to_le_bytes());
        for v in [r.kind, r.start, r.end] {
            out.extend(v.to_le_bytes());
        }
        out.extend(&r.rest);
    }
}

impl Common {
    /// What Samsung Notes stores for a text without any formatting.
    fn empty() -> Self {
        let mut margins = Vec::new();
        for v in [16.0f32, 10.0, 16.0, 10.0] {
            margins.extend(v.to_le_bytes());
        }
        margins.push(0);
        Self {
            margins,
            sections: Some(Vec::new()),
            object_flags: Some([0; 8]),
            ..Self::default()
        }
    }

    fn parse(b: &[u8]) -> Result<Self> {
        let at = &mut 0;
        let n = read_u32(b, at)? as usize;
        let units = take(b, at, n.checked_mul(2).ok_or(BAD)?)?
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let spans = records(b, at)?;
        let paragraphs = records(b, at)?;
        let margins = take(b, at, 17)?;
        let mut c = Self {
            units,
            spans,
            paragraphs,
            margins,
            ..Self::default()
        };
        if b.len() - *at >= 2 {
            let n = read_u16(b, at)?;
            let mut list = Vec::new();
            for _ in 0..n {
                list.push((read_u32(b, at)? as i32, read_u32(b, at)? as i32));
            }
            c.sections = Some(list);
        }
        if b.len() - *at >= 8 {
            let flags: [u8; 8] = take(b, at, 8)?.try_into().map_err(|_| BAD)?;
            c.object_flags = Some(flags);
            if flags[0] & 1 != 0 {
                let n = read_u32(b, at)?;
                for _ in 0..n {
                    let size = read_u32(b, at)? as usize;
                    let bytes = take(b, at, size)?;
                    let index = (rd_u32(&bytes, 0).ok_or(BAD)? as usize)
                        .checked_add(8)
                        .ok_or(BAD)?;
                    let at = rd_u32(&bytes, index).ok_or(BAD)? as usize;
                    c.objects.push(Object { bytes, at });
                }
            }
        }
        c.tail = b[*at..].to_vec();
        Ok(c)
    }

    fn write(&self) -> Vec<u8> {
        let mut out = (self.units.len() as u32).to_le_bytes().to_vec();
        out.extend(self.units.iter().flat_map(|u| u.to_le_bytes()));
        write_records(&mut out, &self.spans);
        write_records(&mut out, &self.paragraphs);
        out.extend(&self.margins);
        if let Some(list) = &self.sections {
            out.extend((list.len() as u16).to_le_bytes());
            for (start, len) in list {
                out.extend(start.to_le_bytes());
                out.extend(len.to_le_bytes());
            }
        }
        if let Some(flags) = &self.object_flags {
            out.extend(flags);
            if flags[0] & 1 != 0 {
                out.extend((self.objects.len() as u32).to_le_bytes());
                for o in &self.objects {
                    let mut bytes = o.bytes.clone();
                    let index = rd_u32(&bytes, 0).unwrap_or(0) as usize + 8;
                    bytes[index..index + 4].copy_from_slice(&(o.at as u32).to_le_bytes());
                    out.extend((bytes.len() as u32).to_le_bytes());
                    out.extend(bytes);
                }
            }
        }
        out.extend(&self.tail);
        out
    }

    fn is_break(u: u16) -> bool {
        u == 10 || u == 13
    }

    fn breaks(units: &[u16]) -> u32 {
        units.iter().filter(|u| Self::is_break(**u)).count() as u32
    }

    /// Replaces the characters in `range` with `new`.
    fn replace(&mut self, range: Range<usize>, new: &[u16]) -> Result<()> {
        let (a, b) = (range.start, range.end);
        if self.objects.iter().any(|o| o.at >= a && o.at < b) {
            return Err(TextError::RemovesObject);
        }
        let old = &self.units;
        // The character whose style new text takes: the first one replaced, else the
        // one before it, or the one after it at the start of a line.
        let brk = |i: usize| old.get(i).is_none_or(|u| Self::is_break(*u));
        let like = if b > a {
            Some(a)
        } else if a > 0 && !brk(a - 1) {
            Some(a - 1)
        } else if !brk(a) {
            Some(a)
        } else {
            // Only line breaks around it.
            a.checked_sub(1).or((a < old.len()).then_some(a))
        };

        // Paragraph records count lines, so work out which lines are replaced.
        let first = Self::breaks(&old[..a]);
        let last = Self::breaks(&old[..b]);
        let added = Self::breaks(new);
        let line_start = |i: usize| i == 0 || Self::is_break(old[i - 1]);
        let whole_lines = b > a && new.is_empty() && line_start(a) && line_start(b);
        let lines = if whole_lines {
            Edit::new(first, last, 0, None)
        } else {
            Edit::new(first + 1, last + 1, added, Some(first))
        };
        let mut paragraphs = Vec::with_capacity(self.paragraphs.len());
        for p in &self.paragraphs {
            let Some((start, end)) = lines.apply(p.start, p.end, true) else {
                continue;
            };
            // Samsung Notes writes one record per line.
            if p.end == p.start + 1 && end > start + 1 {
                paragraphs.extend((start..end).map(|s| Record {
                    start: s,
                    end: s + 1,
                    ..p.clone()
                }));
            } else {
                paragraphs.push(Record {
                    start,
                    end,
                    ..p.clone()
                });
            }
        }

        let chars = Edit::new(a as u32, b as u32, new.len() as u32, like.map(|i| i as u32));
        let was_empty = old.is_empty();
        let mut spans = Vec::with_capacity(self.spans.len());
        for s in &self.spans {
            let moved = if was_empty && s.end == 0 {
                Some((0, new.len() as u32))
            } else {
                chars.apply(s.start, s.end, !LINK_LIKE.contains(&s.kind))
            };
            let moved = moved.or_else(|| {
                // Emptied text keeps its size for what is typed next.
                (s.kind == FONT_SIZE && new.is_empty() && b - a == old.len()).then_some((0, 0))
            });
            if let Some((start, end)) = moved {
                spans.push(Record {
                    start,
                    end,
                    ..s.clone()
                });
            }
        }

        if let Some(sections) = &mut self.sections {
            let mut placed = new.is_empty();
            for (start, len) in sections.iter_mut() {
                let (Ok(s), Ok(l)) = (u32::try_from(*start), u32::try_from(*len)) else {
                    continue; // a page without text
                };
                placed |= chars.covers(s, s + l);
                let (s, e) = chars.apply(s, s + l, true).unwrap_or((a as u32, a as u32));
                (*start, *len) = (s as i32, (e - s) as i32);
            }
            if !placed {
                // Text outside every page's part joins the page before it.
                let end = (a + new.len()) as i32;
                match sections
                    .iter_mut()
                    .rev()
                    .find(|s| (0..=a as i32).contains(&s.0))
                {
                    Some(s) => s.1 = s.1.max(end - s.0),
                    None => {
                        if let Some(first) = sections.first_mut() {
                            *first = (0, end);
                        }
                    }
                }
            }
        }
        for o in &mut self.objects {
            if o.at >= b {
                o.at = o.at - b + a + new.len();
            }
        }
        self.spans = spans;
        self.paragraphs = paragraphs;
        self.units.splice(range, new.iter().copied());
        Ok(())
    }
}

/// Replaces positions `a..b` with `n` new ones and moves ranges to match.
struct Edit {
    a: u32,
    b: u32,
    n: u32,
    /// New positions join the ranges that hold this one.
    like: Option<u32>,
}

impl Edit {
    fn new(a: u32, b: u32, n: u32, like: Option<u32>) -> Self {
        Self { a, b, n, like }
    }

    fn covers(&self, start: u32, end: u32) -> bool {
        self.like.is_some_and(|i| start <= i && i < end)
    }

    fn apply(&self, start: u32, end: u32, extends: bool) -> Option<(u32, u32)> {
        let after = |p: u32| p - self.b + self.a + self.n;
        if start >= end {
            let p = match start {
                p if p >= self.b => after(p),
                p => p.min(self.a),
            };
            return Some((p, p));
        }
        let parts = [
            (start < self.a).then(|| (start, end.min(self.a))),
            (self.n > 0 && extends && self.covers(start, end)).then_some((self.a, self.a + self.n)),
            (end > self.b).then(|| (after(start.max(self.b)), after(end))),
        ];
        parts
            .into_iter()
            .flatten()
            .reduce(|x, y| (x.0.min(y.0), x.1.max(y.1)))
    }
}

/// A serialized title or body object, split around its text.
struct TextObject {
    /// Everything before the text block's size field.
    head: Vec<u8>,
    /// Where the size of the frame that holds the text is.
    frame: usize,
    common: Common,
    tail: Vec<u8>,
}

impl TextObject {
    fn parse(b: &[u8]) -> Result<Self> {
        let mut at = 0;
        for _ in 0..2 {
            at += rd_u32(b, at).filter(|s| *s >= 12).ok_or(BAD)? as usize;
        }
        let frame = at;
        let size = rd_u32(b, frame).ok_or(BAD)? as usize;
        let data = frame
            .checked_add(size)
            .and_then(|end| b.get(frame..end))
            .ok_or(BAD)?;
        if rd_u16(data, 4) != Some(7) {
            return Err(BAD);
        }
        let flexible = rd_u32(data, 6).ok_or(BAD)? as usize;
        let properties = usize::from(*data.get(10).ok_or(BAD)?);
        let fields = 11 + properties;
        let mask = *data.get(fields).ok_or(BAD)?;
        let first = *data.get(fields + 1).filter(|_| mask > 0).ok_or(BAD)?;
        let mut head = b[..frame].to_vec();
        if first & 1 != 0 {
            if flexible < fields + 1 + usize::from(mask) {
                return Err(BAD);
            }
            let len = rd_u32(data, flexible).ok_or(BAD)? as usize;
            let start = flexible + 4;
            let end = start.checked_add(len).ok_or(BAD)?;
            let common = Common::parse(data.get(start..end).ok_or(BAD)?)?;
            head.extend(&data[..flexible]);
            return Ok(Self {
                head,
                frame,
                common,
                tail: b[frame + end..].to_vec(),
            });
        }
        // No text stored yet: it goes first in the optional data.
        let start = if flexible == 0 { size } else { flexible };
        let mut frame_head = data.get(..start).ok_or(BAD)?.to_vec();
        frame_head[6..10].copy_from_slice(&(start as u32).to_le_bytes());
        frame_head[fields + 1] |= 1;
        head.extend(frame_head);
        Ok(Self {
            head,
            frame,
            common: Common::empty(),
            tail: b[frame + start..].to_vec(),
        })
    }

    fn write(&self, original: &[u8]) -> Vec<u8> {
        let common = self.common.write();
        let mut out = self.head.clone();
        out.extend((common.len() as u32).to_le_bytes());
        out.extend(common);
        out.extend(&self.tail);
        let size = rd_u32(original, self.frame).unwrap_or(0) as usize;
        let size = size + out.len() - original.len();
        out[self.frame..self.frame + 4].copy_from_slice(&(size as u32).to_le_bytes());
        out
    }
}

/// `note.note` split around its title and body objects.
struct NoteFile<'a> {
    head: &'a [u8],
    title: &'a [u8],
    body: &'a [u8],
    /// Without the final hash.
    tail: &'a [u8],
    /// Where the modification time is; width and height follow it.
    modified: usize,
}

impl<'a> NoteFile<'a> {
    fn parse(b: &'a [u8]) -> Result<Self> {
        let modified = header_times(b).ok_or(BAD)? + 8;
        let at = &mut (modified + 8 + 5 * 4);
        let head = b.get(..*at).ok_or(BAD)?;
        let mut object = || -> Result<&'a [u8]> {
            let size = read_u32(b, at)? as usize;
            let end = at.checked_add(size).ok_or(BAD)?;
            let out = b.get(*at..end).ok_or(BAD)?;
            *at = end;
            Ok(out)
        };
        let title = object()?;
        let body = object()?;
        let end = b.len().checked_sub(32).ok_or(BAD)?;
        let optional = rd_u32(b, 0).ok_or(BAD)? as usize;
        if optional < *at || optional > end || sha256(&b[..end])[..] != b[end..] {
            return Err(BAD);
        }
        Ok(Self {
            head,
            title,
            body,
            tail: &b[*at..end],
            modified,
        })
    }

    fn write(&self, title: &[u8], body: &[u8], now: u64) -> Vec<u8> {
        let mut out = self.head.to_vec();
        for object in [title, body] {
            out.extend((object.len() as u32).to_le_bytes());
            out.extend(object);
        }
        let optional = rd_u32(self.head, 0).unwrap_or(0) as usize + title.len() + body.len()
            - self.title.len()
            - self.body.len();
        out[..4].copy_from_slice(&(optional as u32).to_le_bytes());
        out[self.modified..self.modified + 8].copy_from_slice(&now.to_le_bytes());
        out.extend(self.tail);
        seal(&mut out);
        out
    }
}

fn seal(out: &mut Vec<u8>) {
    let hash = sha256(out);
    out.extend_from_slice(&hash);
}

/// Position of the creation time in `note.note`.
fn header_times(b: &[u8]) -> Option<usize> {
    let mut at = 4;
    at += 1 + usize::from(*b.get(at)?);
    at += 1 + usize::from(*b.get(at)?);
    Some(rd_str16(b, at + 4)?.1 + 4)
}

/// Sets the width and height of a `note.note`; unchanged bytes if they are the same.
pub(crate) fn with_size(bytes: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    let at = header_times(bytes)? + 16;
    let mut out = bytes.to_vec();
    if (rd_u32(bytes, at)?, rd_u32(bytes, at + 4)?) == (width, height) {
        return Some(out);
    }
    if bytes.len() < at + 8 + 32 {
        return None;
    }
    out[at..at + 4].copy_from_slice(&width.to_le_bytes());
    out[at + 4..at + 8].copy_from_slice(&height.to_le_bytes());
    out.truncate(bytes.len() - 32);
    seal(&mut out);
    Some(out)
}

/// The part that differs, as a range of `old` and what replaces it. `cursor` is where
/// the typing ended in `new`, which tells repeated characters apart.
fn difference(old: &[u16], new: &[u16], cursor: Option<usize>) -> (Range<usize>, Range<usize>) {
    let shortest = old.len().min(new.len());
    let same_end = |limit: usize| {
        old.iter()
            .rev()
            .zip(new.iter().rev())
            .take(limit)
            .take_while(|(a, b)| a == b)
            .count()
    };
    let same_start = |limit: usize| {
        old.iter()
            .zip(new)
            .take(limit)
            .take_while(|(a, b)| a == b)
            .count()
    };
    let after_cursor = cursor.and_then(|c| new.len().checked_sub(c));
    let (mut start, mut end) = match after_cursor {
        Some(n) if n <= shortest && same_end(n) == n => (same_start(shortest - n), n),
        _ => {
            let start = same_start(shortest);
            (start, same_end(shortest - start))
        }
    };
    // Never cut an emoji in half.
    if start > 0 && (0xD800..0xDC00).contains(&old[start - 1]) {
        start -= 1;
    }
    if end > 0 && (0xDC00..0xE000).contains(&old[old.len() - end]) {
        end -= 1;
    }
    (start..old.len() - end, start..new.len() - end)
}

fn set_text(object: &[u8], text: &str, cursor: Option<usize>) -> Result<Option<Vec<u8>>> {
    let new: Vec<u16> = text.encode_utf16().collect();
    let mut parsed = TextObject::parse(object)?;
    if parsed.common.units == new {
        return Ok(None);
    }
    let (from, to) = difference(&parsed.common.units, &new, cursor);
    parsed.common.replace(from, &new[to])?;
    Ok(Some(parsed.write(object)))
}

/// Gives a stored `note.note` this title and body, keeping all other formatting.
/// `cursor` is the UTF-16 position in `body` where the last change ended, if known.
pub fn set_note_text(
    bytes: &[u8],
    title: &str,
    body: &str,
    cursor: Option<usize>,
) -> Result<Vec<u8>> {
    let file = NoteFile::parse(bytes)?;
    let new_title = set_text(file.title, title, None)?;
    let new_body = set_text(file.body, body, cursor)?;
    if new_title.is_none() && new_body.is_none() {
        return Ok(bytes.to_vec());
    }
    Ok(file.write(
        new_title.as_deref().unwrap_or(file.title),
        new_body.as_deref().unwrap_or(file.body),
        now_us(),
    ))
}

/// Whether this file's text can be changed without losing its formatting.
pub fn is_supported(bytes: &[u8]) -> bool {
    NoteFile::parse(bytes).is_ok_and(|f| {
        [f.title, f.body].into_iter().all(|object| {
            // Reading and writing it again must give the same bytes back.
            TextObject::parse(object)
                .is_ok_and(|t| t.common == Common::empty() || t.write(object) == object)
        })
    })
}

/// The looks of the body text, as consecutive runs of UTF-16 positions.
pub fn body_styles(bytes: &[u8]) -> Vec<(Range<usize>, TextStyle)> {
    let Some(body) = NoteFile::parse(bytes)
        .and_then(|f| TextObject::parse(f.body))
        .ok()
        .map(|t| t.common)
    else {
        return Vec::new();
    };
    let len = body.units.len();
    let mut cuts = vec![0, len];
    for s in &body.spans {
        cuts.extend([s.start as usize, s.end as usize].map(|p| p.min(len)));
    }
    cuts.sort_unstable();
    cuts.dedup();
    let mut runs: Vec<(Range<usize>, TextStyle)> = cuts
        .windows(2)
        .map(|w| (w[0]..w[1], TextStyle::default()))
        .collect();
    for s in &body.spans {
        // After the interval type comes the value.
        let Some(value) = rd_u32(&s.rest, 4) else {
            continue;
        };
        let on = value & 0xFFFF == 1; // the upper half is not cleared
        let (start, end) = (s.start as usize, s.end as usize);
        for (range, style) in &mut runs {
            if range.start < start || range.end > end {
                continue;
            }
            match s.kind {
                1 => style.color = Some(value),
                FONT_SIZE => {
                    let size = f32::from_bits(value);
                    if size.is_finite() && size > 0.0 {
                        style.size = size;
                    }
                }
                5 => style.bold = on,
                6 => style.italic = on,
                7 => style.underline = on,
                17 => style.background = Some(value),
                20 => style.strikethrough = on,
                _ => {}
            }
        }
    }
    runs
}

/// Titles of the recordings inside the body, by media id.
pub(crate) fn voice_titles(bytes: &[u8]) -> Vec<(u32, String)> {
    let Ok(body) = NoteFile::parse(bytes).and_then(|f| TextObject::parse(f.body)) else {
        return Vec::new();
    };
    let objects = body.common.objects.iter();
    objects
        .filter_map(|o| crate::voice::parse(o.data()?))
        .map(|v| (v.media_id, v.title))
        .collect()
}

/// Renames a recording inside the body.
pub(crate) fn rename_voice(bytes: &[u8], media_id: u32, title: &str) -> Result<Vec<u8>> {
    let file = NoteFile::parse(bytes)?;
    let mut body = TextObject::parse(file.body)?;
    let mut found = false;
    for o in &mut body.common.objects {
        let Some(data) = o.data() else { continue };
        if crate::voice::parse(data).is_none_or(|v| v.media_id != media_id) {
            continue;
        }
        let end = 8 + data.len();
        let new = crate::voice::with_title(data, title).ok_or(BAD)?;
        o.bytes[..4].copy_from_slice(&(new.len() as u32).to_le_bytes());
        o.bytes.splice(8..end, new);
        found = true;
    }
    if !found {
        return Err(BAD);
    }
    Ok(file.write(file.title, &body.write(file.body), now_us()))
}

/// Which part of the body is on each page, in UTF-16 positions.
pub(crate) fn sections(bytes: &[u8]) -> Option<Vec<(i32, i32)>> {
    let file = NoteFile::parse(bytes).ok()?;
    TextObject::parse(file.body).ok()?.common.sections
}

pub(crate) fn set_sections(bytes: &[u8], sections: Vec<(i32, i32)>) -> Result<Vec<u8>> {
    let file = NoteFile::parse(bytes)?;
    let mut body = TextObject::parse(file.body)?;
    body.common.sections = Some(sections);
    Ok(file.write(file.title, &body.write(file.body), now_us()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(kind: u32, start: u32, end: u32) -> Record {
        Record {
            kind,
            start,
            end,
            rest: vec![1],
        }
    }

    fn sample() -> Common {
        // Three lines on two pages; "bold" is bold and the second line is a list item.
        let mut object = 0u32.to_le_bytes().to_vec();
        object.extend(3u32.to_le_bytes());
        object.extend(16u32.to_le_bytes());
        Common {
            units: "a bold word\nitem\u{fffc}\nend".encode_utf16().collect(),
            spans: vec![rec(5, 2, 6), rec(9, 7, 11)],
            paragraphs: vec![rec(6, 0, 1), rec(6, 1, 2), rec(5, 1, 2), rec(6, 2, 3)],
            sections: Some(vec![(0, 12), (12, 9), (-1, 0)]),
            object_flags: Some([1, 0, 0, 0, 0, 0, 0, 0]),
            objects: vec![Object {
                bytes: object,
                at: 16,
            }],
            ..Common::empty()
        }
    }

    fn edit(c: &mut Common, new: &str, cursor: Option<usize>) -> Result<()> {
        let new: Vec<u16> = new.encode_utf16().collect();
        let (from, to) = difference(&c.units, &new, cursor);
        c.replace(from, &new[to])
    }

    fn ranges(list: &[Record], kind: u32) -> Vec<(u32, u32)> {
        list.iter()
            .filter(|r| r.kind == kind)
            .map(|r| (r.start, r.end))
            .collect()
    }

    #[test]
    fn stored_bytes_are_read_and_written_unchanged() {
        let c = sample();
        assert_eq!(Common::parse(&c.write()).unwrap(), c);
    }

    #[test]
    fn typing_after_bold_text_stays_bold_and_moves_the_rest() {
        let mut c = sample();
        edit(&mut c, "a boldly word\nitem\u{fffc}\nend", None).unwrap();
        assert_eq!(ranges(&c.spans, 5), [(2, 8)]);
        assert_eq!(ranges(&c.spans, 9), [(9, 13)]);
        assert_eq!(c.sections, Some(vec![(0, 14), (14, 9), (-1, 0)]));
        assert_eq!(c.objects[0].at, 18);
        assert_eq!(c.write().len(), sample().write().len() + 4);
    }

    #[test]
    fn a_link_does_not_grow_when_typing_after_it() {
        let mut c = sample();
        edit(&mut c, "a bold word!\nitem\u{fffc}\nend", None).unwrap();
        assert_eq!(ranges(&c.spans, 9), [(7, 11)]);
    }

    #[test]
    fn a_new_line_copies_the_list_item_it_was_typed_in() {
        let mut c = sample();
        // Enter at the end of the list item; the cursor is at the start of the new line.
        edit(&mut c, "a bold word\nitem\u{fffc}\n\nend", Some(18)).unwrap();
        assert_eq!(ranges(&c.paragraphs, 5), [(1, 2), (2, 3)]);
        assert_eq!(ranges(&c.paragraphs, 6), [(0, 1), (1, 2), (2, 3), (3, 4)]);
        assert_eq!(c.sections, Some(vec![(0, 12), (12, 10), (-1, 0)]));
    }

    #[test]
    fn deleting_a_whole_line_removes_its_paragraph_only() {
        let mut c = sample();
        edit(&mut c, "item\u{fffc}\nend", Some(0)).unwrap();
        assert_eq!(ranges(&c.paragraphs, 5), [(0, 1)]);
        assert_eq!(ranges(&c.paragraphs, 6), [(0, 1), (1, 2)]);
        assert!(c.spans.is_empty());
        assert_eq!(c.sections, Some(vec![(0, 0), (0, 9), (-1, 0)]));
        assert_eq!(c.objects[0].at, 4);
    }

    #[test]
    fn objects_inside_the_text_cannot_be_deleted_by_accident() {
        let mut c = sample();
        assert_eq!(
            edit(&mut c, "a bold word\nitem\nend", None),
            Err(TextError::RemovesObject)
        );
        assert_eq!(c, sample());
    }

    #[test]
    fn emptied_text_can_be_typed_again() {
        let mut c = sample();
        c.objects.clear();
        c.object_flags = Some([0; 8]);
        c.spans.push(rec(3, 0, 21));
        edit(&mut c, "", None).unwrap();
        assert_eq!(ranges(&c.spans, 3), [(0, 0)]);
        edit(&mut c, "hola", None).unwrap();
        assert_eq!(ranges(&c.spans, 3), [(0, 4)]);
        assert_eq!(c.sections.unwrap()[0], (0, 4));
    }

    #[test]
    fn text_with_blank_lines_or_loose_ends_keeps_its_pages() {
        let mut c = sample();
        edit(&mut c, "\n\na bold word\nitem\u{fffc}\nend", Some(2)).unwrap();
        edit(&mut c, "hi\n\na bold word\nitem\u{fffc}\nend", Some(2)).unwrap();
        assert_eq!(c.sections, Some(vec![(0, 16), (16, 9), (-1, 0)]));
        // The stored parts end before the text does.
        let mut c = sample();
        c.sections = Some(vec![(0, 12), (12, 5), (-1, 0)]);
        edit(&mut c, "a bold word\nitem\u{fffc}\nend!", None).unwrap();
        assert_eq!(c.sections, Some(vec![(0, 12), (12, 10), (-1, 0)]));
    }

    #[test]
    fn emoji_are_replaced_whole() {
        let old: Vec<u16> = "x😀y".encode_utf16().collect();
        let new: Vec<u16> = "x😁y".encode_utf16().collect();
        assert_eq!(difference(&old, &new, None), (1..3, 1..3));
    }
}
