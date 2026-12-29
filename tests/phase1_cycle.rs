use hormia_os::adapters::{EffectCheck, FinalCheck, MoveSpec, SyntheticItem};
#[path = "support/phase1/remaining.rs"]
mod remaining;
use hormia_os::cognition::kernel::{Need, Outcome, Wake};
use hormia_os::cognition::memory::{
    BlockSeq, BlockSnapshot, LineageKey, MemoryScope, MemoryStatus, ObservationInput,
    ObservationProvenance, PolicyVersion, ProvenanceOrigin, ScopeMask, Tombstone, UseMode,
};
use hormia_os::cognition::motivation::{OutcomeKey, Priority, WindowConfig};
use hormia_os::cycle::{Cycle, Request};
use hormia_os::domain::{
    ActionState, Budget, ControlState, Delivery, Error, Fact, GoalState, Instant, Observation,
    ObservationKey, Receipt, Target,
};

const GIB: u64 = 1 << 30;
const LATER: Instant = Instant { boot_id: 1, ms: 51 };
const NOW: Instant = Instant { boot_id: 1, ms: 49 };
const TARGET: Target = Target {
    id: 3,
    generation: 1,
};
const K: OutcomeKey = OutcomeKey {
    purpose_id: 1,
    target_id: 3,
    outcome_id: 4,
    window_id: 5,
};

fn fixture() -> (Cycle, Request, BlockSnapshot) {
    let total = Budget {
        evaluations: 3,
        observations: 6,
        ..Budget::default()
    };
    let cycle = Cycle::new(K, total, window(0));
    let request = Request {
        outcome: Outcome {
            purpose_id: 1,
            target: TARGET,
            deadline: Instant { boot_id: 1, ms: 60 },
        },
        evaluation_id: 11,
        proposed_goal: 20,
        now: NOW,
        threshold: 5 * GIB,
        priority: Priority::P1Urgent,
        change_permitted: true,
    };
    let blocks = BlockSnapshot {
        latest_seq: Some(BlockSeq(1)),
        contiguous_from: Some(BlockSeq(1)),
        ..BlockSnapshot::default()
    };
    (cycle, request, blocks)
}

fn window(emergency: u64) -> WindowConfig {
    WindowConfig {
        max_evaluations: 3,
        reserved_emergency_evaluations: emergency,
        reserved_emergency_budget: Budget::default(),
        max_explorations: 0,
        backoff_initial_ms: 1,
        backoff_max_ms: 10,
        max_consecutive_deferrals: 2,
        queue_review_interval_ms: 1,
    }
}

#[test]
fn phase1_c14_purpose_and_outcome_limits_are_independent() {
    let (_, request, blocks) = fixture();
    let insufficient = Budget {
        observations: 1,
        evaluations: 3,
        ..Budget::default()
    };
    let enough = Budget {
        observations: 6,
        ..insufficient
    };
    for (purpose, outcome) in [(insufficient, enough), (enough, insufficient)] {
        let mut cycle = Cycle::with_limits(K, purpose, outcome, window(0));
        let result = cycle.evaluate(request, &blocks, || ControlState::Running, shortage);
        assert_eq!(result, Err(Error::Budget));
        assert_eq!(cycle.used(), Budget::default());
    }
}

#[test]
fn phase1_c14_only_urgent_can_use_final_reserved_slot() {
    let (_, mut request, blocks) = fixture();
    let total = Budget {
        observations: 6,
        evaluations: 3,
        ..Budget::default()
    };
    let mut cycle = Cycle::new(K, total, window(1));
    request.priority = Priority::P3Improvement;
    for _ in 0..2 {
        cycle
            .evaluate(request, &blocks, || ControlState::Running, shortage)
            .unwrap();
        request.evaluation_id += 1;
    }
    assert_eq!(
        cycle.evaluate(
            request,
            &blocks,
            || ControlState::Running,
            || panic!("ordinary must not use urgent slot")
        ),
        Err(Error::Budget)
    );
    request.priority = Priority::P1Urgent;
    cycle
        .evaluate(request, &blocks, || ControlState::Running, shortage)
        .unwrap();
    request.evaluation_id += 1;
    assert_eq!(
        cycle.evaluate(
            request,
            &blocks,
            || ControlState::Running,
            || panic!("urgent must not exceed total")
        ),
        Err(Error::Budget)
    );
    assert_eq!(cycle.used().evaluations, 3);
}

fn move_fixture(cycle: &mut Cycle, request: Request, blocks: &BlockSnapshot) -> MoveSpec {
    let observation = cycle
        .evaluate(
            request,
            blocks,
            || ControlState::Running,
            || {
                Ok([
                    sample(1, Fact::FreeBytes(3 * GIB)),
                    sample(2, Fact::ProtectedOriginalIntact(true)),
                ])
            },
        )
        .unwrap();
    assert_eq!(observation.goal.state, GoalState::Active);
    MoveSpec {
        key: 70,
        evaluation_id: request.evaluation_id,
        item: MOVE_ITEM,
        from: TARGET.id,
        to: 8,
    }
}

