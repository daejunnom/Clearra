import assert from 'node:assert/strict';

import { mergeNativeSearchProgress } from '../src/lib/workspace/workspaceNativeSearchProgress.ts';
import {
  buildWorkspaceProgressModel,
  workspaceActiveWorkerCount,
  workspaceWorkerCapacity,
  type WorkspaceProgressInput
} from '../src/lib/workspace/workspaceProgressModel.ts';

function input(
  profile: WorkspaceProgressInput['profile'],
  telemetry: NonNullable<WorkspaceProgressInput['telemetry']>,
  mode: WorkspaceProgressInput['mode'] = 'default'
): WorkspaceProgressInput {
  return {
    profile,
    mode,
    status: 'running',
    progressLabel: '',
    progressDone: 0,
    progressTotal: 0,
    telemetry
  };
}

function telemetry(
  overrides: Partial<NonNullable<WorkspaceProgressInput['telemetry']>> = {}
): NonNullable<WorkspaceProgressInput['telemetry']> {
  return {
    phase: 'searching',
    producer_complete: false,
    geometry_nodes: 10,
    candidates_emitted: 1,
    geometry_family_count: null,
    candidates_verified: 0,
    producer_build_nodes: 0,
    producer_coverage_checks: 0,
    build_nodes: 0,
    coverage_checks: 0,
    ready_workers: 1,
    active_workers: 0,
    worker_count: 1,
    oldest_batch_ms: 0,
    pass_index: 0,
    pass_count: 1,
    layer_index: 0,
    layer_count: 0,
    layer_done: 0,
    layer_total: 0,
    availability: telemetryFlags(true),
    exactness: telemetryFlags(true),
    ...overrides
  };
}

function telemetryFlags(value: boolean) {
  return {
    geometry_nodes: value,
    candidates_emitted: value,
    geometry_family_count: value,
    candidates_verified: value,
    producer_build_nodes: value,
    producer_coverage_checks: value,
    build_nodes: value,
    coverage_checks: value,
    ready_workers: value,
    active_workers: value,
    worker_count: value,
    oldest_batch_ms: value,
    pass_index: value,
    pass_count: value,
    layer_index: value,
    layer_count: value,
    layer_done: value,
    layer_total: value
  };
}

const producing = buildWorkspaceProgressModel(input('pc', telemetry()));
assert.equal(producing.stages.find((stage) => stage.id === 'geometry')?.status, 'running');
assert.equal(producing.stages.find((stage) => stage.id === 'verify')?.status, 'pending');

// Aggregate workers belong to the stable heading, not to one pipeline stage:
// Geometry and Build verification can be active at the same time.
for (const profile of ['pc', 'tiling', 'setup', 'build', 'build-100', 'damage', 'spin', 'ren'] as const) {
  const live = telemetry({ active_workers: 7, worker_count: 11, candidates_verified: 1 });
  const model = buildWorkspaceProgressModel(input(profile, live));
  assert.equal(
    model.stages.some((stage) => stage.metrics.some((metric) => metric.labelKey === 'progressMetricWorkers')),
    false,
    `${profile} must not duplicate aggregate worker counts inside a stage`
  );
  assert.equal(workspaceActiveWorkerCount(live, 'running'), 7);
  assert.equal(workspaceWorkerCapacity(live), 11);
  assert.equal(workspaceActiveWorkerCount(live, 'completed'), 0);
}

for (const candidatesEmitted of [0, 5]) {
  let previousNodes = 0;
  for (const geometryNodes of [10, 128, 1_024]) {
    const build = buildWorkspaceProgressModel(input('build', telemetry({
      geometry_nodes: geometryNodes,
      candidates_emitted: candidatesEmitted
    })));
    const geometry = build.stages.find((stage) => stage.id === 'geometry');
    const nodeMetric = geometry?.metrics.find((metric) => metric.labelKey === 'progressMetricNodes');
    assert.equal(geometry?.status, 'running');
    assert.equal(nodeMetric?.value, String(geometryNodes));
    assert.ok(Number(nodeMetric?.value) > previousNodes, 'build Geometry nodes must update even with unchanged candidate counts');
    previousNodes = geometryNodes;
  }
}

