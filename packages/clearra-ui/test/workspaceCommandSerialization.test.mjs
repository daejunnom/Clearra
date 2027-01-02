import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { preparePlayerPcFinder } from '../src/lib/workspace/player/playerFinderModel.ts';

import {
  buildWorkspaceCommand,
  buildWorkspaceCommandArguments,
  createDefaultWorkspaceRequest,
  normalizeWorkspaceInitialField,
  normalizeWorkspaceRequest,
  updateWorkspaceDraft,
  scenarioPieceWindow,
  pcRequiredDraws,
  boardStrokeMask,
  clearCompletedRows,
  trimBoardMask,
  workspaceValidationCodes,
  workspaceRequestForDesktop
} from '../src/lib/workspace/solverWorkspaceModel.ts';
import {
  cliCommandRequestForDesktop,
  serializeCliCommandArguments
} from '../src/lib/workspace/cliCommandModel.ts';
import {
  buildProbabilityCommandArguments,
  buildProbabilityRequestForDesktop,
  createDefaultBuildProbabilityRequest
} from '../src/lib/workspace/buildProbabilityModel.ts';
import { validateBoundaryRecoveryPayload } from '../src/lib/workspace/boundaryRecoveryPayloadValidation.ts';
import {
  buildSetupFinderCommandArguments,
  createDefaultSetupFinderRequest,
  setupFinderRequestForDesktop
} from '../src/lib/workspace/setupFinderModel.ts';

const canonicalGuiPcFullSolutionArguments = readFileSync(
  new URL('../../../tests/fixtures/contracts/gui_pc_full_solution_argv.tsv', import.meta.url),
  'utf8'
).trimEnd().split('\t');

test('PC command projection keeps long supplies, locks and workers across Hold and result modes', () => {
  const fields = [
    { lines: 2, boardMask: 0n, locks: 5 },
    { lines: 6, boardMask: 0xc03n, locks: 14 },
    { lines: 6, boardMask: 0n, locks: 15 },
    { lines: 8, boardMask: 0x3fcffn, locks: 16 },
    { lines: 8, boardMask: 0n, locks: 20 },
    { lines: 24, boardMask: 0n, locks: 60 }
  ];
  for (const field of fields) {
    for (const holdEnabled of [false, true]) {
      for (const workers of [1, 8]) {
        for (const rule of ['srs', 'srs-plus']) {
          for (const scoreMode of ['off', 'tiling']) {
            const request = { ...createDefaultWorkspaceRequest(), ...field,
              queue: 'O'.repeat(field.locks + Number(holdEnabled)),
              holdEnabled, workers, rule, scoreMode };
            const context = `${field.lines}L/${field.locks}/${holdEnabled}/${workers}/${rule}/${scoreMode}`;
            assert.equal(scenarioPieceWindow(request), field.locks, context);
            assert.deepEqual(workspaceValidationCodes(request, 'web'), [], context);
            assert.deepEqual(workspaceValidationCodes(request, 'desktop'), [], context);
            const args = buildWorkspaceCommandArguments(request);
            assert.equal(args[args.indexOf('--queue') + 1], request.queue, context);
            assert.equal(args[args.indexOf('--lines') + 1], String(field.lines), context);
            assert.equal(args[args.indexOf('--workers') + 1], String(workers), context);
            if (!holdEnabled || field.boardMask !== 0n) {
              assert.equal(args[args.indexOf('--pieces') + 1], String(field.locks), context);
              assert.equal(args[args.indexOf('--height') + 1], String(field.lines), context);
            }
            if (scoreMode === 'tiling') {
              assert.deepEqual(args.slice(0, 3), ['clearra', 'pc', 'tiling'], context);
              assert.equal(args.includes('--rule'), false, 'geometry-only mode has no movement rule');
            } else {
              assert.equal(args[args.indexOf('--rule') + 1], rule, context);
            }
            assert.deepEqual(workspaceRequestForDesktop(request, 'ko').arguments, args, context);
          }
        }
      }
    }
  }

  const queue = Array.from({ length: 12 }, (_, index) => index % 2 ? 'IIOOO' : 'OOOOO').join(';');
  assert.ok(queue.length > 64);
  for (const scoreMode of ['off', 'tiling']) {
    const request = { ...createDefaultWorkspaceRequest(), lines: 2, queue, scoreMode };
    assert.deepEqual(workspaceValidationCodes(request, 'web'), []);
    const args = buildWorkspaceCommandArguments(request);
    assert.equal(args[args.indexOf('--patterns') + 1], queue);
  }
});

