import type { ClearraDesktopRequest } from '../host';
import type { WorkspaceLanguage } from '../i18n/languageManifest.ts';
import {
  acceleratorOptOuts,
  cpuCommandArguments,
  workerCommandArguments,
  type SearchBackend
} from './searchExecutionModel.ts';
import {
  cliCommandRequestForDesktop,
  serializeCliCommandArguments
} from './cliCommandModel.ts';

export type { SearchBackend } from './searchExecutionModel.ts';

export type ScoreMode =
  | 'tiling'
  | 'path'
  | 'off'
  | 'minimum-cover'
  | 'summary'
  | 'score-finder'
  | 'score-minimals'
  | 'failed-queue';

export function isWorkspaceScoreProduct(scoreMode: ScoreMode): boolean {
  return scoreMode === 'summary' || scoreMode === 'score-finder' || scoreMode === 'score-minimals';
}

export type ScoreProfile = 'guideline' | 'jstris-ultra' | 'tetrio';
export type RuleProfile = 'srs-plus' | 'srs' | 'srs-x' | 'jstris-180' | 'no-kick';
export type SpinProfile =
  | 't-spins'
  | 't-spins-plus'
  | 'all-spin'
  | 'all-spin-plus'
  | 'all-mini'
  | 'all-mini-plus';
export type QueueKnowledge = 'oracle' | 'visible-7';
export type SolverHoldPiece = 'empty' | 'I' | 'O' | 'T' | 'S' | 'Z' | 'J' | 'L';

export const WORKSPACE_PC_MAX_LINES = 24;
export const DEFAULT_FIELD_HEIGHT = 8;

export type SolverWorkspaceRequest = {
  lines: number;
  boardMask: bigint;
  queue: string;
  holdEnabled: boolean;
  /** Omitted callers keep the historical empty-hold scenario. */
  holdPiece?: SolverHoldPiece;
  queueKnowledge: QueueKnowledge;
  scoreMode: ScoreMode;
  pinnedSolutionKeys: string[];
  pinnedSolutionDocument?: string;
  pinnedSourceSetHash?: string;
  scoreProfile: ScoreProfile;
  rule: RuleProfile;
  spinProfile: SpinProfile;
  preserveB2B: boolean;
  initialB2B: number;
  solutionProbabilities: boolean;
  /** Legacy draft fields; every GUI execution uses CPU with no GPU warmup. */
  backend: SearchBackend;
  gpuDevice: string;
  workers: number;
  useAllLogicalProcessors: boolean;
  /** Saved-draft compatibility; the retired beta prepass is always disabled. */
  precomputeBuildDependencies: boolean;
  legalBoardEnabled: boolean;
  conditionedReachabilityEnabled: boolean;
  /** Exact pattern-universe ceiling for generated factorized inputs. */
  maxPatterns?: number;
};

export type WorkspaceValidationCode =
  | 'queue_invalid'
  | 'pinned_solution_document_invalid'
  | 'visible-seven-minimum-cover-unsupported'
  | 'pc-score-finder-fixed-queue-required'
  | 'target_lines_invalid'
  | 'pc_extended_result_unavailable'
  | 'pc_extended_options_unavailable'
  | 'scenario_outside_target'
  | 'scenario_not_tileable'
  | 'scenario_supply_mismatch'
  | 'scenario_full'
  | 'worker_count_invalid'
  | 'initial_b2b_invalid';

export function createDefaultWorkspaceRequest(): SolverWorkspaceRequest {
  return {
    lines: 4,
    boardMask: 0n,
    queue: '',
    holdEnabled: true,
    queueKnowledge: 'oracle',
    scoreMode: 'off',
    pinnedSolutionKeys: [],
    scoreProfile: 'tetrio',
    rule: 'srs-plus',
    spinProfile: 't-spins',
    preserveB2B: false,
    initialB2B: 0,
    solutionProbabilities: false,
    backend: 'cpu',
    gpuDevice: 'auto',
    workers: defaultWorkerCount(),
    useAllLogicalProcessors: false,
    precomputeBuildDependencies: false,
    legalBoardEnabled: true,
    conditionedReachabilityEnabled: true
  };
}

