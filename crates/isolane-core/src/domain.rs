//! Validated domain types for Isolane sandboxes.
//!
//! Every type in this module is constructed through a validating constructor,
//! so an invalid value cannot be represented. The crate intentionally has no
//! dependencies: it must not depend on a backend, transport, storage crate or
//! async runtime.
//!
//! The lifecycle rules live in [`transition_allowed`]. It is the single
//! authoritative implementation; [`can_transition`] and [`check_transition`]
//! are thin wrappers over it.

use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::time::Duration;

/// Maximum length of an identifier, in bytes.
pub const MAX_ID_LEN: usize = 128;

/// Maximum length of a hostname label, in bytes (RFC 1123).
pub const MAX_HOSTNAME_LEN: usize = 63;

/// Number of hexadecimal characters in a SHA-256 digest.
pub const SHA256_HEX_LEN: usize = 64;

// --------------------------------------------------
// Identifier violations
// --------------------------------------------------

/// Why a value is not a valid identifier.
///
/// The identifier grammar is documented on [`SandboxId`]:
/// non-empty, at most [`MAX_ID_LEN`] bytes, lowercase ASCII letters, digits and
/// single hyphens, and it must not start or end with a hyphen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdViolation {
    /// The value was empty.
    Empty,
    /// The value was longer than the maximum allowed length.
    TooLong { len: usize, max: usize },
    /// The value started with `-`, which makes it look like a command flag.
    LeadingHyphen,
    /// The value ended with `-`.
    TrailingHyphen,
    /// The value contained two hyphens in a row.
    ConsecutiveHyphens,
    /// The value contained a byte outside the allowed set.
    InvalidCharacter { byte: u8 },
}

impl fmt::Display for IdViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("identifier must not be empty"),
            Self::TooLong { len, max } => {
                write!(f, "identifier must be at most {max} bytes, got {len}")
            }
            Self::LeadingHyphen => f.write_str("identifier must not start with '-'"),
            Self::TrailingHyphen => f.write_str("identifier must not end with '-'"),
            Self::ConsecutiveHyphens => f.write_str("identifier must not contain consecutive '-'"),
            Self::InvalidCharacter { byte } => write!(
                f,
                "identifier contains invalid byte {byte:#04x}; \
                 allowed: lowercase ASCII letters, digits and '-'"
            ),
        }
    }
}

// --------------------------------------------------
// Resource violations
// --------------------------------------------------

/// The resource limit that carried an invalid value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceKind {
    Cpu,
    Memory,
    Disk,
}

impl fmt::Display for ResourceKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cpu => f.write_str("cpu"),
            Self::Memory => f.write_str("memory"),
            Self::Disk => f.write_str("disk"),
        }
    }
}

// --------------------------------------------------
// Digest violations
// --------------------------------------------------

/// Why a value is not a canonical `sha256:` artifact digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DigestViolation {
    /// The value did not contain the `sha256:` prefix.
    MissingPrefix,
    /// The value named an algorithm other than `sha256`.
    UnsupportedAlgorithm,
    /// The hexadecimal payload had the wrong length.
    InvalidLength { got: usize, expected: usize },
    /// The hexadecimal payload contained a non-canonical character.
    InvalidCharacter { byte: u8 },
}

impl fmt::Display for DigestViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingPrefix => f.write_str("digest must start with 'sha256:'"),
            Self::UnsupportedAlgorithm => f.write_str("digest algorithm must be 'sha256'"),
            Self::InvalidLength { got, expected } => write!(
                f,
                "digest payload must be {expected} hexadecimal characters, got {got}"
            ),
            Self::InvalidCharacter { byte } => write!(
                f,
                "digest payload contains invalid byte {byte:#04x}; \
                 lowercase hexadecimal is required"
            ),
        }
    }
}

// --------------------------------------------------
// Hostname violations
// --------------------------------------------------

/// Why a value is not a valid RFC 1123 hostname label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostnameViolation {
    /// The value was empty.
    Empty,
    /// The value was longer than the maximum label length.
    TooLong { len: usize, max: usize },
    /// The label started with `-`.
    LeadingHyphen,
    /// The label ended with `-`.
    TrailingHyphen,
    /// The label contained a byte outside the allowed set.
    InvalidCharacter { byte: u8 },
}

impl fmt::Display for HostnameViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("hostname label must not be empty"),
            Self::TooLong { len, max } => {
                write!(f, "hostname label must be at most {max} bytes, got {len}")
            }
            Self::LeadingHyphen => f.write_str("hostname label must not start with '-'"),
            Self::TrailingHyphen => f.write_str("hostname label must not end with '-'"),
            Self::InvalidCharacter { byte } => write!(
                f,
                "hostname label contains invalid byte {byte:#04x}; \
                 allowed: lowercase ASCII letters, digits and '-'"
            ),
        }
    }
}

