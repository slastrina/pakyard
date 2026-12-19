// Prevents an extra console window on Windows in release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // `pakyard --mcp`: an MCP server on stdio for agent apps, without the window.
    if std::env::args().nth(1).as_deref() == Some("--mcp") {
        pakyard_lib::serve_mcp();
        return;
    }
    pakyard_lib::run()
}
