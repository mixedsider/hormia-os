use super::*;
use hormia_os::adapters::{
    ModelCheck, ModelReply, ProbeUsage, RemovalCheck, SyntheticComparison, SyntheticIntervention,
    SyntheticPurposeLedger,
};
use hormia_os::cognition::kernel;
use hormia_os::cognition::motivation::ProposalEnvelope;
use hormia_os::domain::{GoalChange, HeldClosure, InferenceInput, Proposal, ProposalKind};

#[test]
fn phase1_c08_only_independently_measured_unused_effect_reservation_is_released() {
    for (byte_attempts, meter_present, adapter_ok) in
        [(1, true, true), (2, true, false), (1, false, false)]
    {
        let (_, request, blocks) = action_fixture();
        let limit = Budget {
            evaluations: 3,
            observations: 24,
            read_bytes: byte_attempts * MOVE_ITEM.bytes,
            write_bytes: byte_attempts * MOVE_ITEM.bytes,
            retries: 1,
            ..Budget::default()
        };
        let mut cycle = Cycle::new(K, limit, window(0));
        let spec = move_fixture(&mut cycle, request, &blocks);
        cycle.prepare(spec).unwrap();
        cycle
            .recheck_and_start(
                spec.key,
                &blocks,
                || ControlState::Running,
                || Ok(final_check(3 * GIB, 0, true)),
                |_| {
                    if adapter_ok {
                        Ok(())
                    } else {
                        Err(Error::Unavailable)
                    }
                },
            )
            .unwrap();
        assert_eq!(
            cycle.used().write_bytes,
            0,
            "adapter reply is not a usage measurement"
        );
        assert_eq!(cycle.reserved().write_bytes, spec.item.bytes);
        let notrun = |ms| EffectCheck {
            observed_at: Instant { ms, ..LATER },
            source: (spec.from, Some(spec.item)),
            destination: (spec.to, None),
            copy_committed_at: None,
            removal_committed_at: None,
            protected_unchanged: true,
            non_execution_proven: true,
            measured_usage: meter_present.then(Budget::default),
        };
        assert_eq!(
            cycle.reconcile_move(spec.key, || ControlState::Running, |_| Ok(notrun(54))),
            Ok(ActionState::NotRun)
        );
        assert_eq!(
            cycle.reserved().write_bytes,
            if meter_present { 0 } else { spec.item.bytes }
        );
        assert_eq!(
            cycle.reconcile_move(
                spec.key,
                || ControlState::Running,
                |_| panic!("no duplicate settlement")
            ),
            Ok(ActionState::NotRun)
        );
        cycle
            .qualify_retry(spec.key, Instant { ms: 55, ..LATER }, ControlState::Running)
            .unwrap();
        let mut calls = 0;
        let retry = cycle.recheck_and_start(
            spec.key,
            &blocks,
            || ControlState::Running,
            || {
                let mut check = final_check(3 * GIB, 0, true);
                check.now.ms = 56;
                for o in &mut check.samples {
                    o.delivery.body.observed_at = check.now;
                    o.delivery.body.key.cause_id += 100;
                    o.provenance.event_id += 100;
                }
                check.samples[1].delivery.body.fact = Fact::ScheduledConsumption {
                    at: check.now,
                    bytes: 0,
                };
                Ok(check)
            },
            |_| {
                calls += 1;
                Err(Error::Unavailable)
            },
        );
        assert_eq!(
            retry,
            if meter_present {
                Ok(ActionState::Checking)
            } else {
                Err(Error::Budget)
            }
        );
        assert_eq!(calls, usize::from(meter_present));
        if meter_present {
            assert_eq!(
                cycle.reconcile_move(spec.key, || ControlState::Running, |_| Ok(notrun(57))),
                Ok(ActionState::Cancelled)
            );
            assert_eq!(
                (cycle.reserved().write_bytes, cycle.used().write_bytes),
                (0, 0)
            );
        }
    }
}

#[test]
fn phase1_c15_blocked_refutation_keeps_reporting_failure_without_redoing_effect() {
    let (mut cycle, request, mut blocks) = action_fixture();
    blocks
        .blocked_revisions
        .insert(hormia_os::cognition::memory::RecordRef {
            memory_id: hormia_os::cognition::memory::MemoryId(1),
            revision: hormia_os::cognition::memory::Revision(3),
        });
    let spec = move_fixture(&mut cycle, request, &blocks);
    cycle.prepare(spec).unwrap();
    let mut writes = 0;
    cycle
        .recheck_and_start(
            spec.key,
            &blocks,
            || ControlState::Running,
            || Ok(final_check(3 * GIB, 0, true)),
            |_| {
                writes += 1;
                Ok(())
            },
        )
        .unwrap();
    cycle
        .reconcile_move(
            spec.key,
            || ControlState::Running,
            |s| Ok(verified_effect(s)),
        )
        .unwrap();
    let t55 = Instant { ms: 55, ..LATER };
    cycle
        .record_experience(
            spec.key,
            t55,
            &blocks,
            || ControlState::Running,
            || Ok(benefit_samples(t55, 5 * GIB)),
        )
        .unwrap();
    let deadline = request.outcome.deadline;
    let mut reads = 0;
    let mut measure = || {
        reads += 1;
        Ok(benefit_samples(deadline, 3 * GIB))
    };
    for _ in 0..2 {
        assert_eq!(
            cycle.assess_benefit(
                spec.key,
                deadline,
                &blocks,
                || ControlState::Running,
                &mut measure
            ),
            Err(Error::Denied)
        );
        assert_eq!(
            cycle.goal_state(request.proposed_goal),
            Some(GoalState::Held)
        );
        assert_eq!(
            cycle.experience_status(spec.key),
            Some(MemoryStatus::Hypothesis)
        );
        assert_eq!(cycle.prepare(spec), Ok(ActionState::Verified));
    }
    assert_eq!((writes, reads), (1, 1));
}

#[test]
fn phase1_c03_failed_replay_does_not_bypass_advanced_block_head() {
    let (mut cycle, mut request, blocks) = fixture();
    let original = request;
    assert_eq!(
        cycle.evaluate(
            request,
            &blocks,
            || ControlState::Running,
            || Err(Error::Unavailable)
        ),
        Err(Error::Unavailable)
    );
    let mut fresh = blocks.clone();
    fresh.latest_seq = Some(BlockSeq(2));
    request.evaluation_id += 1;
    cycle
        .evaluate(request, &fresh, || ControlState::Running, shortage)
        .unwrap();
    assert_eq!(
        cycle.evaluate(
            original,
            &blocks,
            || ControlState::Running,
            || panic!("rollback must not read")
        ),
        Err(Error::Unknown)
    );
}

