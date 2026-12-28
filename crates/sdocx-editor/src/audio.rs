//! Playing, recording and importing the audio of voice recordings.
//!
//! Playback decodes in the program itself. Samsung Notes stores AAC in `.m4a`; there
//! is no free AAC encoder in Rust, so recording and importing other formats run `ffmpeg`.

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use rodio::cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use rodio::cpal::{self, FromSample, Sample, SampleFormat, SizedSample};
use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Source};
use sdocx_edit::i18n::tr;

/// Files offered when adding audio.
pub const EXTS: &[&str] = &[
    "m4a", "mp3", "wav", "ogg", "opus", "flac", "aac", "3gp", "amr", "wma",
];

struct Bytes(Arc<Vec<u8>>);

impl AsRef<[u8]> for Bytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

fn decode(data: &Arc<Vec<u8>>) -> Result<Decoder<Cursor<Bytes>>, String> {
    Decoder::builder()
        .with_byte_len(data.len() as u64)
        .with_data(Cursor::new(Bytes(data.clone())))
        .with_seekable(true)
        .build()
        .map_err(|e| e.to_string())
}

/// Length of an audio file, or why it cannot be played.
pub fn duration(data: &Arc<Vec<u8>>) -> Result<Option<Duration>, String> {
    Ok(decode(data)?.total_duration())
}

/// The recording being played.
pub struct Player {
    player: rodio::Player,
    _output: MixerDeviceSink,
    data: Arc<Vec<u8>>,
    pub total: Duration,
}

impl Player {
    pub fn start(data: &Arc<Vec<u8>>, known: Option<u32>) -> Result<Self, String> {
        let source = decode(data)?;
        let total = source
            .total_duration()
            .or(known.map(|s| Duration::from_secs(s.into())))
            .unwrap_or_default();
        let mut output = DeviceSinkBuilder::open_default_sink().map_err(|e| e.to_string())?;
        output.log_on_drop(false);
        let player = rodio::Player::connect_new(output.mixer());
        player.append(source);
        Ok(Self {
            player,
            _output: output,
            data: data.clone(),
            total,
        })
    }

    pub fn is_for(&self, data: &Arc<Vec<u8>>) -> bool {
        Arc::ptr_eq(&self.data, data)
    }

    /// After saving, the note is read again: keep playing if it still has this audio.
    pub fn follow<'a>(&mut self, mut all: impl Iterator<Item = &'a Arc<Vec<u8>>>) -> bool {
        match all.find(|d| ***d == *self.data) {
            Some(d) => {
                self.data = d.clone();
                true
            }
            None => false,
        }
    }

    pub fn playing(&self) -> bool {
        !self.player.is_paused() && !self.finished()
    }

    pub fn finished(&self) -> bool {
        self.player.empty()
    }

    pub fn toggle(&self) {
        if self.player.is_paused() {
            self.player.play();
        } else {
            self.player.pause();
        }
    }

    pub fn position(&self) -> Duration {
        self.player.get_pos().min(self.total)
    }

    pub fn seek(&self, to: Duration) -> Result<(), String> {
        self.player
            .try_seek(to.min(self.total))
            .map_err(|e| e.to_string())
    }
}

fn ffmpeg() -> Command {
    let mut c = Command::new("ffmpeg");
    c.args(["-hide_banner", "-loglevel", "error", "-y"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // no console window
    }
    c
}

fn spawn_error(e: std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::NotFound {
        tr().ffmpeg_missing.into()
    } else {
        e.to_string()
    }
}

/// Reads an `ffmpeg` run's result, with its message when it failed.
fn finish(child: Child, out: &Path) -> Result<Vec<u8>, String> {
    let done = child.wait_with_output().map_err(|e| e.to_string())?;
    if !done.status.success() {
        let message = String::from_utf8_lossy(&done.stderr);
        return Err(match message.trim() {
            "" => done.status.to_string(),
            m => m.lines().last().unwrap_or(m).to_owned(),
        });
    }
    std::fs::read(out).map_err(|e| e.to_string())
}

/// Audio ready to be placed on a page.
pub struct Ready {
    pub title: Option<String>,
    pub data: Arc<Vec<u8>>,
    pub seconds: u32,
    /// Copy on disk of a recording just made, kept until the note is saved.
    pub file: Option<PathBuf>,
}

pub type ReadyRx = Receiver<Result<Ready, String>>;

fn ready(title: Option<String>, data: Vec<u8>, file: Option<PathBuf>) -> Result<Ready, String> {
    let data = Arc::new(data);
    let seconds = duration(&data)?.map_or(0, |d| d.as_secs_f64().round() as u32);
    Ok(Ready {
        title,
        data,
        seconds,
        file,
    })
}

/// Reads an audio file in the background, converting it to `.m4a` when needed.
pub fn import(path: PathBuf, temp: PathBuf, wake: impl Fn() + Send + 'static) -> ReadyRx {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(import_now(&path, &temp));
        wake();
    });
    rx
}

