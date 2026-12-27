#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
fn main() {
    tailprobe_tauri::run();
}
