import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { stripTypeScriptTypes } from 'node:module';
import test from 'node:test';
import { createHostCapabilitySnapshot, normalizeRuntimeWarmupPolicy } from
  '../../../packages/clearra-ui/src/lib/wasm/hostCapabilitySnapshot.ts';

// Supply a compiled generation in memory. The actual module wrapper, shared
// startup promise and ABI decoding run without fetching release artifacts.
const source = await readFile(new URL('../src/workers/clearraWasmRuntime.ts', import.meta.url), 'utf8');
const code = stripTypeScriptTypes(source + `
  const self = { get navigator() { throw new Error('unexpected adapter access'); } };
  export function installGeneration(raw) {
    const module = wrapRawModule(raw, {}, {});
    wasmModulePromise = Promise.resolve(module);
    return module;
  }
`, { mode: 'transform' });
const runtime = await import(`data:text/javascript;base64,${Buffer.from(code).toString('base64')}`);

function abi() {
  return {
    ...Object.fromEntries(runtime.CLEARRA_WASM_AVAILABILITY_EXACTNESS_EXPORTS.map(name => [name, () => 1])),
    memory: new WebAssembly.Memory({ initial: 1 }),
    clearra_wasm_abi_version: () => 1,
    clearra_wasm_input_resize: () => 0,
    clearra_wasm_input_ptr: () => 0,
    clearra_wasm_configure_product_retention: () => 0
  };
}

test('CPU workers share WASM startup and preserve isolation without accessing a GPU adapter', async () => {
  const calls = [];
  const module = runtime.installGeneration({
    ...abi(),
    clearra_wasm_configure_host(workers, flags) { calls.push([workers, flags]); return 0; }
  });
  const legacy = { logicalProcessorCount: 8, webGpuAvailable: true, transferByteCap: 32 * 1024 * 1024 };
  const loaded = await Promise.all([false, true].map(crossOriginIsolated =>
    runtime.loadClearraWasmModule(undefined, { ...legacy, crossOriginIsolated })));
  assert.ok(loaded.every(instance => instance === module));
  assert.deepEqual(calls, [[8, 0], [8, 2]]);
  assert.equal(createHostCapabilitySnapshot(legacy).webGpuAvailable, false);
  assert.deepEqual(normalizeRuntimeWarmupPolicy({ backend: 'hybrid', cpuWarmup: false, gpuWarmup: true }),
    { backend: 'cpu', cpuWarmup: false, gpuWarmup: false });
});

test('retired GPU mode cannot start workers and the terminal App response keeps ABI mode 3', () => {
  const raw = {
    ...abi(),
    clearra_wasm_distributed_prepare: () => 2,
    clearra_wasm_distributed_preparation_fallback_reason: () => 0,
    clearra_wasm_distributed_requested_backend: () => 1,
    clearra_wasm_distributed_worker_count: () => 1,
    clearra_wasm_distributed_tiling_geometry_parallel: () => 0,
    clearra_wasm_distributed_root_task_parallel: () => 0
  };
  const module = runtime.installGeneration(raw);
  assert.throws(() => module.distributed_prepare('clearra pc --backend gpu'),
    { diagnosticCode: 'E_WASM_GPU_UNAVAILABLE' });
  raw.clearra_wasm_distributed_prepare = () => 3;
  const plan = module.distributed_prepare('clearra pc --backend cpu');
  assert.equal(plan.mode, 'ready');
  assert.equal(plan.selectedBackend, 'wasm-cpu');
  assert.equal(plan.verificationRequired, false);
});