const verifying = buildWorkspaceProgressModel(
  input('pc', telemetry({ candidates_verified: 1, build_nodes: 12 }))
);
assert.equal(verifying.stages.find((stage) => stage.id === 'geometry')?.status, 'running');
assert.equal(verifying.stages.find((stage) => stage.id === 'verify')?.status, 'running');
assert.equal(
  verifying.stages.filter((stage) => stage.status === 'running').length,
  2
);
assert.equal(verifying.completedStages, 1);

const producerComplete = buildWorkspaceProgressModel(
  input(
    'pc',
    telemetry({
      producer_complete: true,
      candidates_emitted: 80,
      geometry_family_count: '80',
      candidates_verified: 1,
      build_nodes: 12
    })
  )
);
assert.equal(producerComplete.stages.find((stage) => stage.id === 'geometry')?.status, 'complete');
assert.equal(producerComplete.stages.find((stage) => stage.id === 'verify')?.status, 'running');

const producerDraining = buildWorkspaceProgressModel(
  input(
    'pc',
    telemetry({
      phase: 'draining',
      producer_complete: false,
      candidates_emitted: 80,
      candidates_verified: 1
    })
  )
);
assert.equal(producerDraining.stages.find((stage) => stage.id === 'geometry')?.status, 'running');
assert.equal(producerDraining.stages.find((stage) => stage.id === 'verify')?.status, 'running');

const buildNodeOnly = buildWorkspaceProgressModel(input('build', telemetry({ producer_build_nodes: 42 })));
assert.equal(buildNodeOnly.stages.find((stage) => stage.id === 'geometry')?.status, 'running');
assert.equal(buildNodeOnly.stages.find((stage) => stage.id === 'verify')?.status, 'running');
assert.equal(buildNodeOnly.completedStages, 1);

for (const profile of ['pc', 'build'] as const) {
  const producerChecks = buildWorkspaceProgressModel(input(profile,
    telemetry({ producer_coverage_checks: 123, coverage_checks: 0 })));
  assert.equal(producerChecks.stages.find(stage => stage.id === 'verify')?.status, 'running');
  assert.equal(producerChecks.stages.find(stage => stage.id === 'verify')?.metrics
    .find(metric => metric.labelKey === 'progressMetricChecks')?.value, '123');
  const workerChecks = buildWorkspaceProgressModel(input(profile,
    telemetry({ producer_coverage_checks: 123, coverage_checks: 456 })));
  assert.equal(workerChecks.stages.find(stage => stage.id === 'verify')?.metrics
    .find(metric => metric.labelKey === 'progressMetricChecks')?.value, '456');
}

for (const label of [
  'execution-score', 'execution-coverage', 'execution-replay', 'setup-score-reduction',
  'pc-score-minimals-finalize', 'build-minimals-finalize', 'build-score-minimals-finalize',
  'spin-structure-cover-minimals-finalize', 'recovery-minimum', 'setup-finalize',
  'result-projection', 'result-publish', 'cover-minimum'
]) {
  const progress = mergeNativeSearchProgress(telemetry(), label, 37, 100);
  assert.ok(progress);
  const finalizing = buildWorkspaceProgressModel({ ...input('pc', progress),
    progressLabel: label, progressDone: 37, progressTotal: 100 });
  assert.equal(finalizing.stages.find(stage => stage.id === 'finalize')?.status, 'running');
  assert.equal(finalizing.stages.find(stage => stage.id === 'finalize')?.done, '37');
  assert.equal(finalizing.stages.find(stage => stage.id === 'finalize')?.total, '100');
  const saturated = buildWorkspaceProgressModel({ ...input('pc', progress),
    progressLabel: label, progressDone: 0xffff_ffff, progressTotal: 0xffff_ffff });
  assert.equal(saturated.stages.find(stage => stage.id === 'finalize')?.done, null);
  assert.equal(saturated.stages.find(stage => stage.id === 'finalize')?.total, null);
  const setupFinalizing = buildWorkspaceProgressModel({ ...input('setup', progress),
    progressLabel: label, progressDone: 37, progressTotal: 100 });
  assert.equal(setupFinalizing.stages.find(stage => stage.id === 'finalize')?.done, '37');
  assert.equal(setupFinalizing.stages.find(stage => stage.id === 'finalize')?.total, '100');
}

