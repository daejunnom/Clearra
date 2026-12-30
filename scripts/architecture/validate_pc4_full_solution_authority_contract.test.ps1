$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$repositoryRoot = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
$Root = $repositoryRoot
$Errors = [System.Collections.Generic.List[string]]::new()
$Warnings = [System.Collections.Generic.List[string]]::new()

. (Join-Path $repositoryRoot 'scripts\lib\architecture-validation-repository.ps1')
. (Join-Path $repositoryRoot 'scripts\architecture\validate_pc4_full_solution_authority_contract.ps1')

function Assert-Contract([bool]$Condition, [string]$Message) {
    if (-not $Condition) {
        throw "PC4 authority validator contract test failed: $Message"
    }
}

function Write-ContractFixture(
    [string]$FixtureRoot,
    [string]$RelativePath,
    [string]$Contents
) {
    $path = Join-Path $FixtureRoot $RelativePath
    $directory = Split-Path -Parent $path
    [void][System.IO.Directory]::CreateDirectory($directory)
    [System.IO.File]::WriteAllText($path, $Contents)
}

$temporaryRoot = Join-Path (
    [System.IO.Path]::GetTempPath()
) "clearra-pc4-authority-contract-$([guid]::NewGuid().ToString('N'))"
[void][System.IO.Directory]::CreateDirectory($temporaryRoot)

