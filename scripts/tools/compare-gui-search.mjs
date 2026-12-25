// Run under clearra-manage runtime run --profile verification. One process at
// a time, with the same worker count and fresh CLI state for every observation.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { realpathSync, statSync } from 'node:fs';

const [, , before, after, count = '30'] = process.argv;
const rounds = Number(count);
assert.ok(before && after && Number.isSafeInteger(rounds) && rounds > 0 && rounds % 2 === 0,
  'Expected two CLI executable paths followed by an optional positive even sample count');
const binaries = [before, after].map(file => realpathSync(file));
assert.notEqual(...binaries, 'Provide two different builds');
console.log(JSON.stringify({ bytes: binaries.map(file => statSync(file).size), workers: 2, rounds }));
const board = '--height 4 --board-mask 0 --lines 4 --pieces 10 --queue IIOOOIIOOO --no-tablebase';
const inputs = {
  fixed: 'pc ' + board + ' --count unique',
  score: 'pc score ' + board,
  visible: 'pc --height 4 --board-mask 0xf03c0f --pieces 7 --lines 4 --patterns P7 ' +
    '--count unique --queue-knowledge visible-7 --no-tablebase',
  build: 'build-probability --height 4 --base-mask 0 --target-mask 0x3fcff3fcff --patterns P7P1'
};

function comparable(name, { kind, summary }) {
  if (name === 'score') {
    assert.equal(kind, 'pc-score-summary.v2');
    assert.equal(Number(summary.score_overall_score), 7300);
    assert.equal(Number(summary.score_solution_field_count), 165);
    return { kind, score: summary.score_overall_score, fields: summary.score_solution_field_count };
  }
  assert.equal(kind, name === 'build' ? 'build-probability' : 'pc-scenario');
  assert.equal(Number(summary.normalized_unique_solution_count), { fixed: 165, visible: 21, build: 44 }[name]);
  assert.equal(Number(summary.covered_pattern_count), { fixed: 1, visible: 5016, build: 5040 }[name]);
  assert.ok(summary.normalized_solution_set_hash);
  assert.equal(summary.normalized_solution_set_hash, summary.actual_normalized_solution_set_hash);
  return {
    kind, hash: summary.normalized_solution_set_hash, count: summary.normalized_unique_solution_count,
    covered: summary.covered_pattern_count, total: summary.total_possible_pattern_count,
    probability: summary.coverage_probability
  };
}

for (const [name, command] of Object.entries(inputs)) {
  const args = ['--format', 'json', '--verbose', ...command.split(' '), '--workers', '2'];
  const timings = [[], []];
  let reference;
  function run(index, warmup = false) {
    const start = performance.now();
    const result = spawnSync(binaries[index], args, { encoding: 'utf8', timeout: 49000, maxBuffer: 32 << 20 });
    const duration = performance.now() - start;
    if (result.error) throw result.error;
    assert.equal(result.status, 0, name + ' ' + result.stderr.slice(0, 500));
    const data = comparable(name, JSON.parse(result.stdout));
    reference ??= data;
    assert.deepEqual(data, reference, name + ' result changed');
    if (!warmup) timings[index].push(duration);
  }
  run(0, true);
  run(1, true);
  for (let pair = 0; pair < rounds / 2; pair++) {
    for (const index of [1, 0, 0, 1]) run(index);
  }
  const medianMs = timings.map(samples => {
    const sorted = [...samples].sort((a, b) => a - b);
    return (sorted[rounds / 2 - 1] + sorted[rounds / 2]) / 2;
  });
  console.log(JSON.stringify({ name, reference, medianMs, timings }));
}