/** Preserve inactive user choices; normalization belongs only at execution boundaries. */
export function updateWorkspaceDraft(
  request: SolverWorkspaceRequest,
  change: Partial<SolverWorkspaceRequest>
): SolverWorkspaceRequest {
  return { ...request, ...change };
}

export function supportsExtendedFailedQueueB2B(request: SolverWorkspaceRequest): boolean {
  return request.scoreMode === 'failed-queue' && request.lines > 6;
}

export function normalizeWorkspaceRequest(
  request: SolverWorkspaceRequest
): SolverWorkspaceRequest {
  assertGuiScoreMode(request.scoreMode);
  // Normalize saved backend and device drafts to the current CPU product.
  // The retired beta control selected an optional feasibility prepass, not the
  // automatic candidate dependency optimizations. Ignore its saved draft value.
  request = { ...request, backend: 'cpu', gpuDevice: 'auto', precomputeBuildDependencies: false };
  if (request.scoreMode === 'tiling') {
    return {
      ...request,
      queueKnowledge: 'oracle',
      rule: 'srs-plus',
      scoreProfile: 'tetrio',
      spinProfile: 't-spins',
      preserveB2B: false,
      initialB2B: 0,
      solutionProbabilities: false,
      legalBoardEnabled: false,
      conditionedReachabilityEnabled: false
    };
  }
  // Exact failure complements and replays require the complete queue.
  if (request.scoreMode === 'path' || request.scoreMode === 'failed-queue') {
    const preserveB2B = supportsExtendedFailedQueueB2B(request) && request.preserveB2B;
    return {
      ...request,
      queueKnowledge: 'oracle',
      scoreProfile: 'tetrio',
      spinProfile: preserveB2B ? request.spinProfile : 't-spins',
      preserveB2B,
      initialB2B: 0,
      solutionProbabilities: false
    };
  }
  if (isWorkspaceScoreProduct(request.scoreMode)) {
    return {
      ...request,
      queueKnowledge: 'oracle',
      scoreProfile: request.scoreMode === 'score-finder' ? 'jstris-ultra' : request.scoreProfile,
      spinProfile: request.scoreMode === 'score-finder' ? 't-spins' : request.spinProfile,
      initialB2B: request.scoreMode === 'score-finder' ? Math.min(1, Math.max(0, Math.trunc(request.initialB2B))) : request.initialB2B,
      preserveB2B: false,
      solutionProbabilities: false,
      maxPatterns: undefined
    };
  }
  if (request.scoreMode === 'minimum-cover') {
    return {
      ...request,
      queueKnowledge: 'oracle',
      scoreProfile: 'tetrio',
      spinProfile: request.preserveB2B ? request.spinProfile : 't-spins',
      initialB2B: 0
    };
  }
  return {
    ...request,
    scoreProfile: 'tetrio',
    spinProfile: request.preserveB2B ? request.spinProfile : 't-spins',
    initialB2B: 0
  };
}

export function defaultWorkerCount(
  hardwareConcurrency?: number,
  useAllLogicalProcessors = false
): number {
  const logicalProcessors = logicalProcessorCount(hardwareConcurrency);
  return useAllLogicalProcessors ? logicalProcessors : Math.max(1, logicalProcessors - 1);
}

export function defaultBrowserWorkerCount(
  hardwareConcurrency?: number,
  useAllLogicalProcessors = false
): number {
  return defaultWorkerCount(hardwareConcurrency, useAllLogicalProcessors);
}

export function logicalProcessorCount(hardwareConcurrency?: number): number {
  // Host inspection belongs to HostCapabilitySnapshot. Callers that do not
  // own that snapshot receive the conservative single-processor default.
  const reported = hardwareConcurrency ?? 1;
  return Number.isFinite(reported) ? Math.max(1, Math.floor(reported)) : 1;
}

