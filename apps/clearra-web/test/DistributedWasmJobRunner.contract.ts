// SRP rationale: these contracts have one change reason: the distributed product
// coordinator's lifecycle against controlled workers. Scheduling, telemetry, cancellation,
// and completion assertions protect the same job/lease transition contract;
// mathematical solver and durable-journal correctness are tested by their owners.
import assert from 'node:assert/strict';

import type { ClearraWasmWorkerEvent } from '@clearra/ui/wasm';
import { workspaceProgressDetail } from '../../../packages/clearra-ui/src/lib/workspace/workspaceI18n.ts';
import { buildWorkspaceProgressModel } from '../../../packages/clearra-ui/src/lib/workspace/workspaceProgressModel.ts';

import type { ClearraVerifierPoolProgress } from '../src/workers/ClearraVerifierPool.ts';
import { DistributedWasmJobRunner, distributedCandidateBatchSize, minimumManagerTopology, type MinimumManagerPolicy } from '../src/workers/DistributedWasmJobRunner.ts';
import { ClearraProductJobRunner } from '../src/workers/ClearraProductJobRunner.ts';
import {
  SharedExecutionAvailabilityError,
  SharedExecutionResourceAuthority,
  type SharedExecutionResourceLease
} from '../src/workers/SharedExecutionResourceAuthority.ts';
import {
  normalizeWasmU32,
  type ClearraDistributedPlan,
  type ClearraWasmModule
} from '../src/workers/clearraWasmRuntime.ts';

const completedProgress: ClearraVerifierPoolProgress = {
  geometryNodes: 23,
  candidatesVerified: 12,
  buildNodes: 34,
  coverageChecks: 56,
  availability: verifierFlags(true),
  exactness: verifierFlags(true),
  readyWorkers: 1,
  activeWorkers: 1,
  workerCount: 1,
  oldestBatchMs: 78
};
const emptyProgress: ClearraVerifierPoolProgress = {
  geometryNodes: 0,
  candidatesVerified: 0,
  buildNodes: 0,
  coverageChecks: 0,
  availability: verifierFlags(false),
  exactness: verifierFlags(false),
  readyWorkers: 0,
  activeWorkers: 0,
  workerCount: 0,
  oldestBatchMs: 0
};
let poolFinished = false;
const pool = {
  beginTransportProfile() {},
  finishTransportProfile() { return { schema: 'clearra.verifier-transport-profile.v1', timings: {} }; },
  async initialize() {},
  async enqueue() {},
  async enqueueFromSource(takeTask: () => ArrayBuffer | null | Promise<ArrayBuffer | null>, consume: (receipt: ArrayBuffer) => void | Promise<void>) {
    const task = await takeTask();
    if (task === null) return false;
    await (this.enqueue as (task: ArrayBuffer, consume: (receipt: ArrayBuffer) => void | Promise<void>) => Promise<void>)(task, consume);
    return true;
  },
  async waitForIdle() {},
  async finish() {
    poolFinished = true;
    return 1;
  },
  progressSnapshot() {
    return poolFinished ? emptyProgress : completedProgress;
  },
  cancel() {}
};

let workersUsed = 0;
const distributedProducerCalls: Array<{ workBudget: number; batchSize: number }> = [];
const wasm = {
  compiled_module: () => ({}) as WebAssembly.Module,
  distributed_produce: (workBudget: number, batchSize: number) => {
    distributedProducerCalls.push({ workBudget, batchSize });
    return { status: 'completed' as const };
  },
  distributed_progress: () => ({
    geometryNodes: 1,
    candidateCount: 2,
    candidateFamilyCount: '3',
    buildNodes: 4,
    coverageChecks: 5,
    passIndex: 1,
    passCount: 1,
    layerIndex: 0,
    layerCount: 0,
    layerDone: 0,
    layerTotal: 0,
    availability: coreFlags(true),
    exactness: coreFlags(true)
  }),
  distributed_finish: (jobId: number, count: number) => {
    workersUsed = count;
    return JSON.stringify([
      {
        schema_version: 1,
        runtime: 'clearra-wasm',
        event: 'failed',
        job_id: jobId,
        diagnostics: { diagnostics: [] }
      }
    ]);
  },
  distributed_merge_partial() {},
  distributed_cancel() {},
  distributed_reset() {}
} as unknown as ClearraWasmModule;
const plan: ClearraDistributedPlan = {
  mode: 'cpu-multi',
  workerCount: 2,
  requestedBackend: 'cpu',
  selectedBackend: 'wasm-cpu',
  fallbackUsed: false,
  fallbackReason: null,
  workerInitialization: new ArrayBuffer(0),
  deferredInitialization: false,
  verificationRequired: true,
  tilingGeometryParallel: false
};
const events: ClearraWasmWorkerEvent[] = [];

await new DistributedWasmJobRunner(
  wasm,
  41,
  'merging-progress-owner',
  {
    logicalProcessorCount: 2,
    webGpuAvailable: false,
    crossOriginIsolated: false,
    transferByteCap: 32 * 1024 * 1024
  },
  pool as never
).run(
  'clearra pc minimals --lines 4 --backend cpu --workers 2',
  plan,
  (event) => events.push(event)
);

const distributedSearching = events.find(
  (event) => event.event === 'progress' && event.progress.telemetry?.phase === 'searching'
);
assert.ok(distributedSearching && distributedSearching.event === 'progress');
assert.equal(
  distributedSearching.progress.telemetry?.execution_mode,
  'distributed',
  'distributed search progress must identify its execution mode for the shared UI watchdog'
);

const merging = events.find(
  (event) => event.event === 'progress' && event.progress.telemetry?.phase === 'merging'
);
assert.ok(merging && merging.event === 'progress');
assert.equal(merging.progress.telemetry?.candidates_verified, 12);
assert.equal(merging.progress.telemetry?.build_nodes, 34);
assert.equal(merging.progress.telemetry?.coverage_checks, 56);
assert.equal(merging.progress.telemetry?.availability.candidates_verified, true);
assert.equal(merging.progress.telemetry?.exactness.candidates_verified, true);
assert.equal(merging.progress.telemetry?.active_workers, 1);
assert.equal(merging.progress.telemetry?.worker_count, 2);
assert.equal(workersUsed, 2);
assert.deepEqual(
  distributedProducerCalls,
  [{ workBudget: 2_048, batchSize: 2_048 }],
  'the browser coordinator must return to the host between bounded geometry slices'
);

// PC-root distribution has a control-only source coordinator. An explicitly
// admitted N-worker topology initializes N compute workers and reports stable
// capacity even when ready-first completion only finishes a smaller subset.
// The source loop must not consume or add a compute slot in either case.
for (const { requested, finished } of [{ requested: 2, finished: 2 }, { requested: 8, finished: 1 }]) {
  const initializedWorkerCounts: number[] = [];
  const rootBatchSizes: number[] = [];
  const rootEvents: ClearraWasmWorkerEvent[] = [];
  let rootWorkersUsed = 0;
  const rootProgress: ClearraVerifierPoolProgress = {
    ...completedProgress,
    readyWorkers: finished,
    activeWorkers: finished,
    workerCount: requested
  };
  await new DistributedWasmJobRunner({
    ...wasm,
    distributed_progress: () => ({
      ...wasm.distributed_progress(),
      candidateFamilyCount: '140'
    }),
    distributed_produce: (_workBudget: number, batchSize: number) => {
      rootBatchSizes.push(batchSize);
      return { status: 'completed' as const };
    },
    distributed_finish: (jobId: number, count: number) => {
      rootWorkersUsed = count;
      return JSON.stringify([{
        schema_version: 1,
        runtime: 'clearra-wasm',
        event: 'failed',
        job_id: jobId,
        diagnostics: { diagnostics: [] }
      }]);
    }
  } as ClearraWasmModule, 415, 'pc-root-control-only-source', {
    logicalProcessorCount: requested,
    webGpuAvailable: false,
    crossOriginIsolated: false,
    transferByteCap: 32 * 1024 * 1024
  }, {
    ...pool,
    async initialize(_initialization: unknown, workerCount: number) {
      initializedWorkerCounts.push(workerCount);
    },
    async finish(_consumePartial: unknown, options?: { readySubset?: boolean }) {
      assert.equal(options?.readySubset, true);
      return finished;
    },
    progressSnapshot: () => rootProgress
  } as never).run(
    `clearra pc --lines 4 --count unique --workers ${requested}`,
    { ...plan, workerCount: requested, rootTaskParallel: true },
    (event) => rootEvents.push(event)
  );
  assert.deepEqual(initializedWorkerCounts, [requested]);
  assert.deepEqual(
    rootBatchSizes,
    [5],
    'large root families retain the measured five-root work-stealing ceiling'
  );
  assert.equal(rootWorkersUsed, finished, 'the control-only source must not add a finished compute worker');
  const rootSearching = rootEvents.find((event) => event.event === 'progress' &&
    event.progress.telemetry?.phase === 'searching' &&
    event.progress.telemetry.active_workers === finished);
  assert.ok(rootSearching && rootSearching.event === 'progress', 'root-task telemetry reports actual active compute workers');
  assert.equal(rootSearching.progress.telemetry?.worker_count, requested);
  assert.equal(rootSearching.progress.telemetry?.geometry_family_count, null,
    'the known count of roots is not a concrete candidate denominator');
  assert.equal(rootSearching.progress.telemetry?.availability.coverage_checks, false,
    'completed roots are not candidate coverage checks');
  const rootDraining = rootEvents.find((event) => event.event === 'progress' &&
    event.progress.telemetry?.phase === 'draining');
  assert.ok(rootDraining && rootDraining.event === 'progress');
  assert.equal(rootDraining.progress.telemetry?.producer_complete, false,
    'issuing every root does not complete the Geometry still running in those roots');
  const rootMerging = rootEvents.find((event) => event.event === 'progress' &&
    event.progress.telemetry?.phase === 'merging');
  assert.ok(rootMerging && rootMerging.event === 'progress');
  assert.equal(rootMerging.progress.telemetry?.producer_complete, true);
  assert.equal(rootMerging.progress.telemetry?.worker_count, requested);
  assert.equal(rootMerging.progress.telemetry?.active_workers, 0,
    'the control-only source is never counted as active compute');
}

