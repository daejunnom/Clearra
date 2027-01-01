# Test Policy

Clearra has two explicit execution surfaces. The runner never infers one from
an error message and never changes surfaces after a failed launch.

## ManagedLocal

`ManagedLocal` is the default developer surface:

```powershell
powershell -NoProfile -File scripts/clearra.ps1 -Task Local
powershell -NoProfile -File scripts/clearra.ps1 -Task ProductE2E
powershell -NoProfile -File scripts/clearra.ps1 -Task NativeLocal
```

The surface deliberately has no generated test executable launch:

- Cargo uses `fmt` and `metadata --no-deps`; it does not compile workspace
  source, tests, build helpers, proc macros, or product binaries.
- CMake configures the library cache with `BUILD_TESTING=OFF`; CTest programs
  are neither generated nor launched by that run.
- ProductE2E checks the typed source contract without building its test harness
  and reports `product_e2e_route=source-contract`.
- NativeLocal builds only the C static library.
- Architecture validation is static PowerShell analysis.

A ManagedLocal pass reports `rust_test_execution=not-built`,
`c_core_test_execution=not-built`, and `policy_fallback_used=false`. It is a
source, metadata, C-library, and boundary gate, not executed release evidence.

Library-only consumers share `core-c-library-cache`. Executed CTest owns the
separate `core-c-test-cache` (or an explicitly named sanitizer/split cache), so
a library build cannot refresh or accidentally reuse a CTest executable graph.

## Focused Development Loop

Development verification is path-scoped. A small change must run the narrowest
owned test surface first; it must not invoke `ReleaseAcceptance`, `Acceptance`,
`Strict`, or an unrelated workspace test as a convenience fallback. When a
change crosses boundaries, combine the corresponding focused rows. An unknown
or genuinely global boundary is resolved explicitly by the developer instead
of silently expanding to the full release suite.

JavaScript and TypeScript focused checks use
`node scripts/tools/run-focused-js-tests.mjs` followed only by explicit,
repository-relative `.test.mjs` or `.contract.ts` file paths. The runner rejects
directories, globs, generated/heavy paths, secret paths, and repository escape.
Workspace-wide package test scripts are reserved for a deliberate boundary-wide
change or the canonical exact-SHA full gate; they are not the default response
to a small source edit.

| Changed path or contract | Focused developer verification |
| --- | --- |
| `.github/workflows/release-cli.yml`, release publication helpers, or their release policy docs | `node scripts/tools/run-focused-js-tests.mjs scripts/release/canonical-acceptance-evidence.test.mjs scripts/release/release-failure-summary.test.mjs`; append only named sibling files owned by the changed helper, for example `scripts/release/pages-rollback-authority.test.mjs` |
| One Rust crate or one named Rust integration test | `scripts/run-rust-test.ps1 -Package <package> -Lib -ExecutionSurface Trusted` or `-Test <target>`; use `-Filter <name>` when one regression owns the change |
| `packages/clearra-ui/**` | Run the exact owning files, for example `node scripts/tools/run-focused-js-tests.mjs packages/clearra-ui/test/uiRuntimeContracts.test.mjs packages/clearra-ui/test/productResultPager.contract.ts` |
| `apps/clearra-web/**` | Run the exact owning contracts, for example `node scripts/tools/run-focused-js-tests.mjs apps/clearra-web/test/ClearraWasmRuntime.contract.ts` |
| `packages/ctk3/**` | Run `pnpm --filter ctk3 run build` once only when changed source must refresh its generated module, then run exact files such as `node scripts/tools/run-focused-js-tests.mjs packages/ctk3/test/compatibility.test.mjs`; do not add its other tests automatically |
| `apps/clearra-discord-bot/**` | Run the exact owning files, for example `node scripts/tools/run-focused-js-tests.mjs apps/clearra-discord-bot/test/pc-score-minimals-result.test.mjs` |
| `core-c/**` or the C ABI | `scripts/run-c-core-tests.ps1` with the required aggregate, split, or sanitizer option; do not add Rust/UI suites unless that boundary also changed |
| Static architecture ownership only | `powershell -NoProfile -File scripts/validate_architecture.ps1 -TaskName "<owned architecture task>" -QuietProgress` |

