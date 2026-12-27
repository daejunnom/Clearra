// SRP rationale: execute the production Web pool and verifier entrypoint with
// actual WASM, optionally with signed assets. Node supplies isolated message transports,
// not an alternate solver, browser/OPFS proof or performance instrumentation.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFile, realpath } from 'node:fs/promises';
import { join } from 'node:path';
import { Worker } from 'node:worker_threads';
import { assertNoBuildLinks } from '../../../scripts/tools/clearra-build-policy.mjs';
import { installFileArtifactSurface } from './helpers/nodeVerifierRealm.mjs';
import { ClearraVerifierPool } from '../src/workers/ClearraVerifierPool.ts';
import { ClearraProductJobRunner } from '../src/workers/ClearraProductJobRunner.ts';
import { DistributedWasmJobRunner } from '../src/workers/DistributedWasmJobRunner.ts';
import { WasmJobRunner } from '../src/workers/WasmJobRunner.ts';
import { loadClearraWasmModule } from '../src/workers/clearraWasmRuntime.ts';
import { DurableDelegationAuthority, MemoryDelegationJournal }
  from '../src/workers/DurableDelegationJournal.ts';
import { buildWorkspaceCommand, createDefaultWorkspaceRequest }
  from '../../../packages/clearra-ui/src/lib/workspace/solverWorkspaceModel.ts';
import { loadCoveragePortfolioExactPage, validateProductResultPayload, validateSolutionSetArtifactPayload }
  from '../../../packages/clearra-ui/src/lib/workspace/productResultPager.ts';
import { tryCreateCoveragePortfolioExportKeySource }
  from '../../../packages/clearra-ui/src/lib/workspace/coveragePortfolioExportSource.ts';
import { encodeSolutionKeySourceForClipboard }
  from '../../../packages/clearra-ui/src/lib/workspace/solutionExportAsync.ts';
import { decodeCtk3 }
  from '../../../packages/clearra-ui/src/lib/workspace/ctk3Codec.ts';
import { encodeCtkSolutionKeySegment, parseSolutionKey, solutionPageToCtk3Page }
  from '../../../packages/clearra-ui/src/lib/workspace/solutionExport.ts';

const profiles = ['srs', 'srs-plus', 'srs-x', 'jstris-180', 'no-kick'];
const counts = [245, 246, 289, 246, 175];
const caps = { logicalProcessorCount: 4, webGpuAvailable: false, crossOriginIsolated: false,
  transferByteCap: 64 * 1024 * 1024, productRetentionByteCap: 128 * 1024 * 1024 };
const withoutAccelerators = process.argv[2] === '--without-accelerators';
const fullHeightInput = process.env.CLEARRA_REAL_FULL_HEIGHT_INPUT;
assert.ok(fullHeightInput, 'the launcher must bind the tracked full-height input before bundling');
assertNoBuildLinks(fullHeightInput);
assert.equal(await realpath(fullHeightInput), fullHeightInput);
const extendedRows = (await readFile(fullHeightInput, 'utf8'))
  .split(/\r?\n/u).filter(line => line && !line.startsWith('#'));
const wasmRoot = await realpath(process.env.CLEARRA_REAL_ACCELERATOR_WASM_DIR);
const assetRoot = withoutAccelerators ? null : await realpath(process.env.CLEARRA_SIGNED_CONDITIONED_SMOKE_DIR);
assertNoBuildLinks(join(wasmRoot, 'clearra_wasm.manifest.json'));
const manifest = JSON.parse(await readFile(join(wasmRoot, 'clearra_wasm.manifest.json'), 'utf8'));
assert.match(process.env.CLEARRA_SOURCE_COMMIT ?? '', /^[0-9a-f]{40}$/u);
assert.equal(manifest.build.runtime_identity.source_commit, process.env.CLEARRA_SOURCE_COMMIT);
assert.equal(manifest.build.runtime_identity.engine_build_id, process.env.CLEARRA_SOURCE_COMMIT);
for (const [entry, suffix] of [[manifest.bindings, 'js'], [manifest.wasm, 'wasm']]) {
  assert.match(entry.path, new RegExp(`^clearra_wasm(?:_bg)?\\.[0-9a-f]{24}\\.${suffix}$`, 'u'));
  assertNoBuildLinks(join(wasmRoot, entry.path));
  const bytes = await readFile(join(wasmRoot, entry.path));
  assert.equal(bytes.length, entry.bytes);
  assert.equal(createHash('sha256').update(bytes).digest('hex'), entry.sha256);
}
installFileArtifactSurface(wasmRoot, [manifest.bindings.path, manifest.wasm.path]);
const wasm = await loadClearraWasmModule(undefined, caps);
const transports = [];
const verifierConsumes = () => transports.reduce((count, transport) =>
  count + transport.sent.filter(type => type === 'consume').length, 0);
let cancelOnConsume = null;
let nextPrewarmDelayMs = 0;
class NodeVerifierTransport {
  onmessage = null;
  onerror = null;
  listeners = new Map();
  sent = [];
  received = [];
  admitted = { legal: 0, relation: 0 };
  prewarmDelayMs = nextPrewarmDelayMs;
  prewarmTimer = null;
  constructor() {
    nextPrewarmDelayMs = 0;
    this.node = new Worker(process.env.CLEARRA_REAL_VERIFIER_BOOT, { workerData: {
      wasmRoot, artifacts: [manifest.bindings.path, manifest.wasm.path]
    } });
    this.node.on('message', data => {
      this.received.push(data.type);
      if (data.type === 'accelerator-synopsis-ready' && data.applied) this.admitted.legal++;
      if (data.type === 'accelerator-pack-ready' && data.applied) this.admitted.relation++;
      const event = { data };
      this.onmessage?.(event);
      for (const listener of this.listeners.get('message') ?? []) listener(event);
    });
    this.node.on('error', error => {
      const event = { message: error.message, error };
      this.onerror?.(event);
      for (const listener of this.listeners.get('error') ?? []) listener(event);
    });
    this.exited = new Promise(resolve => this.node.once('exit', resolve));
    transports.push(this);
  }
  addEventListener(type, listener) {
    const listeners = this.listeners.get(type) ?? new Set();
    listeners.add(listener); this.listeners.set(type, listeners);
  }
  removeEventListener(type, listener) { this.listeners.get(type)?.delete(listener); }
  postMessage(message, transfer = []) {
    if (message.type === 'accelerator-pack') {
      assert.ok(!('bytes' in message), 'a verifier must never receive a full relation pack');
      assert.ok(!message.seed || message.seed.byteLength <= 256 * 1024);
    }
    if (message.type === 'accelerator-synopsis') {
      assert.ok(!message.wire || message.wire.byteLength <= 256 * 1024);
    }
    this.sent.push(message.type);
    if (message.type === 'prewarm' && this.prewarmDelayMs > 0) {
      const delay = this.prewarmDelayMs;
      this.prewarmDelayMs = 0;
      // Delay only a transport's initialization, never the solver or a
      // resource grant. Faster peers must continue through the same pool.
      this.prewarmTimer = setTimeout(() => {
        this.prewarmTimer = null;
        this.node.postMessage(message, transfer);
      }, delay);
    } else {
      this.node.postMessage(message, transfer);
    }
    if (message.type === 'consume' && cancelOnConsume) {
      const cancel = cancelOnConsume; cancelOnConsume = null; queueMicrotask(cancel);
    }
  }
  terminate() {
    if (this.prewarmTimer !== null) clearTimeout(this.prewarmTimer);
    this.prewarmTimer = null;
    void this.node.terminate();
  }
}