// A deferred Setup plan must keep its admitted capacity even when preparation
// exposes only one task. Its source still owns one compute slot; this does not
// turn that source into a control-only root coordinator or add an extra slot.
{
  const initializedWorkerCounts: number[] = [];
  const deferredEvents: ClearraWasmWorkerEvent[] = [];
  const prewarmed: number[] = [];
  let firstGrant: (() => void) | null = null;
  let producedBatch = false;
  let producedInitialization = false;
  let finishedWorkers = 0;
  await new DistributedWasmJobRunner({
    ...wasm,
    distributed_progress: () => ({
      ...wasm.distributed_progress(), candidateFamilyCount: '1'
    }),
    distributed_produce: () => {
      if (!producedInitialization) {
        assert.deepEqual(prewarmed, [7], 'WASM preparation must overlap the deferred Setup source');
        producedInitialization = true;
        return { status: 'initialization' as const, initialization: new ArrayBuffer(0) };
      }
      if (!producedBatch) {
        producedBatch = true;
        return { status: 'batch' as const, batch: new ArrayBuffer(1) };
      }
      return { status: 'completed' as const };
    },
    distributed_finish: (jobId: number, count: number) => {
      finishedWorkers = count;
      return wasm.distributed_finish(jobId, count);
    }
  } as ClearraWasmModule, 417, 'setup-deferred-admitted-capacity', {
    logicalProcessorCount: 8,
    webGpuAvailable: false,
    crossOriginIsolated: false,
    transferByteCap: 32 * 1024 * 1024
  }, {
    ...pool,
    observeFirstWork(observer: () => void) {
      firstGrant = observer;
      return () => { firstGrant = null; };
    },
    async enqueue() { firstGrant?.(); },
    async prewarm(count: number) {
      prewarmed.push(count);
      // Completing source work must never wait on a collective warmup.
      await new Promise<void>(() => {});
    },
    async initialize(_initialization: unknown, count: number) {
      initializedWorkerCounts.push(count);
    },
    async finish() { return 7; },
    progressSnapshot: () => ({ ...emptyProgress, readyWorkers: 7, workerCount: 7 })
  } as never).run('clearra setup --remaining I --workers 8 --use-all-cpu-threads', {
    ...plan, workerCount: 8, workerInitialization: null, deferredInitialization: true
  }, event => deferredEvents.push(event));
  assert.deepEqual(initializedWorkerCounts, [7]);
  assert.equal(finishedWorkers, 2, 'only the computing source and one verifier processed work');
  const searching = deferredEvents.find(event => event.event === 'progress' &&
    event.progress.telemetry?.phase === 'searching');
  assert.ok(searching && searching.event === 'progress');
  assert.equal(searching.progress.telemetry?.worker_count, 8);
}

// The tail policy counts roots already issued, not only the slower roots whose
// worker results have returned. Compact PC and Tiling expose different fields.
for (const testCase of [
  { name: 'PC root with in-flight work', root: true, tiling: false, geometry: 138, coverage: 0, expected: 1, workers: 2 },
  { name: 'Tiling root before issuance', root: true, tiling: true, geometry: 138, coverage: 0, expected: 5, workers: 2 },
  { name: 'Tiling root tail', root: true, tiling: true, geometry: 0, coverage: 138, expected: 1, workers: 2 },
  { name: 'Streaming verifier batching', root: false, tiling: false, geometry: 138, coverage: 0, expected: 18, workers: 3 }
]) {
  const sizes: number[] = [];
  await new DistributedWasmJobRunner({
    ...wasm,
    distributed_progress: () => ({
      ...wasm.distributed_progress(),
      geometryNodes: testCase.geometry,
      coverageChecks: testCase.coverage,
      candidateFamilyCount: '140'
    }),
    distributed_produce: (_budget: number, size: number) => {
      sizes.push(size);
      return { status: 'completed' as const };
    }
  } as ClearraWasmModule, 416, `batch-counter-${testCase.name}`, {
    logicalProcessorCount: testCase.workers,
    webGpuAvailable: false,
    crossOriginIsolated: false,
    transferByteCap: 32 * 1024 * 1024
  }, {
    ...pool,
    async finish() { return testCase.root ? testCase.workers : testCase.workers - 1; }
  } as never).run('clearra pc --lines 4 --count unique', {
    ...plan,
    workerCount: testCase.workers,
    rootTaskParallel: testCase.root,
    tilingGeometryParallel: testCase.tiling
  }, () => undefined);
  assert.deepEqual(sizes, [testCase.expected], testCase.name);
}

// Give ready PC verifiers individual priority roots for two waves. After
// that the steady-state journal ceiling and tail policy still apply.
{
  const sizes: number[] = [];
  const workers = 3;
  await new DistributedWasmJobRunner({
    ...wasm,
    distributed_progress: () => ({
      ...wasm.distributed_progress(), geometryNodes: sizes.length, candidateFamilyCount: '80'
    }),
    distributed_produce: (_budget: number, size: number) => {
      sizes.push(size);
      return sizes.length <= workers * 2
        ? { status: 'batch' as const, batch: new ArrayBuffer(0) }
        : { status: 'completed' as const };
    }
  } as ClearraWasmModule, 417, 'pc-root-priority', {
    logicalProcessorCount: workers, webGpuAvailable: false, crossOriginIsolated: false,
    transferByteCap: 32 * 1024 * 1024
  }, {
    ...pool,
    async finish() { return workers; }
  } as never).run('clearra pc --count unique', {
    ...plan, workerCount: workers, rootTaskParallel: true, workerInitialization: null
  }, () => undefined);
  assert.deepEqual(sizes, [1, 1, 1, 1, 1, 1, 5]);
}

// Draining and finalizing are distinct worker tasks: a finalizer wave can
// legitimately become busy after all candidate-consume leases have drained.
// Preserve that transition, and never count stale verifiers in coordinator merge.
{
  const lifecycleEvents: ClearraWasmWorkerEvent[] = [];
  let snapshot = { ...completedProgress, readyWorkers: 10, activeWorkers: 10, workerCount: 10 };
  let observeFinalizerWave!: () => void;
  const finalizerWaveObserved = new Promise<void>((resolve) => { observeFinalizerWave = resolve; });
  let timeout: ReturnType<typeof setTimeout> | undefined;
  const lifecycleRunner = new DistributedWasmJobRunner({
    ...wasm,
    distributed_produce: () => {
      snapshot = { ...snapshot, activeWorkers: 2 };
      return { status: 'completed' as const };
    }
  } as ClearraWasmModule, 412, 'finalizer-lifecycle-owner', {
    logicalProcessorCount: 12,
    webGpuAvailable: false,
    crossOriginIsolated: false,
    transferByteCap: 32 * 1024 * 1024
  }, {
    ...pool,
    async waitForIdle() { snapshot = { ...snapshot, activeWorkers: 0 }; },
    async finish() {
      snapshot = { ...snapshot, activeWorkers: 10 };
      await finalizerWaveObserved;
      // Deliberately leave the old pool snapshot busy. The runner must clear
      // finalizer activity at the completed ownership boundary before merging.
      return 10;
    },
    progressSnapshot: () => snapshot
  } as never);
  try {
    await Promise.race([
      lifecycleRunner.run(
        'clearra build-probability --patterns P7 --workers 11',
        { ...plan, workerCount: 11 },
        (event) => {
          lifecycleEvents.push(event);
          if (event.event === 'progress' && event.progress.telemetry?.phase === 'postprocessing' &&
            event.progress.telemetry.active_workers === 10) observeFinalizerWave();
        }
      ),
      new Promise<never>((_, reject) => {
        timeout = setTimeout(() => reject(new Error('finalizer lifecycle progress did not settle')), 2_000);
      })
    ]);
  } finally {
    if (timeout !== undefined) clearTimeout(timeout);
    lifecycleRunner.cancel();
  }
  const phaseCounts = lifecycleEvents.flatMap((event) =>
    event.event === 'progress' && event.progress.telemetry
      ? [[event.progress.telemetry.phase, event.progress.telemetry.active_workers]]
      : []
  );
  for (const expected of [['searching', 11], ['draining', 2], ['postprocessing', 0], ['postprocessing', 10], ['merging', 1]]) {
    assert.ok(phaseCounts.some((entry) => entry[0] === expected[0] && entry[1] === expected[1]),
      `worker lifecycle must report ${expected.join(':')}`);
  }
  assert.ok(lifecycleEvents.every((event) => event.event !== 'progress' ||
    event.progress.telemetry?.worker_count === 11), 'admitted maximum remains eleven across every phase');
}

// An exact long stream narrows only near EOF. Unknown or stale family
// metadata cannot turn into zero work or suppress a candidate.
for (const [emitted, expected] of [[0, 500], [5000, 500], [8000, 200], [9950, 64],
    [10000, 500], [Number.NaN, 500]] as const) {
  assert.equal(distributedCandidateBatchSize('10000', emitted, 5, 30, false), expected);
}
assert.equal(distributedCandidateBatchSize('10000', 9990, 1, 30, false), 2048);
assert.equal(distributedCandidateBatchSize(null, 9990, 5, 30, false), 1024);