Focused passes are development feedback, not release authority. They may be
repeated while a patch is changing. The full matrix remains intact but runs at
the frozen predeployment boundary described below.

`Trusted` selects the execution surface; it does not override Windows application
control. Before any requested full/generated-execution task starts, the entry
point normalizes `auto` to the requested host runtime and checks its policy.
Enforced or unknown Windows UMCI rejects that task before workspace/cache/gate
work begins. Source-only `Validate` remains available. The mock-only
`scripts/test_execution_surface_policy.ps1` verifies this boundary without
building or launching a generated executable.

### Non-publishing candidate feedback and full gate

A manual `Candidate Preflight` dispatch can select any development branch.
The legacy `codex/v0.8.0-preflight-20260906-rng` push selects focused checks.
On `codex/chromium-tools-20261231`, a commit subject beginning with
`[full preflight]` explicitly requests the full nonpublishing matrix.
Other pushes to this branch leave the jobs skipped.

Full preflight runs the Windows WASM source and native host contracts in
separate jobs while Linux prepares the browser build. Every matrix entry
must succeed. The product CLI is built once for the candidate end-to-end
checks. The three focused jobs stay disabled during full runs.

The token is contents-read-only, checkout credentials are not persisted, and
this workflow has no production environment, secret, accepted-run receipt,
release tag, or deployment call. Its name and branch are not consumed by any
production `workflow_run` trigger. Source and engine identity both use the exact
candidate SHA; this is provenance, not canonical release authority. A successful
candidate full gate cannot replace the required exact-main canonical acceptance.

Focused feedback builds WASM once into a new runner-temporary destination with
the native builder and without `--verify` (it does not launch the full gate).
A failed focused Rust test may still produce this diagnostic WASM when the
exact-source, toolchain, execution-policy and boundary checks passed, but the
job remains failed. Cancellation or failed build prevents preservation. No
acceptance status can be inferred from a downloadable development artifact.

After either path, even if a different stage failed, only an already-built generation
whose five files, hashes, aliases, manifest and current source contract verify
may be uploaded as `unqualified-candidate-wasm-*` for seven days. Missing WASM is
reported as not built; malformed/stale WASM fails preservation. The preserved
bytes are not rebuilt or restamped. A local 4194 import must independently verify
the same source contract and paired runtime identity before use. Production
acceptance and publication remain separate.

### Fast Fix Qualification boundary

`Fast Fix Qualification` verifies changed components and can dispatch the
canonical release workflow in full mode. That dispatch can lead to publication.
Qualification requires attempt 1 on the exact current `main` SHA and rejects every second run
for that SHA, including a fresh dispatch after failure. Before classification it
automatically resolves and verifies the latest successful attempt-1 accepted
component ledger, then calculates only the exact
`ledger.source_commit..candidate` diff. The ledger kind, source, workflow,
run/attempt and report SHA-256 are part of the sealed impact plan. This prevents
an earlier fast fix from being counted again merely because it is newer than the
last version tag. `deployment-impact.mjs` selects one of three closed modes:

- `none` for documentation, test snapshot, or `scripts/windows/**` local
  watchdog-only changes. No product component job runs.
- `focused` only for a Pages-only v0.8 change. The Pages qualification job runs
  and every unselected job must be `skipped` at fan-in.
- `full` for Desktop, CLI, PC4, shared/common product contracts,
  performance/core paths, unknown paths, or release infrastructure. The
  qualification workflow requests the existing canonical `Publish Product
  Release` dispatch and emits only a non-mutating dispatch-request receipt.

Focused and no-product modes require an unexpired attempt-1
`clearra.accepted-component-ledger.v1` artifact from an accepted ancestor. The
ledger covers all six current component-vector entries and binds each entry's
accepted digest, accepted receipt hash, and deployment receipt hash. Changed
entries end as `qualified-not-deployed` with only a qualification receipt and
null accepted/deployment fields; unchanged
entries preserve the prior receipt byte identity. The first such ledger must be
bootstrapped from the canonical acceptance plus actual deployment receipts
for the current product components before this path may be connected to production.
Missing bootstrap evidence fails closed; it must not be replaced with a locally
authored or manually asserted digest. When no accepted ledger exists, a
production-tag diff may dispatch the canonical workflow only if it classifies
as `full`; `focused` and `none` stop with a bootstrap-required error. The
optional baseline inputs are exact pins for the automatically discovered latest
ledger, not authority to select an older run.

