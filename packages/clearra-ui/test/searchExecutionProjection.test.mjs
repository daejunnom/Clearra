import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import test from 'node:test';

import { build } from 'esbuild';

const bundle = await build({
  bundle: true,
  format: 'esm',
  logLevel: 'silent',
  platform: 'node',
  stdin: {
    contents: `
      export {
        buildProbabilityCommand,
        buildProbabilityCommandArguments,
        buildProbabilityRequestForDesktop,
        buildProbabilityValidationCodes,
        createDefaultBuildProbabilityRequest,
        normalizeBuildProbabilityRequest
      } from './src/lib/workspace/buildProbabilityModel.ts';
      export {
        buildWorkspaceCommand,
        buildWorkspaceCommandArguments,
        clearCompletedRows,
        createDefaultWorkspaceRequest,
        normalizeWorkspaceInitialField,
        normalizeWorkspaceRequest,
        workspaceRequestForDesktop,
        workspaceUsesOpeningPcPreset,
        workspaceValidationCodes
      } from './src/lib/workspace/solverWorkspaceModel.ts';
      export {
        searchExecutionCommandArguments,
        searchExecutionDesktopFields
      } from './src/lib/workspace/searchExecutionModel.ts';
      export {
        buildForwardSearchCommandArguments,
        createDefaultForwardSearchRequest,
        forwardSearchRequestForDesktop,
        spinCategoryOptions
      } from './src/lib/workspace/forwardSearchModel.ts';
      export {
        buildSetupFinderCommandArguments,
        buildSetupPathDetailCommandArguments,
        createDefaultSetupFinderRequest,
        setupFinderRequestForDesktop,
        setupFinderValidationCodes
      } from './src/lib/workspace/setupFinderModel.ts';
    `,
    loader: 'ts',
    resolveDir: fileURLToPath(new URL('..', import.meta.url))
  },
  write: false
});
const production = await import(
  `data:text/javascript;base64,${Buffer.from(bundle.outputFiles[0].text).toString('base64')}`
);

const contractRows = readFileSync(
  new URL('../../../tests/fixtures/contracts/search_option_contract.tsv', import.meta.url),
  'utf8'
)
  .split(/\r?\n/u)
  .filter((line) => line && !line.startsWith('#'))
  .map((line) => {
    const columns = line.split('\t');
    assert.equal(columns.length, 13, `contract column count: ${line}`);
    return {
      family: columns[0],
      option: columns[1],
      kind: columns[2],
      valid: columns[3].split('|'),
      invalid: columns[4].split('|'),
      discordDefault: columns[5],
      nativeDefault: columns[6],
      disposition: columns[7],
      discordPath: columns[8],
      exposure: columns[9],
      lowering: columns[10],
      reason: columns[11],
      dependencies: columns[12]
    };
  });

const pcTargetFrameRows = readFileSync(
  new URL('../../../tests/fixtures/contracts/pc_target_frame_parity.v1.tsv', import.meta.url),
  'utf8'
)
  .split(/\r?\n/u)
  .filter((line) => line && !line.startsWith('#'))
  .map((line) => {
    const columns = line.split('\t');
    assert.equal(columns.length, 7, `target-frame fixture column count: ${line}`);
    return {
      id: columns[0],
      lines: Number(columns[1]),
      rawMask: BigInt(`0x${columns[2]}`),
      normalizedMask: columns[3] === '-' ? null : BigInt(`0x${columns[3]}`),
      initialClearedRows: Number(columns[4]),
      requiredPieces: columns[5] === '-' ? null : Number(columns[5]),
      outcome: columns[6]
    };
  });

function contractRow(family, option) {
  const row = contractRows.find((candidate) =>
    candidate.family === family && candidate.option === option
  );
  assert.ok(row, `missing shared contract row ${family}.${option}`);
  return row;
}

function commandTokens(command) {
  return command.split(/\s+/u);
}

function hasOption(tokens, option) {
  return tokens.includes(option);
}

function optionValue(tokens, option) {
  const index = tokens.indexOf(option);
  assert.notEqual(index, -1, `missing ${option}`);
  return tokens[index + 1];
}

function assertDesktopCliParity(request, label = 'desktop CLI parity') {
  const desktop = production.workspaceRequestForDesktop(request, 'en');
  const expected = production.buildWorkspaceCommandArguments(request);
  assert.equal(desktop.app_request_model, 'clearra-cli/CommandRequest', label);
  assert.equal(desktop.command, 'cli', label);
  assert.deepEqual(desktop.arguments, expected, label);
  return desktop.arguments;
}

