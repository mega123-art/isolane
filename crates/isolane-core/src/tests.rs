use std::collections::{BTreeSet, HashSet};
use std::error::Error;
use std::fmt;
use std::time::Duration;

use super::*;

// --------------------------------------------------
// Fixtures
// --------------------------------------------------

const OPERATION_IDS: [&str; 2] = ["op-alpha", "op-beta"];

const ALL_STATES: [SandboxState; 8] = [
    SandboxState::Pending,
    SandboxState::Creating,
    SandboxState::Running,
    SandboxState::Sleeping,
    SandboxState::Failed,
    SandboxState::Lost,
    SandboxState::Terminating,
    SandboxState::Gone,
];

fn sandbox_id(value: &str) -> SandboxId {
    SandboxId::new(value).expect("fixture ID must be valid")
}

fn tenant_id(value: &str) -> TenantId {
    TenantId::new(value).expect("fixture ID must be valid")
}

fn operation_id(value: &str) -> OperationId {
    OperationId::new(value).expect("fixture ID must be valid")
}

fn digest_hex() -> String {
    "0123456789abcdef".repeat(4)
}

fn sample_digest() -> ArtifactDigest {
    ArtifactDigest::new(format!("sha256:{}", digest_hex())).expect("fixture digest must be valid")
}

fn sample_artifact() -> WorkloadArtifact {
    WorkloadArtifact::OciImage {
        digest: sample_digest(),
    }
}

fn sample_limits() -> ResourceLimits {
    ResourceLimits::new(
        CpuMillicores::new(1_000).expect("nonzero cpu"),
        MemoryBytes::new(512 * 1024 * 1024).expect("nonzero memory"),
        Some(DiskBytes::new(1024 * 1024 * 1024).expect("nonzero disk")),
    )
}

fn sample_limits_without_disk() -> ResourceLimits {
    ResourceLimits::new(
        CpuMillicores::new(1_000).expect("nonzero cpu"),
        MemoryBytes::new(512 * 1024 * 1024).expect("nonzero memory"),
        None,
    )
}

fn sample_security() -> SecurityContext {
    SecurityContext::evaluate(TrustLevel::Untrusted, TrustPolicy::preserve_declared())
}

fn sample_params() -> WorkloadSpecParams {
    WorkloadSpecParams {
        artifact: sample_artifact(),
        limits: sample_limits(),
        hostname: Some(Hostname::new("sandbox-1").expect("valid hostname")),
        timing: WorkloadTiming::none(),
        security: sample_security(),
        needs: BTreeSet::from([WorkloadNeed::Docker]),
        needs_gpu: false,
    }
}

fn sample_spec() -> WorkloadSpec {
    WorkloadSpec::new(sample_params()).expect("fixture spec must be valid")
}

fn spec_with_timing(
    ttl: Option<Duration>,
    idle_sleep_after: Option<Duration>,
) -> Result<WorkloadSpec, ValidationError> {
    WorkloadSpec::new(WorkloadSpecParams {
        timing: WorkloadTiming {
            ttl,
            idle_sleep_after,
        },
        ..sample_params()
    })
}

fn new_sandbox() -> Sandbox {
    Sandbox::new(
        sandbox_id("sandbox-1"),
        1,
        tenant_id("tenant-1"),
        sample_spec(),
    )
    .expect("fixture sandbox must be valid")
}

fn operation_cause(id: &str, phase: OperationPhase) -> TransitionCause {
    TransitionCause::Operation {
        operation_id: operation_id(id),
        phase,
    }
}

// --------------------------------------------------
// Cause enumeration
//
// The exhaustive matches below force a label for every new variant, so the
// compiler catches an unlabelled cause. They do not force the variant into
// `all_causes()`; when you add one, add it there and to the oracle too.
// --------------------------------------------------

fn operation_phase_kind(phase: OperationPhase) -> &'static str {
    match phase {
        OperationPhase::RestoreReady => "RestoreReady",
        OperationPhase::CheckpointReady => "CheckpointReady",
    }
}

fn reconcile_cause_kind(cause: ReconcileCause) -> &'static str {
    match cause {
        ReconcileCause::HostReboot => "HostReboot",
        ReconcileCause::RuntimeUnobservable => "RuntimeUnobservable",
        ReconcileCause::CheckpointUnobservableAfterValidation => {
            "CheckpointUnobservableAfterValidation"
        }
        ReconcileCause::AdoptedRuntime => "AdoptedRuntime",
        ReconcileCause::ValidatedCheckpoint => "ValidatedCheckpoint",
        ReconcileCause::ConfirmedFailure => "ConfirmedFailure",
        ReconcileCause::ConfirmedCreationFailure => "ConfirmedCreationFailure",
    }
}

fn transition_cause_kind(cause: &TransitionCause) -> &'static str {
    match cause {
        TransitionCause::Api => "Api",
        TransitionCause::Admission => "Admission",
        TransitionCause::CancellationBeforeClaim => "CancellationBeforeClaim",
        TransitionCause::CreationWorkerReady => "CreationWorkerReady",
        TransitionCause::CreationWorkerFailed => "CreationWorkerFailed",
        TransitionCause::CancellationAfterClaim => "CancellationAfterClaim",
        TransitionCause::RuntimeCrash => "RuntimeCrash",
        TransitionCause::InitExited => "InitExited",
        TransitionCause::DeleteRequested => "DeleteRequested",
        TransitionCause::TtlExpired => "TtlExpired",
        TransitionCause::CleanupRequested => "CleanupRequested",
        TransitionCause::CleanupVerified => "CleanupVerified",
        TransitionCause::Reconciler(inner) => {
            reconcile_cause_kind(*inner);
            "Reconciler"
        }
        TransitionCause::Operation { phase, .. } => {
            operation_phase_kind(*phase);
            "Operation"
        }
    }
}

