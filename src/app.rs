#![allow(deprecated)]
//! The window: title bar, the picture, the control bar, the converter, all painted on glass.

use crate::convert::{self, HwEncoders, Job, PRESETS, QUALITIES, Status};
use crate::style::{self, ACCENT, BG, DANGER, DIM, OK, TEXT, icon};
use crate::update::{self, Install, Updater};
use crate::{glass, mpv, win};
use eframe::egui::{
    self, Align2, Color32, CursorIcon, Id, Key, Painter, Pos2, Rect, Response, Sense, Stroke, Ui, ViewportCommand, pos2, vec2,
};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub const MEDIA_EXTS: &[&str] = &[
    "mp4", "mkv", "webm", "avi", "mov", "wmv", "flv", "m4v", "mpg", "mpeg", "ts", "m2ts", "mts", "3gp", "3g2", "ogv", "vob", "divx",
    "f4v", "asf", "rm", "rmvb", "mxf", "y4m", "hevc", "h264", "av1", "ivf", "nut", "dv", "mp3", "flac", "wav", "ogg", "opus", "m4a",
    "aac", "wma", "alac", "aiff", "ape", "mka", "gif",
];

/// Subtitle files: these join the playing video instead of replacing it.
const SUB_EXTS: &[&str] = &["srt", "ass", "ssa", "vtt", "sub", "idx", "sup", "smi"];

fn is_subtitle(p: &Path) -> bool {
    p.extension().is_some_and(|e| SUB_EXTS.iter().any(|s| e.eq_ignore_ascii_case(s)))
}

const SPEED_STEP: f64 = 0.05;

/// The next speed up or down, on the 0.05 grid.
fn step_speed(v: f64, dir: f64) -> f64 {
    (((v / SPEED_STEP).round() + dir) * SPEED_STEP).clamp(0.25, 4.0)
}

/// A file dropped by REFRACTPLAYER_TEST_CLICKS.
#[derive(Debug)]
struct TestDrop(PathBuf);

impl egui::DroppedFile for TestDrop {
    fn path(&self) -> &Path {
        &self.0
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

const TITLE_H: f32 = 40.0;
const BAR_H: f32 = 96.0;
const SUBS_H: f32 = 172.0;

struct Settings {
    volume: f64,
    muted: bool,
    hwdec: bool,
    resume: bool,
    looping: bool,
    on_top: bool,
    updates: bool,
    smooth: bool,
    speed: f64,
    /// go on to the next file in the folder when one ends
    autoplay: bool,
    sub_scale: f64,
}

impl Settings {
    fn path() -> PathBuf {
        crate::data_dir().join("settings.txt")
    }
    fn load() -> Self {
        let text = std::fs::read_to_string(Self::path()).unwrap_or_default();
        let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('=').map(str::trim).map(str::to_owned));
        // quiet by default
        Settings {
            volume: get("volume").and_then(|v| v.parse().ok()).unwrap_or(30.0f64).clamp(0.0, 100.0),
            muted: get("muted").is_some_and(|v| v == "true"),
            hwdec: get("hwdec").is_none_or(|v| v != "false"),
            resume: get("resume").is_none_or(|v| v != "false"),
            looping: get("loop").is_some_and(|v| v == "true"),
            on_top: get("on_top").is_some_and(|v| v == "true"),
            updates: get("updates").is_none_or(|v| v != "false"),
            smooth: get("smooth").is_some_and(|v| v == "true"),
            speed: get("speed").and_then(|v| v.parse().ok()).filter(|v: &f64| v.is_finite()).unwrap_or(1.0).clamp(0.25, 4.0),
            autoplay: get("autoplay").is_some_and(|v| v == "true"),
            sub_scale: get("sub_scale").and_then(|v| v.parse().ok()).filter(|v: &f64| v.is_finite()).unwrap_or(1.0).clamp(0.5, 3.0),
        }
    }
    fn save(&self) {
        let _ = std::fs::write(
            Self::path(),
            format!(
                "volume={:.0}\nmuted={}\nhwdec={}\nresume={}\nloop={}\non_top={}\nupdates={}\nsmooth={}\nspeed={:.2}\nautoplay={}\nsub_scale={:.1}\n",
                self.volume, self.muted, self.hwdec, self.resume, self.looping, self.on_top, self.updates, self.smooth, self.speed, self.autoplay, self.sub_scale
            ),
        );
    }
    /// The glass is kept as a file the start-up code checks before the window opens.
    fn glass_wanted() -> bool {
        !crate::data_dir().join("noglass").exists()
    }
    fn set_glass_wanted(on: bool) {
        let f = crate::data_dir().join("noglass");
        let _ = if on { std::fs::remove_file(f) } else { std::fs::write(f, b"off") };
    }
}

#[derive(Default)]
struct ConvertUi {
    open: bool,
    source: Option<PathBuf>,
    preset: usize,
    quality: usize,
    use_hw: bool,
    job: Option<Job>,
    error: Option<String>,
}

struct Selftest {
    loaded_at: Option<Instant>,
    shot: bool,
    done_at: Option<Instant>,
}

pub struct App {
    hwnd: isize,
    mpv: Option<mpv::Mpv>,
    mpv_error: Option<String>,
    video: Option<win::VideoWindow>,
    glass: glass::Glass,
    file: Option<PathBuf>,
    loaded: bool,
    play_error: Option<String>,
    settings: Settings,
    seek_drag: Option<f64>,
    last_seek_sent: f64,
    last_activity: f64,
    last_disable: f64,
    toast: Option<(String, f64)>,
    convert: ConvertUi,
    settings_open: bool,
    test_clicks_done: usize,
    /// a test drag in progress: (from, to, start time)
    test_drag: Option<(egui::Pos2, egui::Pos2, f64)>,
    hw: Arc<Mutex<Option<HwEncoders>>>,
    selftest: Option<Selftest>,
    /// mpv's video-zoom (log2: 1.0 is 200%) and pan, in fractions of the zoomed picture
    zoom: f64,
    pan: (f64, f64),
    rounded: bool,
    updater: Updater,
    /// the first update check waits until start-up is over
    update_checked: bool,
    update_failed_seen: bool,
    /// subtitles dropped together with a video, added once it has loaded
    pending_subs: Vec<PathBuf>,
    /// the subtitle panel above the control bar
    subs_open: bool,
    /// seconds the subtitles run late (per file)
    sub_delay: f64,
    /// the current file was seen playing, so its end counts for autoplay
    end_armed: bool,
}

/// mpv started before the main window: the hidden video window it draws into and the file it is
/// loading, paused.
pub struct Early {
    video: win::VideoWindow,
    mpv: mpv::Mpv,
    file: PathBuf,
}

impl Early {
    pub fn start(file: &std::path::Path, selftest: bool) -> Option<Self> {
        let video = win::VideoWindow::new_detached()?;
        let settings = Settings::load();
        let mpv = start_engine(video.hwnd, &settings, selftest).map_err(|e| log::warn!("early mpv: {e}")).ok()?;
        mpv.set_bool("pause", true);
        set_start(&mpv, file, settings.resume && !selftest);
        mpv.load(file).ok()?;
        Some(Early { video, mpv, file: file.to_path_buf() })
    }
}

fn start_engine(wid: isize, settings: &Settings, selftest: bool) -> Result<mpv::Mpv, String> {
    let m = mpv::Mpv::new(wid, settings.volume)?;
    m.set_bool("mute", settings.muted || selftest || std::env::var_os("REFRACTPLAYER_CAPTURE").is_some());
    apply_engine_settings(&m, settings, selftest);
    Ok(m)
}

/// Positions to resume from, one `seconds<TAB>path` per line, newest last.
fn resume_path() -> PathBuf {
    crate::data_dir().join("resume.txt")
}

fn resume_read() -> Vec<(f64, String)> {
    std::fs::read_to_string(resume_path())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('\t').and_then(|(t, p)| Some((t.parse().ok()?, p.to_owned()))))
        .collect()
}

fn resume_write(path: &Path, pos: Option<f64>) {
    let key = path.to_string_lossy().into_owned();
    let mut list: Vec<(f64, String)> = resume_read().into_iter().filter(|(_, p)| *p != key).collect();
    if let Some(t) = pos {
        list.push((t, key));
    }
    let skip = list.len().saturating_sub(300);
    let text: String = list.iter().skip(skip).map(|(t, p)| format!("{t:.1}\t{p}\n")).collect();
    let _ = std::fs::write(resume_path(), text);
}

/// Tell mpv where the next file starts: where it was left, or the beginning.
fn set_start(m: &mpv::Mpv, path: &Path, resume: bool) {
    let key = path.to_string_lossy();
    let at = resume.then(|| resume_read().into_iter().rev().find(|(_, p)| *p == key).map(|(t, _)| t)).flatten();
    let _ = m.command(&["set", "start", &at.map_or("none".to_owned(), |t| format!("{t:.1}"))]);
}

