import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import test from 'node:test';

import { serializeCliCommandArguments } from '../src/lib/workspace/cliCommandModel.ts';
import * as pc from '../src/lib/workspace/solverWorkspaceModel.ts';
import * as build from '../src/lib/workspace/buildV2Model.ts';
import * as probability from '../src/lib/workspace/buildProbabilityModel.ts';
import * as setup from '../src/lib/workspace/setupFinderModel.ts';
import * as score from '../src/lib/workspace/setupScoreModel.ts';
import * as forward from '../src/lib/workspace/forwardSearchModel.ts';
import * as spin from '../src/lib/workspace/spinStructureModel.ts';
import * as operation from '../src/lib/workspace/operationDocumentCommandModel.ts';

// Resolve the extensionless local imports that Vite handles in these two models.
const workspace = new URL('../src/lib/workspace/', import.meta.url).href;
const hook = registerHooks({
  resolve(name, context, next) {
    const local = context.parentURL?.startsWith(workspace) && /^\.\/[^.]+$/u.test(name);
    return next(local ? `${name}.ts` : name, context);
  }
});
const [utility, recovery] = await Promise.all([
  import('../src/lib/workspace/documentUtilityModel.ts'),
  import('../src/lib/workspace/recoveryBuildModel.ts')
]).finally(() => hook.deregister());

function commandPath(tokens) {
  const end = tokens.findIndex(token => token.startsWith('--'));
  return tokens.slice(0, end < 0 ? tokens.length : end).join(' ');
}