test('GUI and Desktop canonical argv retain the shared bounded 7..24L surface inputs', () => {
  const rows = readFileSync(new URL('../../../tests/fixtures/contracts/extended_pc_surface_input.v1.tsv', import.meta.url), 'utf8')
    .split(/\r?\n/u).filter(line => line && !line.startsWith('#'));
  for (const row of rows) {
    const [id, height, hex, pieces, queue] = row.split('\t');
    for (const scoreMode of ['off', 'tiling', 'minimum-cover', 'failed-queue',
      'summary', 'score-finder', 'score-minimals', 'path']) {
      for (const workers of [1, 11]) {
        const request = { ...createDefaultWorkspaceRequest(), lines: Number(height),
          boardMask: BigInt(`0x${hex}`), queue, holdEnabled: false, workers, scoreMode };
        assert.deepEqual(workspaceValidationCodes(request, 'web'), [], `${id}/${scoreMode}/${workers}`);
        assert.deepEqual(workspaceValidationCodes(request, 'desktop'), [], `${id}/${scoreMode}/${workers}`);
        const args = buildWorkspaceCommandArguments(request);
        assert.equal(args[args.indexOf('--height') + 1], height, id);
        assert.equal(args[args.indexOf('--pieces') + 1], pieces, id);
        assert.equal(BigInt(args[args.indexOf('--board-mask') + 1]), BigInt(`0x${hex}`), id);
        assert.equal(args[args.indexOf('--queue') + 1], queue, 'the GUI keeps its explicit fixed scenario');
        assert.equal(args[args.indexOf('--workers') + 1], String(workers), 'no hidden worker reduction');
        assert.deepEqual(workspaceRequestForDesktop(request, 'ko').arguments, args, id);
      }
    }
  }
});

test('connected extended workspace terminals keep cell 239, area and explicit worker policy', () => {
  const full = (1n << 240n) - 1n;
  let holes = 0n;
  for (let column = 0; column < 6; column += 1) {
    for (let row = column * 4; row < column * 4 + 4; row += 1) {
      holes |= 1n << BigInt(row * 10 + column);
    }
  }
  const boardMask = full ^ holes;
  const request = {
    ...createDefaultWorkspaceRequest(), lines: 24, boardMask,
    queue: 'IIIIII', holdEnabled: false, scoreMode: 'tiling', workers: 1
  };
  assert.equal(trimBoardMask(boardMask, 24), boardMask);
  assert.equal(clearCompletedRows(boardMask, 24).boardMask, boardMask);
  assert.equal(scenarioPieceWindow(request), 6);
  assert.deepEqual(workspaceValidationCodes(request, 'web'), []);
  assert.deepEqual(workspaceValidationCodes(request, 'desktop'), []);
  const args = buildWorkspaceCommandArguments(request);
  assert.deepEqual(args.slice(0, 3), ['clearra', 'pc', 'tiling']);
  assert.equal(args[args.indexOf('--height') + 1], '24');
  assert.equal(args[args.indexOf('--pieces') + 1], '6');
  assert.equal(BigInt(args[args.indexOf('--board-mask') + 1]), boardMask);
  assert.deepEqual(workspaceRequestForDesktop(request, 'ko').arguments, args);
  assert.deepEqual(workspaceValidationCodes({ ...request, scoreMode: 'off' }, 'web'), []);
  const minimum = { ...request, scoreMode: 'minimum-cover' };
  assert.deepEqual(workspaceValidationCodes(minimum, 'web'), []);
  const minimumArgs = buildWorkspaceCommandArguments(minimum);
  assert.deepEqual(minimumArgs.slice(0, 3), ['clearra', 'pc', 'minimals']);
  assert.equal(BigInt(minimumArgs[minimumArgs.indexOf('--board-mask') + 1]), boardMask);
  assert.deepEqual(workspaceRequestForDesktop(minimum, 'ko').arguments, minimumArgs);
  assert.deepEqual(workspaceValidationCodes({ ...request, workers: 11 }, 'desktop'), []);
  assert.deepEqual(workspaceValidationCodes({ ...request, workers: 11 }, 'web'), []);
  assert.equal(buildWorkspaceCommandArguments({ ...request, workers: 11 })[
    args.indexOf('--workers') + 1], '11', 'validation must not silently reduce requested workers');
  assert.equal(clearCompletedRows(full, 24).clearedRows, 24);
});

test('extended mandatory selection passes a full document through the common PC pinned command', () => {
  const rows = readFileSync(new URL('../../../tests/fixtures/contracts/extended_pc_surface_input.v1.tsv', import.meta.url), 'utf8')
    .split(/\r?\n/u).filter(line => line && !line.startsWith('#'));
  for (const row of rows) {
    const [id, height, hex, , queue] = row.split('\t');
    const request = { ...createDefaultWorkspaceRequest(), lines: Number(height),
      boardMask: BigInt(`0x${hex}`), queue, holdEnabled: false, workers: 11,
      scoreMode: 'minimum-cover', pinnedSolutionKeys: ['ctk2|selected-source-key'],
      pinnedSolutionDocument: 'ctk3_selected', pinnedSourceSetHash: 'cts1:0123456789abcdef' };
    assert.deepEqual(workspaceValidationCodes(request, 'web'), [], id);
    const args = buildWorkspaceCommandArguments(request);
    assert.deepEqual(args.slice(0, 3), ['clearra', 'pc', 'pinned-minimals']);
    assert.equal(args[args.indexOf('--required-document') + 1], request.pinnedSolutionDocument);
    assert.equal(args[args.indexOf('--expected-source-set-hash') + 1], request.pinnedSourceSetHash);
    assert.equal(args.includes('--pin-key'), false, 'UI must send the drawing, not trust a candidate identifier');
    assert.deepEqual(workspaceRequestForDesktop(request, 'ko').arguments, args);
  }
});

