//! Editing the note's typed text directly on the page.

use std::ops::Range;

use super::*;
use egui::text::{CCursor, CCursorRange, LayoutJob, TextFormat};
use sdocx_edit::text::{TextError, TextStyle, body_styles};

/// The part of the typed text that is on one page, while it is being edited.
pub(super) struct BodyEdit {
    pub page: usize,
    /// Byte range of [`Note::body`].
    range: Range<usize>,
    /// Top left corner and width, in page units.
    left: f32,
    top: f32,
    width: f32,
    /// Height of a line relative to its font size.
    leading: f32,
    /// Styles by character of the edited part.
    styles: Vec<(Range<usize>, TextStyle)>,
    /// Page position that was clicked, to put the cursor there.
    click: Option<[f32; 2]>,
    changed: bool,
    /// Height of the text as last drawn, in page units.
    height: f32,
}

fn font(style: &TextStyle, size: f32) -> FontId {
    let name = match (style.bold, style.italic) {
        (false, false) => "note",
        (true, false) => "note-bold",
        (false, true) => "note-italic",
        (true, true) => "note-bold-italic",
    };
    FontId::new(size, egui::FontFamily::Name(name.into()))
}

/// Adds the fonts that the page renderer uses.
pub(super) fn add_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let fallback = fonts.families[&egui::FontFamily::Proportional].clone();
    let files: [(&str, &'static [u8]); 4] = [
        (
            "note",
            include_bytes!("../../../../vendor/sdocx/assets/fonts/Roboto-Regular.ttf"),
        ),
        (
            "note-bold",
            include_bytes!("../../../../vendor/sdocx/assets/fonts/Roboto-Bold.ttf"),
        ),
        (
            "note-italic",
            include_bytes!("../../../../vendor/sdocx/assets/fonts/Roboto-Italic.ttf"),
        ),
        (
            "note-bold-italic",
            include_bytes!("../../../../vendor/sdocx/assets/fonts/Roboto-BoldItalic.ttf"),
        ),
    ];
    for (name, bytes) in files {
        fonts
            .font_data
            .insert(name.into(), Arc::new(egui::FontData::from_static(bytes)));
        let mut list = vec![name.to_owned()];
        list.extend(fallback.iter().cloned());
        fonts
            .families
            .insert(egui::FontFamily::Name(name.into()), list);
    }
    ctx.set_fonts(fonts);
}

impl EditorApp {
    /// Whether this point of a page is on typed text.
    pub(super) fn on_body_text(&self, pi: usize, p: [f32; 2]) -> bool {
        let page = &self.note.pages[pi];
        !self.note.text_locked()
            && self.textures.get(&page.id).is_some_and(|t| {
                let left = t.lines.iter().map(|l| l.left).fold(f32::MAX, f32::min);
                p[0] >= left - 20.0
                    && p[0] <= page.width as f32 - left + 20.0
                    && t.lines.iter().any(|l| p[1] >= l.top && p[1] < l.bottom)
            })
    }

    pub(super) fn start_body_edit(&mut self, pi: usize, click: [f32; 2]) {
        self.finish_text_edit();
        let page = &self.note.pages[pi];
        let Some(lines) = self.textures.get(&page.id).map(|t| &t.lines) else {
            return;
        };
        let (Some(first), Some(last)) = (lines.first(), lines.last()) else {
            return;
        };
        let body = &self.note.body;
        let byte = |c: usize| body.char_indices().nth(c).map_or(body.len(), |(i, _)| i);
        // The stored part of the page also has the line breaks at its ends.
        let stored = self.note.text_on_page(pi).filter(|r| !r.is_empty());
        let (start, end) = match stored {
            Some(r) => (
                byte_of_utf16(body, r.start).max(byte(first.characters.start)),
                byte_of_utf16(body, r.end).max(byte(last.characters.end)),
            ),
            None => (byte(first.characters.start), byte(last.characters.end)),
        };
        let left = lines
            .iter()
            .map(|l| l.left)
            .fold(f32::MAX, f32::min)
            .max(0.0);
        self.selection = None;
        self.editing_body = Some(BodyEdit {
            page: pi,
            range: start..end.max(start),
            left,
            top: first.top,
            width: (page.width as f32 - 2.0 * left).max(100.0),
            leading: ((first.bottom - first.top) / first.font_size.max(1.0)).clamp(1.0, 3.0),
            styles: Vec::new(),
            click: Some(click),
            changed: false,
            height: 0.0,
        });
        self.text_undo_saved = false;
        self.focus_text = true;
        self.update_body_styles();
    }

