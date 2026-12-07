# Isolane — Phase 1 Protobuf contract

This is the checked-in Unit 3 contract. It follows the approved revised contract
table, with the later approved corrections recorded explicitly below. The schema
is `crates/isolane-proto/proto/isolane/v1/isolane.proto`; wire/domain conversion
is `isolaned::conversion`.

The daemon, backend runtime, and streaming handlers are later units. This
document and the conversion tests define the contract they must implement.

## 1. Package and service

- Package: `isolane.v1`.
- Service `Isolane`: `Create`, `List`, `Exec`, `PutFile`, `GetFile`, `Delete`,
  `Watch`, `Usage`.
- `Sleep` and `Wake` are not in Phase 1 (Phase 7).
- No request contains a tenant field. The tenant comes from the authenticated
  principal.
- No message contains a host path, PID, container ID, cgroup path, socket path,
  bundle path, rootfs path, or network-namespace name.

## 2. Explicit corrections to the approved table

| Field | Approved correction |
|---|---|
| `ResourceLimits.cpu_millicores`, `memory_bytes` | Optional scalar presence; both are required in Phase 1, and supplied zero is invalid. |
| `ResourceLimits.disk_bytes` | Optional. Absent means no client-requested quota; explicit zero is invalid; non-zero is valid domain but `FAILED_PRECONDITION` in Phase 1. |
| `CreateRequest.idempotency_key` | Optional. Absent means no guarantee; empty is invalid; at most 128 bytes; non-empty is `UNIMPLEMENTED` in Phase 1, never ignored. |
| `WorkloadSpec.declared_trust` | Optional. Absent means `UNTRUSTED`; present `UNSPECIFIED` or unknown is invalid. |
| `WorkloadSpec.needs` | Duplicate values are rejected, not collapsed. |
| `WorkloadSpec.ttl`, `idle_sleep_after` | Absent means the operator policy default. It never means "no TTL" or "never sleep". |
| `SandboxResponse.effective_trust` | Required server-computed value. Omitted or `UNSPECIFIED` is invalid. |
| `SandboxResponse.created_at` | Optional in Phase 1. Absence means no timestamp has been recorded yet; it is not malformed. |
| `ExecRequest.stdin_eof` | Removed. Bidi half-close is the only stdin EOF signal. Field 3 and the name are reserved. |
| `ExecStart.env` | Repeated `EnvVar` rather than a map, for deterministic ordering and duplicate detection. Empty or duplicate names, NUL bytes, and a total larger than 64 KiB are rejected. |
| `ExecCompleted.truncated` | Present. Reaching the output cap is not an error; the server truncates, drains, and reports the real status. |
| `PutFileStart.expected_size` | Present. Checked against the transfer limit before the first byte. Absent still enforces the limit while streaming. |
| `UsageRequest.from`, `to` | Optional endpoints: absent `from` means creation, absent `to` means now. The server clamps endpoints to those bounds; a supplied span longer than 30 days is rejected. |
| `UsageResponse` | Uses the approved awake/CPU/memory/disk fields, `sample_count`, and `partial`. |
| `List` | Present: tenant-filtered, keyset-paginated, default 50, maximum 100, Gone excluded. |

## 3. Field numbers

These are the approved v1 numbers. The earlier unapproved draft used a different
layout; no client had been generated, so this approved table is the explicit
pre-freeze baseline. Removed numbers/names are reserved.

