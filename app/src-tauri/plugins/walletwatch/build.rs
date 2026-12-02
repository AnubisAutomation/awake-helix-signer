// No command is exposed to the page: the app calls the Kotlin/Swift code from
// Rust only (run_mobile_plugin), so no permission exists for the webview.
const COMMANDS: &[&str] = &[];

fn main() {
    tauri_plugin::Builder::new(COMMANDS).android_path("android").ios_path("ios").build();
}
