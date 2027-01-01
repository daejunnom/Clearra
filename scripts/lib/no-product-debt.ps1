# Executed release gate for Finish-or-Remove product debt.

function Invoke-NoProductDebtStaticGate {
    param(
        [string]$Root,
        [string]$PowerShellPath
    )

    Write-Output '[no-product-debt] static product source validation'
    $result = Invoke-AdversarialCargoProcess `
        -CargoPath $PowerShellPath `
        -Arguments @(
            '-NoProfile',
            '-File', (Join-Path $Root 'scripts/validate_architecture.ps1')
        )
    $result.Output | Write-Output
    if ($result.ExitCode -ne 0) {
        throw "NoProductDebt static validation failed with exit code $($result.ExitCode)"
    }
    Write-Output 'no_product_debt_static=passed allowlist=test-fixtures,cargo-examples,docs-history'
}

function Invoke-NoProductDebtRustCase {
    param(
        [string]$CargoPath,
        [string]$Package,
        [string[]]$TargetArguments,
        [string]$Filter,
        [string]$RequiredTest,
        [string]$EvidenceId,
        [string[]]$AdditionalTests = @()
    )

    $arguments = @('test', '--package', $Package) +
        @($TargetArguments) +
        @($Filter, '--', '--test-threads=1') + $AdditionalTests
    $result = Invoke-AdversarialCargoProcessOnce `
        -CargoPath $CargoPath `
        -Arguments $arguments
    $result.Output | Write-Output
    if ($result.ExitCode -ne 0) {
        throw "NoProductDebt evidence '$EvidenceId' failed with exit code $($result.ExitCode)"
    }

    $output = $result.Output -join "`n"
    foreach ($test in (@($RequiredTest) + $AdditionalTests)) {
        $testPattern = '(?m)^test .*' + [regex]::Escape($test) + ' \.\.\. ok\s*$'
        if ($output -notmatch $testPattern) {
            throw "NoProductDebt evidence '$EvidenceId' did not execute required test '$test'"
        }
    }
    $summary = [regex]::Match($output, 'test result: ok\. (?<passed>[0-9]+) passed; 0 failed;')
    if (-not $summary.Success -or [int]$summary.Groups['passed'].Value -lt 1) {
        throw "NoProductDebt evidence '$EvidenceId' did not execute a passing Rust test"
    }
    Write-Output "no_product_debt_evidence=$EvidenceId status=passed source=rust-test"
}

function Invoke-NoProductDebtWasmProbe {
    param([string]$CargoPath)

    Invoke-NoProductDebtRustCase $CargoPath 'clearra-wasm' @('--lib') `
        'wasm_output_keys_are_not_localized' `
        'wasm_output_keys_are_not_localized' `
        'wasm_real_app_response'
}

function Invoke-NoProductDebtMaxScoreProbe {
    param([string]$CargoPath)

    Write-Output '[no-product-debt] Rust max-score library product probe'
    # This library-only matrix contract is compiled outside the GUI-only
    # parser. Leave the default features of both shipped CLIs untouched.
    Invoke-NoProductDebtRustCase $CargoPath 'clearra-cli' `
        @('--no-default-features', '--features', 'wasm-cpu-runtime', '--lib') `
        'library_route_max_score_materializes_profile_specific_nonzero_matrix' `
        'library_route_max_score_materializes_profile_specific_nonzero_matrix' `
        'max_score_nonzero_profile_matrix'
    Write-Output 'no_product_debt_execution_surface=max-score route=clearra_cli::commands::PcCommand::run process-launch=False'
}

function Invoke-NoProductDebtDesktopProbe {
    param([string]$CargoPath)

    Write-Output '[no-product-debt] WASM CPU desktop AppRequest probe'
    Invoke-NoProductDebtRustCase $CargoPath 'clearra-gui-host' `
        @('--features', 'wasm-cpu-runtime', '--lib') `
        'tauri_command_calls_clearra_gui_host_only' `
        'tauri_command_calls_clearra_gui_host_only' `
        'desktop_real_app_request'
    Write-Output 'no_product_debt_execution_surface=desktop route=tauri-gui-host-app-wasm-cpu process-launch=False'
}

function Invoke-NoProductDebtHoldLanguageProofProbe {
    param(
        [string]$Root,
        [string]$CargoPath,
        [string]$CargoTargetDir
    )

    $probeRoot = New-TransientBuildDir 'clearra-no-product-debt-proof'
    $sourceRoot = Join-Path $probeRoot 'src'
    New-Item -ItemType Directory -Force -Path $sourceRoot | Out-Null
    $dependencyPath = (Join-Path $Root 'crates/clearra-core-executor').Replace('\', '/')
    try {
        @"
[package]
name = "clearra-no-product-debt-proof-probe"
version = "0.0.0"
edition = "2021"

[workspace]

[dependencies]
clearra-core-executor = { path = "$dependencyPath" }
"@ | Set-Content -LiteralPath (Join-Path $probeRoot 'Cargo.toml') -Encoding utf8
        @'
use clearra_core_executor::pruning::AuthorizedPrune;

fn main() {
    let _ = core::mem::size_of::<AuthorizedPrune>();
}
'@ | Set-Content -LiteralPath (Join-Path $sourceRoot 'main.rs') -Encoding utf8

        $result = Invoke-AdversarialCargoProcess `
            -CargoPath $CargoPath `
            -Arguments @(
                'check', '--quiet', '--manifest-path', (Join-Path $probeRoot 'Cargo.toml')
            )
        $output = $result.Output -join "`n"
        if ($result.ExitCode -eq 0) {
            throw 'NoProductDebt independent-proof probe constructed HoldLanguageEmpty pruning without an engine proof'
        }
        if ($output -notmatch '(could not find `pruning`|unresolved import)' -or
            $output -notmatch 'AuthorizedPrune') {
            $result.Output | Write-Output
            throw 'NoProductDebt independent-proof probe failed for an unrelated compiler reason'
        }
        Write-Output 'no_product_debt_evidence=hold_language_empty_requires_independent_proof status=passed source=compile-fail-probe'
    }
    finally {
        Remove-TransientBuildDir $probeRoot
    }
}

