use super::*;
use isolane_core::{SandboxId, TenantId};

fn digest() -> String {
    format!("sha256:{}", "a".repeat(64))
}

fn policy() -> TrustPolicy {
    TrustPolicy::preserve_declared()
}

fn resources() -> pb::ResourceLimits {
    pb::ResourceLimits {
        cpu_millicores: Some(1_000),
        memory_bytes: Some(512 * 1024 * 1024),
        disk_bytes: None,
    }
}

fn spec() -> pb::WorkloadSpec {
    pb::WorkloadSpec {
        resources: Some(resources()),
        artifact: Some(pb::workload_spec::Artifact::Image(pb::OciImage {
            digest: digest(),
        })),
        declared_trust: Some(pb::TrustLevel::Untrusted as i32),
        needs: vec![],
        needs_gpu: false,
        hostname: None,
        ttl: None,
        idle_sleep_after: None,
    }
}

fn create_request() -> pb::CreateRequest {
    pb::CreateRequest {
        idempotency_key: None,
        spec: Some(spec()),
    }
}

fn sandbox_ref() -> pb::SandboxRef {
    pb::SandboxRef {
        sandbox_id: "sandbox-1".to_owned(),
        generation: 1,
    }
}

fn response() -> pb::SandboxResponse {
    pb::SandboxResponse {
        sandbox_id: "sandbox-1".to_owned(),
        generation: 1,
        state: pb::SandboxState::Pending as i32,
        backend: pb::BackendType::Gvisor as i32,
        version: 0,
        created_at: None,
        effective_trust: Some(pb::TrustLevel::Untrusted as i32),
        pinned: false,
    }
}

fn timestamp(seconds: i64) -> pb::prost_types::Timestamp {
    pb::prost_types::Timestamp { seconds, nanos: 0 }
}

// --------------------------------------------------
// Enum conversion and presence
// --------------------------------------------------

#[test]
fn unknown_enum_values_are_rejected() {
    let mut value = spec();
    value.declared_trust = Some(99);

    assert_eq!(
        convert_workload_spec(value, policy()),
        Err(ConversionError::UnknownEnum {
            field: "spec.declared_trust",
            value: 99
        })
    );

    let mut bad_response = response();
    bad_response.state = 99;

    assert_eq!(
        convert_sandbox_response(&bad_response),
        Err(ApiError::Conversion(ConversionError::UnknownEnum {
            field: "state",
            value: 99
        }))
    );
}

#[test]
fn unknown_repeated_need_is_rejected() {
    let mut value = spec();
    value.needs = vec![pb::WorkloadNeed::Docker as i32, 99];

    assert_eq!(
        convert_workload_spec(value, policy()),
        Err(ConversionError::UnknownEnum {
            field: "spec.needs",
            value: 99
        })
    );
}

#[test]
fn duplicate_needs_are_rejected_not_collapsed() {
    let mut value = spec();
    value.needs = vec![
        pb::WorkloadNeed::Docker as i32,
        pb::WorkloadNeed::Docker as i32,
    ];

    assert_eq!(
        convert_workload_spec(value, policy()),
        Err(ConversionError::DuplicateNeed(WorkloadNeed::Docker))
    );
}

#[test]
fn absent_declared_trust_defaults_to_untrusted() {
    let mut value = spec();
    value.declared_trust = None;

    let converted = convert_workload_spec(value, policy()).expect("absent trust is valid");
    assert_eq!(converted.security().declared_trust(), TrustLevel::Untrusted);
}

#[test]
fn explicit_unspecified_declared_trust_is_rejected() {
    let mut value = spec();
    value.declared_trust = Some(pb::TrustLevel::Unspecified as i32);

    assert_eq!(
        convert_workload_spec(value, policy()),
        Err(ConversionError::UnspecifiedEnum("spec.declared_trust"))
    );
}

// --------------------------------------------------
// Required nested messages and oneofs
// --------------------------------------------------

#[test]
fn missing_spec_is_rejected() {
    let request = pb::CreateRequest {
        idempotency_key: None,
        spec: None,
    };

    assert_eq!(
        convert_create_request(request, policy()),
        Err(ApiError::Conversion(ConversionError::MissingField("spec")))
    );
}

#[test]
fn missing_resources_is_rejected() {
    let mut value = spec();
    value.resources = None;

    assert_eq!(
        convert_workload_spec(value, policy()),
        Err(ConversionError::MissingField("spec.resources"))
    );
}

#[test]
fn missing_artifact_oneof_is_rejected() {
    let mut value = spec();
    value.artifact = None;

    assert_eq!(
        convert_workload_spec(value, policy()),
        Err(ConversionError::MissingArtifact)
    );
}

#[test]
fn both_artifact_variants_convert() {
    let mut wasm = spec();
    wasm.artifact = Some(pb::workload_spec::Artifact::WasmModule(pb::WasmModule {
        digest: digest(),
    }));

    let converted = convert_workload_spec(wasm, policy()).expect("Wasm artifact is valid");
    assert!(matches!(
        converted.artifact(),
        WorkloadArtifact::WasmModule { .. }
    ));
}

// --------------------------------------------------
// Resource presence and values
// --------------------------------------------------

#[test]
fn absent_cpu_or_memory_is_rejected() {
    let mut cpu = spec();
    cpu.resources.as_mut().expect("resources").cpu_millicores = None;
    assert_eq!(
        convert_workload_spec(cpu, policy()),
        Err(ConversionError::MissingField(
            "spec.resources.cpu_millicores"
        ))
    );

    let mut memory = spec();
    memory.resources.as_mut().expect("resources").memory_bytes = None;
    assert_eq!(
        convert_workload_spec(memory, policy()),
        Err(ConversionError::MissingField("spec.resources.memory_bytes"))
    );
}

