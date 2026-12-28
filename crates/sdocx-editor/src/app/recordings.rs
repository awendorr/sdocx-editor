//! Voice recordings in the editor: the side panel, the cards on the pages, and the
//! player and recorder behind them.

use std::sync::mpsc::TryRecvError;
use std::time::Duration;

use sdocx_edit::voice::{extension, format_duration};
use sdocx_edit::{Recording, RecordingPlace};

use super::*;
use crate::audio::{self, Player, ReadyRx, Recorder};

/// Size of a new recording's card compared with its page, as Samsung Notes draws it.
const CARD_WIDTH: f32 = 0.911;
const CARD_HEIGHT: f32 = 0.133;

#[derive(Default)]
pub(super) struct Audio {
    player: Option<Player>,
    recorder: Option<Recorder>,
    level: f32,
    /// Audio being read or converted, and the page it goes to.
    incoming: Option<(ReadyRx, String)>,
    /// Copies on disk of recordings that are not in a saved note yet.
    unsaved_files: Vec<PathBuf>,
    /// The recording being renamed, and the name typed so far.
    renaming: Option<(RecordingPlace, String, String)>,
    focus_name: bool,
}

fn temp_dir() -> PathBuf {
    eframe::storage_dir("sdocx-editor")
        .unwrap_or_else(std::env::temp_dir)
        .join("recordings")
}

fn temp_file(extension: &str) -> PathBuf {
    temp_dir().join(format!("{}.{extension}", model::bin::now_us() / 1000))
}

/// Recordings left on disk by a crash. Each is renamed so it is reported only once.
fn recover(dir: &Path) -> Vec<PathBuf> {
    let Ok(files) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    files
        .flatten()
        .filter_map(|f| {
            let name = f.file_name().into_string().ok()?;
            // A file still being written belongs to another open window.
            let age = f.metadata().ok()?.modified().ok()?.elapsed().ok()?;
            if !name.ends_with(".m4a") || name.starts_with("recovered-") || age.as_secs() < 60 {
                return None;
            }
            let to = dir.join(format!("recovered-{name}"));
            std::fs::rename(f.path(), &to).ok().map(|()| to)
        })
        .collect()
}

/// `YYMMDD_HHMMSS_mmm.m4a` (UTC), like the names Samsung Notes gives recordings.
fn media_name(ms: u64) -> String {
    let (days, day_ms) = ((ms / 86_400_000) as i64, ms % 86_400_000);
    // Days to a calendar date (Howard Hinnant's civil_from_days, for dates after 1970).
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let s = day_ms / 1000;
    format!(
        "{:02}{month:02}{day:02}_{:02}{:02}{:02}_{:03}.m4a",
        year % 100,
        s / 3600,
        s / 60 % 60,
        s % 60,
        day_ms % 1000
    )
}

/// A recording's title, or its file name without the number Samsung Notes puts first.
fn title_of(title: &str, name: &str) -> String {
    if title.trim().is_empty() {
        name.split_once('@').map_or(name, |(_, n)| n).to_owned()
    } else {
        title.to_owned()
    }
}

fn clock(d: Duration) -> String {
    format_duration(d.as_secs() as u32)
}

impl EditorApp {
    pub(super) fn report_recovered(&mut self) {
        for f in recover(&temp_dir()) {
            self.errors
                .push(fill(tr().recording_recovered, &[&f.display()]));
        }
    }

    pub(super) fn recording_active(&self) -> bool {
        self.audio.recorder.is_some() || self.audio.incoming.is_some()
    }

    /// Runs every frame: picks up finished audio and keeps times moving.
    pub(super) fn poll_audio(&mut self, ctx: &egui::Context) {
        if self.audio.player.as_ref().is_some_and(Player::finished) {
            self.audio.player = None;
        }
        if let Some(r) = &self.audio.recorder {
            self.audio.level = (self.audio.level * 0.8).max(r.level());
        }
        if self.audio.recorder.is_some() || self.audio.player.as_ref().is_some_and(Player::playing)
        {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        let Some((rx, page)) = &self.audio.incoming else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(String::new()),
        };
        let page = page.clone();
        self.audio.incoming = None;
        match result {
            Ok(ready) => {
                self.audio.unsaved_files.extend(ready.file.clone());
                self.place_recording(&page, ready);
            }
            Err(e) => self.errors.push(fill(tr().audio_read_failed, &[&e])),
        }
    }

