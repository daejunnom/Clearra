// SRP rationale: this module has one behavior-level change reason: coordinating verifier
// workers and aggregating their bounded availability and exactness telemetry.
import {
  ClearraWasmRuntimeError,
  shareWasmGeneration,
  type AcceleratorWorkerRelation,
  type AcceleratorWorkerSynopsis,
  type ClearraDistributedVerifierProgress,
  type ClearraWasmHostCapabilities
} from './clearraWasmRuntime';
import {
  createBrowserDelegationAuthority,
  DurableDelegationError,
  DurableDelegationAuthority,
  OFFER_ACCEPT_TIMEOUT_MS,
  sha256Hex,
  type DelegationAcceptance,
  type DelegationOffer,
  type DelegationToken,
  type ExecutableDelegationPermit
} from './DurableDelegationJournal';
import { VerifierCoverageUnion } from './VerifierCoverageUnion';
import { VerifierTransportProfile, type TransportOperation } from './VerifierTransportProfile';
import { createWorkerHostYield } from './workerHostYield';

type VerifierResponse =
  | { type: 'coverage-snapshot'; requestId: number; wire: ArrayBuffer }
  | { type: 'prewarmed' }
  | { type: 'accelerator-pack-ready'; applied: boolean }
  | { type: 'conditioned-queries'; session: number; profile: number; wire: ArrayBuffer }
  | { type: 'accelerator-synopsis-ready'; applied: boolean }
  | { type: 'delegation-accepted'; acceptance: DelegationAcceptance }
  | {
      type: 'delegation-started';
      taskId: string;
      fencingTokenDecimal: string;
    }
  | {
      type: 'delegation-rejected';
      taskId: string;
      fencingTokenDecimal: string;
      code: string;
      message: string;
    }
  | { type: 'ready' }
  | {
      type: 'heartbeat';
      requestId: number;
      progress: ClearraDistributedVerifierProgress;
    }
  | {
      type: 'consumed';
      requestId: number;
      candidateCount: number;
      candidateCountAvailable: boolean;
      candidateCountExact: boolean;
      partial: ArrayBuffer | null;
      progress: ClearraDistributedVerifierProgress;
    }
  | { type: 'partial'; requestId: number; partial: ArrayBuffer }
  | { type: 'finished'; requestId: number; partial: ArrayBuffer }
  | { type: 'failed'; requestId?: number; code: string; message: string;
    resourceReport?: ClearraWasmRuntimeError['resourceReport'] };

type PendingRequest = {
  resolve: (response: DelegatedVerifierResponse) => void;
  reject: (error: Error) => void;
  partials: PendingPartial[];
  operation: 'consume' | 'finish';
  stallDeadlineAt: number;
  delegation: ActiveDelegation;
};

type PendingOffer = {
  resolve: (acceptance: DelegationAcceptance) => void;
  reject: (error: Error) => void;
  timeout: ReturnType<typeof setTimeout>;
  token: DelegationToken;
};

type PendingStart = {
  delegation: ActiveDelegation;
};

type ActiveDelegation = {
  authority: DurableDelegationAuthority;
  token: DelegationToken;
  permit: ExecutableDelegationPermit;
  profile: VerifierTransportProfile;
  operation: TransportOperation;
  posted?: (failed?: boolean) => void;
  executing?: (failed?: boolean) => void;
};

type DelegatedVerifierResponse = {
  response: VerifierResponse;
  delegation: ActiveDelegation;
  partials: readonly ArrayBuffer[];
  resultSha256: string;
  workerReplySha256: string;
};

type VerifierConsumeResult = {
  candidateCount: number;
  candidateCountAvailable: boolean;
  candidateCountExact: boolean;
  sealed: DelegatedVerifierResponse;
};

export type ClearraVerifierRecoveryMode =
  | 'replay-state'
  | 'atomic-task'
  | 'streaming';

export type ClearraWorkerExecutionKind = 'geometry-verifier' | 'exact-at-most';

type PoolWaiter = {
  generation: number;
  resolve: () => void;
  reject: (error: Error) => void;
};

type VerifierWorkerFactory = () => Worker;

type VerifierInitialization = {
  byteLength: number;
  hash: Promise<string>;
  take: () => string | ArrayBuffer;
};

// Browser computation has no platform execution deadline. Explicit fixture
// options can still bound initialization and work without capping real searches.
const VERIFIER_INITIALIZATION_TIMEOUT_MS = 0;
const VERIFIER_REQUEST_STALL_TIMEOUT_MS = 0;
const VERIFIER_FINISH_STALL_TIMEOUT_MS = 0;
const VERIFIER_WATCHDOG_MAX_SCAN_INTERVAL_MS = 1_000;
const MERGE_HOST_QUANTUM_MS = 8;
const yieldMergerToHost = createWorkerHostYield('timer');

export type ClearraVerifierPoolOptions = {
  initializationTimeoutMs?: number;
  requestStallTimeoutMs?: number;
  finishStallTimeoutMs?: number;
  delegationAuthority?: DurableDelegationAuthority | Promise<DurableDelegationAuthority>;
};

export type ClearraVerifierPoolFinishOptions = {
  /**
   * Producer-terminal boundary: finish every verifier that became usable and
   * retire initializers that never became ready. At least one ready verifier
   * remains mandatory, and an ordinary initializer failure still fails the
   * pool closed.
   */
  readySubset?: boolean;
};

class VerifierCommitError extends Error {
  constructor(cause: unknown) {
    super('distributed verifier result commit failed', { cause });
    this.name = 'VerifierCommitError';
  }
}

class VerifierTransportError extends Error {
  constructor(message: string, options?: ErrorOptions) {
    super(message, options);
    this.name = 'VerifierTransportError';
  }
}

class VerifierRetiredError extends Error {
  constructor() {
    super('distributed verifier initializer retired after producer completion');
    this.name = 'VerifierRetiredError';
  }
}

export type ClearraVerifierPoolProgress = {
  geometryNodes: number;
  candidatesVerified: number;
  buildNodes: number;
  coverageChecks: number;
  availability: ClearraVerifierPoolProgressFlags;
  exactness: ClearraVerifierPoolProgressFlags;
  readyWorkers: number;
  activeWorkers: number;
  workerCount: number;
  oldestBatchMs: number;
};

export type ClearraVerifierPoolProgressFlags = {
  geometryNodes: boolean;
  candidatesVerified: boolean;
  buildNodes: boolean;
  coverageChecks: boolean;
};

class VerifierClient {
  private currentExactCancellationRequested = false;
  private worker: Worker | null;
  private nextRequestId = 1;
  private pending = new Map<number, PendingRequest>();
  private pendingOffers = new Map<string, PendingOffer>();
  private pendingStarts = new Map<string, PendingStart>();
  private ready: Promise<void> | null = null;
  private prewarmed: Promise<void> | null = null;
  private readyReject: ((error: Error) => void) | null = null;
  private prewarmReject: ((error: Error) => void) | null = null;
  private packReject: ((error: Error) => void) | null = null;
  private synopsisReject: ((error: Error) => void) | null = null;
  private installedConditionedProfile: number | null = null;
  private installedSynopsisProfile: number | null = null;
  private candidatesVerified = 0;
  private candidatesVerifiedAvailable = true;
  private candidatesVerifiedExact = true;
  private progress: ClearraDistributedVerifierProgress = emptyVerifierProgress();
  private batchStartedAt: number | null = null;
  private initialized = false;
  private initializationTaskId = '';
  // Query-scoped latch: Found may arrive while another consume is still
  // obtaining its durable delegation and is not in `pending` yet.
  private exactCancellationRequested = false;
  private lifecycleOwnerId = '';
  private rootRequestSha256: string | null = null;
  private initializationDelegation: ActiveDelegation | null = null;
  private nextDelegationTask = 1;
  private requestWatchdogScan: ReturnType<typeof setInterval> | null = null;
  private readonly requestWatchdogScanIntervalMs: number;
  busy = false;
  private executing = false;

  constructor(
    private readonly workerFactory: VerifierWorkerFactory,
    private readonly requestStallTimeoutMs: number,
    private readonly finishStallTimeoutMs: number,
    private readonly getDelegationAuthority: () => Promise<DurableDelegationAuthority>,
    private readonly coordinatorId: string,
    private readonly clientId: string,
    private readonly jobId: string,
    private readonly transportProfile: VerifierTransportProfile,
    private readonly onFirstWork: (client: VerifierClient) => void,
    private readonly onCoverage: (client: VerifierClient, wire: ArrayBuffer) => void,
    private readonly onFatalWorkerError: (error: Error) => void
  ) {
    this.requestWatchdogScanIntervalMs = watchdogScanInterval(
      requestStallTimeoutMs,
      finishStallTimeoutMs
    );
    this.worker = this.createWorker();
  }

