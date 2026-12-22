//! libmpv, loaded at run time from `libmpv-2.dll` next to the program. mpv (with FFmpeg inside it)
//! opens practically every audio and video format and decodes on the GPU; it draws straight into
//! a child window that RefractPlayer places where the picture goes.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};

const FMT_FLAG: c_int = 3;
const FMT_INT64: c_int = 4;
const FMT_DOUBLE: c_int = 5;

const EV_NONE: c_int = 0;
const EV_SHUTDOWN: c_int = 1;
const EV_COMMAND_REPLY: c_int = 5;
const EV_END_FILE: c_int = 7;
const EV_FILE_LOADED: c_int = 8;
const EV_PROPERTY_CHANGE: c_int = 22;

/// Marks the reply to a `sub-add`.
const REPLY_SUB_ADD: u64 = 1000;

/// Values the UI reads every frame. mpv pushes their changes as events, so reading them never
/// waits on mpv (a synchronous read blocks while mpv is busy seeking or opening a file).
const OBSERVED: &[(&str, c_int)] = &[
    ("pause", FMT_FLAG),
    ("eof-reached", FMT_FLAG),
    ("time-pos", FMT_DOUBLE),
    ("duration", FMT_DOUBLE),
    ("dwidth", FMT_INT64),
    ("dheight", FMT_INT64),
];

#[derive(Clone, Copy)]
enum Val {
    Flag(bool),
    Double(f64),
    Int(i64),
}

