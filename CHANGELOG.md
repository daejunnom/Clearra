# Changelog

## Unreleased

## 0.9.4 - 2026-12-31

- Add Build 100% to the GUI, CLI and Discord. Find common fields after
  every queue has used all its pieces, including hold. Fixed inventories
  such as `P7` and `[IOSZ]!` support optional B2B preservation.
- Select a common field to use it as the next starting field. Back restores
  the previous field. The editor starts at eight rows for Build 100%.
- Share the inverse and forward search engines across the native and web
  applications. Align product commands with GUI options and retire legacy
  Discord command aliases.
- Use a shared CPU search path for compact and larger perfect clears. Reuse
  row dependencies and equivalent suffixes, and reject impossible placement
  orders before checking movement. Tiling-only results still include geometric
  tilings that cannot be built in play.
- Share fixed-field search preparation between workers and avoid recording
  candidate digests when the caller does not request them. Coverage-only
  searches may finish at full coverage. All-solutions searches keep enumerating.
- Share ordered rotation targets across PC, damage and spin-structure searches.
  Keep the original kick indices for replay and spin scoring.
- Count packed solutions directly for scoring, minimum covers and Build
  results. Prepare replay data only when the scoring path needs it.
- Keep B2B coverage evidence when merging parallel Build results. Report
  generic tiling aliases as incomplete while preserving raw packing progress.
  Use `pc tiling` to request the complete geometry family.
- Retire WebGPU search, GPU postprocessing, adapter warmup and the online
  PC4 tablebase from the product interface.
- Large Build 100% results can exceed the Discord worker's output limit.
  The GUI and CLI can display or export these results directly.

## 0.9.3 - 2026-11-26

- Apply Build B2B preservation inside the existing exact build-order language
  before original-supply coverage, avoiding eager multi-bag queue and weight
  materialization for ordinary constrained Build searches.
- Match compact standard-bag admission to its actual index-free source
  representation while retaining requested coverage and worker reservations.
- Preserve valid include-mirror Build requests on asymmetric fields when
  native workers share the original preparation.
- Preserve structured execution failures across Web manager and verifier
  workers, and show the corresponding localized cause in Web and desktop.
- Keep Discord job responses alive during computation without extending the
  execution deadline, and distinguish transport timeouts from search deadlines.
- Add Discord-only `/pc solutions` over the existing exact Unique producer,
  retaining the ordinary CLI/GUI defaults and explicit Path replay semantics.
- Carry complete PC chance coverage evidence through native parallel reduction,
  apply requested B2B/spin constraints before probability coverage, and bind
  filtered rows to the complete request before public result projection.
- Keep constrained full-height chance and minimum-cover results on their own
  validation contracts so valid requests finish without a mismatched rejection.
- Reuse the exact standard-bag language product for eligible full-height PC
  searches and retain typed chance rows under the existing worker-window budget.
- Bind explicit replay diagnostics to the public Path command, original queue
  universe, requested CPU policy, native result identity, and spawned arguments.
- Reuse exact replay counts for source-verified queues that differ only after
  every reachable draw, while retaining all original manifest entries.
- Add bounded P7P7 preparation, option-combination, serial/distributed parity,
  and pending HTTP response regressions without full six-line enumeration.
- Add a protected read-only diagnostic for bounded, sanitized Cloud Run
  operation timing and HTTP status evidence.
- Add a separate bounded P7P4 solutions check through the public Discord request
  and deployed HTTP executor, with exact runtime, worker, and CTK3 readback.

## 0.9.2 - 2026-11-26

- Preserve long queue and multi-bag inputs, occupied Hold supply, and full-height
  fields across combined PC, Build, Setup, and Recovery options.
- Keep the admitted compute-worker capacity for small root sets, partition
  undersupplied PC and tiling roots, and distinguish admitted workers from
  finished workers in progress reports.
- Initialize native extended-search and Setup workspaces on compute workers,
  and keep Recovery preparation and final reduction under its compute budget.
- Preserve Discord Setup text inputs and automatic target selection through
  the shared product request contract.
- Exercise long-input boundaries with bounded one-lock and paged four-line
  fixtures instead of adding expensive full six-line regression searches.
- Retry transient Pages status reads within the existing deployment lease
  without repeating publication dispatches.
- Separate streaming Web source computation from its dispatch and durable
  result manager while retaining the requested compute budget, live WASM
  state, progressive worker startup, and cancellation ownership.
- Support compact native PC Tiling with explicit parallel workers through
  the existing exact-family execution and resource-admission path.
- Keep native Continue preparation, cooperative search and finalization on
  compute workers while preserving an already-bound parent worker budget.
- Honor disabled incremental compilation across managed CI build boundaries
  so one-shot builds stay within the existing storage limits.

## 0.9.1 - 2026-11-24

- Remove the dependency pre-analysis beta controls and unused GUI GPU setup
  paths, while preserving supported CPU and non-GUI execution options.
- Allow Boundary Recovery stages to be removed repeatedly down to one field,
  preserving the remaining fields and their piece-supply origins.
- Prune B2B-rejected clears before movement checks and reuse Finesse queue
  minima and fixed-queue witnesses without changing original-input coverage.
- Reuse shared Hold supply transitions and reject incompatible Setup prefixes
  before retaining placement identities.