const streamingProducerCalls: number[] = [];
await new DistributedWasmJobRunner(
  {
    ...wasm,
    distributed_progress: () => ({ ...wasm.distributed_progress(), candidateFamilyCount: null }),
    distributed_produce: (_workBudget: number, batchSize: number) => {
      streamingProducerCalls.push(batchSize);
      return { status: 'completed' as const };
    }
  } as ClearraWasmModule,
  410,
  'streaming-batch-owner',
  {
    logicalProcessorCount: 4,
    webGpuAvailable: false,
    crossOriginIsolated: false,
    transferByteCap: 32 * 1024 * 1024
  },
  { ...pool } as never
).run('clearra pc --lines 4 --workers 4', { ...plan, workerCount: 4 }, () => undefined);
assert.deepEqual(streamingProducerCalls, [64], 'unknown streaming Geometry must fill the first worker wave');

const streamingWaveBatchSizes: number[] = [];
await new DistributedWasmJobRunner({
  ...wasm,
  distributed_progress: () => ({ ...wasm.distributed_progress(), candidateFamilyCount: null }),
  distributed_produce: (_workBudget: number, batchSize: number) => {
    streamingWaveBatchSizes.push(batchSize);
    return streamingWaveBatchSizes.length <= 42
      ? { status: 'batch' as const, batch: new ArrayBuffer(0) }
      : { status: 'completed' as const };
  }
} as ClearraWasmModule, 411, 'eleven-worker-streaming-wave', {
  logicalProcessorCount: 12,
  webGpuAvailable: false,
  crossOriginIsolated: false,
  transferByteCap: 32 * 1024 * 1024
}, { ...pool } as never).run(
  'clearra pc --lines 4 --workers 11', { ...plan, workerCount: 11 }, () => undefined
);
assert.deepEqual(
  streamingWaveBatchSizes,
  [...Array(40).fill(64), 1_024, 1_024, 1_024],
  'ten verifiers share four modest startup waves, switching to large packets only after forty dispatches'
);

for (const initiallyKnown of [false, true]) {
  const knownFamilyBatchSizes: number[] = [];
  await new DistributedWasmJobRunner({
    ...wasm,
    distributed_progress: () => ({
      ...wasm.distributed_progress(),
      candidateFamilyCount: initiallyKnown || knownFamilyBatchSizes.length > 0 ? '2260' : null
    }),
    distributed_produce: (_workBudget: number, batchSize: number) => {
      knownFamilyBatchSizes.push(batchSize);
      return knownFamilyBatchSizes.length <= 42
        ? { status: 'batch' as const, batch: new ArrayBuffer(0) }
        : { status: 'completed' as const };
    }
  } as ClearraWasmModule, initiallyKnown ? 413 : 412, `known-family-${initiallyKnown}`, {
    logicalProcessorCount: 12,
    webGpuAvailable: false,
    crossOriginIsolated: false,
    transferByteCap: 32 * 1024 * 1024
  }, { ...pool } as never).run(
    'clearra build-probability --height 4 --patterns P7 --workers 11',
    { ...plan, workerCount: 11 },
    () => undefined
  );
  assert.deepEqual(
    knownFamilyBatchSizes,
    [initiallyKnown ? 57 : 64, ...Array(42).fill(57)],
    'an exact 2,260-candidate family immediately uses its balanced 57-item cap regardless of the streaming threshold'
  );
}

const progressiveInitializationGate = new Promise<void>(() => undefined);
let observeProgressiveEnqueue: () => void = () => undefined;
const progressiveEnqueueObserved = new Promise<void>((resolve) => {
  observeProgressiveEnqueue = resolve;
});
let progressiveProducerStep = 0;
const progressivePool = {
  initialize() {
    return progressiveInitializationGate;
  },
  async enqueue() {
    observeProgressiveEnqueue();
  },
  async waitForIdle() {},
  async finish(
    _consumePartial: (partial: ArrayBuffer) => void,
    options?: { readySubset?: boolean }
  ) {
    assert.equal(
      options?.readySubset,
      true,
      'producer completion must finish the ready verifier subset'
    );
    return 1;
  },
  progressSnapshot() {
    return completedProgress;
  },
  cancel() {}
};
const progressiveWasm = {
  ...wasm,
  distributed_produce() {
    progressiveProducerStep += 1;
    return progressiveProducerStep === 1
      ? { status: 'batch' as const, batch: new ArrayBuffer(0) }
      : { status: 'completed' as const };
  }
} as unknown as ClearraWasmModule;

let committedCatalogResult = false;
let catalogProduceCalls = 0;
let catalogResultWaits = 0;
const catalogBackpressurePool = {
  ...progressivePool,
  async initialize() {},
  async enqueue() {},
  async waitForTaskProgress() {
    catalogResultWaits += 1;
    assert.equal(catalogProduceCalls, 2, 'the producer must not spin while its result is pending');
    // A durable commit can be delivered by a different task source.
    await new Promise<void>(resolve => setTimeout(resolve, 0));
    assert.equal(catalogProduceCalls, 2);
    committedCatalogResult = true;
  }
};
const catalogBackpressureWasm = {
  ...wasm,
  distributed_produce() {
    catalogProduceCalls += 1;
    if (catalogProduceCalls === 1) return { status: 'batch' as const, batch: new ArrayBuffer(0) };
    if (!committedCatalogResult) return { status: 'pending' as const, waitingForResults: true };
    return { status: 'completed' as const };
  }
} as unknown as ClearraWasmModule;
await new DistributedWasmJobRunner(
  catalogBackpressureWasm, 43, 'catalog-backpressure-owner', {
    logicalProcessorCount: 2,
    webGpuAvailable: false,
    crossOriginIsolated: false,
    transferByteCap: 32 * 1024 * 1024
  },
  catalogBackpressurePool as never
).run('clearra recovery build --workers 2', plan, () => undefined);
assert.equal(catalogResultWaits, 1, 'catalog backpressure suspends on an actual result');
assert.equal(catalogProduceCalls, 3, 'the result resumes the existing producer exactly once');
const progressiveRun = new DistributedWasmJobRunner(
  progressiveWasm,
  42,
  'progressive-initialization-owner',
  {
    logicalProcessorCount: 2,
    webGpuAvailable: false,
    crossOriginIsolated: false,
    transferByteCap: 32 * 1024 * 1024
  },
  progressivePool as never
).run(
  'clearra pc --lines 4 --backend cpu --workers 2',
  plan,
  () => undefined
);
let progressiveEnqueueTimeout: ReturnType<typeof setTimeout> | undefined;
try {
  await Promise.race([
    progressiveEnqueueObserved,
    new Promise<never>((_, reject) => {
      progressiveEnqueueTimeout = setTimeout(
        () => reject(new Error('ready verifier did not receive work during pool initialization')),
        2_000
      );
    })
  ]);
} finally {
  if (progressiveEnqueueTimeout !== undefined) clearTimeout(progressiveEnqueueTimeout);
}
await Promise.race([
  progressiveRun,
  new Promise<never>((_, reject) => {
    const timeout = setTimeout(
      () => reject(new Error('a never-ready verifier extended the terminal tail')),
      2_000
    );
    (timeout as unknown as { unref?: () => void }).unref?.();
  })
]);

const U32_MAX = normalizeWasmU32(-1);
assert.equal(U32_MAX, 0xffff_ffff);
let saturatedPoolFinished = false;
const saturatedProgress: ClearraVerifierPoolProgress = {
  geometryNodes: U32_MAX,
  candidatesVerified: U32_MAX,
  buildNodes: U32_MAX,
  coverageChecks: U32_MAX,
  availability: verifierFlags(false),
  exactness: verifierFlags(false),
  readyWorkers: 1,
  activeWorkers: 1,
  workerCount: 1,
  oldestBatchMs: 0
};
const saturatedPool = {
  async initialize() {},
  async enqueue() {},
  async waitForIdle() {},
  async finish() {
    saturatedPoolFinished = true;
    return 1;
  },
  progressSnapshot() {
    return saturatedPoolFinished ? emptyProgress : saturatedProgress;
  },
  cancel() {}
};
const saturatedWasm = {
  ...wasm,
  distributed_progress: () => ({
    geometryNodes: U32_MAX,
    candidateCount: U32_MAX,
    candidateFamilyCount: null,
    buildNodes: U32_MAX,
    coverageChecks: U32_MAX,
    passIndex: U32_MAX,
    passCount: U32_MAX,
    layerIndex: U32_MAX,
    layerCount: U32_MAX,
    layerDone: U32_MAX,
    layerTotal: U32_MAX,
    availability: coreFlags(false),
    exactness: coreFlags(false)
  })
} as unknown as ClearraWasmModule;
const saturatedEvents: ClearraWasmWorkerEvent[] = [];

await new DistributedWasmJobRunner(
  saturatedWasm,
  42,
  'saturated-progress-owner',
  {
    logicalProcessorCount: 2,
    webGpuAvailable: false,
    crossOriginIsolated: false,
    transferByteCap: 32 * 1024 * 1024
  },
  saturatedPool as never
).run('clearra pc --lines 1', plan, (event) => saturatedEvents.push(event));

const saturatedMerging = saturatedEvents.find(
  (event) => event.event === 'progress' && event.progress.telemetry?.phase === 'merging'
);
assert.ok(saturatedMerging && saturatedMerging.event === 'progress');
const saturatedTelemetry = saturatedMerging.progress.telemetry!;
assert.equal(saturatedTelemetry.geometry_nodes, U32_MAX);
assert.equal(saturatedTelemetry.candidates_verified, U32_MAX);
assert.equal(saturatedTelemetry.availability.geometry_nodes, false);
assert.equal(saturatedTelemetry.exactness.geometry_nodes, false);
assert.equal(saturatedTelemetry.availability.candidates_verified, false);
assert.equal(saturatedTelemetry.exactness.candidates_verified, false);
const unavailableDetail = workspaceProgressDetail('en', saturatedTelemetry);
assert.match(unavailableDetail, /—/u);
assert.doesNotMatch(unavailableDetail, /4[,.]?294[,.]?967[,.]?295/u);
const unavailableModel = buildWorkspaceProgressModel({
  profile: 'pc',
  status: 'running',
  progressLabel: '',
  progressDone: 0,
  progressTotal: 0,
  telemetry: {
    ...saturatedTelemetry,
    phase: 'searching',
    producer_complete: false
  }
});
assert.equal(unavailableModel.stages.find((stage) => stage.id === 'geometry')?.done, null);
assert.equal(unavailableModel.stages.find((stage) => stage.id === 'geometry')?.percent, null);
assert.equal(unavailableModel.stages.find((stage) => stage.id === 'verify')?.status, 'pending');

