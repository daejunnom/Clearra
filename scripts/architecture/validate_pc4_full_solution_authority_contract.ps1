# This file is dot-sourced by scripts/lib/architecture-validation.ps1.

function Assert-Pc4ProductDependencyClosure(
    $WorkspaceDependencyGraph,
    [string]$RootCrate
) {
    if (-not $WorkspaceDependencyGraph.ContainsKey($RootCrate)) {
        Add-ArchitectureError "PC4 full-solution authority is missing product crate '$RootCrate'"
        return
    }

    $forbidden = @('clearra-pc-next-probability', 'clearra-pc4-tablebase')
    $visited = [System.Collections.Generic.HashSet[string]]::new(
        [System.StringComparer]::Ordinal
    )
    $pending = [System.Collections.Generic.Queue[object]]::new()
    $pending.Enqueue([pscustomobject]@{
        Crate = $RootCrate
        Path = @($RootCrate)
    })

    while ($pending.Count -gt 0) {
        $current = $pending.Dequeue()
        if (-not $visited.Add($current.Crate)) { continue }
        foreach ($dependency in $WorkspaceDependencyGraph[$current.Crate].Dependencies) {
            $path = @($current.Path) + @($dependency)
            if ($dependency -in $forbidden) {
                Add-ArchitectureError "PC4 product dependency closure reaches a retired dependency: $($path -join ' -> ')"
                continue
            }
            if ($WorkspaceDependencyGraph.ContainsKey($dependency)) {
                $pending.Enqueue([pscustomobject]@{
                    Crate = $dependency
                    Path = $path
                })
            }
        }
    }
}

function Test-Pc4ProductSourceExcluded([System.IO.FileInfo]$File) {
    return $File.FullName -match '[\\/](node_modules|dist|dist-server|build|coverage|target|fixtures|tests?|__tests__|test_support|snapshots|docs?|documentation)[\\/]' -or
        $File.Name -match '(?i)(^test[._-]|[._-](?:test|tests|spec)\.)' -or
        $File.Name -match '(?i)(?:^|[-_.])lock(?:\.|$)' -or
        $File.FullName -match '[\\/](?:credentials?|secrets?)[\\/]' -or
        $File.Name -match '(?i)(?:service[-_]?account|credentials?|secrets?|api[-_]?keys?|id_(?:rsa|dsa|ecdsa|ed25519)).*'
}

function Get-Pc4ProductAuthoritySourceFiles() {
    $roots = @(
        'crates/clearra-core-executor',
        'crates/clearra-app',
        'crates/clearra-host-contract',
        'crates/clearra-ui-schema',
        'crates/clearra-gui-host',
        'crates/clearra-cli-command',
        'crates/clearra-pc-graph',
        'crates/clearra-problem',
        'crates/clearra-wasm',
        'crates/clearra-wasm-abi',
        'crates/clearra-cli',
        'apps/clearra-web',
        'apps/clearra-desktop',
        'apps/clearra-discord-bot',
        'packages/clearra-ui',
        'scripts/release',
        'scripts/pc4-discovery',
        'scripts/discovery',
        'tools/pc4-discovery',
        'tools/discovery',
        'config',
        'configs',
        '.github/workflows',
        '.github/actions'
    )
    $extensions = [System.Collections.Generic.HashSet[string]]::new(
        [System.StringComparer]::OrdinalIgnoreCase
    )
    foreach ($extension in @(
        '.rs', '.ts', '.tsx', '.mts', '.cts', '.js', '.mjs', '.cjs', '.svelte',
        '.json', '.toml', '.yaml', '.yml', '.ps1', '.sh', '.py', '.config', '.conf'
    )) {
        [void]$extensions.Add($extension)
    }

    foreach ($relativeRoot in $roots) {
        $absoluteRoot = Join-Path $Root $relativeRoot
        if (-not (Test-Path -LiteralPath $absoluteRoot)) { continue }
        foreach ($file in Get-ChildItem -LiteralPath $absoluteRoot -Recurse -File) {
            $isSourceOrConfiguration = $extensions.Contains($file.Extension) -or
                $file.Name -match '^(?i)(?:Dockerfile|Containerfile)(?:\..+)?$'
            if ($isSourceOrConfiguration -and
                -not (Test-Pc4ProductSourceExcluded $file)) {
                $file
            }
        }
    }
}

