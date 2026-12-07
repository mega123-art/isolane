//! Wire/domain conversion for the Phase 1 API.
//!
//! This module is the inward adapter: it knows both `isolane-proto` and
//! `isolane-core`, while the core crate knows neither. The three error stages
//! are deliberately separate types:
//!
//! - [`ConversionError`] — malformed or invalid wire values (`INVALID_ARGUMENT`).
//! - [`UnsupportedError`] — valid values the Phase 1 implementation cannot
//!   support yet (`FAILED_PRECONDITION`, `UNIMPLEMENTED`).
//! - [`PolicyError`] — a policy invariant or server-computed value is missing
//!   or invalid.
//!
//! Conversion never turns a missing or invalid value into a default. In
//! particular, an absent disk request stays absent, an explicit disk zero is an
//! error, a first lifecycle event may carry `previous_state = UNSPECIFIED`, and
//! a non-empty idempotency key is returned as `UNIMPLEMENTED` rather than
//! ignored.
//!
//! Some public helpers are contracts for later units, not wired runtime paths
//! yet: event rendering (`init_exit_to_wire`), usage windows, the typed watch
//! detail, the message-size helper, and the request/response sequencers. They
//! have unit tests; Units 7–9 connect them to the transport and daemon.

use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use isolane_core::{
    ArtifactDigest, CpuMillicores, DiskBytes, Hostname, InitExit, InitExitError,
    MAX_INIT_EXIT_CODE, MAX_INIT_SIGNAL, MIN_INIT_SIGNAL, MemoryBytes, ResourceLimits, Sandbox,
    SandboxError, SandboxId, SandboxRef, SandboxState, SecurityContext, TimingField, TrustLevel,
    TrustPolicy, ValidationError, WorkloadArtifact, WorkloadNeed, WorkloadSpec, WorkloadSpecParams,
    WorkloadTiming,
};
use isolane_proto as pb;
use isolane_proto::tonic::Code;

/// Maximum accepted Protobuf message size for Phase 1.
pub const MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024;

/// Maximum exec stdin/stdout/stderr chunk size.
pub const EXEC_CHUNK_BYTES: usize = 64 * 1024;

/// Maximum file-transfer chunk size.
pub const FILE_CHUNK_BYTES: usize = 64 * 1024;

/// stdout and stderr share one total output budget per exec.
pub const EXEC_OUTPUT_CAP_BYTES: usize = 4 * 1024 * 1024;

/// Maximum file-transfer size in Phase 1.
pub const MAX_FILE_BYTES: u64 = 1024 * 1024 * 1024;

/// Maximum accepted usage window in Phase 1.
pub const MAX_USAGE_WINDOW: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Maximum idempotency-key length in bytes.
pub const MAX_IDEMPOTENCY_KEY_LEN: usize = 128;

/// Maximum lifecycle-event reason length in bytes.
pub const MAX_EVENT_REASON_LEN: usize = 256;

/// Maximum total exec environment size, including names and values.
pub const MAX_EXEC_ENV_BYTES: usize = 64 * 1024;

/// Server default for List when `page_size` is zero.
pub const DEFAULT_LIST_PAGE_SIZE: u32 = 50;

/// Maximum List page size.
pub const MAX_LIST_PAGE_SIZE: u32 = 100;

/// Maximum seconds representable by `google.protobuf.Duration`.
pub const MAX_PROTO_DURATION_SECONDS: u64 = 315_576_000_000;

/// Maximum seconds representable by `google.protobuf.Timestamp`
/// (9999-12-31T23:59:59Z).
pub const MAX_PROTO_TIMESTAMP_SECONDS: i64 = 253_402_300_799;

// --------------------------------------------------
// Errors
// --------------------------------------------------

