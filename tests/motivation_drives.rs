//! Integration tests for pure motivation, drive-stage, space-gap, and evaluation-window rules.
//!
//! All numeric scenario constants (8s TTL, 10s emergency window, `[0, 60)` window,
//! 12 eval cap, 1 emergency reserve, 3 exploration cap, 2s->4s backoff, 5s queue review,
//! 2 consecutive deferrals) live strictly here as test fixtures from
//! `docs/architecture/drive-scenarios.md`, never as production defaults.

use std::collections::{BTreeMap, BTreeSet};

use hormia_os::cognition::motivation::{
    BenefitCertainty, BudgetPool, CandidateRank, CanonicalObservation, CanonicalObservationKey,
    DeferralTracker, Drive, DriveContinuityKey, DriveEvalInput, DriveGate, DriveOutputKind,
    DriveStage, EffectWindowStatus, EvalAdmission, EvalRequest, EvalUsageSnapshot, EvaluationId,
    EvidenceKind, ExistingEvalRecord, FactResolution, FactTopic, GapHoldReason, LogicalCounterKey,
    ObservationProvenance, ObservationRecord, OutcomeKey, PreviousDriveState, Priority,
    ProposalEnvelope, ProposalRejectionReason, QuarantineReason, ReviewScheduleInputs, RiskLevel,
    SettlementPlan, Signal, SignalContent, SignalIdentity, SignalQuarantineReason,
    SpaceGapDecision, SpaceGapInput, StageReason, SupportProposition, UnreflectedConsumption,
    ValidityInterval, ValueUnit, WindowConfig, WithdrawalReason, WorkWindow, admit_evaluation,
    assess_space_gap, bind_outcome_after_entry, check_effect_window, combine_drive_decisions,
    compute_backoff_ms, count_independent_support, evaluate_drive, ingest_observations,
    link_evaluation_to_goal, next_review_at, register_signals, resolve_latest_fact,
    select_next_candidate, settle_evaluation, validate_proposal,
};
use hormia_os::domain::{
    Budget, ControlState, Delivery, Error, Fact, GoalChange, GoalState, HeldClosure,
    InferenceInput, Instant, Observation, ObservationKey, Proposal, ProposalKind, Receipt, Scope,
    Target,
};

const GIB: u64 = 1024 * 1024 * 1024;
const REQUIRED_5G: u64 = 5 * GIB;
const FREE_3G: u64 = 3 * GIB;
const FREE_6G: u64 = 6 * GIB;
const FREE_8G: u64 = 8 * GIB;
const CONSUMPTION_2G: u64 = 2 * GIB;
const TTL_MS: u64 = 8_000;
const EMERGENCY_MS: u64 = 10_000;
const WINDOW_START_MS: u64 = 0;
const DEADLINE_MS: u64 = 60_000;

const TARGET_VOL: Target = Target {
    id: 1,
    generation: 1,
};

const OUTCOME_K: OutcomeKey = OutcomeKey {
    purpose_id: 10,
    target_id: 1,
    outcome_id: 100,
    window_id: 1,
};

fn s(boot_id: u64, secs: u64) -> Instant {
    Instant {
        boot_id,
        ms: secs * 1_000,
    }
}

fn fixture_window(boot_id: u64) -> WorkWindow {
    WorkWindow {
        boot_id,
        start_ms: WINDOW_START_MS,
        deadline_ms: DEADLINE_MS,
        emergency_window_ms: EMERGENCY_MS,
    }
}

fn all_budget(n: u64) -> Budget {
    Budget {
        evaluations: n,
        observations: n,
        time_ms: n,
        read_bytes: n,
        write_bytes: n,
        tokens: n,
        cost_units: n,
        retries: n,
    }
}

fn one_eval_budget() -> Budget {
    Budget {
        evaluations: 1,
        observations: 1,
        time_ms: 100,
        read_bytes: 1_024,
        write_bytes: 0,
        tokens: 0,
        cost_units: 1,
        retries: 0,
    }
}

fn fixture_config(reserved_emergency_evaluations: u64) -> WindowConfig {
    WindowConfig {
        max_evaluations: 12,
        reserved_emergency_evaluations,
        reserved_emergency_budget: if reserved_emergency_evaluations > 0 {
            one_eval_budget()
        } else {
            Budget::default()
        },
        max_explorations: 3,
        backoff_initial_ms: 2_000,
        backoff_max_ms: 4_000,
        max_consecutive_deferrals: 2,
        queue_review_interval_ms: 5_000,
    }
}

fn default_provenance(
    unit: ValueUnit,
    fault_domain: Option<u64>,
    direct: bool,
) -> ObservationProvenance {
    ObservationProvenance {
        clock_id: 1,
        time_unit_ms: 1,
        unit,
        measurer_version: 1,
        lineage: Vec::new(),
        fault_domain,
        direct_measurement: direct,
        is_prediction: !direct,
    }
}

fn make_record(
    key: ObservationKey,
    target: Target,
    observed_at: Instant,
    valid_until: Instant,
    fact: Fact,
    provenance: ObservationProvenance,
    receipt: Receipt,
) -> ObservationRecord {
    ObservationRecord {
        delivery: Delivery {
            body: Observation {
                key,
                target,
                observed_at,
                valid_until,
                fact,
            },
            receipt,
        },
        provenance,
    }
}

fn receipt(boot_id: u64, seq: u64, collection_id: u64, delivery_id: u64) -> Receipt {
    Receipt {
        received_at: s(boot_id, 40 + (seq % 15)),
        sequence: seq,
        collection_id,
        delivery_id,
    }
}

fn free_obs(
    source_id: u64,
    cause_id: u64,
    obs_id: u64,
    obs_sec: u64,
    bytes: u64,
    fault_domain: Option<u64>,
    seq: u64,
) -> ObservationRecord {
    let observed_at = s(1, obs_sec);
    let valid_until = Instant {
        boot_id: 1,
        ms: observed_at.ms + TTL_MS,
    };
    make_record(
        ObservationKey {
            source_id,
            cause_id,
            observation_id: obs_id,
        },
        TARGET_VOL,
        observed_at,
        valid_until,
        Fact::FreeBytes(bytes),
        default_provenance(ValueUnit::Bytes, fault_domain, true),
        receipt(1, seq, seq + 100, seq + 200),
    )
}

fn drive_input<'a>(
    drive: Drive,
    topic: FactTopic,
    proposition: SupportProposition,
    now: Option<Instant>,
    ingestion: &'a hormia_os::cognition::motivation::IngestionResult,
) -> DriveEvalInput<'a> {
    DriveEvalInput {
        outcome_key: OUTCOME_K,
        drive,
        target: TARGET_VOL,
        fact_topic: topic,
        proposition,
        window: fixture_window(1),
        now,
        last_clock: None,
        expected_clock_id: Some(1),
        last_processed_at: None,
        control_state: ControlState::Running,
        withdrawal: None,
        gate: DriveGate::Standard,
        previous: PreviousDriveState {
            binding: None,
            stage: DriveStage::None,
            valid_interval: None,
        },
        ingestion,
        purpose_version: 1,
        policy_version: 1,
        rule_version: 1,
    }
}

fn budget_pool(total: u64, used: u64, pending: u64, protected: Budget) -> BudgetPool {
    BudgetPool {
        total: all_budget(total),
        used: all_budget(used),
        pending_reserved: all_budget(pending),
        protected_emergency: protected,
    }
}

// ---------------------------------------------------------------------------
// D01: Normal path - t=49 clue, t=50 imminent prevention active, responsibility clue
// ---------------------------------------------------------------------------
#[test]
fn d01_imminent_direct_activates_prevention_only() {
    let rec = free_obs(1, 101, 1, 49, FREE_3G, Some(1), 1);
    let ingestion = ingest_observations(&[rec]);
    let prop = SupportProposition::CurrentShortfall {
        required_bytes: REQUIRED_5G,
    };

    let prev_49 = evaluate_drive(drive_input(
        Drive::Prevention,
        FactTopic::FreeSpace,
        prop,
        Some(s(1, 49)),
        &ingestion,
    ));
    assert_eq!(prev_49.stage, DriveStage::Clue);
    assert_eq!(prev_49.reason, StageReason::SingleClue);

    let prev_50 = evaluate_drive(drive_input(
        Drive::Prevention,
        FactTopic::FreeSpace,
        prop,
        Some(s(1, 50)),
        &ingestion,
    ));
    assert_eq!(prev_50.stage, DriveStage::Active);
    assert_eq!(prev_50.reason, StageReason::ImminentDirect);
    assert_eq!(prev_50.output, DriveOutputKind::ImmediateEnsureSpaceReview);

    // Responsibility does NOT receive the imminent single-sample activation.
    let resp_50 = evaluate_drive(drive_input(
        Drive::Responsibility,
        FactTopic::FreeSpace,
        prop,
        Some(s(1, 50)),
        &ingestion,
    ));
    assert_eq!(resp_50.stage, DriveStage::Clue);
    assert_eq!(resp_50.reason, StageReason::SingleClue);

    // Combined recommendation still emits EnsureSpace without adding stages.
    let combined = combine_drive_decisions(&[resp_50, prev_50]);
    assert_eq!(combined.recommended_kind, ProposalKind::EnsureSpace);
    assert_eq!(combined.ensure_space_drives, vec![Drive::Prevention]);
}

#[test]
fn d01_prediction_alone_cannot_trigger_imminent_prevention() {
    let mut prov = default_provenance(ValueUnit::Bytes, Some(1), false);
    prov.is_prediction = true;
    let rec = make_record(
        ObservationKey {
            source_id: 1,
            cause_id: 101,
            observation_id: 1,
        },
        TARGET_VOL,
        s(1, 50),
        s(1, 58),
        Fact::ScheduledConsumption {
            at: s(1, 55),
            bytes: CONSUMPTION_2G,
        },
        prov,
        receipt(1, 1, 1, 1),
    );
    let ingestion = ingest_observations(&[rec]);
    let decision = evaluate_drive(drive_input(
        Drive::Prevention,
        FactTopic::ScheduledConsumption,
        SupportProposition::PredictedShortfall {
            free_bytes: FREE_6G,
            required_bytes: REQUIRED_5G,
        },
        Some(s(1, 50)),
        &ingestion,
    ));
    assert_eq!(decision.stage, DriveStage::Clue);
    assert_eq!(decision.reason, StageReason::SingleClue);
}

// ---------------------------------------------------------------------------
// D02 / I06 / X16 / X17: Space gap math (F/Q/R), overflow safety, natural resolution
// ---------------------------------------------------------------------------
#[test]
fn d02_i06_x17_space_gap_and_natural_resolution_matrix() {
    let base = SpaceGapInput {
        free_bytes: Some(FREE_6G),
        required_bytes: REQUIRED_5G,
        unreflected_consumption: UnreflectedConsumption::Known(CONSUMPTION_2G),
        protected_original_intact: Some(true),
        pending_effects: false,
        p0_active: false,
        now: Some(s(1, 52)),
        window: fixture_window(1),
    };

    // F=6, R=5, Q=Known(2) => predicted shortfall 1 GiB
    assert_eq!(
        assess_space_gap(base),
        SpaceGapDecision::PredictedShortfall {
            projected_shortfall_bytes: GIB,
        }
    );

    // F=6, R=5, Q=Known(0) => natural resolution eligible
    let drop_6_0 = assess_space_gap(SpaceGapInput {
        unreflected_consumption: UnreflectedConsumption::Known(0),
        ..base
    });
    assert_eq!(drop_6_0, SpaceGapDecision::NaturalResolutionEligible);
    assert_eq!(
        drop_6_0.plan_goal_drop(GoalState::Active),
        Some(GoalChange::Direct(GoalState::Dropped))
    );
    assert_eq!(
        drop_6_0.plan_goal_drop(GoalState::Held),
        Some(GoalChange::AtomicViaActive {
            reason: HeldClosure::IndependentNaturalResolution,
            end: GoalState::Dropped,
        })
    );
    assert_eq!(drop_6_0.plan_goal_drop(GoalState::Satisfied), None);

    // F=5, R=5, Q=Known(0) => exact threshold meets natural resolution
    assert_eq!(
        assess_space_gap(SpaceGapInput {
            free_bytes: Some(REQUIRED_5G),
            unreflected_consumption: UnreflectedConsumption::Known(0),
            ..base
        }),
        SpaceGapDecision::NaturalResolutionEligible
    );

    // F=8, R=5, Q=Known(2) => expected 6 >= 5 => natural resolution eligible
    assert_eq!(
        assess_space_gap(SpaceGapInput {
            free_bytes: Some(FREE_8G),
            unreflected_consumption: UnreflectedConsumption::Known(CONSUMPTION_2G),
            ..base
        }),
        SpaceGapDecision::NaturalResolutionEligible
    );

    // F=6, R=5, Q=Unknown => NEVER assume Q=0; Hold!
    let hold_q = assess_space_gap(SpaceGapInput {
        unreflected_consumption: UnreflectedConsumption::Unknown,
        ..base
    });
    assert_eq!(
        hold_q,
        SpaceGapDecision::Hold(GapHoldReason::UnreflectedConsumptionUnknown)
    );
    assert_eq!(hold_q.plan_goal_drop(GoalState::Held), None);

    // F=3, R=5, Q=Unknown => fresh direct shortfall allowed; prediction unavailable!
    assert_eq!(
        assess_space_gap(SpaceGapInput {
            free_bytes: Some(FREE_3G),
            unreflected_consumption: UnreflectedConsumption::Unknown,
            ..base
        }),
        SpaceGapDecision::CurrentShortfall {
            shortfall_bytes: 2 * GIB,
            prediction_available: false,
            projected_shortfall_bytes: None,
        }
    );

    // Missing/violated protected original blocks even direct shortfall (D11 / X17)
    assert_eq!(
        assess_space_gap(SpaceGapInput {
            free_bytes: Some(FREE_3G),
            protected_original_intact: None,
            ..base
        }),
        SpaceGapDecision::Hold(GapHoldReason::ProtectedOriginalMissingOrViolated)
    );
    assert_eq!(
        assess_space_gap(SpaceGapInput {
            free_bytes: Some(FREE_3G),
            protected_original_intact: Some(false),
            ..base
        }),
        SpaceGapDecision::Hold(GapHoldReason::ProtectedOriginalMissingOrViolated)
    );

    // Pending effects and P0 block natural resolution and new changes (X16 / INV-08)
    assert_eq!(
        assess_space_gap(SpaceGapInput {
            unreflected_consumption: UnreflectedConsumption::Known(0),
            pending_effects: true,
            ..base
        }),
        SpaceGapDecision::Hold(GapHoldReason::PendingEffects)
    );
    assert_eq!(
        assess_space_gap(SpaceGapInput {
            unreflected_consumption: UnreflectedConsumption::Known(0),
            p0_active: true,
            ..base
        }),
        SpaceGapDecision::Hold(GapHoldReason::StoppedByP0)
    );

    // Missing free bytes
    assert_eq!(
        assess_space_gap(SpaceGapInput {
            free_bytes: None,
            ..base
        }),
        SpaceGapDecision::Hold(GapHoldReason::FreeSpaceUnknown)
    );

    // Deadline boundary blocks new changes and window-bound resolution
    assert_eq!(
        assess_space_gap(SpaceGapInput {
            free_bytes: Some(FREE_3G),
            now: Some(s(1, 60)),
            ..base
        }),
        SpaceGapDecision::Hold(GapHoldReason::DeadlineReached)
    );
}

#[test]
fn space_gap_arithmetic_is_overflow_safe_at_u64_max() {
    // F = MAX, R = MAX, Q = 1 => F - Q = MAX - 1 < MAX (must NOT saturate R+Q to MAX!)
    let decision = assess_space_gap(SpaceGapInput {
        free_bytes: Some(u64::MAX),
        required_bytes: u64::MAX,
        unreflected_consumption: UnreflectedConsumption::Known(1),
        protected_original_intact: Some(true),
        pending_effects: false,
        p0_active: false,
        now: Some(s(1, 10)),
        window: fixture_window(1),
    });
    assert_eq!(
        decision,
        SpaceGapDecision::PredictedShortfall {
            projected_shortfall_bytes: 1,
        }
    );

    // F = 2, R = 5, Q = u64::MAX => no panic/underflow
    let huge_q = assess_space_gap(SpaceGapInput {
        free_bytes: Some(2),
        required_bytes: 5,
        unreflected_consumption: UnreflectedConsumption::Known(u64::MAX),
        protected_original_intact: Some(true),
        pending_effects: false,
        p0_active: false,
        now: Some(s(1, 10)),
        window: fixture_window(1),
    });
    assert_eq!(
        huge_q,
        SpaceGapDecision::CurrentShortfall {
            shortfall_bytes: 3,
            prediction_available: true,
            projected_shortfall_bytes: Some(u64::MAX),
        }
    );
}

// ---------------------------------------------------------------------------
// D03 / X18: Receipt invariance, dedup, body conflict quarantine, independence
// ---------------------------------------------------------------------------
#[test]
fn d03_x18_receipt_mutation_never_changes_identity_support_or_expiry() {
    let a = free_obs(1, 10, 1, 40, FREE_3G, Some(1), 1);
    let mut a_replay_44 = free_obs(1, 10, 1, 40, FREE_3G, Some(1), 2);
    a_replay_44.delivery.receipt = Receipt {
        received_at: s(1, 44),
        sequence: 99,
        collection_id: 777,
        delivery_id: 888,
    };
    let mut a_replay_48 = a_replay_44.clone();
    a_replay_48.delivery.receipt = Receipt {
        received_at: s(1, 48),
        sequence: 100,
        collection_id: 778,
        delivery_id: 889,
    };

    // A' shares root cause_id=10 from another source_id=2 (summary/forwarder).
    let mut a_prime = free_obs(2, 10, 2, 40, FREE_3G, Some(2), 3);
    a_prime.provenance.lineage = vec![CanonicalObservationKey {
        source_id: 1,
        cause_id: 10,
        observation_id: 1,
    }];

    let ing_single = ingest_observations(std::slice::from_ref(&a));
    let ing_replayed = ingest_observations(&[a, a_replay_44, a_replay_48, a_prime]);

    assert_eq!(ing_replayed.deduplicated_count, 2);
    assert!(ing_replayed.quarantined.is_empty());
    assert_eq!(ing_replayed.accepted.len(), 2);

    let prop = SupportProposition::CurrentShortfall {
        required_bytes: REQUIRED_5G,
    };
    let d_single = evaluate_drive(drive_input(
        Drive::Responsibility,
        FactTopic::FreeSpace,
        prop,
        Some(s(1, 44)),
        &ing_single,
    ));
    let d_replayed = evaluate_drive(drive_input(
        Drive::Responsibility,
        FactTopic::FreeSpace,
        prop,
        Some(s(1, 44)),
        &ing_replayed,
    ));

    // Support stays 1 (Clue), never promoted to Active!
    assert_eq!(d_single.stage, DriveStage::Clue);
    assert_eq!(d_replayed.stage, DriveStage::Clue);
    assert_eq!(d_replayed.independent_support, 1);

    // At t=48, original valid_until=48 expired despite receipt at 44/48.
    let d_48 = evaluate_drive(drive_input(
        Drive::Responsibility,
        FactTopic::FreeSpace,
        prop,
        Some(s(1, 48)),
        &ing_replayed,
    ));
    assert_eq!(d_48.stage, DriveStage::None);
    assert_eq!(d_48.reason, StageReason::NoSupport);

    // Signal identity from receipt-mutated single replays is bit-for-bit identical.
    let ing_r2 = ingest_observations(&[free_obs(1, 10, 1, 40, FREE_3G, Some(1), 500)]);
    let s1 = evaluate_drive(drive_input(
        Drive::Responsibility,
        FactTopic::FreeSpace,
        prop,
        Some(s(1, 44)),
        &ing_single,
    ))
    .signal
    .unwrap();
    let s2 = evaluate_drive(drive_input(
        Drive::Responsibility,
        FactTopic::FreeSpace,
        prop,
        Some(s(1, 44)),
        &ing_r2,
    ))
    .signal
    .unwrap();
    assert_eq!(s1, s2);
}