function Get-Pc4ProductAuthorityProductionText([System.IO.FileInfo]$File) {
    $contents = Get-Content -LiteralPath $File.FullName -Raw
    if ($File.Extension.Equals('.rs', [System.StringComparison]::OrdinalIgnoreCase)) {
        return Get-RustProductionContents $contents
    }
    return $contents
}

function Get-Pc4ProductAuthorityRelativePath([System.IO.FileInfo]$File) {
    $rootValue = if ($Root -is [System.Management.Automation.PathInfo]) {
        $Root.Path
    } else {
        [string]$Root
    }
    $rootPath = [System.IO.Path]::GetFullPath($rootValue).TrimEnd(
        [System.IO.Path]::DirectorySeparatorChar,
        [System.IO.Path]::AltDirectorySeparatorChar
    )
    $fullPath = [System.IO.Path]::GetFullPath($File.FullName)
    if (-not $fullPath.StartsWith(
        "$rootPath$([System.IO.Path]::DirectorySeparatorChar)",
        [System.StringComparison]::OrdinalIgnoreCase
    )) {
        throw "PC4 authority source escaped the workspace: $fullPath"
    }
    return $fullPath.Substring($rootPath.Length + 1).Replace('\', '/')
}

function Test-Pc4DecisionAuthorityContext(
    [System.IO.FileInfo]$File,
    [string]$Contents
) {
    $relative = Get-Pc4ProductAuthorityRelativePath $File
    return $relative -match '(?i)(?:pc[_-]?4|tablebase|full[-_]?solution)' -or
        $Contents -match '(?i)(?:pc[_-]?4|tablebase|full[-_]?solution)'
}

function Assert-Pc4ProductDecisionSourceAbsence() {
    $globallyForbiddenPatterns = @(
        '(?i)\bclearra[_-]pc[_-]next[_-]probability\b',
        '(?i)\bpc[_-]?next[_-]?probability(?:port|provider|adapter|result)?\b',
        '(?i)\bpc[_-]?survival(?:model)?(?:port|provider|adapter)?\b',
        '(?i)\bpc[_-]?krylov\b',
        '(?i)\bkrylov\b',
        '(?i)\bv[_-]?star\b',
        '(?-i:\bV\*)',
        '(?i)\bpolicy[_-]?advisor\b',
        '(?i)\bpolicy\.bin\b',
        '(?i)\bvalue\.bin\b'
    )
    $pc4DecisionPatterns = @(
        '(?i)\bpolicy[_-]?value\b',
        '(?i)\bpolicy(?:[_-]?(?:action|array|asset))\b',
        '(?i)\bvalue(?:[_-]?(?:array|asset))\b',
        '(?i)\b(?:optimal|best|recommended)[_-]?(?:action|edge|transition)\b',
        '(?i)\b(?:single|one)[_-]?best\b'
    )

    foreach ($file in Get-Pc4ProductAuthoritySourceFiles) {
        $contents = Get-Pc4ProductAuthorityProductionText $file
        # The upstream repository's proper name contains "vstar", but that
        # immutable transport locator is not a decision source. Remove only
        # that exact public repository identity before rejecting every other
        # V*/Krylov/policy/value occurrence in product authority sources.
        $decisionSourceContents = $contents.Replace(
            'muse918/tetris-4lpc-mdp-vstar-policy',
            'muse918/pc4-qualified-graph-dataset'
        )
        $patterns = @($globallyForbiddenPatterns)
        if (Test-Pc4DecisionAuthorityContext -File $file -Contents $decisionSourceContents) {
            $patterns += $pc4DecisionPatterns
        }
        foreach ($pattern in $patterns) {
            if ($decisionSourceContents -match $pattern) {
                $relative = Get-Pc4ProductAuthorityRelativePath $file
                Add-ArchitectureError "$relative contains forbidden PC4 decision-source semantics '$($Matches[0])'"
            }
        }
    }
}

function Assert-RetiredTablebaseAbsence() {
    $legacyAsset = 'apps/clearra-web/static/tablebase/pc4-compact-exact-v12.bin'
    if (Test-Path -LiteralPath (Join-Path $Root $legacyAsset)) {
        Add-ArchitectureError "Retired tablebase asset '$legacyAsset' is present"
    }

    $legacyPatterns = @(
        '(?i)\bCLR4TB12\b',
        '(?i)\bpc4-compact-exact-v12(?:\.bin)?\b',
        '(?i)\bPC4_COMPACT_TABLEBASE\b',
        '(?i)\b(?:compile|install|release)_pc4_compact_tablebase\b',
        '(?i)\bPc4CompactTablebase(?:Artifact)?\b',
        '(?i)\bAppTablebaseSession\b',
        '(?i)apps/clearra-web/static/tablebase/',
        '(?i)\bclearra_wasm_tablebase_(?:install|release)\b',
        '(?i)\bclearra_wasm_online_pc4_\w+',
        '(?i)\b(?:online-pc4-tablebase|clearra-pc4-tablebase)\b',
        '(?i)\b(?:tablebase_?requested|tablebase_?enabled|tablebase_warmup)\b',
        '(?i)--(?:no-)?(?:tablebase|tb)\b'
    )
    foreach ($file in Get-Pc4ProductAuthoritySourceFiles) {
        $contents = Get-Pc4ProductAuthorityProductionText $file
        foreach ($pattern in $legacyPatterns) {
            if ($contents -match $pattern) {
                $relative = Get-Pc4ProductAuthorityRelativePath $file
                Add-ArchitectureError "$relative still references the retired tablebase via '$($Matches[0])'"
            }
        }
    }
}

function Invoke-Pc4FullSolutionAuthorityContractValidation($WorkspaceDependencyGraph) {
    $productRoots = @(
        'clearra-core-executor',
        'clearra-app',
        'clearra-host-contract',
        'clearra-ui-schema',
        'clearra-gui-host',
        'clearra-cli-command',
        'clearra-wasm',
        'clearra-wasm-abi',
        'clearra-cli'
    )
    foreach ($productRoot in $productRoots) {
        Assert-Pc4ProductDependencyClosure $WorkspaceDependencyGraph $productRoot
    }

    $probabilityManifest = Get-CargoDependencyNames 'crates/clearra-pc-next-probability/Cargo.toml'
    if ($probabilityManifest.Count -ne 0) {
        Add-ArchitectureError 'Dormant n-PC probability seam must remain dependency-free and unable to acquire an I/O implementation'
    }
    $probabilityManifestText = Read-PhysicalText 'crates/clearra-pc-next-probability/Cargo.toml'
    foreach ($forbiddenManifestPattern in @(
        '(?m)^\s*\[features\]\s*$',
        '(?m)^\s*build\s*='
    )) {
        if ($probabilityManifestText -match $forbiddenManifestPattern) {
            Add-ArchitectureError 'Dormant n-PC probability seam must not declare activation features or a build script'
        }
    }
    foreach ($forbiddenSeamPath in @(
        'crates/clearra-pc-next-probability/build.rs',
        'crates/clearra-pc-next-probability/src/bin',
        'crates/clearra-pc-next-probability/examples',
        'crates/clearra-pc-next-probability/benches'
    )) {
        if (Test-Path -LiteralPath (Join-Path $Root $forbiddenSeamPath)) {
            Add-ArchitectureError "Dormant n-PC probability seam must not own executable, build, example, or benchmark surface '$forbiddenSeamPath'"
        }
    }
    $probabilityLib = Read-Text 'crates/clearra-pc-next-probability/src/lib.rs'
    if (-not $probabilityLib.Contains('#![no_std]')) {
        Add-ArchitectureError 'Dormant n-PC probability seam must remain no_std'
    }
    Assert-ProductionImportAbsence 'crates/clearra-pc-next-probability/src' @(
        'std::fs',
        'std::net',
        'extern crate std',
        'std::io',
        'std::path',
        'std::process',
        'std::env',
        'include_bytes!',
        'include_str!',
        'include!(',
        'env!(',
        'option_env!(',
        'File::open',
        'OpenOptions',
        'Command::new',
        'extern "C"',
        '#[link(',
        'http://',
        'https://'
    ) 'dormant n-PC probability seam performs no I/O and owns no asset'

    Assert-Pc4ProductDecisionSourceAbsence
    Assert-RetiredTablebaseAbsence

    $partialGenerationManifest = Read-Text 'scripts/release/pc4/partial-generation-manifest.mjs'
    foreach ($required in @(
        'clearra.pc4.partial-generation-manifest.v1',
        '"srs",',
        '"srs-plus",',
        '"srs-x",',
        '"jstris-180",',
        '"no-kick",',
        'status === "not_qualified"',
        'qualifiedCount === 0',
        'cannot be borrowed across profiles',
        'resolved_revision'
    )) {
        if (-not $partialGenerationManifest.Contains($required)) {
            Add-ArchitectureError "PC4 release generation admission must preserve independent partial-profile qualification; missing '$required'"
        }
    }
    foreach ($forbidden in @(
        'fetch(',
        'https://huggingface.co/',
        'process.env',
        'child_process',
        'writeFile'
    )) {
        if ($partialGenerationManifest.Contains($forbidden)) {
            Add-ArchitectureError "PC4 partial-generation validator must remain pure and cannot discover, sign, promote, or mutate '$forbidden'"
        }
    }

    $partialGenerationManifestTests = Read-Text 'scripts/release/pc4/partial-generation-manifest.test.mjs'
    foreach ($requiredTest in @(
        'one qualified profile activates while four retain exact not-qualified reasons',
        'qualified targets stay independent by use case and line count',
        'a generation with no qualified profile is rejected',
        'graph index and qualification evidence cannot be borrowed across profiles'
    )) {
        if (-not $partialGenerationManifestTests.Contains($requiredTest)) {
            Add-ArchitectureError "PC4 partial-generation release contract test is missing '$requiredTest'"
        }
    }

    $upstreamDiscovery = Read-Text 'scripts/release/pc4/discover-upstream-generation.mjs'
    foreach ($required in @(
        'clearra.pc4.upstream-discovery.v1',
        '/revision/${encodeURIComponent(channel)}',
        '/tree/${resolvedRevision}?recursive=false&expand=false',
        'qualification_status: "unqualified"',
        'field_hash_to_id.v1.bin',
        'graph_offsets.u32.bin',
        'graph(?:_[A-Za-z0-9]+)?\.bin',
        'MAX_RESPONSE_BYTES',
        'entry.lfs.size !== entry.size'
    )) {
        if (-not $upstreamDiscovery.Contains($required)) {
            Add-ArchitectureError "PC4 upstream discovery must resolve one immutable graph/index inventory without qualifying it; missing '$required'"
        }
    }
    foreach ($forbidden in @(
        'qualification_status: "qualified"',
        'profile:',
        'writeFile',
        'child_process',
        'policy.u16',
        'values.f32'
    )) {
        if ($upstreamDiscovery.Contains($forbidden)) {
            Add-ArchitectureError "PC4 upstream discovery must remain profile-neutral, graph/index-only, read-only, and non-authoritative; found '$forbidden'"
        }
    }

    $upstreamDiscoveryTests = Read-Text 'scripts/release/pc4/discover-upstream-generation.test.mjs'
    foreach ($requiredTest in @(
        'moving discovery resolves once then inventories the immutable revision without profile inference',
        'value-like files are not candidates and cannot supply missing graph helpers',
        'candidate artifact content and size must be self-consistent',
        'metadata cannot redirect discovery to another repository or non-immutable identity'
    )) {
        if (-not $upstreamDiscoveryTests.Contains($requiredTest)) {
            Add-ArchitectureError "PC4 upstream discovery release contract test is missing '$requiredTest'"
        }
    }
}