fn all_reconcile_causes() -> Vec<ReconcileCause> {
    vec![
        ReconcileCause::HostReboot,
        ReconcileCause::RuntimeUnobservable,
        ReconcileCause::CheckpointUnobservableAfterValidation,
        ReconcileCause::AdoptedRuntime,
        ReconcileCause::ValidatedCheckpoint,
        ReconcileCause::ConfirmedFailure,
        ReconcileCause::ConfirmedCreationFailure,
    ]
}

fn all_causes() -> Vec<TransitionCause> {
    let mut causes = vec![
        TransitionCause::Api,
        TransitionCause::Admission,
        TransitionCause::CancellationBeforeClaim,
        TransitionCause::CreationWorkerReady,
        TransitionCause::CreationWorkerFailed,
        TransitionCause::CancellationAfterClaim,
        TransitionCause::RuntimeCrash,
        TransitionCause::InitExited,
        TransitionCause::DeleteRequested,
        TransitionCause::TtlExpired,
        TransitionCause::CleanupRequested,
        TransitionCause::CleanupVerified,
    ];

    for reconcile_cause in all_reconcile_causes() {
        causes.push(TransitionCause::Reconciler(reconcile_cause));
    }

    for phase in [
        OperationPhase::RestoreReady,
        OperationPhase::CheckpointReady,
    ] {
        for id in OPERATION_IDS {
            causes.push(operation_cause(id, phase));
        }
    }

    // Force the exhaustive matches above to run, so a new variant that is not
    // covered breaks the build.
    for cause in &causes {
        assert!(
            !transition_cause_kind(cause).is_empty(),
            "cause label must not be empty"
        );
    }

    let mut seen = HashSet::new();
    for cause in &causes {
        assert!(
            seen.insert(cause.clone()),
            "duplicate cause in test enumeration: {cause}"
        );
    }

    causes
}

// --------------------------------------------------
// Hand-written regression table for the transition relation
// --------------------------------------------------

/// The legal relation, copied by hand from
/// `docs/sandbox-state-machine.md`.
///
/// This is a regression guard, not an independent oracle: the same author wrote
/// the table and the specification, so it detects drift between the two, not a
/// wrong specification. It must never call `can_transition` or
/// `transition_allowed`.
fn hand_written_legal_triples() -> Vec<(SandboxState, SandboxState, TransitionCause)> {
    use ReconcileCause as R;
    use SandboxState as S;
    use TransitionCause as C;

    let mut triples = vec![
        // Pending
        (S::Pending, S::Creating, C::Admission),
        (S::Pending, S::Gone, C::CancellationBeforeClaim),
        // Creating
        (S::Creating, S::Running, C::CreationWorkerReady),
        (S::Creating, S::Failed, C::CreationWorkerFailed),
        (
            S::Creating,
            S::Failed,
            C::Reconciler(R::ConfirmedCreationFailure),
        ),
        (S::Creating, S::Terminating, C::CancellationAfterClaim),
        (S::Creating, S::Lost, C::Reconciler(R::HostReboot)),
        (S::Creating, S::Lost, C::Reconciler(R::RuntimeUnobservable)),
        // Running
        (S::Running, S::Failed, C::RuntimeCrash),
        (S::Running, S::Failed, C::InitExited),
        (S::Running, S::Lost, C::Reconciler(R::HostReboot)),
        (S::Running, S::Lost, C::Reconciler(R::RuntimeUnobservable)),
        (S::Running, S::Terminating, C::DeleteRequested),
        (S::Running, S::Terminating, C::TtlExpired),
        // Sleeping
        (
            S::Sleeping,
            S::Lost,
            C::Reconciler(R::CheckpointUnobservableAfterValidation),
        ),
        (S::Sleeping, S::Terminating, C::DeleteRequested),
        (S::Sleeping, S::Terminating, C::TtlExpired),
        // Failed
        (S::Failed, S::Terminating, C::CleanupRequested),
        // Lost
        (S::Lost, S::Running, C::Reconciler(R::AdoptedRuntime)),
        (S::Lost, S::Sleeping, C::Reconciler(R::ValidatedCheckpoint)),
        (S::Lost, S::Failed, C::Reconciler(R::ConfirmedFailure)),
        // Terminating
        (S::Terminating, S::Gone, C::CleanupVerified),
    ];

    // Operation-driven transitions are legal for any valid operation identity,
    // so the oracle covers every representative ID.
    for id in OPERATION_IDS {
        triples.push((
            S::Running,
            S::Sleeping,
            operation_cause(id, OperationPhase::CheckpointReady),
        ));
        triples.push((
            S::Sleeping,
            S::Running,
            operation_cause(id, OperationPhase::RestoreReady),
        ));
    }

    triples
}

// --------------------------------------------------
// Transition relation tests
// --------------------------------------------------

#[test]
fn transition_relation_matches_hand_written_table() {
    let expected = hand_written_legal_triples();

    let mut legal: HashSet<(SandboxState, SandboxState, TransitionCause)> = HashSet::new();

    for (from, to, cause) in expected {
        assert!(
            legal.insert((from, to, cause.clone())),
            "duplicate triple in the oracle: {from} -> {to} via {cause}"
        );
    }

    let causes = all_causes();
    let mut accepted = 0_usize;

    for from in ALL_STATES {
        for to in ALL_STATES {
            for cause in &causes {
                let actual = can_transition(from, to, cause);
                let expected_legal = legal.contains(&(from, to, cause.clone()));

                assert_eq!(
                    actual, expected_legal,
                    "relation mismatch for {from} -> {to} via {cause}: \
                     oracle says legal = {expected_legal}, implementation says {actual}"
                );

                assert_eq!(
                    transition_allowed(from, to, cause),
                    actual,
                    "can_transition and transition_allowed disagree for \
                     {from} -> {to} via {cause}"
                );

                if actual {
                    accepted += 1;
                }
            }
        }
    }

    assert_eq!(
        accepted,
        legal.len(),
        "every oracle triple must be accepted exactly once"
    );

    assert!(
        legal.len() > 18,
        "the relation is over (from, to, cause) triples, not 18 state pairs"
    );
}

