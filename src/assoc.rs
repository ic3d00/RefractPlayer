//! "Set as default player": registers RefractPlayer for video and audio files under the current
//! user (no admin rights) and opens the Windows page where the user picks it. Windows does not let
//! a program make itself the default; the user's click in Settings does that.

use std::path::Path;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteTreeW, RegSetKeyValueW};
use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
use windows::core::{HSTRING, PCWSTR};

const PROG_ID: &str = "RefractPlayer.File";
const CAPS: &str = r"Software\RefractPlayer\Capabilities";

fn set(key: &str, name: Option<&str>, value: &str) -> Result<(), String> {
    let key_w = HSTRING::from(key);
    let name_w = name.map(HSTRING::from);
    let data: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    // SAFETY: writes a NUL-terminated UTF-16 string value under HKCU; the buffers outlive the call.
    let r = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &key_w,
            name_w.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr())),
            REG_SZ.0,
            Some(data.as_ptr().cast()),
            (data.len() * 2) as u32,
        )
    };
    if r == ERROR_SUCCESS { Ok(()) } else { Err(format!("registry {key}: error {}", r.0)) }
}

/// The file types offered (GIF is left to image viewers).
fn exts() -> impl Iterator<Item = &'static str> {
    crate::app::MEDIA_EXTS.iter().copied().filter(|e| *e != "gif")
}

pub fn register(exe: &Path) -> Result<(), String> {
    let exe = exe.display().to_string();
    let open = format!("\"{exe}\" \"%1\"");
    let classes = r"Software\Classes";
    set(&format!(r"{classes}\{PROG_ID}"), None, "Video file (RefractPlayer)")?;
    set(&format!(r"{classes}\{PROG_ID}\DefaultIcon"), None, &format!("\"{exe}\",0"))?;
    set(&format!(r"{classes}\{PROG_ID}\shell\open\command"), None, &open)?;
    let app = format!(r"{classes}\Applications\RefractPlayer.exe");
    set(&app, Some("FriendlyAppName"), "RefractPlayer")?;
    set(&format!(r"{app}\shell\open\command"), None, &open)?;
    set(CAPS, Some("ApplicationName"), "RefractPlayer")?;
    set(CAPS, Some("ApplicationDescription"), "Fast video player and converter")?;
    for e in exts() {
        set(&format!(r"{app}\SupportedTypes"), Some(&format!(".{e}")), "")?;
        set(&format!(r"{classes}\.{e}\OpenWithProgids"), Some(PROG_ID), "")?;
        set(&format!(r"{CAPS}\FileAssociations"), Some(&format!(".{e}")), PROG_ID)?;
    }
    set(r"Software\RegisteredApplications", Some("RefractPlayer"), CAPS)?;
    // SAFETY: tells the shell file associations changed; no pointers are passed.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    log::info!("registered for {} file types ({exe})", exts().count());
    Ok(())
}

/// Remove everything `register` wrote (the per-extension OpenWithProgids entries stay harmless).
pub fn unregister() {
    for key in [r"Software\Classes\RefractPlayer.File", r"Software\Classes\Applications\RefractPlayer.exe", r"Software\RefractPlayer"] {
        // SAFETY: deletes our own keys under HKCU.
        unsafe {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key));
        }
    }
    let _ = std::process::Command::new("reg").args(["delete", r"HKCU\Software\RegisteredApplications", "/v", "RefractPlayer", "/f"]).output();
    // SAFETY: as above.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

/// Windows' Default apps page for RefractPlayer, where the user clicks "Set default".
pub fn open_default_apps() {
    let _ = std::process::Command::new("explorer").arg("ms-settings:defaultapps?registeredAppUser=RefractPlayer").spawn();
}