export function normalizeQueueInput(value: string): string {
  const normalized = value.toUpperCase().replace(/[\s,]+/g, '');
  return /[P\[\]*!;]/.test(normalized)
    ? normalized
    : normalized.replace(/[-_|]+/g, '');
}

export type BrowserQueueInput = {
  source: string;
  kind: 'fixed' | 'pattern';
  sequenceLength: number;
};

const STANDARD_PIECE_LETTERS = 'IOTSZLJ';

// A form validates its supply in several controls and then emits the same
// command. Keep only small inputs and separate the common-build policy.
const recentQueues = {
  any: new Map<string, BrowserQueueInput | null>(),
  'fixed-multiset': new Map<string, BrowserQueueInput | null>()
};

export function parseBrowserQueueInput(
  value: string,
  supply: 'any' | 'fixed-multiset' = 'any'
): BrowserQueueInput | null {
  if (value.length > 4096) return parseQueue(value, supply);
  const cache = recentQueues[supply];
  let result = cache.get(value);
  if (result === undefined) {
    result = parseQueue(value, supply);
    if (cache.size >= 8) cache.delete(cache.keys().next().value!);
    cache.set(value, result);
  }
  // The caller owns its DTO. Never share mutable parsed objects across forms.
  return result && { ...result };
}

function parseQueue(value: string, supply: keyof typeof recentQueues): BrowserQueueInput | null {
  const input = normalizeQueueInput(value);
  if (!input) return null;

  let cursor = 0;
  let pattern = false;
  let alternativeHasAtom = false;
  let alternativeLength = 0;
  let sequenceLength: number | null = null;

  // Draws are independent. A partial draw admits a substitution even
  // with every other atom unchanged. Only unions need per-piece counts.
  const counts = supply === 'fixed-multiset' && input.includes(';')
    ? new Array<number>(STANDARD_PIECE_LETTERS.length).fill(0)
    : null;
  let reference: number[] | null = null;

  function recordDraw(
    drawCount: number,
    choiceCount = STANDARD_PIECE_LETTERS.length,
    listed?: ReadonlySet<string>,
    complement = false
  ): boolean {
    if (supply === 'any') return true;
    if (drawCount !== choiceCount) return false;
    if (counts) {
      for (let i = 0; i < counts.length; i++) {
        if (!listed || listed.has(STANDARD_PIECE_LETTERS[i]) !== complement) counts[i] += 1;
      }
    }
    return true;
  }

  function finishAlternative(): boolean {
    if (!counts) return true;
    const first = reference ??= counts.slice();
    const matches = counts.every((count, i) => count === first[i]);
    counts.fill(0);
    return matches;
  }

  while (cursor < input.length) {
    const character = input[cursor];
    const piece = STANDARD_PIECE_LETTERS.indexOf(character);
    if (piece >= 0) {
      if (counts) counts[piece] += 1;
      cursor += 1;
      alternativeHasAtom = true;
      alternativeLength += 1;
      continue;
    }

    if (character === 'P') {
      cursor += 1;
      const countStart = cursor;
      while (cursor < input.length && /[0-9]/.test(input[cursor])) cursor += 1;
      if (cursor === countStart) return null;
      const drawCount = Number(input.slice(countStart, cursor));
      if (!Number.isInteger(drawCount) || drawCount < 1 || drawCount > 7) return null;
      if (!recordDraw(drawCount)) return null;
      pattern = true;
      alternativeHasAtom = true;
      alternativeLength += drawCount;
      continue;
    }

    if (character === '[') {
      cursor += 1;
      const complement = input[cursor] === '^';
      if (complement) cursor += 1;
      const choicesStart = cursor;
      while (cursor < input.length && input[cursor] !== ']') {
        if (!STANDARD_PIECE_LETTERS.includes(input[cursor])) return null;
        cursor += 1;
      }
      if (cursor >= input.length || input[cursor] !== ']') return null;
      if (!complement && cursor === choicesStart) return null;
      const listed = new Set(input.slice(choicesStart, cursor));
      const choiceCount = complement ? STANDARD_PIECE_LETTERS.length - listed.size : listed.size;
      if (choiceCount < 1) return null;
      cursor += 1;

      let hasExplicitSuffix = false;
      let drawCount = 1;
      if (input[cursor] === '!') {
        cursor += 1;
        hasExplicitSuffix = true;
        drawCount = choiceCount;
      } else if (cursor < input.length && /[0-9]/.test(input[cursor])) {
        hasExplicitSuffix = true;
        const countStart = cursor;
        while (cursor < input.length && /[0-9]/.test(input[cursor])) cursor += 1;
        drawCount = Number(input.slice(countStart, cursor));
        if (!Number.isInteger(drawCount) || drawCount < 1 || drawCount > choiceCount) return null;
      }

      if (!hasExplicitSuffix && input[cursor] === 'P') return null;
      if (!recordDraw(drawCount, choiceCount, listed, complement)) return null;
      pattern = true;
      alternativeHasAtom = true;
      alternativeLength += drawCount;
      continue;
    }

    if (character === '*') {
      cursor += 1;
      let drawCount = 1;
      if (input[cursor] === '!') {
        cursor += 1;
        drawCount = STANDARD_PIECE_LETTERS.length;
      } else if (
        (cursor < input.length && /[0-9]/.test(input[cursor])) ||
        input[cursor] === 'P'
      ) {
        return null;
      }
      if (!recordDraw(drawCount)) return null;
      pattern = true;
      alternativeHasAtom = true;
      alternativeLength += drawCount;
      continue;
    }

    if (character === ';') {
      if (!alternativeHasAtom || !finishAlternative()) return null;
      if (sequenceLength !== null && sequenceLength !== alternativeLength) return null;
      sequenceLength = alternativeLength;
      cursor += 1;
      pattern = true;
      alternativeHasAtom = false;
      alternativeLength = 0;
      continue;
    }

    return null;
  }

  if (!alternativeHasAtom || !finishAlternative()) return null;
  if (sequenceLength !== null && sequenceLength !== alternativeLength) return null;
  return {
    source: input,
    kind: pattern ? 'pattern' : 'fixed',
    sequenceLength: alternativeLength
  };
}