fn import_now(path: &Path, temp: &Path) -> Result<Ready, String> {
    let title = path.file_stem().map(|s| s.to_string_lossy().into_owned());
    let is_m4a = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("m4a"));
    if is_m4a {
        let data = std::fs::read(path).map_err(|e| e.to_string())?;
        if let Ok(r) = ready(title.clone(), data, None) {
            return Ok(r);
        }
    }
    let child = ffmpeg()
        .arg("-i")
        .arg(path)
        .args(["-vn", "-map_metadata", "-1", "-c:a", "aac", "-b:a", "128k"])
        .args(["-movflags", "+faststart", "-f", "ipod"])
        .arg(temp)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(spawn_error)?;
    let data = finish(child, temp);
    let _ = std::fs::remove_file(temp);
    ready(title, data?, None)
}

/// A recording in progress. The microphone's sound goes straight to `ffmpeg`, which
/// also closes the file properly if this program stops unexpectedly.
pub struct Recorder {
    stream: cpal::Stream,
    writer: JoinHandle<Result<(), String>>,
    child: Child,
    out: PathBuf,
    samples: Arc<AtomicU64>,
    peak: Arc<AtomicU32>,
    per_second: u64,
}

impl Recorder {
    pub fn start(out: PathBuf) -> Result<Self, String> {
        let device = cpal::default_host()
            .default_input_device()
            .ok_or(tr().no_microphone)?;
        let config = device.default_input_config().map_err(|e| e.to_string())?;
        let (rate, channels) = (config.sample_rate(), config.channels());

        if let Some(dir) = out.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let mut child = ffmpeg()
            .args(["-f", "s16le", "-ar", &rate.to_string()])
            .args(["-ac", &channels.to_string(), "-i", "pipe:0"])
            .args(["-ac", "1", "-c:a", "aac", "-b:a", "96k"])
            .args(["-movflags", "+faststart", "-f", "ipod"])
            .arg(&out)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(spawn_error)?;
        let stdin = child.stdin.take().expect("stdin is piped");
        let (tx, rx) = channel::<Vec<i16>>();
        let writer = std::thread::spawn(move || write_samples(rx, stdin));

        let samples = Arc::new(AtomicU64::new(0));
        let peak = Arc::new(AtomicU32::new(0));
        let sink = {
            let (samples, peak) = (samples.clone(), peak.clone());
            move |block: Vec<i16>| {
                samples.fetch_add(block.len() as u64, Ordering::Relaxed);
                let top = block.iter().map(|s| u32::from(s.unsigned_abs())).max();
                peak.fetch_max(top.unwrap_or(0), Ordering::Relaxed);
                let _ = tx.send(block);
            }
        };
        let format = config.sample_format();
        let config: cpal::StreamConfig = config.into();
        let stream = match format {
            SampleFormat::I8 => capture::<i8>(&device, config, sink),
            SampleFormat::I16 => capture::<i16>(&device, config, sink),
            SampleFormat::I32 => capture::<i32>(&device, config, sink),
            SampleFormat::U8 => capture::<u8>(&device, config, sink),
            SampleFormat::U16 => capture::<u16>(&device, config, sink),
            SampleFormat::F32 => capture::<f32>(&device, config, sink),
            SampleFormat::F64 => capture::<f64>(&device, config, sink),
            other => Err(format!("{other}")),
        }
        .and_then(|s| s.play().map(|()| s).map_err(|e| e.to_string()));
        let stream = match stream {
            Ok(s) => s,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_file(&out);
                return Err(e);
            }
        };
        Ok(Self {
            stream,
            writer,
            child,
            out,
            samples,
            peak,
            per_second: u64::from(rate) * u64::from(channels),
        })
    }

    pub fn seconds(&self) -> u32 {
        (self.samples.load(Ordering::Relaxed) / self.per_second.max(1)) as u32
    }

    /// Loudest sound since the last call, 0..=1.
    pub fn level(&self) -> f32 {
        self.peak.swap(0, Ordering::Relaxed) as f32 / 32768.0
    }

    /// Ends the recording and prepares it in the background.
    pub fn finish(self, wake: impl Fn() + Send + 'static) -> ReadyRx {
        let (tx, rx) = channel();
        let Self {
            stream,
            writer,
            child,
            out,
            ..
        } = self;
        drop(stream); // also ends the writer, which closes ffmpeg's input
        std::thread::spawn(move || {
            let written = writer.join().unwrap_or_else(|_| Err(String::new()));
            let result = finish(child, &out)
                .and_then(|data| written.map(|()| data))
                .and_then(|data| ready(None, data, Some(out)));
            let _ = tx.send(result);
            wake();
        });
        rx
    }

    pub fn discard(self) {
        let Self {
            stream,
            mut child,
            out,
            ..
        } = self;
        drop(stream);
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_file(out);
    }
}