#[test]
fn gone_rejects_every_cause_and_destination() {
    let causes = all_causes();

    for to in ALL_STATES {
        for cause in &causes {
            assert!(
                !can_transition(SandboxState::Gone, to, cause),
                "Gone must not transition to {to} via {cause}"
            );
        }
    }

    // Tutor probe: a reconciler finding must not resurrect a gone sandbox.
    let resurrect = TransitionCause::Reconciler(ReconcileCause::AdoptedRuntime);
    let error = check_transition(SandboxState::Gone, SandboxState::Running, &resurrect)
        .expect_err("Gone -> Running must be rejected");

    assert_eq!(error.from(), SandboxState::Gone);
    assert_eq!(error.to(), SandboxState::Running);
    assert_eq!(error.cause(), &resurrect);
}

#[test]
fn no_self_transitions() {
    for state in ALL_STATES {
        for cause in all_causes() {
            assert!(
                !can_transition(state, state, &cause),
                "{state} -> {state} via {cause} must be rejected"
            );
        }
    }
}

#[test]
fn operation_causes_respect_phase_and_state_pair() {
    use SandboxState as S;

    for id in OPERATION_IDS {
        let restore = operation_cause(id, OperationPhase::RestoreReady);
        let checkpoint = operation_cause(id, OperationPhase::CheckpointReady);

        // Correct phase on the correct pair.
        assert!(can_transition(S::Sleeping, S::Running, &restore));
        assert!(can_transition(S::Running, S::Sleeping, &checkpoint));

        // Wrong phase on the correct pair.
        assert!(!can_transition(S::Sleeping, S::Running, &checkpoint));
        assert!(!can_transition(S::Running, S::Sleeping, &restore));

        // Correct phase on the wrong pair: the operation identity must not
        // bypass the state-pair restriction.
        for (from, to) in [
            (S::Pending, S::Running),
            (S::Creating, S::Sleeping),
            (S::Failed, S::Running),
            (S::Lost, S::Running),
            (S::Terminating, S::Gone),
            (S::Gone, S::Running),
        ] {
            assert!(
                !can_transition(from, to, &restore),
                "{from} -> {to} must not be authorized by a restore operation"
            );
            assert!(
                !can_transition(from, to, &checkpoint),
                "{from} -> {to} must not be authorized by a checkpoint operation"
            );
        }
    }

    // An API request cannot impersonate an operation completion.
    assert!(!can_transition(
        S::Sleeping,
        S::Running,
        &TransitionCause::Api
    ));
    assert!(!can_transition(
        S::Running,
        S::Sleeping,
        &TransitionCause::Api
    ));
}

#[test]
fn ttl_expiry_only_terminates_running_or_sleeping() {
    use SandboxState as S;

    let ttl = TransitionCause::TtlExpired;

    assert!(can_transition(S::Running, S::Terminating, &ttl));
    assert!(can_transition(S::Sleeping, S::Terminating, &ttl));

    for (from, to) in [
        (S::Pending, S::Gone),
        (S::Pending, S::Creating),
        (S::Creating, S::Failed),
        (S::Running, S::Failed),
        (S::Running, S::Sleeping),
        (S::Sleeping, S::Lost),
        (S::Sleeping, S::Running),
        (S::Failed, S::Terminating),
        (S::Lost, S::Failed),
        (S::Terminating, S::Gone),
        (S::Gone, S::Terminating),
    ] {
        assert!(
            !can_transition(from, to, &ttl),
            "{from} -> {to} must not be authorized by ttl expiry"
        );
    }
}

#[test]
fn init_exit_transitions_running_to_failed() {
    use SandboxState as S;

    // Unit 2 has no durable event store; the lifecycle event reason *is* the
    // transition cause the caller retains. This vector stands in for the event
    // log the daemon will persist in Unit 8.
    let mut events: Vec<(SandboxState, SandboxState, TransitionCause)> = Vec::new();

    // A clean exit (status 0) and a non-zero exit both commit the same
    // transition. The exit code and signal belong to the lifecycle event
    // payload; the cause records that PID 1 exited, not why.
    for scenario in ["clean init exit", "non-zero init exit"] {
        let mut sandbox = new_sandbox();

        sandbox
            .transition(S::Creating, &TransitionCause::Admission)
            .expect("admission is legal");
        sandbox
            .transition(S::Running, &TransitionCause::CreationWorkerReady)
            .expect("readiness is legal");

        let cause = TransitionCause::InitExited;
        let committed = sandbox
            .transition(S::Failed, &cause)
            .unwrap_or_else(|error| panic!("{scenario} must commit Running -> Failed: {error}"));

        assert_eq!(committed.from(), S::Running);
        assert_eq!(committed.to(), S::Failed);
        assert_eq!(committed.version(), 3);

        assert_eq!(
            sandbox.state(),
            S::Failed,
            "the sandbox must not remain Running after PID 1 exits ({scenario})"
        );
        assert_eq!(sandbox.version(), 3);

        // The caller keeps the cause it will record as the event reason.
        events.push((committed.from(), committed.to(), cause.clone()));
    }

    let expected = (
        SandboxState::Running,
        SandboxState::Failed,
        TransitionCause::InitExited,
    );

    assert_eq!(events, vec![expected.clone(), expected]);
    assert_ne!(
        TransitionCause::InitExited,
        TransitionCause::RuntimeCrash,
        "init exit must stay distinct from a confirmed runtime crash"
    );
}

