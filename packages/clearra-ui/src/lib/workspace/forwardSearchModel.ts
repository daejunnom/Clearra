import {
  boardMaskHex,
  trimBoardMask as trimForwardBoardMask,
  normalizeQueueInput,
  parseBrowserQueueInput,
  type RuleProfile,
  type SpinProfile
} from './solverWorkspaceModel.ts';
import type { ClearraDesktopCliCommandRequest } from '../host/clearraDesktopHost.ts';
import type { WorkspaceLanguage } from '../i18n/languageManifest.ts';
import { isValidForwardChain, MAX_FORWARD_CHAIN } from './forwardSearchLimits.ts';
import {
  cliCommandRequestForDesktop,
  serializeCliCommandArguments
} from './cliCommandModel.ts';

const MAX_DAMAGE = 0xffff_ffff;
export const MAX_FORWARD_QUEUE_PIECES = 0xffff_ffff;
export const MAX_REN_QUEUE_PIECES = MAX_FORWARD_QUEUE_PIECES;
export { MAX_FORWARD_CHAIN } from './forwardSearchLimits.ts';

export type ForwardTool = 'damage' | 'spin-finder' | 'ren';
export type ForwardGuarantee = 'off' | 'build' | 'damage' | 'spin';
export type ForwardGuaranteeDepth = 'within' | 'all';
export type ForwardDamageAggregation = 'maximum' | 'at-least';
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

export type ForwardSearchRequest = {
  tool: ForwardTool;
  height: number;
  boardMask: bigint;
  queue: string;
  holdEnabled: boolean;
  rule: RuleProfile;
  spinProfile: SpinProfile;
  damageAggregation: ForwardDamageAggregation;
  representativePerQueue: boolean;
  guarantee: ForwardGuarantee;
  guaranteeDepth: ForwardGuaranteeDepth;
  minimumDamage: number;
  initialCombo: number;
  initialB2B: number;
  preserveB2B: boolean;
  spinLines: ForwardSpinLines;
  spinCategory: ForwardSpinCategory;
  useAllLogicalProcessors: boolean;
};

export type ForwardSearchValidationCode =
  | 'forward_queue_invalid'
  | 'forward_queue_too_long'
  | 'forward_guarantee_invalid'
  | 'forward_guarantee_damage_invalid'
  | 'forward_height_invalid'
  | 'minimum_damage_invalid'
  | 'initial_combo_invalid'
  | 'initial_b2b_invalid';

export function createDefaultForwardSearchRequest(tool: ForwardTool): ForwardSearchRequest {
  return {
    tool,
    height: 8,
    boardMask: 0n,
    queue: '',
    holdEnabled: true,
    rule: 'srs-plus',
    spinProfile: tool === 'damage' ? 'all-mini-plus' : 't-spins',
    damageAggregation: 'maximum',
    representativePerQueue: true,
    guarantee: 'off',
    guaranteeDepth: 'within',
    minimumDamage: 0,
    initialCombo: 0,
    initialB2B: 0,
    preserveB2B: false,
    spinLines: 'any',
    spinCategory: 'any',
    useAllLogicalProcessors: false
  };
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
  return request.guarantee === 'off' && request.representativePerQueue &&
    multipleForwardQueues(request.queue);
}

export function withForwardGuarantee(
  request: ForwardSearchRequest,
  guarantee: ForwardGuarantee
): ForwardSearchRequest {
  return {
    ...request,
    guarantee,
    queue: guarantee === 'off' || request.queue.trim() ? request.queue : 'P7',
    minimumDamage: guarantee === 'damage' ? Math.max(1, request.minimumDamage) : request.minimumDamage
  };
}

export function forwardSearchValidationCodes(
  request: ForwardSearchRequest
): ForwardSearchValidationCode[] {
  const errors: ForwardSearchValidationCode[] = [];
  const queue = parseBrowserQueueInput(request.queue);
  if (!queue) {
    errors.push('forward_queue_invalid');
  } else if (queue.sequenceLength > MAX_FORWARD_QUEUE_PIECES) {
    errors.push('forward_queue_too_long');
  }
  if (request.guarantee !== 'off' && (request.tool === 'ren' ||
      (request.guarantee !== 'build' && request.guarantee !==
        (request.tool === 'damage' ? 'damage' : 'spin')))) {
    errors.push('forward_guarantee_invalid');
  }
  if (!Number.isInteger(request.height) || request.height < 1 || request.height > 24) {
    errors.push('forward_height_invalid');
  }
  if (request.tool !== 'ren' && !isValidForwardChain(request.initialCombo)) {
    errors.push('initial_combo_invalid');
  }
  if (request.tool !== 'ren' && !isValidForwardChain(request.initialB2B)) {
    errors.push('initial_b2b_invalid');
  }
  if (
    request.tool === 'damage' &&
    (request.guarantee === 'damage' ||
      (request.guarantee === 'off' && request.damageAggregation === 'at-least')) &&
    (!Number.isInteger(request.minimumDamage) ||
      request.minimumDamage < (request.guarantee === 'damage' ? 1 : 0) ||
      request.minimumDamage > MAX_DAMAGE)
  ) {
    errors.push(request.guarantee === 'damage' ? 'forward_guarantee_damage_invalid' : 'minimum_damage_invalid');
  }
  return errors;
}

export function buildForwardSearchCommandArguments(
  request: ForwardSearchRequest,
  automaticWorkerLimit?: number
): string[] {
  const queue = parseBrowserQueueInput(request.queue);
  const tokens = [
    'clearra',
    request.tool,
    '--board-mask',
    boardMaskHex(trimForwardBoardMask(request.boardMask, request.height)),
    '--height',
    String(request.height),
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
  if (request.guarantee !== 'off') {
    tokens.push('--guarantee', request.guarantee, '--guarantee-depth', request.guaranteeDepth);
  }
  if (request.tool === 'damage') {
    if (request.initialCombo > 0) tokens.push('--initial-combo', String(request.initialCombo));
    tokens.push('--initial-b2b', String(request.initialB2B));
    if (request.guarantee === 'damage' ||
        (request.guarantee === 'off' && request.damageAggregation === 'at-least')) {
      tokens.push('--minimum-damage', String(request.minimumDamage));
    }
  } else if (request.tool === 'spin-finder' && request.guarantee !== 'build') {
    tokens.push('--lines', request.spinLines);
    tokens.push('--spin-category', request.spinCategory);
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
  return parseBrowserQueueInput(request.queue)?.sequenceLength ?? null;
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
