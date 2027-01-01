import assert from 'node:assert/strict';
import { mock } from 'node:test';

// SRP rationale: this executable contract's single change reason is the verifier
// pool's exact delegated-work lifecycle across readiness, failure, cancellation
// and drain. Fake workers and timing controls exercise that pool contract;
// they do not implement search or replace the durable journal's authority.

import { VerifierCoverageUnion } from '../src/workers/VerifierCoverageUnion.ts';
import { ClearraVerifierPool } from '../src/workers/ClearraVerifierPool.ts';
import { ClearraWasmRuntimeError } from '../src/workers/clearraWasmRuntime.ts';
import { VerifierTransportProfile } from '../src/workers/VerifierTransportProfile.ts';
import {
  DurableDelegationAuthority,
  MemoryDelegationJournal
} from '../src/workers/DurableDelegationJournal.ts';

async function bounded<T>(label: string, operation: Promise<T>): Promise<T> {
  let timeout: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([
      operation,
      new Promise<never>((_, reject) => {
        timeout = setTimeout(
          () => reject(new Error(`${label} did not settle`)),
          2_000
        );
      })
    ]);
  } finally {
    if (timeout !== undefined) clearTimeout(timeout);
  }
}

type WorkerMessage = {
  initializationTaskId?: string;
  initialization?: string | ArrayBuffer;
  type: string;
  profile?: number | null;
  wire?: ArrayBuffer | null;
  bytes?: ArrayBuffer | null;
  seed?: ArrayBuffer | null;
  session?: number;
  reservedBytes?: number;
  requestId?: number;
  batch?: ArrayBuffer;
  offer?: {
    taskId: string;
    fencingTokenDecimal: string;
  };
  delegation?: {
    taskId: string;
    fencingTokenDecimal: string;
  };
  taskId?: string;
  fencingTokenDecimal?: string;
};

class FakeVerifierWorker {
  onmessage: ((event: MessageEvent) => void) | null = null;
  onerror: ((event: ErrorEvent) => void) | null = null;
  onmessageerror: (() => void) | null = null;
  private listeners = new Map<string, Set<(event: MessageEvent) => void>>();
  private consumed: number[] = [];
  private consumeCount = 0;
  private staged = new Map<string, WorkerMessage>();
  terminated = false;

  constructor(private readonly failOnSecondConsume: boolean) {}

  addEventListener(type: string, listener: (event: MessageEvent) => void) {
    const listeners = this.listeners.get(type) ?? new Set();
    listeners.add(listener);
    this.listeners.set(type, listeners);
  }

  removeEventListener(type: string, listener: (event: MessageEvent) => void) {
    this.listeners.get(type)?.delete(listener);
  }

  postMessage(message: WorkerMessage) {
    queueMicrotask(() => this.handle(message));
  }

  terminate() {
    this.terminated = true;
  }

  private handle(message: WorkerMessage) {
    if (this.terminated) return;
    if (message.type === 'delegation-offer') {
      this.emit(delegationAccepted(message));
      return;
    }
    if (message.type === 'prewarm') {
      this.emit({ type: 'prewarmed' });
      return;
    }
    if (message.type === 'accelerator-synopsis') {
      this.emit({ type: 'accelerator-synopsis-ready', applied: Boolean(message.wire) });
      return;
    }
    if (message.type === 'accelerator-pack') {
      this.emit({ type: 'accelerator-pack-ready', applied: Boolean(message.seed) });
      return;
    }
    if (message.type === 'delegation-run') {
      const staged = this.staged.get(message.taskId!);
      if (!staged || staged.delegation?.fencingTokenDecimal !== message.fencingTokenDecimal) {
        throw new Error('missing staged verifier executable');
      }
      this.staged.delete(message.taskId!);
      this.handleExecutable(staged);
      return;
    }
    if (
      message.type === 'initialize' ||
      message.type === 'consume' ||
      message.type === 'finish'
    ) {
      const delegation = message.delegation!;
      this.staged.set(delegation.taskId, message);
      this.emit({
        type: 'delegation-started',
        taskId: delegation.taskId,
        fencingTokenDecimal: delegation.fencingTokenDecimal
      });
      return;
    }
  }

  protected handleExecutable(message: WorkerMessage) {
    if (message.type === 'initialize') {
      this.consumed = [];
      this.consumeCount = 0;
      this.emit({ type: 'ready' });
      return;
    }
    if (message.type === 'consume') {
      this.consumeCount += 1;
      if (this.failOnSecondConsume && this.consumeCount === 2) {
        this.onerror?.({ message: 'synthetic worker transport failure' } as ErrorEvent);
        return;
      }
      this.consumed.push(new Uint8Array(message.batch!)[0]);
      this.emit({
        type: 'consumed',
        requestId: message.requestId,
        candidateCount: 1,
        candidateCountAvailable: true,
        candidateCountExact: true,
        partial: null,
        progress: exactVerifierProgress(this.consumed.length)
      });
      return;
    }
    const total = this.consumed.reduce((sum, value) => sum + value, 0);
    this.emit({
      type: 'finished',
      requestId: message.requestId,
      partial: Uint8Array.of(total).buffer
    });
  }

  protected emit(data: unknown) {
    const event = { data } as MessageEvent;
    for (const listener of this.listeners.get('message') ?? []) listener(event);
    this.onmessage?.(event);
  }
}

function coverageWire(count: number, ...words: number[]): ArrayBuffer {
  const wire = new ArrayBuffer(4 + words.length * 4);
  const view = new DataView(wire);
  view.setUint32(0, count, true);
  words.forEach((word, i) => view.setUint32(4 + i * 4, word, true));
  return wire;
}

// Invalid dimensions and bits outside the final word cannot saturate a union.
// Successful union notifies contributors once, including late participants.
{
  const union = new VerifierCoverageUnion();
  const hints: string[] = [];
  const peer = (name: string) => ({ hintCoverage() { hints.push(name); } });
  const a = peer('a'), b = peer('b'), c = peer('c');
  union.add(a, coverageWire(0, 0));
  union.add(a, coverageWire(33, 0xffffffff));
  union.add(a, coverageWire(33, 0xffffffff, 3));
  union.add(a, coverageWire(33, 0xfffffffe, 0));
  union.add(b, coverageWire(32, 0xffffffff));
  union.add(b, coverageWire(33, 1, 0));
  assert.deepEqual(hints, []);
  union.add(a, coverageWire(33, 0, 1));
  assert.deepEqual(hints, ['a', 'b']);
  union.add(a, coverageWire(33, 0, 1));
  union.add(c, coverageWire(33, 0, 1));
  assert.deepEqual(hints, ['a', 'b', 'c']);
}

// Reused workers cannot apply stale snapshots to a subsequent consume or run.
{
  class CoverageWorker extends FakeVerifierWorker {
    initialization = '';
    hints: string[] = [];
    previousConsume = 0;
    override postMessage(message: WorkerMessage) {
      if (message.type === 'coverage-hint') this.hints.push(message.initializationTaskId!);
      else super.postMessage(message);
    }
    protected override handleExecutable(message: WorkerMessage) {
      if (message.type === 'initialize') this.initialization = message.delegation!.taskId;
      if (message.type === 'consume') {
        this.emit({ type: 'coverage-snapshot', requestId: this.previousConsume,
          wire: coverageWire(32, 0xffffffff) });
        this.previousConsume = message.requestId!;
        this.emit({ type: 'coverage-snapshot', requestId: message.requestId,
          wire: coverageWire(32, new Uint8Array(message.batch!)[0] === 1 ? 1 : 0xfffffffe) });
      }
      super.handleExecutable(message);
    }
  }
  const worker = new CoverageWorker(false);
  const pool = new ClearraVerifierPool(() => worker as unknown as Worker);
  const enqueue = async (value: number) => {
    await pool.enqueue(Uint8Array.of(value).buffer, () => { throw new Error('unexpected partial'); });
    await pool.waitForIdle();
  };
  try {
    await pool.initialize('first', 1);
    await enqueue(1);
    assert.deepEqual(worker.hints, []);
    await enqueue(2);
    const first = worker.initialization;
    assert.deepEqual(worker.hints, [first]);
    await pool.finish(() => undefined);
    await pool.initialize('second', 1);
    await enqueue(2);
    assert.deepEqual(worker.hints, [first]);
    await enqueue(1);
    assert.notEqual(worker.initialization, first);
    assert.deepEqual(worker.hints, [first, worker.initialization]);
    await pool.finish(() => undefined);
  } finally { pool.cancel(); }
}

const workers: FakeVerifierWorker[] = [];
const pool = new ClearraVerifierPool(() => {
  const worker = new FakeVerifierWorker(workers.length === 0);
  workers.push(worker);
  return worker as unknown as Worker;
});

await bounded(
  'replay initialize',
  pool.initialize('clearra pc --lines 4', 1, undefined, 'contract-owner', 'replay-state')
);
await bounded('replay first enqueue', pool.enqueue(Uint8Array.of(1).buffer, () => undefined));
await bounded('replay first idle', pool.waitForIdle());
await bounded('replay retry enqueue', pool.enqueue(Uint8Array.of(2).buffer, () => undefined));
await assert.rejects(
  bounded('replay retry idle', pool.waitForIdle()),
  /synthetic worker transport failure/
);

assert.equal(workers.length, 1);
assert.equal(workers[0].terminated, true);

// A worker may fail its resource admission before producing a receipt. Keep
// its typed evidence across both initialization and task/finalization replies.
{
  const report = {
    solver_executed: false, memory_status: 'not-executed', truncated: false,
    truncation_reason: null, peak_frontier_states: 0, peak_candidate_rows: 0,
    peak_hash_buckets: 0, peak_gpu_bytes: 0, peak_cpu_bytes: 0,
    build_worker_backlog_peak: 0, coverage_rows_emitted: 0, probability_complete: false,
    execution_availability: {
      state: 'exhausted', reason: 'memory-budget-exceeded', surface: 'browser-wasm32',
      descriptor_pattern_count: null, dense_pattern_count: null,
      required_dense_bytes: null, required_memory_bytes: '134217728'
    }, result_completeness: 'not-executed'
  } as const;
  for (const phase of ['initialize', 'consume', 'finish']) {
    class ResourceFailureWorker extends FakeVerifierWorker {
      protected override handleExecutable(message: WorkerMessage) {
        if (message.type !== phase) { super.handleExecutable(message); return; }
        this.emit(structuredClone({ type: 'failed', requestId: message.requestId,
          code: 'E_WASM_RESOURCE_ADMISSION', message: 'bounded admission failure', resourceReport: report }));
      }
    }
    const worker = new ResourceFailureWorker(false);
    const pool = new ClearraVerifierPool(() => worker as unknown as Worker);
    const run = async () => {
      await pool.initialize(new ArrayBuffer(0), 1, undefined, `resource-${phase}`);
      if (phase === 'consume') {
        await pool.enqueue(Uint8Array.of(1).buffer, () => { throw new Error('no failed receipt is applicable'); });
        await pool.waitForIdle();
      } else {
        await pool.finish(() => { throw new Error('no failed receipt is applicable'); });
      }
    };
    try {
      await assert.rejects(bounded(`typed ${phase} failure`, run()), error => {
        assert.ok(error instanceof ClearraWasmRuntimeError);
        assert.equal(error.diagnosticCode, 'E_WASM_RESOURCE_ADMISSION');
        assert.deepEqual(error.resourceReport, report, phase);
        return true;
      });
    } finally { pool.cancel(); }
    assert.equal(worker.terminated, true);
  }
}