/// A malformed or invalid wire value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConversionError {
    MissingField(&'static str),
    MissingArtifact,
    EmptyField(&'static str),
    FieldTooLong {
        field: &'static str,
        len: usize,
        max: usize,
    },
    UnknownEnum {
        field: &'static str,
        value: i32,
    },
    UnspecifiedEnum(&'static str),
    ExplicitZeroDisk,
    ZeroDuration(&'static str),
    NegativeDuration(&'static str),
    InvalidDuration {
        field: &'static str,
        seconds: i64,
        nanos: i32,
    },
    InvalidDomain {
        field: &'static str,
        source: ValidationError,
    },
    InvalidSandboxRef(SandboxError),
    InvalidInitExit(InitExitError),
    InvalidExecStatus(InitExitError),
    MissingInitExitStatus,
    MissingExecStatus,
    InvalidTimestamp(&'static str),
    InvalidUsageWindow(&'static str),
    ZeroSequence,
    UnspecifiedPreviousStateAfterFirst {
        sequence: u64,
    },
    ReasonTooLong {
        len: usize,
        max: usize,
    },
    MessageTooLarge {
        len: usize,
        max: usize,
    },
    ChunkTooLarge {
        field: &'static str,
        len: usize,
        max: usize,
    },
    EmptyChunk(&'static str),
    MissingFrameStart(&'static str),
    FrameOrder(&'static str),
    DuplicateStart(&'static str),
    DataAfterHalfClose,
    DuplicateNeed(WorkloadNeed),
    EmptyArgv,
    EmptyArgv0,
    NulInArgv {
        index: usize,
    },
    EmptyEnvName,
    DuplicateEnvName(String),
    NulInEnv {
        name: String,
    },
    EnvTooLarge {
        len: usize,
        max: usize,
    },
    InvalidCwd(&'static str),
    ExpectedSizeTooLarge {
        declared: u64,
        max: u64,
    },
    FileTooLarge {
        len: u64,
        max: u64,
    },
    FileSizeMismatch {
        expected: u64,
        actual: u64,
    },
    DataAfterCompletion,
    MissingCompletion(&'static str),
    ListPageSizeTooLarge {
        value: u32,
        max: u32,
    },
}

impl ConversionError {
    /// The wire field this error names, when one is available.
    pub fn field(&self) -> Option<&'static str> {
        match self {
            Self::MissingField(field)
            | Self::EmptyField(field)
            | Self::ZeroDuration(field)
            | Self::NegativeDuration(field)
            | Self::InvalidTimestamp(field)
            | Self::InvalidUsageWindow(field)
            | Self::EmptyChunk(field)
            | Self::MissingFrameStart(field)
            | Self::FrameOrder(field)
            | Self::DuplicateStart(field) => Some(field),
            Self::FieldTooLong { field, .. }
            | Self::UnknownEnum { field, .. }
            | Self::InvalidDuration { field, .. }
            | Self::InvalidDomain { field, .. }
            | Self::ChunkTooLarge { field, .. } => Some(field),
            Self::UnspecifiedEnum(field) => Some(field),
            Self::MissingArtifact => Some("spec.artifact"),
            Self::ExplicitZeroDisk => Some("spec.resources.disk_bytes"),
            Self::InvalidSandboxRef(_) => Some("sandbox"),
            Self::InvalidInitExit(_) | Self::MissingInitExitStatus => Some("init_exit.status"),
            Self::InvalidExecStatus(_) | Self::MissingExecStatus => Some("exec_completed.status"),
            Self::ZeroSequence => Some("sequence"),
            Self::UnspecifiedPreviousStateAfterFirst { .. } => Some("previous_state"),
            Self::ReasonTooLong { .. } => Some("reason"),
            Self::MessageTooLarge { .. } => Some("message"),
            Self::DuplicateNeed(_) => Some("spec.needs"),
            Self::EmptyArgv | Self::EmptyArgv0 | Self::NulInArgv { .. } => Some("exec.start.argv"),
            Self::EmptyEnvName | Self::DuplicateEnvName(_) | Self::NulInEnv { .. } => {
                Some("exec.start.env")
            }
            Self::EnvTooLarge { .. } => Some("exec.start.env"),
            Self::InvalidCwd(_) => Some("exec.start.working_directory"),
            Self::ExpectedSizeTooLarge { .. } => Some("put_file.start.expected_size"),
            Self::FileTooLarge { .. } | Self::FileSizeMismatch { .. } => Some("put_file"),
            Self::ListPageSizeTooLarge { .. } => Some("list.page_size"),
            Self::DataAfterHalfClose => Some("exec.stdin_chunk"),
            Self::DataAfterCompletion => Some("exec.response"),
            Self::MissingCompletion(field) => Some(field),
        }
    }
}

impl fmt::Display for ConversionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingField(field) => write!(f, "required field `{field}` is missing"),
            Self::MissingArtifact => f.write_str("spec.artifact oneof must be set"),
            Self::EmptyField(field) => write!(f, "field `{field}` must not be empty"),
            Self::FieldTooLong { field, len, max } => {
                write!(f, "field `{field}` is {len} bytes; the maximum is {max}")
            }
            Self::UnknownEnum { field, value } => {
                write!(f, "field `{field}` has unknown enum value {value}")
            }
            Self::UnspecifiedEnum(field) => {
                write!(f, "field `{field}` must not be UNSPECIFIED")
            }
            Self::ExplicitZeroDisk => {
                f.write_str("explicit disk_bytes 0 is invalid; omit the field for no quota")
            }
            Self::ZeroDuration(field) => write!(f, "field `{field}` must be greater than zero"),
            Self::NegativeDuration(field) => {
                write!(f, "field `{field}` must not be negative")
            }
            Self::InvalidDuration {
                field,
                seconds,
                nanos,
            } => write!(
                f,
                "field `{field}` has an invalid duration ({seconds}s, {nanos}ns)"
            ),
            Self::InvalidDomain { field, source } => {
                write!(f, "field `{field}` is invalid: {source}")
            }
            Self::InvalidSandboxRef(source) => write!(f, "invalid sandbox reference: {source}"),
            Self::InvalidInitExit(source) => write!(f, "invalid init exit detail: {source}"),
            Self::InvalidExecStatus(source) => write!(f, "invalid exec status: {source}"),
            Self::MissingInitExitStatus => f.write_str("init_exit.status oneof must be set"),
            Self::MissingExecStatus => f.write_str("exec_completed.status oneof must be set"),
            Self::InvalidTimestamp(field) => write!(f, "field `{field}` is not a valid timestamp"),
            Self::InvalidUsageWindow(reason) => write!(f, "invalid usage window: {reason}"),
            Self::ZeroSequence => f.write_str("event sequence must be greater than zero"),
            Self::UnspecifiedPreviousStateAfterFirst { sequence } => write!(
                f,
                "event {sequence} has UNSPECIFIED previous_state; only the first event may omit it"
            ),
            Self::ReasonTooLong { len, max } => {
                write!(f, "event reason is {len} bytes; the maximum is {max}")
            }
            Self::MessageTooLarge { len, max } => {
                write!(f, "message is {len} bytes; the maximum is {max}")
            }
            Self::ChunkTooLarge { field, len, max } => {
                write!(
                    f,
                    "field `{field}` is {len} bytes; the maximum chunk is {max}"
                )
            }
            Self::EmptyChunk(field) => write!(f, "field `{field}` must not be an empty chunk"),
            Self::MissingFrameStart(frame) => {
                write!(f, "{frame} stream must begin with a start message")
            }
            Self::FrameOrder(reason) => write!(f, "stream frame ordering is invalid: {reason}"),
            Self::DuplicateStart(frame) => {
                write!(f, "{frame} stream contains a second start message")
            }
            Self::DataAfterHalfClose => {
                f.write_str("no input frames are allowed after client half-close")
            }
            Self::DuplicateNeed(need) => write!(f, "spec.needs contains duplicate {need:?}"),
            Self::EmptyArgv => f.write_str("exec.start.argv must not be empty"),
            Self::EmptyArgv0 => f.write_str("exec.start.argv[0] must not be empty"),
            Self::NulInArgv { index } => {
                write!(f, "exec.start.argv[{index}] contains a NUL byte")
            }
            Self::EmptyEnvName => f.write_str("exec.start.env name must not be empty"),
            Self::DuplicateEnvName(name) => {
                write!(f, "exec.start.env contains duplicate name {name:?}")
            }
            Self::NulInEnv { name } => {
                write!(f, "exec.start.env entry {name:?} contains a NUL byte")
            }
            Self::EnvTooLarge { len, max } => {
                write!(f, "exec.start.env is {len} bytes; the maximum is {max}")
            }
            Self::InvalidCwd(reason) => {
                write!(f, "exec.start.working_directory is invalid: {reason}")
            }
            Self::ExpectedSizeTooLarge { declared, max } => write!(
                f,
                "put_file.start.expected_size is {declared} bytes; the maximum is {max}"
            ),
            Self::FileTooLarge { len, max } => {
                write!(f, "put_file stream is {len} bytes; the maximum is {max}")
            }
            Self::FileSizeMismatch { expected, actual } => write!(
                f,
                "put_file expected {expected} bytes but received {actual}"
            ),
            Self::DataAfterCompletion => {
                f.write_str("no response frames are allowed after ExecCompleted")
            }
            Self::MissingCompletion(frame) => {
                write!(f, "{frame} stream ended without a completion frame")
            }
            Self::ListPageSizeTooLarge { value, max } => {
                write!(f, "list.page_size is {value}; the maximum is {max}")
            }
        }
    }
}

impl Error for ConversionError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::InvalidDomain { source, .. } => Some(source),
            Self::InvalidSandboxRef(source) => Some(source),
            Self::InvalidInitExit(source) | Self::InvalidExecStatus(source) => Some(source),
            _ => None,
        }
    }
}

/// A valid request that the Phase 1 implementation cannot support yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnsupportedError {
    /// A non-zero disk request. Phase 1 can accept no quota and cannot enforce.
    DiskQuota,
    /// A non-empty idempotency key. Phase 1 has no idempotency store.
    Idempotency,
    /// A Wasm artifact. The Wasmtime backend is not implemented in Phase 1.
    WasmModule,
    /// A GPU requirement. Phase 1 has no GPU-capable backend.
    Gpu,
    /// An idle-sleep request. Phase 1 has no checkpoint-capable backend.
    IdleSleep,
    /// A declared workload need. Phase 1 routes none of them.
    WorkloadNeed(WorkloadNeed),
    /// A policy result that requires a backend Phase 1 does not implement.
    HostileTrust,
}

impl UnsupportedError {
    pub const fn code(&self) -> Code {
        match self {
            Self::Idempotency => Code::Unimplemented,
            Self::DiskQuota
            | Self::WasmModule
            | Self::Gpu
            | Self::IdleSleep
            | Self::WorkloadNeed(_)
            | Self::HostileTrust => Code::FailedPrecondition,
        }
    }
}

impl fmt::Display for UnsupportedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DiskQuota => f.write_str(
                "disk quota is not enforceable in Phase 1; omit disk_bytes or request no quota",
            ),
            Self::Idempotency => f.write_str("idempotency keys are not implemented in Phase 1"),
            Self::WasmModule => f.write_str("Wasm workloads are not supported in Phase 1"),
            Self::Gpu => f.write_str("GPU workloads are not supported in Phase 1"),
            Self::IdleSleep => f.write_str(
                "idle_sleep_after requires checkpoint support, which Phase 1 does not implement",
            ),
            Self::WorkloadNeed(need) => {
                write!(f, "workload need {need:?} is not supported in Phase 1")
            }
            Self::HostileTrust => {
                f.write_str("Hostile effective trust requires a backend not implemented in Phase 1")
            }
        }
    }
}

impl Error for UnsupportedError {}

/// A policy-stage error. These are not conversion failures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyError {
    /// The server did not populate the required effective trust.
    MissingEffectiveTrust,
    /// The server sent an unknown effective-trust value.
    UnknownEffectiveTrust { value: i32 },
}