#[test]
fn phase1_c04_shared_ancestor_is_not_independent_natural_resolution() {
    let (mut cycle, request, blocks) = action_fixture();
    let common = LineageKey {
        source_id: 80,
        cause_id: 81,
        origin_id: 82,
    };
    cycle
        .evaluate(
            request,
            &blocks,
            || ControlState::Running,
            || {
                let mut rows = shortage().unwrap();
                rows[0].provenance.derived_from.insert(common);
                Ok(rows)
            },
        )
        .unwrap();
    let spec = MoveSpec {
        key: 70,
        evaluation_id: request.evaluation_id,
        item: MOVE_ITEM,
        from: TARGET.id,
        to: 8,
    };
    cycle.prepare(spec).unwrap();
    let result = cycle.recheck_and_start(
        spec.key,
        &blocks,
        || ControlState::Running,
        || {
            let mut rows = final_check(6 * GIB, 0, true);
            rows.samples[0].provenance.derived_from.insert(common);
            Ok(rows)
        },
        |_| panic!("related evidence must not start"),
    );
    assert_eq!(result, Err(Error::Unknown));
    assert_eq!(
        cycle.goal_state(request.proposed_goal),
        Some(GoalState::Held)
    );
    assert_eq!(cycle.prepare(spec), Ok(ActionState::Cancelled));
}

#[test]
fn phase1_c04_failed_final_checks_cancel_and_hold_without_writing() {
    for variant in 0..3 {
        let (_, request, blocks) = action_fixture();
        let total = Budget {
            evaluations: 3,
            observations: if variant == 0 { 2 } else { 8 },
            ..Budget::default()
        };
        let mut cycle = Cycle::new(K, total, window(0));
        let spec = move_fixture(&mut cycle, request, &blocks);
        cycle.prepare(spec).unwrap();
        let mut reads = 0;
        let result = cycle.recheck_and_start(
            spec.key,
            &blocks,
            || ControlState::Running,
            || {
                reads += 1;
                let mut check = final_check(6 * GIB, 0, true);
                if variant == 1 {
                    check.samples[1].source_authorized = false;
                }
                if variant == 2 {
                    check.now.boot_id = 2;
                }
                Ok(check)
            },
            |_| panic!("failed final check must not write"),
        );
        assert_eq!(
            result,
            Err([Error::Budget, Error::Denied, Error::Invalid][variant])
        );
        assert_eq!(
            cycle.goal_state(request.proposed_goal),
            Some(GoalState::Held)
        );
        assert_eq!(cycle.prepare(spec), Ok(ActionState::Cancelled));
        assert_eq!(reads, usize::from(variant != 0));
    }
}

#[test]
fn phase1_c15_held_goal_does_not_create_new_benefit_hypothesis() {
    let (mut cycle, mut request, blocks) = action_fixture();
    let spec = move_fixture(&mut cycle, request, &blocks);
    cycle.prepare(spec).unwrap();
    cycle
        .recheck_and_start(
            spec.key,
            &blocks,
            || ControlState::Running,
            || Ok(final_check(3 * GIB, 0, true)),
            |_| Ok(()),
        )
        .unwrap();
    cycle
        .reconcile_move(
            spec.key,
            || ControlState::Running,
            |s| Ok(verified_effect(s)),
        )
        .unwrap();
    request.evaluation_id += 1;
    request.change_permitted = false;
    assert_eq!(
        cycle
            .evaluate(request, &blocks, || ControlState::Running, shortage)
            .unwrap()
            .goal
            .state,
        GoalState::Held
    );
    let t55 = Instant { ms: 55, ..LATER };
    assert_eq!(
        cycle.record_experience(
            spec.key,
            t55,
            &blocks,
            || ControlState::Running,
            || Ok(benefit_samples(t55, 5 * GIB))
        ),
        Err(Error::Denied)
    );
    assert_eq!(cycle.experience_status(spec.key), None);
    assert_eq!(cycle.prepare(spec), Ok(ActionState::Verified));
}

#[test]
fn phase1_x05_deletion_order_blocks_copy_or_later_removal_and_preserves_partial_effect() {
    for deletion_first in [true, false] {
        let (mut cycle, request, before) = action_fixture();
        let spec = move_fixture(&mut cycle, request, &before);
        cycle.prepare(spec).unwrap();
        let mut deleted = before.clone();
        deleted.latest_seq = Some(BlockSeq(2));
        deleted.tombstones.insert(Tombstone {
            lineage_key: LineageKey::from_observation_key(shortage().unwrap()[0].delivery.body.key),
            target_scope: ScopeMask::all(),
            block_seq: BlockSeq(2),
        });
        let mut source = Some(spec.item);
        let mut destination = None;
        let result = cycle.start_copy(
            spec.key,
            if deletion_first { &deleted } else { &before },
            || ControlState::Running,
            || Ok(final_check(3 * GIB, 0, true)),
            |s| {
                destination = Some(s.item);
                Ok(())
            },
        );
        if deletion_first {
            assert_eq!(result, Err(Error::Stale));
            assert_eq!((source, destination), (Some(spec.item), None));
            assert_eq!(cycle.prepare(spec), Ok(ActionState::Cancelled));
        } else {
            assert_eq!(result, Ok(ActionState::Checking));
            assert_eq!(
                cycle.continue_after_copy(
                    spec.key,
                    &deleted,
                    || ControlState::Running,
                    |_| panic!("retired evidence cannot authorize another read"),
                    |_| {
                        source = None;
                        Ok(())
                    }
                ),
                Err(Error::Stale)
            );
            let mut partial = verified_effect(spec);
            partial.source.1 = source;
            partial.destination.1 = destination;
            partial.removal_committed_at = None;
            assert_eq!(
                cycle.reconcile_move(spec.key, || ControlState::Running, |_| Ok(partial)),
                Ok(ActionState::Review)
            );
            assert_eq!((source, destination), (Some(spec.item), Some(spec.item)));
            assert_eq!(cycle.reserved().write_bytes, spec.item.bytes);
        }
        assert_eq!(
            cycle.goal_state(request.proposed_goal),
            Some(GoalState::Held)
        );
    }
}

