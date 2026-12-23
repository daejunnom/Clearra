# This file is dot-sourced by scripts/product-e2e.ps1.
function ConvertTo-ProductE2ETypedScalar([object]$Value) {
    if ($null -eq $Value) {
        return "null"
    }
    if ($Value -is [bool]) {
        return $Value.ToString().ToLowerInvariant()
    }
    if ($Value -is [double] -or $Value -is [float] -or $Value -is [decimal]) {
        return ([string]::Format([System.Globalization.CultureInfo]::InvariantCulture, "{0}", $Value))
    }
    return [string]$Value
}function ConvertFrom-ProductE2EJsonOutput([string]$Text) {
    if ([string]::IsNullOrWhiteSpace($Text)) {
        throw "typed assertion failed: output did not contain JSON"
    }

    $trimmed = $Text.Trim()
    $start = $trimmed.IndexOf("{")
    $end = $trimmed.LastIndexOf("}")
    if ($start -lt 0 -or $end -le $start) {
        throw "typed assertion failed: output did not contain a JSON object"
    }

    $jsonText = $trimmed.Substring($start, $end - $start + 1)
    try {
        return ($jsonText | ConvertFrom-Json)
    } catch {
        throw "typed assertion failed: output JSON could not be parsed: $($_.Exception.Message)"
    }
}function Read-ProductE2EJsonFile(
    [string]$Root,
    [string]$Path
) {
    $resolved = Join-Path $Root $Path
    if (-not (Test-Path -LiteralPath $resolved)) {
        throw "typed assertion failed: JSON fixture is missing: $Path"
    }
    try {
        return (Get-Content -LiteralPath $resolved -Raw | ConvertFrom-Json)
    } catch {
        throw "typed assertion failed: JSON fixture could not be parsed: $Path`: $($_.Exception.Message)"
    }
}function Add-ProductE2EJsonFieldValues(
    [object]$Node,
    [string]$FieldName,
    [System.Collections.Generic.List[object]]$Values
) {
    if ($null -eq $Node) {
        return
    }

    if ($Node -is [System.Management.Automation.PSCustomObject]) {
        foreach ($property in $Node.PSObject.Properties) {
            if ($property.Name -eq $FieldName) {
                $Values.Add($property.Value)
            }
            Add-ProductE2EJsonFieldValues $property.Value $FieldName $Values
        }
        return
    }

    if ($Node -is [System.Collections.IEnumerable] -and -not ($Node -is [string])) {
        foreach ($item in $Node) {
            Add-ProductE2EJsonFieldValues $item $FieldName $Values
        }
    }
}function Assert-ProductE2EJsonFieldEquals(
    [object]$Json,
    [string]$FieldName,
    [object]$Expected
) {
    $values = New-Object System.Collections.Generic.List[object]
    Add-ProductE2EJsonFieldValues $Json $FieldName $values

    $expectedScalar = ConvertTo-ProductE2ETypedScalar $Expected
    foreach ($value in $values) {
        if ((ConvertTo-ProductE2ETypedScalar $value) -eq $expectedScalar) {
            return
        }
    }

    $actual = if ($values.Count -eq 0) {
        "<missing>"
    } else {
        (@($values.ToArray()) | ForEach-Object { ConvertTo-ProductE2ETypedScalar $_ }) -join ", "
    }
    throw "typed assertion failed: expected field '$FieldName' to contain '$expectedScalar' (actual: $actual)"
}function Get-ProductE2EJsonFieldScalar(
    [object]$Json,
    [string]$FieldName
) {
    $values = New-Object System.Collections.Generic.List[object]
    Add-ProductE2EJsonFieldValues $Json $FieldName $values
    if ($values.Count -eq 0) {
        throw "typed assertion failed: expected field '$FieldName' to exist"
    }
    $actualValues = @(
        $values.ToArray() |
            ForEach-Object { ConvertTo-ProductE2ETypedScalar $_ } |
            Sort-Object -Unique
    )
    if ($actualValues.Count -ne 1) {
        throw "typed assertion failed: field '$FieldName' reported inconsistent values '$($actualValues -join ', ')'"
    }
    return $actualValues[0]
}function Assert-ProductE2EJsonFieldNoFallbackReason([object]$Json) {
    $values = New-Object System.Collections.Generic.List[object]
    Add-ProductE2EJsonFieldValues $Json "backend_fallback_reason" $values
    if ($values.Count -eq 0) {
        throw "typed assertion failed: expected field 'backend_fallback_reason' to exist"
    }
    $unexpected = @(
        $values.ToArray() |
            ForEach-Object { ConvertTo-ProductE2ETypedScalar $_ } |
            Where-Object { $_ -notin @("none", "null") } |
            Sort-Object -Unique
    )
    if ($unexpected.Count -gt 0) {
        throw "typed assertion failed: no-fallback result reported reason '$($unexpected -join ', ')'"
    }
}function Assert-ProductE2EGpuDenial([string]$Output) {
    # The JSON-request error contract is stderr-only for unsupported requests.
    if ($Output -cnotmatch '(?m)^error E_BACKEND_GPU_UNAVAILABLE\b') {
        throw "typed assertion failed: denied GPU fallback must report GPU unavailability without exposing a CPU result"
    }
    if ($Output -match '(?im)^\s*\{|(?:backend_selected|actual_backend|selected_backend)["'']?\s*[:=]\s*["'']?(?:wasm-cpu|cpu)(?![\w-])') {
        throw "typed assertion failed: denied GPU fallback included a result or CPU selection"
    }
}function Assert-ProductE2EJsonFieldSame(
    [object]$ExpectedJson,
    [object]$ActualJson,
    [string]$FieldName
) {
    $expected = Get-ProductE2EJsonFieldScalar $ExpectedJson $FieldName
    $actual = Get-ProductE2EJsonFieldScalar $ActualJson $FieldName
    if ($expected -ne $actual) {
        throw "typed assertion failed: field '$FieldName' mismatch expected '$expected' actual '$actual'"
    }
}function Assert-ProductE2EJsonFieldUniqueEquals(
    [object]$Json,
    [string]$FieldName,
    [object]$Expected
) {
    $actual = Get-ProductE2EJsonFieldScalar $Json $FieldName
    $expectedScalar = ConvertTo-ProductE2ETypedScalar $Expected
    if ($actual -ne $expectedScalar) {
        throw "typed assertion failed: field '$FieldName' expected '$expectedScalar' actual '$actual'"
    }
}function Get-ProductE2EBackendReport([object]$Json) {
    if ($null -eq $Json) {
        throw "typed assertion failed: backend_report object must be present"
    }
    if (($Json.PSObject.Properties.Name -contains "contract") -and
        $null -ne $Json.contract -and
        ($Json.contract.PSObject.Properties.Name -contains "pc") -and
        $null -ne $Json.contract.pc -and
        ($Json.contract.pc.PSObject.Properties.Name -contains "backend_report") -and
        $Json.contract.pc.backend_report -is [System.Management.Automation.PSCustomObject]) {
        return $Json.contract.pc.backend_report
    }
    if (($Json.PSObject.Properties.Name -contains "backend_report") -and
        $Json.backend_report -is [System.Management.Automation.PSCustomObject]) {
        return $Json.backend_report
    }
    throw "typed assertion failed: backend_report object must be present"
}function Assert-ProductE2EBackendReportFieldsPresent([object]$Json) {
    $report = Get-ProductE2EBackendReport $Json
    foreach ($field in @(
            "backend_requested",
            "backend_selected",
            "candidate_backend",
            "buildup_backend",
            "gpu_available",
            "gpu_disabled_reason",
            "gpu_trust_state",
            "cpu_confirm_required",
            "cpu_reference_matched",
            "fallback_used",
            "fallback_backend",
            "backend_fallback_reason",
            "gpu_failure_class",
            "gpu_failure_stage",
            "discarded_partial_gpu_result",
            "hybrid_status",
            "hybrid_disabled_reason",
            "memory_pressure_level",
            "backpressure"
        )) {
        if (-not ($report.PSObject.Properties.Name -contains $field)) {
            throw "typed assertion failed: backend_report.$field must be present"
        }
    }
}function Assert-ProductE2EBackendReportFieldEquals(
    [object]$Json,
    [string]$FieldName,
    [object]$Expected
) {
    $report = Get-ProductE2EBackendReport $Json
    if (-not ($report.PSObject.Properties.Name -contains $FieldName)) {
        throw "typed assertion failed: backend_report.$FieldName must be present"
    }
    $actual = ConvertTo-ProductE2ETypedScalar $report.$FieldName
    $expectedScalar = ConvertTo-ProductE2ETypedScalar $Expected
    if ($actual -ne $expectedScalar) {
        throw "typed assertion failed: backend_report.$FieldName expected '$expectedScalar' actual '$actual'"
    }
}function Assert-ProductE2ECpuSelectionReport(
    [object]$Json,
    [ValidateSet("cpu", "hybrid")]
    [string]$RequestedBackend = "cpu"
) {
    Assert-ProductE2EJsonFieldUniqueEquals $Json "backend_requested" $RequestedBackend
    Assert-ProductE2EJsonFieldUniqueEquals $Json "backend_selected" "wasm-cpu"
    Assert-ProductE2EJsonFieldUniqueEquals $Json "backend_fallback_used" "false"
    Assert-ProductE2EBackendReportFieldEquals $Json "backend_requested" $RequestedBackend
    Assert-ProductE2EBackendReportFieldEquals $Json "backend_selected" "wasm-cpu"
    Assert-ProductE2EBackendReportFieldEquals $Json "gpu_available" "false"
    Assert-ProductE2EBackendReportFieldEquals $Json "fallback_used" "false"
    Assert-ProductE2EBackendReportFieldEquals $Json "fallback_backend" "none"
    Assert-ProductE2EBackendReportFieldEquals $Json "backend_fallback_reason" $null
    Assert-ProductE2EJsonFieldNoFallbackReason $Json
    if ($RequestedBackend -eq "hybrid") {
        Assert-ProductE2EBackendReportFieldEquals $Json "hybrid_status" "cpu-selected"
        Assert-ProductE2EBackendReportFieldEquals $Json "hybrid_disabled_reason" "gpu_kernel_unavailable"
        Assert-ProductE2EBackendReportFieldEquals $Json "gpu_disabled_reason" "gpu_kernel_unavailable"
    } else {
        Assert-ProductE2EBackendReportFieldEquals $Json "gpu_disabled_reason" "not_requested"
        Assert-ProductE2EBackendReportFieldEquals $Json "hybrid_status" "not-requested"
    }
}
function Assert-ProductE2EGpuCpuFallbackReport([object]$Json) {
    Assert-ProductE2EJsonFieldUniqueEquals $Json "backend_requested" "gpu"
    Assert-ProductE2EJsonFieldUniqueEquals $Json "backend_selected" "wasm-cpu"
    Assert-ProductE2EJsonFieldUniqueEquals $Json "backend_fallback_allowed" "true"
    Assert-ProductE2EJsonFieldUniqueEquals $Json "backend_fallback_used" "true"
    Assert-ProductE2EBackendReportFieldEquals $Json "backend_requested" "gpu"
    Assert-ProductE2EBackendReportFieldEquals $Json "backend_selected" "wasm-cpu"
    Assert-ProductE2EBackendReportFieldEquals $Json "gpu_available" "false"
    Assert-ProductE2EBackendReportFieldEquals $Json "gpu_trust_state" "fallback-used"
    Assert-ProductE2EBackendReportFieldEquals $Json "gpu_failure_class" "unavailable"
    Assert-ProductE2EBackendReportFieldEquals $Json "gpu_failure_stage" "capability-query"
    Assert-ProductE2EBackendReportFieldEquals $Json "fallback_used" "true"
    Assert-ProductE2EBackendReportFieldEquals $Json "fallback_backend" "wasm-cpu"
    Assert-ProductE2EBackendReportFieldEquals $Json "discarded_partial_gpu_result" "false"
    Assert-ProductE2EBackendReportFieldEquals $Json "hybrid_status" "not-requested"
    foreach ($field in @("backend_fallback_reason", "gpu_disabled_reason")) {
        Assert-ProductE2EBackendReportFieldEquals $Json $field "gpu_kernel_unavailable"
        Assert-ProductE2EJsonFieldUniqueEquals $Json $field "gpu_kernel_unavailable"
    }
}
function Assert-ProductE2EU0BackendCapabilityReport(
    [object]$CpuJson,
    [object]$GpuJson,
    [object]$HybridJson
) {
    foreach ($json in @($CpuJson, $GpuJson, $HybridJson)) {
        Assert-ProductE2EBackendReportFieldsPresent $json
    }

    Assert-ProductE2ECpuSelectionReport $CpuJson
    Assert-ProductE2EGpuCpuFallbackReport $GpuJson
    Assert-ProductE2ECpuSelectionReport $HybridJson "hybrid"
}function Assert-ProductE2EFixtureForbidsAlgorithm(
    [object]$Fixture,
    [string]$AlgorithmName
) {
    if ((ConvertTo-ProductE2ETypedScalar $Fixture.expected.forbidden_algorithm) -ne $AlgorithmName) {
        throw "typed assertion failed: expected forbidden_algorithm '$AlgorithmName'"
    }
}