impl PolicyError {
    pub const fn code(&self) -> Code {
        // A response with a missing or unknown server-computed trust value is a
        // server invariant violation, not a client permission decision.
        Code::Internal
    }
}

impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingEffectiveTrust => {
                f.write_str("sandbox response must populate effective_trust")
            }
            Self::UnknownEffectiveTrust { value } => {
                write!(f, "sandbox response has unknown effective_trust {value}")
            }
        }
    }
}

impl Error for PolicyError {}

/// The three stages stay distinct at the API boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiError {
    Conversion(ConversionError),
    Unsupported(UnsupportedError),
    Policy(PolicyError),
}

impl ApiError {
    pub const fn code(&self) -> Code {
        match self {
            Self::Conversion(_) => Code::InvalidArgument,
            Self::Unsupported(error) => error.code(),
            Self::Policy(error) => error.code(),
        }
    }

    pub fn to_detail(&self) -> pb::ErrorDetail {
        match self {
            Self::Conversion(error) => pb::ErrorDetail {
                code: pb::ErrorCode::InvalidArgument as i32,
                stage: pb::ErrorStage::Conversion as i32,
                field: error.field().unwrap_or_default().to_owned(),
                message: error.to_string(),
                detail: None,
            },
            Self::Unsupported(error) => pb::ErrorDetail {
                code: match error.code() {
                    Code::Unimplemented => pb::ErrorCode::Unimplemented as i32,
                    Code::FailedPrecondition => pb::ErrorCode::FailedPrecondition as i32,
                    _ => pb::ErrorCode::Internal as i32,
                },
                stage: pb::ErrorStage::Capability as i32,
                field: String::new(),
                message: error.to_string(),
                detail: None,
            },
            Self::Policy(error) => pb::ErrorDetail {
                code: pb::ErrorCode::Internal as i32,
                stage: pb::ErrorStage::Policy as i32,
                field: "effective_trust".to_owned(),
                message: error.to_string(),
                detail: None,
            },
        }
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conversion(error) => write!(f, "{error}"),
            Self::Unsupported(error) => write!(f, "{error}"),
            Self::Policy(error) => write!(f, "{error}"),
        }
    }
}

impl Error for ApiError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Conversion(error) => Some(error),
            Self::Unsupported(error) => Some(error),
            Self::Policy(error) => Some(error),
        }
    }
}

impl From<ConversionError> for ApiError {
    fn from(error: ConversionError) -> Self {
        Self::Conversion(error)
    }
}

impl From<UnsupportedError> for ApiError {
    fn from(error: UnsupportedError) -> Self {
        Self::Unsupported(error)
    }
}

impl From<PolicyError> for ApiError {
    fn from(error: PolicyError) -> Self {
        Self::Policy(error)
    }
}

// --------------------------------------------------
// Create
// --------------------------------------------------

/// A validated create request. Phase 1 rejects non-empty idempotency keys, so
/// `idempotency_key` is `None` on every successful plan today; it is kept so a
/// future implementation cannot silently drop the value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatePlan {
    pub spec: WorkloadSpec,
    pub idempotency_key: Option<String>,
}

/// Convert a create request, then apply the Phase 1 support checks.
///
/// Order: wire conversion (invalid argument) → global Phase 1 capability checks
/// (`FAILED_PRECONDITION`/`UNIMPLEMENTED`). Classification is not performed here;
/// when it lands it must run after these global checks.
pub fn convert_create_request(
    request: pb::CreateRequest,
    policy: TrustPolicy,
) -> Result<CreatePlan, ApiError> {
    let spec = request.spec.ok_or(ConversionError::MissingField("spec"))?;
    let spec = convert_workload_spec(spec, policy)?;

    let idempotency_key = match request.idempotency_key {
        None => None,
        Some(key) if key.is_empty() => {
            return Err(ConversionError::EmptyField("idempotency_key").into());
        }
        Some(key) if key.len() > MAX_IDEMPOTENCY_KEY_LEN => {
            return Err(ConversionError::FieldTooLong {
                field: "idempotency_key",
                len: key.len(),
                max: MAX_IDEMPOTENCY_KEY_LEN,
            }
            .into());
        }
        Some(key) => Some(key),
    };

    validate_phase1_support(&spec, idempotency_key.as_deref())?;

    Ok(CreatePlan {
        spec,
        idempotency_key,
    })
}

/// Global Phase 1 capability checks. These run before any backend
/// classification; a workload must not be classified as Wasm and then have its
/// GPU, need, or disk request silently ignored.
///
/// Phase 1 implements only the gVisor backend. Wasm, all declared needs, GPU,
/// a non-zero disk quota, and an effective Hostile trust are unsupported.
pub fn validate_phase1_support(
    spec: &WorkloadSpec,
    idempotency_key: Option<&str>,
) -> Result<(), UnsupportedError> {
    if idempotency_key.is_some() {
        return Err(UnsupportedError::Idempotency);
    }

    if spec.limits().disk().is_some() {
        return Err(UnsupportedError::DiskQuota);
    }

    if matches!(spec.artifact(), WorkloadArtifact::WasmModule { .. }) {
        return Err(UnsupportedError::WasmModule);
    }

    if let Some(need) = spec.needs().iter().next() {
        return Err(UnsupportedError::WorkloadNeed(*need));
    }

    if spec.needs_gpu() {
        return Err(UnsupportedError::Gpu);
    }

    if spec.idle_sleep_after().is_some() {
        return Err(UnsupportedError::IdleSleep);
    }

    if spec.security().effective_trust() == TrustLevel::Hostile {
        return Err(UnsupportedError::HostileTrust);
    }

    Ok(())
}

/// Convert a wire workload spec into the validated domain type.
pub fn convert_workload_spec(
    value: pb::WorkloadSpec,
    policy: TrustPolicy,
) -> Result<WorkloadSpec, ConversionError> {
    let resources = value
        .resources
        .ok_or(ConversionError::MissingField("spec.resources"))?;
    let limits = convert_resource_limits(&resources)?;

    let artifact = match value.artifact.ok_or(ConversionError::MissingArtifact)? {
        pb::workload_spec::Artifact::Image(image) => {
            let digest = ArtifactDigest::new(image.digest).map_err(|source| {
                ConversionError::InvalidDomain {
                    field: "spec.artifact.image.digest",
                    source,
                }
            })?;
            WorkloadArtifact::OciImage { digest }
        }
        pb::workload_spec::Artifact::WasmModule(module) => {
            let digest = ArtifactDigest::new(module.digest).map_err(|source| {
                ConversionError::InvalidDomain {
                    field: "spec.artifact.wasm_module.digest",
                    source,
                }
            })?;
            WorkloadArtifact::WasmModule { digest }
        }
    };

    let declared_trust = match value.declared_trust {
        None => TrustLevel::Untrusted,
        Some(raw) => convert_trust("spec.declared_trust", raw)?,
    };

    let mut needs = BTreeSet::new();
    for raw in value.needs {
        let need = convert_need("spec.needs", raw)?;
        if !needs.insert(need) {
            return Err(ConversionError::DuplicateNeed(need));
        }
    }

    let hostname = value
        .hostname
        .map(|hostname| {
            Hostname::new(hostname).map_err(|source| ConversionError::InvalidDomain {
                field: "spec.hostname",
                source,
            })
        })
        .transpose()?;

    let ttl = convert_duration("spec.ttl", value.ttl.as_ref())?;
    let idle_sleep_after =
        convert_duration("spec.idle_sleep_after", value.idle_sleep_after.as_ref())?;

    let security = SecurityContext::evaluate(declared_trust, policy);

    WorkloadSpec::new(WorkloadSpecParams {
        artifact,
        limits,
        hostname,
        timing: WorkloadTiming {
            ttl,
            idle_sleep_after,
        },
        security,
        needs,
        needs_gpu: value.needs_gpu,
    })
    .map_err(|source| ConversionError::InvalidDomain {
        field: workload_spec_error_field(&source),
        source,
    })
}

