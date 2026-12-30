#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
OUTPUT_DIR="${1:?usage: package-release-cli.sh OUTPUT_DIR VERSION [TARGET_TRIPLE]}"
VERSION="${2:?usage: package-release-cli.sh OUTPUT_DIR VERSION [TARGET_TRIPLE]}"
TARGET_TRIPLE="${3:-x86_64-unknown-linux-gnu}"

if [[ ! "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+([-.][0-9A-Za-z.-]+)?$ ]]; then
    printf 'invalid release version: %s\n' "$VERSION" >&2
    exit 2
fi
if [[ "$TARGET_TRIPLE" != "x86_64-unknown-linux-gnu" ]]; then
    printf 'unsupported CLI release target: %s\n' "$TARGET_TRIPLE" >&2
    exit 2
fi
# The owner changes cwd to the source root; preserve caller-relative export intent.
OUTPUT_DIR="$(realpath -m -- "$OUTPUT_DIR")"
if [[ ! "${CLEARRA_SOURCE_COMMIT:-}" =~ ^[0-9a-f]{40}$ ]] ||
   [[ ! "${CLEARRA_ENGINE_BUILD_ID:-}" =~ ^[0-9a-f]{40}$ ]] ||
   [[ "$CLEARRA_ENGINE_BUILD_ID" != "$CLEARRA_SOURCE_COMMIT" ]]; then
    printf 'release CLI requires identical full lowercase source and engine commit IDs\n' >&2
    exit 2
fi

if ! command -v node >/dev/null 2>&1; then
    printf 'node is required to validate release CLI JSON smoke output\n' >&2
    exit 2
fi
if [[ -z "${CLEARRA_BUILD_SESSION_ID:-}" ]]; then
    for override in CLEARRA_WSL_NATIVE_BUILD_ROOT CLEARRA_CORE_C_BUILD_DIR CLEARRA_RELEASE_BUILD_ROOT; do
        [[ -z "${!override:-}" ]] || { printf 'Unmanaged build override is forbidden: %s\n' "$override" >&2; exit 2; }
    done
    exec node "$ROOT/scripts/tools/invoke-clearra-build.mjs" \
        --source-root "$ROOT" --purpose "${CLEARRA_BUILD_PURPOSE:-product}" \
        -- bash "$ROOT/scripts/tools/package-release-cli.sh" "$OUTPUT_DIR" "$VERSION" "$TARGET_TRIPLE"
fi
BUILD_ROOT="$(node "$ROOT/scripts/tools/clearra-build-paths.mjs" --source-root "$ROOT" --field transaction)"
MANAGED_CARGO_TARGET="$(node "$ROOT/scripts/tools/clearra-build-paths.mjs" --source-root "$ROOT" --field cargo-target)"
[[ -z "${CLEARRA_RELEASE_BUILD_ROOT:-}" || "$CLEARRA_RELEASE_BUILD_ROOT" == "$BUILD_ROOT" ]] || {
    printf 'Release build root must equal the managed transaction root\n' >&2; exit 2;
}
[[ -z "${CLEARRA_WSL_CARGO_TARGET_DIR:-}" || "$CLEARRA_WSL_CARGO_TARGET_DIR" == "$MANAGED_CARGO_TARGET" ]] || {
    printf 'WSL Cargo target must equal the managed transaction target\n' >&2; exit 2;
}
for override in CLEARRA_WSL_NATIVE_BUILD_ROOT CLEARRA_CORE_C_BUILD_DIR; do
    [[ -z "${!override:-}" ]] || { printf 'Release CLI does not accept an independent Core C build output: %s\n' "$override" >&2; exit 2; }
done
export CARGO_TARGET_DIR="$MANAGED_CARGO_TARGET"
# OUTPUT_DIR is a requested publication export, not a compiler/cache root.
# Resolve the real REN renderer before the expensive native compilation. CI
# supplies the already accepted CTK3 artifact; this preflight never rebuilds it.
node --input-type=module -e 'await import(process.argv[1]);' \
    "file://$ROOT/apps/clearra-discord-bot/src/clearra/ctk3-result.mjs"

mkdir -p "$CARGO_TARGET_DIR" "$OUTPUT_DIR"
cargo build \
    --manifest-path "$ROOT/Cargo.toml" \
    --locked \
    --release \
    --package clearra-cli --package clearra-inverse-search --package clearra-forward-search \
    --no-default-features --features clearra-cli/gui-only

BINARY="$CARGO_TARGET_DIR/release/clearra"
if [[ ! -x "$BINARY" ]]; then
    printf 'clearra release binary was not produced: %s\n' "$BINARY" >&2
    exit 2
fi
RELEASE_BINARY="$OUTPUT_DIR/Clearra-CLI-v${VERSION}-linux-x86_64"
install -m 0755 "$BINARY" "$RELEASE_BINARY"

node "$ROOT/scripts/tools/check-product-binary.mjs" "$RELEASE_BINARY" "$CLEARRA_SOURCE_COMMIT" discord

printf 'cli_release_binary=%s\n' "$RELEASE_BINARY"
