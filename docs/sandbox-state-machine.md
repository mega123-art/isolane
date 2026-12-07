# Isolane — Sandbox state machine (Phase 01)

This is the **domain** lifecycle: what Isolane records about a sandbox. It is not
the runtime's `created` / `running` / `stopped` lifecycle, which is measured in
`docs/lifecycle.md`. A runtime state is evidence; this state machine is the
committed record plus the operations that drive it.

Sources: roadmap §3.7, and the decisions recorded in
`../roadmap/sessions/PROGRESS.md` (D-12, D-16, sandbox identity).

## Diagram

```mermaid
flowchart TD
    P["Pending"] -->|"placement admits"| C["Creating"]
    P -->|"cancel wins CAS before worker claim"| G["Gone"]
    P -.->|"Phase 08 only: queued admission expires (AdmissionExpired)"| F["Failed"]

    C -->|"backend-neutral readiness verified"| R["Running"]
    C -->|"creation failure, or confirmed partial after daemon restart"| F
    C -->|"cancel after worker claim"| T["Terminating"]
    C -->|"host reboot, or runtime genuinely unobservable"| L["Lost"]

    R -->|"confirmed runtime crash"| F
    R -->|"host reboot, or runtime genuinely unobservable"| L
    R -->|"delete or TTL"| T

    R -.-> CP["Internal operation: Checkpointing"]
    CP -->|"checkpoint Ready: committed transition R to S"| S["Sleeping"]
    CP -.->|"failure; runtime healthy"| R

    S -.-> W["Internal operation: Waking"]
    W -->|"restore and readiness verified: committed transition S to R"| R
    W -.->|"transient or admission failure; checkpoint valid"| S
    W -->|"checkpoint unusable"| F
    W -->|"delete: abort or reach a safe point"| T

    S -->|"delete or TTL"| T
    S -.->|"checkpoint unobservable after validation attempt"| L

    F -->|"cleanup required"| T

    L --> I["Reconciler investigation (operation)"]
    I -->|"runtime verified and adopted"| R
    I -->|"checkpoint validated: integrity, disk generation, compatibility"| S
    I -->|"confirmed unrecoverable"| F
    I -.->|"unknown: leave resources alone; retry investigation"| L

    T -->|"runtime, storage and checkpoint cleanup verified"| G

    R -.-> IDLE["Internal condition: Idle"]
    IDLE -.->|"exec updates last_activity_at; no version change"| R

    classDef op stroke-dasharray: 5 5,fill:#ffffff;
    classDef fault stroke-width:2.5px;
    class CP,W,I,IDLE op;
    class F,L fault;
```

Solid edges are committed state transitions. Dashed edges are operations,
conditions, or edges that are not reachable until a later phase. Dashed-border
nodes are not members of the public `SandboxState` enum.

## Public enum

`Pending`, `Creating`, `Running`, `Sleeping`, `Failed`, `Lost`, `Terminating`,
`Gone` — eight states. `Gone` is terminal.

`Idle` is a condition (`last_activity_at`), not a state. `Checkpointing`,
`Waking`, and reconciliation investigation are operations with their own state
and events; they are not public sandbox states.

## Committed transitions

The relation is over `(from_state, to_state, cause)`, not just state pairs.
`Cause` below is the exact `TransitionCause` variant accepted by
`isolane_core::transition_allowed`. No other variant authorizes that row.

| From | To | Cause | Driver | Precondition |
|---|---|---|---|---|
| Pending | Creating | `Admission` | worker | placement admits |
| Pending | Gone | `CancellationBeforeClaim` | client | cancel wins the CAS before a worker claims it |
| Pending | Failed | — | admission worker | **Phase 08 only**: durable queue expiry; Phase 1 rejects with `RESOURCE_EXHAUSTED` and creates no row |
| Creating | Running | `CreationWorkerReady` | worker | backend-neutral readiness verified (gVisor: first successful exec; Firecracker: agent handshake plus exec) |
| Creating | Failed | `CreationWorkerFailed` | worker | creation failure reported by the worker |
| Creating | Failed | `Reconciler(ConfirmedCreationFailure)` | reconciler | confirmed partial resources after a daemon restart |
| Creating | Terminating | `CancellationAfterClaim` | worker | cancel after the worker claimed it |
| Creating | Lost | `Reconciler(HostReboot)` or `Reconciler(RuntimeUnobservable)` | reconciler | host reboot, or the runtime is genuinely unobservable |
| Running | Sleeping | `Operation { phase: CheckpointReady, .. }` | checkpoint operation | backend `supports_checkpoint`, restore proven, idle re-checked at quiesce |
| Running | Failed | `RuntimeCrash` | reconciler | confirmed runtime crash |
| Running | Failed | `InitExited` | worker | PID 1 exited while Running (clean exit, non-zero exit, or signal termination) |
| Running | Lost | `Reconciler(HostReboot)` or `Reconciler(RuntimeUnobservable)` | reconciler | host reboot, or the runtime is genuinely unobservable |
| Running | Terminating | `DeleteRequested` or `TtlExpired` | client / GC | delete or TTL |
| Sleeping | Running | `Operation { phase: RestoreReady, .. }` | wake operation | checkpoint validated, admission succeeded, restore and readiness verified |
| Sleeping | Lost | `Reconciler(CheckpointUnobservableAfterValidation)` | reconciler | checkpoint unobservable after a validation attempt |
| Sleeping | Terminating | `DeleteRequested` or `TtlExpired` | client / GC | delete or TTL |
| Failed | Terminating | `CleanupRequested` | GC / reconciler | cleanup required |
| Lost | Running | `Reconciler(AdoptedRuntime)` | reconciler | runtime verified and adopted |
| Lost | Sleeping | `Reconciler(ValidatedCheckpoint)` | reconciler | checkpoint validated for integrity, disk generation, compatibility |
| Lost | Failed | `Reconciler(ConfirmedFailure)` | reconciler | confirmed unrecoverable |
| Terminating | Gone | `CleanupVerified` | worker / reconciler | runtime, storage, and checkpoint cleanup verified |