function Invoke-NoProductDebtGate {
    param(
        [string]$Root,
        [string]$CargoPath,
        [string]$PowerShellPath,
        [string]$CargoTargetDir,
        [int]$Workers = 1
    )

    Assert-ClearraRepositoryArtifactPolicy $Root
    & (Join-Path $Root 'scripts/test_artifact_path_policy.ps1') -RepositoryRoot $Root
    & (Join-Path $Root 'scripts/test_execution_surface_policy.ps1')
    if (-not $?) {
        throw 'NoProductDebt artifact path policy tests failed'
    }
    Write-Output 'no_product_debt_evidence=artifact_path_policy status=passed source=powershell-test'

    & (Join-Path $Root 'scripts/test_product_process_contract.ps1') -RepositoryRoot $Root
    if (-not $?) {
        throw 'NoProductDebt product process contract tests failed'
    }
    Write-Output 'no_product_debt_evidence=product_process_contract status=passed source=powershell-test'

    Invoke-NoProductDebtStaticGate $Root $PowerShellPath

    $previousCargoTargetDir = $env:CARGO_TARGET_DIR
    New-Item -ItemType Directory -Force -Path $CargoTargetDir | Out-Null
    try {
        $env:CARGO_TARGET_DIR = Assert-ClearraCanonicalCargoTargetDir $CargoTargetDir
        $releaseAcceptance = Get-Variable `
            -Name ClearraReleaseAcceptanceMode `
            -Scope Script `
            -ErrorAction SilentlyContinue
        $isReleaseAcceptance = $null -ne $releaseAcceptance -and [bool]$releaseAcceptance.Value
        Invoke-NoProductDebtRustCase $CargoPath 'clearra-core-executor' @('--lib') `
            'explicit_c_reference_without_linked_native_runtime_reports_unavailable' `
            'explicit_c_reference_without_linked_native_runtime_reports_unavailable' `
            'native_unavailable_explicit_error'
        # Reuse the default-feature executor graph for the forward scheduler.
        Invoke-NoProductDebtRustCase $CargoPath 'clearra-forward-search' @('--lib') `
            'parallel::tests::field_' `
            'field_intervals_reuse_second_locks_across_gaps_and_rebuild_late_parts' `
            'forward_parallel_field_witness'
        Invoke-NoProductDebtRustCase $CargoPath 'clearra-forward-search' @('--lib') `
            'compact_selection_matches_full_step_order_and_damage_identity' `
            'compact_selection_matches_full_step_order_and_damage_identity' `
            'forward_witness_order' -AdditionalTests @(
                'every_pair_keeps_the_ordered_seed_witnesses'
                'filtered_witnesses_match_unfiltered_builds'
                'row_contribution_includes_new_rows_and_charges_only_the_deficit'
                'every_input_contains_a_retained_language_and_every_bit_matches_concrete_stops'
                'repeated_opening_removes_only_implied_ranks_across_storage_kinds'
                'seed_suffixes_preserve_packet_priority_and_the_unread_draw'
                'low_board_packets_preserve_the_full_serial_hold_witness'
                'multiclear_starts_charge_prior_deletions_and_keep_first_hits_and_mirrors'
                'full_hold_orders_include_repeated_t_and_alternative_inputs'
                'retired_pair_never_invents_an_order_or_hides_a_missing_tail'
                'subset_coverage_matches_explicit_orders_in_every_input_class'
                'typed_packets_match_wire_transport_with_reversed_completions'
                'forward_admission_uses_the_host_budget_even_for_a_single_lock'
                'broad_pattern_universe_keeps_pattern_level_parallelism'
                'encoded_frontier_bounds_handoffs_and_fills_available_lanes'
            )
        Invoke-NoProductDebtRustCase $CargoPath 'clearra-spin-structure-search' @('--lib') `
            'line_supply_uses_distinct_rows_and_retains_the_requested_inventory' `
            'line_supply_uses_distinct_rows_and_retains_the_requested_inventory' `
            'spin_structure_supply_bound'
        Invoke-NoProductDebtRustCase $CargoPath 'clearra-spin-structure-search' @('--lib') `
            'cooperative_fill_matches_every_recursive_seed_and_metric' `
            'cooperative_fill_matches_every_recursive_seed_and_metric' `
            'spin_structure_fill_consistency' -AdditionalTests @(
                'spin_row_jumps_match_full_subset_filter'
                'sparse_cell_index_matches_full_scan_at_cross_word_rows'
                'spin_worker_accounting_keeps_admission_separate_from_participation'
                'spin_target_packets_preserve_ordinals_and_reject_partial_receipts'
                'spin_packet_schedule_keeps_first_wave_and_tail_individual'
                'wire_bootstrap_and_reordered_target_workers_preserve_the_complete_source'
                'source_and_order_wire_preserve_cover_and_guaranteed_products'
                'optimized_fill_matches_a_small_brute_force_oracle'
                'incremental_catalog_matches_every_index_of_the_recursive_catalog'
                'geometry_domains_preserve_all_catalog_ids_and_adjacency_for_every_worker_count'
            )
        if ($isReleaseAcceptance) {
            Write-Output 'no_product_debt_evidence=wasm_real_app_response status=deferred owner=WasmSourceContracts reason=shared-harness'
            Write-Output 'no_product_debt_evidence=max_score_nonzero_profile_matrix status=deferred owner=NativeHostContracts reason=shared-harness'
            Write-Output 'no_product_debt_evidence=complete_required_keeps_candidate status=deferred owner=RustExactTests reason=single-release-suite'
            Write-Output 'no_product_debt_evidence=renderer_png_artifact status=deferred owner=RenderGolden reason=single-release-suite'
            Write-Output 'no_product_debt_evidence=renderer_gif_artifact status=deferred owner=RenderGolden reason=single-release-suite'
        } else {
            Invoke-NoProductDebtWasmProbe $CargoPath
            Invoke-NoProductDebtMaxScoreProbe $CargoPath
            Invoke-NoProductDebtRustCase $CargoPath 'clearra-core-domain' @('--lib') `
                'complete_required_capacity_keeps_candidate' `
                'complete_required_capacity_keeps_candidate' `
                'complete_required_keeps_candidate'
            Invoke-NoProductDebtRustCase $CargoPath 'clearra-render' @('--lib') `
                'png_board_render_golden' `
                'png_board_render_golden' `
                'renderer_png_artifact'
            Invoke-NoProductDebtRustCase $CargoPath 'clearra-render' @('--lib') `
                'gif_timeline_render_golden' `
                'gif_timeline_render_golden' `
                'renderer_gif_artifact'
        }

        Invoke-NoProductDebtHoldLanguageProofProbe $Root $CargoPath $CargoTargetDir
        if ($isReleaseAcceptance) {
            Write-Output 'no_product_debt_evidence=desktop_real_app_request status=deferred owner=DesktopHost reason=single-release-suite'
        } else {
            Invoke-NoProductDebtDesktopProbe $CargoPath
        }
    }
    finally {
        if ([string]::IsNullOrWhiteSpace($previousCargoTargetDir)) {
            Remove-Item Env:\CARGO_TARGET_DIR -ErrorAction SilentlyContinue
        } else {
            $env:CARGO_TARGET_DIR = $previousCargoTargetDir
        }
    }

    Write-Output 'no_product_debt=passed'
}