#[test]
fn zero_cpu_and_memory_are_rejected() {
    let mut cpu = spec();
    cpu.resources.as_mut().expect("resources").cpu_millicores = Some(0);
    assert!(matches!(
        convert_workload_spec(cpu, policy()),
        Err(ConversionError::InvalidDomain {
            field: "spec.resources.cpu_millicores",
            ..
        })
    ));

    let mut memory = spec();
    memory.resources.as_mut().expect("resources").memory_bytes = Some(0);
    assert!(matches!(
        convert_workload_spec(memory, policy()),
        Err(ConversionError::InvalidDomain {
            field: "spec.resources.memory_bytes",
            ..
        })
    ));
}

#[test]
fn explicit_disk_zero_is_rejected_but_absent_is_preserved() {
    let mut zero = spec();
    zero.resources.as_mut().expect("resources").disk_bytes = Some(0);

    assert_eq!(
        convert_workload_spec(zero, policy()),
        Err(ConversionError::ExplicitZeroDisk)
    );

    let converted = convert_workload_spec(spec(), policy()).expect("absent disk is valid");
    assert_eq!(converted.limits().disk(), None);
}

#[test]
fn non_zero_disk_is_valid_domain_but_unsupported_in_phase1() {
    let mut value = spec();
    value.resources.as_mut().expect("resources").disk_bytes = Some(1024);

    let converted = convert_workload_spec(value, policy()).expect("non-zero disk is valid");
    assert_eq!(converted.limits().disk().map(|disk| disk.get()), Some(1024));

    assert_eq!(
        validate_phase1_support(&converted, None),
        Err(UnsupportedError::DiskQuota)
    );
}

// --------------------------------------------------
// Capability pass
// --------------------------------------------------

#[test]
fn phase1_rejects_wasm_workloads() {
    let mut value = spec();
    value.artifact = Some(pb::workload_spec::Artifact::WasmModule(pb::WasmModule {
        digest: digest(),
    }));

    let error = convert_create_request(
        pb::CreateRequest {
            idempotency_key: None,
            spec: Some(value),
        },
        policy(),
    )
    .expect_err("Wasm is unsupported");

    assert_eq!(error, ApiError::Unsupported(UnsupportedError::WasmModule));
    assert_eq!(error.code(), Code::FailedPrecondition);
}

#[test]
fn phase1_rejects_each_declared_need() {
    for need in [
        WorkloadNeed::Docker,
        WorkloadNeed::Kvm,
        WorkloadNeed::NestedVirt,
    ] {
        let mut value = spec();
        value.needs = vec![need_to_wire(need)];

        let error = convert_create_request(
            pb::CreateRequest {
                idempotency_key: None,
                spec: Some(value),
            },
            policy(),
        )
        .expect_err("Phase 1 has no need-routing backend");

        assert_eq!(
            error,
            ApiError::Unsupported(UnsupportedError::WorkloadNeed(need))
        );
        assert_eq!(error.code(), Code::FailedPrecondition);
    }
}

#[test]
fn phase1_rejects_gpu_workloads() {
    let mut value = spec();
    value.needs_gpu = true;

    let error = convert_create_request(
        pb::CreateRequest {
            idempotency_key: None,
            spec: Some(value),
        },
        policy(),
    )
    .expect_err("GPU is unsupported");

    assert_eq!(error, ApiError::Unsupported(UnsupportedError::Gpu));
}

#[test]
fn phase1_rejects_idle_sleep_without_checkpoint_support() {
    let mut value = spec();
    value.idle_sleep_after = Some(pb::prost_types::Duration {
        seconds: 60,
        nanos: 0,
    });

    let error = convert_create_request(
        pb::CreateRequest {
            idempotency_key: None,
            spec: Some(value),
        },
        policy(),
    )
    .expect_err("Phase 1 has no checkpoint support");

    assert_eq!(error, ApiError::Unsupported(UnsupportedError::IdleSleep));
    assert_eq!(error.code(), Code::FailedPrecondition);
}

#[test]
fn phase1_rejects_effective_hostile_trust() {
    let mut value = spec();
    value.declared_trust = Some(pb::TrustLevel::Hostile as i32);

    let error = convert_create_request(
        pb::CreateRequest {
            idempotency_key: None,
            spec: Some(value),
        },
        policy(),
    )
    .expect_err("Hostile effective trust needs a backend Phase 1 lacks");

    assert_eq!(error, ApiError::Unsupported(UnsupportedError::HostileTrust));
}

// --------------------------------------------------
// Sandbox references and responses
// --------------------------------------------------

#[test]
fn generation_zero_is_rejected() {
    let reference = pb::SandboxRef {
        sandbox_id: "sandbox-1".to_owned(),
        generation: 0,
    };

    assert_eq!(
        convert_sandbox_ref(&reference),
        Err(ConversionError::InvalidSandboxRef(
            SandboxError::InvalidGeneration
        ))
    );
}

#[test]
fn valid_sandbox_ref_requires_a_valid_id() {
    let valid = convert_sandbox_ref(&sandbox_ref()).expect("generation 1 is valid");
    assert_eq!(valid.id().as_str(), "sandbox-1");
    assert_eq!(valid.generation(), 1);

    let invalid = pb::SandboxRef {
        sandbox_id: "Not Valid".to_owned(),
        generation: 1,
    };
    assert!(matches!(
        convert_sandbox_ref(&invalid),
        Err(ConversionError::InvalidDomain {
            field: "sandbox.sandbox_id",
            ..
        })
    ));
}

#[test]
fn missing_effective_trust_is_rejected() {
    let mut value = response();
    value.effective_trust = None;

    assert_eq!(
        convert_sandbox_response(&value),
        Err(ApiError::Policy(PolicyError::MissingEffectiveTrust))
    );
}

#[test]
fn unknown_effective_trust_is_rejected() {
    let mut value = response();
    value.effective_trust = Some(99);

    assert_eq!(
        convert_sandbox_response(&value),
        Err(ApiError::Policy(PolicyError::UnknownEffectiveTrust {
            value: 99
        }))
    );
}

#[test]
fn response_backend_must_be_assigned_and_known() {
    let mut missing = response();
    missing.backend = pb::BackendType::Unspecified as i32;
    assert_eq!(
        convert_sandbox_response(&missing),
        Err(ApiError::Conversion(ConversionError::UnspecifiedEnum(
            "backend"
        )))
    );

    let mut unknown = response();
    unknown.backend = 99;
    assert_eq!(
        convert_sandbox_response(&unknown),
        Err(ApiError::Conversion(ConversionError::UnknownEnum {
            field: "backend",
            value: 99
        }))
    );
}