const pool = new ClearraVerifierPool(() => new NodeVerifierTransport(), {
  initializationTimeoutMs: 60_000, requestStallTimeoutMs: 60_000, finishStallTimeoutMs: 60_000,
  delegationAuthority: await DurableDelegationAuthority.recover(new MemoryDelegationJournal())
});
let jobId = 1, jobs = 0, cancelledJobs = 0, exchanges = 0;
function result(terminal) {
  assert.equal(terminal.event, 'final_response', JSON.stringify(terminal));
  assert.equal(terminal.response.status, 'success');
  assert.deepEqual(terminal.response.runtime_identity, manifest.build.runtime_identity);
  const report = terminal.search_report;
  for (const field of ['solution_count_calculated', 'solution_set_materialized',
    'solution_keys_complete', 'coverage_calculated', 'probability_calculated',
    'probability_complete', 'count_complete']) assert.equal(report[field], true, field);
  assert.equal(report.normalized_solution_keys.length, report.unique_solution_count);
  assert.equal(new Set(report.normalized_solution_keys).size, report.unique_solution_count);
  return { keys: report.normalized_solution_keys, hash: report.normalized_solution_set_hash,
    covered: report.covered_pattern_count, total: report.total_possible_pattern_count,
    probability: report.coverage_probability, probabilities: report.solution_probabilities };
}
function assertVisibleSevenAuthority(terminal) {
  const fields = new Map(terminal.search_report.summary_fields);
  assert.equal(fields.get('queue_knowledge'), 'visible-7');
  assert.equal(fields.get('coverage_semantics'), 'visible-seven-policy');
  assert.equal(fields.get('observation_policy_evaluated'), 'true');
  const checks = fields.get('observation_policy_action_checks');
  assert.match(checks ?? '', /^[0-9]+$/u);
  assert.ok(BigInt(checks) > 0n, 'the global observation owner must evaluate the complete physical family');
}
function productProjection(terminal) {
  assert.equal(terminal.event, 'final_response', JSON.stringify(terminal));
  assert.equal(terminal.response.status, 'success', JSON.stringify(terminal.response.diagnostics));
  assert.deepEqual(terminal.response.runtime_identity, manifest.build.runtime_identity);
  const report = terminal.search_report;
  const kind = terminal.response.result?.kind;
  const fields = new Map(report.summary_fields);
  assert.equal(report.count_complete, true, 'the product source must be complete');
  const coverageOnly = kind === 'pc-failed-queue.v2' || kind === 'pc-probability.v2';
  const scoreProduct = ['pc-score-summary.v2', 'pc-fixed-score-witness.v2', 'pc-score-portfolio.v2'].includes(kind);
  if (coverageOnly) {
    // CoverageSummary proves the original queue universe, not a materialized
    // solution family. Requiring keys here would change the product contract.
    assert.equal(fields.get('search_output_policy'), 'coverage-summary');
    for (const field of ['solution_count_calculated', 'solution_set_materialized', 'solution_keys_complete']) {
      assert.equal(report[field], false, `${kind}/${field}`);
    }
    for (const field of ['coverage_calculated', 'probability_calculated', 'probability_complete']) {
      assert.equal(report[field], true, `${kind}/${field}`);
    }
    assert.deepEqual(report.normalized_solution_keys, []);
    assert.equal(terminal.response.solution_set_artifact ?? null, null);
    if (kind === 'pc-failed-queue.v2') assert.equal(fields.get('failed_queue_contract'), 'exact-coverage-complement');
  } else if (scoreProduct) {
    // App validates the complete score derivation under its parent lease, then
    // drops private Core keys/graphs. The typed public payload owns fields,
    // winners or the canonical minimum portfolio, not the raw search report.
    assert.ok(terminal.response.product_result_payload, `${kind}/public score authority`);
    for (const field of ['solution_count_calculated', 'solution_set_materialized', 'solution_keys_complete']) {
      assert.equal(report[field], false, `${kind}/private ${field}`);
    }
    assert.deepEqual(report.normalized_solution_keys, []);
  } else {
    assert.equal(report.solution_keys_complete, true, `${kind}/solution_keys_complete`);
  }
  if (terminal.response.product_result_payload) {
    assert.equal(validateProductResultPayload(terminal.response.product_result_payload), null,
      'the exact runtime product must be accepted by its production GUI payload boundary');
  }
  if (terminal.response.solution_set_artifact) {
    assert.equal(validateSolutionSetArtifactPayload(terminal.response.solution_set_artifact), null,
      'the exact runtime copy artifact must be accepted by the production GUI');
  }
  return {
    kind,
    coverageProduct: coverageOnly ? Object.fromEntries([...fields]
      .filter(([key]) => key === 'search_output_policy' || key === 'total_pattern_count' ||
        key === 'probability_complete' || key.startsWith('failed_'))
      .sort(([left], [right]) => left.localeCompare(right))) : null,
    product: terminal.response.product_result_payload ?? null,
    artifact: terminal.response.solution_set_artifact ?? null,
    keys: report.normalized_solution_keys,
    hash: report.normalized_solution_set_hash,
    count: report.unique_solution_count,
    total: coverageOnly ? report.total_possible_pattern_count : null,
    covered: report.covered_pattern_count,
    probability: report.coverage_probability
  };
}
function assertFixedQueueCoverage(projection, kind, missedQueue, label) {
  const covered = missedQueue === null ? 1 : 0;
  assert.equal(projection.kind, kind, label);
  assert.equal(projection.total, '1', label);
  assert.equal(projection.covered, covered, label);
  assert.equal(projection.probability, String(covered), label);
  if (kind === 'pc-failed-queue.v2') {
    const fields = projection.coverageProduct;
    assert.equal(fields.failed_pattern_count, String(1 - covered), label);
    assert.equal(Number(fields.failed_queue_probability), 1 - covered, label);
    assert.equal(fields.failed_pattern_count_complete, 'true', label);
    assert.equal(fields.failed_pattern_examples_truncated, 'false', label);
    assert.equal(fields.failed_pattern_0 ?? null, missedQueue, label);
  }
}
async function productProjectionWithLazyCopy(terminal) {
  const projection = productProjection(terminal);
  if (projection.kind !== 'pc-score-portfolio.v2') return projection;
  // Completion deliberately publishes no CTK3 artifact. Exercise the same
  // retained page source and whole-alternative export adapter as the GUI,
  // without restoring encoding to the solver or borrowing private Core keys.
  assert.equal(projection.artifact, null, 'score portfolio completion must keep copy lazy');
  assert.equal(wasm.product_page_available(), true, 'the actual WASM page owner must remain live');
  const payload = projection.product.content.payload;
  assert.equal(payload.page_handle_available, true);
  const { set_contract: _, page_handle_available: __, ...referencePage } = payload;
  const isCurrent = () => wasm.product_page_available();
  const loadMemberPage = async (alternative, member, _signal, maximumWorkSteps = 10_000) =>
    wasm.product_page_get(alternative, member, maximumWorkSteps);
  const initialPage = await loadCoveragePortfolioExactPage({
    loadMemberPage,
    alternativeIndex: payload.alternative_index,
    memberPageNumber: '1',
    isCurrent,
    expectation: {
      setIdentitySha256: payload.set_identity_sha256,
      candidateMapSha256: payload.candidate_map_sha256,
      alternativeIndex: payload.alternative_index,
      memberPageNumber: '1',
      referencePage,
      requireSameAlternativeMetadata: true
    }
  });
  assert.ok(initialPage, 'the canonical portfolio must replay through the actual page owner');
  const activation = tryCreateCoveragePortfolioExportKeySource({ initialPage, loadMemberPage, isCurrent });
  assert.equal(activation.error, null);
  assert.ok(activation.keySource, 'the nonempty score portfolio must expose its whole-set copy source');
  projection.lazyCopy = {
    keyCount: activation.keySource.keyCount,
    keys: await activation.keySource.readKeys(0, activation.keySource.keyCount),
    ctk3: await encodeSolutionKeySourceForClipboard(activation.keySource, 'ctk')
  };
  return projection;
}
function assertFullHeightScoreReadback(projection, expectedKeys) {
  // These small tracked fixtures have exactly one concrete source field.
  // Compare the public score owner with the independently executed ordinary
  // SRS+ family so equal serial/distributed omissions cannot pass this smoke.
  assert.equal(expectedKeys.length, 1);
  const payload = projection.product;
  const publicResult = payload.content.payload;
  switch (projection.kind) {
    case 'pc-score-summary.v2':
      assert.equal(payload.contract, 'pc.score');
      assert.equal(payload.content.payload_kind, 'pc-score-field-summary');
      assert.equal(publicResult.complete, true);
      assert.deepEqual(publicResult.fields.map(field => field.normalized_field_key), expectedKeys);
      assert.equal(publicResult.solution_field_count, expectedKeys.length.toString());
      assert.equal(publicResult.materialized_pattern_count, '1');
      assert.equal(publicResult.scored_pattern_count, '1');
      assert.equal(publicResult.failed_pc_pattern_count, '0');
      // Scores are decimal text at the Rust/GUI wire boundary. Validate that
      // type before parsing; never treat a missing/null value as numeric zero.
      assert.equal(typeof publicResult.overall_score, 'string');
      assert.ok(publicResult.overall_score.length > 0);
      assert.ok(Number.isFinite(Number(publicResult.overall_score)));
      for (const field of publicResult.fields) {
        assert.equal(field.score_complete, true);
        assert.equal(field.pattern_count, publicResult.materialized_pattern_count);
        assert.equal(typeof field.average_score, 'string');
        assert.ok(field.average_score.length > 0);
        assert.ok(Number.isFinite(Number(field.average_score)));
      }
      break;
    case 'pc-fixed-score-witness.v2':
      assert.equal(payload.contract, 'pc.score-finder');
      assert.equal(payload.content.payload_kind, 'score-pattern-winner-family');
      assert.equal(publicResult.canonical_selection, 'smallest-canonical-candidate-id');
      assert.equal(publicResult.equality, 'score-only-attack-informational');
      assert.equal(publicResult.canonical_winner.candidate_id, '1');
      assert.deepEqual([...new Set(publicResult.winners.map(winner => winner.normalized_solution_key))], expectedKeys);
      break;
    case 'pc-score-portfolio.v2': {
      assert.equal(payload.contract, 'pc.score-minimals');
      assert.equal(payload.content.payload_kind, 'coverage-portfolio');
      assert.equal(publicResult.alternative_index, '1');
      assert.equal(publicResult.optimal_cardinality, '1');
      assert.equal(publicResult.total_member_pages, '1');
      assert.deepEqual(publicResult.members.map(member => member.normalized_solution_key), expectedKeys);
      assert.equal(projection.artifact, null, 'copy must not be encoded on product completion');
      assert.equal(projection.lazyCopy.keyCount, publicResult.members.length);
      assert.deepEqual(projection.lazyCopy.keys, expectedKeys);
      const decoded = decodeCtk3(projection.lazyCopy.ctk3);
      assert.equal(decoded.pages.length, publicResult.members.length);
      assert.deepEqual(decoded.pages, expectedKeys.map(key => {
        const page = parseSolutionKey(key);
        assert.ok(page, 'the independent full-height source must be exportable');
        return solutionPageToCtk3Page(page);
      }), 'lazy GUI copy must contain the complete canonical field, including rows above 6L');
      break;
    }
    default: assert.fail(`unreviewed score readback: ${projection.kind}`);
  }
}
function command(profile, workers, legal, relation, input = 'existing') {
  const args = input === 'existing'
    ? '--board-mask 0x3c0f03c0f --pieces 6 --patterns P7 --hold empty'
    : '--board-mask 0 --pieces 10 --queue IIOOOIIOOO --no-hold';
  return `clearra pc --lines 4 --height 4 ${args} --objective unique --count unique ` +
    `--solution-probabilities --backend cpu --workers ${workers} --rule ${profile} --no-tablebase ` +
    (legal ? '--legal-board ' : '--no-legal-board ') +
    (relation ? '--conditioned-reachability' : '--no-conditioned-reachability');
}
async function assets(profile, legal, relation) {
  assert.notEqual(assetRoot, null, 'the signed asset matrix is not part of the asset-free mode');
  for (const kind of [0, 1]) wasm.accelerator_remove(kind, profile);
  let synopsis = null, pack = null;
  for (const [kind, enabled] of [[0, legal], [1, relation]]) {
    if (!enabled) continue;
    const plan = wasm.accelerator_catalog(kind, profile);
    assert.equal(plan.state, 'qualified');
    const name = kind === 0 ? `legal-board-${profiles[profile]}-v2.cllb`
      : `conditioned-${profiles[profile]}.cllr`;
    assertNoBuildLinks(join(assetRoot, name));
    const bytes = await readFile(join(assetRoot, name));
    assert.equal(bytes.length, plan.payload_bytes);
    assert.equal(createHash('sha256').update(bytes).digest('hex'), plan.payload_identity);
    wasm.accelerator_admit(kind, profile,
      bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength), true);
    if (kind === 0) synopsis = { profile, wire: wasm.accelerator_export_negative_synopsis(profile, 256 * 1024), maximumPeers: 3 };
    else pack = { profile, seed: wasm.accelerator_peer_seed(profile), reservedBytes: 1024 * 1024,
      maximumPeers: 3, identity: `${plan.catalog_identity}:${plan.generation}:${plan.payload_identity}`,
      answerQueries: wire => { exchanges++; return wasm.accelerator_peer_answer(profile, wire); } };
  }
  return { synopsis, pack };
}
async function distributed(text, activated, {
  cancel = false, expectedRootTasks = false, expectedFullHeight = false,
  expectedStreamingPc = false, expectedVisibleSeven = false, expectedWorkerCount = 3,
  projectTerminal = result, onEvent = () => {}
} = {}) {
  const admissions = () => transports.reduce((sum, transport) => ({
    legal: sum.legal + transport.admitted.legal, relation: sum.relation + transport.admitted.relation
  }), { legal: 0, relation: 0 });
  const before = admissions();
  const runner = new DistributedWasmJobRunner(wasm, jobId++, '', caps, pool,
    undefined, undefined, 'auto', activated.synopsis, activated.pack);
  try {
    await runner.acquire();
    const plan = await runner.prepare(text);
    assert.equal(plan.mode, 'cpu-multi', 'a serial or ready fallback is not a pool proof');
    assert.equal(plan.workerCount, expectedWorkerCount);
    if (expectedRootTasks) assert.equal(plan.rootTaskParallel, true,
      'the requested root-partition product must exercise its actual root producer');
    if (expectedRootTasks) assert.equal(plan.verificationRequired, true,
      'root-partition products must execute their actual remote worker');
    if (expectedStreamingPc) {
      assert.equal(plan.rootTaskParallel, false,
        'a streaming PC job must not transfer natural multiset roots');
      assert.equal(plan.verificationRequired, true,
        'a streaming PC family must still cross the actual remote verifier boundary');
    }
    if (expectedFullHeight) {
      assert.equal(plan.rootTaskParallel, false, 'full-height streams are not compact natural-root packets');
      assert.equal(plan.verificationRequired, true, 'full-height BuildUp must use the actual remote verifier');
    }
    if (cancel) cancelOnConsume = () => runner.cancel();
    const execution = runner.run(text, plan, onEvent);
    if (cancel) {
      // The production runner rejects on cancellation; clearraWorker owns the
      // public cancelled event. Do not fabricate that presenter event here.
      await assert.rejects(execution, /distributed.*(?:cancelled|disposed|terminated)/u);
      assert.equal(cancelOnConsume, null, 'cancel must happen after a real remote consume was posted');
      jobs++;
      cancelledJobs++;
      return null;
    }
    const terminal = await execution;
    jobs++;
    const after = admissions();
    if (activated.synopsis) assert.ok(after.legal > before.legal, 'real synopsis admission must not silently fall back');
    if (activated.pack) assert.ok(after.relation > before.relation, 'real relation admission must not silently fall back');
    if (expectedVisibleSeven) assertVisibleSevenAuthority(terminal);
    return await projectTerminal(terminal);
  } finally { cancelOnConsume = null; runner.dispose(); }
}

