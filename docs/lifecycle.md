# Isolane — Sandbox Lifecycle

## 1. Purpose

This document records the observed lifecycle behavior of the OCI sandbox runtime using gVisor `runsc`.

The **domain** lifecycle — the states Isolane records, including `Pending`, `Failed` and `Lost` — is separate and lives in `docs/sandbox-state-machine.md`.

The lifecycle distinguishes successful transitions from operations refused by the runtime. It also records timing and cleanup behavior relevant to the Phase 1 daemon design.

## 2. Lifecycle diagram

```mermaid
stateDiagram-v2
    [*] --> Absent

    Absent --> Created: create
    Created --> Running: start
    Created --> Absent: delete

    Running --> Stopped: kill TERM / init exits
    Running --> Absent: delete --force

    Stopped --> Absent: delete

    Created --> Created: exec refused
    Running --> Running: delete refused without --force
    Absent --> Absent: delete refused
```

`delete --force` is available while running, but it skips the normal stop-and-wait sequence. It should not be the normal teardown path.

Runtime `Stopped` is not a domain state. When PID 1 exits while the sandbox is `Running` — cleanly, with a non-zero status, or by signal termination — the domain commits `Running → Failed` with `TransitionCause::InitExited`. That cause is distinct from `RuntimeCrash`. The typed `InitExit` detail records the exit code, signal, or unavailable status. Phase 1 uses the fixed init `/bin/sleep infinity`; see `docs/phase1-runtime-contract.md` and `docs/proto-contract.md`.

## 3. Observed legal and refused operations

| Current state | Operation | Observed result |
|---|---|---|
| Absent | `create` | Legal; transitions to `created` |
| Created | `start` | Legal; transitions to `running` |
| Created | `exec` | Refused |
| Created | `delete` | Legal; removes the created sandbox |
| Running | `exec` | Legal |
| Running | `delete` without `--force` | Refused |
| Running | `kill TERM` | Legal; stops the init process |
| Running | `delete --force` | Available; skips normal wait/stop sequence |
| Stopped | `delete` | Legal; removes the sandbox |
| Absent | `delete` | Refused; sandbox does not exist |

Normal teardown is:

`kill` → poll `state` until `stopped` → `delete`

Do not rely on post-kill `runsc wait` to establish stopped state. In the 100-cycle benchmark, `runsc wait` returned exit code 128 on all 101 cycles because the sandbox had already stopped and its exit status was unavailable. The harness establishes stopped state by polling `runsc state`.

Do not use `delete --force` as the normal teardown path because it can conceal lifecycle and cleanup bugs.

## 4. State and exec readiness observations

A follow-up probe created and started a sandbox, then checked `runsc state` and attempted `exec /bin/true`.

On the first observation iteration:
- `runsc state` reported `running`.
- `exec /bin/true` succeeded.
- The recorded observation timestamps were approximately 25.84 ms apart, with the state observation first.

This was one probe, not proof of a universal ordering. The timestamps represent observation times, not the exact internal runtime transition.

## 5. Wait behavior

In the 100-cycle benchmark, `runsc wait` returned exit code 128 on all 101 cycles, including the warm-up cycle, after the sandbox had been killed.

The runtime reported that the sandbox was no longer running and its exit status was unavailable.

Design implication: a daemon cannot rely on a post-kill `wait` result to recover how the workload exited. If workload exit status is required, the daemon must capture it before or through a different lifecycle mechanism.

## 6. Empty-rootfs behavior

An OCI bundle with an empty rootfs was accepted by `create` and reached state `created`.

`start` then failed because the configured executable `/bin/true` was absent.

This demonstrates deferred validation: successful creation does not guarantee that the configured process can start.

## 7. Cleanup and benchmark correctness

A successful lifecycle benchmark must verify cleanup as well as timing.

The benchmark should check:
- No unexpected sandboxes remain in `runsc list`.
- Runtime processes return to their expected baseline.
- Runtime directories return to their expected baseline, accounting for documented persistent entries.
- Benchmark-created cgroups do not remain after cleanup.

A fast cycle with unexplained leftover runtime directories is a failed benchmark, even if its timing results look good.

## 8. Phase 1 design implications

- Use `kill` → poll `state` until `stopped` → `delete` for normal teardown.
- Treat `delete --force` as an exceptional recovery path.
- Do not assume `create` validates that the workload executable exists.
- Do not rely on post-kill `wait` to recover the workload's exit status.
- Use idempotency keys and generation/fencing tokens so delayed requests cannot operate on a replacement sandbox after an ID is reused.
- Treat cleanup verification as part of benchmark correctness.