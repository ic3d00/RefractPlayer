#![windows_subsystem = "windows"]
//! RefractPlayer: a fast video player and converter for Windows with a HyperGlass window.

mod app;
mod assoc;
mod convert;
mod glass;
mod mpv;
mod style;
mod update;
mod win;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

pub static STARTED: OnceLock<Instant> = OnceLock::new();

pub fn exe_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default()
}

/// `%APPDATA%\RefractPlayer`: settings and the log.
pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(exe_dir);
    let dir = base.join("RefractPlayer");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

struct FileLog(Mutex<std::fs::File>);

impl log::Log for FileLog {
    fn enabled(&self, m: &log::Metadata) -> bool {
        let t = m.target();
        let quiet = std::env::var_os("REFRACTPLAYER_TRACE").is_none() && (t.starts_with("wgpu") || t.starts_with("naga") || t.starts_with("eframe") || t.starts_with("egui"));
        m.level() <= if quiet { log::Level::Warn } else if std::env::var_os("REFRACTPLAYER_TRACE").is_some() { log::Level::Debug } else { log::Level::Info }
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            let ms = STARTED.get().map_or(0, |s| s.elapsed().as_millis());
            let _ = writeln!(self.0.lock().unwrap(), "{ms:>7} ms {:<5} {}: {}", r.level(), r.target(), r.args());
        }
    }
    fn flush(&self) {}
}

fn init_log() {
    if let Ok(f) = std::fs::File::create(data_dir().join("refractplayer.log")) {
        let logger: &'static FileLog = Box::leak(Box::new(FileLog(Mutex::new(f))));
        let _ = log::set_logger(logger);
        log::set_max_level(if std::env::var_os("REFRACTPLAYER_TRACE").is_some() { log::LevelFilter::Debug } else { log::LevelFilter::Info });
    }
}