// The Desktop bridge delivers each counter as a separate, bounded scalar
// event. A published snapshot must keep the earlier active stage's evidence.
let native = mergeNativeSearchProgress(null, 'build-geometry', 1_024, 0);
native = mergeNativeSearchProgress(native, 'build-candidates', 12, 0);
native = mergeNativeSearchProgress(native, 'build-verification', 31, 0);
assert.ok(native);
assert.equal(mergeNativeSearchProgress(native, 'build-geometry', 1_024, 0), native);
assert.equal(mergeNativeSearchProgress(native, 'build-verification', 31, 0), native);
const nativeInput = input('build', native);
const nativeBuild = buildWorkspaceProgressModel(nativeInput);
assert.deepEqual(nativeBuild.stages.map((stage) => stage.status), ['complete', 'running', 'running', 'pending']);
assert.equal(nativeBuild.stages[1].metrics.find((metric) => metric.labelKey === 'progressMetricNodes')?.value, '1024');
assert.equal(nativeBuild.stages[1].done, '12');
assert.equal(nativeBuild.stages[2].done, '31');
assert.equal(nativeBuild.stages[2].total, null);
assert.equal(workspaceActiveWorkerCount(native, 'running'), null);
assert.deepEqual(buildWorkspaceProgressModel({ ...nativeInput, status: 'cancelled' }).stages.map((stage) => stage.status),
  ['complete', 'stopped', 'stopped', 'pending']);
const postprocessing = mergeNativeSearchProgress(native, 'postprocess', 0, 1);
assert.ok(postprocessing);
assert.equal(mergeNativeSearchProgress(postprocessing, 'build-verification', 41, 0), postprocessing);
assert.deepEqual(buildWorkspaceProgressModel(input('build', postprocessing)).stages.map((stage) => stage.status),
  ['complete', 'complete', 'complete', 'running']);

const nextJob = mergeNativeSearchProgress(null, 'geometry', 0xffff_ffff, 0);
assert.ok(nextJob);
assert.equal(nextJob.availability.build_nodes, false);
assert.equal(buildWorkspaceProgressModel(input('pc', nextJob)).stages[1].done, '≈4294967295');
const materializedBuildUp = mergeNativeSearchProgress(null, 'buildup', 8, 16);
assert.ok(materializedBuildUp);
const knownVerification = buildWorkspaceProgressModel(input('pc', materializedBuildUp));
assert.equal(knownVerification.stages[2].done, '8');
assert.equal(knownVerification.stages[2].total, '16');
assert.equal(knownVerification.completedStages, 1);
const scalarInput: WorkspaceProgressInput = { ...nativeInput, telemetry: null,
  progressLabel: 'build-geometry', progressDone: 1_024, progressTotal: 0 };
const coarseGeometry = buildWorkspaceProgressModel(scalarInput);
assert.deepEqual(coarseGeometry.stages.map((stage) => stage.status), ['complete', 'running', 'pending', 'pending']);
assert.equal(coarseGeometry.stages[1].total, null);
const coarseSetup = buildWorkspaceProgressModel({ ...scalarInput, profile: 'setup', progressLabel: 'setup-coverage' });
assert.deepEqual(coarseSetup.stages.map((stage) => stage.status), ['complete', 'complete', 'complete', 'running', 'pending']);