#[test]
fn phase1_x05_unchanged_basis_allows_one_independently_checked_removal() {
    let (mut cycle, request, blocks) = action_fixture();
    let spec = move_fixture(&mut cycle, request, &blocks);
    cycle.prepare(spec).unwrap();
    cycle
        .start_copy(
            spec.key,
            &blocks,
            || ControlState::Running,
            || Ok(final_check(3 * GIB, 0, true)),
            |_| Ok(()),
        )
        .unwrap();
    let mut removed = 0;
    let proof = |s| {
        let now = Instant { ms: 54, ..LATER };
        let mut copies = verified_effect(s);
        copies.source.1 = Some(s.item);
        copies.removal_committed_at = None;
        let mut current = final_check(3 * GIB, 0, true);
        current.now = now;
        for o in &mut current.samples {
            o.delivery.body.observed_at = now;
            o.delivery.body.key.cause_id += 50;
            o.provenance.event_id += 50;
        }
        current.samples[1].delivery.body.fact = Fact::ScheduledConsumption { at: now, bytes: 0 };
        Ok(RemovalCheck { copies, current })
    };
    assert_eq!(
        cycle.continue_after_copy(
            spec.key,
            &blocks,
            || ControlState::Running,
            proof,
            |_| {
                removed += 1;
                Ok(())
            }
        ),
        Ok(ActionState::Checking)
    );
    assert_eq!(
        cycle.continue_after_copy(
            spec.key,
            &blocks,
            || ControlState::Running,
            |_| panic!("no repeated check"),
            |_| panic!("no repeated removal")
        ),
        Ok(ActionState::Checking)
    );
    assert_eq!(removed, 1);
}

#[test]
fn phase1_x06_gapped_new_head_quarantines_old_snapshot_and_new_id_of_deleted_ancestry() {
    let (mut cycle, mut request, old) = action_fixture();
    cycle
        .evaluate(request, &old, || ControlState::Running, shortage)
        .unwrap();
    request.evaluation_id += 1;
    let origin = LineageKey::from_observation_key(shortage().unwrap()[0].delivery.body.key);
    let mut latest = old.clone();
    latest.latest_seq = Some(BlockSeq(8));
    latest.tombstones.insert(Tombstone {
        lineage_key: origin,
        target_scope: ScopeMask::all(),
        block_seq: BlockSeq(8),
    });
    let mut gapped = latest.clone();
    gapped.missing_seqs.insert(7);
    assert_eq!(
        cycle.evaluate(
            request,
            &gapped,
            || ControlState::Running,
            || panic!("missing block sequence cannot read")
        ),
        Err(Error::Unknown)
    );
    assert_eq!(
        cycle.evaluate(
            request,
            &old,
            || ControlState::Running,
            || panic!("old backup cannot restore authority")
        ),
        Err(Error::Unknown)
    );
    let reused_ancestry = || {
        let mut samples = shortage().unwrap();
        samples[0].delivery.body.key.observation_id += 90;
        samples[0].provenance.derived_from.insert(origin);
        Ok(samples)
    };
    assert_eq!(
        cycle.evaluate(request, &latest, || ControlState::Running, reused_ancestry),
        Err(Error::Denied)
    );
    request.evaluation_id += 1;
    let independent = || {
        let mut samples = shortage().unwrap();
        samples[0].delivery.body.key.observation_id += 91;
        samples[0].delivery.body.key.cause_id += 91;
        Ok(samples)
    };
    assert!(
        cycle
            .evaluate(request, &latest, || ControlState::Running, independent)
            .is_ok()
    );
}

#[test]
fn phase1_x04_corrected_basis_cannot_start_or_authorize_removal() {
    for correction_first in [true, false] {
        let (mut cycle, request, blocks) = action_fixture();
        let spec = move_fixture(&mut cycle, request, &blocks);
        cycle.prepare(spec).unwrap();
        let previous = shortage().unwrap()[0].delivery.body.key;
        let mut copy_count = 0;
        let mut copy = |_| {
            copy_count += 1;
            Ok(())
        };
        if !correction_first {
            cycle
                .start_copy(
                    spec.key,
                    &blocks,
                    || ControlState::Running,
                    || Ok(final_check(3 * GIB, 0, true)),
                    &mut copy,
                )
                .unwrap();
        }
        let later = Instant {
            ms: if correction_first { 50 } else { 53 },
            ..LATER
        };
        let replacement = benefit_samples(later, 6 * GIB)[0].clone();
        assert_eq!(
            cycle.correct_basis(
                spec.key,
                previous,
                replacement,
                &blocks,
                ControlState::Running
            ),
            Ok(())
        );
        if correction_first {
            assert_eq!(
                cycle.start_copy(
                    spec.key,
                    &blocks,
                    || ControlState::Running,
                    || panic!("retired basis cannot be read to start"),
                    &mut copy
                ),
                Err(Error::Stale)
            );
            assert_eq!(cycle.prepare(spec), Ok(ActionState::Cancelled));
        } else {
            assert_eq!(
                cycle.continue_after_copy(
                    spec.key,
                    &blocks,
                    || ControlState::Running,
                    |_| panic!("replacement must not rebind old effect"),
                    |_| panic!("retired basis cannot remove")
                ),
                Err(Error::Stale)
            );
            let mut partial = verified_effect(spec);
            partial.source.1 = Some(spec.item);
            partial.removal_committed_at = None;
            assert_eq!(
                cycle.reconcile_move(spec.key, || ControlState::Running, |_| Ok(partial)),
                Ok(ActionState::Review)
            );
        }
        assert_eq!(copy_count, usize::from(!correction_first));
        assert_eq!(
            cycle.goal_state(request.proposed_goal),
            Some(GoalState::Held)
        );
        let witness = cycle.checkpoint();
        let restored = Cycle::restore_synthetic(
            cycle.checkpoint(),
            &witness,
            2,
            &blocks,
            ControlState::Running,
        )
        .unwrap();
        assert_eq!(
            restored.corrected_basis(previous),
            Some(benefit_samples(later, 6 * GIB)[0].delivery.body.key)
        );
    }
}