// --------------------------------------------------
// Timing fields
// --------------------------------------------------

/// A [`WorkloadSpec`] duration field that must be strictly positive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimingField {
    Ttl,
    IdleSleepAfter,
}

impl fmt::Display for TimingField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ttl => f.write_str("ttl"),
            Self::IdleSleepAfter => f.write_str("idle_sleep_after"),
        }
    }
}

// --------------------------------------------------
// Validation errors
// --------------------------------------------------

/// A rejected domain value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValidationError {
    /// An identifier violated the identifier grammar.
    InvalidId(IdViolation),
    /// A CPU, memory or disk limit was zero.
    ZeroResource(ResourceKind),
    /// An artifact digest was not a canonical lowercase `sha256:` digest.
    InvalidDigest(DigestViolation),
    /// A hostname was not a valid RFC 1123 label.
    InvalidHostname(HostnameViolation),
    /// A duration that must be strictly positive was zero.
    ZeroDuration(TimingField),
    /// A trust policy tried to produce weaker effective trust than declared.
    WeakerEffectiveTrust {
        declared: TrustLevel,
        effective: TrustLevel,
    },
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidId(violation) => {
                write!(f, "invalid identifier: {violation}")
            }
            Self::ZeroResource(kind) => {
                write!(f, "resource limit for {kind} must be greater than zero")
            }
            Self::InvalidDigest(violation) => {
                write!(f, "invalid artifact digest: {violation}")
            }
            Self::InvalidHostname(violation) => {
                write!(f, "invalid hostname: {violation}")
            }
            Self::ZeroDuration(field) => {
                write!(f, "{field} duration must be greater than zero")
            }
            Self::WeakerEffectiveTrust {
                declared,
                effective,
            } => write!(
                f,
                "effective trust {effective:?} is weaker than declared trust {declared:?}"
            ),
        }
    }
}

impl Error for ValidationError {}

// --------------------------------------------------
// IDs
// --------------------------------------------------

/// Validate the shared identifier grammar.
///
/// Grammar: non-empty, at most [`MAX_ID_LEN`] bytes, lowercase ASCII letters,
/// digits and hyphens only, with no leading hyphen, no trailing hyphen and no
/// consecutive hyphens.
fn validate_id(value: &str) -> Result<(), IdViolation> {
    let bytes = value.as_bytes();

    if bytes.is_empty() {
        return Err(IdViolation::Empty);
    }

    if bytes.len() > MAX_ID_LEN {
        return Err(IdViolation::TooLong {
            len: bytes.len(),
            max: MAX_ID_LEN,
        });
    }

    if bytes[0] == b'-' {
        return Err(IdViolation::LeadingHyphen);
    }

    if bytes[bytes.len() - 1] == b'-' {
        return Err(IdViolation::TrailingHyphen);
    }

    let mut previous: Option<u8> = None;

    for &byte in bytes {
        let allowed = byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';

        if !allowed {
            return Err(IdViolation::InvalidCharacter { byte });
        }

        if byte == b'-' && previous == Some(b'-') {
            return Err(IdViolation::ConsecutiveHyphens);
        }

        previous = Some(byte);
    }

    Ok(())
}

macro_rules! define_id {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(String);

        impl $name {
            /// Validate `value` against the identifier grammar.
            pub fn new(value: impl Into<String>) -> Result<Self, ValidationError> {
                let value = value.into();
                validate_id(&value).map_err(ValidationError::InvalidId)?;
                Ok(Self(value))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

define_id!(
    SandboxId,
    "Identifies one logical sandbox.\n\n\
     Grammar: non-empty, at most 128 bytes, lowercase ASCII letters, digits and\n\
     hyphens; must not start or end with a hyphen and must not contain\n\
     consecutive hyphens. Rejecting a leading hyphen is defense in depth against\n\
     flag injection, not a substitute for passing identifiers as separate argv\n\
     values (with `--` where supported) when building runtime commands."
);
define_id!(
    TenantId,
    "Identifies the tenant that owns a sandbox.\n\n\
     Uses the same grammar as [`SandboxId`]."
);
define_id!(
    OperationId,
    "Identifies one long-running operation (checkpoint, restore, reconcile\n\
     investigation).\n\n\
     Uses the same grammar as [`SandboxId`]."
);

/// A sandbox identity: a logical ID plus the lifetime that currently owns it.
///
/// The generation must be greater than zero. A bare ID is not enough to target
/// a sandbox because an ID can be reused by a later generation; operations and
/// event filters carry both parts.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SandboxRef {
    id: SandboxId,
    generation: u64,
}

impl SandboxRef {
    pub fn new(id: SandboxId, generation: u64) -> Result<Self, SandboxError> {
        if generation == 0 {
            return Err(SandboxError::InvalidGeneration);
        }

        Ok(Self { id, generation })
    }

    pub fn id(&self) -> &SandboxId {
        &self.id
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }
}

impl fmt::Display for SandboxRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}", self.id, self.generation)
    }
}

