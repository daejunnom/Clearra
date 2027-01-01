import type {
  ClearraForwardPathStep,
  ClearraForwardSearchOutcome,
  ClearraWasmSearchReport
} from '../wasm/wasmCommandClient';
import type { ForwardTool } from './forwardSearchModel';
import { forwardFieldRows, MAX_FORWARD_HEIGHT } from './forwardSearchLimits.ts';
import type {
  SolutionBoardCell,
  SolutionExportBoard,
  SolutionExportPlacement,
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
  const logicalRows = emptyRows(logicalHeight);
  const displayRows = emptyRows(logicalHeight);
  const logicalToDisplay = Array.from({ length: logicalHeight }, (_, row) => row);
  const placements: SolutionExportPlacement[] = [];
  let finalMask = initialMask;

  if (!writeInitialBoard(logicalRows, displayRows, initialMask)) return null;

  for (const step of path) {
    const piece = forwardPiece(step.piece);
    const placement = parseMask(step.placement_mask);
    if (!piece || placement < 0n || popcount(placement) !== 4) return null;
    const displayPlacement = writePlacement(
      logicalRows,
      displayRows,
      logicalToDisplay,
      placement,
      piece
    );
    if (displayPlacement === null) return null;
    placements.push({ mask: displayPlacement, piece });

    const fullRows = logicalRows
      .map((row, index) => (row.every((cell) => cell !== null) ? index : -1))
      .filter((row) => row >= 0);
    const clearedRowMask = fullRows.reduce((mask, row) => mask | (1 << row), 0) >>> 0;
    if (fullRows.length !== step.cleared_lines || clearedRowMask !== step.cleared_row_mask) {
      return null;
    }

    for (let row = logicalRows.length - 1; row >= 0; row -= 1) {
      if ((clearedRowMask & (1 << row)) === 0) continue;
      logicalRows.splice(row, 1);
      logicalToDisplay.splice(row, 1);
    }
    for (let row = 0; row < fullRows.length; row += 1) {
      logicalRows.push(Array<SolutionBoardCell>(BOARD_WIDTH).fill(null));
      logicalToDisplay.push(displayRows.length);
      displayRows.push(Array<SolutionBoardCell>(BOARD_WIDTH).fill(null));
    }

    finalMask = occupiedMask(logicalRows);
    if (finalMask !== parseMask(step.board_after_mask)) return null;
  }

  if (height === 'auto') {
    while (displayRows.length > 4 && displayRows.at(-1)!.every((cell) => cell === null)) {
      displayRows.pop();
    }
  }
  const resultHeight = displayRows.length;
  return {
    cells: displayRows.reverse().flat(),
    height: resultHeight,
    finalMask,
    page: { height: resultHeight, initialMask, placements }
  };
}

function emptyRows(height: number): SolutionBoardCell[][] {
  return Array.from({ length: height }, () =>
    Array<SolutionBoardCell>(BOARD_WIDTH).fill(null)
  );
}

function writeInitialBoard(
  logicalRows: SolutionBoardCell[][],
  displayRows: SolutionBoardCell[][],
  mask: bigint
): boolean {
  for (let bit = 0; bit < logicalRows.length * BOARD_WIDTH; bit += 1) {
    if ((mask & (1n << BigInt(bit))) === 0n) continue;
    const y = Math.floor(bit / BOARD_WIDTH);
    const x = bit % BOARD_WIDTH;
    logicalRows[y][x] = 'G';
    displayRows[y][x] = 'G';
  }
  return mask >> BigInt(logicalRows.length * BOARD_WIDTH) === 0n;
}

function writePlacement(
  logicalRows: SolutionBoardCell[][],
  displayRows: SolutionBoardCell[][],
  logicalToDisplay: number[],
  mask: bigint,
  piece: SolutionPiece
): bigint | null {
  if (mask >> BigInt(logicalRows.length * BOARD_WIDTH)) return null;
  let displayMask = 0n;
  for (let bit = 0; bit < logicalRows.length * BOARD_WIDTH; bit += 1) {
    if ((mask & (1n << BigInt(bit))) === 0n) continue;
    const y = Math.floor(bit / BOARD_WIDTH);
    const x = bit % BOARD_WIDTH;
    const displayY = logicalToDisplay[y];
    if (logicalRows[y][x] !== null || displayRows[displayY][x] !== null) return null;
    logicalRows[y][x] = piece;
    displayRows[displayY][x] = piece;
    displayMask |= 1n << BigInt(displayY * BOARD_WIDTH + x);
  }
  return displayMask;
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

function occupiedMask(rows: SolutionBoardCell[][]): bigint {
  let mask = 0n;
  for (let y = 0; y < rows.length; y += 1) {
    for (let x = 0; x < BOARD_WIDTH; x += 1) {
      if (rows[y][x] !== null) mask |= 1n << BigInt(y * BOARD_WIDTH + x);
    }
  }
  return mask;
}