/// Name the failing field instead of collapsing every spec error to `spec`.
fn workload_spec_error_field(source: &ValidationError) -> &'static str {
    match source {
        ValidationError::ZeroDuration(TimingField::Ttl) => "spec.ttl",
        ValidationError::ZeroDuration(TimingField::IdleSleepAfter) => "spec.idle_sleep_after",
        _ => "spec",
    }
}

fn convert_resource_limits(value: &pb::ResourceLimits) -> Result<ResourceLimits, ConversionError> {
    let cpu_raw = value.cpu_millicores.ok_or(ConversionError::MissingField(
        "spec.resources.cpu_millicores",
    ))?;
    let cpu = CpuMillicores::new(cpu_raw).map_err(|source| ConversionError::InvalidDomain {
        field: "spec.resources.cpu_millicores",
        source,
    })?;

    let memory_raw = value
        .memory_bytes
        .ok_or(ConversionError::MissingField("spec.resources.memory_bytes"))?;
    let memory = MemoryBytes::new(memory_raw).map_err(|source| ConversionError::InvalidDomain {
        field: "spec.resources.memory_bytes",
        source,
    })?;

    let disk = match value.disk_bytes {
        None => None,
        Some(0) => return Err(ConversionError::ExplicitZeroDisk),
        Some(bytes) => {
            Some(
                DiskBytes::new(bytes).map_err(|source| ConversionError::InvalidDomain {
                    field: "spec.resources.disk_bytes",
                    source,
                })?,
            )
        }
    };

    Ok(ResourceLimits::new(cpu, memory, disk))
}

fn convert_duration(
    field: &'static str,
    value: Option<&pb::prost_types::Duration>,
) -> Result<Option<Duration>, ConversionError> {
    let Some(value) = value else {
        return Ok(None);
    };

    if value.seconds < 0 {
        return Err(ConversionError::NegativeDuration(field));
    }

    if !(0..1_000_000_000).contains(&value.nanos) {
        return Err(ConversionError::InvalidDuration {
            field,
            seconds: value.seconds,
            nanos: value.nanos,
        });
    }

    if value.seconds == 0 && value.nanos == 0 {
        return Err(ConversionError::ZeroDuration(field));
    }

    if value.seconds as u64 > MAX_PROTO_DURATION_SECONDS {
        return Err(ConversionError::InvalidDuration {
            field,
            seconds: value.seconds,
            nanos: value.nanos,
        });
    }

    Ok(Some(Duration::new(
        value.seconds as u64,
        value.nanos as u32,
    )))
}

// --------------------------------------------------
// Enums
// --------------------------------------------------

fn convert_state(field: &'static str, raw: i32) -> Result<SandboxState, ConversionError> {
    match pb::SandboxState::try_from(raw) {
        Ok(pb::SandboxState::Unspecified) => Err(ConversionError::UnspecifiedEnum(field)),
        Ok(pb::SandboxState::Pending) => Ok(SandboxState::Pending),
        Ok(pb::SandboxState::Creating) => Ok(SandboxState::Creating),
        Ok(pb::SandboxState::Running) => Ok(SandboxState::Running),
        Ok(pb::SandboxState::Sleeping) => Ok(SandboxState::Sleeping),
        Ok(pb::SandboxState::Failed) => Ok(SandboxState::Failed),
        Ok(pb::SandboxState::Lost) => Ok(SandboxState::Lost),
        Ok(pb::SandboxState::Terminating) => Ok(SandboxState::Terminating),
        Ok(pb::SandboxState::Gone) => Ok(SandboxState::Gone),
        Err(_) => Err(ConversionError::UnknownEnum { field, value: raw }),
    }
}

/// The first creation event has no previous state. Every later event must name
/// one, so UNSPECIFIED is allowed only here.
fn convert_previous_state(raw: i32) -> Result<Option<SandboxState>, ConversionError> {
    match pb::SandboxState::try_from(raw) {
        Ok(pb::SandboxState::Unspecified) => Ok(None),
        Ok(pb::SandboxState::Pending) => Ok(Some(SandboxState::Pending)),
        Ok(pb::SandboxState::Creating) => Ok(Some(SandboxState::Creating)),
        Ok(pb::SandboxState::Running) => Ok(Some(SandboxState::Running)),
        Ok(pb::SandboxState::Sleeping) => Ok(Some(SandboxState::Sleeping)),
        Ok(pb::SandboxState::Failed) => Ok(Some(SandboxState::Failed)),
        Ok(pb::SandboxState::Lost) => Ok(Some(SandboxState::Lost)),
        Ok(pb::SandboxState::Terminating) => Ok(Some(SandboxState::Terminating)),
        Ok(pb::SandboxState::Gone) => Ok(Some(SandboxState::Gone)),
        Err(_) => Err(ConversionError::UnknownEnum {
            field: "previous_state",
            value: raw,
        }),
    }
}

fn convert_trust(field: &'static str, raw: i32) -> Result<TrustLevel, ConversionError> {
    match pb::TrustLevel::try_from(raw) {
        Ok(pb::TrustLevel::Unspecified) => Err(ConversionError::UnspecifiedEnum(field)),
        Ok(pb::TrustLevel::Trusted) => Ok(TrustLevel::Trusted),
        Ok(pb::TrustLevel::Untrusted) => Ok(TrustLevel::Untrusted),
        Ok(pb::TrustLevel::Hostile) => Ok(TrustLevel::Hostile),
        Err(_) => Err(ConversionError::UnknownEnum { field, value: raw }),
    }
}

fn convert_need(field: &'static str, raw: i32) -> Result<WorkloadNeed, ConversionError> {
    match pb::WorkloadNeed::try_from(raw) {
        Ok(pb::WorkloadNeed::Unspecified) => Err(ConversionError::UnspecifiedEnum(field)),
        Ok(pb::WorkloadNeed::Docker) => Ok(WorkloadNeed::Docker),
        Ok(pb::WorkloadNeed::Kvm) => Ok(WorkloadNeed::Kvm),
        Ok(pb::WorkloadNeed::NestedVirt) => Ok(WorkloadNeed::NestedVirt),
        Err(_) => Err(ConversionError::UnknownEnum { field, value: raw }),
    }
}

fn convert_backend(field: &'static str, raw: i32) -> Result<pb::BackendType, ConversionError> {
    match pb::BackendType::try_from(raw) {
        Ok(pb::BackendType::Unspecified) => Err(ConversionError::UnspecifiedEnum(field)),
        Ok(backend) => Ok(backend),
        Err(_) => Err(ConversionError::UnknownEnum { field, value: raw }),
    }
}

fn state_to_wire(state: SandboxState) -> i32 {
    match state {
        SandboxState::Pending => pb::SandboxState::Pending as i32,
        SandboxState::Creating => pb::SandboxState::Creating as i32,
        SandboxState::Running => pb::SandboxState::Running as i32,
        SandboxState::Sleeping => pb::SandboxState::Sleeping as i32,
        SandboxState::Failed => pb::SandboxState::Failed as i32,
        SandboxState::Lost => pb::SandboxState::Lost as i32,
        SandboxState::Terminating => pb::SandboxState::Terminating as i32,
        SandboxState::Gone => pb::SandboxState::Gone as i32,
    }
}

