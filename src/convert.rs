//! The built-in converter: FFmpeg (`ffmpeg.exe` beside the program) run in the background at low
//! CPU priority with no console window, its progress read from `-progress pipe:1`.

use std::io::{BufRead, BufReader, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// re-encode the picture (and audio)
    Video,
    /// copy the streams into another container, no quality loss
    Copy,
    Gif,
    Audio,
}

pub struct Preset {
    pub name: &'static str,
    pub detail: &'static str,
    pub ext: &'static str,
    pub kind: Kind,
    /// which hardware encoder family can do it: "h264", "hevc" or "av1"
    pub hw: Option<&'static str>,
}

pub const PRESETS: &[Preset] = &[
    Preset { name: "MP4  H.264", detail: "Plays everywhere", ext: "mp4", kind: Kind::Video, hw: Some("h264") },
    Preset { name: "MP4  HEVC", detail: "Half the size, newer devices", ext: "mp4", kind: Kind::Video, hw: Some("hevc") },
    Preset { name: "MP4  AV1", detail: "Smallest, slow on old PCs", ext: "mp4", kind: Kind::Video, hw: Some("av1") },
    Preset { name: "WebM  VP9", detail: "For the web", ext: "webm", kind: Kind::Video, hw: None },
    Preset { name: "MKV  copy", detail: "Instant, no quality loss", ext: "mkv", kind: Kind::Copy, hw: None },
    Preset { name: "MP4  copy", detail: "Instant, if the codecs fit", ext: "mp4", kind: Kind::Copy, hw: None },
    Preset { name: "GIF", detail: "Short clips, no sound", ext: "gif", kind: Kind::Gif, hw: None },
    Preset { name: "MP3", detail: "Audio only", ext: "mp3", kind: Kind::Audio, hw: None },
    Preset { name: "M4A  AAC", detail: "Audio only, Apple friendly", ext: "m4a", kind: Kind::Audio, hw: None },
    Preset { name: "FLAC", detail: "Audio only, lossless", ext: "flac", kind: Kind::Audio, hw: None },
    Preset { name: "WAV", detail: "Audio only, uncompressed", ext: "wav", kind: Kind::Audio, hw: None },
];

pub const QUALITIES: [&str; 3] = ["Best", "Balanced", "Small"];

/// The GPU encoders this FFmpeg build has, by vendor: "amf" (AMD), "nvenc" (NVIDIA), "qsv" (Intel).
#[derive(Default, Clone)]
pub struct HwEncoders {
    pub vendor: Option<&'static str>,
    pub codecs: Vec<&'static str>,
}

impl HwEncoders {
    pub fn supports(&self, codec: &str) -> bool {
        self.codecs.iter().any(|c| *c == codec)
    }
    pub fn label(&self) -> &'static str {
        match self.vendor {
            Some("amf") => "AMD",
            Some("nvenc") => "NVIDIA",
            Some("qsv") => "Intel",
            _ => "GPU",
        }
    }
}

pub fn ffmpeg_path() -> Option<PathBuf> {
    let dir = crate::exe_dir();
    [dir.join("ffmpeg").join("bin").join("ffmpeg.exe"), dir.join("ffmpeg").join("ffmpeg.exe"), dir.join("ffmpeg.exe")]
        .into_iter()
        .find(|p| p.is_file())
}

fn tool(name: &str) -> Option<PathBuf> {
    let ff = ffmpeg_path()?;
    let p = ff.with_file_name(name);
    p.is_file().then_some(p)
}

fn hidden(cmd: &mut Command) -> &mut Command {
    cmd.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS).stdin(Stdio::null())
}