#[test]
fn created_at_is_optional_but_validated_when_present() {
    let mut value = response();
    let view = convert_sandbox_response(&value).expect("created_at may be absent");
    assert_eq!(view.created_at, None);

    value.created_at = Some(timestamp(1_800_000_000));
    let view = convert_sandbox_response(&value).expect("valid timestamp");
    assert!(view.created_at.is_some());

    value.created_at = Some(pb::prost_types::Timestamp {
        seconds: 1,
        nanos: 1_000_000_000,
    });
    assert_eq!(
        convert_sandbox_response(&value),
        Err(ApiError::Conversion(ConversionError::InvalidTimestamp(
            "created_at"
        )))
    );
}

#[test]
fn sandbox_response_always_populates_effective_trust() {
    let policy = TrustPolicy::require_at_least(TrustLevel::Untrusted);

    let mut value = spec();
    value.declared_trust = Some(pb::TrustLevel::Trusted as i32);
    let spec = convert_workload_spec(value, policy).expect("valid spec");

    let sandbox = Sandbox::new(
        SandboxId::new("sandbox-1").expect("valid id"),
        1,
        TenantId::new("tenant-a").expect("valid tenant"),
        spec,
    )
    .expect("valid sandbox");

    let response = sandbox_response(&sandbox);
    assert_eq!(response.sandbox_id, "sandbox-1");
    assert_eq!(response.generation, 1);
    assert_eq!(response.backend, pb::BackendType::Gvisor as i32);
    assert_eq!(
        response.effective_trust,
        Some(pb::TrustLevel::Untrusted as i32),
        "effective trust is the policy ceiling, not the declared value"
    );
    assert_eq!(response.created_at, None);

    let view = convert_sandbox_response(&response).expect("response is internally consistent");
    assert_eq!(view.effective_trust, TrustLevel::Untrusted);
}

#[test]
fn sandbox_summary_uses_the_same_identity_and_state() {
    let spec = convert_workload_spec(spec(), policy()).expect("valid spec");
    let sandbox = Sandbox::new(
        SandboxId::new("sandbox-1").expect("valid id"),
        1,
        TenantId::new("tenant-a").expect("valid tenant"),
        spec,
    )
    .expect("valid sandbox");

    let summary = sandbox_summary(&sandbox);
    assert_eq!(summary.sandbox_id, "sandbox-1");
    assert_eq!(summary.generation, 1);
    assert_eq!(summary.state, pb::SandboxState::Pending as i32);
    assert_eq!(summary.backend, pb::BackendType::Gvisor as i32);
}

#[test]
fn list_page_size_is_bounded() {
    assert!(
        validate_list_request(&pb::ListRequest {
            page_size: 0,
            page_token: String::new(),
        })
        .is_ok()
    );
    assert!(
        validate_list_request(&pb::ListRequest {
            page_size: MAX_LIST_PAGE_SIZE,
            page_token: String::new(),
        })
        .is_ok()
    );

    assert_eq!(
        validate_list_request(&pb::ListRequest {
            page_size: MAX_LIST_PAGE_SIZE + 1,
            page_token: String::new(),
        }),
        Err(ConversionError::ListPageSizeTooLarge {
            value: MAX_LIST_PAGE_SIZE + 1,
            max: MAX_LIST_PAGE_SIZE,
        })
    );
}

// --------------------------------------------------
// InitExit and events
// --------------------------------------------------

#[test]
fn init_exit_exit_code_zero_is_a_present_status() {
    let wire = pb::InitExit {
        status: Some(pb::init_exit::Status::ExitCode(0)),
    };

    assert_eq!(convert_init_exit(&wire), Ok(InitExit::ExitCode(0)));
    assert_eq!(
        init_exit_to_wire(InitExit::ExitCode(0)),
        wire,
        "a clean exit round-trips as ExitCode(0), never absence"
    );
}

#[test]
fn init_exit_non_zero_exit_code_converts() {
    let wire = pb::InitExit {
        status: Some(pb::init_exit::Status::ExitCode(7)),
    };

    assert_eq!(convert_init_exit(&wire), Ok(InitExit::ExitCode(7)));
}

#[test]
fn init_exit_signal_converts() {
    let wire = pb::InitExit {
        status: Some(pb::init_exit::Status::Signal(15)),
    };

    assert_eq!(convert_init_exit(&wire), Ok(InitExit::Signal(15)));
}

#[test]
fn init_exit_unavailable_is_not_fabricated() {
    let wire = pb::InitExit {
        status: Some(pb::init_exit::Status::Unavailable(())),
    };

    assert_eq!(convert_init_exit(&wire), Ok(InitExit::Unavailable));
    assert_eq!(init_exit_to_wire(InitExit::Unavailable), wire);
}

#[test]
fn missing_init_exit_status_is_rejected() {
    let wire = pb::InitExit { status: None };
    assert_eq!(
        convert_init_exit(&wire),
        Err(ConversionError::MissingInitExitStatus)
    );
}

#[test]
fn invalid_init_exit_exit_code_is_rejected() {
    let wire = pb::InitExit {
        status: Some(pb::init_exit::Status::ExitCode(256)),
    };

    assert_eq!(
        convert_init_exit(&wire),
        Err(ConversionError::InvalidInitExit(
            InitExitError::ExitCodeOutOfRange {
                value: 256,
                max: 255
            }
        ))
    );
}

#[test]
fn invalid_init_exit_signals_are_rejected() {
    for signal in [0, 65, 1_000] {
        let wire = pb::InitExit {
            status: Some(pb::init_exit::Status::Signal(signal)),
        };

        assert_eq!(
            convert_init_exit(&wire),
            Err(ConversionError::InvalidInitExit(
                InitExitError::SignalOutOfRange {
                    value: signal,
                    min: 1,
                    max: 64
                }
            ))
        );
    }
}

