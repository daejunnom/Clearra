# This file is dot-sourced by scripts/lib/architecture-validation.ps1.
# Keep U2 hybrid scheduler contract checks split from the older M25 pipeline validator.

function Invoke-HybridSchedulerContractValidation() {
$cSchedulerSurface = @(
        Read-Text "core-c/tests/hybrid_support/hybrid_scheduler.h"
        Read-Text "core-c/tests/hybrid_support/hybrid_backpressure.c"
        Get-SchedulerTestsValidationSurface
    ) -join "`n"
foreach ($requiredMarker in @(
            "ClearraHybridBackpressureReport",
            "candidate_queue_len",
            "candidate_queue_capacity",
            "cpu_worker_backlog",
            "gpu_readback_backlog",
            "gpu_batch_in_flight",
            "backpressure_active",
            "deferred_batch_count",
            "truncated_batch_count",
            "memory_pressure_level",
            "clearra_hybrid_backpressure_report_for",
            "clearra_hybrid_autotune_evaluate",
            "hybrid_scheduler_reports_cpu_fallback_backpressure_contract",
            "memory_pressure_reduces_batch_size",
            "hybrid_result_reports_backend_metrics"
        )) {
        if ($cSchedulerSurface -notlike "*$requiredMarker*") {
            Add-ArchitectureError "C U2 hybrid scheduler contract must expose marker '$requiredMarker'"
        }
    }
}