- Keep complete B2B Path replay pages in their checked lazy source, release
  producer buffers after handoff, and preserve exact replay count authority.
- Coalesce GUI progress updates without dropping lifecycle events, and limit
  cooperative Node GC acknowledgements to the requested main isolate.
- Check already-visited reachability predecessors before repeated kick work,
  and skip global standard-bag unions after the original universe is covered
  while retaining each candidate's coverage and witnesses.

## 0.9.0 - 2026-11-21

- Use the Rust CPU solver in product builds and keep the C solver isolated as
  an independent verification reference.
- Store exact standard-bag union memo entries more compactly without changing
  solution counts or which queues a solution covers.
- Preserve the original field and piece limits when continuing exact PC
  searches, and retain canonical result ordering across worker counts.

## 0.8.4 - 2026-11-03

- Align native C SRS+ I-piece half-turn kicks and Rust-to-C descriptors with
  the existing Rust search profile and the TETR.IO kick-table reference.
- Let PC score products select the supported full-CPU worker policy and make
  the minimum-score queue-visibility conflict editable instead of trapping it.
- Display inactive per-solution Build probability choices as inactive in PC
  and Build searches while preserving the draft for supported result modes.

## 0.8.3 - 2026-10-21

- Keep CTK3-to-Fumen document and solution comments page-local: pages without
  comments explicitly clear prior comments instead of inheriting them.
- Prepare tokenless CTK3 npm Trusted Publishing from the canonical accepted
  distribution, without rebuilding or invoking package lifecycle scripts.

## 0.8.2 - 2026-10-17

- Default PC search to CPU across CLI, Web, desktop and Discord ingress; keep
  explicit GPU implementations available without selecting or prewarming them
  from the PC GUI.
- Keep single-multiset PC requests such as a complete P7 bag on the existing
  streaming CPU producer with parallel exact verification instead of silently
  collapsing the complete solution family to one serial worker.
- Remove legal-board, conditioned reachability, PC4 Tablebase and exact asset
  management controls from the GUI without deleting engine assets or CLI tools.

## 0.8.1 - 2026-09-20

- Keep exact CPU search operational when browser WebGPU has no usable adapter,
  rejects discovery, or exceeds its bounded preparation deadline.
- Expose the full workspace navigation and connect mandatory solution selection
  to the main PC and Build Probability workspaces in Web and desktop.


- Added exact vertical-parity and modulo-four geometry rejection with exhaustive
  differential coverage for one- through six-line PC targets and nonempty
  initial fields, while keeping rule-specific legal-board pruning disabled.
- Returned the first exact canonical minimum set before lazy enumeration of
  later tied sets, with deterministic continuation, paging, copy, and Discord
  representative contracts.
- Improved distributed root scheduling, adaptive worker batches, work stealing,
  and tail metrics without changing canonical result order across worker counts.
- Restored CLI-owned PC and Build result semantics across Web, desktop, and
  Discord, including complete replay paths that use their replay materializer
  without incorrectly requiring a score reducer.
- Kept constrained Build probability, coverage, finesse, and B2B projections
  coherent after the authoritative solution set is reduced.
- Restored extended distributed B2B evidence, fully visible-seven finesse,
  exact failed-queue complements, bounded WASM session frames, and standalone
  GUI prerendering with bundled SSR inputs and same-volume hosted build roots.
- Clarified and validated Build source-sequence length in English, Korean, and
  Japanese, rejecting queues or source windows that cannot supply the target.
- Hardened SRS-X and multi-surface target-frame parity while preserving the
  established command redesign and the shared CLI compiler as product authority.
- Added fail-closed PC4 generation, transport, and structural-audit foundations;
  unqualified profile targets remain unavailable and cannot mint release
  authority before whole-domain completeness and offline exact parity exist.

## 0.8.0 - 2026-09-05

- Retained complete, identity-checked source coverage for native parallel score
  portfolios instead of incorrectly marking their producer evidence incomplete.
- Fixed valid all-failure pattern aggregates being rejected by floating-point
  summation at the unit-probability boundary, including two-piece standard-bag
  tiling-only Build results; malformed weights still fail closed.
- Kept minimum-selection memory denials as executed, incomplete failures instead
  of incorrectly reporting an unsupported runtime after a completed search.
- Made the Linux CLI release smoke consume the accepted CTK3 renderer artifact
  and resolve it before compilation instead of failing after the native build.
- Enabled residual dual warm-start proposals in the shared minimum-cover engine
  after repeated same-binary comparisons, while retaining fresh checked-integer
  pruning certificates, exact first-canonical selection, and lazy later ties.
- Repaired canonical evidence test fixtures and Cloud diagnostic argument/log
  collection, with exact-source binding and isolated matched 4/8-worker profiles.
- Added actual typed product paths for all twelve Build v2 capabilities,
  including colored target and congruence generation, exact coverage
  portfolios, supplied-solution evaluation, probability, score, and B2B
  variants across CLI, WASM, Web, desktop, GUI, and Discord.
- Completed the remaining PC, Setup, and unordered no-hold spin-structure
  families with full-result authority, deterministic canonical identities,
  strict distinction between ordinary solution families and alternative
  optimal portfolios, and fail-closed incomplete-result handling.