## Canonical acceptance and publication

### Nonpublishing preparation is a separate boundary

Dispatching `Publish Product Release` on current `main` authorizes the full
release path. It runs metadata checks, `ReleaseAcceptance`, product builds,
and packaged-product smokes for that exact SHA. A successful dispatch triggers
`Publish Approved Release`. A publication retry accepts the exact
`accepted_run_id` and `accepted_run_attempt` and reuses the accepted outputs.
The retired Discord service and its infrastructure have no role in this process.

Use local source, metadata, workflow and artifact contract tests for
nonpublishing checks. `Candidate Preflight` builds unqualified development
artifacts. Production publication requires the successful exact-SHA dispatch.

The dispatch matrix also assigns one execution owner to every expensive or
overlapping surface. The dedicated `ctk3` job builds and tests CTK3 once, seals
the source-bound distribution, and lets Windows product acceptance
consume those exact bytes through built-only tests and probes.
The metadata root remains dependency-free. Its independent source, release,
rollback, evidence, workflow-mutation, and focused-runner regression files are
listed once in `scripts/tools/run-release-regression-tests.mjs` and launched by
one Node test process. That process derives its file worker count from
`os.availableParallelism()`, clamps it to the closed range 1..4, and passes the
budget through Node's explicit `--test-concurrency` option. This removes the
old serial barrier between independent metadata regression groups without
starting multiple competing pools or oversubscribing a larger runner. The exact
source archive operation, release metadata authority, and upstream drift audit
remain ordered workflow steps outside that pool.

During `ReleaseAcceptance`, `AdversarialCorrectness` owns the C adversarial target while
`RustExactTests` owns the single full Rust library suite and verifies the
delegated adversarial and complete-required test names from that same output.
`RenderGolden` owns the renderer suite, and `DesktopHost` owns the GUI-host
library suite. `NoProductDebt` owns the one complete static architecture matrix;
the later `DesktopHost` does not repeat U6 validation in that same release run.
`NoProductDebt` keeps its unique probes but delegates other overlapping cases
to the later owners. The public standalone tasks remain self-contained and
still execute their historical evidence when they are run outside
`ReleaseAcceptance`.

The default Rust suite retains the independent probability and dependency
oracles. Two overlapping search matrices run during local algorithm A/B.
Their 28 test bodies and test-only helpers are preserved. Run them on the
compute host after changing static influence or structural order logic.

```sh
cargo test --locked -p clearra-core-executor --features local-search-ab --lib -- --test-threads=1 static_influence_integration_tests structural_graph_probability_tests
```

Serial test processes isolate the native leases. The two-slot pool can
refill either slot as soon as a child exits. Renderer goldens reuse that
Cargo target after the Rust suite. The sanitizer and packaged CLI smoke
tests retain their separate build and artifact ownership.

Canonical Actions builds the verified WASM product once in the dedicated
`release-acceptance-wasm-build` producer. Its receipt closes the complete file
set and binds the manifest and payload digests, source SHA, run ID/attempt, and
producer toolchains. The Pages shard downloads and verifies those exact bytes;
it does not restore the Cargo build cache or rebuild WASM. The acceptance shards
retain their semantic order. Canonical evidence also requires the producer
job and receipt.

A fresh canonical retry of the same exact SHA may import the retained WASM
payload from an earlier completed non-successful first attempt only when that
attempt's producer job and immutable artifact upload succeeded. The importer
verifies the old receipt and every byte, copies only its closed payload, and
seals and verifies a new current-run receipt. Every lookup/download/validation
miss executes the ordinary build. Cross-commit reuse remains invalid because
the compiled product identity contains the source SHA.