#[test]
fn init_exit_only_authorizes_running_to_failed() {
    use SandboxState as S;

    let cause = TransitionCause::InitExited;

    for from in ALL_STATES {
        for to in ALL_STATES {
            let expected = from == S::Running && to == S::Failed;

            assert_eq!(
                can_transition(from, to, &cause),
                expected,
                "{from} -> {to} via {cause} must be {}",
                if expected { "accepted" } else { "rejected" }
            );
        }
    }

    assert_eq!(
        check_transition(S::Running, S::Failed, &cause),
        Ok(()),
        "init exit is the authorized cause for Running -> Failed"
    );
}

#[test]
fn reconciler_causes_are_not_interchangeable() {
    use ReconcileCause as R;
    use SandboxState as S;
    use TransitionCause as C;

    let confirmed_creation_failure = C::Reconciler(R::ConfirmedCreationFailure);
    assert!(can_transition(
        S::Creating,
        S::Failed,
        &confirmed_creation_failure
    ));

    for (from, to) in [
        (S::Lost, S::Failed),
        (S::Running, S::Failed),
        (S::Pending, S::Failed),
        (S::Creating, S::Terminating),
        (S::Creating, S::Lost),
        (S::Gone, S::Failed),
    ] {
        assert!(
            !can_transition(from, to, &confirmed_creation_failure),
            "{from} -> {to} must not be authorized by confirmed creation failure"
        );
    }

    // Structurally similar findings must not substitute for each other.
    let look_alikes = [
        (S::Creating, S::Failed, C::Reconciler(R::ConfirmedFailure)),
        (
            S::Lost,
            S::Failed,
            C::Reconciler(R::ConfirmedCreationFailure),
        ),
        (S::Sleeping, S::Lost, C::Reconciler(R::RuntimeUnobservable)),
        (
            S::Running,
            S::Lost,
            C::Reconciler(R::CheckpointUnobservableAfterValidation),
        ),
        (S::Lost, S::Running, C::Reconciler(R::ValidatedCheckpoint)),
        (S::Lost, S::Sleeping, C::Reconciler(R::AdoptedRuntime)),
    ];

    for (from, to, cause) in look_alikes {
        assert!(
            !can_transition(from, to, &cause),
            "{from} -> {to} must not be authorized by {cause}"
        );
    }
}

// --------------------------------------------------
// Transition error context
// --------------------------------------------------

#[test]
fn rejected_transition_error_preserves_context() {
    let cause = TransitionCause::Reconciler(ReconcileCause::AdoptedRuntime);

    let error = check_transition(SandboxState::Gone, SandboxState::Running, &cause)
        .expect_err("Gone -> Running must be rejected");

    assert_eq!(error.from(), SandboxState::Gone);
    assert_eq!(error.to(), SandboxState::Running);
    assert_eq!(error.cause(), &cause);
    assert_eq!(
        error.to_string(),
        "illegal transition gone -> running caused by reconciler: adopted runtime"
    );
}

#[test]
fn sandbox_error_wraps_transition_context() {
    let mut sandbox = new_sandbox();
    let cause = TransitionCause::Api;

    let error = sandbox
        .transition(SandboxState::Running, &cause)
        .expect_err("Pending -> Running must be rejected");

    match &error {
        SandboxError::IllegalTransition(inner) => {
            assert_eq!(inner.from(), SandboxState::Pending);
            assert_eq!(inner.to(), SandboxState::Running);
            assert_eq!(inner.cause(), &cause);
        }
        other => panic!("unexpected error variant: {other:?}"),
    }

    assert!(
        error.source().is_some(),
        "SandboxError must expose the transition error as its source"
    );

    assert_eq!(sandbox.state(), SandboxState::Pending);
    assert_eq!(sandbox.version(), 0);
}

// --------------------------------------------------
// Sandbox aggregate tests
// --------------------------------------------------

#[test]
fn sandbox_requires_a_valid_spec() {
    let spec = sample_spec();

    let sandbox = Sandbox::new(
        sandbox_id("sandbox-1"),
        7,
        tenant_id("tenant-1"),
        spec.clone(),
    )
    .expect("a valid spec is accepted");

    assert_eq!(sandbox.spec(), &spec);
    assert_eq!(sandbox.state(), SandboxState::Pending);
    assert_eq!(sandbox.version(), 0);
    assert_eq!(sandbox.generation(), 7);
    assert_eq!(sandbox.owner_tenant().as_str(), "tenant-1");

    // `Sandbox::new` takes a `WorkloadSpec` by value and `WorkloadSpec` has no
    // public constructor that skips validation, so an invalid spec cannot
    // enter the aggregate.
    let invalid = WorkloadSpec::new(WorkloadSpecParams {
        timing: WorkloadTiming {
            ttl: Some(Duration::ZERO),
            idle_sleep_after: None,
        },
        ..sample_params()
    });

    assert_eq!(
        invalid,
        Err(ValidationError::ZeroDuration(TimingField::Ttl)),
        "the only spec constructor must reject invalid specs"
    );
}

#[test]
fn generation_must_be_positive() {
    assert_eq!(
        Sandbox::new(
            sandbox_id("sandbox-1"),
            0,
            tenant_id("tenant-1"),
            sample_spec()
        ),
        Err(SandboxError::InvalidGeneration)
    );

    let sandbox = Sandbox::new(
        sandbox_id("sandbox-1"),
        1,
        tenant_id("tenant-1"),
        sample_spec(),
    )
    .expect("generation 1 is valid");

    assert_eq!(sandbox.generation(), 1);
}

