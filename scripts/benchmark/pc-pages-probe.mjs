// Served as a classic script before the Svelte bundle by run-pc-gui-chromium.
// No worker response is intercepted, fabricated or written back to the app.
(() => {
  const params = new URLSearchParams(location.search);
  const mode = params.get('mode');
  if (!['worker', 'gui'].includes(mode)) return;
  const queue = params.get('queue') ?? 'IIOOO';
  const rule = params.get('rule') ?? 'srs-plus';
  const height = Number(params.get('height') ?? (queue === 'IIOOO' ? 2 : 4));
  const workers = Number(params.get('workers') ?? 1);
  const all = params.get('all') === '1';
  const control = queue === probe.control.queue;
  const bagCase = Object.hasOwn(probe.bagCases, queue) && Object.hasOwn(probe.bagCases[queue], rule)
    ? probe.bagCases[queue][rule] : null;
  const download = params.get('download') === '1';
  const run = { source: probe.identity.source_commit, mode, queue, rule, height,
    logical: navigator.hardwareConcurrency, browser: navigator.userAgent, phases: [], progressCount: 0,
    pages: [], backgrounded: document.hidden };
  const NativeWorker = window.Worker;
  const $ = selector => document.querySelector(selector);
  const entries = () => document.querySelectorAll('.solution-gallery > li[data-solution-key]');
  const frame = () => new Promise(ok => requestAnimationFrame(ok));
  let started;
  let done = false;
  let worker;
  let display;
  let timer;
  let previewObserver;
  const cleanup = new AbortController();
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) run.backgrounded = true;
  }, { signal: cleanup.signal });
  const pageKeys = [];
  const elapsed = () => performance.now() - started;
  function finish(error) {
    if (done) return;
    done = true;
    clearTimeout(timer);
    cleanup.abort();
    previewObserver?.disconnect();
    window.Worker = NativeWorker;
    if (worker) worker.terminate();
    if (error) run.error = String(error).slice(0, 2048);
    run.success = !error;
    document.title = 'PC ' + (error ? 'failed' : 'complete');
    display.textContent = JSON.stringify(run, null, 2);
    fetch('/__result', { method: 'POST', body: JSON.stringify(run) })
      .then(res => { if (!res.ok) throw new Error('HTTP ' + res.status); })
      .catch(reason => { display.textContent += '\nLocal report submission failed: ' + reason; });
  }
  const check = (condition, reason) => { if (!condition) throw new Error(reason); };
  async function until(test, reason) {
    const deadline = performance.now() + 30000;
    while (!test()) {
      check(!done, 'Benchmark stopped');
      check(performance.now() < deadline, reason);
      await frame();
    }
  }
  function watchDownload() {
    if (done) return;
    const button = $('.solver-result .download-action button:not([disabled])');
    check(button, 'CTK3 download unavailable');
    display.textContent = 'Click the CTK3 download button within 2 minutes to request the file.';
    clearTimeout(timer);
    timer = setTimeout(() => finish('No manual download request'), 120000);
    document.addEventListener('click', event => {
      if (event.isTrusted && button.contains(event.target) && run.downloadClickMs == null) {
        run.downloadClickMs = elapsed();
        display.textContent = 'Preparing CTK3…';
        clearTimeout(timer);
        timer = setTimeout(() => finish('CTK3 download link was not requested'), 30000);
      } else if (run.downloadClickMs != null && event.target instanceof HTMLAnchorElement &&
        event.target.download === 'clearra-solutions.ctk3' && event.target.protocol === 'blob:') {
        run.downloadRequestMs = elapsed();
        run.ctkPreparationMs = run.downloadRequestMs - run.downloadClickMs;
        // Leave the product's anchor action intact. The OS save result is not observable.
        setTimeout(() => finish(event.defaultPrevented ? 'Download request cancelled' : null), 0);
      }
    }, { capture: true, signal: cleanup.signal });
  }
  function watchFirstPage(first) {
    // Board previews are CSS grids, not <img> elements. Observe the DOM commit,
    // without forcing layout, scrolling the page or requesting an image decode.
    function sample() {
      const boards = document.querySelectorAll('.solution-gallery > li .solution-board[role="img"]');
      if (boards.length !== first || boards[first - 1].childElementCount !== height * 10) return;
      run.firstPageDomMs = elapsed();
      if (first === 100) {
        run.preview100DomMs = run.firstPageDomMs;
        run.terminalToPreview100Ms = run.preview100DomMs - run.terminalMs;
      }
      previewObserver.disconnect();
    }
    previewObserver = new MutationObserver(sample);
    previewObserver.observe(document.body, { subtree: true, childList: true });
    sample();
  }
  async function terminal(data) {
    run.terminalMs = elapsed();
    run.dispatchToTerminalMs = run.terminalMs - run.dispatchMs;
    run.event = data.event;
    run.status = data.response?.status;
    run.identity = data.response?.runtime_identity;
    run.rootWasmBytes = data.runtime_memory_bytes;
    const r = data.search_report;
    check(data.event === 'final_response' && r && run.status === 'success',
      JSON.stringify(data.response?.diagnostics ?? data.diagnostics ?? data.error ?? data.event));
    check(Object.keys(probe.identity).every(key => run.identity?.[key] === probe.identity[key]),
      'Unexpected runtime identity');
    const argv = run.command.split(/\s+/u);
    const option = name => argv.includes(name) ? argv[argv.indexOf(name) + 1] : undefined;
    check(option('--rule') === rule && Number(option('--lines')) === height &&
      option(queue.includes('P') ? '--patterns' : '--queue') === queue &&
      option('--count') === 'unique' && option('--queue-knowledge') === 'oracle' &&
      !argv.includes('--no-hold') &&
      !argv.includes('--solution-probabilities'), 'Unexpected command from the workspace');
    run.report = Object.fromEntries(['count_complete', 'probability_complete', 'resource_truncated',
      'workers_used', 'unique_solution_count', 'covered_pattern_count', 'normalized_solution_set_hash',
      'solution_set_materialized', 'solution_keys_materialized_count', 'solution_page_available',
      'backend_selected', 'cpu_parallel_execution', 'total_possible_pattern_count',
      'geometry_candidate_family_count', 'packing_candidate_count', 'materialized_pattern_count',
      'coverage_probability', 'coverage_calculated', 'solution_keys_complete'].map(key => [key, r[key]]));
    check(r.count_complete && r.solution_count_calculated && !r.resource_truncated &&
      !data.resource_report?.truncated && r.unique_solution_count > 0, 'Incomplete or empty response');
    if (bagCase) {
      const { count, hash, patterns } = bagCase;
      check(r.unique_solution_count === count && r.normalized_solution_set_hash === hash,
        queue + ' oracle mismatch');
      if (patterns !== undefined) {
        check(Number(r.total_possible_pattern_count) === patterns &&
          r.covered_pattern_count === patterns && r.probability_complete, queue + ' coverage mismatch');
      }
    } else if (control) {
      check(r.unique_solution_count === probe.control.counts[rule] &&
        Number(r.total_possible_pattern_count) === probe.control.patterns &&
        r.covered_pattern_count === probe.control.covered && r.probability_complete,
        '4L control count or coverage mismatch');
    }
    if (mode === 'worker') return finish();
    const keys = r.normalized_solution_keys;
    check(Array.isArray(keys) && keys.length === r.solution_keys_materialized_count, 'Invalid initial keys');
    const first = Math.min(100, r.unique_solution_count);
    const second = Math.min(200, r.unique_solution_count);
    watchFirstPage(first);
    pageKeys.push(...keys.slice(0, second));
    const verifyPage = expected => {
      const visible = [...entries()].map(node => node.dataset.solutionKey);
      check(visible.length === expected && new Set(visible).size === expected &&
        visible.every((key, i) => key && key === pageKeys[i]), 'Page key mismatch');
    };
    await until(() => run.firstPageDomMs != null && $('.header-status > span:not(.running)') &&
      entries().length === first, 'First page or board previews were not rendered');
    // The following frame boundary is a paint opportunity, not a GPU fence.
    await frame();
    await frame();
    run.firstPageMs = elapsed();
    run.terminalToPageMs = run.firstPageMs - run.terminalMs;
    run.visibleKeys = entries().length;
    run.header = $('.header-status > span')?.textContent.trim();
    verifyPage(first);
    if (first < second) {
      await until(() => $('.load-more-row button:not([disabled])'), 'Next page unavailable');
      const nextStart = performance.now();
      $('.load-more-row button').click();
      await until(() => entries().length === second, 'Next page was not rendered');
      await frame();
      await frame();
      run.nextPageMs = performance.now() - nextStart;
      run.afterNextKeys = entries().length;
      verifyPage(second);
    }
    if (download) watchDownload();
    else finish();
  }
  function observe({ data }) {
    if (done || run.dispatchMs == null) return;
    if (data?.type === 'solution_page_failed') return finish(data.message || 'Solution page load failed');
    if (data?.type === 'solution_page') {
      if (!Array.isArray(data.keys) || data.keys.length === 0 || !Number.isSafeInteger(data.offset) ||
          data.offset < 0 || data.total !== run.report?.unique_solution_count) {
        return finish('Invalid solution page');
      }
      const page = run.pages.find(p => p.id === data.request_id);
      if (page) {
        page.receivedMs = elapsed();
        page.roundTripMs = page.receivedMs - page.dispatchMs;
        page.keys = data.keys.length;
      }
      run.pageResponses = (run.pageResponses ?? 0) + 1;
      run.pageKeysReceived = (run.pageKeysReceived ?? 0) + data.keys.length;
      for (let i = 0; i < data.keys.length && data.offset + i < 200; i++) pageKeys[data.offset + i] = data.keys[i];
    }
    if (run.terminalMs != null) return;
    if (data?.event === 'progress') {
      const t = elapsed();
      const telemetry = data.progress?.telemetry;
      const phase = String(telemetry?.phase ?? data.progress?.label ?? 'unspecified').slice(0, 96);
      if (telemetry) run.lastTelemetry = telemetry;
      if (run.phases.at(-1)?.phase !== phase && run.phases.length < 128) {
        run.phases.push({ phase, ms: t });
        display.textContent = 'Clearra PC · ' + phase;
      }
      run.lastProgressMs = t;
      run.progressCount++;
    }
    if (['failed', 'cancelled', 'terminated', 'final_response'].includes(data?.event)) {
      terminal(data).catch(finish);
    }
  }
  // Listen to the real search worker and its page replies. No changes to
  // the worker are needed, so isolated serialization/transport time is unknown.
  window.Worker = class extends NativeWorker {
    postMessage(...args) {
      if (args[0]?.type === 'run_command_text' && started != null && run.dispatchMs == null) {
        run.command = args[0].commandText;
        run.workerAuthority = args[0].workerAuthority;
        const options = { capture: true, signal: cleanup.signal };
        this.addEventListener('message', observe, options);
        this.addEventListener('error', event => finish(event.message || 'Worker error'), options);
        this.addEventListener('messageerror', () => finish('Worker message decode failed'), options);
        run.dispatchMs = elapsed();
        super.postMessage(...args);
        run.dispatchReturnMs = elapsed();
        return;
      } else if (args[0]?.type === 'load_solution_page' && !done && run.dispatchMs != null &&
        run.pages.length < 4) {
        const { requestId: id, offset, limit } = args[0];
        run.pages.push({ id, offset, limit, dispatchMs: elapsed() });
      }
      return super.postMessage(...args);
    }
  };
  async function setControl(node, value) {
    check(node, 'Missing GUI control');
    if (typeof value === 'boolean') {
      if (node.checked !== value) node.click();
      check(node.checked === value, 'Checkbox is unavailable');
    } else {
      node.value = String(value);
      check(node.value === String(value), 'Unknown control value ' + value);
      node.dispatchEvent(new Event(node.tagName === 'SELECT' ? 'change' : 'input', { bubbles: true }));
    }
    // Each Svelte change handler projects a new request from the current draft.
    // Let the parent propagate it before editing the next control.
    await frame();
  }
  async function start() {
    display = document.createElement('pre');
    display.id = 'pc-pages-timing';
    display.textContent = 'Clearra PC · preparing';
    display.style.cssText = 'position:fixed;inset:auto 0 0 auto;z-index:9999;max-height:45vh;overflow:auto;' +
      'background:white;color:#132723;font:14px monospace;white-space:pre-wrap;max-width:65vw';
    document.body.prepend(display);
    check(Object.hasOwn(probe.oracles, rule) &&
      ((queue === 'IIOOO' && height === 2) || (bagCase && height === 4) ||
        (control && height === 4 && Object.hasOwn(probe.control.counts, rule))), 'Invalid input');
    check(!download || (control && mode === 'gui'), 'Manual download timing requires the 4L GUI control');
    if (mode === 'worker') {
      const host = await import('/__pc_host.js');
      const hostCapabilitySnapshot = host.sharedBrowserHostCapabilitySnapshot();
      const workerAuthority = host.resolveWorkerAuthority(hostCapabilitySnapshot, workers);
      check(Number.isSafeInteger(workers) && workers > 0 && workerAuthority.workersEffective === workers,
        'Worker count outside browser capacity');
      const useAll = all || workers > hostCapabilitySnapshot.automaticWorkerCap;
      const command = ['clearra pc --lines', height, queue.includes('P') ? '--patterns' : '--queue', queue,
        '--count unique --rule', rule, '--queue-knowledge oracle',
        '--backend cpu --no-backend-fallback --workers', workers,
        ...(useAll ? ['--use-all-cpu-threads'] : [])].join(' ');
      started = performance.now();
      worker = new Worker(probe.worker, { type: 'module' });
      worker.postMessage({ type: 'run_command_text', commandText: command, prewarmWorkerCount: workers,
        hostCapabilitySnapshot, workerAuthority });
      return;
    }
    check(rule !== 'no-kick', 'The GUI has no no-kick rule. Use mode=worker');
    check(!params.has('workers'), 'The GUI chooses its own worker count. Use all=1 or mode=worker');
    await until(() => $('.workspace-queue-input') && $('.run-actions .run'), 'Workspace unavailable');
    await frame();
    await setControl($('.dimension-field input'), height);
    await setControl($('.workspace-queue-input'), queue);
    await setControl($('[data-pc-control="result-mode"]'), 'off');
    await setControl($('select:has(option[value="jstris-180"])'), rule);
    await setControl($('.supply-input').closest('section').querySelector('input[type=checkbox]'), true);
    await setControl($('[data-pc-control="queue-visibility"]'), 'oracle');
    await setControl($('[data-pc-control="solution-probabilities"]'), false);
    await setControl($('[data-pc-control="all-logical-processors"]'), all);
    const button = $('.run-actions .run');
    await frame();
    await until(() => !button.disabled && !$('.workspace-validation li'), 'Input rejected by the GUI');
    started = performance.now();
    button.click();
    await until(() => run.dispatchMs != null, 'The GUI did not start a search');
  }
  addEventListener('DOMContentLoaded', () => {
    timer = setTimeout(() => finish('Benchmark timed out'), 1800000);
    start().catch(finish);
  }, { once: true });
})();