| Message | Fields |
|---|---|
| `SandboxRef` | `sandbox_id=1`, `generation=2` |
| `CreateRequest` | `idempotency_key=1` (optional), `spec=2` |
| `SandboxResponse` | `sandbox_id=1`, `generation=2`, `state=3`, `backend=4`, `version=5`, `created_at=6` (optional Phase 1), `effective_trust=7` (optional presence, required semantics), `pinned=8` |
| `WorkloadSpec` | `resources=1`, `image=2` / `wasm_module=3` (artifact oneof), `declared_trust=4` (optional), `needs=5`, `needs_gpu=6`, `hostname=7` (optional), `ttl=8`, `idle_sleep_after=9` |
| `OciImage`, `WasmModule` | `digest=1` |
| `ResourceLimits` | `cpu_millicores=1` (optional), `memory_bytes=2` (optional), `disk_bytes=3` (optional) |
| `ListRequest` | `page_size=1`, `page_token=2` |
| `SandboxSummary` | `sandbox_id=1`, `generation=2`, `state=3`, `backend=4`, `version=5`, `created_at=6` (optional), `pinned=7` |
| `ListResponse` | `sandboxes=1`, `next_page_token=2` |
| `DeleteRequest` | `sandbox=1` |
| `DeleteResponse` | no fields; success means Gone |
| `EnvVar` | `name=1`, `value=2` |
| `ExecStart` | `sandbox=1`, `argv=2`, `env=3`, `working_directory=4` (optional) |
| `ExecRequest` | `start=1`, `stdin_chunk=2`; `3` and `stdin_eof` reserved |
| `ExecStarted` | no fields |
| `ExecCompleted` | `exit_code=1` / `signal=2` (status oneof), `truncated=3` |
| `ExecResponse` | `started=1`, `stdout_chunk=2`, `stderr_chunk=3`, `completed=4` |
| `PutFileStart` | `sandbox=1`, `path=2`, `expected_size=3` (optional) |
| `PutFileRequest` | `start=1`, `chunk=2` |
| `PutFileResponse` | `bytes_written=1` |
| `GetFileRequest` | `sandbox=1`, `path=2` |
| `GetFileMetadata` | `size_bytes=1` |
| `GetFileResponse` | `metadata=1`, `chunk=2` |
| `WatchRequest` | `sandbox=1`, `after_sequence=2` |
| `SandboxEvent` | `sequence=1`, `previous_state=2`, `current_state=3`, `occurred_at=4`, `reason=5`, `init_exit=6` |
| `InitExit` | `exit_code=1` / `signal=2` / `unavailable=3` |
| `UsageRequest` | `sandbox=1`, `from=2`, `to=3` |
| `UsageResponse` | `window_start=1`, `window_end=2`, `awake_seconds=3`, `cpu_usage_usec=4`, `memory_avg_bytes=5`, `memory_peak_bytes=6`, `disk_read_bytes=7`, `disk_write_bytes=8`, `sample_count=9`, `partial=10` |
| `WatchOutOfRange` | `requested_after_sequence=1`, `earliest_available_sequence=2` |
| `ErrorDetail` | `code=1`, `stage=2`, `field=3`, `message=4`, `watch_out_of_range=5` |

Enums: `SandboxState` 0–8, `TrustLevel` 0–3, `WorkloadNeed` 0–3,
`BackendType` 0–3, `ErrorStage` 0–3, `ErrorCode` 0–8 (including
`ERROR_CODE_OUT_OF_RANGE=8`).

## 4. Identity and List

Every request targeting an existing sandbox uses `SandboxRef`. `generation` is
greater than zero and zero never means "latest". `SandboxResponse` and
`SandboxSummary` expose `sandbox_id` and `generation` separately, matching the
approved table.

`List` is tenant-scoped from the authenticated principal. `page_size = 0` means
50; the maximum is 100. `page_token` is opaque and tenant-bound. Gone sandboxes
are excluded. The response carries `SandboxSummary` entries, not full specs.
`created_at` is advisory for display; keyset pagination uses the store-side
`(created_seq DESC, sandbox_id ASC)` order, not `created_at`, so clock jumps
cannot skip or duplicate entries. The token encodes the last returned
`(created_seq, sandbox_id)` pair.

## 5. Workload and Create

`WorkloadSpec.resources` is required. The artifact is a oneof over `image` and
`wasm_module`; neither present is invalid. `declared_trust` absent means
`UNTRUSTED`; present `UNSPECIFIED` is invalid. `needs` rejects unknown,
`UNSPECIFIED`, and duplicate values. `needs_gpu` is explicit. `hostname` is
optional and canonical-form validated. `ttl` and `idle_sleep_after` are optional
and strictly positive when present.