export function boardCellMask(x: number, y: number): bigint {
  return 1n << BigInt(y * 10 + x);
}

export function boardCellOccupied(mask: bigint, x: number, y: number): boolean {
  return (mask & boardCellMask(x, y)) !== 0n;
}

export function setBoardCell(mask: bigint, x: number, y: number, occupied: boolean): bigint {
  const cell = boardCellMask(x, y);
  return occupied ? mask | cell : mask & ~cell;
}

export function trimBoardMask(mask: bigint, height: number): bigint {
  const cells = Math.max(0, Math.min(240, Math.trunc(height) * 10));
  return mask & ((1n << BigInt(cells)) - 1n);
}

export type CompletedRowClear = {
  boardMask: bigint;
  clearedRows: number;
};

export function clearCompletedRows(mask: bigint, height: number): CompletedRowClear {
  const boundedHeight = Math.max(0, Math.min(24, Math.trunc(height)));
  const trimmed = trimBoardMask(mask, boundedHeight);
  const fullRow = (1n << 10n) - 1n;
  let boardMask = 0n;
  let writeY = 0;
  let clearedRows = 0;

  for (let readY = 0; readY < boundedHeight; readY += 1) {
    const row = (trimmed >> BigInt(readY * 10)) & fullRow;
    if (row === fullRow) {
      clearedRows += 1;
      continue;
    }
    boardMask |= row << BigInt(writeY * 10);
    writeY += 1;
  }

  return {
    boardMask,
    clearedRows
  };
}

export function normalizeWorkspaceInitialField(
  request: SolverWorkspaceRequest
): { request: SolverWorkspaceRequest; clearedRows: number } {
  // Initial line clears compact the occupied field, not the user's target
  // frame. Keeping `lines` stable matches the CLI scenario compiler.
  const normalized = clearCompletedRows(request.boardMask, request.lines);
  return {
    request: normalized.clearedRows > 0
      ? { ...request, boardMask: normalized.boardMask }
      : request,
    clearedRows: normalized.clearedRows
  };
}

