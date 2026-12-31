# Clearra

Perfect-clear search and setup analysis for falling-block puzzles.

Clearra is a Rust toolkit for perfect-clear search, setup analysis, build
coverage, and queue-aware solving. It is an independent analysis toolkit. Public
docs and CLI output use generic falling-block terminology.

## Search engines

The **Clearra Inverse Search Engine** compiles fixed logical targets for
PC, Build, Setup Finder and the fixed stages of Boundary Recovery. The
**Clearra Forward Search Engine** explores damage, REN, spin and guaranteed
field discovery. See the [engine map and verification notes](docs/research/inverse-forward-2026-12-30.md).

## MVP1

MVP1 targets standard 10-wide boards, tetromino pieces, standard 7-bag supply,
opening and scenario PC presets, setup/build coverage, validation, and
text/JSON/fumen-like output. Product requests compile to `SearchProblem`, then
execute through the Rust solver. Native CLI, Discord compute, and Desktop
use the native Rust runtime; Web calls the Rust solver compiled to WebAssembly.
The preserved C core is an independent reference, not a product fallback.
Checkpoint labels remain metadata rather than core success conditions.

Continuation-capable output includes `next_pc_available`, `continuation_token`,
and `continue_hint`.

## Probability Invariant

Probability is the measure of a PatternBitSet OR union. Variant probabilities
are never summed because multiple variants may cover the same queue pattern.

## CLI

The [product component guide](docs/product-components.md) describes the engine
libraries, UI assets and host boundaries. Common entry points include
`pc`, `build`, `build-probability`, `setup`, `recovery`, `damage`, `ren`,
`spin-finder`, `build-100`, `spin-structure` and `utility`.

Use `pc score` for field averages, `pc score-finder` for the maximum
score of one fixed queue and `pc score-minimals` for the smallest set
covering each pattern's best score. The old `pc --score` form is rejected.
Use `pc tiling` for geometry, `pc minimals` for minimum cover and
`pc failed-queue` for the exact complement of successful queues.
Build probability accepts `--failed-count N` (1–1000) for its failed queues.
Use `clearra build-100 --board-mask 0 --patterns '[IOSZ]!' --hold` for
a common field across all permutations of one piece inventory. The board
editor's row count never restricts this search. The optional `--lines` filter counts
all lines cleared while consuming the complete supply. Select `any` (default),
an exact count including `0`, or a positive minimum such as `2+`. A mid-queue
PC contributes to the count and play continues. Combine it with
`--preserve-b2b` to require preservation on every clearing lock.

The [GUI option map](docs/research/gui-option-map.md) documents which
settings each screen sends and the [solver guide](docs/research/gui-dependency-evaluation.md)
traces the requests through candidate verification. The Player uses the
same PC and Setup input models. The old positional compatibility namespace
has been retired from the product.

The default CLI, both native releases, Desktop and the Discord service
use the same `gui-only` command set. Developer tools require an explicit
`--no-default-features --features native-tools,wasm-cpu-runtime` build. In document utility arguments,
`--format ctk3` and `--format fumen` describe the input document. Put
`--format json` before the command to request a JSON response.

Use `--lang en|ko|ja` to select the output language.
The default text output gives a short human summary. JSON contains the
complete response.

## Verification

The standard developer command is:

```powershell
powershell -NoProfile -File scripts/clearra.ps1 -Task Local
```

`ManagedLocal` is the default execution surface. It performs formatting, Cargo
metadata validation, a C library build with `BUILD_TESTING=OFF`, a product
source-contract check, and architecture validation. It does not compile Rust
source artifacts, because Cargo compilation can execute generated build helpers.
It reports `policy_fallback_used=false`.

Executed evidence is always explicit:

```powershell
powershell -NoProfile -File scripts/clearra.ps1 -Task ProductE2E -ExecutionSurface Trusted
powershell -NoProfile -File scripts/clearra.ps1 -Task Strict -ExecutionSurface Trusted
powershell -NoProfile -File scripts/clearra.ps1 -Task ReleaseAcceptance -ExecutionSurface Trusted
```

`Trusted` runs each permitted process once and fails closed. Clearra does not retry a
blocked artifact, change to compile-only evidence after a failure, locally sign
generated files, unblock downloaded files, copy test executables, or alter the
PowerShell execution policy. `Trusted` expresses the requested evidence level;
it does not override host application-control capability. Windows gates record
Device Guard before generating a process surface. Enforced UMCI stops local
source execution with `E_WINDOWS_GENERATED_EXECUTION_REQUIRES_APPROVED_PACKAGE`;
permitted runners attempt the native command once, and an actual error 4551 is
reported as `E_WINDOWS_LOCAL_SOURCE_BUILD_BLOCKED`. Neither path invokes WSL or
retries through another execution surface.