#[test]
fn first_lifecycle_event_allows_unspecified_previous_state() {
    let event = pb::SandboxEvent {
        sequence: 1,
        previous_state: pb::SandboxState::Unspecified as i32,
        current_state: pb::SandboxState::Pending as i32,
        occurred_at: Some(timestamp(1_800_000_000)),
        reason: "admitted".to_owned(),
        detail: None,
    };

    let view = convert_sandbox_event(&event).expect("first event is decodable");
    assert_eq!(view.previous_state, None);
    assert_eq!(view.current_state, SandboxState::Pending);
}

#[test]
fn later_lifecycle_event_names_previous_state() {
    let event = pb::SandboxEvent {
        sequence: 4,
        previous_state: pb::SandboxState::Running as i32,
        current_state: pb::SandboxState::Failed as i32,
        occurred_at: Some(timestamp(1_800_000_000)),
        reason: "init exited".to_owned(),
        detail: Some(pb::sandbox_event::Detail::InitExit(pb::InitExit {
            status: Some(pb::init_exit::Status::Signal(9)),
        })),
    };

    let view = convert_sandbox_event(&event).expect("valid event");
    assert_eq!(view.previous_state, Some(SandboxState::Running));
    assert_eq!(view.current_state, SandboxState::Failed);
    assert_eq!(view.init_exit, Some(InitExit::Signal(9)));
}

#[test]
fn only_the_first_event_may_omit_previous_state() {
    let event = pb::SandboxEvent {
        sequence: 2,
        previous_state: pb::SandboxState::Unspecified as i32,
        current_state: pb::SandboxState::Creating as i32,
        occurred_at: Some(timestamp(1_800_000_000)),
        reason: "bad".to_owned(),
        detail: None,
    };

    assert_eq!(
        convert_sandbox_event(&event),
        Err(ConversionError::UnspecifiedPreviousStateAfterFirst { sequence: 2 })
    );
}

#[test]
fn event_current_state_cannot_be_unspecified() {
    let event = pb::SandboxEvent {
        sequence: 1,
        previous_state: pb::SandboxState::Unspecified as i32,
        current_state: pb::SandboxState::Unspecified as i32,
        occurred_at: Some(timestamp(1_800_000_000)),
        reason: "bad".to_owned(),
        detail: None,
    };

    assert_eq!(
        convert_sandbox_event(&event),
        Err(ConversionError::UnspecifiedEnum("current_state"))
    );
}

#[test]
fn event_reason_is_capped() {
    let event = pb::SandboxEvent {
        sequence: 1,
        previous_state: pb::SandboxState::Unspecified as i32,
        current_state: pb::SandboxState::Creating as i32,
        occurred_at: Some(timestamp(1_800_000_000)),
        reason: "a".repeat(MAX_EVENT_REASON_LEN + 1),
        detail: None,
    };

    assert_eq!(
        convert_sandbox_event(&event),
        Err(ConversionError::ReasonTooLong {
            len: MAX_EVENT_REASON_LEN + 1,
            max: MAX_EVENT_REASON_LEN,
        })
    );
}

#[test]
fn event_reason_cap_is_measured_in_bytes() {
    // 129 two-byte characters = 258 bytes, but only 129 chars. The proto and
    // converter cap bytes, so this must be rejected.
    let event = pb::SandboxEvent {
        sequence: 1,
        previous_state: pb::SandboxState::Unspecified as i32,
        current_state: pb::SandboxState::Creating as i32,
        occurred_at: Some(timestamp(1_800_000_000)),
        reason: "é".repeat(129),
        detail: None,
    };

    assert_eq!(
        convert_sandbox_event(&event),
        Err(ConversionError::ReasonTooLong {
            len: 258,
            max: MAX_EVENT_REASON_LEN,
        })
    );
}

#[test]
fn event_reason_exactly_at_byte_limit_is_accepted() {
    let event = pb::SandboxEvent {
        sequence: 1,
        previous_state: pb::SandboxState::Unspecified as i32,
        current_state: pb::SandboxState::Creating as i32,
        occurred_at: Some(timestamp(1_800_000_000)),
        reason: "é".repeat(128),
        detail: None,
    };

    assert!(convert_sandbox_event(&event).is_ok());
}

// --------------------------------------------------
// Idempotency
// --------------------------------------------------

#[test]
fn absent_idempotency_key_is_accepted() {
    let plan = convert_create_request(create_request(), policy()).expect("absent key is valid");
    assert_eq!(plan.idempotency_key, None);
}

#[test]
fn empty_idempotency_key_is_invalid() {
    let mut request = create_request();
    request.idempotency_key = Some(String::new());

    assert_eq!(
        convert_create_request(request, policy()),
        Err(ApiError::Conversion(ConversionError::EmptyField(
            "idempotency_key"
        )))
    );
}

#[test]
fn overlong_idempotency_key_is_invalid() {
    let mut request = create_request();
    request.idempotency_key = Some("x".repeat(MAX_IDEMPOTENCY_KEY_LEN + 1));

    assert_eq!(
        convert_create_request(request, policy()),
        Err(ApiError::Conversion(ConversionError::FieldTooLong {
            field: "idempotency_key",
            len: MAX_IDEMPOTENCY_KEY_LEN + 1,
            max: MAX_IDEMPOTENCY_KEY_LEN,
        }))
    );
}

#[test]
fn idempotency_key_length_is_measured_in_bytes() {
    // 65 two-byte characters = 130 bytes, but only 65 chars. The approved
    // limit is 128 bytes, so this is too long.
    let mut request = create_request();
    request.idempotency_key = Some("é".repeat(65));

    assert_eq!(
        convert_create_request(request, policy()),
        Err(ApiError::Conversion(ConversionError::FieldTooLong {
            field: "idempotency_key",
            len: 130,
            max: MAX_IDEMPOTENCY_KEY_LEN,
        }))
    );
}

#[test]
fn non_empty_idempotency_key_is_unimplemented_not_ignored() {
    let mut request = create_request();
    request.idempotency_key = Some("retry-1".to_owned());

    let error = convert_create_request(request, policy()).expect_err("Phase 1 has no idempotency");
    assert_eq!(error, ApiError::Unsupported(UnsupportedError::Idempotency));
    assert_eq!(error.code(), Code::Unimplemented);
}