    fn place_recording(&mut self, page_id: &str, ready: audio::Ready) {
        self.finish_text_edit();
        let pi = self
            .note
            .pages
            .iter()
            .position(|p| p.id == page_id)
            .unwrap_or(self.current_page.min(self.note.pages.len() - 1));
        let page = &self.note.pages[pi];
        let (pw, ph) = (page.width as f32, page.height as f32);
        let (w, h) = (pw * CARD_WIDTH, pw * CARD_HEIGHT);
        let left = (pw - w) / 2.0;
        let at = |top: f32| model::Rect::new(left, top, left + w, top + h);
        // The first free place from the top, or over other items on a full page.
        let step = h * 0.25;
        let rect = (0..)
            .map(|i| at(ph * 0.04 + i as f32 * step))
            .take_while(|r| r.bottom <= ph)
            .find(|r| !page.elements.iter().any(|e| e.bounds().intersects(r)))
            .unwrap_or_else(|| at(ph * 0.04));
        let number = self.note.recordings().len() + 1;
        // A new recording gets a number as its name, so ask for a better one.
        let unnamed = ready.title.is_none();
        let title = ready
            .title
            .unwrap_or_else(|| fill(tr().recording_name, &[&number]));
        self.push_undo();
        self.note.pages[pi]
            .elements
            .push(Element::Voice(model::Voice {
                rect,
                title,
                duration: Some(ready.seconds),
                data: ready.data,
                name: media_name(model::bin::now_us() / 1000),
                raw: None,
                source_bind_id: None,
            }));
        self.set_tool(Tool::Select);
        self.selection = Some((pi, self.note.pages[pi].elements.len() - 1));
        self.current_page = pi;
        self.scroll_to_page = Some(pi);
        self.page_changed(pi);
        self.status = tr().recording_added.into();
        if unnamed {
            self.start_rename_at(pi, self.note.pages[pi].elements.len() - 1);
        }
    }

    fn start_recording(&mut self) {
        self.audio.player = None;
        self.audio.level = 0.0;
        match Recorder::start(temp_file("m4a")) {
            Ok(r) => self.audio.recorder = Some(r),
            Err(e) => self.errors.push(fill(tr().audio_record_failed, &[&e])),
        }
    }

    fn current_page_id(&self) -> String {
        self.note.pages[self.current_page.min(self.note.pages.len() - 1)]
            .id
            .clone()
    }

    pub(super) fn add_audio_dialog(&mut self) {
        let mut d = rfd::FileDialog::new().add_filter(tr().audio_filter, audio::EXTS);
        if let Some(dir) = &self.settings.last_dir {
            d = d.set_directory(dir);
        }
        if let Some(path) = d.pick_file() {
            self.add_audio_path(path);
        }
    }

    pub(super) fn add_audio_path(&mut self, path: PathBuf) {
        if self.recording_active() {
            self.errors.push(tr().finish_recording_first.into());
            return;
        }
        let temp = temp_file("import");
        if let Some(dir) = temp.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let ctx = self.ctx.clone();
        let rx = audio::import(path, temp, move || ctx.request_repaint());
        self.audio.incoming = Some((rx, self.current_page_id()));
        self.show_recordings = true;
        self.show_body = false;
    }

    pub(super) fn toggle_play(&mut self, data: &Arc<Vec<u8>>, known: Option<u32>) {
        if let Some(p) = &self.audio.player
            && p.is_for(data)
        {
            p.toggle();
            return;
        }
        if self.audio.recorder.is_some() {
            self.errors.push(tr().finish_recording_first.into());
            return;
        }
        self.audio.player = None;
        match Player::start(data, known) {
            Ok(p) => self.audio.player = Some(p),
            Err(e) => self.errors.push(fill(tr().audio_play_failed, &[&e])),
        }
    }

    fn player_for(&self, data: &Arc<Vec<u8>>) -> Option<&Player> {
        self.audio.player.as_ref().filter(|p| p.is_for(data))
    }