/// Find the GPU encoders that really work on this PC: FFmpeg lists what it was built with, then a
/// tiny test clip is encoded with each (run in the background at start-up, about a second).
pub fn detect_hw() -> HwEncoders {
    let Some(ff) = ffmpeg_path() else { return HwEncoders::default() };
    let Ok(out) = hidden(Command::new(&ff).args(["-hide_banner", "-encoders"])).stdout(Stdio::piped()).output() else {
        return HwEncoders::default();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let works = |enc: &str| -> bool {
        text.contains(enc)
            && hidden(Command::new(&ff).args([
                "-hide_banner", "-v", "error", "-f", "lavfi", "-i", "color=black:s=320x240:d=0.2", "-pix_fmt", "yuv420p", "-c:v", enc, "-f",
                "null", "-",
            ]))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    };
    for vendor in ["amf", "nvenc", "qsv"] {
        if works(&format!("h264_{vendor}")) {
            let mut codecs = vec!["h264"];
            codecs.extend(["hevc", "av1"].into_iter().filter(|c| works(&format!("{c}_{vendor}"))));
            log::info!("GPU encoders: {vendor} {codecs:?}");
            return HwEncoders { vendor: Some(vendor), codecs };
        }
    }
    log::info!("no working GPU encoder");
    HwEncoders::default()
}

/// Length of a media file in seconds, from ffprobe.
pub fn probe_duration(path: &Path) -> Option<f64> {
    let probe = tool("ffprobe.exe")?;
    let out = hidden(Command::new(probe).args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"]).arg(path))
        .stdout(Stdio::piped())
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

/// A free output name next to the source: `name.ext`, then `name (2).ext`, ...
pub fn output_for(input: &Path, ext: &str) -> PathBuf {
    let dir = input.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = input.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "video".into());
    let first = dir.join(format!("{stem}.{ext}"));
    if !first.exists() {
        return first;
    }
    (2..)
        .map(|n| dir.join(format!("{stem} ({n}).{ext}")))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

fn args_for(p: &Preset, quality: usize, hw: Option<&HwEncoders>) -> Vec<String> {
    let q = quality.min(2);
    let pick = |v: [u32; 3]| v[q].to_string();
    let mut a: Vec<String> = Vec::new();
    let mut push = |s: &[&str]| a.extend(s.iter().map(|x| (*x).to_owned()));
    match p.kind {
        Kind::Copy => {
            if p.ext == "mkv" {
                push(&["-map", "0", "-c", "copy"]);
            } else {
                push(&["-map", "0:v?", "-map", "0:a?", "-c", "copy", "-movflags", "+faststart"]);
            }
        }
        Kind::Audio => {
            push(&["-map", "0:a:0", "-vn"]);
            match p.ext {
                "mp3" => push(&["-c:a", "libmp3lame", "-q:a", &pick([0, 2, 5])]),
                "m4a" => push(&["-c:a", "aac", "-b:a", &format!("{}k", pick([256, 192, 128]))]),
                "flac" => push(&["-c:a", "flac"]),
                _ => push(&["-c:a", "pcm_s16le"]),
            }
        }
        Kind::Gif => {
            let (w, fps) = [(720, 20), (480, 15), (320, 12)][q];
            let vf = format!(
                "fps={fps},scale={w}:-2:flags=lanczos,split[a][b];[a]palettegen=stats_mode=diff[p];[b][p]paletteuse=dither=sierra2_4a"
            );
            push(&["-map", "0:v:0", "-an", "-vf", &vf, "-loop", "0"]);
        }
        Kind::Video => {
            push(&["-map", "0:v:0?", "-map", "0:a?"]);
            let codec = p.hw.unwrap_or("vp9");
            let gpu = hw.filter(|h| h.supports(codec)).and_then(|h| h.vendor);
            match (codec, gpu) {
                (c, Some("amf")) => {
                    let qp = match c { "h264" => pick([20, 24, 28]), "hevc" => pick([22, 26, 30]), _ => pick([24, 30, 36]) };
                    push(&["-c:v", &format!("{c}_amf"), "-quality", "quality", "-rc", "cqp", "-qp_i", &qp, "-qp_p", &qp]);
                    if c != "av1" {
                        push(&["-qp_b", &qp]);
                    }
                }
                (c, Some("nvenc")) => {
                    let cq = match c { "h264" => pick([19, 23, 28]), "hevc" => pick([21, 26, 31]), _ => pick([24, 30, 36]) };
                    push(&["-c:v", &format!("{c}_nvenc"), "-preset", "p5", "-rc", "vbr", "-cq", &cq, "-b:v", "0"]);
                }
                (c, Some(_)) => {
                    let gq = match c { "h264" => pick([20, 24, 28]), "hevc" => pick([22, 26, 30]), _ => pick([24, 30, 36]) };
                    push(&["-c:v", &format!("{c}_qsv"), "-global_quality", &gq]);
                }
                ("h264", None) => push(&["-c:v", "libx264", "-preset", "medium", "-crf", &pick([18, 22, 27])]),
                ("hevc", None) => push(&["-c:v", "libx265", "-preset", "medium", "-crf", &pick([20, 25, 30]), "-tag:v", "hvc1"]),
                ("av1", None) => push(&["-c:v", "libsvtav1", "-preset", "8", "-crf", &pick([28, 35, 42])]),
                _ => push(&["-c:v", "libvpx-vp9", "-b:v", "0", "-crf", &pick([28, 33, 40]), "-row-mt", "1", "-deadline", "good", "-cpu-used", "2"]),
            }
            if codec == "hevc" && gpu.is_some() {
                push(&["-tag:v", "hvc1"]);
            }
            push(&["-pix_fmt", "yuv420p"]);
            if p.ext == "webm" {
                push(&["-c:a", "libopus", "-b:a", &format!("{}k", pick([160, 128, 96]))]);
            } else {
                push(&["-c:a", "aac", "-b:a", &format!("{}k", pick([256, 192, 128])), "-movflags", "+faststart"]);
            }
        }
    }
    a
}

#[derive(Clone)]
pub enum Status {
    Running { done: f32, speed: String, eta: Option<f64> },
    Done { output: PathBuf, secs: f64 },
    Failed(String),
    Cancelled,
}

pub struct Job {
    pub input: PathBuf,
    pub output: PathBuf,
    pub preset: usize,
    pub status: Arc<Mutex<Status>>,
    child: Arc<Mutex<Option<Child>>>,
}

impl Job {
    pub fn start(
        ctx: eframe::egui::Context,
        input: PathBuf,
        preset: usize,
        quality: usize,
        hw: Option<HwEncoders>,
        duration: Option<f64>,
    ) -> Result<Job, String> {
        let ff = ffmpeg_path().ok_or("FFmpeg is missing")?;
        let p = &PRESETS[preset];
        let output = output_for(&input, p.ext);
        let mut cmd = Command::new(ff);
        hidden(&mut cmd)
            .args(["-hide_banner", "-nostdin", "-n", "-i"])
            .arg(&input)
            .args(args_for(p, quality, hw.as_ref()))
            .args(["-progress", "pipe:1", "-nostats"])
            .arg(&output)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        log::info!("convert: {:?}", cmd);
        let mut child = cmd.spawn().map_err(|e| format!("could not start FFmpeg: {e}"))?;
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let status = Arc::new(Mutex::new(Status::Running { done: 0.0, speed: String::new(), eta: None }));
        let child = Arc::new(Mutex::new(Some(child)));
        let job = Job { input: input.clone(), output: output.clone(), preset, status: status.clone(), child: child.clone() };

        let errors = Arc::new(Mutex::new(String::new()));
        if let Some(mut err) = stderr {
            let errors = errors.clone();
            std::thread::spawn(move || {
                let mut s = String::new();
                let _ = err.read_to_string(&mut s);
                *errors.lock().unwrap() = s;
            });
        }
        std::thread::spawn(move || {
            let started = Instant::now();
            let duration = duration.or_else(|| probe_duration(&input)).filter(|d| *d > 0.0);
            if let Some(out) = stdout {
                let (mut at, mut speed) = (0.0f64, String::new());
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    if let Some(v) = line.strip_prefix("out_time_us=") {
                        at = v.trim().parse::<f64>().unwrap_or(0.0) / 1e6;
                    } else if let Some(v) = line.strip_prefix("speed=") {
                        speed = v.trim().to_owned();
                    } else if line.starts_with("progress=") {
                        let done = duration.map_or(0.0, |d| (at / d).clamp(0.0, 1.0) as f32);
                        let rate = at / started.elapsed().as_secs_f64().max(0.001);
                        let eta = duration.filter(|_| rate > 0.0).map(|d| ((d - at) / rate).max(0.0));
                        let mut s = status.lock().unwrap();
                        if matches!(*s, Status::Running { .. }) {
                            *s = Status::Running { done, speed: speed.clone(), eta };
                        }
                        drop(s);
                        ctx.request_repaint();
                    }
                }
            }
            let exit = child.lock().unwrap().take().map(|mut c| c.wait());
            let mut s = status.lock().unwrap();
            if !matches!(*s, Status::Cancelled) {
                *s = match exit {
                    Some(Ok(code)) if code.success() => Status::Done { output: output.clone(), secs: started.elapsed().as_secs_f64() },
                    _ => {
                        std::thread::sleep(std::time::Duration::from_millis(150));
                        let text = errors.lock().unwrap().clone();
                        let last: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).rev().take(3).collect();
                        let msg = last.into_iter().rev().collect::<Vec<_>>().join("\n");
                        log::warn!("convert failed: {text}");
                        let _ = std::fs::remove_file(&output);
                        Status::Failed(if msg.is_empty() { "FFmpeg stopped with an error".into() } else { msg })
                    }
                };
            }
            drop(s);
            ctx.request_repaint();
        });
        Ok(job)
    }

    pub fn cancel(&self) {
        *self.status.lock().unwrap() = Status::Cancelled;
        if let Some(c) = self.child.lock().unwrap().as_mut() {
            let _ = c.kill();
        }
        let output = self.output.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(400));
            let _ = std::fs::remove_file(output);
        });
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }
}