// --------------------------------------------------
// Timing and hostname
// --------------------------------------------------

#[test]
fn absent_timing_fields_are_preserved_as_absent() {
    let spec = convert_workload_spec(spec(), policy()).expect("valid spec");
    assert_eq!(spec.ttl(), None);
    assert_eq!(spec.idle_sleep_after(), None);
}

#[test]
fn zero_and_negative_durations_are_rejected() {
    let mut zero = spec();
    zero.ttl = Some(pb::prost_types::Duration {
        seconds: 0,
        nanos: 0,
    });
    assert_eq!(
        convert_workload_spec(zero, policy()),
        Err(ConversionError::ZeroDuration("spec.ttl"))
    );

    let mut negative = spec();
    negative.idle_sleep_after = Some(pb::prost_types::Duration {
        seconds: -1,
        nanos: 0,
    });
    assert_eq!(
        convert_workload_spec(negative, policy()),
        Err(ConversionError::NegativeDuration("spec.idle_sleep_after"))
    );
}

#[test]
fn positive_durations_convert_exactly() {
    let mut value = spec();
    value.ttl = Some(pb::prost_types::Duration {
        seconds: 3_600,
        nanos: 500,
    });

    let spec = convert_workload_spec(value, policy()).expect("valid duration");
    assert_eq!(
        spec.ttl(),
        Some(Duration::from_secs(3_600) + Duration::from_nanos(500))
    );
}

#[test]
fn hostname_presence_is_distinct_from_empty() {
    let mut absent = spec();
    absent.hostname = None;
    let converted = convert_workload_spec(absent, policy()).expect("absent hostname");
    assert_eq!(converted.hostname(), None);

    let mut explicit_empty = spec();
    explicit_empty.hostname = Some(String::new());
    assert!(matches!(
        convert_workload_spec(explicit_empty, policy()),
        Err(ConversionError::InvalidDomain {
            field: "spec.hostname",
            ..
        })
    ));

    let mut canonical_violation = spec();
    canonical_violation.hostname = Some("Bad_Name".to_owned());
    assert!(matches!(
        convert_workload_spec(canonical_violation, policy()),
        Err(ConversionError::InvalidDomain {
            field: "spec.hostname",
            ..
        })
    ));
}

// --------------------------------------------------
// Exec framing
// --------------------------------------------------

fn exec_start() -> pb::ExecStart {
    pb::ExecStart {
        sandbox: Some(sandbox_ref()),
        argv: vec!["echo".to_owned(), "hello".to_owned()],
        env: vec![],
        working_directory: None,
    }
}

#[test]
fn valid_exec_start_is_accepted() {
    let frame = frame_exec(pb::ExecRequest {
        payload: Some(pb::exec_request::Payload::Start(exec_start())),
    })
    .expect("valid start");

    assert!(matches!(frame, ExecFrame::Start(_)));
}

#[test]
fn exec_start_requires_non_empty_argv_and_argv0() {
    let mut empty = exec_start();
    empty.argv.clear();
    assert_eq!(
        frame_exec(pb::ExecRequest {
            payload: Some(pb::exec_request::Payload::Start(empty)),
        }),
        Err(ConversionError::EmptyArgv)
    );

    let mut empty0 = exec_start();
    empty0.argv[0] = String::new();
    assert_eq!(
        frame_exec(pb::ExecRequest {
            payload: Some(pb::exec_request::Payload::Start(empty0)),
        }),
        Err(ConversionError::EmptyArgv0)
    );
}

#[test]
fn exec_start_rejects_nul_bytes() {
    let mut argv = exec_start();
    argv.argv[1] = "bad\0arg".to_owned();
    assert_eq!(
        frame_exec(pb::ExecRequest {
            payload: Some(pb::exec_request::Payload::Start(argv)),
        }),
        Err(ConversionError::NulInArgv { index: 1 })
    );

    let mut env = exec_start();
    env.env = vec![pb::EnvVar {
        name: "A".to_owned(),
        value: "bad\0value".to_owned(),
    }];
    assert_eq!(
        frame_exec(pb::ExecRequest {
            payload: Some(pb::exec_request::Payload::Start(env)),
        }),
        Err(ConversionError::NulInEnv {
            name: "A".to_owned()
        })
    );
}

#[test]
fn exec_start_rejects_duplicate_and_oversized_env() {
    let mut duplicate = exec_start();
    duplicate.env = vec![
        pb::EnvVar {
            name: "A".to_owned(),
            value: "1".to_owned(),
        },
        pb::EnvVar {
            name: "A".to_owned(),
            value: "2".to_owned(),
        },
    ];
    assert_eq!(
        frame_exec(pb::ExecRequest {
            payload: Some(pb::exec_request::Payload::Start(duplicate)),
        }),
        Err(ConversionError::DuplicateEnvName("A".to_owned()))
    );

    let mut oversized = exec_start();
    oversized.env = vec![pb::EnvVar {
        name: "A".to_owned(),
        value: "x".repeat(MAX_EXEC_ENV_BYTES),
    }];
    assert!(matches!(
        frame_exec(pb::ExecRequest {
            payload: Some(pb::exec_request::Payload::Start(oversized)),
        }),
        Err(ConversionError::EnvTooLarge { .. })
    ));
}

#[test]
fn exec_start_working_directory_is_sandbox_relative() {
    let mut absolute = exec_start();
    absolute.working_directory = Some("/tmp".to_owned());
    assert_eq!(
        frame_exec(pb::ExecRequest {
            payload: Some(pb::exec_request::Payload::Start(absolute)),
        }),
        Err(ConversionError::InvalidCwd("must be sandbox-relative"))
    );

    let mut parent = exec_start();
    parent.working_directory = Some("a/../b".to_owned());
    assert_eq!(
        frame_exec(pb::ExecRequest {
            payload: Some(pb::exec_request::Payload::Start(parent)),
        }),
        Err(ConversionError::InvalidCwd("must not contain '..'"))
    );

    let mut relative = exec_start();
    relative.working_directory = Some("work".to_owned());
    assert!(
        frame_exec(pb::ExecRequest {
            payload: Some(pb::exec_request::Payload::Start(relative)),
        })
        .is_ok()
    );
}

