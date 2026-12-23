#!/usr/bin/env bash
set -euo pipefail

export PATH="$HOME/.cargo/bin:$HOME/.local/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
hash -r
AUTHORITY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
ROOT="${CLEARRA_WSL_WORKSPACE:?An ext4 source copy is required}"
[[ "$#" -eq 7 ]] || { printf 'expected FEATURES REPORT_ROOT BACKEND auto WORKERS skip PROFILE\n' >&2; exit 2; }
FEATURES="$1"
REPORT_ROOT="$2"
BACKEND="$3"
# Managed guest transport keeps the worker count in a fixed slot.
[[ "$4" == auto && "$6" == skip ]] || exit 2
WORKERS="$5"
PROFILE="$7"
case "$FEATURES:$PROFILE" in
    native-c-reference:no-profile | native-c-reference,stage-profiling:profile) ;;
    *) exit 2 ;;
esac
[[ "$REPORT_ROOT" == "${CLEARRA_WSL_REPORT_ROOT:?A private guest report root is required}" &&
   "$REPORT_ROOT" == "$ROOT/.clearra-pc-runtime."* ]] || exit 2
case "$BACKEND" in auto | cpu) ;; *) printf 'unsupported backend: %s (expected auto or cpu)\n' "$BACKEND" >&2; exit 2 ;; esac
[[ "$WORKERS" =~ ^[1-9][0-9]*$ ]] || exit 2

# The existing owner surrounds BOTH the build and measured runtime. The Cargo
# runner is nested, so no second transaction can replace this current mid-run.
if [[ -z "${CLEARRA_BUILD_SESSION_ID:-}" ]]; then
    exec node "$AUTHORITY_ROOT/scripts/tools/invoke-clearra-build.mjs" \
        --source-root "$ROOT" --purpose experiment \
        -- bash "$AUTHORITY_ROOT/scripts/tools/wsl-pc-runtime-build-and-batch.sh" "$@"
fi
MANAGED_CARGO_TARGET="$(node "$AUTHORITY_ROOT/scripts/tools/clearra-build-paths.mjs" --source-root "$ROOT" --field cargo-target)"
prepare_started_ns="$(date +%s%N)"
# This benchmark arm is the independent native C reference. The fixed
# transport arguments select profiling, not a different solver.
bash "$AUTHORITY_ROOT/scripts/tools/wsl-native-cargo.sh" \
    build --release -p clearra-pc-artifact --features "$FEATURES"
prepare_ended_ns="$(date +%s%N)"
batch_started_ns="$(date +%s%N)"
bash "$AUTHORITY_ROOT/scripts/tools/wsl-pc-runtime-batch.sh" \
    "$MANAGED_CARGO_TARGET/release/clearra-pc-artifact" "$REPORT_ROOT" \
    "$BACKEND" auto "$WORKERS" skip "$PROFILE"
batch_ended_ns="$(date +%s%N)"
printf 'wsl_preparation_elapsed_ns=%s\n' "$((prepare_ended_ns - prepare_started_ns))"
printf 'wsl_host_batch_elapsed_ns=%s\n' "$((batch_ended_ns - batch_started_ns))"