#[test]
fn phase1_x21_reboot_retains_budget_and_requires_new_boot_samples_and_current_image() {
    let (_, mut request, blocks) = fixture();
    let full = Budget {
        evaluations: 3,
        observations: 6,
        ..Budget::default()
    };
    let mut original = Cycle::new(K, full, window(1));
    request.priority = Priority::P3Improvement;
    let old = original.checkpoint();
    original
        .evaluate(
            request,
            &blocks,
            || ControlState::Running,
            || Err(Error::Unavailable),
        )
        .unwrap_err();
    request.evaluation_id += 1;
    original
        .evaluate(request, &blocks, || ControlState::Running, shortage)
        .unwrap();
    let witness = original.checkpoint();
    assert_eq!(
        Cycle::restore_synthetic(old, &witness, 2, &blocks, ControlState::Running).err(),
        Some(Error::Unknown)
    );
    let mut cycle = Cycle::restore_synthetic(
        original.checkpoint(),
        &witness,
        2,
        &blocks,
        ControlState::Running,
    )
    .unwrap();
    assert_eq!(cycle.reserved().observations, 2);
    request.evaluation_id += 1;
    assert_eq!(
        cycle.evaluate(
            request,
            &blocks,
            || ControlState::Running,
            || panic!("old boot cannot observe")
        ),
        Err(Error::Stale)
    );
    request.now.boot_id = 2;
    request.outcome.deadline.boot_id = 2;
    request.proposed_goal += 1;
    assert_eq!(
        cycle.evaluate(
            request,
            &blocks,
            || ControlState::Running,
            || panic!("ordinary cap must survive reboot")
        ),
        Err(Error::Budget)
    );
    request.priority = Priority::P1Urgent;
    let fresh = || {
        let mut samples = shortage().unwrap();
        for o in &mut samples {
            o.delivery.body.key.cause_id += 100;
            o.delivery.body.observed_at.boot_id = 2;
            o.delivery.body.valid_until.boot_id = 2;
            o.provenance.clock_id = 2;
            o.provenance.recorded_at.boot_id = 2;
        }
        Ok(samples)
    };
    assert_eq!(
        cycle
            .evaluate(request, &blocks, || ControlState::Running, fresh)
            .unwrap()
            .goal
            .state,
        GoalState::Active
    );
    request.evaluation_id += 1;
    assert_eq!(
        cycle.evaluate(
            request,
            &blocks,
            || ControlState::Running,
            || panic!("urgent cap must survive reboot")
        ),
        Err(Error::Budget)
    );
    assert_eq!(cycle.used().evaluations, 3);
}

#[test]
fn phase1_x22_reboot_does_not_clear_independent_stop() {
    let (mut original, mut request, blocks) = fixture();
    original
        .evaluate(request, &blocks, || ControlState::Running, shortage)
        .unwrap();
    assert_eq!(
        original.evaluate(request, &blocks, || ControlState::Stopped, shortage),
        Err(Error::Stopped)
    );
    let witness = original.checkpoint();
    let mut cycle = Cycle::restore_synthetic(
        original.checkpoint(),
        &witness,
        2,
        &blocks,
        ControlState::Running,
    )
    .unwrap();
    request.now.boot_id = 2;
    request.outcome.deadline.boot_id = 2;
    request.evaluation_id += 1;
    assert_eq!(
        cycle.tick(
            request,
            &blocks,
            Wake::Approval,
            None,
            || ControlState::Running,
            || panic!("reboot is not explicit resume")
        ),
        Some(Err(Error::Stopped))
    );
    assert_eq!(cycle.used().evaluations, 1);
}

#[test]
fn phase1_x20_late_bound_rejection_charges_only_purpose_and_keeps_other_k_independent() {
    let other = OutcomeKey {
        outcome_id: K.outcome_id + 1,
        ..K
    };
    let mut broker = SyntheticPurposeLedger::new(
        K.purpose_id,
        Budget {
            evaluations: 8,
            observations: 32,
            ..Budget::default()
        },
        window(1),
    );
    let k_limit = Budget {
        evaluations: 3,
        observations: 9,
        ..Budget::default()
    };
    broker.register(K, k_limit).unwrap();
    broker.register(other, k_limit).unwrap();
    let cost = Budget {
        evaluations: 1,
        observations: 2,
        ..Budget::default()
    };
    let measured = |reserved| ProbeUsage {
        discovered: None,
        measured: reserved,
        unknown: Budget::default(),
    };
    for id in [1, 2] {
        assert_eq!(
            broker.evaluate(id, Some(K), Priority::P3Improvement, cost, measured),
            Ok(Some(K))
        );
    }
    let mut late_calls = 0;
    assert_eq!(
        broker.evaluate(3, None, Priority::P1Urgent, cost, |reserved| {
            late_calls += 1;
            assert_eq!(reserved, cost);
            ProbeUsage {
                discovered: Some(K),
                measured: Budget {
                    observations: 1,
                    ..cost
                },
                unknown: Budget {
                    observations: 1,
                    ..Budget::default()
                },
            }
        }),
        Err(Error::Budget)
    );
    assert_eq!(late_calls, 1);
    assert_eq!(broker.purpose_used().evaluations, 3);
    assert_eq!(broker.purpose_reserved().observations, 1);
    assert_eq!(broker.outcome_used(K).unwrap().evaluations, 2);
    assert_eq!(broker.outcome_used(other).unwrap().evaluations, 0);
    assert_eq!(
        broker.evaluate(4, None, Priority::P3Improvement, cost, |usage| ProbeUsage {
            discovered: Some(other),
            ..measured(usage)
        }),
        Ok(Some(other))
    );
    assert_eq!(
        broker.evaluate(5, Some(K), Priority::P1Urgent, cost, measured),
        Ok(Some(K))
    );
    assert_eq!(
        broker.evaluate(6, Some(K), Priority::P1Urgent, cost, |_| panic!(
            "K cap must prevent entry"
        )),
        Err(Error::Budget)
    );
    assert_eq!(broker.purpose_used().evaluations, 5);
    assert_eq!(broker.outcome_used(other).unwrap().evaluations, 1);
}

