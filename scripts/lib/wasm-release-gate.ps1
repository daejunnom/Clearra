function Invoke-WasmReleaseCommand {
    param(
        [string]$FileName,
        [string[]]$Arguments,
        [string]$Label
    )

    $timer = [System.Diagnostics.Stopwatch]::StartNew()
    $result = Invoke-AdversarialCargoProcess -CargoPath $FileName -Arguments $Arguments
    $timer.Stop()
    if ($result.ExitCode -ne 0) {
        throw "$Label failed with exit code $($result.ExitCode) after $($timer.ElapsedMilliseconds)ms`n$($result.Output -join "`n")"
    }
    Write-Output "wasm_stage=$Label status=passed duration_ms=$($timer.ElapsedMilliseconds)"
}

function Get-WasmCargoBuildJobs {
    $configured = $env:CARGO_BUILD_JOBS
    if ([string]::IsNullOrWhiteSpace($configured)) {
        return [Math]::Max(1, [Environment]::ProcessorCount)
    }
    $jobs = 0
    if (-not [int]::TryParse($configured, [ref]$jobs) -or $jobs -lt 1) {
        throw "CARGO_BUILD_JOBS must be a positive integer: $configured"
    }
    return $jobs
}

function Write-WasmCargoSchedulerEvidence([string]$Owner) {
    $cargoJobs = Get-WasmCargoBuildJobs
    Write-Output (
        "wasm_compile_scheduler=cargo owner=$Owner task_workers=1 cargo_jobs=$cargoJobs " +
        "release_codegen_units=1 release_lto=thin"
    )
}

function Assert-WasmReleaseArtifacts([string]$WasmDirectory) {
    $artifacts = @(
        (Join-Path $WasmDirectory 'clearra_wasm.js'),
        (Join-Path $WasmDirectory 'clearra_wasm_bg.wasm'),
        (Join-Path $WasmDirectory 'clearra_wasm.manifest.json')
    )
    foreach ($artifact in $artifacts) {
        if (-not (Test-Path -LiteralPath $artifact -PathType Leaf) -or
            (Get-Item -LiteralPath $artifact).Length -le 0) {
            throw "Bound WASM release artifact is missing or empty: $artifact"
        }
    }
}

function Invoke-WasmProductSourceContracts {
    param(
        [string]$Root,
        [string]$CargoPath,
        [string]$NodePath,
        [ValidateSet('All', 'Wasm', 'Host')][string]$Partition = 'All'
    )

    # Each host owns its Cargo target. Keep all selectors for the same lib
    # in one invocation, with the same serial harness and fail-closed probes.
    if ($Partition -ne 'Host') {
        Invoke-WasmReleaseCommand $NodePath @(
            '--test',
            (Join-Path $Root 'scripts/tools/wasm-product-terminal-contract.test.mjs')
        ) 'clearra-wasm product terminal contract'
        Invoke-WasmReleaseCommand $CargoPath @(
            'check', '--locked',
            '-p', 'clearra-wasm',
            '--lib', '--tests'
        ) 'clearra-wasm WASM source contract compilation'
        # Cargo stops after a failing integration-test executable. Keep independent
        # host and cross-surface input contracts observable when one process aborts;
        # the shared runner preserves failure and Cargo reuses the native build.
        # These long-supply cases validate lowering and compiler bounds without
        # enumerating the empty 24-line search space.
        Invoke-WasmReleaseCommand $NodePath @(
            (Join-Path $Root 'scripts/ci/run-independent-checks.mjs'), '--',
            $CargoPath, 'test', '--locked', '-p', 'clearra-wasm',
            '--test', 'terminal_supply_public_contract',
            '--', '--test-threads=1', '--nocapture',
            ':::',
            $CargoPath, 'test', '--locked', '-p', 'clearra-wasm',
            '--test', 'wasm_host_contract',
            '--', '--test-threads=1',
            ':::',
            $CargoPath, 'test', '--locked', '-p', 'clearra-wasm', '--lib', '--',
            '--test-threads=1', 'typed_pc_tiling_', 'typed_pc_chance_', 'build_100_',
            'setup_preparation_preserves_fixed_and_all_cpu_budgets_before_graph_work',
            'original_p7p7_extended_build_prepares_distributed_without_running_search',
            'extended_build_b2b_option_combinations_match_bounded_compact_reference'
        ) 'clearra-wasm WASM host contract execution'
        Invoke-NoProductDebtWasmProbe $CargoPath
    }
    if ($Partition -ne 'Wasm') {
        Invoke-WasmReleaseCommand $CargoPath @(
            'check', '--locked', '-p', 'clearra-cli-command', '--lib', '--tests'
        ) 'clearra-cli source contract compilation'
        Invoke-WasmReleaseCommand $NodePath @(
            (Join-Path $Root 'scripts/ci/run-independent-checks.mjs'), '--',
            $CargoPath, 'test', '--locked', '-p', 'clearra-cli-command',
            '--test', 'extended_pc_surfaces',
            '--', '--test-threads=1',
            ':::',
            $CargoPath, 'test', '--locked', '-p', 'clearra-validation',
            '--lib', 'pc_query_validator::tests',
            '--', '--test-threads=1',
            ':::',
            $CargoPath, 'test', '--locked', '-p', 'clearra-app',
            '--features', 'bitmap-render,parallel',
            '--test', 'extended_pc_tiling', 'tiling_option_combinations',
            '--', '--test-threads=1',
            ':::',
            # Keep the native source-owner regressions in the required gate. Both
            # use small residual fields and reuse the preceding app feature build.
            $CargoPath, 'test', '--locked', '-p', 'clearra-app',
            '--features', 'bitmap-render,parallel',
            '--test', 'extended_pc_tiling', '--test', 'native_continue_worker_ownership',
            'native_product_parallel_',
            '--', '--test-threads=1'
        ) 'clearra native host contract execution'
        Invoke-NoProductDebtMaxScoreProbe $CargoPath
    }
}

function Invoke-WasmProductArtifactBuild {
    param(
        [string]$Root,
        [string]$NodePath,
        [string]$Destination
    )

    Invoke-WasmReleaseCommand $NodePath @(
        (Join-Path $Root 'scripts/tools/build-clearra-wasm.mjs'),
        '--destination', $Destination
    ) 'clearra-wasm product artifact build'
    Assert-WasmReleaseArtifacts $Destination
}

function Invoke-WasmBuildContractsGate {
    param(
        [string]$Root,
        [string]$CargoPath,
        [string]$CargoTargetDir,
        [ValidateSet('All', 'Wasm', 'Host')][string]$Partition = 'All'
    )

    $nodeCommand = Get-Command 'node' -ErrorAction SilentlyContinue
    if ($null -eq $nodeCommand) {
        throw 'WASM source contracts require node on PATH'
    }
    New-Item -ItemType Directory -Force -Path $CargoTargetDir | Out-Null
    $previousCargoTargetDir = $env:CARGO_TARGET_DIR
    try {
        $env:CARGO_TARGET_DIR = Assert-ClearraCanonicalCargoTargetDir $CargoTargetDir
        Write-WasmCargoSchedulerEvidence 'source-contracts'
        Invoke-WasmProductSourceContracts `
            -Root $Root `
            -CargoPath $CargoPath `
            -NodePath $nodeCommand.Source `
            -Partition $Partition
        Write-Output "wasm_build_contracts=passed artifact_built=false partition=$Partition"
    }
    finally {
        if ([string]::IsNullOrWhiteSpace($previousCargoTargetDir)) {
            Remove-Item Env:\CARGO_TARGET_DIR -ErrorAction SilentlyContinue
        } else {
            $env:CARGO_TARGET_DIR = $previousCargoTargetDir
        }
    }
}

function Invoke-WasmBuildProducerGate {
    param(
        [string]$Root,
        [string]$CargoPath,
        [string]$CargoTargetDir
    )

    $outputDirectory = $env:CLEARRA_ACCEPTED_WASM_OUTPUT_DIR
    if ([string]::IsNullOrWhiteSpace($outputDirectory)) {
        throw 'WASM producer requires CLEARRA_ACCEPTED_WASM_OUTPUT_DIR'
    }
    foreach ($entry in @(
            @{ Name = 'CLEARRA_SOURCE_COMMIT'; Value = $env:CLEARRA_SOURCE_COMMIT },
            @{ Name = 'CLEARRA_ACCEPTED_RUN_ID'; Value = $env:CLEARRA_ACCEPTED_RUN_ID },
            @{ Name = 'CLEARRA_ACCEPTED_RUN_ATTEMPT'; Value = $env:CLEARRA_ACCEPTED_RUN_ATTEMPT }
        )) {
        if ([string]::IsNullOrWhiteSpace($entry.Value)) {
            throw "WASM producer requires $($entry.Name)"
        }
    }

    $nodeCommand = Get-Command 'node' -ErrorAction SilentlyContinue
    if ($null -eq $nodeCommand) {
        throw 'WASM producer requires node on PATH'
    }
    New-Item -ItemType Directory -Force -Path $CargoTargetDir | Out-Null
    $outputDirectory = [System.IO.Path]::GetFullPath($outputDirectory)
    New-Item -ItemType Directory -Force -Path $outputDirectory | Out-Null
    if (@(Get-ChildItem -LiteralPath $outputDirectory -Force).Count -ne 0) {
        throw "WASM producer output must start empty: $outputDirectory"
    }

    $previousCargoTargetDir = $env:CARGO_TARGET_DIR
    try {
        $env:CARGO_TARGET_DIR = Assert-ClearraCanonicalCargoTargetDir $CargoTargetDir
        Write-WasmCargoSchedulerEvidence 'accepted-artifact-producer'
        Invoke-WasmProductArtifactBuild `
            -Root $Root `
            -NodePath $nodeCommand.Source `
            -Destination $outputDirectory
        Invoke-WasmReleaseCommand $nodeCommand.Source @(
            (Join-Path $Root 'scripts/release/accepted-wasm-build.mjs'),
            '--seal', $outputDirectory,
            '--source-commit', $env:CLEARRA_SOURCE_COMMIT,
            '--run-id', $env:CLEARRA_ACCEPTED_RUN_ID,
            '--run-attempt', $env:CLEARRA_ACCEPTED_RUN_ATTEMPT
        ) 'clearra-wasm accepted producer seal'
        Invoke-WasmReleaseCommand $nodeCommand.Source @(
            (Join-Path $Root 'scripts/release/accepted-wasm-build.mjs'),
            '--verify', $outputDirectory,
            '--expected-source-commit', $env:CLEARRA_SOURCE_COMMIT,
            '--expected-run-id', $env:CLEARRA_ACCEPTED_RUN_ID,
            '--expected-run-attempt', $env:CLEARRA_ACCEPTED_RUN_ATTEMPT
        ) 'clearra-wasm accepted producer verification'
        Write-Output 'wasm_build_producer=passed build_count=1 artifact=sealed source_bound=true run_bound=true'
    }
    finally {
        if ([string]::IsNullOrWhiteSpace($previousCargoTargetDir)) {
            Remove-Item Env:\CARGO_TARGET_DIR -ErrorAction SilentlyContinue
        } else {
            $env:CARGO_TARGET_DIR = $previousCargoTargetDir
        }
    }
}