let nativeSetup: ReturnType<typeof mergeNativeSearchProgress> = null;
for (const [label, expected] of [
  ['setup-geometry', ['complete', 'running', 'pending', 'pending', 'pending']],
  ['setup-graph', ['complete', 'complete', 'running', 'pending', 'pending']],
  ['setup-coverage', ['complete', 'complete', 'complete', 'running', 'pending']],
  ['setup-finalize', ['complete', 'complete', 'complete', 'complete', 'running']]
] as const) {
  nativeSetup = mergeNativeSearchProgress(nativeSetup, label, 1, 4);
  assert.ok(nativeSetup);
  const model = buildWorkspaceProgressModel(input('setup', nativeSetup));
  assert.deepEqual(model.stages.map(stage => stage.status), expected);
  assert.equal(nativeSetup.availability.geometry_nodes, false,
    'coarse setup stage counts must never become Geometry node counts');
}

const forwardPatterns = mergeNativeSearchProgress(null, 'forward-search-patterns', 3, 20);
const forwardStates = mergeNativeSearchProgress(forwardPatterns, 'forward-search', 120, 0);
assert.ok(forwardStates);
const forwardProjection = buildWorkspaceProgressModel(input('spin', forwardStates));
assert.equal(forwardProjection.stages.find(stage => stage.id === 'patterns')?.done, '3');
assert.equal(forwardProjection.stages.find(stage => stage.id === 'patterns')?.total, '20');
assert.equal(forwardProjection.stages.find(stage => stage.id === 'forward')?.metrics
  .find(metric => metric.labelKey === 'progressMetricStates')?.value, '120');
const unknownForwardTotal = mergeNativeSearchProgress(null, 'forward-search-patterns', 3, 0);
assert.ok(unknownForwardTotal);
assert.equal(unknownForwardTotal.availability.pass_count, false);

const tiling = buildWorkspaceProgressModel(
  input('tiling', telemetry({ candidates_emitted: 20 }))
);
assert.equal(tiling.stages.some((stage) => stage.id === 'verify'), false);
assert.equal(tiling.stages.find((stage) => stage.id === 'geometry')?.status, 'running');

const tilingComplete = buildWorkspaceProgressModel(
  input(
    'tiling',
    telemetry({
      producer_complete: true,
      candidates_emitted: 20,
      geometry_family_count: '20'
    })
  )
);
assert.equal(tilingComplete.stages.find((stage) => stage.id === 'geometry')?.status, 'complete');
assert.equal(tilingComplete.stages.find((stage) => stage.id === 'finalize')?.status, 'pending');

const tilingFinalizing = buildWorkspaceProgressModel(
  input(
    'tiling',
    telemetry({
      phase: 'postprocessing',
      producer_complete: false,
      candidates_emitted: 20,
      geometry_family_count: '20'
    })
  )
);
assert.equal(tilingFinalizing.stages.find((stage) => stage.id === 'geometry')?.status, 'complete');
assert.equal(tilingFinalizing.stages.find((stage) => stage.id === 'finalize')?.status, 'running');

const setupGeometry = buildWorkspaceProgressModel(
  input(
    'setup',
    telemetry({
      candidates_emitted: 0,
      geometry_family_count: '80',
      pass_index: 0,
      pass_count: 4
    })
  )
);
assert.equal(setupGeometry.stages.find((stage) => stage.id === 'geometry')?.status, 'running');
assert.equal(setupGeometry.stages.find((stage) => stage.id === 'graph')?.status, 'pending');

const setupPartialBuild = buildWorkspaceProgressModel(
  input(
    'setup',
    telemetry({
      candidates_emitted: 0,
      geometry_family_count: '80',
      producer_build_nodes: 1_024,
      pass_index: 1,
      pass_count: 4,
      layer_index: 2,
      layer_count: 5,
      layer_done: 37,
      layer_total: 120
    })
  )
);
const partialBuildGraph = setupPartialBuild.stages.find((stage) => stage.id === 'graph');
assert.equal(setupPartialBuild.stages.find((stage) => stage.id === 'geometry')?.status, 'complete');
assert.equal(partialBuildGraph?.status, 'running');
assert.equal(partialBuildGraph?.done, '37');
assert.equal(partialBuildGraph?.total, '120');