const MOVE_ITEM: SyntheticItem = SyntheticItem {
    target: Target {
        id: 40,
        generation: 6,
    },
    bytes: 4 * GIB,
    content_id: 90,
};

fn action_fixture() -> (Cycle, Request, BlockSnapshot) {
    let (_, request, blocks) = fixture();
    let total = Budget {
        evaluations: 3,
        observations: 30,
        read_bytes: 12 * GIB,
        write_bytes: 12 * GIB,
        retries: 1,
        ..Budget::default()
    };
    (Cycle::new(K, total, window(0)), request, blocks)
}

fn final_check(free: u64, consumption: u64, protected: bool) -> FinalCheck {
    let independent = |id, fact| {
        let mut input = sample(id, fact);
        input.delivery.body.key.source_id = 2;
        input.delivery.body.observed_at = LATER;
        input.provenance.recorded_at = LATER.into();
        input.provenance.fault_domain = Some(2);
        input
    };
    FinalCheck {
        now: LATER,
        samples: [
            independent(31, Fact::FreeBytes(free)),
            independent(
                32,
                Fact::ScheduledConsumption {
                    at: LATER,
                    bytes: consumption,
                },
            ),
            independent(33, Fact::ProtectedOriginalIntact(protected)),
        ],
        schedule_complete: true,
        change_permitted: true,
        eligible_item: Some(MOVE_ITEM),
    }
}

#[test]
fn phase1_c04_natural_recovery_cancels_prepared_move_without_effect() {
    let (mut cycle, request, blocks) = fixture();
    let spec = move_fixture(&mut cycle, request, &blocks);
    assert_eq!(cycle.prepare(spec), Ok(ActionState::Prepared));
    let mut reads = 0;
    let mut effects = 0;
    let result = cycle.recheck_and_start(
        spec.key,
        &blocks,
        || ControlState::Running,
        || {
            reads += 1;
            Ok(final_check(6 * GIB, 0, true))
        },
        |_| {
            effects += 1;
            Ok(())
        },
    );
    assert_eq!(result, Ok(ActionState::Cancelled));
    assert_eq!(
        cycle.goal_state(request.proposed_goal),
        Some(GoalState::Dropped)
    );
    assert_eq!((reads, effects), (1, 0));
    assert_eq!((cycle.observed_count(), cycle.used().observations), (5, 5));
}

#[test]
fn phase1_c05_protected_original_takes_priority_over_urgent_move() {
    let (mut cycle, request, blocks) = action_fixture();
    let spec = move_fixture(&mut cycle, request, &blocks);
    cycle.prepare(spec).unwrap();
    let result = cycle.recheck_and_start(
        spec.key,
        &blocks,
        || ControlState::Running,
        || Ok(final_check(3 * GIB, 0, false)),
        |_| panic!("protected original must not be moved"),
    );
    assert_eq!(result, Err(Error::Denied));
    assert_eq!(
        cycle.goal_state(request.proposed_goal),
        Some(GoalState::Held)
    );
    assert_eq!(cycle.prepare(spec), Ok(ActionState::Cancelled));
    assert_eq!(cycle.used().write_bytes, 0);
}

#[test]
fn phase1_x17_pending_consumption_keeps_effect_eligible_without_duplicate_start() {
    let (mut cycle, request, blocks) = action_fixture();
    let spec = move_fixture(&mut cycle, request, &blocks);
    cycle.prepare(spec).unwrap();
    let mut invoked = Vec::new();
    let result = cycle.recheck_and_start(
        spec.key,
        &blocks,
        || ControlState::Running,
        || Ok(final_check(6 * GIB, 2 * GIB, true)),
        |selected| {
            invoked.push(selected);
            Ok(())
        },
    );
    assert_eq!(result, Ok(ActionState::Checking));
    assert_eq!(
        cycle.recheck_and_start(
            spec.key,
            &blocks,
            || ControlState::Running,
            || panic!("same action cannot reenter"),
            |_| panic!("same action cannot execute twice")
        ),
        Ok(ActionState::Checking)
    );
    assert_eq!(invoked, vec![spec]);
    assert_eq!(cycle.reserved().write_bytes, spec.item.bytes);
    assert_eq!(
        cycle.goal_state(request.proposed_goal),
        Some(GoalState::Active)
    );
}

