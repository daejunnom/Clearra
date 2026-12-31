// Shared field-capacity contract for command metadata and input validation.
// Keep this leaf independent of document codecs: job telemetry also reads the
// command catalogue but must not initialize the GUI/Discord input decoder.
export const DISCORD_PC_FIELD_MAX_ROWS = 6;
export const DISCORD_WIDE_FIELD_MAX_ROWS = 24;

// Height is a per-product capability. Typed PC replay has its own four-word
// source; legacy document inputs still retain their compact evidence domain.
export function discordPcMaxRows(input) {
  return ['pc-tiling-v2', 'pc-v2', 'pc-path-v2', 'pc-failed-v2', 'pc-score-v2', 'pc-score-finder-v2'].includes(input) ? DISCORD_WIDE_FIELD_MAX_ROWS : DISCORD_PC_FIELD_MAX_ROWS;
}

export function failedQueueSupportsB2b(lines) {
  return Number.isInteger(lines) && lines > DISCORD_PC_FIELD_MAX_ROWS && lines <= DISCORD_WIDE_FIELD_MAX_ROWS;
}

// A spin clears at most four lines. A build sums clears across all locks.
export function checkedLineRequirement(value, maximum = 4) {
  if (value === "any" || value === "0" ||
      (typeof value === "string" && /^[1-9]\d{0,2}\+?$/u.test(value) &&
        Number.parseInt(value, 10) <= maximum)) {
    return value;
  }
  throw new Error(`lines must be any, 0 through ${maximum}, or 1+ through ${maximum}+.`);
}

export function mirrorMask(mask, height) {
  let mirrored = 0n;
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < 10; x += 1) {
      const source = BigInt(y * 10 + x);
      if ((mask & (1n << source)) === 0n) continue;
      mirrored |= 1n << BigInt(y * 10 + (9 - x));
    }
  }
  return mirrored;
}
