import assert from 'node:assert/strict';
import {
  buildForwardSearchCommand,
  buildForwardSearchCommandArguments,
  createDefaultForwardSearchRequest,
  forwardEditorHeight,
  forwardSourcePieceCount,
  forwardSearchValidationCodes,
  forwardSearchRequestForDesktop,
  MAX_FORWARD_QUEUE_PIECES,
  type ForwardSpinStep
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
  for (const queue of ['P7', 'P7P2', 'P7P7', '[TI]!', 'I'.repeat(65_536) + '[OT]']) {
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
const short = { ...common, queue: 'I', boardMask: 15n };
for (const editorRows of [1, 4, 8, 12, 24]) {
  assert.equal(forwardEditorHeight({ ...short, editorRows }), editorRows);
  assert.equal(buildForwardSearchCommand({ ...short, editorRows }), buildForwardSearchCommand(short));
}
assert.equal(forwardEditorHeight({ ...short, boardMask: 1n << 120n }), 13);
assert.equal(forwardEditorHeight({ ...short, boardMask: 1n << 239n }), 24);
const tallMask = (1n << 239n) | 3n;
for (const [queue, sourceOption] of [
  ['TI', '--queue'], ['P7', '--patterns'], ['P7P4', '--patterns'],
  ['[TJ]!', '--patterns'], ['I'.repeat(65_536), '--queue']
] as const) {
  for (const preserveB2B of [true, false]) {
    const request = { ...common, queue, preserveB2B, boardMask: tallMask };
    assert.deepEqual(forwardSearchValidationCodes(request, forwardSourcePieceCount(request)), []);
    const args = buildForwardSearchCommandArguments(request, 9);
    assert.equal(args[1], 'damage');
    assert.equal(args[args.indexOf(sourceOption) + 1], queue);
    assert.equal(args[args.indexOf('--guarantee') + 1], 'build');
    assert.equal(args[args.indexOf('--guarantee-depth') + 1], 'within');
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

const spinSequence: ForwardSpinStep[] = [
  { kind: 'full', lines: '1', category: 'any' },
  { kind: 'mini', lines: '2+', category: 't' },
  { kind: 'any', lines: '0', category: 'other' }
];
for (const preserveB2B of [false, true]) {
  for (const holdEnabled of [false, true]) {
    for (const queue of ['TTI', 'P7']) {
      const request = { ...common, queue, holdEnabled, preserveB2B, spinSequence };
      const args = buildForwardSearchCommandArguments(request, 9);
      assert.equal(args[args.indexOf('--spin-sequence') + 1], 'full:1:any,mini:2+:t,any:0:other');
      assert.equal(args.includes('--height'), false);
      assert.equal(args.includes('--hold'), holdEnabled);
      assert.equal(args.includes('--preserve-b2b'), preserveB2B);
      assert.deepEqual(forwardSearchRequestForDesktop(request, 'ko', 9).arguments, args);
      assert.equal(buildForwardSearchCommand(request, 9), args.join(' '));
      assert.ok(buildForwardSearchCommand({ ...request, spinSequence: spinSequence.slice().reverse() })
        .includes('--spin-sequence any:0:other,mini:2+:t,full:1:any'));
      assert.ok(buildForwardSearchCommand({ ...request, spinProfile: 't-spins-plus' })
        .includes('--spin-sequence full:1:any,mini:2+:any,any:0:any'));
      assert.equal(buildForwardSearchCommandArguments({ ...request, spinSequence: [] }).includes('--spin-sequence'), false);
    }
  }
}
for (const tool of ['damage', 'spin-finder', 'ren'] as const) {
  const request = { ...createDefaultForwardSearchRequest(tool), queue: 'I', spinSequence };
  assert.equal(buildForwardSearchCommandArguments(request).includes('--spin-sequence'), false);
}