// --------------------------------------------------
// Resource units
// --------------------------------------------------

macro_rules! define_resource {
    ($name:ident, $inner:ty, $kind:expr, $doc:literal) => {
        #[doc = $doc]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name($inner);

        impl $name {
            pub fn new(value: $inner) -> Result<Self, ValidationError> {
                if value == 0 {
                    return Err(ValidationError::ZeroResource($kind));
                }
                Ok(Self(value))
            }

            pub fn get(self) -> $inner {
                self.0
            }
        }
    };
}

define_resource!(
    CpuMillicores,
    u32,
    ResourceKind::Cpu,
    "CPU limit in millicores; must be greater than zero."
);
define_resource!(
    MemoryBytes,
    u64,
    ResourceKind::Memory,
    "Memory limit in bytes; must be greater than zero."
);
define_resource!(
    DiskBytes,
    u64,
    ResourceKind::Disk,
    "Disk limit in bytes; must be greater than zero."
);

/// A complete resource grant.
///
/// CPU and memory are required. Disk is optional: `None` means the client
/// requested no disk quota. `None` does **not** mean unlimited host disk
/// access; Phase 1 must still enforce an operator-configured default or a fixed
/// writable-layer bound. A requested disk quota of zero is invalid and is
/// rejected by [`DiskBytes::new`] before a `ResourceLimits` can be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ResourceLimits {
    cpu: CpuMillicores,
    memory: MemoryBytes,
    disk: Option<DiskBytes>,
}

impl ResourceLimits {
    pub fn new(cpu: CpuMillicores, memory: MemoryBytes, disk: Option<DiskBytes>) -> Self {
        Self { cpu, memory, disk }
    }

    pub fn cpu(&self) -> CpuMillicores {
        self.cpu
    }

    pub fn memory(&self) -> MemoryBytes {
        self.memory
    }

    /// The client-requested disk quota, if any.
    ///
    /// `None` means no request was made; it is not an unlimited grant.
    pub fn disk(&self) -> Option<DiskBytes> {
        self.disk
    }
}

// --------------------------------------------------
// Digests and workload artifacts
// --------------------------------------------------

/// A canonical lowercase `sha256:` artifact digest.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ArtifactDigest(String);

impl ArtifactDigest {
    pub fn new(value: impl Into<String>) -> Result<Self, ValidationError> {
        let value = value.into();

        let Some((algorithm, hex)) = value.split_once(':') else {
            return Err(ValidationError::InvalidDigest(
                DigestViolation::MissingPrefix,
            ));
        };

        if algorithm != "sha256" {
            return Err(ValidationError::InvalidDigest(
                DigestViolation::UnsupportedAlgorithm,
            ));
        }

        if hex.len() != SHA256_HEX_LEN {
            return Err(ValidationError::InvalidDigest(
                DigestViolation::InvalidLength {
                    got: hex.len(),
                    expected: SHA256_HEX_LEN,
                },
            ));
        }

        if let Some(byte) = hex.bytes().find(|b| !is_lowercase_hex(*b)) {
            return Err(ValidationError::InvalidDigest(
                DigestViolation::InvalidCharacter { byte },
            ));
        }

        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn is_lowercase_hex(byte: u8) -> bool {
    byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
}

/// The workload artifact a sandbox runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkloadArtifact {
    OciImage { digest: ArtifactDigest },
    WasmModule { digest: ArtifactDigest },
}

impl WorkloadArtifact {
    pub fn digest(&self) -> &ArtifactDigest {
        match self {
            Self::OciImage { digest } | Self::WasmModule { digest } => digest,
        }
    }
}

// --------------------------------------------------
// Hostname
// --------------------------------------------------

/// A single RFC 1123 hostname label.
///
/// One label only: dots are rejected. Lowercase letters, digits and internal
/// hyphens are allowed; the label must not start or end with a hyphen.
/// A numeric-only label such as `42` is valid.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Hostname(String);

impl Hostname {
    pub fn new(value: impl Into<String>) -> Result<Self, ValidationError> {
        let value = value.into();
        validate_hostname(&value).map_err(ValidationError::InvalidHostname)?;
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn validate_hostname(value: &str) -> Result<(), HostnameViolation> {
    let bytes = value.as_bytes();

    if bytes.is_empty() {
        return Err(HostnameViolation::Empty);
    }

    if bytes.len() > MAX_HOSTNAME_LEN {
        return Err(HostnameViolation::TooLong {
            len: bytes.len(),
            max: MAX_HOSTNAME_LEN,
        });
    }

    if bytes[0] == b'-' {
        return Err(HostnameViolation::LeadingHyphen);
    }

    if bytes[bytes.len() - 1] == b'-' {
        return Err(HostnameViolation::TrailingHyphen);
    }

    for &byte in bytes {
        let allowed = byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';

        if !allowed {
            return Err(HostnameViolation::InvalidCharacter { byte });
        }
    }

    Ok(())
}

// --------------------------------------------------
// Trust and security context
// --------------------------------------------------

/// Trust declared by the client, or imposed by operator policy.
///
/// `Trusted` is the most trusted level and `Hostile` the least trusted.
// No ordering is derived: "higher" trust would read backwards against the
// security meaning. Comparisons go through `rank`, and policy decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrustLevel {
    Trusted,
    Untrusted,
    Hostile,
}

impl TrustLevel {
    /// Rank from most trusted (0) to least trusted (2).
    ///
    /// A higher rank means *less* trust; "stronger security" means a lower
    /// rank.
    const fn rank(self) -> u8 {
        match self {
            Self::Trusted => 0,
            Self::Untrusted => 1,
            Self::Hostile => 2,
        }
    }
}

/// Operator policy that turns a client's declared trust into effective trust.
///
/// Policy can only strengthen trust requirements, never weaken them. The
/// effective level is the less-trusted of the declared level and the policy
/// minimum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrustPolicy {
    minimum_trust: TrustLevel,
}

impl TrustPolicy {
    /// Accept the client's declaration unchanged.
    ///
    /// This is an explicit operator choice, not a default that a request
    /// handler can fall back to silently.
    pub const fn preserve_declared() -> Self {
        Self {
            minimum_trust: TrustLevel::Trusted,
        }
    }

