//! Voice recordings: adding, moving, deleting and keeping them.

use std::io::Read;
use std::sync::Arc;

use sdocx_edit::*;

fn mushroom() -> Vec<u8> {
    std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/mushroom.sdocx"
    ))
    .unwrap()
}

/// Stands in for an audio file; this crate never decodes it.
fn audio(seed: u8) -> Arc<Vec<u8>> {
    Arc::new((0..5000u32).map(|i| (i % 251) as u8 ^ seed).collect())
}

fn voice(title: &str, data: Arc<Vec<u8>>) -> Element {
    Element::Voice(Voice {
        rect: Rect::new(45.0, 100.0, 900.0, 240.0),
        title: title.into(),
        duration: Some(3725),
        data,
        name: "261227_101010_000.m4a".into(),
        raw: None,
        source_bind_id: None,
    })
}

fn save_and_open(note: &Note) -> (Vec<u8>, Note) {
    let bytes = save_bytes(note).unwrap().0;
    let r = verify_bytes(&bytes).unwrap();
    assert_eq!(r.mismatched_hashes, 0, "{:?}", r.diagnostics);
    let note = open_bytes(&bytes).unwrap();
    (bytes, note)
}

fn audio_entries(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    (0..zip.len())
        .filter_map(|i| {
            let mut f = zip.by_index(i).unwrap();
            let name = f.name().to_owned();
            if !name.ends_with(".m4a") {
                return None;
            }
            assert_eq!(f.compression(), zip::CompressionMethod::Stored);
            let mut data = Vec::new();
            f.read_to_end(&mut data).unwrap();
            Some((name, data))
        })
        .collect()
}

fn with_two_recordings() -> (Vec<u8>, Note) {
    let mut note = open_bytes(&mushroom()).unwrap();
    for (title, seed) in [("Grabación 1", 1), ("Kayıt 2", 2)] {
        note.pages[0].elements.push(voice(title, audio(seed)));
    }
    note.pages[0].dirty = true;
    save_and_open(&note)
}

fn position(note: &Note, title: &str) -> usize {
    note.pages[0]
        .elements
        .iter()
        .position(|e| matches!(e, Element::Voice(v) if v.title == title))
        .unwrap()
}

#[test]
fn added_recordings_are_read_back() {
    let before = open_bytes(&mushroom()).unwrap();
    let (bytes, note) = with_two_recordings();
    assert_eq!(
        note.pages[0].elements.len(),
        before.pages[0].elements.len() + 2
    );
    let list = note.recordings();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].title, "Grabación 1");
    assert_eq!(list[1].title, "Kayıt 2");
    assert_eq!(list[1].duration, Some(3725));
    assert_eq!(list[0].data, audio(1));
    assert_eq!(list[1].data, audio(2));
    assert!(matches!(list[0].place, RecordingPlace::Page(0, _)));
    assert_eq!(audio_entries(&bytes).len(), 2);
    // A recording is not reported as something that cannot be edited.
    assert_eq!(note.warnings, before.warnings);
}

#[test]
fn a_new_note_can_hold_a_recording() {
    let mut note = Note::new();
    note.pages[0].elements.push(voice("Nueva", audio(3)));
    let (_, note) = save_and_open(&note);
    assert_eq!(note.recordings()[0].data, audio(3));
}

#[test]
fn moving_a_recording_changes_only_its_position() {
    let (_, mut note) = with_two_recordings();
    let i = position(&note, "Kayıt 2");
    let old = note.pages[0].elements[i].raw().unwrap().clone();
    note.pages[0].elements[i].translate(10.0, 300.0);
    note.pages[0].dirty = true;
    let new = note.pages[0].elements[i].raw().unwrap().clone();
    let changed: Vec<usize> = (0..old.bytes.len())
        .filter(|&i| old.bytes[i] != new.bytes[i])
        .collect();
    assert!(!changed.is_empty() && changed.iter().all(|i| (75..107).contains(i)));
    let (bytes, note) = save_and_open(&note);
    let moved = note.pages[0].elements[position(&note, "Kayıt 2")].bounds();
    assert_eq!((moved.left, moved.top), (55.0, 400.0));
    assert_eq!(note.recordings()[1].data, audio(2));
    assert_eq!(audio_entries(&bytes).len(), 2);
}

#[test]
fn renaming_a_recording_keeps_everything_else() {
    let (_, mut note) = with_two_recordings();
    let r = note.recordings()[1].clone();
    assert!(note.rename_recording(&r, "Clase de griego 😀"));
    let kept = note.pages[0].elements[position(&note, "Clase de griego 😀")].raw();
    assert!(
        kept.is_some(),
        "the original record is edited, not replaced"
    );
    let (bytes, note) = save_and_open(&note);
    let list = note.recordings();
    assert_eq!(list[0].title, "Grabación 1");
    assert_eq!(list[1].title, "Clase de griego 😀");
    assert_eq!(list[1].duration, r.duration);
    assert_eq!(list[1].data, r.data);
    assert_eq!(list[1].place, r.place);
    assert_eq!(audio_entries(&bytes).len(), 2);
}

#[test]
fn deleting_a_recording_removes_its_audio_and_undo_brings_it_back() {
    let (_, mut note) = with_two_recordings();
    let before = note.clone();
    let i = position(&note, "Grabación 1");
    note.pages[0].elements.remove(i);
    note.pages[0].dirty = true;
    let (bytes, saved) = save_and_open(&note);
    let left = audio_entries(&bytes);
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].1, *audio(2));
    assert_eq!(saved.recordings().len(), 1);

    // Undo after saving: the old pages with the newly saved file as their source.
    let mut undone = saved;
    undone.pages = before.pages;
    undone.pages[0].dirty = true;
    let (bytes, undone) = save_and_open(&undone);
    assert_eq!(audio_entries(&bytes).len(), 2);
    let list = undone.recordings();
    assert_eq!(list[0].title, "Grabación 1");
    assert_eq!(list[0].data, audio(1));
    assert_eq!(list[1].data, audio(2));
}

#[test]
fn other_edits_keep_recordings_unchanged() {
    let (_, mut note) = with_two_recordings();
    let raw = note.pages[0].elements[position(&note, "Kayıt 2")]
        .raw()
        .unwrap()
        .bytes
        .clone();
    note.pages[0].elements.push(Element::Text(TextBox {
        rect: Rect::new(10.0, 10.0, 400.0, 90.0),
        text: "hola".into(),
        font_size: 12.0,
        color: 0xFF00_0000,
        raw: None,
    }));
    note.pages[0].dirty = true;
    let (_, note) = save_and_open(&note);
    let again = note.pages[0].elements[position(&note, "Kayıt 2")]
        .raw()
        .unwrap();
    assert_eq!(raw, again.bytes);
    assert_eq!(note.recordings()[1].data, audio(2));
}

#[test]
fn pages_with_recordings_are_drawn() {
    let before = open_bytes(&mushroom()).unwrap();
    let (_, note) = with_two_recordings();
    for mode in [RenderMode::Full, RenderMode::Underlay] {
        let drawn = |n: &Note| -> Vec<usize> {
            let pages = render_svgs(n, mode).unwrap();
            pages.iter().map(|p| p.page).collect()
        };
        assert_eq!(drawn(&note), drawn(&before));
    }
}