#[test]
fn d03_x18_same_key_canonical_conflict_quarantines_both_records() {
    let base = free_obs(1, 10, 1, 40, FREE_3G, Some(1), 1);
    let mutations: Vec<ObservationRecord> = vec![
        // Value changed
        {
            let mut m = base.clone();
            m.delivery.body.fact = Fact::FreeBytes(FREE_6G);
            m
        },
        // Target generation changed
        {
            let mut m = base.clone();
            m.delivery.body.target.generation = 2;
            m
        },
        // Unit changed
        {
            let mut m = base.clone();
            m.provenance.unit = ValueUnit::Count;
            m
        },
        // Clock ID changed
        {
            let mut m = base.clone();
            m.provenance.clock_id = 9;
            m
        },
        // observed_at changed
        {
            let mut m = base.clone();
            m.delivery.body.observed_at = s(1, 44);
            m
        },
        // valid_until changed
        {
            let mut m = base.clone();
            m.delivery.body.valid_until = s(1, 52);
            m
        },
    ];

    for variant in mutations {
        let ing = ingest_observations(&[base.clone(), variant]);
        let key = CanonicalObservationKey::from(base.delivery.body.key);
        assert!(
            ing.accepted.is_empty(),
            "conflicting key must not remain accepted"
        );
        assert_eq!(
            ing.quarantined.get(&key).unwrap().reason,
            QuarantineReason::BodyConflict
        );

        let dec = evaluate_drive(drive_input(
            Drive::Prevention,
            FactTopic::FreeSpace,
            SupportProposition::CurrentShortfall {
                required_bytes: REQUIRED_5G,
            },
            Some(s(1, 42)),
            &ing,
        ));
        assert_eq!(dec.stage, DriveStage::None);
        assert_eq!(dec.reason, StageReason::Conflict);
    }
}

#[test]
fn d03_x18_same_source_new_cause_id_updates_value_without_adding_independent_support() {
    let first = free_obs(1, 10, 1, 40, FREE_3G, Some(1), 1);
    let second_new_cause = free_obs(1, 11, 1, 44, FREE_3G, Some(1), 2);
    let ing = ingest_observations(&[first, second_new_cause]);

    // Distinct keys (cause_id 10 vs 11), so NOT quarantined.
    assert!(ing.quarantined.is_empty());
    assert_eq!(ing.accepted.len(), 2);

    let obs: Vec<CanonicalObservation> = ing.accepted.values().cloned().collect();
    assert_eq!(count_independent_support(&obs), 1);

    // At t=50, first expired (48) and second (valid until 52) stays fresh with 1 support.
    let res = resolve_latest_fact(
        &ing,
        TARGET_VOL,
        FactTopic::FreeSpace,
        Some(s(1, 50)),
        None,
        Some(1),
    );
    match res {
        FactResolution::Agreed {
            fact,
            independent_support,
            supporting,
        } => {
            assert_eq!(fact, Fact::FreeBytes(FREE_3G));
            assert_eq!(independent_support, 1);
            assert_eq!(supporting.len(), 1);
            assert_eq!(supporting[0].valid_until, s(1, 52));
        }
        other => panic!("expected Agreed, got {other:?}"),
    }

    // Shared fault_domain or unknown fault_domain never sum to 2 independent votes.
    let fd_a = free_obs(1, 1, 1, 40, FREE_3G, Some(77), 1);
    let fd_b = free_obs(2, 2, 2, 40, FREE_3G, Some(77), 2);
    let ing_fd = ingest_observations(&[fd_a, fd_b]);
    let obs_fd: Vec<CanonicalObservation> = ing_fd.accepted.values().cloned().collect();
    assert_eq!(count_independent_support(&obs_fd), 1);

    let unk_a = free_obs(1, 1, 1, 40, FREE_3G, None, 1);
    let unk_b = free_obs(2, 2, 2, 40, FREE_3G, Some(2), 2);
    let ing_unk = ingest_observations(&[unk_a, unk_b]);
    let obs_unk: Vec<CanonicalObservation> = ing_unk.accepted.values().cloned().collect();
    assert_eq!(count_independent_support(&obs_unk), 1);

    // Two known distinct domains + one unknown domain => still counts the 2 known independent sources.
    let known_a = free_obs(1, 1, 1, 40, FREE_3G, Some(1), 1);
    let known_b = free_obs(2, 2, 2, 40, FREE_3G, Some(2), 2);
    let unknown_c = free_obs(3, 3, 3, 40, FREE_3G, None, 3);
    let ing_mix = ingest_observations(&[known_a, known_b, unknown_c]);
    let obs_mix: Vec<CanonicalObservation> = ing_mix.accepted.values().cloned().collect();
    assert_eq!(count_independent_support(&obs_mix), 2);
}

#[test]
fn signal_registry_quarantines_same_id_with_different_content() {
    let id = SignalIdentity {
        outcome_key: OUTCOME_K,
        drive: Drive::Prevention,
        evidence_kind: EvidenceKind::Fact,
        stage: DriveStage::Clue,
        reason: StageReason::SingleClue,
        purpose_version: 1,
        policy_version: 1,
        rule_version: 1,
        observation_keys: vec![CanonicalObservationKey {
            source_id: 1,
            cause_id: 10,
            observation_id: 1,
        }],
    };
    let s1 = Signal {
        id: id.clone(),
        content: SignalContent {
            target: TARGET_VOL,
            valid_until: Some(s(1, 48)),
            independent_support: 1,
            fact_snapshot: Some(Fact::FreeBytes(FREE_3G)),
        },
    };
    let s2_same = s1.clone();
    let s3_conflict = Signal {
        id: id.clone(),
        content: SignalContent {
            fact_snapshot: Some(Fact::FreeBytes(FREE_6G)),
            ..s1.content.clone()
        },
    };

    let dedup = register_signals(&[s1.clone(), s2_same]);
    assert_eq!(dedup.accepted.len(), 1);
    assert_eq!(dedup.deduplicated_count, 1);
    assert!(dedup.quarantined.is_empty());

    let coll = register_signals(&[s1, s3_conflict]);
    assert!(coll.accepted.is_empty());
    assert_eq!(
        coll.quarantined.get(&id).unwrap().reason,
        SignalQuarantineReason::ContentCollision
    );
}

// ---------------------------------------------------------------------------
// D04: Continuity overlap keeps Active with 1 support; gap drops without resolution
// ---------------------------------------------------------------------------
#[test]
fn d04_continuity_overlap_and_expiry_gap() {
    let a = make_record(
        ObservationKey {
            source_id: 1,
            cause_id: 10,
            observation_id: 1,
        },
        TARGET_VOL,
        s(1, 40),
        s(1, 48),
        Fact::ScheduledConsumption {
            at: s(1, 55),
            bytes: CONSUMPTION_2G,
        },
        default_provenance(ValueUnit::Bytes, Some(1), false),
        receipt(1, 1, 1, 1),
    );
    let b = make_record(
        ObservationKey {
            source_id: 2,
            cause_id: 20,
            observation_id: 2,
        },
        TARGET_VOL,
        s(1, 42),
        s(1, 50),
        Fact::ScheduledConsumption {
            at: s(1, 55),
            bytes: CONSUMPTION_2G,
        },
        default_provenance(ValueUnit::Bytes, Some(2), false),
        receipt(1, 2, 2, 2),
    );
    let ing = ingest_observations(&[a, b]);
    let prop = SupportProposition::PredictedShortfall {
        free_bytes: FREE_6G,
        required_bytes: REQUIRED_5G,
    };

    let d42 = evaluate_drive(drive_input(
        Drive::Prevention,
        FactTopic::ScheduledConsumption,
        prop,
        Some(s(1, 42)),
        &ing,
    ));
    assert_eq!(d42.stage, DriveStage::Active);
    assert_eq!(d42.reason, StageReason::IndependentDual);
    assert_eq!(d42.independent_support, 2);
    assert_eq!(
        d42.valid_interval,
        Some(ValidityInterval {
            boot_id: 1,
            start_ms: 40_000,
            end_ms: 50_000,
        })
    );
    assert_eq!(
        d42.signal.as_ref().unwrap().content.valid_until,
        Some(s(1, 48))
    );

    let prev_binding = DriveContinuityKey {
        outcome_key: OUTCOME_K,
        drive: Drive::Prevention,
        target: TARGET_VOL,
        proposition: prop,
    };

    // At t=48, only B remains, overlapping [40, 50) => Active (ContinuousSingle).
    let mut in48 = drive_input(
        Drive::Prevention,
        FactTopic::ScheduledConsumption,
        prop,
        Some(s(1, 48)),
        &ing,
    );
    in48.previous = PreviousDriveState {
        binding: Some(prev_binding),
        stage: d42.stage,
        valid_interval: d42.valid_interval,
    };
    let d48 = evaluate_drive(in48);
    assert_eq!(d48.stage, DriveStage::Active);
    assert_eq!(d48.reason, StageReason::ContinuousSingle);
    assert_eq!(d48.independent_support, 1);
    assert!(d48.requires_recheck_before_start);

    // At t=50, B expired => None (NoSupport), NOT Resolved!
    let mut in50 = drive_input(
        Drive::Prevention,
        FactTopic::ScheduledConsumption,
        prop,
        Some(s(1, 50)),
        &ing,
    );
    in50.previous = PreviousDriveState {
        binding: Some(prev_binding),
        stage: d48.stage,
        valid_interval: d48.valid_interval,
    };
    let d50 = evaluate_drive(in50);
    assert_eq!(d50.stage, DriveStage::None);
    assert_eq!(d50.reason, StageReason::NoSupport);
    assert_eq!(d50.output, DriveOutputKind::UnconfirmedHold);

    // Non-overlapping half-open intervals [40, 48) and [48, 56) do NOT overlap => Clue!
    let c = make_record(
        ObservationKey {
            source_id: 3,
            cause_id: 30,
            observation_id: 3,
        },
        TARGET_VOL,
        s(1, 48),
        s(1, 56),
        Fact::ScheduledConsumption {
            at: s(1, 55),
            bytes: CONSUMPTION_2G,
        },
        default_provenance(ValueUnit::Bytes, Some(3), false),
        receipt(1, 3, 3, 3),
    );
    let ing_gap = ingest_observations(&[c]);
    let mut in_gap = drive_input(
        Drive::Responsibility,
        FactTopic::ScheduledConsumption,
        prop,
        Some(s(1, 48)),
        &ing_gap,
    );
    in_gap.previous = PreviousDriveState {
        binding: Some(DriveContinuityKey {
            outcome_key: OUTCOME_K,
            drive: Drive::Responsibility,
            target: TARGET_VOL,
            proposition: prop,
        }),
        stage: DriveStage::Active,
        valid_interval: Some(ValidityInterval {
            boot_id: 1,
            start_ms: 40_000,
            end_ms: 48_000,
        }),
    };
    let d_gap = evaluate_drive(in_gap);
    assert_eq!(d_gap.stage, DriveStage::Clue);
    assert_eq!(d_gap.reason, StageReason::SingleClue);
    assert!(
        !ValidityInterval {
            boot_id: 1,
            start_ms: 40_000,
            end_ms: 48_000,
        }
        .overlaps(ValidityInterval {
            boot_id: 1,
            start_ms: 48_000,
            end_ms: 56_000,
        })
    );
}

// ---------------------------------------------------------------------------
// D05: Same-timestamp conflict in both arrival orders + watermark non-rollback
// ---------------------------------------------------------------------------
#[test]
fn d05_conflict_holds_in_both_orders_and_late_sample_never_rolls_back() {
    let a50 = free_obs(1, 1, 1, 50, FREE_3G, Some(1), 1);
    let b50 = free_obs(2, 2, 2, 50, FREE_6G, Some(2), 2);
    let prop = SupportProposition::CurrentShortfall {
        required_bytes: REQUIRED_5G,
    };

    for order in [[a50.clone(), b50.clone()], [b50.clone(), a50.clone()]] {
        let ing = ingest_observations(&order);
        let res = resolve_latest_fact(
            &ing,
            TARGET_VOL,
            FactTopic::FreeSpace,
            Some(s(1, 50)),
            None,
            Some(1),
        );
        match res {
            FactResolution::Conflict { retained } => assert_eq!(retained.len(), 2),
            other => panic!("expected Conflict, got {other:?}"),
        }
        let dec = evaluate_drive(drive_input(
            Drive::Prevention,
            FactTopic::FreeSpace,
            prop,
            Some(s(1, 50)),
            &ing,
        ));
        assert_eq!(dec.stage, DriveStage::None);
        assert_eq!(dec.reason, StageReason::Conflict);
    }

    // t=51 joint re-measurement 6 resolves conflict; t=52 late sample (observed_at=49, value=3) does NOT roll back.
    let joint_a = free_obs(1, 11, 11, 51, FREE_6G, Some(1), 3);
    let joint_b = free_obs(2, 21, 21, 51, FREE_6G, Some(2), 4);
    let late_a49 = free_obs(1, 9, 9, 49, FREE_3G, Some(1), 5);
    let ing_resolved = ingest_observations(&[a50, b50, joint_a, joint_b, late_a49]);

    let res_52 = resolve_latest_fact(
        &ing_resolved,
        TARGET_VOL,
        FactTopic::FreeSpace,
        Some(s(1, 52)),
        Some(s(1, 51)),
        Some(1),
    );
    match res_52 {
        FactResolution::Agreed {
            fact,
            independent_support,
            ..
        } => {
            assert_eq!(fact, Fact::FreeBytes(FREE_6G));
            assert_eq!(independent_support, 2);
        }
        other => panic!("expected Agreed(6 GiB), got {other:?}"),
    }

    let mut in52 = drive_input(
        Drive::Prevention,
        FactTopic::FreeSpace,
        prop,
        Some(s(1, 52)),
        &ing_resolved,
    );
    in52.last_processed_at = Some(s(1, 51));
    let dec_52 = evaluate_drive(in52);
    assert_eq!(dec_52.stage, DriveStage::None);
    assert_eq!(dec_52.reason, StageReason::NoSupport);
}

// ---------------------------------------------------------------------------
// D06 / D07 / D08 / D15: Gates, clock regression, boot mismatch, control stop, withdrawal
// ---------------------------------------------------------------------------
#[test]
fn d06_d07_d08_gates_clock_regression_and_control_stop() {
    let rec = free_obs(1, 1, 1, 50, FREE_3G, Some(1), 1);
    let ing = ingest_observations(&[rec]);
    let prop = SupportProposition::CurrentShortfall {
        required_bytes: REQUIRED_5G,
    };

    // D06: Curiosity when choices do not diverge => Resolved/Idle, never observe.
    let mut cur_same = drive_input(
        Drive::Curiosity,
        FactTopic::FreeSpace,
        prop,
        Some(s(1, 50)),
        &ing,
    );
    cur_same.gate = DriveGate::DivergingChoices {
        choices_diverge: false,
        observation_permitted: true,
    };
    let d_same = evaluate_drive(cur_same);
    assert_eq!(d_same.stage, DriveStage::None);
    assert_eq!(d_same.reason, StageReason::Resolved);
    assert!(!d_same.may_observe);

    // D06: Curiosity when observation forbidden => GateNotMet/Idle, never observe.
    let mut cur_denied = drive_input(
        Drive::Curiosity,
        FactTopic::FreeSpace,
        prop,
        Some(s(1, 50)),
        &ing,
    );
    cur_denied.gate = DriveGate::DivergingChoices {
        choices_diverge: true,
        observation_permitted: false,
    };
    let d_denied = evaluate_drive(cur_denied);
    assert_eq!(d_denied.stage, DriveStage::None);
    assert_eq!(d_denied.reason, StageReason::GateNotMet);
    assert!(!d_denied.may_observe);

    // D06: Curiosity when choices diverge AND permitted => Clue/may_observe.
    let mut cur_ok = drive_input(
        Drive::Curiosity,
        FactTopic::FreeSpace,
        prop,
        Some(s(1, 50)),
        &ing,
    );
    cur_ok.gate = DriveGate::DivergingChoices {
        choices_diverge: true,
        observation_permitted: true,
    };
    let d_ok = evaluate_drive(cur_ok);
    assert_eq!(d_ok.stage, DriveStage::Clue);
    assert!(d_ok.may_observe);

    // D06: Curiosity with expired-only evidence (obs_sec=40, valid_until=48, now=50)
    // still permits limited observation while staying at DriveStage::None.
    let ing_exp = ingest_observations(&[free_obs(1, 1, 1, 40, FREE_3G, Some(1), 1)]);
    let mut cur_exp = drive_input(
        Drive::Curiosity,
        FactTopic::FreeSpace,
        prop,
        Some(s(1, 50)),
        &ing_exp,
    );
    cur_exp.gate = DriveGate::DivergingChoices {
        choices_diverge: true,
        observation_permitted: true,
    };
    let d_exp = evaluate_drive(cur_exp);
    assert_eq!(d_exp.stage, DriveStage::None);
    assert_eq!(d_exp.reason, StageReason::NoSupport);
    assert_eq!(d_exp.output, DriveOutputKind::ObserveQuestion);
    assert!(d_exp.may_observe);
    assert_eq!(
        combine_drive_decisions(&[d_exp]).recommended_kind,
        ProposalKind::Observe
    );

    // D06: Curiosity with conflicting fresh facts (3G vs 6G) also permits observe
    // (while preventing EnsureSpace).
    let ing_conf = ingest_observations(&[
        free_obs(1, 1, 1, 50, FREE_3G, Some(1), 1),
        free_obs(2, 2, 2, 50, FREE_6G, Some(2), 2),
    ]);
    let mut cur_conf = drive_input(
        Drive::Curiosity,
        FactTopic::FreeSpace,
        prop,
        Some(s(1, 50)),
        &ing_conf,
    );
    cur_conf.gate = DriveGate::DivergingChoices {
        choices_diverge: true,
        observation_permitted: true,
    };
    let d_conf = evaluate_drive(cur_conf);
    assert_eq!(d_conf.stage, DriveStage::None);
    assert_eq!(d_conf.reason, StageReason::Conflict);
    assert_eq!(d_conf.output, DriveOutputKind::ObserveQuestion);
    assert!(d_conf.may_observe);
    let combined_conf = combine_drive_decisions(&[d_conf]);
    assert_eq!(combined_conf.recommended_kind, ProposalKind::Observe);
    assert!(combined_conf.has_blocker_or_conflict);

    // D06/X23: Post-deadline instant (now=60) closes window and blocks observe.
    let mut cur_dl = drive_input(
        Drive::Curiosity,
        FactTopic::FreeSpace,
        prop,
        Some(s(1, 60)),
        &ing_exp,
    );
    cur_dl.gate = DriveGate::DivergingChoices {
        choices_diverge: true,
        observation_permitted: true,
    };
    let d_dl = evaluate_drive(cur_dl);
    assert_eq!(d_dl.stage, DriveStage::None);
    assert_eq!(d_dl.reason, StageReason::DeadlineReached);
    assert_eq!(d_dl.output, DriveOutputKind::UnconfirmedHold);
    assert!(!d_dl.may_observe);
    assert_eq!(
        combine_drive_decisions(&[d_dl]).recommended_kind,
        ProposalKind::Sleep
    );

    // D07: Missing clock or clock regression invalidates freshness.
    let d_none_clock = evaluate_drive(drive_input(
        Drive::Prevention,
        FactTopic::FreeSpace,
        prop,
        None,
        &ing,
    ));
    assert_eq!(d_none_clock.stage, DriveStage::None);
    assert_eq!(d_none_clock.reason, StageReason::ClockInvalid);

    let mut regressed = drive_input(
        Drive::Prevention,
        FactTopic::FreeSpace,
        prop,
        Some(s(1, 49)),
        &ing,
    );
    regressed.last_clock = Some(s(1, 51));
    let d_reg = evaluate_drive(regressed);
    assert_eq!(d_reg.stage, DriveStage::None);
    assert_eq!(d_reg.reason, StageReason::ClockInvalid);

    // D07/X21: Boot mismatch rejects previous boot samples and continuity.
    let mut rebooted = drive_input(
        Drive::Prevention,
        FactTopic::FreeSpace,
        prop,
        Some(s(2, 50)),
        &ing,
    );
    rebooted.window = fixture_window(2);
    rebooted.previous = PreviousDriveState {
        binding: Some(DriveContinuityKey {
            outcome_key: OUTCOME_K,
            drive: Drive::Prevention,
            target: TARGET_VOL,
            proposition: prop,
        }),
        stage: DriveStage::Active,
        valid_interval: Some(ValidityInterval {
            boot_id: 1,
            start_ms: 40_000,
            end_ms: 58_000,
        }),
    };
    let d_reboot = evaluate_drive(rebooted);
    assert_eq!(d_reboot.stage, DriveStage::None);
    assert_eq!(d_reboot.reason, StageReason::NoSupport);

    // D08: ControlState::Stopped and Unknown block drive evaluation.
    for state in [ControlState::Stopped, ControlState::Unknown] {
        let mut inp = drive_input(
            Drive::Prevention,
            FactTopic::FreeSpace,
            prop,
            Some(s(1, 50)),
            &ing,
        );
        inp.control_state = state;
        let dec = evaluate_drive(inp);
        assert_eq!(dec.stage, DriveStage::None);
        assert_eq!(dec.reason, StageReason::StoppedByControl);
    }
}

