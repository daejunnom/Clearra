import type { SolutionExportPlacement, SolutionPiece } from './solutionExport';
import { occupiedRows, paintSolutionPage, trailingZeroes } from './solutionMask.ts';

// Once a row clears, subsequent locks address the compressed logical mask.
// Export keeps those removed rows, so only the four new cells need mapping.
export class PlacementReplay {
  private readonly initialMask: bigint;
  private readonly limit: bigint;
  private readonly rowStarts: bigint;
  private readonly placements: SolutionExportPlacement[] = [];
  private rowMap: number[] | null = null;
  private readonly height: number;
  private displayHeight: number;
  private occupied: bigint;

  constructor(initialMask: bigint, height: number) {
    this.initialMask = this.occupied = initialMask;
    this.height = this.displayHeight = height;
    this.limit = BigInt(height * 10);
    this.rowStarts = ((1n << this.limit) - 1n) / 0x3ffn;
  }

  get finalMask(): bigint {
    return this.occupied;
  }

  // A successful lock returns the logical row mask before compression.
  lock(piece: SolutionPiece, mask: bigint, lines: number): number | null {
    if (mask <= 0n || (mask >> this.limit) || (this.occupied & mask)) return null;
    let displayMask = mask;
    if (this.rowMap) {
      displayMask = 0n;
      for (let bits = mask; bits; bits &= bits - 1n) {
        const bit = trailingZeroes(bits);
        displayMask |= 1n << BigInt(this.rowMap[Math.floor(bit / 10)] * 10 + bit % 10);
      }
    }
    this.placements.push({ piece, mask: displayMask });
    this.occupied |= mask;

    // Ten consecutive occupied cells at an aligned row start. Spans crossing
    // a row boundary are removed by rowStarts, including at word boundaries.
    const two = this.occupied & (this.occupied >> 1n);
    const four = two & (two >> 2n);
    const eight = four & (four >> 4n);
    const full = eight & (two >> 8n) & this.rowStarts;
    if (!full) return lines === 0 ? 0 : null;

    this.rowMap ??= Array.from({ length: this.height }, (_, y) => y);
    let cleared = 0;
    let count = 0;
    // Delete from the top so lower rows retain their pre-clear coordinates.
    for (let rows = full; rows; ) {
      const row = occupiedRows(rows) - 1;
      const start = 1n << BigInt(row * 10);
      rows ^= start;
      this.occupied = (this.occupied & (start - 1n)) | ((this.occupied >> 10n) & -start);
      this.rowMap.splice(row, 1);
      cleared |= 1 << row;
      count++;
    }
    if (count !== lines) return null;
    for (let i = 0; i < count; i++) this.rowMap.push(this.displayHeight++);
    return cleared >>> 0;
  }

  board(minimumHeight = this.displayHeight) {
    const { placements, initialMask } = this;
    let height = this.displayHeight;
    if (height > minimumHeight) {
      let painted = initialMask;
      for (const placement of placements) painted |= placement.mask;
      height = Math.max(minimumHeight, occupiedRows(painted));
    }
    const page = { height, initialMask, placements };
    return { height, page, cells: paintSolutionPage(page, height) };
  }
}