| Command | Meaning |
| --- | --- |
| `scripts/clearra.ps1 -Task Local` | Process-free source/metadata validation plus a C static-library build. Rust and C test harnesses are not built or launched. |
| `scripts/clearra.ps1 -Task ProductE2E` | Managed product source-contract check. With `Trusted`, executes the built Rust `clearra.exe`. |
| `scripts/clearra.ps1 -Task ProductE2EBuilt` | Trusted-only Rust executable E2E. The canonical RustProduct shard reuses the verified shipping binary from the same run and attempt; a missing accepted binary is an error there. |
| `scripts/clearra.ps1 -Task NativeLocal` | Managed builds only the C static library. With `Trusted`, runs CTest and native Rust tests. |
| `scripts/clearra.ps1 -Task Validate` | Static dependency, unsafe-boundary, forbidden-API, and capability-contract checks. |
| `scripts/clearra.ps1 -Task DesktopHost -ExecutionSurface Trusted` | On a source-execution-capable runner, compiles the desktop UI in memory, executes the WASM CPU async GUI-host E2E, and attempts the Tauri compile once. Enforced UMCI requires the published release package instead. |
| `scripts/clearra.ps1 -Task Strict -ExecutionSurface Trusted` | Required Rust, C, native-link, ProductE2E, and desktop execution. |
| `scripts/clearra.ps1 -Task ReleaseAcceptance -ExecutionSurface Trusted` | Ordered debt, adversarial, sanitizer, Rust exact, product, WASM, desktop, and render release gate. |

The local `ReleaseAcceptance` command remains the complete serial authority.
The canonical release workflow runs the same eight stages in four physically
isolated Windows jobs and admits the result only after a closed evidence fan-in:
Foundation (`NoProductDebt`, `AdversarialCorrectness`, `DesktopHost`), Sanitizer,
Rust (`RustExactTests`, `ProductE2E`, `RenderGolden`), and Pages
(`WasmBuildTest`). The split never runs concurrent stages in one workspace and
does not share mutable Cargo, C, or Pages build directories between jobs.

The gate summary distinguishes `not-built` from `launched`, and distinguishes
`source-contract`, `library`, and `process` product routes. A Local pass must
never be presented as release acceptance.

See [docs/test-policy.md](docs/test-policy.md) for the exact gate contract.

## Artifacts

The committed management policy distinguishes two managed build areas. Direct
management runs place reproducible Cargo targets, package tarballs, container
staging, and project-owned Cargo tools under repository `build/<producer>/`.
The product build owner retains its cross-worktree cache under the registered
platform root, normally `%LOCALAPPDATA%\Clearra\build` on Windows. The latter is
a shared Clearra cache, never a source or release authority, and cleanup only
removes entries proven to be owned by a Clearra receipt. Arbitrary
repository-local `target` directories and report files remain forbidden.

Test, benchmark, analysis, and research run evidence belongs under
`_local/artifacts/<class>/<run-id>`. Transaction state and temporary files use
`_local/state` and `_local/tmp`; accepted human-reviewed research summaries may
be committed under `docs/research`. See
[docs/management-policy.md](docs/management-policy.md) for the command and
lifecycle contract.
`tools/clearra-manage` is the active Rust manager for output-path validation and
runtime memory/process-tree safety. The former Python implementation is retained
under `scripts/management/history/python-v1/` as non-executable history.
The remaining `_local/` subdirectories are reserved for Git-ignored,
nonproduct artifacts, state, and temporary output under the management policy.
They are not product dependencies, and accepted product archives and Docker
contexts exclude those generated entries.

## Web Runtime

The web app builds the Rust command runtime before Vite. This browser artifact
is independent of the Windows native product and is never a Windows fallback:

```text
pnpm install --frozen-lockfile --ignore-scripts
cargo build --locked -p clearra-manage --release
pnpm --filter @clearra/web run build
```

The default build uses the host-native Rust and `wasm-bindgen` toolchain. A
Windows host never crosses into WSL implicitly. Builders that explicitly own a
WSL toolchain can instead run `pnpm --filter @clearra/web run build:wsl`. Neither path
falls back to the other after a failure.

For local development, run `pnpm --filter @clearra/web run dev` and open the URL
printed by Vite. Use `dev:wsl` only when WSL was selected explicitly. To preview the deployable static SPA, run
`pnpm --filter @clearra/web exec vite preview --host 127.0.0.1` after the build.

It uses the source-built `wasm-bindgen` CLI rather than a downloaded helper
executable. Generated JS/WASM lives in `apps/clearra-web/static/wasm` and is not
review or release source.

## Clearrabot

The [Discord registry](apps/clearra-discord-bot/src/discord/capability-registry.mjs)
exposes 33 GUI-backed operations under `/pc`, `/build`, `/setup`,
`/forward`, `/spin-structure` and `/utility`. Text input, slash commands,
modal submissions and compute jobs use this same list. Old compatibility
commands and alternate spellings are rejected. Help, channel and server
settings, file rendering and GIF retrieval remain Discord interface actions.
`/forward build-100` returns common fields as CTK3. Boundary recovery,
required-solution selection and detailed setup paths stay in CLI and GUI.