export function mirrorBoardMask(mask: bigint, height: number): bigint {
  let mirrored = 0n;
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < 10; x += 1) {
      if (boardCellOccupied(mask, x, y)) {
        mirrored |= boardCellMask(9 - x, y);
      }
    }
  }
  return mirrored;
}

export function boardMaskHex(mask: bigint): string {
  return `0x${mask.toString(16).padStart(16, '0')}`;
}

export function occupiedCellCount(mask: bigint): number {
  let value = mask;
  let count = 0;
  while (value !== 0n) {
    value &= value - 1n;
    count += 1;
  }
  return count;
}

function pcEmptyCells(request: SolverWorkspaceRequest): number {
  const normalized = clearCompletedRows(request.boardMask, request.lines);
  return request.lines * 10 - occupiedCellCount(normalized.boardMask);
}

// --pieces is the number of locks. Only an already occupied, usable hold
// can reduce the minimum number of draws. Extra lookahead is optional.
export function scenarioPieceWindow(request: SolverWorkspaceRequest): number | null {
  const emptyCells = pcEmptyCells(request);
  return emptyCells > 0 && emptyCells % 4 === 0 ? emptyCells / 4 : null;
}

function requiredDraws(request: SolverWorkspaceRequest, locks: number): number {
  return locks - Number(request.holdEnabled && (request.holdPiece ?? 'empty') !== 'empty');
}

// The editor displays the cells still on screen. The solver removes
// complete starting rows but keeps the requested target height.
export function pcEditorCounts(request: SolverWorkspaceRequest) {
  const { boardMask, clearedRows } = clearCompletedRows(request.boardMask, request.lines);
  const after = request.lines * 10 - occupiedCellCount(boardMask);
  const before = after - clearedRows * 10;
  const draws = (cells: number) => cells % 4 === 0
    ? Math.max(0, requiredDraws(request, cells / 4)) : null;
  return {
    piecesNeeded: draws(before),
    afterClear: clearedRows ? draws(after) : undefined
  };
}

// The browser may deliver just the two endpoints of a fast stroke.
// Walk the major axis once and apply the entire stroke as one edit.
export function boardStrokeMask(x0: number, y0: number, x1: number, y1: number): bigint {
  const dx = x1 - x0;
  const dy = y1 - y0;
  const steps = Math.max(Math.abs(dx), Math.abs(dy));
  let mask = boardCellMask(x0, y0);
  for (let i = 1; i <= steps; i++) {
    mask |= boardCellMask(Math.round(x0 + i * dx / steps), Math.round(y0 + i * dy / steps));
  }
  return mask;
}

export function automaticPcTargetLines(
  boardMask: bigint,
  queue: string,
  maxLines = 4
): number | null {
  const boundedMaxLines = Math.max(1, Math.min(24, Math.trunc(maxLines)));
  const parsedQueue = parseBrowserQueueInput(queue);
  if (!parsedQueue) return null;

  const normalized = clearCompletedRows(boardMask, boundedMaxLines);
  const occupiedCells = occupiedCellCount(normalized.boardMask);
  let occupiedHeight = 0;
  for (let index = 0; index < boundedMaxLines * 10; index += 1) {
    if ((normalized.boardMask & (1n << BigInt(index))) !== 0n) {
      occupiedHeight = Math.floor(index / 10) + 1;
    }
  }

  for (let lines = boundedMaxLines; lines >= Math.max(1, occupiedHeight); lines -= 1) {
    const emptyCells = lines * 10 - occupiedCells;
    if (emptyCells <= 0 || emptyCells % 4 !== 0) continue;
    if (emptyCells / 4 <= parsedQueue.sequenceLength) return lines;
  }
  return null;
}

