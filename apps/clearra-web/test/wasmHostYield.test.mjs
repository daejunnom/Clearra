import assert from 'node:assert/strict';
import test from 'node:test';
import { spawnSync } from 'node:child_process';

const moduleUrl = new URL('../src/workers/WasmJobRunner.ts', import.meta.url).href;

test('an outstanding host yield keeps Node alive but an idle runner does not', () => {
  // Isolated child: no unrelated test/network timer can mask an unref race.
  // A synthetic monotonic clock forces the yield without a timing threshold.
  const script = `
    import { WasmJobRunner } from ${JSON.stringify(moduleUrl)};
    let ticks = 0, advances = 0;
    Object.defineProperty(globalThis, 'performance', { value: { now: () => ticks += 100 } });
    const events = [];
    const runner = new WasmJobRunner({ start_job: () => 1,
      advance_job: () => { if (++advances < 3) return 'pending';
        events.push({ event: 'final_response', job_id: 1 }); return 'completed'; },
      drain_job_events_json: () => JSON.stringify(events.splice(0)), cancel_job: () => {} });
    const result = await runner.run('fixture', () => {});
    if (result.event !== 'final_response' || advances !== 3) throw Error('yield did not drain');
    console.log('host_yield_drained=1');
  `;
  const result = spawnSync(process.execPath, ['--experimental-transform-types', '--input-type=module'], { input: script, encoding: 'utf8', timeout: 10_000, windowsHide: true });
  assert.equal(result.error, undefined);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /host_yield_drained=1/);
});
