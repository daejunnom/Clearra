import assert from 'node:assert/strict';
import {
  buildForwardSearchCommandArguments,
  createDefaultForwardSearchRequest,
  forwardSearchValidationCodes,
  forwardSearchRequestForDesktop,
  MAX_FORWARD_QUEUE_PIECES
} from '../src/lib/workspace/forwardSearchModel.ts';

assert.equal(MAX_FORWARD_QUEUE_PIECES, 0xffff_ffff);
for (const tool of ['damage', 'spin-finder', 'ren'] as const) {
  const base = createDefaultForwardSearchRequest(tool);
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
}

const common = createDefaultForwardSearchRequest('build-100');
assert.equal(common.queue, 'P7');
assert.equal(common.guaranteeDepth, 'within');
assert.deepEqual(forwardSearchValidationCodes(common), []);
for (const guaranteeDepth of ['within', 'all'] as const) {
  for (const preserveB2B of [true, false]) {
    const request = { ...common, guaranteeDepth, preserveB2B, boardMask: 3n };
    const args = buildForwardSearchCommandArguments(request, 9);
    assert.equal(args[1], 'damage');
    assert.equal(args[args.indexOf('--patterns') + 1], 'P7');
    assert.equal(args[args.indexOf('--guarantee') + 1], 'build');
    assert.equal(args[args.indexOf('--guarantee-depth') + 1], guaranteeDepth);
    assert.equal(args.includes('--preserve-b2b'), preserveB2B);
    assert.equal(BigInt(args[args.indexOf('--board-mask') + 1]), 3n);
    assert.deepEqual(forwardSearchRequestForDesktop(request, 'ko', 9).arguments, args);
    for (const flag of ['--representative-per-queue', '--lines', '--spin-category', '--minimum-damage']) {
      assert.ok(!args.includes(flag));
    }
  }
}