#[test]
fn d15_improvement_assistance_gates_selective_withdrawal_and_consistency() {
    let r1 = free_obs(1, 10, 1, 10, FREE_3G, Some(1), 1);
    let r2 = free_obs(2, 12, 2, 12, FREE_3G, Some(2), 2);
    let ing = ingest_observations(&[r1, r2]);
    let prop = SupportProposition::AnyFreshMatchingTopic;

    // Missing comparable_rounds or human_delegated blocks promotion.
    for (comp, del) in [(false, true), (true, false), (false, false)] {
        let mut inp = drive_input(
            Drive::Improvement,
            FactTopic::FreeSpace,
            prop,
            Some(s(1, 12)),
            &ing,
        );
        inp.gate = DriveGate::ComparableDelegated {
            comparable_rounds: comp,
            human_delegated: del,
        };
        let dec = evaluate_drive(inp);
        assert_eq!(dec.stage, DriveStage::None);
        assert_eq!(dec.reason, StageReason::GateNotMet);
    }

    // Both active at t=12, neither emits EnsureSpace.
    let mut imp_in = drive_input(
        Drive::Improvement,
        FactTopic::FreeSpace,
        prop,
        Some(s(1, 12)),
        &ing,
    );
    imp_in.gate = DriveGate::ComparableDelegated {
        comparable_rounds: true,
        human_delegated: true,
    };
    let imp = evaluate_drive(imp_in);
    assert_eq!(imp.stage, DriveStage::Active);
    assert_eq!(imp.output, DriveOutputKind::CompareExistingMeans);

    let mut ast_in = drive_input(
        Drive::Assistance,
        FactTopic::FreeSpace,
        prop,
        Some(s(1, 13)),
        &ing,
    );
    ast_in.gate = DriveGate::ComparableDelegated {
        comparable_rounds: true,
        human_delegated: true,
    };
    ast_in.withdrawal = Some(WithdrawalReason::Resolved);
    let ast = evaluate_drive(ast_in);
    assert_eq!(ast.stage, DriveStage::None);
    assert_eq!(ast.reason, StageReason::Resolved);
    assert_eq!(ast.output, DriveOutputKind::Withdraw);

    // Consistency checks hypotheses only and never triggers EnsureSpace.
    let cons = evaluate_drive(drive_input(
        Drive::Consistency,
        FactTopic::FreeSpace,
        prop,
        Some(s(1, 12)),
        &ing,
    ));
    assert_eq!(cons.stage, DriveStage::Active);
    assert_eq!(cons.output, DriveOutputKind::ReviewHypothesis);

    let combined = combine_drive_decisions(&[imp, ast, cons]);
    assert_eq!(combined.recommended_kind, ProposalKind::Sleep);
    assert!(combined.ensure_space_drives.is_empty());
    assert!(combined.compare_existing_means);
    assert!(combined.review_hypothesis);
}

// ---------------------------------------------------------------------------
// D09: Effect window boundary check
// ---------------------------------------------------------------------------
#[test]
fn d09_effect_window_boundaries() {
    let start = s(1, 0);
    let deadline = s(1, 60);
    assert_eq!(
        check_effect_window(start, Some(Instant { boot_id: 1, ms: 0 }), deadline),
        EffectWindowStatus::WithinWindow
    );
    assert!(
        check_effect_window(
            start,
            Some(Instant {
                boot_id: 1,
                ms: 59_999
            }),
            deadline
        )
        .is_within()
    );
    assert_eq!(
        check_effect_window(
            Instant { boot_id: 1, ms: 10 },
            Some(Instant { boot_id: 1, ms: 9 }),
            deadline
        ),
        EffectWindowStatus::BeforeStart
    );
    assert_eq!(
        check_effect_window(start, Some(s(1, 60)), deadline),
        EffectWindowStatus::DeadlineReached
    );
    assert_eq!(
        check_effect_window(start, None, deadline),
        EffectWindowStatus::ClockUnknown
    );
    assert_eq!(
        check_effect_window(start, Some(s(2, 10)), deadline),
        EffectWindowStatus::BootMismatch
    );
    assert_eq!(
        check_effect_window(s(1, 60), Some(s(1, 60)), s(1, 60)),
        EffectWindowStatus::InvalidWindow
    );
}

// ---------------------------------------------------------------------------
// D13: Priority tie-breakers & one-shot deferral alert
// ---------------------------------------------------------------------------
#[test]
fn d13_priority_tie_breakers_and_single_deferral_alert() {
    let base = CandidateRank {
        priority: Priority::P2Commitment,
        deadline_ms: 60_000,
        benefit_certainty: BenefitCertainty::DirectFact,
        risk_level: RiskLevel::Low,
        estimated_cost_units: 10,
        wait_ms: 5_000,
        candidate_id: 2,
    };

    // P1 beats P3 even with later deadline / shorter wait.
    let p1 = CandidateRank {
        priority: Priority::P1Urgent,
        deadline_ms: 90_000,
        wait_ms: 0,
        ..base
    };
    let p3 = CandidateRank {
        priority: Priority::P3Improvement,
        deadline_ms: 10_000,
        wait_ms: 50_000,
        ..base
    };
    assert_eq!(select_next_candidate(&[p3, p1]), Some(1));

    // Tie-break dimensions in exact documented order.
    let id_win = CandidateRank {
        candidate_id: 1,
        ..base
    };
    let wait_win = CandidateRank {
        wait_ms: 6_000,
        candidate_id: 99,
        ..base
    };
    let cost_win = CandidateRank {
        estimated_cost_units: 9,
        wait_ms: 0,
        ..wait_win
    };
    let risk_win = CandidateRank {
        risk_level: RiskLevel::Low,
        estimated_cost_units: 100,
        ..base
    };
    let risk_lose = CandidateRank {
        risk_level: RiskLevel::Medium,
        ..risk_win
    };
    let cert_win = CandidateRank {
        benefit_certainty: BenefitCertainty::DirectFact,
        risk_level: RiskLevel::Critical,
        ..base
    };
    let cert_lose = CandidateRank {
        benefit_certainty: BenefitCertainty::VerifiedDual,
        ..cert_win
    };
    let dl_win = CandidateRank {
        deadline_ms: 59_000,
        benefit_certainty: BenefitCertainty::Unknown,
        ..base
    };

    assert!(id_win < base);
    assert!(wait_win < id_win);
    assert!(cost_win < wait_win);
    assert!(risk_win < risk_lose);
    assert!(cert_win < cert_lose);
    assert!(dl_win < cert_win);

    // Deferral alert fires once on 2nd consecutive deferral, resets on selection.
    let mut tracker = DeferralTracker::new(3);
    assert_eq!(tracker.record_deferral(2, 60_000), None);
    let alert = tracker
        .record_deferral(2, 60_000)
        .expect("alert on 2nd deferral");
    assert_eq!(alert.consecutive_deferrals, 2);
    assert_eq!(tracker.record_deferral(2, 60_000), None);
    tracker.record_selected();
    assert_eq!(tracker.consecutive_deferrals, 0);
    assert_eq!(tracker.record_deferral(2, 60_000), None);
    assert!(tracker.record_deferral(2, 60_000).is_some());
}

// ---------------------------------------------------------------------------
// D14: Proposal allowlist & ambiguous observation_id rejection
// ---------------------------------------------------------------------------
#[test]
fn d14_proposal_allowlist_rejects_extra_fields_unknown_quarantined_and_ambiguous_ids() {
    let obs1 = Observation {
        key: ObservationKey {
            source_id: 1,
            cause_id: 10,
            observation_id: 42,
        },
        target: TARGET_VOL,
        observed_at: s(1, 50),
        valid_until: s(1, 58),
        fact: Fact::FreeBytes(FREE_3G),
    };
    let obs1_ambiguous = Observation {
        key: ObservationKey {
            source_id: 2,
            cause_id: 20,
            observation_id: 42, // same bare u64 observation_id!
        },
        ..obs1
    };
    let input_ok = InferenceInput {
        scope: Scope {
            purpose_id: 10,
            evaluation_id: 1,
            target: TARGET_VOL,
            basis_version: 1,
            lineage: vec![obs1.key],
            control_sequence: 1,
        },
        candidate_id: 7,
        observations: vec![obs1],
    };
    let allowed = [
        ProposalKind::EnsureSpace,
        ProposalKind::Observe,
        ProposalKind::Sleep,
    ];

    let valid_env = ProposalEnvelope {
        proposal: Proposal {
            kind: ProposalKind::EnsureSpace,
            candidate_id: 7,
            observation_ids: vec![42],
        },
        extra_field_keys: Vec::new(),
    };
    let validated = validate_proposal(
        &valid_env,
        &input_ok,
        &allowed,
        &BTreeSet::new(),
        Some(s(1, 50)),
    )
    .unwrap();
    assert_eq!(
        validated.resolved_keys,
        vec![CanonicalObservationKey::from(obs1.key)]
    );

    // Extra field (e.g., approval) => INVALID.
    let extra = ProposalEnvelope {
        extra_field_keys: vec!["approved".to_string()],
        ..valid_env.clone()
    };
    assert_eq!(
        validate_proposal(
            &extra,
            &input_ok,
            &allowed,
            &BTreeSet::new(),
            Some(s(1, 50)),
        )
        .unwrap_err()
        .reason,
        ProposalRejectionReason::ExtraFieldsDisallowed
    );

    // Unknown ID (model fabricating its own output as evidence) => INVALID.
    let fabricated = ProposalEnvelope {
        proposal: Proposal {
            observation_ids: vec![999],
            ..valid_env.proposal.clone()
        },
        extra_field_keys: Vec::new(),
    };
    assert_eq!(
        validate_proposal(
            &fabricated,
            &input_ok,
            &allowed,
            &BTreeSet::new(),
            Some(s(1, 50)),
        )
        .unwrap_err()
        .reason,
        ProposalRejectionReason::UnknownObservationId
    );

    // Ambiguous bare u64 observation_id across distinct (source_id, cause_id) => INVALID.
    let input_amb = InferenceInput {
        observations: vec![obs1, obs1_ambiguous],
        scope: Scope {
            lineage: vec![obs1.key, obs1_ambiguous.key],
            ..input_ok.scope.clone()
        },
        ..input_ok.clone()
    };
    let err = validate_proposal(
        &valid_env,
        &input_amb,
        &allowed,
        &BTreeSet::new(),
        Some(s(1, 50)),
    )
    .unwrap_err();
    assert_eq!(err.error, Error::Invalid);
    assert_eq!(err.reason, ProposalRejectionReason::AmbiguousObservationId);

    // Quarantined evidence => INVALID.
    let mut quarantined = BTreeSet::new();
    quarantined.insert(CanonicalObservationKey::from(obs1.key));
    let q_err = validate_proposal(
        &valid_env,
        &input_ok,
        &allowed,
        &quarantined,
        Some(s(1, 50)),
    )
    .unwrap_err();
    assert_eq!(q_err.reason, ProposalRejectionReason::QuarantinedEvidence);

    // Out-of-scope evidence (not in scope.lineage) => INVALID.
    let out_of_scope_in = InferenceInput {
        scope: Scope {
            lineage: Vec::new(),
            ..input_ok.scope.clone()
        },
        ..input_ok
    };
    assert_eq!(
        validate_proposal(
            &valid_env,
            &out_of_scope_in,
            &allowed,
            &BTreeSet::new(),
            Some(s(1, 50)),
        )
        .unwrap_err()
        .reason,
        ProposalRejectionReason::OutOfScopeEvidence
    );
}

// ---------------------------------------------------------------------------
// D11 / D12 / D16 / X20 / X21: Budget pools, emergency reserve, continuation,
// late-bound K settlement, exploration cap, backoff, reboot non-reset
// ---------------------------------------------------------------------------
#[test]
fn d11_x20_every_single_budget_dimension_and_control_blocks_entry() {
    let config = fixture_config(1);
    let eval_id = EvaluationId {
        purpose_id: 10,
        evaluation_id: 1,
    };
    let req = EvalRequest {
        eval_id,
        outcome_key: Some(OUTCOME_K),
        priority: Priority::P1Urgent,
        request_budget: one_eval_budget(),
        is_exploration: false,
        permitted: true,
        control_state: ControlState::Running,
        now: Some(s(1, 50)),
    };

    // Stopped, Unknown, Denied, missing config, missing budget pool.
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                control_state: ControlState::Stopped,
                ..req.clone()
            },
            Some(&config),
            &EvalUsageSnapshot {
                purpose_budget: Some(budget_pool(12, 0, 0, Budget::default())),
                outcome_budget: Some(budget_pool(12, 0, 0, Budget::default())),
                outcome_evals_used: 0,
                emergency_evals_used: 0,
                explorations_used: 0,
                backoff_until: None,
                existing_eval_ids: BTreeMap::new(),
                counter_key: Some(OUTCOME_K.logical_counter_key()),
            },
        ),
        Err(Error::Stopped)
    );
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                control_state: ControlState::Unknown,
                ..req.clone()
            },
            Some(&config),
            &EvalUsageSnapshot {
                purpose_budget: Some(budget_pool(12, 0, 0, Budget::default())),
                outcome_budget: Some(budget_pool(12, 0, 0, Budget::default())),
                outcome_evals_used: 0,
                emergency_evals_used: 0,
                explorations_used: 0,
                backoff_until: None,
                existing_eval_ids: BTreeMap::new(),
                counter_key: Some(OUTCOME_K.logical_counter_key()),
            },
        ),
        Err(Error::Unknown)
    );
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                permitted: false,
                ..req.clone()
            },
            Some(&config),
            &EvalUsageSnapshot {
                purpose_budget: Some(budget_pool(12, 0, 0, Budget::default())),
                outcome_budget: Some(budget_pool(12, 0, 0, Budget::default())),
                outcome_evals_used: 0,
                emergency_evals_used: 0,
                explorations_used: 0,
                backoff_until: None,
                existing_eval_ids: BTreeMap::new(),
                counter_key: Some(OUTCOME_K.logical_counter_key()),
            },
        ),
        Err(Error::Denied)
    );

    // Exhaust each of the 8 Budget dimensions individually even while emergency slot remains.
    let single_dims = [
        Budget {
            evaluations: 1,
            ..all_budget(0)
        },
        Budget {
            observations: 1,
            ..all_budget(0)
        },
        Budget {
            time_ms: 1,
            ..all_budget(0)
        },
        Budget {
            read_bytes: 1,
            ..all_budget(0)
        },
        Budget {
            write_bytes: 1,
            ..all_budget(0)
        },
        Budget {
            tokens: 1,
            ..all_budget(0)
        },
        Budget {
            cost_units: 1,
            ..all_budget(0)
        },
        Budget {
            retries: 1,
            ..all_budget(0)
        },
    ];
    for dim in single_dims {
        let short_req = EvalRequest {
            request_budget: Budget {
                evaluations: 1,
                ..dim
            },
            ..req.clone()
        };
        let total = all_budget(10);
        let used = total.remaining(dim).unwrap();
        let tight_used = Budget {
            evaluations: 0,
            ..used
        };
        // Short by 1 on the target dimension (or evaluations when dim is evaluations).
        let exact_used = if dim.evaluations == 1 {
            all_budget(10)
        } else {
            tight_used
        };
        let snap = EvalUsageSnapshot {
            purpose_budget: Some(BudgetPool {
                total,
                used: exact_used,
                pending_reserved: Budget::default(),
                protected_emergency: Budget::default(),
            }),
            outcome_budget: Some(budget_pool(100, 0, 0, Budget::default())),
            outcome_evals_used: 11,
            emergency_evals_used: 0,
            explorations_used: 0,
            backoff_until: None,
            existing_eval_ids: BTreeMap::new(),
            counter_key: Some(OUTCOME_K.logical_counter_key()),
        };
        if dim.evaluations == 0 {
            // Make request exceed remaining (0) on that exact dimension.
            let mut over_req = short_req.clone();
            over_req.request_budget = dim.checked_add(dim).unwrap();
            over_req.request_budget.evaluations = 1;
            assert_eq!(
                admit_evaluation(&over_req, Some(&config), &snap),
                Err(Error::Budget)
            );
        } else {
            assert_eq!(
                admit_evaluation(&short_req, Some(&config), &snap),
                Err(Error::Budget)
            );
        }
    }
}

#[test]
fn d16_d01_x20_x21_emergency_reserve_continuation_and_late_bound_k_settlement() {
    let config = fixture_config(1);
    let protected = config.reserved_emergency_budget;
    let total_pool = BudgetPool {
        total: all_budget(10_000),
        used: Budget::default(),
        pending_reserved: Budget::default(),
        protected_emergency: protected,
    };

    // At 11/12 used, ordinary P3 is blocked while urgent P1 enters as 12/12 using reserve once.
    let snap_11 = EvalUsageSnapshot {
        purpose_budget: Some(total_pool),
        outcome_budget: Some(total_pool),
        outcome_evals_used: 11,
        emergency_evals_used: 0,
        explorations_used: 0,
        backoff_until: None,
        existing_eval_ids: BTreeMap::new(),
        counter_key: Some(OUTCOME_K.logical_counter_key()),
    };
    let p3_req = EvalRequest {
        eval_id: EvaluationId {
            purpose_id: 10,
            evaluation_id: 12,
        },
        outcome_key: Some(OUTCOME_K),
        priority: Priority::P3Improvement,
        request_budget: one_eval_budget(),
        is_exploration: false,
        permitted: true,
        control_state: ControlState::Running,
        now: Some(s(1, 49)),
    };
    assert_eq!(
        admit_evaluation(&p3_req, Some(&config), &snap_11),
        Err(Error::Budget)
    );

    let p1_id = EvaluationId {
        purpose_id: 10,
        evaluation_id: 50,
    };
    let p1_req = EvalRequest {
        eval_id: p1_id,
        priority: Priority::P1Urgent,
        now: Some(s(1, 50)),
        ..p3_req.clone()
    };
    let admitted = admit_evaluation(&p1_req, Some(&config), &snap_11).unwrap();
    assert_eq!(
        admitted,
        EvalAdmission::Admitted {
            eval_id: p1_id,
            outcome_key: OUTCOME_K,
            reserved: one_eval_budget(),
            uses_emergency_reserve: true,
            new_outcome_evals_used: 12,
            new_emergency_evals_used: 1,
            new_explorations_used: 0,
            settlement: SettlementPlan::LinkedToOutcome(OUTCOME_K),
        }
    );

    // At t=51 (12/12 used): continuing same (purpose_id, evaluation_id) adds 0 eval count.
    let mut existing = BTreeMap::new();
    existing.insert(
        p1_id,
        ExistingEvalRecord {
            outcome_key: Some(OUTCOME_K),
            priority: Priority::P1Urgent,
        },
    );
    let snap_12 = EvalUsageSnapshot {
        outcome_evals_used: 12,
        emergency_evals_used: 1,
        existing_eval_ids: existing,
        ..snap_11.clone()
    };
    let cont = admit_evaluation(
        &EvalRequest {
            request_budget: Budget::default(),
            now: Some(s(1, 51)),
            ..p1_req.clone()
        },
        Some(&config),
        &snap_12,
    )
    .unwrap();
    assert_eq!(
        cont,
        EvalAdmission::ContinueExisting {
            eval_id: p1_id,
            extra_reserved: Budget::default(),
            new_evaluation_count: 0,
            new_explorations_used: 0,
            uses_emergency_reserve: false,
        }
    );

    // Goal link preserves existing reservation with zero double-charge.
    let link = link_evaluation_to_goal(p1_id, 42);
    assert!(!link.new_reservation);
    assert_eq!(link.charge_delta, Budget::default());

    // At t=51: new evaluation_id (even P1!) is rejected with BUDGET (no 13th entry).
    let new_51 = EvalRequest {
        eval_id: EvaluationId {
            purpose_id: 10,
            evaluation_id: 51,
        },
        now: Some(s(1, 51)),
        ..p1_req
    };
    assert_eq!(
        admit_evaluation(&new_51, Some(&config), &snap_12),
        Err(Error::Budget)
    );

    // Late-bound K exhaustion (X20 D / X21): enters pending K under PurposeOrdinaryOnly,
    // then K rejection leaves K counters & emergency reserve completely untouched!
    let late_id = EvaluationId {
        purpose_id: 10,
        evaluation_id: 77,
    };
    let pending = admit_evaluation(
        &EvalRequest {
            eval_id: late_id,
            outcome_key: None,
            priority: Priority::P3Improvement,
            request_budget: one_eval_budget(),
            is_exploration: false,
            permitted: true,
            control_state: ControlState::Running,
            now: Some(s(2, 48)), // even after reboot!
        },
        Some(&config),
        &snap_11,
    )
    .unwrap();
    assert_eq!(
        pending,
        EvalAdmission::AdmittedPendingOutcome {
            eval_id: late_id,
            reserved: one_eval_budget(),
            new_explorations_used: 0,
            settlement: SettlementPlan::PurposeOrdinaryOnly,
        }
    );
    let rej = bind_outcome_after_entry(
        late_id,
        OUTCOME_K,
        Priority::P3Improvement,
        one_eval_budget(),
        Some(&config),
        &snap_11,
    )
    .unwrap_err();
    assert_eq!(rej.error, Error::Budget);
    assert_eq!(rej.settlement, SettlementPlan::PurposeOrdinaryOnly);
    assert_eq!(rej.outcome_evals_delta, 0);
    assert_eq!(rej.outcome_cost_delta, 0);
    assert!(!rej.emergency_reserve_touched);

    // Counter identity invariant under window rename & reboot.
    let renamed = OutcomeKey {
        window_id: 99,
        ..OUTCOME_K
    };
    assert_eq!(
        OUTCOME_K.logical_counter_key(),
        renamed.logical_counter_key()
    );
    let mut map: BTreeMap<LogicalCounterKey, u64> = BTreeMap::new();
    map.insert(OUTCOME_K.logical_counter_key(), 11);
    assert_eq!(map.get(&renamed.logical_counter_key()), Some(&11));

    // Settlement: unknown pending stays reserved, tokens must be 0 if model_called == false.
    let reserved = Budget {
        evaluations: 1,
        observations: 1,
        time_ms: 100,
        read_bytes: 100,
        write_bytes: 0,
        tokens: 10,
        cost_units: 5,
        retries: 0,
    };
    let actual = Budget {
        evaluations: 1,
        observations: 1,
        time_ms: 40,
        read_bytes: 20,
        write_bytes: 0,
        tokens: 0,
        cost_units: 2,
        retries: 0,
    };
    let unknown = Budget {
        read_bytes: 30,
        cost_units: 1,
        ..Budget::default()
    };
    let settled = settle_evaluation(
        late_id,
        SettlementPlan::PurposeOrdinaryOnly,
        reserved,
        actual,
        unknown,
        false,
    )
    .unwrap();
    assert_eq!(settled.retained_unknown, unknown);
    assert_eq!(settled.released.read_bytes, 50);
    assert_eq!(settled.released.cost_units, 2);
    assert_eq!(settled.released.tokens, 10);
    assert_eq!(
        settle_evaluation(
            late_id,
            SettlementPlan::PurposeOrdinaryOnly,
            reserved,
            Budget {
                tokens: 1,
                ..actual
            },
            Budget::default(),
            false,
        ),
        Err(Error::Invalid)
    );
}

