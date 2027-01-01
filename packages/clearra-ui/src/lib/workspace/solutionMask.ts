import type { SolutionBoardCell, SolutionExportPage } from './solutionExport';

const WIDTH = 10;

// The low set bit lies in the first nonzero 32-bit word. Narrowing the
// entire board to Number would lose cells above bit 52.
export function trailingZeroes(mask: bigint): number {
  if (mask === 0n) return 0;
  let offset = 0;
  let word = Number(mask & 0xffff_ffffn);
  while (word === 0) {
    mask >>= 32n;
    offset += 32;
    word = Number(mask & 0xffff_ffffn);
  }
  return offset + 31 - Math.clz32(word & -word);
}

export function occupiedRows(mask: bigint): number {
  return Math.ceil(mask.toString(2).length / WIDTH);
}

// Pages address rows from the bottom, the preview grid from the top.
// Callers validate all masks against their logical height before drawing.
export function paintSolutionPage(page: SolutionExportPage, height: number): SolutionBoardCell[] {
  const cells = Array<SolutionBoardCell>(height * WIDTH).fill(null);
  function paint(mask: bigint, color: SolutionBoardCell) {
    while (mask !== 0n) {
      const bit = trailingZeroes(mask);
      cells[(height - 1 - Math.floor(bit / WIDTH)) * WIDTH + bit % WIDTH] = color;
      mask &= mask - 1n;
    }
  }
  paint(page.initialMask, 'G');
  for (const placement of page.placements) paint(placement.mask, placement.piece);
  return cells;
}
