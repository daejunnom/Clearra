//! One integration binary for all workspace contracts. Keep the module files at
//! their existing paths because the architecture checks read them directly.

mod support;

mod app_boundary_contract_tests;
mod area_decomposition_contract_tests;
mod backend_selection_contract_tests;
mod board_backend_contract_tests;
mod build_coverage_contract_tests;
mod custom_piece_contract_tests;
mod custom_piece_domain_model_contract_tests;
mod custom_rule_editor_contract_tests;
mod dependency_boundary_tests;
mod exact_cover_dlx_contract_tests;
mod external_pc_worker_contract;
mod no_forbidden_algorithm_tests;
mod profile_contract_tests;
mod pruning_hot_path_ledger_contract;
#[cfg(feature = "native-c-core")]
mod scenario_fixture_contract_tests;
mod score_spin_search_boundary_tests;
mod workspace_invariant_tests;