fn trust_to_wire(trust: TrustLevel) -> i32 {
    match trust {
        TrustLevel::Trusted => pb::TrustLevel::Trusted as i32,
        TrustLevel::Untrusted => pb::TrustLevel::Untrusted as i32,
        TrustLevel::Hostile => pb::TrustLevel::Hostile as i32,
    }
}

#[cfg(test)]
fn need_to_wire(need: WorkloadNeed) -> i32 {
    match need {
        WorkloadNeed::Docker => pb::WorkloadNeed::Docker as i32,
        WorkloadNeed::Kvm => pb::WorkloadNeed::Kvm as i32,
        WorkloadNeed::NestedVirt => pb::WorkloadNeed::NestedVirt as i32,
    }
}

// --------------------------------------------------
// Sandbox references, responses, and List
// --------------------------------------------------

/// Validate a wire sandbox reference. Generation zero is rejected.
pub fn convert_sandbox_ref(value: &pb::SandboxRef) -> Result<SandboxRef, ConversionError> {
    let id = SandboxId::new(value.sandbox_id.clone()).map_err(|source| {
        ConversionError::InvalidDomain {
            field: "sandbox.sandbox_id",
            source,
        }
    })?;

    SandboxRef::new(id, value.generation).map_err(ConversionError::InvalidSandboxRef)
}

/// A validated read-only view of a sandbox response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxView {
    pub reference: SandboxRef,
    pub state: SandboxState,
    pub backend: pb::BackendType,
    pub version: u64,
    pub created_at: Option<SystemTime>,
    pub effective_trust: TrustLevel,
    pub pinned: bool,
}

/// Validate the parts of a sandbox response a client may rely on.
///
/// `created_at` is optional in Phase 1; when present it must be a valid
/// timestamp. `effective_trust` is required and is never defaulted. `backend`
/// must be assigned and known.
pub fn convert_sandbox_response(value: &pb::SandboxResponse) -> Result<SandboxView, ApiError> {
    let id = SandboxId::new(value.sandbox_id.clone()).map_err(|source| {
        ConversionError::InvalidDomain {
            field: "sandbox_id",
            source,
        }
    })?;
    let reference =
        SandboxRef::new(id, value.generation).map_err(ConversionError::InvalidSandboxRef)?;

    let state = convert_state("state", value.state)?;
    let backend = convert_backend("backend", value.backend)?;
    let created_at = value
        .created_at
        .as_ref()
        .map(|timestamp| convert_timestamp("created_at", Some(timestamp)))
        .transpose()?;

    let effective_trust = match value.effective_trust {
        None => return Err(PolicyError::MissingEffectiveTrust.into()),
        Some(raw) => effective_trust_from_wire(raw)?,
    };

    Ok(SandboxView {
        reference,
        state,
        backend,
        version: value.version,
        created_at,
        effective_trust,
        pinned: value.pinned,
    })
}

/// Validate the required, server-computed effective trust.
pub fn effective_trust_from_wire(raw: i32) -> Result<TrustLevel, PolicyError> {
    match pb::TrustLevel::try_from(raw) {
        Ok(pb::TrustLevel::Unspecified) => Err(PolicyError::MissingEffectiveTrust),
        Ok(pb::TrustLevel::Trusted) => Ok(TrustLevel::Trusted),
        Ok(pb::TrustLevel::Untrusted) => Ok(TrustLevel::Untrusted),
        Ok(pb::TrustLevel::Hostile) => Ok(TrustLevel::Hostile),
        Err(_) => Err(PolicyError::UnknownEffectiveTrust { value: raw }),
    }
}

/// Build a response from the aggregate. The server-computed effective trust is
/// always populated. `created_at` is optional in Phase 1 and is absent until
/// the daemon records a timestamp.
///
/// Phase 1 assumptions are deliberate: gVisor is the only backend, pinning is
/// operator-only and disabled, and no creation timestamp exists yet. When the
/// aggregate or store carries those facts, this builder must read them instead
/// of keeping the constants.
pub fn sandbox_response(sandbox: &Sandbox) -> pb::SandboxResponse {
    pb::SandboxResponse {
        sandbox_id: sandbox.id().as_str().to_owned(),
        generation: sandbox.generation(),
        state: state_to_wire(sandbox.state()),
        backend: pb::BackendType::Gvisor as i32,
        version: sandbox.version(),
        created_at: None,
        effective_trust: Some(trust_to_wire(sandbox.spec().security().effective_trust())),
        pinned: false,
    }
}

/// Build a read-only List summary from the aggregate.
pub fn sandbox_summary(sandbox: &Sandbox) -> pb::SandboxSummary {
    pb::SandboxSummary {
        sandbox_id: sandbox.id().as_str().to_owned(),
        generation: sandbox.generation(),
        state: state_to_wire(sandbox.state()),
        backend: pb::BackendType::Gvisor as i32,
        version: sandbox.version(),
        created_at: None,
        pinned: false,
    }
}

/// Validate a List request. Keyset tokens are opaque and tenant-bound.
pub fn validate_list_request(request: &pb::ListRequest) -> Result<(), ConversionError> {
    if request.page_size > MAX_LIST_PAGE_SIZE {
        return Err(ConversionError::ListPageSizeTooLarge {
            value: request.page_size,
            max: MAX_LIST_PAGE_SIZE,
        });
    }
    Ok(())
}

// --------------------------------------------------
// Init exit and events
// --------------------------------------------------

/// Convert a typed init-exit detail. Exactly one status must be present.
pub fn convert_init_exit(value: &pb::InitExit) -> Result<InitExit, ConversionError> {
    match value.status {
        None => Err(ConversionError::MissingInitExitStatus),
        Some(pb::init_exit::Status::ExitCode(code)) => {
            InitExit::exit_code_from_wire(code).map_err(ConversionError::InvalidInitExit)
        }
        Some(pb::init_exit::Status::Signal(signal)) => {
            InitExit::signal(signal).map_err(ConversionError::InvalidInitExit)
        }
        Some(pb::init_exit::Status::Unavailable(())) => Ok(InitExit::Unavailable),
    }
}

/// Render a typed init-exit detail for the wire. No status is fabricated.
pub fn init_exit_to_wire(value: InitExit) -> pb::InitExit {
    let status = match value {
        InitExit::ExitCode(code) => pb::init_exit::Status::ExitCode(u32::from(code)),
        InitExit::Signal(signal) => pb::init_exit::Status::Signal(u32::from(signal)),
        InitExit::Unavailable => pb::init_exit::Status::Unavailable(()),
    };

    pb::InitExit {
        status: Some(status),
    }
}

/// A validated lifecycle-event view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxEventView {
    pub sequence: u64,
    /// `None` only for the first creation event, where the wire value is
    /// `SANDBOX_STATE_UNSPECIFIED`.
    pub previous_state: Option<SandboxState>,
    pub current_state: SandboxState,
    pub occurred_at: SystemTime,
    pub reason: String,
    pub init_exit: Option<InitExit>,
}

/// Validate a wire lifecycle event, including its optional typed detail.
pub fn convert_sandbox_event(
    value: &pb::SandboxEvent,
) -> Result<SandboxEventView, ConversionError> {
    if value.sequence == 0 {
        return Err(ConversionError::ZeroSequence);
    }

    let previous_state = convert_previous_state(value.previous_state)?;
    if previous_state.is_none() && value.sequence != 1 {
        return Err(ConversionError::UnspecifiedPreviousStateAfterFirst {
            sequence: value.sequence,
        });
    }
    let current_state = convert_state("current_state", value.current_state)?;
    let occurred_at = convert_timestamp("occurred_at", value.occurred_at.as_ref())?;

    if value.reason.len() > MAX_EVENT_REASON_LEN {
        return Err(ConversionError::ReasonTooLong {
            len: value.reason.len(),
            max: MAX_EVENT_REASON_LEN,
        });
    }

    let init_exit = match &value.detail {
        None => None,
        Some(pb::sandbox_event::Detail::InitExit(detail)) => Some(convert_init_exit(detail)?),
    };

    Ok(SandboxEventView {
        sequence: value.sequence,
        previous_state,
        current_state,
        occurred_at,
        reason: value.reason.clone(),
        init_exit,
    })
}