test('extended workspace guards result and option capabilities separately from the 24L field range', () => {
  const base = { ...createDefaultWorkspaceRequest(), lines: 24, workers: 1 };
  const replay = { ...base, queue: 'IIIIII', scoreMode: 'path' };
  assert.ok(!workspaceValidationCodes(replay, 'desktop').some(code => code.startsWith('pc_extended_')));
  assert.ok(!workspaceValidationCodes(replay, 'web').some(code => code.startsWith('pc_extended_')));
  assert.deepEqual(buildWorkspaceCommandArguments(replay).slice(0, 3), ['clearra', 'pc', 'path']);
  assert.ok(!workspaceValidationCodes({ ...base, queue: 'I', scoreMode: 'failed-queue' }, 'web')
    .some(code => code.startsWith('pc_extended_')));
  for (const scoreMode of ['summary', 'score-finder', 'score-minimals']) {
    const request = { ...base, queue: 'IIIIII', scoreMode };
    assert.ok(!workspaceValidationCodes(request, 'web').some(code => code.startsWith('pc_extended_')), scoreMode);
    const args = buildWorkspaceCommandArguments(request);
    assert.deepEqual(args.slice(0, 3), ['clearra', 'pc', scoreMode === 'summary' ? 'score' : scoreMode]);
    assert.equal(args[args.indexOf('--lines') + 1], '24');
    assert.deepEqual(workspaceRequestForDesktop(request, 'ko').arguments, args);
    assert.deepEqual(workspaceValidationCodes({ ...request, workers: 11 }, 'web')
      .filter(code => code.startsWith('pc_extended_')), []);
    const parallelArgs = buildWorkspaceCommandArguments({ ...request, workers: 11 });
    assert.equal(parallelArgs[parallelArgs.indexOf('--workers') + 1], '11', 'do not silently reduce workers');
  }
  const visible = { ...base, queue: 'I'.repeat(60), queueKnowledge: 'visible-7', workers: 11 };
  assert.deepEqual(workspaceValidationCodes(visible, 'web'), []);
  assert.deepEqual(workspaceValidationCodes(visible, 'desktop'), []);
  const visibleArgs = buildWorkspaceCommandArguments(visible);
  assert.equal(visibleArgs[visibleArgs.indexOf('--queue-knowledge') + 1], 'visible-7');
  assert.equal(visibleArgs[visibleArgs.indexOf('--workers') + 1], '11');
  const failed = { ...visible, scoreMode: 'failed-queue' };
  assert.deepEqual(workspaceValidationCodes(failed, 'web'), []);
  const failedArgs = buildWorkspaceCommandArguments(failed);
  assert.equal(failedArgs[failedArgs.indexOf('--queue-knowledge') + 1], 'oracle');
  assert.deepEqual(workspaceRequestForDesktop(failed, 'ko').arguments, failedArgs);
  for (const scoreMode of ['minimum-cover', 'score-minimals']) {
    assert.ok(workspaceValidationCodes({ ...visible, scoreMode }, 'web')
      .includes('visible-seven-minimum-cover-unsupported'), 'typed minimum policies remain oracle-only');
    const draft = updateWorkspaceDraft(visible, { scoreMode });
    const corrected = normalizeWorkspaceRequest(draft);
    assert.equal(corrected.queueKnowledge, 'oracle');
    assert.ok(!buildWorkspaceCommandArguments(corrected).includes('visible-7'));
    assert.deepEqual(workspaceRequestForDesktop(corrected, 'ko').arguments, buildWorkspaceCommandArguments(corrected));
    const restored = normalizeWorkspaceRequest(updateWorkspaceDraft(draft, { scoreMode: 'off' }));
    assert.equal(restored.queueKnowledge, 'visible-7');
    assert.deepEqual(buildWorkspaceCommandArguments(restored), visibleArgs);
    assert.ok(!workspaceValidationCodes(corrected, 'web')
      .includes('visible-seven-minimum-cover-unsupported'));
    assert.ok(!workspaceValidationCodes(corrected, 'desktop')
      .includes('visible-seven-minimum-cover-unsupported'));
  }
  assert.deepEqual(buildWorkspaceCommandArguments({ ...base, tablebaseEnabled: true }),
    buildWorkspaceCommandArguments(base), 'obsolete persisted settings cannot change a PC request');
  const retiredPrepass = { ...base, precomputeBuildDependencies: true };
  assert.deepEqual(workspaceValidationCodes(retiredPrepass, 'web'), workspaceValidationCodes(base, 'web'));
  assert.deepEqual(buildWorkspaceCommandArguments(retiredPrepass), buildWorkspaceCommandArguments(base),
    'the removed beta prepass must not survive as a hidden extended-PC option');
  for (const backend of ['auto', 'gpu', 'hybrid']) {
    const request = { ...base, backend };
    for (const surface of ['web', 'desktop']) {
      assert.ok(!workspaceValidationCodes(request, surface)
        .includes('pc_extended_options_unavailable'),
      'the GUI execution boundary normalizes stale backend drafts to CPU');
    }
    const args = buildWorkspaceCommandArguments(request);
    assert.equal(args[args.indexOf('--backend') + 1], 'cpu');
    assert.equal(args.includes('--gpu-warmup'), false);
    assert.deepEqual(workspaceRequestForDesktop(request, 'ko').arguments, args);
  }
  for (const lines of [0, 25, 1.5]) {
    assert.ok(workspaceValidationCodes({ ...base, lines }, 'web').includes('target_lines_invalid'));
  }
  for (const lines of [1, 3, 5, 6]) {
    assert.ok(!workspaceValidationCodes({ ...base, lines, workers: 11, scoreMode: 'minimum-cover' }, 'web')
      .some(code => code.startsWith('pc_extended_')), 'compact product semantics stay unchanged');
  }
});