fn capture<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    sink: impl Fn(Vec<i16>) + Send + 'static,
) -> Result<cpal::Stream, String>
where
    T: SizedSample,
    i16: FromSample<T>,
{
    device
        .build_input_stream(
            config,
            move |data: &[T], _: &_| sink(data.iter().map(|&s| i16::from_sample(s)).collect()),
            |e| eprintln!("microphone: {e}"),
            None,
        )
        .map_err(|e| e.to_string())
}

fn write_samples(rx: Receiver<Vec<i16>>, mut to: ChildStdin) -> Result<(), String> {
    let mut bytes = Vec::new();
    for block in rx {
        bytes.clear();
        bytes.extend(block.iter().flat_map(|s| s.to_le_bytes()));
        to.write_all(&bytes).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sound file made by ffmpeg; the test is skipped where ffmpeg is missing.
    fn tone(dir: &Path, name: &str, seconds: u32) -> Option<PathBuf> {
        let path = dir.join(name);
        let ok = ffmpeg()
            .args(["-f", "lavfi", "-i"])
            .arg(format!("sine=frequency=440:duration={seconds}"))
            .arg(&path)
            .status()
            .is_ok_and(|s| s.success());
        ok.then_some(path)
    }

    #[test]
    fn m4a_is_kept_and_other_formats_are_converted() {
        let dir = std::env::temp_dir().join(format!("sdocx-audio-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["a.m4a", "b.wav", "c.mp3"] {
            let Some(path) = tone(&dir, name, 3) else {
                eprintln!("skipped: no ffmpeg");
                return;
            };
            let r = import_now(&path, &dir.join("out.tmp")).unwrap();
            assert_eq!(r.seconds, 3, "{name}");
            assert_eq!(&r.data[4..8], b"ftyp", "{name}");
            if name == "a.m4a" {
                assert_eq!(*r.data, std::fs::read(&path).unwrap());
            }
            // Jumping ahead leaves about one second to hear.
            let mut d = decode(&r.data).unwrap();
            d.try_seek(Duration::from_secs(2)).unwrap();
            let rate = d.sample_rate().get() as f32 * f32::from(d.channels().get());
            let left = d.count() as f32 / rate;
            assert!((0.7..1.3).contains(&left), "{name}: {left}");
        }
        std::fs::write(dir.join("bad.m4a"), b"not audio").unwrap();
        assert!(import_now(&dir.join("bad.m4a"), &dir.join("out.tmp")).is_err());
        assert!(duration(&Arc::new(b"not audio".to_vec())).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