export function workspaceValidationCodes(
  request: SolverWorkspaceRequest,
  _runtime: 'web' | 'desktop'
): WorkspaceValidationCode[] {
  assertGuiScoreMode(request.scoreMode);
  const errors: WorkspaceValidationCode[] = [];
  const targetLinesValid = Number.isInteger(request.lines) && request.lines >= 1 && request.lines <= WORKSPACE_PC_MAX_LINES;
  if (!targetLinesValid) {
    errors.push('target_lines_invalid');
  }
  if (targetLinesValid && request.lines > 6) {
    // These are execution capabilities, not a board-height validation rule.
    // Never silently lower workers, change the result mode, or erase options
    // to turn a not-yet-connected product into a different successful search.
    const execution = normalizeWorkspaceRequest(request);
    if (!['tiling', 'off', 'minimum-cover', 'failed-queue', 'summary', 'score-finder', 'score-minimals', 'path'].includes(execution.scoreMode)) {
      errors.push('pc_extended_result_unavailable');
    }
    // Full-height CPU producer/verifier/merger capabilities preserve requested
    // workers on both surfaces. Only ordinary all/unique enumeration has an
    // observation-policy owner; typed reducers still require the supplied queue.
    if (execution.queueKnowledge !== 'oracle' && execution.scoreMode !== 'off') {
      errors.push('pc_extended_options_unavailable');
    }
  }
  const parsedQueue = parseBrowserQueueInput(request.queue);
  if (!parsedQueue && request.queue.trim() !== '') {
    errors.push('queue_invalid');
  }
  if (
    request.queueKnowledge === 'visible-7' &&
    (request.scoreMode === 'minimum-cover' || request.scoreMode === 'score-minimals')
  ) {
    errors.push('visible-seven-minimum-cover-unsupported');
  }
  if (request.scoreMode === 'minimum-cover' && request.pinnedSolutionKeys.length > 0 &&
      (!request.pinnedSolutionDocument ||
        !/^ctk3(?:b_|_|@)/u.test(request.pinnedSolutionDocument) ||
        (request.pinnedSourceSetHash !== undefined &&
          !/^cts1:[0-9a-f]{16}$/u.test(request.pinnedSourceSetHash)))) {
    errors.push('pinned_solution_document_invalid');
  }
  if (request.scoreMode === 'score-finder' && parsedQueue?.kind !== 'fixed') {
    errors.push('pc-score-finder-fixed-queue-required');
  }
  if (targetLinesValid) {
    const boundedBoard = trimBoardMask(request.boardMask, request.lines);
    if (request.boardMask !== boundedBoard) {
      errors.push('scenario_outside_target');
    } else {
      const emptyCells = pcEmptyCells(request);
      if (emptyCells === 0) errors.push('scenario_full');
      else if (emptyCells % 4 !== 0) errors.push('scenario_not_tileable');
      else if (parsedQueue && parsedQueue.sequenceLength < requiredDraws(request, emptyCells / 4)) {
        errors.push('scenario_supply_mismatch');
      }
    }
  }
  if (!Number.isInteger(request.workers) || request.workers < 1) {
    errors.push('worker_count_invalid');
  }
  if (isWorkspaceScoreProduct(request.scoreMode) &&
      (!Number.isInteger(request.initialB2B) || request.initialB2B < 0 || request.initialB2B > 0xffff)) {
    errors.push('initial_b2b_invalid');
  }
  return [...new Set(errors)];
}

/**
 * Projects the form into canonical Clearra CLI argv. The CLI command compiler
 * owns defaults, validation, objective selection, and AppRequest lowering;
 * this adapter only selects the user-visible command and explicit options.
 */
