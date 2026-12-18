// No commands are exposed to the webview: Pakyard's Rust side calls the plugin directly.
const COMMANDS: &[&str] = &[];

fn main() {
    tauri_plugin::Builder::new(COMMANDS)
        .android_path("android")
        .build();
}
