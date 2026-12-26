import assert from 'node:assert/strict';
import {
  createDefaultForwardSearchRequest, forwardSearchValidationCodes,
  MAX_REN_QUEUE_PIECES
} from '../src/lib/workspace/forwardSearchModel.ts';

assert.equal(MAX_REN_QUEUE_PIECES, 0xffff_ffff);
const request = createDefaultForwardSearchRequest('ren');
for (const count of [23, 65_536]) {
  assert.deepEqual(forwardSearchValidationCodes({ ...request, queue: 'I'.repeat(count) }), []);
}
assert.deepEqual(forwardSearchValidationCodes({ ...request, queue: 'P8' }), ['forward_queue_invalid']);
