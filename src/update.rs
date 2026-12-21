//! Updates: asks GitHub for the latest release, downloads the zip, checks its SHA-256 and swaps the
//! files next to the exe. Windows lets a running exe or a loaded DLL be renamed, so the old files
//! become `*.old` (deleted at the next start) and the new ones take their place; a restart finishes.
//!
//! Only one request goes out (the public releases API, at most once a day) and nothing about the
//! user or their videos is sent. It uses the `curl.exe` and `tar.exe` that ship with Windows.

use eframe::egui;
use sha2::{Digest, Sha256};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

const API: &str = "https://api.github.com/repos/ic3d00/RefractPlayer/releases/latest";
pub const RELEASES: &str = "https://github.com/ic3d00/RefractPlayer/releases/latest";
const ASSET_SUFFIX: &str = "-windows-x64.zip";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DAY: Duration = Duration::from_secs(24 * 3600);

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    url: String,
    sha256: Option<String>,
    size: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Downloading { version: String, done: u64, total: u64 },
    Ready(String),
    Failed(String),
}

/// How this copy was installed decides how it updates.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Install {
    /// an unzipped folder the app may write to: it updates itself
    Folder,
    /// winget keeps its own record of the version: `winget upgrade` updates it
    Winget,
    /// a folder the app cannot write to (Program Files): the release page
    ReadOnly,
}

pub struct Updater {
    state: Arc<Mutex<State>>,
    pub install: Install,
}

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(Path::to_path_buf)
}

fn system32(exe: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join("System32").join(exe)
}