const approximateTelemetry = {
  ...saturatedTelemetry,
  phase: 'searching' as const,
  producer_complete: false,
  availability: telemetryFlags(true),
  exactness: telemetryFlags(false)
};
const approximateDetail = workspaceProgressDetail('en', approximateTelemetry);
assert.match(approximateDetail, /≈/u);
const approximateModel = buildWorkspaceProgressModel({
  profile: 'pc',
  status: 'running',
  progressLabel: '',
  progressDone: 0,
  progressTotal: 0,
  telemetry: approximateTelemetry
});
assert.equal(
  approximateModel.stages.find((stage) => stage.id === 'geometry')?.status,
  'running'
);
assert.equal(
  approximateModel.stages.find((stage) => stage.id === 'geometry')?.percent,
  null
);
assert.match(
  approximateModel.stages.find((stage) => stage.id === 'geometry')?.done ?? '',
  /^≈/u
);

const sharedCapacity = { computeUnits: 2, memoryBytes: 64n * 1024n * 1024n };
const sharedAuthority = new SharedExecutionResourceAuthority(sharedCapacity);
const existingOwner = sharedAuthority.tryAcquire('existing-pool-owner', sharedCapacity);
let deferredInitializeCount = 0;
let deferredPoolCancelCount = 0;
let deferredCoordinatorCancelCount = 0;
let deferredCoordinatorResetCount = 0;
const deferredPool = {
  async initialize() {
    deferredInitializeCount += 1;
  },
  async enqueue() {},
  async waitForIdle() {},
  async finish() { return 0; },
  progressSnapshot() { return emptyProgress; },
  cancel() {
    deferredPoolCancelCount += 1;
  }
};
const deferredWasm = {
  ...wasm,
  distributed_cancel() {
    deferredCoordinatorCancelCount += 1;
  },
  distributed_reset() {
    deferredCoordinatorResetCount += 1;
  }
} as unknown as ClearraWasmModule;
const deferredRunner = new DistributedWasmJobRunner(
  deferredWasm,
  43,
  'deferred-runner',
  {
    logicalProcessorCount: 2,
    webGpuAvailable: false,
    crossOriginIsolated: false,
    transferByteCap: 32 * 1024 * 1024
  },
  deferredPool as never,
  sharedAuthority,
  100
);
const deferredRun = deferredRunner.run(
  'clearra pc --lines 1',
  plan,
  () => undefined
);
deferredRunner.cancel();
await assert.rejects(
  deferredRun,
  (error: unknown) => error instanceof SharedExecutionAvailabilityError &&
    error.availability.state === 'cancelled' &&
    error.availability.reason === 'cancelled-by-caller'
);
assert.equal(deferredInitializeCount, 0);
assert.equal(deferredPoolCancelCount, 0);
assert.equal(deferredCoordinatorCancelCount, 0);
assert.equal(deferredCoordinatorResetCount, 0);
assert.deepEqual(sharedAuthority.snapshot().used, sharedCapacity);

const timedOutRunner = new DistributedWasmJobRunner(
  deferredWasm,
  44,
  'timed-out-runner',
  {
    logicalProcessorCount: 2,
    webGpuAvailable: false,
    crossOriginIsolated: false,
    transferByteCap: 32 * 1024 * 1024
  },
  deferredPool as never,
  sharedAuthority,
  1
);
await assert.rejects(
  timedOutRunner.run('clearra pc --lines 1', plan, () => undefined),
  (error: unknown) => error instanceof SharedExecutionAvailabilityError &&
    error.availability.state === 'deferred' &&
    error.availability.reason === 'shared-resource-contention'
);
assert.equal(deferredInitializeCount, 0);
assert.equal(deferredPoolCancelCount, 0);
assert.equal(deferredCoordinatorCancelCount, 0);
assert.equal(deferredCoordinatorResetCount, 0);
assert.deepEqual(sharedAuthority.snapshot().used, sharedCapacity);
existingOwner.release();
assert.deepEqual(sharedAuthority.snapshot().available, sharedCapacity);

const productAuthority = new SharedExecutionResourceAuthority(sharedCapacity);
const incumbentProductOwner = productAuthority.tryAcquire('incumbent-product-owner', sharedCapacity);
let productPrepareCount = 0;
let productResetCount = 0;
const productWasm = {
  ...wasm,
  distributed_prepare() {
    productPrepareCount += 1;
    return plan;
  },
  distributed_reset() {
    productResetCount += 1;
  }
} as unknown as ClearraWasmModule;
await assert.rejects(
  new ClearraProductJobRunner(
    productWasm,
    45,
    'deferred-product-runner',
    {
      logicalProcessorCount: 2,
      webGpuAvailable: false,
      crossOriginIsolated: false,
      transferByteCap: 32 * 1024 * 1024
    },
    productAuthority,
    1
  ).run('clearra pc --lines 1', () => undefined),
  (error: unknown) => error instanceof SharedExecutionAvailabilityError &&
    error.availability.state === 'deferred'
);
assert.equal(productPrepareCount, 0);
assert.equal(productResetCount, 0);
assert.deepEqual(productAuthority.snapshot().used, sharedCapacity);
incumbentProductOwner.release();

const serialAuthority = new SharedExecutionResourceAuthority(sharedCapacity);
let serialResetCount = 0;
let serialDrainCount = 0;
let serialConditionedAdmission = 0;
const serialPlan: ClearraDistributedPlan = {
  ...plan,
  mode: 'serial',
  workerCount: 1,
  workerInitialization: null,
  verificationRequired: false
};
const serialWasm = {
  ...wasm,
  distributed_prepare() {
    return serialPlan;
  },
  distributed_reset() {
    serialResetCount += 1;
  },
  accelerator_admit(kind: number, profile: number, bytes: ArrayBuffer, activate: boolean) {
    void kind; void profile; void bytes; void activate;
    serialConditionedAdmission += 1;
  },
  start_job() {
    assert.deepEqual(
      serialAuthority.snapshot().used,
      sharedCapacity,
      'serial start must remain covered by the preparation lease'
    );
    return 46;
  },
  advance_job(jobId: number, workBudget: number) {
    assert.equal(jobId, 46);
    assert.equal(
      workBudget,
      2_048,
      'the serial browser fallback must use the same bounded host-sized work slice'
    );
    assert.deepEqual(
      serialAuthority.snapshot().used,
      sharedCapacity,
      'serial advance must remain covered by the preparation lease'
    );
    return 'failed' as const;
  },
  drain_job_events_json() {
    serialDrainCount += 1;
    if (serialDrainCount === 1) return '[]';
    return JSON.stringify([{
      schema_version: 1,
      runtime: 'clearra-wasm',
      event: 'failed',
      job_id: 46,
      diagnostics: { diagnostics: [] }
    }]);
  },
  cancel_job() {}
} as unknown as ClearraWasmModule;
const serialEvents: ClearraWasmWorkerEvent[] = [];
const serialTerminal = await new ClearraProductJobRunner(
  serialWasm,
  46,
  'serial-product-runner',
  {
    logicalProcessorCount: 2,
    webGpuAvailable: false,
    crossOriginIsolated: false,
    transferByteCap: 32 * 1024 * 1024
  },
  serialAuthority,
  100,
  null,
  { profile: 3, seed: Uint8Array.of(1, 2, 3).buffer,
    identity: 'signed-condition-generation', reservedBytes: 1024 * 1024,
    maximumPeers: 1, answerQueries: wire => wire.slice(0) }
).run('clearra pc --lines 1', (event) => serialEvents.push(event));
assert.equal(serialTerminal.event, 'failed');
assert.equal(serialResetCount, 1, 'preparation coordinator resets exactly once');
assert.equal(serialConditionedAdmission, 0, 'already admitted complete root owner is not rebuilt for serial fallback');
assert.deepEqual(
  serialEvents
    .filter((event) => event.event === 'progress')
    .map((event) => event.progress.telemetry?.phase),
  ['preparing', 'searching'],
  'serial handoff must leave preparing before the synchronous exact search starts'
);
const serialSearching = serialEvents.find(
  (event) => event.event === 'progress' && event.progress.telemetry?.phase === 'searching'
);
assert.ok(serialSearching && serialSearching.event === 'progress');
assert.equal(serialSearching.progress.telemetry?.active_workers, 1);
assert.equal(serialSearching.progress.telemetry?.worker_count, 1);
assert.equal(serialEvents.at(-1)?.event, 'failed', 'serial execution must converge on a terminal event');
assert.deepEqual(serialAuthority.snapshot().available, sharedCapacity);