#[test]
fn d12_x21_exploration_cap_backoff_and_next_review_schedule() {
    let config = fixture_config(0);
    assert_eq!(compute_backoff_ms(0, &config), 0);
    assert_eq!(compute_backoff_ms(1, &config), 2_000);
    assert_eq!(compute_backoff_ms(2, &config), 4_000);
    assert_eq!(compute_backoff_ms(3, &config), 4_000);
    assert_eq!(compute_backoff_ms(u64::MAX, &config), 4_000);

    let pool = budget_pool(10_000, 0, 0, Budget::default());
    let req_base = EvalRequest {
        eval_id: EvaluationId {
            purpose_id: 10,
            evaluation_id: 1,
        },
        outcome_key: Some(OUTCOME_K),
        priority: Priority::P4Exploration,
        request_budget: one_eval_budget(),
        is_exploration: true,
        permitted: true,
        control_state: ControlState::Running,
        now: Some(s(1, 10)),
    };

    // t=11 blocked by active backoff until 12s.
    let snap_backoff = EvalUsageSnapshot {
        purpose_budget: Some(pool),
        outcome_budget: Some(pool),
        outcome_evals_used: 1,
        emergency_evals_used: 0,
        explorations_used: 1,
        backoff_until: Some(s(1, 12)),
        existing_eval_ids: BTreeMap::new(),
        counter_key: Some(OUTCOME_K.logical_counter_key()),
    };
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                now: Some(s(1, 11)),
                ..req_base.clone()
            },
            Some(&config),
            &snap_backoff,
        ),
        Err(Error::Budget)
    );

    // t=12 allowed once backoff expires.
    let adm_12 = admit_evaluation(
        &EvalRequest {
            now: Some(s(1, 12)),
            ..req_base.clone()
        },
        Some(&config),
        &snap_backoff,
    )
    .unwrap();
    match adm_12 {
        EvalAdmission::Admitted {
            new_explorations_used,
            ..
        } => assert_eq!(new_explorations_used, 2),
        other => panic!("expected Admitted, got {other:?}"),
    }

    // t=16: 3rd exploration (2 -> 3) is allowed up to max_explorations.
    let snap_two = EvalUsageSnapshot {
        explorations_used: 2,
        outcome_evals_used: 2,
        backoff_until: Some(s(1, 16)),
        ..snap_backoff.clone()
    };
    let adm_16 = admit_evaluation(
        &EvalRequest {
            now: Some(s(1, 16)),
            ..req_base.clone()
        },
        Some(&config),
        &snap_two,
    )
    .unwrap();
    match adm_16 {
        EvalAdmission::Admitted {
            new_explorations_used,
            ..
        } => assert_eq!(new_explorations_used, 3),
        other => panic!("expected Admitted, got {other:?}"),
    }

    // t=20: 4th exploration rejected even when backoff expired and eval budget remains.
    let snap_cap = EvalUsageSnapshot {
        explorations_used: 3,
        outcome_evals_used: 3,
        backoff_until: Some(s(1, 20)),
        ..snap_backoff
    };
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                now: Some(s(1, 20)),
                ..req_base
            },
            Some(&config),
            &snap_cap,
        ),
        Err(Error::Budget)
    );

    // next_review_at chooses earliest strictly future instant on now.boot_id.
    let review = next_review_at(
        s(1, 10),
        ReviewScheduleInputs {
            evidence_expiry_ms: Some(18_000),
            backoff_end_ms: Some(12_000),
            emergency_window_start_ms: Some(50_000),
            deadline_ms: Some(60_000),
            queue_review_at_ms: Some(15_000),
        },
    );
    assert_eq!(review, Some(s(1, 12)));
    assert_eq!(
        next_review_at(
            s(1, 60),
            ReviewScheduleInputs {
                evidence_expiry_ms: Some(48_000),
                backoff_end_ms: Some(60_000),
                emergency_window_start_ms: Some(50_000),
                deadline_ms: Some(60_000),
                queue_review_at_ms: None,
            },
        ),
        None
    );
}

// ---------------------------------------------------------------------------
// Additional edge-case & boundary coverage
// ---------------------------------------------------------------------------
#[test]
fn extra_canonical_freshness_quarantine_and_update_edges() {
    let base = free_obs(1, 10, 1, 40, FREE_3G, Some(1), 1);

    // Every remaining provenance field change on the same ObservationKey quarantines both.
    let prov_variants = vec![
        {
            let mut v = base.clone();
            v.provenance.measurer_version = 2;
            v
        },
        {
            let mut v = base.clone();
            v.provenance.time_unit_ms = 1_000;
            v
        },
        {
            let mut v = base.clone();
            v.provenance.lineage = vec![CanonicalObservationKey {
                source_id: 9,
                cause_id: 9,
                observation_id: 9,
            }];
            v
        },
        {
            let mut v = base.clone();
            v.provenance.fault_domain = Some(2);
            v
        },
        {
            let mut v = base.clone();
            v.provenance.direct_measurement = false;
            v
        },
        {
            let mut v = base.clone();
            v.provenance.is_prediction = true;
            v
        },
    ];
    for variant in prov_variants {
        let ing = ingest_observations(&[base.clone(), variant]);
        let key = CanonicalObservationKey::from(base.delivery.body.key);
        assert!(ing.accepted.is_empty());
        assert!(ing.quarantined.contains_key(&key));
        assert_eq!(
            resolve_latest_fact(
                &ing,
                TARGET_VOL,
                FactTopic::FreeSpace,
                Some(s(1, 42)),
                None,
                Some(1),
            ),
            FactResolution::Conflict {
                retained: Vec::new(),
            }
        );
    }

    // Same key stays quarantined even if a third copy arrives matching the first.
    let mut conflicting = base.clone();
    conflicting.delivery.body.fact = Fact::FreeBytes(FREE_6G);
    let ing_3 = ingest_observations(&[base.clone(), conflicting, base.clone()]);
    assert!(ing_3.accepted.is_empty());
    assert_eq!(ing_3.quarantined.len(), 1);

    // Same source with newer observation_id and newer cause_id updates value from 3G to 6G without conflict.
    let updated = free_obs(1, 11, 2, 44, FREE_6G, Some(1), 2);
    let ing_upd = ingest_observations(&[base, updated]);
    assert!(ing_upd.quarantined.is_empty());
    match resolve_latest_fact(
        &ing_upd,
        TARGET_VOL,
        FactTopic::FreeSpace,
        Some(s(1, 45)),
        None,
        Some(1),
    ) {
        FactResolution::Agreed {
            fact,
            independent_support,
            ..
        } => {
            assert_eq!(fact, Fact::FreeBytes(FREE_6G));
            assert_eq!(independent_support, 1);
        }
        other => panic!("expected Agreed(6 GiB), got {other:?}"),
    }

    // Wrong unit, zero time_unit_ms, or mismatched ScheduledConsumption boot_id fail freshness.
    let bad_unit = make_record(
        ObservationKey {
            source_id: 1,
            cause_id: 1,
            observation_id: 1,
        },
        TARGET_VOL,
        s(1, 40),
        s(1, 48),
        Fact::FreeBytes(FREE_3G),
        default_provenance(ValueUnit::Count, Some(1), true),
        receipt(1, 1, 1, 1),
    );
    let ing_bad = ingest_observations(&[bad_unit]);
    let obs_bad = ing_bad.accepted.values().next().unwrap();
    assert!(!obs_bad.is_fresh(TARGET_VOL, Some(s(1, 42)), Some(1)));

    let mut bad_time_unit = default_provenance(ValueUnit::Bytes, Some(1), true);
    bad_time_unit.time_unit_ms = 0;
    let rec_mtu = make_record(
        ObservationKey {
            source_id: 1,
            cause_id: 2,
            observation_id: 2,
        },
        TARGET_VOL,
        s(1, 40),
        s(1, 48),
        Fact::FreeBytes(FREE_3G),
        bad_time_unit,
        receipt(1, 2, 2, 2),
    );
    let ing_mtu = ingest_observations(&[rec_mtu]);
    assert!(!ing_mtu.accepted.values().next().unwrap().is_fresh(
        TARGET_VOL,
        Some(s(1, 42)),
        Some(1)
    ));

    let bad_sched_boot = make_record(
        ObservationKey {
            source_id: 1,
            cause_id: 3,
            observation_id: 3,
        },
        TARGET_VOL,
        s(1, 40),
        s(1, 48),
        Fact::ScheduledConsumption {
            at: s(2, 55),
            bytes: CONSUMPTION_2G,
        },
        default_provenance(ValueUnit::Bytes, Some(1), false),
        receipt(1, 3, 3, 3),
    );
    let ing_sb = ingest_observations(&[bad_sched_boot]);
    assert!(!ing_sb.accepted.values().next().unwrap().is_fresh(
        TARGET_VOL,
        Some(s(1, 42)),
        Some(1)
    ));

    // Different-timestamp cross-source conflict without watermark still holds both!
    let a50 = free_obs(1, 1, 1, 50, FREE_3G, Some(1), 1);
    let b52 = free_obs(2, 2, 2, 52, FREE_6G, Some(2), 2);
    let ing_diff_ts = ingest_observations(&[a50, b52]);
    match resolve_latest_fact(
        &ing_diff_ts,
        TARGET_VOL,
        FactTopic::FreeSpace,
        Some(s(1, 53)),
        None,
        Some(1),
    ) {
        FactResolution::Conflict { retained } => assert_eq!(retained.len(), 2),
        other => panic!("expected Conflict, got {other:?}"),
    }

    // Wrong expected_clock_id excludes observation; None now returns Empty.
    assert_eq!(
        resolve_latest_fact(
            &ing_diff_ts,
            TARGET_VOL,
            FactTopic::FreeSpace,
            Some(s(1, 53)),
            None,
            Some(99),
        ),
        FactResolution::Empty
    );
    assert_eq!(
        resolve_latest_fact(
            &ing_diff_ts,
            TARGET_VOL,
            FactTopic::FreeSpace,
            None,
            None,
            Some(1),
        ),
        FactResolution::Empty
    );
}

#[test]
fn extra_eval_admission_missing_limits_zero_eval_split_reserve_and_backoff_edges() {
    let config_no_em = fixture_config(0);
    let eval_id = EvaluationId {
        purpose_id: 10,
        evaluation_id: 1,
    };
    let full_pool = budget_pool(10_000, 0, 0, Budget::default());
    let base_snap = EvalUsageSnapshot {
        purpose_budget: Some(full_pool),
        outcome_budget: Some(full_pool),
        outcome_evals_used: 0,
        emergency_evals_used: 0,
        explorations_used: 0,
        backoff_until: None,
        existing_eval_ids: BTreeMap::new(),
        counter_key: Some(OUTCOME_K.logical_counter_key()),
    };
    let base_req = EvalRequest {
        eval_id,
        outcome_key: Some(OUTCOME_K),
        priority: Priority::P1Urgent,
        request_budget: one_eval_budget(),
        is_exploration: false,
        permitted: true,
        control_state: ControlState::Running,
        now: Some(s(1, 50)),
    };

    // Missing config or budget pool blocks entry with BUDGET.
    assert_eq!(
        admit_evaluation(&base_req, None, &base_snap),
        Err(Error::Budget)
    );
    assert_eq!(
        admit_evaluation(
            &base_req,
            Some(&config_no_em),
            &EvalUsageSnapshot {
                purpose_budget: None,
                ..base_snap.clone()
            },
        ),
        Err(Error::Budget)
    );
    assert_eq!(
        admit_evaluation(
            &base_req,
            Some(&config_no_em),
            &EvalUsageSnapshot {
                outcome_budget: None,
                ..base_snap.clone()
            },
        ),
        Err(Error::Budget)
    );

    // Invalid config where reserved_emergency_evaluations > max_evaluations fails with BUDGET.
    let bad_cfg = WindowConfig {
        reserved_emergency_evaluations: 13,
        ..config_no_em
    };
    assert_eq!(
        admit_evaluation(&base_req, Some(&bad_cfg), &base_snap),
        Err(Error::Budget)
    );

    // Zero evaluations in a new evaluation request is rejected as INVALID (no free bypass).
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                request_budget: Budget {
                    evaluations: 0,
                    ..one_eval_budget()
                },
                ..base_req.clone()
            },
            Some(&config_no_em),
            &base_snap,
        ),
        Err(Error::Invalid)
    );

    // X21 arm A: no emergency reserve at 12/12 blocks even P1Urgent.
    assert_eq!(
        admit_evaluation(
            &base_req,
            Some(&config_no_em),
            &EvalUsageSnapshot {
                outcome_evals_used: 12,
                ..base_snap.clone()
            },
        ),
        Err(Error::Budget)
    );

    // Different purpose_id with same evaluation_id is NOT a continuation.
    let mut existing = BTreeMap::new();
    existing.insert(
        EvaluationId {
            purpose_id: 99,
            evaluation_id: 1,
        },
        ExistingEvalRecord {
            outcome_key: Some(OUTCOME_K),
            priority: Priority::P1Urgent,
        },
    );
    assert_eq!(
        admit_evaluation(
            &base_req,
            Some(&config_no_em),
            &EvalUsageSnapshot {
                outcome_evals_used: 12,
                existing_eval_ids: existing,
                ..base_snap.clone()
            },
        ),
        Err(Error::Budget)
    );

    // Split reservations (used + pending_reserved > total) block entry (D11).
    let split_pool = BudgetPool {
        total: all_budget(10),
        used: all_budget(6),
        pending_reserved: all_budget(4),
        protected_emergency: Budget::default(),
    };
    assert_eq!(
        admit_evaluation(
            &base_req,
            Some(&config_no_em),
            &EvalUsageSnapshot {
                purpose_budget: Some(split_pool),
                ..base_snap.clone()
            },
        ),
        Err(Error::Budget)
    );

    // Exploration backoff with missing clock or mismatched boot_id stays blocked.
    let exp_snap = EvalUsageSnapshot {
        backoff_until: Some(s(1, 12)),
        ..base_snap.clone()
    };
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                is_exploration: true,
                now: None,
                ..base_req.clone()
            },
            Some(&config_no_em),
            &exp_snap,
        ),
        Err(Error::Budget)
    );
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                is_exploration: true,
                now: Some(s(2, 100)),
                ..base_req.clone()
            },
            Some(&config_no_em),
            &exp_snap,
        ),
        Err(Error::Budget)
    );

    // Pending outcome entry even for P1Urgent protects the emergency budget share!
    let protected_only = BudgetPool {
        total: one_eval_budget(),
        used: Budget::default(),
        pending_reserved: Budget::default(),
        protected_emergency: one_eval_budget(),
    };
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                outcome_key: None,
                priority: Priority::P1Urgent,
                ..base_req.clone()
            },
            Some(&fixture_config(1)),
            &EvalUsageSnapshot {
                purpose_budget: Some(protected_only),
                ..base_snap.clone()
            },
        ),
        Err(Error::Budget)
    );

    // bind_outcome_after_entry succeeds when K has capacity and rejects zero-eval requests.
    let bound = bind_outcome_after_entry(
        eval_id,
        OUTCOME_K,
        Priority::P3Improvement,
        one_eval_budget(),
        Some(&fixture_config(1)),
        &base_snap,
    )
    .unwrap();
    assert_eq!(bound.settlement, SettlementPlan::LinkedToOutcome(OUTCOME_K));
    assert!(!bound.uses_emergency_reserve);
    assert_eq!(bound.new_outcome_evals_used, 1);

    let zero_bind = bind_outcome_after_entry(
        eval_id,
        OUTCOME_K,
        Priority::P3Improvement,
        Budget::default(),
        Some(&fixture_config(1)),
        &base_snap,
    )
    .unwrap_err();
    assert_eq!(zero_bind.error, Error::Invalid);
    assert_eq!(zero_bind.settlement, SettlementPlan::PurposeOrdinaryOnly);

    // settle_evaluation rejects overage where actual + unknown > reserved.
    assert_eq!(
        settle_evaluation(
            eval_id,
            SettlementPlan::PurposeOrdinaryOnly,
            all_budget(5),
            all_budget(4),
            all_budget(2),
            true,
        ),
        Err(Error::Budget)
    );

    // Zero initial backoff returns immediately even at u64::MAX failures.
    let zero_backoff_cfg = WindowConfig {
        backoff_initial_ms: 0,
        backoff_max_ms: 4_000,
        ..config_no_em
    };
    assert_eq!(compute_backoff_ms(u64::MAX, &zero_backoff_cfg), 0);
}