- Restored the PC inverse lock-clear execution path across serial and browser
  worker modes so path, chance, minimum-cover, and complete solution families
  leave Geometry preparation, retain their typed results, and page every
  materialized field instead of exposing internal bitfield identifiers.
- Made the shared CLI command compiler the product-semantic authority for
  native CLI, Pages/WASM, desktop, and Discord adapters. The redesigned
  Discord slash, text, modal, localization, and help surface is preserved,
  while the simplified GUI no longer exposes PC save groups or best-save;
  those two capabilities remain available from CLI and Discord.
- Restored the v0.7.4 `pc.score` meaning: every normalized solution field is
  listed with its whole-universe average score, unsolved patterns contribute
  zero, and the overall score stays separate from score-optimal minimum-cover
  portfolios. Canonical ties use the smallest candidate ID and never use
  informational attack as a selector.
- Reused only the product-neutral pattern-universe, OR-union, probability,
  failure-count, and completeness aggregation primitives between PC and Build
  Probability. Build-only placement and objective semantics remain isolated,
  and option-generation/cache mismatches now fail closed instead of relabeling
  an earlier result.
- Hardened distributed PC and Build result admission: worker authorities are
  rebound to the coordinator's exact source, universe, and weight model before
  union; duplicate fields and non-zero bitset padding are rejected; and actual
  allocator capacity is re-authorized against the whole live-memory peak before
  external rows are read or populated.
- Added exact, restartable portfolio-alternative enumeration. GUI, Web, and
  desktop results page through every tied optimal portfolio; CLI exposes only
  explicit durable tie snapshots and continuation; Discord publishes the
  smallest canonical candidate only and exposes no tie metadata.
- Made maximum-score selection score-only. Attack remains an informational
  observation in equal-score traces and cannot affect eligibility, ranking,
  tie membership, canonical order, or Discord representative selection.
- Added complete native solution-set export in text, JSON, compact, CTK3, and
  Fumen forms with bounded streaming, full-family/portfolio preservation,
  exact byte contracts, and atomic no-overwrite publication.
- Added request-local board, piece, bag, rule, spin, and score profiles. Every
  accepted profile is bound into the executed query; unsupported, unverified,
  or incompatible profiles fail closed without ambient fallback.
- Added typed field and operation-document utilities for Fumen transforms,
  color normalization, mirroring, deterministic rendering, parity observation,
  sequence replay, and exact sequence-dependency languages while preserving
  page, operation, comment, garbage, and color identity.
- Aligned Pages Fumen rendering with Discord by showing normalized comments
  below the board, omitting empty garbage rows, and keeping mixed-page GIF
  dimensions stable for both comment panels and garbage rows.
- Consolidated the Windows local-service watchdog into one hidden, restartable
  owner that preserves healthy listeners on ports 4194 and 8790 and checks
  unavailable services at one-minute intervals without opening a console.
- Added durable native and browser delegation journals with acknowledged
  two-phase publication, hash-chained records, leases, fencing, recovery,
  quarantine, and explicit terminal ownership so partial or uncertain work is
  never presented as complete.
- Activated the v0.8 capability ledger and fieldwise Discord runtime
  projection, preserving legacy routes under their own result authority while
  keeping hidden diagnostics undiscoverable and advanced objectives scoped to
  their owning capabilities.
- Hardened release provenance around exact-source archives, release-freeze
  drift evidence, Pages accepted-SHA publication, zero-traffic Cloud Run
  candidates, Oracle rollback authority, command-catalog readback, annotated
  tags, and exactly three immutable release assets.
- Split canonical acceptance into six independent fail-closed leaves, retained
  single-owner test coverage, and added exact-source Windows product caches
  with a restore-only CLI reader and a single GUI writer.
- Added a read-only one-time capture bridge for the exact v0.7.4 legacy Pages
  deployment and durable recovery evidence for Discord workflows cancelled
  before any protected runtime promotion begins.

## 0.7.5 - 2026-08-20

- Hardened accepted-source export so Cloud Build and Oracle consume one
  verified commit-byte `.tar.gz`, rejecting line-ending or attribute rewrites,
  replacement refs, hidden helper drift, mode changes, unsafe symlinks, and
  Windows short-path and junction-alias mismatches.
- Corrected finite-source hold projection across WASM, distributed, native
  Rust, and C search paths, including occupied initial hold and terminal-held
  piece release, with an exact 18-solution cross-product contract.
- Rejected visible-seven minimum-cover requests consistently across CLI, Web,
  Desktop, Discord, and direct engine boundaries, while preserving incomplete
  minimum-cover evidence through B2B and zero-piece post-processing.
- Hardened CTK3 and Fumen decoding and export with common operation validation,
  bounded raw input and page counts, Unicode-compatible comments, and typed
  failures instead of silent truncation or output panics.
- Preserved workspace drafts across mode changes, established a single browser
  worker-capability authority, surfaced approximate or unavailable progress,
  aligned CPU-only warmup behavior, and improved mobile copy controls and
  clipboard fallback handling.
- Added exact queue-parser corpus parity, complete generic product help,
  canonical verified SRS-X descriptor/export parity, typed terminal-supply
  result metadata, and explicit full-future/oracle labeling for Build
  Probability results.