fn apply_engine_settings(m: &mpv::Mpv, s: &Settings, selftest: bool) {
    let _ = m.command(&["set", "hwdec", if s.hwdec { "auto-safe" } else { "no" }]);
    let _ = selftest;
    // smooth motion: frames follow the screen's refresh rate and blend where the two don't line up
    let _ = m.command(&["set", "video-sync", if s.smooth { "display-resample" } else { "audio" }]);
    let _ = m.command(&["set", "interpolation", if s.smooth { "yes" } else { "no" }]);
    m.set_f64("speed", s.speed);
    m.set_f64("sub-scale", s.sub_scale);
    let _ = m.command(&["set", "loop-file", if s.looping { "inf" } else { "no" }]);
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, file: Option<PathBuf>, early: Option<Early>, selftest: bool, glass_on: bool) -> Self {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let hwnd = match cc.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
            _ => 0,
        };
        let settings = Settings::load();
        let (video, mpv, mpv_error, preloaded) = match early {
            Some(e) => {
                e.video.adopt(hwnd);
                (Some(e.video), Some(e.mpv), None, Some(e.file))
            }
            None => {
                let video = win::VideoWindow::new(hwnd);
                let (mpv, err) = match video.as_ref().map(|v| start_engine(v.hwnd, &settings, selftest)) {
                    Some(Ok(m)) => (Some(m), None),
                    Some(Err(e)) => (None, Some(e)),
                    None => (None, Some("could not create the video window".into())),
                };
                (video, mpv, err, None)
            }
        };
        if let Some(e) = &mpv_error {
            log::error!("mpv: {e}");
        }
        let hw = Arc::new(Mutex::new(None));
        {
            let (hw, ctx) = (hw.clone(), cc.egui_ctx.clone());
            std::thread::spawn(move || {
                // test encodes on the GPU: keep them out of the way of start-up
                std::thread::sleep(std::time::Duration::from_secs(4));
                *hw.lock().unwrap() = Some(convert::detect_hw());
                ctx.request_repaint();
            });
        }
        let mut app = App {
            hwnd,
            mpv,
            mpv_error,
            video,
            glass: glass::Glass::new(glass_on, hwnd),
            file: None,
            loaded: false,
            play_error: None,
            settings,
            seek_drag: None,
            last_seek_sent: 0.0,
            last_activity: 0.0,
            last_disable: -10.0,
            toast: None,
            convert: ConvertUi { quality: 1, use_hw: true, ..Default::default() },
            test_clicks_done: 0,
            test_drag: None,
            settings_open: std::env::args().any(|a| a == "--open-settings"),
            hw,
            selftest: selftest.then_some(Selftest { loaded_at: None, shot: false, done_at: None }),
            zoom: 0.0,
            pan: (0.0, 0.0),
            rounded: false,
            updater: Updater::new(),
            // tests never ask GitHub
            update_checked: selftest || std::env::var_os("REFRACTPLAYER_CAPTURE").is_some(),
            update_failed_seen: false,
            pending_subs: Vec::new(),
            subs_open: false,
            sub_delay: 0.0,
            end_armed: false,
        };
        cc.egui_ctx.request_repaint_after(std::time::Duration::from_secs(5));
        if app.settings.on_top {
            cc.egui_ctx.send_viewport_cmd(ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
        }
        if let Some(f) = preloaded {
            // already loading (paused) since before the window existed
            app.opened(&cc.egui_ctx, f);
        } else if let Some(f) = file {
            app.open(&cc.egui_ctx, f);
        }
        if std::env::args().any(|a| a == "--open-converter") {
            app.open_converter();
        }
        log::info!("window ready");
        app
    }

    /// Add subtitles to the video, now or as soon as it has loaded.
    fn add_subtitles(&mut self, now: f64, subs: Vec<PathBuf>) {
        if self.file.is_none() || self.play_error.is_some() {
            self.toast(now, "Open a video first, then add the subtitles");
        } else if let (true, Some(m)) = (self.loaded, &self.mpv) {
            for s in &subs {
                log::info!("add subtitles {}", s.display());
                m.add_subtitle(s);
            }
        } else {
            self.pending_subs.extend(subs);
        }
    }

    fn set_sub_delay(&mut self, now: f64, v: f64) {
        // whole tenths, so repeated steps never drift
        self.sub_delay = (v * 10.0).round() / 10.0;
        if let Some(m) = &self.mpv {
            m.set_f64("sub-delay", self.sub_delay);
        }
        self.toast(now, format!("Subtitle delay {}", fmt_delay(self.sub_delay)));
    }

    fn set_sub_scale(&mut self, v: f64) {
        self.settings.sub_scale = ((v * 10.0).round() / 10.0).clamp(0.5, 3.0);
        if let Some(m) = &self.mpv {
            m.set_f64("sub-scale", self.settings.sub_scale);
        }
        self.settings.save();
    }

    fn set_speed(&mut self, now: f64, v: f64) {
        self.settings.speed = v;
        if let Some(m) = &self.mpv {
            m.set_f64("speed", v);
        }
        self.settings.save();
        self.toast(now, format!("Speed {v:.2}x"));
    }

    fn open(&mut self, ctx: &egui::Context, path: PathBuf) {
        if is_subtitle(&path) {
            self.add_subtitles(ctx.input(|i| i.time), vec![path]);
            return;
        }
        self.pending_subs.clear();
        self.remember_position();
        let Some(m) = &self.mpv else { return };
        log::info!("open {}", path.display());
        self.loaded = false;
        self.play_error = None;
        set_start(m, &path, self.settings.resume && self.selftest.is_none());
        if let Err(e) = m.load(&path) {
            self.play_error = Some(e);
        }
        self.opened(ctx, path);
    }

    /// Everything after a file was handed to mpv: play, reset zoom, title.
    fn opened(&mut self, ctx: &egui::Context, path: PathBuf) {
        let Some(m) = &self.mpv else { return };
        m.set_bool("pause", false);
        self.zoom = 0.0;
        self.pan = (0.0, 0.0);
        m.set_f64("video-zoom", 0.0);
        m.set_f64("video-pan-x", 0.0);
        m.set_f64("video-pan-y", 0.0);
        self.sub_delay = 0.0;
        m.set_f64("sub-delay", 0.0);
        self.end_armed = false;
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        ctx.send_viewport_cmd(ViewportCommand::Title(format!("{name} - RefractPlayer")));
        self.file = Some(path);
    }

    /// Save where the current file stopped (Settings > Resume), or forget it near the end.
    fn remember_position(&self) {
        let (Some(m), true, Some(file)) = (&self.mpv, self.loaded, &self.file) else { return };
        if !self.settings.resume || self.selftest.is_some() {
            return;
        }
        let pos = m.get_f64("time-pos").unwrap_or(0.0);
        let dur = m.get_f64("duration").unwrap_or(0.0);
        let keep = pos >= 10.0 && !(dur > 0.0 && pos > dur - 10.0);
        resume_write(file, keep.then_some(pos));
    }

    fn toast(&mut self, now: f64, text: impl Into<String>) {
        self.toast = Some((text.into(), now));
    }

    fn pick_file() -> Option<PathBuf> {
        rfd::FileDialog::new().add_filter("Video and audio", MEDIA_EXTS).add_filter("All files", &["*"]).pick_file()
    }

    fn step_file(&mut self, ctx: &egui::Context, dir: i32) {
        let Some(cur) = &self.file else { return };
        if let Some(p) = sibling(cur, dir) {
            self.open(ctx, p);
        }
    }

    fn set_volume(&mut self, v: f64) {
        self.settings.volume = v.clamp(0.0, 100.0);
        if let Some(m) = &self.mpv {
            m.set_f64("volume", self.settings.volume);
            if self.settings.muted && v > 0.0 {
                self.settings.muted = false;
                m.set_bool("mute", false);
            }
        }
    }

    fn toggle_mute(&mut self) {
        self.settings.muted = !self.settings.muted;
        if let Some(m) = &self.mpv {
            m.set_bool("mute", self.settings.muted);
        }
        self.settings.save();
    }

    fn seek_rel(&self, secs: f64) {
        if let Some(m) = &self.mpv {
            m.command_async(&["seek", &format!("{secs}"), "relative"]);
        }
    }

    fn toggle_pause(&self) {
        if let Some(m) = &self.mpv {
            if m.get_bool("eof-reached").unwrap_or(false) {
                m.command_async(&["seek", "0", "absolute"]);
            }
            m.command_async(&["cycle", "pause"]);
        }
    }

    fn cycle_track(&mut self, now: f64, kind: &str) {
        let Some(m) = &self.mpv else { return };
        let _ = m.command(&["cycle", kind]);
        let (prop, label) = if kind == "sid" { ("current-tracks/sub", "Subtitles") } else { ("current-tracks/audio", "Audio") };
        let text = match m.get_string(&format!("{prop}/id")) {
            None => format!("{label}: off"),
            Some(id) => {
                let title = m.get_string(&format!("{prop}/title"));
                let lang = m.get_string(&format!("{prop}/lang"));
                let name = [lang, title].into_iter().flatten().collect::<Vec<_>>().join(" - ");
                if name.is_empty() { format!("{label}: track {id}") } else { format!("{label}: {name}") }
            }
        };
        self.toast(now, text);
    }

    fn snapshot(&mut self, now: f64) {
        if let Some(m) = &self.mpv {
            match m.command(&["screenshot", "video"]) {
                Ok(()) => self.toast(now, "Snapshot saved to the Desktop"),
                Err(e) => self.toast(now, format!("Snapshot failed: {e}")),
            }
        }
    }
}

