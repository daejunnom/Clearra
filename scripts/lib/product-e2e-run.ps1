# Product E2E command execution and backend case stage.

function Invoke-ProductE2EClearra {
    param(
        [Parameter(Mandatory)]
        [string[]]$CommandArgs,
        [switch]$ReuseExactReadOnlyProbe
    )

    Push-Location $Root
    try {
        # ProductE2E owns one immutable executable for the lifetime of this script.
        # Reuse is opt-in so unrelated cases remain independent process evidence.
        $cacheKey = $null
        if ($ReuseExactReadOnlyProbe.IsPresent) {
            $cacheVariable = Get-Variable `
                -Name ProductE2EExactProbeCache `
                -Scope Script `
                -ErrorAction SilentlyContinue
            if ($null -eq $cacheVariable) {
                $script:ProductE2EExactProbeCache =
                    [System.Collections.Generic.Dictionary[string, object]]::new(
                        [System.StringComparer]::Ordinal
                    )
            }
            if ($null -eq (Get-Variable -Name ProductE2EExactProbeExecutions -Scope Script -ErrorAction SilentlyContinue)) {
                $script:ProductE2EExactProbeExecutions = 0
            }
            if ($null -eq (Get-Variable -Name ProductE2EExactProbeReuses -Scope Script -ErrorAction SilentlyContinue)) {
                $script:ProductE2EExactProbeReuses = 0
            }
            $cacheIdentity = [ordered]@{
                schema = 1
                execution = if ($UseBuiltBinary.IsPresent) { 'built-release-binary' } else { 'cargo-run' }
                arguments = @($CommandArgs)
            }
            $cacheKey = $cacheIdentity | ConvertTo-Json -Compress -Depth 3
            if ($script:ProductE2EExactProbeCache.ContainsKey($cacheKey)) {
                $cached = $script:ProductE2EExactProbeCache[$cacheKey]
                $script:ProductE2EExactProbeReuses += 1
                return [pscustomobject]@{
                    Command = $cached.Command
                    ExitCode = $cached.ExitCode
                    Output = $cached.Output
                    ProbeReused = $true
                }
            }
        }

        if ($UseBuiltBinary.IsPresent) {
            $resolvedExe = Resolve-ProductE2EBinary
            if ([string]::IsNullOrWhiteSpace($resolvedExe)) {
                throw "Product E2E executable path is empty."
            }
            if ([System.IO.Path]::GetFileName($resolvedExe) -in @("clearra-cli.exe", "clearra-cli")) {
                throw "Product E2E accepts only the release-facing clearra executable."
            }
            $nativeResult = Invoke-NativeWithProgress `
                -Scope $script:ProductE2EProgressScope `
                -Label $script:ProductE2ECurrentCaseName `
                -FileName $resolvedExe `
                -Arguments $CommandArgs
            $exitCode = $nativeResult.ExitCode
            $text = $nativeResult.Output
        } else {
            $previousCargoTargetDir = $env:CARGO_TARGET_DIR
            $setCargoTargetDir = $false
            if ([string]::IsNullOrWhiteSpace($previousCargoTargetDir)) {
                $env:CARGO_TARGET_DIR = Get-ClearraCargoTargetDir
                $setCargoTargetDir = $true
            } else {
                Assert-ClearraCanonicalCargoTargetDir $previousCargoTargetDir | Out-Null
            }
            $cargoArgs = @(
                "run", "--quiet", "--locked", "--release", "-p", "clearra-cli",
                "--features", "wasm-cpu-runtime", "--bin", "clearra", "--"
            ) + $CommandArgs
            try {
                $nativeResult = Invoke-NativeWithProgress `
                    -Scope $script:ProductE2EProgressScope `
                    -Label $script:ProductE2ECurrentCaseName `
                    -FileName "cargo" `
                    -Arguments $cargoArgs
                $exitCode = $nativeResult.ExitCode
                $text = $nativeResult.Output
            } finally {
                if ($setCargoTargetDir) {
                    Remove-Item Env:\CARGO_TARGET_DIR -ErrorAction SilentlyContinue
                } else {
                    $env:CARGO_TARGET_DIR = $previousCargoTargetDir
                }
            }
        }

        $result = [pscustomobject]@{
            Command = "clearra $($CommandArgs -join ' ')"
            ExitCode = $exitCode
            Output = $text
            ProbeReused = $false
        }
        if ($ReuseExactReadOnlyProbe.IsPresent) {
            $script:ProductE2EExactProbeExecutions += 1
            if ($result.ExitCode -eq 0) {
                $script:ProductE2EExactProbeCache[$cacheKey] = $result
            }
        }
        return $result
    } finally {
        Pop-Location
    }
}

function Invoke-ProductE2ECommandCase(
    [string]$Name,
    [string]$FixturePath,
    [string]$GoldenPath,
    [string[]]$CommandArgs,
    [int]$ExpectedExitCode = 0,
    [scriptblock]$CheckOutput,
    [scriptblock]$CheckRelatedCommands,
    [switch]$ReuseExactReadOnlyProbe
) {
    Invoke-ClearraProgressCase -Scope $script:ProductE2EProgressScope -Name $Name -Body {
        $script:ProductE2ECurrentCaseName = $Name
        $started = Get-Date
        if ($VerboseLog.IsPresent) {
            Write-ClearraProgressVerboseLine $script:ProductE2EProgressScope "[product-e2e] running | $Name"
        }
        $commandResult = Invoke-ProductE2EClearra $CommandArgs -ReuseExactReadOnlyProbe:$ReuseExactReadOnlyProbe.IsPresent
        $status = "passed"
        $errorMessage = $null
        $markerCount = 0

        try {
            if ($commandResult.ExitCode -ne $ExpectedExitCode) {
                throw "expected exit $ExpectedExitCode but got $($commandResult.ExitCode)`n$(Get-ProductE2EExcerpt $commandResult.Output)"
            }
            if ($ExpectedExitCode -eq 2) {
                Assert-ProductE2ERetiredCommandOutput $commandResult $CommandArgs[2]
            } elseif ($null -ne $CheckOutput) {
                & $CheckOutput (ConvertFrom-ProductE2EJsonOutput $commandResult.Output)
            } else {
                $markerText = ConvertTo-ProductE2EMarkerText $commandResult.Output
                $requiredMarkers = Read-ProductE2ERequiredMarkers $GoldenPath
                $markerCount = $requiredMarkers.Count
                Assert-ProductE2EMarkers $Name $markerText $requiredMarkers
                Assert-ProductE2ETypedCommandAssertions $Name $commandResult.Output
            }
            if ($null -ne $CheckRelatedCommands) {
                & $CheckRelatedCommands
            }
        } catch {
            $status = "failed"
            $errorMessage = New-ProductE2EFailureMessage `
                -CaseName $Name `
                -Reason $_.Exception.Message `
                -Command $commandResult.Command `
                -FixturePath $FixturePath `
                -GoldenPath $GoldenPath `
                -Output $commandResult.Output
            if ($VerboseLog.IsPresent) {
                Write-ClearraProgressVerboseLine $script:ProductE2EProgressScope "[product-e2e] failed  | $Name | $([math]::Round($duration.TotalSeconds, 2))s"
            }
            throw $errorMessage
        } finally {
            $duration = (Get-Date) - $started
            $ProductResults.Add([pscustomobject]@{
                name = $Name
                kind = if ($ExpectedExitCode -eq 0) { "cli-product" } else { "cli-product-error" }
                status = $status
                command = $commandResult.Command
                exit_code = $commandResult.ExitCode
                fixture = $FixturePath
                golden = $GoldenPath
                marker_count = $markerCount
                duration_ms = [int][math]::Round($duration.TotalMilliseconds)
                error = $errorMessage
            })
        }

        if ($VerboseLog.IsPresent) {
            Write-ClearraProgressVerboseLine $script:ProductE2EProgressScope "[product-e2e] passed  | $Name | markers=$markerCount | $([math]::Round($duration.TotalSeconds, 2))s"
        }
    }
}