- Strengthened Discord and release provenance with a shared five-field product
  identity across CLI, WASM, Desktop, Cloud jobs, and Gateway; production
  remote-execution fail-closed checks; immutable exact-commit build contexts;
  zero-traffic tagged Cloud Run cutovers; an explicit downgrade-resistant
  v0.7.4 rollback authority that never fabricates missing runtime identity; and
  re-runnable accepted-SHA Pages and Release gates.

## 0.7.4 - 2026-08-12

- Unified PC, setup, build, damage, and spin search option normalization across
  Web, Desktop, and native request boundaries, with fail-closed validation for
  conflicting fallback, tiling, and inactive-mode settings.
- Fixed B2B-preservation coverage authority across serial, distributed, and
  WASM result paths, including strict-empty proofs, worker materialization, and
  compact/extended wire finalization.
- Added explicit CoverageSummary and solution-data availability states so
  uncalculated results, true zero-solution results, partial keys, and unavailable
  artifacts remain distinguishable on every public result surface.
- Aligned the curated Discord command catalog, localized public result kinds,
  packed native options, and Sfinder translators while removing raw command
  fallbacks outside the supported compatibility contract.

## 0.7.3 - 2026-08-10

- Localized Discord application commands and setup-search responses in Korean
  and English, added setup sorting, maximum setup pieces, queue visibility,
  next-cycle remainder, and setup-length controls, and aligned reverse,
  forward, setup, and Sfinder-compatible command deadlines with long-search
  progress notices.
- Replaced per-candidate setup representative-path searches with shared
  witness-pattern traversal, propagated cancellation through finalization,
  removed duplicate result caching, and accelerated visible-seven witness
  lookup while preserving the complete result set.
- Pruned setup observation languages to target-live branches, compacted
  observation-equivalent policy states, and parallelized native per-target
  visible-seven finalization with deterministic reports and bounded memory.
- Hardened forward search against queues beyond its cursor range and changed
  damage-trace reconstruction to cancellable iterative traversal without
  truncating paths.
- Precomputed spin-minimization operation keys to remove repeated sorting while
  preserving deterministic reports.
- Preserved non-numeric summary sentinels as valid JSON strings across CLI and
  scenario output, and made release smoke tests parse structured output instead
  of checking only process exit codes.

## 0.7.2 - 2026-08-09

- Treated finesse candidates whose active piece cannot occupy its exact spawn
  pose as normal build failures instead of distributed finalization errors.
- Rebuilt distributed coverage, solution coverage, solution sets, and finesse
  reports from only the surviving compact or extended finesse languages.
- Applied the same no-IHS spawn guard to Hold, fixed and pattern queue products,
  visible-seven policy reconstruction, representative paths, and projected
  standard-bag lookahead so serial and multi-worker results remain identical.

## 0.7.1 - 2026-08-09

- Added opt-in finesse input analysis to Build Probability and dedicated
  finesse search/score commands across the GUI, CLI, and Discord surfaces,
  including full-queue and visible-seven policy averages.
- Preserved exact colored CTK3 operation replay while presenting average
  inputs beside build probability and removing representative route text from
  user-facing results.
- Corrected B2B-preserving finesse movement so Soft Drop reaches any valid
  lower stop in one input, unreachable sky targets are pruned, and harmless
  placements prefer direct Hard Drop paths.
- Added compact and extended geometry-language annotations, fixed-queue and
  pattern witnesses, bounded multi-worker reconstruction, prepared C geometry
  snapshots, and complete profiling/provenance gates without changing the
  default non-finesse search path.

## 0.7.0 - 2026-08-06

- Added a clean-room Player workspace to the browser and Tauri products. It
  keeps a compact retained simulation and Canvas2D render state, uses the CTK
  palette, supports 48 hidden rows, and avoids rebuilding board state on every
  presentation frame.
- Added configurable Player handling, gravity and force-placement timing,
  kick/spin and scoring profiles, key bindings, garbage generation, clutch
  clears, unlimited hold, long explicit NEXT queues, and deterministic
  placement undo/redo. Resetting random play now advances to a fresh seven-bag
  rather than replaying the previous one.
- Embedded PC and setup finder entry points in the Player settings drawer. PC
  search distinguishes known seven-piece state from order-unknown bag residue,
  preserves field and hold provenance, and supports up to six rows; setup
  search is offered only for an empty locked field.
- Extended the shared product shell, navigation, page metadata, and English and
  Korean UI strings for the Player while retaining the existing CTK and search
  workspaces unchanged.
- Canonicalized compatible `$` and `>` command identities at the Discord
  boundary so recognized text commands use the same operational command name
  as their slash equivalent, including aliases and recoverable malformed
  argument forms, without retaining raw message text.
- Aligned native APDP support compilation with the WASM contract so inverse
  line-clear skeletons without a static support pair remain valid, preventing
  false failures in four-row packing and setup searches.

## 0.6.3 - 2026-08-05

- Consolidated Discord ingress behind one Gateway process and delegated heavy
  searches to the bounded Cloud Run job service, removing the extra relay hop.
  Private administration code, credentials, and deployment overlays remain
  excluded from the public source and release artifacts.
