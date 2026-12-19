// Prevents an extra console window on Windows in release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // `pakyard --mcp`: an MCP server on stdio for agent apps, without the window.
    if args.get(1).map(String::as_str) == Some("--mcp") {
        attach_console();
        pakyard_lib::serve_mcp();
        return;
    }
    // `pls …`: the shim Pakyard installs runs `pakyard pls …`; a link named pls works too.
    let invoked_as = std::path::Path::new(args.first().map(String::as_str).unwrap_or(""))
        .file_stem()
        .map(|s| s.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if invoked_as == "pls" {
        attach_console();
        std::process::exit(pakyard_lib::pls(args[1..].to_vec()));
    }
    if args.get(1).map(String::as_str) == Some("pls") {
        attach_console();
        std::process::exit(pakyard_lib::pls(args[2..].to_vec()));
    }
    pakyard_lib::run()
}

/// The release build on Windows is a GUI program: borrow the terminal it was started from,
/// so pls can print there.
fn attach_console() {
    #[cfg(windows)]
    {
        extern "system" {
            fn AttachConsole(pid: u32) -> i32;
        }
        const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
        unsafe {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}