Discord search results use CTK3. Generated pieces keep their colors and
pre-existing cells use `G`. The Gateway acknowledges interactions, renders
bounded previews and delivers responses. Heavy searches run in the Tokyo
(`asia-northeast1`) compute service without Discord credentials or delivery
tokens. The service image uses the GUI-scoped Linux CLI. Its startup
scripts can provision the signed accelerator stores outside the bot command
registry.

The approved Cloud Run shape scales from zero to four instances. Each instance
has 8 vCPUs and 16 GiB, accepts request concurrency 1, runs one native
runtime-selected full-capacity search at a time, and keeps CPU throttling
disabled. The native hard limit remains authoritative if the container's
effective Linux parallelism is lower than its configured vCPU count. The
service can therefore run four searches across four instances; it is not
globally serial. Cloud Run's eight-vCPU per-instance maximum rules out a single
16-vCPU instance. Slash command registration is a separate trusted operation;
the compute service does not need `DISCORD_TOKEN`. See
[apps/clearra-discord-bot/README.md](apps/clearra-discord-bot/README.md) for
the command catalog, Discord timing boundary, Cloud Run settings, and the
active Gateway/job-service boundaries.

## Published Products

The browser GUI is published from the exact `main` source through GitHub Pages:

- https://daejunnom.github.io/Clearra/

The Pages workflow builds the WASM module and static SvelteKit application in
one job. Project-site assets use `/Clearra` as their deployment base, while
local development keeps the empty-root base.

Version tags publish three standalone GitHub Release executables:

- `Clearra-CLI-*-linux-x86_64`: Linux CLI
- `Clearra-CLI-*-windows-x86_64.exe`: Windows CLI
- `Clearra-GUI-*-windows-x86_64.exe`: SvelteKit/Tauri desktop GUI

The CLI and desktop executables include the CPU search engine and run without
a separate `.wasm` file or a GPU adapter. The Tauri executable embeds the built
SvelteKit assets. GitHub records an immutable digest for each release asset,
so Clearra does not publish duplicate `.sha256` sidecar files.

## Runtime Environments

Runtime selection is explicit and host-preserving:

```powershell
scripts/compare-pc-runtime-environments.ps1 -Environment windows
scripts/compare-pc-runtime-environments.ps1 -Environment wsl
scripts/compare-pc-runtime-environments.ps1 -Environment wasm
scripts/compare-pc-runtime-environments.ps1 -Environment all
scripts/compare-pc-runtime-environments.ps1 -Environment wasm -Prepare -PrepareEnvironment wsl
```

`auto` never crosses from Windows to WSL or from WSL to Windows. Explicit WSL
execution syncs source bytes to a persistent ext4 workspace and uses WSL-native
Cargo/C caches without exposing a Windows path to Linux build or runtime
commands. Windows, WSL, and WASM reports remain independent; one environment is
never accepted as evidence that another succeeded. `-PrepareEnvironment` only
selects where a WASM deployment artifact is built. Once prepared, the WASM
comparison uses the deployed bindgen/module pair and Node host without Cargo,
WSL, or another `wasm-bindgen` invocation.

## Desktop

The only desktop product is `apps/clearra-desktop`:

```text
SvelteKit/Tauri -> clearra-gui-host -> clearra-app -> AppResponse
```

On a source-execution-capable development host, start it with
`pnpm --filter @clearra/desktop run tauri dev`.

The tagged Windows GUI is the same product surface packaged as one Tauri
executable; no separate CLI window or frontend directory is distributed.

The desktop gate is intentionally Trusted-only:

```powershell
powershell -NoProfile -File scripts/clearra.ps1 -Task DesktopHost -ExecutionSurface Trusted
```

There is no C GUI executable, CLI subprocess shortcut, or shell-preview desktop
binary. On Windows, the gate records `Win32_DeviceGuard` and recent Code
Integrity events, then invokes the Tauri build once. A real application
control rejection produces `E_WINDOWS_LOCAL_SOURCE_BUILD_BLOCKED` and a release
failure. The runner does not use WSL, sign or unblock local artifacts, or turn
another runtime's evidence into a desktop success.

## Build Ownership

The repository root is a virtual Cargo workspace and has no `build.rs`. C core
reference builds are owned by CMake; only explicit comparison or sanitizer
routes use the static C library and the corresponding native linker path.
The isolated Tauri crate is outside the root workspace because Tauri requires
its own build script. Managed Cargo output belongs to the current build
transaction under `%LOCALAPPDATA%\Clearra\build`; direct Cargo defaults to
`build/cargo/default`.

See [docs/build-system.md](docs/build-system.md) for build ownership details.