impl eframe::App for App {
    /// Developer test: REFRACTPLAYER_TEST_CLICKS="1.5:560,190;2.0:560,252" clicks those points
    /// (seconds after start : logical x,y) through egui's own input, so UI tests need no real mouse.
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        let Some(spec) = std::env::var_os("REFRACTPLAYER_TEST_CLICKS") else { return };
        // an idle window draws no frames, and the clicks only land on a frame
        _ctx.request_repaint_after(std::time::Duration::from_millis(100));
        let t = crate::STARTED.get().map_or(0.0, |s| s.elapsed().as_secs_f64());
        // a drag runs over 2 s: press, move a little every frame, release
        if let Some((a, b, t0)) = self.test_drag {
            let k = ((t - t0) / 2.0).clamp(0.0, 1.0) as f32;
            let pos = a + (b - a) * k;
            raw.events.push(egui::Event::PointerMoved(pos));
            if k >= 1.0 {
                raw.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
                self.test_drag = None;
                log::info!("test drag done");
            }
            _ctx.request_repaint();
            return;
        }
        for (i, item) in spec.to_string_lossy().split(';').enumerate() {
            let Some((at, xy)) = item.split_once(':') else { continue };
            // "f" before a path drops that file, "k" before a key name presses it
            if xy.starts_with(['f', 'k']) {
                if at.parse::<f64>().is_ok_and(|at| t >= at) && i >= self.test_clicks_done {
                    self.test_clicks_done = i + 1;
                    if let Some(f) = xy.strip_prefix('f') {
                        raw.dropped_files.push(Arc::new(TestDrop(PathBuf::from(f))));
                    } else if let Some(key) = Key::from_name(&xy[1..]) {
                        for pressed in [true, false] {
                            raw.events.push(egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE });
                        }
                    }
                    log::info!("test input {i}: {xy}");
                    break;
                }
                continue;
            }
            // "z" before the point: one zoom step (Ctrl+scroll) toward it instead of a click
            let (zoom, xy) = match xy.strip_prefix('z') { Some(r) => (true, r), None => (false, xy) };
            // "d" before "x1,y1>x2,y2": drag between the two points
            if let Some(r) = xy.strip_prefix('d') {
                let pt = |s: &str| s.split_once(',').and_then(|(x, y)| Some(pos2(x.parse().ok()?, y.parse().ok()?)));
                let (Some((a, b)), Ok(at)) = (r.split_once('>').and_then(|(a, b)| Some((pt(a)?, pt(b)?))), at.parse::<f64>()) else { continue };
                if t >= at && i >= self.test_clicks_done {
                    self.test_clicks_done = i + 1;
                    raw.events.push(egui::Event::PointerMoved(a));
                    raw.events.push(egui::Event::PointerButton { pos: a, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
                    self.test_drag = Some((a, b, t));
                    log::info!("test drag {i} from {a:?} to {b:?}");
                    _ctx.request_repaint();
                    break;
                }
                continue;
            }
            let Some((x, y)) = xy.split_once(',') else { continue };
            let (Ok(at), Ok(x), Ok(y)) = (at.parse::<f64>(), x.parse::<f32>(), y.parse::<f32>()) else { continue };
            if t >= at && i >= self.test_clicks_done {
                self.test_clicks_done = i + 1;
                let pos = pos2(x, y);
                let m = egui::Modifiers::NONE;
                raw.events.push(egui::Event::PointerMoved(pos));
                if zoom {
                    raw.events.push(egui::Event::Zoom(1.25));
                    self.test_clicks_done = i + 1;
                    break;
                }
                raw.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: m });
                raw.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: m });
                log::info!("test click {i} at {x},{y}");
                break;
            }
        }
    }

    fn clear_color(&self, _v: &egui::Visuals) -> [f32; 4] {
        if self.glass.layered() { [0.0; 4] } else { egui::Rgba::from(BG).to_array() }
    }

    /// Also runs while the window is minimized and `ui` does not, so playback goes on to the next file.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = ctx.input(|i| i.time);
        let mut sub_result = None;
        if let Some(m) = &self.mpv {
            for ev in m.events() {
                match ev {
                    mpv::Event::FileLoaded => {
                        // the resume point applies to this file only (and not to loop restarts)
                        let _ = m.command(&["set", "start", "none"]);
                        self.loaded = true;
                        self.play_error = None;
                        for s in self.pending_subs.drain(..) {
                            m.add_subtitle(&s);
                        }
                        let ms = crate::STARTED.get().map_or(0, |s| s.elapsed().as_millis());
                        log::info!("file loaded ({ms} ms after start, at {:.1}s)", m.get_f64("time-pos").unwrap_or(0.0));
                        if let Some(t) = &mut self.selftest {
                            t.loaded_at = Some(Instant::now());
                        }
                    }
                    mpv::Event::EndFile { error: Some(e), .. } => {
                        log::warn!("could not play: {e}");
                        self.loaded = false;
                        self.play_error = Some(e);
                    }
                    mpv::Event::EndFile { .. } => {}
                    mpv::Event::SubtitleAdded { ok } => sub_result = Some(ok),
                }
            }
        }
        if let Some(ok) = sub_result {
            log::info!("subtitles added: {ok}");
            self.toast(now, if ok { "Subtitles added" } else { "Could not read those subtitles" });
        }
        if !self.loaded {
            return;
        }
        let Some(m) = &self.mpv else { return };
        let (pos, dur) = (m.get_f64("time-pos").unwrap_or(0.0), m.get_f64("duration").unwrap_or(0.0));
        if !m.get_bool("eof-reached").unwrap_or(false) {
            self.end_armed = true;
            if self.settings.autoplay {
                // mpv pauses at the end, and a paused window stops drawing: keep looking near it
                if dur > 0.0 && pos > dur - 1.5 {
                    ctx.request_repaint_after(std::time::Duration::from_millis(200));
                } else if !m.get_bool("pause").unwrap_or(true) {
                    ctx.request_repaint_after(std::time::Duration::from_millis(1000));
                }
            }
        } else if self.end_armed && self.seek_drag.is_none() {
            self.end_armed = false;
            if self.settings.autoplay && !self.settings.looping && !self.convert.open && self.selftest.is_none() {
                self.step_file(ctx, 1);
            }
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if !self.rounded && self.hwnd != 0 {
            win::round_corners(self.hwnd);
            self.rounded = true;
        }
        self.glass.tick(fullscreen);
        let glass_on = self.glass.running();
        if !self.update_checked {
            if now > 5.0 {
                self.update_checked = true;
                if self.settings.updates {
                    self.updater.check(&ctx, false);
                }
            } else {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(5.1 - now));
            }
        }
        match self.updater.state() {
            update::State::Failed(msg) if !self.update_failed_seen => {
                self.update_failed_seen = true;
                if self.settings_open || msg.contains("install") {
                    self.toast(now, msg);
                }
            }
            update::State::Failed(_) => {}
            _ => self.update_failed_seen = false,
        }

        // ---------------------------------------------------------------- events
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        let (subs, media): (Vec<PathBuf>, Vec<PathBuf>) = dropped.into_iter().partition(|p| is_subtitle(p));
        if let Some(p) = media.into_iter().next() {
            if self.convert.open && self.convert.job.is_none() {
                self.convert.source = Some(p);
            } else {
                self.open(&ctx, p);
            }
        }
        if !subs.is_empty() && !self.convert.open {
            self.add_subtitles(now, subs);
        }
        if ctx.input(|i| i.pointer.delta() != egui::Vec2::ZERO || i.pointer.any_down() || !i.keys_down.is_empty()) {
            self.last_activity = now;
        }

        // ---------------------------------------------------------------- state
        let (paused, pos, dur, vw, vh) = match &self.mpv {
            Some(m) if self.loaded => (
                m.get_bool("pause").unwrap_or(true),
                m.get_f64("time-pos").unwrap_or(0.0),
                m.get_f64("duration").unwrap_or(0.0),
                m.get_i64("dwidth").unwrap_or(0),
                m.get_i64("dheight").unwrap_or(0),
            ),
            _ => (true, 0.0, 0.0, 0, 0),
        };
        let has_video = self.loaded && vw > 0 && vh > 0;
        self.keys(&ctx, now, fullscreen);

        // ---------------------------------------------------------------- layout
        let screen = ctx.content_rect();
        let ppp = ctx.pixels_per_point();
        let modal = self.convert.open || self.settings_open;
        let controls_shown = !fullscreen || paused || now - self.last_activity < 2.5 || modal || self.subs_open;
        // a click beside the subtitle panel only closes it
        let popup = self.subs_open;
        let middle = if fullscreen {
            screen
        } else {
            Rect::from_min_max(pos2(screen.left(), screen.top() + TITLE_H), pos2(screen.right(), screen.bottom() - BAR_H))
        };
        let mut video_rect = has_video.then(|| {
            let area = if fullscreen { middle } else { middle.shrink2(vec2(12.0, 4.0)) };
            snap(fit(area, vw as f32, vh as f32), ppp)
        });
        // without the layered window the controls cannot float over the picture
        if !self.glass.layered() {
            if modal {
                video_rect = None;
            } else if fullscreen && controls_shown {
                video_rect = video_rect.map(|r| {
                    let area = Rect::from_min_max(pos2(screen.left(), screen.top() + TITLE_H), pos2(screen.right(), screen.bottom() - BAR_H));
                    snap(fit(area, r.width(), r.height()), ppp)
                });
            }
            if popup && !modal {
                video_rect = video_rect.map(|r| {
                    let area = Rect::from_min_max(middle.min, pos2(middle.right(), screen.bottom() - BAR_H - SUBS_H - 12.0));
                    snap(fit(area, r.width(), r.height()), ppp)
                });
            }
        }
        if let Some(v) = &mut self.video {
            v.place(video_rect.map(|r| windows::Win32::Foundation::RECT {
                left: (r.left() * ppp).round() as i32,
                top: (r.top() * ppp).round() as i32,
                right: (r.right() * ppp).round() as i32,
                bottom: (r.bottom() * ppp).round() as i32,
            }));
            if self.loaded && now - self.last_disable > 1.0 {
                v.disable_children();
                self.last_disable = now;
            }
        }

        // ---------------------------------------------------------------- backdrop
        let painter = ui.painter().clone();
        if !fullscreen {
            let fill = if glass_on {
                Color32::from_rgba_unmultiplied(0x05, 0x07, 0x0E, (self.glass.wash() * 255.0) as u8)
            } else {
                BG
            };
            paint_around(&painter, screen, video_rect, fill);
            // a faint lit edge on the glass
            painter.rect_stroke(screen.shrink(0.5), 8.0, Stroke::new(1.0, Color32::from_white_alpha(18)), egui::StrokeKind::Inside);
        } else if video_rect.is_none() {
            painter.rect_filled(screen, 0.0, Color32::BLACK);
        }

        // ---------------------------------------------------------------- middle
        let mid = ui.interact(middle, Id::new("middle"), Sense::click_and_drag());
        if self.loaded {
            if mid.clicked() && !modal && !popup {
                self.toggle_pause();
            }
            if mid.double_clicked() {
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!fullscreen));
            }
        } else if mid.clicked() && !modal && !popup {
            if let Some(p) = Self::pick_file() {
                self.open(&ctx, p);
            }
        }
        // Ctrl+scroll zooms toward the pointer; drag moves the zoomed picture
        if let (Some(vr), false) = (video_rect, modal) {
            let zoom_delta = ctx.input(|i| i.zoom_delta());
            if mid.hovered() && (zoom_delta - 1.0).abs() > 1e-4 {
                let at = mid.hover_pos().unwrap_or(vr.center());
                self.zoom_by(f64::from(zoom_delta).log2(), at, vr);
                self.toast(now, format!("Zoom {:.0}%", 2f64.powf(self.zoom) * 100.0));
            }
            if mid.dragged() && self.zoom > 0.0 {
                let d = mid.drag_delta();
                let s = 2f64.powf(self.zoom);
                self.pan.0 += f64::from(d.x / vr.width()) / s;
                self.pan.1 += f64::from(d.y / vr.height()) / s;
                self.apply_zoom();
                ctx.set_cursor_icon(CursorIcon::Grabbing);
            } else if mid.hovered() && self.zoom > 0.0 {
                ctx.set_cursor_icon(CursorIcon::Grab);
            }
        }
        if mid.hovered() && !ctx.input(|i| i.modifiers.ctrl) {
            let wheel = ctx.input(|i| i.smooth_scroll_delta.y);
            if wheel != 0.0 && !modal {
                self.set_volume(self.settings.volume + f64::from(wheel) / 12.0);
                self.toast(now, format!("Volume {:.0}%", self.settings.volume));
            }
        }
        if !has_video {
            self.idle_panel(ui, middle, now);
        }

        // ---------------------------------------------------------------- chrome
        if fullscreen {
            if controls_shown {
                gradient(&painter, Rect::from_min_max(screen.left_top(), pos2(screen.right(), screen.top() + 90.0)), 150, 0);
                gradient(&painter, Rect::from_min_max(pos2(screen.left(), screen.bottom() - 150.0), screen.right_bottom()), 0, 190);
                let name = self.file_name();
                painter.text(pos2(screen.left() + 24.0, screen.top() + 28.0), Align2::LEFT_CENTER, name, style::bold_font(15.0), TEXT);
                let r = Rect::from_center_size(pos2(screen.right() - 34.0, screen.top() + 28.0), vec2(40.0, 40.0));
                if icon_btn(ui, r, "fs-exit", icon::WINDOWED, 16.0, TEXT).on_hover_text("Leave full screen (Esc)").clicked() {
                    ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
                }
                self.control_bar(ui, Rect::from_min_max(pos2(screen.left(), screen.bottom() - BAR_H), screen.right_bottom()), now, paused, pos, dur, true);
            } else {
                ctx.set_cursor_icon(CursorIcon::None);
            }
        } else {
            self.title_bar(ui, Rect::from_min_max(screen.left_top(), pos2(screen.right(), screen.top() + TITLE_H)), maximized);
            self.control_bar(ui, Rect::from_min_max(pos2(screen.left(), screen.bottom() - BAR_H), screen.right_bottom()), now, paused, pos, dur, false);
        }

        if self.convert.open {
            self.convert_panel(ui, screen, now, dur);
        }
        if self.subs_open {
            if modal {
                self.subs_open = false;
            } else {
                self.subs_panel(ui, screen, now);
            }
        }
        if self.settings_open {
            self.settings_panel(ui, screen, now);
        }

        if let Some((text, at)) = &self.toast {
            let age = now - at;
            if age > 2.2 {
                self.toast = None;
            } else {
                let alpha = (((2.2 - age) / 0.3).min(1.0) * 255.0) as u8;
                let g = painter.layout_no_wrap(text.clone(), style::font(13.5), Color32::from_white_alpha(alpha));
                let top = if fullscreen { 60.0 } else { TITLE_H + 14.0 };
                let r = Rect::from_center_size(pos2(screen.center().x, screen.top() + top + 16.0), g.size() + vec2(28.0, 14.0));
                painter.rect_filled(r, 16.0, Color32::from_black_alpha((alpha as f32 * 0.7) as u8));
                painter.galley(r.center() - g.size() / 2.0, g, TEXT);
                ctx.request_repaint();
            }
        }

        if !fullscreen && !maximized {
            resize_edges(&ctx);
        }
        self.run_selftest(&ctx, pos, vw, vh);

        // repaint while something moves; otherwise only on input
        if self.loaded && !paused {
            ctx.request_repaint_after(std::time::Duration::from_millis(if controls_shown { 200 } else { 1000 }));
        } else if fullscreen && !controls_shown {
            ctx.request_repaint_after(std::time::Duration::from_millis(1000));
        }
        if fullscreen && paused == false && now - self.last_activity < 2.6 {
            ctx.request_repaint_after(std::time::Duration::from_millis(300));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.remember_position();
        self.settings.save();
        if let Some(job) = &self.convert.job {
            if matches!(job.status(), Status::Running { .. }) {
                job.cancel();
            }
        }
        if let Some(m) = self.mpv.take() {
            // hide at once so closing feels instant, then let mpv stop without blocking this thread
            win::hide(self.hwnd);
            let job = m.shutdown_in_background();
            let t0 = std::time::Instant::now();
            while !job.is_finished() && t0.elapsed() < std::time::Duration::from_millis(2500) {
                win::pump_messages();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            if !job.is_finished() {
                log::warn!("mpv did not stop in time; leaving anyway");
                std::process::exit(0);
            }
        }
    }
}