async function guaranteedFieldWorkers() {
  // Vertical I in the gap makes a non-perfect ordinary single. Toggle
  // the policy in the same pool to catch stale worker initialization.
  const single = '--board-mask 0x3fe --queue III --no-hold --spin-profile t-spins';
  const counts = [];
  for (const options of [
    single, `${single} --preserve-b2b`, single,
    '--board-mask 0 --queue III --hold --spin-profile all-mini-plus',
    '--board-mask 0x21000a5 --queue TTI --no-hold --spin-profile all-mini-plus --preserve-b2b',
    // Three open rows. Force second-lock partitioning and overlapping witnesses.
    '--board-mask 0x1fe7f9fe7f9fe7f9fe7f9fe7f9fe7f9fe7f9fe7f9fe7f9fe7f9fe --queue OOOOO --no-hold --spin-profile all-mini-plus'
  ]) {
    const base = `clearra damage --guarantee build --guarantee-depth within --rule srs-plus ${options}`;
    const baseline = await new WasmJobRunner(wasm).run(`${base} --workers 1`, () => {});
    assert.equal(baseline.response.status, 'success');
    assert.ok(baseline.search_report.forward_outcomes.length > 0);
    const snapshots = [];
    const before = transports.map(t => t.sent.length);
    const actual = await distributed(`${base} --auto-workers 3`, { synopsis: null, pack: null }, {
      expectedRootTasks: true,
      projectTerminal: terminal => terminal.search_report,
      onEvent(event) {
        const snapshot = event.progress?.telemetry;
        if (snapshot?.execution_mode === 'distributed') snapshots.push(snapshot);
      }
    });
    const participants = transports.filter((t, i) => t.sent.slice(before[i] ?? 0).includes('consume')).length;
    assert.ok(participants > 0 && participants <= 3);
    assert.ok(snapshots.some(s => s.active_workers > 0 && s.exactness.active_workers && s.availability.active_workers));
    assert.ok(snapshots.every(s => s.worker_count === 3 && s.active_workers >= 0 && s.active_workers <= 3));
    assert.deepEqual(actual.forward_guarantee, baseline.search_report.forward_guarantee);
    assert.deepEqual(actual.forward_outcomes, baseline.search_report.forward_outcomes);
    if (options.startsWith(single)) counts.push(actual.forward_outcomes.length);
    console.log(`real_web_field_roots=passed fields=${actual.forward_outcomes.length} participants=${participants} peak_sample=${Math.max(...snapshots.map(s => s.active_workers))}`);
  }
  assert.equal(counts[0], counts[2]);
  assert.ok(counts[0] > counts[1]);
}