    /// Never trust a workload more than `level`, even if the client declares it
    /// as more trusted.
    pub const fn require_at_least(level: TrustLevel) -> Self {
        Self {
            minimum_trust: level,
        }
    }

    pub const fn minimum_trust(self) -> TrustLevel {
        self.minimum_trust
    }

    fn effective_trust(self, declared: TrustLevel) -> TrustLevel {
        if declared.rank() >= self.minimum_trust.rank() {
            declared
        } else {
            self.minimum_trust
        }
    }
}

/// The trust a workload declared and the trust operator policy imposed.
///
/// The only public constructor is [`SecurityContext::evaluate`], which requires
/// a [`TrustPolicy`]. A request handler therefore cannot pass the client's
/// declared value straight through as the effective value; it must name the
/// operator policy it is evaluating.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SecurityContext {
    declared_trust: TrustLevel,
    effective_trust: TrustLevel,
}

impl SecurityContext {
    /// Compute effective trust from a declared level and operator policy.
    pub fn evaluate(declared: TrustLevel, policy: TrustPolicy) -> Self {
        let effective = policy.effective_trust(declared);

        // TrustPolicy only ever strengthens; this is a construction invariant.
        debug_assert!(effective.rank() >= declared.rank());

        Self {
            declared_trust: declared,
            effective_trust: effective,
        }
    }

    /// Test-only path that accepts an explicitly supplied effective level so
    /// the weaker-than-declared invariant can be exercised. Production code
    /// goes through [`Self::evaluate`].
    #[cfg(test)]
    pub(crate) fn from_parts(
        declared: TrustLevel,
        effective: TrustLevel,
    ) -> Result<Self, ValidationError> {
        if effective.rank() < declared.rank() {
            return Err(ValidationError::WeakerEffectiveTrust {
                declared,
                effective,
            });
        }

        Ok(Self {
            declared_trust: declared,
            effective_trust: effective,
        })
    }

    pub fn declared_trust(&self) -> TrustLevel {
        self.declared_trust
    }

    pub fn effective_trust(&self) -> TrustLevel {
        self.effective_trust
    }
}

// --------------------------------------------------
// Workload specification
// --------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WorkloadNeed {
    Docker,
    Kvm,
    NestedVirt,
}

/// Optional timing controls for a workload.
///
/// The two durations have different meanings, so they are named fields rather
/// than adjacent positional parameters:
///
/// - `ttl`: total lifetime of the sandbox, after which it is terminated.
/// - `idle_sleep_after`: idle interval after which a running sandbox is
///   checkpointed and put to sleep.
///
/// `None` means the client supplied no value; the application resolves it from
/// operator policy. It never means "no TTL" or "never sleep".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WorkloadTiming {
    pub ttl: Option<Duration>,
    pub idle_sleep_after: Option<Duration>,
}