function Import-AcceptedWasmBuild {
    param(
        [string]$Root,
        [string]$NodePath,
        [string]$SourceDirectory,
        [string]$DestinationDirectory
    )

    foreach ($entry in @(
            @{ Name = 'CLEARRA_SOURCE_COMMIT'; Value = $env:CLEARRA_SOURCE_COMMIT },
            @{ Name = 'CLEARRA_ACCEPTED_RUN_ID'; Value = $env:CLEARRA_ACCEPTED_RUN_ID },
            @{ Name = 'CLEARRA_ACCEPTED_RUN_ATTEMPT'; Value = $env:CLEARRA_ACCEPTED_RUN_ATTEMPT }
        )) {
        if ([string]::IsNullOrWhiteSpace($entry.Value)) {
            throw "Accepted WASM consumer requires $($entry.Name)"
        }
    }
    $source = [System.IO.Path]::GetFullPath($SourceDirectory)
    Invoke-WasmReleaseCommand $NodePath @(
        (Join-Path $Root 'scripts/release/accepted-wasm-build.mjs'),
        '--verify', $source,
        '--expected-source-commit', $env:CLEARRA_SOURCE_COMMIT,
        '--expected-run-id', $env:CLEARRA_ACCEPTED_RUN_ID,
        '--expected-run-attempt', $env:CLEARRA_ACCEPTED_RUN_ATTEMPT
    ) 'clearra-wasm accepted producer input'

    Get-ChildItem -LiteralPath $source -File | ForEach-Object {
        Copy-Item -LiteralPath $_.FullName -Destination $DestinationDirectory -Force
    }
    Invoke-WasmReleaseCommand $NodePath @(
        (Join-Path $Root 'scripts/release/accepted-wasm-build.mjs'),
        '--verify', $DestinationDirectory,
        '--expected-source-commit', $env:CLEARRA_SOURCE_COMMIT,
        '--expected-run-id', $env:CLEARRA_ACCEPTED_RUN_ID,
        '--expected-run-attempt', $env:CLEARRA_ACCEPTED_RUN_ATTEMPT
    ) 'clearra-wasm accepted staged input'
}