The successful dispatch also retains its exact Pages-ready Web/WASM build. A
later Pages deployment verifies and reuses that accepted artifact; it does not
reinstall Rust or JavaScript dependencies, rerun UI/Web tests, or rebuild WASM
and Vite output. Reconstructing the older active source for the durable rollback
capture is a different source-bound recovery operation and remains explicit.

Before any new publication, the publisher revalidates current `main`, the
canonical event and workflow path, the exact successful attempt and its exact
source. It verifies the acceptance report, all three product digests and the
repository's immutable release setting. The annotated tag binds the source,
run, attempt and acceptance report SHA-256. A retry must match that binding.
Immutable publication receipts are captured after the three uploaded asset
digests agree. An existing immutable release at a different SHA is left intact.

Each publication pins one successful run ID and attempt. When a source has
several successful runs or attempts, every consumed artifact must belong to
the pinned attempt. Missing or expired evidence blocks publication.

## Trusted

`Trusted` requests repository-built process execution on a host that permits
it:

```powershell
powershell -NoProfile -File scripts/clearra.ps1 -Task ProductE2E -ExecutionSurface Trusted
powershell -NoProfile -File scripts/clearra.ps1 -Task Strict -ExecutionSurface Trusted
powershell -NoProfile -File scripts/clearra.ps1 -Task ReleaseAcceptance -ExecutionSurface Trusted
```

Trusted commands execute each requested test process once and fail closed. On
Windows, the runner first reads the UMCI state. Enforced UMCI makes the local
source surface compile-only, so the task stops before Cargo/CMake creates or
launches another transient executable. Executed evidence then requires a
release-pipeline-built, enterprise-approved package or a runner where source
artifacts are permitted. There is no launch retry, compile-only
substitution, local signing, file unblock operation, copied executable, or
policy-dependent fallback. `Strict`, `Acceptance`, `ReleaseAcceptance`, UX,
desktop, worker, sanitizer, adversarial, WASM, renderer, MVP2, and MVP3
execution tasks reject `ManagedLocal` before producing or launching their test
surface.

Windows source builds do not inject `/MANIFESTUAC`, `/MANIFEST:EMBED`, or a
runner-generated execution-level resource into Cargo and C test binaries.
Unpackaged console tools use the toolchain's ordinary process surface; the
release packaging owner supplies the reviewed application manifest together
with package signing and provenance. The runner does not request elevation,
sign generated test binaries, retry through another process surface, or weaken
application-control policy.

`Local` does not emit and probe hundreds of native Rust/C test processes.
Trusted gates execute their requested native surfaces once only when the host
permits source-generated executables. Device Guard is an execution-surface
boundary: enforced UMCI rejects the source-generated path before build, while a
reviewed prebuilt artifact is checked for a valid signature and still leaves the
final launch verdict to Windows. A blocked or preflight-rejected native test is
not replaced by WSL, WASM, or compile-only evidence. Release acceptance remains
blocked on a host that cannot execute its required native surfaces.

The execution choice is inherited by child scripts through
`CLEARRA_EXECUTION_SURFACE`. Direct process scripts such as UX, product E2E,
desktop, worker, WASM, and targeted Rust tests reject an absent Trusted
surface. The shared native runner also guards `cargo test`, `cargo run`, and
rooted generated `.exe` launches as defense in depth.

`Trusted` is not a policy bypass. The desktop gate records
`Win32_DeviceGuard`; enforced UMCI returns
`E_WINDOWS_GENERATED_EXECUTION_REQUIRES_APPROVED_PACKAGE` before a local Cargo
or C test image is produced. A policy transition race or independently launched
tool that reaches Windows process creation still preserves the actual 4551
evidence as `E_WINDOWS_LOCAL_SOURCE_BUILD_BLOCKED`. Neither result is retried
through WSL, signed or unblocked locally, or reinterpreted as passing evidence.

The canonical CTest runner checks UMCI both before generating a test surface and
immediately before CTest execution. If Windows changes policy between those
checks, the runner correlates the failed launch with Code Integrity events 3033
and 3077 and reports the blocked artifact, parent process, and policy ID. Direct
`ctest` invocation is not a supported way to evade this boundary. On enforced
UMCI, local unsigned test images remain compile/link evidence only; native
runtime acceptance requires an enterprise-approved release artifact and is
never reported as passed by the compile-only path.

