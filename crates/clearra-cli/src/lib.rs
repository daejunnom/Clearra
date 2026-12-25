mod accelerator_asset_store;
mod accelerator_download_transport;
mod accelerator_gui_bridge;
pub mod args;
// The service only lowers shared command requests. Keep the developer
// assemblers, fixture readers and their adapters out of that build.
#[cfg(not(feature = "gui-only"))]
pub mod assemble;
#[cfg(feature = "gui-only")]
mod assemble {
    mod app_request_assembler;
    pub(crate) use app_request_assembler::CliAppRequestAssembler;
}
mod cli_entry;
mod cli_routing;
#[cfg(not(feature = "gui-only"))]
pub mod commands;
mod conditioned_reachability_assets;
pub mod error;
#[cfg(test)]
mod execution_resource_test_support;
pub mod exit;
#[cfg(not(feature = "gui-only"))]
pub mod fixture;
mod input;
mod legal_board_assets;
pub mod output;
mod tablebase_download;
mod tie_snapshot;
mod typed_document_utility_cli;

pub use accelerator_gui_bridge::{
    activate_native_accelerators_for_request, run_native_accelerator_action,
};
pub use cli_entry::{run, run_with_args};

fn skip_candidate_digest() -> bool {
    std::env::var_os("CLEARRA_SKIP_CANDIDATE_DIGEST").as_deref() == Some(std::ffi::OsStr::new("1"))
}

#[cfg(all(test, feature = "wasm-cpu-runtime", not(feature = "gui-only")))]
#[path = "../tests/product_cli_surface_contract.rs"]
mod product_cli_surface_contract;
#[cfg(all(test, feature = "wasm-cpu-runtime", not(feature = "gui-only")))]
#[path = "../tests/product_contract_e2e.rs"]
mod product_contract_e2e;
#[cfg(all(test, feature = "wasm-cpu-runtime", not(feature = "gui-only")))]
#[path = "../tests/product_contract_json_assert.rs"]
mod product_contract_json_assert;
#[cfg(all(test, feature = "wasm-cpu-runtime", not(feature = "gui-only")))]
#[path = "../tests/product_golden_t4_contract.rs"]
mod product_golden_t4_contract;
