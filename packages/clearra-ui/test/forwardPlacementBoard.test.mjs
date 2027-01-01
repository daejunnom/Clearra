import assert from 'node:assert/strict';
import test from 'node:test';
import { replaySetupCompletionBoard, replaySetupPlacementBoard } from '../src/lib/workspace/setupPlacementBoard.ts';
import { trailingZeroes, occupiedRows } from '../src/lib/workspace/solutionMask.ts';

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

const finishLine = {
  piece: 'I', placement_mask: '0x3c0', cleared_lines: 1, cleared_row_mask: 1, board_after_mask: '0x0'
};
const placeO = {
  piece: 'O', placement_mask: '0xc03', cleared_lines: 0, cleared_row_mask: 0, board_after_mask: '0xc03'
};

test('the common-field preview and copy retain all placements while selection uses the cleared field', () => {
  const path = [finishLine, placeO];
  // The I is played first using hold. The queue comment must stay in source order.
  const board = forwardCommonFieldBoard(0x3fn, { source_queue: 'OI', final_board_mask: '0xc03', path });
  const witness = replayForwardPlacementBoard(0x3fn, 4, path);
  assert.equal(board.height, 4);
  assert.equal(board.finalMask, 0xc03n);
  assert.deepEqual(board.page, {
    height: 4,
    initialMask: 0x3fn,
    placements: [{ piece: 'I', mask: 0x3c0n }, { piece: 'O', mask: 0xc03n << 10n }],
    comment: 'OI'
  });
  assert.deepEqual(board.page.placements, witness.page.placements);
  assert.deepEqual(board.cells, witness.cells.slice(-40));
  for (const [cell, count] of [['G', 6], ['I', 4], ['O', 4]]) {
    assert.equal(board.cells.filter((value) => value === cell).length, count);
  }
});

test('a perfect clear keeps the witness visible and selects an empty field', () => {
  const board = forwardCommonFieldBoard(0x3fn, {
    source_queue: 'I', final_board_mask: '0x0', path: [finishLine]
  });
  assert.equal(board.finalMask, 0n);
  assert.equal(board.page.initialMask, 0x3fn);
  assert.deepEqual(board.page.placements, [{ piece: 'I', mask: 0x3c0n }]);
  assert.equal(board.cells.filter((cell) => cell === 'I').length, 4);
});

test('common fields fit occupied rows through bit 239, independent of input height', () => {
  for (let rows = 1; rows <= 24; ++rows) {
    const mask = 0x3c0n << BigInt((rows - 1) * 10);
    const final_board_mask = '0x' + mask.toString(16).padStart(64, '0');
    const board = forwardCommonFieldBoard(0n, {
      source_queue: 'I', final_board_mask,
      path: [{ piece: 'I', placement_mask: final_board_mask, cleared_lines: 0,
        cleared_row_mask: 0, board_after_mask: final_board_mask }]
    });
    assert.equal(board.height, Math.max(4, rows));
    assert.equal(board.page.height, board.height);
    assert.equal(board.cells.length, board.height * 10);
    assert.equal(board.cells[(board.height - rows) * 10 + 9], 'I');
    assert.equal(board.finalMask, mask);
  }
});

test('malformed, incomplete or inconsistent witnesses are never selectable', () => {
  const valid = { source_queue: 'O', final_board_mask: '0xc03', path: [placeO] };
  for (const final_board_mask of ['', ' ', '0xz', '-1', '0x0', '0x' + (1n << 240n).toString(16)]) {
    assert.equal(forwardCommonFieldBoard(0n, { ...valid, final_board_mask }), null);
  }
  assert.equal(forwardCommonFieldBoard(0n, { ...valid, path: [] }), null);
  assert.equal(forwardCommonFieldBoard(0n, { ...valid, source_queue: 'OI' }), null);
  assert.equal(forwardCommonFieldBoard(0x3fn, {
    ...valid, source_queue: 'IO', path: [{ ...finishLine, cleared_row_mask: 2 }, placeO]
  }), null);
});

test('all preview positions preserve low and high bits across 32-bit boundaries', () => {
  for (let bit = 0; bit < 240; bit++) {
    const mask = 1n << BigInt(bit);
    assert.equal(trailingZeroes(mask | (1n << 239n)), bit);
    assert.equal(occupiedRows(mask), Math.floor(bit / 10) + 1);
    const board = replayForwardPlacementBoard(mask, 24, []);
    assert.equal(board.cells[(23 - Math.floor(bit / 10)) * 10 + bit % 10], 'G');
  }
});

test('disjoint clears remap following placements without losing the two surviving rows', () => {
  const initial = 0x3fen | (0x3fen << 20n);
  const vertical = 1n | (1n << 10n) | (1n << 20n) | (1n << 30n);
  const next = 0xc03n << 1n;
  const pieces = [
    { piece: 'I', rotation: 1, x: 0, y: 0, cleared_lines: 2 },
    { piece: 'O', rotation: 0, x: 1, y: 0, cleared_lines: 0 }
  ];
  const forward = replayForwardPlacementBoard(initial, 4, [
    { ...pieces[0], placement_mask: String(vertical), cleared_row_mask: 5, board_after_mask: '0x401' },
    { ...pieces[1], placement_mask: String(next), cleared_row_mask: 0, board_after_mask: String(next | 0x401n) }
  ]);
  assert.equal(forward.height, 6);
  assert.equal(forward.page.placements[1].mask, (6n << 10n) | (6n << 30n));
  assert.equal(forward.finalMask, next | 0x401n);
  assert.equal(replaySetupCompletionBoard(String(initial), pieces, 4), null);
});

test('setup and forward replay retain the same completion after consecutive clears', () => {
  const initial = 0x3fn | (0x3fn << 10n);
  const step = { piece: 'I', rotation: 0, x: 6, y: 0, cleared_lines: 1 };
  const setup = replaySetupCompletionBoard(String(initial), [step, step], 4);
  const forward = replayForwardPlacementBoard(initial, 'auto', [
    { ...finishLine, board_after_mask: '0x3f' }, finishLine
  ]);
  assert.deepEqual(setup.cells, forward.cells);
  assert.deepEqual(setup.page, forward.page);
  assert.equal(replaySetupPlacementBoard('0x0', [step], 4), null);
  assert.equal(replaySetupCompletionBoard(String(initial), [step], 4), null);
});