function Assert-ProductE2EScenarioResult(
    [object]$Json,
    [ValidateSet("fixture", "inline")]
    [string]$InputMode,
    [switch]$Unsupported180
) {
    if ($Json.kind -cne "pc-scenario") {
        throw "typed assertion failed: expected a PC scenario result"
    }
    Assert-ProductE2EJsonFieldUniqueEquals $Json "input_mode" $InputMode
    Assert-ProductE2EJsonFieldUniqueEquals $Json "expected_checked" ($InputMode -eq "fixture")

    if ($Unsupported180.IsPresent) {
        foreach ($entry in @{
            expected_match = $true
            expected_unsupported = $true
            actual_unsupported = $true
            actual_unsupported_reason = "scenario_requires_180_unsupported"
            unsupported_stage = "validation"
            solution_found = $false
            count_complete = $false
        }.GetEnumerator()) {
            Assert-ProductE2EJsonFieldUniqueEquals $Json $entry.Key $entry.Value
        }
        return
    }

    if ($InputMode -eq "fixture") {
        Assert-ProductE2EJsonFieldUniqueEquals $Json "expected_match" $true
    }
    foreach ($entry in @{
        visible_height = 4
        initial_board_mask = "0x00000000000003f0"
        solution_found = $true
        normalized_unique_solution_count = 1
        count_complete = $true
        probability_complete = $true
        coverage_probability = 1
        retained_trace_count = 1
        trace_steps = 1
        scenario_replay_token_version = "sr2"
    }.GetEnumerator()) {
        Assert-ProductE2EJsonFieldUniqueEquals $Json $entry.Key $entry.Value
    }
    $replay = Get-ProductE2EJsonFieldScalar $Json "scenario_replay_token"
    if (-not $replay.StartsWith("sr2:w10:v4:m0x00000000000003f0:", [StringComparison]::Ordinal) -or
        -not $replay.Contains(":qI:p1:x1:")) {
        throw "typed assertion failed: scenario replay must retain the four-line input and exact one-piece request"
    }
}

