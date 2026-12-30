param(
    [switch]$UseBuiltBinary,
    [string]$ExePath = "",
    [string]$ReportPath = "",
    [int]$OutputExcerptLines = 60,
    [switch]$StaticFixtureOnly,
    [string]$ExecutionSurface = "",
    [switch]$VerboseLog
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$Root = Resolve-Path -LiteralPath (Join-Path $PSScriptRoot "..")
$ProductResults = New-Object System.Collections.Generic.List[object]
if (-not $PSBoundParameters.ContainsKey("ReportPath")) {
    $ReportPath = ""
}
. (Join-Path $PSScriptRoot "lib/progress.ps1")
. (Join-Path $PSScriptRoot "lib/clearra-path-helpers.ps1")
. (Join-Path $PSScriptRoot "lib/clearra-execution-surface.ps1")
if (-not $StaticFixtureOnly.IsPresent) {
    Assert-ClearraTrustedExecutionSurface $ExecutionSurface "process ProductE2E"
}
. (Join-Path $PSScriptRoot "lib/product-e2e-build.ps1")
. (Join-Path $PSScriptRoot "lib/product-e2e-typed-assertions.ps1")
. (Join-Path $PSScriptRoot "lib/product-e2e-assertions.ps1")
. (Join-Path $PSScriptRoot "lib/product-e2e-t4-golden-cases.ps1")
. (Join-Path $PSScriptRoot "lib/product-e2e-run.ps1")
. (Join-Path $PSScriptRoot "lib/product-e2e-report.ps1")

if (-not [string]::IsNullOrWhiteSpace($ReportPath)) {
    $ReportPath = Resolve-ClearraReportPath $ReportPath $Root
}

if ($OutputExcerptLines -lt 1) {
    throw "-OutputExcerptLines must be at least 1."
}

$script:ProductE2ECurrentCaseName = ""
$script:ProductE2EExactProbeCache =
    [System.Collections.Generic.Dictionary[string, object]]::new([System.StringComparer]::Ordinal)
$script:ProductE2EExactProbeExecutions = 0
$script:ProductE2EExactProbeReuses = 0
$productE2ETotal = if ($StaticFixtureOnly.IsPresent) { 2 } else { 16 }
$script:ProductE2EProgressScope = New-ClearraProgressScope `
    -Name "product-e2e" `
    -Total $productE2ETotal `
    -Workers 1 `
    -VerboseLog:$VerboseLog.IsPresent

try {
    if (-not $StaticFixtureOnly.IsPresent) {
        Invoke-ProductE2ECommandCase `
            -Name "opening 2L product pipeline" `
            -FixturePath "tests/fixtures/pc/opening_2l_empty.json" `
            -GoldenPath "tests/golden/product/pc_2l_fixed_queue.json" `
            -CommandArgs ((Get-FixtureCommandArgs "tests/fixtures/pc/opening_2l_empty.json") -cne "--fixed") `
            -CheckRelatedCommands {
                Assert-ProductE2ERetiredCommand (Get-FixtureCommandArgs "tests/fixtures/pc/opening_2l_empty.json")
            }

        Invoke-ProductE2ECommandCase `
            -Name "scenario 4L simple product pipeline" `
            -CommandArgs (Get-ProductE2EScenario4LArgs) `
            -CheckOutput {
                param($json)
                Assert-ProductE2EPcResult $json "pc-scenario" 1 1
                Assert-ProductE2EJsonFieldUniqueEquals $json "normalized_solution_set_hash" "cts1:116476fb5674e5df"
                Assert-ProductE2EKickProfile $json "srs" "srs-90" 56
                Assert-ProductE2EScenarioPath $CommandArgs 4 "0x000000ffbfeffbfe" "0x0000000040100401"
            } -CheckRelatedCommands {
                Assert-ProductE2ERetiredCommand @("--format", "json", "pc-scenario", "--fixture", "tests/fixtures/pc/scenario_simple_4l.json", "--verify-expected")
            }

        Invoke-ProductE2ET4GoldenCases

        # Same target and queue. A 90-degree-only SRS search cannot place the T,
        # while SRS+ can complete both locks with its 180-degree transitions.
        $turnArgs = @("--format", "json", "pc", "--lines", "3", "--height", "3",
            "--board-mask", "0x3f3f83fd", "--pieces", "2", "--queue", "TZ", "--no-hold")
        Invoke-ProductE2ECommandCase `
            -Name "SRS and SRS+ distinguish a 180-dependent PC" `
            -CommandArgs ($turnArgs + @("--rule", "srs")) `
            -CheckOutput {
                param($json)
                Assert-ProductE2EPcResult $json "pc-scenario" 0 0 -Covered 0
                Assert-ProductE2EKickProfile $json "srs" "srs-90" 56
                $plus = Read-ProductE2EProbeJson ($turnArgs + @("--rule", "srs-plus"))
                Assert-ProductE2EPcResult $plus "pc-scenario" 1 2
                Assert-ProductE2EKickProfile $plus "srs-plus" "srs-plus-180" 80
            } -CheckRelatedCommands {
                Assert-ProductE2ERetiredCommand @("--format", "json", "pc-scenario", "--fixture", "tests/fixtures/pc/requires_180_unsupported.json", "--verify-expected")
            }

        Invoke-ProductE2ECommandCase `
            -Name "post-PC continuation token contract" `
            -FixturePath "tests/fixtures/continuation/pc_then_next_pc_available.json" `
            -GoldenPath "tests/golden/continuation/next_pc_available.json" `
            -CommandArgs ((Get-FixtureCommandArgs "tests/fixtures/continuation/pc_then_next_pc_available.json") -cne "--fixed")

        Invoke-ProductE2EOpening2LBackendEquivalenceCase

        Invoke-ProductE2EBackendCapabilityReportCase

        Invoke-ProductE2EScenario4LBackendEquivalenceCase

        Invoke-ProductE2EGpuNoFallbackUnavailableCase

        Invoke-ProductE2EGpuAllowFallbackReasonCase

        Invoke-ProductE2EGpuBackendTrustStateCase
    }

    Invoke-ProductE2EFixtureCase `
        -Name "coverage overlap uses PatternBitSet union" `
        -FixturePath "tests/fixtures/coverage/overlap_two_variants_one_pattern.json" `
        -GoldenPath "tests/golden/coverage/overlap_union_probability.json"

    Invoke-ProductE2EFixtureCase `
        -Name "setup family probability uses PatternBitSet union" `
        -FixturePath "tests/fixtures/setup/simple_family_union.json" `
        -GoldenPath "tests/golden/setup/simple_family_probability.json"
} finally {
    Write-ProductE2EReport
}

Complete-ClearraProgressLine $script:ProductE2EProgressScope
[Console]::Out.WriteLine("[product-e2e] all product cases passed | cases=$($ProductResults.Count)")
if ($StaticFixtureOnly.IsPresent) {
    [Console]::Out.WriteLine("[product-e2e] fixture evidence | product_e2e_route=static-fixture-contract | process-launch=False | execution_complete=false")
} else {
    [Console]::Out.WriteLine("[product-e2e] gate summary | product_e2e_route=process | process-launch=True")
    [Console]::Out.WriteLine(
        "[product-e2e] exact read-only probes | executions=$script:ProductE2EExactProbeExecutions | reuses=$script:ProductE2EExactProbeReuses"
    )
}
