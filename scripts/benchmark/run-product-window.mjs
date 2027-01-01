// A single finite manager lease covers this runner and its sequential children.
// Prebuild both revisions. Nothing in a timed run builds or downloads assets.
import { execFile } from 'node:child_process';
import { realpathSync, statSync } from 'node:fs';
import { availableParallelism } from 'node:os';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs, promisify } from 'node:util';
import { productCases } from './product-cases.mjs';
import { benchmarkSeries } from './product-window.mjs';
import { productIdentity } from './wasm-product-browser/product-evidence.mjs';

const { values } = parseArgs({ options: {
  list: { type: 'boolean' }, surface: { type: 'string' }, case: { type: 'string' },
  level: { type: 'string' }, baseline: { type: 'string' }, treatment: { type: 'string' },
  browser: { type: 'string' }
} });
const execute = promisify(execFile);
const collector = fileURLToPath(new URL('../tools/run-wasm-browser-benchmark.mjs', import.meta.url));
const print = value => process.stdout.write(JSON.stringify(value) + '\n');

if (values.list) {
  print(productCases);
} else {
  try {
    await run();
  } catch (error) {
    // Do not log the child's potentially enormous stdout or interpret failures as timings.
    print({ status: 'aborted', reason: error.killed ? 'timeout-or-output-limit' :
      String(error.code ?? error.message).slice(0, 250) });
    process.exitCode = 1;
  }
}

async function run() {
  if (process.env.CLEARRA_RUNTIME_SUPERVISED !== '1' ||
      process.env.CLEARRA_RUNTIME_PROFILE !== 'benchmark-search') {
    throw new Error('runtime run --producer benchmark --profile benchmark-search required');
  }
  const web = values.surface === 'web';
  if ((!web && values.surface !== 'cli') || !Object.hasOwn(productCases, values.case) ||
      !values.baseline || web !== Boolean(values.browser)) {
    throw new Error('expected --surface cli|web --case ID --baseline PATH and --browser PATH for web');
  }
  const all = productCases[values.case];
  const entries = values.level === undefined ? all : all.filter(e => String(e.level) === values.level);
  if (!entries.length || entries[0].workers > availableParallelism()) {
    throw new Error('invalid level or too few available CPUs');
  }
  function productPath(path) {
    const root = realpathSync(path);
    const file = web ? resolve(root, 'index.html') : root;
    if (!statSync(file).isFile()) throw new Error('expected CLI executable or built benchmark root');
    return root;
  }
  const paths = {
    baseline: productPath(values.baseline),
    treatment: values.treatment ? productPath(values.treatment) : null
  };
  const browser = web ? realpathSync(values.browser) : null;
  print({ surface: values.surface, case: values.case, paths, browser, cpus: availableParallelism() });
  let host;
  const result = await benchmarkSeries(entries, async (entry, arm, phase) => {
    const info = { arm, phase, level: entry.level, command: entry.command };
    print({ ...info, status: 'started' });
    const measurement = web
      ? await browserSample(entry, paths[arm], browser)
      : await cliSample(entry, paths[arm]);
    print({ ...info, ...measurement });
    if (web) {
      const id = JSON.stringify(measurement.capabilities);
      host ??= id;
      if (id !== host) throw new Error('Chromium host changed');
    }
    return measurement;
  }, Boolean(paths.treatment));
  print(result);
  if (result.status === 'no-qualifying-case') process.exitCode = 2;
}

async function cliSample(entry, binary) {
  const args = ['--format', 'json', '--lang', 'en'];
  if (entry.kind === 'forward') args.push('--include-solution-data');
  args.push(...entry.command.split(' '));
  const start = performance.now();
  const { stdout } = await execute(binary, args, {
    encoding: 'buffer', timeout: 75_000, killSignal: 'SIGKILL',
    maxBuffer: 192 * 1024 * 1024, windowsHide: true
  });
  const ms = performance.now() - start;
  const output = JSON.parse(stdout.toString('utf8'));
  const identity = await productIdentity(entry.kind, output, false);
  const summary = output.summary;
  if ([summary.fallback_used, summary.backend_fallback_used].some(v => v === true || v === 'true')) {
    throw new Error('unexpected CLI fallback');
  }
  return { ms, identity, workers: entry.workers, reported_workers: summary.workers_used ?? null,
    peak_active: summary.parallel_active_workers ?? null, bytes: stdout.length };
}

async function browserSample(entry, root, browser) {
  const command = 'clearra ' + entry.command;
  const { stdout } = await execute(process.execPath, [collector, '--root', root, '--browser', browser,
    '--command', command, '--sample-kind', entry.kind, '--timeout', '80000'],
  { maxBuffer: 16 * 1024 * 1024, windowsHide: true });
  const result = JSON.parse(stdout);
  if (result.timed_out || result.error || result.worker_error || result.command !== command ||
      result.worker_authority?.workersRequested !== entry.workers || result.fallback ||
      !result.capabilities?.cross_origin_isolated) {
    throw new Error(result.error ?? result.worker_error ?? 'timeout, fallback or invalid Chromium host');
  }
  return { ms: result.run_elapsed_ms, identity: result.identity,
    capabilities: result.capabilities, workers: result.worker_authority.workersEffective,
    reported_workers: result.reported_workers, peak_active: result.peak_active, peak_pool: result.peak_pool };
}