    fn update_body_styles(&mut self) {
        let Some(edit) = &mut self.editing_body else {
            return;
        };
        let runs = self
            .note
            .stored_text()
            .map(|b| body_styles(b))
            .unwrap_or_default();
        // From UTF-16 positions of the body to characters of the edited part.
        let mut chars = Vec::new();
        let part = &self.note.body[edit.range.clone()];
        let from = self.note.body[..edit.range.start].encode_utf16().count();
        for (i, c) in part.chars().enumerate() {
            chars.extend(std::iter::repeat_n(i, c.len_utf16()));
        }
        let count = part.chars().count();
        let at = |p: usize| chars.get(p.saturating_sub(from)).copied().unwrap_or(count);
        edit.styles = runs
            .into_iter()
            .map(|(r, s)| (at(r.start)..at(r.end), s))
            .filter(|(r, _)| !r.is_empty())
            .collect();
    }

    /// Ends the edit and moves lines that no longer fit to the next page.
    pub(super) fn finish_body_edit(&mut self) {
        let Some(edit) = self.editing_body.take() else {
            return;
        };
        self.text_undo_saved = false;
        if edit.changed {
            self.settle_text(edit.page);
        }
    }

    fn settle_text(&mut self, page: usize) {
        self.unsettled_text = false;
        match model::settle_text(&mut self.note, page) {
            Ok(_) => self.text_version += 1,
            Err(e) => self.errors.push(e.to_string()),
        }
    }

    /// Settles text that was changed in the side panel.
    pub(super) fn settle_drawer_text(&mut self) {
        if self.unsettled_text {
            self.settle_text(0);
        }
    }

    /// Takes over a changed title or body. Puts `before` back if it cannot be done.
    pub(super) fn text_edited(&mut self, before: (String, String), cursor: Option<usize>) -> bool {
        // `cursor` counts characters.
        let cursor = cursor.map(|c| self.note.body.chars().take(c).map(char::len_utf16).sum());
        let undo = Snapshot {
            pages: self.note.pages.clone(),
            title: before.0.clone(),
            body: before.1.clone(),
            text: self.note.stored_text().cloned(),
        };
        match self.note.text_edited(cursor) {
            Ok(()) => {
                // One undo step per edit.
                if !std::mem::replace(&mut self.text_undo_saved, true) {
                    self.push_undo_snapshot(undo);
                }
                self.text_version += 1;
                self.modified = true;
                true
            }
            Err(e) => {
                (self.note.title, self.note.body) = before;
                self.status = match e {
                    TextError::RemovesObject => tr().text_keeps_objects,
                    TextError::Unsupported => tr().text_locked,
                }
                .into();
                false
            }
        }
    }