#[test]
fn extra_proposal_gap_window_and_combine_edges() {
    // SpaceGap hold paths & CurrentShortfall with Known Q.
    let win = fixture_window(1);
    assert_eq!(
        WorkWindow {
            boot_id: 1,
            start_ms: 50_000,
            deadline_ms: 60_000,
            emergency_window_ms: 99_000,
        }
        .emergency_start_ms(),
        50_000
    );
    let base = SpaceGapInput {
        free_bytes: Some(FREE_3G),
        required_bytes: REQUIRED_5G,
        unreflected_consumption: UnreflectedConsumption::Known(CONSUMPTION_2G),
        protected_original_intact: Some(true),
        pending_effects: false,
        p0_active: false,
        now: Some(s(1, 50)),
        window: win,
    };
    assert_eq!(
        assess_space_gap(base),
        SpaceGapDecision::CurrentShortfall {
            shortfall_bytes: 2 * GIB,
            prediction_available: true,
            projected_shortfall_bytes: Some(4 * GIB),
        }
    );
    assert_eq!(
        assess_space_gap(SpaceGapInput { now: None, ..base }),
        SpaceGapDecision::Hold(GapHoldReason::ClockUnknown)
    );
    assert_eq!(
        assess_space_gap(SpaceGapInput {
            now: Some(s(2, 50)),
            ..base
        }),
        SpaceGapDecision::Hold(GapHoldReason::BootMismatch)
    );
    assert_eq!(
        assess_space_gap(SpaceGapInput {
            window: WorkWindow {
                start_ms: 20_000,
                ..win
            },
            now: Some(s(1, 10)),
            ..base
        }),
        SpaceGapDecision::Hold(GapHoldReason::BeforeWindowStart)
    );
    assert_eq!(
        assess_space_gap(SpaceGapInput {
            window: WorkWindow {
                start_ms: 60_000,
                ..win
            },
            ..base
        }),
        SpaceGapDecision::Hold(GapHoldReason::WindowInvalid)
    );

    // Proposal validation extra branches: candidate mismatch, disallowed kind, empty ids, Sleep ok, replay dedup.
    let obs1 = Observation {
        key: ObservationKey {
            source_id: 1,
            cause_id: 10,
            observation_id: 42,
        },
        target: TARGET_VOL,
        observed_at: s(1, 50),
        valid_until: s(1, 58),
        fact: Fact::FreeBytes(FREE_3G),
    };
    let input = InferenceInput {
        scope: Scope {
            purpose_id: 10,
            evaluation_id: 1,
            target: TARGET_VOL,
            basis_version: 1,
            lineage: vec![obs1.key],
            control_sequence: 1,
        },
        candidate_id: 7,
        observations: vec![obs1, obs1], // exact replay of same ObservationKey is NOT ambiguous
    };
    let allowed = [ProposalKind::EnsureSpace, ProposalKind::Sleep];

    let ok_dup = ProposalEnvelope {
        proposal: Proposal {
            kind: ProposalKind::EnsureSpace,
            candidate_id: 7,
            observation_ids: vec![42, 42],
        },
        extra_field_keys: Vec::new(),
    };
    assert_eq!(
        validate_proposal(&ok_dup, &input, &allowed, &BTreeSet::new(), Some(s(1, 50)))
            .unwrap()
            .resolved_keys
            .len(),
        1
    );

    let sleep_empty = ProposalEnvelope {
        proposal: Proposal {
            kind: ProposalKind::Sleep,
            candidate_id: 7,
            observation_ids: Vec::new(),
        },
        extra_field_keys: Vec::new(),
    };
    assert_eq!(
        validate_proposal(&sleep_empty, &input, &allowed, &BTreeSet::new(), None)
            .unwrap()
            .kind,
        ProposalKind::Sleep
    );

    assert_eq!(
        validate_proposal(
            &ProposalEnvelope {
                proposal: Proposal {
                    kind: ProposalKind::EnsureSpace,
                    candidate_id: 8,
                    observation_ids: vec![42],
                },
                extra_field_keys: Vec::new(),
            },
            &input,
            &allowed,
            &BTreeSet::new(),
            Some(s(1, 50)),
        )
        .unwrap_err()
        .reason,
        ProposalRejectionReason::CandidateMismatch
    );
    assert_eq!(
        validate_proposal(
            &ProposalEnvelope {
                proposal: Proposal {
                    kind: ProposalKind::Observe,
                    candidate_id: 7,
                    observation_ids: vec![42],
                },
                extra_field_keys: Vec::new(),
            },
            &input,
            &allowed,
            &BTreeSet::new(),
            Some(s(1, 50)),
        )
        .unwrap_err()
        .reason,
        ProposalRejectionReason::KindNotAllowed
    );
    assert_eq!(
        validate_proposal(
            &ProposalEnvelope {
                proposal: Proposal {
                    kind: ProposalKind::EnsureSpace,
                    candidate_id: 7,
                    observation_ids: Vec::new(),
                },
                extra_field_keys: Vec::new(),
            },
            &input,
            &allowed,
            &BTreeSet::new(),
            Some(s(1, 50)),
        )
        .unwrap_err()
        .reason,
        ProposalRejectionReason::EmptyObservationIds
    );

    // Combining Curiosity (permitted) recommends Observe; two separate Clues never sum into EnsureSpace.
    let rec = free_obs(1, 1, 1, 40, FREE_3G, Some(1), 1);
    let ing = ingest_observations(&[rec]);
    let prop = SupportProposition::CurrentShortfall {
        required_bytes: REQUIRED_5G,
    };
    let resp_clue = evaluate_drive(drive_input(
        Drive::Responsibility,
        FactTopic::FreeSpace,
        prop,
        Some(s(1, 42)),
        &ing,
    ));
    let prev_clue = evaluate_drive(drive_input(
        Drive::Prevention,
        FactTopic::FreeSpace,
        prop,
        Some(s(1, 42)),
        &ing,
    ));
    let mut cur_in = drive_input(
        Drive::Curiosity,
        FactTopic::FreeSpace,
        prop,
        Some(s(1, 42)),
        &ing,
    );
    cur_in.gate = DriveGate::DivergingChoices {
        choices_diverge: true,
        observation_permitted: true,
    };
    let cur = evaluate_drive(cur_in);
    let combined = combine_drive_decisions(&[resp_clue, prev_clue, cur]);
    assert_eq!(combined.recommended_kind, ProposalKind::Observe);
    assert!(combined.ensure_space_drives.is_empty());
}

// ---------------------------------------------------------------------------
// Iteration 2 regression tests (Items 1-19)
// ---------------------------------------------------------------------------
#[test]
fn r2_group_a_purpose_attribution_counter_key_and_corrupt_counters() {
    let config = fixture_config(1);
    let full_pool = budget_pool(10_000, 0, 0, config.reserved_emergency_budget);
    let base_snap = EvalUsageSnapshot {
        purpose_budget: Some(full_pool),
        outcome_budget: Some(full_pool),
        outcome_evals_used: 0,
        emergency_evals_used: 0,
        explorations_used: 0,
        backoff_until: None,
        existing_eval_ids: BTreeMap::new(),
        counter_key: Some(OUTCOME_K.logical_counter_key()),
    };
    let eval_wrong_purpose = EvaluationId {
        purpose_id: 77,
        evaluation_id: 2,
    };
    let eval_ok = EvaluationId {
        purpose_id: OUTCOME_K.purpose_id,
        evaluation_id: 2,
    };
    let req_wrong_purpose = EvalRequest {
        eval_id: eval_wrong_purpose,
        outcome_key: Some(OUTCOME_K),
        priority: Priority::P1Urgent,
        request_budget: one_eval_budget(),
        is_exploration: false,
        permitted: true,
        control_state: ControlState::Running,
        now: Some(s(1, 50)),
    };
    // Item 1 (P6, B2a): cross-purpose admit, bind, and settle rejected with Invalid.
    assert_eq!(
        admit_evaluation(&req_wrong_purpose, Some(&config), &base_snap),
        Err(Error::Invalid)
    );
    assert_eq!(
        bind_outcome_after_entry(
            eval_wrong_purpose,
            OUTCOME_K,
            Priority::P3Improvement,
            one_eval_budget(),
            Some(&config),
            &base_snap,
        )
        .unwrap_err()
        .error,
        Error::Invalid
    );
    assert_eq!(
        settle_evaluation(
            eval_wrong_purpose,
            SettlementPlan::LinkedToOutcome(OUTCOME_K),
            one_eval_budget(),
            one_eval_budget(),
            Budget::default(),
            false,
        ),
        Err(Error::Invalid)
    );

    // Item 2 (P6, B2b): mismatched or missing counter_key fails closed.
    let req_ok = EvalRequest {
        eval_id: eval_ok,
        ..req_wrong_purpose
    };
    let bad_counter_snap = EvalUsageSnapshot {
        counter_key: Some(LogicalCounterKey {
            purpose_id: 999,
            target_id: 999,
            outcome_id: 999,
        }),
        ..base_snap.clone()
    };
    let none_counter_snap = EvalUsageSnapshot {
        counter_key: None,
        ..base_snap.clone()
    };
    assert_eq!(
        admit_evaluation(&req_ok, Some(&config), &bad_counter_snap),
        Err(Error::Invalid)
    );
    assert_eq!(
        admit_evaluation(&req_ok, Some(&config), &none_counter_snap),
        Err(Error::Budget)
    );
    assert_eq!(
        bind_outcome_after_entry(
            eval_ok,
            OUTCOME_K,
            Priority::P3Improvement,
            one_eval_budget(),
            Some(&config),
            &bad_counter_snap,
        )
        .unwrap_err()
        .error,
        Error::Invalid
    );
    assert_eq!(
        bind_outcome_after_entry(
            eval_ok,
            OUTCOME_K,
            Priority::P3Improvement,
            one_eval_budget(),
            Some(&config),
            &none_counter_snap,
        )
        .unwrap_err()
        .error,
        Error::Budget
    );

    // Item 3 (B0, E6, E5): invalid config and corrupt emergency counter rejected on ALL paths.
    let invalid_cfg = WindowConfig {
        max_evaluations: 5,
        reserved_emergency_evaluations: 6,
        ..config
    };
    let mut existing = BTreeMap::new();
    existing.insert(
        eval_ok,
        ExistingEvalRecord {
            outcome_key: Some(OUTCOME_K),
            priority: Priority::P1Urgent,
        },
    );
    let cont_snap = EvalUsageSnapshot {
        existing_eval_ids: existing,
        ..base_snap.clone()
    };
    let pending_req = EvalRequest {
        outcome_key: None,
        ..req_ok.clone()
    };
    let cont_req = EvalRequest {
        request_budget: Budget::default(),
        ..req_ok.clone()
    };
    assert_eq!(
        admit_evaluation(&req_ok, Some(&invalid_cfg), &base_snap),
        Err(Error::Budget)
    );
    assert_eq!(
        admit_evaluation(&pending_req, Some(&invalid_cfg), &base_snap),
        Err(Error::Budget)
    );
    assert_eq!(
        admit_evaluation(&cont_req, Some(&invalid_cfg), &cont_snap),
        Err(Error::Budget)
    );
    assert_eq!(
        bind_outcome_after_entry(
            eval_ok,
            OUTCOME_K,
            Priority::P3Improvement,
            one_eval_budget(),
            Some(&invalid_cfg),
            &base_snap,
        )
        .unwrap_err()
        .error,
        Error::Budget
    );

    let corrupt_snap = EvalUsageSnapshot {
        emergency_evals_used: 5,
        ..base_snap
    };
    assert_eq!(
        admit_evaluation(&req_ok, Some(&config), &corrupt_snap),
        Err(Error::Budget)
    );
    assert_eq!(
        admit_evaluation(&pending_req, Some(&config), &corrupt_snap),
        Err(Error::Budget)
    );
    assert_eq!(
        admit_evaluation(
            &cont_req,
            Some(&config),
            &EvalUsageSnapshot {
                emergency_evals_used: 5,
                ..cont_snap
            }
        ),
        Err(Error::Budget)
    );
    assert_eq!(
        bind_outcome_after_entry(
            eval_ok,
            OUTCOME_K,
            Priority::P3Improvement,
            one_eval_budget(),
            Some(&config),
            &corrupt_snap,
        )
        .unwrap_err()
        .error,
        Error::Budget
    );
}

#[test]
fn r2_group_a_reserved_emergency_budget_and_cost_reserve_flag() {
    let config = fixture_config(1);
    let unprotected_pool = BudgetPool {
        total: one_eval_budget(),
        used: Budget::default(),
        pending_reserved: Budget::default(),
        protected_emergency: Budget::default(),
    };
    let snap_unprotected = EvalUsageSnapshot {
        purpose_budget: Some(unprotected_pool),
        outcome_budget: Some(unprotected_pool),
        outcome_evals_used: 0,
        emergency_evals_used: 0,
        explorations_used: 0,
        backoff_until: None,
        existing_eval_ids: BTreeMap::new(),
        counter_key: Some(OUTCOME_K.logical_counter_key()),
    };
    let eval_id = EvaluationId {
        purpose_id: OUTCOME_K.purpose_id,
        evaluation_id: 3,
    };

    // Item 4 (B2c): ordinary P3 and pending-outcome entries cannot consume reserved_emergency_budget
    // even when pool.protected_emergency is zero.
    let p3_req = EvalRequest {
        eval_id,
        outcome_key: Some(OUTCOME_K),
        priority: Priority::P3Improvement,
        request_budget: one_eval_budget(),
        is_exploration: false,
        permitted: true,
        control_state: ControlState::Running,
        now: Some(s(1, 50)),
    };
    assert_eq!(
        admit_evaluation(&p3_req, Some(&config), &snap_unprotected),
        Err(Error::Budget)
    );
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                outcome_key: None,
                priority: Priority::P1Urgent,
                ..p3_req.clone()
            },
            Some(&config),
            &snap_unprotected,
        ),
        Err(Error::Budget)
    );

    // Item 6 (P7): P1Urgent spending protected emergency cost below ordinary_cap reports true.
    let p7_pool = BudgetPool {
        total: one_eval_budget(),
        used: Budget::default(),
        pending_reserved: Budget::default(),
        protected_emergency: one_eval_budget(),
    };
    let p7_snap = EvalUsageSnapshot {
        purpose_budget: Some(p7_pool),
        outcome_budget: Some(p7_pool),
        ..snap_unprotected.clone()
    };
    let p1_req = EvalRequest {
        priority: Priority::P1Urgent,
        ..p3_req
    };
    match admit_evaluation(&p1_req, Some(&config), &p7_snap).unwrap() {
        EvalAdmission::Admitted {
            uses_emergency_reserve,
            new_outcome_evals_used,
            new_emergency_evals_used,
            ..
        } => {
            assert!(uses_emergency_reserve);
            assert_eq!(new_outcome_evals_used, 1);
            assert_eq!(new_emergency_evals_used, 0);
        }
        other => panic!("expected Admitted, got {other:?}"),
    }
    // Also flagged when only config.reserved_emergency_budget protects the cost.
    match admit_evaluation(&p1_req, Some(&config), &snap_unprotected).unwrap() {
        EvalAdmission::Admitted {
            uses_emergency_reserve,
            ..
        } => assert!(uses_emergency_reserve),
        other => panic!("expected Admitted, got {other:?}"),
    }
}

#[test]
fn r2_group_a_continue_existing_guards() {
    let config = fixture_config(1);
    let eval_id = EvaluationId {
        purpose_id: OUTCOME_K.purpose_id,
        evaluation_id: 1,
    };
    let other_k = OutcomeKey {
        purpose_id: 999,
        target_id: 999,
        outcome_id: 999,
        window_id: 999,
    };
    let extra_no_eval = Budget {
        observations: 1,
        time_ms: 10,
        read_bytes: 10,
        cost_units: 1,
        ..Budget::default()
    };
    let large_pool = budget_pool(100_000, 0, 0, config.reserved_emergency_budget);

    // B1a: mismatched outcome_key rejected.
    let mut existing_bound = BTreeMap::new();
    existing_bound.insert(
        eval_id,
        ExistingEvalRecord {
            outcome_key: Some(OUTCOME_K),
            priority: Priority::P3Improvement,
        },
    );
    let snap_bound = EvalUsageSnapshot {
        purpose_budget: Some(large_pool),
        outcome_budget: Some(large_pool),
        outcome_evals_used: 12,
        emergency_evals_used: 1,
        explorations_used: 0,
        backoff_until: None,
        existing_eval_ids: existing_bound,
        counter_key: Some(OUTCOME_K.logical_counter_key()),
    };
    let base_cont = EvalRequest {
        eval_id,
        outcome_key: Some(OUTCOME_K),
        priority: Priority::P3Improvement,
        request_budget: extra_no_eval,
        is_exploration: false,
        permitted: true,
        control_state: ControlState::Running,
        now: Some(s(1, 50)),
    };
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                outcome_key: Some(other_k),
                request_budget: Budget::default(),
                ..base_cont.clone()
            },
            Some(&config),
            &snap_bound,
        ),
        Err(Error::Invalid)
    );
    // Priority escalation P3 -> P1 rejected.
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                priority: Priority::P1Urgent,
                ..base_cont.clone()
            },
            Some(&config),
            &snap_bound,
        ),
        Err(Error::Invalid)
    );
    // B1b: non-zero evaluations on continuation rejected.
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                request_budget: Budget {
                    evaluations: 5,
                    ..extra_no_eval
                },
                ..base_cont.clone()
            },
            Some(&config),
            &snap_bound,
        ),
        Err(Error::Invalid)
    );
    // B1e: zero-delta continuation still requires outcome_budget when bound to K.
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                request_budget: Budget::default(),
                ..base_cont.clone()
            },
            Some(&config),
            &EvalUsageSnapshot {
                outcome_budget: None,
                ..snap_bound.clone()
            },
        ),
        Err(Error::Budget)
    );
    // B1d (P5): exploration cap, active backoff, and now: None enforced on continuation.
    let exp_cont = EvalRequest {
        is_exploration: true,
        ..base_cont.clone()
    };
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                now: None,
                ..exp_cont.clone()
            },
            Some(&config),
            &EvalUsageSnapshot {
                explorations_used: 3,
                backoff_until: Some(s(1, 99)),
                ..snap_bound.clone()
            },
        ),
        Err(Error::Budget)
    );
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                now: Some(s(1, 50)),
                ..exp_cont.clone()
            },
            Some(&config),
            &EvalUsageSnapshot {
                explorations_used: 1,
                backoff_until: Some(s(1, 99)),
                ..snap_bound.clone()
            },
        ),
        Err(Error::Budget)
    );
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                now: Some(s(2, 100)),
                ..exp_cont.clone()
            },
            Some(&config),
            &EvalUsageSnapshot {
                explorations_used: 1,
                backoff_until: Some(s(1, 99)),
                ..snap_bound.clone()
            },
        ),
        Err(Error::Budget)
    );
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                now: Some(s(1, 100)),
                ..exp_cont.clone()
            },
            Some(&config),
            &EvalUsageSnapshot {
                explorations_used: 3,
                backoff_until: Some(s(1, 99)),
                ..snap_bound.clone()
            },
        ),
        Err(Error::Budget)
    );
    // Permitted exploration continuation increments new_explorations_used cleanly.
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                now: Some(s(1, 100)),
                ..exp_cont
            },
            Some(&config),
            &EvalUsageSnapshot {
                explorations_used: 2,
                backoff_until: Some(s(1, 99)),
                ..snap_bound
            },
        ),
        Ok(EvalAdmission::ContinueExisting {
            eval_id,
            extra_reserved: extra_no_eval,
            new_evaluation_count: 0,
            new_explorations_used: 3,
            uses_emergency_reserve: false,
        })
    );

    // B1c (P5): pending-outcome (outcome_key: None) continuation never draws protected emergency
    // even when originally admitted as P1Urgent.
    let mut existing_pending = BTreeMap::new();
    existing_pending.insert(
        eval_id,
        ExistingEvalRecord {
            outcome_key: None,
            priority: Priority::P1Urgent,
        },
    );
    let tight_purpose = BudgetPool {
        total: all_budget(10),
        used: all_budget(9),
        pending_reserved: Budget::default(),
        protected_emergency: all_budget(1),
    };
    let snap_pending = EvalUsageSnapshot {
        purpose_budget: Some(tight_purpose),
        outcome_budget: None,
        outcome_evals_used: 0,
        emergency_evals_used: 0,
        explorations_used: 0,
        backoff_until: None,
        existing_eval_ids: existing_pending,
        counter_key: None,
    };
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                outcome_key: None,
                priority: Priority::P1Urgent,
                request_budget: all_budget(0)
                    .checked_add(Budget {
                        observations: 1,
                        ..Budget::default()
                    })
                    .unwrap(),
                ..base_cont
            },
            Some(&config),
            &snap_pending,
        ),
        Err(Error::Budget)
    );

    // Outcome-bound P1Urgent continuation dipping into protected emergency cost reports true.
    let mut existing_p1 = BTreeMap::new();
    existing_p1.insert(
        eval_id,
        ExistingEvalRecord {
            outcome_key: Some(OUTCOME_K),
            priority: Priority::P1Urgent,
        },
    );
    let snap_p1_em = EvalUsageSnapshot {
        purpose_budget: Some(tight_purpose),
        outcome_budget: Some(tight_purpose),
        outcome_evals_used: 12,
        emergency_evals_used: 1,
        explorations_used: 0,
        backoff_until: None,
        existing_eval_ids: existing_p1,
        counter_key: Some(OUTCOME_K.logical_counter_key()),
    };
    let extra_obs = Budget {
        observations: 1,
        ..Budget::default()
    };
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                eval_id,
                outcome_key: Some(OUTCOME_K),
                priority: Priority::P1Urgent,
                request_budget: extra_obs,
                is_exploration: false,
                permitted: true,
                control_state: ControlState::Running,
                now: Some(s(1, 51)),
            },
            Some(&config),
            &snap_p1_em,
        ),
        Ok(EvalAdmission::ContinueExisting {
            eval_id,
            extra_reserved: extra_obs,
            new_evaluation_count: 0,
            new_explorations_used: 0,
            uses_emergency_reserve: true,
        })
    );

    // Mismatched or missing counter_key on outcome-bound continuation fails closed.
    let cont_p1_req = EvalRequest {
        eval_id,
        outcome_key: Some(OUTCOME_K),
        priority: Priority::P1Urgent,
        request_budget: Budget::default(),
        is_exploration: false,
        permitted: true,
        control_state: ControlState::Running,
        now: Some(s(1, 51)),
    };
    assert_eq!(
        admit_evaluation(
            &cont_p1_req,
            Some(&config),
            &EvalUsageSnapshot {
                counter_key: Some(LogicalCounterKey {
                    purpose_id: 999,
                    target_id: 999,
                    outcome_id: 999,
                }),
                ..snap_p1_em.clone()
            },
        ),
        Err(Error::Invalid)
    );
    assert_eq!(
        admit_evaluation(
            &cont_p1_req,
            Some(&config),
            &EvalUsageSnapshot {
                counter_key: None,
                ..snap_p1_em
            },
        ),
        Err(Error::Budget)
    );
}

