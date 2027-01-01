import assert from 'node:assert/strict';
import { get } from 'svelte/store';
import { desktopJobState, updateDesktopRequest } from '../src/lib/stores/desktopJobStore';
import { runWasmCommand, updateWasmCommandText, wasmWorkerState } from '../src/lib/wasm/wasmWorkerStore';
import { decodeInterchangeField } from '../src/lib/workspace/fumenFieldImport';
import {
  buildLineOptionLimit,
  buildForwardSearchCommand,
  buildForwardSearchCommandArguments,
  createDefaultForwardSearchRequest,
  forwardEditorHeight,
  forwardSourcePieceCount,
  forwardSearchValidationCodes,
  forwardSearchRequestForDesktop,
  MAX_FORWARD_QUEUE_PIECES
} from '../src/lib/workspace/forwardSearchModel.ts';

assert.equal(MAX_FORWARD_QUEUE_PIECES, 0xffff_ffff);
for (const tool of ['damage', 'spin-finder', 'build-100', 'ren'] as const) {
  const base = createDefaultForwardSearchRequest(tool);
  assert.equal(base.queue, '');
  for (const queue of ['', '  ', 'P', '[TI', 'I;']) {
    const request = { ...base, queue };
    const pieces = forwardSourcePieceCount(request);
    assert.equal(pieces, null);
    assert.deepEqual(forwardSearchValidationCodes(request, pieces), ['forward_queue_invalid']);
  }
}

for (const tool of ['damage', 'spin-finder', 'ren'] as const) {
  const base = createDefaultForwardSearchRequest(tool);
  assert.ok(base.tool === tool);
  for (const queue of ['P5', 'P6', 'P7', 'P7P2', 'P7P7', '[TI]!', 'I'.repeat(65_536) + '[OT]']) {
    const request = { ...base, queue };
    assert.deepEqual(forwardSearchValidationCodes(request), []);
    const args = buildForwardSearchCommandArguments(request, 9);
    assert.equal(args[args.indexOf('--patterns') + 1], queue);
    assert.ok(args.includes('--representative-per-queue'));
    assert.deepEqual(forwardSearchRequestForDesktop(request, 'ko', 9).arguments, args);
    assert.ok(!buildForwardSearchCommandArguments({
      ...request, representativePerQueue: false
    }).includes('--representative-per-queue'));
  }
  for (const queue of ['I'.repeat(65_536), '[T]']) {
    assert.deepEqual(forwardSearchValidationCodes({ ...base, queue }), []);
    assert.ok(!buildForwardSearchCommandArguments({ ...base, queue }).includes('--representative-per-queue'));
  }
  assert.deepEqual(forwardSearchValidationCodes({ ...base, queue: 'P8' }), ['forward_queue_invalid']);
  const args = buildForwardSearchCommandArguments({ ...base, queue: 'P7' });
  assert.ok(!args.includes('--guarantee'));
  assert.ok(!args.includes('--guarantee-depth'));
  assert.equal(args[args.indexOf('--height') + 1], '8');
  assert.deepEqual(forwardSearchValidationCodes({ ...base, queue: 'I', height: 25 }), ['forward_height_invalid']);
}

const damage = { ...createDefaultForwardSearchRequest('damage'), queue: 'I' };
assert.deepEqual(forwardSearchValidationCodes({ ...damage, initialCombo: NaN }), ['initial_combo_invalid']);
assert.deepEqual(forwardSearchValidationCodes({ ...damage, initialB2B: NaN }), ['initial_b2b_invalid']);
assert.deepEqual(forwardSearchValidationCodes({
  ...damage, damageAggregation: 'at-least', minimumDamage: NaN
}), ['minimum_damage_invalid']);