const setupDispatch = buildWorkspaceProgressModel(
  input(
    'setup',
    telemetry({
      candidates_emitted: 1,
      geometry_family_count: '80',
      producer_build_nodes: 1_024,
      pass_index: 3,
      pass_count: 4
    })
  )
);
assert.equal(setupDispatch.stages.find((stage) => stage.id === 'graph')?.status, 'complete');
assert.equal(setupDispatch.stages.find((stage) => stage.id === 'tasks')?.status, 'running');

const setupFinalizing = buildWorkspaceProgressModel(
  input(
    'setup',
    telemetry({
      phase: 'merging',
      producer_complete: false,
      pass_index: 3,
      pass_count: 4
    })
  )
);
assert.equal(setupFinalizing.stages.find((stage) => stage.id === 'geometry')?.status, 'complete');
assert.equal(setupFinalizing.stages.find((stage) => stage.id === 'graph')?.status, 'complete');
assert.equal(setupFinalizing.stages.find((stage) => stage.id === 'tasks')?.status, 'complete');
assert.equal(setupFinalizing.stages.find((stage) => stage.id === 'finalize')?.status, 'running');

const minimumCoverPostprocess = buildWorkspaceProgressModel(
  input(
    'pc',
    telemetry({
      phase: 'postprocessing',
      producer_complete: true,
      candidates_emitted: 80,
      geometry_family_count: '80',
      candidates_verified: 80
    }),
    'pc-minimum-cover'
  )
);
assert.equal(minimumCoverPostprocess.stages.find((stage) => stage.id === 'verify')?.status, 'complete');
assert.equal(minimumCoverPostprocess.stages.find((stage) => stage.id === 'finalize')?.status, 'running');
assert.equal(
  minimumCoverPostprocess.stages.find((stage) => stage.id === 'finalize')?.labelKey,
  'progressStageMinimumCover'
);

const scoreMerge = buildWorkspaceProgressModel(
  input(
    'pc',
    telemetry({ phase: 'merging', producer_complete: true, candidates_verified: 80 }),
    'pc-score'
  )
);
assert.equal(scoreMerge.stages.find((stage) => stage.id === 'finalize')?.status, 'running');
assert.equal(
  scoreMerge.stages.find((stage) => stage.id === 'finalize')?.labelKey,
  'progressStageScore'
);

const setupPostprocess = buildWorkspaceProgressModel(
  input(
    'setup',
    telemetry({ phase: 'postprocessing', producer_complete: true, pass_index: 3, pass_count: 4 }),
    'setup-qb'
  )
);
assert.equal(setupPostprocess.stages.find((stage) => stage.id === 'tasks')?.status, 'complete');
assert.equal(setupPostprocess.stages.find((stage) => stage.id === 'finalize')?.status, 'running');

const buildSpinPostprocess = buildWorkspaceProgressModel(
  input(
    'build',
    telemetry({ phase: 'postprocessing', producer_complete: true, candidates_verified: 12 }),
    'build-spin'
  )
);
assert.equal(buildSpinPostprocess.stages.find((stage) => stage.id === 'verify')?.status, 'complete');
assert.equal(
  buildSpinPostprocess.stages.find((stage) => stage.id === 'finalize')?.labelKey,
  'progressStageSpinCoverage'
);

const damagePostprocess = buildWorkspaceProgressModel(
  input(
    'damage',
    telemetry({ phase: 'postprocessing', producer_complete: true }),
    'damage-at-least'
  )
);
assert.equal(damagePostprocess.stages.find((stage) => stage.id === 'forward')?.status, 'complete');
assert.equal(damagePostprocess.stages.find((stage) => stage.id === 'classify')?.status, 'running');

const spinPostprocess = buildWorkspaceProgressModel(
  input('spin', telemetry({ phase: 'postprocessing', producer_complete: true }), 'spin')
);
assert.equal(spinPostprocess.stages.find((stage) => stage.id === 'forward')?.status, 'complete');
assert.equal(spinPostprocess.stages.find((stage) => stage.id === 'classify')?.status, 'running');