impl WorkloadTiming {
    /// No client-specified timing values; operator policy supplies the defaults.
    pub const fn none() -> Self {
        Self {
            ttl: None,
            idle_sleep_after: None,
        }
    }
}

/// Named inputs for [`WorkloadSpec::new`].
///
/// Every field is named at the call site, which makes swapping the TTL and
/// idle-sleep durations impossible.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkloadSpecParams {
    pub artifact: WorkloadArtifact,
    pub limits: ResourceLimits,
    pub hostname: Option<Hostname>,
    pub timing: WorkloadTiming,
    pub security: SecurityContext,
    pub needs: BTreeSet<WorkloadNeed>,
    pub needs_gpu: bool,
}

/// A validated workload specification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkloadSpec {
    artifact: WorkloadArtifact,
    limits: ResourceLimits,
    hostname: Option<Hostname>,
    ttl: Option<Duration>,
    idle_sleep_after: Option<Duration>,
    security: SecurityContext,
    needs: BTreeSet<WorkloadNeed>,
    needs_gpu: bool,
}

impl WorkloadSpec {
    /// Validate and build a workload specification.
    ///
    /// A zero `ttl` or `idle_sleep_after` is rejected as
    /// [`ValidationError::ZeroDuration`]. `None` means the client supplied no
    /// value; operator policy supplies the default, and `None` never means
    /// "never".
    pub fn new(params: WorkloadSpecParams) -> Result<Self, ValidationError> {
        if params.timing.ttl.is_some_and(|d| d.is_zero()) {
            return Err(ValidationError::ZeroDuration(TimingField::Ttl));
        }

        if params.timing.idle_sleep_after.is_some_and(|d| d.is_zero()) {
            return Err(ValidationError::ZeroDuration(TimingField::IdleSleepAfter));
        }

        Ok(Self {
            artifact: params.artifact,
            limits: params.limits,
            hostname: params.hostname,
            ttl: params.timing.ttl,
            idle_sleep_after: params.timing.idle_sleep_after,
            security: params.security,
            needs: params.needs,
            needs_gpu: params.needs_gpu,
        })
    }

    pub fn artifact(&self) -> &WorkloadArtifact {
        &self.artifact
    }

    pub fn limits(&self) -> &ResourceLimits {
        &self.limits
    }

    pub fn hostname(&self) -> Option<&Hostname> {
        self.hostname.as_ref()
    }

    pub fn ttl(&self) -> Option<Duration> {
        self.ttl
    }

    pub fn idle_sleep_after(&self) -> Option<Duration> {
        self.idle_sleep_after
    }

    pub fn security(&self) -> &SecurityContext {
        &self.security
    }

    pub fn needs(&self) -> &BTreeSet<WorkloadNeed> {
        &self.needs
    }

    pub fn needs_gpu(&self) -> bool {
        self.needs_gpu
    }
}

// --------------------------------------------------
// Public sandbox states
// --------------------------------------------------

/// The committed public lifecycle state of a sandbox.
///
/// `Idle` is a condition, not a state. `Waking` and `Checkpointing` are
/// internal operations, not states. `Gone` is terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SandboxState {
    Pending,
    Creating,
    Running,
    Sleeping,
    Failed,
    Lost,
    Terminating,
    Gone,
}

impl fmt::Display for SandboxState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Pending => "pending",
            Self::Creating => "creating",
            Self::Running => "running",
            Self::Sleeping => "sleeping",
            Self::Failed => "failed",
            Self::Lost => "lost",
            Self::Terminating => "terminating",
            Self::Gone => "gone",
        };

        f.write_str(name)
    }
}

// --------------------------------------------------
// Transition causes
// --------------------------------------------------

/// Phase reached by a long-running operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OperationPhase {
    /// A restore has completed and readiness has been verified.
    RestoreReady,
    /// A checkpoint has been written and committed.
    CheckpointReady,
}

impl fmt::Display for OperationPhase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RestoreReady => f.write_str("restore-ready"),
            Self::CheckpointReady => f.write_str("checkpoint-ready"),
        }
    }
}

/// Reconciler findings that can authorize a committed transition.
///
/// These are deliberately not interchangeable: each finding authorizes exactly
/// the state pair documented in `docs/sandbox-state-machine.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReconcileCause {
    /// The host rebooted; runtime state is unknown.
    HostReboot,
    /// The runtime cannot be observed at all.
    RuntimeUnobservable,
    /// A checkpoint is unobservable after a validation attempt.
    CheckpointUnobservableAfterValidation,
    /// A runtime was found alive and adopted.
    AdoptedRuntime,
    /// A checkpoint passed integrity, disk-generation and compatibility checks.
    ValidatedCheckpoint,
    /// The sandbox is confirmed unrecoverable.
    ConfirmedFailure,
    /// Creation left confirmed partial resources that must be cleaned up.
    ConfirmedCreationFailure,
}