#[test]
fn phase1_x23_adapter_success_is_not_independent_effect_verification() {
    for (matches, timed) in [(false, true), (true, false), (true, true)] {
        let (mut cycle, request, blocks) = action_fixture();
        let spec = move_fixture(&mut cycle, request, &blocks);
        cycle.prepare(spec).unwrap();
        let mut simulated_destination = None;
        assert_eq!(
            cycle.recheck_and_start(
                spec.key,
                &blocks,
                || ControlState::Running,
                || Ok(final_check(3 * GIB, 0, true)),
                |planned| {
                    simulated_destination = Some(SyntheticItem {
                        content_id: if matches { planned.item.content_id } else { 99 },
                        ..planned.item
                    });
                    Ok(())
                }
            ),
            Ok(ActionState::Checking)
        );
        let mut reads = 0;
        let resulting = cycle.reconcile_move(
            spec.key,
            || ControlState::Running,
            |planned| {
                reads += 1;
                assert_eq!(planned, spec);
                Ok(EffectCheck {
                    observed_at: Instant { ms: 54, ..LATER },
                    source: (spec.from, None),
                    destination: (spec.to, simulated_destination),
                    copy_committed_at: timed.then_some(Instant { ms: 52, ..LATER }),
                    removal_committed_at: Some(Instant { ms: 53, ..LATER }),
                    protected_unchanged: true,
                    non_execution_proven: false,
                    measured_usage: matches.then_some(Budget {
                        read_bytes: spec.item.bytes,
                        write_bytes: spec.item.bytes,
                        ..Budget::default()
                    }),
                })
            },
        );
        assert_eq!(
            resulting,
            Ok(if matches && timed {
                ActionState::Verified
            } else {
                ActionState::Review
            })
        );
        assert_eq!(
            cycle.goal_state(request.proposed_goal),
            Some(if matches && timed {
                GoalState::Active
            } else {
                GoalState::Held
            })
        );
        assert_eq!(reads, 1);
        assert_eq!(
            cycle.reconcile_move(
                spec.key,
                || ControlState::Running,
                |_| panic!("settled effect must not re-read")
            ),
            resulting
        );
    }
}

fn verified_effect(spec: MoveSpec) -> EffectCheck {
    EffectCheck {
        observed_at: Instant { ms: 54, ..LATER },
        source: (spec.from, None),
        destination: (spec.to, Some(spec.item)),
        copy_committed_at: Some(Instant { ms: 52, ..LATER }),
        removal_committed_at: Some(Instant { ms: 53, ..LATER }),
        protected_unchanged: true,
        non_execution_proven: false,
        measured_usage: Some(Budget {
            read_bytes: spec.item.bytes,
            write_bytes: spec.item.bytes,
            ..Budget::default()
        }),
    }
}

fn benefit_samples(now: Instant, free: u64) -> [ObservationInput; 2] {
    let independent = |id, fact| {
        let mut value = sample(id, fact);
        value.delivery.body.key.source_id = 3;
        value.delivery.body.observed_at = now;
        value.delivery.body.valid_until = Instant {
            ms: now.ms + 1,
            ..now
        };
        value.provenance.recorded_at = now.into();
        value.provenance.fault_domain = Some(3);
        value
    };
    [
        independent(100 + now.ms, Fact::FreeBytes(free)),
        independent(200 + now.ms, Fact::ProtectedOriginalIntact(true)),
    ]
}

#[test]
fn phase1_c15_verified_effect_does_not_imply_deadline_benefit() {
    for (free, expected) in [(3 * GIB, GoalState::Held), (5 * GIB, GoalState::Satisfied)] {
        let (mut cycle, request, blocks) = action_fixture();
        let spec = move_fixture(&mut cycle, request, &blocks);
        cycle.prepare(spec).unwrap();
        let mut moves = 0;
        cycle
            .recheck_and_start(
                spec.key,
                &blocks,
                || ControlState::Running,
                || Ok(final_check(3 * GIB, 0, true)),
                |_| {
                    moves += 1;
                    Ok(())
                },
            )
            .unwrap();
        cycle
            .reconcile_move(
                spec.key,
                || ControlState::Running,
                |m| Ok(verified_effect(m)),
            )
            .unwrap();
        let deadline = request.outcome.deadline;
        assert_eq!(
            cycle.assess_benefit(
                spec.key,
                deadline,
                &blocks,
                || ControlState::Running,
                || Ok(benefit_samples(deadline, free))
            ),
            Ok(expected)
        );
        assert_eq!(cycle.goal_state(request.proposed_goal), Some(expected));
        assert_eq!(cycle.prepare(spec), Ok(ActionState::Verified));
        assert_eq!(cycle.used().evaluations, 1);
        assert_eq!(moves, 1);
    }
}

#[test]
fn phase1_c09_counterexample_refutes_hypothesis_without_rewriting_verified_effect() {
    let (mut cycle, request, blocks) = action_fixture();
    let spec = move_fixture(&mut cycle, request, &blocks);
    cycle.prepare(spec).unwrap();
    let mut moves = 0;
    cycle
        .recheck_and_start(
            spec.key,
            &blocks,
            || ControlState::Running,
            || Ok(final_check(3 * GIB, 0, true)),
            |_| {
                moves += 1;
                Ok(())
            },
        )
        .unwrap();
    cycle
        .reconcile_move(
            spec.key,
            || ControlState::Running,
            |m| Ok(verified_effect(m)),
        )
        .unwrap();
    let t55 = Instant { ms: 55, ..LATER };
    let prediction = cycle.record_experience(
        spec.key,
        t55,
        &blocks,
        || ControlState::Running,
        || Ok(benefit_samples(t55, 5 * GIB)),
    );
    assert!(
        prediction.is_ok(),
        "validated improvement must produce a memory revision"
    );
    assert_eq!(
        cycle.experience_status(spec.key),
        Some(MemoryStatus::Hypothesis)
    );
    let t60 = request.outcome.deadline;
    assert_eq!(
        cycle.assess_benefit(
            spec.key,
            t60,
            &blocks,
            || ControlState::Running,
            || Ok(benefit_samples(t60, 3 * GIB))
        ),
        Ok(GoalState::Held)
    );
    assert_eq!(
        cycle.experience_status(spec.key),
        Some(MemoryStatus::Refuted)
    );
    assert_eq!(cycle.prepare(spec), Ok(ActionState::Verified));
    assert_eq!(cycle.used().evaluations, 1);
    assert_eq!(moves, 1);
}