  prewarm(
    compiledModule?: WebAssembly.Module,
    lifecycleOwnerId = '',
    hostCapabilities?: ClearraWasmHostCapabilities
  ): Promise<void> {
    if (
      lifecycleOwnerId &&
      this.lifecycleOwnerId &&
      lifecycleOwnerId !== this.lifecycleOwnerId
    ) {
      this.release(new Error('distributed verifier owner changed'));
      this.worker = this.createWorker();
    }
    if (lifecycleOwnerId) this.lifecycleOwnerId = lifecycleOwnerId;
    if (this.prewarmed) return this.prewarmed;
    this.worker ??= this.createWorker();
    const worker = this.worker;
    this.prewarmed = new Promise<void>((resolve, reject) => {
      const rejectAndCleanup = (error: Error) => {
        cleanup();
        reject(error);
      };
      const cleanup = () => {
        worker.removeEventListener('message', onMessage);
        worker.removeEventListener('error', onError);
        if (this.prewarmReject === rejectAndCleanup) this.prewarmReject = null;
      };
      const onMessage = (event: MessageEvent<VerifierResponse>) => {
        if (event.data.type === 'prewarmed') {
          cleanup();
          resolve();
        } else if (event.data.type === 'failed' && event.data.requestId === undefined) {
          rejectAndCleanup(new ClearraWasmRuntimeError(event.data.code, event.data.message, event.data.resourceReport));
        }
      };
      const onError = (event: ErrorEvent) => {
        rejectAndCleanup(new Error(event.message || 'distributed verifier warmup failed'));
      };
      this.prewarmReject = rejectAndCleanup;
      worker.addEventListener('message', onMessage);
      worker.addEventListener('error', onError);
      try {
        worker.postMessage({
          type: 'prewarm',
          ...(compiledModule && shareWasmGeneration(compiledModule)),
          lifecycleOwnerId: this.lifecycleOwnerId,
          hostCapabilities,
          workerId: this.clientId
        });
      } catch (error) {
        if (compiledModule) {
          try {
            worker.postMessage({
              type: 'prewarm',
              lifecycleOwnerId: this.lifecycleOwnerId,
              hostCapabilities,
              workerId: this.clientId
            });
            return;
          } catch {
            // Report the original structured-clone failure below.
          }
        }
        rejectAndCleanup(asError(error));
      }
    }).catch((error) => {
      if (this.worker === worker) this.prewarmed = null;
      throw error;
    });
    return this.prewarmed;
  }

  async initialize(
    initialization: VerifierInitialization,
    compiledModule?: WebAssembly.Module,
    lifecycleOwnerId = '',
    hostCapabilities?: ClearraWasmHostCapabilities,
    executionKind: ClearraWorkerExecutionKind = 'geometry-verifier',
    legalBoardSynopsis?: AcceleratorWorkerSynopsis | null,
    conditionedPack?: AcceleratorWorkerRelation | null
  ): Promise<void> {
    this.initialized = false;
    this.exactCancellationRequested = false;
    this.currentExactCancellationRequested = false;
    this.busy = true;
    this.batchStartedAt = performance.now();
    try {
      const warming = this.transportProfile.measure(this.prewarmed ? 'prewarm_reuse' : 'prewarm_new', 'initialize',
        () => this.prewarm(compiledModule, lifecycleOwnerId, hostCapabilities));
      const worker = this.requireWorker();
      await warming;
      this.requireWorker(worker);
      await this.installWorkerPack(executionKind === 'geometry-verifier' ? conditionedPack : null);
      this.requireWorker(worker);
      await this.installWorkerSynopsis(executionKind === 'geometry-verifier' ? legalBoardSynopsis : null);
      this.requireWorker(worker);
      this.candidatesVerified = 0;
      this.candidatesVerifiedAvailable = true;
      this.candidatesVerifiedExact = true;
      this.progress = emptyVerifierProgress();
      const delegation = await this.publishExecutableDelegation(
        worker,
        'initialize',
        initialization.hash,
        initialization.byteLength
      );
      this.requirePublishedWorker(worker, delegation);
      this.rootRequestSha256 = delegation.permit.payloadSha256;
      this.initializationDelegation = delegation;
      this.ready = new Promise<void>((resolve, reject) => {
        const rejectAndCleanup = (error: Error) => {
          cleanup();
          void this.failDelegation(delegation, error.message);
          reject(error);
        };
        const cleanup = () => {
          worker.removeEventListener('message', onMessage);
          worker.removeEventListener('error', onError);
          if (this.readyReject === rejectAndCleanup) this.readyReject = null;
        };
        const onMessage = (event: MessageEvent<VerifierResponse>) => {
          if (event.data.type === 'ready') {
            this.executing = false;
            delegation.executing?.();
            void this.completeDelegation(delegation)
              .then(() => {
                if (this.initializationDelegation === delegation) {
                  this.initializationDelegation = null;
                }
                cleanup();
                resolve();
              })
              .catch((error) => rejectAndCleanup(asError(error)));
          } else if (event.data.type === 'failed' && event.data.requestId === undefined) {
            rejectAndCleanup(new ClearraWasmRuntimeError(event.data.code, event.data.message, event.data.resourceReport));
          }
        };
        const onError = (event: ErrorEvent) => {
          rejectAndCleanup(new Error(event.message || 'distributed verifier initialization failed'));
        };
        this.readyReject = rejectAndCleanup;
        worker.addEventListener('message', onMessage);
        worker.addEventListener('error', onError);
        try {
          const workerInitialization = initialization.take();
          delegation.posted = this.transportProfile.start('posted_to_start_notice', 'initialize');
          this.pendingStarts.set(delegation.token.taskId, { delegation });
          worker.postMessage(
            {
              type: 'initialize',
              initialization: workerInitialization,
              lifecycleOwnerId: this.lifecycleOwnerId,
              hostCapabilities,
              executionKind,
              delegation: delegation.permit
            },
            workerInitialization instanceof ArrayBuffer ? [workerInitialization] : []
          );
        } catch (error) {
          this.pendingStarts.delete(delegation.token.taskId);
          rejectAndCleanup(asError(error));
        }
      });
      await this.ready;
    } finally {
      this.busy = false;
      this.batchStartedAt = null;
    }
  }

  private relationEpoch = 0;
  private relationBroker: { session: number; relation: AcceleratorWorkerRelation } | null = null;

  private async installWorkerPack(pack?: AcceleratorWorkerRelation | null): Promise<void> {
    this.relationBroker = null;
    if ((!pack || pack.seed.byteLength === 0) && this.installedConditionedProfile === null) return;
    const session = ++this.relationEpoch;
    const worker = this.worker;
    if (!worker) throw new Error('distributed verifier worker disappeared before relation setup');
    await new Promise<void>((resolve, reject) => {
      const rejectAndCleanup = (error: Error) => {
        cleanup();
        reject(error);
      };
      const cleanup = () => {
        worker.removeEventListener('message', onMessage);
        worker.removeEventListener('error', onError);
        if (this.packReject === rejectAndCleanup) this.packReject = null;
      };
      const onMessage = (event: MessageEvent<VerifierResponse>) => {
        if (event.data.type === 'accelerator-pack-ready') {
          this.installedConditionedProfile = event.data.applied ? pack?.profile ?? null : null;
          this.relationBroker = event.data.applied && pack ? { session, relation: pack } : null;
          cleanup();
          resolve();
        } else if (event.data.type === 'failed' && event.data.requestId === undefined) {
          rejectAndCleanup(new ClearraWasmRuntimeError(event.data.code, event.data.message, event.data.resourceReport));
        }
      };
      const onError = (event: ErrorEvent) => {
        rejectAndCleanup(new Error(event.message || 'distributed verifier relation setup failed'));
      };
      this.packReject = rejectAndCleanup;
      worker.addEventListener('message', onMessage);
      worker.addEventListener('error', onError);
      try {
        const seed = pack?.seed.slice(0) ?? null;
        worker.postMessage({
          type: 'accelerator-pack',
          profile: pack?.profile ?? null,
          seed, reservedBytes: pack?.reservedBytes ?? 0, session
        }, seed ? [seed] : []);
      } catch (error) {
        if (this.installedConditionedProfile === null) {
          // A failed transfer to a worker with no prior negative authority
          // leaves its exact verifier usable.
          cleanup();
          resolve();
        } else {
          rejectAndCleanup(asError(error));
        }
      }
    });
  }

  private async installWorkerSynopsis(synopsis?: AcceleratorWorkerSynopsis | null): Promise<void> {
    if (!synopsis && this.installedSynopsisProfile === null) return;
    const worker = this.worker;
    if (!worker) throw new Error('distributed verifier worker disappeared before asset setup');
    await new Promise<void>((resolve, reject) => {
      const rejectAndCleanup = (error: Error) => {
        cleanup();
        reject(error);
      };
      const cleanup = () => {
        worker.removeEventListener('message', onMessage);
        worker.removeEventListener('error', onError);
        if (this.synopsisReject === rejectAndCleanup) this.synopsisReject = null;
      };
      const onMessage = (event: MessageEvent<VerifierResponse>) => {
        if (event.data.type === 'accelerator-synopsis-ready') {
          this.installedSynopsisProfile = event.data.applied ? synopsis?.profile ?? null : null;
          cleanup();
          resolve();
        } else if (event.data.type === 'failed' && event.data.requestId === undefined) {
          rejectAndCleanup(new ClearraWasmRuntimeError(event.data.code, event.data.message, event.data.resourceReport));
        }
      };
      const onError = (event: ErrorEvent) => {
        rejectAndCleanup(new Error(event.message || 'distributed verifier asset setup failed'));
      };
      this.synopsisReject = rejectAndCleanup;
      worker.addEventListener('message', onMessage);
      worker.addEventListener('error', onError);
      try {
        worker.postMessage({
          type: 'accelerator-synopsis',
          profile: synopsis?.profile ?? null,
          wire: synopsis?.wire ?? null
        });
      } catch (error) {
        rejectAndCleanup(asError(error));
      }
    });
  }

