//! Text shown to the user, in every supported language.
//!
//! Each language has its own file that fills in all of [`Strings`], so a missing
//! translation is a compile error. To add a language, copy `en.rs`, translate it,
//! and add it to [`Lang`]. `{0}`, `{1}`… mark where [`fill`] inserts values.

mod en;
mod es;
mod tr;

use std::fmt::Display;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Lang {
    English,
    Spanish,
    Turkish,
}

impl Lang {
    pub const ALL: [Lang; 3] = [Lang::English, Lang::Spanish, Lang::Turkish];

    /// The language's name in that language.
    pub fn name(self) -> &'static str {
        match self {
            Lang::English => "English",
            Lang::Spanish => "Español",
            Lang::Turkish => "Türkçe",
        }
    }

    /// Picks the language for a system locale such as `es_ES.UTF-8` or `tr-TR`.
    /// Languages without a translation use English.
    pub fn from_locale(locale: &str) -> Lang {
        let code = locale.split(['-', '_', '.', '@']).next().unwrap_or("");
        match code.to_ascii_lowercase().as_str() {
            "es" => Lang::Spanish,
            "tr" => Lang::Turkish,
            _ => Lang::English,
        }
    }

    pub fn strings(self) -> &'static Strings {
        match self {
            Lang::English => &en::EN,
            Lang::Spanish => &es::ES,
            Lang::Turkish => &tr::TR,
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(Lang::English as u8);

/// Sets the language used by [`tr`] in the whole program.
pub fn set_language(lang: Lang) {
    CURRENT.store(lang as u8, Ordering::Relaxed);
}

/// Text in the current language.
pub fn tr() -> &'static Strings {
    let current = CURRENT.load(Ordering::Relaxed);
    Lang::ALL
        .into_iter()
        .find(|l| *l as u8 == current)
        .unwrap_or(Lang::English)
        .strings()
}

/// Replaces `{0}`, `{1}`… in `template`. Inserted values are never expanded again,
/// so a file name containing `{1}` is safe.
pub fn fill(template: &str, args: &[&dyn Display]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let arg = rest.find('}').and_then(|end| {
            let index: usize = rest[1..end].parse().ok()?;
            Some((end, args.get(index)?))
        });
        match arg {
            Some((end, value)) => {
                out.push_str(&value.to_string());
                rest = &rest[end + 1..];
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

macro_rules! strings {
    ($($key:ident,)*) => {
        /// Every text of the program in one language.
        pub struct Strings {
            $(pub $key: &'static str,)*
        }

        impl Strings {
            /// All texts with their names, for checks across languages.
            pub fn entries(&self) -> Vec<(&'static str, &'static str)> {
                vec![$((stringify!($key), self.$key),)*]
            }
        }
    };
}

strings! {
    // File names
    default_file_name,
    default_image_name,
    edited_suffix,
    backup_extension,
    image_filter,
    // Status messages
    opened_status,
    saved_status,
    pages_updated,
    pdf_saved,
    image_added,
    new_note,
    page_cleared,
    // Problems shown by the editor
    reopen_failed,
    save_failed,
    pdf_failed,
    image_read_failed,
    image_decode_failed,
    drop_unsupported,
    // Top bar and menu
    pages,
    title_hint,
    unsaved,
    menu,
    save_tip,
    note_text,
    redo_tip,
    undo_tip,
    open_menu,
    save,
    save_as,
    export_pdf,
    insert_image_menu,
    add_page_after_current,
    delete_this_page,
    preview_as_saved,
    dark_theme,
    dark_pages,
    language_menu,
    language_system,
    about_note,
    about_and_limits,
    quit,
    // Tools
    select_tip,
    pen_tip,
    highlighter_tip,
    eraser_tip,
    text_tip,
    insert_image,
    all_colors,
    custom_color,
    highlighter,
    pen,
    thickness,
    opacity,
    color,
    eraser,
    size,
    eraser_help,
    clear_drawings,
    text,
    text_size,
    select,
    select_help,
    // Drawers and canvas
    add_page,
    add_blank_after,
    delete_page,
    close,
    note_text_help,
    note_text_changed,
    type_text_hint,
    loading,
    type_hint,
    edit,
    smaller,
    larger,
    kept_item,
    kept_item_help,
    delete_tip,
    page_of,
    percent,
    zoom_out_tip,
    zoom_in_tip,
    fit_tip,
    // Dialogs
    save_before_quit,
    save_changes,
    dont_save,
    cancel,
    problem,
    note_counts,
    special_background,
    technical_details,
    about,
    about_intro,
    works_heading,
    works_read,
    works_edit,
    works_untouched,
    works_pdf,
    limits_heading,
    limit_locked,
    limit_pen,
    limit_objects,
    limit_text,
    limit_pdf,
    limit_untested,
    credits,
    // Errors from reading, drawing and writing files
    file_error,
    encrypted,
    zip_failed,
    zip_entry_failed,
    parse_failed,
    preview_failed,
    svg_failed,
    out_of_memory,
    verify_failed,
    hash_mismatch,
    // Warnings about a note
    warn_page_data,
    warn_layers,
    warn_objects,
    object_count,
    text_simplified,
    // Kinds of items that are kept but not editable
    kind_shape,
    kind_line,
    kind_group,
    kind_voice,
    kind_formula,
    kind_table,
    kind_code,
    kind_link,
    kind_video,
    kind_painting,
    kind_attachment,
    kind_text_box,
    kind_image,
    kind_drawing,
    kind_other,
    // Recordings
    recordings,
    no_recordings,
    record,
    recording_now,
    finish_recording,
    discard_recording,
    adding_audio,
    add_audio,
    audio_filter,
    play,
    pause,
    save_audio,
    rename,
    rename_hint,
    rename_failed,
    audio_saved,
    recording_on_page,
    recording_in_text,
    recording_unplaced,
    recording_name,
    recording_added,
    text_locked,
    text_keeps_objects,
    audio_play_failed,
    audio_record_failed,
    audio_read_failed,
    no_microphone,
    ffmpeg_missing,
    finish_recording_first,
    recording_recovered,
    works_audio,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placeholders(s: &str) -> Vec<&str> {
        let mut found: Vec<&str> = s
            .match_indices('{')
            .filter_map(|(i, _)| Some(&s[i..=i + s[i..].find('}')?]))
            .collect();
        found.sort_unstable();
        found
    }

    #[test]
    fn translations_are_complete_and_use_the_same_placeholders() {
        let english = Lang::English.strings().entries();
        for lang in Lang::ALL {
            for ((key, en), (_, text)) in english.iter().zip(lang.strings().entries()) {
                assert!(!text.trim().is_empty(), "{lang:?}: {key} is empty");
                assert_eq!(placeholders(en), placeholders(text), "{lang:?}: {key}");
            }
        }
    }

    #[test]
    fn fill_inserts_values_once() {
        assert_eq!(fill("{1} / {0}", &[&"a", &2]), "2 / a");
        assert_eq!(fill("{0} {1}", &[&"{1}", &"x"]), "{1} x");
        assert_eq!(fill("{ {9} {0}", &[&"ı"]), "{ {9} ı");
    }

    #[test]
    fn locales_choose_a_language() {
        for (locale, lang) in [
            ("es_ES.UTF-8", Lang::Spanish),
            ("es-MX", Lang::Spanish),
            ("tr_TR", Lang::Turkish),
            ("en-GB", Lang::English),
            ("de_DE", Lang::English),
            ("C", Lang::English),
            ("", Lang::English),
        ] {
            assert_eq!(Lang::from_locale(locale), lang, "{locale}");
        }
    }
}