- Reworked Discord commands around localized English and Korean help, structured
  per-command Modals, CTK3/Fumen field inputs, permission-gated server and
  channel controls, and compatible ordinary-message commands. Improved command
  registration recovery so stale Discord command caches fail closed and refresh
  without exposing unrelated runtime details to users.
- Improved Discord CTK3 and GIF presentation with GUI-matched piece colors,
  connected garbage rendering, reply-based original-file retrieval, bounded
  attachment lifetimes, and consistent no-solution responses that omit
  unnecessary files.
- Added dedicated structural searches for T-Spins, T-Spin Minis, All-Mini(+),
  and All-Spin(+), together with additional forward-search command surfaces.
  Accelerated their shared traversal and result paths while retaining the
  existing highest-damage, general-spin, PC, build, and setup search semantics
  and exact pruning boundaries.
- Applied complete-row normalization once at search ingress so initially full
  rows are cleared before search and exported CTK3 results reflect the normalized
  field. Image rendering intentionally preserves the supplied rows rather than
  applying gameplay line clears.
- Extended the native CLI with the same bounded multi-worker execution contract
  used by the WASM runtime, including automatic allocation, explicit full-CPU
  use, and a hard cap at the logical processors available to the host.
- Improved the CTK GUI drawer with automatic tetromino color inference,
  discoverable color shortcuts, working `.ctk3` drag-and-drop and keyboard
  controls, up to 100 preview frames in either direction, and stable frame
  navigation that no longer shifts the surrounding page.
- Hardened the public operational boundary with resolved command and timing
  fields plus bounded diagnostic detail, while keeping credentials, private
  management policy, and administrator-only implementation outside public logs
  and release artifacts.

## 0.6.2 - 2026-08-02

- Fixed the Discord/Cloud Run worker-authority boundary so a single automatic
  session delegates the final worker count to the native Clearra hard limit
  while preserving the explicit full-CPU policy. This avoids forcing Node's
  affinity-visible count into a Rust runtime that reports a lower effective
  Linux parallelism limit; explicit and multi-session allocations remain
  bounded numeric requests.

## 0.6.1 - 2026-08-02

- Kept queued interaction deadlines and Discord REST request timeouts alive
  until their pending work settles, including under the Node.js 22 event-loop
  behavior used by the release workflow.

## 0.6.0 - 2026-08-02

- Added `/help` and structured Discord command inputs (`field`, `next`,
  `remaining`, and `scope`). Optional search settings now use one bounded,
  command-specific `key=value` allow-list instead of an unrestricted argv
  string. CTK3 is decoded directly through the npm package and is never
  re-encoded as Fumen; Fumen is decoded independently. Both formats require one
  static page and project every non-empty input color to canonical occupancy
  masks. `/cover` now accepts separate `base` and non-overlapping `target`
  delta fields plus `next`, then compiles to the existing build-probability
  request. The legacy raw CLI colored-Fumen cover boundary remains available.
- Made CTK3 the active Discord solution-document output. Generated tetrominoes
  retain piece colors and inherited initial occupancy is encoded as `G`; the
  Discord result path does not emit Fumen. These boundary changes do not alter
  PC/build engines or pruning. The discarded CTK input piece-identity,
  grey/colored pair, and multi-page cover designs must not be reapplied.
- Replaced the Discord `/clearra` and `/view` surface with individual represented
  Sfinder-compatible slash commands and made the direct signed Cloud Run
  interaction service the only active slash ingress. Oracle, ordinary-message
  commands, and image rendering remain disabled future proxy seams.
- Added bounded per-instance serial Clearra execution with queue-inclusive
  interaction deadlines, source-built Linux CLI packaging, local one-shot
  command registration, and a Tokyo (`asia-northeast1`) Cloud Run deployment
  contract: 0--4 instances, concurrency 1, 8 vCPUs/16 GiB per instance, CPU
  throttling disabled, and startup CPU boost enabled.
- Fixed both service-level and revision-level maximum instances at four so the
  platform's lower revision default cannot silently cap the service at three.
- Added `/health` as the Cloud Run-safe health endpoint while retaining
  `/healthz` only as a local compatibility alias because Cloud Run reserves
  some paths ending in `z`.
- Added a Windows PowerShell 5.1/7-compatible masked Discord command-registration
  wrapper and fail-fast credential diagnostics so unsupported `-MaskInput`
  syntax cannot silently leave `DISCORD_TOKEN` unset.
- Restored the Tauri desktop entry points for all six product tools and routed
  their forms through typed native requests instead of leaving the desktop on a
  solver-only surface.
- Unified worker allocation across native, browser, and bot hosts: automatic
  desktop work reserves one logical processor, explicit full-use and Discord or
  Linux hosts may use all logical processors, and every path is hard-capped at
  the processors visible to that host.
- Hardened browser and desktop worker lifecycles with bounded artifact waits,
  verifier heartbeats and watchdogs, terminal cleanup, and prewarm ownership so
  failed joins or stale workers cannot leave the five product flows loading
  indefinitely.
- Improved Setup execution and presentation with bounded parallel progress,
  lower duplicate-state memory pressure, stable path-detail ownership, and
  retained exact reachability and pruning rules.