Reconciler causes are not interchangeable: each one authorizes exactly the row
that names it. In particular, `ConfirmedCreationFailure` (Creating → Failed)
is a different finding from `ConfirmedFailure` (Lost → Failed).

`TransitionCause::Api` is never legal for a committed transition. It exists so
an unqualified API request is rejected explicitly rather than accidentally
matching a legal cause.

Operation causes are authorized only when both the state pair and the phase
match: `Sleeping → Running` requires `RestoreReady`, `Running → Sleeping`
requires `CheckpointReady`, and neither phase authorizes any other pair. The
`operation_id` is carried and recorded, but tying it to a live operation record
is the operation state machine's job, which is not part of Unit 2.

Illegal by construction: any transition out of `Gone`, any self-transition,
`Sleeping → Running` without the wake operation, `Failed → Running`,
`Lost → Terminating` (investigation must classify it first), and
`Creating → Sleeping`.

## Invariants

- `version` increments only on a committed state change. Attempts and retries
  (`attempt_count`, `last_attempt_at`) do not change it.
- A new sandbox starts at `version` 0. A committed transition increments it by
  exactly one. A rejected transition, or a `u64` overflow of the counter, leaves
  both state and version unchanged.
- `generation` identifies one lifetime of a reused `SandboxId`. Stale requests
  and Watch filters carry `(SandboxId, generation)`; `version` is not a
  generation.
- `Running` means a backend readiness test succeeded, not that `start` returned.
- `Sleeping` is unreachable unless the backend reports `supports_checkpoint` and
  restore has been proven on it.
- `Terminating` owns the sandbox's checkpoint reference as well as its runtime
  and host resources, and remains a GC root until cleanup is verified.
- A `Sleeping` sandbox stays `Sleeping` across a host reboot while its checkpoint
  remains valid and observable.
- A client watching a sandbox sees the committed state stay `Sleeping` during a
  restore, plus an operation event (`Restoring`, with operation id and sequence).
  It sees the committed `Sleeping → Running` transition only when readiness
  succeeds.

## Decisions recorded during the Unit 2 repair

1. **Transition signature is cause-aware.** `can_transition(from, to, cause)`
   with an explicit `TransitionCause` was chosen over a two-argument predicate
   with the wake rule in the daemon. The two shapes are not interchangeable, and
   the cause-aware form keeps operation completion and reconciler findings from
   being guessed at by callers. This resolves the earlier open question.
2. **TTL expiry has its own cause.** `TtlExpired` is accepted only for
   `Running → Terminating` and `Sleeping → Terminating`. Folding TTL into
   `DeleteRequested` would erase why teardown started.
3. **Reconciler-confirmed creation failure is distinct.** Creating → Failed
   accepts `Reconciler(ConfirmedCreationFailure)`, which is a different finding
   from `Reconciler(ConfirmedFailure)` for Lost → Failed. Only the documented
   finding authorizes each row.
4. **`Api` is never legal.** A request must say *why* the transition is
   authorized. `Api` is the unqualified case the table rejects.
5. **`Pending → Failed` is deferred to Phase 08.** Phase 1 rejects immediately
   with `RESOURCE_EXHAUSTED` when capacity is unavailable and creates no sandbox
   row. The durable, bounded, priority admission queue — with expiry and the
   `AdmissionExpired` cause — is a Phase 08 item; see `phase-08.md`. Queue
   position and priority will be internal metadata, not lifecycle states.
6. **Init exit is its own cause.** `Running → Failed` accepts `InitExited` when
   PID 1 exits, whether cleanly, with a non-zero status, or by signal
   termination. It is distinct from `RuntimeCrash`, which records a crash
   observed by the runtime/reconciler. The typed status is event detail
   (`InitExit`: exit code, signal, or unavailable), not a transition cause, so a
   sandbox never remains `Running` after PID 1 exits and no exit code or signal
   is fabricated when it could not be observed.

Domain type rules (identifier grammar, version semantics, trust policy,
workload timing) are recorded in `docs/domain-model.md`. API admission and
transport are recorded in `docs/api.md`.

## Open

- `Sleeping → Failed` for a checkpoint found corrupt by a background scrub is
  deferred to Phase 7. Until then, corruption is discovered at wake
  (`Waking → Failed`).
- The bounded admission queue and `Pending → Failed` via `AdmissionExpired` are
  deferred to Phase 08. Phase 1 Create is still asynchronous but rejects
  immediately when capacity is unavailable.
