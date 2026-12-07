#!/usr/bin/env bash
# Verify that the Phase 1 rootfs provides a working fixed init program under
# gVisor. Run this on the Linux host that has gVisor and the runsc Docker
# runtime.
#
#   scripts/verify-rootfs-init.sh [rootfs-path]
#
# Environment: IMAGE (default python:3.12-alpine), RUNTIME (default runsc).
# Exit status: 0 when infinity (or the documented fallback) really sleeps.
set -euo pipefail

ROOTFS="${1:-$HOME/isolane/bundle/rootfs}"
IMAGE="${IMAGE:-python:3.12-alpine}"
RUNTIME="${RUNTIME:-runsc}"

fail() { printf 'FAIL: %s\n' "$*" >&2; exit 1; }
info() { printf '%s\n' "$*"; }

[[ -d "$ROOTFS" ]] || fail "rootfs not found: $ROOTFS"
[[ -e "$ROOTFS/bin/sleep" ]] || fail "rootfs has no /bin/sleep"

# Resolve the symlink inside the rootfs, never against the host filesystem.
if [[ -L "$ROOTFS/bin/sleep" ]]; then
    target="$(readlink "$ROOTFS/bin/sleep")"
    case "$target" in
        /*) resolved="$ROOTFS$target" ;;
        *) resolved="$(cd "$(dirname "$ROOTFS/bin/sleep")" && pwd)/$target" ;;
    esac
    [[ -e "$resolved" ]] || fail "dangling /bin/sleep -> $target"
    info "symlink: /bin/sleep -> $target"
else
    info "note: /bin/sleep is a regular file, not a symlink"
fi

[[ -x "$ROOTFS/bin/sleep" ]] || fail "/bin/sleep is not executable"

run_sleep() { # $1 = argument; prints "<rc> <elapsed-ms>"
    local arg="$1" start end rc
    start=$(date +%s%N)
    set +e
    docker run --rm --runtime="$RUNTIME" \
        -v "$ROOTFS:/rootfs:ro" "$IMAGE" \
        timeout 2 chroot /rootfs /bin/sleep "$arg" >/dev/null 2>&1
    rc=$?
    set -e
    end=$(date +%s%N)
    printf '%s %s\n' "$rc" "$(( (end - start) / 1000000 ))"
}

info "busybox: $(docker run --rm --runtime="$RUNTIME" -v "$ROOTFS:/rootfs:ro" \
    "$IMAGE" chroot /rootfs /bin/busybox 2>&1 | head -1)"

# Control: an invalid argument must fail fast and exit 1. This proves the
# probe can distinguish "slept" from "rejected the argument".
read -r control_rc control_ms <<<"$(run_sleep nonsense)"
[[ "$control_rc" -eq 1 ]] || fail "control arg: expected rc 1, got $control_rc"
(( control_ms < 1500 )) || fail "control arg took ${control_ms}ms; probe is not discriminating"

read -r infinity_rc infinity_ms <<<"$(run_sleep infinity)"
if [[ ( "$infinity_rc" -eq 143 || "$infinity_rc" -eq 124 ) && "$infinity_ms" -ge 1500 ]]; then
    info "PASS: /bin/sleep infinity is supported (rc=$infinity_rc, ${infinity_ms}ms)"
    exit 0
fi

info "infinity unsupported (rc=$infinity_rc, ${infinity_ms}ms); trying 2147483647"
read -r fallback_rc fallback_ms <<<"$(run_sleep 2147483647)"
if [[ ( "$fallback_rc" -eq 143 || "$fallback_rc" -eq 124 ) && "$fallback_ms" -ge 1500 ]]; then
    info "PASS: fallback /bin/sleep 2147483647 works (rc=$fallback_rc, ${fallback_ms}ms)"
    exit 0
fi

fail "no fixed init form works in this rootfs (infinity rc=$infinity_rc, fallback rc=$fallback_rc)"