impl fmt::Display for ReconcileCause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::HostReboot => "host reboot",
            Self::RuntimeUnobservable => "runtime unobservable",
            Self::CheckpointUnobservableAfterValidation => {
                "checkpoint unobservable after validation"
            }
            Self::AdoptedRuntime => "adopted runtime",
            Self::ValidatedCheckpoint => "validated checkpoint",
            Self::ConfirmedFailure => "confirmed failure",
            Self::ConfirmedCreationFailure => "confirmed creation failure",
        };

        f.write_str(name)
    }
}

/// What authorizes a committed state change.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TransitionCause {
    /// A generic API request that carries no lifecycle authorization.
    ///
    /// No committed transition in the current table accepts this cause; it
    /// exists so the relation can reject an unqualified request explicitly.
    Api,
    /// Placement admitted a pending sandbox.
    Admission,
    /// A client cancelled before a worker claimed the sandbox.
    CancellationBeforeClaim,
    /// The creation worker verified backend-neutral readiness.
    CreationWorkerReady,
    /// The creation worker reported a creation failure.
    CreationWorkerFailed,
    /// A client cancelled after the worker claimed the sandbox.
    CancellationAfterClaim,
    /// A confirmed runtime crash was observed.
    RuntimeCrash,
    /// PID 1 of the sandbox exited while the sandbox was `Running`.
    ///
    /// This covers a clean exit (status 0), a non-zero exit, and signal
    /// termination. The typed status belongs to the lifecycle event detail
    /// ([`InitExit`]), not to the transition cause: the cause records that init
    /// exited, not why. It is deliberately distinct from
    /// [`TransitionCause::RuntimeCrash`], which is a crash observed by the
    /// runtime/reconciler.
    InitExited,
    /// A client requested deletion.
    DeleteRequested,
    /// The sandbox TTL expired.
    TtlExpired,
    /// Cleanup is required for a failed sandbox.
    CleanupRequested,
    /// Runtime, storage and checkpoint cleanup were verified.
    CleanupVerified,
    /// A reconciler established a specific outcome.
    Reconciler(ReconcileCause),
    /// A checkpoint or restore operation reached a ready phase.
    ///
    /// The operation identity is recorded so a completion can later be tied to
    /// the operation that produced it. For now the rule checks only the
    /// operation's phase and the state pair.
    Operation {
        operation_id: OperationId,
        phase: OperationPhase,
    },
}

impl fmt::Display for TransitionCause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Api => f.write_str("api request"),
            Self::Admission => f.write_str("admission"),
            Self::CancellationBeforeClaim => f.write_str("cancellation before claim"),
            Self::CreationWorkerReady => f.write_str("creation worker ready"),
            Self::CreationWorkerFailed => f.write_str("creation worker failure"),
            Self::CancellationAfterClaim => f.write_str("cancellation after claim"),
            Self::RuntimeCrash => f.write_str("runtime crash"),
            Self::InitExited => f.write_str("init exited"),
            Self::DeleteRequested => f.write_str("delete requested"),
            Self::TtlExpired => f.write_str("ttl expired"),
            Self::CleanupRequested => f.write_str("cleanup requested"),
            Self::CleanupVerified => f.write_str("cleanup verified"),
            Self::Reconciler(cause) => write!(f, "reconciler: {cause}"),
            Self::Operation {
                operation_id,
                phase,
            } => write!(f, "operation {operation_id} ({phase})"),
        }
    }
}

// --------------------------------------------------
// Init exit detail
// --------------------------------------------------

/// Maximum exit code representable by a process status.
pub const MAX_INIT_EXIT_CODE: u8 = u8::MAX;

/// Minimum termination signal number.
pub const MIN_INIT_SIGNAL: u8 = 1;

/// Maximum termination signal number accepted by the Phase 1 contract.
pub const MAX_INIT_SIGNAL: u8 = 64;

/// Why PID 1 of a sandbox exited while the sandbox was `Running`.
///
/// Exactly one status is represented. A clean exit is [`InitExit::ExitCode`]
/// with value `0`; absence is never used for that case. [`InitExit::Unavailable`]
/// means the process exited but its status could not be observed, so no exit
/// code or signal may be fabricated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InitExit {
    /// The process exited with this status, in `0..=255`.
    ExitCode(u8),
    /// The process was terminated by this signal, in `1..=64`.
    Signal(u8),
    /// The process exited but its status was not observable.
    Unavailable,
}

impl InitExit {
    /// Build an exit-code status. Every `u8` (including zero) is valid.
    pub const fn exit_code(value: u8) -> Self {
        Self::ExitCode(value)
    }