class SynopsisVerifierWorker extends FakeVerifierWorker {
  readonly controls: { profile: number | null; bytes: number }[] = [];
  constructor() { super(false); }
  override postMessage(message: WorkerMessage) {
    if (message.type === 'accelerator-synopsis') {
      this.controls.push({ profile: message.profile ?? null, bytes: message.wire?.byteLength ?? 0 });
    }
    super.postMessage(message);
  }
}
const synopsisWorkers: SynopsisVerifierWorker[] = [];
const synopsisPool = new ClearraVerifierPool(() => {
  const worker = new SynopsisVerifierWorker();
  synopsisWorkers.push(worker);
  return worker as unknown as Worker;
});
const synopsisWire = Uint8Array.of(1, 2, 3).buffer;
await bounded('summary before job', synopsisPool.initialize(
  'clearra pc --lines 4', 2, undefined, 'synopsis-owner', 'atomic-task',
  undefined, 'geometry-verifier', { profile: 3, wire: synopsisWire, maximumPeers: 2 }
));
assert.deepEqual(synopsisWorkers.map(worker => worker.controls[0]), [
  { profile: 3, bytes: 3 }, { profile: 3, bytes: 3 }
]);
await bounded('summary job drain', synopsisPool.finish(() => undefined));
await bounded('disabled summary clears peer state', synopsisPool.initialize(
  'clearra pc --lines 4', 2, undefined, 'synopsis-owner'
));
assert.ok(synopsisWorkers.every(worker => worker.controls.at(-1)?.profile === null));
synopsisPool.cancel();

class ConditionedVerifierWorker extends FakeVerifierWorker {
  readonly controls: { profile: number | null; bytes: number }[] = [];
  readonly replies: ArrayBuffer[] = [];
  session = 0;
  constructor() { super(false); }
  override postMessage(message: WorkerMessage, transfer?: Transferable[]) {
    const delivered = transfer?.length
      ? structuredClone(message, { transfer }) as WorkerMessage : message;
    if (delivered.type === 'accelerator-pack') {
      this.controls.push({ profile: delivered.profile ?? null, bytes: delivered.seed?.byteLength ?? 0 });
      this.session = delivered.session ?? 0;
    }
    if (delivered.type === 'conditioned-reply' && delivered.wire) this.replies.push(delivered.wire);
    super.postMessage(delivered);
  }
  query(session = this.session, wire = Uint8Array.of(4).buffer) {
    this.emit({ type: 'conditioned-queries', profile: 1, session, wire });
  }
}
const conditionedWorkers: ConditionedVerifierWorker[] = [];
const conditionedPool = new ClearraVerifierPool(() => {
  const worker = new ConditionedVerifierWorker();
  conditionedWorkers.push(worker);
  return worker as unknown as Worker;
});
const conditionedBytes = Uint8Array.of(7, 8, 9).buffer;
let conditionedQueryCount = 0;
await bounded('bounded relation peers share one host owner', conditionedPool.initialize(
  'clearra pc --lines 4', 2, undefined, 'conditioned-owner', 'atomic-task',
  undefined, 'geometry-verifier', null,
  { profile: 1, seed: conditionedBytes,
    identity: 'qualified-generation', reservedBytes: 1024 * 1024,
    maximumPeers: 2, answerQueries: wire => { conditionedQueryCount++; return wire.slice(0); } }
));
assert.equal(conditionedBytes.byteLength, 3, 'small seed remains reusable; full pack never enters the pool');
assert.deepEqual(conditionedWorkers.map(worker => worker.controls.length), [1, 1]);
assert.deepEqual(conditionedWorkers[0].controls[0], { profile: 1, bytes: 3 });
conditionedWorkers.forEach(worker => worker.query());
await Promise.resolve();
assert.equal(conditionedQueryCount, 2, 'every peer can query the same qualified root owner');
assert.ok(conditionedWorkers.every(worker => new Uint8Array(worker.replies[0])[0] === 4));
await bounded('conditioned job drain', conditionedPool.finish(() => undefined));
await bounded('conditioned owner cleared before exact job', conditionedPool.initialize(
  'clearra pc --lines 4', 2, undefined, 'conditioned-owner'
));
assert.deepEqual(conditionedWorkers[0].controls.at(-1), { profile: null, bytes: 0 });
assert.deepEqual(conditionedWorkers[1].controls.at(-1), { profile: null, bytes: 0 });
conditionedWorkers.forEach(worker => worker.query());
await Promise.resolve();
assert.equal(conditionedQueryCount, 2, 'stale replies/queries after opt-out cannot use the old owner');
conditionedPool.cancel();

const oversizedRelationWorkers: ConditionedVerifierWorker[] = [];
const oversizedRelationPool = new ClearraVerifierPool(() => {
  const worker = new ConditionedVerifierWorker(); oversizedRelationWorkers.push(worker);
  return worker as unknown as Worker;
});
await bounded('optional relation does not reduce requested workers', oversizedRelationPool.initialize(
  'clearra pc --lines 4', 2, undefined, 'bounded-owner', 'atomic-task', undefined,
  'geometry-verifier', null, { profile: 1, seed: conditionedBytes, identity: 'qualified-generation',
    reservedBytes: 1024 * 1024, maximumPeers: 1, answerQueries: () => { throw new Error('must not query'); } }
));
assert.equal(oversizedRelationWorkers.length, 2);
assert.ok(oversizedRelationWorkers.every(worker => worker.controls.length === 0));
oversizedRelationPool.cancel();

const corruptRelationWorkers: ConditionedVerifierWorker[] = [];
const corruptRelationPool = new ClearraVerifierPool(() => {
  const worker = new ConditionedVerifierWorker(); corruptRelationWorkers.push(worker);
  return worker as unknown as Worker;
});
await bounded('fatal broker setup', corruptRelationPool.initialize(
  'clearra pc --lines 4', 1, undefined, 'corrupt-owner', 'atomic-task', undefined,
  'geometry-verifier', null, { profile: 1, seed: conditionedBytes, identity: 'qualified-generation',
    reservedBytes: 1024 * 1024, maximumPeers: 1, answerQueries: () => { throw new Error('snapshot invalid'); } }
));
// A cache/proof failure is fatal even while no candidate batch is pending:
// previously sealed partials may have used this relation generation.
corruptRelationWorkers[0].query();
await Promise.resolve();
await assert.rejects(corruptRelationPool.waitForIdle(), /snapshot invalid/);
assert.equal(corruptRelationWorkers[0].terminated, true);
corruptRelationPool.cancel();

class StalledSynopsisWorker extends FakeVerifierWorker {
  constructor() { super(false); }
  override postMessage(message: WorkerMessage) {
    if (message.type === 'accelerator-synopsis') return;
    super.postMessage(message);
  }
}
const stalledSynopsisPool = new ClearraVerifierPool(
  () => new StalledSynopsisWorker() as unknown as Worker
);
const stalledSetup = stalledSynopsisPool.initialize(
  'clearra pc --lines 4', 1, undefined, '', 'atomic-task', undefined,
  'geometry-verifier', { profile: 3, wire: synopsisWire, maximumPeers: 1 }
);
await new Promise(resolve => setTimeout(resolve, 0));
stalledSynopsisPool.cancel();
await bounded('cancelled synopsis setup settles', stalledSetup);
assert.equal(stalledSynopsisPool.progressSnapshot().workerCount, 0);

class StreamingVerifierWorker {
  onmessage: ((event: MessageEvent) => void) | null = null;
  onerror: ((event: ErrorEvent) => void) | null = null;
  onmessageerror: (() => void) | null = null;
  private listeners = new Map<string, Set<(event: MessageEvent) => void>>();
  private staged = new Map<string, WorkerMessage>();
  terminated = false;

  constructor(private readonly failAfterPartial: boolean) {}

  addEventListener(type: string, listener: (event: MessageEvent) => void) {
    const listeners = this.listeners.get(type) ?? new Set();
    listeners.add(listener);
    this.listeners.set(type, listeners);
  }

  removeEventListener(type: string, listener: (event: MessageEvent) => void) {
    this.listeners.get(type)?.delete(listener);
  }

  postMessage(message: WorkerMessage) {
    queueMicrotask(() => this.handle(message));
  }

  terminate() {
    this.terminated = true;
  }

  private handle(message: WorkerMessage) {
    if (this.terminated) return;
    if (message.type === 'delegation-offer') {
      this.emit(delegationAccepted(message));
      return;
    }
    if (message.type === 'prewarm') {
      this.emit({ type: 'prewarmed' });
      return;
    }
    if (message.type === 'accelerator-synopsis') {
      this.emit({ type: 'accelerator-synopsis-ready', applied: false });
      return;
    }
    if (message.type === 'delegation-run') {
      const staged = this.staged.get(message.taskId!);
      if (!staged || staged.delegation?.fencingTokenDecimal !== message.fencingTokenDecimal) {
        throw new Error('missing staged verifier executable');
      }
      this.staged.delete(message.taskId!);
      this.execute(staged);
      return;
    }
    if (
      message.type === 'initialize' ||
      message.type === 'consume' ||
      message.type === 'finish'
    ) {
      const delegation = message.delegation!;
      this.staged.set(delegation.taskId, message);
      this.emit({
        type: 'delegation-started',
        taskId: delegation.taskId,
        fencingTokenDecimal: delegation.fencingTokenDecimal
      });
      return;
    }
  }

  private execute(message: WorkerMessage) {
    if (message.type === 'initialize') {
      this.emit({ type: 'ready' });
      return;
    }
    if (message.type === 'consume') {
      this.emit({ type: 'partial', requestId: message.requestId, partial: Uint8Array.of(7).buffer });
      if (this.failAfterPartial) {
        this.onerror?.({ message: 'synthetic post-commit transport failure' } as ErrorEvent);
        return;
      }
      this.emit({
        type: 'consumed',
        requestId: message.requestId,
        candidateCount: 1,
        candidateCountAvailable: true,
        candidateCountExact: true,
        partial: null,
        progress: exactVerifierProgress(1)
      });
      return;
    }
    this.emit({ type: 'finished', requestId: message.requestId, partial: new ArrayBuffer(0) });
  }

  private emit(data: unknown) {
    const event = { data } as MessageEvent;
    for (const listener of this.listeners.get('message') ?? []) listener(event);
    this.onmessage?.(event);
  }
}

function exactVerifierProgress(candidateCount: number) {
  return {
    geometryNodes: 0,
    candidateCount,
    buildNodes: 0,
    coverageChecks: 0,
    availability: {
      geometryNodes: true,
      candidateCount: true,
      buildNodes: true,
      coverageChecks: true
    },
    exactness: {
      geometryNodes: true,
      candidateCount: true,
      buildNodes: true,
      coverageChecks: true
    }
  };
}