const serialScorePostprocess = buildWorkspaceProgressModel({
  profile: 'pc',
  mode: 'pc-score',
  status: 'running',
  progressLabel: 'postprocess',
  progressDone: 0,
  progressTotal: 1,
  telemetry: null
});
assert.equal(serialScorePostprocess.stages.find((stage) => stage.id === 'verify')?.status, 'complete');
assert.equal(serialScorePostprocess.stages.find((stage) => stage.id === 'finalize')?.status, 'running');

const serialMinimumCoverFinalize = buildWorkspaceProgressModel({
  profile: 'pc',
  mode: 'pc-minimum-cover',
  status: 'running',
  progressLabel: 'pc-minimals-finalize',
  progressDone: 0,
  progressTotal: 1,
  telemetry: null
});
assert.equal(
  serialMinimumCoverFinalize.stages.find((stage) => stage.id === 'geometry')?.status,
  'complete'
);
assert.equal(
  serialMinimumCoverFinalize.stages.find((stage) => stage.id === 'verify')?.status,
  'complete'
);
assert.equal(
  serialMinimumCoverFinalize.stages.find((stage) => stage.id === 'finalize')?.status,
  'running'
);
assert.equal(
  serialMinimumCoverFinalize.stages.find((stage) => stage.id === 'finalize')?.labelKey,
  'progressStageMinimumCover'
);

const computing = mergeNativeSearchProgress(forwardStates, 'forward-search-workers', 5, 9);
assert.equal(workspaceActiveWorkerCount(computing, 'running'), 5);
assert.equal(workspaceWorkerCapacity(computing), 9);
assert.equal(computing?.geometry_nodes, 120);
assert.equal(computing?.pass_index, 3);
assert.equal(mergeNativeSearchProgress(computing, 'forward-search-workers', 10, 9), computing);
const draining = mergeNativeSearchProgress(computing, 'forward-search-workers', 1, 9);
assert.equal(workspaceActiveWorkerCount(draining, 'running'), 1);
assert.equal(workspaceActiveWorkerCount(draining, 'completed'), 0);
assert.equal(workspaceWorkerCapacity(draining), 9);

// A common field is proved by all roots together. The single layer is not a
// completed queue, and reaching producer EOF does not mean all workers are idle.
const fieldRoots = telemetry({
  execution_mode: 'distributed', phase: 'draining', layer_count: 1,
  layer_done: 30, layer_total: 40, geometry_nodes: 200, active_workers: 3, worker_count: 9
});
const fieldProgress = buildWorkspaceProgressModel(input('build-100', fieldRoots));
assert.deepEqual(fieldProgress.stages.map(({ id, status }) => [id, status]), [
  ['prepare', 'complete'], ['forward', 'running'], ['finalize', 'pending']
]);
assert.equal(fieldProgress.stages[1].done, '30');
assert.equal(fieldProgress.stages[1].total, '40');
assert.equal(fieldProgress.stages[1].percent, 75);
assert.equal(fieldProgress.stages[1].metrics.find(metric => metric.labelKey === 'progressMetricStates')?.value, '200');
assert.equal(workspaceActiveWorkerCount(fieldRoots, 'running'), 3);
const fieldMerge = buildWorkspaceProgressModel(input('build-100', {
  ...fieldRoots, producer_complete: true, phase: 'merging', layer_done: 40, active_workers: 0
}));
assert.equal(fieldMerge.stages[1].status, 'complete');
assert.equal(fieldMerge.stages[2].status, 'running');
assert.equal(fieldMerge.stages[2].labelKey, 'progressStageAggregate');
const fieldNative = buildWorkspaceProgressModel(input('build-100', computing!));
assert.equal(fieldNative.stages[1].done, '120');
assert.equal(fieldNative.stages[1].total, null);
assert.equal(fieldNative.stages[1].percent, null);
