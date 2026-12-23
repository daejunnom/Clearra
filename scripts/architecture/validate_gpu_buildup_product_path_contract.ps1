# This file is dot-sourced by scripts/lib/architecture-validation.ps1.
# Keep functions side-effect free at load time; validation runs only when invoked.

function Invoke-GpuBuildUpProductPathContractValidation() {
$dispatch = Read-Text "core-c/tests/hybrid_support/hybrid_buildup_dispatch.c"
foreach ($requiredMarker in @(
            "clearra_hybrid_buildup_dispatch_candidate",
            "CLEARRA_HYBRID_BUILDUP_VERIFY_FIRST",
            "CLEARRA_HYBRID_BUILDUP_ENUMERATE_VARIANTS",
            "CLEARRA_HYBRID_BUILDUP_COUNT_VARIANTS",
            "clr_buildup_verify_first",
            "clr_buildup_enumerate_variants",
            "clr_buildup_count_variants"
        )) {
        if ($dispatch -notlike "*$requiredMarker*") {
            Add-ArchitectureError "hybrid_buildup_dispatch.c must preserve BuildUp dispatch marker '$requiredMarker'"
        }
    }
foreach ($requiredMarker in @(
            "clearra_hybrid_collect_build_variants_from_confirmed_queue",
            "can_enter_cpu_buildup_queue",
            "can_create_coverage_row != 0u",
            "candidate_is_solution != 0u",
            "append_buffer",
            "verify_first_used_for_coverage"
        )) {
        if ($dispatch -notlike "*$requiredMarker*") {
            Add-ArchitectureError "hybrid_buildup_dispatch.c must preserve collection marker '$requiredMarker'"
        }
    }
foreach ($requiredMarker in @(
            "clearra_hybrid_coverage_rows_from_build_variants",
            "CLEARRA_HYBRID_BUILDUP_VERIFY_FIRST",
            "rejected_verify_first",
            "CLEARRA_HYBRID_BUILDUP_ENUMERATE_VARIANTS",
            "clr_coverage_pattern_verification",
            "CLR_COVERAGE_VERIFICATION_PATTERN_SPECIFIC_BUILDUP",
            "clr_coverage_row_from_verified_build_variant_with_identity"
        )) {
        if ($dispatch -notlike "*$requiredMarker*") {
            Add-ArchitectureError "hybrid_buildup_dispatch.c must preserve coverage bridge marker '$requiredMarker'"
        }
    }
$schedulerTests = Get-SchedulerTestsValidationSurface
foreach ($requiredMarker in @(
            "gpu_assisted_opening_2l_reaches_buildup",
            "gpu_assisted_buildvariant_count_matches_cpu_reference",
            "gpu_assisted_coverage_rows_match_cpu_reference",
            "gpu_verify_first_not_used_for_coverage"
        )) {
        if ($schedulerTests -notlike "*$requiredMarker*") {
            Add-ArchitectureError "scheduler tests must cover the hybrid BuildUp test helper marker '$requiredMarker'"
        }
    }
$cmake = Read-Text "core-c/cmake/test_targets.cmake"
foreach ($requiredMarker in @(
            "tests/hybrid_support/hybrid_buildup_dispatch.c"
        )) {
        if ($cmake -notlike "*$requiredMarker*") {
            Add-ArchitectureError "core-c/cmake/test_targets.cmake must compile the hybrid BuildUp test helper source '$requiredMarker'"
        }
    }
}
