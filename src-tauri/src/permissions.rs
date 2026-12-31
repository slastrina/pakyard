//! What macOS lets Pakyard do with other apps: asking Finder to trash them (Automation), and
//! changing them (App Management, which macOS doesn't let an app look up).

pub const PANES: [(&str, &str); 2] = [("finder", "Privacy_Automation"), ("apps", "Privacy_AppBundles")];

/// The System Settings page for one of them.
pub fn pane(which: &str) -> Option<String> {
    let (_, anchor) = PANES.iter().find(|(k, _)| *k == which)?;
    Some(format!("x-apple.systempreferences:com.apple.preference.security?{anchor}"))
}

/// What to say when macOS refuses to let Pakyard control Finder.
pub fn refused(error: &str) -> Option<&'static str> {
    error.contains("-1743").then_some("macOS doesn't let Pakyard ask Finder to move apps to the Trash. Allow it in Settings → Permissions, then try again.")
}

/// "granted", "ask" (macOS will ask), "denied" or "unknown". With `ask` it asks now, and
/// waits for the answer: call it off the main thread.
#[cfg(target_os = "macos")]
pub fn finder(ask: bool) -> &'static str {
    use std::ffi::c_void;
    // AEDataModel.h packs its structs to 2 bytes.
    #[repr(C, packed(2))]
    struct AEDesc {
        kind: u32,
        data: *mut c_void,
    }
    #[link(name = "CoreServices", kind = "framework")]
    extern "C" {
        fn AECreateDesc(kind: u32, data: *const c_void, len: isize, out: *mut AEDesc) -> i16;
        fn AEDisposeDesc(d: *mut AEDesc) -> i16;
        fn AEDeterminePermissionToAutomateTarget(target: *const AEDesc, class: u32, id: u32, ask: u8) -> i32;
    }
    const ANY: u32 = u32::from_be_bytes(*b"****");
    let id = b"com.apple.finder";
    let mut d = AEDesc { kind: 0, data: std::ptr::null_mut() };
    // SAFETY: `d` is written by AECreateDesc before use and disposed of once.
    let status = unsafe {
        if AECreateDesc(u32::from_be_bytes(*b"bund"), id.as_ptr().cast(), id.len() as isize, &mut d) != 0 {
            return "unknown";
        }
        let s = AEDeterminePermissionToAutomateTarget(&d, ANY, ANY, ask as u8);
        AEDisposeDesc(&mut d);
        s
    };
    match status {
        0 => "granted",
        -1744 => "ask",
        -1743 => "denied",
        _ => "unknown", // Finder isn't running
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panes_and_refusals() {
        assert!(pane("finder").unwrap().ends_with("?Privacy_Automation"));
        assert_eq!(pane("camera"), None);
        assert!(refused("execution error: Not authorised to send Apple events to Finder. (-1743)").is_some());
        assert_eq!(refused("User cancelled. (-128)"), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn looks_up_finder_without_asking() {
        assert!(["granted", "ask", "denied", "unknown"].contains(&finder(false)));
    }
}
