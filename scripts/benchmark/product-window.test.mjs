import test from 'node:test';
import assert from 'node:assert/strict';
import { productCases } from './product-cases.mjs';
import { benchmarkSeries, describe, qualifies } from './product-window.mjs';
import { evidence } from './wasm-product-browser/product-evidence.mjs';

test('one fixed worker request per distinct command, never empty 4L P7P4 B2B', () => {
  const all = Object.values(productCases).flat();
  assert.equal(new Set(all.map(e => e.command)).size, all.length);
  for (const { id, workers, command } of all) {
    assert.ok(!command.includes('INPUT') && !command.includes('  '));
    assert.equal(command.split(' --workers ').length, 2);
    assert.equal(Number(command.split(' --workers ')[1].split(' ')[0]), workers);
    assert.equal(command.includes('--preserve-b2b'), id.endsWith('-b2b'));
    assert.ok(!(command.startsWith('pc ') && command.includes('P7P4') && id.endsWith('-b2b')));
  }
  assert.ok(productCases['build-100-b2b'][0].command.includes('0x260bb7fa --patterns P7'));
  assert.ok(productCases['build-100-b2b'][0].command.includes('--lines 2+ '));
  assert.ok(productCases['build-100-exact-b2b'][0].command.includes('--lines 2 '));
  assert.ok(productCases['spin-fixed'][0].command.includes('--queue IOTSZ '));
});

test('every run must qualify individually, even if the median qualifies', () => {
  assert.ok(qualifies([10_000, 11_000, 60_000]));
  assert.ok(!qualifies([11_000, 11_000]));
  assert.ok(!qualifies([5_000, 5_000, 5_000]));
  assert.ok(!qualifies([10_972.9, 12_670.6, 9_221.2]));
  assert.ok(!qualifies([60_001, 11_000, 10_000]));
  assert.throws(() => describe([12_000, NaN]));
  assert.equal(describe([10, 11, 12, 100]).mad_ms, 1);
});

const observe = (entry, ms) => ({ workers: entry.workers, reported_workers: entry.workers,
  identity: entry.command, ms });

test('calibrate on A, exclude probes, freeze input for ABBA BAAB and keep drift', async () => {
  const seen = [];
  const result = await benchmarkSeries(productCases.spin, async (entry, arm, phase) => {
    if (phase === 'probe') return observe(entry, entry.level === 1 ? 4_000 : 20_000);
    assert.equal(entry, productCases.spin[1]);
    seen.push(arm === 'baseline' ? 'A' : 'B');
    return observe(entry, arm === 'baseline' ? 16_000 : 8_000);
  }, true);
  assert.equal(seen.join(''), 'ABBABAAB');
  assert.equal(result.probes.length, 2);
  assert.equal(result.status, 'drift');
  assert.equal(result.baseline.n, 4);
  assert.equal(result.median_delta_percent, -50);
  assert.equal(result.paired_deltas_ms.join(), '-8000,-8000,-8000,-8000');
});

test('stop on excessive time, supervisor error, worker cap or changed output', async () => {
  const entries = productCases.damage;
  const slow = await benchmarkSeries(entries, async e => observe(e, 65_000));
  assert.equal(slow.status, 'no-qualifying-case');
  assert.equal(slow.probes.length, 1);
  await assert.rejects(benchmarkSeries(entries, async () => { throw new Error('timeout'); }), /timeout/);
  await assert.rejects(benchmarkSeries(entries, async e =>
    ({ ...observe(e, 20_000), workers: 1 })), /invalid/);
  await assert.rejects(benchmarkSeries(entries, async (e, arm) =>
    ({ ...observe(e, 20_000), identity: arm }), true), /mismatch/);
});

