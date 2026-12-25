# Historical WebAssembly command tests

These are original test sources for command families that the browser no longer accepts. They live outside Cargo targets and retain the earlier wire assertions for reference.

- `retired_commands.rs.txt` contains the PC saves, best-save, chance and standalone finesse-score cases from `crates/clearra-wasm/src/lib_tests.rs`.
- `boundary_recovery_auto_wire.rs.txt` preserves the former boundary-recovery integration test.

Active tests reject those inputs at the Web command and ABI boundaries. The worker lifecycle uses a single-piece PC tiling. The Build input-cost option still exercises an exact finesse witness. Recovery Build retains its dedicated wire contract. The Web replay test continues to generate and consume a local `sr3` token.