test('24L PC score products preserve the chosen CPU worker policy on both surfaces', () => {
  const fixture = readFileSync(
    new URL('../../../tests/fixtures/contracts/extended_pc_surface_input.v1.tsv', import.meta.url), 'utf8'
  ).split(/\r?\n/u).find(line => line.startsWith('forced-24L\t')).split('\t');
  const [, height, hex, , queue] = fixture;
  for (const scoreMode of ['summary', 'score-finder', 'score-minimals']) {
    for (const useAllLogicalProcessors of [false, true]) {
      const request = { ...createDefaultWorkspaceRequest(), lines: Number(height),
        boardMask: BigInt(`0x${hex}`), queue, holdEnabled: false, scoreMode,
        workers: useAllLogicalProcessors ? 12 : 11, useAllLogicalProcessors,
        solutionProbabilities: true };
      assert.deepEqual(workspaceValidationCodes(request, 'web'), [], scoreMode);
      assert.deepEqual(workspaceValidationCodes(request, 'desktop'), [], scoreMode);
      const args = buildWorkspaceCommandArguments(request);
      assert.equal(args[args.indexOf('--workers') + 1], String(request.workers), scoreMode);
      assert.equal(args.includes('--use-all-cpu-threads'), useAllLogicalProcessors, scoreMode);
      assert.equal(args.includes('--solution-probabilities'), false, scoreMode);
      assert.deepEqual(workspaceRequestForDesktop(request, 'ko').arguments, args, scoreMode);
    }
  }
});

test('extended GUI requests preserve B2B only for supported Web and Desktop products', () => {
  const rows = readFileSync(new URL('../../../tests/fixtures/contracts/extended_pc_surface_input.v1.tsv', import.meta.url), 'utf8')
    .split(/\r?\n/u).filter(line => line && !line.startsWith('#'));
  for (const row of rows) {
    const [id, height, hex, , queue] = row.split('\t');
    for (const scoreMode of ['off', 'minimum-cover', 'failed-queue']) {
      const request = { ...createDefaultWorkspaceRequest(), lines: Number(height), boardMask: BigInt(`0x${hex}`),
        queue, holdEnabled: false, workers: 1, scoreMode, preserveB2B: true, spinProfile: 'all-spin' };
      assert.deepEqual(workspaceValidationCodes(request, 'web'), [], id);
      assert.deepEqual(workspaceValidationCodes(request, 'desktop'), [], id);
      const args = buildWorkspaceCommandArguments(request);
      assert.ok(args.includes('--preserve-b2b'), id);
      assert.ok(args.includes('--spin-profile'), id);
      assert.equal(args[args.indexOf('--spin-profile') + 1], 'all-spin', id);
      assert.equal(BigInt(args[args.indexOf('--board-mask') + 1]), BigInt(`0x${hex}`), id);
      assert.equal(args[args.indexOf('--lines') + 1], height, id);
      assert.deepEqual(workspaceRequestForDesktop(request, 'ko').arguments, args, id);
    }
  }
});

test('weighted recovery payload keeps unresolved supply distinct from proven no-path supply', () => {
  const payload = {
    contract: 'boundary-recovery.v1', result_kind: 'boundary-recovery',
    content: { payload_kind: 'boundary-recovery', payload: {
      status: 'population-incomplete', knowledge_basis: 'full-pattern-universe',
      placement_role_scope: 'bag-piece-exact-lock-time', max_early_placements: 0,
      borrow_role_index: 0, borrow_placement_mask: '0x0',
      normal_states: 0, recovery_states: 0, stage_one_checkpoint_step: null,
      checkpoint_is_pc: null, borrowed_stage_two_count: 0, steps: [],
      population: {
        materialized_pattern_count: 2, total_possible_pattern_count: '2',
        evaluated_pattern_count: 1, state_count: 10, complete: false,
        normal_count: 0, pc_preserving_recovery_count: 0, non_pc_recovery_count: 0,
        no_path_count: 1, incomplete_count: 0, diagram_unavailable_count: 0,
        normal_probability: '0.00000000000000000',
        pc_preserving_recovery_probability: '0.00000000000000000',
        non_pc_recovery_probability: '0.00000000000000000',
        additional_recovery_probability: '0.00000000000000000',
        total_response_probability: '0.00000000000000000',
        no_path_probability: '0.50000000000000000',
        unknown_probability: '0.50000000000000000'
      }
    } }
  };
  assert.equal(validateBoundaryRecoveryPayload(payload), null);
  assert.equal(validateBoundaryRecoveryPayload({
    ...payload, content: { ...payload.content, payload: {
      ...payload.content.payload,
      population: { ...payload.content.payload.population, no_path_count: 0 }
    } }
  }), 'invalid boundary recovery payload');
});

