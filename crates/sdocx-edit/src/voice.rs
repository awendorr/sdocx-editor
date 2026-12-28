//! Voice recordings: object type 10, which refers to an audio file in `media/`.
//!
//! The same record is used for a recording placed on a page and for one inside the
//! typed text: a common object base, then
//! `u32 size, u16 type (10), u32 property offset, flags, u8 len, property mask`
//! and the masked properties `u32 media id, title, "HH:MM:SS"`.

use std::sync::Arc;

use crate::bin::{Buf, rd_str16, rd_u16, rd_u32};
use crate::model::{RawObject, Rect};

pub const OBJECT_TYPE: u8 = 10;
/// Bytes before the payload of a page object: type, child count and size.
const OBJECT_HEADER: usize = 7;
/// Offset of the rectangle (four `f64`) inside the common object base.
const RECT_OFFSET: usize = 68;

/// Audio file extensions that belong to recordings. These files are already compressed.
pub const AUDIO_EXTS: &[&str] = &["m4a", "mp3", "3gp", "3ga", "amr", "aac", "wav", "ogg"];

pub fn is_audio_file(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, e)| AUDIO_EXTS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// A media file that is already compressed and never drawn: by its name, or by its
/// content, because Samsung Notes sometimes stores a recording without an extension.
pub(crate) fn is_audio(name: &str, data: &[u8]) -> bool {
    is_audio_file(name) || data.get(4..8) == Some(b"ftyp")
}