test('Desktop production boundary accepts complete CLI argv envelopes only', () => {
  const client = readFileSync(
    new URL('../src/lib/host/clearraDesktopHost.ts', import.meta.url),
    'utf8'
  );
  const store = readFileSync(
    new URL('../src/lib/stores/desktopJobStore.ts', import.meta.url),
    'utf8'
  );
  const bridge = readFileSync(
    new URL('../../../crates/clearra-gui-host/src/desktop_host/desktop_request_bridge.rs', import.meta.url),
    'utf8'
  );
  const rustRequestModule = readFileSync(
    new URL('../../../crates/clearra-gui-host/src/request/mod.rs', import.meta.url),
    'utf8'
  );
  const rustHostLibrary = readFileSync(
    new URL('../../../crates/clearra-gui-host/src/lib.rs', import.meta.url),
    'utf8'
  );

  assert.match(client, /ClearraDesktopRequest\s*=\s*ClearraDesktopCliCommandRequest/u);
  assert.match(store, /requireCompleteDesktopCliRequest/u);
  for (const source of [client, store]) {
    assert.doesNotMatch(source, /clearra-app\/AppRequest/u);
    assert.doesNotMatch(source, /buildDesktopAppRequest/u);
    assert.doesNotMatch(source, /Partial<ClearraDesktopRequest>/u);
  }
  assert.match(bridge, /mod cli_request_parser/u);
  assert.match(bridge, /#\[cfg\(not\(test\)\)\]\s*mod active_request_parser/u);
  assert.match(bridge, /CliCommandParser::parse_gui_tokens/u);
  assert.match(rustRequestModule, /#\[cfg\(test\)\]\s*mod gui_to_app_request;/u);
  assert.match(rustHostLibrary, /#\[cfg\(test\)\]\s*pub mod request;/u);
});

const BUILD_TILING_RISKS = [
  {
    option: 'preserve-b2b',
    representatives: ['on'],
    apply: (request) => ({ ...request, preserveB2B: true })
  },
  {
    option: 'dependency-dag',
    representatives: ['on'],
    apply: (request) => ({ ...request, precomputeBuildDependencies: true })
  },
  {
    option: 'finesse',
    representatives: ['inputs'],
    apply: (request, value) => ({ ...request, finesse: value })
  },
  {
    option: 'rule',
    representatives: ['srs-plus', 'srs', 'srs-x', 'jstris-180'],
    apply: (request, value) => ({ ...request, rule: value })
  },
  {
    option: 'spin-profile',
    representatives: [
      't-spins',
      't-spins-plus',
      'all-spin',
      'all-spin-plus',
      'all-mini',
      'all-mini-plus'
    ],
    apply: (request, value) => ({ ...request, spinProfile: value })
  },
  {
    option: 'pattern-knowledge',
    representatives: ['both', 'oracle', 'visible-7'],
    apply: (request, value) => ({ ...request, patternKnowledge: value })
  }
];

const PC_TILING_RISKS = [
  {
    option: 'queue-knowledge',
    representatives: ['visible-7'],
    apply: (request, value) => ({ ...request, queueKnowledge: value })
  },
  {
    option: 'rule',
    representatives: ['srs-plus', 'srs', 'srs-x', 'jstris-180'],
    apply: (request, value) => ({ ...request, rule: value })
  },
  {
    option: 'spin-profile',
    representatives: [
      't-spins',
      't-spins-plus',
      'all-spin',
      'all-spin-plus',
      'all-mini',
      'all-mini-plus'
    ],
    apply: (request, value) => ({ ...request, spinProfile: value })
  },
  {
    option: 'preserve-b2b',
    representatives: ['on'],
    apply: (request) => ({ ...request, preserveB2B: true })
  },
  {
    option: 'initial-b2b',
    representatives: ['1', '65535'],
    apply: (request, value) => ({ ...request, initialB2B: Number(value) })
  },
  {
    option: 'solution-probabilities',
    representatives: ['on'],
    apply: (request) => ({ ...request, solutionProbabilities: true })
  },
  {
    option: 'tablebase',
    representatives: ['on'],
    apply: (request) => ({ ...request, tablebaseEnabled: true })
  },
  {
    option: 'dependency-dag',
    representatives: ['on'],
    apply: (request) => ({ ...request, precomputeBuildDependencies: true })
  }
];

function assertRiskInventory(family, risks) {
  for (const risk of risks) {
    const row = contractRow(family, risk.option);
    for (const representative of risk.representatives) {
      assert.ok(
        row.valid.includes(representative),
        `${family}.${risk.option} representative ${representative} must come from the fixture`
      );
    }
  }
}

function buildTilingBase() {
  return {
    ...production.createDefaultBuildProbabilityRequest(),
    height: 4,
    targetMask: 0xfn,
    queue: 'I',
    aggregation: 'tiling'
  };
}

function pcTilingBase() {
  return {
    ...production.createDefaultWorkspaceRequest(),
    lines: 4,
    boardMask: 0xfn,
    queue: 'IOTSZLJIO',
    scoreMode: 'tiling'
  };
}

function assertBuildTilingProjection(request, label) {
  const normalized = production.normalizeBuildProbabilityRequest(request);
  assert.equal(normalized.aggregation, 'tiling', label);
  assert.equal(normalized.rule, 'srs-plus', label);
  assert.equal(normalized.spinProfile, 't-spins', label);
  assert.equal(normalized.preserveB2B, false, label);
  assert.equal(normalized.precomputeBuildDependencies, false, label);
  assert.equal(normalized.finesse, 'off', label);
  assert.equal(normalized.patternKnowledge, 'both', label);

  const command = production.buildProbabilityCommand(request);
  const tokens = commandTokens(command);
  assert.equal(optionValue(tokens, '--aggregate'), 'tiling', label);
  for (const option of [
    '--tiling-only',
    '--rule',
    '--spin-profile',
    '--preserve-b2b',
    '--build-dependency-dag',
    '--no-build-dependency-dag',
    '--finesse',
    '--pattern-knowledge'
  ]) {
    assert.equal(hasOption(tokens, option), false, `${label}: leaked ${option}`);
  }
  assert.match(command, /--backend cpu --no-backend-fallback/u, label);

  const desktop = production.buildProbabilityRequestForDesktop(request, 'en');
  assert.equal(desktop.app_request_model, 'clearra-cli/CommandRequest', label);
  assert.equal(desktop.command, 'cli', label);
  assert.deepEqual(
    desktop.arguments,
    production.buildProbabilityCommandArguments(request),
    label
  );
}

function assertPcTilingProjection(request, label) {
  const normalized = production.normalizeWorkspaceRequest(request);
  assert.equal(normalized.scoreMode, 'tiling', label);
  assert.equal(normalized.queueKnowledge, 'oracle', label);
  assert.equal(normalized.rule, 'srs-plus', label);
  assert.equal(normalized.scoreProfile, 'tetrio', label);
  assert.equal(normalized.spinProfile, 't-spins', label);
  assert.equal(normalized.preserveB2B, false, label);
  assert.equal(normalized.initialB2B, 0, label);
  assert.equal(normalized.solutionProbabilities, false, label);
  assert.equal(normalized.tablebaseEnabled, false, label);
  assert.equal(normalized.precomputeBuildDependencies, false, label);

  const command = production.buildWorkspaceCommand(request);
  const tokens = commandTokens(command);
  assert.deepEqual(tokens.slice(0, 3), ['clearra', 'pc', 'tiling'], label);
  assert.equal(hasOption(tokens, '--tiling-only'), false, label);
  for (const option of [
    '--count',
    '--rule',
    '--score',
    '--score-profile',
    '--spin-profile',
    '--preserve-b2b',
    '--initial-b2b',
    '--solution-probabilities',
    '--queue-knowledge',
    '--tablebase',
    '--no-tablebase',
    '--build-dependency-dag',
    '--no-build-dependency-dag'
  ]) {
    assert.equal(hasOption(tokens, option), false, `${label}: leaked ${option}`);
  }
  assert.equal(
    hasOption(tokens, '--max-patterns'),
    request.maxPatterns !== undefined,
    `${label}: pattern ceiling presence`
  );

  assertDesktopCliParity(request, label);
}

function applyRisk(request, risk, representative) {
  return risk.apply(request, representative);
}

test('shared fixture defaults remain explicit beside the actual Web/Desktop projections', () => {
  assert.equal(contractRow('pc', 'lines').discordDefault, 'auto');
  assert.equal(contractRow('pc', 'lines').nativeDefault, '2');
  assert.equal(contractRow('pc', 'backend').discordDefault, 'cpu');
  assert.equal(contractRow('pc', 'fallback').discordDefault, 'default');
  assert.equal(contractRow('build', 'backend').discordDefault, 'cpu');
  assert.equal(contractRow('build', 'fallback').discordDefault, 'deny');
  assert.equal(contractRow('build', 'aggregation').disposition, 'named');
  assert.equal(
    contractRow('build', 'aggregation').lowering,
    '--aggregate|--tiling-only'
  );

  const pc = {
    ...production.createDefaultWorkspaceRequest(),
    queue: 'IOTSZLJIO'
  };
  const pcCommand = production.buildWorkspaceCommand(pc);
  assert.equal(pc.lines, 4);
  assert.match(pcCommand, /--lines 4/u);
  assert.match(pcCommand, /--count unique/u);
  assert.match(pcCommand, /--backend cpu --no-backend-fallback/u);
  assertDesktopCliParity(pc);

  const buildRequest = {
    ...production.createDefaultBuildProbabilityRequest(),
    height: 4,
    targetMask: 0xfn,
    queue: 'I'
  };
  const buildCommand = production.buildProbabilityCommand(buildRequest);
  assert.match(buildCommand, /--aggregate buildability/u);
  assert.match(buildCommand, /--backend cpu --no-backend-fallback/u);
  const buildDesktop = production.buildProbabilityRequestForDesktop(buildRequest, 'en');
  assert.equal(buildDesktop.app_request_model, 'clearra-cli/CommandRequest');
  assert.equal(buildDesktop.command, 'cli');
  assert.deepEqual(
    buildDesktop.arguments,
    production.buildProbabilityCommandArguments(buildRequest)
  );
  assert.equal(
    Number(optionValue(commandTokens(buildCommand), '--workers')),
    Number(optionValue(buildDesktop.arguments, '--workers'))
  );
});

test('fixture backend by fallback Cartesian representatives preserve argv and typed parity', () => {
  const backends = contractRow('pc', 'backend').valid;
  const fallbackRepresentatives = contractRow('pc', 'fallback').valid;
  assert.deepEqual(backends, ['auto', 'cpu', 'gpu', 'hybrid']);
  assert.deepEqual(fallbackRepresentatives, ['default', 'allow', 'deny']);

  for (const backend of backends) {
    for (const fallback of fallbackRepresentatives) {
      const allowBackendFallback = fallback === 'default'
        ? backend === 'auto'
        : fallback === 'allow';
      const request = {
        backend,
        gpuDevice: backend === 'cpu' ? '3' : '2',
        workers: 2,
        useAllLogicalProcessors: false,
        allowBackendFallback,
        cpuWarmup: true,
        gpuWarmup: true
      };
      const tokens = production.searchExecutionCommandArguments(request);
      const desktop = production.searchExecutionDesktopFields(request);
      assert.deepEqual(tokens.slice(0, 2), ['--backend', backend], `${backend}/${fallback}`);
      assert.equal(
        hasOption(tokens, allowBackendFallback
          ? '--allow-backend-fallback'
          : '--no-backend-fallback'),
        true,
        `${backend}/${fallback}`
      );
      assert.equal(desktop.backend, backend, `${backend}/${fallback}`);
      assert.equal(desktop.allow_backend_fallback, allowBackendFallback, `${backend}/${fallback}`);
      assert.equal(Number(optionValue(tokens, '--workers')), desktop.workers, `${backend}/${fallback}`);
      assert.equal(desktop.gpu_device, backend === 'cpu' ? 'auto' : '2', `${backend}/${fallback}`);
      assert.equal(hasOption(tokens, '--gpu-warmup'), backend !== 'cpu', `${backend}/${fallback}`);
    }

    const pc = {
      ...production.createDefaultWorkspaceRequest(),
      queue: 'IOTSZLJIO',
      backend,
      gpuDevice: backend === 'cpu' ? '3' : '2'
    };
    const command = production.buildWorkspaceCommand(pc);
    const desktopTokens = assertDesktopCliParity(pc, `PC ${backend}`);
    assert.equal(optionValue(commandTokens(command), '--backend'), 'cpu', `PC ${backend}`);
    assert.equal(hasOption(commandTokens(command), '--no-backend-fallback'), true, `PC ${backend}`);
    assert.equal(hasOption(desktopTokens, '--gpu-device'), false, `PC ${backend}`);
  }
});

test('retired GUI dependency prepass drafts cannot change PC or Build execution', () => {
  for (const scoreMode of ['tiling', 'path', 'off', 'minimum-cover', 'summary', 'score-finder', 'score-minimals', 'failed-queue']) {
    const baseline = {
      ...production.createDefaultWorkspaceRequest(),
      lines: 1,
      boardMask: 0x3fn,
      queue: 'I',
      scoreMode
    };
    const legacy = { ...baseline, precomputeBuildDependencies: true };
    assert.equal(production.normalizeWorkspaceRequest(legacy).precomputeBuildDependencies, false, scoreMode);
    assert.deepEqual(production.buildWorkspaceCommandArguments(legacy), production.buildWorkspaceCommandArguments(baseline), scoreMode);
    assert.deepEqual(production.workspaceRequestForDesktop(legacy, 'ko'), production.workspaceRequestForDesktop(baseline, 'ko'), scoreMode);
    for (const surface of ['web', 'desktop']) {
      assert.deepEqual(production.workspaceValidationCodes(legacy, surface), production.workspaceValidationCodes(baseline, surface), `${scoreMode}/${surface}`);
    }
  }
  for (const resultMode of ['all-solutions', 'complete-replay-paths', 'minimum-solutions', 'field-average-score', 'fixed-queue-maximum-score', 'highest-score-minimum-set', 'failed-queues']) {
    for (const aggregation of ['tiling', 'buildability', 'spin']) {
      const baseline = {
        ...production.createDefaultBuildProbabilityRequest(),
        height: 4,
        targetMask: 0xfn,
        queue: 'I',
        resultMode,
        aggregation
      };
      const legacy = { ...baseline, precomputeBuildDependencies: true };
      const label = `${resultMode}/${aggregation}`;
      assert.equal(production.normalizeBuildProbabilityRequest(legacy).precomputeBuildDependencies, false, label);
      assert.deepEqual(production.buildProbabilityCommandArguments(legacy), production.buildProbabilityCommandArguments(baseline), label);
      assert.deepEqual(production.buildProbabilityRequestForDesktop(legacy, 'ja'), production.buildProbabilityRequestForDesktop(baseline, 'ja'), label);
      assert.deepEqual(production.buildProbabilityValidationCodes(legacy), production.buildProbabilityValidationCodes(baseline), label);
    }
  }
});

test('retired GUI GPU device drafts cannot block the CPU product', () => {
  const baseline = {
    ...production.createDefaultWorkspaceRequest(),
    lines: 1,
    boardMask: 0x3fn,
    queue: 'I'
  };
  for (const backend of ['auto', 'gpu', 'hybrid']) {
    const legacy = { ...baseline, backend, gpuDevice: 'unavailable-legacy-adapter' };
    assert.deepEqual(production.buildWorkspaceCommandArguments(legacy), production.buildWorkspaceCommandArguments(baseline), backend);
    for (const surface of ['web', 'desktop']) {
      assert.deepEqual(production.workspaceValidationCodes(legacy, surface), production.workspaceValidationCodes(baseline, surface), `${backend}/${surface}`);
    }
  }
});

test('PC scenario validation preserves odd-height fields and enforces the active score B2B bound', () => {
  const oddScenario = {
    ...production.createDefaultWorkspaceRequest(),
    lines: 1,
    boardMask: 0x3n,
    queue: 'IO'
  };
  assert.equal(
    production.workspaceValidationCodes(oddScenario, 'web').includes('target_lines_invalid'),
    false,
    contractRow('pc', 'lines').dependencies
  );

  const maximum = { ...oddScenario, scoreMode: 'summary', initialB2B: 0xffff };
  const overflow = { ...oddScenario, scoreMode: 'summary', initialB2B: 0x10000 };
  assert.equal(
    production.workspaceValidationCodes(maximum, 'web').includes('initial_b2b_invalid'),
    false
  );
  assert.equal(
    production.workspaceValidationCodes(overflow, 'web').includes('initial_b2b_invalid'),
    true
  );
});

test('PC mode transitions validate initial B2B only while its score policy is active', () => {
  const baseline = {
    ...production.createDefaultWorkspaceRequest(),
    lines: 1,
    boardMask: 0x3fn,
    queue: 'I'
  };
  for (const initialB2B of [Number.NaN, Number.POSITIVE_INFINITY, -1, 1.5, 0x10000]) {
    for (const scoreMode of ['off', 'tiling', 'path', 'minimum-cover', 'failed-queue']) {
      const draft = { ...baseline, scoreMode, initialB2B };
      const valid = { ...draft, initialB2B: 0 };
      for (const surface of ['web', 'desktop']) {
        assert.deepEqual(production.workspaceValidationCodes(draft, surface), [], `${scoreMode}/${surface}/${initialB2B}`);
      }
      assert.equal(production.normalizeWorkspaceRequest(draft).initialB2B, 0, scoreMode);
      assert.deepEqual(production.buildWorkspaceCommandArguments(draft), production.buildWorkspaceCommandArguments(valid), scoreMode);
      assert.deepEqual(production.workspaceRequestForDesktop(draft, 'ko'), production.workspaceRequestForDesktop(valid, 'ko'), scoreMode);
      assert.equal(draft.initialB2B, initialB2B, 'inactive draft stays editable on returning to score mode');
    }
    for (const scoreMode of ['summary', 'score-finder', 'score-minimals']) {
      const returnedToScore = { ...baseline, scoreMode, initialB2B };
      for (const surface of ['web', 'desktop']) {
        assert.deepEqual(production.workspaceValidationCodes(returnedToScore, surface), ['initial_b2b_invalid'], `${scoreMode}/${surface}/${initialB2B}`);
      }
    }
  }
  for (const scoreMode of ['summary', 'score-finder', 'score-minimals']) {
    const validMaximum = { ...baseline, scoreMode, initialB2B: 0xffff };
    assert.deepEqual(production.workspaceValidationCodes(validMaximum, 'web'), [], scoreMode);
    assert.equal(production.normalizeWorkspaceRequest(validMaximum).initialB2B,
      scoreMode === 'score-finder' ? 1 : 0xffff, 'active score normalization remains unchanged');
  }
});

test('PC GUI shares the 1..6L target-frame and initial-clear corpus without dropping high cells', () => {
  const expectedError = {
    'target-lines-invalid': 'target_lines_invalid',
    'area-impossible': 'scenario_not_tileable',
    'outside-target': 'scenario_outside_target'
  };

  for (const row of pcTargetFrameRows) {
    const request = {
      ...production.createDefaultWorkspaceRequest(),
      lines: row.lines,
      boardMask: row.rawMask,
      queue: 'I'.repeat(row.requiredPieces ?? 1),
      holdEnabled: false,
      scoreMode: 'path'
    };
    const errors = production.workspaceValidationCodes(request, 'web');
    assert.equal(
      production.workspaceUsesOpeningPcPreset(request),
      false,
      `${row.id}: a submitted nonempty field must never be erased into the opening preset`
    );

    if (row.outcome !== 'valid') {
      assert.deepEqual(errors, [expectedError[row.outcome]], `${row.id}: GUI rejection family`);
      continue;
    }

    assert.deepEqual(errors, [], `${row.id}: GUI validation`);
    const normalized = production.normalizeWorkspaceInitialField(request);
    assert.equal(normalized.request.lines, row.lines, `${row.id}: target lines survive normalization`);
    assert.equal(normalized.request.boardMask, row.normalizedMask, `${row.id}: normalized field`);
    assert.equal(normalized.clearedRows, row.initialClearedRows, `${row.id}: initial clear count`);

    const arguments_ = production.buildWorkspaceCommandArguments(request);
    assert.equal(arguments_[arguments_.indexOf('--lines') + 1], String(row.lines), row.id);
    assert.equal(arguments_[arguments_.indexOf('--height') + 1], String(row.lines), row.id);
    assert.equal(arguments_[arguments_.indexOf('--pieces') + 1], String(row.requiredPieces), row.id);
    assert.equal(
      arguments_[arguments_.indexOf('--board-mask') + 1],
      `0x${row.rawMask.toString(16).padStart(16, '0')}`,
      `${row.id}: initial-clear evidence reaches the CLI boundary`
    );
  }
});

test('Desktop forward projection preserves the canonical command-discriminated CLI argv', () => {
  const stale = {
    ...production.createDefaultForwardSearchRequest('damage'),
    queue: 'TIO',
    initialCombo: 2,
    initialB2B: 3,
    damageAggregation: 'at-least',
    minimumDamage: 6,
    spinLines: '2+',
    spinCategory: 't'
  };
  const damage = JSON.parse(JSON.stringify(
    production.forwardSearchRequestForDesktop(stale, 'en', 11)
  ));
  assert.equal(damage.app_request_model, 'clearra-cli/CommandRequest');
  assert.equal(damage.command, 'cli');
  assert.deepEqual(damage.arguments, production.buildForwardSearchCommandArguments(stale, 11));
  assert.equal(optionValue(damage.arguments, '--auto-workers'), '11');
  assert.equal(optionValue(damage.arguments, '--initial-combo'), '2');
  assert.equal(optionValue(damage.arguments, '--initial-b2b'), '3');
  assert.equal(optionValue(damage.arguments, '--minimum-damage'), '6');
  assert.equal(hasOption(damage.arguments, '--lines'), false);
  assert.equal(hasOption(damage.arguments, '--spin-category'), false);

  const spin = JSON.parse(JSON.stringify(
    production.forwardSearchRequestForDesktop(
      { ...stale, tool: 'spin-finder', queue: '[TIO]!' },
      'ko',
      12
    )
  ));
  const spinRequest = { ...stale, tool: 'spin-finder', queue: '[TIO]!' };
  assert.deepEqual(spin.arguments, production.buildForwardSearchCommandArguments(spinRequest, 12));
  assert.equal(optionValue(spin.arguments, '--auto-workers'), '12');
  assert.equal(optionValue(spin.arguments, '--lines'), '2+');
  assert.equal(optionValue(spin.arguments, '--spin-category'), 't');
  assert.equal(hasOption(spin.arguments, '--initial-combo'), false);
  assert.equal(hasOption(spin.arguments, '--initial-b2b'), false);
  assert.equal(hasOption(spin.arguments, '--minimum-damage'), false);

  const ren = JSON.parse(JSON.stringify(
    production.forwardSearchRequestForDesktop(
      { ...stale, tool: 'ren', queue: 'TI', holdEnabled: false },
      'en',
      13
    )
  ));
  const renRequest = { ...stale, tool: 'ren', queue: 'TI', holdEnabled: false };
  assert.deepEqual(ren.arguments, production.buildForwardSearchCommandArguments(renRequest, 13));
  assert.deepEqual(ren.arguments.slice(0, 2), ['clearra', 'ren']);
  assert.equal(optionValue(ren.arguments, '--queue'), 'TI');
  assert.equal(hasOption(ren.arguments, '--no-hold'), true);
  assert.equal(hasOption(ren.arguments, '--spin-profile'), false);
  assert.equal(hasOption(ren.arguments, '--preserve-b2b'), false);
  assert.equal(optionValue(ren.arguments, '--auto-workers'), '13');
});

test('forward spin category choices expose non-T spins for every all-piece profile', () => {
  for (const profile of ['all-spin', 'all-spin-plus', 'all-mini', 'all-mini-plus']) {
    assert.deepEqual(production.spinCategoryOptions(profile), ['any', 't', 'other'], profile);
  }
  for (const profile of ['t-spins', 't-spins-plus']) {
    assert.deepEqual(production.spinCategoryOptions(profile), ['any'], profile);
  }
});

test('Desktop setup search and path detail preserve their canonical CLI argv', () => {
  const request = {
    ...production.createDefaultSetupFinderRequest(),
    useAllLogicalProcessors: true
  };
  const search = production.setupFinderRequestForDesktop(request, 'en', 12);
  assert.equal(search.app_request_model, 'clearra-cli/CommandRequest');
  assert.equal(search.command, 'cli');
  assert.deepEqual(search.arguments, production.buildSetupFinderCommandArguments(request, 12));
  assert.equal(optionValue(search.arguments, '--auto-workers'), '12');
  assert.equal(hasOption(search.arguments, '--use-all-cpu-threads'), true);

  const detail = production.setupFinderRequestForDesktop(request, 'en', 12, {
    setupId: 'setup-1',
    conditionId: 'condition-1'
  });
  assert.deepEqual(
    detail.arguments,
    production.buildSetupPathDetailCommandArguments(
      request,
      { setupId: 'setup-1', conditionId: 'condition-1' },
      12
    )
  );
  assert.equal(optionValue(detail.arguments, '--auto-workers'), '12');
  assert.equal(hasOption(detail.arguments, '--use-all-cpu-threads'), false);
});

test('setup QB input keeps exact prefixes distinct from explicit pattern languages', () => {
  const base = {
    ...production.createDefaultSetupFinderRequest(),
    searchMode: 'qb',
    remaining: 'TI',
    queueKnowledge: 'visible-7'
  };
  for (const qbQueue of ['OS', '[OS]!', 'OLJIS']) {
    const request = { ...base, qbQueue };
    assert.deepEqual(production.setupFinderValidationCodes(request), [], qbQueue);
    const arguments_ = production.buildSetupFinderCommandArguments(request, 8);
    assert.equal(optionValue(arguments_, '--qb'), qbQueue, qbQueue);
    assert.equal(optionValue(arguments_, '--queue-knowledge'), 'visible-7', qbQueue);
  }

  const eleven = {
    ...base,
    remaining: 'I',
    qbQueue: 'IOTSZJLIOT'
  };
  assert.deepEqual(production.setupFinderValidationCodes(eleven), []);

  const twelve = {
    ...base,
    remaining: 'TI',
    qbQueue: 'IOTSZJLIOT'
  };
  assert.deepEqual(
    production.setupFinderValidationCodes(twelve),
    ['setup_qb_combined_count_invalid']
  );
});

test('setup inputs preserve long pattern text and separated residues across product options', () => {
  const pieces = 'IOTSZJL';
  const qbQueue = [...'IOTSZJLIOT'].map(piece =>
    `[^${[...pieces].filter(other => other !== piece).join('')}]`).join('');
  assert.equal(qbQueue.length, 90);
  for (const candidatePriority of ['all', 'build', 'pc']) {
    for (const queueKnowledge of ['oracle', 'visible-7']) {
      const request = {
        ...production.createDefaultSetupFinderRequest(),
        searchMode: 'qb', remaining: ' I ', qbQueue,
        nextCycleRemaining: 'I, O, T, S, Z',
        candidatePriority, queueKnowledge, useAllLogicalProcessors: true
      };
      assert.deepEqual(production.setupFinderValidationCodes(request), []);
      const arguments_ = production.buildSetupFinderCommandArguments(request, 8);
      assert.deepEqual(arguments_.slice(0, 3), ['clearra', 'setup',
        candidatePriority === 'all' ? 'joint' : candidatePriority]);
      assert.equal(optionValue(arguments_, '--remaining'), 'I');
      assert.equal(optionValue(arguments_, '--next-cycle-remaining'), 'IOTSZ');
      assert.equal(optionValue(arguments_, '--qb'), qbQueue);
      assert.equal(optionValue(arguments_, '--queue-knowledge'), queueKnowledge);
      assert.equal(optionValue(arguments_, '--auto-workers'), '8');
      assert.equal(hasOption(arguments_, '--use-all-cpu-threads'), true);
      assert.deepEqual(production.setupFinderRequestForDesktop(request, 'en', 8).arguments,
        arguments_);
    }
  }
  const separated = { ...production.createDefaultSetupFinderRequest(),
    remaining: 'I, O, T, S, Z, J, L', nextCycleRemaining: 'I, O, T, S' };
  assert.ok(separated.remaining.length > 16 && separated.nextCycleRemaining.length > 7);
  assert.deepEqual(production.setupFinderValidationCodes(separated), []);
  const arguments_ = production.buildSetupFinderCommandArguments(separated, 8);
  assert.equal(optionValue(arguments_, '--remaining'), 'IOTSZJL');
  assert.equal(optionValue(arguments_, '--next-cycle-remaining'), 'IOTS');
  const oversized = { ...separated, searchMode: 'qb', remaining: 'TI',
    nextCycleRemaining: '', qbQueue };
  assert.deepEqual(production.setupFinderValidationCodes(oversized),
    ['setup_qb_combined_count_invalid']);
});

test('PC score mode transitions canonicalize inactive Desktop profiles', () => {
  const scored = {
    ...production.createDefaultWorkspaceRequest(),
    queue: 'IOTSZJL',
    scoreMode: 'summary',
    scoreProfile: 'guideline',
    spinProfile: 'all-mini-plus',
    initialB2B: 9,
    preserveB2B: false
  };
  for (const scoreMode of ['off', 'minimum-cover', 'failed-queue']) {
    const request = { ...scored, scoreMode };
    const normalized = production.normalizeWorkspaceRequest(request);
    assert.equal(normalized.scoreProfile, 'tetrio', scoreMode);
    assert.equal(normalized.spinProfile, 't-spins', scoreMode);
    assert.equal(normalized.initialB2B, 0, scoreMode);
    assertDesktopCliParity(request, scoreMode);
    const tokens = commandTokens(production.buildWorkspaceCommand(request));
    for (const option of ['--score-profile', '--spin-profile', '--initial-b2b']) {
      assert.equal(hasOption(tokens, option), false, `${scoreMode} leaked ${option}`);
    }
  }
});

test('PC minimum-cover and score GUI modes lower only to their canonical product commands', () => {
  const base = {
    ...production.createDefaultWorkspaceRequest(),
    lines: 1,
    boardMask: 0x3fn,
    queue: 'I',
    holdEnabled: true,
    tablebaseEnabled: true,
    precomputeBuildDependencies: true
  };
  const minimals = { ...base, scoreMode: 'minimum-cover' };
  const minimalsTokens = commandTokens(production.buildWorkspaceCommand(minimals));
  assert.deepEqual(minimalsTokens.slice(0, 3), ['clearra', 'pc', 'minimals']);
  assert.equal(hasOption(minimalsTokens, '--tablebase'), true);
  assert.equal(hasOption(minimalsTokens, '--no-tablebase'), false);
  for (const option of [
    '--objective',
    '--count',
    '--score',
    '--build-dependency-dag',
    '--no-build-dependency-dag',
    '--max-memory-mib'
  ]) {
    assert.equal(hasOption(minimalsTokens, option), false, `pc.minimals leaked ${option}`);
  }
  assertDesktopCliParity(minimals, 'pc.minimals desktop parity');

  const score = {
    ...base,
    scoreMode: 'summary',
    scoreProfile: 'guideline',
    spinProfile: 'all-mini-plus',
    initialB2B: 7,
    backend: 'hybrid',
    gpuDevice: '2',
    workers: 8,
    useAllLogicalProcessors: true,
    preserveB2B: true,
    solutionProbabilities: true,
    maxPatterns: 7
  };
  const scoreTokens = commandTokens(production.buildWorkspaceCommand(score));
  assert.deepEqual(scoreTokens.slice(0, 3), ['clearra', 'pc', 'score']);
  assert.equal(optionValue(scoreTokens, '--score-profile'), 'guideline');
  assert.equal(optionValue(scoreTokens, '--spin-profile'), 'all-mini-plus');
  assert.equal(optionValue(scoreTokens, '--initial-b2b'), '7');
  assert.equal(optionValue(scoreTokens, '--workers'), '8');
  assert.equal(hasOption(scoreTokens, '--cpu-warmup'), false);
  assert.equal(hasOption(scoreTokens, '--use-all-cpu-threads'), true);
  assert.equal(hasOption(scoreTokens, '--tablebase'), true);
  assert.equal(hasOption(scoreTokens, '--no-tablebase'), false);
  for (const option of [
    '--objective',
    '--count',
    '--score',
    '--backend',
    '--gpu-device',
    '--allow-backend-fallback',
    '--no-backend-fallback',
    '--solution-probabilities',
    '--preserve-b2b',
    '--build-dependency-dag',
    '--no-build-dependency-dag',
    '--max-patterns'
  ]) {
    assert.equal(hasOption(scoreTokens, option), false, `pc.score leaked ${option}`);
  }
  assertDesktopCliParity(score, 'pc.score desktop parity');
});

test('PC path GUI mode lowers to the complete ordinary replay-family contract', () => {
  const request = {
    ...production.createDefaultWorkspaceRequest(),
    lines: 1,
    boardMask: 0x3f0n,
    queue: 'I',
    holdEnabled: true,
    scoreMode: 'path',
    queueKnowledge: 'visible-7',
    scoreProfile: 'guideline',
    spinProfile: 'all-mini-plus',
    initialB2B: 7,
    preserveB2B: true,
    solutionProbabilities: true,
    tablebaseEnabled: true,
    precomputeBuildDependencies: true
  };
  const normalized = production.normalizeWorkspaceRequest(request);
  assert.equal(normalized.queueKnowledge, 'oracle');
  assert.equal(normalized.scoreProfile, 'tetrio');
  assert.equal(normalized.spinProfile, 't-spins');
  assert.equal(normalized.initialB2B, 0);
  assert.equal(normalized.preserveB2B, false);
  assert.equal(normalized.solutionProbabilities, false);
  assert.equal(normalized.tablebaseEnabled, true);
  assert.equal(normalized.precomputeBuildDependencies, false);

  const tokens = commandTokens(production.buildWorkspaceCommand(request));
  assert.deepEqual(tokens.slice(0, 3), ['clearra', 'pc', 'path']);
  assert.equal(optionValue(tokens, '--queue'), 'I');
  assert.equal(optionValue(tokens, '--rule'), request.rule);
  assert.equal(hasOption(tokens, '--tablebase'), true);
  assert.equal(hasOption(tokens, '--no-tablebase'), false);
  for (const option of [
    '--objective',
    '--count',
    '--score',
    '--score-profile',
    '--spin-profile',
    '--initial-b2b',
    '--solution-probabilities',
    '--preserve-b2b',
    '--build-dependency-dag',
    '--no-build-dependency-dag'
  ]) {
    assert.equal(hasOption(tokens, option), false, `pc.path leaked ${option}`);
  }

  assertDesktopCliParity(request, 'pc.path desktop parity');
});

test('PC score-finder GUI mode owns one fixed queue and its fixed score policy', () => {
  const request = {
    ...production.createDefaultWorkspaceRequest(),
    lines: 1,
    boardMask: 0x3fn,
    queue: 'I',
    holdEnabled: true,
    queueKnowledge: 'visible-7',
    scoreMode: 'score-finder',
    scoreProfile: 'guideline',
    spinProfile: 'all-mini-plus',
    initialB2B: 9,
    backend: 'hybrid',
    gpuDevice: '2',
    workers: 8,
    useAllLogicalProcessors: true,
    preserveB2B: true,
    solutionProbabilities: true,
    tablebaseEnabled: true,
    precomputeBuildDependencies: true,
    maxPatterns: 7
  };
  assert.deepEqual(production.workspaceValidationCodes(request, 'web'), []);
  const normalized = production.normalizeWorkspaceRequest(request);
  assert.equal(normalized.queueKnowledge, 'oracle');
  assert.equal(normalized.scoreProfile, 'jstris-ultra');
  assert.equal(normalized.spinProfile, 't-spins');
  assert.equal(normalized.initialB2B, 1);
  assert.equal(normalized.backend, 'cpu');
  assert.equal(normalized.gpuDevice, 'auto');
  assert.equal(normalized.workers, 8);
  assert.equal(normalized.useAllLogicalProcessors, true);
  assert.equal(normalized.preserveB2B, false);
  assert.equal(normalized.solutionProbabilities, false);
  assert.equal(normalized.tablebaseEnabled, false);
  assert.equal(normalized.precomputeBuildDependencies, false);
  assert.equal(normalized.maxPatterns, undefined);

  const tokens = commandTokens(production.buildWorkspaceCommand(request));
  assert.deepEqual(tokens.slice(0, 3), ['clearra', 'pc', 'score-finder']);
  assert.equal(optionValue(tokens, '--queue'), 'I');
  assert.equal(optionValue(tokens, '--rule'), request.rule);
  assert.equal(optionValue(tokens, '--initial-b2b'), '1');
  assert.equal(optionValue(tokens, '--workers'), '8');
  assert.equal(hasOption(tokens, '--cpu-warmup'), false);
  assert.equal(hasOption(tokens, '--use-all-cpu-threads'), true);
  for (const option of [
    '--patterns',
    '--objective',
    '--count',
    '--score',
    '--score-profile',
    '--spin-profile',
    '--backend',
    '--gpu-device',
    '--allow-backend-fallback',
    '--no-backend-fallback',
    '--solution-probabilities',
    '--preserve-b2b',
    '--tablebase',
    '--no-tablebase',
    '--build-dependency-dag',
    '--no-build-dependency-dag',
    '--max-patterns'
  ]) {
    assert.equal(hasOption(tokens, option), false, `pc.score-finder leaked ${option}`);
  }

  assertDesktopCliParity(request, 'pc.score-finder desktop parity');

  for (const queue of ['', 'P7', '[IOSZ]p2']) {
    const invalid = { ...request, queue };
    assert.ok(
      production
        .workspaceValidationCodes(invalid, 'web')
        .includes('pc-score-finder-fixed-queue-required'),
      queue || 'empty'
    );
  }
});

test('PC score-minimals GUI mode binds score-only minimum cover with CPU worker options', () => {
  const request = {
    ...production.createDefaultWorkspaceRequest(),
    lines: 1,
    boardMask: 0x3fn,
    queue: 'I',
    holdEnabled: true,
    queueKnowledge: 'visible-7',
    scoreMode: 'score-minimals',
    scoreProfile: 'guideline',
    spinProfile: 'all-mini-plus',
    initialB2B: 7,
    backend: 'hybrid',
    gpuDevice: '2',
    workers: 8,
    useAllLogicalProcessors: true,
    preserveB2B: true,
    solutionProbabilities: true,
    tablebaseEnabled: true,
    precomputeBuildDependencies: true,
    maxPatterns: 7
  };
  assert.deepEqual(
    production.workspaceValidationCodes(request, 'web'),
    ['visible-seven-minimum-cover-unsupported']
  );
  const normalized = production.normalizeWorkspaceRequest(request);
  assert.equal(normalized.queueKnowledge, 'oracle');
  assert.equal(normalized.preserveB2B, false);
  assert.equal(normalized.solutionProbabilities, false);
  assert.equal(normalized.backend, 'cpu');
  assert.equal(normalized.gpuDevice, 'auto');
  assert.equal(normalized.workers, 8);
  assert.equal(normalized.useAllLogicalProcessors, true);
  assert.equal(normalized.tablebaseEnabled, true);
  assert.equal(normalized.precomputeBuildDependencies, false);
  assert.equal(normalized.maxPatterns, undefined);

  const tokens = commandTokens(production.buildWorkspaceCommand(request));
  assert.deepEqual(tokens.slice(0, 3), ['clearra', 'pc', 'score-minimals']);
  assert.equal(optionValue(tokens, '--score-profile'), 'guideline');
  assert.equal(optionValue(tokens, '--spin-profile'), 'all-mini-plus');
  assert.equal(optionValue(tokens, '--initial-b2b'), '7');
  assert.equal(optionValue(tokens, '--workers'), '8');
  assert.equal(hasOption(tokens, '--cpu-warmup'), false);
  assert.equal(hasOption(tokens, '--use-all-cpu-threads'), true);
  assert.equal(hasOption(tokens, '--tablebase'), true);
  assert.equal(hasOption(tokens, '--no-tablebase'), false);
  for (const option of [
    '--objective',
    '--count',
    '--score',
    '--backend',
    '--gpu-device',
    '--allow-backend-fallback',
    '--no-backend-fallback',
    '--solution-probabilities',
    '--preserve-b2b',
    '--build-dependency-dag',
    '--no-build-dependency-dag',
    '--max-patterns'
  ]) {
    assert.equal(hasOption(tokens, option), false, `pc.score-minimals leaked ${option}`);
  }

  assertDesktopCliParity(request, 'pc.score-minimals desktop parity');
});

test('retired PC products have no GUI producer or consumer and forged legacy modes fail closed', () => {
  const controls = readFileSync(
    new URL('../src/lib/workspace/SearchControls.svelte', import.meta.url),
    'utf8'
  );
  const standalone = readFileSync(
    new URL('../src/lib/workspace/PcSolverStandalone.svelte', import.meta.url),
    'utf8'
  );
  const model = readFileSync(
    new URL('../src/lib/workspace/solverWorkspaceModel.ts', import.meta.url),
    'utf8'
  );
  const resultPresenter = readFileSync(
    new URL('../src/lib/workspace/ProductResultPager.svelte', import.meta.url),
    'utf8'
  );
  const resultModel = readFileSync(
    new URL('../src/lib/workspace/productResultPager.ts', import.meta.url),
    'utf8'
  );
  const wasmTransport = readFileSync(
    new URL('../src/lib/wasm/wasmCommandClient.ts', import.meta.url),
    'utf8'
  );
  const messages = readFileSync(
    new URL('../src/lib/workspace/workspaceI18n.ts', import.meta.url),
    'utf8'
  );

  const retiredProductMarkers = [
    ['pc', 'save', 'groups'].join('-'),
    ['pc', 'best', 'save'].join('-'),
    ['pc', 'saves'].join('.'),
    ['pc', 'best', 'save'].join('.')
  ];
  for (const source of [controls, standalone, model, resultPresenter, resultModel, wasmTransport]) {
    for (const marker of retiredProductMarkers) {
      assert.equal(source.includes(marker), false, `GUI source retained ${marker}`);
    }
  }
  for (const label of [
    ['Save', 'groups'].join(' '),
    ['Best', 'save'].join(' '),
    ['세이브', '그룹'].join(' '),
    ['최고', '세이브'].join(' ')
  ]) {
    assert.equal(resultPresenter.includes(label), false, `GUI result retained ${label}`);
  }
  for (const key of [['save', 'Groups'].join(''), ['best', 'Save'].join('')]) {
    assert.equal(new RegExp(`\\b${key}\\s*:`, 'u').test(messages), false, key);
  }
  assert.equal(messages.includes(['pc', 'save', 'fixed', 'queue', 'unsupported'].join('-')), false);

  for (const scoreMode of ['saves', ['best', 'save'].join('-')]) {
    assert.doesNotMatch(controls, new RegExp(`value=["']${scoreMode}["']`, 'u'), scoreMode);
    assert.doesNotMatch(standalone, new RegExp(`scoreMode:\\s*["']${scoreMode}["']`, 'u'), scoreMode);
    assert.doesNotMatch(model, new RegExp(`\\|\\s*["']${scoreMode}["']`, 'u'), scoreMode);

    const forgedRequest = {
      ...production.createDefaultWorkspaceRequest(),
      scoreMode
    };
    assert.throws(
      () => production.normalizeWorkspaceRequest(forgedRequest),
      new RegExp(`Unsupported GUI PC result mode: ${scoreMode}`, 'u')
    );
    assert.throws(
      () => production.workspaceValidationCodes(forgedRequest, 'web'),
      new RegExp(`Unsupported GUI PC result mode: ${scoreMode}`, 'u')
    );
    assert.throws(
      () => production.buildWorkspaceCommand(forgedRequest),
      new RegExp(`Unsupported GUI PC result mode: ${scoreMode}`, 'u')
    );
  }
});

test('build mode transitions canonicalize inactive spin and finesse policies', () => {
  const prior = {
    ...production.createDefaultBuildProbabilityRequest(),
    height: 1,
    targetMask: 0xfn,
    queue: 'I',
    aggregation: 'spin',
    spinProfile: 'all-mini-plus',
    finesse: 'inputs',
    patternKnowledge: 'visible-7',
    preserveB2B: false
  };
  const transitioned = {
    ...prior,
    aggregation: 'buildability',
    finesse: 'off'
  };
  const normalized = production.normalizeBuildProbabilityRequest(transitioned);
  assert.equal(normalized.spinProfile, 't-spins');
  assert.equal(normalized.patternKnowledge, 'both');
  const desktop = production.buildProbabilityRequestForDesktop(transitioned, 'en');
  assert.deepEqual(
    desktop.arguments,
    production.buildProbabilityCommandArguments(transitioned)
  );
  const tokens = commandTokens(production.buildProbabilityCommand(transitioned));
  assert.equal(hasOption(tokens, '--spin-profile'), false);
  assert.equal(hasOption(tokens, '--finesse'), false);
  assert.equal(hasOption(tokens, '--pattern-knowledge'), false);
});

test('empty PC and build sources normalize to the shared Standard7Bag projection', () => {
  const pc = {
    ...production.createDefaultWorkspaceRequest(),
    lines: 4,
    boardMask: 0n,
    queue: ''
  };
  assert.equal(production.workspaceValidationCodes(pc, 'web').includes('queue_invalid'), false);
  const pcTokens = commandTokens(production.buildWorkspaceCommand(pc));
  assert.equal(hasOption(pcTokens, '--queue'), false);
  assert.equal(hasOption(pcTokens, '--patterns'), false);
  for (const scenarioOption of ['--board-mask', '--height', '--pieces', '--hold', '--no-hold']) {
    assert.equal(hasOption(pcTokens, scenarioOption), false, `opening leaked ${scenarioOption}`);
  }
  assert.equal(production.workspaceUsesOpeningPcPreset(pc), true);
  const pcDesktop = production.workspaceRequestForDesktop(pc, 'en');
  assert.deepEqual(pcDesktop.arguments, pcTokens);
  assert.equal(hasOption(pcDesktop.arguments, '--tablebase'), false);

  const tablebase = production.workspaceRequestForDesktop(
    { ...pc, tablebaseEnabled: true },
    'en'
  );
  assert.equal(hasOption(tablebase.arguments, '--tablebase'), true);

  const build = {
    ...production.createDefaultBuildProbabilityRequest(),
    height: 1,
    existingMask: 0n,
    targetMask: 0xfn,
    queue: ''
  };
  assert.equal(production.buildProbabilityValidationCodes(build).includes('queue_invalid'), false);
  const buildTokens = commandTokens(production.buildProbabilityCommand(build));
  assert.equal(hasOption(buildTokens, '--queue'), false);
  assert.equal(hasOption(buildTokens, '--patterns'), false);
  const buildDesktop = production.buildProbabilityRequestForDesktop(build, 'en');
  assert.equal(hasOption(buildDesktop.arguments, '--queue'), false);
  assert.equal(hasOption(buildDesktop.arguments, '--patterns'), false);
});

test('only a true empty-field empty-hold PC request lowers to the opening preset', () => {
  const opening = {
    ...production.createDefaultWorkspaceRequest(),
    lines: 4,
    boardMask: 0n,
    queue: 'IOTSZLJIO',
    holdEnabled: true,
    holdPiece: 'empty'
  };
  const scenarios = [
    { label: 'occupied field', request: { ...opening, boardMask: 1n } },
    { label: 'occupied hold', request: { ...opening, holdPiece: 'I' } },
    { label: 'hold disabled', request: { ...opening, holdEnabled: false } },
    { label: 'scenario-only score finder', request: { ...opening, scoreMode: 'score-finder' } }
  ];

  for (const { label, request } of scenarios) {
    assert.equal(production.workspaceUsesOpeningPcPreset(request), false, label);
    const tokens = commandTokens(production.buildWorkspaceCommand(request));
    assert.equal(hasOption(tokens, '--board-mask'), true, label);
    assert.equal(hasOption(tokens, '--height'), true, label);
    assert.equal(hasOption(tokens, '--pieces'), true, label);
    assert.equal(
      hasOption(tokens, request.holdEnabled ? '--hold' : '--no-hold'),
      true,
      label
    );
    assertDesktopCliParity(request, label);
  }
});

test('build tiling canonicalizes fixture-derived singles and every ordered option-pair Cartesian value', () => {
  assertRiskInventory('build', BUILD_TILING_RISKS);
  let cases = 0;
  for (const risk of BUILD_TILING_RISKS) {
    for (const representative of risk.representatives) {
      assertBuildTilingProjection(
        applyRisk(buildTilingBase(), risk, representative),
        `single ${risk.option}=${representative}`
      );
      cases += 1;
    }
  }
  for (let left = 0; left < BUILD_TILING_RISKS.length; left += 1) {
    for (let right = left + 1; right < BUILD_TILING_RISKS.length; right += 1) {
      const leftRisk = BUILD_TILING_RISKS[left];
      const rightRisk = BUILD_TILING_RISKS[right];
      for (const leftValue of leftRisk.representatives) {
        for (const rightValue of rightRisk.representatives) {
          for (const [firstRisk, firstValue, secondRisk, secondValue] of [
            [leftRisk, leftValue, rightRisk, rightValue],
            [rightRisk, rightValue, leftRisk, leftValue]
          ]) {
            const request = applyRisk(
              applyRisk(buildTilingBase(), firstRisk, firstValue),
              secondRisk,
              secondValue
            );
            assertBuildTilingProjection(
              request,
              `${firstRisk.option}=${firstValue} then ${secondRisk.option}=${secondValue}`
            );
            cases += 1;
          }
        }
      }
    }
  }
  assert.ok(cases >= 100, `expected a substantive production matrix, got ${cases}`);
});

test('PC tiling canonicalizes fixture-derived high-risk singles and ordered option pairs', () => {
  assertRiskInventory('pc', PC_TILING_RISKS);
  let cases = 0;
  for (const risk of PC_TILING_RISKS) {
    for (const representative of risk.representatives) {
      assertPcTilingProjection(
        applyRisk(pcTilingBase(), risk, representative),
        `single ${risk.option}=${representative}`
      );
      cases += 1;
    }
  }
  for (let left = 0; left < PC_TILING_RISKS.length; left += 1) {
    for (let right = left + 1; right < PC_TILING_RISKS.length; right += 1) {
      const leftRisk = PC_TILING_RISKS[left];
      const rightRisk = PC_TILING_RISKS[right];
      for (const leftValue of leftRisk.representatives) {
        for (const rightValue of rightRisk.representatives) {
          for (const [firstRisk, firstValue, secondRisk, secondValue] of [
            [leftRisk, leftValue, rightRisk, rightValue],
            [rightRisk, rightValue, leftRisk, leftValue]
          ]) {
            const request = applyRisk(
              applyRisk(pcTilingBase(), firstRisk, firstValue),
              secondRisk,
              secondValue
            );
            assertPcTilingProjection(
              request,
              `${firstRisk.option}=${firstValue} then ${secondRisk.option}=${secondValue}`
            );
            cases += 1;
          }
        }
      }
    }
  }
  assert.ok(cases >= 100, `expected a substantive production matrix, got ${cases}`);
});

test('PC tiling preserves the explicit pattern-universe ceiling across Web and Desktop argv', () => {
  for (const request of [
    {
      ...pcTilingBase(),
      queue: '[I]5[I]4',
      maxPatterns: 23
    },
    {
      ...pcTilingBase(),
      boardMask: 0n,
      queue: '[I]5[I]5',
      maxPatterns: 23
    }
  ]) {
    const web = commandTokens(production.buildWorkspaceCommand(request));
    const desktop = production.workspaceRequestForDesktop(request, 'en');

    assert.equal(optionValue(web, '--max-patterns'), '23');
    assert.deepEqual(desktop.arguments, web);
  }

  const absent = commandTokens(production.buildWorkspaceCommand(pcTilingBase()));
  assert.equal(hasOption(absent, '--max-patterns'), false);
});

test('zero pattern budget keeps the unlimited default across PC Web and Desktop modes', () => {
  for (const scoreMode of ['off', 'tiling', 'path', 'minimum-cover', 'failed-queue']) {
    const base = { ...production.createDefaultWorkspaceRequest(), scoreMode, queue: 'P7P7' };
    const automatic = production.buildWorkspaceCommandArguments(base);
    const unlimited = { ...base, maxPatterns: 0 };
    assert.deepEqual(production.buildWorkspaceCommandArguments(unlimited), automatic, scoreMode);
    assert.deepEqual(production.workspaceRequestForDesktop(unlimited, 'en').arguments, automatic, scoreMode);
    const bounded = production.buildWorkspaceCommandArguments({ ...base, maxPatterns: 23 });
    assert.equal(optionValue(bounded, '--max-patterns'), '23', scoreMode);
  }
});
