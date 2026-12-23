# This file is dot-sourced by scripts/worker-e2e.ps1.
function Assert-WorkerE2EExecutableFixtureOracle(
    [Parameter(Mandatory)]
    [object]$Fixture,

    [Parameter(Mandatory)]
    [string]$FixturePath
) {
    if ($Fixture.expected.PSObject.Properties.Name -contains "worker_correctness_gate_enabled" -or
        $Fixture.expected.PSObject.Properties.Name -contains "worker_correctness_blocked_reason") {
        throw "WorkerE2E executable fixture '$FixturePath' must not contain a disabled correctness gate"
    }
    if ((ConvertTo-WorkerE2EScalar $Fixture.source.human_verified) -ne "true") {
        throw "WorkerE2E executable fixture '$FixturePath' must be human verified"
    }
    if ((ConvertTo-WorkerE2EScalar $Fixture.input.source_fumen_from_registry) -ne "true") {
        throw "WorkerE2E executable fixture '$FixturePath' must derive its oracle from the source fumen registry"
    }
    if ((ConvertTo-WorkerE2EScalar $Fixture.expected.correctness_oracle) -ne "source-fumen-count-and-tiling-set") {
        throw "WorkerE2E executable fixture '$FixturePath' must declare its limited source-fumen tiling oracle"
    }
}
function Assert-WorkerE2EMetadataOnlyFixture(
    [Parameter(Mandatory)]
    [object]$Fixture,

    [Parameter(Mandatory)]
    [string]$FixturePath
) {
    if ((ConvertTo-WorkerE2EScalar $Fixture.expected.oracle_kind) -ne "metadata-only-source-labels") {
        throw "WorkerE2E metadata fixture '$FixturePath' must declare oracle_kind=metadata-only-source-labels"
    }
    if ($Fixture.input.PSObject.Properties.Name -contains "materialized_expected") {
        throw "WorkerE2E metadata fixture '$FixturePath' must not expose executable materialized_expected data"
    }
    if ($Fixture.expected.PSObject.Properties.Name -contains "worker_correctness_gate_enabled" -or
        $Fixture.expected.PSObject.Properties.Name -contains "worker_correctness_blocked_reason") {
        throw "WorkerE2E metadata fixture '$FixturePath' must not use a disabled correctness gate"
    }
}
function Assert-WorkerE2ENoFallbackReason([object]$Json) {
    $values = New-Object System.Collections.Generic.List[object]
    Add-WorkerE2EJsonFieldValues $Json "backend_fallback_reason" $values
    if ($values.Count -eq 0) {
        throw "WorkerE2E expected backend_fallback_reason to exist"
    }
    $unexpected = @(
        $values.ToArray() |
            ForEach-Object { ConvertTo-WorkerE2EScalar $_ } |
            Where-Object { $_ -notin @("none", "null") } |
            Sort-Object -Unique
    )
    if ($unexpected.Count -gt 0) {
        throw "WorkerE2E no-fallback result reported reason '$($unexpected -join ', ')'"
    }
}
function Assert-WorkerE2EBackendOutput(
    [string]$Backend,
    [object]$Json
) {
    Assert-WorkerE2EJsonFieldEquals $Json "kind" "pc-scenario"
    Assert-WorkerE2EJsonFieldEquals $Json "expected_match" "true"
    Assert-WorkerE2EJsonFieldEquals $Json "solution_found" "true"
    Assert-WorkerE2EJsonFieldEquals $Json "packing_candidate_is_solution" "false"
    if ((Get-WorkerE2EJsonFieldScalar $Json "count_complete") -ne "true" -or
        (Get-WorkerE2EJsonFieldScalar $Json "resource_truncated") -ne "false") {
        throw "WorkerE2E requires a complete result without resource truncation"
    }
    $requested = Get-WorkerE2EJsonFieldScalar $Json "backend_requested"
    if ($requested -ne $Backend) {
        throw "WorkerE2E backend request mismatch expected '$Backend' actual '$requested'"
    }
    Assert-WorkerE2EJsonFieldEquals $Json "normalized_solution_set_checked" "true"
    Assert-WorkerE2EJsonFieldEquals $Json "normalized_solution_set_match" "true"
    Assert-WorkerE2EJsonFieldEquals $Json "normalized_solution_oracle" "source-fumen-count-and-tiling-set"
    Assert-WorkerE2EJsonFieldEquals $Json "missing_solution_keys" "none"
    Assert-WorkerE2EJsonFieldEquals $Json "unexpected_solution_keys" "none"

    if ((Get-WorkerE2EJsonFieldScalar $Json "backend_selected") -cne "wasm-cpu" -or
        (Get-WorkerE2EJsonFieldScalar $Json "gpu_available") -cne "false") {
        throw "WorkerE2E requires CPU execution with GPU unavailable"
    }
    $fallback = Get-WorkerE2EJsonFieldScalar $Json "backend_fallback_used"
    $fallbackBackend = Get-WorkerE2EJsonFieldScalar $Json "fallback_backend"
    $disabledReason = Get-WorkerE2EJsonFieldScalar $Json "gpu_disabled_reason"
    if ($Backend -eq "gpu") {
        if ($fallback -cne "true" -or $fallbackBackend -cne "wasm-cpu" -or
            $disabledReason -cne "gpu_kernel_unavailable" -or
            (Get-WorkerE2EJsonFieldScalar $Json "backend_fallback_reason") -cne $disabledReason -or
            (Get-WorkerE2EJsonFieldScalar $Json "gpu_trust_state") -cne "fallback-used" -or
            (Get-WorkerE2EJsonFieldScalar $Json "gpu_failure_class") -cne "unavailable" -or
            (Get-WorkerE2EJsonFieldScalar $Json "gpu_failure_stage") -cne "capability-query" -or
            (Get-WorkerE2EJsonFieldScalar $Json "discarded_partial_gpu_result") -cne "false" -or
            (Get-WorkerE2EJsonFieldScalar $Json "gpu_original_result_incomplete") -cne "false") {
            throw "WorkerE2E GPU request must identify the unavailable kernel and explicit CPU fallback"
        }
        return
    }
    Assert-WorkerE2ENoFallbackReason $Json
    if ($fallback -cne "false" -or $fallbackBackend -cne "none") {
        throw "WorkerE2E $Backend request must select CPU without fallback"
    }
    if ($Backend -eq "hybrid") {
        if ($disabledReason -cne "gpu_kernel_unavailable" -or
            (Get-WorkerE2EJsonFieldScalar $Json "hybrid_status") -cne "cpu-selected" -or
            (Get-WorkerE2EJsonFieldScalar $Json "hybrid_disabled_reason") -cne $disabledReason) {
            throw "WorkerE2E hybrid request must disclose CPU selection and the unavailable GPU kernel"
        }
    } elseif ($Backend -ne "cpu" -or $disabledReason -cne "not_requested") {
        throw "Unexpected CPU selection for backend request '$Backend'"
    }
}function Assert-WorkerE2EBackendEquivalence(
    [object]$CpuJson,
    [object]$GpuJson,
    [object]$HybridJson
) {
    foreach ($field in @(
            "coverage_probability",
            "covered_pattern_count",
            "total_solution_count",
            "unique_solution_count",
            "actual_solution_set_contract",
            "normalized_solution_key_algorithm",
            "normalized_unique_solution_count",
            "actual_normalized_unique_solution_count",
            "normalized_solution_set_hash",
            "actual_normalized_solution_set_hash",
            "count_complete",
            "solution_found"
        )) {
        Assert-WorkerE2EJsonFieldSame $CpuJson $GpuJson $field
        Assert-WorkerE2EJsonFieldSame $CpuJson $HybridJson $field
    }
}function Assert-WorkerE2EBackendSolutionSetMatchesSource(
    [Parameter(Mandatory)]
    [string]$Root,

    [Parameter(Mandatory)]
    [object]$Fixture,

    [Parameter(Mandatory)]
    [hashtable]$Results
) {
    $expectedCount = ConvertTo-WorkerE2EScalar $Fixture.clearra_count_policy.expected_unique_solution_count
    foreach ($backend in @($Results.Keys)) {
        $json = $Results[$backend]
        $expectedHash = Get-WorkerE2EJsonFieldScalar $json "expected_normalized_solution_set_hash"
        Assert-WorkerE2EJsonFieldEquals $json "actual_solution_set_contract" "normalized-tiling-set"
        Assert-WorkerE2EJsonFieldEquals $json "normalized_solution_key_algorithm" "clearra-normalized-tiling-key-v1"
        Assert-WorkerE2EJsonFieldEquals $json "normalized_solution_set_hash_algorithm" "clearra-normalized-tiling-set-fnv64-v1"
        Assert-WorkerE2EJsonFieldEquals $json "normalized_unique_solution_count" $expectedCount
        Assert-WorkerE2EJsonFieldEquals $json "actual_normalized_unique_solution_count" $expectedCount
        Assert-WorkerE2EJsonFieldEquals $json "normalized_solution_set_hash" $expectedHash
        Assert-WorkerE2EJsonFieldEquals $json "actual_normalized_solution_set_hash" $expectedHash
    }
}
