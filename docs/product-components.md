# Clearra product components

| Component | Contents | Consumers |
| --- | --- | --- |
| `libclearra_inverse_search.rlib` | Clearra Inverse Search Engine. PC, Build and Setup session selection, evidence retention and exact cover for recovery. | Native CLI, Discord through that CLI, Tauri and WebAssembly |
| `libclearra_forward_search.rlib` | Clearra Forward Search Engine. Damage, spin, REN, common fields and physical recovery transitions. | The same hosts |
| `clearra-gui-assets.bin` | One target's compiled SvelteKit files and a checked path manifest. | Desktop or Web only |

The Rust libraries are compile-time components. Each target links its own
build of the same two crates. Use Cargo with the locked workspace and a
matching Rust toolchain, as the archives depend on shared crates and have
no standalone dynamic ABI. The common executor implements ILC, APDP,
reusable placement dependencies and physical reachability. The libraries
do not depend on one another. The application passes recovery outcomes
from physical verification to exact cover and owns the result projection.

## Building

Run the following in the workspace to materialize both named library
archives alongside the native CLI in the Cargo release directory.

```sh
cargo build --locked --release --package clearra-cli \
  --package clearra-inverse-search --package clearra-forward-search \
  --no-default-features --features clearra-cli/gui-only
```

The Discord service consumes the Linux executable. The image that builds
from source selects the same Cargo packages and features. A release
without verified source identity cannot run the native worker
acceptance checks. Use the verified build's commit for the executable
checks in `scripts/tools/check-product-binary.mjs`.

Use `pnpm --filter @clearra/desktop run build` or
`pnpm --filter @clearra/web run build` with the web runtime staged.
The adapter prints `gui_assets_pack` within the build transaction, verifies
the pack and restores the public files into that frontend's build directory.
Tauri embeds the restored desktop files. Web publishes the restored web
files alongside its separately validated WASM and accelerator resources.
No extra browser fetch or runtime unpacker is needed. The two frontends
share UI source and pack format. Their asset bytes are target-specific.

## Commands and results

The product parser checks GUI options after native document input has been
normalized. Workers, JSON, language, CTK3 output and signed store
maintenance are host concerns. Experimental search controls and legacy
aliases are outside the product. Desktop and Web compare their requests
against the same generated inventory in
`packages/clearra-ui/test/commandInventory.test.mjs`.

| Operation | CLI and GUI | Discord |
| --- | --- | --- |
| Common field for every queue | `build-100` | `/forward build-100` |
| Boundary recovery | `recovery build` | Excluded |
| Required solutions | `pc pinned-minimals` and `build pinned-minimals` | Excluded |
| Detailed Setup paths | `setup-finder` with the selected condition and path | Excluded |

For `build-100` every queue must contain the same count of each tetromino.
This allows repeated pieces and partial permutations such as `[IOSZ]!`.
A supply of `P7` fixes the inventory. `P5` and `P6` change it. A fixed
inventory alone does not guarantee a solution. The search uses the full
physical board. Hold and B2B preservation are independent choices.

The search compares post-clear fields after placing every piece, including
any piece left in hold. For example, if I clears the starting row in `IO`,
the search places O on the empty field and reports the resulting field.

The CLI returns the forward result with kind `damage`. Its guarantee has
`summary.guarantee.kind` set to `build` and `summary.guarantee.depth` set to
`all`. Each covered field can be rendered through CTK3. Only the dedicated
command creates this request.
The damage and spin commands reject the former guarantee flags.
