
#!/usr/bin/env bash
set -uo pipefail

# Run as the normal user; re-execute through sudo.
if (( EUID != 0 )); then
    exec sudo env "BENCH_HOME=$HOME" "ORIGINAL_UID=$(id -u)" \
        "ORIGINAL_GID=$(id -g)" bash "$0" "$@"
fi

BENCH_HOME="${BENCH_HOME:?BENCH_HOME was not passed through sudo}"
ORIGINAL_UID="${ORIGINAL_UID:-}"
ORIGINAL_GID="${ORIGINAL_GID:-}"

ROOT="/var/lib/sandboxlab"
BUNDLE="$BENCH_HOME/sandboxlab/bundle-a"
OUT_DIR="$BENCH_HOME/sandboxlab/phase00-unit2-bench"
CSV="$OUT_DIR/cycles.csv"
META="$OUT_DIR/run-info.txt"
LOG_DIR="$OUT_DIR/logs"

N=100
WAIT_SECONDS="5s"
READINESS_TIMEOUT_US=5000000
PY_EXPECTED="isolane-bench-ok"

RUNSC="$(command -v runsc || true)"

# ---------- Preflight ----------

if [[ -z "$RUNSC" ]]; then
    echo "ERROR: runsc not found"
    exit 1
fi

for cmd in jq pgrep awk sort find timeout sleep; do
    command -v "$cmd" >/dev/null 2>&1 || {
        echo "ERROR: missing command: $cmd"
        exit 1
    }
done

if [[ ! -d "$ROOT" || ! -f "$BUNDLE/config.json" ||
      ! -d "$BUNDLE/rootfs" ]]; then
    echo "ERROR: runtime root or bundle missing"
    exit 1
fi

if ! jq -e '
    .process.args == ["/bin/sleep", "3600"] and
    .root.path == "rootfs"
' "$BUNDLE/config.json" >/dev/null; then
    echo "ERROR: bundle-a is not the expected sleep bundle"
    exit 1
fi

if [[ -e "$OUT_DIR" ]]; then
    echo "ERROR: output directory already exists: $OUT_DIR"
    echo "Move or rename it deliberately before another run."
    exit 1
fi

mkdir -p "$LOG_DIR" || exit 1

list_before="$("$RUNSC" --root "$ROOT" list)" || {
    echo "ERROR: initial runsc list failed"
    exit 1
}

active_before="$(awk 'NR > 1 && NF { n++ } END { print n+0 }' \
    <<<"$list_before")"

if (( active_before != 0 )); then
    echo "ERROR: runsc list is not empty; refusing to adopt containers"
    printf '%s\n' "$list_before"
    exit 1
fi

# ---------- Timestamp helper ----------