function Invoke-ProductE2EFixtureCase(
    [string]$Name,
    [string]$FixturePath,
    [string]$GoldenPath
) {
    Invoke-ClearraProgressCase -Scope $script:ProductE2EProgressScope -Name $Name -Body {
        $script:ProductE2ECurrentCaseName = $Name
        $started = Get-Date
        if ($VerboseLog.IsPresent) {
            Write-ClearraProgressVerboseLine $script:ProductE2EProgressScope "[product-e2e] running | $Name"
        }
        $status = "passed"
        $errorMessage = $null
        $markerCount = 0
        $material = ""

        try {
            $material = Get-ProductE2EFixtureMaterial $FixturePath
            $requiredMarkers = Read-ProductE2ERequiredMarkers $GoldenPath
            $markerCount = $requiredMarkers.Count
            Assert-ProductE2EMarkers $Name $material $requiredMarkers
            Assert-ProductE2ETypedFixtureAssertions $Name $Root $FixturePath
        } catch {
            $status = "failed"
            $errorMessage = New-ProductE2EFailureMessage `
                -CaseName $Name `
                -Reason $_.Exception.Message `
                -Command "" `
                -FixturePath $FixturePath `
                -GoldenPath $GoldenPath `
                -Output $material
            if ($VerboseLog.IsPresent) {
                Write-ClearraProgressVerboseLine $script:ProductE2EProgressScope "[product-e2e] failed  | $Name | $([math]::Round(((Get-Date) - $started).TotalSeconds, 2))s"
            }
            throw $errorMessage
        } finally {
            $ProductResults.Add([pscustomobject]@{
                name = $Name
                kind = "fixture-invariant"
                status = $status
                command = $null
                exit_code = $null
                fixture = $FixturePath
                golden = $GoldenPath
                marker_count = $markerCount
                duration_ms = [int][math]::Round(((Get-Date) - $started).TotalMilliseconds)
                error = $errorMessage
            })
        }

        if ($VerboseLog.IsPresent) {
            Write-ClearraProgressVerboseLine $script:ProductE2EProgressScope "[product-e2e] passed  | $Name | markers=$markerCount | $([math]::Round(((Get-Date) - $started).TotalSeconds, 2))s"
        }
    }
}