#[test]
fn empty_and_oversized_chunks_are_rejected() {
    let empty = pb::ExecRequest {
        payload: Some(pb::exec_request::Payload::StdinChunk(vec![])),
    };
    assert_eq!(
        frame_exec(empty),
        Err(ConversionError::EmptyChunk("exec.stdin_chunk"))
    );

    let oversized = pb::ExecRequest {
        payload: Some(pb::exec_request::Payload::StdinChunk(vec![
            0;
            EXEC_CHUNK_BYTES
                + 1
        ])),
    };
    assert!(matches!(
        frame_exec(oversized),
        Err(ConversionError::ChunkTooLarge {
            field: "exec.stdin_chunk",
            ..
        })
    ));
}

#[test]
fn exec_completion_carries_truncated_and_real_status() {
    let response = pb::ExecResponse {
        payload: Some(pb::exec_response::Payload::Completed(pb::ExecCompleted {
            status: Some(pb::exec_completed::Status::ExitCode(0)),
            truncated: true,
        })),
    };

    assert_eq!(
        frame_exec_response(response),
        Ok(ExecResponseFrame::Completed(ExecCompletion {
            status: ExecStatus::ExitCode(0),
            truncated: true,
        }))
    );
}

#[test]
fn output_cap_truncates_instead_of_failing() {
    let mut budget = ExecOutputBudget::new();

    assert_eq!(
        budget.charge(EXEC_OUTPUT_CAP_BYTES - 1),
        EXEC_OUTPUT_CAP_BYTES - 1
    );
    assert!(!budget.truncated());
    assert_eq!(budget.remaining(), 1);

    // Forward the last byte, discard the rest, and mark truncation.
    assert_eq!(budget.charge(2), 1);
    assert!(budget.truncated());
    assert_eq!(budget.remaining(), 0);

    // Draining continues without forwarding.
    assert_eq!(budget.charge(1024), 0);
    assert!(budget.truncated());
}

// --------------------------------------------------
// File framing
// --------------------------------------------------

#[test]
fn put_file_expected_size_is_checked_before_transfer() {
    let mut start = pb::PutFileStart {
        sandbox: Some(sandbox_ref()),
        path: "out/file".to_owned(),
        expected_size: Some(MAX_FILE_BYTES + 1),
    };

    assert_eq!(
        frame_put_file(pb::PutFileRequest {
            payload: Some(pb::put_file_request::Payload::Start(start.clone())),
        }),
        Err(ConversionError::ExpectedSizeTooLarge {
            declared: MAX_FILE_BYTES + 1,
            max: MAX_FILE_BYTES,
        })
    );

    start.expected_size = Some(MAX_FILE_BYTES);
    assert!(
        frame_put_file(pb::PutFileRequest {
            payload: Some(pb::put_file_request::Payload::Start(start)),
        })
        .is_ok()
    );
}

#[test]
fn put_file_chunks_are_bounded_and_non_empty() {
    let empty = pb::PutFileRequest {
        payload: Some(pb::put_file_request::Payload::Chunk(vec![])),
    };
    assert_eq!(
        frame_put_file(empty),
        Err(ConversionError::EmptyChunk("put_file.chunk"))
    );

    let oversized = pb::PutFileRequest {
        payload: Some(pb::put_file_request::Payload::Chunk(vec![
            0;
            FILE_CHUNK_BYTES
                + 1
        ])),
    };
    assert!(matches!(
        frame_put_file(oversized),
        Err(ConversionError::ChunkTooLarge {
            field: "put_file.chunk",
            ..
        })
    ));
}

#[test]
fn get_file_metadata_and_chunks_are_typed() {
    let metadata = pb::GetFileResponse {
        payload: Some(pb::get_file_response::Payload::Metadata(
            pb::GetFileMetadata { size_bytes: 42 },
        )),
    };
    assert_eq!(
        frame_get_file(metadata),
        Ok(GetFileFrame::Start(pb::GetFileMetadata { size_bytes: 42 }))
    );

    let empty = pb::GetFileResponse {
        payload: Some(pb::get_file_response::Payload::Chunk(vec![])),
    };
    assert_eq!(
        frame_get_file(empty),
        Err(ConversionError::EmptyChunk("get_file.chunk"))
    );
}

#[test]
fn exec_sequencer_requires_start_first() {
    let mut sequencer = ExecSequencer::new();
    let chunk = pb::ExecRequest {
        payload: Some(pb::exec_request::Payload::StdinChunk(vec![1])),
    };

    assert_eq!(
        sequencer.accept(chunk),
        Err(ConversionError::FrameOrder("exec.start must be first"))
    );
}

#[test]
fn exec_sequencer_rejects_second_start_and_data_after_half_close() {
    let mut sequencer = ExecSequencer::new();
    let start = || pb::ExecRequest {
        payload: Some(pb::exec_request::Payload::Start(exec_start())),
    };

    sequencer.accept(start()).expect("first start is valid");
    assert_eq!(
        sequencer.accept(start()),
        Err(ConversionError::DuplicateStart("exec"))
    );

    let mut sequencer = ExecSequencer::new();
    sequencer.accept(start()).expect("first start is valid");
    sequencer.half_close().expect("half-close after start");

    let chunk = pb::ExecRequest {
        payload: Some(pb::exec_request::Payload::StdinChunk(vec![1])),
    };
    assert_eq!(
        sequencer.accept(chunk),
        Err(ConversionError::DataAfterHalfClose)
    );
}

#[test]
fn exec_sequencer_half_close_before_start_is_invalid() {
    let mut sequencer = ExecSequencer::new();
    assert_eq!(
        sequencer.half_close(),
        Err(ConversionError::MissingFrameStart("exec"))
    );
}