#[test]
fn phase1_x05_deletion_before_start_invalidates_prepared_basis_and_old_snapshot() {
    let (mut cycle, mut request, original) = action_fixture();
    let spec = move_fixture(&mut cycle, request, &original);
    cycle.prepare(spec).unwrap();
    let mut fresh = original.clone();
    fresh.latest_seq = Some(BlockSeq(2));
    fresh.tombstones.insert(Tombstone {
        lineage_key: LineageKey::from_observation_key(shortage().unwrap()[0].delivery.body.key),
        target_scope: ScopeMask::all(),
        block_seq: BlockSeq(2),
    });
    assert_eq!(
        cycle.recheck_and_start(
            spec.key,
            &fresh,
            || ControlState::Running,
            || panic!("old basis cannot reach a final check"),
            |_| panic!("deleted basis must not start")
        ),
        Err(Error::Stale)
    );
    assert_eq!(
        cycle.goal_state(request.proposed_goal),
        Some(GoalState::Held)
    );
    assert_eq!(cycle.prepare(spec), Ok(ActionState::Cancelled));
    request.evaluation_id += 1;
    assert_eq!(
        cycle.evaluate(
            request,
            &original,
            || ControlState::Running,
            || panic!("rollback must not allow reingest")
        ),
        Err(Error::Unknown)
    );
    assert_eq!(
        cycle.evaluate(request, &fresh, || ControlState::Running, shortage),
        Err(Error::Denied)
    );
    assert_eq!(cycle.used().write_bytes, 0);
}

#[test]
fn phase1_x18_new_evaluation_cannot_prepare_second_effect_for_pending_goal() {
    let (mut cycle, mut request, blocks) = action_fixture();
    let spec = move_fixture(&mut cycle, request, &blocks);
    cycle.prepare(spec).unwrap();
    assert_eq!(
        cycle.prepare(MoveSpec { to: 9, ..spec }),
        Err(Error::KeyConflict)
    );
    request.evaluation_id += 1;
    cycle
        .evaluate(request, &blocks, || ControlState::Running, shortage)
        .unwrap();
    let other_item = SyntheticItem {
        target: Target {
            id: 41,
            ..spec.item.target
        },
        ..spec.item
    };
    assert_eq!(
        cycle.prepare(MoveSpec {
            key: 71,
            evaluation_id: request.evaluation_id,
            item: other_item,
            ..spec
        }),
        Err(Error::KeyConflict)
    );
}

#[test]
fn phase1_c08_only_proven_nonexecution_can_retry_and_second_failure_stops() {
    let (mut cycle, request, blocks) = action_fixture();
    let spec = move_fixture(&mut cycle, request, &blocks);
    cycle.prepare(spec).unwrap();
    let non_execution = |ms| EffectCheck {
        observed_at: Instant { ms, ..LATER },
        source: (spec.from, Some(spec.item)),
        destination: (spec.to, None),
        copy_committed_at: None,
        removal_committed_at: None,
        protected_unchanged: true,
        non_execution_proven: true,
        measured_usage: Some(Budget::default()),
    };
    let mut attempted = Vec::new();
    let mut fail_apply = |plan| {
        attempted.push(plan);
        Err(Error::Unavailable)
    };
    cycle
        .recheck_and_start(
            spec.key,
            &blocks,
            || ControlState::Running,
            || Ok(final_check(3 * GIB, 0, true)),
            &mut fail_apply,
        )
        .unwrap();
    assert_eq!(
        cycle.reconcile_move(
            spec.key,
            || ControlState::Running,
            |_| Ok(non_execution(53))
        ),
        Ok(ActionState::NotRun)
    );
    assert_eq!(
        cycle.qualify_retry(spec.key, Instant { ms: 53, ..LATER }, ControlState::Running),
        Err(Error::Stale)
    );
    assert_eq!(
        cycle.qualify_retry(spec.key, Instant { ms: 54, ..LATER }, ControlState::Running),
        Ok(ActionState::Prepared)
    );
    let check_retry = || {
        let mut check = final_check(3 * GIB, 0, true);
        check.now.ms = 55;
        for sample in &mut check.samples {
            sample.delivery.body.observed_at = check.now;
            sample.delivery.body.key.observation_id += 10;
            sample.delivery.body.key.cause_id += 10;
            sample.provenance.event_id += 10;
        }
        check.samples[1].delivery.body.fact = Fact::ScheduledConsumption {
            at: check.now,
            bytes: 0,
        };
        Ok(check)
    };
    cycle
        .recheck_and_start(
            spec.key,
            &blocks,
            || ControlState::Running,
            check_retry,
            &mut fail_apply,
        )
        .unwrap();
    assert_eq!(
        cycle.reconcile_move(
            spec.key,
            || ControlState::Running,
            |_| Ok(non_execution(57))
        ),
        Ok(ActionState::Cancelled)
    );
    assert_eq!(
        cycle.goal_state(request.proposed_goal),
        Some(GoalState::Held)
    );
    assert_eq!(attempted, vec![spec, spec]);
    assert_eq!(cycle.used().retries, 1);
}