function Read-ProductE2EProbeJson([string[]]$CommandArgs) {
    $probe = Invoke-ProductE2EClearra -CommandArgs $CommandArgs -ReuseExactReadOnlyProbe
    if ($probe.ExitCode -ne 0) {
        throw "$($probe.Command) failed with exit $($probe.ExitCode): $(Get-ProductE2EExcerpt $probe.Output)"
    }
    return ConvertFrom-ProductE2EJsonOutput $probe.Output
}

function Assert-ProductE2ERetiredCommand([string[]]$CommandArgs) {
    $probe = Invoke-ProductE2EClearra -CommandArgs $CommandArgs
    Assert-ProductE2ERetiredCommandOutput $probe $CommandArgs[2]
}

function Get-ProductE2EOpeningSearchArgs {
    return @("--format", "json", "pc", "--lines", "2", "--queue", "IIOOOIIOOO", "--no-hold")
}

function Get-ProductE2EScenario4LArgs {
    # The product's height is the exact target frame. Leave a vertical I hole
    # through four rows. The original horizontal hole is covered by the T4 case.
    return @("--format", "json", "pc", "--lines", "4", "--board-mask", "0xffbfeffbfe",
        "--height", "4", "--pieces", "1", "--queue", "I", "--hold", "empty", "--rule", "srs")
}