#[test]
fn exec_sequencer_rejects_stream_without_frames() {
    let sequencer = ExecSequencer::new();
    assert!(!sequencer.started());
    assert_eq!(
        sequencer.finish(),
        Err(ConversionError::MissingFrameStart("exec"))
    );

    let mut sequencer = ExecSequencer::new();
    sequencer
        .accept(pb::ExecRequest {
            payload: Some(pb::exec_request::Payload::Start(exec_start())),
        })
        .expect("valid start");
    assert!(sequencer.started());
    assert!(sequencer.finish().is_ok());
}

#[test]
fn put_file_sequencer_rejects_stream_without_start() {
    let sequencer = PutFileSequencer::new();
    assert!(!sequencer.started());
    assert_eq!(
        sequencer.finish(),
        Err(ConversionError::MissingFrameStart("put_file"))
    );
}

#[test]
fn get_file_sequencer_rejects_stream_without_metadata() {
    let sequencer = GetFileSequencer::new();
    assert!(!sequencer.started());
    assert_eq!(
        sequencer.finish(),
        Err(ConversionError::MissingFrameStart("get_file metadata"))
    );
}

#[test]
fn put_file_sequencer_requires_start_first() {
    let mut sequencer = PutFileSequencer::new();
    let chunk = pb::PutFileRequest {
        payload: Some(pb::put_file_request::Payload::Chunk(vec![1])),
    };
    assert_eq!(
        sequencer.accept(chunk),
        Err(ConversionError::FrameOrder("put_file.start must be first"))
    );

    let start = pb::PutFileRequest {
        payload: Some(pb::put_file_request::Payload::Start(pb::PutFileStart {
            sandbox: Some(sandbox_ref()),
            path: "out/file".to_owned(),
            expected_size: None,
        })),
    };
    sequencer
        .accept(start.clone())
        .expect("first start is valid");
    assert_eq!(
        sequencer.accept(start),
        Err(ConversionError::DuplicateStart("put_file"))
    );
}

#[test]
fn get_file_sequencer_requires_metadata_first() {
    let mut sequencer = GetFileSequencer::new();
    let chunk = pb::GetFileResponse {
        payload: Some(pb::get_file_response::Payload::Chunk(vec![1])),
    };
    assert_eq!(
        sequencer.accept(chunk),
        Err(ConversionError::FrameOrder(
            "get_file.metadata must be first"
        ))
    );

    let metadata = pb::GetFileResponse {
        payload: Some(pb::get_file_response::Payload::Metadata(
            pb::GetFileMetadata { size_bytes: 1 },
        )),
    };
    sequencer
        .accept(metadata.clone())
        .expect("first metadata is valid");
    assert_eq!(
        sequencer.accept(metadata),
        Err(ConversionError::DuplicateStart("get_file"))
    );
}

#[test]
fn message_size_limit_is_honored() {
    assert!(validate_message_size(MAX_MESSAGE_BYTES).is_ok());
    assert!(matches!(
        validate_message_size(MAX_MESSAGE_BYTES + 1),
        Err(ConversionError::MessageTooLarge { .. })
    ));
}

// --------------------------------------------------
// Usage
// --------------------------------------------------

#[test]
fn usage_window_endpoints_are_optional() {
    assert_eq!(
        convert_usage_window(None, None).expect("both absent"),
        UsageWindow {
            from: None,
            to: None
        }
    );

    let from = timestamp(1_000);
    let to = timestamp(2_000);

    let only_from = convert_usage_window(Some(&from), None).expect("from only");
    assert!(only_from.from.is_some());
    assert_eq!(only_from.to, None);

    let only_to = convert_usage_window(None, Some(&to)).expect("to only");
    assert_eq!(only_to.from, None);
    assert!(only_to.to.is_some());
}

#[test]
fn usage_window_must_be_ordered_and_bounded_to_30_days() {
    let start = timestamp(1_000);
    let end = timestamp(2_000);
    assert!(convert_usage_window(Some(&start), Some(&end)).is_ok());

    assert_eq!(
        convert_usage_window(Some(&end), Some(&start)),
        Err(ConversionError::InvalidUsageWindow(
            "from must be earlier than to"
        ))
    );

    let too_long = timestamp(1_000 + MAX_USAGE_WINDOW.as_secs() as i64 + 1);
    assert_eq!(
        convert_usage_window(Some(&start), Some(&too_long)),
        Err(ConversionError::InvalidUsageWindow(
            "window exceeds the 30-day maximum"
        ))
    );
}

#[test]
fn usage_response_fields_match_the_approved_contract() {
    let response = pb::UsageResponse {
        window_start: Some(timestamp(1_000)),
        window_end: Some(timestamp(2_000)),
        awake_seconds: Some(60),
        cpu_usage_usec: Some(1_000),
        memory_avg_bytes: Some(2_000),
        memory_peak_bytes: Some(3_000),
        disk_read_bytes: Some(4_000),
        disk_write_bytes: Some(5_000),
        sample_count: 6,
        partial: true,
    };

    assert_eq!(response.awake_seconds, Some(60));
    assert_eq!(response.memory_peak_bytes, Some(3_000));
    assert_eq!(response.disk_read_bytes, Some(4_000));
    assert_eq!(response.disk_write_bytes, Some(5_000));
    assert!(response.partial);
}

#[test]
fn watch_out_of_range_is_typed_and_out_of_range() {
    let detail = watch_out_of_range_detail(3, 10);

    assert_eq!(detail.code, pb::ErrorCode::OutOfRange as i32);
    assert_eq!(detail.stage, pb::ErrorStage::Capability as i32);
    assert_eq!(
        detail.detail,
        Some(pb::error_detail::Detail::WatchOutOfRange(
            pb::WatchOutOfRange {
                requested_after_sequence: 3,
                earliest_available_sequence: 10,
            }
        ))
    );
}

// --------------------------------------------------
// Error-stage mapping
// --------------------------------------------------