test('short or unstable cases do not get an A/B, fresh evidence is scoped per level', async () => {
  const seen = [];
  const result = await benchmarkSeries(productCases.ren, async (e, arm, phase) => {
    assert.equal(phase, 'probe');
    seen.push(e.level);
    return observe(e, seen.length === 1 ? 11_000 : 9_000);
  }, true);
  assert.equal(result.status, 'no-qualifying-case');
  assert.equal(seen.join(), '1,1,2,3,4');
});

test('CLI forward evidence retains ordered full paths and rejects missing data', () => {
  const outcomes = [{ steps: [{ x: 1 }] }, { steps: [{ x: 2 }] }];
  const output = { summary: { complete: true }, contract: { artifacts: { forward: { outcomes } } } };
  assert.equal(evidence('forward', output, false)[1], outcomes);
  assert.throws(() => evidence('forward', { summary: output.summary }, false));
  output.summary.resource_truncated = true;
  assert.throws(() => evidence('forward', output, false));
});

test('coverage and scoring require actual fields and complete counts', () => {
  const summary = { normalized_unique_solution_count: 456923,
    normalized_solution_set_hash: 'cts1:98ebe8726537b29f', covered_pattern_count: 4233600,
    coverage_probability: 1, probability_complete: true, count_complete: true };
  assert.equal(evidence('coverage', { summary }, false)[0][1], 456923);
  assert.throws(() => evidence('coverage', { summary: { ...summary, count_complete: false } }, false));
  const incomplete = { ...summary, b2b_preservation_probability_complete: false };
  assert.throws(() => evidence('coverage', { summary: incomplete }, false));
  const score = { score_summary_complete: true, materialized_pattern_count: '2',
    score_overall_score: '50', score_success_pattern_count: '1',
    score_solution_field_count: '1', score_solution_fields: [{ average_score: '50' }] };
  assert.equal(evidence('score', { summary: score }, false)[1].length, 1);
  score.score_solution_fields = [];
  assert.throws(() => evidence('score', { summary: score }, false));
});

test('web event, recovery partition, lazy first portfolio and spin partitions', () => {
  const web = { event: 'final_response', response: { status: 'success' },
    search_report: { spin_structure_report: { complete: true, regular: [{ id: 3 }], mini: [] } } };
  assert.equal(evidence('structure', web, true)[1].length, 1);
  web.event = 'failed';
  assert.throws(() => evidence('structure', web, true));
  const summary = { complete: true, pattern_count: '6', normal_count: '1',
    recovery_count: '2', no_path_count: '3' };
  assert.equal(evidence('recovery', { summary }, false)[0].join(), 'recovery,1,2,3');
  summary.no_path_count = '0';
  assert.throws(() => evidence('recovery', { summary }, false));
  const page = { optimal_cardinality: 1, alternative_index: '0', enumeration_complete: false,
    member_page_number: 1, total_member_pages: 1, members: [{ candidate_id: 'x' }] };
  assert.equal(evidence('minimum', { summary: page }, false)[1].length, 1);
});

test('independent Chromium three-run records keep B2B and ordinary cases separate', async () => {
  for (const [id, times] of [
    ['build-100-any', [17177.3, 16632.7, 17458.9]],
    ['build-100-any-b2b', [13194.0, 13794.8, 16570.4]],
    ['build', [24286.1, 21901.5, 22796.4]]
  ]) {
    const result = await benchmarkSeries(productCases[id], async e => observe(e, times.shift()));
    assert.equal(result.status, 'calibrated');
    assert.equal(result.entry.id, id);
    assert.equal(result.probes[0].n, 3);
  }
});

test('a successful worker response can still have partial setup results', () => {
  const condition = { complete: true, candidate_count: 1, candidates: [{ setup_id: 'x' }] };
  const worker = { event: 'final_response', response: { status: 'success' },
    search_report: { setup_report: { complete: true, hold_conditions: [condition] } } };
  assert.equal(evidence('setup', worker, true)[1][0], condition);
  condition.result_truncated = true;
  assert.throws(() => evidence('setup', worker, true));
});