impl App {
    fn file_name(&self) -> String {
        self.file.as_ref().and_then(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    fn keys(&mut self, ctx: &egui::Context, now: f64, fullscreen: bool) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let pressed = |k: Key| ctx.input(|i| i.key_pressed(k));
        let ctrl = ctx.input(|i| i.modifiers.ctrl);
        if pressed(Key::Escape) {
            if self.subs_open {
                self.subs_open = false;
            } else if self.settings_open {
                self.settings_open = false;
            } else if self.convert.open && self.convert.job.as_ref().is_none_or(|j| !matches!(j.status(), Status::Running { .. })) {
                self.convert.open = false;
            } else if fullscreen {
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
            }
        }
        if ctrl && pressed(Key::O) {
            if let Some(p) = Self::pick_file() {
                self.open(ctx, p);
            }
            return;
        }
        if self.convert.open || self.settings_open {
            return;
        }
        if pressed(Key::Space) || pressed(Key::K) {
            self.toggle_pause();
        }
        if pressed(Key::ArrowLeft) {
            self.seek_rel(-5.0);
        }
        if pressed(Key::ArrowRight) {
            self.seek_rel(5.0);
        }
        if pressed(Key::J) {
            self.seek_rel(-10.0);
        }
        if pressed(Key::L) {
            self.seek_rel(10.0);
        }
        if pressed(Key::ArrowUp) || pressed(Key::ArrowDown) {
            let d = if pressed(Key::ArrowUp) { 5.0 } else { -5.0 };
            self.set_volume(self.settings.volume + d);
            self.settings.save();
            self.toast(now, format!("Volume {:.0}%", self.settings.volume));
        }
        if pressed(Key::M) {
            self.toggle_mute();
            let t = if self.settings.muted { "Muted" } else { "Sound on" };
            self.toast(now, t);
        }
        if pressed(Key::F) || pressed(Key::Enter) {
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!fullscreen));
        }
        if pressed(Key::PageDown) || pressed(Key::N) {
            self.step_file(ctx, 1);
        }
        if pressed(Key::PageUp) || pressed(Key::P) {
            self.step_file(ctx, -1);
        }
        if pressed(Key::A) {
            self.cycle_track(now, "aid");
        }
        if pressed(Key::S) && !ctrl {
            self.cycle_track(now, "sid");
        }
        if pressed(Key::G) || pressed(Key::H) {
            self.set_sub_delay(now, self.sub_delay + if pressed(Key::H) { 0.1 } else { -0.1 });
        }
        // + and - too: [ and ] need AltGr on many European keyboards
        let slower = pressed(Key::OpenBracket) || (!ctrl && pressed(Key::Minus));
        let faster = pressed(Key::CloseBracket) || (!ctrl && (pressed(Key::Plus) || pressed(Key::Equals)));
        if slower || faster {
            self.set_speed(now, step_speed(self.settings.speed, if faster { 1.0 } else { -1.0 }));
        }
        if !ctrl && pressed(Key::Backspace) {
            self.set_speed(now, 1.0);
        }
        if ctrl && (pressed(Key::Num0) || pressed(Key::Backspace)) {
            self.zoom = 0.0;
            self.pan = (0.0, 0.0);
            self.apply_zoom();
            self.toast(now, "Zoom 100%");
        }
        if pressed(Key::C) {
            self.open_converter();
        }
        if ctrl && pressed(Key::S) {
            self.snapshot(now);
        }
    }

    /// Zoom by `steps` (log2) keeping the point of the picture under `at` where it is.
    fn zoom_by(&mut self, steps: f64, at: Pos2, vr: Rect) {
        let old = 2f64.powf(self.zoom);
        self.zoom = (self.zoom + steps).clamp(0.0, 3.0);
        let new = 2f64.powf(self.zoom);
        // pointer offset from the picture's centre, in fractions of its unzoomed size
        let u = (f64::from((at.x - vr.center().x) / vr.width()), f64::from((at.y - vr.center().y) / vr.height()));
        self.pan.0 = u.0 / new - u.0 / old + self.pan.0;
        self.pan.1 = u.1 / new - u.1 / old + self.pan.1;
        self.apply_zoom();
    }

    /// Send zoom and pan to mpv, keeping the picture over the whole frame (no empty edges).
    fn apply_zoom(&mut self) {
        let s = 2f64.powf(self.zoom);
        let lim = (1.0 - 1.0 / s) / 2.0;
        self.pan = (self.pan.0.clamp(-lim, lim), self.pan.1.clamp(-lim, lim));
        if self.zoom <= 0.0 {
            self.pan = (0.0, 0.0);
        }
        if let Some(m) = &self.mpv {
            m.set_f64("video-zoom", self.zoom);
            m.set_f64("video-pan-x", self.pan.0);
            m.set_f64("video-pan-y", self.pan.1);
        }
    }

    /// The update pill and the settings button: install, or say how this copy updates.
    fn update_clicked(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        match self.updater.state() {
            update::State::Available(_) => match self.updater.install {
                Install::Folder => self.updater.install(ctx),
                Install::Winget => self.toast(now, "Installed with winget: run  winget upgrade RefractPlayer"),
                Install::ReadOnly => {
                    let _ = std::process::Command::new("explorer").arg(update::RELEASES).spawn();
                }
            },
            update::State::Ready(_) => self.restart(ctx),
            _ => {}
        }
    }

    /// Starts the new version on the same file (it resumes there) and closes this one.
    fn restart(&mut self, ctx: &egui::Context) {
        self.remember_position();
        self.settings.save();
        // the running exe has been renamed to *.old by now: start the one under the real name
        let Some(exe) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("RefractPlayer.exe"))) else { return };
        let mut cmd = std::process::Command::new(exe);
        // keep the window where it was placed (--at), then the open file
        let args: Vec<String> = std::env::args().skip(1).collect();
        if let Some(i) = args.iter().position(|a| a == "--at") {
            cmd.args(&args[i..(i + 2).min(args.len())]);
        }
        if let Some(f) = &self.file {
            cmd.arg(f);
        }
        match cmd.spawn() {
            Ok(_) => ctx.send_viewport_cmd(ViewportCommand::Close),
            Err(e) => log::error!("restart: {e}"),
        }
    }

    fn open_converter(&mut self) {
        self.settings_open = false;
        self.convert.open = true;
        if self.convert.job.is_none() || self.convert.source.is_none() {
            self.convert.source = self.file.clone();
        }
    }

    fn title_bar(&mut self, ui: &mut Ui, rect: Rect, maximized: bool) {
        let p = ui.painter().clone();
        let ctx = ui.ctx().clone();
        // wordmark: a pane of glass with a play mark
        let logo = Rect::from_center_size(pos2(rect.left() + 26.0, rect.center().y), vec2(18.0, 18.0));
        p.rect_filled(logo, 5.0, Color32::from_white_alpha(30));
        p.rect_stroke(logo, 5.0, Stroke::new(1.0, Color32::from_white_alpha(70)), egui::StrokeKind::Inside);
        let c = logo.center();
        p.add(egui::Shape::convex_polygon(
            vec![c + vec2(-3.0, -4.5), c + vec2(4.5, 0.0), c + vec2(-3.0, 4.5)],
            TEXT,
            Stroke::NONE,
        ));
        let x = p.text(pos2(logo.right() + 9.0, rect.center().y), Align2::LEFT_CENTER, "RefractPlayer", style::bold_font(14.0), TEXT).right();
        let name = self.file_name();
        let buttons_w = 46.0 * 3.0 + 44.0 * 3.0;
        if !name.is_empty() {
            let max_w = (rect.right() - buttons_w - x - 30.0).max(40.0);
            let g = p.layout(name, style::font(13.0), DIM, max_w);
            let first_row = g.rows.first().map(|r| r.row.glyphs.len()).unwrap_or(0);
            let _ = first_row;
            p.with_clip_rect(Rect::from_min_max(pos2(x + 12.0, rect.top()), pos2(x + 12.0 + max_w, rect.bottom())))
                .galley(pos2(x + 12.0, rect.center().y - g.rows.first().map_or(8.0, |r| r.height() / 2.0)), g, DIM);
        }

        // window buttons
        let mut right = rect.right();
        let wins = [(icon::WIN_CLOSE, 0usize), (if maximized { icon::WIN_RESTORE } else { icon::WIN_MAX }, 1), (icon::WIN_MIN, 2)];
        for (glyph, kind) in wins {
            let r = Rect::from_min_max(pos2(right - 46.0, rect.top()), pos2(right, rect.top() + 36.0));
            let resp = ui.interact(r, Id::new(("win", kind)), Sense::click());
            if resp.hovered() {
                let fill = if kind == 0 { Color32::from_rgb(0xE8, 0x11, 0x23) } else { Color32::from_white_alpha(22) };
                let cr = if kind == 0 && !maximized { egui::CornerRadius { ne: 8, ..Default::default() } } else { egui::CornerRadius::ZERO };
                p.rect_filled(r, cr, fill);
            }
            p.text(r.center(), Align2::CENTER_CENTER, glyph.to_string(), style::icon_font(10.0), TEXT);
            if resp.clicked() {
                match kind {
                    0 => ctx.send_viewport_cmd(ViewportCommand::Close),
                    1 => ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized)),
                    _ => ctx.send_viewport_cmd(ViewportCommand::Minimized(true)),
                }
            }
            right -= 46.0;
        }
        // open and convert
        right -= 6.0;
        let conv = Rect::from_center_size(pos2(right - 20.0, rect.center().y), vec2(36.0, 30.0));
        if icon_btn(ui, conv, "t-convert", icon::CONVERT, 15.0, TEXT).on_hover_text("Convert (C)").clicked() {
            self.open_converter();
        }
        let gear = Rect::from_center_size(pos2(right - 62.0, rect.center().y), vec2(36.0, 30.0));
        if icon_btn(ui, gear, "t-settings", icon::SETTINGS, 15.0, TEXT).on_hover_text("Settings").clicked() {
            self.settings_open = !self.settings_open;
            self.convert.open = false;
        }
        let open = Rect::from_center_size(pos2(right - 104.0, rect.center().y), vec2(36.0, 30.0));
        if icon_btn(ui, open, "t-open", icon::OPEN, 15.0, TEXT).on_hover_text("Open a file (Ctrl+O)").clicked() {
            if let Some(f) = Self::pick_file() {
                self.open(&ctx, f);
            }
        }
        // an update, when there is one
        let mut drag_end = open.left() - 4.0;
        let label = match self.updater.state() {
            update::State::Available(r) => Some((icon::DOWNLOAD, format!("Update to {}", r.version), true)),
            update::State::Downloading { done, total, .. } if total > 0 => {
                Some((icon::DOWNLOAD, format!("Updating {}%", (done * 100 / total).min(99)), false))
            }
            update::State::Downloading { .. } => Some((icon::DOWNLOAD, "Updating".to_owned(), false)),
            update::State::Ready(_) => Some((icon::REFRESH, "Restart to update".to_owned(), true)),
            _ => None,
        };
        if let Some((glyph, text, primary)) = label {
            let w = p.layout_no_wrap(text.clone(), style::font(13.5), TEXT).size().x + 46.0;
            let r = Rect::from_min_size(pos2(open.left() - 8.0 - w, rect.center().y - 14.0), vec2(w, 28.0));
            if r.left() > x + 40.0 {
                drag_end = r.left() - 4.0;
                if pill(ui, r, "t-update", glyph, &text, primary).clicked() {
                    self.update_clicked(&ctx);
                }
            }
        }
        // drag the window by the rest of the bar
        let drag = Rect::from_min_max(rect.left_top(), pos2(drag_end, rect.bottom()));
        let resp = ui.interact(drag, Id::new("drag"), Sense::click_and_drag());
        if resp.double_clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        } else if resp.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn control_bar(&mut self, ui: &mut Ui, rect: Rect, now: f64, paused: bool, pos: f64, dur: f64, overlay: bool) {
        let p = ui.painter().clone();
        let ctx = ui.ctx().clone();
        let _ = overlay;
        // seek row
        let row_y = rect.top() + 24.0;
        let shown = self.seek_drag.unwrap_or(pos);
        p.text(pos2(rect.left() + 20.0, row_y), Align2::LEFT_CENTER, fmt_time(shown), style::font(12.5), DIM);
        p.text(pos2(rect.right() - 20.0, row_y), Align2::RIGHT_CENTER, fmt_time(dur), style::font(12.5), DIM);
        let bar = Rect::from_min_max(pos2(rect.left() + 74.0, row_y - 2.0), pos2(rect.right() - 74.0, row_y + 2.0));
        let hit = ui.interact(bar.expand2(vec2(0.0, 9.0)), Id::new("seek"), Sense::click_and_drag());
        let active = hit.hovered() || hit.dragged();
        let thick = if active { bar.expand2(vec2(0.0, 1.5)) } else { bar };
        p.rect_filled(thick, 3.0, Color32::from_white_alpha(46));
        let frac = if dur > 0.0 { (shown / dur).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let filled = Rect::from_min_max(thick.min, pos2(thick.left() + thick.width() * frac, thick.bottom()));
        p.rect_filled(filled, 3.0, ACCENT);
        if active && dur > 0.0 {
            p.circle_filled(pos2(filled.right(), bar.center().y), 6.5, TEXT);
            if let Some(hp) = hit.hover_pos() {
                let t = f64::from(((hp.x - bar.left()) / bar.width()).clamp(0.0, 1.0)) * dur;
                let g = p.layout_no_wrap(fmt_time(t), style::font(12.0), TEXT);
                let r = Rect::from_center_size(pos2(hp.x, bar.top() - 18.0), g.size() + vec2(12.0, 6.0));
                p.rect_filled(r, 6.0, Color32::from_black_alpha(190));
                p.galley(r.center() - g.size() / 2.0, g, TEXT);
            }
        }
        if dur > 0.0 {
            if let Some(pp) = hit.interact_pointer_pos().filter(|_| hit.dragged() || hit.clicked() || hit.drag_stopped()) {
                let t = f64::from(((pp.x - bar.left()) / bar.width()).clamp(0.0, 1.0)) * dur;
                if hit.dragged() && !hit.drag_stopped() {
                    self.seek_drag = Some(t);
                    if now - self.last_seek_sent > 0.08 {
                        self.last_seek_sent = now;
                        if let Some(m) = &self.mpv {
                            m.command_async(&["seek", &format!("{t:.3}"), "absolute+keyframes"]);
                        }
                    }
                }
                if hit.clicked() || hit.drag_stopped() {
                    self.seek_drag = None;
                    if let Some(m) = &self.mpv {
                        m.command_async(&["seek", &format!("{t:.3}"), "absolute"]);
                    }
                }
            }
        }
        if !hit.dragged() && self.seek_drag.is_some() && !ctx.input(|i| i.pointer.any_down()) {
            self.seek_drag = None;
        }

        // buttons
        let y = rect.top() + 64.0;
        let cx = rect.center().x;
        let play = Rect::from_center_size(pos2(cx, y), vec2(44.0, 44.0));
        let resp = ui.interact(play, Id::new("play"), Sense::click());
        p.circle_filled(play.center(), 22.0, if resp.hovered() { Color32::WHITE } else { Color32::from_rgb(0xEE, 0xF1, 0xF6) });
        let glyph = if paused { icon::PLAY } else { icon::PAUSE };
        let nudge = if paused { vec2(1.5, 0.0) } else { vec2(0.0, 0.0) };
        p.text(play.center() + nudge, Align2::CENTER_CENTER, glyph.to_string(), style::icon_font(17.0), Color32::from_rgb(0x0A, 0x0D, 0x18));
        if resp.on_hover_text("Play / pause (Space)").clicked() {
            if self.loaded {
                self.toggle_pause();
            } else if let Some(f) = Self::pick_file() {
                self.open(&ctx, f);
            }
        }
        let prev = Rect::from_center_size(pos2(cx - 58.0, y), vec2(38.0, 38.0));
        if icon_btn(ui, prev, "prev", icon::PREV, 15.0, TEXT).on_hover_text("Previous file in the folder (PgUp)").clicked() {
            self.step_file(&ctx, -1);
        }
        let next = Rect::from_center_size(pos2(cx + 58.0, y), vec2(38.0, 38.0));
        if icon_btn(ui, next, "next", icon::NEXT, 15.0, TEXT).on_hover_text("Next file in the folder (PgDn)").clicked() {
            self.step_file(&ctx, 1);
        }
        let back = Rect::from_center_size(pos2(cx - 108.0, y), vec2(36.0, 36.0));
        if text_btn(ui, back, "back10", "-10", DIM).on_hover_text("Back 10 seconds (J)").clicked() {
            self.seek_rel(-10.0);
        }
        let fwd = Rect::from_center_size(pos2(cx + 108.0, y), vec2(36.0, 36.0));
        if text_btn(ui, fwd, "fwd10", "+10", DIM).on_hover_text("Forward 10 seconds (L)").clicked() {
            self.seek_rel(10.0);
        }

        // left side
        let mut x = rect.left() + 34.0;
        let r = Rect::from_center_size(pos2(x, y), vec2(36.0, 36.0));
        if icon_btn(ui, r, "audio", icon::AUDIO, 15.0, TEXT).on_hover_text("Next audio track (A)").clicked() {
            self.cycle_track(now, "aid");
        }
        x += 42.0;
        let r = Rect::from_center_size(pos2(x, y), vec2(36.0, 36.0));
        if icon_btn(ui, r, "subs", icon::SUBTITLES, 15.0, TEXT).on_hover_text("Subtitles").clicked() {
            self.subs_open = !self.subs_open;
        }
        x += 42.0;
        let r = Rect::from_center_size(pos2(x, y), vec2(36.0, 36.0));
        if icon_btn(ui, r, "shot", icon::CAMERA, 15.0, TEXT).on_hover_text("Snapshot to the Desktop (Ctrl+S)").clicked() {
            self.snapshot(now);
        }

        // speed: - 1.00x +, when there is room for it next to the middle buttons
        if rect.width() >= 800.0 {
            x += 50.0;
            let speed = self.settings.speed;
            let r = Rect::from_center_size(pos2(x, y), vec2(28.0, 28.0));
            if text_btn(ui, r, "slower", "\u{2212}", DIM).on_hover_text("Slower ([ or -)").clicked() {
                self.set_speed(now, step_speed(speed, -1.0));
            }
            let r = Rect::from_center_size(pos2(x + 38.0, y), vec2(44.0, 28.0));
            let color = if (speed - 1.0).abs() < 0.001 { DIM } else { ACCENT };
            if text_btn(ui, r, "speed", &format!("{speed:.2}x"), color).on_hover_text("Playback speed, click for normal (Backspace)").clicked() {
                self.set_speed(now, 1.0);
            }
            let r = Rect::from_center_size(pos2(x + 76.0, y), vec2(28.0, 28.0));
            if text_btn(ui, r, "faster", "+", DIM).on_hover_text("Faster (] or +)").clicked() {
                self.set_speed(now, step_speed(speed, 1.0));
            }
        }

        // right side: volume and full screen
        let fs_r = Rect::from_center_size(pos2(rect.right() - 34.0, y), vec2(36.0, 36.0));
        let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        let fs_glyph = if fullscreen { icon::WINDOWED } else { icon::FULLSCREEN };
        if icon_btn(ui, fs_r, "fs", fs_glyph, 15.0, TEXT).on_hover_text("Full screen (F)").clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!fullscreen));
        }
        let vol_bar = Rect::from_min_max(pos2(fs_r.left() - 112.0, y - 2.0), pos2(fs_r.left() - 14.0, y + 2.0));
        let vol_icon = Rect::from_center_size(pos2(vol_bar.left() - 22.0, y), vec2(36.0, 36.0));
        let v = self.settings.volume;
        let glyph = if self.settings.muted || v <= 0.0 {
            icon::VOL_MUTE
        } else if v < 34.0 {
            icon::VOL_1
        } else if v < 67.0 {
            icon::VOL_2
        } else {
            icon::VOL_3
        };
        if icon_btn(ui, vol_icon, "mute", glyph, 15.0, TEXT).on_hover_text("Mute (M)").clicked() {
            self.toggle_mute();
        }
        let vhit = ui.interact(vol_bar.expand2(vec2(4.0, 10.0)), Id::new("vol"), Sense::click_and_drag());
        p.rect_filled(vol_bar, 3.0, Color32::from_white_alpha(46));
        let vf = if self.settings.muted { 0.0 } else { (v / 100.0) as f32 };
        let vfill = Rect::from_min_max(vol_bar.min, pos2(vol_bar.left() + vol_bar.width() * vf, vol_bar.bottom()));
        p.rect_filled(vfill, 3.0, TEXT);
        if vhit.hovered() || vhit.dragged() {
            p.circle_filled(pos2(vfill.right(), y), 6.0, TEXT);
        }
        if let Some(pp) = vhit.interact_pointer_pos().filter(|_| vhit.dragged() || vhit.clicked()) {
            let nv = f64::from(((pp.x - vol_bar.left()) / vol_bar.width()).clamp(0.0, 1.0)) * 100.0;
            self.set_volume(nv.round());
        }
        if vhit.drag_stopped() || vhit.clicked() {
            self.settings.save();
        }
        if vhit.hovered() {
            let wheel = ctx.input(|i| i.smooth_scroll_delta.y);
            if wheel != 0.0 {
                self.set_volume(self.settings.volume + f64::from(wheel) / 12.0);
            }
        }
    }

    /// Subtitles: track, size, delay, add a file. Sits above its button in the control bar.
    fn subs_panel(&mut self, ui: &mut Ui, screen: Rect, now: f64) {
        let ctx = ui.ctx().clone();
        let card = Rect::from_min_size(pos2(screen.left() + 12.0, screen.bottom() - BAR_H - SUBS_H - 4.0), vec2(270.0, SUBS_H));
        egui::Area::new(Id::new("subs-panel")).order(egui::Order::Foreground).fixed_pos(card.min).show(&ctx, |ui| {
            let p = ui.painter().clone();
            ui.interact(card, Id::new("subs-block"), Sense::click_and_drag());
            p.rect_filled(card, 12.0, Color32::from_rgba_unmultiplied(0x12, 0x16, 0x22, 246));
            p.rect_stroke(card, 12.0, Stroke::new(1.0, Color32::from_white_alpha(28)), egui::StrokeKind::Inside);
            let (left, right) = (card.left() + 16.0, card.right() - 14.0);
            let mut y = card.top() + 28.0;
            p.text(pos2(left, y), Align2::LEFT_CENTER, "Track", style::font(13.5), TEXT);
            let r = Rect::from_min_max(pos2(right - 116.0, y - 14.0), pos2(right, y + 14.0));
            if pill(ui, r, "sub-next", icon::SUBTITLES, "Next (S)", false).clicked() {
                self.cycle_track(now, "sid");
            }
            // - value +: the value itself resets
            let mut stepper = |y: f32, id: &str, label: &str, value: &str, normal: bool| -> Option<i32> {
                p.text(pos2(left, y), Align2::LEFT_CENTER, label, style::font(13.5), TEXT);
                let at = |x: f32, w: f32| Rect::from_center_size(pos2(x, y), vec2(w, 28.0));
                let mut hit = None;
                if text_btn(ui, at(right - 102.0, 28.0), &format!("{id}-less"), "\u{2212}", DIM).clicked() {
                    hit = Some(-1);
                }
                if text_btn(ui, at(right - 58.0, 56.0), &format!("{id}-value"), value, if normal { DIM } else { ACCENT }).on_hover_text("Click to reset").clicked() {
                    hit = Some(0);
                }
                if text_btn(ui, at(right - 14.0, 28.0), &format!("{id}-more"), "+", DIM).clicked() {
                    hit = Some(1);
                }
                hit
            };
            y += 38.0;
            let scale = self.settings.sub_scale;
            let size_hit = stepper(y, "sub-size", "Size", &format!("{:.0}%", scale * 100.0), (scale - 1.0).abs() < 0.01);
            y += 38.0;
            let delay = self.sub_delay;
            let delay_hit = stepper(y, "sub-delay", "Delay (G / H)", &fmt_delay(delay), delay.abs() < 0.01);
            if let Some(d) = size_hit {
                self.set_sub_scale(if d == 0 { 1.0 } else { scale + f64::from(d) * 0.1 });
            }
            if let Some(d) = delay_hit {
                self.set_sub_delay(now, if d == 0 { 0.0 } else { delay + f64::from(d) * 0.1 });
            }
            y += 40.0;
            let r = Rect::from_min_max(pos2(left, y - 15.0), pos2(right, y + 15.0));
            if pill(ui, r, "sub-add", icon::OPEN, "Add a subtitle file", false).clicked() {
                if let Some(f) = rfd::FileDialog::new().add_filter("Subtitles", SUB_EXTS).pick_file() {
                    self.add_subtitles(now, vec![f]);
                }
            }
        });
        // a press anywhere else closes it (its own button toggles)
        let button = Rect::from_center_size(pos2(screen.left() + 76.0, screen.bottom() - BAR_H + 64.0), vec2(36.0, 36.0));
        let outside = ctx.input(|i| i.pointer.primary_clicked() && i.pointer.interact_pos().is_some_and(|q| !card.contains(q) && !button.contains(q)));
        if outside {
            self.subs_open = false;
        }
    }

    fn idle_panel(&mut self, ui: &mut Ui, middle: Rect, now: f64) {
        let p = ui.painter().clone();
        let ctx = ui.ctx().clone();
        let c = middle.center() - vec2(0.0, 20.0);
        let audio_only = self.loaded;
        p.circle_filled(c - vec2(0.0, 40.0), 38.0, Color32::from_white_alpha(18));
        p.circle_stroke(c - vec2(0.0, 40.0), 38.0, Stroke::new(1.0, Color32::from_white_alpha(50)));
        let glyph = if audio_only { icon::AUDIO } else { icon::VIDEO };
        p.text(c - vec2(0.0, 40.0), Align2::CENTER_CENTER, glyph.to_string(), style::icon_font(28.0), TEXT);
        if audio_only {
            p.text(c + vec2(0.0, 18.0), Align2::CENTER_CENTER, self.file_name(), style::bold_font(18.0), TEXT);
            p.text(c + vec2(0.0, 44.0), Align2::CENTER_CENTER, "Playing audio", style::font(13.5), DIM);
            return;
        }
        if let Some(e) = &self.mpv_error {
            p.text(c + vec2(0.0, 18.0), Align2::CENTER_CENTER, "The playback engine is missing", style::bold_font(18.0), DANGER);
            let msg = format!("Put libmpv-2.dll next to RefractPlayer.exe ({e})");
            let g = p.layout(msg, style::font(13.0), DIM, middle.width() - 80.0);
            p.galley(pos2(c.x - g.size().x / 2.0, c.y + 34.0), g, DIM);
            return;
        }
        if let Some(e) = &self.play_error {
            p.text(c + vec2(0.0, 18.0), Align2::CENTER_CENTER, "This file could not be played", style::bold_font(18.0), DANGER);
            p.text(c + vec2(0.0, 42.0), Align2::CENTER_CENTER, format!("{}: {e}", self.file_name()), style::font(13.0), DIM);
        } else if self.file.is_some() {
            p.text(c + vec2(0.0, 18.0), Align2::CENTER_CENTER, "Opening...", style::bold_font(18.0), TEXT);
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            return;
        } else {
            p.text(c + vec2(0.0, 18.0), Align2::CENTER_CENTER, "Open a video", style::bold_font(20.0), TEXT);
            p.text(c + vec2(0.0, 44.0), Align2::CENTER_CENTER, "or drop any video or audio file here", style::font(13.5), DIM);
        }
        let b1 = Rect::from_center_size(c + vec2(-78.0, 92.0), vec2(140.0, 36.0));
        if pill(ui, b1, "idle-open", icon::OPEN, "Open file", true).clicked() {
            if let Some(f) = Self::pick_file() {
                self.open(&ctx, f);
            }
        }
        let b2 = Rect::from_center_size(c + vec2(78.0, 92.0), vec2(140.0, 36.0));
        if pill(ui, b2, "idle-convert", icon::CONVERT, "Convert", false).clicked() {
            self.open_converter();
        }
        let _ = now;
    }

    fn convert_panel(&mut self, ui: &mut Ui, screen: Rect, now: f64, cur_dur: f64) {
        let ctx = ui.ctx().clone();
        let size = vec2(600.0_f32.min(screen.width() - 40.0), 470.0_f32.min(screen.height() - 40.0));
        let card = Rect::from_center_size(screen.center(), size);
        // a dark sheet behind the card catches clicks
        let sheet = egui::Area::new(Id::new("convert-sheet")).order(egui::Order::Foreground).fixed_pos(screen.min);
        let mut close = false;
        sheet.show(&ctx, |ui| {
            let p = ui.painter().clone();
            let block = ui.interact(screen, Id::new("convert-block"), Sense::click());
            p.rect_filled(screen, 0.0, Color32::from_black_alpha(120));
            p.rect_filled(card, 14.0, Color32::from_rgba_unmultiplied(0x12, 0x16, 0x22, 246));
            p.rect_stroke(card, 14.0, Stroke::new(1.0, Color32::from_white_alpha(28)), egui::StrokeKind::Inside);
            let running = self.convert.job.as_ref().is_some_and(|j| matches!(j.status(), Status::Running { .. }));
            if block.clicked() && !card.contains(block.interact_pointer_pos().unwrap_or(card.center())) && !running {
                close = true;
            }
            let left = card.left() + 26.0;
            let mut y = card.top() + 30.0;
            p.text(pos2(left, y), Align2::LEFT_CENTER, "Convert", style::bold_font(19.0), TEXT);
            let x_r = Rect::from_center_size(pos2(card.right() - 28.0, y), vec2(32.0, 32.0));
            if !running && icon_btn(ui, x_r, "conv-x", icon::CLOSE, 12.0, DIM).clicked() {
                close = true;
            }
            y += 36.0;

            if convert::ffmpeg_path().is_none() {
                p.text(pos2(left, y + 10.0), Align2::LEFT_CENTER, icon::WARN.to_string(), style::icon_font(16.0), DANGER);
                p.text(pos2(left + 26.0, y + 10.0), Align2::LEFT_CENTER, "FFmpeg is not installed", style::bold_font(15.0), TEXT);
                let dir = crate::exe_dir().join("ffmpeg").join("bin");
                let g = p.layout(format!("Put ffmpeg.exe and ffprobe.exe in {}", dir.display()), style::font(13.0), DIM, card.width() - 52.0);
                p.galley(pos2(left, y + 30.0), g, DIM);
                return;
            }

            // source
            let src_name = self.convert.source.as_ref().and_then(|s| s.file_name()).map(|n| n.to_string_lossy().into_owned());
            p.text(pos2(left, y), Align2::LEFT_CENTER, "From", style::font(12.5), DIM);
            let src_text = src_name.clone().unwrap_or_else(|| "No file chosen".into());
            let g = p.layout(src_text, style::font(14.0), TEXT, card.width() - 200.0);
            p.with_clip_rect(Rect::from_min_max(pos2(left + 44.0, y - 12.0), pos2(card.right() - 150.0, y + 12.0)))
                .galley(pos2(left + 44.0, y - 10.0), g, TEXT);
            let choose = Rect::from_min_size(pos2(card.right() - 146.0, y - 15.0), vec2(120.0, 30.0));
            if !running && pill(ui, choose, "conv-choose", icon::FOLDER, "Choose", false).clicked() {
                if let Some(f) = Self::pick_file() {
                    self.convert.source = Some(f);
                    self.convert.job = None;
                }
            }
            y += 34.0;

            // formats
            p.text(pos2(left, y), Align2::LEFT_CENTER, "To", style::font(12.5), DIM);
            y += 16.0;
            let cols = 3;
            let gap = 8.0;
            let cw = (card.width() - 52.0 - gap * (cols as f32 - 1.0)) / cols as f32;
            let ch = 46.0;
            for (i, preset) in PRESETS.iter().enumerate() {
                let (row, col) = (i / cols, i % cols);
                let r = Rect::from_min_size(pos2(left + col as f32 * (cw + gap), y + row as f32 * (ch + gap)), vec2(cw, ch));
                let resp = ui.interact(r, Id::new(("preset", i)), Sense::click());
                let sel = self.convert.preset == i;
                let fill = if sel {
                    ACCENT.linear_multiply(0.22)
                } else if resp.hovered() {
                    Color32::from_white_alpha(22)
                } else {
                    Color32::from_white_alpha(10)
                };
                p.rect_filled(r, 9.0, fill);
                if sel {
                    p.rect_stroke(r, 9.0, Stroke::new(1.2, ACCENT), egui::StrokeKind::Inside);
                }
                p.text(pos2(r.left() + 12.0, r.top() + 15.0), Align2::LEFT_CENTER, preset.name, style::bold_font(13.5), TEXT);
                p.text(pos2(r.left() + 12.0, r.top() + 32.0), Align2::LEFT_CENTER, preset.detail, style::font(11.5), DIM);
                if resp.clicked() && !running {
                    self.convert.preset = i;
                    if self.convert.job.as_ref().is_some_and(|j| !matches!(j.status(), Status::Running { .. })) {
                        self.convert.job = None;
                    }
                }
            }
            let rows = PRESETS.len().div_ceil(cols);
            y += rows as f32 * (ch + gap) + 10.0;

            // quality and GPU
            let preset = &PRESETS[self.convert.preset];
            let has_quality = matches!(preset.kind, convert::Kind::Video | convert::Kind::Gif)
                || (preset.kind == convert::Kind::Audio && matches!(preset.ext, "mp3" | "m4a"));
            if has_quality {
                p.text(pos2(left, y + 13.0), Align2::LEFT_CENTER, "Quality", style::font(12.5), DIM);
                for (i, q) in QUALITIES.iter().enumerate() {
                    let r = Rect::from_min_size(pos2(left + 62.0 + i as f32 * 92.0, y), vec2(86.0, 26.0));
                    let resp = ui.interact(r, Id::new(("quality", i)), Sense::click());
                    let sel = self.convert.quality == i;
                    p.rect_filled(r, 13.0, if sel { TEXT } else if resp.hovered() { Color32::from_white_alpha(26) } else { Color32::from_white_alpha(12) });
                    p.text(r.center(), Align2::CENTER_CENTER, *q, style::font(12.5), if sel { Color32::from_rgb(0x0A, 0x0D, 0x18) } else { TEXT });
                    if resp.clicked() && !running {
                        self.convert.quality = i;
                    }
                }
            }
            let hw = self.hw.lock().unwrap().clone();
            if let (Some(codec), true) = (preset.hw, preset.kind == convert::Kind::Video) {
                let gx = left + 62.0 + 3.0 * 92.0 + 16.0;
                match &hw {
                    None => {
                        p.text(pos2(gx, y + 13.0), Align2::LEFT_CENTER, "Checking the GPU...", style::font(12.0), DIM);
                    }
                    Some(h) if h.supports(codec) => {
                        let r = Rect::from_min_size(pos2(gx, y), vec2(card.right() - 26.0 - gx, 26.0));
                        let resp = ui.interact(r, Id::new("hw"), Sense::click());
                        let on = self.convert.use_hw;
                        let sw = Rect::from_min_size(pos2(r.left(), r.top() + 4.0), vec2(34.0, 18.0));
                        p.rect_filled(sw, 9.0, if on { ACCENT } else { Color32::from_white_alpha(40) });
                        p.circle_filled(pos2(if on { sw.right() - 9.0 } else { sw.left() + 9.0 }, sw.center().y), 6.5, TEXT);
                        p.text(pos2(sw.right() + 8.0, r.center().y), Align2::LEFT_CENTER, format!("{} GPU, faster", h.label()), style::font(12.5), TEXT);
                        if resp.clicked() && !running {
                            self.convert.use_hw = !on;
                        }
                    }
                    Some(_) => {
                        p.text(pos2(gx, y + 13.0), Align2::LEFT_CENTER, "Encoding on the CPU", style::font(12.0), DIM);
                    }
                }
            }
            y += 44.0;

            // output, progress and the main button
            let bottom = card.bottom() - 26.0;
            let status = self.convert.job.as_ref().map(Job::status);
            match status {
                Some(Status::Running { done, speed, eta }) => {
                    let bar = Rect::from_min_max(pos2(left, bottom - 50.0), pos2(card.right() - 26.0, bottom - 44.0));
                    p.rect_filled(bar, 3.0, Color32::from_white_alpha(30));
                    p.rect_filled(Rect::from_min_max(bar.min, pos2(bar.left() + bar.width() * done, bar.bottom())), 3.0, ACCENT);
                    let mut line = format!("{:.0}%", done * 100.0);
                    if !speed.is_empty() && speed != "N/A" {
                        line.push_str(&format!("   {speed}"));
                    }
                    if let Some(e) = eta {
                        line.push_str(&format!("   {} left", fmt_eta(e)));
                    }
                    p.text(pos2(left, bottom - 16.0), Align2::LEFT_CENTER, line, style::font(13.0), TEXT);
                    let r = Rect::from_min_size(pos2(card.right() - 146.0, bottom - 32.0), vec2(120.0, 34.0));
                    if pill(ui, r, "conv-cancel", icon::CLOSE, "Cancel", false).clicked() {
                        if let Some(j) = &self.convert.job {
                            j.cancel();
                        }
                    }
                }
                Some(Status::Done { output, secs }) => {
                    let name = output.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    p.text(pos2(left, bottom - 46.0), Align2::LEFT_CENTER, icon::CHECK.to_string(), style::icon_font(15.0), OK);
                    p.text(pos2(left + 24.0, bottom - 46.0), Align2::LEFT_CENTER, format!("Saved {name} in {}", fmt_eta(secs)), style::font(13.5), TEXT);
                    let r1 = Rect::from_min_size(pos2(left, bottom - 30.0), vec2(150.0, 34.0));
                    if pill(ui, r1, "conv-show", icon::FOLDER, "Show in folder", false).clicked() {
                        let _ = std::process::Command::new("explorer").arg("/select,").arg(&output).spawn();
                    }
                    let r2 = Rect::from_min_size(pos2(left + 160.0, bottom - 30.0), vec2(110.0, 34.0));
                    if pill(ui, r2, "conv-play", icon::PLAY, "Play it", false).clicked() {
                        self.open(&ctx, output.clone());
                        close = true;
                    }
                    let r3 = Rect::from_min_size(pos2(card.right() - 146.0, bottom - 30.0), vec2(120.0, 34.0));
                    if pill(ui, r3, "conv-again", icon::CONVERT, "Again", true).clicked() {
                        self.convert.job = None;
                    }
                }
                Some(Status::Failed(msg)) => {
                    p.text(pos2(left, bottom - 58.0), Align2::LEFT_CENTER, icon::WARN.to_string(), style::icon_font(15.0), DANGER);
                    let g = p.layout(msg, style::font(12.0), DIM, card.width() - 230.0);
                    p.with_clip_rect(Rect::from_min_max(pos2(left + 24.0, bottom - 72.0), pos2(card.right() - 170.0, bottom + 4.0)))
                        .galley(pos2(left + 24.0, bottom - 68.0), g, DIM);
                    let r = Rect::from_min_size(pos2(card.right() - 146.0, bottom - 32.0), vec2(120.0, 34.0));
                    if pill(ui, r, "conv-retry", icon::CONVERT, "Try again", true).clicked() {
                        self.convert.job = None;
                    }
                }
                None | Some(Status::Cancelled) => {
                    if let Some(src) = &self.convert.source {
                        let out = convert::output_for(src, preset.ext);
                        let name = out.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        let g = p.layout(format!("Saves next to the original as {name}"), style::font(12.5), DIM, card.width() - 200.0);
                        p.galley(pos2(left, bottom - 24.0), g, DIM);
                    }
                    if let Some(e) = &self.convert.error {
                        p.text(pos2(left, bottom - 46.0), Align2::LEFT_CENTER, e, style::font(12.5), DANGER);
                    }
                    let r = Rect::from_min_size(pos2(card.right() - 146.0, bottom - 32.0), vec2(120.0, 34.0));
                    let can = self.convert.source.is_some();
                    if pill(ui, r, "conv-go", icon::CONVERT, "Convert", can).clicked() && can {
                        let src = self.convert.source.clone().unwrap();
                        let dur = (self.file.as_ref() == Some(&src) && cur_dur > 0.0).then_some(cur_dur);
                        let hw_use = hw.filter(|_| self.convert.use_hw);
                        match Job::start(ctx.clone(), src, self.convert.preset, self.convert.quality, hw_use, dur) {
                            Ok(j) => {
                                self.convert.job = Some(j);
                                self.convert.error = None;
                            }
                            Err(e) => self.convert.error = Some(e),
                        }
                    }
                }
            }
            let _ = now;
        });
        if close {
            self.convert.open = false;
        }
    }

    fn settings_panel(&mut self, ui: &mut Ui, screen: Rect, now: f64) {
        let ctx = ui.ctx().clone();
        let size = vec2(560.0_f32.min(screen.width() - 40.0), 714.0_f32.min(screen.height() - 40.0));
        let card = Rect::from_center_size(screen.center(), size);
        let mut close = false;
        let mut toast: Option<String> = None;
        egui::Area::new(Id::new("settings-sheet")).order(egui::Order::Foreground).fixed_pos(screen.min).show(&ctx, |ui| {
            let p = ui.painter().clone();
            let block = ui.interact(screen, Id::new("settings-block"), Sense::click());
            p.rect_filled(screen, 0.0, Color32::from_black_alpha(120));
            p.rect_filled(card, 14.0, Color32::from_rgba_unmultiplied(0x12, 0x16, 0x22, 246));
            p.rect_stroke(card, 14.0, Stroke::new(1.0, Color32::from_white_alpha(28)), egui::StrokeKind::Inside);
            if block.clicked() && !card.contains(block.interact_pointer_pos().unwrap_or(card.center())) {
                close = true;
            }
            let left = card.left() + 26.0;
            let right = card.right() - 26.0;
            let mut y = card.top() + 30.0;
            p.text(pos2(left, y), Align2::LEFT_CENTER, "Settings", style::bold_font(19.0), TEXT);
            let x_r = Rect::from_center_size(pos2(card.right() - 28.0, y), vec2(32.0, 32.0));
            if icon_btn(ui, x_r, "set-x", icon::CLOSE, 12.0, DIM).clicked() {
                close = true;
            }
            y += 30.0;

            let glass_on = Settings::glass_wanted();
            let glass_note = if self.glass.available() {
                "Frosted glass behind the window. Off uses less of the graphics card."
            } else if glass_on {
                "Turns on the next time RefractPlayer starts."
            } else {
                "Frosted glass behind the window. Off starts faster and uses less of the graphics card."
            };
            let update_note = match self.updater.install {
                Install::Winget => "Asks GitHub once a day for a newer version. Installed with winget, so winget updates it.",
                _ => "Asks GitHub once a day for a newer version. Nothing about you is sent.",
            };
            // rows move closer together in a low window
            let step = ((card.height() - 218.0) / 8.0).clamp(42.0, 62.0);
            let rows: [(&str, &str, bool); 8] = [
                ("Glass window", glass_note, glass_on),
                ("Hardware decoding", "Decode on the graphics card. Turn off if a video shows glitches.", self.settings.hwdec),
                ("Resume where I left off", "Reopen a video at the spot where you stopped it.", self.settings.resume),
                ("Loop", "Play the video again from the start when it ends.", self.settings.looping),
                ("Play the next file", "Go on to the next file in the folder when one ends.", self.settings.autoplay),
                ("Always on top", "Keep the player above other windows.", self.settings.on_top),
                ("Check for updates", update_note, self.settings.updates),
                ("Smooth motion", "Times the video to your screen's refresh rate. Uses more of the graphics card.", self.settings.smooth),
            ];
            for (i, (title, note, on)) in rows.into_iter().enumerate() {
                let row = Rect::from_min_max(pos2(left - 10.0, y), pos2(right + 10.0, y + step - 4.0));
                let resp = ui.interact(row, Id::new(("set-row", i)), Sense::click());
                if resp.hovered() {
                    p.rect_filled(row, 10.0, Color32::from_white_alpha(10));
                    ctx.set_cursor_icon(CursorIcon::PointingHand);
                }
                p.text(pos2(left, y + step / 2.0 - 12.0), Align2::LEFT_CENTER, title, style::bold_font(14.5), TEXT);
                let g = p.layout(note.to_owned(), style::font(12.5), DIM, right - left - 70.0);
                p.galley(pos2(left, y + step / 2.0 - 1.0), g, DIM);
                toggle(&p, Rect::from_center_size(pos2(right - 20.0, y + step / 2.0 - 2.0), vec2(40.0, 22.0)), on);
                if resp.clicked() {
                    let on = !on;
                    match i {
                        0 => {
                            Settings::set_glass_wanted(on);
                            self.glass.set_allowed(on);
                            if on && !self.glass.available() {
                                toast = Some("The glass turns on the next time RefractPlayer starts".into());
                            }
                        }
                        1 => self.settings.hwdec = on,
                        2 => self.settings.resume = on,
                        3 => self.settings.looping = on,
                        4 => self.settings.autoplay = on,
                        6 => self.settings.updates = on,
                        7 => self.settings.smooth = on,
                        _ => {
                            self.settings.on_top = on;
                            let level = if on { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal };
                            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(level));
                        }
                    }
                    if let Some(m) = &self.mpv {
                        apply_engine_settings(m, &self.settings, self.selftest.is_some());
                    }
                    self.settings.save();
                }
                y += step;
            }

            // default player
            y += 8.0;
            p.line_segment([pos2(left, y), pos2(right, y)], Stroke::new(1.0, Color32::from_white_alpha(18)));
            y += 22.0;
            p.text(pos2(left, y), Align2::LEFT_CENTER, "Default player", style::bold_font(14.5), TEXT);
            let g = p.layout(
                "Opens Windows Settings with RefractPlayer selected: click Set default there.".to_owned(),
                style::font(12.5),
                DIM,
                right - left - 200.0,
            );
            p.galley(pos2(left, y + 11.0), g, DIM);
            let btn = Rect::from_min_size(pos2(right - 176.0, y - 15.0), vec2(176.0, 32.0));
            if pill(ui, btn, "set-default", icon::CHECK, "Set as default", true).clicked() {
                match std::env::current_exe().map_err(|e| e.to_string()).and_then(|exe| crate::assoc::register(&exe)) {
                    Ok(()) => crate::assoc::open_default_apps(),
                    Err(e) => {
                        log::warn!("register: {e}");
                        toast = Some("Could not register RefractPlayer with Windows".into());
                    }
                }
            }
            // version and updates
            let yb = card.bottom() - 30.0;
            let status = match self.updater.state() {
                update::State::Idle => String::new(),
                update::State::Checking => "  ·  checking for updates".into(),
                update::State::UpToDate => "  ·  up to date".into(),
                update::State::Available(r) => format!("  ·  {} is out", r.version),
                update::State::Downloading { version, .. } => format!("  ·  downloading {version}"),
                update::State::Ready(v) => format!("  ·  {v} installed, restart to use it"),
                update::State::Failed(m) => format!("  ·  {}", m.to_lowercase()),
            };
            let v = format!("RefractPlayer {}{status}", env!("CARGO_PKG_VERSION"));
            p.text(pos2(left, yb), Align2::LEFT_CENTER, v, style::font(12.5), DIM);
            let (glyph, text) = match self.updater.state() {
                update::State::Available(_) => (icon::DOWNLOAD, "Update"),
                update::State::Ready(_) => (icon::REFRESH, "Restart"),
                _ => (icon::REFRESH, "Check now"),
            };
            let btn = Rect::from_min_size(pos2(right - 132.0, yb - 15.0), vec2(132.0, 30.0));
            let busy = matches!(self.updater.state(), update::State::Checking | update::State::Downloading { .. });
            if pill(ui, btn, "set-update", glyph, text, false).clicked() && !busy {
                match self.updater.state() {
                    update::State::Available(_) | update::State::Ready(_) => self.update_clicked(&ctx),
                    _ => self.updater.check(&ctx, true),
                }
            }
        });
        if let Some(t) = toast {
            self.toast(now, t);
        }
        if close {
            self.settings_open = false;
        }
    }

    fn run_selftest(&mut self, ctx: &egui::Context, pos: f64, vw: i64, vh: i64) {
        let Some(t) = &mut self.selftest else { return };
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        let Some(m) = &self.mpv else {
            log::error!("selftest: no mpv");
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        };
        if let Some(at) = t.loaded_at {
            if !t.shot && at.elapsed().as_secs_f64() > 2.0 {
                t.shot = true;
                log::info!(
                    "selftest: pos {pos:.2}s, {vw}x{vh}, video {:?}, hwdec {:?}, audio {:?}, glass {}",
                    m.get_string("video-codec"),
                    m.get_string("hwdec-current"),
                    m.get_string("audio-codec-name"),
                    self.glass.running()
                );
                log::info!(
                    "selftest: speed {:?}, sync {:?}, interpolation {:?}, video {:?} fps, screen {:?} Hz, drawn {:?} fps",
                    m.get_f64("speed"),
                    m.get_string("video-sync"),
                    m.get_string("interpolation"),
                    m.get_f64("container-fps"),
                    m.get_f64("display-fps"),
                    m.get_f64("estimated-display-fps")
                );
                let shot = crate::data_dir().join("selftest.png");
                let _ = std::fs::remove_file(&shot);
                let r = m.command(&["screenshot-to-file", &shot.to_string_lossy(), "video"]);
                log::info!("selftest: screenshot {r:?}");
                t.done_at = Some(Instant::now());
            }
        } else if t.done_at.is_none() && (self.play_error.is_some() || crate::STARTED.get().is_some_and(|s| s.elapsed().as_secs() > 15)) {
            log::error!("selftest: not loaded ({:?})", self.play_error);
            t.done_at = Some(Instant::now());
        }
        if t.done_at.is_some_and(|d| d.elapsed().as_secs_f64() > 0.8) {
            log::info!("selftest: done");
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
}

// ---------------------------------------------------------------- helpers

fn fmt_delay(v: f64) -> String {
    if v.abs() < 0.05 { "0.0 s".into() } else { format!("{v:+.1} s") }
}

fn fmt_time(t: f64) -> String {
    let t = t.max(0.0) as u64;
    let (h, m, s) = (t / 3600, (t / 60) % 60, t % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

fn fmt_eta(secs: f64) -> String {
    let s = secs.round() as u64;
    if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{} min {} s", s / 60, s % 60)
    } else {
        format!("{} h {} min", s / 3600, (s / 60) % 60)
    }
}

/// The largest rectangle of the picture's shape that fits in `area`, centred.
fn fit(area: Rect, w: f32, h: f32) -> Rect {
    let s = (area.width() / w).min(area.height() / h).max(0.01);
    Rect::from_center_size(area.center(), vec2(w * s, h * s))
}

/// Round a rectangle to whole physical pixels, so the picture and the glass meet without a seam.
fn snap(r: Rect, ppp: f32) -> Rect {
    let f = |v: f32| (v * ppp).round() / ppp;
    Rect::from_min_max(pos2(f(r.left()), f(r.top())), pos2(f(r.right()), f(r.bottom())))
}

/// Fill `outer` except the hole where the picture is (the controls layer lies over the picture).
fn paint_around(p: &Painter, outer: Rect, hole: Option<Rect>, color: Color32) {
    let Some(h) = hole.map(|h| h.intersect(outer)) else {
        p.rect_filled(outer, 0.0, color);
        return;
    };
    for r in [
        Rect::from_min_max(outer.min, pos2(outer.max.x, h.min.y)),
        Rect::from_min_max(pos2(outer.min.x, h.max.y), outer.max),
        Rect::from_min_max(pos2(outer.min.x, h.min.y), pos2(h.min.x, h.max.y)),
        Rect::from_min_max(pos2(h.max.x, h.min.y), pos2(outer.max.x, h.max.y)),
    ] {
        if r.is_positive() {
            p.rect_filled(r, 0.0, color);
        }
    }
}

/// A vertical shade from `top` to `bottom` black alpha.
fn gradient(p: &Painter, r: Rect, top: u8, bottom: u8) {
    let mut mesh = egui::Mesh::default();
    let (a, b) = (Color32::from_black_alpha(top), Color32::from_black_alpha(bottom));
    mesh.colored_vertex(r.left_top(), a);
    mesh.colored_vertex(r.right_top(), a);
    mesh.colored_vertex(r.left_bottom(), b);
    mesh.colored_vertex(r.right_bottom(), b);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 2, 3);
    p.add(egui::Shape::mesh(mesh));
}

fn icon_btn(ui: &mut Ui, rect: Rect, id: &str, glyph: char, size: f32, color: Color32) -> Response {
    let resp = ui.interact(rect, Id::new(id), Sense::click());
    if resp.hovered() {
        ui.painter().circle_filled(rect.center(), rect.width().min(rect.height()) * 0.5, Color32::from_white_alpha(24));
    }
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, glyph.to_string(), style::icon_font(size), color);
    resp
}