function delegationAccepted(message: WorkerMessage) {
  if (!message.offer) throw new Error('delegation offer is absent');
  return {
    type: 'delegation-accepted',
    acceptance: {
      taskId: message.offer.taskId,
      fencingTokenDecimal: message.offer.fencingTokenDecimal,
      workerId: '1',
      reservationSha256: '33'.repeat(32)
    }
  };
}

// A failed storage open must reject an owned initialization, never a warmup
// or a serial job. No offer or executable message may cross that failure.
{
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'indexedDB');
  let opens = 0;
  const messages: string[] = [];
  class JournalProbe extends FakeVerifierWorker {
    override postMessage(message: WorkerMessage) {
      messages.push(message.type);
      super.postMessage(message);
    }
  }
  Object.defineProperty(globalThis, 'indexedDB', {
    configurable: true,
    value: { open() { opens++; throw new Error('journal storage unavailable'); } }
  });
  const probe = new ClearraVerifierPool(() => new JournalProbe(false) as unknown as Worker);
  try {
    await bounded('storage-free prewarm', probe.prewarm(2));
    assert.equal(opens, 0);
    await assert.rejects(bounded('owned journal failure', probe.initialize('test', 2)), /journal storage unavailable/);
    assert.equal(opens, 1);
    assert.deepEqual(messages, ['prewarm', 'prewarm']);
  } finally {
    probe.cancel();
    if (previous) Object.defineProperty(globalThis, 'indexedDB', previous);
    else Reflect.deleteProperty(globalThis, 'indexedDB');
  }
}

const streamingWorkers: StreamingVerifierWorker[] = [];
const streamingPool = new ClearraVerifierPool(() => {
  const worker = new StreamingVerifierWorker(streamingWorkers.length === 0);
  streamingWorkers.push(worker);
  return worker as unknown as Worker;
});
const streamed: number[] = [];
await bounded(
  'streaming initialize',
  streamingPool.initialize(
    new ArrayBuffer(0),
    1,
    undefined,
    'streaming-contract-owner',
    'streaming'
  )
);
await bounded(
  'streaming enqueue',
  streamingPool.enqueue(Uint8Array.of(9).buffer, (partial) =>
    streamed.push(new Uint8Array(partial)[0])
  )
);
await assert.rejects(
  bounded('streaming idle', streamingPool.waitForIdle()),
  /synthetic post-commit transport failure/
);

assert.equal(streamingWorkers.length, 1);
assert.equal(streamingWorkers[0].terminated, true);
assert.deepEqual(streamed, [], 'streamed partial must not escape before immutable result sealing');

class FullInitializationVerifierWorker extends FakeVerifierWorker {
  constructor(
    failOnSecondConsume: boolean,
    private readonly initializeImmediately: boolean
  ) {
    super(failOnSecondConsume);
  }

  override postMessage(message: WorkerMessage) {
    if (message.type === 'initialize' && !this.initializeImmediately) return;
    super.postMessage(message);
  }
}

const fullInitializationWorkers: FullInitializationVerifierWorker[] = [];
const fullInitializationPool = new ClearraVerifierPool(() => {
  const worker = new FullInitializationVerifierWorker(
    false,
    fullInitializationWorkers.length === 0
  );
  fullInitializationWorkers.push(worker);
  return worker as unknown as Worker;
}, {
  initializationTimeoutMs: 25
});

await assert.rejects(
  bounded(
    'full verifier initialization',
    fullInitializationPool.initialize(
      new ArrayBuffer(0),
      2,
      undefined,
      'full-initialization-contract-owner',
      'atomic-task'
    )
  ),
  /initialization timed out/
);
assert.equal(fullInitializationWorkers.length, 2);
assert.equal(
  fullInitializationWorkers.filter((worker) => worker.terminated).length,
  2
);

class ProgressiveInitializationVerifierWorker extends FakeVerifierWorker {
  private heldInitialization: WorkerMessage | null = null;
  consumePostCount = 0;

  constructor(private readonly initializeImmediately: boolean) {
    super(false);
  }

  override postMessage(message: WorkerMessage) {
    if (message.type === 'initialize' && !this.initializeImmediately) {
      this.heldInitialization = message;
      return;
    }
    if (message.type === 'consume') this.consumePostCount += 1;
    super.postMessage(message);
  }

  releaseInitialization() {
    const message = this.heldInitialization;
    this.heldInitialization = null;
    if (message) super.postMessage(message);
  }
}

class GatedResultVerifierWorker extends FakeVerifierWorker {
  readonly started = signal();
  private held: WorkerMessage | null = null;
  constructor() { super(false); }
  protected override handleExecutable(message: WorkerMessage) {
    if (message.type === 'consume') {
      this.held = message;
      this.started.resolve();
      return;
    }
    super.handleExecutable(message);
  }
  releaseResult() {
    assert.ok(this.held);
    const message = this.held;
    this.held = null;
    super.handleExecutable(message);
  }
}
const progressWorkers: GatedResultVerifierWorker[] = [];
const resultProgressPool = new ClearraVerifierPool(() => {
  const worker = new GatedResultVerifierWorker();
  progressWorkers.push(worker);
  return worker as unknown as Worker;
});
await bounded('result wait initialization', resultProgressPool.initialize(new ArrayBuffer(0), 2));
await resultProgressPool.enqueue(Uint8Array.of(5).buffer, () => undefined);
await resultProgressPool.enqueue(Uint8Array.of(9).buffer, () => undefined);
await bounded('both result tasks started', Promise.all(progressWorkers.map(w => w.started.promise)));
let resultProgressObserved = false;
const resultProgress = resultProgressPool.waitForTaskProgress().then(() => { resultProgressObserved = true; });
await Promise.resolve();
assert.equal(resultProgressObserved, false, 'result wait cannot complete before a committed reply');
progressWorkers[1].releaseResult();
await bounded('first result commits without slow sibling', resultProgress);
assert.equal(resultProgressPool.progressSnapshot().candidatesVerified, 1);
assert.equal(resultProgressPool.progressSnapshot().activeWorkers, 1);
progressWorkers[0].releaseResult();
await bounded('remaining result commits', resultProgressPool.waitForIdle());
await assert.rejects(resultProgressPool.waitForTaskProgress(), /without an in-flight/);
await bounded('result wait pool finishes', resultProgressPool.finish(() => undefined));

const cancelledProgressWorker = new GatedResultVerifierWorker();
const cancelledProgressPool = new ClearraVerifierPool(() => cancelledProgressWorker as unknown as Worker);
await bounded('cancelled result wait initialize', cancelledProgressPool.initialize(new ArrayBuffer(0), 1));
await cancelledProgressPool.enqueue(Uint8Array.of(1).buffer, () => undefined);
await bounded('cancelled result task starts', cancelledProgressWorker.started.promise);
const cancelledProgress = assert.rejects(cancelledProgressPool.waitForTaskProgress(), /terminated|inactive|cancel/i);
cancelledProgressPool.cancel();
await bounded('cancellation wakes result wait', cancelledProgress);

const progressiveInitializationWorkers: ProgressiveInitializationVerifierWorker[] = [];
const progressiveInitializationPool = new ClearraVerifierPool(() => {
  const worker = new ProgressiveInitializationVerifierWorker(
    progressiveInitializationWorkers.length === 0
  );
  progressiveInitializationWorkers.push(worker);
  return worker as unknown as Worker;
});
const progressiveInitialization = progressiveInitializationPool.initialize(
  new ArrayBuffer(0),
  2,
  undefined,
  'progressive-initialization-contract-owner',
  'atomic-task'
);
let completeInitializationSettled = false;
void progressiveInitialization.then(() => {
  completeInitializationSettled = true;
});
await bounded(
  'first ready verifier consumes before full initialization',
  progressiveInitializationPool.enqueue(Uint8Array.of(5).buffer, () => undefined)
);
await bounded(
  'progressive verifier first batch',
  progressiveInitializationPool.waitForIdle()
);
assert.equal(completeInitializationSettled, false);
assert.equal(progressiveInitializationWorkers[0].consumePostCount, 1);
assert.equal(progressiveInitializationWorkers[1].consumePostCount, 0);
assert.equal(progressiveInitializationPool.progressSnapshot().readyWorkers, 1);
progressiveInitializationWorkers[1].releaseInitialization();
await bounded('progressive verifier full initialization', progressiveInitialization);
assert.equal(progressiveInitializationPool.progressSnapshot().readyWorkers, 2);
await bounded(
  'progressive verifier finish',
  progressiveInitializationPool.finish(() => undefined)
);

const terminalSubsetWorkers: ProgressiveInitializationVerifierWorker[] = [];
const terminalSubsetPool = new ClearraVerifierPool(() => {
  const worker = new ProgressiveInitializationVerifierWorker(
    terminalSubsetWorkers.length === 0
  );
  terminalSubsetWorkers.push(worker);
  return worker as unknown as Worker;
});
const terminalSubsetInitialization = terminalSubsetPool.initialize(
  new ArrayBuffer(0),
  2,
  undefined,
  'terminal-subset-contract-owner',
  'atomic-task'
);
await bounded(
  'terminal subset first ready verifier consumes',
  terminalSubsetPool.enqueue(Uint8Array.of(7).buffer, () => undefined)
);
await bounded('terminal subset first batch', terminalSubsetPool.waitForIdle());
assert.equal(terminalSubsetPool.progressSnapshot().readyWorkers, 1);
assert.equal(
  await bounded(
    'terminal subset finish does not wait for a never-ready initializer',
    terminalSubsetPool.finish(() => undefined, { readySubset: true })
  ),
  1
);
await bounded('retired terminal initializer settles', terminalSubsetInitialization);
assert.equal(terminalSubsetWorkers[0].terminated, false);
assert.equal(
  terminalSubsetWorkers[1].terminated,
  true,
  'producer completion retires only the verifier that never became ready'
);

{
  const journal = new MemoryDelegationJournal();
  const authority = await DurableDelegationAuthority.recover(journal);
  const delayedOffer = signal();
  const releaseOffer = signal();
  const finishPublished = signal();
  const releaseFinish = signal();
  let retiredTaskId = '';
  const offered = authority.offered.bind(authority);
  authority.offered = async (token) => {
    const offer = await offered(token);
    if (token.taskId.endsWith(':2:1:initialize')) {
      retiredTaskId = token.taskId;
      delayedOffer.resolve();
      await releaseOffer.promise;
    }
    return offer;
  };
  const publish = authority.publish.bind(authority);
  authority.publish = async (token) => {
    const permit = await publish(token);
    if (token.taskId.endsWith(':finish')) {
      finishPublished.resolve();
      await releaseFinish.promise;
    }
    return permit;
  };
  const workers: FakeVerifierWorker[] = [];
  const pool = new ClearraVerifierPool(() => {
    const worker = new FakeVerifierWorker(false);
    workers.push(worker);
    return worker as unknown as Worker;
  }, { delegationAuthority: authority });
  const initialization = pool.initialize('clearra pc --lines 4', 2, undefined, 'late-initialization-offer');
  void initialization.catch(() => undefined);
  try {
    await bounded('unready initializer is between its journal append and worker offer', delayedOffer.promise);
    await bounded('a ready worker accepts the batch', pool.enqueue(Uint8Array.of(7).buffer, () => undefined));
    const applied: number[] = [];
    const finishing = pool.finish((partial) => applied.push(new Uint8Array(partial)[0]), { readySubset: true });
    void finishing.catch(() => undefined);
    await bounded('surviving worker publishes its finish permit', finishPublished.promise);
    assert.equal(workers[1].terminated, true);
    releaseOffer.resolve();
    await bounded('retired initializer no longer owns the pool', initialization);
    assert.equal(workers[0].terminated, false);
    assert.equal(workers.length, 2, 'late journal replies cannot relaunch a retired initializer');
    const retiredPhases = (await journal.load()).filter((event) => event.taskId === retiredTaskId);
    assert.equal(retiredPhases.at(-1)?.phase, 'failed-closed');
    assert.ok(retiredPhases.every((event) => event.phase !== 'published'));
    releaseFinish.resolve();
    assert.equal(await bounded('surviving worker finishes after the retired journal reply', finishing), 1);
    assert.deepEqual(applied, [7]);
  } finally {
    releaseOffer.resolve();
    releaseFinish.resolve();
    pool.cancel();
  }
}