fn convert_timestamp(
    field: &'static str,
    value: Option<&pb::prost_types::Timestamp>,
) -> Result<SystemTime, ConversionError> {
    let value = value.ok_or(ConversionError::MissingField(field))?;

    if value.seconds < 0
        || value.seconds > MAX_PROTO_TIMESTAMP_SECONDS
        || !(0..1_000_000_000).contains(&value.nanos)
    {
        return Err(ConversionError::InvalidTimestamp(field));
    }

    UNIX_EPOCH
        .checked_add(Duration::new(value.seconds as u64, value.nanos as u32))
        .ok_or(ConversionError::InvalidTimestamp(field))
}

// --------------------------------------------------
// Exec and file framing
// --------------------------------------------------

/// One validated exec request frame.
#[derive(Debug, Clone, PartialEq)]
pub enum ExecFrame {
    Start(pb::ExecStart),
    Stdin(Vec<u8>),
}

/// One validated exec response frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecResponseFrame {
    Started(pb::ExecStarted),
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
    Completed(ExecCompletion),
}

/// A process completion with at most one of an exit code or a signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecStatus {
    ExitCode(u8),
    Signal(u8),
}

/// A completion plus the truncation indicator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecCompletion {
    pub status: ExecStatus,
    pub truncated: bool,
}

/// Validate one exec request message. Ordering (exactly one `Start` first) is
/// enforced by the streaming handler; this function validates the message shape,
/// start fields, and the 64 KiB chunk bound.
pub fn frame_exec(request: pb::ExecRequest) -> Result<ExecFrame, ConversionError> {
    match request.payload {
        None => Err(ConversionError::MissingFrameStart("exec")),
        Some(pb::exec_request::Payload::Start(start)) => {
            validate_exec_start(&start)?;
            Ok(ExecFrame::Start(start))
        }
        Some(pb::exec_request::Payload::StdinChunk(chunk)) => {
            validate_chunk("exec.stdin_chunk", chunk.len(), EXEC_CHUNK_BYTES)?;
            Ok(ExecFrame::Stdin(chunk))
        }
    }
}

fn validate_exec_start(start: &pb::ExecStart) -> Result<(), ConversionError> {
    let sandbox = start
        .sandbox
        .as_ref()
        .ok_or(ConversionError::MissingField("exec.start.sandbox"))?;
    convert_sandbox_ref(sandbox)?;

    if start.argv.is_empty() {
        return Err(ConversionError::EmptyArgv);
    }
    if start.argv[0].is_empty() {
        return Err(ConversionError::EmptyArgv0);
    }

    for (index, argument) in start.argv.iter().enumerate() {
        if argument.contains('\0') {
            return Err(ConversionError::NulInArgv { index });
        }
    }

    let mut seen = BTreeSet::new();
    let mut env_bytes = 0usize;
    for entry in &start.env {
        if entry.name.is_empty() {
            return Err(ConversionError::EmptyEnvName);
        }
        if !seen.insert(entry.name.clone()) {
            return Err(ConversionError::DuplicateEnvName(entry.name.clone()));
        }
        if entry.name.contains('\0') || entry.value.contains('\0') {
            return Err(ConversionError::NulInEnv {
                name: entry.name.clone(),
            });
        }
        env_bytes = env_bytes
            .checked_add(entry.name.len())
            .and_then(|total| total.checked_add(entry.value.len()))
            .and_then(|total| total.checked_add(1))
            .ok_or(ConversionError::EnvTooLarge {
                len: usize::MAX,
                max: MAX_EXEC_ENV_BYTES,
            })?;
        if env_bytes > MAX_EXEC_ENV_BYTES {
            return Err(ConversionError::EnvTooLarge {
                len: env_bytes,
                max: MAX_EXEC_ENV_BYTES,
            });
        }
    }

    if let Some(working_directory) = &start.working_directory {
        validate_working_directory(working_directory)?;
    }

    Ok(())
}

fn validate_working_directory(working_directory: &str) -> Result<(), ConversionError> {
    if working_directory.is_empty() {
        return Err(ConversionError::InvalidCwd("must not be empty"));
    }
    if working_directory.contains('\0') {
        return Err(ConversionError::InvalidCwd("must not contain NUL"));
    }
    if working_directory.starts_with('/') {
        return Err(ConversionError::InvalidCwd("must be sandbox-relative"));
    }
    if working_directory
        .split('/')
        .any(|component| component == "..")
    {
        return Err(ConversionError::InvalidCwd("must not contain '..'"));
    }
    Ok(())
}

/// Validate one exec response message.
pub fn frame_exec_response(
    response: pb::ExecResponse,
) -> Result<ExecResponseFrame, ConversionError> {
    match response.payload {
        None => Err(ConversionError::MissingFrameStart("exec response")),
        Some(pb::exec_response::Payload::Started(started)) => {
            Ok(ExecResponseFrame::Started(started))
        }
        Some(pb::exec_response::Payload::StdoutChunk(chunk)) => {
            validate_chunk("exec.stdout_chunk", chunk.len(), EXEC_CHUNK_BYTES)?;
            Ok(ExecResponseFrame::Stdout(chunk))
        }
        Some(pb::exec_response::Payload::StderrChunk(chunk)) => {
            validate_chunk("exec.stderr_chunk", chunk.len(), EXEC_CHUNK_BYTES)?;
            Ok(ExecResponseFrame::Stderr(chunk))
        }
        Some(pb::exec_response::Payload::Completed(completed)) => Ok(ExecResponseFrame::Completed(
            convert_exec_completion(&completed)?,
        )),
    }
}

