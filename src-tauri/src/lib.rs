pub mod brand;
pub mod catalog;
pub mod error;
pub mod hardware;
pub mod net;
pub mod store;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