## Task Meaning

| Task | ManagedLocal | Trusted |
| --- | --- | --- |
| `Local` | format/metadata, C library-only build, product source contract, architecture validation | native C/Rust tests; an actual policy block fails rather than switching execution surface |
| `ProductE2E` | source contract; no Rust compilation or product launch | execute the built Rust product CLI and verify its public contracts |
| `ProductE2EBuilt` | rejected before compilation | Rust process E2E; the canonical RustProduct shard requires the same-run, same-attempt shipping binary and has no rebuild fallback |
| `NativeLocal` | C static-library build only | CTest plus native core-executor tests |
| `COnly`, `COnlySplit`, `COnlyAsan`, `COnlyUbsan` | corresponding C library configuration only | corresponding CTest execution |
| `Validate` | static architecture validation | same static validation |
| `DesktopHost` | rejected before execution | application-control diagnostics, in-memory UI compile, WASM CPU GUI-host async E2E, and one Tauri compile attempt |
| `Strict`, `ReleaseAcceptance` | rejected before execution | mandatory executed evidence; any failure blocks release |

`ReleaseAcceptance` runs `NoProductDebt -> AdversarialCorrectness ->
CSanitizer -> RustExactTests -> ProductE2E -> WasmBuildTest -> DesktopHost ->
RenderGolden`. It cannot pass with build-only, zero-test, unavailable toolchain,
or policy-skipped evidence. In short: release acceptance cannot pass when an
executed security or correctness gate fails.

## Output Contract

Gate summaries distinguish what happened:

- `rust_test_execution=not-built | launched`
- `wasm_exact_execution=not-run | launched`
- `c_core_test_execution=not-built | launched`
- `product_e2e_route=source-contract | library | process`
- `native_c_binding=disabled | enabled`
- `architecture_validation=passed | failed`
- `policy_fallback_used=false`
- `tauri_compile_attempted=true | false`
- `application_control_umci=off | audit | enforced | unknown`

Build/cache artifacts use the platform Clearra artifact root. Reports use the
platform report root. Repository-local `target`, `build`, and report output are
forbidden. `_local/` is an explicitly Git-ignored, nonproduct diagnostics
boundary, not a build/report output destination. Its contents are not inspected,
executed, or cleaned by the release gate. Existing tracked files there are
rejected; intentionally deleted historical tools are not restored. Product
source and dependency manifests must not reference `_local/`, and exact release
source archives remain Git-tree based, excluding these ignored experiments.

## Search Stage Profiling

High-detail C search timing is an opt-in diagnostic build surface. Configure it
with `CLEARRA_ENABLE_STAGE_PROFILING=ON`, initialize one
`clr_search_stage_profile` object, and activate that object only around the
search being investigated. The default product build keeps the option off; its
profiling calls compile to inline no-ops and do not read a clock or attach a
thread-local recorder.

The profile separates supply materialization, Packing validation/allocation,
operation-table and support-index construction, per-depth expansion/reduction,
candidate line-order filtering, BuildUp memo/hold/y-adjustment/reachability, and
resource release. Per-depth records include frontier input/output and whether a
depth ended incomplete. Counter-only stages report work volume without adding a
clock read to every candidate.

Stage spans are nested and therefore are not additive. Active profiling adds
clock and counter overhead to wall time, so it diagnoses relative stage weight
and work amplification; performance acceptance uses a profiling-disabled build
and compares repeated baselines. A capacity, cancellation, or fatal return must
flush the active profile before the diagnostic process exits.

## Test Matrix Evidence

### T1 C core unit fixture matrix

Trusted C gates cover `memory_tests`, `board64_tests`,
`board_backend_dispatch_tests`, `operation_table_tests`, `rule_profile_tests`,
`supply_tests`, `cache_identity_tests`, `candidate_tests`,
`reachability_tests`, `packing_tests`, `gpu_tests`, `scheduler_tests`,
`buildup_tests`, `coverage_tests`, and `scoring_event_tests`. Aggregate and
split CTest plus `COnlyAsan` and `COnlyUbsan` provide the sanitizer matrix.
`capacity_exceeded_tests_pass` is required.

