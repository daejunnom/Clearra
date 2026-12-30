import type { PcPathReplayCell, PcPathReplayFrame } from './pcPathReplayPresentation';

export const TILE_SIZE = 20;
const TOP_EDGE = 1;
const LEFT_EDGE = 2;
const BOTTOM_EDGE = 4;
const RIGHT_EDGE = 8;
const ALL_EDGES = TOP_EDGE | LEFT_EDGE | BOTTOM_EDGE | RIGHT_EDGE;

// Kept byte-for-byte aligned with the bounded Discord viewer palette.
export const PALETTE = [
  [30, 41, 39],
  [63, 74, 72],
  [123, 133, 129],
  [85, 203, 211],
  [243, 207, 77],
  [182, 106, 208],
  [101, 199, 120],
  [233, 110, 110],
  [98, 138, 224],
  [239, 156, 77],
  [38, 50, 46],
  [103, 116, 111],
  [255, 255, 255],
  [0, 0, 0],
  [0, 0, 0],
  [0, 0, 0]
] as const;

const RGBA_PALETTE = PALETTE.map(([r, g, b]) => [r, g, b, 255]);
const COLOR_INDEX = new Map<PcPathReplayCell, number>([
  [null, 0],
  ['G', 2],
  ['I', 3],
  ['O', 4],
  ['T', 5],
  ['S', 6],
  ['Z', 7],
  ['J', 8],
  ['L', 9]
]);

/** Shared bounded raster output for a static PNG preview. */
export function rasterizePcPathReplayFrame(frame: PcPathReplayFrame): { width: number; height: number; rgba: Uint8ClampedArray } {
  if (frame.width !== 10 || !Number.isInteger(frame.height) || frame.height < 1 || frame.height > 24 || frame.cells.length !== frame.width * frame.height) {
    throw new Error('invalid replay raster dimensions');
  }
  const indices = renderFrame(frame, TILE_SIZE);
  const rgba = new Uint8ClampedArray(indices.length * 4);
  indices.forEach((color, index) => { rgba.set(RGBA_PALETTE[color], index * 4); });
  return { width: frame.width * TILE_SIZE, height: frame.height * TILE_SIZE, rgba };
}

export function renderFrame(frame: PcPathReplayFrame, tileSize: number): Uint8Array {
  const pixelWidth = frame.width * tileSize;
  const pixelHeight = frame.height * tileSize;
  const pixels = new Uint8Array(pixelWidth * pixelHeight);
  for (let y = 0; y < frame.height; y += 1) {
    for (let x = 0; x < frame.width; x += 1) {
      paintCell(pixels, pixelWidth, frame, x, y, tileSize);
    }
  }
  return pixels;
}

function paintCell(
  pixels: Uint8Array,
  pixelWidth: number,
  frame: PcPathReplayFrame,
  x: number,
  boardY: number,
  tileSize: number
) {
  const color = frame.cells[boardY * frame.width + x];
  const screenY = frame.height - boardY - 1;
  const left = x * tileSize;
  const top = screenY * tileSize;
  const fill = COLOR_INDEX.get(color) ?? 2;
  fillRectangle(pixels, pixelWidth, left, top, tileSize, tileSize, fill);
  if (color === null) {
    paintEdges(pixels, pixelWidth, left, top, tileSize, 1, 1, ALL_EDGES);
    return;
  }

  let edgeMask = 0;
  if (!sameColor(frame, x, boardY + 1, color)) edgeMask |= TOP_EDGE;
  if (!sameColor(frame, x - 1, boardY, color)) edgeMask |= LEFT_EDGE;
  if (!sameColor(frame, x, boardY - 1, color)) edgeMask |= BOTTOM_EDGE;
  if (!sameColor(frame, x + 1, boardY, color)) edgeMask |= RIGHT_EDGE;
  paintEdges(pixels, pixelWidth, left, top, tileSize, 11, 10, edgeMask);
}

function sameColor(
  frame: PcPathReplayFrame,
  x: number,
  y: number,
  color: PcPathReplayCell
): boolean {
  return x >= 0 &&
    x < frame.width &&
    y >= 0 &&
    y < frame.height &&
    frame.cells[y * frame.width + x] === color;
}

function paintEdges(
  pixels: Uint8Array,
  pixelWidth: number,
  left: number,
  top: number,
  tileSize: number,
  highlight: number,
  border: number,
  edgeMask: number
) {
  if (edgeMask & TOP_EDGE) fillRectangle(pixels, pixelWidth, left, top, tileSize, 1, highlight);
  if (edgeMask & LEFT_EDGE) fillRectangle(pixels, pixelWidth, left, top, 1, tileSize, highlight);
  if (edgeMask & BOTTOM_EDGE) {
    fillRectangle(pixels, pixelWidth, left, top + tileSize - 1, tileSize, 1, border);
  }
  if (edgeMask & RIGHT_EDGE) {
    fillRectangle(pixels, pixelWidth, left + tileSize - 1, top, 1, tileSize, border);
  }
}

function fillRectangle(
  pixels: Uint8Array,
  width: number,
  x: number,
  y: number,
  rectangleWidth: number,
  rectangleHeight: number,
  value: number
) {
  for (let row = 0; row < rectangleHeight; row += 1) {
    pixels.fill(value, (y + row) * width + x, (y + row) * width + x + rectangleWidth);
  }
}
