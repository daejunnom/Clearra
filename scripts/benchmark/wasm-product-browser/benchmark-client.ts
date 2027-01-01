import {
  sharedBrowserHostCapabilitySnapshot,
  resolveWorkerAuthority,
  automaticWorkerAuthority
} from '@clearra/ui/wasm-host';
import { productIdentity } from './product-evidence.mjs';

const params = new URLSearchParams(location.search);
const commandText = params.get('command');
const status = document.querySelector<HTMLPreElement>('#status');
const prewarmWorkerCount = parseOptionalPositiveInteger(params.get('prewarmWorkers'));
if (params.get('prewarmGpu') === 'true') throw new Error('GPU warmup has been retired');
const runtimePrewarmWorkerCount = parseOptionalPositiveInteger(
  params.get('runtimePrewarmWorkers')
);

if (
  (!commandText && prewarmWorkerCount === null) ||
  (runtimePrewarmWorkerCount !== null && !commandText) ||
  !status
) {
  throw new Error('benchmark command or prewarm worker count is required');
}

const sampleKind = params.get('sampleKind');
const hostCapabilitySnapshot = sharedBrowserHostCapabilitySnapshot();
const explicit = commandText?.match(/(?:^|\s)--(?:workers|cpu-threads)(?:=|\s+)(\d+)(?=\s|$)/u);
const cap = commandText?.match(/(?:^|\s)--auto-workers(?:=|\s+)(\d+)(?=\s|$)/u);
const automatic = automaticWorkerAuthority(
  hostCapabilitySnapshot, /(?:^|\s)--use-all-cpu-threads(?:\s|$)/u.test(commandText ?? '')
);
const workerAuthority = explicit
  ? resolveWorkerAuthority(hostCapabilitySnapshot, Number(explicit[1]))
  : cap
    ? resolveWorkerAuthority(hostCapabilitySnapshot, Math.min(Number(cap[1]), automatic.workersEffective))
    : automatic;
const runMessage = {
  type: 'run_command_text', commandText, hostCapabilitySnapshot, workerAuthority,
  prewarmWorkerCount: workerAuthority.workersEffective
};
let peakActive = 0;
let peakPool = 0;
let fallback = false;
const started = performance.now();
const worker =
  prewarmWorkerCount === null
    ? new Worker(
        new URL('../../../apps/clearra-web/src/workers/clearraWorker.ts', import.meta.url),
        { type: 'module' }
      )
    : new Worker(new URL('./prewarm-benchmark-worker.ts', import.meta.url), {
        type: 'module'
      });
let completed = false;
let terminalBrowserMemoryBytes: number | null = null;
let lastProgressPost = 0;
let runtimePrewarmStarted = started;
let runtimePrewarmElapsedMs: number | null = null;
let runStarted = started;

worker.onmessage = (message: MessageEvent<Record<string, unknown>>) => {
  if (completed) return;
  const event = message.data;
  if (prewarmWorkerCount !== null) {
    if (!['completed', 'failed'].includes(String(event.type))) return;
    void complete({
      surface: 'browser-wasm-prewarm',
      elapsed_ms: performance.now() - started,
      capabilities: browserCapabilities(),
      result: event
    });
    return;
  }
  if (event.type === 'runtime_prewarm' && runtimePrewarmWorkerCount !== null) {
    if (event.phase === 'started') {
      runtimePrewarmStarted = performance.now();
    } else if (event.phase === 'finished') {
      runtimePrewarmElapsedMs = performance.now() - runtimePrewarmStarted;
      runStarted = performance.now();
      worker.postMessage(runMessage);
    }
    return;
  }
  if (event.event === 'progress') {
    const progress = event.progress as {
      telemetry?: { active_workers?: number; worker_count?: number };
      backend_status?: { fallback_used?: boolean };
    } | undefined;
    peakActive = Math.max(peakActive, progress?.telemetry?.active_workers ?? 0);
    peakPool = Math.max(peakPool, progress?.telemetry?.worker_count ?? 0);
    fallback ||= progress?.backend_status?.fallback_used === true;
    status.textContent = JSON.stringify(
      {
        state: 'running',
        elapsed_ms: performance.now() - started,
        progress: event.progress ?? null
      },
      null,
      2
    );
    void postProgress(event);
    return;
  }
  if (!['final_response', 'failed', 'cancelled'].includes(String(event.event))) return;
  const ended = performance.now();
  if (sampleKind) {
    void finishSample(event, ended);
    return;
  }
  const elapsedMs = ended - started;
  void complete({
    surface: 'browser-wasm-product-worker',
    elapsed_ms: elapsedMs,
    run_elapsed_ms: ended - runStarted,
    runtime_prewarm_elapsed_ms: runtimePrewarmElapsedMs,
    capabilities: browserCapabilities(),
    command: commandText,
    worker_authority: workerAuthority, peak_active: peakActive, peak_pool: peakPool, fallback,
    event: compactTerminalEvent(event)
  });
};

worker.onerror = (event) => {
  const elapsedMs = performance.now() - started;
  const error = event.error instanceof Error ? event.error : null;
  void complete({
    surface: 'browser-wasm-product-worker',
    elapsed_ms: elapsedMs,
    run_elapsed_ms: performance.now() - runStarted,
    runtime_prewarm_elapsed_ms: runtimePrewarmElapsedMs,
    capabilities: browserCapabilities(),
    command: commandText,
    worker_error: event.message || error?.message || 'worker failed without a browser diagnostic',
    worker_error_name: error?.name ?? null,
    worker_error_filename: event.filename || null,
    worker_error_line: event.lineno || null,
    worker_error_column: event.colno || null
  });
};

