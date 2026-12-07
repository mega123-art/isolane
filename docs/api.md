# Isolane — API admission and transport (Phase 01)

This records D-13 and D-14. It is the contract Unit 3's protobuf and Unit 4's
identity layer must implement.

Phase 1 RPCs: `Create`, `List`, `Exec`, `PutFile`, `GetFile`, `Delete`, `Watch`,
`Usage`. `List` is tenant-filtered and excludes Gone sandboxes. `Sleep` and
`Wake` are deferred to Phase 7.

## 1. Create and admission (D-13)

`Create` is **asynchronous**. The API does not wait for a runtime.

- An accepted request returns the `sandbox_id` and public state `Pending`
  immediately.
- The Pending record is durable and survives a daemon restart.
- `Watch` is the readiness signal. `Running` means backend readiness was
  verified, not that the request was accepted.

Admission in Phase 1 is **reject-immediately**:

- Create checks operator capacity before persisting anything.
- If capacity is available, the Pending record is persisted and the worker moves
  it through `Pending → Creating → Running` or `Failed`.
- If capacity is unavailable, Create returns `RESOURCE_EXHAUSTED` and **creates
  no sandbox row**.
- There is no queue, no queue position, and no public queueing state.
- Phase 1 enforcement is a coarse, persisted `max_sandboxes` count checked
  against the sandbox table. It is not a memory/CPU reservation ledger. Phase 02
  replaces the count with the atomic reservation ledger and owns the admission
  race test.

Failure rules:

- Runtime creation failure → `Failed` with a recorded reason.
- Daemon crash during creation → the reconciler inspects host state and follows
  the existing adoption, cleanup, and unknown-resource rules. A normal daemon
  restart is not automatically `Lost`.

### Deferred to Phase 08: bounded admission queue

The durable, bounded, priority queue is a Phase 08 item (scheduling under memory
pressure), not Phase 1. When it lands:

- priority is assigned or authorized by operator/tenant policy, never by the
  client; same priority is FIFO;
- the queue has a configured maximum size and per-entry expiry;
- queue full → `RESOURCE_EXHAUSTED`, no row;
- expiry → `Pending → Failed` via `AdmissionExpired`, with a recorded reason;
- queue position and priority stay internal metadata, not `SandboxState`
  variants.

Deferring it keeps Phase 1 from depending on admission accounting before the
limits and pressure work exists.

## 2. Transport and authentication (D-14)

- Transport: a Unix domain socket owned by the daemon.
- Authentication: `SO_PEERCRED` on the accepted connection — uid, gid, and pid
  are supplied by the kernel.
- Authorization: an operator-configured **uid → tenant** mapping. The daemon
  derives the tenant from the kernel's answer.
- A request never carries a tenant identity. A `tenant_id` field on the wire is
  a bug, not a convenience.
- No bearer tokens in Phase 1.
- Unmapped uids are denied. The uid map is the authority; socket permissions
  restrict who can connect where practical, but they are not the tenant check.
- The daemon runs as root in Phase 1 (D-01). Root is in the TCB, not a bypass:
  a root client still has to map to a tenant like any other uid.
- The Phase 3 privileged-helper socket accepts only the daemon's uid and applies
  its own peer check.

### Cross-tenant test setup

The denial matrix needs **two principals**, so Phase 1 uses two Linux users on
the HP:

- the development user (uid 1000), mapped to tenant A;
- a second user, for example `tenantb`, created with `sudo useradd`, mapped to
  tenant B.

The socket must be reachable by both mapped users — either a dedicated group
with mode `0660` or a mode that permits connect while the uid map rejects
everyone unmapped. Run `isolanectl` as each user and execute the full matrix:
create, exec, watch, read file, upload, delete, and secret reference, plus the
list endpoint.

## 3. Error mapping (Phase 1 subset)

| Condition | API result |
|---|---|
| Capacity unavailable at Create (Phase 1) | `RESOURCE_EXHAUSTED`, no sandbox row |
| Queue full (Phase 08) | `RESOURCE_EXHAUSTED`, no sandbox row |
| Queued entry expired (Phase 08) | sandbox `Failed`, `AdmissionExpired` reason |
| Invalid identifier, digest, hostname, zero limit/duration | `INVALID_ARGUMENT` with the field name |
| Explicit disk zero, empty idempotency key, missing artifact oneof, generation zero | `INVALID_ARGUMENT` with the field name |
| Non-zero disk quota request (Phase 1) | `FAILED_PRECONDITION`; the domain value is valid but Phase 1 cannot enforce it |
| Non-empty idempotency key (Phase 1) | `UNIMPLEMENTED`; never silently ignored |
| Missing `SandboxResponse.effective_trust` | rejected; a server must always populate it |
| Watch requested after a garbage-collected sequence | `OUT_OF_RANGE` with the earliest retained sequence in `WatchOutOfRange` |
| List `page_size` above 100 | `INVALID_ARGUMENT` with the field name |
| Unsupported capability (for example GPU in v1) | `FAILED_PRECONDITION` or `UNIMPLEMENTED` — decided with the classifier |
| Unmapped uid | connection denied before a request is parsed |
| Another tenant's sandbox | `NOT_FOUND` (chosen in Unit 4; rationale recorded there) |

## 4. Revisit triggers

- Remote API access: introduce token or mTLS authentication and re-authenticate
  every connection; never expose the Phase 1 socket beyond the host.
- Multiple daemons or a control plane: peer credentials stop being sufficient
  for cross-node identity.
- More than one tenant per uid: the uid map is no longer a tenant boundary.

## 5. Wire contract

The complete Protobuf schema, field numbers, conversion rules, framing limits,
and PATH behavior are recorded in `proto-contract.md`. That document is the
binding contract for the generated `isolane.v1` service.