#[repr(C)]
struct RawProperty {
    name: *const c_char,
    format: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct RawEvent {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct RawEndFile {
    reason: c_int,
    error: c_int,
}

type Handle = *mut c_void;

struct Api {
    create: unsafe extern "C" fn() -> Handle,
    initialize: unsafe extern "C" fn(Handle) -> c_int,
    set_option_string: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    command: unsafe extern "C" fn(Handle, *mut *const c_char) -> c_int,
    command_async: unsafe extern "C" fn(Handle, u64, *mut *const c_char) -> c_int,
    set_property_async: unsafe extern "C" fn(Handle, u64, *const c_char, c_int, *mut c_void) -> c_int,
    observe_property: unsafe extern "C" fn(Handle, u64, *const c_char, c_int) -> c_int,
    get_property: unsafe extern "C" fn(Handle, *const c_char, c_int, *mut c_void) -> c_int,
    get_property_string: unsafe extern "C" fn(Handle, *const c_char) -> *mut c_char,
    free: unsafe extern "C" fn(*mut c_void),
    wait_event: unsafe extern "C" fn(Handle, f64) -> *mut RawEvent,
    terminate_destroy: unsafe extern "C" fn(Handle),
    error_string: unsafe extern "C" fn(c_int) -> *const c_char,
}

pub enum Event {
    FileLoaded,
    SubtitleAdded { ok: bool },
    /// playback of a file stopped; `error` holds mpv's reason when it could not be played
    EndFile { eof: bool, error: Option<String> },
}

pub struct Mpv {
    api: Api,
    handle: Handle,
    seen: RefCell<HashMap<&'static str, Val>>,
    _lib: libloading::Library,
}

// SAFETY: libmpv's client API is thread-safe; the handle is only used from the UI thread anyway.
unsafe impl Send for Mpv {}

/// Where libmpv-2.dll is looked for: next to the program, then in an `mpv` folder beside it.
pub fn library_candidates() -> Vec<PathBuf> {
    let dir = crate::exe_dir();
    vec![dir.join("libmpv-2.dll"), dir.join("mpv").join("libmpv-2.dll"), PathBuf::from("libmpv-2.dll")]
}

impl Mpv {
    /// Load libmpv and start a player that draws into the window `wid`.
    pub fn new(wid: isize, volume: f64) -> Result<Self, String> {
        let mut last = String::from("libmpv-2.dll not found");
        let lib = library_candidates().into_iter().find_map(|p| {
            // SAFETY: loading libmpv runs only its own initialisers.
            match unsafe { libloading::Library::new(&p) } {
                Ok(l) => Some(l),
                Err(e) => {
                    last = format!("{}: {e}", p.display());
                    None
                }
            }
        });
        let lib = lib.ok_or(last)?;
        // SAFETY: the signatures follow mpv/client.h (client API 2.x).
        let api = unsafe {
            macro_rules! sym {
                ($name:literal) => {
                    *lib.get(concat!($name, "\0").as_bytes()).map_err(|e| format!("{}: {e}", $name))?
                };
            }
            Api {
                create: sym!("mpv_create"),
                initialize: sym!("mpv_initialize"),
                set_option_string: sym!("mpv_set_option_string"),
                command: sym!("mpv_command"),
                command_async: sym!("mpv_command_async"),
                set_property_async: sym!("mpv_set_property_async"),
                observe_property: sym!("mpv_observe_property"),
                get_property: sym!("mpv_get_property"),
                get_property_string: sym!("mpv_get_property_string"),
                free: sym!("mpv_free"),
                wait_event: sym!("mpv_wait_event"),
                terminate_destroy: sym!("mpv_terminate_destroy"),
                error_string: sym!("mpv_error_string"),
            }
        };
        // SAFETY: mpv_create has no preconditions; a null result means out of memory.
        let handle = unsafe { (api.create)() };
        if handle.is_null() {
            return Err("mpv_create failed".into());
        }
        let mpv = Mpv { api, handle, seen: RefCell::new(HashMap::new()), _lib: lib };
        let wid = wid.to_string();
        let volume = format!("{volume:.0}");
        let options: &[(&str, &str)] = &[
            ("wid", &wid),
            ("vo", "gpu-next"),
            ("gpu-api", "d3d11"),
            ("hwdec", "auto-safe"),
            ("keep-open", "yes"),
            ("idle", "yes"),
            ("force-window", "no"),
            ("input-default-bindings", "no"),
            ("input-vo-keyboard", "no"),
            ("input-cursor", "no"),
            ("cursor-autohide", "no"),
            ("osc", "no"),
            ("osd-level", "0"),
            ("config", "no"),
            ("terminal", "no"),
            ("background-color", "#000000"),
            ("volume", &volume),
            ("volume-max", "150"),
            ("screenshot-directory", "~~desktop/"),
            ("sub-auto", "fuzzy"),
            ("audio-file-auto", "fuzzy"),
            ("ytdl", "no"),
        ];
        for (k, v) in options {
            if let Err(e) = mpv.set_option(k, v) {
                log::warn!("mpv option {k}={v}: {e}");
            }
        }
        // SAFETY: a fresh handle, initialised once.
        let rc = unsafe { (mpv.api.initialize)(mpv.handle) };
        if rc < 0 {
            return Err(format!("mpv_initialize: {}", mpv.err(rc)));
        }
        for (i, (name, fmt)) in OBSERVED.iter().enumerate() {
            let n = cstr(name);
            // SAFETY: a valid C string; mpv copies the name.
            unsafe { (mpv.api.observe_property)(mpv.handle, i as u64 + 1, n.as_ptr(), *fmt) };
        }
        Ok(mpv)
    }

    fn err(&self, rc: c_int) -> String {
        // SAFETY: mpv_error_string returns a static string for any code.
        unsafe { CStr::from_ptr((self.api.error_string)(rc)) }.to_string_lossy().into_owned()
    }

    fn set_option(&self, name: &str, value: &str) -> Result<(), String> {
        let (n, v) = (cstr(name), cstr(value));
        // SAFETY: valid C strings for the duration of the call.
        let rc = unsafe { (self.api.set_option_string)(self.handle, n.as_ptr(), v.as_ptr()) };
        if rc < 0 { Err(self.err(rc)) } else { Ok(()) }
    }

    pub fn command(&self, args: &[&str]) -> Result<(), String> {
        let owned: Vec<CString> = args.iter().map(|a| cstr(a)).collect();
        let mut ptrs: Vec<*const c_char> = owned.iter().map(|c| c.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        // SAFETY: a null-terminated array of valid C strings that outlive the call.
        let rc = unsafe { (self.api.command)(self.handle, ptrs.as_mut_ptr()) };
        if rc < 0 { Err(self.err(rc)) } else { Ok(()) }
    }

    /// Send a command without waiting for mpv to run it (seeks, pause): the UI never stalls.
    pub fn command_async(&self, args: &[&str]) {
        self.command_tagged(0, args);
    }

    /// Load a subtitle file into the playing video and show it; `Event::SubtitleAdded` answers.
    pub fn add_subtitle(&self, path: &Path) {
        self.command_tagged(REPLY_SUB_ADD, &["sub-add", &path.to_string_lossy(), "select"]);
    }

    fn command_tagged(&self, tag: u64, args: &[&str]) {
        let owned: Vec<CString> = args.iter().map(|a| cstr(a)).collect();
        let mut ptrs: Vec<*const c_char> = owned.iter().map(|c| c.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        // SAFETY: mpv copies the arguments before returning.
        let rc = unsafe { (self.api.command_async)(self.handle, tag, ptrs.as_mut_ptr()) };
        if rc < 0 {
            log::warn!("mpv {}: {}", args.first().unwrap_or(&""), self.err(rc));
        }
    }

    fn observed(&self, name: &str) -> Option<Val> {
        self.seen.borrow().get(name).copied()
    }

    pub fn load(&self, path: &Path) -> Result<(), String> {
        // the last file's end must not count for this one
        self.seen.borrow_mut().remove("eof-reached");
        self.command(&["loadfile", &path.to_string_lossy(), "replace"])
    }

    pub fn get_f64(&self, name: &str) -> Option<f64> {
        if OBSERVED.iter().any(|(o, _)| *o == name) {
            return match self.observed(name) { Some(Val::Double(v)) => Some(v), _ => None };
        }
        let n = cstr(name);
        let mut v = 0f64;
        // SAFETY: MPV_FORMAT_DOUBLE writes one f64 into `v`.
        let rc = unsafe { (self.api.get_property)(self.handle, n.as_ptr(), FMT_DOUBLE, (&raw mut v).cast()) };
        (rc >= 0).then_some(v)
    }

    pub fn get_i64(&self, name: &str) -> Option<i64> {
        if OBSERVED.iter().any(|(o, _)| *o == name) {
            return match self.observed(name) { Some(Val::Int(v)) => Some(v), _ => None };
        }
        let n = cstr(name);
        let mut v = 0i64;
        // SAFETY: MPV_FORMAT_INT64 writes one i64 into `v`.
        let rc = unsafe { (self.api.get_property)(self.handle, n.as_ptr(), FMT_INT64, (&raw mut v).cast()) };
        (rc >= 0).then_some(v)
    }

    pub fn get_bool(&self, name: &str) -> Option<bool> {
        if OBSERVED.iter().any(|(o, _)| *o == name) {
            return match self.observed(name) { Some(Val::Flag(v)) => Some(v), _ => None };
        }
        let n = cstr(name);
        let mut v: c_int = 0;
        // SAFETY: MPV_FORMAT_FLAG writes one int into `v`.
        let rc = unsafe { (self.api.get_property)(self.handle, n.as_ptr(), FMT_FLAG, (&raw mut v).cast()) };
        (rc >= 0).then_some(v != 0)
    }

    pub fn get_string(&self, name: &str) -> Option<String> {
        let n = cstr(name);
        // SAFETY: the returned string is owned by us and released with mpv_free.
        unsafe {
            let p = (self.api.get_property_string)(self.handle, n.as_ptr());
            if p.is_null() {
                return None;
            }
            let s = CStr::from_ptr(p).to_string_lossy().into_owned();
            (self.api.free)(p.cast());
            Some(s)
        }
    }

    pub fn set_f64(&self, name: &str, mut v: f64) {
        let n = cstr(name);
        // SAFETY: MPV_FORMAT_DOUBLE reads one f64 from `v`; the async call copies it at once.
        unsafe { (self.api.set_property_async)(self.handle, 0, n.as_ptr(), FMT_DOUBLE, (&raw mut v).cast()) };
    }

    pub fn set_bool(&self, name: &str, v: bool) {
        let n = cstr(name);
        let mut v: c_int = v.into();
        // SAFETY: MPV_FORMAT_FLAG reads one int from `v`; the async call copies it at once.
        unsafe { (self.api.set_property_async)(self.handle, 0, n.as_ptr(), FMT_FLAG, (&raw mut v).cast()) };
        // the UI reads pause right after toggling it; don't wait for the event
        if let Some(key) = OBSERVED.iter().map(|(o, _)| *o).find(|o| *o == name) {
            self.seen.borrow_mut().insert(key, Val::Flag(v != 0));
        }
    }

    /// Events that arrived since the last call; never blocks.
    pub fn events(&self) -> Vec<Event> {
        let mut out = Vec::new();
        loop {
            // SAFETY: a zero timeout returns at once; the event stays valid until the next call.
            let ev = unsafe { &*(self.api.wait_event)(self.handle, 0.0) };
            match ev.event_id {
                EV_NONE | EV_SHUTDOWN => break,
                EV_FILE_LOADED => out.push(Event::FileLoaded),
                EV_COMMAND_REPLY if ev.reply_userdata == REPLY_SUB_ADD => out.push(Event::SubtitleAdded { ok: ev.error >= 0 }),
                EV_PROPERTY_CHANGE if !ev.data.is_null() => {
                    // SAFETY: PROPERTY_CHANGE events carry an mpv_event_property.
                    let prop = unsafe { &*ev.data.cast::<RawProperty>() };
                    let Some(key) = OBSERVED.get((ev.reply_userdata as usize).wrapping_sub(1)).map(|(n, _)| *n) else { continue };
                    // SAFETY: `data` points at a value of `format`; format 0 means "unavailable".
                    let val = unsafe {
                        match prop.format {
                            FMT_FLAG => Some(Val::Flag(*prop.data.cast::<c_int>() != 0)),
                            FMT_DOUBLE => Some(Val::Double(*prop.data.cast::<f64>())),
                            FMT_INT64 => Some(Val::Int(*prop.data.cast::<i64>())),
                            _ => None,
                        }
                    };
                    let mut seen = self.seen.borrow_mut();
                    match val {
                        Some(v) => seen.insert(key, v),
                        None => seen.remove(key),
                    };
                }
                EV_END_FILE if !ev.data.is_null() => {
                    // SAFETY: END_FILE events carry an mpv_event_end_file.
                    let end = unsafe { &*ev.data.cast::<RawEndFile>() };
                    // reasons: 0 eof, 2 stop, 3 quit, 4 error, 5 redirect
                    let error = (end.reason == 4).then(|| self.err(end.error));
                    out.push(Event::EndFile { eof: end.reason == 0, error });
                }
                _ => {}
            }
        }
        out
    }
}

impl Mpv {
    /// Shut mpv down off the UI thread. mpv's video output may need the window's thread while it
    /// closes, so waiting for it there can deadlock; the caller keeps pumping messages meanwhile.
    pub fn shutdown_in_background(self) -> std::thread::JoinHandle<()> {
        struct SendBox(Mpv);
        // SAFETY: see `unsafe impl Send for Mpv`; nothing else uses the handle after this.
        unsafe impl Send for SendBox {}
        let b = SendBox(self);
        std::thread::spawn(move || {
            let b = b;
            drop(b.0);
        })
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        // SAFETY: the handle is destroyed once, here.
        unsafe { (self.api.terminate_destroy)(self.handle) };
    }
}

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}