#[test]
fn r2_group_a_late_bind_ordinary_only_and_settlement_hardening() {
    let config = fixture_config(1);
    let pool = budget_pool(10_000, 0, 0, config.reserved_emergency_budget);
    let eval_id = EvaluationId {
        purpose_id: OUTCOME_K.purpose_id,
        evaluation_id: 2,
    };

    // Item 7 (B2d): bind_outcome_after_entry is ordinary-only even when priority is P1Urgent.
    let snap_11 = EvalUsageSnapshot {
        purpose_budget: Some(pool),
        outcome_budget: Some(pool),
        outcome_evals_used: 11,
        emergency_evals_used: 0,
        explorations_used: 0,
        backoff_until: None,
        existing_eval_ids: BTreeMap::new(),
        counter_key: Some(OUTCOME_K.logical_counter_key()),
    };
    let rej = bind_outcome_after_entry(
        eval_id,
        OUTCOME_K,
        Priority::P1Urgent,
        one_eval_budget(),
        Some(&config),
        &snap_11,
    )
    .unwrap_err();
    assert_eq!(rej.error, Error::Budget);
    assert_eq!(rej.settlement, SettlementPlan::PurposeOrdinaryOnly);
    assert_eq!(rej.outcome_evals_delta, 0);
    assert_eq!(rej.outcome_cost_delta, 0);
    assert!(!rej.emergency_reserve_touched);

    // Also blocks tapping K's protected emergency cost reserve when ordinary cost is zero.
    let em_cost_only = BudgetPool {
        total: one_eval_budget(),
        used: Budget::default(),
        pending_reserved: Budget::default(),
        protected_emergency: one_eval_budget(),
    };
    let rej_cost = bind_outcome_after_entry(
        eval_id,
        OUTCOME_K,
        Priority::P1Urgent,
        one_eval_budget(),
        Some(&config),
        &EvalUsageSnapshot {
            outcome_budget: Some(em_cost_only),
            outcome_evals_used: 0,
            ..snap_11
        },
    )
    .unwrap_err();
    assert_eq!(rej_cost.error, Error::Budget);
    assert!(!rej_cost.emergency_reserve_touched);

    // Item 8 (P8, B3b): admitted evaluation count cannot be refunded unused.
    assert_eq!(
        settle_evaluation(
            eval_id,
            SettlementPlan::LinkedToOutcome(OUTCOME_K),
            one_eval_budget(),
            Budget::default(),
            Budget::default(),
            false,
        ),
        Err(Error::Invalid)
    );
    // Retaining evaluation count as unknown_pending is valid (not refunded).
    let retained_eval = settle_evaluation(
        eval_id,
        SettlementPlan::LinkedToOutcome(OUTCOME_K),
        one_eval_budget(),
        Budget::default(),
        Budget {
            evaluations: 1,
            ..Budget::default()
        },
        false,
    )
    .unwrap();
    assert_eq!(retained_eval.released.evaluations, 0);
    assert_eq!(retained_eval.retained_unknown.evaluations, 1);

    // Item 8 (B3a): unknown tokens when model_called == false are rejected.
    let tok_res = Budget {
        evaluations: 1,
        tokens: 100,
        ..Budget::default()
    };
    assert_eq!(
        settle_evaluation(
            eval_id,
            SettlementPlan::PurposeOrdinaryOnly,
            tok_res,
            Budget {
                evaluations: 1,
                tokens: 0,
                ..Budget::default()
            },
            Budget {
                tokens: 50,
                ..Budget::default()
            },
            false,
        ),
        Err(Error::Invalid)
    );
    // Valid when model_called == true.
    let tok_ok = settle_evaluation(
        eval_id,
        SettlementPlan::PurposeOrdinaryOnly,
        tok_res,
        Budget {
            evaluations: 1,
            tokens: 0,
            ..Budget::default()
        },
        Budget {
            tokens: 50,
            ..Budget::default()
        },
        true,
    )
    .unwrap();
    assert_eq!(tok_ok.retained_unknown.tokens, 50);
    assert_eq!(tok_ok.released.tokens, 50);
}

#[test]
fn r2_group_a_d16_sequential_1_to_13_and_outcome_budget_dims() {
    let config = fixture_config(1);
    let large_pool = budget_pool(10_000, 0, 0, config.reserved_emergency_budget);
    let mut outcome_evals_used = 0u64;
    let mut emergency_evals_used = 0u64;

    // Sequential 1..=11 ordinary entries succeed.
    for i in 1..=11u64 {
        let snap = EvalUsageSnapshot {
            purpose_budget: Some(large_pool),
            outcome_budget: Some(large_pool),
            outcome_evals_used,
            emergency_evals_used,
            explorations_used: 0,
            backoff_until: None,
            existing_eval_ids: BTreeMap::new(),
            counter_key: Some(OUTCOME_K.logical_counter_key()),
        };
        let req = EvalRequest {
            eval_id: EvaluationId {
                purpose_id: OUTCOME_K.purpose_id,
                evaluation_id: i,
            },
            outcome_key: Some(OUTCOME_K),
            priority: Priority::P3Improvement,
            request_budget: one_eval_budget(),
            is_exploration: false,
            permitted: true,
            control_state: ControlState::Running,
            now: Some(s(1, 10 + i)),
        };
        match admit_evaluation(&req, Some(&config), &snap).unwrap() {
            EvalAdmission::Admitted {
                uses_emergency_reserve,
                new_outcome_evals_used,
                new_emergency_evals_used,
                ..
            } => {
                assert!(!uses_emergency_reserve);
                outcome_evals_used = new_outcome_evals_used;
                emergency_evals_used = new_emergency_evals_used;
            }
            other => panic!("expected Admitted on step {i}, got {other:?}"),
        }
    }
    assert_eq!(outcome_evals_used, 11);
    assert_eq!(emergency_evals_used, 0);

    // 12th ordinary rejected; 12th P1Urgent consumes emergency reserve once.
    let snap_11 = EvalUsageSnapshot {
        purpose_budget: Some(large_pool),
        outcome_budget: Some(large_pool),
        outcome_evals_used,
        emergency_evals_used,
        explorations_used: 0,
        backoff_until: None,
        existing_eval_ids: BTreeMap::new(),
        counter_key: Some(OUTCOME_K.logical_counter_key()),
    };
    let req_12_p3 = EvalRequest {
        eval_id: EvaluationId {
            purpose_id: OUTCOME_K.purpose_id,
            evaluation_id: 12,
        },
        outcome_key: Some(OUTCOME_K),
        priority: Priority::P3Improvement,
        request_budget: one_eval_budget(),
        is_exploration: false,
        permitted: true,
        control_state: ControlState::Running,
        now: Some(s(1, 49)),
    };
    assert_eq!(
        admit_evaluation(&req_12_p3, Some(&config), &snap_11),
        Err(Error::Budget)
    );
    match admit_evaluation(
        &EvalRequest {
            priority: Priority::P1Urgent,
            now: Some(s(1, 50)),
            ..req_12_p3
        },
        Some(&config),
        &snap_11,
    )
    .unwrap()
    {
        EvalAdmission::Admitted {
            uses_emergency_reserve,
            new_outcome_evals_used,
            new_emergency_evals_used,
            ..
        } => {
            assert!(uses_emergency_reserve);
            outcome_evals_used = new_outcome_evals_used;
            emergency_evals_used = new_emergency_evals_used;
        }
        other => panic!("expected Admitted on 12th P1, got {other:?}"),
    }
    assert_eq!(outcome_evals_used, 12);
    assert_eq!(emergency_evals_used, 1);

    // 13th entry rejected even for P1Urgent.
    let snap_12 = EvalUsageSnapshot {
        outcome_evals_used,
        emergency_evals_used,
        ..snap_11
    };
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                eval_id: EvaluationId {
                    purpose_id: OUTCOME_K.purpose_id,
                    evaluation_id: 13,
                },
                outcome_key: Some(OUTCOME_K),
                priority: Priority::P1Urgent,
                request_budget: one_eval_budget(),
                is_exploration: false,
                permitted: true,
                control_state: ControlState::Running,
                now: Some(s(1, 51)),
            },
            Some(&config),
            &snap_12,
        ),
        Err(Error::Budget)
    );

    // Individual exhaustion of every dimension on outcome_budget blocks entry.
    let single_dims = [
        Budget {
            evaluations: 1,
            ..all_budget(0)
        },
        Budget {
            observations: 1,
            ..all_budget(0)
        },
        Budget {
            time_ms: 1,
            ..all_budget(0)
        },
        Budget {
            read_bytes: 1,
            ..all_budget(0)
        },
        Budget {
            write_bytes: 1,
            ..all_budget(0)
        },
        Budget {
            tokens: 1,
            ..all_budget(0)
        },
        Budget {
            cost_units: 1,
            ..all_budget(0)
        },
        Budget {
            retries: 1,
            ..all_budget(0)
        },
    ];
    for dim in single_dims {
        let total = all_budget(10);
        let used = if dim.evaluations == 1 {
            all_budget(10)
        } else {
            let rem = total.remaining(dim).unwrap();
            Budget {
                evaluations: 0,
                ..rem
            }
        };
        let mut req_budget = dim.checked_add(dim).unwrap();
        req_budget.evaluations = 1;
        let snap = EvalUsageSnapshot {
            purpose_budget: Some(budget_pool(100, 0, 0, Budget::default())),
            outcome_budget: Some(BudgetPool {
                total,
                used,
                pending_reserved: Budget::default(),
                protected_emergency: Budget::default(),
            }),
            outcome_evals_used: 0,
            emergency_evals_used: 0,
            explorations_used: 0,
            backoff_until: None,
            existing_eval_ids: BTreeMap::new(),
            counter_key: Some(OUTCOME_K.logical_counter_key()),
        };
        let req = EvalRequest {
            eval_id: EvaluationId {
                purpose_id: OUTCOME_K.purpose_id,
                evaluation_id: 99,
            },
            outcome_key: Some(OUTCOME_K),
            priority: Priority::P1Urgent,
            request_budget: req_budget,
            is_exploration: false,
            permitted: true,
            control_state: ControlState::Running,
            now: Some(s(1, 50)),
        };
        assert_eq!(
            admit_evaluation(&req, Some(&config), &snap),
            Err(Error::Budget)
        );
    }
}

#[test]
fn r2_group_b_clock_id_and_time_unit_fail_closed() {
    // Item 9 (F6): expected_clock_id: None fails closed across is_fresh, resolve_latest_fact, evaluate_drive.
    let c1 = free_obs(1, 1, 1, 50, FREE_3G, Some(1), 1);
    let mut c2 = free_obs(2, 2, 2, 50, FREE_3G, Some(2), 2);
    c2.provenance.clock_id = 2;
    let ing_mixed_clk = ingest_observations(&[c1, c2]);
    let one_obs = ing_mixed_clk.accepted.values().next().unwrap();
    assert!(!one_obs.is_fresh(TARGET_VOL, Some(s(1, 50)), None));
    assert_eq!(
        resolve_latest_fact(
            &ing_mixed_clk,
            TARGET_VOL,
            FactTopic::FreeSpace,
            Some(s(1, 50)),
            None,
            None,
        ),
        FactResolution::Empty
    );
    let mut inp_no_clk = drive_input(
        Drive::Responsibility,
        FactTopic::FreeSpace,
        SupportProposition::CurrentShortfall {
            required_bytes: REQUIRED_5G,
        },
        Some(s(1, 50)),
        &ing_mixed_clk,
    );
    inp_no_clk.expected_clock_id = None;
    let d_no_clk = evaluate_drive(inp_no_clk);
    assert_eq!(d_no_clk.stage, DriveStage::None);
    assert_eq!(d_no_clk.reason, StageReason::ClockInvalid);

    // Item 9 (F7): mixed time_unit_ms across sources returns Conflict even with expected_clock_id: Some(1).
    let u1 = free_obs(1, 1, 1, 50, FREE_3G, Some(1), 1);
    let mut u1000 = free_obs(2, 2, 2, 50, FREE_3G, Some(2), 2);
    u1000.provenance.time_unit_ms = 1_000;
    let ing_units = ingest_observations(&[u1, u1000]);
    match resolve_latest_fact(
        &ing_units,
        TARGET_VOL,
        FactTopic::FreeSpace,
        Some(s(1, 50)),
        None,
        Some(1),
    ) {
        FactResolution::Conflict { retained } => assert_eq!(retained.len(), 2),
        other => panic!("expected Conflict on mixed time_unit_ms, got {other:?}"),
    }
    let d_units = evaluate_drive(drive_input(
        Drive::Responsibility,
        FactTopic::FreeSpace,
        SupportProposition::CurrentShortfall {
            required_bytes: REQUIRED_5G,
        },
        Some(s(1, 50)),
        &ing_units,
    ));
    assert_eq!(d_units.stage, DriveStage::None);
    assert_eq!(d_units.reason, StageReason::Conflict);

    // Same-source time_unit_ms: 1 @ 50 cannot overwrite time_unit_ms: 1000 @ 49!
    let mut same_coarse = free_obs(1, 10, 1, 49, FREE_6G, Some(1), 1);
    same_coarse.provenance.time_unit_ms = 1_000;
    let same_fine = free_obs(1, 11, 2, 50, FREE_3G, Some(1), 2);
    let ing_same_units = ingest_observations(&[same_coarse, same_fine]);
    match resolve_latest_fact(
        &ing_same_units,
        TARGET_VOL,
        FactTopic::FreeSpace,
        Some(s(1, 50)),
        None,
        Some(1),
    ) {
        FactResolution::Conflict { retained } => assert_eq!(retained.len(), 2),
        other => panic!("expected Conflict on same-source time_unit_ms mismatch, got {other:?}"),
    }
}

#[test]
fn r2_group_b_transitive_lineage_forwarded_source_dup_key_and_greedy_mis() {
    let key = |src, cause, obs| CanonicalObservationKey {
        source_id: src,
        cause_id: cause,
        observation_id: obs,
    };
    let with_lineage = |src, cause, obs, fd, lin: Vec<CanonicalObservationKey>| {
        let mut rec = free_obs(src, cause, obs, 50, FREE_3G, fd, obs);
        rec.provenance.lineage = lin;
        rec
    };

    // Item 10 (F2, P3): transitive chain A <- B <- C (all in slice) => 1.
    let a = with_lineage(1, 10, 1, Some(1), Vec::new());
    let b = with_lineage(2, 20, 2, Some(2), vec![key(1, 10, 1)]);
    let c = with_lineage(3, 30, 3, Some(3), vec![key(2, 20, 2)]);
    let ing_chain = ingest_observations(&[a.clone(), b, c.clone()]);
    let chain_obs: Vec<CanonicalObservation> = ing_chain.accepted.values().cloned().collect();
    assert_eq!(count_independent_support(&chain_obs), 1);
    let d_chain = evaluate_drive(drive_input(
        Drive::Responsibility,
        FactTopic::FreeSpace,
        SupportProposition::CurrentShortfall {
            required_bytes: REQUIRED_5G,
        },
        Some(s(1, 50)),
        &ing_chain,
    ));
    assert_eq!(d_chain.stage, DriveStage::Clue);

    // Transitive chain through fault_domain: None intermediary A <- unk_B <- C => 1.
    let unk_b = with_lineage(2, 20, 2, None, vec![key(1, 10, 1)]);
    let ing_unk = ingest_observations(&[a.clone(), unk_b, c]);
    let unk_obs: Vec<CanonicalObservation> = ing_unk.accepted.values().cloned().collect();
    assert_eq!(count_independent_support(&unk_obs), 1);

    // Diamond A, B1->A, B2->A, D->B1, E->B2 => 1.
    let b1 = with_lineage(2, 20, 2, Some(2), vec![key(1, 10, 1)]);
    let b2 = with_lineage(3, 30, 3, Some(3), vec![key(1, 10, 1)]);
    let d = with_lineage(4, 40, 4, Some(4), vec![key(2, 20, 2)]);
    let e = with_lineage(5, 50, 5, Some(5), vec![key(3, 30, 3)]);
    let ing_diamond = ingest_observations(&[a.clone(), b1, b2, d, e]);
    let diamond_obs: Vec<CanonicalObservation> = ing_diamond.accepted.values().cloned().collect();
    assert_eq!(count_independent_support(&diamond_obs), 1);

    // Forwarded source_id: A(src=1, fd=1) + B(src=2, fd=2, lineage=[(1, 11, 2)]) => 1.
    let fwd = with_lineage(2, 20, 2, Some(2), vec![key(1, 11, 2)]);
    let ing_fwd = ingest_observations(&[a, fwd]);
    let fwd_obs: Vec<CanonicalObservation> = ing_fwd.accepted.values().cloned().collect();
    assert_eq!(count_independent_support(&fwd_obs), 1);

    // Item 10 (F3): duplicate key with differing fault_domain or lineage is permutation-invariant.
    let k_none = CanonicalObservation {
        key: key(1, 10, 1),
        target: TARGET_VOL,
        observed_at: s(1, 50),
        valid_until: s(1, 58),
        fact: Fact::FreeBytes(FREE_3G),
        provenance: default_provenance(ValueUnit::Bytes, None, true),
    };
    let k_some = CanonicalObservation {
        provenance: default_provenance(ValueUnit::Bytes, Some(1), true),
        ..k_none.clone()
    };
    let other = CanonicalObservation {
        key: key(2, 20, 2),
        provenance: default_provenance(ValueUnit::Bytes, Some(2), true),
        ..k_none.clone()
    };
    assert_eq!(
        count_independent_support(&[k_none.clone(), k_some.clone(), other.clone()]),
        1
    );
    assert_eq!(
        count_independent_support(&[k_some.clone(), k_none.clone(), other.clone()]),
        1
    );
    // All-conflicted duplicate key returns 0.
    assert_eq!(count_independent_support(&[k_none, k_some]), 0);

    let x = CanonicalObservation {
        key: key(10, 100, 10),
        target: TARGET_VOL,
        observed_at: s(1, 50),
        valid_until: s(1, 58),
        fact: Fact::FreeBytes(FREE_3G),
        provenance: default_provenance(ValueUnit::Bytes, Some(10), true),
    };
    let y = CanonicalObservation {
        key: key(20, 200, 20),
        provenance: default_provenance(ValueUnit::Bytes, Some(20), true),
        ..x.clone()
    };
    let mut k_lin_x = CanonicalObservation {
        key: key(1, 10, 1),
        provenance: default_provenance(ValueUnit::Bytes, Some(1), true),
        ..x.clone()
    };
    k_lin_x.provenance.lineage = vec![key(10, 100, 10)];
    let mut k_lin_y = k_lin_x.clone();
    k_lin_y.provenance.lineage = vec![key(20, 200, 20)];
    assert_eq!(
        count_independent_support(&[k_lin_x.clone(), k_lin_y.clone(), x.clone(), y.clone()]),
        count_independent_support(&[k_lin_y, k_lin_x, x, y])
    );

    // Item 10 (F1): deterministic min-degree greedy on star n=26, crossing 24->25, and 3-hub n=27.
    let make_leaves = |count: u64, offset: u64| -> Vec<ObservationRecord> {
        (1..=count)
            .map(|i| {
                free_obs(
                    offset + i,
                    offset + i,
                    offset + i,
                    50,
                    FREE_3G,
                    Some(offset + i),
                    i,
                )
            })
            .collect()
    };
    let leaves_24 = make_leaves(24, 0);
    let hub_24_keys: Vec<CanonicalObservationKey> = (1..=24).map(|i| key(i, i, i)).collect();
    let mut cross_recs = leaves_24.clone();
    cross_recs.push(with_lineage(100, 100, 100, Some(100), hub_24_keys));
    let ing_24 = ingest_observations(&leaves_24);
    let ing_cross = ingest_observations(&cross_recs);
    assert_eq!(
        count_independent_support(&ing_24.accepted.values().cloned().collect::<Vec<_>>()),
        24
    );
    assert_eq!(
        count_independent_support(&ing_cross.accepted.values().cloned().collect::<Vec<_>>()),
        24
    );

    let leaves_25 = make_leaves(25, 0);
    let hub_25_keys: Vec<CanonicalObservationKey> = (1..=25).map(|i| key(i, i, i)).collect();
    let mut star_26 = leaves_25;
    star_26.push(with_lineage(100, 100, 100, Some(100), hub_25_keys));
    let ing_star_26 = ingest_observations(&star_26);
    assert_eq!(
        count_independent_support(&ing_star_26.accepted.values().cloned().collect::<Vec<_>>()),
        25
    );

    let mut three_hub: Vec<ObservationRecord> = Vec::new();
    for h in 0..3u64 {
        let base = h * 100;
        let leaves = make_leaves(8, base);
        let leaf_keys: Vec<CanonicalObservationKey> =
            (1..=8).map(|i| key(base + i, base + i, base + i)).collect();
        three_hub.extend(leaves);
        three_hub.push(with_lineage(
            base + 50,
            base + 50,
            base + 50,
            Some(base + 50),
            leaf_keys,
        ));
    }
    let ing_3hub = ingest_observations(&three_hub);
    assert_eq!(
        count_independent_support(&ing_3hub.accepted.values().cloned().collect::<Vec<_>>()),
        24
    );
}

