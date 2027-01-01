import type { ClearraWasmWorkerEvent } from '@clearra/ui/wasm';

import type { ClearraWasmModule } from './clearraWasmRuntime';

// Keep one synchronous WASM entry comfortably below the browser host turn.
// Canonical empty-board 4L minimals profiling measured a 2,048-step serial
// slice below 1 ms on native debug builds versus about 8 ms at 32,768 steps.
const SEARCH_WORK_BUDGET = 2_048;
const EVENT_DRAIN_INTERVAL = 8;
const HOST_YIELD_BUDGET_MS = 8;
const yieldToWorkerHost = createWorkerHostYield();

export class WasmJobRunner {
  private running = false;
  private active = false;
  private jobId: number | null = null;
  private cancellationRequested = false;

  constructor(private readonly wasm: ClearraWasmModule) {}

  async run(
    commandText: string,
    onEvent: (event: ClearraWasmWorkerEvent) => void
  ): Promise<ClearraWasmWorkerEvent> {
    if (this.running) throw new Error('WASM runner is still releasing its previous job');
    let profilingActive = false;
    let terminal: ClearraWasmWorkerEvent | null = null;
    let advancesSinceDrain = 0;
    let searchProfile: unknown = null;
    this.running = true;
    try {
      if (this.wasm.profile_start) {
        this.wasm.profile_start();
        profilingActive = true;
      }
      this.jobId = this.wasm.start_job(commandText);
      this.active = true;
      this.cancellationRequested = false;
      this.drain(onEvent, (event) => {
        terminal = event;
      });
      let lastHostYield = performance.now();
      while (this.active && terminal === null) {
        if (!this.active || this.jobId === null) break;
        let status: ReturnType<ClearraWasmModule['advance_job']> = 'pending';
        if (!this.cancellationRequested) {
          status = this.wasm.advance_job(this.jobId, SEARCH_WORK_BUDGET);
          advancesSinceDrain += 1;
        }
        const terminalStatus = status !== 'pending' && status !== 'progress';
        if (
          this.cancellationRequested ||
          status === 'progress' ||
          terminalStatus ||
          advancesSinceDrain >= EVENT_DRAIN_INTERVAL
        ) {
          if (terminalStatus && profilingActive && this.wasm.profile_finish) {
            searchProfile = this.wasm.profile_finish();
            profilingActive = false;
          }
          this.drain(onEvent, (event) => {
            terminal = event;
          }, searchProfile);
          advancesSinceDrain = 0;
        }
        const mustPublishProgress = status === 'progress';
        const mustYieldForCancellation = this.cancellationRequested;
        const hostTimeBudgetExpired =
          performance.now() - lastHostYield >= HOST_YIELD_BUDGET_MS;
        if (
          terminal === null &&
          (status === 'pending' || mustPublishProgress) &&
          (mustYieldForCancellation || mustPublishProgress || hostTimeBudgetExpired)
        ) {
          await yieldToWorkerHost();
          lastHostYield = performance.now();
        }
      }
      if (terminal === null) {
        throw new Error('WASM job stopped without a terminal event');
      }
      return terminal;
    } finally {
      if (profilingActive && this.wasm.profile_finish) {
        try {
          this.wasm.profile_finish();
        } catch {
          // The worker owner will terminate a failed runtime; cleanup must not mask the failure.
        }
      }
      if (terminal === null) this.releaseActiveJob();
      else {
        this.active = false;
        this.jobId = null;
      }
      this.running = false;
    }
  }

  cancel() {
    if (!this.active || this.jobId === null) return;
    this.cancellationRequested = true;
    try {
      this.wasm.cancel_job(this.jobId);
    } catch {
      this.active = false;
    }
  }

  dispose() {
    this.releaseActiveJob();
  }

  private drain(
    onEvent: (event: ClearraWasmWorkerEvent) => void,
    onTerminal: (event: ClearraWasmWorkerEvent) => void,
    searchProfile: unknown = null
  ) {
    if (this.jobId === null) return;
    const events: unknown = this.wasm.drain_job_events
      ? this.wasm.drain_job_events(this.jobId)
      : JSON.parse(this.wasm.drain_job_events_json(this.jobId));
    if (!Array.isArray(events)) {
      throw new Error('clearra-wasm returned a non-array event payload');
    }
    for (const event of events as ClearraWasmWorkerEvent[]) {
      const terminal =
        event.event === 'final_response' ||
        event.event === 'failed' ||
        event.event === 'cancelled' ||
        event.event === 'terminated';
      const emittedEvent = terminal ? withSearchProfile(event, searchProfile) : event;
      onEvent(emittedEvent);
      if (terminal) {
        onTerminal(emittedEvent);
      }
    }
  }

  private releaseActiveJob() {
    const jobId = this.jobId;
    this.active = false;
    this.cancellationRequested = true;
    this.jobId = null;
    if (jobId === null) return;
    try {
      this.wasm.cancel_job(jobId);
    } catch {
      // A terminal Rust job has already released its scope.
    }
    try {
      this.wasm.drain_job_events_json(jobId);
    } catch {
      // Worker termination remains the final ownership boundary after a trap.
    }
  }
}

function withSearchProfile(
  event: ClearraWasmWorkerEvent,
  searchProfile: unknown
): ClearraWasmWorkerEvent {
  if (
    searchProfile === null ||
    (event.event !== 'final_response' && event.event !== 'failed')
  ) {
    return event;
  }
  return { ...event, search_profile: searchProfile } as unknown as ClearraWasmWorkerEvent;
}

function createWorkerHostYield(): () => Promise<void> {
  const channel = new MessageChannel();
  const nodePort1 = channel.port1 as MessagePort & { ref?: () => void; unref?: () => void };
  const nodePort2 = channel.port2 as MessagePort & { unref?: () => void };
  const pending: Array<() => void> = [];
  channel.port1.onmessage = () => {
    const resolve = pending.shift();
    if (pending.length === 0) nodePort1.unref?.();
    resolve?.();
  };
  nodePort1.unref?.();
  nodePort2.unref?.();
  return () =>
    new Promise<void>((resolve) => {
      // Node contract runners have no browser host to keep the event loop
      // alive. Only an outstanding yield owns a ref; idle modules still exit.
      if (pending.length === 0) nodePort1.ref?.();
      pending.push(resolve);
      channel.port2.postMessage(undefined);
    });
}
