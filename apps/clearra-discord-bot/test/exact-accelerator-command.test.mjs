// CLI-only accelerator overrides must not cross the Discord job boundary.
import assert from 'node:assert/strict';
import test from 'node:test';
import { prepareClearraArguments } from '../src/clearra/command.mjs';

const commands = [
  ['pc', '--lines', '4'],
  ['pc', 'minimals', '--lines', '2', '--queue', 'IIOOO', '--no-hold'],
  ['pc', 'score-minimals', '--lines', '2', '--queue', 'IIOOO', '--no-hold'],
  ['setup', 'pc', '--remaining', 'IOTSZJL'],
  ['build-probability', '--base-mask', '0', '--target-mask', '15', '--height', '4', '--queue', 'I', '--no-hold'],
];
const selectors = new Set([
  '--legal-board', '--no-legal-board',
  '--conditioned-reachability', '--no-conditioned-reachability',
]);
const runtime = { workers: 3, logicalProcessors: 4, outputFormat: 'json' };

test('Discord rejects exact accelerator overrides even on direct job submission', () => {
  for (const command of commands) {
    for (const flag of selectors) {
      assert.throws(() => prepareClearraArguments([...command, flag], runtime), /registered Discord command/);
    }
  }
});

test('the curated Discord Build v2 registry remains closed to explicit accelerator overrides', () => {
  const command = [
    'build', 'cover', '--base-mask', '0', '--target-mask', '15', '--height', '4',
    '--queue', 'I', '--no-hold', '--queue-knowledge', 'oracle',
    '--objective', 'min-cover', '--rule', 'srs-plus', '--backend', 'cpu',
    '--no-backend-fallback',
  ];
  assert.doesNotThrow(() => prepareClearraArguments(command, runtime));
  for (const flag of selectors) {
    assert.throws(() => prepareClearraArguments([...command, flag], runtime),
      /does not expose the Build v2 option/u);
  }
});