function Invoke-WasmBuildTestGate {
    param(
        [string]$Root,
        [string]$CargoPath,
        [string]$CargoTargetDir,
        [switch]$CandidateWebOnly
    )

    $previousCargoTargetDir = $env:CARGO_TARGET_DIR
    $previousWebPublicDir = $env:CLEARRA_WEB_PUBLIC_DIR
    $previousBrowserTools = $env:CLEARRA_BROWSER_TOOLS_ROOT
    $webPublicDir = Join-Path $CargoTargetDir 'clearra-web-public'
    New-Item -ItemType Directory -Force -Path $CargoTargetDir | Out-Null
    try {
        $env:CARGO_TARGET_DIR = Assert-ClearraCanonicalCargoTargetDir $CargoTargetDir
        $nodeCommand = Get-Command 'node' -ErrorAction SilentlyContinue
        if ($null -eq $nodeCommand) {
            throw 'WASM release requires node on PATH'
        }
        $pnpmName = if ($env:OS -eq 'Windows_NT') { 'pnpm.cmd' } else { 'pnpm' }
        $pnpmCommand = Get-Command $pnpmName -ErrorAction SilentlyContinue
        if ($null -eq $pnpmCommand) {
            throw 'WASM release requires pnpm on PATH'
        }
        # This source-level parity suite owns preparation of its CTK3 package.
        # Check it before the expensive WASM build, including on a clean runner.
        Invoke-WasmReleaseCommand $pnpmCommand.Source @(
            '--filter', '@clearra/ui', 'run', 'test'
        ) 'clearra-ui runtime contracts'
        # Worker contracts are source-only; fail here before compiling WASM.
        Invoke-WasmReleaseCommand $pnpmCommand.Source @(
            '--filter', '@clearra/web', 'run', 'test'
        ) 'clearra-web worker contracts'
        # Real control hit-testing needs no WASM. Fail before compiling the solver
        # if a custom checkbox cannot receive pointer, touch or keyboard input.
        $browserTools = Join-Path $CargoTargetDir 'surface-browser-tools'
        $npmName = if ($env:OS -eq 'Windows_NT') { 'npm.cmd' } else { 'npm' }
        $npmCommand = Get-Command $npmName -ErrorAction Stop
        # Invoke Playwright's JS entrypoint directly. npm's POSIX .bin links
        # would otherwise make the managed Cargo slot unsealable.
        Invoke-WasmReleaseCommand $npmCommand.Source @(
            'install', '--prefix', $browserTools, '--ignore-scripts',
            '--no-audit', '--no-fund', '--no-bin-links', 'playwright@1.56.1'
        ) 'clearra-browser pinned tooling'
        $browserInstallArgs = @((Join-Path $browserTools 'node_modules/playwright/cli.js'), 'install')
        if (Test-StartTestsWindows) {
            $browserInstallArgs += 'chromium'
        } else {
            $browserInstallArgs += @('--with-deps', 'chromium')
        }
        Invoke-WasmReleaseCommand $nodeCommand.Source $browserInstallArgs 'clearra-browser Chromium preparation'
        $env:CLEARRA_BROWSER_TOOLS_ROOT = $browserTools
        Invoke-WasmReleaseCommand $nodeCommand.Source @(
            (Join-Path $Root 'scripts/tools/workspace-controls-browser-acceptance.mjs')
        ) 'clearra-browser native control acceptance'
        Invoke-WasmReleaseCommand $nodeCommand.Source @(
            (Join-Path $Root 'scripts/tools/recovery-editor-browser-acceptance.mjs')
        ) 'clearra-browser recovery editor acceptance'
        Invoke-WasmReleaseCommand $nodeCommand.Source @(
            (Join-Path $Root 'scripts/tools/recovery-workspace-browser-acceptance.mjs')
        ) 'clearra-browser recovery request owner acceptance'
        Invoke-WasmReleaseCommand $nodeCommand.Source @(
            (Join-Path $Root 'scripts/tools/recovery-result-browser-acceptance.mjs')
        ) 'clearra-browser paired recovery result acceptance'
        Invoke-WasmReleaseCommand $nodeCommand.Source @(
            (Join-Path $Root 'scripts/tools/solution-toolbar-browser-acceptance.mjs')
        ) 'clearra-browser solution toolbar acceptance'
        if (Test-Path -LiteralPath $webPublicDir) {
            Remove-Item -LiteralPath $webPublicDir -Recurse -Force
        }
        New-Item -ItemType Directory -Force -Path $webPublicDir | Out-Null
        $repositoryStatic = Join-Path $Root 'apps/clearra-web/static'
        if (Test-Path -LiteralPath $repositoryStatic) {
            Get-ChildItem -LiteralPath $repositoryStatic | ForEach-Object {
                Copy-Item -LiteralPath $_.FullName -Destination $webPublicDir -Recurse -Force
            }
        }
        $stagedWasm = Join-Path $webPublicDir 'wasm'
        New-Item -ItemType Directory -Force -Path $stagedWasm | Out-Null
        Get-ChildItem -LiteralPath $stagedWasm -File -ErrorAction SilentlyContinue |
            Remove-Item -Force
        $acceptedWasmDirectory = $env:CLEARRA_ACCEPTED_WASM_DIR
        $acceptedProducer = -not [string]::IsNullOrWhiteSpace($acceptedWasmDirectory)
        if ($acceptedProducer) {
            Import-AcceptedWasmBuild `
                -Root $Root `
                -NodePath $nodeCommand.Source `
                -SourceDirectory $acceptedWasmDirectory `
                -DestinationDirectory $stagedWasm
        } else {
            Write-WasmCargoSchedulerEvidence 'inline-product-verification'
            # The non-publishing matrix has two mandatory sibling jobs.
            # Standalone WasmBuildTest and local ReleaseAcceptance keep both.
            if (-not $CandidateWebOnly) {
                Invoke-WasmProductSourceContracts -Root $Root -CargoPath $CargoPath -NodePath $nodeCommand.Source
            }
            Invoke-WasmProductArtifactBuild `
                -Root $Root `
                -NodePath $nodeCommand.Source `
                -Destination $stagedWasm
        }
        $wasmBindings = Join-Path $stagedWasm 'clearra_wasm.js'
        $boundWasm = Join-Path $stagedWasm 'clearra_wasm_bg.wasm'
        $wasmManifest = Join-Path $stagedWasm 'clearra_wasm.manifest.json'
        Assert-WasmReleaseArtifacts $stagedWasm
        $expectedSourceCommit = if ([string]::IsNullOrWhiteSpace($env:CLEARRA_SOURCE_COMMIT)) {
            'unverified-local-build'
        } else {
            $env:CLEARRA_SOURCE_COMMIT
        }
        Invoke-WasmReleaseCommand $nodeCommand.Source @(
            (Join-Path $Root 'scripts/tools/wasm-pc-environment-probe.mjs'),
            $wasmBindings,
            'clearra pc --board-mask 0x000000e0f87e3f87 --height 4 --lines 4 --pieces 4 --hold I --patterns P4 --count unique --max-patterns 840 --backend cpu',
            '8192',
            'summary',
            '--manifest',
            $wasmManifest,
            '--expected-source-commit',
            $expectedSourceCommit
        ) 'clearra-wasm exact worker probe'
        $env:CLEARRA_WEB_PUBLIC_DIR = $webPublicDir

        # The direct Vite path must carry the same signed accelerator mirrors as
        # the ordinary frontend build. Keep the accepted WASM generation intact.
        Invoke-WasmReleaseCommand $nodeCommand.Source @(
            (Join-Path $Root 'scripts/tools/stage-clearra-pages-accelerators.mjs'),
            '--public-dir', $webPublicDir
        ) 'clearra-web qualified accelerator mirrors'

        # Source-only worker tests intentionally do not prepare SvelteKit. This
        # product leaf owns the sync and IDE type forwarder before Vite loads
        # tsconfig.json. Reuse the exact staged WASM; do not compile it again.
        Invoke-WasmReleaseCommand $pnpmCommand.Source @(
            '--filter', '@clearra/web', 'run', 'sync'
        ) 'clearra-web managed Svelte preparation'
        Invoke-WasmReleaseCommand $pnpmCommand.Source @(
            '--filter', '@clearra/web', 'exec', 'vite', 'build', '--configLoader', 'runner'
        ) 'clearra-web frontend build'
        Invoke-WasmReleaseCommand $nodeCommand.Source @(
            (Join-Path $Root 'apps/clearra-web/scripts/prepare-pages-fallback.mjs')
        ) 'clearra-web Pages fallback'
        # Keep the full compiled Svelte + WASM acceptance after the cheap control probe.
        Invoke-WasmReleaseCommand $nodeCommand.Source @(
            (Join-Path $Root 'scripts/tools/surface-browser-acceptance.mjs'),
            (Join-Path $Root 'apps/clearra-web/build')
        ) 'clearra-browser operational acceptance'
        $buildSource = if ($acceptedProducer) { 'accepted-producer' } else { 'inline' }
        Write-Output "wasm_build_test=passed host_tests=executed runtime_tests=executed wasm32=compiled bindgen_runtime=staged frontend=built build_source=$buildSource"
    }
    finally {
        if ([string]::IsNullOrWhiteSpace($previousBrowserTools)) {
            Remove-Item Env:\CLEARRA_BROWSER_TOOLS_ROOT -ErrorAction SilentlyContinue
        } else {
            $env:CLEARRA_BROWSER_TOOLS_ROOT = $previousBrowserTools
        }
        if ([string]::IsNullOrWhiteSpace($previousCargoTargetDir)) {
            Remove-Item Env:\CARGO_TARGET_DIR -ErrorAction SilentlyContinue
        } else {
            $env:CARGO_TARGET_DIR = $previousCargoTargetDir
        }
        if ([string]::IsNullOrWhiteSpace($previousWebPublicDir)) {
            Remove-Item Env:\CLEARRA_WEB_PUBLIC_DIR -ErrorAction SilentlyContinue
        } else {
            $env:CLEARRA_WEB_PUBLIC_DIR = $previousWebPublicDir
        }
    }
}