function workspaceCommands(includeOptions = false) {
  const commands = [];
  function check(path, request, web, desktop, ...options) {
    const { arguments: argv } = desktop(request, 'ko', ...options);
    assert.equal(argv[0], 'clearra', path);
    assert.equal(commandPath(argv.slice(1)), path);
    assert.equal(web(request, ...options), serializeCliCommandArguments(argv), path);
    assert.ok(!argv.includes('--score'), path);
    commands.push(argv);
    return argv;
  }

  // One horizontal I fills the gap in a single row. The CTK3 drawing contains
  // that I and six gray cells, so the pinned and unpinned inputs agree.
  const field = { ...pc.createDefaultWorkspaceRequest(), lines: 1, boardMask: 0x3f0n,
    queue: 'I', holdEnabled: false, workers: 1 };
  for (const [scoreMode, path] of [
    ['off', 'pc'], ['tiling', 'pc tiling'], ['path', 'pc path'], ['minimum-cover', 'pc minimals'],
    ['summary', 'pc score'], ['score-finder', 'pc score-finder'],
    ['score-minimals', 'pc score-minimals'], ['failed-queue', 'pc failed-queue']
  ]) {
    const argv = check(path, { ...field, scoreMode }, pc.buildWorkspaceCommand, pc.workspaceRequestForDesktop);
    if (scoreMode === 'off') assert.equal(argv[argv.indexOf('--count') + 1], 'unique');
  }
  check('pc pinned-minimals', { ...field, scoreMode: 'minimum-cover', pinnedSolutionKeys: ['I'],
    pinnedSolutionDocument: 'ctk3_w0kCEDDwAPTr' }, pc.buildWorkspaceCommand, pc.workspaceRequestForDesktop);

  const target = 'ctk3_w0kCEPVAACfh'; // One horizontal I on the bottom row of a 4-line field.
  for (const capability of build.BUILD_V2_CAPABILITIES) {
    const request = {
      ...build.createDefaultBuildV2Request(), capability, objective: build.buildV2DefaultObjective(capability),
      solutionDocument: target, holdEnabled: false, workers: 1,
      pinSolutionDocument: capability === 'build.pinned-minimals' ? target : ''
    };
    assert.deepEqual(build.buildV2ValidationCodes(request), [], capability);
    check(capability.replaceAll('.', ' '), request, build.buildV2Command, build.buildV2RequestForDesktop);
  }
  for (const resultMode of ['all-solutions', 'complete-replay-paths', 'minimum-solutions',
    'field-average-score', 'fixed-queue-maximum-score', 'highest-score-minimum-set', 'failed-queues']) {
    const request = { ...probability.createDefaultBuildProbabilityRequest(), resultMode,
      height: 4, targetMask: 15n, queue: 'I', holdEnabled: false, workers: 1 };
    const minimum = resultMode === 'minimum-solutions';
    const argv = check(minimum ? 'build cover' : 'build-probability', request,
      probability.buildProbabilityCommand, probability.buildProbabilityRequestForDesktop);
    assert.equal(argv[argv.indexOf(minimum ? '--objective' : '--result-mode') + 1],
      minimum ? 'min-cover' : resultMode);
  }

  const finder = { ...setup.createDefaultSetupFinderRequest(), remaining: 'SZ', searchMode: 'qb',
    qbQueue: 'IOTSZJLIO', maxSetupPieces: 1 };
  for (const candidatePriority of ['all', 'pc', 'build']) {
    check(candidatePriority === 'all' ? 'setup joint' : `setup ${candidatePriority}`,
      { ...finder, candidatePriority }, setup.buildSetupFinderCommand, setup.setupFinderRequestForDesktop, 1);
  }
  // The engine fixture selected_one_lock_detail_enumerates_complete_pc_suffixes
  // identifies a reachable Z with this board and exact placement row.
  const detail = { setupId: 'setup-000000c060-0000-00000000000000000000000000015d', conditionId: 'hold-empty' };
  check('setup-finder', finder, request => setup.buildSetupPathDetailCommand(request, detail, 1),
    setup.setupFinderRequestForDesktop, 1, detail);
  check('setup score', { ...score.createDefaultSetupScoreRequest(), document: target,
    clearHeight: 2, solutionSource: 'OOOI', holdEnabled: false, workers: 1 },
    score.buildSetupScoreCommand, score.setupScoreRequestForDesktop);
  for (const tool of ['damage', 'ren', 'spin-finder']) {
    check(tool, { ...forward.createDefaultForwardSearchRequest(tool), queue: 'T' },
      forward.buildForwardSearchCommand, forward.forwardSearchRequestForDesktop, 1);
  }
  // Keep the full-height build projection in the live desktop and browser matrix.
  const common = check('build-100', { ...forward.createDefaultForwardSearchRequest('build-100'),
    boardMask: 1n << 80n, queue: 'I' }, forward.buildForwardSearchCommand, forward.forwardSearchRequestForDesktop, 1);
  assert.ok(!common.includes('--height'));
  assert.ok(!common.includes('--initial-b2b'));
  assert.equal(BigInt(common[common.indexOf('--board-mask') + 1]), 1n << 80n);
  for (const mode of ['search', 'cover', 'guaranteed']) {
    check(`spin-structure ${mode}`, { ...spin.createDefaultSpinStructureRequest(), mode, workers: 1 },
      spin.buildSpinStructureCommand, spin.spinStructureRequestForDesktop);
  }
  check('recovery build', { ...recovery.createRecoveryBuildRequest(), middleMask: 15n,
    resultMask: 240n, firstSupply: 'I', secondSupply: 'I' },
    recovery.recoveryBuildCommand, recovery.recoveryBuildDesktopRequest, 1);

  for (const capability of ['sequence', 'sequence-dependencies']) {
    check(`utility ${capability}`, { capability, document: 'ctk3_w0kCAg8AVOI',
      ruleProfile: 'srs-plus', kickProfile: 'srs-plus', timeoutSeconds: 10 },
      operation.buildOperationDocumentCommand, operation.operationDocumentRequestForDesktop);
  }
  for (const tool of ['parity', 'render', 'to-gray', 'mirror']) {
    check(`utility ${tool}`, { tool, format: 'ctk3', document: target, artifactFormat: 'png', pageNumber: 1 },
      utility.buildDocumentUtilityCommand, utility.documentUtilityRequestForDesktop);
  }
  for (const transform of ['roundtrip', 'combine', 'split', 'get-page', 'page-shift',
    'clean-comments', 'preserve-comments', 'to-gray', 'mirror', 'text-to-fumen']) {
    check(`utility fumen ${transform}`, { tool: 'fumen', transform, documents: ['v115@vhAAgH'],
      pageNumber: 1, pageShift: 0, comments: ['I piece'] },
      utility.buildDocumentUtilityCommand, utility.documentUtilityRequestForDesktop);
  }
  if (includeOptions) optionCases(check, field, target, finder);
  return commands;
}

