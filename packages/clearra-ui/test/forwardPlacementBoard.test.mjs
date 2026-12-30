import assert from 'node:assert/strict';
import test from 'node:test';

import {
  forwardCommonFieldBoard,
  matchesForwardReport,
  replayForwardPlacementBoard
} from '../src/lib/workspace/forwardPlacementBoard.ts';

test('only the build screen accepts common-field results from the damage engine', () => {
  const common = { forward_search_kind: 'damage', forward_guarantee: { kind: 'build', depth: 'all' } };
  assert.equal(matchesForwardReport('build-100', common), true);
  assert.equal(matchesForwardReport('build-100', null), false);
  for (const depth of ['within', undefined]) {
    assert.equal(matchesForwardReport('build-100', {
      ...common, forward_guarantee: { kind: 'build', depth }
    }), false);
  }
  for (const tool of ['damage', 'spin-finder', 'ren']) {
    const ordinary = { forward_search_kind: tool };
    assert.equal(matchesForwardReport(tool, common), false);
    assert.equal(matchesForwardReport(tool, ordinary), true);
    assert.equal(matchesForwardReport('build-100', ordinary), false);
  }
  for (const kind of ['damage', 'spin']) {
    assert.equal(matchesForwardReport('build-100', {
      ...common, forward_guarantee: { kind }
    }), false);
  }
  assert.equal(matchesForwardReport('build-100', {
    ...common, forward_search_kind: 'spin-finder'
  }), false);
});

test('the selectable and copied board contains only the cells left after clearing', () => {
  const path = [
    { piece: 'I', placement_mask: '0x3c0', cleared_lines: 1, cleared_row_mask: 1, board_after_mask: '0x0' },
    { piece: 'O', placement_mask: '0xc03', cleared_lines: 0, cleared_row_mask: 0, board_after_mask: '0xc03' }
  ];
  const witness = replayForwardPlacementBoard(0x3fn, 4, path);
  assert.equal(witness.page.initialMask, 0x3fn);
  assert.equal(witness.page.placements.length, 2);
  assert.equal(witness.height, 5);
  const board = forwardCommonFieldBoard({ source_queue: 'IO', final_board_mask: '0xc03', path });
  assert.equal(board.height, 4);
  assert.deepEqual(board.page, { height: 4, initialMask: 0xc03n, placements: [], comment: 'IO' });
  assert.deepEqual(board.cells.flatMap((cell, index) => cell === 'G' ? [index] : []), [20, 21, 30, 31]);
});

test('common fields fit each occupied row through bit 239, independent of input height', () => {
  for (let rows = 0; rows <= 24; ++rows) {
    const mask = rows === 0 ? 0n : (1n << BigInt(rows * 10 - 1)) | 1n;
    const board = forwardCommonFieldBoard({
      source_queue: 'I', final_board_mask: '0x' + mask.toString(16).padStart(64, '0')
    });
    assert.equal(board.height, Math.max(4, rows));
    assert.equal(board.page.height, board.height);
    assert.equal(board.cells.length, board.height * 10);
    if (rows) assert.equal(board.cells[(board.height - rows) * 10 + 9], 'G');
    assert.equal(board.page.initialMask, mask);
  }
});

test('a malformed or out-of-bounds final field cannot become a selectable card', () => {
  for (const final_board_mask of ['', ' ', '0xz', '-1', '0x' + (1n << 240n).toString(16)]) {
    assert.equal(forwardCommonFieldBoard({ source_queue: 'I', final_board_mask }), null);
  }
});