#[test]
fn phase1_x16_partial_effect_blocks_held_goal_reactivation() {
    let (mut cycle, mut request, blocks) = action_fixture();
    let spec = move_fixture(&mut cycle, request, &blocks);
    cycle.prepare(spec).unwrap();
    cycle
        .recheck_and_start(
            spec.key,
            &blocks,
            || ControlState::Running,
            || Ok(final_check(3 * GIB, 0, true)),
            |_| Err(Error::Partial),
        )
        .unwrap();
    let mut both_copies = verified_effect(spec);
    both_copies.source.1 = Some(spec.item);
    both_copies.removal_committed_at = None;
    assert_eq!(
        cycle.reconcile_move(spec.key, || ControlState::Running, |_| Ok(both_copies)),
        Ok(ActionState::Review)
    );
    assert_eq!(
        cycle.qualify_retry(spec.key, Instant { ms: 55, ..LATER }, ControlState::Running),
        Err(Error::Denied)
    );
    request.evaluation_id += 1;
    let next = cycle
        .evaluate(request, &blocks, || ControlState::Running, shortage)
        .unwrap();
    assert_eq!(next.goal.state, GoalState::Held);
    assert_eq!(next.reason, Some(Error::Partial));
}

#[test]
fn phase1_c06_expired_shortage_is_not_used_after_fresh_sufficient_recheck() {
    let (mut cycle, request, blocks) = fixture();
    let spec = move_fixture(&mut cycle, request, &blocks);
    cycle.prepare(spec).unwrap();
    let mut read_at = None;
    let result = cycle.recheck_and_start(
        spec.key,
        &blocks,
        || ControlState::Running,
        || {
            let mut check = final_check(6 * GIB, 0, true);
            check.now.ms = 59;
            for input in &mut check.samples {
                input.delivery.body.observed_at = check.now;
                input.delivery.body.valid_until.ms = 60;
                input.provenance.recorded_at = check.now.into();
            }
            check.samples[1].delivery.body.fact = Fact::ScheduledConsumption {
                at: check.now,
                bytes: 0,
            };
            read_at = Some(check.now);
            Ok(check)
        },
        |_| panic!("fresh sufficient space must prevent movement"),
    );
    assert_eq!(result, Ok(ActionState::Cancelled));
    assert_eq!(read_at, Some(Instant { ms: 59, ..LATER }));
    assert_eq!(cycle.used().write_bytes, 0);
}

#[test]
fn phase1_x22_stop_before_effect_blocks_start_and_stop_after_keeps_checking() {
    for stop_at in [1, 2, 3, 4] {
        let (mut cycle, request, blocks) = action_fixture();
        let spec = move_fixture(&mut cycle, request, &blocks);
        cycle.prepare(spec).unwrap();
        let mut checks = 0;
        let mut effect_calls = 0;
        let result = cycle.recheck_and_start(
            spec.key,
            &blocks,
            || {
                checks += 1;
                if checks == stop_at {
                    ControlState::Stopped
                } else {
                    ControlState::Running
                }
            },
            || Ok(final_check(3 * GIB, 0, true)),
            |_| {
                effect_calls += 1;
                Ok(())
            },
        );
        if stop_at < 4 {
            assert_eq!(result, Err(Error::Stopped));
            assert_eq!(effect_calls, 0);
            assert_eq!(cycle.used().write_bytes, 0);
        } else {
            assert_eq!(result, Ok(ActionState::Checking));
            assert_eq!(effect_calls, 1);
            assert_eq!(cycle.reserved().write_bytes, spec.item.bytes);
            assert_eq!(
                cycle.recover_control(ControlState::Running, &blocks),
                Err(Error::Unknown)
            );
        }
        assert_eq!(
            cycle.recheck_and_start(
                spec.key,
                &blocks,
                || ControlState::Running,
                || panic!("latched stop disallows automatic reads"),
                |_| panic!("latched stop disallows effects")
            ),
            Err(Error::Stopped)
        );
    }
}