// Exercise each selectable enum and both states of each solver toggle. Keep
// numeric/text domains finite and pair dependent controls with an active mode.
// This is a command-contract matrix, not a performance workload.
function optionCases(check, field, target, finder) {
  const rules = ['srs-plus', 'srs', 'srs-x', 'jstris-180'];
  const extendedRules = [...rules, 'no-kick'];
  const spins = ['t-spins', 't-spins-plus', 'all-spin', 'all-spin-plus', 'all-mini', 'all-mini-plus'];
  const lineFilters = ['any', '0', '1', '2', '3', '4', '1+', '2+', '3+', '4+'];
  const profiles = ['tetrio', 'guideline', 'jstris-ultra'];
  const fumen = 'v115@bhzhPeAgH'; // Same four I cells as target.
  function has(tokens, key, expected = true) {
    const index = tokens.indexOf(key);
    assert.equal(index >= 0, expected !== false, tokens.join(' '));
    if (typeof expected !== 'boolean') assert.equal(tokens[index + 1], String(expected), tokens.join(' '));
  }

  // The compact and extended engines differ here. Run real 7/8/12/24-row
  // B2B-filtered complements as well as the one-row unfiltered cases below.
  const extendedInputs = readFileSync(new URL(
    '../../../tests/fixtures/contracts/extended_pc_surface_input.v1.tsv', import.meta.url
  ), 'utf8').split(/\r?\n/u).filter(row => row && !row.startsWith('#'));
  for (const row of extendedInputs) {
    const [, lines, mask, , queue] = row.split('\t');
    const req = { ...field, lines: Number(lines), boardMask: BigInt('0x' + mask),
      queue, scoreMode: 'failed-queue', preserveB2B: true, spinProfile: 't-spins' };
    assert.deepEqual(pc.workspaceValidationCodes(req, 'web'), []);
    const tokens = check('pc failed-queue', req, pc.buildWorkspaceCommand, pc.workspaceRequestForDesktop);
    has(tokens, '--preserve-b2b');
    has(tokens, '--queue-knowledge', 'oracle');
  }

  for (const [mode, route] of [
    ['off', 'pc'], ['tiling', 'pc tiling'], ['path', 'pc path'], ['minimum-cover', 'pc minimals'],
    ['summary', 'pc score'], ['score-finder', 'pc score-finder'],
    ['score-minimals', 'pc score-minimals'], ['failed-queue', 'pc failed-queue']
  ]) {
    for (const [i, spinProfile] of spins.entries()) {
      const scoreMode = pc.isWorkspaceScoreProduct(mode);
      const preserve = ['off', 'minimum-cover'].includes(mode);
      const queue = mode === 'score-finder' ? 'IT'
        : mode === 'failed-queue' && i >= rules.length ? (i % 2 ? '[OT]' : 'T')
        : i % 2 ? '[IT]' : 'I';
      // A score portfolio requires a solution even when T is drawn.
      const holdPiece = mode === 'score-minimals' && queue === '[IT]' ? 'I' : 'empty';
      const req = { ...field, queue, scoreMode: mode, holdEnabled: true, holdPiece,
        rule: rules[i % rules.length], spinProfile, preserveB2B: true, solutionProbabilities: true,
        initialB2B: 2, scoreProfile: profiles[i % profiles.length], useAllLogicalProcessors: true,
        queueKnowledge: ['off', 'failed-queue'].includes(mode) ? 'visible-7' : 'oracle' };
      assert.deepEqual(pc.workspaceValidationCodes(req, 'web'), []);
      const tokens = check(route, req, pc.buildWorkspaceCommand, pc.workspaceRequestForDesktop);
      has(tokens, '--hold', holdPiece);
      has(tokens, '--rule', mode === 'tiling' ? false : req.rule);
      has(tokens, '--use-all-cpu-threads');
      has(tokens, '--preserve-b2b', preserve);
      has(tokens, '--solution-probabilities', mode === 'off' || mode === 'minimum-cover');
      has(tokens, '--spin-profile', preserve || (scoreMode && mode !== 'score-finder') ? spinProfile : false);
      has(tokens, '--score-profile', scoreMode && mode !== 'score-finder' ? req.scoreProfile : false);
      has(tokens, '--initial-b2b', scoreMode ? (mode === 'score-finder' ? 1 : 2) : false);
      has(tokens, '--queue-knowledge', mode === 'off' ? 'visible-7' : mode === 'failed-queue' ? 'oracle' : false);
    }
  }
  // Player forwards a bounded set of completions for the visible queue.
  const player = { ...field, queue: '[IT]', holdEnabled: true, holdPiece: 'I', maxPatterns: 2 };
  assert.deepEqual(pc.workspaceValidationCodes(player, 'web'), []);
  const playerTokens = check('pc', player, pc.buildWorkspaceCommand, pc.workspaceRequestForDesktop);
  has(playerTokens, '--patterns', player.queue);
  has(playerTokens, '--max-patterns', player.maxPatterns);
  for (const mode of ['minimum-cover', 'score-minimals']) {
    const invalid = { ...field, scoreMode: mode, queueKnowledge: 'visible-7' };
    assert.deepEqual(pc.workspaceValidationCodes(invalid, 'web'), ['visible-seven-minimum-cover-unsupported']);
  }

  const minimum = { ...probability.createDefaultBuildProbabilityRequest(), height: 4,
    targetMask: 15n, queue: 'I', sourcePieces: 1, workers: 1, resultMode: 'minimum-solutions' };
  const buildOptions = req => {
    assert.deepEqual(probability.buildProbabilityValidationCodes(req), []);
    return check(req.resultMode !== 'minimum-solutions' ? 'build-probability' :
      req.pinnedSolutionKeys?.length ? 'build pinned-minimals' : 'build cover',
      req, probability.buildProbabilityCommand, probability.buildProbabilityRequestForDesktop);
  };
  has(buildOptions({ ...minimum, queue: '' }), '--patterns', 'P1');
  has(buildOptions({ ...minimum, pinnedSolutionKeys: ['I'], pinnedSolutionDocument: target,
    pinnedSourceSetHash: 'cts1:ea2c4fa12ddc1b01' }), '--expected-source-set-hash', 'cts1:ea2c4fa12ddc1b01');
  for (const aggregation of ['tiling', 'buildability', 'spin']) {
    for (const [i, spinProfile] of spins.entries()) {
      const req = { ...minimum, aggregation, resultMode: 'all-solutions', queue: '[IT]',
        spinProfile, rule: rules[i % rules.length], finesse: 'inputs',
        patternKnowledge: ['oracle', 'visible-7', 'both'][i % 3],
        preserveB2B: i % 2 === 0, solutionProbabilities: true, useAllLogicalProcessors: true };
      const tokens = buildOptions(req);
      const tiling = aggregation === 'tiling';
      has(tokens, '--aggregate', aggregation);
      has(tokens, '--spin-profile', !tiling && (aggregation === 'spin' || req.preserveB2B) ? spinProfile : false);
      has(tokens, '--preserve-b2b', !tiling && req.preserveB2B);
      has(tokens, '--pattern-knowledge', tiling ? false : req.patternKnowledge);
      has(tokens, '--finesse', tiling ? false : 'inputs');
      has(tokens, '--solution-probabilities', !tiling);
    }
  }
  for (const resultMode of ['field-average-score', 'fixed-queue-maximum-score', 'highest-score-minimum-set']) {
    for (const spinProfile of spins) for (const scoreProfile of profiles) {
      const tokens = buildOptions({ ...minimum, resultMode, spinProfile, scoreProfile, initialB2B: 3,
        aggregation: 'tiling', solutionProbabilities: true, preserveB2B: true, finesse: 'inputs' });
      has(tokens, '--spin-profile', spinProfile);
      has(tokens, '--score-profile', scoreProfile);
      has(tokens, '--initial-b2b', 3);
      has(tokens, '--aggregate', 'buildability');
      for (const key of ['--finesse', '--solution-probabilities', '--preserve-b2b']) has(tokens, key, false);
    }
  }
  has(buildOptions({ ...minimum, resultMode: 'failed-queues', failedPatternLimit: 1000 }), '--failed-count', 1000);
  has(buildOptions({ ...minimum, resultMode: 'complete-replay-paths', existingMask: 16n }), '--no-mirror', false);

  for (const capability of build.BUILD_V2_CAPABILITIES) {
    for (const objective of build.buildV2AllowedObjectives(capability)) {
      for (const [i, rule] of rules.entries()) {
        const format = i % 2 ? 'fumen' : 'ctk3';
        const doc = i % 2 ? fumen : target;
        const req = { ...build.createDefaultBuildV2Request(), capability, objective, rule,
          solutionFormat: format, solutionDocument: doc,
          pinSolutionFormat: format, pinSolutionDocument: doc, queue: i % 2 ? '[IT]' : 'I',
          queueKnowledge: i < 2 ? 'oracle' : 'visible-7', sourcePieceCount: 1,
          workers: 1, useAllLogicalProcessors: true, scoreProfile: profiles[i % profiles.length], initialB2B: 1 };
        assert.deepEqual(build.buildV2ValidationCodes(req), []);
        const tokens = check(capability.replaceAll('.', ' '), req, build.buildV2Command, build.buildV2RequestForDesktop);
        has(tokens, '--queue-knowledge', req.queueKnowledge);
        has(tokens, '--objective', objective);
        has(tokens, '--score-profile', build.buildV2ScoreCapable(capability) ? req.scoreProfile : false);
        has(tokens, '--pin-solution-document', capability === 'build.evaluate.minimals' ? doc : false);
        has(tokens, '--use-all-cpu-threads');
        if (capability === 'build.cover' && objective === 'min-cover' && req.queueKnowledge === 'oracle') {
          assert.deepEqual(tokens, buildOptions({ ...minimum, height: req.height, rule, queue: req.queue, useAllLogicalProcessors: true }));
        }
      }
    }
  }
  for (const holdPiece of 'IOTSZJL') {
    const req = { ...build.createDefaultBuildV2Request(), capability: 'build.cover', objective: 'min-cover',
      queue: 'I', holdPiece, workers: 1 };
    has(check('build cover', req, build.buildV2Command, build.buildV2RequestForDesktop), '--hold', holdPiece);
  }

  for (const candidatePriority of ['all', 'pc', 'build']) {
    for (const [i, rule] of extendedRules.entries()) {
      const req = { ...finder, candidatePriority, rule, searchMode: i ? 'oracle' : 'qb', qbQueue: '[OS]',
        lengthPreference: ['auto', 'shorter', 'longer'][i % 3], queueKnowledge: i % 2 ? 'visible-7' : 'oracle',
        remaining: 'IOT', allowPostCycleBorrow: true, nextCycleRemaining: 'IOTSZJL', useAllLogicalProcessors: true };
      assert.deepEqual(setup.setupFinderValidationCodes(req), []);
      const tokens = check(candidatePriority === 'all' ? 'setup joint' : 'setup ' + candidatePriority,
        req, setup.buildSetupFinderCommand, setup.setupFinderRequestForDesktop, 1);
      has(tokens, '--qb', i ? false : '[OS]');
      has(tokens, '--allow-post-cycle-borrow');
      has(tokens, '--next-cycle-remaining', req.nextCycleRemaining);
      has(tokens, '--setup-length', req.lengthPreference === 'auto' ? false : req.lengthPreference);
    }
  }
  for (const [i, rule] of extendedRules.entries()) {
    for (const setupSourceKind of ['queue', 'patterns']) for (const solutionSourceKind of ['queue', 'patterns']) {
      const req = { ...score.createDefaultSetupScoreRequest(), setupSourceKind, solutionSourceKind, rule,
        documentFormat: i % 2 ? 'ctk3' : 'fumen', document: i % 2 ? target : fumen, clearHeight: 2,
        setupSource: setupSourceKind === 'queue' ? 'I' : '[I]',
        solutionSource: solutionSourceKind === 'queue' ? 'OOOI' : 'OOO[I]',
        workers: 1, useAllLogicalProcessors: true, scoreProfile: profiles[i % profiles.length],
        initialB2B: 2, maxPatterns: 16 };
      assert.deepEqual(score.setupScoreValidationCodes(req), []);
      const tokens = check('setup score', req, score.buildSetupScoreCommand, score.setupScoreRequestForDesktop);
      has(tokens, '--setup-' + setupSourceKind, req.setupSource);
      has(tokens, '--solution-' + solutionSourceKind, req.solutionSource);
      has(tokens, '--workers', 1);
      has(tokens, '--use-all-cpu-threads');
    }
  }

  for (const tool of ['damage', 'ren', 'spin-finder']) {
    for (const representativePerQueue of [false, true]) {
      const req = { ...forward.createDefaultForwardSearchRequest(tool), queue: '[IT]!', representativePerQueue };
      assert.deepEqual(forward.forwardSearchValidationCodes(req), []);
      const tokens = check(tool, req, forward.buildForwardSearchCommand, forward.forwardSearchRequestForDesktop, 1);
      has(tokens, '--patterns', req.queue);
      has(tokens, '--representative-per-queue', representativePerQueue);
    }
    for (const [i, spinLines] of lineFilters.entries()) {
      const req = { ...forward.createDefaultForwardSearchRequest(tool), rule: rules[i % rules.length],
        holdEnabled: false, queue: tool === 'spin-finder' ? '[TI]' : 'T',
        spinProfile: spins[i % spins.length], preserveB2B: true, spinLines,
        initialB2B: 1, initialCombo: 2, minimumDamage: 1, damageAggregation: 'at-least',
        spinCategory: i % spins.length < 2 ? 'any' : i % 2 ? 't' : 'other', useAllLogicalProcessors: true };
      assert.deepEqual(forward.forwardSearchValidationCodes(req), []);
      const tokens = check(tool, req, forward.buildForwardSearchCommand, forward.forwardSearchRequestForDesktop, 1);
      has(tokens, '--rule', req.rule);
      has(tokens, '--spin-profile', tool === 'ren' ? false : req.spinProfile);
      has(tokens, '--preserve-b2b', tool !== 'ren');
      has(tokens, '--minimum-damage', tool === 'damage' ? req.minimumDamage : false);
      has(tokens, '--lines', tool === 'spin-finder' ? spinLines : false);
      has(tokens, '--spin-category', tool === 'spin-finder' ? req.spinCategory : false);
    }
  }

  for (const [i, spinProfile] of spins.entries()) {
    const request = { ...forward.createDefaultForwardSearchRequest('build-100'),
      queue: i % 2 ? 'TI' : '[IJ]!', spinProfile, rule: rules[i % rules.length],
      holdEnabled: i % 2 === 0, preserveB2B: i % 4 >= 2, useAllLogicalProcessors: i % 2 === 0 };
    assert.deepEqual(forward.forwardSearchValidationCodes(request), []);
    const tokens = check('build-100', request, forward.buildForwardSearchCommand, forward.forwardSearchRequestForDesktop, 1);
    has(tokens, i % 2 ? '--queue' : '--patterns', request.queue);
    has(tokens, '--spin-profile', spinProfile);
    has(tokens, '--hold', request.holdEnabled);
    has(tokens, '--no-hold', !request.holdEnabled);
    has(tokens, '--initial-b2b', false);
    has(tokens, '--initial-combo', false);
    has(tokens, '--representative-per-queue', false);
    has(tokens, '--preserve-b2b', request.preserveB2B);
    has(tokens, '--use-all-cpu-threads', request.useAllLogicalProcessors);
    has(tokens, '--height', false);
  }
  // Three O locks can clear three pairs in a two-column well. With B2B
  // preservation, a six-column opening instead allows a two-line PC.
  const well = Array.from({ length: 6 }, (_, row) => 255n << BigInt(row * 10))
    .reduce((mask, bits) => mask | bits);
  for (const [i, buildLines] of [...lineFilters, '6', '5+'].entries()) {
    const request = { ...forward.createDefaultForwardSearchRequest('build-100'),
      boardMask: buildLines === '2+' ? 0x3c0fn : well,
      queue: 'OOO', buildLines, preserveB2B: i % 2 === 1 };
    const tokens = check('build-100', request, forward.buildForwardSearchCommand, forward.forwardSearchRequestForDesktop, 1);
    has(tokens, '--lines', buildLines === 'any' ? false : buildLines);
    has(tokens, '--preserve-b2b', request.preserveB2B);
    has(tokens, '--spin-category', false);
  }

  for (const mode of ['search', 'cover', 'guaranteed']) {
    for (const [i, lines] of lineFilters.entries()) {
      // A one-row fill window keeps all 30 line/rotation combinations
      // bounded. The default cases above also exercise the taller window.
      const req = { ...spin.createDefaultSpinStructureRequest(), mode, lines, visibleHeight: 4, fillTop: 1,
        rule: extendedRules[i % extendedRules.length], spinProfile: spins[i % spins.length],
        inventory: 'TI', finalPiece: i % spins.length < 2 ? 'T' : 'I', dependencyReport: true,
        minimality: 'minimum-piece-count', workers: 1, useAllLogicalProcessors: true, maxPatterns: 16 };
      assert.deepEqual(spin.spinStructureValidationCodes(req), []);
      const tokens = check('spin-structure ' + mode, req, spin.buildSpinStructureCommand, spin.spinStructureRequestForDesktop);
      has(tokens, '--dependency-report', mode === 'guaranteed');
      has(tokens, '--final-piece', mode === 'guaranteed' ? req.finalPiece : false);
      has(tokens, '--max-patterns', mode === 'search' ? false : req.maxPatterns);
      has(tokens, '--workers', 1);
      has(tokens, '--use-all-cpu-threads');
    }
  }
  for (const [i, spinProfile] of spins.entries()) {
    const req = { ...recovery.createRecoveryBuildRequest(), middleMask: 15n, resultMask: 240n,
      firstSupply: 'I', secondSupply: 'I', spinProfile, rule: rules[i % rules.length], maxEarly: 1,
      holdEnabled: false, minimumSolutions: true, allowPieceExchange: true, preserveB2B: true,
      extraMiddles: i % 2 ? [{ id: 1, mask: 15n << 10n, supply: 'I' }] : [], useAllLogicalProcessors: true };
    assert.deepEqual(recovery.validateRecoveryBuildRequest(req), []);
    const tokens = check('recovery build', req, recovery.recoveryBuildCommand, recovery.recoveryBuildDesktopRequest, 1);
    has(tokens, '--minimum-solutions');
    has(tokens, '--stage-target', i % 2 === 1);
    assert.deepEqual(tokens, recovery.recoveryBuildArguments({ ...req, solutionProbabilities: true }, 1));
  }
  for (const capability of ['sequence', 'sequence-dependencies']) {
    for (const ruleProfile of extendedRules) for (const kickProfile of extendedRules) {
      check('utility ' + capability, { capability, document: 'ctk3_w0kCAg8AVOI', ruleProfile, kickProfile, timeoutSeconds: 900 },
        operation.buildOperationDocumentCommand, operation.operationDocumentRequestForDesktop);
    }
  }
  for (const tool of ['parity', 'render', 'to-gray', 'mirror']) {
    check('utility ' + tool, { tool, format: 'fumen', document: fumen, artifactFormat: 'gif', pageNumber: 1 },
      utility.buildDocumentUtilityCommand, utility.documentUtilityRequestForDesktop);
  }
  for (const transform of ['combine', 'page-shift', 'text-to-fumen']) {
    check('utility fumen ' + transform, { tool: 'fumen', transform, documents: transform === 'combine' ? [fumen, fumen] : [fumen],
      pageNumber: 1, pageShift: -1, comments: ['quoted | text', 'second line'] },
      utility.buildDocumentUtilityCommand, utility.documentUtilityRequestForDesktop);
  }
}