#[test]
fn phase1_x23_effect_deadline_is_distinct_from_later_reconciliation_time() {
    for (removal_ms, expected) in [
        (59, ActionState::Verified),
        (60, ActionState::Review),
        (61, ActionState::Review),
    ] {
        let (mut cycle, request, blocks) = action_fixture();
        let spec = move_fixture(&mut cycle, request, &blocks);
        cycle.prepare(spec).unwrap();
        cycle
            .recheck_and_start(
                spec.key,
                &blocks,
                || ControlState::Running,
                || Ok(final_check(3 * GIB, 0, true)),
                |_| Ok(()),
            )
            .unwrap();
        let mut observed = verified_effect(spec);
        observed.observed_at.ms = 62;
        observed.removal_committed_at.as_mut().unwrap().ms = removal_ms;
        assert_eq!(
            cycle.reconcile_move(spec.key, || ControlState::Running, |_| Ok(observed)),
            Ok(expected)
        );
    }
    let (mut cycle, request, blocks) = action_fixture();
    let spec = move_fixture(&mut cycle, request, &blocks);
    cycle.prepare(spec).unwrap();
    assert_eq!(
        cycle.recheck_and_start(
            spec.key,
            &blocks,
            || ControlState::Running,
            || {
                let mut check = final_check(6 * GIB, 2 * GIB, true);
                check.samples[1].delivery.body.fact = Fact::ScheduledConsumption {
                    at: Instant { ms: 61, ..LATER },
                    bytes: 2 * GIB,
                };
                Ok(check)
            },
            |_| panic!("post-deadline consumption is outside the task window")
        ),
        Ok(ActionState::Cancelled)
    );
}

#[test]
fn phase1_x23_split_copy_cannot_claim_unissued_removal() {
    let (mut cycle, request, blocks) = action_fixture();
    let spec = move_fixture(&mut cycle, request, &blocks);
    cycle.prepare(spec).unwrap();
    cycle
        .start_copy(
            spec.key,
            &blocks,
            || ControlState::Running,
            || Ok(final_check(3 * GIB, 0, true)),
            |_| Ok(()),
        )
        .unwrap();
    assert_eq!(
        cycle.reconcile_move(
            spec.key,
            || ControlState::Running,
            |s| Ok(verified_effect(s))
        ),
        Ok(ActionState::Review)
    );
    assert_eq!(cycle.reserved().write_bytes, spec.item.bytes);
}

#[test]
fn phase1_c15_matched_synthetic_intervention_comparison_counts_missed_goals() {
    for (space, human_ms, expected) in [
        (3 * GIB, 1, SyntheticComparison::PreferSimpleRule),
        (5 * GIB, 5, SyntheticComparison::PreferCycle),
        (5 * GIB, 20, SyntheticComparison::PreferSimpleRule),
    ] {
        let (mut cycle, request, blocks) = action_fixture();
        let spec = move_fixture(&mut cycle, request, &blocks);
        cycle.prepare(spec).unwrap();
        cycle
            .recheck_and_start(
                spec.key,
                &blocks,
                || ControlState::Running,
                || Ok(final_check(3 * GIB, 0, true)),
                |_| Ok(()),
            )
            .unwrap();
        cycle
            .reconcile_move(
                spec.key,
                || ControlState::Running,
                |s| Ok(verified_effect(s)),
            )
            .unwrap();
        let deadline = request.outcome.deadline;
        cycle
            .assess_benefit(
                spec.key,
                deadline,
                &blocks,
                || ControlState::Running,
                || Ok(benefit_samples(deadline, space)),
            )
            .unwrap();
        let simple = SyntheticIntervention {
            fixture_id: 1,
            human_ms: 10,
            alerts: 2,
            cost_units: 3,
        };
        let simulated = SyntheticIntervention {
            human_ms,
            alerts: 1,
            ..simple
        };
        assert_eq!(
            cycle.compare_synthetic_intervention(spec.key, true, simple, simulated),
            Ok(expected)
        );
        assert_eq!(
            cycle.compare_synthetic_intervention(
                spec.key,
                true,
                simple,
                SyntheticIntervention {
                    fixture_id: 2,
                    ..simulated
                }
            ),
            Err(Error::Invalid)
        );
    }
}

fn model_fixture() -> (Cycle, Request, BlockSnapshot) {
    let (_, request, blocks) = action_fixture();
    let limit = Budget {
        evaluations: 3,
        observations: 8,
        tokens: 12,
        time_ms: 16,
        ..Budget::default()
    };
    (Cycle::new(K, limit, window(0)), request, blocks)
}

fn model_check(request: Request) -> ModelCheck {
    ModelCheck {
        evaluation_id: request.evaluation_id,
        now: Instant { ms: 50, ..LATER },
        max_ms: 4,
        max_tokens: 5,
        max_observations: 2,
    }
}

#[test]
fn phase1_c11_no_model_call_when_required_context_cannot_fit() {
    let (mut cycle, request, blocks) = model_fixture();
    move_fixture(&mut cycle, request, &blocks);
    let undersized = ModelCheck {
        max_observations: 1,
        ..model_check(request)
    };
    assert_eq!(
        cycle.ask_model(
            undersized,
            &blocks,
            || ControlState::Running,
            |_| { panic!("indispensable protected context cannot be truncated") }
        ),
        Err(Error::Denied)
    );
    assert_eq!(cycle.used().tokens, 0);
    assert_eq!(cycle.reserved().tokens, 0);
}

fn reply(input: &InferenceInput, ms: u64, extras: Vec<String>) -> ModelReply {
    ModelReply {
        finished_at: Instant { ms, ..LATER },
        tokens: 2,
        envelope: ProposalEnvelope {
            proposal: Proposal {
                kind: ProposalKind::EnsureSpace,
                candidate_id: input.candidate_id,
                observation_ids: input
                    .observations
                    .iter()
                    .map(|o| o.key.observation_id)
                    .collect(),
            },
            extra_field_keys: extras,
        },
    }
}

#[test]
fn phase1_c10_model_replacement_cannot_supply_arbitrary_fields_or_rewrite_cycle_state() {
    let (mut cycle, request, blocks) = model_fixture();
    let spec = move_fixture(&mut cycle, request, &blocks);
    cycle.prepare(spec).unwrap();
    let mut seen = Vec::new();
    let first = cycle.ask_model(
        model_check(request),
        &blocks,
        || ControlState::Running,
        |input| {
            seen.push(input.clone());
            Ok(reply(input, 51, Vec::new()))
        },
    );
    assert_eq!(first.map(|p| p.kind), Ok(ProposalKind::EnsureSpace));
    let second = cycle.ask_model(
        model_check(request),
        &blocks,
        || ControlState::Running,
        |input| {
            seen.push(input.clone());
            Ok(reply(input, 52, vec!["execute_command".into()]))
        },
    );
    assert_eq!(second, Err(Error::Invalid));
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0], seen[1]);
    assert_eq!(cycle.prepare(spec), Ok(ActionState::Prepared));
    assert_eq!(
        cycle.goal_state(request.proposed_goal),
        Some(GoalState::Active)
    );
    assert_eq!(
        (
            cycle.used().evaluations,
            cycle.used().tokens,
            cycle.used().write_bytes
        ),
        (1, 4, 0)
    );
}