### T3 coverage probability invariants

The executable suites pin `coverage_row_rejects_universe_mismatch`,
`coverage_row_rejects_piece_source_mismatch`,
`coverage_row_rejects_weight_model_mismatch`,
`coverage_union_does_not_sum_variant_probability`,
`build_coverage_uses_union_probability`, and
`observed_queue_truncation_not_renormalized`. PatternBitSet OR is the only
probability union source.

### T4 product E2E golden tests

Trusted ProductE2E covers `pc_2l_fixed_queue`, `pc_4l_fixed_candidate_budget`,
`scenario_clear_to_empty`, path, percent, setup, cover, continuation, rules,
diagnostics, `render_capability_exact`, and the `DesktopHost` product boundary.
JSON and text goldens remain separate.

### T5 security regression tests

Release evidence includes
`memory_context_double_release_does_not_deref_freed_memory`,
`ffi_kick_evidence_count_exceeded_rejected_before_pointer_read`,
`runtime_raw_svg_rejected`, `gui_subprocess_forbidden`, and
`wasm_user_shader_rejected`. The C reference harness also runs
`gpu_worker_unavailable_result_is_not_exact`,
`gpu_buffer_release_without_fence_rejected`, and
`gpu_worker_unconfirmed_result_cannot_source_exact_probability` to check the
disabled worker and transfer buffer contracts.

### T6 MVP2 Acceptance Tests

The trusted MVP2 gate pins `score_profile_reports_accuracy_level`,
`tetrio_not_profile_specific_exact_until_exact_supported`,
`spin_target_requires_classifier`,
`missing_kick_evidence_is_incomplete_not_exact`,
`max_score_cover_does_not_double_count_probability`,
`setup_raw_metrics_no_condition_summary`, `renderer_connected_exact`,
`renderer_capability_matches_runtime_report`, and
`render_status_ui_uses_product_capability`.

The X10 MVP2 Acceptance Gate runs MVP1 ProductE2E first and enforces
`mvp2_acceptance_runs_mvp1_product_e2e_first`, `mvp2_exact_claims_guarded`,
`mvp2_scoring_basic_approximation_disclosed`,
`mvp2_renderer_exact_only_when_supported`, and
`mvp2_gpu_fallback_reason_visible`. The fallback check covers diagnostics
for legacy requests. MVP2 feature failure must not break MVP1 pc/path/percent.

### T7 MVP3 Acceptance Tests

The trusted MVP3 gate pins `custom_piece_schema_validates_but_runtime_guarded`,
`mixed_piece_area_multiset_feasibility`,
`missing_cells_mod_4_not_used_for_generic_feasibility`,
`board128_descriptor_tests`, the Board256 fixed-word contract,
`wide_board_runtime_not_connected`,
`custom_bag_not_silent_standard_fallback`, and
`generic_cache_key_includes_piece_definition_id`.

The G11 MVP3 Acceptance Gate enforces
`standard_fast_path_unchanged_under_mvp3`,
`custom_features_guarded_until_runtime_connected`,
`no_silent_fallback_to_standard_path`, and
`generic_cache_keys_include_piece_board_rule_supply_identity`.

## WASM Exact CPU Search Scope

The WASM product runtime executes `OpeningPc` and `ScenarioPc` on `Board64` for
fixed, materialized, and standard-bag PieceSource inputs with a piece window of
1 through 15. Acceptance compares canonical candidate count, normalized
solution-set hash, pattern coverage, and completeness for PCO, Tsar Cannon, and
bounded Full 4L searches. Score summary without a complete matrix reports
`score_matrix_not_materialized`; a resource limit is reported as incomplete.

WASM search is cooperatively sliced by `advance_job(work_budget)`. Cancellation
must be observed between Packing/BuildUp slices, release the active scope, and
must not emit a final probability.

## Progress Output

Each progress scope renders `[scope] done | running | pending | failed | workers`.
Acceptance progress delegates to child scopes: parent scopes only show their own worker count, and child scopes report their own worker counts.
`VerboseLog restores command output`; `ShowCases restores per-case output`;
long native commands provide a `Native command heartbeat`.