{
  const workers: FakeVerifierWorker[] = [];
  const pool = new ClearraVerifierPool(() => {
    const worker = new FakeVerifierWorker(false);
    workers.push(worker);
    return worker as unknown as Worker;
  });
  try {
    await bounded('idle failure initialize', pool.initialize('clearra pc --lines 4', 2));
    await bounded('idle failure issues an exact batch', pool.enqueue(Uint8Array.of(7).buffer, () => undefined));
    await bounded('idle failure leaves exact work on the first worker', pool.waitForIdle());
    workers[0].onerror?.({ message: 'ready verifier lost its state' } as ErrorEvent);
    await assert.rejects(
      bounded('previously ready worker cannot be discarded as an initializer',
        pool.finish(() => { throw new Error('cannot publish a partial family'); }, { readySubset: true })),
      /ready verifier lost its state/
    );
    assert.ok(workers.every((worker) => worker.terminated));
  } finally {
    pool.cancel();
  }
}

class PrewarmGateVerifierWorker extends FakeVerifierWorker {
  constructor() {
    super(false);
  }

  override postMessage(message: WorkerMessage) {
    if (message.type === 'prewarm') return;
    super.postMessage(message);
  }
}

const prewarmGateWorkers: PrewarmGateVerifierWorker[] = [];
const prewarmGatePool = new ClearraVerifierPool(() => {
  const worker = new PrewarmGateVerifierWorker();
  prewarmGateWorkers.push(worker);
  return worker as unknown as Worker;
});
const pendingPrewarm = prewarmGatePool.prewarm(2, undefined, 'prewarm-gate-owner');
await new Promise<void>((resolve) => setTimeout(resolve, 0));
prewarmGatePool.cancel();
await bounded('cancelled prewarm', pendingPrewarm);
assert.equal(prewarmGateWorkers.filter((worker) => worker.terminated).length, 2);

{
  class CachedPrewarmWorker extends FakeVerifierWorker {
    prewarmPosts = 0;
    initializePosts = 0;
    lastInitialization: WorkerMessage | null = null;
    constructor() { super(false); }
    override postMessage(message: WorkerMessage) {
      if (message.type === 'prewarm') this.prewarmPosts += 1;
      if (message.type === 'initialize') {
        this.initializePosts += 1;
        this.lastInitialization = message;
      }
      super.postMessage(message);
    }
  }
  const cachedWorkers: CachedPrewarmWorker[] = [];
  const cachedPool = new ClearraVerifierPool(() => {
    const worker = new CachedPrewarmWorker();
    cachedWorkers.push(worker);
    return worker as unknown as Worker;
  });
  const hostCapabilities = {
    logicalProcessorCount: 12, webGpuAvailable: false,
    crossOriginIsolated: true, transferByteCap: 32 * 1024 * 1024
  };
  const liveWorkers = () => cachedWorkers.filter((worker) => !worker.terminated);
  await cachedPool.prewarm(10, undefined, 'cached-owner', hostCapabilities);
  await cachedPool.prewarm(8, undefined, 'cached-owner', hostCapabilities);
  assert.equal(liveWorkers().length, 10, 'post-job eager warmup is a floor, not a shrink request');
  assert.equal(cachedWorkers.length, 10, 'smaller warmup does not recreate warm clients');
  assert.ok(liveWorkers().every((worker) => worker.prewarmPosts === 1));
  assert.equal(cachedPool.progressSnapshot().activeWorkers, 0);
  assert.equal(cachedPool.progressSnapshot().readyWorkers, 0);
  assert.equal(cachedPool.progressSnapshot().workerCount, 0);
  await assert.rejects(cachedPool.enqueue(Uint8Array.of(1).buffer, () => undefined), /cancelled/,
    'cached modules alone never grant task execution');

  // Remote pools 10/11 correspond to default 11 / full 12 total workers.
  // Explicit job initialization still admits exactly its requested count.
  for (const remoteCount of [10, 11, 10, 3]) {
    await bounded(`cached pool initialize ${remoteCount}`, cachedPool.initialize(
      new ArrayBuffer(0), remoteCount, undefined, 'cached-owner', 'atomic-task', hostCapabilities
    ));
    assert.equal(liveWorkers().length, remoteCount);
    assert.equal(cachedPool.progressSnapshot().workerCount, remoteCount);
    assert.equal(cachedPool.progressSnapshot().readyWorkers, remoteCount);
    assert.ok(liveWorkers().every((worker) => worker.initializePosts > 0));
    assert.ok(liveWorkers().every((worker) =>
      (worker.lastInitialization as WorkerMessage & { hostCapabilities?: unknown }).hostCapabilities === hostCapabilities),
    'every initialization still forwards current host capabilities through the authorized path');
    await bounded(`cached pool finish ${remoteCount}`, cachedPool.finish(() => undefined));
    await cachedPool.prewarm(8, undefined, 'cached-owner', hostCapabilities);
    assert.equal(liveWorkers().length, Math.max(remoteCount, 8));
    assert.equal(cachedPool.progressSnapshot().activeWorkers, 0);
    assert.equal(cachedPool.progressSnapshot().readyWorkers, 0);
    assert.equal(cachedPool.progressSnapshot().workerCount, 0);
  }
  const previousOwnerWorkers = liveWorkers();
  const obsolete = cachedPool.prewarm(8, undefined, 'short-lived-owner', hostCapabilities);
  await cachedPool.prewarm(8, undefined, 'replacement-owner', hostCapabilities);
  await obsolete;
  await cachedPool.prewarm(8, undefined, 'replacement-owner', hostCapabilities);
  assert.ok(liveWorkers().every(worker => worker.prewarmPosts === 1),
    'a late rejection from a previous owner cannot invalidate the new warmup');
  assert.ok(previousOwnerWorkers.every((worker) => worker.terminated),
    'a new module lifecycle still retires every cached worker from the old owner');
  assert.equal(liveWorkers().length, 8);
  cachedPool.cancel();
  assert.ok(cachedWorkers.every((worker) => worker.terminated),
    'cancellation releases all retained warm clients, not just the last job size');
}

{
  const authority = await DurableDelegationAuthority.recover(new MemoryDelegationJournal());
  const entered = signal();
  const release = signal();
  const originalTerminal = authority.resultAppliedAndCompleted.bind(authority);
  authority.resultAppliedAndCompleted = async (token) => {
    if (token.taskId.endsWith(':initialize')) {
      entered.resolve();
      await release.promise;
    }
    await originalTerminal(token);
  };
  const worker = new FakeVerifierWorker(false);
  const committedReadyPool = new ClearraVerifierPool(() => worker as unknown as Worker,
    { delegationAuthority: authority });
  const initialization = committedReadyPool.initialize(new ArrayBuffer(0), 1, undefined,
    'committed-ready-owner');
  void initialization.catch(() => undefined);
  try {
    await bounded('initialization waits for its durable terminal pair', entered.promise);
    assert.equal(committedReadyPool.progressSnapshot().readyWorkers, 0,
      'a ready message alone must not admit an uncommitted execution capability');
    release.resolve();
    await bounded('committed initializer becomes progressively ready', initialization);
    assert.equal(committedReadyPool.progressSnapshot().readyWorkers, 1);
    await bounded('committed ready worker finishes', committedReadyPool.finish(() => undefined));
  } finally {
    release.resolve();
    committedReadyPool.cancel();
  }
}

{
  class TerminalFailureWorker extends FakeVerifierWorker {
    consumePosts = 0;
    constructor() { super(false); }
    override postMessage(message: WorkerMessage) {
      if (message.type === 'consume') this.consumePosts += 1;
      super.postMessage(message);
    }
    protected override handleExecutable(message: WorkerMessage) {
      if (message.type !== 'consume') { super.handleExecutable(message); return; }
      this.emit({ type: 'consumed', requestId: message.requestId,
        candidateCount: 1, candidateCountAvailable: true, candidateCountExact: true,
        partial: Uint8Array.of(7).buffer, progress: exactVerifierProgress(1) });
    }
  }
  const journal = new MemoryDelegationJournal();
  const authority = await DurableDelegationAuthority.recover(journal);
  const worker = new TerminalFailureWorker();
  const guardedPool = new ClearraVerifierPool(() => worker as unknown as Worker, { delegationAuthority: authority });
  await guardedPool.initialize(new ArrayBuffer(0), 1, undefined, 'terminal-pair-failure');
  const entered = signal();
  const release = signal();
  const originalTerminal = authority.resultAppliedAndCompleted.bind(authority);
  authority.resultAppliedAndCompleted = async (token) => {
    entered.resolve();
    await release.promise;
    journal.failNextAppend(new Error('terminal pair commit failed'));
    await originalTerminal(token);
  };
  let applied = 0;
  await guardedPool.enqueue(Uint8Array.of(1).buffer, () => { applied += 1; });
  const idle = guardedPool.waitForIdle().then(() => null, (error: unknown) => error);
  const second = guardedPool.enqueue(Uint8Array.of(2).buffer, () => { applied += 1; })
    .then(() => null, (error: unknown) => error);
  await bounded('terminal commit blocks lease reuse', entered.promise);
  assert.equal(worker.consumePosts, 1);
  assert.equal(applied, 1);
  release.resolve();
  const results = await bounded('terminal failure poisons pending pool work', Promise.all([idle, second]));
  assert.ok(results.every((error) => error instanceof Error));
  assert.equal(worker.terminated, true);
  assert.equal(worker.consumePosts, 1, 'failed terminal ACK never frees an executable lease for the next task');
  assert.equal(applied, 1, 'failed ACK does not replay an already-applied immutable result');
  const consumeEvents = (await journal.load()).filter((event) => event.taskId.endsWith(':consume'));
  assert.equal(consumeEvents.at(-1)!.phase, 'failed-closed');
  assert.ok(consumeEvents.every((event) => !['result-applied', 'completed'].includes(event.phase)));
}