export function buildWorkspaceCommandArguments(request: SolverWorkspaceRequest): string[] {
  request = normalizeWorkspaceRequest(request);
  const openingPreset = workspaceUsesOpeningPcPreset(request);
  const productSubcommand = request.scoreMode === 'minimum-cover' && request.pinnedSolutionKeys.length
    ? 'pinned-minimals'
    : PC_SUBCOMMANDS[request.scoreMode];
  const tokens = [
    'clearra',
    'pc',
    ...(productSubcommand ? [productSubcommand] : []),
    '--lines',
    String(request.lines)
  ];
  const pieceWindow = scenarioPieceWindow(request);
  const parsedQueue = parseBrowserQueueInput(request.queue);
  if (!openingPreset) {
    tokens.push(
      '--board-mask',
      boardMaskHex(request.boardMask),
      '--height',
      String(request.lines),
      '--pieces',
      String(pieceWindow ?? 1)
    );
    if (request.holdEnabled) tokens.push('--hold', request.holdPiece ?? 'empty');
    else tokens.push('--no-hold');
  }
  if (request.queue) {
    tokens.push(
      parsedQueue?.kind === 'pattern' ? '--patterns' : '--queue',
      parsedQueue?.source ?? request.queue
    );
  }
  const score = isWorkspaceScoreProduct(request.scoreMode);
  const ordinary = request.scoreMode === 'off' || request.scoreMode === 'failed-queue';
  if (ordinary) tokens.push('--count', request.scoreMode === 'off' ? 'unique' : 'all');
  if (request.scoreMode !== 'tiling') {
    tokens.push('--rule', request.rule);
    if (score) {
      if (request.scoreMode !== 'score-finder') {
        tokens.push('--score-profile', request.scoreProfile, '--spin-profile', request.spinProfile);
      }
      tokens.push('--initial-b2b', String(request.initialB2B));
    }
    if (request.solutionProbabilities) tokens.push('--solution-probabilities');
    if (ordinary) tokens.push('--queue-knowledge', request.queueKnowledge);
    if (request.preserveB2B) tokens.push('--spin-profile', request.spinProfile, '--preserve-b2b');
  }
  tokens.push(...(score ? workerCommandArguments(request) : cpuCommandArguments(request)));
  if (request.maxPatterns !== undefined && request.maxPatterns !== 0) {
    tokens.push('--max-patterns', String(Math.max(1, Math.trunc(request.maxPatterns))));
  }
  if (productSubcommand === 'pinned-minimals') {
    tokens.push('--required-format', 'ctk3', '--required-document', request.pinnedSolutionDocument ?? '');
    if (request.pinnedSourceSetHash) tokens.push('--expected-source-set-hash', request.pinnedSourceSetHash);
  }
  if (request.scoreMode !== 'tiling') tokens.push(...acceleratorOptOuts(request));
  return tokens;
}

export function buildWorkspaceCommand(request: SolverWorkspaceRequest): string {
  return serializeCliCommandArguments(buildWorkspaceCommandArguments(request));
}

export function workspaceRequestForDesktop(
  request: SolverWorkspaceRequest,
  language: WorkspaceLanguage
): ClearraDesktopRequest {
  return cliCommandRequestForDesktop(buildWorkspaceCommandArguments(request), language);
}

/**
 * Owns the sole GUI lowering rule for the ordinary opening-PC preset.
 * Scenario-only score finder, an occupied field/hold, and disabled hold keep
 * their explicit scenario semantics even when another input is empty.
 */
export function workspaceUsesOpeningPcPreset(request: SolverWorkspaceRequest): boolean {
  return request.scoreMode !== 'score-finder' &&
    request.boardMask === 0n &&
    request.holdEnabled &&
    (request.holdPiece ?? 'empty') === 'empty';
}

const PC_SUBCOMMANDS: Record<ScoreMode, string | null> = {
  tiling: 'tiling',
  path: 'path',
  off: null,
  'minimum-cover': 'minimals',
  summary: 'score',
  'score-finder': 'score-finder',
  'score-minimals': 'score-minimals',
  'failed-queue': 'failed-queue'
};

function assertGuiScoreMode(scoreMode: string): asserts scoreMode is ScoreMode {
  if (!Object.hasOwn(PC_SUBCOMMANDS, scoreMode)) {
    throw new Error(`Unsupported GUI PC result mode: ${scoreMode}`);
  }
}
