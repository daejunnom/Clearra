import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';
import test from 'node:test';

import {
  activeDiscordGenericCompatibilityRoutes,
  activeDiscordSearchCapabilities,
  discordLegacyRouteProjection,
  hiddenTextSearchCapabilities
} from '../../../apps/clearra-discord-bot/src/discord/capability-registry.mjs';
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

function workspaceCommands() {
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
      targetDocument: target, solutionDocument: target, holdEnabled: false, workers: 1,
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

  const finder = { ...setup.createDefaultSetupFinderRequest(), remaining: 'TI', searchMode: 'qb',
    qbQueue: 'OS', maxSetupPieces: 1 };
  for (const candidatePriority of ['all', 'pc', 'build']) {
    check(candidatePriority === 'all' ? 'setup joint' : `setup ${candidatePriority}`,
      { ...finder, candidatePriority }, setup.buildSetupFinderCommand, setup.setupFinderRequestForDesktop, 1);
  }
  const detail = { setupId: 'setup-00080719e6-0003-000000000000000000000000000001', conditionId: 'hold-empty' };
  check('setup-finder', finder, request => setup.buildSetupPathDetailCommand(request, detail, 1),
    setup.setupFinderRequestForDesktop, 1, detail);
  check('setup score', { ...score.createDefaultSetupScoreRequest(), document: target,
    clearHeight: 2, solutionSource: 'OOOI', holdEnabled: false, workers: 1 },
    score.buildSetupScoreCommand, score.setupScoreRequestForDesktop);
  for (const tool of ['damage', 'ren', 'spin-finder']) {
    check(tool, { ...forward.createDefaultForwardSearchRequest(tool), queue: 'T' },
      forward.buildForwardSearchCommand, forward.forwardSearchRequestForDesktop, 1);
  }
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
  return commands;
}

// Direct execution with --emit-argv supplies the real host inputs to parser checks.
// GUI rendering returns an in-memory artifact, whereas native rendering needs an output path.
if (process.argv.includes('--emit-argv')) {
  console.log(JSON.stringify(workspaceCommands().map(argv => [argv, serializeCliCommandArguments(argv)])));
} else {
  test('Web and desktop command paths match Discord except for the host-specific tools', () => {
    const gui = new Set(workspaceCommands().map(argv => {
      const path = commandPath(argv.slice(1));
      // Discord selects the Fumen transform as an option on one route.
      return path.startsWith('utility fumen ') ? 'utility fumen' : path;
    }));
    const discord = new Set(activeDiscordSearchCapabilities().map(row => commandPath(row.engine.argvPrefix)));
    assert.deepEqual(gui.difference(discord), new Set([
      'pc pinned-minimals', 'build pinned-minimals', 'recovery build', 'setup-finder'
    ]));
    assert.deepEqual(discord.difference(gui), new Set([
      'pc chance', 'pc saves', 'pc best-save', 'pc allspin-sol', 'pc allspin-pres-chance',
      'finesse score', 'recovery boundary'
    ]));

    const compatibility = new Set([
      ...discordLegacyRouteProjection().map(row => commandPath(row.argv_prefix)),
      ...activeDiscordGenericCompatibilityRoutes().map(row => commandPath(row.argvPrefix)),
      ...hiddenTextSearchCapabilities().map(row => commandPath(row.engine.argvPrefix))
    ]);
    assert.deepEqual(compatibility.difference(discord.union(gui)), new Set([
      'sfinder path', 'sfinder chance', 'sfinder percent', 'sfinder score', 'sfinder score-finder',
      'sfinder verify'
    ]));
  });
}
