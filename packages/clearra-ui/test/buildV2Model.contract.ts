import assert from 'node:assert/strict';

import {
  BUILD_V2_CAPABILITIES,
  buildV2AllowedObjectives,
  buildV2Command,
  buildV2CommandArguments,
  buildV2DefaultObjective,
  buildV2RequestForDesktop,
  buildV2SourceKind,
  buildV2ValidationCodes,
  createDefaultBuildV2Request,
  updateBuildV2Draft,
  type BuildV2Capability,
  type BuildV2Request
} from '../src/lib/workspace/buildV2Model';

for (const capability of BUILD_V2_CAPABILITIES) {
  const request = validRequest(capability);
  assert.deepEqual(buildV2ValidationCodes(request), [], capability);
  const command = buildV2Command(request);
  assert.match(command, /^clearra build /u);
  assert.match(command, / --backend cpu --no-backend-fallback /u);
  assert.doesNotMatch(command, /--cpu-warmup(?:\s|$)/u, capability);
  assert.doesNotMatch(command, /max-memory/u);
  assert.match(command, / --queue I /u);
  assert.match(command, new RegExp(commandPath(capability), 'u'));

  const desktop = buildV2RequestForDesktop(request, 'ko');
  assert.equal(desktop.app_request_model, 'clearra-cli/CommandRequest');
  assert.equal(desktop.command, 'cli');
  assert.equal(desktop.language, 'ko');
  assert.deepEqual(desktop.arguments, buildV2CommandArguments(request));
  assert.equal(optionValue(desktop.arguments, '--backend'), 'cpu');
  assert.equal(desktop.arguments.includes('--no-backend-fallback'), true);
  assert.equal(desktop.arguments.includes('--cpu-warmup'), false, capability);
  assert.equal('memory_budget_mb' in desktop, false);
  assert.equal('max_memory_mib' in desktop, false);

  assert.equal(desktop.arguments.includes('--target-document'), false);
  if (buildV2SourceKind(capability) === 'solution-document') {
    assert.match(command, / --solution-format ctk3 --solution-document ctk3_test /u);
    assert.equal(optionValue(desktop.arguments, '--solution-document'), 'ctk3_test');
  } else {
    assert.match(
      command,
      / --base-mask 0x0000000000000000 --target-mask 0x000000000000000f --height 8 /u
    );
    assert.equal(optionValue(desktop.arguments, '--target-mask'), '0x000000000000000f');
  }
}

const switched = validRequest('build.evaluate.score');
switched.objective = 'all';
assert.deepEqual(buildV2ValidationCodes(switched), ['objective_invalid']);
assert.match(buildV2Command(switched), / --objective max-score-cover /u);

const invalidB2b = validRequest('build.evaluate.score');
invalidB2b.initialB2B = 65_536;
assert.deepEqual(buildV2ValidationCodes(invalidB2b), ['initial_b2b_invalid']);

const invalidNominalSolution = validRequest('build.evaluate.cover');
invalidNominalSolution.solutionDocument = 'v115@wrong-nominal-format';
assert.deepEqual(buildV2ValidationCodes(invalidNominalSolution), ['solution_document_invalid']);

const score = buildV2RequestForDesktop(validRequest('build.evaluate.score'), 'en');
assert.equal(optionValue(score.arguments, '--score-profile'), 'tetrio');
assert.equal(optionValue(score.arguments, '--initial-b2b'), '0');
const nonScore = buildV2RequestForDesktop(validRequest('build.evaluate.cover'), 'en');
assert.equal(nonScore.arguments.includes('--score-profile'), false);
assert.equal(nonScore.arguments.includes('--initial-b2b'), false);

const pinnedMinimum = {
  ...validRequest('build.evaluate.minimals'),
  pinSolutionDocument: 'ctk3_selected'
};
const fullSourcePinned = validRequest('build.pinned-minimals');
assert.equal(optionValue(buildV2CommandArguments(fullSourcePinned), '--required-format'), 'ctk3');
assert.equal(optionValue(buildV2CommandArguments(fullSourcePinned), '--required-document'), 'ctk3_selected');
assert.deepEqual(
  buildV2ValidationCodes({ ...fullSourcePinned, pinSolutionDocument: '' }),
  ['pin_solution_document_invalid']
);
assert.deepEqual(buildV2ValidationCodes(pinnedMinimum), []);
assert.equal(optionValue(buildV2CommandArguments(pinnedMinimum), '--pin-solution-format'), 'ctk3');
assert.equal(
  optionValue(buildV2RequestForDesktop(pinnedMinimum, 'ko').arguments, '--pin-solution-document'),
  'ctk3_selected'
);
assert.equal(
  buildV2CommandArguments({ ...pinnedMinimum, capability: 'build.evaluate.cover' })
    .includes('--pin-solution-document'),
  false
);

const spacedDocument = {
  ...validRequest('build.evaluate.cover'),
  solutionDocument: 'ctk3_test with-space'
};
assert.equal(
  optionValue(buildV2CommandArguments(spacedDocument), '--solution-document'),
  'ctk3_test with-space'
);
assert.match(buildV2Command(spacedDocument), /--solution-document "ctk3_test with-space"/u);
assert.deepEqual(
  buildV2RequestForDesktop(spacedDocument, 'en').arguments,
  buildV2CommandArguments(spacedDocument)
);

function validRequest(capability: BuildV2Capability): BuildV2Request {
  return {
    ...createDefaultBuildV2Request(),
    capability,
    objective: buildV2DefaultObjective(capability),
    solutionDocument: 'ctk3_test',
    pinSolutionDocument: capability === 'build.pinned-minimals' ? 'ctk3_selected' : '',
    queue: 'I',
    workers: 1
  };
}

function commandPath(capability: BuildV2Capability): string {
  return capability.startsWith('build.evaluate.')
    ? `build evaluate ${capability.slice('build.evaluate.'.length)}`
    : `build ${capability.slice('build.'.length)}`;
}

function optionValue(arguments_: readonly string[], option: string): string | undefined {
  const index = arguments_.indexOf(option);
  return index < 0 ? undefined : arguments_[index + 1];
}

assert.equal(BUILD_V2_CAPABILITIES.length, 7);
for (const retired of ['build.setup', 'build.congruent', 'build.congruent-cover',
  'build.setup-cover', 'build.setup-cover-percent', 'build.setup-cover-score']) {
  const capability = retired as BuildV2Capability;
  assert.equal(BUILD_V2_CAPABILITIES.includes(capability), false);
  assert.throws(() => buildV2SourceKind(capability), /unknown Build v2 capability/u);
  assert.throws(() => buildV2CommandArguments({ ...createDefaultBuildV2Request(), capability }));
}
assert.deepEqual(buildV2AllowedObjectives('build.cover'), [
  'min-cover',
  'max-probability-minimum'
]);
console.log(JSON.stringify({ build_v2_capabilities: BUILD_V2_CAPABILITIES.length, finite_memory_option: 'rejected' }));

const changedTargetCatalog = updateBuildV2Draft(fullSourcePinned, { capability: 'build.evaluate.minimals' });
assert.equal(changedTargetCatalog.pinSolutionDocument, '');
assert.equal(updateBuildV2Draft(fullSourcePinned, { workers: 2 }).pinSolutionDocument, 'ctk3_selected');