#[test]
fn stages_remain_distinct_on_the_wire() {
    let conversion = ApiError::Conversion(ConversionError::MissingField("spec"));
    assert_eq!(conversion.code(), Code::InvalidArgument);
    assert_eq!(
        conversion.to_detail().stage,
        pb::ErrorStage::Conversion as i32
    );

    let unsupported = ApiError::Unsupported(UnsupportedError::Idempotency);
    assert_eq!(unsupported.code(), Code::Unimplemented);
    assert_eq!(
        unsupported.to_detail().stage,
        pb::ErrorStage::Capability as i32
    );

    let policy = ApiError::Policy(PolicyError::MissingEffectiveTrust);
    assert_eq!(policy.code(), Code::Internal);
    assert_eq!(policy.to_detail().stage, pb::ErrorStage::Policy as i32);
}

// --------------------------------------------------
// Regression tests added after the Unit 3 review
// --------------------------------------------------

#[test]
fn timestamp_upper_bound_is_enforced() {
    let at_max = timestamp(MAX_PROTO_TIMESTAMP_SECONDS);
    assert!(convert_timestamp("occurred_at", Some(&at_max)).is_ok());

    let over = timestamp(MAX_PROTO_TIMESTAMP_SECONDS + 1);
    assert_eq!(
        convert_timestamp("occurred_at", Some(&over)),
        Err(ConversionError::InvalidTimestamp("occurred_at"))
    );
}

#[test]
fn workload_spec_error_names_the_failing_timing_field() {
    use isolane_core::TimingField;

    assert_eq!(
        workload_spec_error_field(&ValidationError::ZeroDuration(TimingField::Ttl)),
        "spec.ttl"
    );
    assert_eq!(
        workload_spec_error_field(&ValidationError::ZeroDuration(TimingField::IdleSleepAfter)),
        "spec.idle_sleep_after"
    );
}

fn put_start(expected_size: Option<u64>) -> pb::PutFileRequest {
    pb::PutFileRequest {
        payload: Some(pb::put_file_request::Payload::Start(pb::PutFileStart {
            sandbox: Some(sandbox_ref()),
            path: "out/file".to_owned(),
            expected_size,
        })),
    }
}

fn put_chunk(len: usize) -> pb::PutFileRequest {
    pb::PutFileRequest {
        payload: Some(pb::put_file_request::Payload::Chunk(vec![0u8; len])),
    }
}

#[test]
fn put_file_sequencer_counts_total_bytes_and_expected_size() {
    let mut sequencer = PutFileSequencer::new();
    sequencer.accept(put_start(Some(4))).expect("start");
    sequencer.accept(put_chunk(2)).expect("first half");
    sequencer.accept(put_chunk(2)).expect("second half");

    assert_eq!(sequencer.bytes(), 4);
    assert!(sequencer.finish().is_ok());
}

#[test]
fn put_file_sequencer_rejects_total_over_the_declared_size() {
    let mut sequencer = PutFileSequencer::new();
    sequencer.accept(put_start(Some(4))).expect("start");

    assert_eq!(
        sequencer.accept(put_chunk(5)),
        Err(ConversionError::FileSizeMismatch {
            expected: 4,
            actual: 5,
        })
    );
    assert_eq!(sequencer.bytes(), 0, "a rejected chunk is not counted");
}

#[test]
fn put_file_sequencer_rejects_short_upload_at_finish() {
    let mut sequencer = PutFileSequencer::new();
    sequencer.accept(put_start(Some(4))).expect("start");
    sequencer.accept(put_chunk(3)).expect("three bytes");

    assert_eq!(
        sequencer.finish(),
        Err(ConversionError::FileSizeMismatch {
            expected: 4,
            actual: 3,
        })
    );
}

#[test]
fn put_file_sequencer_rejects_total_over_the_1_gib_limit() {
    let mut sequencer = PutFileSequencer::new();
    assert_eq!(
        sequencer.charge(MAX_FILE_BYTES + 1),
        Err(ConversionError::FileTooLarge {
            len: MAX_FILE_BYTES + 1,
            max: MAX_FILE_BYTES,
        })
    );
}

fn exec_started_frame() -> pb::ExecResponse {
    pb::ExecResponse {
        payload: Some(pb::exec_response::Payload::Started(pb::ExecStarted {})),
    }
}

fn exec_stdout_frame() -> pb::ExecResponse {
    pb::ExecResponse {
        payload: Some(pb::exec_response::Payload::StdoutChunk(vec![1])),
    }
}

fn exec_completed_frame(exit_code: u32) -> pb::ExecResponse {
    pb::ExecResponse {
        payload: Some(pb::exec_response::Payload::Completed(pb::ExecCompleted {
            status: Some(pb::exec_completed::Status::ExitCode(exit_code)),
            truncated: false,
        })),
    }
}

#[test]
fn exec_response_sequencer_requires_started_first() {
    let mut sequencer = ExecResponseSequencer::new();
    assert_eq!(
        sequencer.accept(exec_stdout_frame()),
        Err(ConversionError::FrameOrder("exec.started must be first"))
    );
    assert_eq!(
        sequencer.accept(exec_completed_frame(0)),
        Err(ConversionError::FrameOrder("exec.started must be first"))
    );
}

#[test]
fn exec_response_sequencer_rejects_duplicate_started_and_data_after_completed() {
    let mut sequencer = ExecResponseSequencer::new();
    sequencer.accept(exec_started_frame()).expect("started");
    assert_eq!(
        sequencer.accept(exec_started_frame()),
        Err(ConversionError::DuplicateStart("exec response"))
    );

    sequencer
        .accept(exec_completed_frame(0))
        .expect("completed");
    assert_eq!(
        sequencer.accept(exec_stdout_frame()),
        Err(ConversionError::DataAfterCompletion)
    );
}

#[test]
fn exec_response_sequencer_requires_completion() {
    let mut sequencer = ExecResponseSequencer::new();
    assert_eq!(
        sequencer.finish(),
        Err(ConversionError::MissingFrameStart("exec response"))
    );

    sequencer.accept(exec_started_frame()).expect("started");
    assert_eq!(
        sequencer.finish(),
        Err(ConversionError::MissingCompletion("exec response"))
    );

    sequencer
        .accept(exec_completed_frame(0))
        .expect("completed");
    assert!(sequencer.completed());
    assert!(sequencer.finish().is_ok());
}