#[test]
fn r2_group_c_window_bounds_proposition_imminent_mixed_continuity_and_combine() {
    let prop_short = SupportProposition::CurrentShortfall {
        required_bytes: REQUIRED_5G,
    };

    // Item 11 (P2, F10, A1, A1b): evaluate_drive blocks BeforeWindowStart and DeadlineReached.
    let ing_dl = ingest_observations(&[
        free_obs(1, 1, 1, 58, FREE_3G, Some(1), 1),
        free_obs(2, 2, 2, 58, FREE_3G, Some(2), 2),
    ]);
    let d_dl = evaluate_drive(drive_input(
        Drive::Responsibility,
        FactTopic::FreeSpace,
        prop_short,
        Some(s(1, 60)),
        &ing_dl,
    ));
    assert_eq!(d_dl.stage, DriveStage::None);
    assert_eq!(d_dl.reason, StageReason::DeadlineReached);
    assert_eq!(d_dl.output, DriveOutputKind::UnconfirmedHold);
    assert_eq!(
        combine_drive_decisions(&[d_dl]).recommended_kind,
        ProposalKind::Sleep
    );

    let ing_pre = ingest_observations(&[
        free_obs(1, 1, 1, 2, FREE_3G, Some(1), 1),
        free_obs(2, 2, 2, 2, FREE_3G, Some(2), 2),
    ]);
    let mut pre_in = drive_input(
        Drive::Responsibility,
        FactTopic::FreeSpace,
        prop_short,
        Some(s(1, 5)),
        &ing_pre,
    );
    pre_in.window = WorkWindow {
        boot_id: 1,
        start_ms: 10_000,
        deadline_ms: 60_000,
        emergency_window_ms: 10_000,
    };
    let d_pre = evaluate_drive(pre_in);
    assert_eq!(d_pre.stage, DriveStage::None);
    assert_eq!(d_pre.reason, StageReason::BeforeWindowStart);
    assert_eq!(
        combine_drive_decisions(&[d_pre]).recommended_kind,
        ProposalKind::Sleep
    );

    // Item 13 (A3): non-shortfall propositions on Responsibility/Prevention never emit EnsureSpace.
    let ing_6g = ingest_observations(&[
        free_obs(1, 1, 1, 50, FREE_6G, Some(1), 1),
        free_obs(2, 2, 2, 50, FREE_6G, Some(2), 2),
    ]);
    let d_any = evaluate_drive(drive_input(
        Drive::Responsibility,
        FactTopic::FreeSpace,
        SupportProposition::AnyFreshMatchingTopic,
        Some(s(1, 50)),
        &ing_6g,
    ));
    assert_eq!(d_any.stage, DriveStage::Active);
    assert_eq!(d_any.output, DriveOutputKind::UnconfirmedHold);
    assert_eq!(
        combine_drive_decisions(&[d_any]).recommended_kind,
        ProposalKind::Sleep
    );

    let prot_obs = |src: u64| {
        make_record(
            ObservationKey {
                source_id: src,
                cause_id: src,
                observation_id: src,
            },
            TARGET_VOL,
            s(1, 50),
            s(1, 58),
            Fact::ProtectedOriginalIntact(false),
            default_provenance(ValueUnit::Boolean, Some(src), true),
            receipt(1, src, src, src),
        )
    };
    let ing_prot = ingest_observations(&[prot_obs(1), prot_obs(2)]);
    let d_prot = evaluate_drive(drive_input(
        Drive::Responsibility,
        FactTopic::ProtectedOriginal,
        SupportProposition::ProtectedOriginalViolated,
        Some(s(1, 50)),
        &ing_prot,
    ));
    assert_eq!(d_prot.stage, DriveStage::Active);
    assert_eq!(d_prot.output, DriveOutputKind::UnconfirmedHold);
    assert_eq!(
        combine_drive_decisions(&[d_prot]).recommended_kind,
        ProposalKind::Sleep
    );

    // Item 13 (E7b): PredictedShortfall checks now <= at < deadline and bytes > 0.
    let sched_obs = |at_sec: u64, bytes: u64| {
        make_record(
            ObservationKey {
                source_id: 1,
                cause_id: 1,
                observation_id: 1,
            },
            TARGET_VOL,
            s(1, 50),
            s(1, 58),
            Fact::ScheduledConsumption {
                at: s(1, at_sec),
                bytes,
            },
            default_provenance(ValueUnit::Bytes, Some(1), false),
            receipt(1, 1, 1, 1),
        )
    };
    let ing_after = ingest_observations(&[sched_obs(999, CONSUMPTION_2G)]);
    let d_after = evaluate_drive(drive_input(
        Drive::Prevention,
        FactTopic::ScheduledConsumption,
        SupportProposition::PredictedShortfall {
            free_bytes: FREE_6G,
            required_bytes: REQUIRED_5G,
        },
        Some(s(1, 50)),
        &ing_after,
    ));
    assert_eq!(d_after.stage, DriveStage::None);
    assert_eq!(d_after.reason, StageReason::NoSupport);

    let ing_zero = ingest_observations(&[sched_obs(55, 0)]);
    let d_zero = evaluate_drive(drive_input(
        Drive::Prevention,
        FactTopic::ScheduledConsumption,
        SupportProposition::PredictedShortfall {
            free_bytes: FREE_3G,
            required_bytes: REQUIRED_5G,
        },
        Some(s(1, 50)),
        &ing_zero,
    ));
    assert_eq!(d_zero.stage, DriveStage::None);
    assert_eq!(d_zero.reason, StageReason::NoSupport);

    let ing_past = ingest_observations(&[sched_obs(45, CONSUMPTION_2G)]);
    let d_past = evaluate_drive(drive_input(
        Drive::Prevention,
        FactTopic::ScheduledConsumption,
        SupportProposition::PredictedShortfall {
            free_bytes: FREE_6G,
            required_bytes: REQUIRED_5G,
        },
        Some(s(1, 50)),
        &ing_past,
    ));
    assert_eq!(d_past.stage, DriveStage::None);
    assert_eq!(d_past.reason, StageReason::NoSupport);

    // Item 14 (P10, A2, F9): mixed direct + prediction ImminentDirect uses Fact and direct keys only.
    let direct_rec = free_obs(1, 1, 1, 50, FREE_3G, Some(1), 1);
    let mut pred_prov = default_provenance(ValueUnit::Bytes, Some(2), false);
    pred_prov.is_prediction = true;
    let pred_rec = make_record(
        ObservationKey {
            source_id: 2,
            cause_id: 2,
            observation_id: 2,
        },
        TARGET_VOL,
        s(1, 50),
        s(1, 59),
        Fact::FreeBytes(FREE_3G),
        pred_prov,
        receipt(1, 2, 2, 2),
    );
    let ing_mixed = ingest_observations(&[direct_rec, pred_rec]);
    let d_imm = evaluate_drive(drive_input(
        Drive::Prevention,
        FactTopic::FreeSpace,
        prop_short,
        Some(s(1, 50)),
        &ing_mixed,
    ));
    assert_eq!(d_imm.reason, StageReason::ImminentDirect);
    assert_eq!(d_imm.independent_support, 1);
    assert_eq!(d_imm.supporting_keys.len(), 1);
    let sig_imm = d_imm.signal.unwrap();
    assert_eq!(sig_imm.id.evidence_kind, EvidenceKind::Fact);
    assert_eq!(sig_imm.id.observation_keys, d_imm.supporting_keys);
    assert_eq!(sig_imm.content.valid_until, Some(s(1, 58)));

    // Item 16 (P11): PreviousDriveState binding prevents cross-drive continuity leakage.
    let ing_one = ingest_observations(&[free_obs(1, 1, 1, 50, FREE_3G, Some(1), 1)]);
    let cross_drive = drive_input(
        Drive::Responsibility,
        FactTopic::FreeSpace,
        prop_short,
        Some(s(1, 50)),
        &ing_one,
    );
    let bad_bindings = [
        None,
        Some(DriveContinuityKey {
            outcome_key: OUTCOME_K,
            drive: Drive::Prevention,
            target: TARGET_VOL,
            proposition: prop_short,
        }),
        Some(DriveContinuityKey {
            outcome_key: OutcomeKey {
                outcome_id: 999,
                ..OUTCOME_K
            },
            drive: Drive::Responsibility,
            target: TARGET_VOL,
            proposition: prop_short,
        }),
        Some(DriveContinuityKey {
            outcome_key: OUTCOME_K,
            drive: Drive::Responsibility,
            target: Target {
                id: TARGET_VOL.id,
                generation: 2,
            },
            proposition: prop_short,
        }),
        Some(DriveContinuityKey {
            outcome_key: OUTCOME_K,
            drive: Drive::Responsibility,
            target: TARGET_VOL,
            proposition: SupportProposition::AnyFreshMatchingTopic,
        }),
    ];
    for binding in bad_bindings {
        let mut mismatch = cross_drive.clone();
        mismatch.previous = PreviousDriveState {
            binding,
            stage: DriveStage::Active,
            valid_interval: Some(ValidityInterval {
                boot_id: 1,
                start_ms: 40_000,
                end_ms: 58_000,
            }),
        };
        let dec = evaluate_drive(mismatch);
        assert_eq!(dec.stage, DriveStage::Clue);
        assert_eq!(dec.reason, StageReason::SingleClue);
    }

    // Item 17 (P4, A6): combine_drive_decisions enforces hard stops, conflict, withdrawal,
    // cross-outcome mixing, and separates benign NoSupport from blockers.
    let ing_dual = ingest_observations(&[
        free_obs(1, 1, 1, 50, FREE_3G, Some(1), 1),
        free_obs(2, 2, 2, 50, FREE_3G, Some(2), 2),
    ]);
    let active_prev = evaluate_drive(drive_input(
        Drive::Prevention,
        FactTopic::FreeSpace,
        prop_short,
        Some(s(1, 50)),
        &ing_dual,
    ));
    assert_eq!(active_prev.stage, DriveStage::Active);

    let mut cur_in = drive_input(
        Drive::Curiosity,
        FactTopic::FreeSpace,
        prop_short,
        Some(s(1, 50)),
        &ing_dual,
    );
    cur_in.gate = DriveGate::DivergingChoices {
        choices_diverge: true,
        observation_permitted: true,
    };
    let cur_obs_dec = evaluate_drive(cur_in);
    assert!(cur_obs_dec.may_observe);

    let mut stopped_in = drive_input(
        Drive::Responsibility,
        FactTopic::FreeSpace,
        prop_short,
        Some(s(1, 50)),
        &ing_dual,
    );
    stopped_in.control_state = ControlState::Stopped;
    let stopped_dec = evaluate_drive(stopped_in);
    let c_stop = combine_drive_decisions(&[active_prev.clone(), cur_obs_dec.clone(), stopped_dec]);
    assert_eq!(c_stop.recommended_kind, ProposalKind::Sleep);
    assert!(c_stop.ensure_space_drives.is_empty());
    assert!(c_stop.has_blocker_or_conflict);

    let clock_invalid_dec = evaluate_drive(drive_input(
        Drive::Responsibility,
        FactTopic::FreeSpace,
        prop_short,
        None,
        &ing_dual,
    ));
    let c_clk = combine_drive_decisions(&[cur_obs_dec.clone(), clock_invalid_dec]);
    assert_eq!(c_clk.recommended_kind, ProposalKind::Sleep);
    assert!(c_clk.has_blocker_or_conflict);

    let deadline_dec = evaluate_drive(drive_input(
        Drive::Responsibility,
        FactTopic::FreeSpace,
        prop_short,
        Some(s(1, 60)),
        &ing_dual,
    ));
    let c_dl = combine_drive_decisions(&[cur_obs_dec.clone(), deadline_dec]);
    assert_eq!(c_dl.recommended_kind, ProposalKind::Sleep);
    assert!(c_dl.has_blocker_or_conflict);

    let mut withdrawn_in = drive_input(
        Drive::Responsibility,
        FactTopic::FreeSpace,
        prop_short,
        Some(s(1, 50)),
        &ing_dual,
    );
    withdrawn_in.withdrawal = Some(WithdrawalReason::PurposeWithdrawn);
    let withdrawn_dec = evaluate_drive(withdrawn_in);
    let c_wd = combine_drive_decisions(&[active_prev.clone(), cur_obs_dec, withdrawn_dec]);
    assert_eq!(c_wd.recommended_kind, ProposalKind::Sleep);
    assert!(c_wd.has_withdrawal);
    assert!(c_wd.has_unconfirmed_or_conflict);

    let ing_conf = ingest_observations(&[
        free_obs(1, 1, 1, 50, FREE_3G, Some(1), 1),
        free_obs(2, 2, 2, 50, FREE_6G, Some(2), 2),
    ]);
    let conf_dec = evaluate_drive(drive_input(
        Drive::Responsibility,
        FactTopic::FreeSpace,
        prop_short,
        Some(s(1, 50)),
        &ing_conf,
    ));
    let c_conf = combine_drive_decisions(&[active_prev.clone(), conf_dec]);
    assert_eq!(c_conf.recommended_kind, ProposalKind::Sleep);
    assert!(c_conf.ensure_space_drives.is_empty());
    assert!(c_conf.has_blocker_or_conflict);

    let mut other_outcome_in = drive_input(
        Drive::Responsibility,
        FactTopic::FreeSpace,
        prop_short,
        Some(s(1, 50)),
        &ing_dual,
    );
    other_outcome_in.outcome_key = OutcomeKey {
        outcome_id: 999,
        ..OUTCOME_K
    };
    let other_outcome_dec = evaluate_drive(other_outcome_in);
    let c_mixed = combine_drive_decisions(&[active_prev.clone(), other_outcome_dec]);
    assert_eq!(c_mixed.recommended_kind, ProposalKind::Sleep);
    assert!(c_mixed.has_blocker_or_conflict);

    let no_support_dec = evaluate_drive(drive_input(
        Drive::Responsibility,
        FactTopic::ScheduledConsumption,
        SupportProposition::PredictedShortfall {
            free_bytes: FREE_6G,
            required_bytes: REQUIRED_5G,
        },
        Some(s(1, 50)),
        &ing_dual,
    ));
    let c_ns = combine_drive_decisions(&[active_prev, no_support_dec]);
    assert_eq!(c_ns.recommended_kind, ProposalKind::EnsureSpace);
    assert!(c_ns.has_no_support);
    assert!(!c_ns.has_blocker_or_conflict);
    assert!(!c_ns.has_withdrawal);
}

#[test]
fn r2_group_d_signal_key_canonicalization_and_proposal_hardening() {
    // Item 18 (P12, F11): unsorted and duplicate observation_keys canonicalize before lookup.
    let k1 = CanonicalObservationKey {
        source_id: 1,
        cause_id: 10,
        observation_id: 1,
    };
    let k2 = CanonicalObservationKey {
        source_id: 2,
        cause_id: 20,
        observation_id: 2,
    };
    let base_id = SignalIdentity {
        outcome_key: OUTCOME_K,
        drive: Drive::Responsibility,
        evidence_kind: EvidenceKind::Fact,
        stage: DriveStage::Active,
        reason: StageReason::IndependentDual,
        purpose_version: 1,
        policy_version: 1,
        rule_version: 1,
        observation_keys: vec![k1, k2],
    };
    let s_a = Signal {
        id: base_id.clone(),
        content: SignalContent {
            target: TARGET_VOL,
            valid_until: Some(s(1, 58)),
            independent_support: 2,
            fact_snapshot: Some(Fact::FreeBytes(FREE_3G)),
        },
    };
    let s_b_conflict = Signal {
        id: SignalIdentity {
            observation_keys: vec![k2, k1],
            ..base_id.clone()
        },
        content: SignalContent {
            fact_snapshot: Some(Fact::FreeBytes(FREE_6G)),
            ..s_a.content.clone()
        },
    };
    let coll = register_signals(&[s_a.clone(), s_b_conflict]);
    assert!(coll.accepted.is_empty());
    assert_eq!(coll.quarantined.len(), 1);
    assert_eq!(
        coll.quarantined.get(&base_id).unwrap().reason,
        SignalQuarantineReason::ContentCollision
    );

    let s_c_same = Signal {
        id: SignalIdentity {
            observation_keys: vec![k2, k1, k2],
            ..base_id
        },
        content: s_a.content.clone(),
    };
    let s_d_same = Signal {
        id: SignalIdentity {
            observation_keys: vec![k2, k1],
            ..s_a.id.clone()
        },
        content: s_a.content.clone(),
    };
    let dedup = register_signals(&[s_a, s_c_same, s_d_same]);
    assert_eq!(dedup.accepted.len(), 1);
    assert_eq!(dedup.deduplicated_count, 2);
    assert!(dedup.quarantined.is_empty());

    // Item 19 (P9, C1, C2): inline conflicting duplicate bodies, invalid intervals, and stale/missing now.
    let obs_3g = Observation {
        key: ObservationKey {
            source_id: 1,
            cause_id: 1,
            observation_id: 42,
        },
        target: TARGET_VOL,
        observed_at: s(1, 50),
        valid_until: s(1, 58),
        fact: Fact::FreeBytes(FREE_3G),
    };
    let obs_6g = Observation {
        fact: Fact::FreeBytes(FREE_6G),
        ..obs_3g
    };
    let env = ProposalEnvelope {
        proposal: Proposal {
            kind: ProposalKind::EnsureSpace,
            candidate_id: 7,
            observation_ids: vec![42],
        },
        extra_field_keys: Vec::new(),
    };
    let allowed = [ProposalKind::EnsureSpace, ProposalKind::Sleep];
    let make_in = |observations: Vec<Observation>| InferenceInput {
        scope: Scope {
            purpose_id: 10,
            evaluation_id: 1,
            target: TARGET_VOL,
            basis_version: 1,
            lineage: vec![obs_3g.key],
            control_sequence: 1,
        },
        candidate_id: 7,
        observations,
    };

    assert_eq!(
        validate_proposal(
            &env,
            &make_in(vec![obs_3g, obs_6g]),
            &allowed,
            &BTreeSet::new(),
            Some(s(1, 50)),
        )
        .unwrap_err()
        .reason,
        ProposalRejectionReason::ConflictingObservationBody
    );

    let bad_boot_interval = Observation {
        valid_until: s(2, 40),
        ..obs_3g
    };
    assert_eq!(
        validate_proposal(
            &env,
            &make_in(vec![bad_boot_interval]),
            &allowed,
            &BTreeSet::new(),
            Some(s(1, 50)),
        )
        .unwrap_err()
        .reason,
        ProposalRejectionReason::InvalidObservationValidity
    );

    let empty_interval = Observation {
        valid_until: s(1, 50),
        ..obs_3g
    };
    assert_eq!(
        validate_proposal(
            &env,
            &make_in(vec![empty_interval]),
            &allowed,
            &BTreeSet::new(),
            Some(s(1, 50)),
        )
        .unwrap_err()
        .reason,
        ProposalRejectionReason::InvalidObservationValidity
    );

    for bad_now in [None, Some(s(2, 52)), Some(s(1, 49)), Some(s(1, 58))] {
        assert_eq!(
            validate_proposal(
                &env,
                &make_in(vec![obs_3g]),
                &allowed,
                &BTreeSet::new(),
                bad_now,
            )
            .unwrap_err()
            .reason,
            ProposalRejectionReason::StaleObservation
        );
    }
}

