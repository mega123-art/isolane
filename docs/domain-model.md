# Isolane — Unit 2 domain model

This document records the rules enforced by `crates/isolane-core`. Every type in
that crate is constructed through a validating constructor, so an invalid value
cannot be represented in memory.

The lifecycle state machine is separate: see `sandbox-state-machine.md`.

## 1. Identifier grammar

`SandboxId`, `TenantId` and `OperationId` share **one** grammar:

- Non-empty.
- At most 128 bytes (`MAX_ID_LEN`).
- Only lowercase ASCII letters (`a`-`z`), digits (`0`-`9`) and hyphens (`-`).
- Must not begin with `-`.
- Must not end with `-`.
- Must not contain consecutive hyphens (`a--b`).

Because only ASCII is allowed, byte length equals character count.

This grammar was tightened during the Unit 2 review. The earlier validator only
checked the character set, so `--force` and `-h` were accepted; a leading hyphen
is now rejected. Trailing hyphens and consecutive hyphens were rejected at the
same time so the grammar names exactly one canonical slug form. The tightening
does not change any documented decision about what an ID identifies.

Rejecting a leading hyphen is **defense in depth**, not a substitute for correct
command construction. When a runtime command accepts a user-controlled ID as an
argument:

- Pass it as a separate argv value; never build a shell string by concatenation.
- Put `--` before positional values where the tool supports it.

`SandboxId::new("--force")` and `SandboxId::new("-h")` are rejected with
`ValidationError::InvalidId(IdViolation::LeadingHyphen)`.

`generation` is not part of the ID grammar: it is a `u64` stored beside the ID
and identifies one lifetime of that ID.

## 2. Resource limits

`CpuMillicores`, `MemoryBytes` and `DiskBytes` reject zero with
`ValidationError::ZeroResource(ResourceKind::{Cpu, Memory, Disk})`. The error
names the field, not a generic resource error.

CPU and memory are required. **Disk is optional**: `ResourceLimits::disk()`
returns `Option<DiskBytes>`.

- `None` means the client requested no disk quota.
- `Some(DiskBytes(n))` means the client requested that quota.
- `None` never means unlimited host disk access. Phase 1 must still enforce an
  operator-configured default or a fixed writable-layer bound independent of the
  request.
- A requested quota of zero is still invalid: the wire/domain converter must not
  turn an explicit `0` into `None`, and `DiskBytes::new(0)` rejects it.

Component types cannot be constructed with zero, so `ResourceLimits` cannot be
built from invalid components. Getters return the exact values supplied.

## 3. Artifact digests

`ArtifactDigest` accepts only canonical lowercase `sha256:` digests:

- The value must contain a `sha256:` prefix (`MissingPrefix` otherwise).
- Any other algorithm name is `UnsupportedAlgorithm`.
- The payload must be exactly 64 hexadecimal characters (`InvalidLength`).
- Uppercase hex and non-hex bytes are `InvalidCharacter`.

`WorkloadArtifact` exposes `digest()` for either artifact variant.

## 4. Hostname

`Hostname` represents **one** RFC 1123 label:

- 1 to 63 bytes.
- Lowercase ASCII letters, digits and internal hyphens.
- Must not begin or end with `-`.
- Dots are rejected; this type is not a fully-qualified name.
- A numeric-only label such as `42` is valid.

## 5. Declared versus effective trust

The client declares trust. Operator policy computes effective trust. A request
handler cannot pick the effective level directly.

At the wire boundary `declared_trust` is optional: absent means `UNTRUSTED`, and
an explicitly supplied `UNSPECIFIED` or unknown value is invalid. `D-12` records
the same rule.

```rust
let policy = TrustPolicy::require_at_least(TrustLevel::Untrusted);
let context = SecurityContext::evaluate(declared, policy);
```

- `TrustPolicy::preserve_declared()` keeps the declared level.
- `TrustPolicy::require_at_least(level)` never trusts a workload more than
  `level`, even if the client declares more trust.
- Policy can only strengthen requirements; it never weakens them.
- `SecurityContext::evaluate` is the only public constructor. There is no
  public `SecurityContext::new(declared, effective)`.

The invariant "effective trust is never weaker than declared trust" therefore
holds by construction. The test-only `from_parts` helper exercises the rejection
path (`ValidationError::WeakerEffectiveTrust`).

`TrustLevel` deliberately derives no `Ord`/`PartialOrd`: a public ordering would
make `effective > declared` read as "more trusted" when it means "less". Trust
comparisons happen inside policy through the rank, never at a call site.

Boundary: Unit 2 does not model policy selection or storage. The operator
chooses the `TrustPolicy`; a later unit is responsible for binding that choice to
configuration and authorization.

## 6. Workload specification

`WorkloadSpec::new` takes a `WorkloadSpecParams` struct with named fields, so the
two optional durations cannot be swapped positionally:

```rust
WorkloadSpecParams {
    artifact,
    limits,
    hostname,
    timing: WorkloadTiming {
        ttl: Some(Duration::from_secs(3600)),
        idle_sleep_after: Some(Duration::from_secs(300)),
    },
    security,
    needs,
    needs_gpu,
}
```