    /// The document was replaced: stop unless it still has the same recording.
    pub(super) fn follow_document(&mut self) {
        let all = self.note.recordings();
        if let Some(p) = &mut self.audio.player
            && !p.follow(all.iter().map(|r| &r.data))
        {
            self.audio.player = None;
        }
    }

    /// The recordings are in a saved file, or the user chose not to keep them.
    pub(super) fn forget_recording_files(&mut self) {
        for f in self.audio.unsaved_files.drain(..) {
            let _ = std::fs::remove_file(f);
        }
    }

    fn start_rename(&mut self, r: &Recording) {
        self.finish_rename(true);
        self.audio.renaming = Some((r.place, r.name.clone(), title_of(&r.title, &r.name)));
        self.audio.focus_name = true;
    }

    /// Renames the recording of a card on a page, in the side panel.
    pub(super) fn start_rename_at(&mut self, pi: usize, ei: usize) {
        self.finish_text_edit();
        let list = self.note.recordings();
        let place = RecordingPlace::Page(pi, ei);
        if let Some(r) = list.iter().find(|r| r.place == place) {
            self.show_recordings = true;
            self.show_body = false;
            self.start_rename(r);
        }
    }

    pub(super) fn finish_rename(&mut self, keep: bool) {
        let Some((place, file, typed)) = self.audio.renaming.take() else {
            return;
        };
        let title = typed.trim();
        let list = self.note.recordings();
        // Undo or another edit may have moved it meanwhile.
        let Some(r) = list
            .iter()
            .find(|r| r.place == place && r.name == file)
            .or_else(|| list.iter().find(|r| r.name == file))
        else {
            return;
        };
        if !keep || title.is_empty() || title == title_of(&r.title, &r.name) {
            return;
        }
        let before = self.snapshot();
        if !self.note.rename_recording(r, title) {
            self.status = tr().rename_failed.into();
            return;
        }
        self.push_undo_snapshot(before);
        match r.place {
            RecordingPlace::Page(pi, _) => self.page_changed(pi),
            _ => self.text_version += 1,
        }
    }