/// Validate an exec completion status and truncation indicator. Exit code zero
/// is a present value.
pub fn convert_exec_completion(
    value: &pb::ExecCompleted,
) -> Result<ExecCompletion, ConversionError> {
    let status = match value.status {
        None => return Err(ConversionError::MissingExecStatus),
        Some(pb::exec_completed::Status::ExitCode(code)) => {
            match InitExit::exit_code_from_wire(code) {
                Ok(InitExit::ExitCode(code)) => ExecStatus::ExitCode(code),
                Ok(_) => unreachable!("exit-code conversion returned another variant"),
                Err(source) => return Err(ConversionError::InvalidExecStatus(source)),
            }
        }
        Some(pb::exec_completed::Status::Signal(signal)) => match InitExit::signal(signal) {
            Ok(InitExit::Signal(signal)) => ExecStatus::Signal(signal),
            Ok(_) => unreachable!("signal conversion returned another variant"),
            Err(source) => return Err(ConversionError::InvalidExecStatus(source)),
        },
    };

    Ok(ExecCompletion {
        status,
        truncated: value.truncated,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExecResponsePhase {
    AwaitStarted,
    Streaming,
    Completed,
}

/// Enforces Exec response ordering: exactly one `started`, output, then exactly
/// one `completed`, with nothing after completion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecResponseSequencer {
    phase: ExecResponsePhase,
}

impl ExecResponseSequencer {
    pub const fn new() -> Self {
        Self {
            phase: ExecResponsePhase::AwaitStarted,
        }
    }

    pub fn accept(
        &mut self,
        response: pb::ExecResponse,
    ) -> Result<ExecResponseFrame, ConversionError> {
        let frame = frame_exec_response(response)?;

        match (self.phase, &frame) {
            (ExecResponsePhase::AwaitStarted, ExecResponseFrame::Started(_)) => {
                self.phase = ExecResponsePhase::Streaming;
                Ok(frame)
            }
            (
                ExecResponsePhase::AwaitStarted,
                ExecResponseFrame::Stdout(_)
                | ExecResponseFrame::Stderr(_)
                | ExecResponseFrame::Completed(_),
            ) => Err(ConversionError::FrameOrder("exec.started must be first")),
            (ExecResponsePhase::Streaming, ExecResponseFrame::Started(_)) => {
                Err(ConversionError::DuplicateStart("exec response"))
            }
            (
                ExecResponsePhase::Streaming,
                ExecResponseFrame::Stdout(_) | ExecResponseFrame::Stderr(_),
            ) => Ok(frame),
            (ExecResponsePhase::Streaming, ExecResponseFrame::Completed(_)) => {
                self.phase = ExecResponsePhase::Completed;
                Ok(frame)
            }
            (ExecResponsePhase::Completed, _) => Err(ConversionError::DataAfterCompletion),
        }
    }

    /// Whether the `started` frame has been accepted.
    pub const fn started(&self) -> bool {
        !matches!(self.phase, ExecResponsePhase::AwaitStarted)
    }

    /// Whether the completion frame has been accepted.
    pub const fn completed(&self) -> bool {
        matches!(self.phase, ExecResponsePhase::Completed)
    }

    /// Call when the response stream ends. A clean stream ends after exactly one
    /// completion frame.
    pub fn finish(&self) -> Result<(), ConversionError> {
        match self.phase {
            ExecResponsePhase::AwaitStarted => {
                Err(ConversionError::MissingFrameStart("exec response"))
            }
            ExecResponsePhase::Streaming => {
                Err(ConversionError::MissingCompletion("exec response"))
            }
            ExecResponsePhase::Completed => Ok(()),
        }
    }
}

impl Default for ExecResponseSequencer {
    fn default() -> Self {
        Self::new()
    }
}

/// One validated PutFile request frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PutFileFrame {
    Start(pb::PutFileStart),
    Chunk(Vec<u8>),
}

/// One validated GetFile response frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GetFileFrame {
    Start(pb::GetFileMetadata),
    Chunk(Vec<u8>),
}

/// Validate one PutFile request message. The declared size is checked against
/// the transfer limit before any byte is written.
pub fn frame_put_file(request: pb::PutFileRequest) -> Result<PutFileFrame, ConversionError> {
    match request.payload {
        None => Err(ConversionError::MissingFrameStart("put_file")),
        Some(pb::put_file_request::Payload::Start(start)) => {
            if let Some(sandbox) = start.sandbox.as_ref() {
                convert_sandbox_ref(sandbox)?;
            } else {
                return Err(ConversionError::MissingField("put_file.start.sandbox"));
            }
            if let Some(expected) = start.expected_size
                && expected > MAX_FILE_BYTES
            {
                return Err(ConversionError::ExpectedSizeTooLarge {
                    declared: expected,
                    max: MAX_FILE_BYTES,
                });
            }
            Ok(PutFileFrame::Start(start))
        }
        Some(pb::put_file_request::Payload::Chunk(chunk)) => {
            validate_chunk("put_file.chunk", chunk.len(), FILE_CHUNK_BYTES)?;
            Ok(PutFileFrame::Chunk(chunk))
        }
    }
}