const common = createDefaultForwardSearchRequest('build-100');
assert.ok(!('height' in common));
assert.ok(common.tool === 'build-100');
assert.equal(forwardEditorHeight(common), 8);
assert.equal(common.buildLines, 'any');
assert.equal(common.holdEnabled, true);
for (const holdEnabled of [true, false]) {
  const request = { ...common, queue: '[IOSZ]!', holdEnabled };
  const tokens = buildForwardSearchCommandArguments(request, 9);
  assert.deepEqual(tokens.filter(token => token === '--hold' || token === '--no-hold'),
    [holdEnabled ? '--hold' : '--no-hold']);
  assert.deepEqual(forwardSearchRequestForDesktop(request, 'ko', 9).arguments, tokens);
}
const benchmark = decodeInterchangeField('ctk3_w0kCMBigf7tgAgOp', 24);
assert.equal(benchmark.boardMask, 0x260bb7fan);
assert.equal(buildLineOptionLimit(benchmark.boardMask, 7, 'any'), 4);
assert.equal(buildLineOptionLimit(benchmark.boardMask, 14, 'any'), 7);
assert.equal(buildLineOptionLimit(0n, null, '7+'), 7);
assert.equal(buildLineOptionLimit(0n, MAX_FORWARD_QUEUE_PIECES, 'any'), 255);

// The same imported board and worker can be reused across runs. The B2B
// filter must change independently of the initial B2B count and spin rule.
const { boardMask } = decodeInterchangeField('ctk3_w0kCQBhw_OGBAwS4_Q', 24);
assert.equal(boardMask, 0x40381e1fc7n);
const idleWeb = get(wasmWorkerState);
const idleDesktop = get(desktopJobState);
const commands: string[] = [];
const worker: Pick<Worker, 'postMessage'> = {
  postMessage(message) { commands.push(message.commandText); }
};
try {
  for (const tool of ['build-100', 'damage', 'spin-finder'] as const) {
    const base = { ...createDefaultForwardSearchRequest(tool), boardMask, queue: 'P7',
      initialB2B: 3, spinProfile: 'all-mini-plus' as const, useAllLogicalProcessors: true };
    const off = buildForwardSearchCommandArguments(base, 9);
    for (const preserveB2B of [false, true, false]) {
      const request = { ...base, preserveB2B };
      updateDesktopRequest(forwardSearchRequestForDesktop(request, 'ko', 9));
      const args = get(desktopJobState).request.arguments;
      assert.deepEqual(args.filter(token => token !== '--preserve-b2b'), off);
      assert.equal(args.filter(token => token === '--preserve-b2b').length, Number(preserveB2B));
      assert.equal(BigInt(args[args.indexOf('--board-mask') + 1]), boardMask);
      assert.equal(args[args.indexOf('--patterns') + 1], 'P7');
      assert.equal(args[args.indexOf('--spin-profile') + 1], base.spinProfile);
      assert.equal(args[args.indexOf('--auto-workers') + 1], '9');
      assert.ok(args.includes('--use-all-cpu-threads'));
      if (tool === 'damage') assert.equal(args[args.indexOf('--initial-b2b') + 1], '3');
      else assert.ok(!args.includes('--initial-b2b'));
      updateWasmCommandText(buildForwardSearchCommand(request, 9));
      runWasmCommand(worker as Worker, 9);
      assert.equal(commands.pop(), args.join(' '));
    }
  }
  // The filter is cumulative and independent of terminal spin controls.
  // Alternate line and B2B settings without restarting the worker.
  for (const preserveB2B of [false, true]) {
    for (const buildLines of ['any', '0', '2+', '2', '1+', 'any'] as const) {
      const request = { ...common, queue: 'P7', boardMask: benchmark.boardMask, buildLines,
        preserveB2B, spinLines: '4+' as const, spinCategory: 'other' as const };
      assert.deepEqual(forwardSearchValidationCodes(request), []);
      updateDesktopRequest(forwardSearchRequestForDesktop(request, 'ko', 9));
      const args = get(desktopJobState).request.arguments;
      assert.equal(args.includes('--preserve-b2b'), preserveB2B);
      assert.ok(!args.includes('--spin-category'));
      assert.equal(args.filter(s => s === '--lines').length, Number(buildLines !== 'any'));
      if (buildLines !== 'any') assert.equal(args[args.indexOf('--lines') + 1], buildLines);
      assert.equal(BigInt(args[args.indexOf('--board-mask') + 1]), benchmark.boardMask);
      updateWasmCommandText(buildForwardSearchCommand(request, 9));
      runWasmCommand(worker as Worker, 9);
      assert.equal(commands.pop(), args.join(' '));
    }
  }
} finally {
  wasmWorkerState.set(idleWeb);
  desktopJobState.set(idleDesktop);
}