async function oneIProductWithoutAccelerators() {
  const base = 'clearra pc --lines 1 --height 1 --board-mask 0x3f0 --pieces 1 --queue I --no-hold ' +
    '--rule srs-plus --objective unique --count unique --queue-knowledge oracle --backend cpu ' +
    '--no-tablebase --no-legal-board --no-conditioned-reachability';
  const serial = await new ClearraProductJobRunner(wasm, jobId++, '', caps)
    .run(`${base} --workers 1`, () => {});
  assert.equal(serial.response.result?.kind, 'pc-scenario');
  assert.equal(serial.search_report.workers_used, 1);
  const baseline = result(serial);
  assert.deepEqual(baseline.keys, ['ctk1|initial=00000000000003f0|placements=I:000000000000000f']);
  assert.equal(baseline.covered, 1);
  assert.equal(baseline.total, '1');
  assert.equal(baseline.probability, '1');
  // The fixed queue is not a natural-bag root task. Its one candidate is
  // enough to exercise the coordinator plus one real verifier realm.
  const before = verifierConsumes();
  const actual = await distributed(`${base} --workers 2`, { synopsis: null, pack: null }, {
    expectedStreamingPc: true, expectedWorkerCount: 2, projectTerminal: terminal => {
      assert.equal(terminal.response.result?.kind, 'pc-scenario');
      assert.equal(terminal.search_report.workers_used, 2);
      return result(terminal);
    }
  });
  assert.deepEqual(actual, baseline);
  assert.ok(verifierConsumes() > before, 'the one-I candidate must reach a real verifier');
  console.log('real_web_one_i_cpu=passed workers_requested=2 workers_used=2 solutions=1');
}

