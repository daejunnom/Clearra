import { PlacementReplay } from './placementReplay.ts';
import type {
  ClearraForwardPathStep,
  ClearraForwardSearchOutcome,
  ClearraWasmSearchReport
} from '../wasm/wasmCommandClient';
import type { ForwardTool } from './forwardSearchModel';
import { forwardFieldRows, MAX_FORWARD_HEIGHT } from './forwardSearchLimits.ts';
import type {
  SolutionExportBoard,
  SolutionPiece
} from './solutionExport';

export type ForwardPlacementBoard = SolutionExportBoard & { finalMask: bigint };

const BOARD_WIDTH = 10;

export function matchesForwardReport(
  tool: ForwardTool,
  report: Pick<ClearraWasmSearchReport, 'forward_search_kind' | 'forward_guarantee'> | null
): boolean {
  // The build screen and ordinary damage search share the engine command.
  if (tool === 'build-100') {
    return report?.forward_search_kind === 'damage' &&
      report.forward_guarantee?.kind === 'build' && report.forward_guarantee.depth === 'all';
  }
  return report?.forward_search_kind === tool && !report.forward_guarantee;
}

export function forwardCommonFieldBoard(
  initialMask: bigint,
  outcome: Pick<ClearraForwardSearchOutcome, 'final_board_mask' | 'source_queue' | 'path'>
): ForwardPlacementBoard | null {
  // The guarantee is about the final field. The preview and copy show one
  // complete witness, including blocks removed during intermediate clears.
  if (!/^0x[0-9a-f]{1,64}$/i.test(outcome.final_board_mask)) return null;
  if (!outcome.path?.length || outcome.path.length !== outcome.source_queue.length) return null;
  const finalMask = BigInt(outcome.final_board_mask);
  if (forwardFieldRows(finalMask) > MAX_FORWARD_HEIGHT) return null;
  const board = replayForwardPlacementBoard(initialMask, 'auto', outcome.path);
  if (!board || board.finalMask !== finalMask) return null;
  board.page.comment = outcome.source_queue;
  return board;
}

export function replayForwardPlacementBoard(
  initialMask: bigint,
  height: number | 'auto',
  path: ClearraForwardPathStep[]
): ForwardPlacementBoard | null {
  // Common fields are not limited by the height of the input editor.
  const logicalHeight = height === 'auto' ? MAX_FORWARD_HEIGHT : height;
  if (!Number.isInteger(logicalHeight) || logicalHeight < 1 ||
      (initialMask >> BigInt(logicalHeight * BOARD_WIDTH))) return null;
  const replay = new PlacementReplay(initialMask, logicalHeight);
  for (const step of path) {
    const piece = forwardPiece(step.piece);
    const placement = parseMask(step.placement_mask);
    if (!piece || placement < 0n || popcount(placement) !== 4) return null;
    const cleared = replay.lock(piece, placement, step.cleared_lines);
    if (cleared === null || cleared !== step.cleared_row_mask ||
        replay.finalMask !== parseMask(step.board_after_mask)) return null;
  }
  return { ...replay.board(height === 'auto' ? 4 : undefined), finalMask: replay.finalMask };
}

function forwardPiece(value: string): SolutionPiece | null {
  return value === 'I' ||
    value === 'O' ||
    value === 'T' ||
    value === 'S' ||
    value === 'Z' ||
    value === 'J' ||
    value === 'L'
    ? value
    : null;
}

function parseMask(value: string): bigint {
  try {
    return BigInt(value);
  } catch {
    return -1n;
  }
}

function popcount(value: bigint): number {
  let count = 0;
  while (value !== 0n) {
    value &= value - 1n;
    count += 1;
  }
  return count;
}