    fn save_audio(&mut self, r: &Recording) {
        let title: String = title_of(&r.title, &r.name)
            .chars()
            .map(|c| {
                if "<>:\"/\\|?*".contains(c) || c.is_control() {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let ext = extension(&r.name);
        let name = if title.ends_with(&format!(".{ext}")) {
            title
        } else {
            format!("{title}.{ext}")
        };
        let mut d = rfd::FileDialog::new()
            .add_filter(tr().audio_filter, &[ext])
            .set_file_name(name);
        if let Some(dir) = &self.settings.last_dir {
            d = d.set_directory(dir);
        }
        let Some(path) = d.save_file() else { return };
        match std::fs::write(&path, r.data.as_slice()) {
            Ok(()) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                self.status = fill(tr().audio_saved, &[&name]);
            }
            Err(e) => self.errors.push(fill(tr().save_failed, &[&e])),
        }
    }

    pub(super) fn recordings_drawer(&mut self, ui: &mut egui::Ui) {
        let pal = self.pal();
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(tr().recordings).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_button_sized(ui, &pal, Icon::Close, false, tr().close, None, 28.0).clicked()
                {
                    self.show_recordings = false;
                }
            });
        });
        ui.add_space(6.0);
        self.recorder_controls(ui, &pal);
        ui.add_space(8.0);
        ui.separator();
        let list = self.note.recordings();
        if list.is_empty() {
            ui.add_space(8.0);
            ui.label(egui::RichText::new(tr().no_recordings).color(pal.weak));
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt("recordings")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (i, r) in list.iter().enumerate() {
                    ui.push_id(i, |ui| self.recording_row(ui, &pal, r));
                    ui.separator();
                }
            });
    }

    fn recorder_controls(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        if self.audio.incoming.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr().adding_audio);
            });
            return;
        }
        let Some(seconds) = self.audio.recorder.as_ref().map(Recorder::seconds) else {
            ui.horizontal_wrapped(|ui| {
                if ui.button(tr().record).clicked() {
                    self.start_recording();
                }
                if ui.button(tr().add_audio).clicked() {
                    self.add_audio_dialog();
                }
            });
            return;
        };
        ui.horizontal(|ui| {
            let (dot, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
            ui.painter().circle_filled(dot.center(), 5.0, pal.danger);
            ui.label(fill(tr().recording_now, &[&format_duration(seconds)]));
        });
        // A square root makes ordinary speech visible on the meter.
        ui.add(
            egui::ProgressBar::new(self.audio.level.sqrt().min(1.0))
                .desired_height(6.0)
                .fill(pal.accent),
        );
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr().finish_recording).clicked()
                && let Some(r) = self.audio.recorder.take()
            {
                let ctx = self.ctx.clone();
                let rx = r.finish(move || ctx.request_repaint());
                self.audio.incoming = Some((rx, self.current_page_id()));
            }
            if ui.button(tr().discard_recording).clicked()
                && let Some(r) = self.audio.recorder.take()
            {
                r.discard();
            }
        });
    }

    fn recording_row(&mut self, ui: &mut egui::Ui, pal: &Palette, r: &Recording) {
        let active = self
            .player_for(&r.data)
            .map(|p| (p.playing(), p.position(), p.total));
        let playing = active.is_some_and(|a| a.0);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let (icon, tip) = if playing {
                (Icon::Pause, tr().pause)
            } else {
                (Icon::Play, tr().play)
            };
            if icon_button_sized(ui, pal, icon, playing, tip, None, 34.0).clicked() {
                self.toggle_play(&r.data, r.duration);
            }
            ui.vertical(|ui| {
                let mut done = None;
                match &mut self.audio.renaming {
                    Some((place, file, typed)) if *place == r.place && *file == r.name => {
                        let id = Id::NULL.with("rename-recording");
                        let mut out = egui::TextEdit::singleline(typed)
                            .id(id)
                            .hint_text(tr().rename_hint)
                            .desired_width(f32::INFINITY)
                            .show(ui);
                        if std::mem::take(&mut self.audio.focus_name) {
                            out.response.request_focus();
                            out.response.scroll_to_me(None);
                            let end = egui::text::CCursor::new(typed.chars().count());
                            let all =
                                egui::text::CCursorRange::two(egui::text::CCursor::default(), end);
                            out.state.cursor.set_char_range(Some(all));
                            out.state.store(ui.ctx(), id);
                        } else if out.response.lost_focus() {
                            done = Some(!ui.input(|i| i.key_pressed(Key::Escape)));
                        }
                    }
                    _ => {
                        ui.add(egui::Label::new(title_of(&r.title, &r.name)).truncate());
                    }
                }
                if let Some(keep) = done {
                    self.finish_rename(keep);
                }
                let place = match r.place {
                    RecordingPlace::Page(p, _) => fill(tr().recording_on_page, &[&(p + 1)]),
                    RecordingPlace::Text => tr().recording_in_text.into(),
                    RecordingPlace::Unplaced => tr().recording_unplaced.into(),
                };
                let detail = match r.duration {
                    Some(s) => format!("{} · {place}", format_duration(s)),
                    None => place,
                };
                let detail = egui::RichText::new(detail).small().color(pal.weak);
                if let RecordingPlace::Page(p, e) = r.place {
                    if ui.link(detail).clicked() {
                        self.finish_text_edit();
                        self.set_tool(Tool::Select);
                        self.scroll_to_page = Some(p);
                        self.current_page = p;
                        self.selection = Some((p, e));
                    }
                } else {
                    ui.label(detail);
                }
            });
        });
        if let Some((_, position, total)) = active {
            let mut at = position.as_secs_f64();
            ui.spacing_mut().slider_width = (ui.available_width() - 8.0).max(80.0);
            let slider = ui.add(
                egui::Slider::new(&mut at, 0.0..=total.as_secs_f64().max(0.1)).show_value(false),
            );
            if slider.changed()
                && let Some(p) = &self.audio.player
                && let Err(e) = p.seek(Duration::from_secs_f64(at))
            {
                self.errors.push(fill(tr().audio_play_failed, &[&e]));
            }
            ui.label(
                egui::RichText::new(format!("{} / {}", clock(position), clock(total)))
                    .small()
                    .color(pal.weak),
            );
        }
        ui.horizontal_wrapped(|ui| {
            if r.place != RecordingPlace::Unplaced
                && !self.preview
                && ui.small_button(tr().rename).clicked()
            {
                self.start_rename(r);
            }
            if ui.small_button(tr().save_audio).clicked() {
                self.save_audio(r);
            }
        });
        ui.add_space(4.0);
    }

    /// Draws a recording's card on its page (`r` is in screen points).
    pub(super) fn paint_voice(&self, painter: &egui::Painter, r: Rect, v: &model::Voice) {
        let pal = self.pal();
        let h = r.height();
        painter.rect(
            r,
            CornerRadius::same((h * 0.2).min(24.0) as u8),
            pal.surface_alt,
            EStroke::new(1.0, pal.border),
            StrokeKind::Inside,
        );
        let player = self.player_for(&v.data);
        let button = Rect::from_center_size(voice_button(r).center(), Vec2::splat(h * 0.6));
        painter.circle_filled(button.center(), h * 0.3, pal.accent);
        icons::paint(
            painter,
            button.shrink(h * 0.12),
            if player.is_some_and(Player::playing) {
                Icon::Pause
            } else {
                Icon::Play
            },
            Color32::WHITE,
            Color32::WHITE,
        );
        let text = Rect::from_min_max(
            Pos2::new(voice_button(r).right(), r.top()),
            r.right_bottom() - Vec2::new(h * 0.2, 0.0),
        );
        let clipped = painter.with_clip_rect(text.intersect(painter.clip_rect()));
        clipped.text(
            text.left_top() + Vec2::new(0.0, h * 0.34),
            Align2::LEFT_CENTER,
            title_of(&v.title, &v.name),
            FontId::proportional((h * 0.22).max(1.0)),
            pal.text,
        );
        let time = match (player, v.duration) {
            (Some(p), _) => format!("{} / {}", clock(p.position()), clock(p.total)),
            (None, Some(s)) => format_duration(s),
            (None, None) => String::new(),
        };
        clipped.text(
            text.left_top() + Vec2::new(0.0, h * 0.64),
            Align2::LEFT_CENTER,
            time,
            FontId::proportional((h * 0.16).max(1.0)),
            pal.weak,
        );
        if let Some(p) = player
            && !p.total.is_zero()
        {
            let y = r.bottom() - h * 0.14;
            let line = |to: f32, c: Color32| {
                painter.line_segment(
                    [Pos2::new(text.left(), y), Pos2::new(to, y)],
                    EStroke::new((h * 0.03).max(1.5), c),
                );
            };
            let part = p.position().as_secs_f32() / p.total.as_secs_f32();
            line(text.right(), pal.border);
            line(text.left() + text.width() * part, pal.accent);
        }
    }

    /// Plays or pauses when `p` (page units) is on the button of the card `ei`.
    pub(super) fn click_voice(&mut self, pi: usize, ei: usize, p: [f32; 2]) {
        if let Element::Voice(v) = &self.note.pages[pi].elements[ei]
            && p[0] <= v.rect.left + v.rect.height()
        {
            let (data, known) = (v.data.clone(), v.duration);
            self.toggle_play(&data, known);
        }
    }

    pub(super) fn voice_playing(&self, v: &model::Voice) -> bool {
        self.player_for(&v.data).is_some_and(Player::playing)
    }
}

/// The square at the start of a card that holds its play button.
fn voice_button(card: Rect) -> Rect {
    Rect::from_min_size(card.min, Vec2::splat(card.height()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovered_recordings_are_reported_once() {
        let dir = std::env::temp_dir().join(format!("sdocx-recover-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, age) in [("1.m4a", 100), ("2.m4a", 0), ("3.import", 100)] {
            let f = std::fs::File::create(dir.join(name)).unwrap();
            f.set_modified(std::time::SystemTime::now() - Duration::from_secs(age))
                .unwrap();
        }
        assert_eq!(recover(&dir), [dir.join("recovered-1.m4a")]);
        assert!(recover(&dir).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn names_follow_samsung_notes() {
        assert_eq!(media_name(0), "700101_000000_000.m4a");
        assert_eq!(media_name(1_709_210_096_007), "240229_123456_007.m4a");
        assert_eq!(media_name(1_798_761_599_999), "261231_235959_999.m4a");
        assert_eq!(title_of(" ", "0@a.m4a"), "a.m4a");
        assert_eq!(title_of("Clase", "0@a.m4a"), "Clase");
    }
}