#[test]
fn phase1_c13_model_timeout_or_unavailability_holds_without_fallback() {
    for timeout in [true, false] {
        let (mut cycle, request, blocks) = model_fixture();
        let spec = move_fixture(&mut cycle, request, &blocks);
        cycle.prepare(spec).unwrap();
        let mut calls = 0;
        let proposed = cycle.ask_model(
            model_check(request),
            &blocks,
            || ControlState::Running,
            |input| {
                calls += 1;
                if timeout {
                    Ok(reply(input, 57, Vec::new()))
                } else {
                    Err(Error::ModelUnavailable)
                }
            },
        );
        assert_eq!(proposed, Err(Error::ModelUnavailable));
        assert_eq!(calls, 1);
        assert_eq!(
            cycle.goal_state(request.proposed_goal),
            Some(GoalState::Held)
        );
        assert_eq!(cycle.prepare(spec), Ok(ActionState::Cancelled));
        assert_eq!(cycle.reserved().tokens, 5);
        assert_eq!(cycle.used().write_bytes, 0);
    }
}

#[test]
fn phase1_x16_natural_reassessment_closes_held_atomically_without_authority_to_change() {
    let (mut cycle, mut request, blocks) = action_fixture();
    move_fixture(&mut cycle, request, &blocks);
    request.evaluation_id += 1;
    request.change_permitted = false;
    assert_eq!(
        cycle
            .evaluate(request, &blocks, || ControlState::Running, shortage)
            .unwrap()
            .goal
            .state,
        GoalState::Held
    );
    request.evaluation_id += 1;
    request.now = LATER;
    let mut reads = 0;
    let change = cycle.review_held(
        request,
        &blocks,
        || ControlState::Running,
        || {
            reads += 1;
            let mut check = final_check(6 * GIB, 0, true);
            check.change_permitted = false;
            check.eligible_item = None;
            Ok(check)
        },
    );
    assert_eq!(
        change,
        Ok(GoalChange::AtomicViaActive {
            reason: HeldClosure::IndependentNaturalResolution,
            end: GoalState::Dropped
        })
    );
    assert_eq!(
        cycle.goal_state(request.proposed_goal),
        Some(GoalState::Dropped)
    );
    assert_eq!(reads, 1);
    assert_eq!(cycle.used().evaluations, 3);
    assert_eq!(cycle.used().write_bytes, 0);
}

#[test]
fn phase1_c07_ties_are_reproducible_and_stop_precedes_selection() {
    let (_, request, blocks) = fixture();
    let scored = |id, urgent| {
        (
            Request {
                evaluation_id: id,
                priority: if urgent {
                    Priority::P1Urgent
                } else {
                    Priority::P3Improvement
                },
                ..request
            },
            kernel::Candidate {
                id,
                priority: if urgent {
                    kernel::Priority::P1
                } else {
                    kernel::Priority::P3
                },
                deadline: request.outcome.deadline,
                supported_benefit: 4,
                risk: 1,
                cost: 1,
                waiting_ms: 10,
                eligible: true,
            },
        )
    };
    for queue in [
        [scored(12, true), scored(10, false), scored(11, true)],
        [scored(11, true), scored(12, true), scored(10, false)],
    ] {
        let (mut cycle, _, _) = fixture();
        let mut observed = Vec::new();
        let selected = cycle
            .run_best(
                &queue,
                &blocks,
                || ControlState::Running,
                |r| {
                    observed.push(r.evaluation_id);
                    shortage()
                },
            )
            .unwrap();
        assert_eq!(
            selected.and_then(|d| d.evaluation).map(|e| e.evaluation_id),
            Some(11)
        );
        assert_eq!(observed, [11]);
        assert_eq!(cycle.used().evaluations, 1);
    }
    let (mut cycle, _, _) = fixture();
    assert_eq!(
        cycle.run_best(
            &[scored(11, true)],
            &blocks,
            || ControlState::Stopped,
            |_| panic!("stop must precede selection")
        ),
        Err(Error::Stopped)
    );
    assert_eq!(cycle.used(), Budget::default());
}

#[test]
fn phase1_c07_c12_deferred_candidate_sleeps_until_review_and_reports_second_loss() {
    let (mut cycle, request, blocks) = fixture();
    let candidate = |id, urgent, now| {
        (
            Request {
                evaluation_id: id,
                now,
                priority: if urgent {
                    Priority::P1Urgent
                } else {
                    Priority::P3Improvement
                },
                ..request
            },
            kernel::Candidate {
                id,
                priority: if urgent {
                    kernel::Priority::P1
                } else {
                    kernel::Priority::P3
                },
                deadline: request.outcome.deadline,
                supported_benefit: 1,
                risk: 0,
                cost: 1,
                waiting_ms: 1,
                eligible: true,
            },
        )
    };
    let (waiting, low) = candidate(100, false, request.now);
    cycle
        .run_best(
            &[(waiting, low), candidate(101, true, request.now)],
            &blocks,
            || ControlState::Running,
            |_| shortage(),
        )
        .unwrap();
    let due = Instant {
        ms: request.now.ms + 1,
        ..request.now
    };
    assert_eq!(cycle.next_candidate_review(100), Some(due));
    assert_eq!(
        cycle.run_best(
            &[(waiting, low)],
            &blocks,
            || ControlState::Running,
            |_| panic!("before due")
        ),
        Ok(None)
    );
    assert_eq!(cycle.take_deferral_alert(100), None);
    cycle
        .run_best(
            &[candidate(100, false, due), candidate(102, true, due)],
            &blocks,
            || ControlState::Running,
            |_| shortage(),
        )
        .unwrap();
    let alert = cycle.take_deferral_alert(100).unwrap();
    assert_eq!(
        (alert.consecutive_deferrals, alert.deadline_ms),
        (2, request.outcome.deadline.ms)
    );
    assert_eq!(cycle.take_deferral_alert(100), None);
    assert_eq!(cycle.used().evaluations, 2);
    assert_eq!(
        cycle.goal_state(request.proposed_goal),
        Some(GoalState::Active)
    );
    let review = cycle.next_candidate_review(100).unwrap();
    assert_eq!(
        cycle.run_best(
            &[candidate(100, false, review)],
            &blocks,
            || ControlState::Stopped,
            |_| panic!("stop at due")
        ),
        Err(Error::Stopped)
    );
    assert_eq!(cycle.next_candidate_review(100), Some(review));
    cycle
        .recover_control(ControlState::Running, &blocks)
        .unwrap();
    assert!(
        cycle
            .run_best(
                &[candidate(100, false, review)],
                &blocks,
                || ControlState::Running,
                |_| shortage()
            )
            .unwrap()
            .is_some()
    );
    assert_eq!(cycle.next_candidate_review(100), None);
    assert_eq!(cycle.used().evaluations, 3);
}