#[test]
fn sandbox_version_lifecycle() {
    let mut sandbox = new_sandbox();

    assert_eq!(sandbox.version(), 0);
    assert_eq!(sandbox.state(), SandboxState::Pending);

    let steps = [
        (SandboxState::Creating, TransitionCause::Admission),
        (SandboxState::Running, TransitionCause::CreationWorkerReady),
        (
            SandboxState::Sleeping,
            operation_cause("op-alpha", OperationPhase::CheckpointReady),
        ),
        (
            SandboxState::Running,
            operation_cause("op-beta", OperationPhase::RestoreReady),
        ),
        (SandboxState::Terminating, TransitionCause::TtlExpired),
        (SandboxState::Gone, TransitionCause::CleanupVerified),
    ];

    // The caller keeps the cause after a successful transition, so it can be
    // attached to the lifecycle event.
    let mut event_causes: Vec<TransitionCause> = Vec::new();
    let mut previous = SandboxState::Pending;

    for (index, (next, cause)) in steps.iter().enumerate() {
        let committed = sandbox
            .transition(*next, cause)
            .expect("documented transition must commit");
        event_causes.push(cause.clone());

        let expected_version = (index as u64) + 1;

        assert_eq!(committed.from(), previous);
        assert_eq!(committed.to(), *next);
        assert_eq!(committed.version(), expected_version);
        assert_eq!(sandbox.version(), expected_version);
        assert_eq!(sandbox.state(), *next);

        previous = *next;
    }

    assert_eq!(event_causes.len(), steps.len());
    assert_eq!(sandbox.state(), SandboxState::Gone);
    assert_eq!(sandbox.version(), steps.len() as u64);
}

#[test]
fn rejected_transition_leaves_state_and_version_unchanged() {
    let mut sandbox = new_sandbox();

    let rejected = [
        (SandboxState::Running, TransitionCause::Api),
        (SandboxState::Sleeping, TransitionCause::Admission),
        (SandboxState::Creating, TransitionCause::CleanupVerified),
        (
            SandboxState::Creating,
            TransitionCause::Reconciler(ReconcileCause::AdoptedRuntime),
        ),
        (
            SandboxState::Creating,
            operation_cause("op-alpha", OperationPhase::RestoreReady),
        ),
    ];

    for (to, cause) in rejected {
        assert!(
            sandbox.transition(to, &cause).is_err(),
            "pending -> {to} via {cause} must be rejected"
        );

        assert_eq!(sandbox.state(), SandboxState::Pending);
        assert_eq!(sandbox.version(), 0);
    }

    sandbox
        .transition(SandboxState::Creating, &TransitionCause::Admission)
        .expect("admission is legal");

    assert_eq!(sandbox.state(), SandboxState::Creating);
    assert_eq!(sandbox.version(), 1);
}

#[test]
fn version_overflow_leaves_state_and_version_unchanged() {
    let mut sandbox = new_sandbox();
    sandbox.set_version_for_test(u64::MAX);

    // An illegal transition still reports the relation error, not overflow.
    assert!(matches!(
        sandbox.transition(SandboxState::Running, &TransitionCause::Api),
        Err(SandboxError::IllegalTransition(_))
    ));
    assert_eq!(sandbox.state(), SandboxState::Pending);
    assert_eq!(sandbox.version(), u64::MAX);

    // A legal transition cannot increment past u64::MAX.
    assert_eq!(
        sandbox.transition(SandboxState::Creating, &TransitionCause::Admission),
        Err(SandboxError::VersionExhausted)
    );
    assert_eq!(sandbox.state(), SandboxState::Pending);
    assert_eq!(sandbox.version(), u64::MAX);
}

// --------------------------------------------------
// Identifier tests
// --------------------------------------------------

fn assert_id_grammar<T>(label: &str, constructor: fn(String) -> Result<T, ValidationError>)
where
    T: AsRef<str> + fmt::Debug + PartialEq,
{
    let max = "a".repeat(MAX_ID_LEN);
    let over = "a".repeat(MAX_ID_LEN + 1);

    let invalid: Vec<(&str, &str, ValidationError)> = vec![
        (
            "",
            "empty value",
            ValidationError::InvalidId(IdViolation::Empty),
        ),
        (
            over.as_str(),
            "one byte over the maximum",
            ValidationError::InvalidId(IdViolation::TooLong {
                len: MAX_ID_LEN + 1,
                max: MAX_ID_LEN,
            }),
        ),
        (
            "Sandbox",
            "uppercase letters",
            ValidationError::InvalidId(IdViolation::InvalidCharacter { byte: b'S' }),
        ),
        (
            "with space",
            "spaces",
            ValidationError::InvalidId(IdViolation::InvalidCharacter { byte: b' ' }),
        ),
        (
            "under_score",
            "underscores",
            ValidationError::InvalidId(IdViolation::InvalidCharacter { byte: b'_' }),
        ),
        (
            "-abc",
            "a leading hyphen",
            ValidationError::InvalidId(IdViolation::LeadingHyphen),
        ),
        (
            "--force",
            "the '--force' flag lookalike",
            ValidationError::InvalidId(IdViolation::LeadingHyphen),
        ),
        (
            "-h",
            "the '-h' flag lookalike",
            ValidationError::InvalidId(IdViolation::LeadingHyphen),
        ),
        (
            "abc-",
            "a trailing hyphen",
            ValidationError::InvalidId(IdViolation::TrailingHyphen),
        ),
        (
            "a--b",
            "consecutive hyphens",
            ValidationError::InvalidId(IdViolation::ConsecutiveHyphens),
        ),
    ];

    for (input, description, expected) in invalid {
        assert_eq!(
            constructor(input.to_string()),
            Err(expected),
            "{label} must reject {description}: {input:?}"
        );
    }

    for valid in ["a", "0", "sandbox-1", max.as_str()] {
        let parsed = constructor(valid.to_string())
            .unwrap_or_else(|error| panic!("{label} must accept {valid:?}: {error}"));

        assert_eq!(parsed.as_ref(), valid, "{label} must round-trip its value");
    }
}