- Hardened transient build and artifact-cache boundaries so repeated WASM,
  desktop, and benchmark runs reuse managed locations without accumulating
  stale generated output.
- Corrected Discord result completeness reporting to ignore inactive optional
  post-processing stages and propagated the configured output ceiling through
  the optional remote job seam.

## 0.5.1 - 2026-08-01

- Added native Sfinder-compatible command roles and a compact standalone PC
  solver page while retaining Clearra's exact search, queue grammar, and CTK3
  or Fumen result export.
- Added first-class `.ctk3` file encoding, decoding, downloading, attachment
  handling, and page-wide document paste routing across the npm package,
  browser GUI, and Clearrabot.
- Strengthened exact tiling identity, colored Fumen reconstruction, setup and
  BuildUp dependency handling, and worker execution contracts without enabling
  the optional tablebase or dependency analysis in bot searches.
- Added a slash-command-only Google Cloud Run adapter for Clearrabot with raw
  Discord Ed25519 request verification, immediate deferred responses, intent-0
  Gateway fallback, idempotent HTTP jobs, and a disabled-by-default relay
  boundary for future ordinary-message handling.

## 0.5.0 - 2026-08-01

- Added Clearrabot with native Clearra command execution, bounded per-session
  worker allocation, search timeouts, CTK3/Fumen detection, standalone GIF
  rendering, and direct or attachment-based viewer links.
- Added an explicit tiling-only objective across CLI, browser, desktop, and
  bot surfaces, including incompatible-option validation and a clear warning
  that geometric tilings may not be buildable.
- Added a compact paged tiling-solution store and tiling-only root workers so
  large result sets can be merged, paged, rendered, and exported without
  routing every candidate through BuildUp or retaining expanded wire records.
- Improved distributed WASM execution with bounded segmented results,
  fail-operational worker retries, terminal resource cleanup, and exact
  canonical merging that remains stable across worker completion order.
- Improved large CTK3/Fumen export and document loading, browser viewer query
  handling, lazy solution galleries, and user-facing progress reporting.
- Reused external build caches and overwrite-in-place transient artifact slots
  to prevent repeated builds and runtime comparisons from accumulating large
  local histories.

## 0.4.0 - 2026-07-31

- Added the compact, lossless CTK3 field-document format, CTK workspace,
  Fumen-compatible conversion API, comments, operations, multi-page documents,
  lazy decoding, and asynchronous large-result export.
- Prepared the public `ctk3` package with ESM, CommonJS, and TypeScript entry
  points plus compatibility tests and package documentation.
- Unified product progress and result surfaces, removed developer-only report
  details from the normal GUI, and added incremental solution loading and
  full-result copy controls.
- Improved setup candidate streaming, segmented worker completion, and
  forward-search parallel execution while retaining exact result identities.
- Distinguished user cancellation, forced termination, and runtime failure in
  browser WASM workers, and made every product search and export path release
  owned workers and buffers on terminal exit.

## 0.3.1 - 2026-07-30

- Replaced the setup-wide partial BuildUp graph with bounded candidate
  streaming, shared exact suffix coverage, compact representative solution
  reconstruction, and balanced multi-worker completion to reduce setup-search
  peak memory and long-tail execution without weakening exact coverage.
- Added exact setup residue support for one duplicated piece kind. The duplicate
  is derived as the initial hold while the bag round remains determined by the
  residue supply, and invalid duplicate combinations remain rejected.
- Made tablebase changes during an active browser search apply to the next job,
  preventing worker teardown and stalled searches when the control is toggled.
- Published browser WASM artifacts from a completed staging generation, with
  manifest-last atomic replacement, fresh-response retry, byte-length and
  SHA-256 verification, and build-time integrity checks to prevent truncated
  modules from reaching the runtime.

## 0.3.0 - 2026-07-29

- Added an opt-in compact PC4 tablebase for compatible empty 10x4 searches,
  with bounded artifact size, schema and digest validation, lazy browser
  loading, explicit CLI installation, exact-dead-only pruning, and exact-search
  fallback for every unknown or unsupported state.
- Corrected Setup Finder continuation coverage so each candidate retains its
  exact post-setup hold, queue, bag-boundary provenance, line-clear state, and
  complete PC solution family rather than substituting a fresh supply.
- Shared exact suffix and observation-language results across Setup candidates,
  preserved symmetric and multi-parent solution families, and connected the
  corrected path through single-worker, multi-worker, browser WASM, CLI,
  desktop host, reports, and on-demand PC solution rendering.
- Added an opt-in piece-dependency DAG for PC and Build Probability BuildUp.
  The beta path preserves every canonical multi-parent convergence, fails open
  to the baseline search when unavailable, and leaves kick-sensitive
  dependencies to the exact selected-rule reachability engine.
- Added SRS+ regression coverage for a T lock whose legal kick path depends on
  a previously placed J piece, preventing geometry-only dependency analysis
  from replacing exact kick-table reachability.
- Refined English and Korean product controls, responsive product-mode
  navigation, progress reporting, tablebase readiness, queue-visibility
  wording, and Setup result semantics without exposing implementation details.

## 0.2.7 - 2026-07-27

- Added Fumen as the default solution-copy format across PC, Setup, Build
  Probability, Maximum Damage, and Spin Finder results while retaining CTK as
  a user-selectable compact format and preserving piece colors in Fumen output.
