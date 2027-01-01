import { abbaSchedule } from './v081-accelerator-abba-core.mjs';

export function inWindow(ms) {
  return Number.isFinite(ms) && ms >= 10_000 && ms <= 60_000;
}

function median(sorted) {
  const i = Math.floor(sorted.length / 2);
  return (sorted[i] + sorted[sorted.length - 1 - i]) / 2;
}

export function describe(times) {
  if (!times.length || times.some(ms => !Number.isFinite(ms) || ms <= 0)) {
    throw new Error('positive finite durations required');
  }
  const sorted = [...times].sort((a, b) => a - b);
  const mid = median(sorted);
  return {
    n: times.length, min_ms: sorted[0], median_ms: mid, max_ms: sorted.at(-1),
    mad_ms: median(sorted.map(ms => Math.abs(ms - mid)).sort((a, b) => a - b)),
    all_in_window: times.every(inWindow)
  };
}

export function qualifies(times) {
  return times.length >= 3 && describe(times).all_in_window;
}

// No transfer of timings between hosts, cases or calibration and A/B. The
// injected sampler owns one cold product invocation and rejects failed runs.
export async function benchmarkSeries(entries, sample, compare = false) {
  if (!entries.length) throw new Error('empty series');
  const probes = [];
  for (const entry of entries) {
    let fingerprint;
    const workerNotes = new Set();
    const collect = async (arm, phase) => {
      const result = await sample(entry, arm, phase);
      if (!result || !Number.isFinite(result.ms) || result.ms <= 0 ||
          typeof result.identity !== 'string' || !result.identity ||
          result.workers !== entry.workers) throw new Error('invalid product sample');
      const reported = result.reported_workers == null ? null : Number(result.reported_workers);
      if (reported !== entry.workers) workerNotes.add(arm + ':reported=' + (reported ?? 'unknown'));
      if (result.peak_active != null && Number(result.peak_active) < entry.workers) {
        workerNotes.add(arm + ':peak_active=' + result.peak_active);
      }
      fingerprint ??= result.identity;
      if (result.identity !== fingerprint) throw new Error('product output mismatch');
      return result.ms;
    };

    const probe = [];
    while (probe.length < 3) {
      const ms = await collect('baseline', 'probe');
      probe.push(ms);
      if (!inWindow(ms)) break;
    }
    probes.push({ level: entry.level, times_ms: probe, ...describe(probe) });
    if (!qualifies(probe)) {
      // A slow result gives no license to try a more expensive case.
      if (probe.at(-1) > 60_000) break;
      continue;
    }
    const selected = { entry, probes, identity: fingerprint };
    if (!compare) return { ...selected, status: 'calibrated', worker_notes: [...workerNotes] };

    const arms = { baseline: [], treatment: [] };
    for (const { arm } of abbaSchedule(2)) {
      arms[arm].push(await collect(arm, 'compare'));
    }
    const a = describe(arms.baseline), b = describe(arms.treatment);
    // Consecutive AB / BA pairs. Report all observations, including cases
    // where the change itself moved a run outside the calibration window.
    return {
      ...selected, status: a.all_in_window && b.all_in_window ? 'compared' : 'drift',
      worker_notes: [...workerNotes], baseline: a, treatment: b, times_ms: arms,
      median_delta_percent: 100 * (b.median_ms / a.median_ms - 1),
      paired_deltas_ms: arms.treatment.map((ms, i) => ms - arms.baseline[i])
    };
  }
  return { status: 'no-qualifying-case', probes };
}