#[test]
fn phase1_c15_transient_control_failure_retries_only_refutation() {
    let (mut cycle, request, blocks) = action_fixture();
    let spec = move_fixture(&mut cycle, request, &blocks);
    cycle.prepare(spec).unwrap();
    let mut writes = 0;
    cycle
        .recheck_and_start(
            spec.key,
            &blocks,
            || ControlState::Running,
            || Ok(final_check(3 * GIB, 0, true)),
            |_| {
                writes += 1;
                Ok(())
            },
        )
        .unwrap();
    cycle
        .reconcile_move(
            spec.key,
            || ControlState::Running,
            |s| Ok(verified_effect(s)),
        )
        .unwrap();
    let before = Instant { ms: 55, ..LATER };
    cycle
        .record_experience(
            spec.key,
            before,
            &blocks,
            || ControlState::Running,
            || Ok(benefit_samples(before, 5 * GIB)),
        )
        .unwrap();
    let deadline = request.outcome.deadline;
    let mut polls = 0;
    assert_eq!(
        cycle.assess_benefit(
            spec.key,
            deadline,
            &blocks,
            || {
                polls += 1;
                if polls <= 3 {
                    ControlState::Running
                } else {
                    ControlState::Unknown
                }
            },
            || Ok(benefit_samples(deadline, 3 * GIB))
        ),
        Err(Error::Unknown)
    );
    assert_eq!(
        cycle.experience_status(spec.key),
        Some(MemoryStatus::Hypothesis)
    );
    let spent = cycle.used();
    cycle
        .recover_control(ControlState::Running, &blocks)
        .unwrap();
    assert_eq!(
        cycle.assess_benefit(
            spec.key,
            deadline,
            &blocks,
            || ControlState::Running,
            || panic!("reuse accepted counterevidence")
        ),
        Ok(GoalState::Held)
    );
    assert_eq!(
        cycle.experience_status(spec.key),
        Some(MemoryStatus::Refuted)
    );
    assert_eq!(
        cycle.reconcile_move(
            spec.key,
            || ControlState::Running,
            |_| panic!("effect already verified")
        ),
        Ok(ActionState::Verified)
    );
    assert_eq!((cycle.used(), writes), (spent, 1));
}

#[test]
fn phase1_x20_x22_restores_one_discovery_and_effect_ledger_without_replay() {
    let (mut cycle, mut request, blocks) = action_fixture();
    let other = OutcomeKey {
        outcome_id: K.outcome_id + 1,
        ..K
    };
    let cost = Budget {
        evaluations: 1,
        observations: 2,
        ..Budget::default()
    };
    cycle.register_discovery_outcome(other, cost).unwrap();
    let spec = move_fixture(&mut cycle, request, &blocks);
    request.evaluation_id += 10;
    assert_eq!(
        cycle.discover(
            request,
            &blocks,
            || ControlState::Running,
            cost,
            |_| ProbeUsage {
                discovered: Some(other),
                measured: Budget {
                    evaluations: 1,
                    observations: 1,
                    ..Budget::default()
                },
                unknown: Budget {
                    observations: 1,
                    ..Budget::default()
                }
            }
        ),
        Ok(Some(other))
    );
    cycle.prepare(spec).unwrap();
    let mut writes = 0;
    cycle
        .recheck_and_start(
            spec.key,
            &blocks,
            || ControlState::Running,
            || Ok(final_check(3 * GIB, 0, true)),
            |_| {
                writes += 1;
                Err(Error::Unavailable)
            },
        )
        .unwrap();
    assert_eq!(
        cycle.tick(
            request,
            &blocks,
            Wake::Approval,
            None,
            || ControlState::Stopped,
            || panic!("stopped")
        ),
        Some(Err(Error::Stopped))
    );
    let witness = cycle.checkpoint();
    let mut cycle = Cycle::restore_synthetic(
        cycle.checkpoint(),
        &witness,
        2,
        &blocks,
        ControlState::Running,
    )
    .unwrap();
    request.now.boot_id = 2;
    request.outcome.deadline.boot_id = 2;
    let spent = cycle.used();
    assert_eq!(spent.evaluations, 2);
    assert_eq!(cycle.reserved().observations, 1);
    assert_eq!(
        cycle.discover(
            request,
            &blocks,
            || ControlState::Running,
            cost,
            |_| panic!("still stopped")
        ),
        Err(Error::Stopped)
    );
    assert_eq!(
        cycle.recover_control(ControlState::Running, &blocks),
        Err(Error::Unknown)
    );
    let now = Instant { boot_id: 2, ms: 3 };
    let mut proof = verified_effect(spec);
    proof.source.1 = Some(spec.item);
    proof.destination.1 = None;
    proof.copy_committed_at = None;
    proof.removal_committed_at = None;
    proof.observed_at = now;
    proof.non_execution_proven = true;
    proof.measured_usage = Some(Budget::default());
    assert_eq!(
        cycle.reconcile_after_reboot(spec.key, now, &blocks, false, |_| panic!(
            "no permission for read"
        )),
        Err(Error::Denied)
    );
    assert_eq!(
        cycle.reconcile_after_reboot(spec.key, now, &blocks, true, |_| Ok(proof)),
        Ok(ActionState::Cancelled)
    );
    let settled = cycle.used();
    assert_eq!(
        cycle.reconcile_after_reboot(spec.key, now, &blocks, true, |_| panic!(
            "must not read twice"
        )),
        Ok(ActionState::Cancelled)
    );
    assert_eq!(cycle.reserved().write_bytes, 0);
    assert_eq!(cycle.reserved().observations, 1);
    assert_eq!(cycle.used(), settled);
    assert_eq!(
        cycle.discover(
            request,
            &blocks,
            || ControlState::Running,
            cost,
            |_| panic!("explicit resume required")
        ),
        Err(Error::Stopped)
    );
    cycle
        .recover_control(ControlState::Running, &blocks)
        .unwrap();
    assert_eq!(
        cycle.discover(
            request,
            &blocks,
            || ControlState::Running,
            cost,
            |_| panic!("evaluation id must not replay")
        ),
        Err(Error::KeyConflict)
    );
    request.evaluation_id += 1;
    assert_eq!(
        cycle.discover(
            request,
            &blocks,
            || ControlState::Running,
            cost,
            |_| ProbeUsage {
                discovered: Some(other),
                measured: cost,
                unknown: Budget::default()
            }
        ),
        Err(Error::Budget)
    );
    assert_eq!(cycle.used().evaluations, settled.evaluations + 1);
    assert_eq!(cycle.prepare(spec), Ok(ActionState::Cancelled));
    assert_eq!(writes, 1);
}