  async consume(
    batch: ArrayBuffer,
    payloadHash?: Promise<string>
  ): Promise<VerifierConsumeResult> {
    this.currentExactCancellationRequested = false;
    this.busy = false;
    this.batchStartedAt = null;
    let activeDelegation: ActiveDelegation | null = null;
    try {
      await this.ready;
      // consumeLease owns this batch and never retries executable work. Transfer
      // that owner directly instead of retaining a second full wire allocation.
      const workerBatch = batch;
      const delegated = await this.request(
        { type: 'consume', batch: workerBatch },
        [workerBatch],
        payloadHash,
        () => {
          this.busy = true;
          this.batchStartedAt = performance.now();
        }
      );
      activeDelegation = delegated.delegation;
      const response = delegated.response;
      if (response.type !== 'consumed') throw new Error('invalid verifier consume response');
      const accumulated = addProgressCounts(
        this.candidatesVerified,
        response.candidateCount
      );
      this.candidatesVerified = accumulated.value;
      this.candidatesVerifiedAvailable =
        this.candidatesVerifiedAvailable && response.candidateCountAvailable === true;
      this.candidatesVerifiedExact =
        this.candidatesVerifiedExact &&
        response.candidateCountAvailable === true &&
        response.candidateCountExact === true &&
        accumulated.exact;
      this.progress = response.progress;
      const result = {
        candidateCount: response.candidateCount,
        candidateCountAvailable: response.candidateCountAvailable,
        candidateCountExact: response.candidateCountExact,
        sealed: delegated
      };
      activeDelegation = null;
      return result;
    } catch (error) {
      if (activeDelegation) {
        await this.failDelegation(activeDelegation, asError(error).message);
      }
      throw error;
    } finally {
      this.busy = false;
      this.batchStartedAt = null;
    }
  }

  progressSnapshot(now: number) {
    return {
      geometryNodes: this.progress.geometryNodes,
      candidatesVerified: this.candidatesVerified,
      buildNodes: this.progress.buildNodes,
      coverageChecks: this.progress.coverageChecks,
      availability: {
        geometryNodes: this.progress.availability.geometryNodes,
        candidatesVerified: this.initialized && this.candidatesVerifiedAvailable,
        buildNodes: this.progress.availability.buildNodes,
        coverageChecks: this.progress.availability.coverageChecks
      },
      exactness: {
        geometryNodes: this.progress.exactness.geometryNodes,
        candidatesVerified:
          this.initialized &&
          this.candidatesVerifiedAvailable &&
          this.candidatesVerifiedExact,
        buildNodes: this.progress.exactness.buildNodes,
        coverageChecks: this.progress.exactness.coverageChecks
      },
      ready: this.initialized,
      // `busy` owns the complete durable transaction, including coordinator
      // journal and result-seal waits. Only `executing` means this Web Worker
      // has received its run grant and is doing WASM work.
      active: this.executing,
      batchAgeMs: this.batchStartedAt === null ? 0 : Math.max(0, now - this.batchStartedAt)
    };
  }

  async finish(): Promise<DelegatedVerifierResponse> {
    this.busy = false;
    this.batchStartedAt = null;
    let activeDelegation: ActiveDelegation | null = null;
    try {
      await this.ready;
      const delegated = await this.request({ type: 'finish' }, [], undefined, () => {
        this.busy = true;
        this.batchStartedAt = performance.now();
      });
      activeDelegation = delegated.delegation;
      const response = delegated.response;
      if (response.type !== 'finished') throw new Error('invalid verifier finish response');
      activeDelegation = null;
      return delegated;
    } catch (error) {
      if (activeDelegation) {
        await this.failDelegation(activeDelegation, asError(error).message);
      }
      throw error;
    } finally {
      this.busy = false;
      this.batchStartedAt = null;
    }
  }

  isReady(): boolean {
    return this.initialized;
  }

  hintCoverage(): void {
    if (this.initialized) {
      this.worker?.postMessage({ type: 'coverage-hint', initializationTaskId: this.initializationTaskId });
    }
  }

  cancelExactTasks(): void {
    this.exactCancellationRequested = true;
    this.cancelCurrentExactTask();
  }

  cancelCurrentExactTask(): void {
    this.currentExactCancellationRequested = true;
    for (const [requestId, request] of this.pending) {
      if (request.operation === 'consume') {
        this.worker?.postMessage({ type: 'cancel-exact-task', requestId });
      }
    }
  }

  terminate() {
    this.release(new Error('distributed verifier terminated'));
  }

  retireInitializer() {
    this.release(new VerifierRetiredError());
  }

  dispose() {
    this.release(new Error('distributed verifier disposed'));
  }

  private async request(
    message: { type: 'consume'; batch: ArrayBuffer } | { type: 'finish' },
    transfer: Transferable[] = [],
    payloadHash?: Promise<string>,
    onExecutablePosted?: () => void
  ): Promise<DelegatedVerifierResponse> {
    const worker = this.requireWorker();
    const requestId = this.nextRequestId++;
    const payload = message.type === 'consume' ? message.batch : 'clearra-verifier-finish-v1';
    const delegation = await this.publishExecutableDelegation(
      worker,
      message.type,
      payloadHash ?? this.transportProfile.measure('payload_hash', message.type, () => sha256Hex(payload)),
      message.type === 'consume' ? message.batch.byteLength : 0
    );
    this.requirePublishedWorker(worker, delegation);
    return new Promise((resolve, reject) => {
      const pending: PendingRequest = {
        resolve,
        reject,
        partials: [],
        operation: message.type,
        stallDeadlineAt: this.requestStallDeadline(message.type),
        delegation
      };
      this.pending.set(requestId, pending);
      delegation.posted = this.transportProfile.start('posted_to_start_notice', message.type);
      this.pendingStarts.set(delegation.token.taskId, { delegation });
      this.ensureRequestWatchdogScan();
      try {
        worker.postMessage({ ...message, requestId, delegation: delegation.permit }, transfer);
        if (message.type === 'consume' && (this.exactCancellationRequested || this.currentExactCancellationRequested)) {
          // Preserve execution/delegation identity. The authorized worker must
          // return a durable Cancelled receipt, not silently drop issued work.
          worker.postMessage({ type: 'cancel-exact-task', requestId });
        }
        onExecutablePosted?.();
      } catch (error) {
        this.pendingStarts.delete(delegation.token.taskId);
        this.deletePendingRequest(requestId);
        void this.failDelegation(delegation, 'worker executable transport failed');
        reject(
          new VerifierTransportError('distributed verifier request transport failed', {
            cause: error
          })
        );
      }
    });
  }

