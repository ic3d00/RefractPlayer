//! Fonts (Segoe UI and Segoe Fluent Icons from Windows), colours and icon glyphs.

use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, FontId};
use std::sync::Arc;

pub const BG: Color32 = Color32::from_rgb(0x0B, 0x0E, 0x16);
pub const TEXT: Color32 = Color32::from_rgb(0xF2, 0xF4, 0xF8);
pub const DIM: Color32 = Color32::from_rgb(0xA8, 0xAF, 0xBD);
pub const ACCENT: Color32 = Color32::from_rgb(0x7F, 0xD4, 0xFF);
pub const DANGER: Color32 = Color32::from_rgb(0xFF, 0x7A, 0x7A);
pub const OK: Color32 = Color32::from_rgb(0x8C, 0xE9, 0xA8);

pub mod icon {
    pub const PLAY: char = '\u{E768}';
    pub const PAUSE: char = '\u{E769}';
    pub const NEXT: char = '\u{E893}';
    pub const PREV: char = '\u{E892}';
    pub const VOL_MUTE: char = '\u{E74F}';
    pub const VOL_1: char = '\u{E993}';
    pub const VOL_2: char = '\u{E994}';
    pub const VOL_3: char = '\u{E995}';
    pub const FULLSCREEN: char = '\u{E740}';
    pub const WINDOWED: char = '\u{E73F}';
    pub const OPEN: char = '\u{E8E5}';
    pub const CONVERT: char = '\u{E8AB}';
    pub const SUBTITLES: char = '\u{E7F0}';
    pub const AUDIO: char = '\u{E8D6}';
    pub const VIDEO: char = '\u{E714}';
    pub const FOLDER: char = '\u{E838}';
    pub const CLOSE: char = '\u{E711}';
    pub const CHECK: char = '\u{E73E}';
    pub const WARN: char = '\u{E7BA}';
    pub const CHIP: char = '\u{E950}';
    pub const CAMERA: char = '\u{E722}';
    pub const SETTINGS: char = '\u{E713}';
    pub const DOWNLOAD: char = '\u{E896}';
    pub const REFRESH: char = '\u{E72C}';
    pub const WIN_MIN: char = '\u{E921}';
    pub const WIN_MAX: char = '\u{E922}';
    pub const WIN_RESTORE: char = '\u{E923}';
    pub const WIN_CLOSE: char = '\u{E8BB}';
}

pub fn icons() -> FontFamily {
    FontFamily::Name("icons".into())
}

pub fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

pub fn icon_font(size: f32) -> FontId {
    FontId::new(size, icons())
}

pub fn font(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn bold_font(size: f32) -> FontId {
    FontId::new(size, semibold())
}

/// Memory-map a system font so only the pages actually used stay resident.
fn map_font(path: &str) -> Option<&'static [u8]> {
    let file = std::fs::File::open(path).ok()?;
    // SAFETY: system font files are not modified while the app runs.
    let mmap = unsafe { memmap2::Mmap::map(&file) }.ok()?;
    let leaked: &'static memmap2::Mmap = Box::leak(Box::new(mmap));
    Some(&leaked[..])
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let mut add = |name: &str, file: &str| -> bool {
        match map_font(&format!("{windir}\\Fonts\\{file}")) {
            Some(bytes) => {
                fonts.font_data.insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
                true
            }
            None => false,
        }
    };
    let regular = add("segoe", "segoeui.ttf");
    let sb = add("segoe-sb", "seguisb.ttf") || add("segoe-sb", "segoeuib.ttf");
    let icons_ok = add("fluent", "SegoeIcons.ttf") || add("fluent", "segmdl2.ttf");
    let fallbacks: Vec<&str> =
        [("cjk-sc", "msyh.ttc"), ("cjk-jp", "YuGothM.ttc"), ("cjk-kr", "malgun.ttf"), ("symbols", "seguisym.ttf")]
            .into_iter()
            .filter_map(|(n, f)| add(n, f).then_some(n))
            .collect();
    let defaults = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let chain = |first: Option<&str>| -> Vec<String> {
        let mut v: Vec<String> = first.into_iter().map(str::to_owned).collect();
        if regular {
            v.push("segoe".into());
        }
        v.extend(fallbacks.iter().map(|s| (*s).to_owned()));
        v.extend(defaults.iter().cloned());
        v
    };
    fonts.families.insert(FontFamily::Proportional, chain(None));
    fonts.families.insert(semibold(), chain(sb.then_some("segoe-sb")));
    let mut icon_list: Vec<String> = icons_ok.then(|| "fluent".to_owned()).into_iter().collect();
    icon_list.extend(defaults.iter().cloned());
    fonts.families.insert(icons(), icon_list);
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        style.visuals.override_text_color = Some(TEXT);
        style.visuals.selection.bg_fill = ACCENT.linear_multiply(0.45);
        style.visuals.widgets.inactive.bg_fill = Color32::from_white_alpha(18);
        style.visuals.widgets.hovered.bg_fill = Color32::from_white_alpha(30);
        style.visuals.extreme_bg_color = Color32::from_white_alpha(12);
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    });
}