async function extendedBuildProductWithoutAccelerators() {
  // Match the Rust distributed Build regression: one horizontal I rests on
  // four filled columns. The target itself is above bit 64, so preparation
  // cannot reduce a nominally tall but empty field into the compact frame.
  for (const [height, baseHex, targetHex] of [
    [8, 'f03c0f03c0f03c0f', '3c00000000000000000'],
    [10, 'f03c0f03c0f03c0f03c0f', '3c0000000000000000000000']
  ]) {
    assert.ok(BigInt(`0x${targetHex}`) > 0xffffffffffffffffn);
    const base = `clearra build-probability --base-mask 0x${baseHex} ` +
      `--target-mask 0x${targetHex} --height ${height} --queue I --source-pieces 1 ` +
      '--no-hold --queue-knowledge oracle --aggregate buildability ' +
      '--result-mode all-solutions --rule srs-plus --backend cpu --no-backend-fallback';
    const projectBuild = (terminal, workers) => {
      const projection = result(terminal);
      assert.equal(terminal.response.result?.kind, 'build-probability');
      assert.equal(terminal.search_report.workers_used, workers);
      return projection;
    };
    const baseline = projectBuild(await new WasmJobRunner(wasm).run(
      `${base} --workers 1`, () => {}), 1);
    assert.deepEqual(baseline.keys, [
      `ctk2|height=${height}|initial=${baseHex.padStart(64, '0')}|placements=I:${targetHex.padStart(64, '0')}`
    ], 'the complete Build result must retain the actual high-row target');
    assert.equal(baseline.covered, 1);
    assert.equal(baseline.total, '1');
    assert.equal(baseline.probability, '1');
    const before = verifierConsumes();
    const actual = await distributed(`${base} --workers 2`, { synopsis: null, pack: null }, {
      expectedFullHeight: true,
      expectedWorkerCount: 2,
      projectTerminal: terminal => projectBuild(terminal, 2)
    });
    assert.deepEqual(actual, baseline, `extended Build all-solutions height=${height}`);
    assert.ok(verifierConsumes() > before,
      'an extended Build candidate must cross the actual production Worker transport');
    console.log(`real_web_extended_build_all_solutions=passed height=${height} workers_requested=2 workers_used=2 solutions=1`);
  }
}

async function extendedBuildTilingWithoutAccelerators() {
  // Tiling materializes geometry only. Its high-row producer must cross the
  // real pool without claiming Build verification or queue coverage.
  const projectTiling = (terminal, workers) => {
    assert.equal(terminal.event, 'final_response', JSON.stringify(terminal));
    assert.equal(terminal.response.status, 'success', JSON.stringify(terminal.response.diagnostics));
    assert.deepEqual(terminal.response.runtime_identity, manifest.build.runtime_identity);
    assert.equal(terminal.response.result?.kind, 'build-probability');
    const report = terminal.search_report;
    assert.equal(report.workers_used, workers);
    if (workers > 1) assert.equal(report.cpu_parallel_execution, true);
    for (const field of ['solution_count_calculated', 'solution_set_materialized',
      'solution_keys_complete', 'count_complete']) assert.equal(report[field], true, field);
    for (const field of ['buildability_verified', 'coverage_calculated',
      'probability_calculated', 'probability_complete']) assert.equal(report[field], false, field);
    assert.equal(report.unique_solution_count, 1);
    assert.equal(report.covered_pattern_count, 0);
    assert.equal(report.coverage_probability, 'not-calculated');
    assert.equal(report.total_build_order_nodes, 0);
    assert.equal(report.coverage_product_edge_checks, 0);
    return { keys: report.normalized_solution_keys, hash: report.normalized_solution_set_hash,
      count: report.unique_solution_count, covered: report.covered_pattern_count,
      probability: report.coverage_probability };
  };
  for (const [height, baseHex, targetHex] of [
    [8, 'f03c0f03c0f03c0f', '3c00000000000000000'],
    [10, 'f03c0f03c0f03c0f03c0f', '3c0000000000000000000000']
  ]) {
    assert.ok(BigInt(`0x${targetHex}`) > 0xffffffffffffffffn);
    const base = `clearra build-probability --base-mask 0x${baseHex} ` +
      `--target-mask 0x${targetHex} --height ${height} --queue I --source-pieces 1 ` +
      '--no-hold --queue-knowledge oracle --aggregate tiling ' +
      '--result-mode all-solutions --backend cpu --no-backend-fallback';
    const baseline = projectTiling(await new WasmJobRunner(wasm).run(
      `${base} --workers 1`, () => {}), 1);
    assert.deepEqual(baseline.keys, [
      `ctk2|height=${height}|initial=${baseHex.padStart(64, '0')}|placements=I:${targetHex.padStart(64, '0')}`
    ], 'the complete tiling result must retain the actual high-row target');
    const before = verifierConsumes();
    const actual = await distributed(`${base} --workers 2`, { synopsis: null, pack: null }, {
      expectedFullHeight: true,
      expectedWorkerCount: 2,
      projectTerminal: terminal => projectTiling(terminal, 2)
    });
    assert.deepEqual(actual, baseline, `extended Build tiling all-solutions height=${height}`);
    assert.ok(verifierConsumes() > before,
      'an extended Build tiling candidate must cross the actual production Worker transport');
    console.log(`real_web_extended_build_tiling=passed height=${height} workers_requested=2 workers_used=2 solutions=1`);
  }
}