`ResourceLimits.cpu_millicores` and `memory_bytes` are optional scalars for
presence, but Phase 1 requires both; supplied zero is invalid. `disk_bytes` is
truly optional; explicit zero is invalid; non-zero is a valid domain value but
Phase 1 returns `FAILED_PRECONDITION`.

`CreateRequest.spec` is required. `idempotency_key` is optional; empty is
invalid; more than 128 bytes is invalid; non-empty is `UNIMPLEMENTED` in
Phase 1. It is never silently dropped. The Phase 1 CLI does not generate or send
idempotency keys.

## 6. Sandbox response and Delete

`SandboxResponse` carries `sandbox_id`, `generation`, `state`, `backend`,
`version`, optional `created_at`, required `effective_trust`, and read-only
`pinned`. `backend` is always assigned before Create is accepted; conversion
rejects it when missing or unknown. `created_at` may be absent in Phase 1; when
present it is validated.

`DeleteResponse` is empty. A successful Delete has already reached Gone by the
time the response returns.

## 7. Exec

`ExecRequest` is a oneof over `ExecStart` and `stdin_chunk`. `stdin_eof` is
removed and field 3/name are reserved. The client half-closes its send side to
signal EOF; no data follows.

`ExecStart` requires a `SandboxRef`, non-empty `argv`, a non-empty `argv[0]`,
and no NUL bytes. `env` is repeated for deterministic ordering; empty names,
duplicate names, NUL bytes, and an environment larger than 64 KiB are rejected.
`working_directory`, when present, must be sandbox-relative, non-empty, NUL-free,
and must not contain `..`. Absent `working_directory` uses `/` in Phase 1; there
is no image configuration.
Resolution happens inside the sandbox.

`ExecCompleted` carries exactly one of exit code (0–255) or signal (1–64), plus
`truncated`. Reaching the shared output cap truncates forwarding, marks
`truncated = true`, keeps draining/discarding, and still reports the child's
real status. Cap reaching is not an error path.

Ordering is enforced by the streaming handler: exactly one `ExecStart` first,
stdin only after it, no data after half-close, then started/output/completed.
`ExecSequencer` enforces this in the conversion layer with tests; Unit 7 wires it
to the transport. A request stream that ends before any frame is rejected by
`finish()`/`started()`, so the handler cannot confuse “no start” with “done”.
A runtime failure after `ExecStarted` is a gRPC error; it does not fabricate a
child signal. An independent wall-clock timeout may terminate Exec; output
truncation alone never kills the child.

## 8. File transfer

`PutFileStart` requires a `SandboxRef`, a sandbox-relative path, and an optional
`expected_size`. If `expected_size` exceeds the transfer limit, the request is
rejected before the first byte. If absent, the limit is still enforced while
streaming. Chunks are non-empty and at most 64 KiB. `PutFileResponse` reports
`bytes_written`. `PutFileSequencer` enforces start-first/exactly-once, counts
every chunk against the 1 GiB limit, and rejects an over-limit chunk even when
`expected_size` is absent. If `expected_size` is present, the final byte count
must match it; a short or long stream is rejected and never published.
`finish()` rejects a stream that ended before the start frame or with a size
mismatch.

`GetFileRequest` uses a `SandboxRef` and sandbox-relative path. The first
response frame is `GetFileMetadata` with `size_bytes`; chunks follow, non-empty
and at most 64 KiB. `GetFileSequencer` enforces metadata-first/exactly-once and
`finish()` rejects an empty response stream. Directories, symlinks, missing
files, and oversized files are errors, not successful truncated streams. GetFile
is a best-effort copy, not a point-in-time snapshot.

Path traversal, symlink escape, and publication are Unit 7 implementation
requirements; the schema alone does not solve them.

## 9. Watch