#[test]
fn ids_share_one_strict_grammar() {
    assert_id_grammar("SandboxId", SandboxId::new);
    assert_id_grammar("TenantId", TenantId::new);
    assert_id_grammar("OperationId", OperationId::new);
}

#[test]
fn ids_expose_their_value() {
    let id = sandbox_id("sandbox-1");

    assert_eq!(id.as_str(), "sandbox-1");
    assert_eq!(id.as_ref(), "sandbox-1");
    assert_eq!(id.to_string(), "sandbox-1");
}

// --------------------------------------------------
// Resource tests
// --------------------------------------------------

#[test]
fn resource_limits_reject_zero() {
    assert_eq!(
        CpuMillicores::new(0),
        Err(ValidationError::ZeroResource(ResourceKind::Cpu))
    );
    assert_eq!(
        MemoryBytes::new(0),
        Err(ValidationError::ZeroResource(ResourceKind::Memory))
    );
    assert_eq!(
        DiskBytes::new(0),
        Err(ValidationError::ZeroResource(ResourceKind::Disk))
    );
}

#[test]
fn resource_limits_preserve_values() {
    let cpu = CpuMillicores::new(1).expect("1 millicore is valid");
    let memory = MemoryBytes::new(1).expect("1 byte is valid");
    let disk = DiskBytes::new(u64::MAX).expect("u64::MAX bytes is valid");

    assert_eq!(cpu.get(), 1);
    assert_eq!(memory.get(), 1);
    assert_eq!(disk.get(), u64::MAX);

    let limits = ResourceLimits::new(cpu, memory, Some(disk));
    assert_eq!(limits.cpu(), cpu);
    assert_eq!(limits.memory(), memory);
    assert_eq!(limits.disk(), Some(disk));

    let without_disk = ResourceLimits::new(cpu, memory, None);
    assert_eq!(without_disk.cpu(), cpu);
    assert_eq!(without_disk.memory(), memory);
    assert_eq!(
        without_disk.disk(),
        None,
        "absent disk means no client-requested quota"
    );
}

#[test]
fn absent_disk_is_not_zero_and_not_unlimited() {
    // Zero can still not be constructed as a DiskBytes value.
    assert_eq!(
        DiskBytes::new(0),
        Err(ValidationError::ZeroResource(ResourceKind::Disk))
    );

    let limits = sample_limits_without_disk();
    assert_eq!(limits.disk(), None);

    let spec = WorkloadSpec::new(WorkloadSpecParams {
        limits,
        ..sample_params()
    })
    .expect("a spec without a disk request is valid");

    assert_eq!(spec.limits().disk(), None);
}

// --------------------------------------------------
// Digest tests
// --------------------------------------------------

#[test]
fn digest_must_be_canonical_sha256() {
    let valid_hex = digest_hex();
    let valid = format!("sha256:{valid_hex}");

    let digest = ArtifactDigest::new(valid.clone()).expect("canonical digest");
    assert_eq!(digest.as_str(), valid);

    let cases: Vec<(String, &str, ValidationError)> = vec![
        (
            String::new(),
            "empty value",
            ValidationError::InvalidDigest(DigestViolation::MissingPrefix),
        ),
        (
            valid_hex.clone(),
            "missing algorithm prefix",
            ValidationError::InvalidDigest(DigestViolation::MissingPrefix),
        ),
        (
            format!("md5:{valid_hex}"),
            "unsupported algorithm",
            ValidationError::InvalidDigest(DigestViolation::UnsupportedAlgorithm),
        ),
        (
            format!("sha512:{valid_hex}"),
            "wrong algorithm",
            ValidationError::InvalidDigest(DigestViolation::UnsupportedAlgorithm),
        ),
        (
            format!("sha256:{}", &valid_hex[..63]),
            "too-short payload",
            ValidationError::InvalidDigest(DigestViolation::InvalidLength {
                got: 63,
                expected: 64,
            }),
        ),
        (
            format!("sha256:{valid_hex}0"),
            "too-long payload",
            ValidationError::InvalidDigest(DigestViolation::InvalidLength {
                got: 65,
                expected: 64,
            }),
        ),
        (
            format!("sha256:{}", valid_hex.to_uppercase()),
            "uppercase hexadecimal",
            ValidationError::InvalidDigest(DigestViolation::InvalidCharacter { byte: b'A' }),
        ),
        (
            format!("sha256:{}", "g".repeat(64)),
            "non-hexadecimal payload",
            ValidationError::InvalidDigest(DigestViolation::InvalidCharacter { byte: b'g' }),
        ),
    ];

    for (input, description, expected) in cases {
        assert_eq!(
            ArtifactDigest::new(input.clone()),
            Err(expected),
            "digest must reject {description}: {input:?}"
        );
    }

    assert_eq!(
        sample_artifact().digest(),
        &sample_digest(),
        "artifact must expose its digest"
    );
}

// --------------------------------------------------
// Hostname tests
// --------------------------------------------------