    /// Validate and build a signal status from an unsigned wire value.
    pub fn signal(value: u32) -> Result<Self, InitExitError> {
        if !(u32::from(MIN_INIT_SIGNAL)..=u32::from(MAX_INIT_SIGNAL)).contains(&value) {
            return Err(InitExitError::SignalOutOfRange {
                value,
                min: MIN_INIT_SIGNAL,
                max: MAX_INIT_SIGNAL,
            });
        }

        Ok(Self::Signal(value as u8))
    }

    /// Validate and build an exit-code status from an unsigned wire value.
    pub fn exit_code_from_wire(value: u32) -> Result<Self, InitExitError> {
        if value > u32::from(MAX_INIT_EXIT_CODE) {
            return Err(InitExitError::ExitCodeOutOfRange {
                value,
                max: MAX_INIT_EXIT_CODE,
            });
        }

        Ok(Self::ExitCode(value as u8))
    }

    /// The process exited but its status could not be observed.
    pub const fn unavailable() -> Self {
        Self::Unavailable
    }
}

/// A rejected init-exit status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InitExitError {
    /// The exit code was greater than 255.
    ExitCodeOutOfRange { value: u32, max: u8 },
    /// The signal number was outside `1..=64`.
    SignalOutOfRange { value: u32, min: u8, max: u8 },
}

impl fmt::Display for InitExitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ExitCodeOutOfRange { value, max } => {
                write!(f, "init exit code must be at most {max}, got {value}")
            }
            Self::SignalOutOfRange { value, min, max } => {
                write!(f, "init signal must be in {min}..={max}, got {value}")
            }
        }
    }
}

impl Error for InitExitError {}

// --------------------------------------------------
// Transition rules
// --------------------------------------------------

/// Whether `cause` authorizes the committed transition `from -> to`.
///
/// This is the authoritative transition relation. All other transition helpers
/// delegate here.
pub fn transition_allowed(from: SandboxState, to: SandboxState, cause: &TransitionCause) -> bool {
    use ReconcileCause as R;
    use SandboxState as S;
    use TransitionCause as C;

    match (from, to, cause) {
        // Pending
        (S::Pending, S::Creating, C::Admission) => true,
        (S::Pending, S::Gone, C::CancellationBeforeClaim) => true,

        // Creating
        (S::Creating, S::Running, C::CreationWorkerReady) => true,
        (S::Creating, S::Failed, C::CreationWorkerFailed) => true,
        (S::Creating, S::Failed, C::Reconciler(R::ConfirmedCreationFailure)) => true,
        (S::Creating, S::Terminating, C::CancellationAfterClaim) => true,
        (S::Creating, S::Lost, C::Reconciler(R::HostReboot | R::RuntimeUnobservable)) => true,

        // Running
        (
            S::Running,
            S::Sleeping,
            C::Operation {
                phase: OperationPhase::CheckpointReady,
                ..
            },
        ) => true,
        (S::Running, S::Failed, C::RuntimeCrash) => true,
        (S::Running, S::Failed, C::InitExited) => true,
        (S::Running, S::Lost, C::Reconciler(R::HostReboot | R::RuntimeUnobservable)) => true,
        (S::Running, S::Terminating, C::DeleteRequested | C::TtlExpired) => true,

        // Sleeping
        (
            S::Sleeping,
            S::Running,
            C::Operation {
                phase: OperationPhase::RestoreReady,
                ..
            },
        ) => true,
        (S::Sleeping, S::Lost, C::Reconciler(R::CheckpointUnobservableAfterValidation)) => true,
        (S::Sleeping, S::Terminating, C::DeleteRequested | C::TtlExpired) => true,

        // Failed
        (S::Failed, S::Terminating, C::CleanupRequested) => true,

        // Lost: investigation must establish the outcome
        (S::Lost, S::Running, C::Reconciler(R::AdoptedRuntime)) => true,
        (S::Lost, S::Sleeping, C::Reconciler(R::ValidatedCheckpoint)) => true,
        (S::Lost, S::Failed, C::Reconciler(R::ConfirmedFailure)) => true,

        // Terminating
        (S::Terminating, S::Gone, C::CleanupVerified) => true,

        // Every other pair/cause combination is rejected.
        _ => false,
    }
}

/// Predicate form of [`transition_allowed`].
pub fn can_transition(from: SandboxState, to: SandboxState, cause: &TransitionCause) -> bool {
    transition_allowed(from, to, cause)
}

/// A rejected transition, preserving the full attempted triple.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransitionError {
    from: SandboxState,
    to: SandboxState,
    cause: TransitionCause,
}

impl TransitionError {
    pub fn from(&self) -> SandboxState {
        self.from
    }