// An exhausted browser quota can refuse a new journal even on a tiny field.
// The automatic plan still owns the same serial lease and emits one worker.
{
  const original = Object.getOwnPropertyDescriptor(globalThis, 'indexedDB');
  let attempts = 0;
  const events: ClearraWasmWorkerEvent[] = [];
  const auto = { ...serialWasm,
    distributed_prepare() { return { ...plan, rootTaskParallel: true }; },
    distributed_produce() { throw new Error('must not issue a root without durable storage'); }
  } as unknown as ClearraWasmModule;
  Object.defineProperty(globalThis, 'indexedDB', { configurable: true, value: { open() {
    attempts++;
    throw new DOMException('storage full', 'QuotaExceededError');
  } } });
  try {
    await new ClearraProductJobRunner(auto, 46, 'quota-product-runner', {
      logicalProcessorCount: 3, webGpuAvailable: false, crossOriginIsolated: false,
      transferByteCap: 32 * 1024 * 1024
    }, serialAuthority, 100).run('clearra build-100 --board-mask 0 --queue III --hold --rule srs-plus --spin-profile all-mini-plus --auto-workers 2',
      event => events.push(event));
    assert.equal(attempts, 1);
    assert.equal(serialResetCount, 2);
    const searching = events.find(e => e.event === 'progress' && e.progress.telemetry?.phase === 'searching');
    assert.ok(searching && searching.event === 'progress');
    assert.equal(searching.progress.telemetry?.worker_count, 1);
    assert.equal(searching.progress.backend_status.fallback_reason, 'worker-journal-quota-exceeded');
    assert.deepEqual(serialAuthority.snapshot().available, sharedCapacity);
  } finally {
    if (original) Object.defineProperty(globalThis, 'indexedDB', original);
    else Reflect.deleteProperty(globalThis, 'indexedDB');
  }
}

const readyAuthority = new SharedExecutionResourceAuthority(sharedCapacity);
let readyFinishCount = 0;
let readyResetCount = 0;
let readySerialStartCount = 0;
const readyPlan: ClearraDistributedPlan = {
  ...serialPlan,
  mode: 'ready'
};
const readyWasm = {
  ...wasm,
  distributed_prepare() {
    return readyPlan;
  },
  distributed_finish(jobId: number, workersUsed: number) {
    readyFinishCount += 1;
    assert.equal(jobId, 47);
    assert.equal(workersUsed, 0, 'an App-terminal preparation did not run distributed workers');
    return JSON.stringify([
      {
        schema_version: 1,
        runtime: 'clearra-wasm',
        event: 'progress',
        job_id: jobId,
        progress: { done: 2, total: 2, label: 'AppResponse completed' }
      },
      {
        schema_version: 1,
        runtime: 'clearra-wasm',
        event: 'final_response',
        job_id: jobId,
        response: { status: 'validation-failed' }
      }
    ]);
  },
  distributed_reset() {
    readyResetCount += 1;
  },
  start_job() {
    readySerialStartCount += 1;
    throw new Error('a prepared App response must not be replayed serially');
  }
} as unknown as ClearraWasmModule;
const readyEvents: ClearraWasmWorkerEvent[] = [];
const readyTerminal = await new ClearraProductJobRunner(
  readyWasm,
  47,
  'ready-product-runner',
  {
    logicalProcessorCount: 2,
    webGpuAvailable: false,
    crossOriginIsolated: false,
    transferByteCap: 32 * 1024 * 1024
  },
  readyAuthority,
  100
).run('clearra pc --lines 4 --workers 2', (event) => readyEvents.push(event));
assert.equal(readyTerminal.event, 'final_response');
assert.equal(readyFinishCount, 1, 'the prepared App response has one terminal consumer');
assert.equal(readySerialStartCount, 0, 'the CLI command must not execute a second time');
assert.equal(readyResetCount, 1, 'the prepared terminal owner resets exactly once');
assert.deepEqual(
  readyEvents.map((event) => event.event),
  ['progress', 'started', 'progress', 'final_response'],
  'preparation, lifecycle start, and the authoritative terminal envelope are emitted once in order'
);
assert.deepEqual(readyAuthority.snapshot().available, sharedCapacity);

const serialCancellationAuthority = new SharedExecutionResourceAuthority(sharedCapacity);
let observeSerialAdvance: () => void = () => undefined;
const serialAdvanceObserved = new Promise<void>((resolve) => {
  observeSerialAdvance = resolve;
});
let serialCancellationRequested = false;
let serialCancellationTerminalEmitted = false;
const serialCancellationWasm = {
  ...serialWasm,
  start_job() {
    return 48;
  },
  advance_job() {
    observeSerialAdvance();
    return 'pending' as const;
  },
  cancel_job(jobId: number) {
    assert.equal(jobId, 48);
    serialCancellationRequested = true;
  },
  drain_job_events_json() {
    if (!serialCancellationRequested || serialCancellationTerminalEmitted) return '[]';
    serialCancellationTerminalEmitted = true;
    return JSON.stringify([{
      schema_version: 1,
      runtime: 'clearra-wasm',
      event: 'cancelled',
      job_id: 48,
      reason: 'cancelled-by-caller'
    }]);
  }
} as unknown as ClearraWasmModule;
const serialCancellationRunner = new ClearraProductJobRunner(
  serialCancellationWasm,
  48,
  'serial-product-cancellation-runner',
  {
    logicalProcessorCount: 2,
    webGpuAvailable: false,
    crossOriginIsolated: false,
    transferByteCap: 32 * 1024 * 1024
  },
  serialCancellationAuthority,
  100
);
const serialCancellationEvents: ClearraWasmWorkerEvent[] = [];
const serialCancellationRun = serialCancellationRunner.run(
  'clearra pc --lines 1',
  (event) => serialCancellationEvents.push(event)
);
await serialAdvanceObserved;
// The production worker itself keeps the event loop alive. This Node contract
// uses an unref'd MessageChannel, so retain one bounded handle while the
// cancellation turn crosses that host-yield boundary.
const serialCancellationKeepAlive = setTimeout(() => undefined, 1_000);
serialCancellationRunner.cancel();
const serialCancellationTerminal = await serialCancellationRun;
clearTimeout(serialCancellationKeepAlive);
assert.equal(serialCancellationTerminal.event, 'cancelled');
assert.equal(serialCancellationEvents.at(-1)?.event, 'cancelled');
assert.ok(
  serialCancellationEvents.some(
    (event) => event.event === 'progress' && event.progress.telemetry?.phase === 'searching'
  ),
  'the serial handoff exposes a cancellable running phase before terminal convergence'
);
assert.deepEqual(serialCancellationAuthority.snapshot().available, sharedCapacity);

const lateGrantAuthority = new SharedExecutionResourceAuthority(sharedCapacity);
let settleLateGrant: () => void = () => undefined;
const lateGrant = new Promise<SharedExecutionResourceLease>((resolve) => {
  settleLateGrant = () => resolve(
    lateGrantAuthority.tryAcquire('late-grant-owner', sharedCapacity)
  );
});
lateGrantAuthority.acquireBounded = async () => lateGrant;
let lateGrantPoolCancelCount = 0;
let lateGrantCoordinatorCancelCount = 0;
let lateGrantCoordinatorResetCount = 0;
const lateGrantRunner = new DistributedWasmJobRunner(
  {
    ...wasm,
    distributed_cancel() {
      lateGrantCoordinatorCancelCount += 1;
    },
    distributed_reset() {
      lateGrantCoordinatorResetCount += 1;
    }
  } as unknown as ClearraWasmModule,
  47,
  'late-grant-runner',
  {
    logicalProcessorCount: 2,
    webGpuAvailable: false,
    crossOriginIsolated: false,
    transferByteCap: 32 * 1024 * 1024
  },
  {
    ...deferredPool,
    cancel() {
      lateGrantPoolCancelCount += 1;
    }
  } as never,
  lateGrantAuthority,
  100
);
const pendingLateGrant = lateGrantRunner.acquire();
lateGrantRunner.cancel();
settleLateGrant();
await assert.rejects(
  pendingLateGrant,
  (error: unknown) => error instanceof SharedExecutionAvailabilityError &&
    error.availability.state === 'cancelled' &&
    error.availability.reason === 'cancelled-by-caller'
);
lateGrantRunner.dispose();
assert.deepEqual(lateGrantAuthority.snapshot().used, {
  computeUnits: 0,
  memoryBytes: 0n
});
assert.equal(lateGrantAuthority.snapshot().activeLeaseCount, 0);
assert.equal(lateGrantPoolCancelCount, 0);
assert.equal(lateGrantCoordinatorCancelCount, 0);
assert.equal(lateGrantCoordinatorResetCount, 0);

// Product completion must use the cooperative API when it is available.
let finishSlices = 0;
const finishHost = {
  logicalProcessorCount: 2, webGpuAvailable: false,
  crossOriginIsolated: false, transferByteCap: 32 * 1024 * 1024
};
await new DistributedWasmJobRunner({
  ...wasm,
  distributed_finish() { throw new Error('blocking finish must not run'); },
  distributed_finish_start() { return null; },
  distributed_finish_advance(jobId: number, budget: number) {
    assert.equal(budget, 128);
    return ++finishSlices < 3 ? null : wasm.distributed_finish(jobId, 2);
  }
}, 901, 'cooperative-finish-owner', finishHost, { ...pool } as never).run(
  'clearra pc minimals --lines 4 --backend cpu --workers 2', plan, () => {}
);
assert.equal(finishSlices, 3);