  private createWorker(): Worker {
    const worker = this.workerFactory();
    worker.onmessage = (event: MessageEvent<VerifierResponse>) => {
      if (this.worker !== worker) return;
      const response = event.data;
      if (response.type === 'conditioned-queries') {
        const broker = this.relationBroker;
        if (!broker || response.session !== broker.session || response.profile !== broker.relation.profile) return;
        try {
          if (!(response.wire instanceof ArrayBuffer) || response.wire.byteLength > 256 * 1024) {
            throw new Error('bounded relation query rejected');
          }
          const reply = broker.relation.answerQueries(response.wire);
          const postReply = (wire: ArrayBuffer) => {
            if (this.worker !== worker || this.relationBroker !== broker) return;
            if (!(wire instanceof ArrayBuffer) || wire.byteLength > 256 * 1024) {
              throw new Error('bounded relation reply rejected');
            }
            worker.postMessage({ type: 'conditioned-reply', profile: response.profile,
              session: response.session, wire }, [wire]);
          };
          if (isPromise(reply)) {
            void reply.then(postReply).catch((error) => {
              if (this.worker === worker && this.relationBroker === broker) {
                this.onFatalWorkerError(asError(error));
              }
            });
          } else postReply(reply);
        } catch (error) {
          this.onFatalWorkerError(asError(error)); // invalidate even idle, already sealed partials
        }
        return;
      }
      if (response.type === 'failed' && response.requestId === undefined && this.initialized) {
        this.onFatalWorkerError(new ClearraWasmRuntimeError(response.code, response.message, response.resourceReport));
        return;
      }
      if (response.type === 'delegation-accepted') {
        const pending = this.pendingOffers.get(response.acceptance.taskId);
        if (!pending) return;
        if (
          response.acceptance.fencingTokenDecimal !== pending.token.fencingTokenDecimal
        ) {
          this.rejectPendingOffer(
            response.acceptance.taskId,
            new Error('distributed verifier returned a stale delegation fence')
          );
          return;
        }
        this.resolvePendingOffer(response.acceptance.taskId, response.acceptance);
        return;
      }
      if (response.type === 'delegation-rejected') {
        this.rejectPendingOffer(
          response.taskId,
          new ClearraWasmRuntimeError(response.code, response.message)
        );
        return;
      }
      if (response.type === 'delegation-started') {
        this.acknowledgeExecutableStart(response.taskId, response.fencingTokenDecimal);
        return;
      }
      if (response.type === 'ready') return;
      if (!('requestId' in response)) return;
      const requestId = response.requestId;
      if (requestId === undefined) return;
      const pending = this.pending.get(requestId);
      if (!pending) return;
      if (response.type === 'coverage-snapshot') {
        if (this.executing && pending.operation === 'consume') this.onCoverage(this, response.wire);
        return;
      }
      if (response.type === 'heartbeat') {
        this.progress = response.progress;
        pending.stallDeadlineAt = this.requestStallDeadline(pending.operation);
        void pending.delegation.authority
          .heartbeat(pending.delegation.token)
          .catch((error) => {
            // A renewal can settle after this immutable result was sealed or
            // the client was reused. Only its still-pending request may fail
            // this worker; an old lease cannot terminate a replacement task.
            if (this.pending.get(requestId) === pending) this.release(asError(error));
          });
        return;
      }
      if (response.type === 'partial') {
        pending.stallDeadlineAt = this.requestStallDeadline(pending.operation);
        // Hash the transferred bytes while the worker computes later chunks.
        // Only the sealed reply may commit these chunks, in arrival order.
        pending.partials.push(describePartial(response.partial));
        return;
      }
      if (response.type === 'failed') {
        this.executing = false;
        pending.delegation.executing?.(true);
        this.deletePendingRequest(requestId);
        void this.failDelegation(pending.delegation, response.message);
        pending.reject(new ClearraWasmRuntimeError(response.code, response.message, response.resourceReport));
      } else {
        this.executing = false;
        pending.delegation.executing?.();
        void sealVerifierResponse(pending.operation, pending.delegation, pending.partials, response)
          .then((sealed) => {
            if (this.pending.get(requestId) !== pending) {
              void this.failDelegation(pending.delegation, 'result was cancelled before apply');
              return;
            }
            this.deletePendingRequest(requestId);
            pending.resolve(sealed);
          })
          .catch((error) => {
            if (this.pending.get(requestId) === pending) this.deletePendingRequest(requestId);
            void this.failDelegation(pending.delegation, asError(error).message);
            pending.reject(asError(error));
          });
      }
    };
    worker.onerror = (event) => {
      this.handleWorkerTransportFailure(
        worker, new VerifierTransportError(event.message || 'distributed verifier worker failed')
      );
    };
    worker.onmessageerror = () => {
      this.handleWorkerTransportFailure(
        worker, new VerifierTransportError('distributed verifier worker returned an invalid message')
      );
    };
    return worker;
  }

  private handleWorkerTransportFailure(worker: Worker, error: Error): void {
    if (this.worker !== worker) return;
    const wasReady = this.initialized;
    this.release(error);
    // A ready worker can hold exact state for already committed tasks. It is
    // not an unissued initializer that ready-subset finalization may discard.
    if (wasReady) this.onFatalWorkerError(error);
  }

  private requireWorker(expected?: Worker): Worker {
    const worker = this.worker;
    if (!worker || (expected && worker !== expected)) {
      throw new VerifierTransportError('distributed verifier worker ownership ended');
    }
    return worker;
  }

  private requirePublishedWorker(worker: Worker, delegation: ActiveDelegation): void {
    try {
      this.requireWorker(worker);
    } catch (error) {
      // A release can land after publish settled but before its caller was
      // queued. This permit never reached the worker or a pending request.
      void this.failDelegation(delegation, asError(error).message);
      throw error;
    }
  }

  private async publishExecutableDelegation(
    worker: Worker,
    operation: 'initialize' | 'consume' | 'finish',
    hash: Promise<string>,
    memoryBytes: number
  ): Promise<ActiveDelegation> {
    const [authority, payloadSha256] = await Promise.all([this.getDelegationAuthority(), hash]);
    this.requireWorker(worker);
    const requestSha256 = operation === 'initialize' ? payloadSha256 : this.rootRequestSha256 ?? payloadSha256;
    const taskId = `${this.jobId}:${this.clientId}:${this.nextDelegationTask++}:${operation}`;
    const identity = { jobId: this.jobId, taskId, coordinatorId: this.coordinatorId, payloadSha256, requestSha256 };
    const budget = { computeUnitsDecimal: '1', memoryBytesDecimal: String(memoryBytes) };
    // No message crosses either pair. Keep both publication barriers around
    // the worker's actual acceptance, including when the transport is retired.
    const paired = authority.supportsPublicationPairs;
    const prepared = paired
      ? await this.transportProfile.measure('prepare_offer', operation, () => authority.prepareAndOffer(identity, budget))
      : { token: await this.transportProfile.measure('prepare', operation, () => authority.prepare(identity, budget)), offer: null };
    const { token } = prepared;
    try {
      this.requireWorker(worker);
      const offer = prepared.offer ??
        await this.transportProfile.measure('offered', operation, () => authority.offered(token));
      const acceptance = await this.transportProfile.measure('offer_round_trip', operation, () =>
        this.sendDelegationOffer(worker, token, offer));
      if (!paired) {
        await this.transportProfile.measure('accepted', operation, () => authority.accepted(token, acceptance));
      }
      this.requireWorker(worker);
      const permit = paired
        ? await this.transportProfile.measure('accept_publish', operation, () => authority.acceptAndPublish(token, acceptance))
        : await this.transportProfile.measure('published', operation, () => authority.publish(token));
      this.requireWorker(worker);
      return { authority, token, permit, profile: this.transportProfile, operation };
    } catch (error) {
      try {
        await authority.failedClosed(token, asError(error).message);
      } catch {
        // The original journal/transport failure is the authoritative error.
      }
      throw error;
    }
  }

  private sendDelegationOffer(
    worker: Worker,
    token: DelegationToken,
    offer: DelegationOffer
  ): Promise<DelegationAcceptance> {
    this.requireWorker(worker);
    return new Promise((resolve, reject) => {
      const timeout = setTimeout(() => {
        this.rejectPendingOffer(
          token.taskId,
          new Error(`distributed verifier offer timed out after ${OFFER_ACCEPT_TIMEOUT_MS} ms`)
        );
      }, OFFER_ACCEPT_TIMEOUT_MS);
      const nodeTimer = timeout as unknown as { unref?: () => void };
      nodeTimer.unref?.();
      this.pendingOffers.set(token.taskId, {
        resolve,
        reject,
        timeout,
        token
      });
      try {
        // The offer deliberately contains no executable initialization, batch,
        // command, or finish payload.
        worker.postMessage({ type: 'delegation-offer', offer });
      } catch (error) {
        this.rejectPendingOffer(token.taskId, asError(error));
      }
    });
  }

  private resolvePendingOffer(taskId: string, acceptance: DelegationAcceptance): void {
    const pending = this.pendingOffers.get(taskId);
    if (!pending) return;
    this.pendingOffers.delete(taskId);
    clearTimeout(pending.timeout);
    pending.resolve(acceptance);
  }

  private rejectPendingOffer(taskId: string, error: Error): void {
    const pending = this.pendingOffers.get(taskId);
    if (!pending) return;
    this.pendingOffers.delete(taskId);
    clearTimeout(pending.timeout);
    // The publication catch owns the durable failure receipt, including
    // rejection during release. Never race two writes for one failed offer.
    pending.reject(error);
  }

  private acknowledgeExecutableStart(taskId: string, fencingTokenDecimal: string): void {
    const pending = this.pendingStarts.get(taskId);
    if (!pending) return;
    pending.delegation.posted?.();
    if (pending.delegation.token.fencingTokenDecimal !== fencingTokenDecimal) {
      this.pendingStarts.delete(taskId);
      this.release(new Error('distributed verifier returned a stale executable start fence'));
      return;
    }
    void this.transportProfile.measure('running_commit', pending.delegation.operation,
      () => pending.delegation.authority.running(pending.delegation.token))
      .then(() => {
        if (this.pendingStarts.get(taskId) !== pending) return;
        const worker = this.worker;
        if (!worker) throw new Error('distributed verifier disappeared before start ACK');
        pending.delegation.executing = this.transportProfile.start('run_grant_to_reply', pending.delegation.operation);
        this.executing = true;
        worker.postMessage({
          type: 'delegation-run',
          taskId,
          fencingTokenDecimal
        });
        this.pendingStarts.delete(taskId);
        if (pending.delegation.operation === 'consume') this.onFirstWork(this);
      })
      .catch((error) => {
        if (this.pendingStarts.get(taskId) !== pending) return;
        this.pendingStarts.delete(taskId);
        this.release(asError(error));
      });
  }

