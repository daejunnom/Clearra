# CPU execution and legacy GPU requests

Clearra ships one CPU search backend. Native hosts use the Rust executor,
and browser workers run the CPU WASM build. Parallel workers remain available.
PC coverage comes from the exact union of verified pattern bits on the CPU.

## Compatibility

| Input | Current behavior |
| --- | --- |
| `auto` or `cpu` | Select CPU, including large inputs and hosts with stale GPU capability hints. |
| Legacy `gpu` with fallback permitted | Report the unavailable reason and the CPU fallback. |
| Legacy `gpu` with fallback denied | Reject the unavailable backend. |
| Legacy `hybrid` | Select CPU and report `cpu-selected` without claiming a fallback. |
| Legacy WASM warmup export | Respond unavailable without requesting an adapter. |

The diagnostic artifact exporter accepts `auto` and `cpu` only. It has no GPU
inventory or device selection. The browser does not probe adapters or send
warmup commands. Distributed preparation keeps the existing CPU wire values.

## Removed components

WebGPU geometry execution, postprocess GPU bitset union, native GPU packing
experiments, vendored driver patches and desktop GPU prewarming were retired.
The historical GPU milestones describe experiments. They are no longer build
options. C reference ABI declarations, capability failures and diagnostic
fields remain available for compatibility with saved jobs and older clients.

See [the search boundary](search-postprocess-boundary.md) and
[the dependency rules](dependency-boundary.md) for the current pipeline.
