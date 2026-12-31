import {
  boardMaskHex,
  DEFAULT_FIELD_HEIGHT,
  trimBoardMask as trimForwardBoardMask,
  normalizeQueueInput,
  occupiedCellCount,
  parseBrowserQueueInput,
  type RuleProfile,
  type SpinProfile
} from './solverWorkspaceModel.ts';
import type { ClearraDesktopCliCommandRequest } from '../host/clearraDesktopHost.ts';
import type { WorkspaceLanguage } from '../i18n/languageManifest.ts';
import { forwardFieldRows, isValidForwardChain, MAX_FORWARD_HEIGHT } from './forwardSearchLimits.ts';
import {
  cliCommandRequestForDesktop,
  serializeCliCommandArguments
} from './cliCommandModel.ts';

const MAX_DAMAGE = 0xffff_ffff;
export const MAX_FORWARD_QUEUE_PIECES = 0xffff_ffff;
export const MAX_REN_QUEUE_PIECES = MAX_FORWARD_QUEUE_PIECES;
export { MAX_FORWARD_CHAIN, MAX_FORWARD_HEIGHT } from './forwardSearchLimits.ts';

export type ForwardTool = 'damage' | 'spin-finder' | 'build-100' | 'ren';

export const forwardToolLabel = {
  damage: 'maximumDamage',
  'spin-finder': 'spinFinder',
  'build-100': 'forwardBuildAll',
  ren: 'maximumRen'
} as const satisfies Record<ForwardTool, string>;

export type ForwardDamageAggregation = 'maximum' | 'at-least';
export type ForwardLineFilter = 'any' | `${number}` | `${number}+`;
export type ForwardSpinLines =
  | 'any'
  | '0'
  | '1'
  | '2'
  | '3'
  | '4'
  | '1+'
  | '2+'
  | '3+'
  | '4+';
export type ForwardSpinCategory = 'any' | 't' | 'other';

export type ForwardSearchRequest = (
  | { tool: 'build-100'; editorRows: number }
  | { tool: Exclude<ForwardTool, 'build-100'>; height: number }
) & {
  boardMask: bigint;
  queue: string;
  holdEnabled: boolean;
  rule: RuleProfile;
  spinProfile: SpinProfile;
  damageAggregation: ForwardDamageAggregation;
  representativePerQueue: boolean;
  minimumDamage: number;
  initialCombo: number;
  initialB2B: number;
  preserveB2B: boolean;
  buildLines: ForwardLineFilter;
  spinLines: ForwardSpinLines;
  spinCategory: ForwardSpinCategory;
  useAllLogicalProcessors: boolean;
};

export type ForwardSearchValidationCode =
  | 'forward_queue_invalid'
  | 'forward_queue_too_long'
  | 'forward_height_invalid'
  | 'minimum_damage_invalid'
  | 'initial_combo_invalid'
  | 'initial_b2b_invalid';

export function createDefaultForwardSearchRequest(tool: ForwardTool): ForwardSearchRequest {
  return {
    ...(tool === 'build-100'
      ? { tool, editorRows: DEFAULT_FIELD_HEIGHT }
      : { tool, height: DEFAULT_FIELD_HEIGHT }),
    boardMask: 0n,
    queue: '',
    holdEnabled: true,
    rule: 'srs-plus',
    spinProfile: tool === 'damage' || tool === 'build-100' ? 'all-mini-plus' : 't-spins',
    damageAggregation: 'maximum',
    representativePerQueue: true,
    minimumDamage: 0,
    initialCombo: 0,
    initialB2B: 0,
    preserveB2B: false,
    buildLines: 'any',
    spinLines: 'any',
    spinCategory: 'any',
    useAllLogicalProcessors: false
  };
}

// The build editor may grow to show a selected field. Its size never limits search.
export function forwardEditorHeight(request: ForwardSearchRequest): number {
  return request.tool === 'build-100'
    ? Math.max(request.editorRows, forwardFieldRows(request.boardMask))
    : request.height;
}

// The build counts lines over all locks. Keep the spin menu's usual choices,
// extend it to the available cell budget, and retain a selection across edits.
export function buildLineOptionLimit(mask: bigint, pieces: number | null, selected: ForwardLineFilter): number {
  const cells = occupiedCellCount(trimForwardBoardMask(mask, MAX_FORWARD_HEIGHT)) + 4 * (pieces ?? 0);
  const current = selected === 'any' ? 0 : parseInt(selected, 10);
  return Math.min(255, Math.max(4, current, Math.floor(cells / 10)));
}

export function normalizeForwardQueue(value: string): string {
  return normalizeQueueInput(value);
}

export function multipleForwardQueues(source: string): boolean {
  if (/[P*;]/i.test(source)) return true;
  for (const [, complement, choices] of source.toUpperCase().matchAll(/\[(\^?)([IOTSZJL]*)\]/g)) {
    const size = new Set(choices).size;
    if ((complement ? 7 - size : size) > 1) return true;
  }
  return false;
}