// Proof tasks reuse the admitted durable pool; each query is initialized once,
// every receipt is merged before continuation, and no host-provided minimum is
// accepted as a result. Do not join all initializers before dispatching work.
let proofQueryIssued = false;
let proofTasksIssued = 0;
let proofReceiptsMerged = 0;
let proofMode = false;
let proofTransportComplete = false;
let negativeProofCancellations = 0;
const proofKinds: unknown[] = [];
const proofPool = {
  ...pool,
  async initialize(...args: unknown[]) {
    proofMode = args[6] === 'exact-at-most';
    if (proofMode) {
      proofKinds.push(args[6]);
      assert.equal(args[1], 2);
    }
  },
  async enqueue(task: ArrayBuffer, merge: (value: ArrayBuffer) => void | Promise<void>) {
    assert.equal(proofMode, true);
    assert.equal(new Uint8Array(task)[0], proofTasksIssued);
    await merge(task);
  },
  async completeAtomicTasks() {
    assert.equal(proofReceiptsMerged, 4);
    proofTransportComplete = true;
    return 1;
  },
  cancelExactTasks() {
    negativeProofCancellations += 1;
  }
};
await new DistributedWasmJobRunner({
  ...wasm,
  distributed_finish_start() { return null; },
  distributed_finish_parallel_prepare(_jobId: number, partitions: number) {
    assert.equal(partitions, 8);
    if (proofQueryIssued) return null;
    proofQueryIssued = true;
    return new Uint8Array([99]).buffer;
  },
  distributed_finish_parallel_task() {
    if (proofTasksIssued === 4) return null;
    return new Uint8Array([++proofTasksIssued]).buffer;
  },
  distributed_finish_parallel_merge(_jobId: number, receipt: ArrayBuffer) {
    assert.equal(new Uint8Array(receipt)[0], ++proofReceiptsMerged);
  },
  distributed_finish_parallel_found() { return false; },
  distributed_finish_advance(jobId: number) {
    assert.equal(proofTransportComplete, true);
    return wasm.distributed_finish(jobId, 2);
  }
}, 903, 'parallel-exact-finish-owner', finishHost, proofPool as never).run(
  'clearra pc minimals --lines 4 --backend cpu --workers 2', plan, () => {}
);
assert.deepEqual(proofKinds, ['exact-at-most']);
assert.equal(proofReceiptsMerged, 4);
assert.equal(negativeProofCancellations, 0, 'transport completion alone never cancels negative proof siblings');

for (const workerCount of [1, 2, 8, 32]) {
  let tasksIssued = 0;
  let queryIssued = false;
  let remoteCompleted = false;
  const remote: number[] = [];
  let minimumProfile: { wave_count: number; waves: Array<Record<string, number>> } | null = null;
  const runner = new DistributedWasmJobRunner({
    ...wasm,
    profile_start() {},
    profile_finish: () => ({ core_marker: true }),
    distributed_finish_start: () => null,
    distributed_finish_parallel_prepare(_jobId, partitions) {
      assert.equal(partitions, workerCount * 4);
      if (queryIssued) return null;
      queryIssued = true;
      return new ArrayBuffer(0);
    },
    distributed_finish_parallel_task() {
      return tasksIssued < 4 ? Uint8Array.of(++tasksIssued).buffer : null;
    },
    distributed_finish_parallel_local_start() { throw new Error('manager must not start compute'); },
    distributed_finish_parallel_local_advance() { throw new Error('manager must not advance compute'); },
    distributed_finish_parallel_merge(_jobId, receipt) { remote.push(new Uint8Array(receipt)[0]); },
    distributed_finish_parallel_found: () => false,
    distributed_finish_advance(jobId) {
      assert.ok(remoteCompleted, 'every requested compute owner drains');
      return wasm.distributed_finish(jobId, workerCount);
    }
  }, 910 + workerCount, 'dedicated-completion-manager', {
    ...finishHost, logicalProcessorCount: workerCount
  }, {
    ...pool,
    async initialize(_query: unknown, count: number, _module: unknown, _owner: unknown,
      _recovery: unknown, _host: unknown, kind?: string) {
      if (kind === 'exact-at-most') assert.equal(count, workerCount, 'N compute slots stay on remote workers, including all-vCPU and N1');
    },
    async enqueue(task: ArrayBuffer, merge: (receipt: ArrayBuffer) => void | Promise<void>) { await merge(task); },
    async completeAtomicTasks() { remoteCompleted = true; return workerCount; },
    progressSnapshot() {
      return { ...completedProgress, activeWorkers: workerCount, readyWorkers: workerCount, workerCount };
    },
    cancelExactTasks() { throw new Error('a negative query cannot cancel siblings'); }
  } as never);
  await runner.run('clearra pc minimals --patterns P7', { ...plan, workerCount, rootTaskParallel: true }, (event) => {
    if (event.event === 'final_response' || event.event === 'failed') {
      const profile = (event as unknown as { search_profile: {
        core_marker: boolean; minimum_parallel: NonNullable<typeof minimumProfile>
      } }).search_profile;
      assert.equal(profile.core_marker, true);
      minimumProfile = profile.minimum_parallel;
    }
  });
  assert.deepEqual(remote, [1, 2, 3, 4], 'remote owners consume the exact frontier once');
  assert.ok(minimumProfile);
  const measured = minimumProfile as { wave_count: number; waves: Array<Record<string, number>> };
  assert.equal(measured.wave_count, 1);
  assert.equal(measured.waves[0].coordinator_tasks, 0);
  assert.equal(measured.waves[0].coordinator_slices, 0);
  assert.equal(measured.waves[0].coordinator_compute_ms, 0);
  assert.equal(measured.waves[0].remote_tasks, 4);
  assert.equal(measured.waves[0].remote_workers, workerCount);
}

{
  let waves = 0;
  const terminal = await new DistributedWasmJobRunner({
    ...wasm,
    profile_start() {},
    profile_finish: () => ({ core_marker: true }),
    distributed_finish_start: () => null,
    distributed_finish_parallel_prepare() { waves += 1; return new ArrayBuffer(0); },
    distributed_finish_parallel_task: () => null,
    distributed_finish_parallel_merge() {},
    distributed_finish_advance: (jobId) => waves < 130 ? null : wasm.distributed_finish(jobId, 2)
  }, 958, 'bounded-proof-profiling', finishHost, {
    ...pool, async completeAtomicTasks() { return 1; }
  } as never).run('clearra pc minimals --patterns P7', plan, () => undefined);
  const profile = (terminal as unknown as { search_profile: { minimum_parallel: {
    wave_count: number; omitted_wave_count: number; waves: unknown[]
  } } }).search_profile.minimum_parallel;
  assert.equal(profile.wave_count, 130);
  assert.equal(profile.waves.length, 128, 'profiling cannot retain an unbounded history of exact queries');
  assert.equal(profile.omitted_wave_count, 2);
}

{
  let queryIssued = false;
  let lastIssued = 0;
  let assisted = false;
  let redundancyScans = 0;
  let childrenMerged = 0;
  let parentDrained = false;
  const frontier = [1];
  const pending = new Map<number, { key: ArrayBuffer; merge: (receipt: ArrayBuffer) => void | Promise<void> }>();
  const merged: number[] = [];
  const key = (id: number) => { const bytes = new Uint8Array(56); bytes[55] = id; return bytes.buffer; };
  await new DistributedWasmJobRunner({
    ...wasm,
    distributed_finish_start: () => null,
    distributed_finish_parallel_prepare() {
      if (queryIssued) return null;
      queryIssued = true; return new ArrayBuffer(0);
    },
    distributed_finish_parallel_task() {
      lastIssued = frontier.shift() ?? 0;
      // Simulate another source activity at the next microtask boundary: the
      // task's routing identity must already be captured before that yield.
      void Promise.resolve().then(() => { lastIssued = 255; });
      return lastIssued === 0 ? null : Uint8Array.of(lastIssued).buffer;
    },
    distributed_finish_parallel_last_task_key: () => key(lastIssued),
    distributed_finish_parallel_assist(_job, maxChildren) {
      assert.equal(maxChildren, 64);
      assert.equal(frontier.length, 0, 'assistance only starts after original unissued work is empty');
      if (assisted) return false;
      assert.ok(pending.has(1), 'the existing parent cursor is retained, not restarted');
      assisted = true; frontier.push(2, 3); return true;
    },
    distributed_finish_parallel_redundant(_job, taskKey) {
      return childrenMerged === 2 && new Uint8Array(taskKey)[55] === 1;
    },
    distributed_finish_parallel_found: () => false,
    distributed_finish_parallel_merge(_job, receipt) {
      const id = new Uint8Array(receipt)[0]; merged.push(id);
      if (id === 1) { assert.equal(childrenMerged, 2); parentDrained = true; }
      else childrenMerged += 1;
    },
    distributed_finish_advance: (job) => {
      assert.ok(parentDrained, 'redundant original receipt drains before advancing the query');
      return wasm.distributed_finish(job, 3);
    }
  }, 959, 'idle-parent-assistance', finishHost, {
    ...pool,
    async enqueueFromSource(take: () => ArrayBuffer | null | Promise<ArrayBuffer | null>, merge: (receipt: ArrayBuffer) => void | Promise<void>, readKey: () => ArrayBuffer | Promise<ArrayBuffer>) {
      const task = await take(); if (task === null) return false;
      const id = new Uint8Array(task)[0];
      const taskKey = await readKey();
      assert.equal(new Uint8Array(taskKey)[55], id, 'local task/key reads share one source turn');
      pending.set(id, { key: taskKey, merge });
      if (id !== 1) { pending.delete(id); await merge(task); }
      return true;
    },
    async cancelRedundantExactTasks(redundant: (key: ArrayBuffer) => boolean | Promise<boolean>) {
      assert.ok(assisted, 'only a successful split starts selective cancellation');
      redundancyScans += 1;
      for (const [id, owner] of pending) if (await redundant(owner.key)) {
        if (pending.get(id) !== owner) continue;
        pending.delete(id); await owner.merge(Uint8Array.of(id).buffer);
      }
    },
    async completeAtomicTasks() { assert.equal(pending.size, 0); return 2; },
    cancelExactTasks() { throw new Error('a negative child closure must not cancel unrelated proof roots'); }
  } as never).run('clearra pc minimals --patterns P7', { ...plan, workerCount: 3 }, () => undefined);
  assert.ok(redundancyScans >= 2, 'scans continue until the redundant parent drains');
  assert.deepEqual(merged, [2, 3, 1]);
}

