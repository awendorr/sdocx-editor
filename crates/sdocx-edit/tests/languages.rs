//! Messages follow the selected language, also for a note that is already open.
//! Kept in its own file because the language is shared by the whole program.

use sdocx_edit::i18n::{Lang, set_language};
use sdocx_edit::{Error, ObjectKind, Warning, open_bytes};

#[test]
fn messages_follow_the_selected_language() {
    let warning = Warning::NotEditable(vec![(ObjectKind::Table, 2), (ObjectKind::Voice, 1)]);
    let unreadable = open_bytes(b"not a zip").err().unwrap();
    assert!(matches!(unreadable, Error::Format(_)));
    for (lang, items, locked, file) in [
        (
            Lang::English,
            "table: 2, voice recording: 1",
            "locked",
            "File error",
        ),
        (
            Lang::Spanish,
            "grabación de voz: 1, tabla: 2",
            "bloqueada",
            "Error de archivo",
        ),
        (
            Lang::Turkish,
            "1 ses kaydı, 2 tablo",
            "kilitli",
            "Dosya hatası",
        ),
    ] {
        set_language(lang);
        assert!(warning.to_string().contains(items), "{warning}");
        assert!(Error::Encrypted.to_string().contains(locked));
        let io = Error::from(std::io::Error::other("disk"));
        assert_eq!(io.to_string(), format!("{file}: disk"));
    }
}