#[test]
fn hostname_follows_rfc1123_label_rules() {
    for valid in ["a", "web-01", "0", "123", "sandbox"] {
        let hostname = Hostname::new(valid)
            .unwrap_or_else(|error| panic!("hostname must accept {valid:?}: {error}"));

        assert_eq!(hostname.as_str(), valid);
    }

    let max = "a".repeat(MAX_HOSTNAME_LEN);
    let at_limit = Hostname::new(max).expect("63 bytes is the maximum label");
    assert_eq!(at_limit.as_str().len(), MAX_HOSTNAME_LEN);

    let cases: Vec<(String, &str, ValidationError)> = vec![
        (
            String::new(),
            "empty value",
            ValidationError::InvalidHostname(HostnameViolation::Empty),
        ),
        (
            "a".repeat(MAX_HOSTNAME_LEN + 1),
            "more than 63 bytes",
            ValidationError::InvalidHostname(HostnameViolation::TooLong {
                len: MAX_HOSTNAME_LEN + 1,
                max: MAX_HOSTNAME_LEN,
            }),
        ),
        (
            "Web".to_string(),
            "uppercase letters",
            ValidationError::InvalidHostname(HostnameViolation::InvalidCharacter { byte: b'W' }),
        ),
        (
            "-web".to_string(),
            "a leading hyphen",
            ValidationError::InvalidHostname(HostnameViolation::LeadingHyphen),
        ),
        (
            "web-".to_string(),
            "a trailing hyphen",
            ValidationError::InvalidHostname(HostnameViolation::TrailingHyphen),
        ),
        (
            "web_1".to_string(),
            "an underscore",
            ValidationError::InvalidHostname(HostnameViolation::InvalidCharacter { byte: b'_' }),
        ),
        (
            "web.local".to_string(),
            "a dot (this type is one label)",
            ValidationError::InvalidHostname(HostnameViolation::InvalidCharacter { byte: b'.' }),
        ),
    ];

    for (input, description, expected) in cases {
        assert_eq!(
            Hostname::new(input.clone()),
            Err(expected),
            "hostname must reject {description}: {input:?}"
        );
    }
}

// --------------------------------------------------
// Trust tests
// --------------------------------------------------

fn trust_rank(level: TrustLevel) -> u8 {
    match level {
        TrustLevel::Trusted => 0,
        TrustLevel::Untrusted => 1,
        TrustLevel::Hostile => 2,
    }
}

#[test]
fn security_context_evaluates_policy() {
    let cases = [
        (
            TrustLevel::Trusted,
            TrustPolicy::preserve_declared(),
            TrustLevel::Trusted,
        ),
        (
            TrustLevel::Untrusted,
            TrustPolicy::preserve_declared(),
            TrustLevel::Untrusted,
        ),
        (
            TrustLevel::Hostile,
            TrustPolicy::preserve_declared(),
            TrustLevel::Hostile,
        ),
        (
            TrustLevel::Trusted,
            TrustPolicy::require_at_least(TrustLevel::Untrusted),
            TrustLevel::Untrusted,
        ),
        (
            TrustLevel::Untrusted,
            TrustPolicy::require_at_least(TrustLevel::Hostile),
            TrustLevel::Hostile,
        ),
        (
            TrustLevel::Hostile,
            TrustPolicy::require_at_least(TrustLevel::Trusted),
            TrustLevel::Hostile,
        ),
        (
            TrustLevel::Untrusted,
            TrustPolicy::require_at_least(TrustLevel::Trusted),
            TrustLevel::Untrusted,
        ),
    ];

    for (declared, policy, expected_effective) in cases {
        let context = SecurityContext::evaluate(declared, policy);

        assert_eq!(context.declared_trust(), declared);
        assert_eq!(
            context.effective_trust(),
            expected_effective,
            "policy {:?} applied to {declared:?}",
            policy
        );
    }
}

#[test]
fn trust_policy_never_weakens_trust() {
    let levels = [
        TrustLevel::Trusted,
        TrustLevel::Untrusted,
        TrustLevel::Hostile,
    ];

    for declared in levels {
        for minimum in levels {
            let context =
                SecurityContext::evaluate(declared, TrustPolicy::require_at_least(minimum));

            assert!(
                trust_rank(context.effective_trust()) >= trust_rank(declared),
                "policy weakened trust: declared {declared:?}, effective {:?}",
                context.effective_trust()
            );

            assert!(
                trust_rank(context.effective_trust()) >= trust_rank(minimum),
                "policy minimum {minimum:?} was not enforced"
            );
        }
    }
}

#[test]
fn weaker_effective_trust_is_rejected() {
    assert_eq!(
        SecurityContext::from_parts(TrustLevel::Hostile, TrustLevel::Trusted),
        Err(ValidationError::WeakerEffectiveTrust {
            declared: TrustLevel::Hostile,
            effective: TrustLevel::Trusted,
        })
    );

    assert!(SecurityContext::from_parts(TrustLevel::Untrusted, TrustLevel::Untrusted).is_ok());
    assert!(SecurityContext::from_parts(TrustLevel::Trusted, TrustLevel::Hostile).is_ok());
    assert!(SecurityContext::from_parts(TrustLevel::Trusted, TrustLevel::Untrusted).is_ok());
}

// --------------------------------------------------
// WorkloadSpec tests
// --------------------------------------------------

#[test]
fn timing_values_are_stored_independently() {
    let ttl = Duration::from_secs(5);
    let idle_sleep_after = Duration::from_secs(30);

    // The production constructor takes `WorkloadTiming` with named fields; this
    // checks the two values are stored separately, not that a compile error
    // exists for swapping them.
    let spec = spec_with_timing(Some(ttl), Some(idle_sleep_after)).expect("valid timing");

    assert_eq!(spec.ttl(), Some(ttl));
    assert_eq!(spec.idle_sleep_after(), Some(idle_sleep_after));
    assert_ne!(spec.ttl(), spec.idle_sleep_after());
}

#[test]
fn zero_durations_are_rejected() {
    assert_eq!(
        spec_with_timing(Some(Duration::ZERO), None),
        Err(ValidationError::ZeroDuration(TimingField::Ttl))
    );

    assert_eq!(
        spec_with_timing(None, Some(Duration::ZERO)),
        Err(ValidationError::ZeroDuration(TimingField::IdleSleepAfter))
    );

    // The TTL is validated first when both are zero.
    assert_eq!(
        spec_with_timing(Some(Duration::ZERO), Some(Duration::ZERO)),
        Err(ValidationError::ZeroDuration(TimingField::Ttl))
    );

    assert!(spec_with_timing(None, None).is_ok());
    assert!(
        spec_with_timing(Some(Duration::from_nanos(1)), Some(Duration::from_nanos(1))).is_ok(),
        "the smallest positive duration is valid"
    );
}