// The host parser and Chromium consume these exact Web/Desktop projections.
if (process.argv.includes('--emit-argv') || process.argv.includes('--emit-options')) {
  const commands = workspaceCommands(process.argv.includes('--emit-options'));
  console.log(JSON.stringify(commands.map(argv => [argv, serializeCliCommandArguments(argv)])));
} else {
  test('search field editors start at eight rows except for four-row PC', () => {
    assert.equal(pc.createDefaultWorkspaceRequest().lines, 4);
    assert.equal(build.createDefaultBuildV2Request().height, 8);
    assert.equal(probability.createDefaultBuildProbabilityRequest().height, 8);
    assert.equal(recovery.createRecoveryBuildRequest().height, 8);
    assert.equal(spin.createDefaultSpinStructureRequest().visibleHeight, 8);
    for (const tool of ['damage', 'spin-finder', 'build-100', 'ren']) {
      assert.equal(forward.forwardEditorHeight(forward.createDefaultForwardSearchRequest(tool)), 8, tool);
    }
  });
  test('GUI controls use canonical commands, active flags and equivalent host arguments', () => {
    for (const argv of workspaceCommands(true)) {
      assert.ok(!argv.some(arg => ['--score', '--paths', '--tiling-only', '--build-dependency-dag',
        '--no-build-dependency-dag', '--guarantee', '--guarantee-depth', 'sfinder'].includes(arg)), argv.join(' '));
    }
  });
  test('the command inventory covers all canonical GUI routes', () => {
    const paths = new Set(workspaceCommands().map(argv => commandPath(argv.slice(1))));
    assert.deepEqual(paths, new Set([
      'pc', 'pc tiling', 'pc path', 'pc minimals', 'pc pinned-minimals', 'pc score',
      'pc score-finder', 'pc score-minimals', 'pc failed-queue',
      'build-probability', 'build cover', 'build pinned-minimals', 'build evaluate cover',
      'build evaluate minimals', 'build evaluate score', 'build evaluate b2b-cover', 'build evaluate cover-percent',
      'setup joint', 'setup pc', 'setup build', 'setup-finder', 'setup score', 'recovery build',
      'damage', 'ren', 'spin-finder', 'build-100', 'spin-structure search', 'spin-structure cover',
      'spin-structure guaranteed', 'utility sequence', 'utility sequence-dependencies', 'utility parity',
      'utility render', 'utility to-gray', 'utility mirror', 'utility fumen roundtrip', 'utility fumen combine',
      'utility fumen split', 'utility fumen get-page', 'utility fumen page-shift', 'utility fumen clean-comments',
      'utility fumen preserve-comments', 'utility fumen to-gray', 'utility fumen mirror', 'utility fumen text-to-fumen'
    ]));
  });
  test('selected minimum solutions carry the same source identity and keys on both hosts', () => {
    // These fixture identifiers check transport only. A live solver must use the identities of its own output.
    const pinned = { ...pc.createDefaultWorkspaceRequest(), lines: 1, boardMask: 0x3f0n,
      queue: 'I', scoreMode: 'minimum-cover', pinnedSolutionKeys: ['I'],
      pinnedSolutionDocument: 'ctk3_w0kCEDDwAPTr', pinnedSourceSetHash: 'cts1:ea2c4fa12ddc1b01' };
    assert.deepEqual(pc.workspaceValidationCodes(pinned, 'web'), []);
    const pcArgs = pc.workspaceRequestForDesktop(pinned, 'ko').arguments;
    assert.equal(pc.buildWorkspaceCommand(pinned), serializeCliCommandArguments(pcArgs));
    assert.equal(pcArgs[pcArgs.indexOf('--expected-source-set-hash') + 1], pinned.pinnedSourceSetHash);

    const req = { ...recovery.createRecoveryBuildRequest(), middleMask: 15n,
      resultMask: 240n, firstSupply: 'I', secondSupply: 'I' };
    const selection = { sourceIdentity: '1'.repeat(64),
      keys: ['recovery-tiling.v1:0|m0:a', 'recovery-tiling.v1:1|r0:b'] };
    const argv = recovery.recoveryBuildDesktopRequest(req, 'ko', 1, selection).arguments;
    assert.equal(recovery.recoveryBuildCommand(req, 1, selection), serializeCliCommandArguments(argv));
    assert.ok(argv.includes('--minimum-solutions'));
    assert.equal(argv[argv.indexOf('--minimum-source') + 1], selection.sourceIdentity);
    assert.deepEqual(argv.flatMap((flag, i) => flag === '--required-solution' ? [argv[i + 1]] : []), selection.keys);
  });
}