fn run(cmd: &mut Command) -> Result<Vec<u8>, String> {
    let out = cmd.creation_flags(CREATE_NO_WINDOW).output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

/// `1.2.3` from `v1.2.3`, as numbers.
fn parse_version(v: &str) -> Option<(u32, u32, u32)> {
    let mut it = v.trim().trim_start_matches('v').split(['.', '-']).map(|p| p.parse::<u32>());
    Some((it.next()?.ok()?, it.next()?.ok()?, it.next().unwrap_or(Ok(0)).ok()?))
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    matches!((parse_version(candidate), parse_version(current)), (Some(a), Some(b)) if a > b)
}

fn parse_release(json: &[u8]) -> Result<Release, String> {
    let v: serde_json::Value = serde_json::from_slice(json).map_err(|e| format!("bad reply: {e}"))?;
    let tag = v["tag_name"].as_str().ok_or("no tag in the reply")?;
    let asset = v["assets"]
        .as_array()
        .and_then(|a| a.iter().find(|a| a["name"].as_str().is_some_and(|n| n.ends_with(ASSET_SUFFIX))))
        .ok_or("the release has no Windows zip")?;
    Ok(Release {
        version: tag.trim_start_matches('v').to_owned(),
        url: asset["browser_download_url"].as_str().ok_or("no download link")?.to_owned(),
        sha256: asset["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(str::to_ascii_lowercase),
        size: asset["size"].as_u64().unwrap_or(0),
    })
}

fn sha256_file(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn work_dir() -> PathBuf {
    std::env::temp_dir().join("RefractPlayer-update")
}

fn stamp() -> PathBuf {
    crate::data_dir().join("update-checked")
}

/// Deletes what the last update left: `*.old` files next to the exe and the download folder.
pub fn clean_up() {
    fn walk(dir: &Path) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p);
            } else if p.extension().is_some_and(|x| x == "old") {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
    if let Some(d) = exe_dir() {
        walk(&d);
    }
    let _ = std::fs::remove_dir_all(work_dir());
}

/// Replaces every file under `dir` with its twin from `new`; on any failure puts the old ones back.
fn swap_in(new: &Path, dir: &Path) -> Result<(), String> {
    fn files(root: &Path, at: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
        for e in std::fs::read_dir(at)? {
            let p = e?.path();
            if p.is_dir() {
                files(root, &p, out)?;
            } else {
                out.push(p.strip_prefix(root).unwrap_or(&p).to_path_buf());
            }
        }
        Ok(())
    }
    let mut list = Vec::new();
    files(new, new, &mut list).map_err(|e| e.to_string())?;
    if !list.iter().any(|p| p.as_os_str().eq_ignore_ascii_case("RefractPlayer.exe")) {
        return Err("the download has no RefractPlayer.exe".into());
    }
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut added: Vec<PathBuf> = Vec::new();
    let result = (|| -> Result<(), String> {
        for rel in &list {
            let target = dir.join(rel);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            if target.exists() {
                let mut old = target.as_os_str().to_owned();
                old.push(".old");
                let old = PathBuf::from(old);
                let _ = std::fs::remove_file(&old);
                std::fs::rename(&target, &old).map_err(|e| format!("{}: {e}", rel.display()))?;
                moved.push((target.clone(), old));
            }
            std::fs::copy(new.join(rel), &target).map_err(|e| format!("{}: {e}", rel.display()))?;
            added.push(target);
        }
        Ok(())
    })();
    if result.is_err() {
        for t in added {
            let _ = std::fs::remove_file(t);
        }
        for (t, old) in moved {
            let _ = std::fs::rename(old, t);
        }
    }
    result
}

impl Updater {
    pub fn new() -> Self {
        let install = match exe_dir() {
            Some(d) if d.to_string_lossy().to_ascii_lowercase().contains(r"\microsoft\winget\packages\") => Install::Winget,
            Some(d) => {
                let probe = d.join(".write-test");
                let ok = std::fs::write(&probe, b"").is_ok();
                let _ = std::fs::remove_file(probe);
                if ok { Install::Folder } else { Install::ReadOnly }
            }
            None => Install::ReadOnly,
        };
        Updater { state: Arc::new(Mutex::new(State::Idle)), install }
    }

    pub fn state(&self) -> State {
        self.state.lock().unwrap().clone()
    }

    fn set(state: &Arc<Mutex<State>>, ctx: &egui::Context, s: State) {
        *state.lock().unwrap() = s;
        ctx.request_repaint();
    }

    /// Asks GitHub for the latest release; `force` skips the once-a-day limit.
    pub fn check(&self, ctx: &egui::Context, force: bool) {
        if !force {
            let recent = std::fs::metadata(stamp())
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| SystemTime::now().duration_since(t).ok())
                .is_some_and(|age| age < DAY);
            if recent {
                // the last answer is kept so a known update still shows after a restart
                if let Ok(json) = std::fs::read(crate::data_dir().join("update-latest.json")) {
                    if let Ok(r) = parse_release(&json) {
                        if is_newer(&r.version, env!("CARGO_PKG_VERSION")) {
                            *self.state.lock().unwrap() = State::Available(r);
                        }
                    }
                }
                return;
            }
        }
        if matches!(self.state(), State::Checking | State::Downloading { .. } | State::Ready(_)) {
            return;
        }
        let (state, ctx) = (self.state.clone(), ctx.clone());
        Self::set(&state, &ctx, State::Checking);
        std::thread::spawn(move || {
            // REFRACTPLAYER_UPDATE_URL points the check somewhere else (a file:// reply for tests)
            let url = std::env::var("REFRACTPLAYER_UPDATE_URL").unwrap_or_else(|_| API.to_owned());
            let ua = format!("User-Agent: RefractPlayer/{}", env!("CARGO_PKG_VERSION"));
            let reply = run(Command::new(system32("curl.exe")).args(["-fsSL", "--max-time", "20", "-H", &ua, "-H", "Accept: application/vnd.github+json", &url]))
                .and_then(|json| parse_release(&json).map(|r| (r, json)));
            let next = match reply {
                Ok((r, json)) => {
                    let _ = std::fs::write(stamp(), b"");
                    let _ = std::fs::write(crate::data_dir().join("update-latest.json"), &json);
                    log::info!("update check: latest {} (running {})", r.version, env!("CARGO_PKG_VERSION"));
                    if is_newer(&r.version, env!("CARGO_PKG_VERSION")) { State::Available(r) } else { State::UpToDate }
                }
                Err(e) => {
                    log::warn!("update check: {e}");
                    State::Failed("Could not reach GitHub".into())
                }
            };
            Self::set(&state, &ctx, next);
        });
    }

    /// Downloads and installs the release the last check found.
    pub fn install(&self, ctx: &egui::Context) {
        let State::Available(rel) = self.state() else { return };
        let Some(dir) = exe_dir() else { return };
        let (state, ctx) = (self.state.clone(), ctx.clone());
        Self::set(&state, &ctx, State::Downloading { version: rel.version.clone(), done: 0, total: rel.size });
        std::thread::spawn(move || {
            let result = (|| -> Result<(), String> {
                let work = work_dir();
                let _ = std::fs::remove_dir_all(&work);
                std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
                let zip = work.join("update.zip");
                let started = std::time::Instant::now();
                let mut child = Command::new(system32("curl.exe"))
                    .args(["-fsSL", "--max-time", "900", "-o"])
                    .arg(&zip)
                    .arg(&rel.url)
                    .creation_flags(CREATE_NO_WINDOW)
                    .spawn()
                    .map_err(|e| e.to_string())?;
                let status = loop {
                    if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
                        break s;
                    }
                    let done = std::fs::metadata(&zip).map(|m| m.len()).unwrap_or(0);
                    Self::set(&state, &ctx, State::Downloading { version: rel.version.clone(), done, total: rel.size });
                    std::thread::sleep(Duration::from_millis(250));
                };
                if !status.success() {
                    return Err("download failed".into());
                }
                log::info!("update: downloaded {} KB in {:.1} s", std::fs::metadata(&zip).map_or(0, |m| m.len()) / 1024, started.elapsed().as_secs_f64());
                let got = sha256_file(&zip)?;
                match &rel.sha256 {
                    Some(want) if *want == got => {}
                    Some(want) => return Err(format!("checksum mismatch: got {got}, want {want}")),
                    None => return Err("the release has no checksum".into()),
                }
                let out = work.join("unpacked");
                std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
                run(Command::new(system32("tar.exe")).arg("-xf").arg(&zip).arg("-C").arg(&out))?;
                // the zip holds one RefractPlayer folder
                let root = if out.join("RefractPlayer").is_dir() { out.join("RefractPlayer") } else { out };
                swap_in(&root, &dir)
            })();
            let next = match result {
                Ok(()) => {
                    log::info!("update: {} installed, restart to finish", rel.version);
                    State::Ready(rel.version.clone())
                }
                Err(e) => {
                    log::error!("update: {e}");
                    State::Failed("The update did not install".into())
                }
            };
            Self::set(&state, &ctx, next);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(is_newer("v0.1.10", "0.1.9"));
        assert!(is_newer("0.2.0", "0.1.9"));
        assert!(!is_newer("v0.1.4", "0.1.4"));
        assert!(!is_newer("0.1.3", "0.1.4"));
        assert!(!is_newer("garbage", "0.1.4"));
    }

    #[test]
    fn release_json() {
        let j = br#"{"tag_name":"v0.1.5","assets":[{"name":"notes.txt","browser_download_url":"x"},
            {"name":"RefractPlayer-0.1.5-windows-x64.zip","size":12,"digest":"sha256:ABCD","browser_download_url":"https://e/z.zip"}]}"#;
        let r = parse_release(j).unwrap();
        assert_eq!(r.version, "0.1.5");
        assert_eq!(r.url, "https://e/z.zip");
        assert_eq!(r.sha256.as_deref(), Some("abcd"));
        assert_eq!(r.size, 12);
    }
}