let positiveTasksIssued = 0;
for (const enabled of [false, true]) {
  let began = 0;
  const terminal = await new DistributedWasmJobRunner(wasm, 962 + Number(enabled), 'typescript-only-profile', finishHost, {
    ...pool,
    beginTransportProfile() { began += 1; },
    finishTransportProfile() { return { schema: 'clearra.verifier-transport-profile.v1', timings: {} }; }
  } as never).run('clearra pc all --patterns P7', plan, () => undefined, { transportProfile: enabled });
  assert.equal(wasm.profile_start, undefined, 'transport observation does not require a profiled WASM');
  assert.equal(began, Number(enabled));
  assert.equal('search_profile' in terminal, enabled, 'normal Pages execution remains unprofiled');
}
{
  let issued = 0;
  let countWindowReleased = false;
  let pageReady = false;
  let initialized = 0;
  const merged: number[] = [];
  await new DistributedWasmJobRunner({
    ...wasm,
    distributed_finish_start: () => null,
    distributed_finish_parallel_prepare: () => new ArrayBuffer(0),
    distributed_finish_parallel_task() {
      if (issued === 0 || (issued === 1 && countWindowReleased) || (issued === 2 && pageReady)) {
        return Uint8Array.of(++issued).buffer;
      }
      return null;
    },
    distributed_finish_parallel_local_start() { throw new Error('bounded window cannot borrow manager compute'); },
    distributed_finish_parallel_local_advance() { throw new Error('no local retry path'); },
    distributed_finish_parallel_merge(_jobId, task) { merged.push(new Uint8Array(task)[0]); },
    distributed_finish_parallel_found: () => false,
    distributed_finish_advance(jobId) {
      assert.deepEqual(merged, [1, 2, 3], 'count window and dependent page work both drain');
      return wasm.distributed_finish(jobId, 2);
    }
  }, 950, 'bounded-completion-window', finishHost, {
    ...pool,
    async initialize(_query: unknown, count: unknown, _module: unknown, _owner: unknown,
      _recovery: unknown, _host: unknown, kind?: string) {
      if (kind === 'exact-at-most') {
        assert.equal(count, 8, 'completion preserves requested N after a source with two root lanes');
        initialized += 1;
      }
    },
    async enqueue(task: ArrayBuffer, merge: (receipt: ArrayBuffer) => void | Promise<void>) { await merge(task); },
    async waitForIdle() {
      if (merged.length >= 1) countWindowReleased = true;
      if (merged.length >= 2) pageReady = true;
    },
    async completeAtomicTasks() { assert.deepEqual(merged, [1, 2, 3]); return 2; },
    cancelExactTasks() { throw new Error('window backpressure is not a positive witness'); }
  } as never).run('clearra pc path --workers 8', { ...plan, workerCount: 2, completionWorkerCount: 8 }, () => {});
  assert.equal(initialized, 1, 'large graph query is not re-encoded or reinitialized per receipt window');
}

let positiveReceiptsMerged = 0;
let positiveCancellationWaves = 0;
let positiveTransportComplete = false;
const positiveProofPool = {
  ...pool,
  async enqueue(task: ArrayBuffer, merge: (value: ArrayBuffer) => void | Promise<void>) { await merge(task); },
  cancelExactTasks() { positiveCancellationWaves += 1; },
  async completeAtomicTasks() {
    assert.equal(positiveReceiptsMerged, positiveTasksIssued, 'positive witness still drains every issued receipt');
    positiveTransportComplete = true;
    return 1;
  }
};
await new DistributedWasmJobRunner({
  ...wasm,
  distributed_finish_start() { return null; },
  distributed_finish_parallel_prepare() { return new Uint8Array([99]).buffer; },
  distributed_finish_parallel_task() {
    return positiveTasksIssued < 8 ? new Uint8Array([++positiveTasksIssued]).buffer : null;
  },
  distributed_finish_parallel_merge() { positiveReceiptsMerged += 1; },
  distributed_finish_parallel_found() { return positiveReceiptsMerged > 0; },
  distributed_finish_advance(jobId: number) {
    assert.equal(positiveTransportComplete, true);
    return wasm.distributed_finish(jobId, 2);
  }
} as ClearraWasmModule, 904, 'positive-proof-cancellation-owner', finishHost, positiveProofPool as never)
  .run('clearra pc minimals --lines 4 --workers 2', plan, () => {});
assert.equal(positiveCancellationWaves, 1, 'one validated witness broadcasts one cancellation wave per query');
assert.equal(positiveTasksIssued, 1, 'a validated witness stops further task issuance');

let rejectedReceiptCleanup = 0;
let rejectedReceiptAdvanced = false;
await assert.rejects(new DistributedWasmJobRunner({
  ...wasm,
  distributed_finish_start() { return null; },
  distributed_finish_parallel_prepare() { return new Uint8Array([99]).buffer; },
  distributed_finish_parallel_task() { return new Uint8Array([1]).buffer; },
  distributed_finish_parallel_merge() { throw new Error('stale exact receipt rejected'); },
  distributed_finish_advance() { rejectedReceiptAdvanced = true; return null; },
  distributed_cancel() { rejectedReceiptCleanup += 1; }
} as ClearraWasmModule, 905, 'rejected-proof-receipt-owner', finishHost, positiveProofPool as never)
  .run('clearra pc minimals --lines 4 --workers 2', plan, () => {}), /stale exact receipt rejected/);
assert.equal(rejectedReceiptCleanup, 1);
assert.equal(rejectedReceiptAdvanced, false, 'rejected receipt cannot become a completed negative proof');

let cancelledFinishSlices = 0;
let cancelledFinishStarted = 0;
const cancelledFinishRunner = new DistributedWasmJobRunner({
  ...wasm,
  distributed_finish() { throw new Error('blocking finish must not run'); },
  distributed_finish_start() {
    cancelledFinishStarted = performance.now();
    setTimeout(() => cancelledFinishRunner.cancel(), 0);
    return null;
  },
  distributed_finish_advance() { cancelledFinishSlices++; return null; }
}, 902, 'cancelled-finish-owner', finishHost, { ...pool } as never);
await assert.rejects(cancelledFinishRunner.run(
  'clearra pc minimals --lines 4 --backend cpu --workers 2', plan, () => {}
), /cancelled/u);
assert.ok(cancelledFinishSlices > 0, 'cheap completion slices can run in one host quantum');
assert.ok(performance.now() - cancelledFinishStarted < 500,
  'timer-based cancellation interrupts a self-refilling proof loop within bounded host quanta');

{
  const previousNow = Object.getOwnPropertyDescriptor(performance, 'now');
  const previousTimer = globalThis.setTimeout;
  let now = 0;
  let slices = 0;
  let completionStarted = false;
  const slicesAtTimerYield: number[] = [];
  Object.defineProperty(performance, 'now', { configurable: true, value: () => now });
  globalThis.setTimeout = ((callback: (...args: unknown[]) => void, delay?: number, ...args: unknown[]) => {
    if (completionStarted && delay === 0) slicesAtTimerYield.push(slices);
    return previousTimer(callback, delay, ...args);
  }) as typeof setTimeout;
  try {
    await new DistributedWasmJobRunner({
      ...wasm,
      distributed_finish_start() { completionStarted = true; return null; },
      distributed_finish_advance(jobId: number) {
        slices += 1;
        now += 2;
        return slices < 9 ? null : wasm.distributed_finish(jobId, 2);
      }
    }, 966, 'coordinator-timer-quantum', finishHost, { ...pool } as never).run(
      'clearra pc minimals --patterns P7', plan, () => {}
    );
    assert.equal(slices, 9);
    assert.deepEqual(slicesAtTimerYield, [4, 8],
      'coordinator uses timer lane each 8ms quantum, not each cheap ABI slice or every eighth quantum');
  } finally {
    globalThis.setTimeout = previousTimer;
    if (previousNow) Object.defineProperty(performance, 'now', previousNow);
    else delete (performance as unknown as { now?: () => number }).now;
  }
}

for (const [workers, logical] of [[1, 1], [1, 2], [2, 3], [6, 7], [7, 7], [11, 12], [32, 33], [12, 12], [32, 32]]) {
  for (const policy of ['auto', 'shared', 'dedicated'] as const) {
    const topology = minimumManagerTopology(workers, logical, true, true, policy);
    assert.equal(topology.controlOnly, true, 'manager never owns a compute shard');
    assert.equal(topology.partitions, workers * 4, 'topology never changes solver frontier factor');
    assert.equal(topology.remoteWorkers, workers);
    assert.ok(topology.remoteWorkers <= logical, 'control management does not consume a requested compute lane');
  }
  assert.equal(minimumManagerTopology(workers, logical, false, true).controlOnly, true,
    'compatibility does not re-enable calling-thread computation');
}

for (const workers of [2, 11, 32]) {
  const logical = workers + 1;
  const topology = minimumManagerTopology(workers, logical, true, true);
  assert.equal(topology.controlOnly, true);
  assert.equal(topology.remoteWorkers, workers,
    'the reserved-main-thread topology assigns every admitted compute lane to a remote worker');
  assert.equal(topology.remoteWorkers + 1, logical,
    'remote compute plus the browser UI consumes no more than the reported logical budget');
}