if (prewarmWorkerCount === null) {
  if (runtimePrewarmWorkerCount === null) {
    runStarted = performance.now();
    worker.postMessage(runMessage);
  } else {
    worker.postMessage({
      type: 'prewarm_runtime',
      workerCount: runtimePrewarmWorkerCount,
      hostCapabilitySnapshot,
      workerAuthority: resolveWorkerAuthority(hostCapabilitySnapshot, runtimePrewarmWorkerCount)
    });
  }
} else {
  worker.postMessage({ workerCount: prewarmWorkerCount });
}

async function finishSample(event: Record<string, unknown>, ended: number) {
  completed = true;
  const report = event.search_report as { workers_used?: number } | undefined;
  const result = {
    surface: 'browser-wasm-product-worker', command: commandText, capabilities: browserCapabilities(),
    elapsed_ms: ended - started, run_elapsed_ms: ended - runStarted,
    worker_authority: workerAuthority, peak_active: peakActive, peak_pool: peakPool,
    reported_workers: report?.workers_used ?? null, fallback
  };
  let identity: string;
  try {
    identity = await productIdentity(sampleKind, event, true);
  } catch (error) {
    await complete({ ...result, error: String(error) });
    return;
  }
  await complete({ ...result, identity });
}

async function complete(result: Record<string, unknown>) {
  if (completed) return;
  completed = true;
  status!.textContent = JSON.stringify(result, null, 2);
  terminalBrowserMemoryBytes = await Promise.race([
    measureBrowserMemory(),
    new Promise<null>((resolve) => setTimeout(() => resolve(null), 2_000))
  ]);
  result.browser_memory_terminal_bytes = terminalBrowserMemoryBytes;
  result.browser_memory_sample_count = terminalBrowserMemoryBytes === null ? 0 : 1;
  worker.terminate();
  status!.textContent = JSON.stringify(result, null, 2);
  const response = await fetch('/__result', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify(result)
  });
  if (!response.ok) throw new Error(`benchmark collector rejected result: ${response.status}`);
  document.title = 'Clearra WASM benchmark complete';
}

async function measureBrowserMemory(): Promise<number | null> {
  const measure = (
    performance as Performance & {
      measureUserAgentSpecificMemory?: () => Promise<{ bytes: number }>;
    }
  ).measureUserAgentSpecificMemory;
  if (!measure) return null;
  try {
    const sample = await measure.call(performance);
    return Number.isFinite(sample.bytes) ? sample.bytes : null;
  } catch {
    // Memory telemetry is optional and must never affect solver execution.
    return null;
  }
}

async function postProgress(event: Record<string, unknown>) {
  const now = performance.now();
  if (now - lastProgressPost < 5_000) return;
  lastProgressPost = now;
  try {
    await fetch('/__progress', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        elapsed_ms: now - started,
        event
      })
    });
  } catch {
    // Progress collection is benchmark-only best effort.
  }
}

function compactTerminalEvent(event: Record<string, unknown>) {
  const searchReport = event.search_report as Record<string, unknown> | undefined;
  if (!searchReport) return event;
  const {
    normalized_solution_keys: _normalizedSolutionKeys,
    packing_candidate_keys: _packingCandidateKeys,
    ...compactSearchReport
  } = searchReport;
  const setupReport = compactSearchReport.setup_report as
    | Record<string, unknown>
    | null
    | undefined;
  if (setupReport) {
    const conditions = Array.isArray(setupReport.hold_conditions)
      ? setupReport.hold_conditions.map((value) => {
          const condition = value as Record<string, unknown>;
          const candidates = Array.isArray(condition.candidates)
            ? condition.candidates as Array<Record<string, unknown>>
            : [];
          const { candidates: _candidates, ...summary } = condition;
          return {
            ...summary,
            first_candidate: candidates[0]
              ? {
                  setup_id: candidates[0].setup_id,
                  board_mask: candidates[0].board_mask,
                  min_locks: candidates[0].min_locks,
                  max_locks: candidates[0].max_locks,
                  build_covered_patterns: candidates[0].build_covered_patterns,
                  joint_covered_patterns: candidates[0].joint_covered_patterns,
                  build_probability: candidates[0].build_probability,
                  joint_probability: candidates[0].joint_probability,
                  conditional_pc_probability: candidates[0].conditional_pc_probability,
                  solution_path_count: candidates[0].solution_path_count,
                  solution_paths_complete: candidates[0].solution_paths_complete
                }
              : null
          };
        })
      : [];
    compactSearchReport.setup_report = {
      ...setupReport,
      hold_conditions: conditions
    };
  }
  return { ...event, search_report: compactSearchReport };
}

function browserCapabilities() {
  return {
    hardware_concurrency: navigator.hardwareConcurrency,
    cross_origin_isolated: crossOriginIsolated,
    user_agent: navigator.userAgent
  };
}

function parseOptionalPositiveInteger(value: string | null): number | null {
  if (value === null) return null;
  const parsed = Number.parseInt(value, 10);
  if (!Number.isSafeInteger(parsed) || parsed <= 0) {
    throw new Error('prewarmWorkers must be a positive integer');
  }
  return parsed;
}