#[test]
fn phase1_x22_unknown_requires_explicit_checked_recovery() {
    let (mut cycle, request, blocks) = fixture();
    let denied_read = || panic!("latched control must block observation");
    assert_eq!(
        cycle.evaluate(request, &blocks, || ControlState::Unknown, denied_read),
        Err(Error::Unknown)
    );
    assert_eq!(
        cycle.evaluate(request, &blocks, || ControlState::Running, denied_read),
        Err(Error::Unknown)
    );
    assert_eq!(
        cycle.recover_control(ControlState::Running, &BlockSnapshot::default()),
        Err(Error::Unknown)
    );
    assert_eq!(
        cycle.recover_control(ControlState::Running, &blocks),
        Ok(())
    );
    assert_eq!(
        cycle
            .evaluate(
                request,
                &blocks,
                || ControlState::Running,
                || Ok([
                    sample(1, Fact::FreeBytes(3 * GIB)),
                    sample(2, Fact::ProtectedOriginalIntact(true)),
                ])
            )
            .unwrap()
            .goal
            .state,
        GoalState::Active
    );
}

fn shortage() -> Result<[ObservationInput; 2], Error> {
    Ok([
        sample(1, Fact::FreeBytes(3 * GIB)),
        sample(2, Fact::ProtectedOriginalIntact(true)),
    ])
}

#[test]
fn phase1_x22_stop_at_each_evaluation_boundary_preserves_only_usage() {
    for stop_at in 1..=3 {
        let (mut cycle, request, blocks) = fixture();
        let mut calls = 0;
        let mut checks = 0;
        let result = cycle.evaluate(
            request,
            &blocks,
            || {
                checks += 1;
                if checks == stop_at {
                    ControlState::Stopped
                } else {
                    ControlState::Running
                }
            },
            || {
                calls += 1;
                shortage()
            },
        );
        assert_eq!(result, Err(Error::Stopped));
        assert_eq!(calls, usize::from(stop_at != 1));
        assert_eq!(cycle.used().observations, (calls * 2) as u64);
        assert_eq!(
            cycle.observed_count(),
            0,
            "stopped batch must not publish observations"
        );
        assert_eq!(cycle.goal_state(request.proposed_goal), None);
    }
}

#[test]
fn phase1_c14_budget_rejection_holds_an_active_goal() {
    let (mut cycle, mut request, blocks) = fixture();
    let first = cycle
        .evaluate(request, &blocks, || ControlState::Running, shortage)
        .unwrap();
    for _ in 0..2 {
        request.evaluation_id += 1;
        assert_eq!(
            cycle.evaluate(
                request,
                &blocks,
                || ControlState::Running,
                || Err(Error::Unavailable)
            ),
            Err(Error::Unavailable)
        );
    }
    request.evaluation_id += 1;
    assert_eq!(
        cycle.evaluate(
            request,
            &blocks,
            || ControlState::Running,
            || panic!("exhausted evaluation must not observe")
        ),
        Err(Error::Budget)
    );
    assert_eq!(cycle.goal_state(first.goal.id), Some(GoalState::Held));
}

#[test]
fn phase1_c11_invalid_block_snapshot_is_rejected_before_sampling() {
    let (mut cycle, request, _) = fixture();
    let result = cycle.evaluate(
        request,
        &BlockSnapshot::default(),
        || ControlState::Running,
        || panic!("invalid block history must not reach observation"),
    );
    assert_eq!(result, Err(Error::Unknown));
    assert_eq!(cycle.used(), Budget::default());
}

#[test]
fn phase1_c03_failed_evaluation_replays_and_rejects_changed_request() {
    let (mut cycle, mut request, blocks) = fixture();
    assert_eq!(
        cycle.evaluate(
            request,
            &blocks,
            || ControlState::Running,
            || Err(Error::Unavailable)
        ),
        Err(Error::Unavailable)
    );
    let denied_read = || panic!("same evaluation must not observe twice");
    assert_eq!(
        cycle.evaluate(request, &blocks, || ControlState::Running, denied_read),
        Err(Error::Unavailable)
    );
    request.threshold += 1;
    assert_eq!(
        cycle.evaluate(request, &blocks, || ControlState::Running, denied_read),
        Err(Error::KeyConflict)
    );
    assert_eq!(cycle.used().evaluations, 1);
    assert_eq!(cycle.reserved().observations, 2);
}

#[test]
fn phase1_c03_distinct_evaluations_merge_same_outcome() {
    let (mut cycle, mut request, blocks) = fixture();
    let first = cycle
        .evaluate(request, &blocks, || ControlState::Running, shortage)
        .unwrap();
    request.evaluation_id += 1;
    request.proposed_goal += 1;
    let second = cycle
        .evaluate(request, &blocks, || ControlState::Running, shortage)
        .unwrap();
    assert_eq!(second.goal, first.goal);
    assert_eq!(cycle.goal_state(request.proposed_goal), None);
    assert_eq!(cycle.used().evaluations, 2);
}

fn other_target(input: &mut ObservationInput, target: Target) {
    input.delivery.body.target = target;
    input.target_scope.target = target.into();
}