  private async completeDelegation(delegation: ActiveDelegation): Promise<void> {
    const sealed = await sealVerifierResponse('initialize', delegation, [], { type: 'ready' });
    delegation.authority.resultApplicationDecision(
      delegation.token,
      sealed.resultSha256
    );
    await this.transportProfile.measure('completed', 'initialize', () =>
      this.transportProfile.measure('result_applied', 'initialize', () =>
        delegation.authority.resultAppliedAndCompleted(delegation.token)));
    // WASM ready is not yet a committed execution capability. In particular,
    // ready-subset finalization must not carry a still-committing initializer
    // into the next query. Each worker remains progressively usable as soon
    // as its own durable transaction completes, without joining its siblings.
    if (this.initializationDelegation !== delegation || !this.worker) {
      throw new VerifierRetiredError();
    }
    this.initializationTaskId = delegation.token.taskId;
    this.initialized = true;
  }

  private async failDelegation(
    delegation: ActiveDelegation,
    reason: string
  ): Promise<void> {
    try {
      await delegation.authority.failedClosed(delegation.token, reason);
    } catch {
      // Cleanup must not replace the worker/journal failure that caused it.
    }
  }

  private requestStallDeadline(operation: PendingRequest['operation']): number {
    const timeoutMs = this.requestStallTimeout(operation);
    return timeoutMs > 0 ? performance.now() + timeoutMs : Number.POSITIVE_INFINITY;
  }

  private requestStallTimeout(operation: PendingRequest['operation']): number {
    return operation === 'finish'
      ? this.finishStallTimeoutMs
      : this.requestStallTimeoutMs;
  }

  private ensureRequestWatchdogScan() {
    if (this.requestWatchdogScan !== null) return;
    if (this.requestStallTimeoutMs === 0 && this.finishStallTimeoutMs === 0) return;
    this.requestWatchdogScan = setInterval(() => {
      if (this.pending.size === 0) return;
      const now = performance.now();
      for (const pending of this.pending.values()) {
        if (now < pending.stallDeadlineAt) continue;
        const timeoutMs = this.requestStallTimeout(pending.operation);
        this.release(
          new VerifierTransportError(
            `distributed verifier ${pending.operation} stalled for ${timeoutMs} ms`
          )
        );
        return;
      }
    }, this.requestWatchdogScanIntervalMs);
    const nodeTimer = this.requestWatchdogScan as unknown as { unref?: () => void };
    nodeTimer.unref?.();
  }

  private deletePendingRequest(requestId: number) {
    this.pending.delete(requestId);
  }

  private release(error: Error) {
    if (this.requestWatchdogScan !== null) {
      clearInterval(this.requestWatchdogScan);
      this.requestWatchdogScan = null;
    }
    const worker = this.worker;
    this.worker = null;
    if (worker) {
      worker.onmessage = null;
      worker.onerror = null;
      worker.onmessageerror = null;
      worker.terminate();
    }
    const prewarmReject = this.prewarmReject;
    const packReject = this.packReject;
    const synopsisReject = this.synopsisReject;
    const readyReject = this.readyReject;
    this.prewarmReject = null;
    this.packReject = null;
    this.synopsisReject = null;
    this.installedConditionedProfile = null;
    this.relationBroker = null;
    this.installedSynopsisProfile = null;
    this.readyReject = null;
    prewarmReject?.(error);
    packReject?.(error);
    synopsisReject?.(error);
    readyReject?.(error);
    if (this.initializationDelegation) {
      void this.failDelegation(this.initializationDelegation, error.message);
      this.initializationDelegation = null;
    }
    for (const pending of this.pendingOffers.values()) {
      clearTimeout(pending.timeout);
      pending.reject(error);
    }
    this.pendingOffers.clear();
    for (const pending of this.pendingStarts.values()) {
      void this.failDelegation(pending.delegation, error.message);
    }
    this.pendingStarts.clear();
    for (const pending of this.pending.values()) {
      void this.failDelegation(pending.delegation, error.message);
      pending.reject(error);
    }
    this.pending.clear();
    this.ready = null;
    this.prewarmed = null;
    this.candidatesVerified = 0;
    this.candidatesVerifiedAvailable = true;
    this.candidatesVerifiedExact = true;
    this.progress = emptyVerifierProgress();
    this.batchStartedAt = null;
    this.initialized = false;
    this.exactCancellationRequested = false;
    this.lifecycleOwnerId = '';
    this.rootRequestSha256 = null;
    this.busy = false;
    this.executing = false;
  }
}

type PartialConsumer = ((partial: ArrayBuffer) => void) |
  ((partial: ArrayBuffer) => Promise<void>);

export class ClearraVerifierPool {
  private readonly transportProfile = new VerifierTransportProfile();
  beginTransportProfile() { this.transportProfile.begin(); }
  finishTransportProfile() { return this.transportProfile.finish(); }
  private clients: VerifierClient[] = [];
  private waiters: PoolWaiter[] = [];
  private inFlight = new Set<Promise<void>>();
  private sourceAdmissions = new Set<Promise<void>>();
  private resultCommitTail: Promise<void> = Promise.resolve();
  private coverage: VerifierCoverageUnion | null = null;
  private leasedClients = new Set<VerifierClient>();
  private exactTaskKeys = new Map<VerifierClient, { key: ArrayBuffer; cancelled: boolean }>();
  private targetWorkerCount = 0;
  private generation = 0;
  private readySubsetFinalization: {
    generation: number;
    retiredClients: Set<VerifierClient>;
  } | null = null;
  private active = false;
  private issuanceClosed = true;
  private failure: Error | null = null;
  private readonly jobId = uniqueDelegationUuid();
  private readonly bootId = uniqueDelegationUuid();
  private delegationAuthority?: Promise<DurableDelegationAuthority>;
  private readonly coordinatorId = `unverified-local-build:${this.bootId}`;
  private nextClientId = 1;

  private readonly initializationTimeoutMs: number;
  private readonly requestStallTimeoutMs: number;
  private readonly finishStallTimeoutMs: number;

  constructor(
    private readonly workerFactory: VerifierWorkerFactory = createVerifierWorker,
    options: ClearraVerifierPoolOptions = {}
  ) {
    // Serial execution and speculative warmup never publish delegated work.
    // Open a single journal on first publication, where failures have an owner.
    // An eager open can otherwise terminate an idle worker before its first job.
    if (options.delegationAuthority) {
      this.delegationAuthority = Promise.resolve(options.delegationAuthority);
      void this.delegationAuthority.catch(() => undefined);
    }
    this.initializationTimeoutMs = positiveTimeout(
      options.initializationTimeoutMs,
      VERIFIER_INITIALIZATION_TIMEOUT_MS
    );
    this.requestStallTimeoutMs = positiveTimeout(
      options.requestStallTimeoutMs,
      VERIFIER_REQUEST_STALL_TIMEOUT_MS
    );
    this.finishStallTimeoutMs = positiveTimeout(
      options.finishStallTimeoutMs,
      VERIFIER_FINISH_STALL_TIMEOUT_MS
    );
  }

  async prewarm(
    size: number,
    compiledModule?: WebAssembly.Module,
    lifecycleOwnerId = '',
    hostCapabilities?: ClearraWasmHostCapabilities
  ) {
    // Speculative readiness is not an execution owner. In particular a late
    // UI warmup request must not advance the generation of a foreground job
    // that is waiting for its exact results to be committed.
    if (this.active) return;
    const generation = ++this.generation;
    try {
      while (this.clients.length < size) {
        this.clients.push(this.createClient());
      }
      // Prewarm expresses a readiness floor, not an execution lease. Preserve
      // already-warm clients after a larger job; initialize still trims to its
      // exact admitted size, and cancellation releases the whole cache.
      await Promise.all(
        this.clients.map((client) =>
          client.prewarm(compiledModule, lifecycleOwnerId, hostCapabilities)
        )
      );
      if (generation !== this.generation) return;
    } catch (error) {
      if (generation !== this.generation) return;
      this.fail(error);
      throw this.failure;
    }
  }