// Only common builds need the same multiplicities in every queue.
for (const holdEnabled of [false, true]) {
  for (const preserveB2B of [false, true]) {
    const base = { ...common, holdEnabled, preserveB2B };
    for (const queue of [
      'P5', 'P6', 'P7P4', '*', 'I*', '[IOSZ]', '[IOSZ]3', '[^T]5',
      'I;O', 'IIO;IOO', 'TI;IT;IJ', '[IOSZ]!;[IOTZ]!', 'P7;P6I'
    ]) {
      const request = { ...base, queue };
      assert.equal(forwardSourcePieceCount(request), null, queue);
      assert.deepEqual(forwardSearchValidationCodes(request), ['forward_queue_invalid'], queue);
      assert.throws(() => buildForwardSearchCommand(request, 9), /forward_queue_invalid/);
      assert.throws(() => forwardSearchRequestForDesktop(request, 'ko', 9), /forward_queue_invalid/);
    }
    for (const [queue, length] of [
      ['[IOSZ]!', 4], ['[iosz]4', 4], ['[^TJL]!', 4], ['[I]', 1], ['[^OTSZLJ]', 1],
      ['*!', 7], ['P7P7', 14], ['I[IO]!;OII', 3], ['P7;*!;IOTSZLJ', 7],
      ['[IO]2[TZ]!;IOTZ;[TZIO]!', 4], ['I[IOSZ]!;I[^TJL]4', 5]
    ] as const) {
      const request = { ...base, queue };
      assert.equal(forwardSourcePieceCount(request), length, queue);
      assert.deepEqual(forwardSearchValidationCodes(request), [], queue);
      const args = buildForwardSearchCommandArguments(request, 9);
      assert.equal(args[args.indexOf('--patterns') + 1], queue.toUpperCase());
      assert.deepEqual(forwardSearchRequestForDesktop(request, 'ko', 9).arguments, args);
    }
  }
}

const short = { ...common, queue: 'I', boardMask: 15n };
for (const editorRows of [1, 4, 8, 12, 24]) {
  assert.equal(forwardEditorHeight({ ...short, editorRows }), editorRows);
  assert.equal(buildForwardSearchCommand({ ...short, editorRows }), buildForwardSearchCommand(short));
}
assert.equal(forwardEditorHeight({ ...short, boardMask: 1n << 120n }), 13);
assert.equal(forwardEditorHeight({ ...short, boardMask: 1n << 239n }), 24);
const tallMask = (1n << 239n) | 3n;
for (const [queue, sourceOption] of [
  ['TI', '--queue'], ['P7', '--patterns'], ['P7P7', '--patterns'],
  ['[TJ]!', '--patterns'], ['I'.repeat(65_536), '--queue']
] as const) {
  for (const preserveB2B of [true, false]) {
    const request = { ...common, queue, preserveB2B, boardMask: tallMask };
    assert.deepEqual(forwardSearchValidationCodes(request, forwardSourcePieceCount(request)), []);
    const args = buildForwardSearchCommandArguments(request, 9);
    assert.equal(args[1], 'build-100');
    assert.equal(args[args.indexOf(sourceOption) + 1], queue);
    for (const flag of ['--guarantee', '--guarantee-depth', '--initial-b2b', '--initial-combo']) {
      assert.ok(!args.includes(flag));
    }
    assert.equal(args.includes('--preserve-b2b'), preserveB2B);
    assert.equal(BigInt(args[args.indexOf('--board-mask') + 1]), tallMask);
    assert.deepEqual(forwardSearchRequestForDesktop(request, 'ko', 9).arguments, args);
    assert.equal(buildForwardSearchCommand(request, 9), args.join(' '));
    // A stale UI object must neither crop the mask nor disable a legal search.
    const stale = { ...request, height: 0 };
    assert.deepEqual(forwardSearchValidationCodes(stale), []);
    assert.deepEqual(buildForwardSearchCommandArguments(stale, 9), args);
    for (const flag of ['--spin-sequence', '--height', '--visible-height', '--representative-per-queue', '--lines', '--spin-category', '--minimum-damage']) {
      assert.ok(!args.includes(flag));
    }
  }
}