`WatchRequest` carries a `SandboxRef` and `after_sequence`. Zero starts from the
first retained event. If the sequence is no longer retained, return
`ERROR_CODE_OUT_OF_RANGE` with `WatchOutOfRange` carrying
`earliest_available_sequence`.

The first creation event has `previous_state = SANDBOX_STATE_UNSPECIFIED`,
meaning there was no previous state. Every later event must name a previous
state. Conversion represents the first case as `Option::None`. The current state
is never `UNSPECIFIED`.

`reason` is descriptive, capped at 256 bytes, and redacted by the server.
Clients must not branch on it.

`SandboxEvent.detail` is additive field 6 and carries `InitExit`. A clean exit is
`ExitCode(0)`, not absence. `unavailable` means the status could not be observed
and no status is fabricated.

`WatchOutOfRange` carries `ERROR_CODE_OUT_OF_RANGE` with stage
`ERROR_STAGE_CAPABILITY`. The stage describes the three-stage error pipeline
(replay availability is a server-side precondition); the code remains
`OUT_OF_RANGE` as approved.

## 10. Usage

`UsageRequest.from` is absent for "since creation"; `to` is absent for "now".
Either endpoint may be supplied alone. The server clamps endpoints to creation
and now. When both are present, `from` must be strictly earlier than `to`, and
the span must not exceed 30 days.

`UsageResponse` uses the approved fields: `window_start`, `window_end`,
`awake_seconds`, `cpu_usage_usec`, `memory_avg_bytes`, `memory_peak_bytes`,
`disk_read_bytes`, `disk_write_bytes`, `sample_count`, `partial`. Metric fields
are optional because absent means no valid samples; it is not reported as zero.
`partial = true` means expected samples are missing. `awake_seconds` excludes
Pending, Creating, Terminating, and Sleeping periods.

## 11. Capability and error stages

Conversion is limited to input correctness. The three stages remain separate:

| Stage | Rust type | Typical code |
|---|---|---|
| Conversion | `ConversionError` | `INVALID_ARGUMENT` |
| Capability | `UnsupportedError` | `FAILED_PRECONDITION` or `UNIMPLEMENTED` |
| Policy | `PolicyError` | `INTERNAL` for a missing server-computed trust value |

The Phase 1 capability pass runs before classification and rejects:

- a non-empty idempotency key (`UNIMPLEMENTED`);
- a non-zero disk quota (`FAILED_PRECONDITION`);
- a Wasm artifact (`FAILED_PRECONDITION`);
- any declared need (`FAILED_PRECONDITION`);
- `needs_gpu = true` (`FAILED_PRECONDITION`);
- a client-supplied `idle_sleep_after` (`FAILED_PRECONDITION`; Phase 1 has no
  checkpoint-capable backend);
- effective `Hostile` trust (`FAILED_PRECONDITION`).

`WorkloadNeed` is used by that pass; it is not dead.

## 12. Limits and compatibility

- Maximum Protobuf message: 4 MiB. `validate_message_size` is a conversion
  helper; Unit 8 must configure the tonic server's maximum decoding size and
  prove that a 5 MiB message fails before the handler. The schema alone does not
  enforce it.
- Exec/file chunks: 64 KiB; empty chunks rejected. The PutFile sequencer counts
  the total against 1 GiB, not just the declared `expected_size`.
- Exec output cap: 4 MiB shared between stdout and stderr; overflow truncates.
- File transfer maximum: 1 GiB in Phase 1.
- Exec environment maximum: 64 KiB.
- List default 50, maximum 100.
- Usage maximum 30 days.
- Add new fields; never renumber or reuse a released number. Removed numbers and
  names are reserved: `ExecRequest` field 3 and `stdin_eof`, and
  `PutFileResponse` fields 2 and 3.
- Enums reserve zero for `UNSPECIFIED`; unknown values are rejected with
  `TryFrom<i32>`.
- `SandboxEvent` fields 1–5 are unchanged; field 6 is additive, so an old v1
  client ignores it and still sees the transition.
