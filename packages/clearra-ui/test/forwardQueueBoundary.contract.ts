import assert from 'node:assert/strict';
import {
  buildForwardSearchCommandArguments,
  createDefaultForwardSearchRequest,
  forwardSearchValidationCodes,
  forwardSearchRequestForDesktop,
  withForwardGuarantee,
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
  const common = withForwardGuarantee(base, 'build');
  assert.equal(common.queue, 'P7');
  if (tool === 'ren') {
    assert.deepEqual(forwardSearchValidationCodes(common), ['forward_guarantee_invalid']);
    continue;
  }
  assert.deepEqual(forwardSearchValidationCodes(common), []);
  const fields = buildForwardSearchCommandArguments(common);
  assert.equal(fields[fields.indexOf('--guarantee') + 1], 'build');
  assert.equal(fields[fields.indexOf('--guarantee-depth') + 1], 'within');
  for (const flag of ['--representative-per-queue', '--lines', '--minimum-damage']) {
    assert.ok(!fields.includes(flag));
  }
  const goal = tool === 'damage' ? 'damage' : 'spin';
  const target = withForwardGuarantee({ ...base, queue: 'P2', guaranteeDepth: 'all' }, goal);
  const args = buildForwardSearchCommandArguments(target);
  assert.deepEqual(forwardSearchValidationCodes(target), []);
  assert.equal(args[args.indexOf('--patterns') + 1], 'P2');
  assert.equal(args[args.indexOf('--guarantee') + 1], goal);
  assert.equal(args[args.indexOf('--guarantee-depth') + 1], 'all');
  if (tool === 'damage') {
    assert.equal(args[args.indexOf('--minimum-damage') + 1], '1');
    assert.deepEqual(forwardSearchValidationCodes({ ...target, minimumDamage: 0 }),
      ['forward_guarantee_damage_invalid']);
  } else {
    assert.ok(args.includes('--lines'));
    assert.ok(args.includes('--spin-category'));
  }
}