- Removed the GUI's eight-piece pattern length policy from the forward-search
  CLI and shared execution engine, keeping the limit only in the browser GUI
  while fixed queues remain unrestricted.
- Removed the hidden 255-edge piece-language range failure exposed by
  `visible-7` searches, retaining compact indexing for ordinary nodes and using
  an exact sorted-edge fallback only for high-fanout nodes.
- Added regression coverage for long forward-search patterns and high-fanout
  piece languages, including the eight-piece visible-queue product path.

## 0.2.6 - 2026-07-27

- Added an exact `visible-7` future-queue knowledge policy for PC and Setup
  search while retaining the full-future Oracle as the compatibility default.
- Required queues with the same current hold and visible seven-piece prefix to
  choose one shared placement/hold action, with exact branching only when
  hidden pieces become visible.
- Connected queue knowledge through CLI, browser WASM, desktop host, GUI,
  continuation tokens, reports, documentation, and architecture validation.
- Kept hidden suffixes in the complete pattern universe, routed limited-
  observation searches through the required global language finalizer, and
  reported unsupported per-solution objectives without Oracle substitution.

## 0.2.5 - 2026-07-27

- Preserved a single explicit Setup Finder residue as the guaranteed leading
  supply prefix, with regression coverage from browser command parsing through
  the exact pattern transition.
- Canonicalized on-demand PC completion paths by exact placement set and
  deleted-row state, removing duplicate solutions that differed only in legal
  operation order while retaining genuinely distinct clear states.
- Clarified the probability distinction between a guaranteed one-piece residue
  and selecting the same piece from an unordered seven-piece residue.

## 0.2.4 - 2026-07-27

- Restored Queue-Based Setup Finder semantics so observed next-bag pieces are
  available to a setup without becoming mandatory locks or an exact terminal
  inventory.
- Added an independent next-cycle remaining-inventory constraint that can be
  combined with either shape-oracle or queue-based setup search without
  renormalizing the original pattern universe.
- Corrected setup Build, Joint, and Conditional probability aggregation by
  keeping same-board states with different concrete tilings, deleted rows, or
  placement depths independent through exact coverage evaluation.
- Added opaque exact-state setup identities so on-demand PC completion paths
  continue from the same fixed tiling measured by the selected setup card.
- Updated CLI, browser WASM, multi-worker transport, validation, documentation,
  and English/Korean GUI contracts for the corrected setup model.

## 0.2.3 - 2026-07-26

- Corrected Queue-Based Setup Finder semantics so the requested next-cycle
  remaining inventory constrains the exact terminal hold and bag suffix without
  forcing every observed piece into the setup or renormalizing its probability.
- Removed implicit occupied-hold expansion from the product UI while preserving
  explicit initial-hold analysis in the CLI with exact duplicate-piece and bag
  provenance validation.
- Added configurable one-through-ten-piece setup results and on-demand rendering
  of the actual PC completion placements from a selected setup.
- Added the exact Jstris 180 rule profile across Rust, C, WASM, CLI, Tauri, and
  browser controls: standard SRS quarter turns, ordered two-offset half turns
  for I/J/L/S/T/Z, and no O rotation transitions.
- Expanded executable reachability, wire identity, compact C ABI, browser WASM,
  validation, documentation, and English/Korean GUI coverage for the new rule
  and corrected setup contracts.

## 0.2.2 - 2026-07-26

- Added exact queue-based Setup Finder input, observed-piece consumption, and
  bag/hold provenance so visible QB pieces can participate in the setup without
  being silently reordered or left unconsumed.
- Added user-selectable setup length preferences and deterministic priority
  tie-breaks while preserving complete candidate counts, hashes, and exact
  build/joint probability semantics.
- Added on-demand all-solution expansion for a selected setup. The initial
  result remains compact; selecting a setup enumerates every distinct legal
  placement and hold path with exact backward PC liveness.
- Removed duplicate coverage traversal from selected-setup expansion, keeping
  measured runtime and browser memory within the release performance budget.
- Expanded CLI, browser WASM, Tauri host, validation, wire, documentation, and
  English/Korean GUI contracts for the complete Setup Finder feature set.

## 0.2.1 - 2026-07-26

- Corrected Setup Finder residue compilation so unordered remaining pieces,
  explicit initial hold, bag epoch, and cycle boundaries retain their exact
  supply semantics.
- Added automatic cycle derivation, exact hold-slack handling, and the
  seventh-cycle bag-reset policy without treating residue input as a fixed
  queue.
- Added All, Build Probability First, and PC Probability First setup candidate
  views across CLI, browser WASM, desktop host, and the English/Korean GUI,
  while keeping full candidate counts and hashes independent of presentation.
- Preserved complete setup placement replay in result boards and kept serial
  and segmented multi-worker ordering, limits, and wire transport equivalent.
- Expanded exact setup regressions for IOTS residue, initial hold, cycle
  boundaries, candidate ranking, and parallel result merging.

## 0.2.0 - 2026-07-26

- Added the exact 4-line Setup Finder product path, deriving buildable partial
  setups from inverse lock-clear geometry families instead of synthetic shelf
  placements or per-solution continuation searches.