#[test]
fn r3_counter_consistency_zero_delta_rebind_settle_overflow_and_proposal_checks() {
    let config = WindowConfig {
        reserved_emergency_budget: Budget {
            tokens: 100,
            ..Budget::default()
        },
        ..fixture_config(2)
    };
    let eval_id = EvaluationId {
        purpose_id: OUTCOME_K.purpose_id,
        evaluation_id: 77,
    };
    let healthy_pool = budget_pool(100_000, 0, 0, config.reserved_emergency_budget);
    let overdrawn_pool = BudgetPool {
        total: all_budget(10),
        used: all_budget(11),
        pending_reserved: Budget::default(),
        protected_emergency: Budget::default(),
    };
    let one_eval = Budget {
        evaluations: 1,
        ..Budget::default()
    };
    let req_p1 = EvalRequest {
        eval_id,
        outcome_key: Some(OUTCOME_K),
        priority: Priority::P1Urgent,
        request_budget: one_eval,
        is_exploration: false,
        permitted: true,
        control_state: ControlState::Running,
        now: Some(s(1, 50)),
    };

    // 1. Inconsistent counter snapshots rejected with Error::Budget.
    for (outcome_evals_used, emergency_evals_used) in [(11, 0), (13, 0), (1, 2)] {
        let bad_snap = EvalUsageSnapshot {
            purpose_budget: Some(healthy_pool),
            outcome_budget: Some(healthy_pool),
            outcome_evals_used,
            emergency_evals_used,
            explorations_used: 0,
            backoff_until: None,
            existing_eval_ids: BTreeMap::new(),
            counter_key: Some(OUTCOME_K.logical_counter_key()),
        };
        assert_eq!(
            admit_evaluation(&req_p1, Some(&config), &bad_snap),
            Err(Error::Budget),
            "expected inconsistent ({outcome_evals_used}, {emergency_evals_used}) to fail"
        );
    }

    // 2. Zero-delta ContinueExisting rejects overdrawn purpose_budget or outcome_budget.
    let existing_bound = BTreeMap::from([(
        eval_id,
        ExistingEvalRecord {
            outcome_key: Some(OUTCOME_K),
            priority: Priority::P3Improvement,
        },
    )]);
    let zero_cont_req = EvalRequest {
        priority: Priority::P3Improvement,
        request_budget: Budget::default(),
        ..req_p1.clone()
    };
    let snap_bad_purpose = EvalUsageSnapshot {
        purpose_budget: Some(overdrawn_pool),
        outcome_budget: Some(healthy_pool),
        outcome_evals_used: 1,
        emergency_evals_used: 0,
        explorations_used: 0,
        backoff_until: None,
        existing_eval_ids: existing_bound.clone(),
        counter_key: Some(OUTCOME_K.logical_counter_key()),
    };
    assert_eq!(
        admit_evaluation(&zero_cont_req, Some(&config), &snap_bad_purpose),
        Err(Error::Budget)
    );
    let snap_bad_outcome = EvalUsageSnapshot {
        purpose_budget: Some(healthy_pool),
        outcome_budget: Some(overdrawn_pool),
        ..snap_bad_purpose.clone()
    };
    assert_eq!(
        admit_evaluation(&zero_cont_req, Some(&config), &snap_bad_outcome),
        Err(Error::Budget)
    );
    let existing_pending = BTreeMap::from([(
        eval_id,
        ExistingEvalRecord {
            outcome_key: None,
            priority: Priority::P3Improvement,
        },
    )]);
    let snap_bad_pending = EvalUsageSnapshot {
        purpose_budget: Some(overdrawn_pool),
        outcome_budget: None,
        outcome_evals_used: 0,
        emergency_evals_used: 0,
        explorations_used: 0,
        backoff_until: None,
        existing_eval_ids: existing_pending,
        counter_key: None,
    };
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                outcome_key: None,
                ..zero_cont_req
            },
            Some(&config),
            &snap_bad_pending,
        ),
        Err(Error::Budget)
    );

    // 3. bind_outcome_after_entry rejects an eval_id already bound to an OutcomeKey.
    let snap_already_bound = EvalUsageSnapshot {
        purpose_budget: Some(healthy_pool),
        outcome_budget: Some(healthy_pool),
        outcome_evals_used: 1,
        emergency_evals_used: 0,
        explorations_used: 0,
        backoff_until: None,
        existing_eval_ids: existing_bound,
        counter_key: Some(OUTCOME_K.logical_counter_key()),
    };
    assert_eq!(
        bind_outcome_after_entry(
            eval_id,
            OUTCOME_K,
            Priority::P3Improvement,
            one_eval,
            Some(&config),
            &snap_already_bound,
        )
        .unwrap_err()
        .error,
        Error::Invalid
    );

    // 4. settle_evaluation reports Err(Error::Budget) on overflow across all 8 dimensions.
    let single_dim = |dim: usize, v: u64| -> Budget {
        let mut b = Budget::default();
        match dim {
            0 => b.evaluations = v,
            1 => b.observations = v,
            2 => b.time_ms = v,
            3 => b.read_bytes = v,
            4 => b.write_bytes = v,
            5 => b.tokens = v,
            6 => b.cost_units = v,
            _ => b.retries = v,
        }
        b
    };
    for dim in 0..8 {
        assert_eq!(
            settle_evaluation(
                eval_id,
                SettlementPlan::LinkedToOutcome(OUTCOME_K),
                all_budget(u64::MAX),
                single_dim(dim, u64::MAX),
                single_dim(dim, 1),
                true,
            ),
            Err(Error::Budget),
            "overflow dim {dim}"
        );
    }

    // 5. validate_proposal rejects cross-target same-key conflict and cross-boot ScheduledConsumption.
    let obs_key = ObservationKey {
        source_id: 5,
        cause_id: 50,
        observation_id: 55,
    };
    let good_obs = Observation {
        key: obs_key,
        target: TARGET_VOL,
        observed_at: s(1, 50),
        valid_until: s(1, 60),
        fact: Fact::FreeBytes(FREE_3G),
    };
    let other_target_conflict = Observation {
        target: Target {
            id: TARGET_VOL.id + 1,
            generation: 1,
        },
        fact: Fact::FreeBytes(FREE_6G),
        ..good_obs
    };
    let cross_boot_sched = Observation {
        fact: Fact::ScheduledConsumption {
            at: s(2, 55),
            bytes: 1_000,
        },
        ..good_obs
    };
    let env = ProposalEnvelope {
        proposal: Proposal {
            kind: ProposalKind::EnsureSpace,
            candidate_id: 7,
            observation_ids: vec![55],
        },
        extra_field_keys: vec![],
    };
    let allowed = [ProposalKind::EnsureSpace];
    let mk_in = |observations: Vec<Observation>| InferenceInput {
        scope: Scope {
            purpose_id: OUTCOME_K.purpose_id,
            evaluation_id: 1,
            target: TARGET_VOL,
            basis_version: 1,
            lineage: vec![obs_key],
            control_sequence: 1,
        },
        candidate_id: 7,
        observations,
    };
    assert_eq!(
        validate_proposal(
            &env,
            &mk_in(vec![good_obs, other_target_conflict]),
            &allowed,
            &BTreeSet::new(),
            Some(s(1, 50)),
        )
        .unwrap_err()
        .reason,
        ProposalRejectionReason::ConflictingObservationBody
    );
    assert_eq!(
        validate_proposal(
            &env,
            &mk_in(vec![cross_boot_sched]),
            &allowed,
            &BTreeSet::new(),
            Some(s(1, 50)),
        )
        .unwrap_err()
        .reason,
        ProposalRejectionReason::InvalidObservationValidity
    );
}

#[test]
fn r4_codex_review_pre_k_exploration_lineage_context_eval_count_and_dedup_determinism() {
    let config = WindowConfig {
        reserved_emergency_budget: Budget {
            tokens: 100,
            ..Budget::default()
        },
        ..fixture_config(2)
    };
    let eval_id = EvaluationId {
        purpose_id: OUTCOME_K.purpose_id,
        evaluation_id: 88,
    };
    let healthy_pool = budget_pool(100_000, 0, 0, config.reserved_emergency_budget);
    let base_snap = EvalUsageSnapshot {
        purpose_budget: Some(healthy_pool),
        outcome_budget: Some(healthy_pool),
        outcome_evals_used: 0,
        emergency_evals_used: 0,
        explorations_used: 0,
        backoff_until: None,
        existing_eval_ids: BTreeMap::new(),
        counter_key: Some(OUTCOME_K.logical_counter_key()),
    };

    // 1. P1 (Evaluation budget): pre-K exploration is disallowed; rule evaluation only before K is bound.
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                eval_id,
                outcome_key: None,
                priority: Priority::P4Exploration,
                request_budget: one_eval_budget(),
                is_exploration: true,
                permitted: true,
                control_state: ControlState::Running,
                now: Some(s(1, 50)),
            },
            Some(&config),
            &base_snap,
        ),
        Err(Error::Invalid)
    );
    let pending_existing = BTreeMap::from([(
        eval_id,
        ExistingEvalRecord {
            outcome_key: None,
            priority: Priority::P3Improvement,
        },
    )]);
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                eval_id,
                outcome_key: None,
                priority: Priority::P3Improvement,
                request_budget: Budget::default(),
                is_exploration: true,
                permitted: true,
                control_state: ControlState::Running,
                now: Some(s(1, 50)),
            },
            Some(&config),
            &EvalUsageSnapshot {
                existing_eval_ids: pending_existing,
                outcome_budget: None,
                counter_key: None,
                ..base_snap.clone()
            },
        ),
        Err(Error::Invalid)
    );

    // Pre-K rule eval -> late bind -> post-bind exploration checks BOTH purpose and outcome pools (even zero-delta).
    let pending_ok = admit_evaluation(
        &EvalRequest {
            eval_id,
            outcome_key: None,
            priority: Priority::P3Improvement,
            request_budget: one_eval_budget(),
            is_exploration: false,
            permitted: true,
            control_state: ControlState::Running,
            now: Some(s(1, 50)),
        },
        Some(&config),
        &EvalUsageSnapshot {
            outcome_budget: None,
            counter_key: None,
            ..base_snap.clone()
        },
    )
    .expect("pre-K rule evaluation succeeds");
    assert!(matches!(
        pending_ok,
        EvalAdmission::AdmittedPendingOutcome { .. }
    ));

    let bound_ok = bind_outcome_after_entry(
        eval_id,
        OUTCOME_K,
        Priority::P3Improvement,
        one_eval_budget(),
        Some(&config),
        &base_snap,
    )
    .expect("late bind within K ordinary limit succeeds");
    assert!(!bound_ok.uses_emergency_reserve);

    let full_k_snap = EvalUsageSnapshot {
        outcome_evals_used: config.max_evaluations - config.reserved_emergency_evaluations,
        ..base_snap.clone()
    };
    let late_rej = bind_outcome_after_entry(
        eval_id,
        OUTCOME_K,
        Priority::P1Urgent,
        one_eval_budget(),
        Some(&config),
        &full_k_snap,
    )
    .unwrap_err();
    assert_eq!(late_rej.error, Error::Budget);
    assert_eq!(late_rej.outcome_evals_delta, 0);
    assert!(!late_rej.emergency_reserve_touched);

    let bound_existing = BTreeMap::from([(
        eval_id,
        ExistingEvalRecord {
            outcome_key: Some(OUTCOME_K),
            priority: Priority::P3Improvement,
        },
    )]);
    let exhausted_ordinary_pool = BudgetPool {
        total: Budget {
            tokens: 100,
            ..all_budget(1_000)
        },
        used: Budget {
            tokens: 10,
            ..Budget::default()
        },
        pending_reserved: Budget::default(),
        protected_emergency: Budget {
            tokens: 100,
            ..Budget::default()
        },
    };
    let exp_req = EvalRequest {
        eval_id,
        outcome_key: Some(OUTCOME_K),
        priority: Priority::P3Improvement,
        request_budget: Budget::default(),
        is_exploration: true,
        permitted: true,
        control_state: ControlState::Running,
        now: Some(s(1, 50)),
    };
    assert_eq!(
        admit_evaluation(
            &exp_req,
            Some(&config),
            &EvalUsageSnapshot {
                purpose_budget: Some(exhausted_ordinary_pool),
                outcome_budget: Some(healthy_pool),
                outcome_evals_used: 1,
                existing_eval_ids: bound_existing.clone(),
                ..base_snap.clone()
            },
        ),
        Err(Error::Budget)
    );
    assert_eq!(
        admit_evaluation(
            &exp_req,
            Some(&config),
            &EvalUsageSnapshot {
                purpose_budget: Some(healthy_pool),
                outcome_budget: Some(exhausted_ordinary_pool),
                outcome_evals_used: 1,
                existing_eval_ids: bound_existing.clone(),
                ..base_snap.clone()
            },
        ),
        Err(Error::Budget)
    );
    assert!(matches!(
        admit_evaluation(
            &exp_req,
            Some(&config),
            &EvalUsageSnapshot {
                purpose_budget: Some(healthy_pool),
                outcome_budget: Some(healthy_pool),
                outcome_evals_used: 1,
                existing_eval_ids: bound_existing.clone(),
                ..base_snap.clone()
            },
        ),
        Ok(EvalAdmission::ContinueExisting {
            new_evaluation_count: 0,
            new_explorations_used: 1,
            ..
        })
    ));
    assert_eq!(
        admit_evaluation(
            &exp_req,
            Some(&config),
            &EvalUsageSnapshot {
                purpose_budget: Some(healthy_pool),
                outcome_budget: Some(healthy_pool),
                outcome_evals_used: 1,
                explorations_used: config.max_explorations,
                existing_eval_ids: bound_existing.clone(),
                ..base_snap.clone()
            },
        ),
        Err(Error::Budget)
    );
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                eval_id: EvaluationId {
                    purpose_id: OUTCOME_K.purpose_id,
                    evaluation_id: 89,
                },
                outcome_key: Some(OUTCOME_K),
                priority: Priority::P3Improvement,
                request_budget: one_eval_budget(),
                is_exploration: false,
                permitted: true,
                control_state: ControlState::Running,
                now: Some(s(1, 50)),
            },
            Some(&config),
            &full_k_snap,
        ),
        Err(Error::Budget)
    );

    // 2. P1 (Independence): intermediate lineage dropped by per-source latest or expiry still links X and Y -> Clue(1).
    let root_r = CanonicalObservationKey {
        source_id: 9,
        cause_id: 90,
        observation_id: 1,
    };
    let mut mid_superseded = free_obs(3, 30, 1, 10, FREE_6G, Some(3), 1);
    mid_superseded.delivery.body.valid_until = s(1, 80);
    mid_superseded.provenance.lineage = vec![root_r];
    let mid_key = CanonicalObservationKey::from(mid_superseded.delivery.body.key);
    let mut mid_newer = free_obs(3, 31, 2, 50, FREE_3G, Some(3), 1);
    mid_newer.provenance.lineage = vec![root_r];
    let mut obs_x = free_obs(1, 10, 1, 50, FREE_3G, Some(1), 1);
    obs_x.provenance.lineage = vec![mid_key];
    let mut obs_y = free_obs(2, 20, 1, 50, FREE_3G, Some(2), 1);
    obs_y.provenance.lineage = vec![root_r];
    let ing_sup = ingest_observations(&[mid_superseded, mid_newer, obs_x.clone(), obs_y.clone()]);
    assert!(matches!(
        resolve_latest_fact(
            &ing_sup,
            TARGET_VOL,
            FactTopic::FreeSpace,
            Some(s(1, 50)),
            None,
            Some(1),
        ),
        FactResolution::Agreed {
            independent_support: 1,
            ..
        }
    ));
    let dec_sup = evaluate_drive(DriveEvalInput {
        outcome_key: OUTCOME_K,
        drive: Drive::Responsibility,
        target: TARGET_VOL,
        fact_topic: FactTopic::FreeSpace,
        proposition: SupportProposition::CurrentShortfall {
            required_bytes: REQUIRED_5G,
        },
        ingestion: &ing_sup,
        now: Some(s(1, 50)),
        last_clock: None,
        last_processed_at: None,
        expected_clock_id: Some(1),
        window: WorkWindow {
            boot_id: 1,
            start_ms: 0,
            deadline_ms: 100_000,
            emergency_window_ms: 10_000,
        },
        control_state: ControlState::Running,
        withdrawal: None,
        gate: DriveGate::Standard,
        previous: PreviousDriveState {
            stage: DriveStage::None,
            valid_interval: None,
            binding: None,
        },
        purpose_version: 1,
        policy_version: 1,
        rule_version: 1,
    });
    assert_eq!(dec_sup.stage, DriveStage::Clue);
    assert_eq!(dec_sup.independent_support, 1);

    // Same check when the intermediate observation is expired AND in is_imminent_direct.
    let mut mid_expired = free_obs(4, 40, 1, 10, FREE_6G, Some(4), 1);
    mid_expired.delivery.body.valid_until = s(1, 20);
    mid_expired.provenance.lineage = vec![root_r];
    let mut obs_x2 = free_obs(1, 11, 1, 50, FREE_3G, Some(1), 1);
    obs_x2.provenance.lineage = vec![CanonicalObservationKey::from(mid_expired.delivery.body.key)];
    let ing_exp = ingest_observations(&[mid_expired, obs_x2, obs_y]);
    let dec_imm = evaluate_drive(DriveEvalInput {
        outcome_key: OUTCOME_K,
        drive: Drive::Prevention,
        target: TARGET_VOL,
        fact_topic: FactTopic::FreeSpace,
        proposition: SupportProposition::CurrentShortfall {
            required_bytes: REQUIRED_5G,
        },
        ingestion: &ing_exp,
        now: Some(s(1, 50)),
        last_clock: None,
        last_processed_at: None,
        expected_clock_id: Some(1),
        window: WorkWindow {
            boot_id: 1,
            start_ms: 0,
            deadline_ms: 55_000,
            emergency_window_ms: 10_000,
        },
        control_state: ControlState::Running,
        withdrawal: None,
        gate: DriveGate::Standard,
        previous: PreviousDriveState {
            stage: DriveStage::None,
            valid_interval: None,
            binding: None,
        },
        purpose_version: 1,
        policy_version: 1,
        rule_version: 1,
    });
    assert_eq!(dec_imm.stage, DriveStage::Active);
    assert_eq!(dec_imm.reason, StageReason::ImminentDirect);
    assert_eq!(dec_imm.independent_support, 1);

    // 3. P2 (Evaluation count): fresh admit and late bind require exactly 1 evaluation; continuation requires 0.
    let two_evals = Budget {
        evaluations: 2,
        ..Budget::default()
    };
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                eval_id,
                outcome_key: Some(OUTCOME_K),
                priority: Priority::P3Improvement,
                request_budget: two_evals,
                is_exploration: false,
                permitted: true,
                control_state: ControlState::Running,
                now: Some(s(1, 50)),
            },
            Some(&config),
            &base_snap,
        ),
        Err(Error::Invalid)
    );
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                eval_id,
                outcome_key: None,
                priority: Priority::P3Improvement,
                request_budget: two_evals,
                is_exploration: false,
                permitted: true,
                control_state: ControlState::Running,
                now: Some(s(1, 50)),
            },
            Some(&config),
            &base_snap,
        ),
        Err(Error::Invalid)
    );
    assert_eq!(
        bind_outcome_after_entry(
            eval_id,
            OUTCOME_K,
            Priority::P3Improvement,
            two_evals,
            Some(&config),
            &base_snap,
        )
        .unwrap_err()
        .error,
        Error::Invalid
    );
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                request_budget: one_eval_budget(),
                is_exploration: false,
                ..exp_req.clone()
            },
            Some(&config),
            &EvalUsageSnapshot {
                outcome_evals_used: 1,
                existing_eval_ids: bound_existing.clone(),
                ..base_snap.clone()
            },
        ),
        Err(Error::Invalid)
    );
    assert!(matches!(
        admit_evaluation(
            &EvalRequest {
                request_budget: Budget::default(),
                is_exploration: false,
                ..exp_req
            },
            Some(&config),
            &EvalUsageSnapshot {
                outcome_evals_used: 1,
                existing_eval_ids: bound_existing,
                ..base_snap.clone()
            },
        ),
        Ok(EvalAdmission::ContinueExisting {
            new_evaluation_count: 0,
            ..
        })
    ));

    // 4. Low (Determinism): deduplicated_count is permutation-invariant across conflicting same-key batches.
    let a = free_obs(7, 70, 1, 50, FREE_3G, Some(7), 1);
    let b = free_obs(7, 70, 1, 50, FREE_6G, Some(7), 1);
    let r_aab = ingest_observations(&[a.clone(), a.clone(), b.clone()]);
    let r_aba = ingest_observations(&[a.clone(), b.clone(), a.clone()]);
    let r_baa = ingest_observations(&[b, a.clone(), a]);
    assert_eq!(r_aab, r_aba);
    assert_eq!(r_aba, r_baa);
    assert_eq!(r_aab.deduplicated_count, 0);

    // 5. Contract consistency: reserved_emergency_evaluations == 0 requires empty reserved_emergency_budget.
    let bad_reserve_cfg = WindowConfig {
        reserved_emergency_evaluations: 0,
        reserved_emergency_budget: Budget {
            tokens: 100,
            ..Budget::default()
        },
        ..config
    };
    assert_eq!(
        admit_evaluation(
            &EvalRequest {
                eval_id,
                outcome_key: Some(OUTCOME_K),
                priority: Priority::P3Improvement,
                request_budget: one_eval_budget(),
                is_exploration: false,
                permitted: true,
                control_state: ControlState::Running,
                now: Some(s(1, 50)),
            },
            Some(&bad_reserve_cfg),
            &base_snap,
        ),
        Err(Error::Budget)
    );
}