#[test]
fn phase1_x04_x06_snapshot_rebuild_preserves_refutation_and_excludes_deleted_lineage() {
    let (mut cycle, request, mut blocks) = action_fixture();
    let spec = move_fixture(&mut cycle, request, &blocks);
    cycle.prepare(spec).unwrap();
    cycle
        .recheck_and_start(
            spec.key,
            &blocks,
            || ControlState::Running,
            || Ok(final_check(3 * GIB, 0, true)),
            |_| Ok(()),
        )
        .unwrap();
    cycle
        .reconcile_move(
            spec.key,
            || ControlState::Running,
            |s| Ok(verified_effect(s)),
        )
        .unwrap();
    let before = Instant { ms: 55, ..LATER };
    let input = benefit_samples(before, 5 * GIB);
    let scope = input[0].target_scope.clone();
    let hyp = cycle
        .record_experience(
            spec.key,
            before,
            &blocks,
            || ControlState::Running,
            || Ok(input.clone()),
        )
        .unwrap();
    assert!(
        cycle
            .rebuild_synthetic_index(&blocks, &scope, before, ControlState::Running)
            .unwrap()
            .retained
            .contains(&hyp)
    );
    let mut deleted = blocks.clone();
    deleted.latest_seq = Some(BlockSeq(2));
    deleted.tombstones.insert(Tombstone {
        lineage_key: LineageKey::from_observation_key(input[0].delivery.body.key),
        target_scope: ScopeMask::all(),
        block_seq: BlockSeq(2),
    });
    let mut deletion_first = cycle.clone();
    assert!(
        !deletion_first
            .rebuild_synthetic_index(&deleted, &scope, before, ControlState::Running)
            .unwrap()
            .retained
            .contains(&hyp)
    );
    assert_eq!(
        deletion_first.rebuild_synthetic_index(&blocks, &scope, before, ControlState::Running),
        Err(Error::Unknown)
    );
    let deadline = request.outcome.deadline;
    cycle
        .assess_benefit(
            spec.key,
            deadline,
            &blocks,
            || ControlState::Running,
            || Ok(benefit_samples(deadline, 3 * GIB)),
        )
        .unwrap();
    assert!(
        !cycle
            .rebuild_synthetic_index(&blocks, &scope, deadline, ControlState::Running)
            .unwrap()
            .retained
            .contains(&hyp)
    );
    blocks = deleted;
    let witness = cycle.checkpoint();
    let mut restored = Cycle::restore_synthetic(
        cycle.checkpoint(),
        &witness,
        2,
        &blocks,
        ControlState::Running,
    )
    .unwrap();
    assert_eq!(
        restored.experience_status(spec.key),
        Some(MemoryStatus::Refuted)
    );
    let index = restored
        .rebuild_synthetic_index(
            &blocks,
            &scope,
            Instant { boot_id: 2, ms: 1 },
            ControlState::Running,
        )
        .unwrap();
    assert!(index.retained.is_empty());
    assert_eq!(index.tombstones_preserved, 1);
    assert!(!index.deletion_complete);
}

#[test]
fn phase1_c14_non_model_effect_tokens_are_invalid_before_quota_math() {
    let (mut cycle, request, blocks) = action_fixture();
    let spec = move_fixture(&mut cycle, request, &blocks);
    cycle.prepare(spec).unwrap();
    cycle
        .recheck_and_start(
            spec.key,
            &blocks,
            || ControlState::Running,
            || Ok(final_check(3 * GIB, 0, true)),
            |_| Ok(()),
        )
        .unwrap();
    let mut malformed = verified_effect(spec);
    malformed.measured_usage.as_mut().unwrap().tokens = 1;
    assert_eq!(
        cycle.reconcile_move(spec.key, || ControlState::Running, |_| Ok(malformed)),
        Err(Error::Invalid)
    );
    assert_eq!(cycle.reserved().write_bytes, spec.item.bytes);
    assert_eq!(cycle.used().tokens, 0);
}

#[test]
fn phase1_x22_stop_after_discovery_read_prevents_binding_but_charges_purpose() {
    let (_, request, blocks) = fixture();
    let cost = Budget {
        evaluations: 1,
        observations: 2,
        ..Budget::default()
    };
    let mut cycle = Cycle::new(
        K,
        Budget {
            evaluations: 4,
            observations: 10,
            ..Budget::default()
        },
        WindowConfig {
            max_evaluations: 1,
            ..window(0)
        },
    );
    let mut polls = 0;
    assert_eq!(
        cycle.discover(
            request,
            &blocks,
            || {
                polls += 1;
                if polls == 1 {
                    ControlState::Running
                } else {
                    ControlState::Stopped
                }
            },
            cost,
            |_| ProbeUsage {
                discovered: Some(K),
                measured: cost,
                unknown: Budget::default()
            }
        ),
        Err(Error::Stopped)
    );
    assert_eq!(cycle.used(), cost);
    cycle
        .recover_control(ControlState::Running, &blocks)
        .unwrap();
    let next = Request {
        evaluation_id: request.evaluation_id + 1,
        ..request
    };
    assert_eq!(
        cycle.discover(
            next,
            &blocks,
            || ControlState::Running,
            cost,
            |_| ProbeUsage {
                discovered: Some(K),
                measured: cost,
                unknown: Budget::default()
            }
        ),
        Ok(Some(K))
    );
}