for (const sample of [
  { workers: 2, logical: 3, policy: 'auto', decline: false, expected: 2 },
  { workers: 6, logical: 7, policy: 'auto', decline: false, expected: 6 },
  { workers: 7, logical: 7, policy: 'auto', decline: false, expected: 7 },
  { workers: 11, logical: 12, policy: 'auto', decline: false, expected: 11 },
  { workers: 32, logical: 33, policy: 'auto', decline: false, expected: 32 },
  { workers: 12, logical: 12, policy: 'auto', decline: false, expected: 12 },
  { workers: 11, logical: 12, policy: 'shared', decline: false, expected: 11 },
  { workers: 11, logical: 12, policy: 'auto', decline: true, expected: 11 }
] as const) {
  let configured = 0;
  const admitted: Array<[number, boolean]> = [];
  let preparedWave = 0;
  let completedWave = 0;
  let issued = 0;
  let merged = 0;
  let localStarts = 0;
  let managerWarmSteps = 0;
  const pools: number[] = [];
  const proofTelemetry: Array<{ active: number; ready: number; maximum: number }> = [];
  let proofPool = false;
  let actualGrant = 0n;
  const guardWasm = {
    ...wasm,
    distributed_finish_start: () => null,
    distributed_finish_parallel_configure(_job: number, cpus: number, bytes: bigint) {
      assert.equal(cpus, sample.logical);
      assert.ok(bytes > 0n);
      actualGrant = bytes;
      configured += 1;
    },
    distributed_finish_parallel_admit(_job: number, count: number, only: boolean, cpus: number, bytes: bigint) {
      assert.equal(configured, 1);
      assert.equal(issued, 0, 'fallback occurs strictly before task issuance');
      assert.equal(cpus, sample.logical);
      assert.equal(bytes, actualGrant, 'pass the actual outer lease, not result retention cap');
      admitted.push([count, only]);
      return !(sample.decline && only);
    },
    distributed_finish_parallel_prepare(_job: number, partitions: number) {
      assert.equal(partitions, sample.workers * 4);
      if (preparedWave > completedWave) return null;
      preparedWave += 1;
      issued = 0;
      return Uint8Array.of(preparedWave).buffer;
    },
    distributed_finish_parallel_guarded_query() { return Uint8Array.of(44, preparedWave).buffer; },
    distributed_finish_parallel_task() { return issued++ === 0 ? Uint8Array.of(preparedWave).buffer : null; },
    distributed_finish_parallel_local_start() { localStarts += 1; return false; },
    distributed_finish_parallel_local_advance() { throw new Error('fixture issued no local shard'); },
    distributed_finish_parallel_merge() { merged += 1; },
    distributed_finish_parallel_warm_advance() {
      assert.ok(proofPool, 'remote initialization starts before advisory repair');
      assert.equal(preparedWave, completedWave + 1, 'repair cannot advance the query epoch');
      managerWarmSteps += 1;
      return managerWarmSteps % 2 !== 0;
    },
    distributed_finish_advance(job: number) {
      assert.equal(merged, preparedWave, 'every actual receipt drains before advancing the query');
      completedWave += 1;
      return completedWave === 2 ? wasm.distributed_finish(job, sample.workers) : null;
    }
  } as ClearraWasmModule;
  const guardPool = {
    ...pool,
    async initialize(query: ArrayBuffer, count: number, _module: unknown, _owner: unknown,
      _recovery: unknown, _host: unknown, kind?: string) {
      proofPool = kind === 'exact-at-most';
      if (proofPool) {
        assert.equal(new Uint8Array(query)[0], 44, 'only source-bound cap packets reach replicas');
        pools.push(count);
      }
    },
    async enqueue(task: ArrayBuffer, merge: (receipt: ArrayBuffer) => void | Promise<void>) { await merge(task); },
    async completeAtomicTasks() { return sample.expected; },
    progressSnapshot() { return proofPool ? { ...emptyProgress, activeWorkers: sample.expected,
      readyWorkers: sample.expected, workerCount: sample.expected } : completedProgress; }
  };
  const run = new DistributedWasmJobRunner(guardWasm, 990, 'guarded-topology', {
    ...finishHost, logicalProcessorCount: sample.logical
  }, guardPool as never, undefined, undefined, sample.policy as MinimumManagerPolicy).run(
    'clearra pc minimals --patterns P7', { ...plan, workerCount: sample.workers }, (event) => {
      if (event.event === 'progress' && proofPool && event.progress.telemetry?.phase === 'merging') {
        const telemetry = event.progress.telemetry;
        proofTelemetry.push({
          active: telemetry.active_workers,
          ready: telemetry.ready_workers,
          maximum: telemetry.worker_count
        });
        assert.ok(telemetry.active_workers <= sample.workers);
        assert.ok(telemetry.ready_workers <= sample.workers,
          'control-only manager is not a ready compute worker');
        assert.equal(telemetry.worker_count, sample.workers,
          'the admitted maximum stays stable through exact completion');
      }
    }
  );
  if (sample.decline) {
    await assert.rejects(run, /whole-job memory admission unavailable/);
    assert.deepEqual(admitted, [[sample.workers, true]], 'decline cannot silently reduce N or run manager compute');
    assert.equal(localStarts, 0);
    assert.deepEqual(pools, []);
    continue;
  }
  await run;
  assert.equal(configured, 1);
  assert.deepEqual(pools, [sample.expected, sample.expected]);
  assert.equal(admitted.length, 1, 'fixed completion slices survive query transitions');
  assert.equal(localStarts, 0);
  assert.ok(proofTelemetry.length > 0, 'exact completion publishes phase-correct worker telemetry');
  assert.ok(proofTelemetry.some((telemetry) => telemetry.active === sample.expected),
    'active telemetry reports the remote lanes that are actually computing');
  assert.equal(managerWarmSteps, 0,
    'a dedicated control-only manager cannot run a hidden advisory compute lane');
}

// A dedicated manager starts ready-first dispatch while remote initialization
// is still pending, but never turns initialization latency into hidden local
// proof work.
{
  let queryIssued = false;
  let taskIssued = false;
  let remoteInitializationStarted = false;
  let remoteInitializationCompleted = false;
  let dispatchWaitedForReady = false;
  let resumeReady!: () => void;
  const ready = new Promise<void>((resolve) => { resumeReady = resolve; });
  let receiptMerged = false;
  let drained = false;
  await new DistributedWasmJobRunner({
    ...wasm,
    distributed_finish_start: () => null,
    distributed_finish_parallel_configure() {},
    distributed_finish_parallel_admit: () => true,
    distributed_finish_parallel_prepare() {
      if (queryIssued) return null;
      queryIssued = true;
      return Uint8Array.of(1).buffer;
    },
    distributed_finish_parallel_guarded_query: () => Uint8Array.of(1).buffer,
    distributed_finish_parallel_task() {
      if (taskIssued) return null;
      taskIssued = true;
      return Uint8Array.of(7).buffer;
    },
    distributed_finish_parallel_merge() { receiptMerged = true; },
    distributed_finish_parallel_local_start() { throw new Error('dedicated manager owns no proof shard'); },
    distributed_finish_parallel_local_advance: () => true,
    distributed_finish_parallel_found: () => false,
    distributed_finish_parallel_warm_advance() {
      throw new Error('dedicated manager must not compute while remote workers initialize');
    },
    distributed_finish_advance(job: number) {
      assert.ok(remoteInitializationCompleted && receiptMerged && drained);
      return wasm.distributed_finish(job, 2);
    }
  } as ClearraWasmModule, 992, 'ready-first-dedicated-manager', {
    ...finishHost, logicalProcessorCount: 3
  }, {
    ...pool,
    async initialize(_q: unknown, _c: unknown, _m: unknown, _o: unknown, _r: unknown, _h: unknown, kind?: string) {
      if (kind !== 'exact-at-most') return;
      remoteInitializationStarted = true;
      queueMicrotask(() => {
        remoteInitializationCompleted = true;
        resumeReady();
      });
      await ready;
    },
    async enqueueFromSource(take: () => ArrayBuffer | null | Promise<ArrayBuffer | null>, merge: (receipt: ArrayBuffer) => void | Promise<void>) {
      assert.ok(remoteInitializationStarted);
      dispatchWaitedForReady ||= !remoteInitializationCompleted;
      await ready;
      const task = await take();
      if (task === null) return false;
      await merge(task);
      return true;
    },
    async completeAtomicTasks() { drained = true; return 2; }
  } as never).run('clearra pc minimals --patterns P7', { ...plan, workerCount: 2 }, () => {});
  assert.equal(dispatchWaitedForReady, true,
    'remote task dispatch begins before the full initialization promise resolves');
}

{
  let attempts = 0;
  let issued = 0;
  let exactInitializations = 0;
  const runner = new DistributedWasmJobRunner({
    ...wasm,
    distributed_finish_start: () => null,
    distributed_finish_parallel_prepare: () => new ArrayBuffer(0),
    distributed_finish_parallel_configure() {},
    distributed_finish_parallel_admit() { attempts += 1; return false; },
    distributed_finish_parallel_guarded_query() { throw new Error('declined memory has no packet authority'); },
    distributed_finish_parallel_task() { issued += 1; return null; },
    distributed_finish_parallel_merge() {},
    distributed_finish_parallel_local_start: () => false,
    distributed_finish_parallel_local_advance: () => true,
    distributed_finish_advance: () => null
  }, 991, 'guarded-memory-decline', { ...finishHost, logicalProcessorCount: 12 }, {
    ...pool,
    async initialize(_q: unknown, _c: unknown, _m: unknown, _o: unknown, _r: unknown, _h: unknown, kind?: string) {
      exactInitializations += Number(kind === 'exact-at-most');
    }
  } as never);
  await assert.rejects(runner.run('clearra pc minimals --patterns P7', { ...plan, workerCount: 11 }, () => {}),
    /whole-job memory admission unavailable/);
  assert.equal(attempts, 1, 'resource decline preserves requested N and never enables manager computation');
  assert.equal(issued, 0);
  assert.equal(exactInitializations, 0);
}

function verifierFlags(value: boolean) {
  return {
    geometryNodes: value,
    candidatesVerified: value,
    buildNodes: value,
    coverageChecks: value
  };
}

function coreFlags(value: boolean) {
  return {
    geometryNodes: value,
    candidateCount: value,
    candidateFamilyCount: value,
    buildNodes: value,
    coverageChecks: value,
    passIndex: value,
    passCount: value,
    layerIndex: value,
    layerCount: value,
    layerDone: value,
    layerTotal: value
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