/// Validate one GetFile response message.
pub fn frame_get_file(response: pb::GetFileResponse) -> Result<GetFileFrame, ConversionError> {
    match response.payload {
        None => Err(ConversionError::MissingFrameStart("get_file response")),
        Some(pb::get_file_response::Payload::Metadata(metadata)) => {
            Ok(GetFileFrame::Start(metadata))
        }
        Some(pb::get_file_response::Payload::Chunk(chunk)) => {
            validate_chunk("get_file.chunk", chunk.len(), FILE_CHUNK_BYTES)?;
            Ok(GetFileFrame::Chunk(chunk))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExecPhase {
    AwaitStart,
    Streaming,
    InputClosed,
}

/// Enforces Exec request ordering: exactly one start, then stdin, then only
/// half-close. Unit 7 uses this around the transport stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecSequencer {
    phase: ExecPhase,
}

impl ExecSequencer {
    pub const fn new() -> Self {
        Self {
            phase: ExecPhase::AwaitStart,
        }
    }

    pub fn accept(&mut self, request: pb::ExecRequest) -> Result<ExecFrame, ConversionError> {
        let frame = frame_exec(request)?;

        match (self.phase, &frame) {
            (ExecPhase::AwaitStart, ExecFrame::Start(_)) => {
                self.phase = ExecPhase::Streaming;
                Ok(frame)
            }
            (ExecPhase::AwaitStart, ExecFrame::Stdin(_)) => {
                Err(ConversionError::FrameOrder("exec.start must be first"))
            }
            (ExecPhase::Streaming, ExecFrame::Start(_)) => {
                Err(ConversionError::DuplicateStart("exec"))
            }
            (ExecPhase::Streaming, ExecFrame::Stdin(_)) => Ok(frame),
            (ExecPhase::InputClosed, _) => Err(ConversionError::DataAfterHalfClose),
        }
    }

    /// The transport observed a client send-side half-close. No further input
    /// frames are accepted. Repeated half-close is harmless.
    pub fn half_close(&mut self) -> Result<(), ConversionError> {
        match self.phase {
            ExecPhase::AwaitStart => Err(ConversionError::MissingFrameStart("exec")),
            ExecPhase::Streaming => {
                self.phase = ExecPhase::InputClosed;
                Ok(())
            }
            ExecPhase::InputClosed => Ok(()),
        }
    }

    /// Whether at least one frame has been accepted.
    pub const fn started(&self) -> bool {
        !matches!(self.phase, ExecPhase::AwaitStart)
    }

    /// Call when the request stream ends. A stream that ended before any frame
    /// is not a valid Exec, even if the transport closed cleanly.
    pub fn finish(&self) -> Result<(), ConversionError> {
        if self.started() {
            Ok(())
        } else {
            Err(ConversionError::MissingFrameStart("exec"))
        }
    }
}

impl Default for ExecSequencer {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PutFilePhase {
    AwaitStart,
    Streaming,
}

/// Enforces PutFile ordering and the total transfer limit.
///
/// `expected_size` is an early declaration, not a substitute for counting: the
/// sequencer charges every chunk against [`MAX_FILE_BYTES`] and against the
/// declared size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PutFileSequencer {
    phase: PutFilePhase,
    bytes: u64,
    expected_size: Option<u64>,
}

impl PutFileSequencer {
    pub const fn new() -> Self {
        Self {
            phase: PutFilePhase::AwaitStart,
            bytes: 0,
            expected_size: None,
        }
    }

    pub fn accept(&mut self, request: pb::PutFileRequest) -> Result<PutFileFrame, ConversionError> {
        let frame = frame_put_file(request)?;

        match (self.phase, &frame) {
            (PutFilePhase::AwaitStart, PutFileFrame::Start(start)) => {
                self.phase = PutFilePhase::Streaming;
                self.bytes = 0;
                self.expected_size = start.expected_size;
                Ok(frame)
            }
            (PutFilePhase::AwaitStart, PutFileFrame::Chunk(_)) => {
                Err(ConversionError::FrameOrder("put_file.start must be first"))
            }
            (PutFilePhase::Streaming, PutFileFrame::Start(_)) => {
                Err(ConversionError::DuplicateStart("put_file"))
            }
            (PutFilePhase::Streaming, PutFileFrame::Chunk(chunk)) => {
                self.charge(chunk.len() as u64)?;
                Ok(frame)
            }
        }
    }

    /// Whether the required start frame has been accepted.
    pub const fn started(&self) -> bool {
        matches!(self.phase, PutFilePhase::Streaming)
    }

    /// Bytes accepted so far.
    pub const fn bytes(&self) -> u64 {
        self.bytes
    }

    fn charge(&mut self, len: u64) -> Result<(), ConversionError> {
        let next = self
            .bytes
            .checked_add(len)
            .ok_or(ConversionError::FileTooLarge {
                len: u64::MAX,
                max: MAX_FILE_BYTES,
            })?;

        if next > MAX_FILE_BYTES {
            return Err(ConversionError::FileTooLarge {
                len: next,
                max: MAX_FILE_BYTES,
            });
        }

        if let Some(expected) = self.expected_size
            && next > expected
        {
            return Err(ConversionError::FileSizeMismatch {
                expected,
                actual: next,
            });
        }

        self.bytes = next;
        Ok(())
    }

    /// Call when the request stream ends. A stream that ended before the start
    /// frame, or whose byte count differs from a declared `expected_size`, is
    /// invalid.
    pub fn finish(&self) -> Result<(), ConversionError> {
        if !self.started() {
            return Err(ConversionError::MissingFrameStart("put_file"));
        }

        if let Some(expected) = self.expected_size
            && self.bytes != expected
        {
            return Err(ConversionError::FileSizeMismatch {
                expected,
                actual: self.bytes,
            });
        }

        Ok(())
    }
}

impl Default for PutFileSequencer {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GetFilePhase {
    AwaitMetadata,
    Streaming,
}

/// Enforces GetFile response ordering: exactly one metadata frame, then chunks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetFileSequencer {
    phase: GetFilePhase,
}

impl GetFileSequencer {
    pub const fn new() -> Self {
        Self {
            phase: GetFilePhase::AwaitMetadata,
        }
    }

    pub fn accept(
        &mut self,
        response: pb::GetFileResponse,
    ) -> Result<GetFileFrame, ConversionError> {
        let frame = frame_get_file(response)?;

        match (self.phase, &frame) {
            (GetFilePhase::AwaitMetadata, GetFileFrame::Start(_)) => {
                self.phase = GetFilePhase::Streaming;
                Ok(frame)
            }
            (GetFilePhase::AwaitMetadata, GetFileFrame::Chunk(_)) => Err(
                ConversionError::FrameOrder("get_file.metadata must be first"),
            ),
            (GetFilePhase::Streaming, GetFileFrame::Start(_)) => {
                Err(ConversionError::DuplicateStart("get_file"))
            }
            (GetFilePhase::Streaming, GetFileFrame::Chunk(_)) => Ok(frame),
        }
    }

    /// Whether the required metadata frame has been accepted.
    pub const fn started(&self) -> bool {
        matches!(self.phase, GetFilePhase::Streaming)
    }

    /// Call when the response stream ends. A stream that ended before metadata
    /// is invalid.
    pub fn finish(&self) -> Result<(), ConversionError> {
        if self.started() {
            Ok(())
        } else {
            Err(ConversionError::MissingFrameStart("get_file metadata"))
        }
    }
}

impl Default for GetFileSequencer {
    fn default() -> Self {
        Self::new()
    }
}

/// Reject a message larger than the Phase 1 4 MiB discipline.
pub fn validate_message_size(len: usize) -> Result<(), ConversionError> {
    if len > MAX_MESSAGE_BYTES {
        return Err(ConversionError::MessageTooLarge {
            len,
            max: MAX_MESSAGE_BYTES,
        });
    }
    Ok(())
}

fn validate_chunk(field: &'static str, len: usize, max: usize) -> Result<(), ConversionError> {
    if len == 0 {
        return Err(ConversionError::EmptyChunk(field));
    }
    if len > max {
        return Err(ConversionError::ChunkTooLarge { field, len, max });
    }
    Ok(())
}

/// Tracks the shared stdout+stderr budget for one exec.
///
/// Reaching the cap is not an error. `charge` returns how many bytes may still
/// be forwarded; the caller discards the rest, keeps draining the child, and
/// reports the child's real status with `ExecCompleted.truncated = true`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ExecOutputBudget {
    consumed: usize,
    truncated: bool,
}

impl ExecOutputBudget {
    pub const fn new() -> Self {
        Self {
            consumed: 0,
            truncated: false,
        }
    }

    pub const fn consumed(&self) -> usize {
        self.consumed
    }

    pub const fn truncated(&self) -> bool {
        self.truncated
    }

    pub fn remaining(&self) -> usize {
        EXEC_OUTPUT_CAP_BYTES.saturating_sub(self.consumed)
    }

    /// Return the number of bytes that may be forwarded from this chunk. Once
    /// truncated, every later chunk returns zero and is discarded.
    pub fn charge(&mut self, len: usize) -> usize {
        if self.truncated {
            return 0;
        }

        let forward = len.min(self.remaining());
        self.consumed += forward;
        if forward < len {
            self.truncated = true;
        }
        forward
    }
}

// --------------------------------------------------
// Usage
// --------------------------------------------------

/// A validated usage window. `None` endpoints mean the server supplies the
/// default (creation time for `from`, now for `to`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsageWindow {
    pub from: Option<SystemTime>,
    pub to: Option<SystemTime>,
}

/// Validate a usage window.
///
/// `from` absent means since creation and `to` absent means now, so either may
/// be supplied alone. When both are present, `from` must be strictly earlier
/// than `to` and the span must not exceed 30 days.
pub fn convert_usage_window(
    from: Option<&pb::prost_types::Timestamp>,
    to: Option<&pb::prost_types::Timestamp>,
) -> Result<UsageWindow, ConversionError> {
    let from = from
        .map(|timestamp| convert_timestamp("usage.from", Some(timestamp)))
        .transpose()?;
    let to = to
        .map(|timestamp| convert_timestamp("usage.to", Some(timestamp)))
        .transpose()?;

    if let (Some(start), Some(end)) = (from, to) {
        if start >= end {
            return Err(ConversionError::InvalidUsageWindow(
                "from must be earlier than to",
            ));
        }
        let span = end
            .duration_since(start)
            .map_err(|_| ConversionError::InvalidUsageWindow("window is not representable"))?;
        if span > MAX_USAGE_WINDOW {
            return Err(ConversionError::InvalidUsageWindow(
                "window exceeds the 30-day maximum",
            ));
        }
    }

    Ok(UsageWindow { from, to })
}

// --------------------------------------------------
// Typed watch status detail
// --------------------------------------------------

/// Build a typed `OUT_OF_RANGE` status detail for an unavailable replay.
///
/// The stage remains `CAPABILITY` because the stage taxonomy describes the
/// three-stage error pipeline (replay availability is a server-side
/// precondition), while the gRPC code is `OUT_OF_RANGE` as approved.
pub fn watch_out_of_range_detail(
    requested_after_sequence: u64,
    earliest_available_sequence: u64,
) -> pb::ErrorDetail {
    pb::ErrorDetail {
        code: pb::ErrorCode::OutOfRange as i32,
        stage: pb::ErrorStage::Capability as i32,
        field: "after_sequence".to_owned(),
        message: format!(
            "event sequence {requested_after_sequence} is older than the retained sequence \
             {earliest_available_sequence}"
        ),
        detail: Some(pb::error_detail::Detail::WatchOutOfRange(
            pb::WatchOutOfRange {
                requested_after_sequence,
                earliest_available_sequence,
            },
        )),
    }
}

// Constants kept visible so callers do not invent different values.
const _: () = {
    assert!(EXEC_CHUNK_BYTES <= MAX_MESSAGE_BYTES);
    assert!(FILE_CHUNK_BYTES <= MAX_MESSAGE_BYTES);
    assert!(MIN_INIT_SIGNAL < MAX_INIT_SIGNAL);
    assert!(MAX_INIT_EXIT_CODE == u8::MAX);
};

#[cfg(test)]
mod tests;