    pub fn to(&self) -> SandboxState {
        self.to
    }

    pub fn cause(&self) -> &TransitionCause {
        &self.cause
    }
}

impl fmt::Display for TransitionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "illegal transition {} -> {} caused by {}",
            self.from, self.to, self.cause
        )
    }
}

impl Error for TransitionError {}

/// Validate a transition and describe the rejection.
pub fn check_transition(
    from: SandboxState,
    to: SandboxState,
    cause: &TransitionCause,
) -> Result<(), TransitionError> {
    if transition_allowed(from, to, cause) {
        return Ok(());
    }

    Err(TransitionError {
        from,
        to,
        cause: cause.clone(),
    })
}

// --------------------------------------------------
// Sandbox aggregate
// --------------------------------------------------

/// A committed state change returned by [`Sandbox::transition`].
///
/// The cause is not copied into this value: the caller still owns the cause it
/// passed in and can attach it to the corresponding lifecycle event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommittedTransition {
    from: SandboxState,
    to: SandboxState,
    version: u64,
}

impl CommittedTransition {
    pub fn from(&self) -> SandboxState {
        self.from
    }

    pub fn to(&self) -> SandboxState {
        self.to
    }

    /// The new committed version, after the increment.
    pub fn version(&self) -> u64 {
        self.version
    }
}

/// Why a sandbox aggregate operation failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxError {
    /// Generation zero is not a valid sandbox lifetime.
    InvalidGeneration,
    /// The requested state change is not authorized by its cause.
    IllegalTransition(TransitionError),
    /// The version counter would overflow.
    VersionExhausted,
}

impl fmt::Display for SandboxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidGeneration => f.write_str("sandbox generation must be greater than zero"),
            Self::IllegalTransition(error) => write!(f, "{error}"),
            Self::VersionExhausted => f.write_str("sandbox version is exhausted"),
        }
    }
}

impl Error for SandboxError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::IllegalTransition(error) => Some(error),
            _ => None,
        }
    }
}

/// The sandbox aggregate: identity, lifetime, committed state and workload.
///
/// Invariants:
///
/// - The sandbox is always created with a validated [`WorkloadSpec`]; there is
///   no constructor that omits it.
/// - `generation` identifies one lifetime of the sandbox ID and never changes.
/// - `owner_tenant` never changes after construction.
/// - `version` starts at `0` and increases by exactly one per committed
///   lifecycle transition.
/// - A rejected transition, or a version overflow, leaves both `state` and
///   `version` untouched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sandbox {
    id: SandboxId,
    generation: u64,
    version: u64,
    owner_tenant: TenantId,
    state: SandboxState,
    spec: WorkloadSpec,
}

impl Sandbox {
    pub fn new(
        id: SandboxId,
        generation: u64,
        owner_tenant: TenantId,
        spec: WorkloadSpec,
    ) -> Result<Self, SandboxError> {
        if generation == 0 {
            return Err(SandboxError::InvalidGeneration);
        }

        Ok(Self {
            id,
            generation,
            version: 0,
            owner_tenant,
            state: SandboxState::Pending,
            spec,
        })
    }

    pub fn id(&self) -> &SandboxId {
        &self.id
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The validated `(id, generation)` pair used by the wire contract.
    pub fn reference(&self) -> SandboxRef {
        SandboxRef {
            id: self.id.clone(),
            generation: self.generation,
        }
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn owner_tenant(&self) -> &TenantId {
        &self.owner_tenant
    }

    pub fn state(&self) -> SandboxState {
        self.state
    }

    pub fn spec(&self) -> &WorkloadSpec {
        &self.spec
    }

    /// Commit a lifecycle transition.
    ///
    /// The cause is borrowed, not consumed, so the caller can still record it
    /// in a lifecycle event after the transition succeeds. On success the
    /// returned [`CommittedTransition`] describes the state change and the new
    /// version.
    pub fn transition(
        &mut self,
        next: SandboxState,
        cause: &TransitionCause,
    ) -> Result<CommittedTransition, SandboxError> {
        check_transition(self.state, next, cause).map_err(SandboxError::IllegalTransition)?;

        let next_version = self
            .version
            .checked_add(1)
            .ok_or(SandboxError::VersionExhausted)?;

        // Change the aggregate only after every check succeeds.
        let from = self.state;
        self.state = next;
        self.version = next_version;

        Ok(CommittedTransition {
            from,
            to: next,
            version: next_version,
        })
    }

    /// Test-only hook to reach the version-overflow boundary.
    ///
    /// There is deliberately no public way to set an arbitrary version.
    #[cfg(test)]
    pub(crate) fn set_version_for_test(&mut self, version: u64) {
        self.version = version;
    }
}