test('recovery payload preserves distinct supply and placement-role identities', () => {
  const step = {
    source_queue_index: 0, placement_role_index: 1, piece: 'O',
    placement_mask: '0xc03000000', board_after_mask: '0xc03000000'
  };
  const payload = {
    contract: 'boundary-recovery.v1', result_kind: 'boundary-recovery',
    content: { payload_kind: 'boundary-recovery', payload: {
      status: 'non-pc-recovery', knowledge_basis: 'full-fixed-queue',
      placement_role_scope: 'exact-lock-time', max_early_placements: 1,
      borrow_role_index: 1, borrow_placement_mask: step.placement_mask,
      normal_states: 1, recovery_states: 1, borrowed_stage_two_count: 1, steps: [step]
    } }
  };
  assert.equal(validateBoundaryRecoveryPayload(payload), null);
  assert.equal(validateBoundaryRecoveryPayload({
    ...payload, content: { ...payload.content, payload: {
      ...payload.content.payload, steps: [{ ...step, placement_role_index: undefined }]
    } }
  }), 'invalid boundary recovery payload');
});
const canonicalGuiBuildProbabilityB2bArguments = readFileSync(
  new URL('../../../tests/fixtures/contracts/gui_build_probability_b2b_argv.tsv', import.meta.url),
  'utf8'
).trimEnd().split(/\r?\n/u).map((line) => line.split('\t'));