# Bash EPOCHREALTIME -> integer epoch microseconds.
# No date process or command substitution is used here.
stamp_us() {
    local now sec frac

    now="$EPOCHREALTIME"
    sec="${now%.*}"
    frac="${now#*.}"
    frac="${frac}000000"
    frac="${frac:0:6}"

    REPLY=$((10#$sec * 1000000 + 10#$frac))
}

# ---------- Runtime inspection helpers ----------

state_status() {
    local raw status

    raw="$("$RUNSC" --root "$ROOT" state "$1" 2>/dev/null)" || return 1
    status="$(jq -er '.status' <<<"$raw")" || return 1

    REPLY="$status"
}

poll_stopped() {
    local id="$1"
    local i

    # Up to 15 state checks; elapsed time also includes process startup.
    for ((i=0; i<15; i++)); do
        if state_status "$id" && [[ "$REPLY" == "stopped" ]]; then
            return 0
        fi

        if (( i < 14 )); then
            sleep 0.01
        fi
    done

    return 1
}

list_has_id() {
    local listing

    listing="$("$RUNSC" --root "$ROOT" list 2>/dev/null)" || return 2

    awk -v wanted="$1" '
        NR > 1 && $1 == wanted { found=1 }
        END { exit(found ? 0 : 1) }
    ' <<<"$listing"
}

process_count() {
    local result
    result="$(pgrep -fc "$1" 2>/dev/null || true)"
    printf '%s' "${result:-0}"
}

root_entries() {
    find "$ROOT" -mindepth 1 \
        ! -path "$ROOT/null-netns" \
        ! -path "$ROOT/null-netns/*" \
        -printf '%P\n' | sort
}

cgroup_dirs() {
    find /sys/fs/cgroup -mindepth 1 -maxdepth 1 \
        -type d -name 'cycle-*' -print | sort
}

# ---------- Cleanup helper ----------

best_effort_cleanup() {
    local id="$1"
    local rc status

    if list_has_id "$id"; then
        :
    else
        rc=$?
        if (( rc == 1 )); then
            return 0
        fi
        echo "Cleanup cannot inspect runsc list for $id"
        return 1
    fi

    state_status "$id" || {
        echo "Cleanup cannot determine state for $id"
        return 1
    }
    status="$REPLY"

    if [[ "$status" == "running" ]]; then
        "$RUNSC" --root "$ROOT" kill "$id" TERM \
            >>"$OUT_DIR/cleanup.log" 2>&1 || true

        timeout --signal=TERM --kill-after=1s "$WAIT_SECONDS" \
            "$RUNSC" --root "$ROOT" wait "$id" \
            >>"$OUT_DIR/cleanup.log" 2>&1 || true

        if poll_stopped "$id"; then
            status="stopped"
        else
            "$RUNSC" --root "$ROOT" kill "$id" KILL \
                >>"$OUT_DIR/cleanup.log" 2>&1 || true

            timeout --signal=TERM --kill-after=1s "$WAIT_SECONDS" \
                "$RUNSC" --root "$ROOT" wait "$id" \
                >>"$OUT_DIR/cleanup.log" 2>&1 || true

            poll_stopped "$id" || {
                echo "Cleanup could not stop $id after KILL"
                return 1
            }
            status="stopped"
        fi
    fi

    if [[ "$status" == "created" || "$status" == "stopped" ]]; then
        "$RUNSC" --root "$ROOT" delete "$id" \
            >>"$OUT_DIR/cleanup.log" 2>&1 || return 1
        return 0
    fi

    echo "Cleanup did not reach a deletable state for $id: $status"
    return 1
}

# ---------- Percentile helpers ----------

nearest_rank() {
    local percentile="$1"
    shift

    local -a sorted=()
    local count rank

    mapfile -t sorted < <(printf '%s\n' "$@" | sort -n)

    count="${#sorted[@]}"
    rank=$(((percentile * count + 99) / 100))

    REPLY="${sorted[rank-1]}"
}

summary_metric() {
    local label="$1"
    shift

    local -a sorted=()
    local count p50 p95 maximum

    count="$#"

    if (( count == 0 )); then
        printf '%-38s samples=0 (not applicable)\n' "$label"
        return
    fi

    mapfile -t sorted < <(printf '%s\n' "$@" | sort -n)

    nearest_rank 50 "${sorted[@]}"
    p50="$REPLY"

    nearest_rank 95 "${sorted[@]}"
    p95="$REPLY"

    nearest_rank 100 "${sorted[@]}"
    maximum="$REPLY"

    printf '%-38s samples=%d  p50=%s us  p95=%s us  max=%s us\n' \
        "$label" "$count" "$p50" "$p95" "$maximum"
}

# ---------- Summary arrays ----------

CREATE_US=()
CREATE_TO_FIRST_EXEC_US=()
START_US=()
EXEC_TRUE_US=()
READY_LAG_US=()
EXEC_PYTHON_US=()
TERM_US=()
WAIT_US=()
TERM_TO_STOPPED_US=()
TERM_TO_STOPPED_FALLBACK_US=()
DELETE_US=()
FULL_CYCLE_US=()

KILL_FALLBACK_COUNT=0
ACTIVE_ID=""
SUMMARY_PRINTED=0

print_summary() {
    SUMMARY_PRINTED=1

    echo
    echo "Completed measured cycles: ${#FULL_CYCLE_US[@]} of $N"
    echo "Percentiles use nearest-rank; sample count is printed per metric."

    summary_metric "create" "${CREATE_US[@]}"
    summary_metric "create-to-first-successful-exec" \
        "${CREATE_TO_FIRST_EXEC_US[@]}"
    summary_metric "start" "${START_US[@]}"
    summary_metric "successful exec /bin/true" "${EXEC_TRUE_US[@]}"
    summary_metric "start-to-first-successful-exec" "${READY_LAG_US[@]}"
    summary_metric "Python exec" "${EXEC_PYTHON_US[@]}"
    summary_metric "TERM command" "${TERM_US[@]}"
    summary_metric "runsc wait" "${WAIT_US[@]}"
    summary_metric "TERM-to-stopped (no KILL)" "${TERM_TO_STOPPED_US[@]}"
    summary_metric "TERM-to-stopped (KILL fallback)" \
        "${TERM_TO_STOPPED_FALLBACK_US[@]}"
    summary_metric "delete" "${DELETE_US[@]}"
    summary_metric "full create-to-delete" "${FULL_CYCLE_US[@]}"

    echo "Cycles requiring KILL fallback: $KILL_FALLBACK_COUNT"
}

on_exit() {
    local rc=$?

    if [[ -n "$ACTIVE_ID" ]]; then
        echo "Attempting cleanup of unfinished cycle: $ACTIVE_ID"
        if best_effort_cleanup "$ACTIVE_ID"; then
            ACTIVE_ID=""
        else
            echo "WARNING: manual inspection may be needed for $ACTIVE_ID"
        fi
    fi

    if (( SUMMARY_PRINTED == 0 )); then
        print_summary
    fi

    if [[ -n "$ORIGINAL_UID" && -n "$ORIGINAL_GID" &&
          -d "$OUT_DIR" ]]; then
        chown -R "$ORIGINAL_UID:$ORIGINAL_GID" "$OUT_DIR" || {
            echo "WARNING: could not restore artifact ownership"
        }
    fi

    return "$rc"
}

trap on_exit EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# ---------- CLI floor measurements ----------

stamp_us
LIST_FLOOR_START_US="$REPLY"

"$RUNSC" --root "$ROOT" list >/dev/null || {
    echo "ERROR: runsc list CLI-floor measurement failed"
    exit 1
}

stamp_us
LIST_FLOOR_END_US="$REPLY"
LIST_CLI_FLOOR_US=$((LIST_FLOOR_END_US - LIST_FLOOR_START_US))

stamp_us
STATE_FLOOR_START_US="$REPLY"

"$RUNSC" --root "$ROOT" state __bench_cli_floor_nonexistent__ \
    >/dev/null 2>&1 || true

stamp_us
STATE_FLOOR_END_US="$REPLY"
STATE_CLI_FLOOR_US=$((STATE_FLOOR_END_US - STATE_FLOOR_START_US))

# ---------- Metadata ----------

LINUX_RESOURCES_REQUESTED="$(
    jq -r '(.linux.resources? != null)' "$BUNDLE/config.json"
)"

{
    echo "runsc version:"
    "$RUNSC" --version
    echo "runsc root: $ROOT"
    echo "bundle: $BUNDLE"
    echo "warm-up: 1 cycle, excluded from statistics"
    echo "cache state: warm page cache; first cycle discarded"
    echo "measured cycles: $N"
    echo "readiness: first successful runsc exec /bin/true"
    echo "readiness timeout: ${READINESS_TIMEOUT_US} us"
    echo "stop wait timeout: $WAIT_SECONDS"
    echo "percentiles: nearest-rank"
    echo "timestamps: Bash EPOCHREALTIME in epoch microseconds"
    echo "runsc list invocation floor: ${LIST_CLI_FLOOR_US} us"
    echo "runsc state missing-ID invocation floor: ${STATE_CLI_FLOOR_US} us"
    echo "CLI floors are diagnostic only; neither is automatically subtracted."
    echo "state convergence polling: max 15 attempts, 10 ms between attempts"
    echo "poll elapsed time includes runsc process startup and lookup"
    echo "Cgroup snapshot path: /sys/fs/cgroup"
    echo "Cgroup snapshot method: top-level cycle-* directories before warm-up and after measured cycles"
    echo "Cgroup leak check: remaining cycle-* directories are reported"
    echo "Cgroup interpretation: OCI linux.resources configured: $LINUX_RESOURCES_REQUESTED"
    echo "Cgroup limitation: checks persistent benchmark-ID directories only"
} >"$META" || exit 1

# ---------- CSV header: exactly 40 columns ----------

cat >"$CSV" <<'CSV_HEADER'
kind,cycle,id,total_start_us,create_start_us,create_end_us,create_us,start_start_us,start_end_us,start_us,successful_exec_start_us,successful_exec_end_us,successful_exec_us,ready_lag_us,create_to_first_exec_us,ready_attempts,exec_python_start_us,exec_python_end_us,exec_python_us,term_start_us,term_end_us,term_us,wait_start_us,wait_end_us,wait_us,wait_rc,kill_fallback,kill_start_us,kill_end_us,kill_us,wait2_start_us,wait2_end_us,wait2_us,term_to_stopped_us,delete_start_us,delete_end_us,delete_us,total_end_us,total_us,cleanup_outcome
CSV_HEADER

# ---------- Leak baseline ----------

ROOT_ENTRIES_BEFORE="$(root_entries)" || exit 1

{
    echo
    echo "Runtime-root baseline, excluding persistent null-netns:"
    if [[ -z "$ROOT_ENTRIES_BEFORE" ]]; then
        echo "(empty)"
    else
        printf '%s\n' "$ROOT_ENTRIES_BEFORE"
    fi
} >>"$META"

if [[ -n "$ROOT_ENTRIES_BEFORE" ]]; then
    echo "ERROR: runtime root is not clean before benchmark."
    printf '%s\n' "$ROOT_ENTRIES_BEFORE"
    exit 1
fi

SENTRY_BEFORE="$(process_count '[r]unsc-sandbox')"
PARKING_BEFORE="$(process_count '[r]unsc-fd-parking')"

# ---------- One cycle ----------

run_cycle() {
    local kind="$1"
    local cycle="$2"
    local id="$3"

    local log="$LOG_DIR/$id.log"
    local py_file="$LOG_DIR/$id.python.out"

    local rc status python_output
    local total_start=0 total_end=0
    local create_start=0 create_end=0 create_us=0
    local start_start=0 start_end=0 start_us=0
    local true_start=0 true_end=0 true_us=0
    local ready_lag=0 create_to_first_exec=0 ready_attempts=0
    local py_start=0 py_end=0 py_us=0
    local term_start=0 term_end=0 term_us=0
    local wait_start=0 wait_end=0 wait_us=0 wait_rc=0
    local fallback=0 kill_start=0 kill_end=0 kill_us=0
    local wait2_start=0 wait2_end=0 wait2_us=0
    local stopped_at=0 term_to_stopped=0
    local delete_start=0 delete_end=0 delete_us=0
    local outcome="TERM_STOPPED"

    : >"$log" || return 1
    : >"$py_file" || return 1

    ACTIVE_ID="$id"

    stamp_us
    total_start="$REPLY"

    stamp_us
    create_start="$REPLY"

    if "$RUNSC" --root "$ROOT" create -bundle "$BUNDLE" "$id" \
        >>"$log" 2>&1; then
        rc=0
    else
        rc=$?
    fi

    stamp_us
    create_end="$REPLY"
    create_us=$((create_end - create_start))

    if (( rc != 0 )); then
        echo "FAILED: create for $id, rc=$rc; log=$log"
        cat "$log"
        return 1
    fi

    stamp_us
    start_start="$REPLY"

    if "$RUNSC" --root "$ROOT" start "$id" >>"$log" 2>&1; then
        rc=0
    else
        rc=$?
    fi

    stamp_us
    start_end="$REPLY"
    start_us=$((start_end - start_start))

    if (( rc != 0 )); then
        echo "FAILED: start for $id, rc=$rc; log=$log"
        cat "$log"
        return 1
    fi

    # Readiness: completion of the first successful exec /bin/true.
    while :; do
        stamp_us
        true_start="$REPLY"

        ready_attempts=$((ready_attempts + 1))

        if "$RUNSC" --root "$ROOT" exec "$id" /bin/true \
            >>"$log" 2>&1; then
            rc=0
        else
            rc=$?
        fi

        stamp_us
        true_end="$REPLY"


        if (( rc == 0 )); then
            break
        fi

        if (( true_end - start_start >= READINESS_TIMEOUT_US )); then
            echo "FAILED: readiness timeout for $id"
            cat "$log"
            return 1
        fi

        sleep 0.05
    done

    true_us=$((true_end - true_start))
    ready_lag=$((true_end - start_start))
    create_to_first_exec=$((true_end - create_start))

    stamp_us
    py_start="$REPLY"

    if "$RUNSC" --root "$ROOT" exec "$id" \
        /usr/local/bin/python3 -c 'print("isolane-bench-ok")' \
        >"$py_file" 2>&1; then
        rc=0
    else
        rc=$?
    fi

    stamp_us
    py_end="$REPLY"
    py_us=$((py_end - py_start))

    if (( rc != 0 )); then
        echo "FAILED: Python exec for $id, rc=$rc"
        cat "$py_file"
        return 1
    fi

    python_output="$(<"$py_file")"
    if [[ "$python_output" != "$PY_EXPECTED" ]]; then
        echo "FAILED: Python output mismatch for $id"
        echo "Expected: $PY_EXPECTED"
        echo "Received: $python_output"
        return 1
    fi

    stamp_us
    term_start="$REPLY"

    if "$RUNSC" --root "$ROOT" kill "$id" TERM >>"$log" 2>&1; then
        rc=0
    else
        rc=$?
    fi

    stamp_us
    term_end="$REPLY"
    term_us=$((term_end - term_start))

    if (( rc != 0 )); then
        echo "FAILED: TERM for $id, rc=$rc"
        cat "$log"
        return 1
    fi

    stamp_us
    wait_start="$REPLY"

    if timeout --signal=TERM --kill-after=1s "$WAIT_SECONDS" \
        "$RUNSC" --root "$ROOT" wait "$id" >>"$log" 2>&1; then
        wait_rc=0
    else
        wait_rc=$?
    fi

    stamp_us
    wait_end="$REPLY"
    wait_us=$((wait_end - wait_start))

    if poll_stopped "$id"; then
        status="stopped"
    else
        state_status "$id" || {
            echo "FAILED: cannot read state after TERM for $id"
            cat "$log"
            return 1
        }
        status="$REPLY"
    fi

    if [[ "$status" != "stopped" ]]; then
        fallback=1
        outcome="KILL_FALLBACK"

        stamp_us
        kill_start="$REPLY"

        if "$RUNSC" --root "$ROOT" kill "$id" KILL >>"$log" 2>&1; then
            rc=0
        else
            rc=$?
        fi

        stamp_us
        kill_end="$REPLY"
        kill_us=$((kill_end - kill_start))

        stamp_us
        wait2_start="$REPLY"

        if timeout --signal=TERM --kill-after=1s "$WAIT_SECONDS" \
            "$RUNSC" --root "$ROOT" wait "$id" >>"$log" 2>&1; then
            :
        else
            echo "Second runsc wait returned non-zero" >>"$log"
        fi

        stamp_us
        wait2_end="$REPLY"
        wait2_us=$((wait2_end - wait2_start))

        if poll_stopped "$id"; then
            status="stopped"
        else
            echo "FAILED: $id did not reach stopped after KILL"
            cat "$log"
            return 1
        fi
    fi

    stamp_us
    stopped_at="$REPLY"
    term_to_stopped=$((stopped_at - term_start))

    stamp_us
    delete_start="$REPLY"

    if "$RUNSC" --root "$ROOT" delete "$id" >>"$log" 2>&1; then
        rc=0
    else
        rc=$?
    fi

    stamp_us
    delete_end="$REPLY"
    delete_us=$((delete_end - delete_start))

    if (( rc != 0 )); then
        echo "FAILED: delete for $id, rc=$rc"
        cat "$log"
        return 1
    fi

    stamp_us
    total_end="$REPLY"

    local total_us=$((total_end - total_start))

    ACTIVE_ID=""

    # Exactly 40 CSV fields, in header order.
    printf '%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,'\
'%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,'\
'%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,'\
'%s,%s,%s,%s,%s,%s,%s,%s,%s,%s\n' \
        "$kind" "$cycle" "$id" "$total_start" \
        "$create_start" "$create_end" "$create_us" \
        "$start_start" "$start_end" "$start_us" \
        "$true_start" "$true_end" "$true_us" "$ready_lag" \
        "$create_to_first_exec" "$ready_attempts" \
        "$py_start" "$py_end" "$py_us" \
        "$term_start" "$term_end" "$term_us" \
        "$wait_start" "$wait_end" "$wait_us" "$wait_rc" \
        "$fallback" "$kill_start" "$kill_end" "$kill_us" \
        "$wait2_start" "$wait2_end" "$wait2_us" \
        "$term_to_stopped" \
        "$delete_start" "$delete_end" "$delete_us" \
        "$total_end" "$total_us" "$outcome" >>"$CSV" || return 1

    echo "Completed $kind cycle $cycle: ${total_us} us; $outcome"

    G_CREATE_US="$create_us"
    G_CREATE_TO_FIRST_EXEC_US="$create_to_first_exec"
    G_START_US="$start_us"
    G_EXEC_TRUE_US="$true_us"
    G_READY_LAG_US="$ready_lag"
    G_EXEC_PYTHON_US="$py_us"
    G_TERM_US="$term_us"
    G_WAIT_US="$wait_us"
    G_TERM_TO_STOPPED_US="$term_to_stopped"
    G_DELETE_US="$delete_us"
    G_FULL_CYCLE_US="$total_us"
    G_FALLBACK="$fallback"
}

# ---------- Warm-up cycle ----------

if ! run_cycle warmup 000 cycle-000; then
    echo "Warm-up failed; stopping."
    exit 1
fi

# ---------- Twenty measured cycles ----------

for ((i=1; i<=N; i++)); do
    printf -v cycle '%03d' "$i"
    id="cycle-$cycle"

    if ! run_cycle measured "$cycle" "$id"; then
        echo "Measured cycle $cycle failed; stopping."
        exit 1
    fi

    CREATE_US+=("$G_CREATE_US")
    CREATE_TO_FIRST_EXEC_US+=("$G_CREATE_TO_FIRST_EXEC_US")
    START_US+=("$G_START_US")
    EXEC_TRUE_US+=("$G_EXEC_TRUE_US")
    READY_LAG_US+=("$G_READY_LAG_US")
    EXEC_PYTHON_US+=("$G_EXEC_PYTHON_US")
    TERM_US+=("$G_TERM_US")
    WAIT_US+=("$G_WAIT_US")
    DELETE_US+=("$G_DELETE_US")
    FULL_CYCLE_US+=("$G_FULL_CYCLE_US")

    if (( G_FALLBACK == 0 )); then
        TERM_TO_STOPPED_US+=("$G_TERM_TO_STOPPED_US")
    else
        TERM_TO_STOPPED_FALLBACK_US+=("$G_TERM_TO_STOPPED_US")
        KILL_FALLBACK_COUNT=$((KILL_FALLBACK_COUNT + 1))
    fi
done

# ---------- Final leak checks ----------

sleep 0.2

list_after="$("$RUNSC" --root "$ROOT" list)" || {
    echo "ERROR: final runsc list failed"
    exit 2
}

active_after="$(awk 'NR > 1 && NF { n++ } END { print n+0 }' \
    <<<"$list_after")"

SENTRY_AFTER="$(process_count '[r]unsc-sandbox')"
PARKING_AFTER="$(process_count '[r]unsc-fd-parking')"
ROOT_ENTRIES_AFTER="$(root_entries)" || exit 2
CGROUP_DIRS_AFTER="$(cgroup_dirs)" || exit 2

leak_check_ok=1

if (( active_after != 0 )); then
    echo "LEAK: runsc list has $active_after entries"
    printf '%s\n' "$list_after"
    leak_check_ok=0
fi

if [[ "$SENTRY_AFTER" != "$SENTRY_BEFORE" ]]; then
    echo "LEAK: Sentry count changed: $SENTRY_BEFORE -> $SENTRY_AFTER"
    leak_check_ok=0
fi

if [[ "$PARKING_AFTER" != "$PARKING_BEFORE" ]]; then
    echo "LEAK: FD-parking count changed: $PARKING_BEFORE -> $PARKING_AFTER"
    leak_check_ok=0
fi

if [[ "$ROOT_ENTRIES_AFTER" != "$ROOT_ENTRIES_BEFORE" ]]; then
    echo "LEAK: runtime-root entries changed"
    echo "Before:"
    printf '%s\n' "$ROOT_ENTRIES_BEFORE"
    echo "After:"
    printf '%s\n' "$ROOT_ENTRIES_AFTER"
    leak_check_ok=0
fi

if [[ -n "$CGROUP_DIRS_AFTER" ]]; then
    echo "LEAK: benchmark cgroup directories remain:"
    printf '%s\n' "$CGROUP_DIRS_AFTER"
    leak_check_ok=0
fi

if (( leak_check_ok == 1 )); then
    echo "LEAK CHECK: PASS"
    echo "Persistent null-netns is excluded from runtime-root comparison."
else
    echo "LEAK CHECK: FAIL"
fi

print_summary

if (( leak_check_ok != 1 )); then
    exit 2
fi

echo "CSV: $CSV"
echo "Metadata: $META"
echo "Logs: $LOG_DIR"