fn text_btn(ui: &mut Ui, rect: Rect, id: &str, text: &str, color: Color32) -> Response {
    let resp = ui.interact(rect, Id::new(id), Sense::click());
    if resp.hovered() {
        ui.painter().circle_filled(rect.center(), rect.width().min(rect.height()) * 0.5, Color32::from_white_alpha(24));
    }
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, style::bold_font(12.5), if resp.hovered() { TEXT } else { color });
    resp
}

/// An on/off switch, drawn only (the whole settings row is the click target).
fn toggle(p: &Painter, r: Rect, on: bool) {
    let fill = if on { ACCENT } else { Color32::from_white_alpha(30) };
    p.rect_filled(r, r.height() / 2.0, fill);
    if !on {
        p.rect_stroke(r, r.height() / 2.0, Stroke::new(1.0, Color32::from_white_alpha(60)), egui::StrokeKind::Inside);
    }
    let x = if on { r.right() - r.height() / 2.0 } else { r.left() + r.height() / 2.0 };
    let knob = if on { Color32::from_rgb(0x0A, 0x0D, 0x18) } else { TEXT };
    p.circle_filled(pos2(x, r.center().y), r.height() / 2.0 - 4.0, knob);
}

fn pill(ui: &mut Ui, rect: Rect, id: &str, glyph: char, text: &str, primary: bool) -> Response {
    let resp = ui.interact(rect, Id::new(id), Sense::click());
    let p = ui.painter();
    let (fill, fg) = if primary {
        (if resp.hovered() { Color32::WHITE } else { Color32::from_rgb(0xEE, 0xF1, 0xF6) }, Color32::from_rgb(0x0A, 0x0D, 0x18))
    } else {
        (Color32::from_white_alpha(if resp.hovered() { 34 } else { 18 }), TEXT)
    };
    p.rect_filled(rect, rect.height() / 2.0, fill);
    let g = p.layout_no_wrap(text.to_owned(), style::font(13.5), fg);
    let total = 16.0 + 8.0 + g.size().x;
    let x0 = rect.center().x - total / 2.0;
    p.text(pos2(x0 + 8.0, rect.center().y), Align2::CENTER_CENTER, glyph.to_string(), style::icon_font(13.0), fg);
    p.galley(pos2(x0 + 24.0, rect.center().y - g.size().y / 2.0), g, fg);
    resp
}

