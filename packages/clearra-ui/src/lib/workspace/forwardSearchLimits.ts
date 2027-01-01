export const MAX_FORWARD_CHAIN = 0xffff;
export const MAX_FORWARD_HEIGHT = 24;

// One row is the smallest editable field, even for the empty mask.
export { occupiedRows as forwardFieldRows } from './solutionMask.ts';

export function isValidForwardChain(value: number): boolean {
  return Number.isInteger(value) && value >= 0 && value <= MAX_FORWARD_CHAIN;
}