export function useForwardRepresentative(request: ForwardSearchRequest): boolean {
  return request.tool !== 'build-100' && request.representativePerQueue &&
    multipleForwardQueues(request.queue);
}

export function forwardSearchValidationCodes(
  request: ForwardSearchRequest,
  sourcePieces = forwardSourcePieceCount(request)
): ForwardSearchValidationCode[] {
  const errors: ForwardSearchValidationCode[] = [];
  if (sourcePieces === null) {
    errors.push('forward_queue_invalid');
  } else if (sourcePieces > MAX_FORWARD_QUEUE_PIECES) {
    errors.push('forward_queue_too_long');
  }
  if (request.tool !== 'build-100' &&
      (!Number.isInteger(request.height) || request.height < 1 || request.height > MAX_FORWARD_HEIGHT)) {
    errors.push('forward_height_invalid');
  }
  if (request.tool === 'damage' && !isValidForwardChain(request.initialCombo)) {
    errors.push('initial_combo_invalid');
  }
  if (request.tool === 'damage' && !isValidForwardChain(request.initialB2B)) {
    errors.push('initial_b2b_invalid');
  }
  if (
    request.tool === 'damage' &&
    request.damageAggregation === 'at-least' &&
    (!Number.isInteger(request.minimumDamage) ||
      request.minimumDamage < 0 ||
      request.minimumDamage > MAX_DAMAGE)
  ) {
    errors.push('minimum_damage_invalid');
  }
  return errors;
}

function parseForwardSource(request: ForwardSearchRequest) {
  return parseBrowserQueueInput(request.queue, request.tool === 'build-100' ? 'fixed-multiset' : 'any');
}

export function buildForwardSearchCommandArguments(
  request: ForwardSearchRequest,
  automaticWorkerLimit?: number
): string[] {
  const queue = parseForwardSource(request);
  if (request.tool === 'build-100' && !queue) throw new Error('forward_queue_invalid');
  const tokens = [
    'clearra',
    request.tool,
    '--board-mask',
    boardMaskHex(trimForwardBoardMask(
      request.boardMask, request.tool === 'build-100' ? MAX_FORWARD_HEIGHT : request.height
    )),
    ...(request.tool === 'build-100' ? [] : ['--height', String(request.height)]),
    queue?.kind === 'pattern' ? '--patterns' : '--queue',
    queue?.source ?? normalizeForwardQueue(request.queue),
    request.holdEnabled ? '--hold' : '--no-hold',
    '--rule',
    request.rule
  ];
  if (request.tool !== 'ren') tokens.push('--spin-profile', request.spinProfile);
  if (request.tool !== 'ren' && request.preserveB2B) tokens.push('--preserve-b2b');
  if (queue?.kind === 'pattern' && useForwardRepresentative(request)) {
    tokens.push('--representative-per-queue');
  }
  if (request.tool === 'damage') {
    if (request.initialCombo > 0) tokens.push('--initial-combo', String(request.initialCombo));
    tokens.push('--initial-b2b', String(request.initialB2B));
    if (request.damageAggregation === 'at-least') {
      tokens.push('--minimum-damage', String(request.minimumDamage));
    }
  } else if (request.tool === 'spin-finder') {
    tokens.push('--lines', request.spinLines);
    tokens.push('--spin-category', request.spinCategory);
  } else if (request.tool === 'build-100' && request.buildLines !== 'any') {
    tokens.push('--lines', request.buildLines);
  }
  if (automaticWorkerLimit !== undefined) {
    tokens.push('--auto-workers', String(Math.max(1, Math.trunc(automaticWorkerLimit))));
    if (request.useAllLogicalProcessors) tokens.push('--use-all-cpu-threads');
  }
  return tokens;
}

export function buildForwardSearchCommand(
  request: ForwardSearchRequest,
  automaticWorkerLimit?: number
): string {
  return serializeCliCommandArguments(
    buildForwardSearchCommandArguments(request, automaticWorkerLimit)
  );
}

export function forwardSearchRequestForDesktop(
  request: ForwardSearchRequest,
  language: WorkspaceLanguage,
  workers: number
): ClearraDesktopCliCommandRequest {
  return cliCommandRequestForDesktop(
    buildForwardSearchCommandArguments(request, workers),
    language
  );
}

export function forwardSourcePieceCount(request: ForwardSearchRequest): number | null {
  return parseForwardSource(request)?.sequenceLength ?? null;
}

export { trimForwardBoardMask };

export function spinCategoryOptions(spinProfile: SpinProfile): ForwardSpinCategory[] {
  if (
    spinProfile === 'all-spin' ||
    spinProfile === 'all-spin-plus' ||
    spinProfile === 'all-mini' ||
    spinProfile === 'all-mini-plus'
  ) {
    return ['any', 't', 'other'];
  }
  return ['any'];
}