/// Extension for a recording saved as a separate file.
pub fn extension(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((_, e)) if is_audio_file(name) => e,
        _ => "m4a",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceInfo {
    pub media_id: u32,
    pub title: String,
    pub duration: Option<u32>,
}

/// Reads a voice object's payload (the base record followed by the voice record).
pub fn parse(payload: &[u8]) -> Option<VoiceInfo> {
    let at = rd_u32(payload, 0)? as usize;
    let size = rd_u32(payload, at)? as usize;
    let rec = payload.get(at..at.checked_add(size)?)?;
    if rd_u16(rec, 4)? != u16::from(OBJECT_TYPE) {
        return None;
    }
    let mut pos = rd_u32(rec, 6)? as usize;
    let flags_len = *rec.get(10)? as usize;
    // The media id, title and duration are the lowest bits of the property mask.
    let mask = *rec.get(12 + flags_len)?;
    if mask & 1 == 0 {
        return None;
    }
    let media_id = rd_u32(rec, pos)?;
    pos += 4;
    let mut title = String::new();
    if mask & 2 != 0 {
        (title, pos) = rd_str16(rec, pos)?;
    }
    let duration = if mask & 4 != 0 {
        parse_duration(&rd_str16(rec, pos)?.0)
    } else {
        None
    };
    Some(VoiceInfo {
        media_id,
        title,
        duration,
    })
}

/// Payload of a page's raw object record.
pub(crate) fn payload(raw: &RawObject) -> &[u8] {
    raw.bytes.get(OBJECT_HEADER..).unwrap_or_default()
}

pub(crate) fn record(media_id: u32, title: &str, seconds: u32) -> Vec<u8> {
    let mut b = Buf::new();
    b.u32(0)
        .u16(u16::from(OBJECT_TYPE))
        .u32(15)
        .bytes(&[1, 0, 2, 0x07, 0])
        .u32(media_id)
        .str16(title)
        .str16(&format_duration(seconds));
    let len = b.len() as u32;
    b.put_u32_at(0, len);
    b.into_inner()
}

/// The same payload with another title; every other field is kept.
pub(crate) fn with_title(payload: &[u8], title: &str) -> Option<Vec<u8>> {
    parse(payload)?;
    let at = rd_u32(payload, 0)? as usize;
    let size = rd_u32(payload, at)? as usize;
    let mask_at = at + 12 + usize::from(*payload.get(at + 10)?);
    let start = at + rd_u32(payload, at + 6)? as usize + 4; // after the media id
    let end = if payload.get(mask_at)? & 2 != 0 {
        rd_str16(payload, start)?.1
    } else {
        start
    };
    if end > at + size {
        return None;
    }
    let mut text = Buf::new();
    text.str16(title);
    let mut out = payload.to_vec();
    out.splice(start..end, text.into_inner());
    out[mask_at] |= 2;
    let size = (size + out.len() - payload.len()) as u32;
    out[at..at + 4].copy_from_slice(&size.to_le_bytes());
    Some(out)
}

/// Renames a stored page object. Its hash covers the object's id and time only.
pub(crate) fn rename_raw(raw: &mut RawObject, title: &str) -> bool {
    let old = payload(raw);
    let Some(new) = with_title(old, title) else {
        return false;
    };
    let Some(size) = rd_u32(&raw.bytes, 3) else {
        return false;
    };
    let size = (size as usize + new.len() - old.len()) as u32;
    let mut bytes = raw.bytes[..OBJECT_HEADER].to_vec();
    bytes[3..7].copy_from_slice(&size.to_le_bytes());
    bytes.extend(new);
    raw.bytes = Arc::new(bytes);
    true
}

/// Moves a stored object by editing only its rectangle, so every other field is kept.
/// The stored hash covers the object's id and time, not its position.
pub(crate) fn move_raw(raw: &mut RawObject, from: Rect, to: Rect) -> bool {
    let at = OBJECT_HEADER + RECT_OFFSET;
    let Some(old) = raw.bytes.get(at..at + 32) else {
        return false;
    };
    let same = [from.left, from.top, from.right, from.bottom]
        .into_iter()
        .zip(old.as_chunks::<8>().0)
        .all(|(v, b)| (f64::from_le_bytes(*b) as f32 - v).abs() < 0.01);
    if !same {
        return false;
    }
    let bytes = Arc::make_mut(&mut raw.bytes);
    for (i, v) in [to.left, to.top, to.right, to.bottom]
        .into_iter()
        .enumerate()
    {
        bytes[at + i * 8..at + i * 8 + 8].copy_from_slice(&f64::from(v).to_le_bytes());
    }
    true
}

/// `HH:MM:SS`, as Samsung Notes stores it.
pub fn format_duration(seconds: u32) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

fn parse_duration(text: &str) -> Option<u32> {
    text.split(':').try_fold(0u32, |t, part| {
        t.checked_mul(60)?.checked_add(part.trim().parse().ok()?)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(format_duration(9138), "02:32:18");
        assert_eq!(parse_duration("02:32:18"), Some(9138));
        assert_eq!(parse_duration("43:27"), Some(2607));
        assert_eq!(parse_duration("x"), None);
        assert_eq!(parse_duration("99999999:00:00"), None);
    }

    #[test]
    fn records_round_trip_and_damage_is_not_a_panic() {
        let mut p = 4u32.to_le_bytes().to_vec();
        p.extend(record(7, "Grabación ñ", 61));
        assert_eq!(
            parse(&p),
            Some(VoiceInfo {
                media_id: 7,
                title: "Grabación ñ".into(),
                duration: Some(61)
            })
        );
        let renamed = with_title(&p, "Clase del lunes").unwrap();
        let mut expected = 4u32.to_le_bytes().to_vec();
        expected.extend(record(7, "Clase del lunes", 61));
        assert_eq!(renamed, expected);
        for n in 0..p.len() {
            assert_eq!(with_title(&p[..n], "a"), None);
            assert_eq!(parse(&p[..n]), None);
        }
        for i in 0..p.len() {
            let mut q = p.clone();
            q[i] = 0xFF;
            let _ = parse(&q);
        }
    }

    #[test]
    fn audio_names() {
        assert!(is_audio_file("0@231102_191838_837.M4A"));
        assert!(!is_audio_file("1@page_0000036.spi"));
        assert!(!is_audio_file("m4a"));
        assert_eq!(extension("0@a.mp3"), "mp3");
        assert_eq!(extension("1@2.- Clase 4_2_25"), "m4a");
        assert!(is_audio("1@2.- Clase 4_2_25", b"\0\0\0\x18ftypmp42"));
        assert!(!is_audio("1@a.jpg", b"\xFF\xD8\xFF"));
    }
}
