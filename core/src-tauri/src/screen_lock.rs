//! Whether the system's lock screen is up, asked every few seconds while
//! the vault is open (vault.rs locks it then). Where the system cannot
//! tell, the answer is "not locked" and the idle lock stays the only one.

/// Linux: logind's LockedHint for this session, which KDE Plasma and GNOME
/// set while their lock screen shows. Asked fresh each time: logind's
/// "auto" session path never carries the change signals a cache would need.
#[cfg(target_os = "linux")]
pub fn is_locked() -> bool {
    use std::sync::OnceLock;
    use zbus::blocking::{proxy::Builder, Connection, Proxy};
    use zbus::proxy::CacheProperties;

    static SESSION: OnceLock<Option<Proxy<'static>>> = OnceLock::new();
    let session = SESSION.get_or_init(|| {
        let conn = Connection::system().ok()?;
        Builder::<Proxy>::new(&conn)
            .destination("org.freedesktop.login1")
            .ok()?
            .path("/org/freedesktop/login1/session/auto")
            .ok()?
            .interface("org.freedesktop.login1.Session")
            .ok()?
            .cache_properties(CacheProperties::No)
            .build()
            .ok()
    });
    session.as_ref().and_then(|s| s.get_property::<bool>("LockedHint").ok()).unwrap_or(false)
}

/// Windows 10 and later: the session's lock state.
#[cfg(windows)]
pub fn is_locked() -> bool {
    use windows_sys::Win32::System::RemoteDesktop::{
        WTSFreeMemory, WTSQuerySessionInformationW, WTSSessionInfoEx, WTSINFOEXW, WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK,
    };
    let mut buffer: *mut u16 = std::ptr::null_mut();
    let mut len = 0u32;
    // SAFETY: on success the system hands back a WTSINFOEXW it allocated, freed below.
    unsafe {
        if WTSQuerySessionInformationW(WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut buffer, &mut len) == 0 || buffer.is_null() {
            return false;
        }
        let info = &*(buffer as *const WTSINFOEXW);
        let locked = info.Level == 1 && info.Data.WTSInfoExLevel1.SessionFlags == WTS_SESSIONSTATE_LOCK as i32;
        WTSFreeMemory(buffer.cast());
        locked
    }
}

/// macOS: the login session's dictionary says so while the lock screen shows.
#[cfg(target_os = "macos")]
pub fn is_locked() -> bool {
    use core_foundation::base::{CFType, TCFType};
    use core_foundation::boolean::CFBoolean;
    use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
    use core_foundation::string::CFString;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGSessionCopyCurrentDictionary() -> CFDictionaryRef;
    }
    // SAFETY: a copy we own (the "Create rule"), or null outside a GUI session.
    let session = unsafe { CGSessionCopyCurrentDictionary() };
    if session.is_null() {
        return false;
    }
    let session: CFDictionary<CFString, CFType> = unsafe { CFDictionary::wrap_under_create_rule(session) };
    session.find(CFString::from_static_string("CGSSessionScreenIsLocked")).and_then(|v| v.downcast::<CFBoolean>()).is_some_and(bool::from)
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
pub fn is_locked() -> bool {
    false
}

#[cfg(test)]
mod tests {
    /// The system call for real, where nobody can sit at the machine: CI
    /// runs it on Windows and macOS. A wrong reading would lock the vault
    /// every few seconds on every unlocked desktop.
    #[test]
    #[ignore = "asks this session for real, so it fails while the screen is locked; CI runs it"]
    fn the_screen_of_a_test_run_is_not_locked() {
        assert!(!super::is_locked());
    }
}