  async initialize(
    initialization: string | ArrayBuffer,
    size: number,
    compiledModule?: WebAssembly.Module,
    lifecycleOwnerId = '',
    recoveryMode: ClearraVerifierRecoveryMode = 'atomic-task',
    hostCapabilities?: ClearraWasmHostCapabilities,
    executionKind: ClearraWorkerExecutionKind = 'geometry-verifier',
    legalBoardSynopsis?: AcceleratorWorkerSynopsis | null,
    conditionedPack?: AcceleratorWorkerRelation | null
  ) {
    const generation = ++this.generation;
    this.readySubsetFinalization = null;
    this.active = true;
    this.coverage = executionKind === 'geometry-verifier' ? new VerifierCoverageUnion() : null;
    this.issuanceClosed = false;
    this.failure = null;
    this.resultCommitTail = Promise.resolve();
    this.sourceAdmissions.clear();
    // All durable v0.8 modes seal an immutable task result before merger
    // application. The legacy `streaming` label is accepted as an input
    // compatibility spelling but does not re-enable streaming application.
    void recoveryMode;
    this.targetWorkerCount = size;
    this.leasedClients.clear();
    this.exactTaskKeys.clear();
    try {
      if (size < 1) throw new Error('distributed verifier pool requires a worker');
      while (this.clients.length > size) this.clients.pop()?.dispose();
      while (this.clients.length < size) {
        this.clients.push(this.createClient());
      }
      const relation = conditionedPack && size <= conditionedPack.maximumPeers ? conditionedPack : null;
      // Hash one owned snapshot during prewarm. Each verifier still receives
      // an independent transferable and validates its bytes before starting.
      const snapshot = typeof initialization === 'string' ? initialization : initialization.slice(0);
      let remaining = this.clients.length;
      const shared: VerifierInitialization = {
        byteLength: byteLength(snapshot),
        hash: this.transportProfile.measure('payload_hash', 'initialize', () => sha256Hex(snapshot)),
        // Only the last sender may detach the snapshot. A retired initializer
        // leaves an unused slot, never an extra reader of a detached buffer.
        take: () => typeof snapshot === 'string' || --remaining === 0 ? snapshot : snapshot.slice(0)
      };
      void shared.hash.catch(() => undefined); // All warmups may be retired.
      const initializations = this.clients.map(async (client) => {
        const initializationTask = withTimeout(
          client.initialize(
            shared,
            compiledModule,
            lifecycleOwnerId,
            hostCapabilities,
            executionKind,
            legalBoardSynopsis,
            relation
          ),
          this.initializationTimeoutMs,
          'distributed verifier initialization'
        );
        void initializationTask.then(
          () => {
            // Initialization is intentionally progressive. The producer may
            // already have a batch waiting, so make this worker schedulable as
            // soon as its own executable is ready instead of waiting for the
            // slowest member of the requested pool.
            if (this.active && generation === this.generation) {
              this.wakeNextWaiter();
            }
          },
          () => undefined
        );
        try {
          await initializationTask;
        } catch (error) {
          if (this.isRetiredInitializer(generation, client)) return;
          throw error;
        }
      });
      await Promise.all(initializations);
      if (this.isReadySubsetFinalization(generation)) return;
      this.assertActive(generation);
    } catch (error) {
      // A cancelled/retired initializer may settle after the next exact query
      // has already begun. Its stale rejection must not kill that new pool.
      if (generation !== this.generation) return;
      this.fail(error);
      throw this.failure;
    }
  }

  async enqueue(batch: ArrayBuffer, consumePartial: PartialConsumer) {
    await this.enqueueWork(batch, consumePartial);
  }

  /** Reserve a ready executor before issuing an exact task from its owner.
   * No task is held in a host queue while every remote executor is busy. */
  async enqueueFromSource(
    takeTask: () => ArrayBuffer | null | Promise<ArrayBuffer | null>,
    consumePartial: PartialConsumer,
    taskKey?: () => ArrayBuffer | Promise<ArrayBuffer>
  ): Promise<boolean> {
    return this.enqueueWork(takeTask, consumePartial, taskKey);
  }

  private async enqueueWork(
    source: ArrayBuffer | (() => ArrayBuffer | null | Promise<ArrayBuffer | null>),
    consumePartial: PartialConsumer,
    taskKey?: () => ArrayBuffer | Promise<ArrayBuffer>
  ): Promise<boolean> {
    const generation = this.generation;
    this.assertActive(generation);
    this.assertIssuanceOpen();
    let client = this.findAvailableClient();
    // The producer already handed us this one owned packet. Overlap its
    // digest with backpressure. Exact sources still issue only after leasing.
    const hash = !client && typeof source !== 'function'
      ? this.transportProfile.measure('payload_hash', 'consume', () => sha256Hex(source))
      : undefined;
    void hash?.catch(() => undefined); // Cancellation can retire this waiter.
    const readyWait = this.transportProfile.start('ready_client_wait');
    while (!client) {
      await new Promise<void>((resolve, reject) =>
        this.waiters.push({ generation, resolve, reject })
      );
      this.assertActive(generation);
      this.assertIssuanceOpen();
      client = this.findAvailableClient();
    }
    readyWait();
    this.leasedClients.add(client);
    let admission: Promise<void> | undefined;
    let closeAdmission: (() => void) | undefined;
    const retainAdmission = () => {
      if (admission) return;
      admission = new Promise<void>((resolve) => { closeAdmission = resolve; });
      this.sourceAdmissions.add(admission);
    };
    let batch: ArrayBuffer | null;
    try {
      // A remote source retains its compute state. Reserve this executor while
      // the source answers and fence ownership again after every async boundary.
      const taken = typeof source === 'function' ? source() : source;
      if (isPromise(taken)) retainAdmission();
      batch = isPromise(taken) ? await taken : taken;
      this.assertActive(generation);
      this.assertIssuanceOpen();
      if (batch !== null && taskKey) {
        const takenKey = taskKey();
        if (isPromise(takenKey)) retainAdmission();
        const key = isPromise(takenKey) ? await takenKey : takenKey;
        if (key.byteLength !== 56) throw new Error('exact task routing key must contain its full core identity');
        this.assertActive(generation);
        this.assertIssuanceOpen();
        this.exactTaskKeys.set(client, { key, cancelled: false });
      }
    } catch (error) {
      if (generation === this.generation) {
        this.leasedClients.delete(client);
        this.exactTaskKeys.delete(client);
        this.wakeNextWaiter();
        // A terminal drain cannot succeed while a reserved source call may
        // already have claimed work that is now forbidden from dispatching.
        if (this.active && this.issuanceClosed) this.fail(error);
      }
      throw error;
    } finally {
      if (admission) this.sourceAdmissions.delete(admission);
      closeAdmission?.();
    }
    if (batch === null) {
      this.leasedClients.delete(client);
      this.wakeNextWaiter();
      return false;
    }
    const operation = this.consumeLease(client, batch, consumePartial, generation, hash);
    this.inFlight.add(operation);
    const succeeded = () => {
      this.inFlight.delete(operation);
      this.wakeNextWaiter();
    };
    const failed = (error: unknown) => {
      this.inFlight.delete(operation);
      if (!this.active || generation !== this.generation) return;
      this.fail(error);
    };
    void operation.then(succeeded, failed);
    return true;
  }

  async finish(
    consumePartial: PartialConsumer,
    options: ClearraVerifierPoolFinishOptions = {}
  ): Promise<number> {
    const generation = this.generation;
    this.assertActive(generation);
    this.closeIssuance();
    await this.waitForIdle();
    this.assertActive(generation);
    if (options.readySubset) await this.retainReadySubset(generation);
    this.assertActive(generation);
    const finished = await Promise.all(
      this.clients.map(async (client) => {
        try {
          const value = await client.finish();
          // A sealed worker result can be merged while siblings still finalize.
          // Keep coordinator mutation and durable receipts in one ordered queue;
          // a rejected commit poisons the queue instead of applying later results.
          await this.commitResult(value, consumePartial, generation);
        } catch (error) {
          if (this.active && generation === this.generation) this.fail(error);
          throw error;
        }
      })
    );
    this.assertActive(generation);
    this.active = false;
    this.coverage = null;
    return finished.length;
  }

  async waitForIdle(): Promise<void> {
    const generation = this.generation;
    do {
      await Promise.allSettled([...this.sourceAdmissions, ...this.inFlight]);
      this.assertActive(generation);
    } while (this.sourceAdmissions.size > 0 || this.inFlight.size > 0);
  }

  /** Backpressure is not more producer work. Suspend until one exact result
   * is committed, without joining slower siblings or running an idle hot loop. */
  async waitForTaskProgress(): Promise<void> {
    const generation = this.generation;
    this.assertActive(generation);
    if (this.inFlight.size === 0) {
      throw new Error('producer awaits a result without an in-flight verifier task');
    }
    await Promise.race([...this.inFlight]);
    this.assertActive(generation);
  }

  /** Every atomic task already emitted and durably committed its own receipt.
   * This is a transport lifetime boundary, never an exact-proof conclusion. */
  async completeAtomicTasks(): Promise<number> {
    const generation = this.generation;
    this.assertActive(generation);
    this.closeIssuance();
    await this.waitForIdle();
    await this.retainReadySubset(generation);
    this.assertActive(generation);
    this.active = false;
    this.coverage = null;
    return this.clients.length;
  }

  cancelExactTasks(): void {
    // The caller must already own a validated positive witness. Cancelled
    // siblings still return their issued task identity and are sealed/drained.
    for (const client of this.clients) client.cancelExactTasks();
  }

  async cancelRedundantExactTasks(
    redundant: (key: ArrayBuffer) => boolean | Promise<boolean>
  ): Promise<void> {
    const generation = this.generation;
    this.assertActive(generation);
    for (const [client, task] of this.exactTaskKeys) {
      if (task.cancelled) continue;
      const decision = redundant(task.key);
      const isRedundant = isPromise(decision) ? await decision : decision;
      this.assertActive(generation);
      if (isRedundant && this.exactTaskKeys.get(client) === task && !task.cancelled) {
        task.cancelled = true;
        client.cancelCurrentExactTask();
      }
    }
  }

