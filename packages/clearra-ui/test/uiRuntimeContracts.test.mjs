import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import { runInNewContext } from 'node:vm';

import { build, transform } from 'esbuild';

const bundle = await build({
  bundle: true,
  format: 'esm',
  logLevel: 'silent',
  platform: 'node',
  stdin: {
    contents: `
      export {
        CPU_ONLY_RUNTIME_WARMUP_POLICY,
        CPU_ROOT_ONLY_RUNTIME_WARMUP_POLICY,
        DEFAULT_RUNTIME_WARMUP_POLICY,
        automaticWorkerAuthority,
        editedWorkerAuthority,
        createHostCapabilitySnapshot,
        wasmProductRetentionByteCap,
        isHostCapabilitySnapshot,
        normalizeRuntimeWarmupPolicy
      } from './src/lib/wasm/hostCapabilitySnapshot.ts';
      export { WasmTerminalWorkerController } from './src/lib/wasm/WasmTerminalWorkerController.ts';
      export {
        clearWasmTerminalResult,
        updateWasmCommandText
      } from './src/lib/wasm/wasmWorkerStore.ts';
      export {
        createDefaultWorkspaceRequest,
        normalizeWorkspaceRequest,
        updateWorkspaceDraft
      } from './src/lib/workspace/solverWorkspaceModel.ts';
      export {
        BUILD_PROBABILITY_PRIMARY_METRIC,
        createDefaultBuildProbabilityRequest,
        normalizeBuildProbabilityRequest,
        updateBuildProbabilityDraft
      } from './src/lib/workspace/buildProbabilityModel.ts';
      export { workspaceMessage } from './src/lib/workspace/workspaceI18n.ts';
      export { componentMessage } from './src/lib/i18n/componentCatalog.ts';
      export {
        projectWorkspacePublicFailure,
        workspacePublicFailureMessage
      } from './src/lib/workspace/workspacePublicFailure.ts';
      export {
        ClearraWasmTransferLimitError,
        assertWasmTransferWithinHostCap
      } from '../../apps/clearra-web/src/workers/clearraWasmRuntime.ts';
    `,
    loader: 'ts',
    resolveDir: fileURLToPath(new URL('..', import.meta.url))
  },
  write: false
});
const production = await import(
  `data:text/javascript;base64,${Buffer.from(bundle.outputFiles[0].text).toString('base64')}`
);

const MIB = 1024 * 1024;

function assertComponentPhrase(source, key, pattern) {
  assert.ok(source.includes("componentMessage(language, '" + key + "'"), key);
  assert.match(production.componentMessage('en', key), pattern);
}