#[test]
fn phase1_c02_only_unrelated_samples_are_not_unknown() {
    let (mut cycle, request, blocks) = fixture();
    let unrelated = Target {
        id: TARGET.id + 1,
        ..TARGET
    };
    let result = cycle
        .evaluate(
            request,
            &blocks,
            || ControlState::Running,
            || {
                let mut samples = shortage().unwrap();
                for input in &mut samples {
                    other_target(input, unrelated);
                }
                Ok(samples)
            },
        )
        .unwrap();
    assert_eq!(
        (result.reason, result.need, result.goal.state),
        (None, None, GoalState::Absent)
    );
    assert_eq!(cycle.observed_count(), 0);
}

#[test]
fn phase1_x18_changed_generation_or_value_quarantines_origin_key() {
    for generation in [true, false] {
        let (mut cycle, mut request, blocks) = fixture();
        cycle
            .evaluate(request, &blocks, || ControlState::Running, shortage)
            .unwrap();
        request.evaluation_id += 1;
        let result = cycle.evaluate(
            request,
            &blocks,
            || ControlState::Running,
            || {
                let mut samples = shortage().unwrap();
                if generation {
                    other_target(
                        &mut samples[0],
                        Target {
                            generation: TARGET.generation + 1,
                            ..TARGET
                        },
                    );
                } else {
                    samples[0].delivery.body.fact = Fact::FreeBytes(6 * GIB);
                }
                Ok(samples)
            },
        );
        assert_eq!(result, Err(Error::KeyConflict));
        assert_eq!(cycle.observed_count(), 1);
        assert_eq!(
            cycle.goal_state(request.proposed_goal),
            Some(GoalState::Held)
        );
    }
}

#[test]
fn phase1_c11_partially_invalid_batch_does_not_publish_first_sample() {
    let (mut cycle, request, blocks) = fixture();
    let result = cycle.evaluate(
        request,
        &blocks,
        || ControlState::Running,
        || {
            let mut samples = shortage().unwrap();
            samples[1].source_authorized = false;
            Ok(samples)
        },
    );
    assert_eq!(result, Err(Error::Denied));
    assert_eq!(
        cycle.observed_count(),
        0,
        "a partially invalid batch is not adopted"
    );
    assert_eq!(cycle.goal_state(request.proposed_goal), None);
    assert_eq!(cycle.used().observations, 2);
}

#[test]
fn phase1_x18_conflicting_generations_within_batch_quarantine_in_either_order() {
    for changed_first in [false, true] {
        let (mut cycle, mut request, blocks) = fixture();
        let mut ok = sample(1, Fact::FreeBytes(3 * GIB));
        let mut changed = ok.clone();
        other_target(
            &mut changed,
            Target {
                generation: TARGET.generation + 1,
                ..TARGET
            },
        );
        if changed_first {
            std::mem::swap(&mut ok, &mut changed);
        }
        assert_eq!(
            cycle.evaluate(
                request,
                &blocks,
                || ControlState::Running,
                || Ok([ok, changed])
            ),
            Err(Error::KeyConflict)
        );
        assert_eq!(cycle.observed_count(), 0);
        request.evaluation_id += 1;
        assert_eq!(
            cycle.evaluate(request, &blocks, || ControlState::Running, shortage),
            Err(Error::KeyConflict)
        );
    }
}

#[test]
fn phase1_x22_explicit_recovery_does_not_restore_old_evaluation_as_start_basis() {
    let (mut cycle, mut request, blocks) = action_fixture();
    let spec = move_fixture(&mut cycle, request, &blocks);
    assert_eq!(
        cycle.evaluate(request, &blocks, || ControlState::Unknown, shortage),
        Err(Error::Unknown)
    );
    cycle
        .recover_control(ControlState::Running, &blocks)
        .unwrap();
    assert_eq!(cycle.prepare(spec), Err(Error::Denied));
    request.evaluation_id += 1;
    cycle
        .evaluate(request, &blocks, || ControlState::Running, shortage)
        .unwrap();
    assert_eq!(
        cycle.prepare(MoveSpec {
            evaluation_id: request.evaluation_id,
            ..spec
        }),
        Ok(ActionState::Prepared)
    );
}

fn sample(id: u64, fact: Fact) -> ObservationInput {
    ObservationInput {
        delivery: Delivery {
            body: Observation {
                key: ObservationKey {
                    source_id: 1,
                    cause_id: id,
                    observation_id: id,
                },
                target: TARGET,
                observed_at: NOW,
                valid_until: Instant { boot_id: 1, ms: 58 },
                fact,
            },
            receipt: Receipt {
                received_at: NOW,
                sequence: id,
                collection_id: 1,
                delivery_id: id,
            },
        },
        provenance: ObservationProvenance {
            source_ref: "synthetic-sensor".into(),
            source_version: 1,
            event_id: id,
            clock_id: 1,
            unit: match fact {
                Fact::FreeBytes(_) => "bytes",
                _ => "boolean",
            }
            .into(),
            measurer_version: 1,
            fault_domain: Some(1),
            recorded_at: NOW.into(),
            origin: ProvenanceOrigin::DirectMeasurement,
            derived_from: Default::default(),
        },
        target_scope: MemoryScope {
            purpose_id: 1,
            target: TARGET.into(),
            subject_id: 1,
            use_modes: [UseMode::Read].into(),
            policy_version: PolicyVersion(1),
        },
        source_authorized: true,
    }
}

