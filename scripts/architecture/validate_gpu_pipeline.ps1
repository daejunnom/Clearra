# This file is dot-sourced by scripts/lib/architecture-validation.ps1.
# GPU requests remain part of the compatibility ABI. CPU fallback must carry its reason.

function Invoke-GpuPackingBackendValidation() {
    foreach ($requiredFile in @(
        'core-c/include/clr_gpu.h',
        'core-c/include/clr_gpu_worker.h',
        'core-c/tests/oracle/gpu_backend.c',
        'core-c/src/gpu/gpu_worker_unavailable.c',
        'core-c/tests/oracle/cpu_packing_reference.c',
        'crates/clearra-core-executor/src/backend/mod.rs'
    )) {
        if (-not (Test-Path -LiteralPath (Join-Path $Root $requiredFile))) {
            Add-ArchitectureError "GPU contract file missing: $requiredFile"
        }
    }

    $nativeAbi = @(
        Read-Text 'core-c/include/clr_gpu.h'
        Read-Text 'core-c/tests/oracle/gpu_backend.c'
        Read-Text 'core-c/src/gpu/gpu_worker_unavailable.c'
    ) -join "`n"
    foreach ($required in @(
        'piece_source_id', 'piece_multiset_window', 'pattern_universe_id',
        'pattern_weight_model_id', 'used_cpu_fallback',
        'can_source_exact_probability'
    )) {
        if ($nativeAbi -notlike "*$required*") {
            Add-ArchitectureError "GPU contract is missing '$required'"
        }
    }

    $backendModule = Read-Text 'crates/clearra-core-executor/src/backend/mod.rs'

    $surface = "$nativeAbi`n$backendModule"
    foreach ($forbidden in @(
        'PortableReference', 'portable-reference', 'gpu_worker_portable',
        'CLEARRA_GPU_BACKEND_CUDA', 'CLEARRA_GPU_BACKEND_OPENCL',
        'CLEARRA_GPU_BACKEND_VULKAN', 'CLEARRA_GPU_BACKEND_DIRECTX',
        'GpuBfsBackendStub', 'gpu-assisted-reference', 'mod gpu_worker;',
        'mod gpu_trust_state;', 'mod hybrid_backpressure_report;'
    )) {
        if ($surface -like "*$forbidden*") {
            Add-ArchitectureError "GPU product surface contains disconnected backend '$forbidden'"
        }
    }
}

. (Join-Path $PSScriptRoot 'validate_hybrid_scheduler.ps1')