async function signedAcceleratorCases() {
  for (let profile = 0; profile < profiles.length; profile++) {
    for (const input of ['existing', 'empty']) {
      await assets(profile, false, false);
      const baseline = result(await new WasmJobRunner(wasm).run(
        command(profiles[profile], 1, false, false, input), () => {}));
      assert.equal(baseline.keys.length, input === 'existing' ? counts[profile] : 159);
      for (const [legal, relation] of [[false, false], [true, false], [false, true], [true, true]]) {
        const activated = await assets(profile, legal, relation);
        const actual = await distributed(command(profiles[profile], 3, legal, relation, input), activated);
        assert.deepEqual(actual, baseline, `${profiles[profile]}/${input}/${legal}/${relation}`);
        console.log(`real_web_verifier_case=passed profile=${profiles[profile]} input=${input} legal=${legal} relation=${relation}`);
      }
    }
    for (const kind of [0, 1]) wasm.accelerator_remove(kind, profile);
  }
  const activated = await assets(1, true, true);
  await distributed(command('srs-plus', 3, true, true), activated, { cancel: true });
  // Browser Worker.terminate stops synchronously from the host's perspective;
  // Node's transport adapter has an asynchronous exit. Drain that owned boundary
  // before creating replacement transports, without altering solver scheduling.
  await Promise.all(transports.map(transport => transport.exited));
  for (const kind of [0, 1]) wasm.accelerator_remove(kind, 1);
  const restarted = await distributed(command('srs-plus', 3, false, false), { synopsis: null, pack: null });
  assert.equal(restarted.keys.length, 246);
  assert.ok(exchanges > 0, 'actual relation broker queries must be observed');
  const sent = transports.flatMap(transport => transport.sent);
  const received = transports.flatMap(transport => transport.received);
  for (const type of ['accelerator-pack', 'accelerator-synopsis', 'initialize', 'consume', 'finish', 'delegation-offer', 'delegation-run']) {
    assert.ok(sent.includes(type), `missing actual worker transport: ${type}`);
  }
  assert.ok(received.includes('conditioned-queries'));
  assert.ok(sent.includes('conditioned-reply'));
  assert.ok(received.includes('delegation-accepted'));
  console.log(`real_web_verifier_pool=passed profiles=5 completed=${jobs - cancelledJobs} cancelled=${cancelledJobs} relation_exchanges=${exchanges}`);
}

