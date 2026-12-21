//! HyperGlass behind the window: rustyfiles' glass engine (`vendor/rf-glass`, MIT) bends and frosts
//! the live screen behind RefractPlayer, with the look set in rustyfiles (Settings > Appearance) when it is
//! installed.
//!
//! The glass is taken off (not only frozen) in full screen, where the picture covers it anyway, and
//! while another program's full-screen window is in front: a game plus glass engines once ran an
//! 8 GB GPU out of memory and reset the driver.

use std::time::{Duration, Instant};

const DEFAULT_SURFACE: u8 = 50;

pub struct Glass {
    enabled: bool,
    /// the user's switch in Settings (live; `enabled` is fixed at start)
    allowed: bool,
    hwnd: isize,
    started: bool,
    attached: bool,
    fullscreen: bool,
    game: bool,
    game_checked: Option<Instant>,
    game_gone_since: Option<Instant>,
    look_checked: Option<Instant>,
    look_mtime: Option<std::time::SystemTime>,
    surface: u8,
}

impl Glass {
    pub fn new(enabled: bool, hwnd: isize) -> Self {
        Glass {
            enabled: enabled && hwnd != 0,
            allowed: true,
            hwnd,
            started: false,
            attached: false,
            fullscreen: false,
            game: false,
            game_checked: None,
            game_gone_since: None,
            look_checked: None,
            look_mtime: None,
            surface: DEFAULT_SURFACE,
        }
    }

    /// Call every frame (cheap).
    pub fn tick(&mut self, fullscreen: bool) {
        if !self.enabled {
            return;
        }
        if !self.started {
            self.started = true;
            self.read_look();
            // REFRACTPLAYER_CAPTURE keeps the glass live for screenshots of an unfocused window
            rf_glass::set_freeze_when_behind(std::env::var_os("REFRACTPLAYER_CAPTURE").is_none());
        }
        self.fullscreen = fullscreen;
        self.watch_games();
        if self.look_checked.is_none_or(|t| t.elapsed() > Duration::from_secs(3)) {
            self.read_look();
        }
        let want = self.allowed && !self.fullscreen && !self.game;
        if want && !self.attached {
            let ok = rf_glass::attach(self.hwnd, true);
            rf_glass::set_freezable(self.hwnd, true);
            log::info!("HyperGlass attach: {ok} ({:?} capture)", rf_glass::capture_mode());
            self.attached = true;
        } else if !want && self.attached {
            log::info!("HyperGlass off (full screen: {}, game in front: {})", self.fullscreen, self.game);
            rf_glass::detach(self.hwnd);
            self.attached = false;
        }
    }

    /// Turn the glass on or off from Settings while running.
    pub fn set_allowed(&mut self, on: bool) {
        self.allowed = on;
    }

    /// The glass can run in this session (DirectX 12 window); turning it on otherwise needs a restart.
    pub fn available(&self) -> bool {
        self.enabled
    }

    /// The glass is on the screen: paint only a wash over it, not the opaque backdrop.
    pub fn running(&self) -> bool {
        self.attached && rf_glass::state(self.hwnd) == rf_glass::GlassState::Running
    }

    /// The DirectComposition layering is in use, so controls may float over the picture.
    pub fn layered(&self) -> bool {
        self.enabled
    }

    fn watch_games(&mut self) {
        if self.game_checked.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        self.game_checked = Some(Instant::now());
        if crate::win::game_in_front() {
            self.game = true;
            self.game_gone_since = None;
        } else if self.game {
            let since = *self.game_gone_since.get_or_insert_with(Instant::now);
            if since.elapsed() > Duration::from_secs(4) {
                self.game = false;
            }
        }
    }

    /// Alpha (0..1) of the dark wash over the glass, from rustyfiles' surface setting.
    pub fn wash(&self) -> f32 {
        0.20 + 0.40 * f32::from(self.surface.min(100)) / 100.0
    }

    fn read_look(&mut self) {
        self.look_checked = Some(Instant::now());
        let Some(path) = settings_path() else { return };
        let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        if mtime.is_some() && mtime == self.look_mtime {
            return;
        }
        self.look_mtime = mtime;
        let Ok(text) = std::fs::read_to_string(&path) else { return };
        let num = |key: &str| -> Option<f32> {
            text.lines()
                .find_map(|l| l.trim().strip_prefix(key)?.trim_start().strip_prefix('=')?.trim().parse::<f32>().ok())
        };
        let d = rf_glass::LookParams::DEFAULT;
        let look = rf_glass::LookParams {
            frost: num("hg_frost").unwrap_or(d.frost),
            tint: num("hg_tint").unwrap_or(d.tint),
            refraction: num("hg_refraction").unwrap_or(d.refraction),
            saturation: num("hg_saturation").unwrap_or(d.saturation),
        };
        self.surface = num("hg_surface").map_or(DEFAULT_SURFACE, |v| v.clamp(0.0, 100.0) as u8);
        log::info!("HyperGlass look from rustyfiles: {look:?}, surface {}", self.surface);
        rf_glass::set_look(look);
    }
}

fn settings_path() -> Option<std::path::PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    let p = std::path::PathBuf::from(appdata).join("rustyfiles").join("settings.toml");
    p.is_file().then_some(p)
}