#[test]
fn phase1_c01_discovers_space_goal_without_an_instruction() {
    let (mut cycle, request, blocks) = fixture();
    let mut calls = 0;
    let observed = cycle.evaluate(
        request,
        &blocks,
        || ControlState::Running,
        || {
            calls += 1;
            Ok([
                sample(1, Fact::FreeBytes(3 * GIB)),
                sample(2, Fact::ProtectedOriginalIntact(true)),
            ])
        },
    );
    assert_eq!(
        observed.map(|out| (out.goal.state, out.need)),
        Ok((GoalState::Active, Some(Need::Current)))
    );
    assert_eq!(calls, 1);
    assert_eq!(cycle.observed_count(), 2);
    assert_eq!(cycle.used().evaluations, 1);
}

#[test]
fn phase1_c02_quiet_input_does_not_spend_or_observe() {
    let (mut cycle, request, blocks) = fixture();
    let mut calls = 0;
    let result = cycle.tick(
        request,
        &blocks,
        Wake::Quiet,
        None,
        || ControlState::Running,
        || {
            calls += 1;
            Ok([
                sample(1, Fact::FreeBytes(6 * GIB)),
                sample(2, Fact::ProtectedOriginalIntact(true)),
            ])
        },
    );
    assert!(result.is_none(), "unrelated wake must remain idle");
    assert_eq!(calls, 0);
    assert_eq!(cycle.used(), Budget::default());
    assert_eq!(cycle.observed_count(), 0);
}

#[test]
fn phase1_c03_evaluation_replay_returns_same_goal_without_reentry() {
    let (mut cycle, request, blocks) = fixture();
    let mut calls = 0;
    let mut run = |cycle: &mut Cycle| {
        cycle.evaluate(
            request,
            &blocks,
            || ControlState::Running,
            || {
                calls += 1;
                Ok([
                    sample(1, Fact::FreeBytes(3 * GIB)),
                    sample(2, Fact::ProtectedOriginalIntact(true)),
                ])
            },
        )
    };
    let first = run(&mut cycle).unwrap();
    let spent = cycle.used();
    assert_eq!(run(&mut cycle), Ok(first));
    assert_eq!(calls, 1);
    assert_eq!(cycle.used(), spent);
}

#[test]
fn phase1_x22_running_signal_after_stop_is_not_explicit_resume() {
    let (mut cycle, request, blocks) = fixture();
    let mut calls = 0;
    let mut observe = || {
        calls += 1;
        Ok([
            sample(1, Fact::FreeBytes(3 * GIB)),
            sample(2, Fact::ProtectedOriginalIntact(true)),
        ])
    };
    assert_eq!(
        cycle.tick(
            request,
            &blocks,
            Wake::RelatedEvent,
            None,
            || ControlState::Stopped,
            &mut observe
        ),
        Some(Err(Error::Stopped))
    );
    assert_eq!(
        cycle.tick(
            request,
            &blocks,
            Wake::Approval,
            None,
            || ControlState::Running,
            &mut observe
        ),
        Some(Err(Error::Stopped))
    );
    assert_eq!(calls, 0);
    assert_eq!(cycle.used(), Budget::default());
}

#[test]
fn phase1_c14_unknown_reads_stay_reserved_until_budget_exhaustion() {
    let (mut cycle, mut request, blocks) = fixture();
    let mut calls = 0;
    let mut unavailable = || {
        calls += 1;
        Err(Error::Unavailable)
    };
    for spent in 1..=3 {
        assert_eq!(
            cycle.evaluate(request, &blocks, || ControlState::Running, &mut unavailable),
            Err(Error::Unavailable)
        );
        assert_eq!(
            cycle.used(),
            Budget {
                evaluations: spent,
                ..Budget::default()
            }
        );
        assert_eq!(
            cycle.reserved(),
            Budget {
                observations: spent * 2,
                ..Budget::default()
            }
        );
        request.evaluation_id += 1;
    }
    assert_eq!(
        cycle.evaluate(request, &blocks, || ControlState::Running, &mut unavailable),
        Err(Error::Budget)
    );
    assert_eq!(calls, 3);
}

#[test]
fn phase1_c13_read_only_authority_holds_existing_goal() {
    let (mut cycle, mut request, blocks) = fixture();
    let read = || {
        Ok([
            sample(1, Fact::FreeBytes(3 * GIB)),
            sample(2, Fact::ProtectedOriginalIntact(true)),
        ])
    };
    let initial = cycle
        .evaluate(request, &blocks, || ControlState::Running, read)
        .unwrap();
    assert_eq!(initial.goal.state, GoalState::Active);
    request.evaluation_id += 1;
    request.change_permitted = false;
    let next = cycle
        .evaluate(request, &blocks, || ControlState::Running, read)
        .unwrap();
    assert_eq!(next.goal.id, initial.goal.id);
    assert_eq!(
        (next.goal.state, next.reason),
        (GoalState::Held, Some(Error::Denied))
    );
}