test('score-minimals UI exposes the closed mode and pages every exact portfolio tie', () => {
  const controls = readFileSync(
    new URL('../src/lib/workspace/SearchControls.svelte', import.meta.url),
    'utf8'
  );
  const standalone = readFileSync(
    new URL('../src/lib/workspace/PcSolverStandalone.svelte', import.meta.url),
    'utf8'
  );
  const pager = readFileSync(
    new URL('../src/lib/workspace/ProductResultPager.svelte', import.meta.url),
    'utf8'
  );
  const pagerModel = readFileSync(
    new URL('../src/lib/workspace/productResultPager.ts', import.meta.url),
    'utf8'
  );

  assert.match(controls, /<option value="score-minimals">/u);
  assert.match(standalone, /scoreMode: 'score-minimals'/u);
  assert.match(pager, /payload\?\.contract === 'pc\.score-minimals'/u);
  assertComponentPhrase(pager, 'equalityMembershipAndOrderingUseScoreOnly', /Equality, membership, and ordering use score only/u);
  assert.match(pager, /async function nextOuterPage\(\)/u);
  assert.match(pager, /async function showMemberPage\(nextMemberPage/u);
  assert.match(pager, /loadNextPage/u);
  assert.match(pager, /loadMemberPage/u);
  assert.match(pager, /CoveragePortfolioPagerController/u);
  assert.match(pagerModel, /const MAX_RETAINED_PORTFOLIO_PAGES = 2/u);
  assert.match(pagerModel, /this\.pages\.slice\(1\)/u);
  assert.match(pagerModel, /validateCoveragePortfolioRuntimePage/u);
  assert.match(pager, /const MAX_RETAINED_MEMBER_PAGES = 3/u);
  assert.match(pager, /pruneMemberCache\(page\.alternative_index, nextMemberPage\)/u);
});

test('PC path and score-finder are reachable on both Web PC entry surfaces', () => {
  const controls = readFileSync(
    new URL('../src/lib/workspace/SearchControls.svelte', import.meta.url),
    'utf8'
  );
  const standalone = readFileSync(
    new URL('../src/lib/workspace/PcSolverStandalone.svelte', import.meta.url),
    'utf8'
  );
  const pager = readFileSync(
    new URL('../src/lib/workspace/ProductResultPager.svelte', import.meta.url),
    'utf8'
  );

  assert.match(controls, /<option value="path">/u);
  assert.match(controls, /<option value="score-finder">/u);
  assert.match(standalone, /scoreMode: 'path'/u);
  assert.match(standalone, /scoreMode: 'score-finder'/u);
  assert.match(pager, /payload\.content\.payload_kind === 'pc-path-family'/u);
  assert.match(pager, /pathPageCount = lazyReplayPage\?\.geometry_count \?\? String\(pathCandidateGroups\.length\)/u);
  assert.match(pager, /pathCandidateGroup = pathCandidateGroups\[lazyReplayPage \? 0 : pathPageIndex\] \?\? null/u);
  assert.match(pager, /loadPcReplayPage\(/u);
  assert.match(pager, /collectPcReplayGeometryExportPages\(/u);
  assertComponentPhrase(pager, 'everyPathCanBeCopiedOneRepresentative', /Every path can be copied; one representative replay is shown for each solution/u);
  assertComponentPhrase(pager, 'inspectRepresentativeReplaySteps', /Inspect representative replay steps/u);
  assert.match(pager, /<PcPathReplayGif/u);
  assert.match(pager, /pathCandidateGroup\.distinctPatternCount/u);
  assert.match(pager, /pathCandidateGroup\.witnessCount/u);
  assert.match(pager, /pcPathCandidateGroupExportPages\([\s\S]*?pathCandidateGroup,[\s\S]*?targetLines,[\s\S]*?target_terminal_board_mask,[\s\S]*?mirrored_terminal_board_mask/u);
  assert.match(pager, /expectedTerminalBoardMask=\{buildPathFamily \? witness\.steps\.at\(-1\)\?\.board_after_line_clear_mask/u);
  assert.doesNotMatch(pager, /\{pathFamily\.problem_id\}|\{witness\.pattern_id\}|\{step\.line_clear_identity\}/u);
});

test('workspace failure projection keeps raw identifiers in developer evidence only', () => {
  const sentinel =
    'ctk1|initial=deadbeef candidate_id=81 pattern_id=7 problem_id=private trace_identity=raw';
  const projection = production.projectWorkspacePublicFailure({
    status: 'failed',
    responseStatus: 'execution-failed',
    error: sentinel,
    diagnostics: [{
      code: 'E_SCHEMA_IDENTITY_MISMATCH_candidate_id_81',
      severity: 'error',
      message: sentinel
    }]
  });

  assert.equal(projection.developerEvidence.error, sentinel);
  assert.equal(projection.developerEvidence.diagnostics[0].message, sentinel);
  assert.ok(projection.publicFailures.length > 0);
  const publicText = ['en', 'ko']
    .flatMap((language) => projection.publicFailures.map((failure) =>
      production.workspacePublicFailureMessage(language, failure)
    ))
    .join('\n');
  for (const privateToken of [
    'ctk1',
    'candidate_id',
    'pattern_id',
    'problem_id',
    'trace_identity',
    'E_SCHEMA_IDENTITY_MISMATCH'
  ]) {
    assert.doesNotMatch(publicText, new RegExp(privateToken, 'iu'));
  }

  const runtime = readFileSync(
    new URL('../src/lib/workspace/workspaceRuntime.ts', import.meta.url),
    'utf8'
  );
  assert.match(runtime, /projectWorkspacePublicFailure\(\{/u);
  assert.match(runtime, /publicFailures: failure\.publicFailures/u);
  assert.match(runtime, /developerDiagnostics: failure\.developerEvidence\.diagnostics/u);
  assert.match(runtime, /developerError: failure\.developerEvidence\.error/u);
  assert.doesNotMatch(
    runtime,
    /(?:publicFailures|developerDiagnostics|developerError):\s*state\.(?:diagnostics|error)/u
  );
});

test('generic runtime wrappers expose stable failure categories without private evidence', () => {
  for (const [message, expected] of [
    ['heartbeat lease expired candidate_id=81', 'worker-lease-expired'],
    ['RuntimeError: unreachable ctk1|private', 'runtime-trap'],
    ['memory access out of bounds pattern_id=7', 'runtime-trap'],
    ['whole-live budget exceeded problem_id=private', 'resource-limit'],
    ['Build replay does not terminate at the requested cleared field', 'result-invalid']
  ]) {
    const projected = production.projectWorkspacePublicFailure({
      status: 'failed', responseStatus: 'execution-failed',
      diagnostics: [{ code: 'generic-error', severity: 'error', message }]
    });
    assert.ok(projected.publicFailures.some((failure) => failure.code === expected));
    for (const language of ['en', 'ko']) {
      for (const failure of projected.publicFailures) {
        assert.doesNotMatch(production.workspacePublicFailureMessage(language, failure),
          /ctk1|candidate_id|pattern_id|problem_id/u);
      }
    }
  }
});

test('concrete supply and observation diagnostics take precedence over generic failure wrappers', () => {
  for (const [code, message, expected] of [
    ['E_PROBLEM_COMPILE_FAILED', 'SupplyWindowTooShort { source_pieces: 14, required_source_pieces: 15 }', 'supply-too-short'],
    ['E_PC_QUERY_INVALID', 'PC scenario piece window cannot exceed the remaining queue plus an enabled initial held piece', 'supply-too-short'],
    ['scenario_piece_window_exceeds_queue', 'invalid scenario', 'supply-too-short'],
    ['E_PROBLEM_COMPILE_FAILED', 'SupplyWindowConflictsWithConcreteQueue { source_pieces: 16, queue_pieces: 15 }', 'supply-window-conflict'],
    ['visible-seven-minimum-cover-unsupported', 'minimum-cover is unavailable with visible-7 queue knowledge', 'queue-knowledge-incompatible'],
    ['E_PROBLEM_COMPILE_FAILED', 'PcSearchContract(VisibleSevenMinimumCoverUnsupported)', 'queue-knowledge-incompatible'],
    ['E_INVALID_INPUT', 'pc minimals requires full-queue oracle knowledge', 'queue-knowledge-incompatible'],
    ['E_INVALID_INPUT', 'visible-7 queue knowledge is unavailable with tiling-only Build semantics', 'queue-knowledge-incompatible']
  ]) {
    const privateSuffix = ' candidate_id=private problem_id=private';
    const diagnostics = [
      { code: 'E_PRODUCT_RUNTIME_UNSUPPORTED', severity: 'error', message: 'requested execution runtime is unsupported' },
      { code, severity: 'error', message: message + privateSuffix }
    ];
    const error = message + privateSuffix;
    const projection = production.projectWorkspacePublicFailure({
      status: 'failed', responseStatus: 'unsupported', diagnostics, error
    });
    assert.deepEqual(projection.publicFailures, [{ code: expected, severity: 'error' }]);
    assert.deepEqual(projection.developerEvidence, { diagnostics, error });
    for (const language of ['en', 'ko', 'ja']) {
      const text = production.workspacePublicFailureMessage(language, projection.publicFailures[0]);
      assert.ok(text.length > 20, language);
      assert.doesNotMatch(text, /candidate_id|problem_id|source_pieces|queue_pieces|SupplyWindow|VisibleSevenMinimumCoverUnsupported|E_PRODUCT_RUNTIME/u);
      assert.notEqual(text, production.workspaceMessage(language, 'workspaceFailureUnsupported'));
    }
  }
});

test('tablebase transport failures remain distinct and never imply automatic offline fallback', () => {
  for (const [reason, expected] of [
    ['pc4_online_field_miss', 'tablebase-miss'],
    ['pc4_online_offline', 'tablebase-offline'],
    ['pc4_online_rate_limited', 'tablebase-rate-limited'],
    ['pc4_online_timeout', 'tablebase-timeout'],
    ['pc4_online_unavailable', 'tablebase-unavailable'],
    ['pc4_online_profile_or_target_unavailable', 'tablebase-unavailable']
  ]) {
    const projected = production.projectWorkspacePublicFailure({
      status: 'failed', responseStatus: 'execution-failed',
      diagnostics: [{ code: reason, severity: 'error', message: reason }]
    });
    assert.deepEqual(projected.publicFailures, [{ code: expected, severity: 'error' }]);
    for (const language of ['en', 'ko', 'ja']) {
      const message = production.workspacePublicFailureMessage(language, projected.publicFailures[0]);
      assert.match(message, language === 'ko'
        ? /오프라인 탐색은 시작하지 않았|요청 한도/u
        : language === 'ja'
          ? /オフライン探索は開始していません|リクエスト上限/u
          : /Offline search was not started|rate limit/u);
      assert.doesNotMatch(message, /pc4_online_|execution-failed|resource-limit|unsupported/u);
    }
  }
});

test('workspace shows one concrete replay failure and retains every wrapping diagnostic', () => {
  const diagnostics = [
    { code: 'I_PC_QUERY_MVP_SUPPORTED', severity: 'info', message: 'PC query is supported' },
    { code: 'E_APP_UNSUPPORTED', severity: 'error', message: 'requested execution runtime is unsupported' },
    { code: 'E_APP_EXECUTION_FAILED', severity: 'error', message: 'execution did not complete' },
    {
      code: 'E_APP_UNSUPPORTED', severity: 'error',
      message: 'requested execution runtime is unsupported: complete_replay_whole_live_limit_exceeded'
    }
  ];
  const projected = production.projectWorkspacePublicFailure({
    status: 'failed', responseStatus: 'unsupported', diagnostics
  });
  assert.deepEqual(projected.publicFailures, [{ code: 'resource-limit', severity: 'error' }]);
  assert.deepEqual(projected.developerEvidence.diagnostics, diagnostics);

  const unsupported = production.projectWorkspacePublicFailure({
    status: 'failed', responseStatus: 'unsupported', diagnostics: diagnostics.slice(0, 2)
  });
  assert.deepEqual(unsupported.publicFailures, [{ code: 'unsupported', severity: 'error' }]);

  const warning = production.projectWorkspacePublicFailure({
    status: 'failed', responseStatus: 'execution-failed',
    diagnostics: [{ code: 'W_MEMORY_BUDGET', severity: 'warning', message: 'unrelated warning' }]
  });
  assert.deepEqual(warning.publicFailures, [{ code: 'execution-failed', severity: 'error' }]);

  const supported = production.projectWorkspacePublicFailure({
    status: 'completed', responseStatus: 'success', diagnostics: diagnostics.slice(0, 1)
  });
  assert.deepEqual(supported.publicFailures, []);
  assert.deepEqual(supported.developerEvidence.diagnostics, diagnostics.slice(0, 1));
});

test('normal workspace failure DOM surfaces use the shared public notice only', () => {
  for (const file of [
    'ResultWorkspaceFrame.svelte',
    'ProductResultPager.svelte',
    'ProductFamilyResult.svelte',
    'BuildV2Result.svelte',
    'PcSolverResult.svelte',
    'SetupFinderResult.svelte',
    'OperationDocumentWorkspace.svelte',
    'DocumentUtilityWorkspace.svelte',
    'CtkDrawerWorkspace.svelte'
  ]) {
    const source = readFileSync(
      new URL(`../src/lib/workspace/${file}`, import.meta.url),
      'utf8'
    );
    assert.match(source, /WorkspaceFailureNotice/u, file);
    assert.doesNotMatch(
      source,
      /\b(?:view|runtimeView|renderRuntimeView)\.(?:error|diagnostics)\b|diagnostic\.(?:code|message)/u,
      file
    );
  }

  const setupWorkspace = readFileSync(
    new URL('../src/lib/workspace/SetupFinderWorkspace.svelte', import.meta.url),
    'utf8'
  );
  assert.match(setupWorkspace, /developerFailure: projection\.developerEvidence/u);
  assert.doesNotMatch(
    setupWorkspace,
    /diagnostics\.map\(\(diagnostic\) => diagnostic\.message\)|event\.message\s*\|\|\s*label/u
  );

  const pager = readFileSync(
    new URL('../src/lib/workspace/ProductResultPager.svelte', import.meta.url),
    'utf8'
  );
  assert.match(pager, /projectWorkspacePublicFailure\(\{/u);
  assert.doesNotMatch(pager, />\{error\}</u);

  const replay = readFileSync(
    new URL('../src/lib/workspace/PcPathReplayGif.svelte', import.meta.url),
    'utf8'
  );
  assert.match(replay, /\{:else if renderError\}[\s\S]*?\{invalidLabel\}/u);
  assert.doesNotMatch(replay, /title=\{renderError\}|>\{renderError\}</u);
});

test('Build result UI separates ordinary families from exact portfolio paging', () => {
  const pager = readFileSync(
    new URL('../src/lib/workspace/ProductResultPager.svelte', import.meta.url),
    'utf8'
  );

  assert.match(pager, /payload_kind === 'build-v2'/u);
  assert.match(pager, /payload_kind === 'build-coverage-portfolio-v2'/u);
  assert.match(pager, /payload_kind === 'build-setup-family-v1'/u);
  assert.match(pager, /loadInitialBuildPortfolioPage/u);
  const initialBuildLoaderStart = pager.indexOf('async function loadInitialBuildPortfolioPage');
  const initialBuildLoaderEnd = pager.indexOf('\n  function releaseHandle', initialBuildLoaderStart);
  const initialBuildLoader = pager.slice(initialBuildLoaderStart, initialBuildLoaderEnd);
  assert.ok(initialBuildLoaderStart >= 0 && initialBuildLoaderEnd > initialBuildLoaderStart);
  assert.match(initialBuildLoader, /await loadCoveragePortfolioExactPage\(/u);
  assert.match(initialBuildLoader, /isCurrent: \(\) => activeIdentity === payloadIdentity/u);
  assertComponentPhrase(pager, 'allOptimalBuildPortfolios', /All optimal Build portfolios/u);
  assertComponentPhrase(pager, 'thisIsAnOrdinaryResultFamilyNot', /ordinary result family, not a portfolio tie/u);
  assertComponentPhrase(pager, 'attackIsInformationalAndIsNotUsed', /Attack is informational/u);
  assertComponentPhrase(pager, 'previousScoreEvidence', /Previous score evidence/u);
});

test('Build v2 workspace owns all surfaces without collapsing nominal document sources', () => {
  const workspace = readFileSync(
    new URL('../src/lib/workspace/BuildV2Workspace.svelte', import.meta.url),
    'utf8'
  );
  const source = readFileSync(
    new URL('../src/lib/workspace/BuildV2SourceEditor.svelte', import.meta.url),
    'utf8'
  );
  const controls = readFileSync(
    new URL('../src/lib/workspace/BuildV2Controls.svelte', import.meta.url),
    'utf8'
  );
  const webRoute = readFileSync(
    new URL('../../../apps/clearra-web/src/routes/+page.svelte', import.meta.url),
    'utf8'
  );
  const desktopRoute = readFileSync(
    new URL('../../../apps/clearra-desktop/src/routes/+page.svelte', import.meta.url),
    'utf8'
  );
  const router = readFileSync(
    new URL('../src/lib/workspace/WorkspaceToolRouter.svelte', import.meta.url),
    'utf8'
  );

  assert.match(workspace, /buildV2Command\(executionRequest\)/u);
  assert.match(workspace, /buildV2RequestForDesktop/u);
  assert.match(workspace, /loadNextDesktopProductPage/u);
  assert.match(workspace, /loadProductMemberPage/u);
  assertComponentPhrase(source, 'theColoredTargetDocumentRemainsAProducer', /colored target document remains a producer input/u);
  assertComponentPhrase(source, 'theSuppliedSolutionDocumentIsReplayedAnd', /never reinterpreted as a target/u);
  assertComponentPhrase(controls, 'equalitySelectionAndOrderingUseScoreOnly', /Equality, selection, and ordering use score only/u);
  assertComponentPhrase(controls, 'buildV2IsCpuOnlyMemoryOptions', /Memory options remain unavailable/u);
  assert.match(webRoute, /<WorkspaceToolRouter/u);
  assert.match(desktopRoute, /<WorkspaceToolRouter/u);
  assert.match(router, /route\.kind === 'build'[\s\S]*?<BuildV2Workspace \{runtime\} \{workerFactory\}/u);
});

test('draft mode roundtrips preserve inactive PC and build selections', () => {
  const pcSelected = production.updateWorkspaceDraft(
    production.createDefaultWorkspaceRequest(),
    {
      scoreMode: 'summary',
      scoreProfile: 'guideline',
      spinProfile: 'all-mini-plus',
      preserveB2B: true,
      initialB2B: 9,
      queueKnowledge: 'visible-7',
      tablebaseEnabled: true,
      precomputeBuildDependencies: true
    }
  );
  const pcTilingDraft = production.updateWorkspaceDraft(pcSelected, {
    scoreMode: 'tiling'
  });
  const pcExecution = production.normalizeWorkspaceRequest(pcTilingDraft);
  assert.equal(pcExecution.queueKnowledge, 'oracle');
  assert.equal(pcExecution.tablebaseEnabled, false);
  assert.equal(pcTilingDraft.queueKnowledge, 'visible-7');
  assert.equal(pcTilingDraft.scoreProfile, 'guideline');
  assert.equal(pcTilingDraft.initialB2B, 9);
  const pcRestored = production.updateWorkspaceDraft(pcTilingDraft, {
    scoreMode: 'summary'
  });
  assert.equal(pcRestored.scoreProfile, 'guideline');
  assert.equal(pcRestored.spinProfile, 'all-mini-plus');
  assert.equal(pcRestored.preserveB2B, true);
  assert.equal(pcRestored.tablebaseEnabled, true);

  const buildSelected = production.updateBuildProbabilityDraft(
    production.createDefaultBuildProbabilityRequest(),
    {
      aggregation: 'spin',
      rule: 'jstris-180',
      spinProfile: 'all-spin-plus',
      preserveB2B: true,
      precomputeBuildDependencies: true,
      finesse: 'inputs',
      patternKnowledge: 'visible-7'
    }
  );
  const buildTilingDraft = production.updateBuildProbabilityDraft(buildSelected, {
    aggregation: 'tiling'
  });
  const buildExecution = production.normalizeBuildProbabilityRequest(buildTilingDraft);
  assert.equal(buildExecution.finesse, 'off');
  assert.equal(buildExecution.precomputeBuildDependencies, false);
  assert.equal(buildTilingDraft.finesse, 'inputs');
  assert.equal(buildTilingDraft.patternKnowledge, 'visible-7');
  const buildRestored = production.updateBuildProbabilityDraft(buildTilingDraft, {
    aggregation: 'spin'
  });
  assert.equal(buildRestored.rule, 'jstris-180');
  assert.equal(buildRestored.spinProfile, 'all-spin-plus');
  assert.equal(buildRestored.patternKnowledge, 'visible-7');
});

test('manual worker edits and all-thread switches reach the browser run message', () => {
  const snapshot = production.createHostCapabilitySnapshot({ reportedLogicalProcessors: 8 });
  const request = { workers: 7, useAllLogicalProcessors: false };
  for (const workers of [7, 0, 2.5, 9]) {
    assert.equal(production.editedWorkerAuthority(snapshot, request, { ...request, workers }), null);
  }
  const worker = new FakeWorker(4);
  const controller = new production.WasmTerminalWorkerController(() => worker, snapshot);
  const initial = production.automaticWorkerAuthority(snapshot);
  controller.prewarm(7, false, production.CPU_ONLY_RUNTIME_WARMUP_POLICY, initial);
  const manual = production.editedWorkerAuthority(snapshot, request, { ...request, workers: 2 });
  assert.equal(manual.reason, 'explicit-request');
  controller.prewarm(2, false, production.CPU_ONLY_RUNTIME_WARMUP_POLICY, manual);
  production.clearWasmTerminalResult();
  production.updateWasmCommandText('clearra setup score --workers 2');
  assert.equal(controller.run(), true);
  assert.equal(worker.messages.find(m => m.type === 'run_command_text').workerAuthority, manual);
  controller.dispose();
  const all = { workers: 2, useAllLogicalProcessors: true };
  assert.equal(production.editedWorkerAuthority(snapshot, request, all).workersRequested, 8);
  assert.equal(production.editedWorkerAuthority(snapshot, all, request).workersRequested, 7);
});

test('one main-thread capability snapshot survives a lower worker hardware report', () => {
  const snapshot = production.createHostCapabilitySnapshot({
    snapshotId: 'main-eight',
    source: 'browser-main',
    reportedLogicalProcessors: 8,
    reportedDeviceMemoryGiB: 4
  });
  const authority = production.automaticWorkerAuthority(snapshot);
  assert.equal(production.isHostCapabilitySnapshot(snapshot), true);
  assert.equal(
    production.isHostCapabilitySnapshot({ ...snapshot, automaticWorkerCap: 8 }),
    false
  );
  assert.equal(authority.workersRequested, 7);
  assert.equal(authority.workersEffective, 7);

  const worker = new FakeWorker(4);
  const controller = new production.WasmTerminalWorkerController(() => worker, snapshot);
  controller.prewarm(
    authority.workersEffective,
    false,
    production.DEFAULT_RUNTIME_WARMUP_POLICY,
    authority
  );
  production.clearWasmTerminalResult();
  production.updateWasmCommandText('clearra pc --lines 2 --queue IOTSZ --workers 7');
  assert.equal(controller.run(), true);

  const prewarm = worker.messages.find((message) => message.type === 'prewarm_runtime');
  const run = worker.messages.find((message) => message.type === 'run_command_text');
  assert.equal(worker.hardwareConcurrency, 4);
  assert.equal(prewarm.hostCapabilitySnapshot.reportedLogicalProcessors, 8);
  assert.equal(prewarm.workerAuthority.workersEffective, 7);
  assert.equal(prewarm.workerAuthority.reason, 'reserved-main-thread');
  assert.equal(prewarm.workerAuthority, authority);
  assert.equal(run.workerAuthority.workersEffective, 7);
  assert.equal(run.workerAuthority.reason, 'reserved-main-thread');
  assert.equal(run.hostCapabilitySnapshot.snapshotId, 'main-eight');
  controller.dispose();

  const rootWorkerSource = readFileSync(
    new URL('../../../apps/clearra-web/src/workers/clearraWorker.ts', import.meta.url),
    'utf8'
  );
  const verifierSource = readFileSync(
    new URL('../../../apps/clearra-web/src/workers/clearraVerifierWorker.ts', import.meta.url),
    'utf8'
  );
  const modelSource = readFileSync(
    new URL('../src/lib/workspace/solverWorkspaceModel.ts', import.meta.url),
    'utf8'
  );
  const exportSource = readFileSync(
    new URL('../src/lib/workspace/solutionExportAsync.ts', import.meta.url),
    'utf8'
  );
  const ctkDrawerSource = readFileSync(
    new URL('../src/lib/workspace/CtkDrawerWorkspace.svelte', import.meta.url),
    'utf8'
  );
  assert.doesNotMatch(rootWorkerSource, /navigator\.hardwareConcurrency/u);
  assert.doesNotMatch(modelSource, /navigator\?*\.hardwareConcurrency/u);
  assert.doesNotMatch(exportSource, /hardwareConcurrency/u);
  assert.match(verifierSource, /request\.hostCapabilities/u);
  assert.match(exportSource, /automaticWorkerAuthority\(snapshot\)\.workersEffective/u);
  assert.match(ctkDrawerSource, /const documentWorkerCount = automaticWorkerAuthority/u);
  assert.match(ctkDrawerSource, /workers: documentWorkerCount/u);
});

test('root worker runtime imports stay outside the component-bearing WASM barrel', () => {
  const packageMetadata = JSON.parse(
    readFileSync(new URL('../package.json', import.meta.url), 'utf8')
  );
  const rootWorkerSource = readFileSync(
    new URL('../../../apps/clearra-web/src/workers/clearraWorker.ts', import.meta.url),
    'utf8'
  );
  const wasmBarrelSource = readFileSync(
    new URL('../src/lib/wasm/index.ts', import.meta.url),
    'utf8'
  );

  assert.equal(
    packageMetadata.exports['./wasm-host'],
    './src/lib/wasm/hostCapabilitySnapshot.ts'
  );
  assert.match(wasmBarrelSource, /WasmTerminalShell\.svelte/u);
  assert.match(
    rootWorkerSource,
    /import\s*\{[^;]*createHostCapabilitySnapshot[^;]*\}\s*from '@clearra\/ui\/wasm-host';/u
  );
  assert.doesNotMatch(
    rootWorkerSource,
    /import\s*\{[^;]*\}\s*from '@clearra\/ui\/wasm';/u
  );
  for (const file of [
    'clearraWorker.ts',
    'WasmJobRunner.ts',
    'ClearraProductJobRunner.ts',
    'DistributedWasmJobRunner.ts',
    'clearraWasmRuntime.ts'
  ]) {
    const source = readFileSync(
      new URL(`../../../apps/clearra-web/src/workers/${file}`, import.meta.url),
      'utf8'
    );
    const barrelImports = source.match(
      /import[^;]*from '@clearra\/ui\/wasm';/gu
    ) ?? [];
    for (const declaration of barrelImports) {
      assert.match(declaration, /^import\s+type\b/u, file);
    }
  }
});

test('all runtime policies suppress GPU warmup including legacy worker messages', () => {
  const normalized = production.normalizeRuntimeWarmupPolicy({
    backend: 'cpu',
    cpuWarmup: true,
    gpuWarmup: true
  });
  assert.deepEqual(normalized, production.CPU_ONLY_RUNTIME_WARMUP_POLICY);

  for (const file of [
    'BuildProbabilityWorkspace.svelte',
    'ForwardSearchWorkspace.svelte',
    'SetupFinderWorkspace.svelte'
  ]) {
    const source = readFileSync(
      new URL(`../src/lib/workspace/${file}`, import.meta.url),
      'utf8'
    );
    assert.match(source, /CPU_ONLY_RUNTIME_WARMUP_POLICY/u, file);
  }
  assert.deepEqual(production.normalizeRuntimeWarmupPolicy(), production.CPU_ONLY_RUNTIME_WARMUP_POLICY);
  for (const backend of ['auto', 'gpu', 'hybrid']) {
    assert.deepEqual(
      production.normalizeRuntimeWarmupPolicy({ backend, cpuWarmup: false, gpuWarmup: true }),
      { backend: 'cpu', cpuWarmup: false, gpuWarmup: false }
    );
  }
  const snapshot = production.createHostCapabilitySnapshot({ webGpuAvailable: true });
  assert.equal(snapshot.webGpuAvailable, false);
  assert.equal(production.isHostCapabilitySnapshot(snapshot), true);
});

test('serial product warmup preserves requested worker authority and legacy policy shape', () => {
  assert.deepEqual(
    production.normalizeRuntimeWarmupPolicy(production.CPU_ONLY_RUNTIME_WARMUP_POLICY),
    { backend: 'cpu', cpuWarmup: true, gpuWarmup: false }
  );
  assert.deepEqual(
    production.normalizeRuntimeWarmupPolicy(production.CPU_ROOT_ONLY_RUNTIME_WARMUP_POLICY),
    { backend: 'cpu', cpuWarmup: true, gpuWarmup: false, verifierWarmup: false }
  );
  const snapshot = production.createHostCapabilitySnapshot({
    snapshotId: 'serial-policy-eight', source: 'browser-main', reportedLogicalProcessors: 8
  });
  for (const useAll of [false, true]) {
    const authority = production.automaticWorkerAuthority(snapshot, useAll);
    const worker = new FakeWorker(4);
    const controller = new production.WasmTerminalWorkerController(() => worker, snapshot);
    controller.prewarm(authority.workersEffective, false, production.CPU_ROOT_ONLY_RUNTIME_WARMUP_POLICY, authority);
    production.clearWasmTerminalResult();
    production.updateWasmCommandText(`clearra setup score --workers ${authority.workersEffective}`);
    assert.equal(controller.run(), true);
    for (const kind of ['prewarm_runtime', 'run_command_text']) {
      const message = worker.messages.find((item) => item.type === kind);
      assert.equal(message.workerAuthority.workersEffective, useAll ? 8 : 7);
      assert.equal(message.warmupPolicy.cpuWarmup, true);
      assert.equal(message.warmupPolicy.verifierWarmup, false);
    }
    controller.dispose();
  }
  for (const file of ['SetupScoreWorkspace.svelte', 'SpinStructureWorkspace.svelte']) {
    const source = readFileSync(new URL(`../src/lib/workspace/${file}`, import.meta.url), 'utf8');
    assert.match(source, /CPU_ROOT_ONLY_RUNTIME_WARMUP_POLICY/u, file);
  }
});

test('root-only warmup loads WASM without prewarming verifiers and can later expand', async () => {
  const source = readFileSync(
    new URL('../../../apps/clearra-web/src/workers/clearraWorker.ts', import.meta.url), 'utf8'
  );
  const start = source.indexOf('function startRuntimePrewarm(');
  const end = source.indexOf('\nfunction interruptIncompleteRuntimePrewarm(', start);
  assert.ok(start >= 0 && end > start);
  const { code } = await transform(source.slice(start, end), { loader: 'ts', format: 'cjs' });
  const peers = [];
  const phases = [];
  let rootLoads = 0;
  let failRoot = false;
  let failPeers = false;
  let disposedPools = 0;
  const state = {
    normalizeRuntimeWarmupPolicy: production.normalizeRuntimeWarmupPolicy,
    resolveWorkerAuthority: (_snapshot, workers) => ({ workersEffective: workers }),
    hostCapabilitySnapshot: {}, MAX_EAGER_PREWARM_TOTAL_WORKERS: 9,
    requestedPrewarmWorkerCount: 1, deferredTablebaseRequested: false,
    tablebaseRequested: false, active: null, runtimePrewarm: null,
    pendingRuntimePrewarm: null, failClosed: false,
    dedicatedManagerWorker: null,
    completedPrewarmWorkerCount: 0, completedRootOnlyPrewarm: false,
    loadedWasm: null, runtimePrewarmGeneration: 0,
    lifecycleOwnerId: 'test', RUNTIME_PREWARM_TIMEOUT_MS: 30000,
    setTablebaseRequested: () => {}, postRuntimePrewarmPhase: (...args) => phases.push(args),
    loadClearraWasmModule: async () => {
      rootLoads++;
      if (failRoot) throw new Error('injected root load failure');
      return { compiled_module: () => ({}) };
    },
    wasmHostCapabilities: () => ({}), startTablebaseWarmupAfterWasm: async () => {},
    prewarmDistributedWorkers: async (workers) => {
      peers.push(workers);
      if (failPeers) throw new Error('injected verifier warmup failure');
    },
    withTimeout: (promise) => promise,
    disposeDistributedWorkers: () => { disposedPools++; }, console: { warn() {} }
  };
  const prewarm = runInNewContext(`${code}\nstartRuntimePrewarm`, state);
  prewarm(7, false, production.CPU_ROOT_ONLY_RUNTIME_WARMUP_POLICY);
  await state.runtimePrewarm;
  assert.equal(rootLoads, 1);
  assert.deepEqual(peers, []);
  assert.equal(state.requestedPrewarmWorkerCount, 7);
  assert.deepEqual(phases, [['started', 1], ['finished', 1]]);

  // A subsequent ordinary/distributed warmup is not mistaken for the root-only one.
  prewarm(7, false, production.CPU_ONLY_RUNTIME_WARMUP_POLICY);
  await state.runtimePrewarm;
  assert.deepEqual(peers, [7]);
  assert.equal(state.requestedPrewarmWorkerCount, 7);
  prewarm(7, false, production.CPU_ONLY_RUNTIME_WARMUP_POLICY);
  assert.deepEqual(peers, [7]);
  assert.equal(disposedPools, 0);

  failPeers = true;
  prewarm(8, false, production.CPU_ONLY_RUNTIME_WARMUP_POLICY);
  await state.runtimePrewarm;
  assert.equal(disposedPools, 1);
  assert.equal(state.completedPrewarmWorkerCount, 0);
  assert.equal(state.completedRootOnlyPrewarm, true);
  failPeers = false;
  prewarm(7, false, production.CPU_ONLY_RUNTIME_WARMUP_POLICY);
  await state.runtimePrewarm;
  assert.deepEqual(peers, [7, 8, 7]);

  // Even at one worker, root readiness must not impersonate verifier readiness.
  state.completedRootOnlyPrewarm = false;
  state.completedPrewarmWorkerCount = 0;
  peers.length = 0;
  prewarm(1, false, production.CPU_ROOT_ONLY_RUNTIME_WARMUP_POLICY);
  await state.runtimePrewarm;
  prewarm(1, false, production.CPU_ONLY_RUNTIME_WARMUP_POLICY);
  await state.runtimePrewarm;
  assert.deepEqual(peers, [1]);

  state.completedRootOnlyPrewarm = false;
  state.completedPrewarmWorkerCount = 0;
  state.loadedWasm = null;
  phases.length = 0;
  failRoot = true;
  prewarm(7, false, production.CPU_ROOT_ONLY_RUNTIME_WARMUP_POLICY);
  await state.runtimePrewarm;
  assert.deepEqual(phases, [['started', 1], ['finished', 0]]);
  assert.equal(state.completedRootOnlyPrewarm, false);
  failRoot = false;
  failPeers = true;
  phases.length = 0;
  prewarm(7, false, production.CPU_ONLY_RUNTIME_WARMUP_POLICY);
  await state.runtimePrewarm;
  assert.deepEqual(phases, [['started', 7], ['finished', 1]]);
  assert.equal(state.completedRootOnlyPrewarm, true);
  assert.equal(state.completedPrewarmWorkerCount, 0);
});

test('in-flight warmup applies only the latest policy and respects worker lifetime fences', async () => {
  const source = readFileSync(
    new URL('../../../apps/clearra-web/src/workers/clearraWorker.ts', import.meta.url), 'utf8'
  );
  const extract = (start, end) => {
    const from = source.indexOf(`function ${start}(`);
    const to = source.indexOf(`\nfunction ${end}(`, from);
    assert.ok(from >= 0 && to > from);
    return source.slice(from, to);
  };
  const { code } = await transform([
    extract('startRuntimePrewarm', 'interruptIncompleteRuntimePrewarm'),
    extract('interruptIncompleteRuntimePrewarm', 'setTablebaseRequested'),
    extract('disposeRuntime', 'postStarted')
  ].join('\n'), { loader: 'ts', format: 'cjs' });

  for (const scenario of ['root-to-full', 'full-to-root', 'latest-only', 'already-started', 'foreground', 'dispose']) {
    let resolveLoad;
    const load = new Promise((resolve) => { resolveLoad = resolve; });
    let resolvePeers;
    const peerGate = new Promise((resolve) => { resolvePeers = resolve; });
    const peers = [];
    let managerReleases = 0;
    const state = {
      normalizeRuntimeWarmupPolicy: production.normalizeRuntimeWarmupPolicy,
      resolveWorkerAuthority: (_snapshot, workers) => ({ workersEffective: workers }),
      hostCapabilitySnapshot: {}, MAX_EAGER_PREWARM_TOTAL_WORKERS: 9,
      requestedPrewarmWorkerCount: 1, deferredTablebaseRequested: false,
      tablebaseRequested: false, active: null, runtimePrewarm: null,
      pendingRuntimePrewarm: null, failClosed: false,
      dedicatedManagerWorker: null,
      completedPrewarmWorkerCount: 0, completedRootOnlyPrewarm: false,
      loadedWasm: null, runtimePrewarmGeneration: 0,
      tablebaseWarmupGeneration: 0, tablebaseWarmup: null,
      lifecycleOwnerId: 'test', RUNTIME_PREWARM_TIMEOUT_MS: 30000,
      setTablebaseRequested: () => {}, postRuntimePrewarmPhase: () => {},
      loadClearraWasmModule: () => load, wasmHostCapabilities: () => ({}),
      startTablebaseWarmupAfterWasm: async () => {},
      prewarmDistributedWorkers: async (workers) => {
        peers.push(workers);
        if (scenario === 'already-started') await peerGate;
      },
      withTimeout: (promise) => promise, disposeDistributedWorkers: () => {},
      releaseSourceManager: () => { managerReleases += 1; },
      releasePc4TablebaseAssets: () => {}, releaseJobResources: () => {},
      closeFailClosedWorker: () => { state.failClosed = true; }, console
    };
    const api = runInNewContext(`${code}\n({ startRuntimePrewarm, interruptIncompleteRuntimePrewarm, disposeRuntime })`, state);
    const rootOnly = production.CPU_ROOT_ONLY_RUNTIME_WARMUP_POLICY;
    const full = production.CPU_ONLY_RUNTIME_WARMUP_POLICY;
    api.startRuntimePrewarm(7, false, ['full-to-root', 'already-started'].includes(scenario) ? full : rootOnly);
    const first = state.runtimePrewarm;
    if (scenario === 'already-started') {
      resolveLoad({ compiled_module: () => ({}) });
      await Promise.resolve();
      assert.deepEqual(peers, [7]);
    }
    api.startRuntimePrewarm(7, false, ['full-to-root', 'already-started'].includes(scenario) ? rootOnly : full);
    if (scenario === 'latest-only') api.startRuntimePrewarm(7, false, rootOnly);
    if (scenario === 'foreground') {
      state.active = { id: 1 };
      api.interruptIncompleteRuntimePrewarm();
    }
    if (scenario === 'dispose') api.disposeRuntime();
    if (scenario === 'already-started') resolvePeers();
    resolveLoad({ compiled_module: () => ({}) });
    await first;
    if (state.runtimePrewarm) await state.runtimePrewarm;
    assert.deepEqual(peers, ['root-to-full', 'already-started'].includes(scenario) ? [7] : [], scenario);
    assert.equal(managerReleases, scenario === 'dispose' ? 1 : 0, scenario);
    if (scenario === 'foreground' || scenario === 'dispose') {
      assert.equal(state.loadedWasm, null, scenario);
      assert.equal(state.pendingRuntimePrewarm, null, scenario);
    }
  }
});

test('active search retains the latest warmup policy, while cancellation remains fail-closed', async () => {
  const source = readFileSync(
    new URL('../../../apps/clearra-web/src/workers/clearraWorker.ts', import.meta.url), 'utf8'
  );
  const slice = (start, end) => {
    const from = source.indexOf(start);
    const to = source.indexOf(end, from);
    assert.ok(from >= 0 && to > from);
    return source.slice(from, to);
  };
  const run = slice('async function runCommandText(', '\nconst ACCELERATOR_PROFILES')
    .replaceAll('import.meta.env.MODE', "'test'");
  const { code } = await transform([
    run,
    slice('function startRuntimePrewarm(', '\nfunction interruptIncompleteRuntimePrewarm('),
    slice('function updateRuntimeAuthority(', '\nfunction wasmHostCapabilities('),
    slice('function cancelActiveJob(', '\nfunction disposeRuntime(')
  ].join('\n'), { loader: 'ts', format: 'cjs' });
  const root = production.CPU_ROOT_ONLY_RUNTIME_WARMUP_POLICY;
  const full = production.CPU_ONLY_RUNTIME_WARMUP_POLICY;
  for (const scenario of ['root-to-full', 'full-to-root', 'cancel']) {
    let finishJob;
    let reportStarted;
    const jobStarted = new Promise((resolve) => { reportStarted = resolve; });
    const terminal = new Promise((resolve) => { finishJob = resolve; });
    const peers = [];
    const wasm = { configure_host() {}, compiled_module: () => ({}) };
    const state = {
      isLocalSearchProfileMode: () => false,
      normalizeRuntimeWarmupPolicy: production.normalizeRuntimeWarmupPolicy,
      isHostCapabilitySnapshot: () => false,
      resolveWorkerAuthority: (_snapshot, workers) => ({ workersRequested: workers, workersEffective: workers }),
      hostCapabilitySnapshot: { wasmTransferByteCap: 1 }, workerAuthority: { workersRequested: 7, workersEffective: 7 },
      warmupPolicy: scenario === 'full-to-root' ? full : root,
      MAX_EAGER_PREWARM_TOTAL_WORKERS: 9, requestedPrewarmWorkerCount: 1,
      deferredTablebaseRequested: false, tablebaseRequested: false, active: null,
      runtimePrewarm: null, pendingRuntimePrewarm: null, runtimePrewarmGeneration: 0,
      completedPrewarmWorkerCount: 0, completedRootOnlyPrewarm: false, failClosed: false,
      dedicatedManagerWorker: null, lastExecutionUsedDedicatedManager: false,
      nextJobId: 1, loadedWasm: wasm, lifecycleOwnerId: 'test', RUNTIME_PREWARM_TIMEOUT_MS: 30000,
      setTablebaseRequested: () => {}, postStarted: () => {}, interruptIncompleteRuntimePrewarm: () => {},
      wasmHostCapabilities: () => ({}), releaseProductPages: () => {},
      activateLocalAccelerators: async () => ({}), startTablebaseWarmupAfterWasm: async () => {},
      ClearraProductJobRunner: class {
        async run() { reportStarted(); return terminal; }
        cancel() { finishJob({ event: 'cancelled' }); }
        dispose() {}
      },
      requiresFailClosedRelease: (result) => result.event === 'cancelled',
      releaseJobResources: () => {}, emitCancelled: () => {},
      closeFailClosedWorker: () => { state.failClosed = true; },
      postRuntimePrewarmPhase: () => {}, loadClearraWasmModule: async () => wasm,
      prewarmDistributedWorkers: async (workers) => { peers.push(workers); },
      withTimeout: (promise) => promise, disposeDistributedWorkers: () => {}, console
    };
    const api = runInNewContext(`${code}\n({ runCommandText, startRuntimePrewarm, updateRuntimeAuthority, cancelActiveJob })`, state);
    const running = api.runCommandText('clearra setup score', 7, false);
    await jobStarted;
    const latest = scenario === 'full-to-root' ? root : full;
    api.updateRuntimeAuthority({ warmupPolicy: latest }, 7);
    api.startRuntimePrewarm(7, false, state.warmupPolicy);
    assert.deepEqual(peers, [], scenario);
    if (scenario === 'cancel') api.cancelActiveJob(1);
    else finishJob({ event: 'final_response', response: { status: 'success' } });
    await running;
    if (state.runtimePrewarm) await state.runtimePrewarm;
    assert.deepEqual(peers, scenario === 'root-to-full' ? [7] : [], scenario);
    assert.equal(state.workerAuthority.workersEffective, 7);
    if (scenario === 'cancel') assert.equal(state.failClosed, true);
  }
});

test('device-memory snapshot owns a conservative transfer cap and rejects before resize', () => {
  for (const value of [undefined, 0, Number.NaN, '4']) {
    assert.equal(snapshotForMemory(value).wasmTransferByteCap, 32 * MIB);
  }
  assert.equal(snapshotForMemory(0.5).wasmTransferByteCap, 16 * MIB);
  assert.equal(snapshotForMemory(1).wasmTransferByteCap, 32 * MIB);
  assert.equal(snapshotForMemory(4).wasmTransferByteCap, 128 * MIB);
  assert.equal(snapshotForMemory(8).wasmTransferByteCap, 128 * MIB);

  for (const cap of [16 * MIB, 32 * MIB, 128 * MIB]) {
    assert.doesNotThrow(() => production.assertWasmTransferWithinHostCap(cap, cap));
    assert.throws(
      () => production.assertWasmTransferWithinHostCap(cap + 1, cap),
      (error) =>
        error instanceof production.ClearraWasmTransferLimitError &&
        error.diagnosticCode === 'E_WASM_TRANSFER_HOST_LIMIT' &&
        error.requestedBytes === cap + 1 &&
        error.limitBytes === cap
    );
    assert.doesNotThrow(() => production.assertWasmTransferWithinHostCap(cap - 1, cap));
  }

  const runtimeSource = readFileSync(
    new URL('../../../apps/clearra-web/src/workers/clearraWasmRuntime.ts', import.meta.url),
    'utf8'
  );
  const guard = runtimeSource.indexOf(
    'assertWasmTransferWithinHostCap(input.byteLength, hostTransferByteCap)'
  );
  const resize = runtimeSource.indexOf('clearra_wasm_transfer_resize(input.byteLength)', guard);
  assert.ok(guard >= 0 && resize > guard, 'host cap rejects before WASM resize/copy');
  for (const accessor of [
    'clearra_wasm_distributed_worker_count_available',
    'clearra_wasm_distributed_worker_count_exact',
    'clearra_wasm_distributed_progress_available',
    'clearra_wasm_distributed_progress_geometry_nodes_exact',
    'clearra_wasm_distributed_progress_candidate_count_exact',
    'clearra_wasm_distributed_progress_candidate_family_count_exact',
    'clearra_wasm_distributed_progress_build_nodes_exact',
    'clearra_wasm_distributed_progress_coverage_checks_exact',
    'clearra_wasm_distributed_progress_pass_index_exact',
    'clearra_wasm_distributed_progress_pass_count_exact',
    'clearra_wasm_distributed_progress_layer_index_exact',
    'clearra_wasm_distributed_progress_layer_count_exact',
    'clearra_wasm_distributed_progress_layer_done_exact',
    'clearra_wasm_distributed_progress_layer_total_exact',
    'clearra_wasm_tiling_solution_count_available',
    'clearra_wasm_tiling_solution_count_exact',
    'clearra_wasm_distributed_verifier_last_candidate_count_available',
    'clearra_wasm_distributed_verifier_last_candidate_count_exact',
    'clearra_wasm_distributed_verifier_progress_available',
    'clearra_wasm_distributed_verifier_progress_candidate_count_exact',
    'clearra_wasm_distributed_verifier_progress_build_nodes_exact',
    'clearra_wasm_distributed_verifier_progress_coverage_checks_exact',
    'clearra_wasm_output_len_exact',
    'clearra_wasm_output_release',
    'clearra_wasm_last_panic_len_exact'
  ]) {
    assert.match(runtimeSource, new RegExp(`\\b${accessor}\\b`, 'u'), accessor);
  }
});

test('product-retention budget is bounded independently of transfer and worker count', () => {
  for (const [memoryGiB, expectedMiB] of [[undefined, 64], [0.5, 32], [1, 64], [4, 256], [8, 512], [64, 512]]) {
    const snapshot = snapshotForMemory(memoryGiB);
    assert.equal(production.wasmProductRetentionByteCap(snapshot), expectedMiB * MIB);
    assert.equal(production.wasmProductRetentionByteCap({ ...snapshot, reportedLogicalProcessors: 128 }), expectedMiB * MIB);
  }
  assert.equal(snapshotForMemory(4).wasmTransferByteCap, 128 * MIB);
  assert.equal(production.wasmProductRetentionByteCap(snapshotForMemory(4)), 256 * MIB);
});

test('build probability primary metric is explicitly oracle and distinct from finesse knowledge', () => {
  assert.deepEqual(production.BUILD_PROBABILITY_PRIMARY_METRIC, {
    id: 'full-future-oracle-build-probability',
    futureVisibility: 'full-future',
    queueKnowledge: 'oracle',
    distinctFrom: 'finesse-pattern-knowledge'
  });
  assert.equal(
    production.workspaceMessage('en', 'oracleBuildProbability'),
    'Full-future/oracle build probability'
  );
  assert.equal(
    production.workspaceMessage('ko', 'oracleBuildProbability'),
    '전체 미래/오라클 구축 확률'
  );
  const resultSource = readFileSync(
    new URL('../src/lib/workspace/BuildProbabilityResult.svelte', import.meta.url),
    'utf8'
  );
  const workspaceSource = readFileSync(
    new URL('../src/lib/workspace/BuildProbabilityWorkspace.svelte', import.meta.url),
    'utf8'
  );
  assert.match(resultSource, /data-metric-id=\{BUILD_PROBABILITY_PRIMARY_METRIC\.id\}/u);
  assert.match(resultSource, /label\('oracleBuildProbability'\)/u);
  assertComponentPhrase(workspaceSource, 'surfaceExactFullFutureOracleBuildProbabilityWorkspaceFinesse', /Exact full-future\/oracle build probability workspace/u);
});

function snapshotForMemory(reportedDeviceMemoryGiB) {
  return production.createHostCapabilitySnapshot({
    snapshotId: `memory-${String(reportedDeviceMemoryGiB)}`,
    source: 'host-provided',
    reportedLogicalProcessors: 4,
    reportedDeviceMemoryGiB
  });
}

class FakeWorker {
  constructor(hardwareConcurrency) {
    this.hardwareConcurrency = hardwareConcurrency;
  }

  messages = [];
  onmessage = null;
  onerror = null;
  onmessageerror = null;

  postMessage(message) {
    this.messages.push(message);
  }

  terminate() {}
}