// A rejected old initializer can finish unwinding after a new query starts.
// Its generation must not fail or terminate the replacement pool.
let supersededFactoryCalls = 0;
const supersededPool = new ClearraVerifierPool(() =>
  (++supersededFactoryCalls === 1
    ? new PrewarmGateVerifierWorker()
    : new FakeVerifierWorker(false)) as unknown as Worker
);
const supersededInitialization = supersededPool.initialize(new ArrayBuffer(0), 1);
await new Promise<void>((resolve) => setTimeout(resolve, 0));
supersededPool.cancel();
const replacementInitialization = supersededPool.initialize(new ArrayBuffer(0), 1);
await bounded('superseded initializer settles without poisoning next query', supersededInitialization);
await bounded('replacement initializer stays active', replacementInitialization);
await bounded('replacement query consumes', supersededPool.enqueue(Uint8Array.of(3).buffer, () => undefined));
await bounded('replacement query receipts drain', supersededPool.completeAtomicTasks());

class ExactCancellationLatchWorker extends FakeVerifierWorker {
  cancellationIds: number[] = [];
  consumeIds: number[] = [];

  constructor() { super(false); }

  override postMessage(message: WorkerMessage) {
    if (message.type === 'cancel-exact-task') {
      this.cancellationIds.push(message.requestId!);
    }
    if (message.type === 'consume') this.consumeIds.push(message.requestId!);
    super.postMessage(message);
  }
}

const latchWorker = new ExactCancellationLatchWorker();
const latchPool = new ClearraVerifierPool(() => latchWorker as unknown as Worker);
await bounded('exact latch initialize', latchPool.initialize(new ArrayBuffer(0), 1, undefined, 'latch-owner', 'atomic-task', undefined, 'exact-at-most'));
// Both the active delegation gap and an already-issued task waiting for a
// client are represented by cancellation before the consume becomes pending.
latchPool.cancelExactTasks();
await bounded('late issued exact task still receives executable identity', latchPool.enqueue(Uint8Array.of(9).buffer, () => undefined));
await bounded('late cancelled exact task drains', latchPool.completeAtomicTasks());
assert.deepEqual(latchWorker.cancellationIds, latchWorker.consumeIds);
assert.equal(latchWorker.cancellationIds.length, 1);
await bounded('next exact query clears cancellation latch', latchPool.initialize(new ArrayBuffer(0), 1, undefined, 'latch-owner', 'atomic-task', undefined, 'exact-at-most'));
await bounded('next exact task executes normally', latchPool.enqueue(Uint8Array.of(10).buffer, () => undefined));
await bounded('next exact query drains', latchPool.completeAtomicTasks());
assert.equal(latchWorker.consumeIds.length, 2);
assert.equal(latchWorker.cancellationIds.length, 1, 'previous query cancellation cannot leak into next generation');

{
  const selectiveWorkers: ExactCancellationLatchWorker[] = [];
  const selective = new ClearraVerifierPool(() => {
    const worker = new ExactCancellationLatchWorker();
    selectiveWorkers.push(worker);
    return worker as unknown as Worker;
  });
  const key = (partition: number) => {
    const bytes = new Uint8Array(56); bytes[55] = partition; return bytes.buffer;
  };
  await selective.initialize(new ArrayBuffer(0), 2, undefined, 'selective-exact-cancel', 'atomic-task', undefined, 'exact-at-most');
  await selective.enqueueFromSource(() => Uint8Array.of(1).buffer, () => undefined, () => key(1));
  await selective.enqueueFromSource(() => Uint8Array.of(2).buffer, () => undefined, () => key(2));
  // Cancellation can arrive while the selected task is still publishing its
  // durable executable; it must latch for that task, but not the client's next.
  await selective.cancelRedundantExactTasks((value) => new Uint8Array(value)[55] === 1);
  await selective.cancelRedundantExactTasks((value) => new Uint8Array(value)[55] === 1);
  await selective.waitForIdle();
  assert.equal(selectiveWorkers.reduce((sum, worker) => sum + worker.cancellationIds.length, 0), 1);
  await selective.enqueueFromSource(() => Uint8Array.of(3).buffer, () => undefined, () => key(3));
  await selective.waitForIdle();
  assert.equal(selectiveWorkers.reduce((sum, worker) => sum + worker.cancellationIds.length, 0), 1,
    'one redundant parent does not cancel unrelated subsequent work');
  await selective.completeAtomicTasks();
  await selective.initialize(new ArrayBuffer(0), 1, undefined, 'selective-next-query');
  let staleKeys = 0;
  await selective.cancelRedundantExactTasks(() => { staleKeys += 1; return true; });
  assert.equal(staleKeys, 0, 'previous query routing keys are not retained');
  await assert.rejects(selective.enqueueFromSource(() => Uint8Array.of(4).buffer, () => undefined,
    () => new ArrayBuffer(16)), /full core identity/);
  selective.cancel();
}

// Only the pool's watchdog interval and monotonic clock are controlled. The
// outer bounded() timeout and asynchronous journal work keep their real clock,
// so a broken handshake still fails rather than hanging under frozen timers.
async function withVerifierWatchdogClock(
  run: (advance: (milliseconds: number) => void) => Promise<void>
): Promise<void> {
  let now = 0;
  const monotonic = mock.method(performance, 'now', () => now);
  try {
    mock.timers.enable({ apis: ['setInterval'] });
    await run((milliseconds) => {
      assert.ok(Number.isSafeInteger(milliseconds) && milliseconds >= 0);
      // Advance both clocks together so each scan observes its own due time.
      for (let elapsed = 0; elapsed < milliseconds; elapsed += 1) {
        now += 1;
        mock.timers.tick(1);
      }
    });
  } finally {
    mock.timers.reset();
    monotonic.mock.restore();
  }
}

class HeartbeatVerifierWorker extends FakeVerifierWorker {
  readonly consumeStarted = signal();
  private pendingConsume: WorkerMessage | null = null;

  constructor() { super(false); }

  protected override handleExecutable(message: WorkerMessage) {
    if (message.type !== 'consume') { super.handleExecutable(message); return; }
    // Hold the executable only after the durable run grant. A posted packet
    // waiting for its start ACK is not active WASM computation.
    this.pendingConsume = message;
    this.consumeStarted.resolve();
  }

  heartbeat() {
    assert.ok(this.pendingConsume);
    this.emit({
      type: 'heartbeat',
      requestId: this.pendingConsume.requestId,
      progress: { ...exactVerifierProgress(0), buildNodes: 1, coverageChecks: 2 }
    });
  }

  releaseConsume() {
    assert.ok(this.pendingConsume);
    const message = this.pendingConsume;
    this.pendingConsume = null;
    if (!this.terminated) super.handleExecutable(message);
  }
}

for (const completedBeforeRenewalFailure of [false, true]) {
  const authority = await DurableDelegationAuthority.recover(new MemoryDelegationJournal());
  const renewalEntered = signal();
  let rejectRenewal!: (error: Error) => void;
  const renewal = new Promise<boolean>((_resolve, reject) => { rejectRenewal = reject; });
  authority.heartbeat = () => { renewalEntered.resolve(); return renewal; };
  const worker = new HeartbeatVerifierWorker();
  const guardedPool = new ClearraVerifierPool(() => worker as unknown as Worker,
    { delegationAuthority: authority });
  try {
    await bounded('renewal initialize', guardedPool.initialize(new ArrayBuffer(0), 1, undefined,
      'renewal-reuse-owner'));
    await guardedPool.enqueue(Uint8Array.of(4).buffer, () => undefined);
    await bounded('renewal consume started', worker.consumeStarted.promise);
    worker.heartbeat();
    await bounded('renewal callback is outstanding', renewalEntered.promise);
    if (completedBeforeRenewalFailure) {
      worker.releaseConsume();
      await bounded('result commits before old renewal rejects', guardedPool.waitForIdle());
      await bounded('old query drains', guardedPool.completeAtomicTasks());
      await bounded('the same worker initializes a new query', guardedPool.initialize(
        new ArrayBuffer(0), 1, undefined, 'renewal-reuse-owner'));
      rejectRenewal(new Error('late previous-query renewal failure'));
      // The client registered its rejection callback before this observer.
      // Await that microtask boundary, not a wall-time sleep or retry.
      await renewal.catch(() => undefined);
      assert.equal(worker.terminated, false,
        'a completed request cannot release the worker now owned by a new query');
      assert.equal(guardedPool.progressSnapshot().readyWorkers, 1);
      await bounded('replacement query still finishes', guardedPool.finish(() => undefined));
    } else {
      const rejected = assert.rejects(guardedPool.waitForIdle(), /active renewal failure/);
      rejectRenewal(new Error('active renewal failure'));
      await bounded('active renewal failure remains fail-closed', rejected);
      assert.equal(worker.terminated, true);
    }
  } finally { guardedPool.cancel(); }
}

for (const stopHeartbeats of [false, true]) {
  await withVerifierWatchdogClock(async (advance) => {
    const workers: HeartbeatVerifierWorker[] = [];
    const pool = new ClearraVerifierPool(() => {
      const worker = new HeartbeatVerifierWorker();
      workers.push(worker);
      return worker as unknown as Worker;
    }, { requestStallTimeoutMs: 25 });
    try {
      await bounded('heartbeat initialize', pool.initialize(
        new ArrayBuffer(0), 1, undefined, `heartbeat-owner-${stopHeartbeats}`, 'atomic-task'
      ));
      await bounded('heartbeat enqueue', pool.enqueue(Uint8Array.of(4).buffer, () => undefined));
      await bounded('heartbeat consume posted', workers[0].consumeStarted.promise);
      // Eight explicit heartbeats keep one task alive beyond three original
      // deadlines. This is independent of Windows runner timer granularity.
      for (let heartbeat = 0; heartbeat < 8; heartbeat += 1) {
        advance(10);
        assert.equal(workers[0].terminated, false);
        workers[0].heartbeat();
      }
      assert.equal(pool.progressSnapshot().activeWorkers, 1);
      if (stopHeartbeats) {
        const rejected = assert.rejects(
          bounded('heartbeat loss fails closed', pool.waitForIdle()),
          /distributed verifier consume stalled for 25 ms/
        );
        advance(24);
        assert.equal(workers[0].terminated, false, 'the renewed deadline has not expired');
        advance(7);
        await bounded('heartbeat loss observed', rejected);
        assert.equal(workers[0].terminated, true);
        workers[0].releaseConsume();
        assert.equal(workers.length, 1, 'timed-out executable work is not retried');
      } else {
        workers[0].releaseConsume();
        await bounded('heartbeat idle', pool.waitForIdle());
        assert.equal(workers.length, 1);
        assert.deepEqual(pool.progressSnapshot(), {
          geometryNodes: 0, candidatesVerified: 1, buildNodes: 0, coverageChecks: 0,
          availability: { geometryNodes: true, candidatesVerified: true, buildNodes: true, coverageChecks: true },
          exactness: { geometryNodes: true, candidatesVerified: true, buildNodes: true, coverageChecks: true },
          readyWorkers: 1, activeWorkers: 0, workerCount: 1, oldestBatchMs: 0
        });
        await bounded('heartbeat finish', pool.finish(() => undefined));
      }
    } finally {
      pool.cancel();
    }
  });
}

class FinishGateVerifierWorker extends FakeVerifierWorker {
  readonly finishOffered = signal();
  private pendingFinish: WorkerMessage | null = null;

  constructor() {
    super(false);
  }

  override postMessage(message: WorkerMessage) {
    if (message.type === 'finish') {
      this.pendingFinish = message;
      this.finishOffered.resolve();
      return;
    }
    super.postMessage(message);
  }