function Assert-ProductE2EScenarioPath(
    [string[]]$SearchArgs,
    [int]$Lines,
    [string]$BoardBefore,
    [string]$Placement
) {
    # pc path replaces the scenario replay token with replayable board steps.
    $pathArgs = @($SearchArgs[0..2]) + "path" + $SearchArgs[3..($SearchArgs.Count - 1)]
    $path = Read-ProductE2EProbeJson $pathArgs
    $witness = $path.summary.canonical_witness
    if ($path.kind -cne "pc-path-family.v2" -or
        $path.summary.witness_contract -cne "pc-path-witness.v2" -or
        $path.summary.complete -ne $true -or
        $path.summary.witness_count -ne 2 -or
        @($path.summary.witnesses).Count -ne 2 -or
        $witness.consumed_piece_count -ne 1 -or
        @($witness.steps).Count -ne 1 -or
        $witness.trace_identity -cne $witness.normalized_trace_key -or
        $witness.trace_identity -cnotmatch '^trk1:.+') {
        throw "expected a complete canonical single-I witness for $BoardBefore"
    }
    foreach ($entry in @{
        active_piece = "I"
        board_before_mask = $BoardBefore
        placement_mask = $Placement
        cleared_lines = $Lines
        board_after_line_clear_mask = "0x0000000000000000"
    }.GetEnumerator()) {
        Assert-ProductE2EJsonFieldUniqueEquals $path.summary $entry.Key $entry.Value
    }
    $serial = Read-ProductE2EProbeJson ($pathArgs + @("--workers", "1", "--backend", "cpu"))
    $parallel = Read-ProductE2EProbeJson ($pathArgs + @("--workers", "2", "--backend", "cpu"))
    foreach ($candidate in @($serial, $parallel)) {
        Assert-ProductE2EJsonFieldSame $path $candidate "problem_id"
        Assert-ProductE2EJsonFieldSame $path $candidate "complete"
        Assert-ProductE2EJsonFieldSame $path $candidate "witness_count"
        Assert-ProductE2EJsonFieldSame $witness $candidate.summary.canonical_witness "trace_identity"
    }
}

function Invoke-ProductE2EBackendEquivalenceCase(
    [string]$Name,
    [string[]]$SearchArgs,
    [string]$FixturePath,
    [string[]]$ExtraEquivalenceFields
) {
    # The consumer CLI exposes CPU only. Exercise default, explicit serial and
    # explicit parallel requests. Compare actual search payloads, not timings.
    Invoke-ProductE2ECommandCase `
        -Name $Name -FixturePath $FixturePath -CommandArgs $SearchArgs `
        -ReuseExactReadOnlyProbe -CheckOutput {
            param($reference)
            Assert-ProductE2ECpuSelectionReport $reference
            Assert-ProductE2EJsonFieldUniqueEquals $reference "count_complete" $true
            Assert-ProductE2EJsonFieldUniqueEquals $reference "probability_complete" $true
            Assert-ProductE2EJsonFieldUniqueEquals $reference "resource_truncated" $false
            $exactFields = @(
                "count_complete", "probability_complete", "resource_truncated",
                "coverage_probability", "covered_pattern_count", "solution_found",
                "normalized_unique_solution_count", "normalized_solution_set_hash"
            ) + $ExtraEquivalenceFields
            foreach ($count in @("1", "2")) {
                $candidate = Read-ProductE2EProbeJson ($SearchArgs + @(
                    "--backend", "cpu", "--no-backend-fallback", "--workers", $count))
                Assert-ProductE2ECpuSelectionReport $candidate
                Assert-ProductE2EJsonFieldUniqueEquals $candidate "workers_requested" $count
                foreach ($field in $exactFields) {
                    Assert-ProductE2EJsonFieldSame $reference $candidate $field
                }
            }
        }
}

function Invoke-ProductE2EOpening2LBackendEquivalenceCase {
    Invoke-ProductE2EBackendEquivalenceCase `
        -Name "product_cpu_default_serial_parallel_same_opening_2l" `
        -FixturePath "tests/fixtures/continuation/pc_then_next_pc_available.json" `
        -SearchArgs (Get-ProductE2EOpeningSearchArgs) `
        -ExtraEquivalenceFields @("next_pc_available", "continuation_token_available", "continuation_token_version", "continuation_token", "continue_hint")
}