/// DirectX 12 is there to draw through DirectComposition (checked before the window opens: the
/// window system can only be started once per process, so there is no second try later).
fn dx12_ok() -> bool {
    use eframe::wgpu;
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::DX12;
    let instance = wgpu::Instance::new(desc);
    let fut = instance.request_adapter(&wgpu::RequestAdapterOptions::default());
    let mut fut = std::pin::pin!(fut);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    // native adapters resolve at once; poll a few times to be safe
    for _ in 0..100 {
        if let std::task::Poll::Ready(r) = fut.as_mut().poll(&mut cx) {
            return r.is_ok();
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    false
}

fn wgpu_options() -> eframe::egui_wgpu::WgpuConfiguration {
    use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup};
    use eframe::wgpu;
    let mut config = WgpuConfiguration::default();
    if let WgpuSetup::CreateNew(create) = &mut config.wgpu_setup {
        create.instance_descriptor.backends = wgpu::Backends::DX12;
        // a swap chain on a DirectComposition visual: the DX12 way to a see-through window
        create.instance_descriptor.backend_options.dx12.presentation_system = wgpu::Dx12SwapchainKind::DxgiFromVisual;
        // the default hint reserves memory in big blocks; the UI needs very little
        let base = create.device_descriptor.clone();
        create.device_descriptor = std::sync::Arc::new(move |adapter| wgpu::DeviceDescriptor {
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            ..base(adapter)
        });
    }
    config
}

/// Developer check: every converter preset on one file, results in the log.
fn convert_test(file: Option<PathBuf>) {
    let Some(file) = file else { return };
    let ctx = eframe::egui::Context::default();
    let hw = convert::detect_hw();
    for (i, p) in convert::PRESETS.iter().enumerate() {
        for use_hw in [false, true] {
            if use_hw && !p.hw.is_some_and(|c| hw.supports(c)) {
                continue;
            }
            let t = Instant::now();
            let job = match convert::Job::start(ctx.clone(), file.clone(), i, 1, use_hw.then(|| hw.clone()), None) {
                Ok(j) => j,
                Err(e) => {
                    log::error!("convert-test {}: {e}", p.name);
                    continue;
                }
            };
            let status = loop {
                let s = job.status();
                if !matches!(s, convert::Status::Running { .. }) {
                    break s;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            };
            let size = std::fs::metadata(&job.output).map(|m| m.len()).unwrap_or(0);
            let res = match status {
                convert::Status::Done { .. } => format!("OK {} KB", size / 1024),
                convert::Status::Failed(m) => format!("FAILED {m}"),
                _ => "cancelled".into(),
            };
            log::info!("convert-test {:<12} hw={use_hw:<5} {:>6} ms  {res}", p.name, t.elapsed().as_millis());
            let _ = std::fs::remove_file(&job.output);
        }
    }
}

fn main() {
    STARTED.get_or_init(Instant::now);
    init_log();
    std::panic::set_hook(Box::new(|info| log::error!("panic: {info}")));

    let args: Vec<String> = std::env::args().skip(1).collect();
    let selftest = args.iter().any(|a| a == "--selftest");
    let file = args.iter().enumerate().find(|(i, a)| !a.starts_with("--") && (*i == 0 || args[i - 1] != "--at")).map(|(_, a)| PathBuf::from(a));
    let opted_out = data_dir().join("noglass").exists();
    // the DirectX 12 check costs ~0.4 s, so it runs once and is remembered
    let known = data_dir().join("dx12-ok");
    let glass = !opted_out && (known.exists() || (dx12_ok() && std::fs::write(&known, b"1").is_ok()));
    // --register / --unregister: file types for installers and package managers
    if args.iter().any(|a| a == "--register") {
        let r = std::env::current_exe().map_err(|e| e.to_string()).and_then(|exe| assoc::register(&exe));
        log::info!("register: {r:?}");
        std::process::exit(i32::from(r.is_err()));
    }
    if args.iter().any(|a| a == "--unregister") {
        assoc::unregister();
        return;
    }
    if let Some(i) = args.iter().position(|a| a == "--convert-test") {
        convert_test(args.get(i + 1).map(PathBuf::from));
        return;
    }
    // what the last update left behind (old exe and DLL, the download), off the start-up path
    std::thread::spawn(update::clean_up);
    log::info!("RefractPlayer {} starting, file {:?}, glass {glass}", env!("CARGO_PKG_VERSION"), file);

    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_title("RefractPlayer")
        .with_app_id("refractplayer")
        .with_inner_size([1120.0, 720.0])
        .with_min_inner_size([560.0, 380.0])
        .with_decorations(false)
        .with_transparent(glass)
        .with_drag_and_drop(true)
        .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap_or_default());
    // --at x,y,w,h places the window (for screenshots)
    if let Some(v) = args.iter().position(|a| a == "--at").and_then(|i| args.get(i + 1)) {
        let n: Vec<f32> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        if n.len() == 4 {
            viewport = viewport.with_position([n[0], n[1]]).with_inner_size([n[2], n[3]]);
        }
    }
    if std::env::var_os("REFRACTPLAYER_CAPTURE").is_some() {
        viewport = viewport.with_active(false);
    }
    if selftest {
        // off screen and never focused: a test run must not get in the way
        viewport = viewport.with_position([-6000.0, -6000.0]).with_active(false).with_taskbar(false);
    }
    let options = eframe::NativeOptions {
        viewport,
        renderer: if glass { eframe::Renderer::Wgpu } else { eframe::Renderer::Glow },
        wgpu_options: wgpu_options(),
        ..Default::default()
    };
    // mpv opens the file while the window and the GPU interface start (the driver start-up alone
    // is a few hundred ms); the picture is then ready when the window appears
    let early = file.as_deref().and_then(|f| app::Early::start(f, selftest));
    log::info!("t: run_native (early start: {})", early.is_some());
    let result = eframe::run_native(
        "RefractPlayer",
        options,
        Box::new(move |cc| {
            log::info!("t: window + renderer created");
            style::install(&cc.egui_ctx);
            log::info!("t: fonts installed");
            Ok(Box::new(app::App::new(cc, file, early, selftest, glass)))
        }),
    );
    if let Err(e) = result {
        log::error!("window failed: {e}");
    }
}