  releaseFinish() {
    const message = this.pendingFinish;
    this.pendingFinish = null;
    if (message) super.postMessage(message);
  }
}

const finishGateWorker = new FinishGateVerifierWorker();
const finishGatePool = new ClearraVerifierPool(
  () => finishGateWorker as unknown as Worker
);
await bounded(
  'finish gate initialize',
  finishGatePool.initialize(
    new ArrayBuffer(0),
    1,
    undefined,
    'finish-gate-owner',
    'atomic-task'
  )
);
const gatedFinish = finishGatePool.finish(() => undefined);
await bounded('finish offer reaches worker', finishGateWorker.finishOffered.promise);
assert.equal(
  finishGatePool.progressSnapshot().activeWorkers,
  0,
  'a staged durable request is not active CPU work before its execution grant'
);
finishGateWorker.releaseFinish();
await bounded('finish gate release', gatedFinish);

function signal() {
  let resolve!: () => void;
  const promise = new Promise<void>((complete) => { resolve = complete; });
  return { promise, resolve };
}

class ControlledFinishVerifierWorker extends FakeVerifierWorker {
  readonly finishStarted = signal();
  private pendingFinish: WorkerMessage | null = null;

  constructor(private readonly result: number) {
    super(false);
  }

  protected override handleExecutable(message: WorkerMessage) {
    if (message.type !== 'finish') {
      super.handleExecutable(message);
      return;
    }
    this.pendingFinish = message;
    this.finishStarted.resolve();
  }

  releaseFinish() {
    assert.ok(this.pendingFinish, 'only an authorized, running finalizer can complete');
    this.emit({
      type: 'finished',
      requestId: this.pendingFinish.requestId,
      partial: Uint8Array.of(this.result).buffer
    });
    this.pendingFinish = null;
  }
}

async function controlledFinishPool(owner: string) {
  const journal = new MemoryDelegationJournal();
  const authority = await DurableDelegationAuthority.recover(journal);
  const workers: ControlledFinishVerifierWorker[] = [];
  const pool = new ClearraVerifierPool(() => {
    const worker = new ControlledFinishVerifierWorker(workers.length + 1);
    workers.push(worker);
    return worker as unknown as Worker;
  }, { delegationAuthority: authority });
  await bounded(`${owner} initialize`, pool.initialize(new ArrayBuffer(0), 2, undefined, owner));
  return { pool, workers, authority, journal };
}

{
  const { pool, workers } = await controlledFinishPool('closed-terminal-issuance');
  const applied: number[] = [];
  const finishing = pool.finish((partial) => applied.push(new Uint8Array(partial)[0]));
  let issued = 0;
  await assert.rejects(pool.enqueueFromSource(() => {
    issued += 1;
    return Uint8Array.of(9).buffer;
  }, () => undefined), /issuance is closed/);
  assert.equal(issued, 0, 'drain closes the core task factory before the in-flight snapshot');
  await bounded('closed issuance finalizers running', Promise.all(workers.map((worker) => worker.finishStarted.promise)));
  for (const worker of workers) worker.releaseFinish();
  assert.equal(await bounded('closed issuance finalizers complete', finishing), 2);
  assert.deepEqual(applied.slice().sort(), [1, 2]);
  pool.cancel();
}

{
  const { pool, workers } = await controlledFinishPool('streaming-finish');
  const applied: number[] = [];
  const firstApplied = signal();
  let finished = false;
  const finish = pool.finish((partial) => {
    applied.push(new Uint8Array(partial)[0]);
    firstApplied.resolve();
  }).then((count) => { finished = true; return count; });
  await bounded('both finalizers running', Promise.all(workers.map((worker) => worker.finishStarted.promise)));
  assert.equal(pool.progressSnapshot().activeWorkers, 2);
  workers[0].releaseFinish();
  await bounded('fast finalizer committed before slow sibling', firstApplied.promise);
  assert.deepEqual(applied, [1]);
  assert.equal(finished, false);
  assert.equal(pool.progressSnapshot().activeWorkers, 1);
  assert.equal(pool.progressSnapshot().readyWorkers, 2);
  assert.equal(pool.progressSnapshot().workerCount, 2);
  workers[1].releaseFinish();
  assert.equal(await bounded('streaming finalizers complete', finish), 2);
  assert.deepEqual(applied, [1, 2], 'each sealed final result is applied exactly once');
}

for (const outcomeKind of ['complete', 'cancel', 'fail'] as const) {
  const { pool, workers, authority, journal } = await controlledFinishPool(`serialized-finish-${outcomeKind}`);
  const applied: number[] = [];
  const commitStarted = signal();
  const releaseCommit = signal();
  const bothSealed = signal();
  const secondClosed = signal();
  const originalResultApplied = authority.resultAppliedAndCompleted.bind(authority);
  const originalResultSealed = authority.resultSealed.bind(authority);
  const originalFailedClosed = authority.failedClosed.bind(authority);
  const sealedTasks: string[] = [];
  let commitCount = 0;
  authority.resultSealed = async (...args) => {
    await originalResultSealed(...args);
    sealedTasks.push(args[0].taskId);
    if (sealedTasks.length === 2) bothSealed.resolve();
  };
  authority.failedClosed = async (token, reason) => {
    await originalFailedClosed(token, reason);
    if (token.taskId === sealedTasks[1]) secondClosed.resolve();
  };
  authority.resultAppliedAndCompleted = async (token) => {
    if (++commitCount === 1) {
      commitStarted.resolve();
      await releaseCommit.promise;
      if (outcomeKind === 'fail') throw new Error('synthetic first durable commit failure');
    }
    await originalResultApplied(token);
  };
  const finish = pool.finish((partial) => { applied.push(new Uint8Array(partial)[0]); });
  // Attach the rejection observer before cancelling the generation below.
  const result = finish.then((count) => ({ count }), (error: unknown) => ({ error }));
  await bounded('serialized finalizers running', Promise.all(workers.map((worker) => worker.finishStarted.promise)));
  workers[0].releaseFinish();
  await bounded('first durable final commit begins', commitStarted.promise);
  workers[1].releaseFinish();
  await bounded('second result sealed during first commit', bothSealed.promise);
  await new Promise<void>((resolve) => setTimeout(resolve, 0));
  assert.deepEqual(applied, [1], 'the second immutable result waits for the first durable commit');
  assert.equal(commitCount, 1);
  if (outcomeKind === 'cancel') pool.cancel();
  releaseCommit.resolve();
  const outcome = await bounded('serialized final commit settles', result);
  if (outcomeKind !== 'complete') {
    assert.ok('error' in outcome && outcome.error instanceof Error);
    assert.match(outcome.error.message,
      outcomeKind === 'cancel' ? /cancelled/ : /synthetic first durable commit failure/);
    assert.deepEqual(applied, [1], 'an abandoned final result is not applied');
    await bounded('the abandoned sealed result fails closed', secondClosed.promise);
    const secondEvents = (await journal.load()).filter((event) => event.taskId === sealedTasks[1]);
    assert.equal(secondEvents.at(-1)?.phase, 'failed-closed');
    assert.ok(!secondEvents.some((event) => ['result-applied', 'completed'].includes(event.phase)));
  } else {
    assert.deepEqual(outcome, { count: 2 });
    assert.deepEqual(applied, [1, 2]);
    assert.equal(commitCount, 2);
  }
}

{
  const { pool, workers } = await controlledFinishPool('failed-final-commit');
  let applications = 0;
  const finish = pool.finish(() => {
    applications += 1;
    throw new Error('synthetic final merge failure');
  });
  const rejected = assert.rejects(finish, (error: unknown) => {
    assert.ok(error instanceof Error && error.cause instanceof Error);
    assert.match(error.message, /distributed verifier result commit failed/);
    assert.equal(error.cause.message, 'synthetic final merge failure');
    return true;
  });
  await bounded('failing finalizers running', Promise.all(workers.map((worker) => worker.finishStarted.promise)));
  workers[0].releaseFinish();
  workers[1].releaseFinish();
  await bounded('final commit fails closed', rejected);
  assert.equal(applications, 1, 'a failed commit poisons later queued applications');
  assert.ok(workers.every((worker) => worker.terminated));
}

class ControlledConsumeVerifierWorker extends FakeVerifierWorker {
  readonly consumeStarted = signal();
  private pendingConsume: WorkerMessage | null = null;
  constructor() { super(false); }
  protected override handleExecutable(message: WorkerMessage) {
    if (message.type !== 'consume') { super.handleExecutable(message); return; }
    this.pendingConsume = message;
    this.consumeStarted.resolve();
  }
  releaseConsume() {
    assert.ok(this.pendingConsume);
    const message = this.pendingConsume;
    this.pendingConsume = null;
    super.handleExecutable(message);
  }
}

// An already-produced buffer may be hashed during backpressure, but it
// cannot claim a new lease or execute past the terminal issuance fence.
{
  const worker = new ControlledConsumeVerifierWorker();
  const pool = new ClearraVerifierPool(() => worker as unknown as Worker);
  await pool.initialize(new ArrayBuffer(0), 1, undefined, 'queued-packet-fence');
  await pool.enqueue(Uint8Array.of(2).buffer, () => undefined);
  await bounded('first packet occupies worker', worker.consumeStarted.promise);
  const queued = pool.enqueue(Uint8Array.of(8).buffer, () => undefined);
  const rejection = assert.rejects(queued, /issuance is closed/);
  const applied: number[] = [];
  const finishing = pool.finish(partial => applied.push(new Uint8Array(partial)[0]));
  await bounded('queued packet rejected', rejection);
  worker.releaseConsume();
  await bounded('only the issued packet drains', finishing);
  assert.deepEqual(applied, [2]);
  pool.cancel();
}

class MultiPartialFinishWorker extends FakeVerifierWorker {
  constructor() { super(false); }
  protected override handleExecutable(message: WorkerMessage) {
    if (message.type !== 'finish') { super.handleExecutable(message); return; }
    for (const value of [1, 2]) {
      this.emit({ type: 'partial', requestId: message.requestId, partial: Uint8Array.of(value).buffer });
    }
    this.emit({ type: 'finished', requestId: message.requestId, partial: Uint8Array.of(3).buffer });
  }
}

{
  const worker = new ControlledConsumeVerifierWorker();
  const pool = new ClearraVerifierPool(() => worker as unknown as Worker);
  await pool.initialize(new ArrayBuffer(0), 1, undefined, 'queued-issuer-terminal-fence');
  const applied: number[] = [];
  await pool.enqueue(Uint8Array.of(4).buffer, () => undefined);
  await bounded('issued task enters verifier before drain', worker.consumeStarted.promise);
  let issued = 0;
  const queuedIssuer = pool.enqueueFromSource(() => {
    issued += 1;
    return Uint8Array.of(9).buffer;
  }, () => undefined);
  const issuerRejected = assert.rejects(queuedIssuer, /issuance is closed/);
  const finishing = pool.finish((partial) => applied.push(new Uint8Array(partial)[0]));
  await bounded('waiting issuer is rejected at the terminal source boundary', issuerRejected);
  assert.equal(issued, 0, 'a queued factory never claims a core task after the drain snapshot');
  worker.releaseConsume();
  assert.equal(await bounded('already issued work drains before final completion', finishing), 1);
  assert.deepEqual(applied, [4], 'the final receipt contains exactly the work issued before closure');
  pool.cancel();
}