function Invoke-ProductE2EScenario4LBackendEquivalenceCase {
    Invoke-ProductE2EBackendEquivalenceCase `
        -Name "product_cpu_default_serial_parallel_same_scenario_4l" `
        -SearchArgs (Get-ProductE2EScenario4LArgs) `
        -ExtraEquivalenceFields @("retained_trace_count", "trace_steps", "sample_trace_available", "trace_retention_truncated")
}

function Invoke-ProductE2EBackendCapabilityReportCase {
    Invoke-ProductE2ECommandCase `
        -Name "backend_report_present_in_json" `
        -CommandArgs (Get-ProductE2EOpeningSearchArgs) -ReuseExactReadOnlyProbe `
        -CheckOutput {
            param($json)
            Assert-ProductE2EBackendReportFieldsPresent $json
            Assert-ProductE2ECpuSelectionReport $json
            Assert-ProductE2EJsonFieldUniqueEquals $json "backend_fallback_allowed" $false
        }
}

function Invoke-ProductE2EGpuNoFallbackUnavailableCase {
    $opening = Get-ProductE2EOpeningSearchArgs
    Invoke-ProductE2ECommandCase `
        -Name "product_gpu_no_fallback_returns_error_when_unavailable" `
        -CommandArgs ($opening + @("--backend", "gpu", "--no-backend-fallback")) `
        -ExpectedExitCode 2 -CheckRelatedCommands {
            Assert-ProductE2ERetiredCommand ($opening + @("--backend", "gpu"))
            Assert-ProductE2ERetiredCommand ($opening + @("--gpu-device", "255"))
            Assert-ProductE2ERetiredCommand ($opening + @("--backend", "gpu", "--no-backend-fallback", "--gpu-device", "255"))
        }
}

function Invoke-ProductE2EGpuAllowFallbackReasonCase {
    $opening = Get-ProductE2EOpeningSearchArgs
    Invoke-ProductE2ECommandCase `
        -Name "product_gpu_and_hybrid_cannot_silently_fall_back" `
        -CommandArgs ($opening + @("--backend", "gpu", "--allow-backend-fallback")) `
        -ExpectedExitCode 2 -CheckRelatedCommands {
            Assert-ProductE2ERetiredCommand ($opening + @("--backend", "hybrid"))
            Assert-ProductE2ERetiredCommand ($opening + @("--backend", "cpu", "--allow-backend-fallback"))
            Assert-ProductE2ERetiredCommand ($opening + @("--backend", "gpu", "--allow-backend-fallback", "--gpu-device", "255"))
            foreach ($backend in @("gpu", "hybrid")) {
                Assert-ProductE2ERetiredCommand ((Get-ProductE2EScenario4LArgs) + @("--backend", $backend))
            }
        }
}

function Invoke-ProductE2EGpuBackendTrustStateCase {
    Invoke-ProductE2ECommandCase `
        -Name "product_gpu_backend_report_includes_trust_state" `
        -CommandArgs ((Get-ProductE2EOpeningSearchArgs) + @("--backend", "cpu", "--no-backend-fallback")) `
        -CheckOutput {
            param($json)
            Assert-ProductE2ECpuSelectionReport $json
            $report = Get-ProductE2EBackendReport $json
            foreach ($entry in @{
                gpu_trust_state = "not-used"
                gpu_failure_class = $null
                gpu_failure_stage = $null
                discarded_partial_gpu_result = $false
                hybrid_disabled_reason = "not_requested"
            }.GetEnumerator()) {
                Assert-ProductE2EBackendReportFieldEquals $json $entry.Key $entry.Value
            }
            Assert-ProductE2EJsonFieldUniqueEquals $report.gpu_worker "trust_state" "not-used"
            Assert-ProductE2EJsonFieldUniqueEquals $report.gpu_worker "can_source_exact_probability" $false
        }
}

function Get-FixtureCommandArgs([string]$FixturePath) {
    $fixture = Get-Content -LiteralPath (Join-Path $Root $FixturePath) -Raw | ConvertFrom-Json
    if (-not ($fixture.PSObject.Properties.Name -contains "command")) {
        throw "Fixture does not expose a command array: $FixturePath"
    }
    return @("--format", "json") + @($fixture.command | ForEach-Object { [string]$_ })
}
