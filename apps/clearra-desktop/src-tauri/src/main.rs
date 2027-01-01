#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// Under prebuilt-cli, rustc resolves only these two direct product crates
// from the verified CLI link directory emitted by build.rs.
#[cfg(feature = "prebuilt-cli")]
extern crate clearra_cli;
#[cfg(feature = "prebuilt-cli")]
extern crate clearra_gui_host;

mod accelerator_commands;
mod commands;

use accelerator_commands::{
    accelerator_asset_action, accelerator_asset_cancel, accelerator_asset_progress,
    accelerator_asset_start_download, AcceleratorState,
};
use commands::{
    cancel_job, get_job_events, product_page_get, product_page_next, product_page_release,
    run_request, start_job, validate_request, DesktopBridgeState,
};

fn main() {
    let _native_build_probability_registration =
        clearra_gui_host::register_system_native_build_probability_host();
    tauri::Builder::default()
        .manage(DesktopBridgeState::default())
        .manage(AcceleratorState::default())
        .invoke_handler(tauri::generate_handler![
            run_request,
            validate_request,
            start_job,
            cancel_job,
            get_job_events,
            product_page_next,
            product_page_get,
            product_page_release,
            accelerator_asset_action,
            accelerator_asset_start_download,
            accelerator_asset_progress,
            accelerator_asset_cancel
        ])
        .run(tauri::generate_context!())
        .expect("failed to run Clearra desktop host");
}