- Added residue and initial-hold condition compilation, exact build/joint/
  conditional pattern coverage, representative setup boards, and complete
  setup reports across CLI, browser WASM, and desktop request surfaces.
- Added segmented multi-worker setup evaluation with canonical result merging,
  cooperative progress and cancellation, bounded worker memory accounting, and
  a serial fallback for small searches.
- Connected the Setup Finder workspace between PC Search and Build Probability
  with English and Korean controls, validation, result rendering, and stable
  query semantics.
- Improved inverse geometry and reachability reuse while preserving exact
  candidate, coverage, hold, kick, and line-clear identities.
- Parallelized browser verifier prewarm, overlapped CPU and GPU preparation,
  reused the warmed worker pool for the first search, and removed a WASM timing
  trap from WebGPU initialization.

## 0.1.5 - 2026-07-25

- Corrected finite fixed and pattern queue handling so an exact terminal held
  piece can be released without inventing an unknown standard-bag draw.
- Kept terminal hold projection separate from standard-bag complement
  projection throughout BuildUp, coverage, replay, spin, and scoring paths.
- Restricted witness-only BuildUp verification to a single concrete pattern,
  preventing a representative witness from hiding solutions in grouped queue
  languages.
- Added exact WASM regression coverage for the finite `[LOJ]!` build
  probability case and preserved complete count and probability reporting.

## 0.1.4 - 2026-07-24

- Extended the selected-spin-profile B2B preservation policy to PC and build
  probability searches, including exact single- and multi-worker WASM paths.
- Added Guideline and Jstris Ultra score tables behind the shared score-profile
  contract and connected score selection through CLI, WASM, and GUI requests.
- Preserved command, queue pattern, initial hold, kick rule, spin profile, and
  score profile identities across browser and Tauri request normalization.
- Fixed initial-hold scenario compilation, exact spin-aware BuildUp filtering,
  and unsupported kick-profile handling without weakening PC existence search.
- Added clearer initial-hold guidance and corrected build-search control
  spacing in the English and Korean GUI.

## 0.1.3 - 2026-07-23

- Added an optional B2B-preserving line-clear policy to forward damage and
  spin searches.
- When enabled, the search accepts only perfect clears, Quads, and spins
  recognized by the selected spin profile while retaining zero-line placements.
- Connected the policy to browser commands, English and Korean GUI controls,
  and exact single- and multi-worker WASM execution.

## 0.1.2 - 2026-07-23

- Preserved the held piece after the visible queue is exhausted so forward
  damage and spin searches enumerate legal hold continuations.
- Separated regular All-Spin and All-Spin+ awards from All-Mini profiles and
  restored regular non-T spin damage without changing SRS+ kick behavior.
- Added exact and minimum cleared-line requirements to Spin Finder, including
  `N+` command syntax, complete continuation search, multi-worker transport,
  and stable numeric selection in the English and Korean GUI.

## 0.1.1 - 2026-07-23

- Added GitHub Pages delivery for the WASM GUI and tag-owned standalone Linux
  CLI, Windows CLI, and Windows SvelteKit/Tauri GUI executables. GitHub's
  release-asset digest replaces duplicate checksum sidecars.
- Routed CLI, desktop, and WASM requests through the typed `AppRequest` /
  `AppResponse` application boundary and canonical `SearchProblem` compiler.
- Connected product search to C Geometry Skeleton Exact Cover, host reduction, and C
  BuildUp BFS with PieceSource and HoldAutomaton supply verification.
- Enforced candidate identity, pattern-specific BuildUp coverage, PatternBitSet
  union probability, proof-authorized pruning, and incomplete resource reports.
- Made native-core unavailability explicit as `E_NATIVE_CORE_UNAVAILABLE`;
  product requests no longer synthesize fixture candidates, traces, or complete
  resource reports.
- Separated search and PostProcess ownership for replay, spin interpretation,
  score matrices, rendering, and backend trust reporting.
- Reduced the desktop product to the Tauri -> `clearra-gui-host` -> `clearra-app`
  route and kept unsupported native GPU capabilities explicit.
- Completed desktop async jobs with ordered event batches, cooperative native
  cancellation, terminal worker cleanup, and consecutive-job reuse.
- Consolidated Cargo tasks onto one external target tree and added a dynamic
  Windows UMCI preflight that blocks unsupported Tauri compilation before a
  generated build-script can trigger application-control denial.
- Routed GPU backend selection through the native C capability query, preserved
  device/kernel fallback reasons, and advanced the C ABI contract to version 16.
- Ranked GPU adapters into explicit Clearra product indices, reported physical
  vendor/device identity, and kept small automatic workloads on the measured
  CPU path until GPU startup and execution are benchmark-qualified.
- Batched compatible WebGPU packing families and added a worker-local exact
  BuildUp reachability cache whose collisions or allocation failures never
  authorize candidate removal.
- Made BuildUp root transitions demand-driven and included all concurrently
  retained BuildUp worker workspaces in product CPU-memory reports.
- Removed transition-era validators, task labels, helper names, and speculative
  stable ABI values from the current product surface.
- Kept decode-only support for version 1 `pc1` and `sc1` continuation tokens;
  current encoders emit version 2 tokens and the decoder remains outside the
  solver hot path.