  progressSnapshot(now = performance.now()): ClearraVerifierPoolProgress {
    if (!this.active) return emptyPoolProgress();
    const snapshots = this.clients.map((client) => client.progressSnapshot(now));
    const readySnapshots = snapshots.filter((snapshot) => snapshot.ready);
    const candidatesVerified = aggregateProgressCounts(
      snapshots.map((snapshot) => ({
        value: snapshot.candidatesVerified,
        available: snapshot.availability.candidatesVerified,
        exact: snapshot.exactness.candidatesVerified
      }))
    );
    const geometryNodes = aggregateProgressCounts(
      snapshots.map((snapshot) => ({
        value: snapshot.geometryNodes,
        available: snapshot.availability.geometryNodes,
        exact: snapshot.exactness.geometryNodes
      }))
    );
    const buildNodes = aggregateProgressCounts(
      snapshots.map((snapshot) => ({
        value: snapshot.buildNodes,
        available: snapshot.availability.buildNodes,
        exact: snapshot.exactness.buildNodes
      }))
    );
    const coverageChecks = aggregateProgressCounts(
      snapshots.map((snapshot) => ({
        value: snapshot.coverageChecks,
        available: snapshot.availability.coverageChecks,
        exact: snapshot.exactness.coverageChecks
      }))
    );
    return {
      geometryNodes: geometryNodes.value,
      candidatesVerified: candidatesVerified.value,
      buildNodes: buildNodes.value,
      coverageChecks: coverageChecks.value,
      availability: {
        geometryNodes: geometryNodes.available,
        candidatesVerified: candidatesVerified.available,
        buildNodes: buildNodes.available,
        coverageChecks: coverageChecks.available
      },
      exactness: {
        geometryNodes: geometryNodes.exact,
        candidatesVerified: candidatesVerified.exact,
        buildNodes: buildNodes.exact,
        coverageChecks: coverageChecks.exact
      },
      readyWorkers: readySnapshots.length,
      // Only a granted WASM execution counts as active CPU work. Durable offer,
      // journal and result-seal waits remain visible through oldestBatchMs, but
      // must not make an idle worker look computationally active.
      activeWorkers: snapshots.filter((snapshot) => snapshot.active).length,
      workerCount: this.targetWorkerCount,
      oldestBatchMs: snapshots.reduce(
        (oldest, snapshot) => Math.max(oldest, snapshot.batchAgeMs),
        0
      )
    };
  }

  cancel() {
    this.active = false;
    this.coverage = null;
    this.issuanceClosed = true;
    this.failure = null;
    this.generation++;
    this.readySubsetFinalization = null;
    for (const client of this.clients) client.terminate();
    this.clients = [];
    this.inFlight.clear();
    this.sourceAdmissions.clear();
    this.leasedClients.clear();
    this.exactTaskKeys.clear();
    this.targetWorkerCount = 0;
    const error = new Error('distributed verifier pool cancelled');
    for (const waiter of this.waiters.splice(0)) waiter.reject(error);
  }

  private findAvailableClient(): VerifierClient | undefined {
    return this.clients.find(
      (candidate) =>
        candidate.isReady() && !candidate.busy && !this.leasedClients.has(candidate)
    );
  }

  private async retainReadySubset(generation: number): Promise<void> {
    while (!this.clients.some((client) => client.isReady())) {
      await new Promise<void>((resolve, reject) =>
        this.waiters.push({ generation, resolve, reject })
      );
      this.assertActive(generation);
    }

    const readyClients = this.clients.filter((client) => client.isReady());
    if (readyClients.length === 0) {
      throw new Error('distributed verifier pool completed without a ready worker');
    }
    const retiredClients = this.clients.filter((client) => !client.isReady());
    if (retiredClients.length === 0) return;

    this.readySubsetFinalization = {
      generation,
      retiredClients: new Set(retiredClients)
    };
    this.clients = readyClients;
    this.targetWorkerCount = readyClients.length;
    for (const client of retiredClients) client.retireInitializer();
  }

  private isReadySubsetFinalization(generation: number): boolean {
    return this.readySubsetFinalization?.generation === generation;
  }

  private isRetiredInitializer(
    generation: number,
    client: VerifierClient
  ): boolean {
    // The generation's explicit retirement, not the exception type, revokes
    // this initializer's authority. A journal operation can still reject after
    // the worker was dropped, with no pending worker listener to brand it.
    return this.readySubsetFinalization?.generation === generation &&
      this.readySubsetFinalization.retiredClients.has(client);
  }

  private async consumeLease(
    client: VerifierClient,
    batch: ArrayBuffer,
    consumePartial: PartialConsumer,
    generation: number,
    hash?: Promise<string>
  ): Promise<void> {
    try {
      const result = await client.consume(batch, hash);
      await this.commitResult(result.sealed, consumePartial, generation);
    } finally {
      if (generation === this.generation) {
        this.leasedClients.delete(client);
        this.exactTaskKeys.delete(client);
      }
    }
  }

  private commitResult(
    result: DelegatedVerifierResponse,
    consumePartial: PartialConsumer,
    generation: number
  ): Promise<void> {
    // Once the worker hands a sealed result to the pool, release() can no
    // longer find it in the client's pending requests. Reject stale results
    // before reading the current generation's mutation tail, but still close
    // the old result's exact token.
    try {
      this.assertActive(generation);
    } catch (error) {
      return rejectSealedVerifierResult(result, error);
    }
    const committed = this.resultCommitTail.then(async () => {
      this.assertActive(generation);
      await applySealedVerifierResult(result, consumePartial, () => this.assertActive(generation));
      this.assertActive(generation);
    }).catch((error) => rejectSealedVerifierResult(result, error));
    // One coordinator mutation queue spans consume and finish. Host yielding
    // must not interleave two sealed results or turn a failed application into
    // permission to apply a later result from the same generation. Close each
    // result's own receipt even when a rejected predecessor prevents its
    // callback from running.
    this.resultCommitTail = committed;
    return committed;
  }

  private assertActive(generation: number) {
    if (this.failure) throw this.failure;
    if (!this.active || generation !== this.generation) {
      throw new Error('distributed verifier pool cancelled');
    }
  }

  private assertIssuanceOpen() {
    if (this.issuanceClosed) throw new Error('distributed verifier task issuance is closed');
  }

  private closeIssuance() {
    this.issuanceClosed = true;
    // A task factory that never acquired an executor has not issued a core
    // task. Reject it rather than admitting it after the final drain snapshot.
    const error = new Error('distributed verifier task issuance is closed');
    for (const waiter of this.waiters.splice(0)) waiter.reject(error);
  }

  private fail(error: unknown) {
    if (this.failure) return;
    this.failure = error instanceof Error ? error : new Error(String(error));
    this.active = false;
    this.coverage = null;
    this.issuanceClosed = true;
    this.generation++;
    this.readySubsetFinalization = null;
    for (const client of this.clients) client.terminate();
    this.clients = [];
    this.inFlight.clear();
    this.sourceAdmissions.clear();
    this.leasedClients.clear();
    this.exactTaskKeys.clear();
    this.targetWorkerCount = 0;
    for (const waiter of this.waiters.splice(0)) waiter.reject(this.failure);
  }

  // A complete batch can fit between two timer samples. On each worker's
  // first real run grant, take a live snapshot, bounded by the pool size.
  // Do not report a reservation, an idle initialized worker, or a past peak.
  private firstWork: ((client: VerifierClient) => void) | null = null;
  observeFirstWork(sample: () => void): () => void {
    const seen = new WeakSet<VerifierClient>();
    const listener = (client: VerifierClient) => {
      if (seen.has(client)) return;
      seen.add(client);
      queueMicrotask(() => {
        if (this.firstWork === listener) sample();
      });
    };
    this.firstWork = listener;
    return () => {
      if (this.firstWork === listener) this.firstWork = null;
    };
  }

  private authority(): Promise<DurableDelegationAuthority> {
    return this.delegationAuthority ??= createBrowserDelegationAuthority(() => Date.now(), this.jobId);
  }

  // Called before an automatic root plan publishes anything. Only an opening
  // quota failure can choose serial execution. Corrupt journals, stale owners
  // and all failures after publication still fail the entire distributed job.
  async hasJournalCapacity(): Promise<boolean> {
    const opening = this.authority();
    try {
      await opening;
      return true;
    } catch (error) {
      const cause = error instanceof DurableDelegationError && error.code === 'journal-write-failed'
        ? error.cause : error;
      if (!(cause instanceof DOMException && cause.name === 'QuotaExceededError')) throw error;
      if (this.delegationAuthority === opening) this.delegationAuthority = undefined;
      return false;
    }
  }

  private createClient(): VerifierClient {
    return new VerifierClient(
      this.workerFactory,
      this.requestStallTimeoutMs,
      this.finishStallTimeoutMs,
      () => this.authority(),
      this.coordinatorId,
      String(this.nextClientId++),
      this.jobId,
      this.transportProfile,
      client => this.firstWork?.(client),
      (client, wire) => {
        if (this.active && this.leasedClients.has(client)) this.coverage?.add(client, wire);
      },
      (error) => { if (this.active) this.fail(error); }
    );
  }

  private wakeNextWaiter() {
    while (this.waiters.length > 0) {
      const waiter = this.waiters.shift()!;
      if (this.active && waiter.generation === this.generation) {
        waiter.resolve();
        return;
      }
      waiter.reject(new Error('distributed verifier pool cancelled'));
    }
  }
}

