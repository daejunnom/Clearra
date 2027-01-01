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


test('one validated manifest follows a module through manager and verifier boundaries', async () => {
  // Exercise the loader itself with controlled network, compilation and binding
  // endpoints. Structured cloning changes the module identity at each hop.
  const moduleCode = stripTypeScriptTypes(source + `
    const self = { location: { origin: 'https://test.invalid', pathname: '/app/_app/worker.js' } };
    let fetch;
    export function setup(io) {
      fetch = io.fetch;
      compileClearraWasmModule = io.compile;
      importClearraWasmBindings = io.bindings;
    }
    export { loadClearraWasmArtifactGeneration as load, REQUIRED_WASM_CAPABILITIES_SHA256 as caps };
  `, { mode: 'transform' });
  const loader = await import(`data:text/javascript;base64,${Buffer.from(moduleCode).toString('base64')}`);
  const digest = '1'.repeat(64);
  const manifest = {
    schema_version: 1,
    build: {
      contract_version: 2, source_sha256: digest, source_file_count: 1, capabilities_sha256: loader.caps,
      runtime_identity: {
        source_commit: digest.slice(0, 40), engine_build_id: digest.slice(0, 40),
        contract_schema_version: 'clearra.search.contract.v2',
        supply_semantics_id: 'clearra.supply.projected-terminal-lookahead.v1',
        artifact_schema_version: 'clearra.solution-data.v1'
      }
    },
    wasm: { path: 'clearra_wasm_bg.wasm', sha256: digest, bytes: 8 },
    bindings: { path: 'clearra_wasm.js', sha256: digest, bytes: 42 }
  };
  let reads = 0, compilations = 0, failures = 0;
  const module = new WebAssembly.Module(Uint8Array.of(0, 97, 115, 109, 1, 0, 0, 0));
  loader.setup({
    fetch: async () => { reads++; return { ok: true, json: () => structuredClone(manifest) }; },
    compile: async () => { compilations++; return module; },
    bindings: async () => {
      if (failures) { failures--; throw new Error('temporary import failure'); }
      return { default: abi };
    }
  });
  const root = await loader.load();
  const forward = compiled => {
    const wire = structuredClone(loader.shareWasmGeneration(compiled));
    return loader.receiveWasmGeneration(wire.compiledModule, wire.artifactManifest);
  };
  const manager = forward(root.compiled_module());
  const verifier = forward(manager);
  assert.notEqual(verifier, module);
  assert.equal((await loader.load(verifier)).compiled_module(), verifier);
  assert.deepEqual([reads, compilations], [1, 1]);
  await loader.load(structuredClone(module));
  assert.deepEqual([reads, compilations], [2, 1], 'an unregistered module requests its own manifest');
  failures = 1;
  await loader.load(verifier);
  assert.equal(reads, 3, 'a failed import refreshes the manifest');
  failures = 1;
  manifest.wasm.sha256 = '2'.repeat(64);
  await assert.rejects(loader.load(verifier), error => /generation changed/.test(error.cause?.message));
  assert.throws(() => loader.receiveWasmGeneration(verifier, manifest), /generation changed/);
  assert.throws(() => loader.receiveWasmGeneration(verifier, {}), /manifest is invalid/);
});