try {
  if (withoutAccelerators) {
    assert.deepEqual(extendedRows.map(row => row.split('\t')[0]),
      ['forced-7L', 'forced-8L', 'forced-12L', 'forced-24L']);
    await guaranteedFieldWorkers();
    await oneIProductWithoutAccelerators();
    await extendedBuildProductWithoutAccelerators();
    await extendedBuildTilingWithoutAccelerators();
  }
  // The older smoke always requested per-solution probabilities and therefore
  // bypassed the ordinary GUI's PcRoots producer entirely. Use real solver
  // results, reuse one pool, and vary readiness independently of input.
  const ordinaryText = command('srs-plus', 3, false, false)
    .replace('--solution-probabilities ', '');
  const ordinaryBaseline = result(await new WasmJobRunner(wasm).run(
    ordinaryText.replace('--workers 3', '--workers 1'), () => {}));
  assert.equal(ordinaryBaseline.keys.length, 246);
  for (let repeat = 0; repeat < 4; repeat++) {
    // Alternate a cold pool with warm reuse. The delayed peer can be retired
    // at the producer boundary; completed results may never be lost or hung.
    const delayedPrewarmMs = repeat === 2 ? 250 : 0;
    if (repeat % 2 === 0) {
      pool.cancel();
      await Promise.all(transports.map(transport => transport.exited));
      nextPrewarmDelayMs = delayedPrewarmMs;
    }
    const actual = await distributed(ordinaryText, { synopsis: null, pack: null }, { expectedRootTasks: true });
    assert.deepEqual(actual, ordinaryBaseline, `ordinary-root-repeat-${repeat}`);
    console.log(`real_web_pc_root_repeat=passed repeat=${repeat} delayed_prewarm=${delayedPrewarmMs}`);
  }
  nextPrewarmDelayMs = 0;
  await distributed(ordinaryText, { synopsis: null, pack: null }, { cancel: true, expectedRootTasks: true });
  await Promise.all(transports.map(transport => transport.exited));
  const restartedOrdinary = await distributed(ordinaryText, { synopsis: null, pack: null }, { expectedRootTasks: true });
  assert.deepEqual(restartedOrdinary, ordinaryBaseline, 'a cancelled ordinary root job cannot contaminate its replacement');
  console.log('real_web_pc_root_cancel_restart=passed');

  // This user field needs all seven P7 pieces. Unlike the six-piece fixture
  // above, its multiset domain has only one root. Exercise the GUI command
  // builder, then the real independently initialized Web verifier transports.
  const singleBagRequest = { ...createDefaultWorkspaceRequest(), lines: 4,
    boardMask: 0x30080f67n, queue: 'P7', workers: 3,
    legalBoardEnabled: false, conditionedReachabilityEnabled: false };
  const singleBagText = buildWorkspaceCommand(singleBagRequest);
  assert.match(singleBagText, /--backend cpu(?:\s|$)/u,
    'the GUI command must select CPU without inheriting automatic GPU selection');
  const singleBagBaseline = result(await new WasmJobRunner(wasm).run(
    buildWorkspaceCommand({ ...singleBagRequest, workers: 1 }), () => {}));
  assert.equal(singleBagBaseline.keys.length, 22);
  for (let repeat = 0; repeat < 3; repeat++) {
    if (repeat === 1) {
      pool.cancel();
      await Promise.all(transports.map(transport => transport.exited));
      nextPrewarmDelayMs = 250;
    }
    const sentBefore = transports.reduce((sum, transport) =>
      sum + transport.sent.filter(type => type === 'consume').length, 0);
    const actual = await distributed(singleBagText, { synopsis: null, pack: null },
      { expectedStreamingPc: true });
    assert.deepEqual(actual, singleBagBaseline, `complete-bag-stream-repeat-${repeat}`);
    const sentAfter = transports.reduce((sum, transport) =>
      sum + transport.sent.filter(type => type === 'consume').length, 0);
    assert.ok(sentAfter > sentBefore, 'complete-bag candidates must reach a remote verifier');
  }
  nextPrewarmDelayMs = 0;
  await distributed(singleBagText, { synopsis: null, pack: null },
    { cancel: true, expectedStreamingPc: true });
  await Promise.all(transports.map(transport => transport.exited));
  assert.deepEqual(await distributed(singleBagText, { synopsis: null, pack: null },
    { expectedStreamingPc: true }), singleBagBaseline,
  'a cancelled streaming PC job cannot contaminate its replacement');
  assert.deepEqual(await distributed(ordinaryText, { synopsis: null, pack: null },
    { expectedRootTasks: true }), ordinaryBaseline,
  'the same pool must return from streaming candidates to natural-root packets');
  console.log('real_web_pc_single_bag_stream_reuse_cancel_restart=passed solutions=22 workers=3');

  // Do not enumerate an enormous empty 24L field. These tracked fixtures fill
  // all but 2-6 pieces while retaining real occupancy above the compact frame.
  // Each profile uses its own primitive kicks and the production opaque batch
  // transport; identical serial results are not a grant from a source string.
  for (const row of extendedRows) {
    const [id, height, boardHex, pieces, queue] = row.split('\t');
    let scoreSourceKeys = null;
    for (const profile of profiles) {
      const base = `clearra pc --lines ${height} --height ${height} --board-mask 0x${boardHex} ` +
        `--pieces ${pieces} --queue ${queue} --no-hold --count unique --backend cpu ` +
        `--rule ${profile} --no-tablebase --no-legal-board --no-conditioned-reachability`;
      const baseline = result(await new WasmJobRunner(wasm).run(`${base} --workers 1`, () => {}));
      assert.ok(baseline.keys.length > 0, `${id}/${profile} must execute the connected physical family`);
      assert.ok(baseline.keys.every(key => key.startsWith(`ctk2|height=${height}|initial=`)),
        'full-height keys retain all four words instead of using a compact truncation');
      if (profile === 'srs-plus') scoreSourceKeys = baseline.keys;
      const sentBefore = verifierConsumes();
      const actual = await distributed(`${base} --workers 3`, { synopsis: null, pack: null }, { expectedFullHeight: true });
      assert.deepEqual(actual, baseline, `${id}/${profile}/full-height Web family`);
      assert.ok(verifierConsumes() > sentBefore, 'an actual full-height verifier task must cross the Worker transport');
      console.log(`real_web_full_height_family=passed fixture=${id} profile=${profile} workers=3`);
      if (profile === 'srs-plus') {
        // All supplied 2-6 pieces fit within the visible window, so the policy
        // must retain the oracle family and probability. A summary authority
        // assertion still proves this was evaluated, not silently normalized
        // to oracle or ORed from separately reduced verifier coverages.
        const visible = `${base} --queue-knowledge visible-7`;
        const serialTerminal = await new WasmJobRunner(wasm).run(`${visible} --workers 1`, () => {});
        assertVisibleSevenAuthority(serialTerminal);
        assert.deepEqual(result(serialTerminal), baseline, `${id}/serial visible-seven family`);
        const visibleActual = await distributed(`${visible} --workers 3`,
          { synopsis: null, pack: null }, { expectedFullHeight: true, expectedVisibleSeven: true });
        assert.deepEqual(visibleActual, baseline, `${id}/distributed visible-seven family`);
        console.log(`real_web_full_height_visible_seven=passed fixture=${id} profile=${profile} workers=3`);
        // Reuse the GUI's drawing selection contract rather than trusting a
        // raw candidate ID. The complete compiled family remains unchanged;
        // required members constrain only the common minimum-cover reducer.
        const pinnedRequest = { ...createDefaultWorkspaceRequest(), lines: Number(height),
          boardMask: BigInt(`0x${boardHex}`), queue, holdEnabled: false,
          scoreMode: 'minimum-cover', backend: 'cpu', rule: profile,
          legalBoardEnabled: false, conditionedReachabilityEnabled: false,
          pinnedSolutionKeys: [baseline.keys[0]],
          pinnedSolutionDocument: encodeCtkSolutionKeySegment([baseline.keys[0]]),
          pinnedSourceSetHash: baseline.hash };
        const pinnedBaseline = productProjection(await new WasmJobRunner(wasm).run(
          buildWorkspaceCommand({ ...pinnedRequest, workers: 1 }), () => {}));
        assert.equal(pinnedBaseline.product.contract, 'pc.pinned-minimals');
        assert.equal(pinnedBaseline.product.result_kind, 'pc-pinned-minimum-cover.v1');
        assert.deepEqual(pinnedBaseline.product.content.payload.pinned_candidate_keys, pinnedRequest.pinnedSolutionKeys,
          'the finite transport must preserve source-bound full-height required keys');
        const pinnedActual = await distributed(buildWorkspaceCommand({ ...pinnedRequest, workers: 3 }),
          { synopsis: null, pack: null }, { expectedFullHeight: true, projectTerminal: productProjection });
        assert.deepEqual(pinnedActual, pinnedBaseline, `${id}/drawing-pinned full-height minimum`);
        console.log(`real_web_full_height_pinned_minimum=passed fixture=${id} workers=3`);
      }
    }
    // Reducers do not inherit coverage flags from geometry-only tiling. Compare
    // their exact product and copy projections, leaving resource/worker timing
    // outside result identity. Native/Desktop cover the full profile matrix.
    for (const [mode, scoreMode, kind] of [['tiling', 'tiling', 'pc-tiling-family.v1'],
      ['minimals', 'minimum-cover', 'pc-minimum-cover.v2'], ['failed-queue', 'failed-queue', 'pc-failed-queue.v2'],
      ['score', 'summary', 'pc-score-summary.v2'], ['score-finder', 'score-finder', 'pc-fixed-score-witness.v2'],
      ['score-minimals', 'score-minimals', 'pc-score-portfolio.v2'], ['path', 'path', 'pc-path-family.v2']]) {
      // Exercise the same canonical argv adapter used by the GUI. In
      // particular, tiling rejects rule/TB options and score-finder owns its
      // profile. The explicit occupied scenario plus --queue lowers to a
      // FixedSequence in WebCommandRequest, not a seven-bag opening preset.
      const request = { ...createDefaultWorkspaceRequest(), lines: Number(height),
        boardMask: BigInt(`0x${boardHex}`), queue, holdEnabled: false, scoreMode,
        backend: 'cpu', rule: 'srs-plus', legalBoardEnabled: false, conditionedReachabilityEnabled: false };
      const serial = buildWorkspaceCommand({ ...request, workers: 1 });
      const parallel = buildWorkspaceCommand({ ...request, workers: 3 });
      const baseline = await productProjectionWithLazyCopy(await new WasmJobRunner(wasm).run(serial, () => {}));
      assert.equal(baseline.kind, kind, `${id}/${mode} must reach its exact typed product presenter`);
      if (mode === 'failed-queue') assertFixedQueueCoverage(baseline, kind, null, `${id}/solvable failed-queue`);
      if (mode === 'score' || mode === 'score-finder' || mode === 'score-minimals') {
        assertFullHeightScoreReadback(baseline, scoreSourceKeys);
      }
      if (mode !== 'tiling' && mode !== 'failed-queue') assert.ok(baseline.product,
        `${id}/${mode} must expose the product-owned GUI payload instead of a raw scalar-only result`);
      const actual = await distributed(parallel, { synopsis: null, pack: null },
        { expectedRootTasks: mode === 'tiling', expectedFullHeight: mode !== 'tiling',
          projectTerminal: productProjectionWithLazyCopy });
      assert.deepEqual(actual, baseline, `${id}/${mode}/full-height Web product and export`);
      console.log(`real_web_full_height_product=passed fixture=${id} mode=${mode} workers=3`);
    }
    // Chance remains a canonical command, not the GUI's ordinary PC mode.
    // Pair it with the exact failed-queue complement on the same fixed-supply
    // universe. Changing only the supply to O makes these I-column holes
    // impossible; a complete empty candidate stream need not consume a task.
    const missedQueue = 'O'.repeat(queue.length);
    for (const [mode, kind, supply, missed] of [
      ['chance', 'pc-probability.v2', queue, null],
      ['chance', 'pc-probability.v2', missedQueue, missedQueue],
      ['failed-queue', 'pc-failed-queue.v2', missedQueue, missedQueue]
    ]) {
      const base = `clearra pc ${mode} --lines ${height} --height ${height} --board-mask 0x${boardHex} ` +
        `--pieces ${pieces} --queue ${supply} --no-hold --backend cpu --rule srs-plus ` +
        '--no-tablebase --no-legal-board --no-conditioned-reachability' +
        (mode === 'failed-queue' ? ' --failed-count 1' : '');
      const label = `${id}/${mode}/${missed === null ? 'solvable' : 'impossible'}`;
      const baseline = productProjection(await new WasmJobRunner(wasm).run(`${base} --workers 1`, () => {}));
      assertFixedQueueCoverage(baseline, kind, missed, label);
      const sentBefore = verifierConsumes();
      const actual = await distributed(`${base} --workers 3`, { synopsis: null, pack: null },
        { expectedFullHeight: true, projectTerminal: productProjection });
      assert.deepEqual(actual, baseline, label);
      if (missed === null) assert.ok(verifierConsumes() > sentBefore, `${label}/actual remote coverage task`);
      console.log(`real_web_full_height_coverage=passed case=${label} workers_requested=3`);
    }
    if (height === '7') {
      const request = { ...createDefaultWorkspaceRequest(), lines: 7, boardMask: BigInt(`0x${boardHex}`),
        queue, holdEnabled: false, scoreMode: 'minimum-cover', preserveB2B: true, spinProfile: 'all-spin',
        backend: 'cpu', legalBoardEnabled: false, conditionedReachabilityEnabled: false };
      const baseline = productProjection(await new WasmJobRunner(wasm).run(
        buildWorkspaceCommand({ ...request, workers: 1 }), () => {}));
      assert.equal(baseline.kind, 'pc-minimum-cover.v2');
      assert.equal(baseline.product.content.payload.optimal_cardinality, '0');
      assert.deepEqual(baseline.product.content.payload.members, [], 'an exact empty family is not a missing canonical solution');
      const actual = await distributed(buildWorkspaceCommand({ ...request, workers: 3 }),
        { synopsis: null, pack: null }, { expectedFullHeight: true, projectTerminal: productProjection });
      assert.deepEqual(actual, baseline, 'exact zero-cardinality minimum keeps its sealed metadata in the Web presenter');
      console.log('real_web_full_height_empty_minimum=passed height=7 preserve_b2b=true workers=3');
    }
  }
  if (withoutAccelerators) {
    assert.equal(exchanges, 0);
    assert.ok(transports.length > 0, 'extended cases must exercise actual verifier worker realms');
    for (const transport of transports) {
      assert.deepEqual(transport.admitted, { legal: 0, relation: 0 });
      assert.ok(transport.sent.every(type => !['accelerator-pack', 'accelerator-synopsis', 'conditioned-reply'].includes(type)),
        'the asset-free mode must not install or broker an accelerator');
      assert.ok(!transport.received.includes('conditioned-queries'));
    }
    console.log(`real_web_verifier_pool_without_accelerators=passed source=${process.env.CLEARRA_SOURCE_COMMIT} heights=1,7,8,12,24 profiles=5 completed_distributed=${jobs - cancelledJobs} cancelled=${cancelledJobs}`);
  } else {
    await signedAcceleratorCases();
  }
} finally {
  pool.cancel();
  for (const transport of transports) transport.terminate();
  await Promise.all(transports.map(transport => transport.exited));
  wasm.distributed_reset();
}