for (const cancelBetweenChunks of [false, true]) {
  const pool = new ClearraVerifierPool(() => new MultiPartialFinishWorker() as unknown as Worker);
  await pool.initialize(new ArrayBuffer(0), 1, undefined, `bounded-merger-${cancelBetweenChunks}`);
  const applied: number[] = [];
  let now = 0;
  const monotonic = mock.method(performance, 'now', () => { now += 10; return now; });
  try {
    const finish = pool.finish((partial) => {
      applied.push(new Uint8Array(partial)[0]);
      if (cancelBetweenChunks && applied.length === 1) queueMicrotask(() => pool.cancel());
    });
    if (cancelBetweenChunks) {
      await bounded('merger host yield observes cancellation', assert.rejects(finish, /cancelled/));
      assert.deepEqual(applied, [1], 'cancelled ownership cannot apply another sealed chunk or terminal ACK');
    } else {
      assert.equal(await bounded('yielded merger completes', finish), 1);
      assert.deepEqual(applied, [1, 2, 3], 'host yielding preserves exact sealed chunk order');
    }
  } finally {
    monotonic.mock.restore();
    pool.cancel();
  }
}

{
  const workers: ControlledConsumeVerifierWorker[] = [];
  const pool = new ClearraVerifierPool(() => {
    const worker = new ControlledConsumeVerifierWorker();
    workers.push(worker);
    return worker as unknown as Worker;
  });
  await pool.initialize(new ArrayBuffer(0), 2, undefined, 'foreground-prewarm-fence');
  await pool.enqueue(Uint8Array.of(3).buffer, () => undefined);
  await bounded('foreground consumes before warmup', workers[0].consumeStarted.promise);
  await pool.prewarm(11, undefined, 'foreign-speculative-owner');
  assert.equal(workers.length, 2, 'speculative warmup cannot resize the admitted foreground pool');
  assert.equal(pool.progressSnapshot().workerCount, 2);
  workers[0].releaseConsume();
  await bounded('foreground remains drainable after warmup', pool.waitForIdle());
  const applied: number[] = [];
  assert.equal(await pool.finish((partial) => applied.push(new Uint8Array(partial)[0])), 2);
  assert.deepEqual(applied.slice().sort(), [0, 3]);
  pool.cancel();
}

// All senders use a single snapshot, even if the owner edits its buffer
// during prewarm. Simulate real detachment on every post, including the last.
{
  const copies: ArrayBuffer[] = [];
  class TransferringWorker extends FakeVerifierWorker {
    override postMessage(message: WorkerMessage) {
      if (message.type === 'initialize' && message.initialization instanceof ArrayBuffer) {
        const moved = structuredClone(message, { transfer: [message.initialization] });
        copies.push(moved.initialization as ArrayBuffer);
        return super.postMessage(moved);
      }
      super.postMessage(message);
    }
  }
  const journal = new MemoryDelegationJournal();
  const delegationAuthority = await DurableDelegationAuthority.recover(journal);
  const pool = new ClearraVerifierPool(() => new TransferringWorker(false) as unknown as Worker, { delegationAuthority });
  const owner = Uint8Array.of(3, 5, 8);
  const pending = pool.initialize(owner.buffer, 3);
  owner.fill(9);
  await pending;
  assert.equal(new Set(copies).size, 3);
  for (const copy of copies) assert.deepEqual([...new Uint8Array(copy)], [3, 5, 8]);
  assert.deepEqual([...owner], [9, 9, 9]);
  await pool.finish(() => undefined);
  await pool.initialize(owner.buffer, 3);
  await pool.finish(() => undefined);
  const prepared = (await journal.load()).filter(event => event.phase === 'prepared');
  const roots = prepared.filter(event => event.taskId.endsWith(':initialize'));
  assert.equal(new Set(roots.map(event => event.payloadSha256)).size, 2);
  for (const event of roots) assert.equal(event.requestSha256, event.payloadSha256);
  for (const event of prepared.slice(-3)) assert.equal(event.requestSha256, roots.at(-1)!.payloadSha256);
  pool.cancel();
}

for (const size of [1, 3, 11]) {
  const controlled: ControlledConsumeVerifierWorker[] = [];
  const sourcePool = new ClearraVerifierPool(() => {
    const worker = new ControlledConsumeVerifierWorker();
    controlled.push(worker);
    return worker as unknown as Worker;
  });
  await sourcePool.initialize(new ArrayBuffer(0), size, undefined, `lease-before-source-${size}`);
  await Promise.all(Array.from({ length: size }, (_, i) =>
    sourcePool.enqueueFromSource(() => Uint8Array.of(i).buffer, () => undefined)));
  await bounded('all reserved executors begin', Promise.all(controlled.map((worker) => worker.consumeStarted.promise)));
  const frontier = [99];
  let issued = 0;
  const waiting = sourcePool.enqueueFromSource(() => {
    issued += 1;
    const task = frontier.shift();
    return task === undefined ? null : Uint8Array.of(task).buffer;
  }, () => undefined);
  await Promise.resolve();
  assert.equal(issued, 0, 'an unavailable remote executor cannot reserve a core task');
  assert.equal(frontier.shift(), 99, 'the coordinator can still consume the last unissued task');
  controlled[0].releaseConsume();
  assert.equal(await bounded('empty source releases reserved executor', waiting), false);
  for (const worker of controlled.slice(1)) worker.releaseConsume();
  await sourcePool.waitForIdle();
  await assert.rejects(sourcePool.enqueueFromSource(() => { throw new Error('source rejected'); }, () => undefined), /source rejected/);
  assert.equal(await sourcePool.enqueueFromSource(() => null, () => undefined), false,
    'throwing and empty factories leave the same client reusable');
  assert.equal(await sourcePool.enqueueFromSource(() => Uint8Array.of(7).buffer, () => undefined), true);
  // Cancellation while all executors are reserved rejects the waiter without
  // invoking its factory or leaking an issued task into another generation.
  const cancelWait = sourcePool.enqueueFromSource(() => { issued += 1; return null; }, () => undefined);
  if (size === 1) {
    const rejected = assert.rejects(cancelWait, /cancelled/);
    sourcePool.cancel();
    await rejected;
    assert.equal(issued, 1);
  } else {
    assert.equal(await cancelWait, false);
    sourcePool.cancel();
  }
}

{
  const sourcePool = new ClearraVerifierPool(() => new FakeVerifierWorker(false) as unknown as Worker);
  await sourcePool.initialize(new ArrayBuffer(0), 1, undefined, 'reentrant-source-cancel');
  let applied = 0;
  await assert.rejects(sourcePool.enqueueFromSource(() => {
    sourcePool.cancel();
    return Uint8Array.of(1).buffer;
  }, () => { applied += 1; }), /cancelled/);
  assert.equal(applied, 0, 'a cancelled generation cannot publish the just-issued task');
  await sourcePool.initialize(new ArrayBuffer(0), 1, undefined, 'replacement-source-generation');
  assert.equal(await sourcePool.enqueueFromSource(() => null, () => undefined), false);
  let replacement: Promise<void> | undefined;
  await assert.rejects(sourcePool.enqueueFromSource(() => {
    replacement = sourcePool.initialize(new ArrayBuffer(0), 1, undefined, 'factory-replaced-generation');
    return Uint8Array.of(2).buffer;
  }, () => { applied += 1; }), /cancelled/);
  await replacement;
  assert.equal(applied, 0, 'a stale factory does not publish into the new generation');
  await sourcePool.enqueueFromSource(() => Uint8Array.of(3).buffer, () => { applied += 1; });
  await sourcePool.waitForIdle();
  await sourcePool.finish((partial) => {
    assert.equal(new Uint8Array(partial)[0], 3, 'the stale task was never executed');
    applied += 1;
  });
  assert.equal(applied, 1, 'stale cleanup does not release or poison the replacement lease');
  sourcePool.cancel();
}

{
  const profile = new VerifierTransportProfile();
  const before = profile.start('prepare', 'consume'); before();
  assert.deepEqual(profile.finish().timings, {}, 'profiling is disabled unless requested');
  profile.begin();
  const stale = profile.start('run_grant_to_reply', 'consume');
  profile.begin(); stale();
  assert.deepEqual(profile.finish().timings, {}, 'a previous run cannot append timings to its replacement');
  profile.begin();
  await assert.rejects(profile.measure('prepare', 'consume', async () => { throw new Error('measured failure'); }), /measured failure/);
  const failure = profile.finish().timings['consume.prepare'];
  assert.equal(failure.count, 1); assert.equal(failure.failed, 1);
}

for (const size of [1, 3, 11]) {
  const profiled = new ClearraVerifierPool(() => new FakeVerifierWorker(false) as unknown as Worker);
  profiled.beginTransportProfile();
  await profiled.initialize(new ArrayBuffer(0), size, undefined, `profiled-${size}`);
  await Promise.all(Array.from({ length: size }, (_, index) =>
    profiled.enqueue(Uint8Array.of(index).buffer, () => undefined)));
  await profiled.finish(() => undefined);
  const report = profiled.finishTransportProfile();
  for (const operation of ['initialize', 'consume', 'finish']) {
    for (const stage of ['prepare', 'offered', 'offer_round_trip', 'accepted', 'published',
      'posted_to_start_notice', 'running_commit', 'run_grant_to_reply', 'result_hash', 'result_sealed',
      'result_applied', 'completed']) {
      const summary = report.timings[`${operation}.${stage}`];
      assert.equal(summary.count, size, `one ${operation}.${stage} per admitted executor`);
      assert.equal(summary.failed, 0);
      assert.ok(summary.total_ms >= 0 && summary.max_ms >= 0);
    }
  }
  assert.equal(report.timings['initialize.payload_hash'].count, 1);
  assert.equal(report.timings['initialize.prewarm_new'].count, size);
  profiled.beginTransportProfile();
  await profiled.initialize(new ArrayBuffer(0), size, undefined, `profiled-${size}`);
  assert.equal(profiled.finishTransportProfile().timings['initialize.prewarm_reuse'].count, size);
  profiled.cancel();
}

class StalledConsumeVerifierWorker extends FakeVerifierWorker {
  readonly consumeStarted = signal();
  constructor(private readonly stallConsume: boolean) {
    super(false);
  }

  override postMessage(message: WorkerMessage) {
    if (message.type === 'consume' && this.stallConsume) {
      this.consumeStarted.resolve();
      return;
    }
    super.postMessage(message);
  }
}