/// Without a frame the OS no longer offers resize borders, so provide them.
fn resize_edges(ctx: &egui::Context) {
    use egui::viewport::ResizeDirection as D;
    let screen = ctx.content_rect();
    let Some(p) = ctx.input(|i| i.pointer.hover_pos()) else { return };
    let m = 6.0;
    let (l, r, t, b) = (p.x - screen.left() < m, screen.right() - p.x < m, p.y - screen.top() < m, screen.bottom() - p.y < m);
    let dir = match (l, r, t, b) {
        (true, _, true, _) => Some((D::NorthWest, CursorIcon::ResizeNorthWest)),
        (_, true, true, _) => Some((D::NorthEast, CursorIcon::ResizeNorthEast)),
        (true, _, _, true) => Some((D::SouthWest, CursorIcon::ResizeSouthWest)),
        (_, true, _, true) => Some((D::SouthEast, CursorIcon::ResizeSouthEast)),
        (true, ..) => Some((D::West, CursorIcon::ResizeWest)),
        (_, true, ..) => Some((D::East, CursorIcon::ResizeEast)),
        (_, _, true, _) => Some((D::North, CursorIcon::ResizeNorth)),
        (.., true) => Some((D::South, CursorIcon::ResizeSouth)),
        _ => None,
    };
    if let Some((dir, cursor)) = dir {
        ctx.set_cursor_icon(cursor);
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
        }
    }
}