function emptyVerifierProgress(): ClearraDistributedVerifierProgress {
  return {
    geometryNodes: 0,
    candidateCount: 0,
    buildNodes: 0,
    coverageChecks: 0,
    availability: {
      geometryNodes: false, candidateCount: false, buildNodes: false, coverageChecks: false
    },
    exactness: {
      geometryNodes: false, candidateCount: false, buildNodes: false, coverageChecks: false
    }
  };
}

function emptyPoolProgress(): ClearraVerifierPoolProgress {
  return {
    geometryNodes: 0,
    candidatesVerified: 0,
    buildNodes: 0,
    coverageChecks: 0,
    availability: {
      geometryNodes: false,
      candidatesVerified: false,
      buildNodes: false,
      coverageChecks: false
    },
    exactness: {
      geometryNodes: false,
      candidatesVerified: false,
      buildNodes: false,
      coverageChecks: false
    },
    readyWorkers: 0,
    activeWorkers: 0,
    workerCount: 0,
    oldestBatchMs: 0
  };
}

function addProgressCounts(
  left: number,
  right: number
): { value: number; exact: boolean } {
  if (!Number.isSafeInteger(left) || left < 0) {
    return { value: Number.MAX_SAFE_INTEGER, exact: false };
  }
  if (!Number.isSafeInteger(right) || right < 0 || left > Number.MAX_SAFE_INTEGER - right) {
    return { value: Number.MAX_SAFE_INTEGER, exact: false };
  }
  return { value: left + right, exact: true };
}

function aggregateProgressCounts(
  values: Array<{ value: number; available: boolean; exact: boolean }>
): { value: number; available: boolean; exact: boolean } {
  if (values.length === 0) return { value: 0, available: false, exact: false };
  let value = 0;
  let arithmeticExact = true;
  for (const current of values) {
    const sum = addProgressCounts(value, current.value);
    value = sum.value;
    arithmeticExact &&= sum.exact;
  }
  const available = values.every((current) => current.available);
  return {
    value,
    available,
    exact:
      available &&
      arithmeticExact &&
      values.every((current) => current.exact)
  };
}

function createVerifierWorker(): Worker {
  return new Worker(new URL('./clearraVerifierWorker.ts', import.meta.url), {
    type: 'module'
  });
}

function asError(error: unknown): Error {
  return error instanceof Error ? error : new Error(String(error));
}

function byteLength(value: string | ArrayBuffer): number {
  return typeof value === 'string' ? new TextEncoder().encode(value).byteLength : value.byteLength;
}

function uniqueDelegationUuid(): string {
  const randomId = globalThis.crypto?.randomUUID?.();
  if (randomId) return randomId;
  // Contract harnesses without Web Crypto get a canonical process-local UUID.
  const ordinal = nextFallbackDelegationId++;
  return `00000000-0000-4000-8000-${ordinal.toString(16).padStart(12, '0')}`;
}

let nextFallbackDelegationId = 1;

function positiveTimeout(value: number | undefined, fallback: number): number {
  if (value === undefined || !Number.isFinite(value) || value < 0) return fallback;
  return Math.floor(value);
}

function watchdogScanInterval(
  requestStallTimeoutMs: number,
  finishStallTimeoutMs: number
): number {
  const shortestTimeoutMs = Math.min(
    requestStallTimeoutMs > 0 ? requestStallTimeoutMs : Number.POSITIVE_INFINITY,
    finishStallTimeoutMs > 0 ? finishStallTimeoutMs : Number.POSITIVE_INFINITY
  );
  return Math.min(
    VERIFIER_WATCHDOG_MAX_SCAN_INTERVAL_MS,
    Math.max(1, Math.floor(shortestTimeoutMs / 4))
  );
}

function withTimeout<T>(operation: Promise<T>, timeoutMs: number, label: string): Promise<T> {
  if (timeoutMs === 0) return operation;
  let timeout: ReturnType<typeof setTimeout> | undefined;
  return Promise.race([
    operation,
    new Promise<never>((_, reject) => {
      timeout = setTimeout(
        () => reject(new Error(`${label} timed out after ${timeoutMs} ms`)),
        timeoutMs
      );
    })
  ]).finally(() => {
    if (timeout !== undefined) clearTimeout(timeout);
  });
}

function commitPartial(
  consumePartial: PartialConsumer,
  partial: ArrayBuffer
) {
  try {
    const result = consumePartial(partial);
    if (isPromise(result)) return result.catch((error) => { throw new VerifierCommitError(error); });
  } catch (error) {
    throw new VerifierCommitError(error);
  }
}

type PendingPartial = { bytes: ArrayBuffer; hash: Promise<string> };

function describePartial(bytes: ArrayBuffer): PendingPartial {
  const hash = sha256Hex(bytes);
  // A cancelled request may be dropped without ever reaching the sealer.
  // The original promise still rejects if sealing is attempted.
  void hash.catch(() => undefined);
  return { bytes, hash };
}

async function sealVerifierResponse(
  operation: 'initialize' | 'consume' | 'finish',
  delegation: ActiveDelegation,
  streamedPartials: readonly PendingPartial[],
  response: VerifierResponse
): Promise<DelegatedVerifierResponse> {
  const hashing = delegation.profile.start('result_hash', operation);
  const chunks = [...streamedPartials];
  if ((response.type === 'consumed' || response.type === 'finished') && response.partial?.byteLength) {
    chunks.push(describePartial(response.partial));
  }
  const partials = chunks.map(({ bytes }) => bytes);
  const partialDescriptors = await Promise.all(
    chunks.map(async ({ bytes, hash }) => ({ byte_length: bytes.byteLength, sha256: await hash }))
  );
  const [resultSha256, workerReplySha256] = await Promise.all([
    sha256Hex(JSON.stringify({
      schema: 'clearra.verifier-merger-ready-result.v1',
      operation,
      partials: partialDescriptors
    })),
    sha256Hex(JSON.stringify({
      schema: 'clearra.verifier-worker-reply.v1',
      operation,
      reply: canonicalVerifierReply(response),
      partials: partialDescriptors
    }))
  ]);
  hashing();
  await delegation.profile.measure('result_sealed', operation, () => delegation.authority.resultSealed(
    delegation.token,
    resultSha256,
    workerReplySha256
  ));
  return Object.freeze({
    response,
    delegation,
    partials: Object.freeze(partials),
    resultSha256,
    workerReplySha256
  });
}

function canonicalVerifierReply(response: VerifierResponse): unknown {
  if (response.type === 'ready') return { type: 'ready' };
  if (response.type === 'consumed') {
    return {
      type: 'consumed',
      request_id: response.requestId,
      candidate_count: response.candidateCount,
      candidate_count_available: response.candidateCountAvailable,
      candidate_count_exact: response.candidateCountExact,
      progress: response.progress
    };
  }
  if (response.type === 'finished') {
    return { type: 'finished', request_id: response.requestId };
  }
  throw new Error(`response ${response.type} cannot be sealed as a final verifier result`);
}

async function applySealedVerifierResult(
  sealed: DelegatedVerifierResponse,
  consumePartial: PartialConsumer,
  requireCurrentOwner: () => void
): Promise<void> {
  const { authority, token } = sealed.delegation;
  const decision = authority.resultApplicationDecision(token, sealed.resultSha256);
  if (decision === 'already-applied') return;
  const applying = sealed.delegation.profile.start('result_apply', sealed.delegation.operation);
  let quantumStarted = performance.now();
  for (let index = 0; index < sealed.partials.length; index += 1) {
    requireCurrentOwner();
    const committed = commitPartial(consumePartial, sealed.partials[index]);
    if (isPromise(committed)) await committed;
    if (index + 1 < sealed.partials.length && performance.now() - quantumStarted >= MERGE_HOST_QUANTUM_MS) {
      // Durable result application remains exactly once. Only host message
      // handling may interleave between bounded wire chunks, and the same
      // generation must still own the next chunk and terminal journal ACK.
      await yieldMergerToHost();
      quantumStarted = performance.now();
    }
  }
  requireCurrentOwner();
  applying();
  // These two profiling intervals intentionally overlap: the two durable
  // events now share one terminal commit, never two independent ACKs.
  await sealed.delegation.profile.measure('completed', sealed.delegation.operation, () =>
    sealed.delegation.profile.measure('result_applied', sealed.delegation.operation, () =>
      authority.resultAppliedAndCompleted(token)));
}

async function rejectSealedVerifierResult(
  sealed: DelegatedVerifierResponse,
  error: unknown
): Promise<never> {
  const { authority, token } = sealed.delegation;
  try {
    await authority.failedClosed(token, `immutable result application failed: ${asError(error).message}`);
  } catch {
    // Preserve the original merger or journal failure; recovery owns any
    // cleanup the journal itself could not persist.
  }
  throw error;
}

function isPromise<T>(value: T | Promise<T>): value is Promise<T> {
  return value !== null && typeof value === 'object' &&
    typeof (value as Promise<T>).then === 'function';
}