test('browser command text and Desktop argv preserve the same quoted queue field', () => {
  const queue = 'I O"\\T';
  const request = {
    ...createDefaultWorkspaceRequest(),
    queue
  };
  const expectedArguments = buildWorkspaceCommandArguments(request);
  const browserCommand = buildWorkspaceCommand(request);
  const desktopRequest = workspaceRequestForDesktop(request, 'en');

  assert.equal(expectedArguments[expectedArguments.indexOf('--queue') + 1], queue);
  assert.deepEqual(tokenizeBrowserCommandForContract(browserCommand), expectedArguments);
  assert.deepEqual(desktopRequest.arguments, expectedArguments);
  assert.match(browserCommand, /--queue "I O\\"\\\\T"/u);
});

test('ordinary PC full solutions use one canonical argv envelope in browser and Desktop', () => {
  const request = {
    ...createDefaultWorkspaceRequest(),
    lines: 1,
    boardMask: 0x3fn,
    queue: '[I]',
    holdEnabled: false,
    scoreMode: 'off',
    backend: 'cpu',
    workers: 1
  };
  const arguments_ = buildWorkspaceCommandArguments(request);
  const browserCommand = buildWorkspaceCommand(request);
  const desktopRequest = workspaceRequestForDesktop(request, 'en');

  assert.deepEqual(arguments_, canonicalGuiPcFullSolutionArguments);
  assert.equal(arguments_.includes('--cpu-warmup'), false,
    'asynchronously ready browser workers must not enter the native all-worker barrier');
  assert.deepEqual(tokenizeBrowserCommandForContract(browserCommand), arguments_);
  assert.deepEqual(desktopRequest.arguments, arguments_);
});

test('completed initial rows count toward the requested target without overwriting the drawing', () => {
  const request = {
    ...createDefaultWorkspaceRequest(),
    lines: 2,
    boardMask: 0xffffn,
    queue: 'I',
    holdEnabled: false,
    scoreMode: 'off',
    backend: 'cpu',
    workers: 1
  };
  const normalized = normalizeWorkspaceInitialField(request);

  assert.equal(normalized.clearedRows, 1);
  assert.equal(normalized.request.lines, 1);
  assert.equal(normalized.request.boardMask, 0x3fn);
  assert.equal(request.boardMask, 0xffffn);
  assert.equal(scenarioPieceWindow(request), 1);
  assert.equal(workspaceValidationCodes(request, 'web').includes('scenario_not_tileable'), false);

  const arguments_ = buildWorkspaceCommandArguments(request);
  assert.equal(arguments_[arguments_.indexOf('--lines') + 1], '1');
  assert.equal(arguments_[arguments_.indexOf('--height') + 1], '1');
  assert.equal(arguments_[arguments_.indexOf('--pieces') + 1], '1');
  assert.equal(arguments_[arguments_.indexOf('--board-mask') + 1], '0x000000000000003f');
  assert.deepEqual(
    tokenizeBrowserCommandForContract(buildWorkspaceCommand(normalized.request)),
    arguments_
  );
  assert.deepEqual(workspaceRequestForDesktop(normalized.request, 'en').arguments, arguments_);
});

test('minimum-cover GUI emits one canonical pc minimals command without a DTO count authority', () => {
  const request = {
    ...createDefaultWorkspaceRequest(),
    lines: 2,
    boardMask: 0n,
    queue: 'IIOOO',
    holdEnabled: false,
    scoreMode: 'minimum-cover',
    backend: 'cpu',
    workers: 1
  };
  const arguments_ = buildWorkspaceCommandArguments(request);
  const browserCommand = buildWorkspaceCommand(request);
  const desktopRequest = workspaceRequestForDesktop(request, 'ko');

  assert.deepEqual(arguments_.slice(0, 3), ['clearra', 'pc', 'minimals']);
  assert.equal(arguments_.includes('--count'), false);
  assert.deepEqual(tokenizeBrowserCommandForContract(browserCommand), arguments_);
  assert.deepEqual(desktopRequest.arguments, arguments_);
  assert.deepEqual(Object.keys(desktopRequest).sort(), [
    'app_request_model',
    'arguments',
    'command',
    'language'
  ]);
});

test('PC mandatory solutions stay bound to minimum-cover argv in browser and Desktop', () => {
  const key = 'ctk1|initial=000000000000003f|placements=I:00000000000003c0';
  const secondKey = 'ctk1|initial=000000000000003f|placements=O:00000000000003c0';
  const base = {
    ...createDefaultWorkspaceRequest(),
    scoreMode: 'minimum-cover',
    lines: 1, boardMask: 0x3fn, queue: 'I',
    pinnedSolutionKeys: [secondKey, key, secondKey],
    pinnedSolutionDocument: 'ctk3_selected',
    pinnedSourceSetHash: 'cts1:0123456789abcdef'
  };
  assert.deepEqual(workspaceValidationCodes(base, 'web'), []);
  const arguments_ = buildWorkspaceCommandArguments(base);
  assert.deepEqual(arguments_.slice(0, 3), ['clearra', 'pc', 'pinned-minimals']);
  assert.deepEqual(arguments_.slice(arguments_.indexOf('--required-format'), arguments_.indexOf('--expected-source-set-hash')), [
    '--required-format', 'ctk3', '--required-document', arguments_[arguments_.indexOf('--required-document') + 1]
  ]);
  assert.deepEqual(arguments_.slice(-2), ['--expected-source-set-hash', 'cts1:0123456789abcdef']);
  assert.equal(arguments_.includes('--pin-key'), false);
  assert.equal(arguments_[arguments_.indexOf('--required-document') + 1], 'ctk3_selected');
  assert.deepEqual(
    tokenizeBrowserCommandForContract(buildWorkspaceCommand(base)),
    arguments_
  );
  assert.deepEqual(workspaceRequestForDesktop(base, 'ko').arguments, arguments_);
  assert.equal(
    buildWorkspaceCommandArguments({ ...base, scoreMode: 'off' }).includes('--required-document'),
    false
  );
});

test('queue-less Build minimum uses its finite standard bag as the sole source window', () => {
  const request = {
    ...createDefaultBuildProbabilityRequest(),
    height: 4,
    targetMask: 0xfn,
    sourcePieces: 0xffff_ffff,
    resultMode: 'minimum-solutions',
    workers: 1
  };
  const arguments_ = buildProbabilityCommandArguments(request);

  assert.deepEqual(arguments_.slice(0, 3), ['clearra', 'build', 'cover']);
  assert.equal(arguments_[arguments_.indexOf('--patterns') + 1], 'P2');
  assert.equal(arguments_.includes('--source-pieces'), false);
  assert.deepEqual(buildProbabilityRequestForDesktop(request, 'en').arguments, arguments_);
});

test('Build B2B emits the canonical serial and distributed WASM argv in browser and Desktop', () => {
  const base = {
    ...createDefaultBuildProbabilityRequest(),
    height: 4,
    existingMask: 0n,
    targetMask: 0xffffffffffn,
    queue: 'OTSZJLIOTI',
    holdEnabled: false,
    aggregation: 'buildability',
    preserveB2B: true,
    spinProfile: 't-spins'
  };

  for (const [index, workers] of [1, 2].entries()) {
    const request = { ...base, workers };
    const arguments_ = buildProbabilityCommandArguments(request);
    assert.deepEqual(arguments_, canonicalGuiBuildProbabilityB2bArguments[index]);
    assert.deepEqual(buildProbabilityRequestForDesktop(request, 'en').arguments, arguments_);
    assert.deepEqual(
      tokenizeBrowserCommandForContract(serializeCliCommandArguments(arguments_)),
      arguments_
    );
  }
});

test('exact accelerator opt-outs serialize identically for PC, Build minimum, and Setup', () => {
  const expected = ['--no-legal-board', '--no-conditioned-reachability'];
  const cases = [
    {
      arguments: buildWorkspaceCommandArguments({
        ...createDefaultWorkspaceRequest(),
        legalBoardEnabled: false,
        conditionedReachabilityEnabled: false
      }),
      desktop: workspaceRequestForDesktop({
        ...createDefaultWorkspaceRequest(),
        legalBoardEnabled: false,
        conditionedReachabilityEnabled: false
      }, 'en').arguments
    },
    {
      arguments: buildProbabilityCommandArguments({
        ...createDefaultBuildProbabilityRequest(),
        resultMode: 'minimum-solutions',
        aggregation: 'buildability',
        legalBoardEnabled: false,
        conditionedReachabilityEnabled: false
      }),
      desktop: buildProbabilityRequestForDesktop({
        ...createDefaultBuildProbabilityRequest(),
        resultMode: 'minimum-solutions',
        aggregation: 'buildability',
        legalBoardEnabled: false,
        conditionedReachabilityEnabled: false
      }, 'en').arguments
    },
    {
      arguments: buildSetupFinderCommandArguments({
        ...createDefaultSetupFinderRequest(),
        legalBoardEnabled: false,
        conditionedReachabilityEnabled: false
      }),
      desktop: setupFinderRequestForDesktop({
        ...createDefaultSetupFinderRequest(),
        legalBoardEnabled: false,
        conditionedReachabilityEnabled: false
      }, 'en').arguments
    }
  ];

  for (const entry of cases) {
    assert.deepEqual(entry.desktop, entry.arguments);
    for (const option of expected) assert.equal(entry.arguments.includes(option), true);
  }
});

test('browser command text and Desktop argv preserve literal process markers and C0 whitespace', () => {
  const comment = "literal | && ` $(x) > < ; &\tline\nquote\" slash\\ apostrophe'\u0007";
  const expectedArguments = [
    'clearra',
    'utility',
    'fumen',
    'text-to-fumen',
    '--format',
    'fumen',
    '--comment',
    comment
  ];
  const browserCommand = serializeCliCommandArguments(expectedArguments);
  const desktopRequest = cliCommandRequestForDesktop(expectedArguments, 'ko');

  assert.deepEqual(tokenizeBrowserCommandForContract(browserCommand), expectedArguments);
  assert.deepEqual(desktopRequest.arguments, expectedArguments);
  assert.match(browserCommand, /--comment "/u);
  assert.throws(
    () => serializeCliCommandArguments([...expectedArguments, 'NUL\0value']),
    /must not contain NUL/u
  );
  assert.throws(
    () => cliCommandRequestForDesktop([...expectedArguments, 'NUL\0value'], 'en'),
    /must not contain NUL/u
  );
});

// Independent contract model for the browser WebCommandParser's closed quoted
// token grammar: only a quote or backslash may follow a quoted backslash.
function tokenizeBrowserCommandForContract(commandText) {
  const tokens = [];
  let token = '';
  let tokenStarted = false;
  let quoted = false;
  let escaped = false;
  for (const character of commandText) {
    if (quoted) {
      if (escaped) {
        assert.match(character, /["\\]/u);
        token += character;
        escaped = false;
      } else if (character === '\\') {
        escaped = true;
      } else if (character === '"') {
        quoted = false;
      } else {
        token += character;
      }
    } else if (character === '"') {
      quoted = true;
      tokenStarted = true;
    } else if (/\s/u.test(character)) {
      if (tokenStarted) {
        tokens.push(token);
        token = '';
        tokenStarted = false;
      }
    } else {
      token += character;
      tokenStarted = true;
    }
  }
  assert.equal(quoted || escaped, false);
  if (tokenStarted) tokens.push(token);
  return tokens;
}


test('Build Probability mandatory drawings use the same source-bound CLI command in both hosts', () => {
  const request = { ...createDefaultBuildProbabilityRequest(), height: 4,
    existingMask: 0n, targetMask: 15n, queue: 'I', holdEnabled: false,
    resultMode: 'minimum-solutions', pinnedSolutionKeys: ['ctk1|a'],
    pinnedSolutionDocument: 'ctk3_selected', pinnedSourceSetHash: 'cts1:0123456789abcdef' };
  const args = buildProbabilityCommandArguments(request);
  assert.deepEqual(args.slice(0, 3), ['clearra', 'build', 'pinned-minimals']);
  assert.equal(args[args.indexOf('--required-document') + 1], 'ctk3_selected');
  assert.equal(args[args.indexOf('--expected-source-set-hash') + 1], request.pinnedSourceSetHash);
  assert.deepEqual(buildProbabilityRequestForDesktop(request, 'ko').arguments, args);
});

test('PC distinguishes required locks, draws and optional hold lookahead', () => {
  const base = createDefaultWorkspaceRequest();
  for (const surface of ['web', 'desktop']) {
    for (const queue of ['', 'P7P3', 'P7P4', 'I'.repeat(10)]) {
      assert.deepEqual(workspaceValidationCodes({ ...base, queue }, surface), []);
    }
    for (const queue of ['P7', 'P7P2', 'I'.repeat(9)]) {
      assert.deepEqual(workspaceValidationCodes({ ...base, queue }, surface), ['scenario_supply_mismatch']);
    }
    const held = { ...base, lines: 2, queue: '[IOSZ]!', holdPiece: 'T' };
    assert.equal(scenarioPieceWindow(held), 5);
    assert.equal(pcRequiredDraws(held), 4);
    assert.deepEqual(workspaceValidationCodes(held, surface), []);
    const args = buildWorkspaceCommandArguments(held);
    assert.equal(args[args.indexOf('--pieces') + 1], '5');
    for (const disabled of [{ ...held, holdPiece: 'empty' }, { ...held, holdEnabled: false }]) {
      assert.equal(pcRequiredDraws(disabled), 5);
      assert.deepEqual(workspaceValidationCodes(disabled, surface), ['scenario_supply_mismatch']);
    }
    const compacted = { ...base, lines: 2, boardMask: 0x3ffffn, queue: 'II' };
    assert.equal(pcRequiredDraws(compacted), null);
    assert.deepEqual(workspaceValidationCodes(compacted, surface), ['scenario_not_tileable']);
    assert.equal(pcRequiredDraws({ ...base, boardMask: 1n }), null);
  }
});

test('PC mouse strokes keep the same number of empty cells across line compaction', () => {
  const base = createDefaultWorkspaceRequest();
  const draw = boardMask => pcRequiredDraws({ ...base, boardMask });
  const row = boardStrokeMask(0, 0, 9, 0);
  assert.equal(row, 1023n);
  assert.equal(boardStrokeMask(9, 0, 0, 0), row);
  assert.deepEqual(draw(row | boardStrokeMask(0, 1, 1, 1)), 7);
  assert.deepEqual(draw(row | (row << 10n)), 5);
  assert.deepEqual(draw(row & ~boardStrokeMask(4, 0, 9, 0)), 9);
  assert.deepEqual(draw((1n << 40n) - 1n), 0);
  assert.equal(boardStrokeMask(9, 23, 9, 23), 1n << 239n);
  assert.equal(boardStrokeMask(0, 0, 3, 3), 1n | 1n << 11n | 1n << 22n | 1n << 33n);
  for (let h = 1; h <= 24; h++) {
    for (let n = 0; n <= h * 10; n++) {
      const request = { ...base, lines: h, boardMask: (1n << BigInt(n)) - 1n };
      const remaining = h * 10 - n;
      const needed = remaining % 4 ? null : remaining / 4;
      assert.equal(pcRequiredDraws(request), needed);
      const projected = normalizeWorkspaceInitialField(request);
      assert.equal(projected.request.lines, h - Math.floor(n / 10));
      assert.equal(scenarioPieceWindow(projected.request), needed);
      if (!remaining) {
        for (const runtime of ['desktop', 'web']) {
          assert.deepEqual(workspaceValidationCodes(request, runtime), ['scenario_full']);
        }
        assert.equal(pcRequiredDraws({ ...request, holdPiece: 'O' }), 0);
        assert.throws(() => buildWorkspaceCommandArguments(request), /scenario_full/);
      }
    }
  }
});

test('Player removes complete rows before fitting the target frame', () => {
  const state = {
    active: { piece: 'I' }, activeBagId: 1, currentDrawBagId: 1,
    hold: null, holdBagId: null, canHold: true,
    futureQueue: ['O', 'T', 'J'], futureQueueBagIds: [1, 1, 1],
    settings: { kickProfile: 'srs-plus', spinProfile: 't-spins', scoreProfile: 'tetrio' }
  };
  for (const rows of [[1023, 0, 255], [0, 1023, 255], [1023, 0, 1023, 255]]) {
    const rowMasks = new Uint16Array(rows);
    const result = preparePlayerPcFinder({ ...state, rowMasks }, 9);
    assert.equal(result.ok, true);
    assert.equal(result.targetLines, 2);
    assert.equal(result.request.boardMask, 255n << 10n);
    assert.equal(scenarioPieceWindow(result.request), 3);
    assert.deepEqual([...rowMasks], rows);
  }
});

test('PC uses only the unsolved rows for every result mode, including disjoint clears', () => {
  const base = createDefaultWorkspaceRequest();
  for (const scoreMode of ['off', 'summary', 'tiling', 'path', 'minimum-cover', 'failed-queue', 'score-finder', 'score-minimals']) {
    for (const boardMask of [0xfffffn, 1023n | (1023n << 20n)]) {
      const request = { ...base, boardMask, scoreMode, holdEnabled: false, queue: 'OOOOO' };
      assert.equal(pcRequiredDraws(request), 5);
      const args = buildWorkspaceCommandArguments(request);
      assert.equal(args[args.indexOf('--lines') + 1], '2');
      assert.equal(args[args.indexOf('--pieces') + 1], '5');
      assert.equal(BigInt(args[args.indexOf('--board-mask') + 1]), 0n);
      assert.deepEqual(workspaceValidationCodes(request, 'web'), []);
      assert.deepEqual(workspaceRequestForDesktop(request, 'ko').arguments, args);
      assert.deepEqual(workspaceValidationCodes({ ...request, queue: 'OOOO' }, 'desktop'), ['scenario_supply_mismatch']);
    }
  }
  const held = { ...base, holdPiece: 'O', boardMask: 0xfffffn, queue: 'OOOO' };
  assert.equal(pcRequiredDraws(held), 4);
  assert.deepEqual(workspaceValidationCodes(held, 'web'), []);
});
