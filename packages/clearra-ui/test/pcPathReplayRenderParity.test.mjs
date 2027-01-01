import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import { fullHeightPcReplayWitness } from '../../../tests/fixtures/contracts/extended_pc_replay_witness.v1.mjs';

import { build } from 'esbuild';

const packageRoot = fileURLToPath(new URL('..', import.meta.url));
const bundle = await build({
  bundle: true,
  format: 'esm',
  logLevel: 'silent',
  platform: 'node',
  stdin: {
    contents: `
      export { encodePcPathReplayGif } from './src/lib/workspace/pcPathReplayGif.ts';
      export {
        PC_PATH_REPLAY_FRAME_DELAY_MS,
        groupPcPathWitnesses,
        pcPathCandidateGroupExportPages,
        buildPcPathReplayFrames
      } from './src/lib/workspace/pcPathReplayPresentation.ts';
    `,
    loader: 'ts',
    resolveDir: packageRoot
  },
  write: false
});
const production = await import(
  `data:text/javascript;base64,${Buffer.from(bundle.outputFiles[0].text).toString('base64')}`
);

// Freeze the grid, palette, timing and encoding of both GUI fixtures. Check
// their board contents separately so a changed pixel digest is diagnosable.
function assertReplayGif(frames, digest) {
  const gif = production.encodePcPathReplayGif(frames);
  assert.equal(production.PC_PATH_REPLAY_FRAME_DELAY_MS, 500);
  assert.equal(createHash('sha256').update(gif).digest('hex'), digest);
}

test('GUI PC replay shows the initial board, the I lock and the one-line clear', () => {
  const frames = production.buildPcPathReplayFrames(witness(), 4);
  assert.deepEqual(frames.map(f => f.phase), ['initial', 'lock', 'after-clear']);
  const empty = Array(40).fill(null);
  assert.deepEqual(frames[0].cells, empty.slice().fill('G', 0, 6));
  assert.deepEqual(frames[1].cells, empty.slice().fill('G', 0, 6).fill('I', 6, 10));
  assert.deepEqual(frames[2].cells, empty);
  assertReplayGif(frames, 'e0728d95406b6a9a156ca92f7bda63964809af2cd9793fda0c3e81eb503eab43');
});

test('Build export retains original and mirrored paths in one canonical group', () => {
  const original = witness();
  const left = '0x000000000000000f';
  const right = '0x00000000000003c0';
  const empty = '0x0000000000000000';
  original.steps[0] = { ...original.steps[0], x: '0', placement_mask: left,
    board_before_mask: empty, board_after_placement_mask: left,
    board_after_line_clear_mask: left, cleared_row_mask: empty, cleared_lines: '0',
    line_clear_identity: 'rows:0000000000000000:count:0' };
  const mirror = { ...original, normalized_trace_key: 'trk1:mirror',
    steps: [{ ...original.steps[0], x: '6', placement_mask: right,
      board_after_placement_mask: right, board_after_line_clear_mask: right }] };
  const [group] = production.groupPcPathWitnesses([original, mirror]);
  assert.equal(group.witnessCount, 2);
  assert.equal(production.pcPathCandidateGroupExportPages(group, 4, [left, right]).length, 2);
  assert.throws(() => production.pcPathCandidateGroupExportPages(group, 4, [left]), /authorized/u);
});

test('GUI renders six four-line clears without explicit mask-width metadata', () => {
  const member = fullHeightPcReplayWitness();
  const frames = production.buildPcPathReplayFrames(member, 24);
  assert.equal(frames.length, 13);
  for (const [i, frame] of frames.entries()) {
    const rows = 24 - Math.floor(i / 2) * 4;
    assert.equal(frame.height, 24);
    assert.equal(frame.phase, i === 0 ? 'initial' : i % 2 ? 'lock' : 'after-clear');
    const expected = Array.from({ length: 240 }, (_, cell) => {
      if (cell >= rows * 10) return null;
      if (cell % 10 !== 9) return 'G';
      return i % 2 && cell < 40 ? 'I' : null;
    });
    assert.deepEqual(frame.cells, expected, `frame ${i}`);
  }
  assertReplayGif(frames, 'bc2079dbeb4d9d7476f1c1ea7f8f1e076d949c3e5f7d675b3cf23ce3693a574c');
  const [group] = production.groupPcPathWitnesses([member]);
  const [page] = production.pcPathCandidateGroupExportPages(group, 24);
  assert.equal(page.height, 24);
  assert.equal(page.placements.length, 6);
  assert.ok(page.initialMask >> 192n);
  const bad = structuredClone(member);
  bad.steps[1].board_after_line_clear_mask = '0x0000000000000000';
  assert.throws(() => production.buildPcPathReplayFrames(bad, 24), /not canonical/u);
});

function witness() {
  return {
    candidate_id: '1',
    producer_candidate_id: '37',
    pattern_id: '0',
    trace_identity: 'trace-a',
    normalized_trace_key: 'trk1:trace-a',
    consumed_piece_count: '1',
    terminal_hold_piece: null,
    steps: [{
      step_index: '0',
      operation_id: '0',
      active_piece: 'I',
      input_cursor: '0',
      output_cursor: '1',
      input_hold_piece: null,
      output_hold_piece: null,
      hold_decision: 'none',
      rotation: '0',
      x: '6',
      y: '0',
      placement_mask: '0x00000000000003c0',
      board_before_mask: '0x000000000000003f',
      board_after_placement_mask: '0x00000000000003ff',
      board_after_line_clear_mask: '0x0000000000000000',
      cleared_row_mask: '0x0000000000000001',
      cleared_lines: '1',
      line_clear_identity: 'rows:0000000000000001:count:1'
    }]
  };
}