function Assert-ProductE2ETypedCommandAssertions(
    [string]$CaseName,
    [string]$Output
) {
    switch -Wildcard ($CaseName) {
        "opening 2L product pipeline" {
            $json = ConvertFrom-ProductE2EJsonOutput $Output
            if ($json.kind -cne "pc") { throw "typed assertion failed: expected a PC result" }
            Assert-ProductE2ECpuSelectionReport $json
            foreach ($entry in @{
                packing_candidate_is_solution = $false
                normalized_unique_solution_count = 4
                count_complete = $true
                probability_complete = $true
                covered_pattern_count = 1
                coverage_probability = 1
            }.GetEnumerator()) {
                Assert-ProductE2EJsonFieldUniqueEquals $json $entry.Key $entry.Value
            }
        }
        "T4 pc 4L fixed candidate budget golden contract" {
            $json = ConvertFrom-ProductE2EJsonOutput $Output
            Assert-ProductE2ECpuSelectionReport $json
            Assert-ProductE2EJsonFieldUniqueEquals $json "resource_truncated" $true
            Assert-ProductE2EJsonFieldUniqueEquals $json "resource_truncation_reason" "candidate_budget_exceeded"
            Assert-ProductE2EJsonFieldUniqueEquals $json "probability_complete" $false
            Assert-ProductE2EJsonFieldUniqueEquals $json "count_complete" $false
        }
        "T4 percent uniform bag golden contract" {
            $json = ConvertFrom-ProductE2EJsonOutput $Output
            if ($json.kind -cne "percent") { throw "typed assertion failed: expected a Percent result" }
            Assert-ProductE2EJsonFieldUniqueEquals $json "actual_backend" "wasm-cpu"
            foreach ($entry in @{
                total_pattern_count = 1
                covered_pattern_count = 1
                coverage_probability = 1
                probability_complete = $true
                failed_pattern_count = 0
                renormalized = $false
            }.GetEnumerator()) {
                Assert-ProductE2EJsonFieldUniqueEquals $json $entry.Key $entry.Value
            }
        }
        default {
            return
        }
    }
}function Assert-ProductE2ETypedFixtureAssertions(
    [string]$CaseName,
    [string]$Root,
    [string]$FixturePath
) {
    switch -Wildcard ($CaseName) {
        "coverage overlap uses PatternBitSet union" {
            $fixture = Read-ProductE2EJsonFile $Root $FixturePath
            Assert-ProductE2EJsonFieldEquals $fixture "row_kind" "Build"
            Assert-ProductE2EJsonFieldEquals $fixture "pattern_universe_id" "1001"
            Assert-ProductE2EJsonFieldEquals $fixture "pattern_weight_model_id" "2001"
            Assert-ProductE2EJsonFieldEquals $fixture "covered_pattern_count" "1"
            Assert-ProductE2EJsonFieldEquals $fixture "probability" "0.4"
            Assert-ProductE2EFixtureForbidsAlgorithm $fixture "variant_probability_sum"
        }
        "setup family probability uses PatternBitSet union" {
            $fixture = Read-ProductE2EJsonFile $Root $FixturePath
            Assert-ProductE2EJsonFieldEquals $fixture "shape_family_id" "1"
            Assert-ProductE2EJsonFieldEquals $fixture "covered_pattern_count" "3"
            Assert-ProductE2EJsonFieldEquals $fixture "probability" "0.75"
            Assert-ProductE2EFixtureForbidsAlgorithm $fixture "variant_probability_sum"
        }
        default {
            return
        }
    }
}