#[test]
fn workload_spec_getters_return_exact_values() {
    let hostname = Hostname::new("web-01").expect("valid hostname");
    let needs = BTreeSet::from([WorkloadNeed::Docker, WorkloadNeed::Kvm]);
    let ttl = Duration::from_secs(60);
    let idle_sleep_after = Duration::from_secs(10);

    let params = WorkloadSpecParams {
        artifact: sample_artifact(),
        limits: sample_limits(),
        hostname: Some(hostname.clone()),
        timing: WorkloadTiming {
            ttl: Some(ttl),
            idle_sleep_after: Some(idle_sleep_after),
        },
        security: sample_security(),
        needs: needs.clone(),
        needs_gpu: true,
    };

    let spec = WorkloadSpec::new(params.clone()).expect("valid spec");

    assert_eq!(spec.artifact(), &params.artifact);
    assert_eq!(spec.limits(), &params.limits);
    assert_eq!(spec.hostname(), Some(&hostname));
    assert_eq!(spec.ttl(), Some(ttl));
    assert_eq!(spec.idle_sleep_after(), Some(idle_sleep_after));
    assert_eq!(spec.security(), &params.security);
    assert_eq!(spec.needs(), &needs);
    assert!(spec.needs_gpu());

    let without_optional = WorkloadSpec::new(WorkloadSpecParams {
        hostname: None,
        ..sample_params()
    })
    .expect("hostname and timing are optional");

    assert!(without_optional.hostname().is_none());
    assert!(without_optional.ttl().is_none());
    assert!(without_optional.idle_sleep_after().is_none());
}

// --------------------------------------------------
// Error presentation tests
// --------------------------------------------------

#[test]
fn validation_errors_are_descriptive() {
    let cases: Vec<(ValidationError, &str)> = vec![
        (
            SandboxId::new("--force").expect_err("leading hyphen is rejected"),
            "must not start with '-'",
        ),
        (
            CpuMillicores::new(0).expect_err("zero cpu is rejected"),
            "cpu",
        ),
        (
            ArtifactDigest::new("md5:abc").expect_err("md5 is rejected"),
            "sha256",
        ),
        (
            Hostname::new("Web").expect_err("uppercase hostname is rejected"),
            "hostname",
        ),
        (
            spec_with_timing(Some(Duration::ZERO), None).expect_err("zero ttl is rejected"),
            "ttl",
        ),
        (
            SecurityContext::from_parts(TrustLevel::Hostile, TrustLevel::Trusted)
                .expect_err("weaker effective trust is rejected"),
            "weaker",
        ),
    ];

    for (error, needle) in cases {
        let message = error.to_string();

        assert!(
            message.contains(needle),
            "error message {message:?} should contain {needle:?}"
        );

        // Every public error implements std::error::Error.
        let boxed: Box<dyn Error> = Box::new(error);
        assert!(!boxed.to_string().is_empty());
    }

    assert!(
        SandboxError::InvalidGeneration
            .to_string()
            .contains("generation")
    );
}

// --------------------------------------------------
// Exec environment tests
// --------------------------------------------------

#[test]
fn exec_path_defaults_to_the_fixed_phase1_value() {
    assert_eq!(DEFAULT_EXEC_PATH, "/usr/local/bin:/usr/bin:/bin");

    // The resolver is a pure function of the client input; it cannot read the
    // process environment. The host PATH never leaks into the default.
    assert_eq!(exec_path(None), DEFAULT_EXEC_PATH);

    // A client-supplied PATH is used verbatim, including an explicit empty one.
    assert_eq!(exec_path(Some("/opt/bin:/bin")), "/opt/bin:/bin");
    assert_eq!(exec_path(Some("")), "");
}

// --------------------------------------------------
// Sandbox reference and init-exit detail tests
// --------------------------------------------------

#[test]
fn sandbox_ref_requires_a_nonzero_generation() {
    let id = sandbox_id("sandbox-1");

    assert_eq!(
        SandboxRef::new(id.clone(), 0),
        Err(SandboxError::InvalidGeneration)
    );

    let reference = SandboxRef::new(id.clone(), 7).expect("generation 7 is valid");
    assert_eq!(reference.id(), &id);
    assert_eq!(reference.generation(), 7);
    assert_eq!(reference.to_string(), "sandbox-1@7");
}

#[test]
fn sandbox_reference_matches_the_aggregate() {
    let sandbox = new_sandbox();
    let reference = sandbox.reference();

    assert_eq!(reference.id(), sandbox.id());
    assert_eq!(reference.generation(), sandbox.generation());
}

#[test]
fn init_exit_statuses_are_typed_and_range_checked() {
    // Exit code zero is a present value, not absence.
    assert_eq!(InitExit::exit_code(0), InitExit::ExitCode(0));
    assert_eq!(InitExit::exit_code(255), InitExit::ExitCode(255));

    assert_eq!(
        InitExit::exit_code_from_wire(256),
        Err(InitExitError::ExitCodeOutOfRange {
            value: 256,
            max: 255
        })
    );

    assert_eq!(InitExit::signal(1), Ok(InitExit::Signal(1)));
    assert_eq!(InitExit::signal(64), Ok(InitExit::Signal(64)));
    assert_eq!(
        InitExit::signal(0),
        Err(InitExitError::SignalOutOfRange {
            value: 0,
            min: 1,
            max: 64
        })
    );
    assert_eq!(
        InitExit::signal(65),
        Err(InitExitError::SignalOutOfRange {
            value: 65,
            min: 1,
            max: 64
        })
    );

    assert_eq!(InitExit::unavailable(), InitExit::Unavailable);
}