    pub(super) fn body_editor(
        &mut self,
        ui: &mut egui::Ui,
        to_screen: &dyn Fn(usize, f32, f32) -> Pos2,
        zoom: f32,
        pal: &Palette,
    ) {
        let inv = self.dark_pages();
        let Some(edit) = &self.editing_body else {
            return;
        };
        let pi = edit.page;
        let Some(page) = self.note.pages.get(pi) else {
            self.editing_body = None;
            return;
        };
        let bg = from_argb(page.background | 0xFF00_0000);
        let dark =
            299 * u32::from(bg.r()) + 587 * u32::from(bg.g()) + 114 * u32::from(bg.b()) < 128_000;
        let plain = if dark {
            Color32::WHITE
        } else {
            Color32::from_gray(26)
        };
        let origin = to_screen(pi, edit.left, edit.top);
        let width = edit.width * zoom;
        let bottom = self
            .textures
            .get(&page.id)
            .and_then(|t| t.lines.last())
            .map_or(edit.top, |l| l.bottom);
        // Until the page has been drawn without its text, cover the old text.
        if self
            .textures
            .get(&page.id)
            .is_none_or(|t| !t.key.without_text)
        {
            let r = Rect::from_min_max(
                origin,
                to_screen(pi, edit.left + edit.width, bottom.max(edit.top)),
            );
            ui.painter()
                .rect_filled(r.expand(4.0), CornerRadius::ZERO, ink(inv, bg));
        }

        // Text that has grown past the page moves to the next one when the edit ends.
        if edit.top + edit.height > page.height as f32 {
            let r = Rect::from_min_max(
                to_screen(pi, 0.0, page.height as f32 - 2.0),
                to_screen(pi, page.width as f32, edit.top + edit.height + 20.0),
            );
            ui.painter()
                .rect_filled(r, CornerRadius::ZERO, ink(inv, bg));
        }

        let note = &self.note;
        let (styles, leading) = (&edit.styles, edit.leading);
        let format = |s: &TextStyle| {
            let size = (note.text_size(s.size) * zoom).max(2.0);
            let color = ink(inv, s.color.map_or(plain, |c| from_argb(c | 0xFF00_0000)));
            let line = |on: bool| {
                if on {
                    EStroke::new((size / 14.0).max(1.0), color)
                } else {
                    EStroke::NONE
                }
            };
            TextFormat {
                font_id: font(s, size),
                line_height: Some(size * leading),
                color,
                background: s
                    .background
                    .filter(|c| c >> 24 != 0)
                    .map_or(Color32::TRANSPARENT, |c| ink(inv, from_argb(c))),
                underline: line(s.underline),
                strikethrough: line(s.strikethrough),
                ..Default::default()
            }
        };
        let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap: f32| {
            let text = text.as_str();
            let mut job = LayoutJob::default();
            job.wrap.max_width = wrap;
            let mut done = 0; // characters
            let mut rest = text;
            let mut push = |job: &mut LayoutJob, n: usize, s: &TextStyle| {
                let cut = rest.char_indices().nth(n).map_or(rest.len(), |(i, _)| i);
                if cut > 0 {
                    job.append(&rest[..cut], 0.0, format(s));
                    rest = &rest[cut..];
                }
            };
            for (r, s) in styles {
                push(&mut job, r.end.saturating_sub(done), s);
                done = done.max(r.end);
            }
            let last = styles.last().map(|(_, s)| s.clone()).unwrap_or_default();
            push(&mut job, usize::MAX, &last);
            if job.sections.is_empty() {
                job.append("", 0.0, format(&last));
            }
            ui.fonts_mut(|f| f.layout_job(job))
        };

        let mut text = self.note.body[edit.range.clone()].to_owned();
        let id = Id::NULL.with(("edit-body", pi));
        let area = Rect::from_min_size(origin, Vec2::new(width, 10.0));
        let mut child = ui.new_child(UiBuilder::new().max_rect(area));
        let mut out = egui::TextEdit::multiline(&mut text)
            .id(id)
            .frame(Frame::NONE)
            .margin(Margin::ZERO)
            .desired_width(width)
            .desired_rows(1)
            .layouter(&mut layouter)
            .show(&mut child);
        ui.painter().rect_stroke(
            Rect::from_min_size(out.galley_pos, Vec2::new(width, out.galley.size().y)).expand(6.0),
            CornerRadius::same(4),
            EStroke::new(1.0, pal.accent),
            StrokeKind::Outside,
        );
        let click = self.editing_body.as_mut().and_then(|e| {
            e.height = out.galley.size().y / zoom;
            e.click.take()
        });
        if std::mem::take(&mut self.focus_text) {
            out.response.request_focus();
            if let Some([x, y]) = click {
                let at = out
                    .galley
                    .cursor_from_pos(to_screen(pi, x, y) - out.galley_pos);
                out.state
                    .cursor
                    .set_char_range(Some(CCursorRange::one(CCursor::new(at.index))));
                out.state.store(ui.ctx(), id);
            }
        }
        if !out.response.changed() {
            return;
        }
        let cursor = out.cursor_range.map(|r| usize::from(r.primary.index));
        let Some(edit) = &self.editing_body else {
            return;
        };
        let range = edit.range.clone();
        let old = (self.note.title.clone(), self.note.body.clone());
        self.note.body.replace_range(range.clone(), &text);
        let first = self.note.body[..range.start].chars().count();
        if self.text_edited(old, cursor.map(|c| first + c)) {
            if let Some(edit) = &mut self.editing_body {
                edit.range.end = range.start + text.len();
                edit.changed = true;
            }
            self.update_body_styles();
        }
        ui.ctx().request_repaint();
    }
}

fn byte_of_utf16(text: &str, at: usize) -> usize {
    let mut units = 0;
    for (i, c) in text.char_indices() {
        if units >= at {
            return i;
        }
        units += c.len_utf16();
    }
    text.len()
}