try {
    $Root = $temporaryRoot

    $scannedFixtures = [ordered]@{
        'crates/clearra-core-executor/src/pc4_authority.rs' = @'
pub const PC4_AUTHORITY: &str = "best_action";
'@
        'packages/clearra-ui/src/lib/Pc4Authority.svelte' = @'
<script>const authority = "Krylov";</script>
'@
        'apps/clearra-web/svelte.config.js' = @'
export default { pc4Authority: "policy_asset" };
'@
        'apps/clearra-web/pc4.config.json' = @'
{"pc4Authority":"value_asset"}
'@
        'scripts/release/pc4-discovery.mjs' = @'
export const authority = "v_star";
'@
        '.github/workflows/pc4-release.yml' = @'
pc4-authority: policy-action
'@
        'apps/clearra-discord-bot/Dockerfile.pc4' = @'
RUN verify-pc4-best-transition
'@
    }
    foreach ($fixture in $scannedFixtures.GetEnumerator()) {
        Write-ContractFixture $temporaryRoot $fixture.Key $fixture.Value
    }

    Write-ContractFixture $temporaryRoot `
        'crates/clearra-app/src/pc4_inline_test_only.rs' @'
pub fn graph_only_authority() {}

#[cfg(test)]
mod tests {
    const RESEARCH_ONLY: &str = "Krylov";
}
'@
    Write-ContractFixture $temporaryRoot `
        'crates/clearra-core-executor/src/backend/queue_observation_policy.rs' @'
pub struct PolicyValue;
fn best_transition() {}
'@
    Write-ContractFixture $temporaryRoot `
        'crates/clearra-cli/src/pc4_upstream_transport.rs' @'
const DATASET_REPOSITORY: &str = "muse918/tetris-4lpc-mdp-vstar-policy";
'@
    Write-ContractFixture $temporaryRoot `
        'packages/clearra-ui/test/Pc4Authority.test.mjs' 'const researchOnly = "Krylov";'
    Write-ContractFixture $temporaryRoot `
        'packages/clearra-ui/docs/pc4-authority.md' 'V* is documented but not product authority.'
    Write-ContractFixture $temporaryRoot `
        'crates/clearra-pc-next-probability/src/lib.rs' 'pub const RESEARCH_ONLY: &str = "Krylov";'
    Write-ContractFixture $temporaryRoot `
        '.github/workflows/release-cli.yml' 'tags: ["v*"]'

    $scannedPaths = @(
        Get-Pc4ProductAuthoritySourceFiles |
            ForEach-Object { Get-Pc4ProductAuthorityRelativePath $_ }
    )
    foreach ($expectedPath in $scannedFixtures.Keys) {
        Assert-Contract ($scannedPaths -contains $expectedPath) "source scan omitted $expectedPath"
    }
    foreach ($allowedPath in @(
        'packages/clearra-ui/test/Pc4Authority.test.mjs',
        'packages/clearra-ui/docs/pc4-authority.md',
        'crates/clearra-pc-next-probability/src/lib.rs'
    )) {
        Assert-Contract ($scannedPaths -notcontains $allowedPath) "source scan included allowed test, documentation, or dormant-seam path $allowedPath"
    }

    $Errors.Clear()
    Assert-Pc4ProductDecisionSourceAbsence
    $decisionErrors = $Errors -join "`n"
    foreach ($expectedPath in $scannedFixtures.Keys) {
        Assert-Contract $decisionErrors.Contains($expectedPath) "decision-source scan did not reject $expectedPath"
    }
    foreach ($allowedPath in @(
        'pc4_inline_test_only.rs',
        'queue_observation_policy.rs',
        'pc4_upstream_transport.rs',
        'Pc4Authority.test.mjs',
        'pc4-authority.md',
        'clearra-pc-next-probability/src/lib.rs',
        'release-cli.yml'
    )) {
        Assert-Contract (-not $decisionErrors.Contains($allowedPath)) "decision-source scan rejected allowed path $allowedPath"
    }

    Write-ContractFixture $temporaryRoot `
        'apps/clearra-web/static/tablebase/pc4-compact-exact-v12.bin' 'legacy-fixture'
    Write-ContractFixture $temporaryRoot `
        'crates/clearra-core-executor/src/backend/wasm_cpu/pc4_tablebase.rs' `
        'const MAGIC: &[u8; 8] = b"CLR4TB12";'
    Write-ContractFixture $temporaryRoot `
        'packages/clearra-ui/test/legacy-static-beta.test.mjs' `
        'const legacyTestFixture = "pc4-compact-exact-v12.bin";'

    Write-ContractFixture $temporaryRoot 'crates/clearra-wasm-abi/src/lib.rs' 'pub fn clearra_wasm_online_pc4_admit() {}'
    Write-ContractFixture $temporaryRoot 'apps/clearra-web/src/workers/worker.ts' 'const tablebaseRequested = true;'
    Write-ContractFixture $temporaryRoot 'crates/clearra-gui-host/src/options.rs' 'pub struct Options { tablebase_requested: bool }'
    Write-ContractFixture $temporaryRoot 'packages/clearra-ui/src/lib/solver.ts' 'const args = ["--no-tablebase"];'
    $Errors.Clear()
    Assert-RetiredTablebaseAbsence
    $migrationErrors = $Errors -join "`n"
    Assert-Contract ($migrationErrors.Contains('pc4-compact-exact-v12.bin')) `
        'the retired static asset was accepted'
    Assert-Contract ($migrationErrors.Contains('pc4_tablebase.rs')) `
        'the retired CLR4TB12 loader was accepted'
    Assert-Contract (-not $migrationErrors.Contains('legacy-static-beta.test.mjs')) `
        'a test-only legacy fixture was rejected'
    foreach ($path in @('clearra-wasm-abi/src/lib.rs', 'workers/worker.ts', 'lib/solver.ts', 'clearra-gui-host/src/options.rs')) {
        Assert-Contract ($migrationErrors.Contains($path)) "retired product reference was accepted in $path"
    }

    Write-Output 'PC4 full-solution authority validator contract tests passed.'
} finally {
    $Root = $repositoryRoot
    $resolvedTemporaryRoot = [System.IO.Path]::GetFullPath($temporaryRoot)
    $resolvedSystemTemp = [System.IO.Path]::GetFullPath(
        [System.IO.Path]::GetTempPath()
    ).TrimEnd([System.IO.Path]::DirectorySeparatorChar)
    $isBoundedTemporaryPath = $resolvedTemporaryRoot.StartsWith(
        "$resolvedSystemTemp$([System.IO.Path]::DirectorySeparatorChar)clearra-pc4-authority-contract-",
        [System.StringComparison]::OrdinalIgnoreCase
    )
    if ($isBoundedTemporaryPath -and (Test-Path -LiteralPath $resolvedTemporaryRoot)) {
        Remove-Item -LiteralPath $resolvedTemporaryRoot -Recurse -Force
    }
}