/// The previous or next playable file in the same folder, by name.
fn sibling(cur: &Path, dir: i32) -> Option<PathBuf> {
    let folder = cur.parent()?;
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension().and_then(|e| e.to_str()).is_some_and(|e| MEDIA_EXTS.contains(&e.to_ascii_lowercase().as_str()))
        })
        .collect();
    files.sort_by(|a, b| win::compare_names(a.file_name().unwrap_or_default(), b.file_name().unwrap_or_default()));
    let i = files.iter().position(|p| p == cur)?;
    let j = i as i64 + i64::from(dir);
    (0..files.len() as i64).contains(&j).then(|| files[j as usize].clone())
}

#[allow(dead_code)]
fn unused(_: Pos2) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_steps_stay_on_the_grid() {
        let mut v = 1.0;
        for _ in 0..3 {
            v = step_speed(v, -1.0);
        }
        assert!((v - 0.85).abs() < 1e-9);
        assert!((step_speed(4.0, 1.0) - 4.0).abs() < 1e-9);
        assert!((step_speed(0.25, -1.0) - 0.25).abs() < 1e-9);
    }

    #[test]
    fn episode_10_comes_after_episode_2() {
        let mut v = ["Episode 10.mkv", "episode 2.mkv", "Episode 1.mkv"];
        v.sort_by(|a, b| win::compare_names(a.as_ref(), b.as_ref()));
        assert_eq!(v, ["Episode 1.mkv", "episode 2.mkv", "Episode 10.mkv"]);
    }

    #[test]
    fn subtitles_are_not_videos() {
        assert!(is_subtitle(Path::new("a/Film.SRT")));
        assert!(!is_subtitle(Path::new("a/Film.mkv")));
        assert!(SUB_EXTS.iter().all(|s| !MEDIA_EXTS.contains(s)));
    }
}