- `ttl`: total sandbox lifetime.
- `idle_sleep_after`: idle interval after which a running sandbox is
  checkpointed and put to sleep.

`needs` is a set. The wire converter rejects unknown and duplicate values rather
than silently collapsing them.

A zero duration is rejected with
`ValidationError::ZeroDuration(TimingField::{Ttl, IdleSleepAfter})`; the error
names the field, and the TTL is validated first. `None` means the client
supplied no value; operator policy supplies the default, and `None` never means
"no TTL" or "never sleep".

All fields have read-only getters: `artifact()`, `limits()`, `hostname()`,
`ttl()`, `idle_sleep_after()`, `security()`, `needs()`, `needs_gpu()`.

## 7. Sandbox aggregate

`Sandbox::new(id, generation, owner_tenant, spec)` requires a validated
`WorkloadSpec`. There is no constructor that creates a sandbox without a
workload, and `WorkloadSpec` has no public constructor that skips validation, so
an invalid spec cannot enter the aggregate.

Aggregate rules:

- Initial state is `Pending`; initial version is `0`.
- `generation` must be greater than zero (`SandboxError::InvalidGeneration`).
- `generation` and `owner_tenant` are immutable after construction; only
  getters exist.
- `spec()` exposes the unchanged workload specification.

### Sandbox references

`SandboxRef` is the validated `(SandboxId, generation)` pair used when targeting
an existing sandbox. `SandboxRef::new` rejects generation zero. `Sandbox::reference()`
returns the pair for the aggregate. A bare ID is not a sufficient wire target
because a later generation may reuse the ID.

### Version semantics

`version` tracks committed state changes within one generation lifetime.

| Event | State | Version |
|---|---|---|
| `Sandbox::new` | `Pending` | `0` |
| Successful `transition` | changes | `previous + 1` |
| Rejected transition | unchanged | unchanged |
| Version overflow | unchanged | unchanged (stays `u64::MAX`) |

The increment uses checked arithmetic. If the counter would overflow, the
sandbox returns `SandboxError::VersionExhausted` and changes nothing. The state
change and the version change are committed together after every check passes.

The only way to reach the overflow boundary in tests is the crate-private,
`#[cfg(test)]` helper `set_version_for_test`; there is no public setter.

## 8. Transition errors

There is one authoritative rule implementation, `transition_allowed`. The public
wrappers are:

- `can_transition(from, to, &cause) -> bool`
- `check_transition(from, to, &cause) -> Result<(), TransitionError>`

`TransitionError` preserves `from`, `to` and the cause, and implements `Display`
and `std::error::Error`. `SandboxError::IllegalTransition` wraps it and exposes
it through `Error::source`.

`Sandbox::transition` borrows the cause and returns a `CommittedTransition`
describing `from`, `to` and the new version. The caller still owns the cause and
can attach it to the lifecycle event for the accepted transition.

## 9. Error types

`ValidationError` implements `Display` and `std::error::Error`. Variants name the
failing field:

- `InvalidId(IdViolation)`
- `ZeroResource(ResourceKind)`
- `InvalidDigest(DigestViolation)`
- `InvalidHostname(HostnameViolation)`
- `ZeroDuration(TimingField)`
- `WeakerEffectiveTrust { declared, effective }` (test-construction only; the
  production path cannot produce it)

`SandboxError::{InvalidGeneration, IllegalTransition, VersionExhausted}` and
`TransitionError` also implement `Display` and `std::error::Error`. No error
carries a secret; the domain has none yet.

`InitExitError::{ExitCodeOutOfRange, SignalOutOfRange}` is returned by the
typed init-exit constructors and also implements `Display` and
`std::error::Error`.

## 10. Crate boundary

`isolane-core` has no dependencies, direct or transitive. Keeping domain types
free of `serde`, `prost`, `tonic`, `redb` and `tokio` is enforced by
`scripts/check-architecture.py`.

## 11. Fixed process defaults

Phase 1 does not inherit the host or daemon environment.

- `isolane_core::DEFAULT_EXEC_PATH` is `/usr/local/bin:/usr/bin:/bin`.
- `isolane_core::exec_path(None)` returns that default; a client-supplied PATH
  is used verbatim, including an explicit empty value.
- The fixed init argv (`/bin/sleep infinity`) and empty init environment live in
  `backend-gvisor::init`.

The full contract, including rootfs requirements, exec environment policy and
`PutFile` publication/ownership, is recorded in
`docs/phase1-runtime-contract.md`.

## 12. Init exit detail

`TransitionCause::InitExited` records that PID 1 exited, not why. The typed
status is `InitExit`:

- `InitExit::ExitCode(u8)` — a clean exit is `ExitCode(0)`; `0..=255` is valid.
- `InitExit::Signal(u8)` — signal termination; `1..=64` is valid.
- `InitExit::Unavailable` — the process exited but its status could not be
  observed. No exit code or signal is fabricated.

Exactly one status is represented by construction. `InitExit::exit_code_from_wire`
and `InitExit::signal` validate raw unsigned values; the latter enforces the
signal range. The lifecycle event carries this detail, while the transition table
continues to accept `Running → Failed` only with `InitExited`.

The wire shape and conversion rules are recorded in `proto-contract.md`.
