import { PlacementReplay } from './placementReplay.ts';
import { paintSolutionPage } from './solutionMask.ts';
import type { ClearraWasmSearchPathStep } from '../wasm/wasmCommandClient';
import type { SolutionExportPage } from './solutionExport';

export type SetupPiece = 'I' | 'O' | 'T' | 'S' | 'Z' | 'J' | 'L';
export type SetupBoardCell = SetupPiece | 'G' | null;
export type SetupPlacementBoard = {
  cells: SetupBoardCell[];
  height: number;
  page: SolutionExportPage | null;
};

const BOARD_WIDTH = 10;
const SHAPES: Record<SetupPiece, ReadonlyArray<ReadonlyArray<readonly [number, number]>>> = {
  I: [
    [[0, 0], [1, 0], [2, 0], [3, 0]],
    [[0, 0], [0, 1], [0, 2], [0, 3]],
    [[0, 0], [1, 0], [2, 0], [3, 0]],
    [[0, 0], [0, 1], [0, 2], [0, 3]]
  ],
  O: [
    [[0, 0], [1, 0], [0, 1], [1, 1]],
    [[0, 0], [1, 0], [0, 1], [1, 1]],
    [[0, 0], [1, 0], [0, 1], [1, 1]],
    [[0, 0], [1, 0], [0, 1], [1, 1]]
  ],
  T: [
    [[0, 0], [1, 0], [2, 0], [1, 1]],
    [[0, 0], [0, 1], [0, 2], [1, 1]],
    [[0, 1], [1, 1], [2, 1], [1, 0]],
    [[1, 0], [1, 1], [1, 2], [0, 1]]
  ],
  S: [
    [[0, 0], [1, 0], [1, 1], [2, 1]],
    [[1, 0], [0, 1], [1, 1], [0, 2]],
    [[0, 0], [1, 0], [1, 1], [2, 1]],
    [[1, 0], [0, 1], [1, 1], [0, 2]]
  ],
  Z: [
    [[1, 0], [2, 0], [0, 1], [1, 1]],
    [[0, 0], [0, 1], [1, 1], [1, 2]],
    [[1, 0], [2, 0], [0, 1], [1, 1]],
    [[0, 0], [0, 1], [1, 1], [1, 2]]
  ],
  J: [
    [[0, 1], [0, 0], [1, 0], [2, 0]],
    [[0, 0], [0, 1], [0, 2], [1, 2]],
    [[0, 1], [1, 1], [2, 1], [2, 0]],
    [[0, 0], [1, 0], [1, 1], [1, 2]]
  ],
  L: [
    [[2, 1], [0, 0], [1, 0], [2, 0]],
    [[0, 0], [0, 1], [0, 2], [1, 0]],
    [[0, 1], [1, 1], [2, 1], [0, 0]],
    [[0, 2], [1, 0], [1, 1], [1, 2]]
  ]
};

export function replaySetupPlacementBoard(
  finalMask: string,
  path: ClearraWasmSearchPathStep[],
  height = 4
): SetupPlacementBoard | null {
  return replayPlacementBoard(0n, parseMask(finalMask), path, height);
}

export function replaySetupCompletionBoard(
  setupMask: string,
  path: ClearraWasmSearchPathStep[],
  height = 4
): SetupPlacementBoard | null {
  return replayPlacementBoard(parseMask(setupMask), 0n, path, height);
}

function replayPlacementBoard(
  initialMask: bigint,
  expectedFinalMask: bigint,
  path: ClearraWasmSearchPathStep[],
  height: number
): SetupPlacementBoard | null {
  if (initialMask < 0n || expectedFinalMask < 0n) return null;
  if (!Number.isInteger(height) || height < 1 || (initialMask >> BigInt(height * BOARD_WIDTH))) {
    return null;
  }
  const replay = new PlacementReplay(initialMask, height);
  for (const step of path) {
    const piece = setupPiece(step.piece);
    const shape = piece && SHAPES[piece][step.rotation];
    if (!piece || !shape) return null;

    let placement = 0n;
    for (const [dx, dy] of shape) {
      const x = step.x + dx;
      const y = step.y + dy;
      if (!Number.isInteger(x) || !Number.isInteger(y) ||
          x < 0 || x >= BOARD_WIDTH || y < 0 || y >= height) return null;
      placement |= 1n << BigInt(y * BOARD_WIDTH + x);
    }
    if (replay.lock(piece, placement, step.cleared_lines) === null) return null;
  }
  return replay.finalMask === expectedFinalMask ? replay.board(height) : null;
}

export function setupFinalBoard(finalMask: string, height = 4): SetupPlacementBoard {
  const mask = parseMask(finalMask);
  if (mask < 0n) {
    return { cells: Array<SetupBoardCell>(height * BOARD_WIDTH).fill(null), height, page: null };
  }
  const page = { height, initialMask: mask, placements: [] };
  const visible = BigInt.asUintN(height * BOARD_WIDTH, mask);
  return { cells: paintSolutionPage({ ...page, initialMask: visible }, height), height, page };
}

function setupPiece(value: string): SetupPiece | null {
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
