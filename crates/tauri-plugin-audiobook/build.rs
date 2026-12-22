const COMMANDS: &[&str] = &[
    "load",
    "play",
    "pause",
    "stop",
    "seek",
    "set_speed",
    "set_sleep",
    "get_state",
    "saved_positions",
    "clear_saved",
    // Handled by Tauri's Kotlin Plugin class, for addPluginListener in JS.
    "register_listener",
    "remove_listener",
];

fn main() {
    tauri_plugin::Builder::new(COMMANDS)
        .android_path("android")
        .build();
}