await withVerifierWatchdogClock(async (advance) => {
  const stalledConsumeWorkers: StalledConsumeVerifierWorker[] = [];
  const stalledConsumePool = new ClearraVerifierPool(() => {
    const worker = new StalledConsumeVerifierWorker(stalledConsumeWorkers.length === 0);
    stalledConsumeWorkers.push(worker);
    return worker as unknown as Worker;
  }, {
    requestStallTimeoutMs: 25
  });
  await bounded(
    'stalled consume initialize',
    stalledConsumePool.initialize(
      new ArrayBuffer(0),
      1,
      undefined,
      'stalled-consume-owner',
      'replay-state'
    )
  );
  await bounded(
    'stalled consume enqueue',
    stalledConsumePool.enqueue(Uint8Array.of(5).buffer, () => undefined)
  );
  await bounded('stalled consume posted', stalledConsumeWorkers[0].consumeStarted.promise);
  const rejected = assert.rejects(
    bounded('stalled consume fail closed', stalledConsumePool.waitForIdle()),
    /stalled/
  );
  advance(24);
  assert.equal(stalledConsumeWorkers[0].terminated, false);
  advance(7);
  await bounded('stalled consume observed', rejected);
  assert.equal(stalledConsumeWorkers.length, 1);
  assert.equal(stalledConsumeWorkers[0].terminated, true);
});

class StalledFinishVerifierWorker extends FakeVerifierWorker {
  readonly finishStarted = signal();
  constructor(private readonly stallFinish: boolean) {
    super(false);
  }

  override postMessage(message: WorkerMessage) {
    if (message.type === 'finish' && this.stallFinish) {
      this.finishStarted.resolve();
      return;
    }
    super.postMessage(message);
  }
}

await withVerifierWatchdogClock(async (advance) => {
  const stalledFinishWorkers: StalledFinishVerifierWorker[] = [];
  const stalledFinishPool = new ClearraVerifierPool(() => {
    const worker = new StalledFinishVerifierWorker(stalledFinishWorkers.length === 0);
    stalledFinishWorkers.push(worker);
    return worker as unknown as Worker;
  }, {
    requestStallTimeoutMs: 25,
    finishStallTimeoutMs: 25
  });
  await bounded(
    'stalled finish initialize',
    stalledFinishPool.initialize(
      new ArrayBuffer(0),
      1,
      undefined,
      'stalled-finish-owner',
      'replay-state'
    )
  );
  await bounded(
    'stalled finish enqueue',
    stalledFinishPool.enqueue(Uint8Array.of(6).buffer, () => undefined)
  );
  await bounded('stalled finish idle', stalledFinishPool.waitForIdle());
  const stalledFinishPartials: number[] = [];
  const rejected = assert.rejects(
    bounded(
      'stalled finish fail closed',
      stalledFinishPool.finish((partial) =>
        stalledFinishPartials.push(new Uint8Array(partial)[0])
      )
    ),
    /stalled/
  );
  await bounded('stalled finish posted', stalledFinishWorkers[0].finishStarted.promise);
  advance(24);
  assert.equal(stalledFinishWorkers[0].terminated, false);
  advance(7);
  await bounded('stalled finish observed', rejected);
  assert.equal(stalledFinishWorkers.length, 1);
  assert.equal(stalledFinishWorkers[0].terminated, true);
  assert.deepEqual(stalledFinishPartials, []);
});

class SaturatedTelemetryVerifierWorker extends FakeVerifierWorker {
  constructor(private readonly saturated: boolean) {
    super(false);
  }

  protected override handleExecutable(message: WorkerMessage) {
    if (message.type !== 'consume' || !this.saturated) {
      super.handleExecutable(message);
      return;
    }
    this.emit({
      type: 'consumed',
      requestId: message.requestId,
      candidateCount: 0xffff_ffff,
      candidateCountAvailable: false,
      candidateCountExact: false,
      partial: null,
      progress: {
        geometryNodes: 0xffff_ffff,
        candidateCount: 0xffff_ffff,
        buildNodes: 0xffff_ffff,
        coverageChecks: 0xffff_ffff,
        availability: {
          geometryNodes: false,
          candidateCount: false,
          buildNodes: false,
          coverageChecks: false
        },
        exactness: {
          geometryNodes: false,
          candidateCount: false,
          buildNodes: false,
          coverageChecks: false
        }
      }
    });
  }
}

const saturatedTelemetryWorkers: SaturatedTelemetryVerifierWorker[] = [];
const saturatedTelemetryPool = new ClearraVerifierPool(() => {
  const worker = new SaturatedTelemetryVerifierWorker(
    saturatedTelemetryWorkers.length === 0
  );
  saturatedTelemetryWorkers.push(worker);
  return worker as unknown as Worker;
});
await bounded(
  'saturated telemetry initialize',
  saturatedTelemetryPool.initialize(
    new ArrayBuffer(0),
    2,
    undefined,
    'saturated-telemetry-owner',
    'atomic-task'
  )
);
await Promise.all([
  bounded(
    'saturated telemetry first enqueue',
    saturatedTelemetryPool.enqueue(Uint8Array.of(1).buffer, () => undefined)
  ),
  bounded(
    'saturated telemetry second enqueue',
    saturatedTelemetryPool.enqueue(Uint8Array.of(2).buffer, () => undefined)
  )
]);
await bounded('saturated telemetry idle', saturatedTelemetryPool.waitForIdle());
const saturatedTelemetrySnapshot = saturatedTelemetryPool.progressSnapshot();
assert.equal(saturatedTelemetrySnapshot.geometryNodes, 0xffff_ffff);
assert.equal(saturatedTelemetrySnapshot.candidatesVerified, 0x1_0000_0000);
assert.equal(saturatedTelemetrySnapshot.buildNodes, 0xffff_ffff);
assert.equal(saturatedTelemetrySnapshot.coverageChecks, 0xffff_ffff);
assert.deepEqual(saturatedTelemetrySnapshot.availability, {
  geometryNodes: false,
  candidatesVerified: false,
  buildNodes: false,
  coverageChecks: false
});
assert.deepEqual(saturatedTelemetrySnapshot.exactness, {
  geometryNodes: false,
  candidatesVerified: false,
  buildNodes: false,
  coverageChecks: false
});
await bounded(
  'saturated telemetry finish',
  saturatedTelemetryPool.finish(() => undefined)
);

// The source may execute in a different worker. Its merge must finish before
// the durable receipt is acknowledged or the next sealed result is applied.
for (const outcome of ['complete', 'cancel', 'reject'] as const) {
  const { pool, workers, authority } = await controlledFinishPool(`remote-merge-${outcome}`);
  const entered = signal();
  const release = signal();
  const bothSealed = signal();
  let applications = 0;
  let acknowledgements = 0;
  let sealedCount = 0;
  const originalSeal = authority.resultSealed.bind(authority);
  authority.resultSealed = async (...args) => {
    await originalSeal(...args);
    if (++sealedCount === 2) bothSealed.resolve();
  };
  const originalCommit = authority.resultAppliedAndCompleted.bind(authority);
  authority.resultAppliedAndCompleted = async (...args) => {
    acknowledgements += 1;
    return originalCommit(...args);
  };
  const finished = pool.finish(async () => {
    applications += 1;
    if (applications === 1) {
      entered.resolve();
      await release.promise;
      if (outcome === 'reject') throw new Error('remote source merge rejected');
    }
  });
  const settled = finished.then(count => ({ count }), (error: unknown) => ({ error }));
  await bounded('remote merge finalizers start', Promise.all(workers.map(worker => worker.finishStarted.promise)));
  workers[0].releaseFinish();
  await bounded('source merge enters asynchronous owner', entered.promise);
  workers[1].releaseFinish();
  await bounded('both remote results are sealed', bothSealed.promise);
  await new Promise<void>(resolve => setTimeout(resolve, 0));
  assert.equal(applications, 1, 'another result cannot overtake the remote merge');
  assert.equal(acknowledgements, 0, 'a pending remote merge is not a completed result');
  if (outcome === 'cancel') pool.cancel();
  release.resolve();
  const result = await bounded('remote merge settles', settled);
  if (outcome === 'complete') {
    assert.deepEqual(result, { count: 2 });
    assert.equal(acknowledgements, 2);
  } else {
    assert.ok('error' in result && result.error instanceof Error);
    assert.match(result.error.message, outcome === 'cancel' ? /cancelled/ : /result commit failed/);
    assert.equal(applications, 1);
    assert.equal(acknowledgements, 0);
  }
  pool.cancel();
}

for (const outcome of ['complete', 'cancel', 'finish'] as const) {
  const worker = new ControlledConsumeVerifierWorker();
  const pool = new ClearraVerifierPool(() => worker as unknown as Worker);
  await pool.initialize(new ArrayBuffer(0), 1, undefined, `remote-source-${outcome}`);
  const entered = signal();
  const release = signal();
  const issuing = pool.enqueueFromSource(async () => {
    entered.resolve();
    await release.promise;
    return Uint8Array.of(6).buffer;
  }, () => undefined, async () => new ArrayBuffer(56));
  const issued = issuing.then(value => ({ value }), (error: unknown) => ({ error }));
  await bounded('remote source call is admitted', entered.promise);
  let idle = false;
  const draining = pool.waitForIdle().then(() => { idle = true; }, error => error);
  await Promise.resolve();
  assert.equal(idle, false, 'pending source admission belongs to the drain');
  let finishing: Promise<unknown> | undefined;
  if (outcome === 'cancel') pool.cancel();
  if (outcome === 'finish') finishing = pool.finish(() => undefined).catch(error => error);
  release.resolve();
  const result = await bounded('remote source claim settles', issued);
  if (outcome === 'complete') {
    assert.deepEqual(result, { value: true });
    await bounded('remote source reaches its reserved executor', worker.consumeStarted.promise);
    assert.equal(idle, false, 'the drain also owns the task dispatched by the source');
    worker.releaseConsume();
    await bounded('source and executor drain together', draining);
    const values: number[] = [];
    assert.equal(await pool.finish(partial => { values.push(new Uint8Array(partial)[0]); }), 1);
    assert.deepEqual(values, [6]);
  } else {
    assert.ok('error' in result && result.error instanceof Error);
    assert.match(result.error.message, outcome === 'cancel' ? /cancelled/ : /issuance is closed/);
    await bounded('closed source drain settles', draining);
    if (finishing) {
      const error = await bounded('terminal drain rejects an unissued remote claim', finishing);
      assert.ok(error instanceof Error);
    }
  }
  pool.cancel();
}

// A reply from the retired relation owner must neither reach a replacement
// verifier session nor terminate it when the old source rejects the lookup.
for (const rejects of [false, true]) {
  const worker = new ConditionedVerifierWorker();
  const pool = new ClearraVerifierPool(() => worker as unknown as Worker);
  const release = signal();
  const answered = signal();
  await pool.initialize(new ArrayBuffer(0), 1, undefined, 'remote-relation-owner', 'atomic-task',
    undefined, 'geometry-verifier', null,
    { profile: 1, seed: Uint8Array.of(1).buffer, identity: 'remote-relation',
      reservedBytes: 1024, maximumPeers: 1, answerQueries: async wire => {
        await release.promise;
        answered.resolve();
        if (rejects) throw new Error('retired relation source failed');
        return wire.slice(0);
      } });
  worker.query();
  await pool.finish(() => undefined);
  await bounded('replacement relation session starts',
    pool.initialize(new ArrayBuffer(0), 1, undefined, 'remote-relation-owner'));
  release.resolve();
  await bounded('old relation owner answers', answered.promise);
  await new Promise<void>(resolve => setTimeout(resolve, 0));
  assert.equal(worker.replies.length, 0);
  assert.equal(worker.terminated, false);
  await pool.enqueue(Uint8Array.of(2).buffer, () => undefined);
  await pool.finish(() => undefined);
  pool.cancel();
}
