use hormia_os::{
    adapters::{
        SyntheticItem,
        phase2::{Meter, Stage, World},
    },
    broker::{Body, Broker, Control, Finding, Lease, ResumeRequest},
    domain::{ActionState, Budget, Error, Instant, Target, Task},
};

#[test]
fn broker_defaults_to_denied() {
    let (mut broker, mut control, body) = setup();
    assert_eq!(
        broker.prepare(&mut control, 1, body, units(1), None),
        Err(Error::Denied)
    );
    assert_eq!(broker.purpose_usage(1), (units(0), units(0)));
}

fn target(id: u64) -> Target {
    Target { id, generation: 1 }
}
fn units(n: u64) -> Budget {
    Budget {
        cost_units: n,
        ..Budget::default()
    }
}
fn body() -> Body {
    Body {
        task: Task {
            purpose_id: 1,
            goal_id: 1,
            task_id: 1,
        },
        item: SyntheticItem {
            target: target(10),
            bytes: 5,
            content_id: 9,
        },
        source: target(20),
        destination: target(30),
        implementation: 1,
        contract: 1,
    }
}
fn setup() -> (Broker, Control, Body) {
    let limit = Budget {
        retries: 1,
        ..units(1)
    };
    (
        Broker::default(),
        Control::new([(1, limit)], [((1, 1), limit), ((1, 2), limit)]),
        body(),
    )
}

#[test]
fn broker_key_replay_and_purpose_limit_precede_effects() {
    let (mut broker, mut control, body) = setup();
    let grant = control.grant(body).unwrap();
    assert_eq!(
        broker.prepare(&mut control, 1, body, units(1), Some(&grant)),
        Ok(ActionState::Prepared)
    );
    assert_eq!(
        broker.prepare(&mut control, 1, body, units(1), Some(&grant)),
        Ok(ActionState::Prepared)
    );
    let other = Body {
        destination: target(31),
        ..body
    };
    let other_grant = control.grant(other).unwrap();
    assert_eq!(
        broker.prepare(&mut control, 1, other, units(1), Some(&other_grant)),
        Err(Error::KeyConflict)
    );
    assert_eq!(
        broker.prepare(&mut control, 2, other, units(1), Some(&other_grant)),
        Err(Error::Unknown)
    );
    let another_task = Body {
        item: SyntheticItem {
            target: target(11),
            ..body.item
        },
        task: Task {
            task_id: 2,
            ..body.task
        },
        ..body
    };
    let lease = control.grant(another_task).unwrap();
    assert_eq!(
        broker.prepare(&mut control, 2, another_task, units(1), Some(&lease)),
        Err(Error::Budget)
    );
    assert_eq!(broker.purpose_usage(1), (units(0), units(1)));
}

#[test]
fn broker_start_final_check_cancels_on_parent_change() {
    assert_start_cancelled(0);
}

#[test]
fn broker_start_final_check_cancels_on_expired_window() {
    assert_start_cancelled(1);
}

#[test]
fn broker_start_final_check_cancels_on_replaced_window() {
    assert_start_cancelled(2);
}

fn assert_start_cancelled(fault: u8) {
    let (mut broker, mut control, body) = setup();
    let mut world = World::new(body, at(10));
    control.bind_world(&world).unwrap();
    let grant = control.grant(body).unwrap();
    broker
        .prepare(&mut control, 1, body, units(1), Some(&grant))
        .unwrap();
    let proposed = broker.propose_start(&control, 1, &grant).unwrap();
    match fault {
        0 => world.replace_source_parent(Target {
            generation: 2,
            ..body.source
        }),
        1 => world.set_clock(Some(at(60))),
        _ => control.set_execution_window(at(20), at(50)).unwrap(),
    }
    assert_eq!(
        broker.confirm_start(&mut control, &world, proposed),
        Ok(ActionState::Cancelled)
    );
    assert_eq!(broker.state(1), Some(ActionState::Cancelled));
    assert_eq!(broker.purpose_usage(1), (units(0), units(0)));
    assert_eq!(
        (world.observe().copy_calls, world.observe().remove_calls),
        (0, 0)
    );
}

#[test]
fn broker_stop_and_start_are_ordered_at_commit() {
    for stop_first in [true, false] {
        let (mut broker, mut control, body) = setup();
        let world = World::new(body, at(10));
        control.bind_world(&world).unwrap();
        let grant = control.grant(body).unwrap();
        broker
            .prepare(&mut control, 1, body, units(1), Some(&grant))
            .unwrap();
        let proposed = broker.propose_start(&control, 1, &grant).unwrap();
        if stop_first {
            control.stop().unwrap();
            assert_eq!(
                broker.confirm_start(&mut control, &world, proposed),
                Err(Error::Stopped)
            );
            assert_eq!(broker.state(1), Some(ActionState::Prepared));
        } else {
            assert_eq!(
                broker.confirm_start(&mut control, &world, proposed),
                Ok(ActionState::Started)
            );
            control.stop().unwrap();
            assert_eq!(broker.state(1), Some(ActionState::Started));
        }
        assert_eq!(control.grant(body).err(), Some(Error::Stopped));
    }
}

#[test]
fn broker_invalidation_and_start_use_the_same_checkpoint_cas() {
    for invalidate_first in [true, false] {
        let (mut broker, mut control, body) = setup();
        let world = World::new(body, at(10));
        control.bind_world(&world).unwrap();
        let grant = control.grant(body).unwrap();
        broker
            .prepare(&mut control, 1, body, units(1), Some(&grant))
            .unwrap();
        let proposed = broker.propose_start(&control, 1, &grant).unwrap();
        if invalidate_first {
            control.invalidate().unwrap();
            assert_eq!(
                broker.confirm_start(&mut control, &world, proposed),
                Err(Error::Stale)
            );
            assert_eq!(broker.state(1), Some(ActionState::Prepared));
        } else {
            broker
                .confirm_start(&mut control, &world, proposed)
                .unwrap();
            control.invalidate().unwrap();
            assert_eq!(broker.state(1), Some(ActionState::Started));
        }
    }
}

fn started(broker: &mut Broker, control: &mut Control, world: &World, body: Body) -> Lease {
    let grant = control.grant(body).unwrap();
    broker
        .prepare(control, 1, body, units(1), Some(&grant))
        .unwrap();
    let proposed = broker.propose_start(control, 1, &grant).unwrap();
    assert_eq!(
        broker.confirm_start(control, world, proposed),
        Ok(ActionState::Started)
    );
    grant
}

fn at(ms: u64) -> Instant {
    Instant { boot_id: 1, ms }
}

#[test]
fn broker_copy_overrun_blocks_removal_and_preserves_charges() {
    let body = body();
    let mut broker = Broker::default();
    let mut control = Control::new([(1, units(3))], [((1, 1), units(1)), ((1, 2), units(2))]);
    let mut world = World::new(body, at(10));
    control.bind_world(&world).unwrap();
    let grant = started(&mut broker, &mut control, &world, body);
    world.set_meter(Meter::Exact(units(2)));
    broker
        .effect(&mut control, &mut world, 1, &grant, Stage::Copy)
        .unwrap();
    assert_eq!(
        broker.effect(&mut control, &mut world, 1, &grant, Stage::Remove),
        Err(Error::Budget)
    );
    assert_eq!(world.observe().remove_calls, 0);
    assert_eq!(
        broker.confirm_reconciliation(&mut control, &world, 1),
        Ok(ActionState::Review)
    );
    let settled = broker.snapshot().sequence();
    assert_eq!(
        broker.confirm_reconciliation(&mut control, &world, 1),
        Ok(ActionState::Review)
    );
    assert_eq!(broker.snapshot().sequence(), settled);
    assert_eq!(broker.purpose_usage(1), (units(2), units(0)));
    let other = Body {
        item: SyntheticItem {
            target: target(11),
            ..body.item
        },
        ..body
    };
    let lease = control.grant(other).unwrap();
    assert_eq!(
        broker.prepare(&mut control, 2, other, units(1), Some(&lease)),
        Err(Error::Budget)
    );
    let other_task = Body {
        task: Task {
            task_id: 2,
            ..body.task
        },
        ..other
    };
    let lease = control.grant(other_task).unwrap();
    assert_eq!(
        broker.prepare(&mut control, 2, other_task, units(2), Some(&lease)),
        Err(Error::Budget)
    );
    assert_eq!(
        broker.prepare(&mut control, 2, other_task, units(1), Some(&lease)),
        Ok(ActionState::Prepared)
    );
}

#[test]
fn broker_remove_meter_loss_does_not_erase_known_copy_cost() {
    let body = body();
    let mut broker = Broker::default();
    let mut control = Control::new([(1, units(3))], [((1, 1), units(3))]);
    let mut world = World::new(body, at(10));
    control.bind_world(&world).unwrap();
    let grant = control.grant(body).unwrap();
    broker
        .prepare(&mut control, 1, body, units(3), Some(&grant))
        .unwrap();
    let start = broker.propose_start(&control, 1, &grant).unwrap();
    assert_eq!(
        broker.confirm_start(&mut control, &world, start),
        Ok(ActionState::Started)
    );
    world.set_meter(Meter::Exact(units(1)));
    broker
        .effect(&mut control, &mut world, 1, &grant, Stage::Copy)
        .unwrap();
    world.set_meter(Meter::Unavailable);
    broker
        .effect(&mut control, &mut world, 1, &grant, Stage::Remove)
        .unwrap();
    broker
        .confirm_reconciliation(&mut control, &world, 1)
        .unwrap();
    assert_eq!(broker.purpose_usage(1), (units(1), units(2)));
    let after = broker.snapshot().sequence();
    broker
        .confirm_reconciliation(&mut control, &world, 1)
        .unwrap();
    assert_eq!(broker.snapshot().sequence(), after);
    assert_eq!(broker.purpose_usage(1), (units(1), units(2)));
    assert_eq!(world.observe().remove_calls, 1);
}

#[test]
fn broker_unknown_copy_meter_blocks_removal_and_holds_reservation() {
    for meter in [
        Meter::Unavailable,
        Meter::Partial {
            used: units(0),
            unknown: units(1),
        },
    ] {
        let (mut broker, mut control, body) = setup();
        let mut world = World::new(body, at(10));
        control.bind_world(&world).unwrap();
        let grant = started(&mut broker, &mut control, &world, body);
        world.set_meter(meter);
        broker
            .effect(&mut control, &mut world, 1, &grant, Stage::Copy)
            .unwrap();
        assert_eq!(
            broker.effect(&mut control, &mut world, 1, &grant, Stage::Remove),
            Err(Error::Unknown)
        );
        assert_eq!(world.observe().remove_calls, 0);
        assert_eq!(
            broker.confirm_reconciliation(&mut control, &world, 1),
            Ok(ActionState::Review)
        );
        assert_eq!(broker.purpose_usage(1), (units(0), units(1)));
    }
}

#[test]
fn broker_stop_before_copy_or_after_copy_blocks_the_next_effect() {
    for stop_first in [true, false] {
        let (mut broker, mut control, body) = setup();
        let mut world = World::new(body, at(10));
        control.bind_world(&world).unwrap();
        let grant = started(&mut broker, &mut control, &world, body);
        if !stop_first {
            broker
                .effect(&mut control, &mut world, 1, &grant, Stage::Copy)
                .unwrap();
        }
        control.stop().unwrap();
        let next = if stop_first {
            Stage::Copy
        } else {
            Stage::Remove
        };
        assert_eq!(
            broker.effect(&mut control, &mut world, 1, &grant, next),
            Err(Error::Stopped)
        );
        let physical = world.observe();
        assert_eq!(physical.copy_calls, u64::from(!stop_first));
        assert_eq!(physical.remove_calls, 0);
        assert_eq!(physical.source, Some(body.item));
        assert_eq!(physical.destination, (!stop_first).then_some(body.item));
        assert!(physical.protected_unchanged);
    }
}

#[test]
fn broker_half_open_window_and_durability_are_enforced_for_each_effect() {
    for (copy_finished, expected) in [(59, Ok(())), (60, Err(Error::Partial))] {
        let (mut broker, mut control, body) = setup();
        let mut world = World::new(body, at(50));
        control.bind_world(&world).unwrap();
        let grant = started(&mut broker, &mut control, &world, body);
        world.complete_next_at(Some(at(copy_finished)));
        assert_eq!(
            broker.effect(&mut control, &mut world, 1, &grant, Stage::Copy),
            expected
        );
        world.set_clock(Some(at(60)));
        assert_eq!(
            broker.effect(&mut control, &mut world, 1, &grant, Stage::Remove),
            Err(Error::Stale)
        );
        assert_eq!(world.observe().remove_calls, 0);
        assert_eq!(world.observe().source, Some(body.item));
    }
    let (mut broker, mut control, body) = setup();
    let mut world = World::new(body, at(10));
    control.bind_world(&world).unwrap();
    let grant = started(&mut broker, &mut control, &world, body);
    world.fail_next_sync();
    assert_eq!(
        broker.effect(&mut control, &mut world, 1, &grant, Stage::Copy),
        Err(Error::Unknown)
    );
    assert_eq!(
        broker.effect(&mut control, &mut world, 1, &grant, Stage::Remove),
        Err(Error::Unknown)
    );
    assert_eq!(world.observe().remove_calls, 0);
    assert_eq!(world.observe().copy_calls, 1);
}

#[test]
fn broker_recovery_distinguishes_no_call_partial_and_unknown() {
    for (invoke, meter, state, used, held) in [
        (false, Meter::Unavailable, ActionState::NotRun, 0, 0),
        (true, Meter::Exact(units(1)), ActionState::Review, 1, 0),
        (
            true,
            Meter::Partial {
                used: units(0),
                unknown: units(1),
            },
            ActionState::Review,
            0,
            1,
        ),
        (true, Meter::Unavailable, ActionState::Review, 0, 1),
    ] {
        let (mut broker, mut control, body) = setup();
        let mut world = World::new(body, at(10));
        control.bind_world(&world).unwrap();
        let grant = started(&mut broker, &mut control, &world, body);
        if invoke {
            world.set_meter(meter);
            broker
                .effect(&mut control, &mut world, 1, &grant, Stage::Copy)
                .unwrap();
        }
        let snapshot = broker.snapshot();
        control.stop().unwrap();
        let mut restored = Broker::restore(snapshot, &mut control).unwrap();
        assert_eq!(
            restored.confirm_reconciliation(&mut control, &world, 1),
            Ok(state)
        );
        assert_eq!(
            restored.confirm_reconciliation(&mut control, &world, 1),
            Ok(state)
        );
        assert_eq!(restored.purpose_usage(1), (units(used), units(held)));
        assert_eq!(world.observe().copy_calls, u64::from(invoke));
        assert_eq!(world.observe().remove_calls, 0);
    }
}

#[test]
fn broker_verified_move_recovers_after_a_result_record_failure_without_replay() {
    let (mut broker, mut control, body) = setup();
    let mut world = World::new(body, at(10));
    control.bind_world(&world).unwrap();
    let grant = started(&mut broker, &mut control, &world, body);
    world.set_meter(Meter::Exact(units(1)));
    broker
        .effect(&mut control, &mut world, 1, &grant, Stage::Copy)
        .unwrap();
    broker
        .effect(&mut control, &mut world, 1, &grant, Stage::Remove)
        .unwrap();
    world.set_clock(Some(Instant { boot_id: 2, ms: 0 }));
    let mut restored = Broker::restore(broker.snapshot(), &mut control).unwrap();
    control.fail_record_at(restored.snapshot().sequence() + 2);
    assert_eq!(
        restored.confirm_reconciliation(&mut control, &world, 1),
        Err(Error::Unavailable)
    );
    assert_eq!(restored.state(1), Some(ActionState::Checking));
    assert_eq!(restored.purpose_usage(1), (units(0), units(1)));
    assert_eq!(
        restored.confirm_reconciliation(&mut control, &world, 1),
        Ok(ActionState::Verified)
    );
    assert_eq!(restored.purpose_usage(1), (units(1), units(0)));
    assert_eq!(world.observe().remove_calls, 1);
    assert_eq!(world.observe().copy_calls, 1);
    assert_eq!(world.observe().source, None);
    assert_eq!(world.observe().destination, Some(body.item));
}

#[test]
fn broker_stale_snapshot_and_old_writer_cannot_replace_latest_checkpoint() {
    let (mut broker, mut control, body) = setup();
    let mut world = World::new(body, at(10));
    control.bind_world(&world).unwrap();
    let stale = broker.snapshot();
    let grant = started(&mut broker, &mut control, &world, body);
    let latest = broker.snapshot();
    assert_eq!(
        Broker::restore(stale, &mut control).err(),
        Some(Error::Unavailable)
    );
    assert_eq!(control.grant(body).err(), Some(Error::Unavailable));
    let mut recovered = Broker::restore(latest, &mut control).unwrap();
    assert_eq!(
        broker.confirm_reconciliation(&mut control, &world, 1),
        Err(Error::Unavailable)
    );
    assert_eq!(
        recovered.effect(&mut control, &mut world, 1, &grant, Stage::Copy),
        Err(Error::Stopped)
    );
    assert_eq!(
        recovered.confirm_reconciliation(&mut control, &world, 1),
        Ok(ActionState::NotRun)
    );
}

#[test]
fn broker_resume_binds_audit_and_replays_old_key_without_effects() {
    let (mut broker, mut control, body) = setup();
    let mut world = World::new(body, at(10));
    control.bind_world(&world).unwrap();
    let grant = started(&mut broker, &mut control, &world, body);
    broker
        .effect(&mut control, &mut world, 1, &grant, Stage::Copy)
        .unwrap();
    let mut rebuilt = Broker::restore(broker.snapshot(), &mut control).unwrap();
    control.stop().unwrap();
    assert_eq!(
        rebuilt.effect(&mut control, &mut world, 1, &grant, Stage::Remove),
        Err(Error::Stopped)
    );
    assert_eq!(
        rebuilt.confirm_reconciliation(&mut control, &world, 1),
        Ok(ActionState::Review)
    );
    let pair = control.epoch();
    let confirmation = control.confirm_resume().unwrap();
    assert_eq!(control.epoch(), pair);
    let request = ResumeRequest {
        id: 1,
        version: Some(1),
        expected: pair,
        confirmation: Some(&confirmation),
    };
    assert_eq!(control.resume(&rebuilt, false, request), Err(Error::Denied));
    control.fail_next_resume_audit();
    assert_eq!(
        control.resume(&rebuilt, true, request),
        Err(Error::Unavailable)
    );
    assert_eq!(control.grant(body).err(), Some(Error::Stopped));
    assert_eq!(control.epoch(), pair);
    control.resume(&rebuilt, true, request).unwrap();
    assert_eq!(control.epoch().control_seq, pair.control_seq + 1);
    assert_eq!(control.epoch().stop_generation, pair.stop_generation);
    assert_eq!(
        control.resume(
            &rebuilt,
            true,
            ResumeRequest {
                version: None,
                ..request
            }
        ),
        Err(Error::KeyConflict)
    );
    assert_eq!(
        control.resume(
            &rebuilt,
            false,
            ResumeRequest {
                version: None,
                ..request
            }
        ),
        Err(Error::Denied)
    );
    let next = control.grant(body).unwrap();
    assert_eq!(
        rebuilt.prepare(&mut control, 1, body, units(1), Some(&next)),
        Ok(ActionState::Review)
    );
    assert_eq!(
        rebuilt.retry(&mut control, 1, units(1), &next),
        Err(Error::Stale)
    );
    assert_eq!(
        rebuilt.effect(&mut control, &mut world, 1, &grant, Stage::Remove),
        Err(Error::Stale)
    );
    assert_eq!(rebuilt.purpose_usage(1), (units(0), units(1)));
    assert_eq!(world.observe().copy_calls, 1);
    assert_eq!(world.observe().remove_calls, 0);
    control.stop().unwrap();
    assert_eq!(control.resume(&rebuilt, true, request), Err(Error::Stopped));
}

#[test]
fn broker_resume_replay_cannot_adopt_a_later_successful_generation() {
    let (broker, mut control, body) = setup();
    let world = World::new(body, at(10));
    control.bind_world(&world).unwrap();
    control.stop().unwrap();
    let first = control.confirm_resume().unwrap();
    let original = ResumeRequest {
        id: 1,
        version: Some(1),
        expected: control.epoch(),
        confirmation: Some(&first),
    };
    assert_eq!(control.resume(&broker, true, original), Ok(()));
    let first_active = control.epoch();
    assert_eq!(control.resume(&broker, true, original), Ok(()));
    assert_eq!(control.epoch(), first_active);
    control.stop().unwrap();
    let stopped = control.epoch();
    assert_eq!(control.resume(&broker, true, original), Err(Error::Stopped));
    assert_eq!(control.epoch(), stopped);
    let second = control.confirm_resume().unwrap();
    let replacement = ResumeRequest {
        id: 2,
        expected: stopped,
        confirmation: Some(&second),
        ..original
    };
    assert_eq!(control.resume(&broker, true, replacement), Ok(()));
    let second_active = control.epoch();
    assert_eq!(control.resume(&broker, true, original), Err(Error::Stale));
    assert_eq!(control.epoch(), second_active);
    assert_eq!(control.resume(&broker, true, replacement), Ok(()));
    assert_eq!(control.epoch(), second_active);
}

#[test]
fn broker_untrusted_writer_basis_precedes_stale_resume_approval() {
    let (broker, mut control, body) = setup();
    let world = World::new(body, at(10));
    control.bind_world(&world).unwrap();
    control.stop().unwrap();
    let old = control.confirm_resume().unwrap();
    let request = ResumeRequest {
        id: 1,
        version: Some(1),
        expected: control.epoch(),
        confirmation: Some(&old),
    };
    let rebuilt = Broker::restore(broker.snapshot(), &mut control).unwrap();
    let before = control.epoch();
    assert_eq!(
        control.resume(&broker, true, request),
        Err(Error::Unavailable)
    );
    assert_eq!(control.resume(&rebuilt, true, request), Err(Error::Stale));
    assert_eq!(control.epoch(), before);
    assert_eq!(control.grant(body).err(), Some(Error::Stopped));
}

#[test]
fn broker_unreadable_control_allows_candidate_but_not_reconciliation_commit() {
    let (mut broker, mut control, body) = setup();
    let mut world = World::new(body, at(10));
    control.bind_world(&world).unwrap();
    let grant = started(&mut broker, &mut control, &world, body);
    world.set_meter(Meter::Exact(units(1)));
    broker
        .effect(&mut control, &mut world, 1, &grant, Stage::Copy)
        .unwrap();
    let before = broker.snapshot().sequence();
    control.set_stored_control_version(None);
    assert_eq!(broker.reconcile(&control, &world, 1), Ok(Finding::Partial));
    assert_eq!(
        broker.confirm_reconciliation(&mut control, &world, 1),
        Err(Error::Unavailable)
    );
    assert_eq!(broker.snapshot().sequence(), before);
    assert_eq!(broker.state(1), Some(ActionState::Started));
    assert_eq!(broker.purpose_usage(1), (units(0), units(1)));
    assert_eq!(world.observe().remove_calls, 0);
    control.set_stored_control_version(Some(2));
    world.replace_destination_item(None);
    assert_eq!(
        broker.confirm_reconciliation(&mut control, &world, 1),
        Ok(ActionState::Review)
    );
    assert_eq!(broker.finding(1), Some(Finding::Unknown));
    assert_eq!(world.observe().remove_calls, 0);
}

#[test]
fn broker_resume_rechecks_both_generations_and_separate_schema_versions() {
    let (broker, mut control, body) = setup();
    let world = World::new(body, at(10));
    control.bind_world(&world).unwrap();
    control.stop().unwrap();
    let confirmation = control.confirm_resume().unwrap();
    let old = control.epoch();
    control.invalidate().unwrap();
    let now = control.epoch();
    assert_eq!(old.stop_generation, now.stop_generation);
    assert_eq!(
        control.resume(
            &broker,
            true,
            ResumeRequest {
                id: 1,
                version: Some(1),
                expected: now,
                confirmation: Some(&confirmation)
            }
        ),
        Err(Error::Stale)
    );
    let confirmation = control.confirm_resume().unwrap();
    control.stop().unwrap();
    let current = control.epoch();
    assert_eq!(
        control.resume(
            &broker,
            true,
            ResumeRequest {
                id: 2,
                version: Some(1),
                expected: now,
                confirmation: Some(&confirmation)
            }
        ),
        Err(Error::Stale)
    );
    let confirmation = control.confirm_resume().unwrap();
    control.set_stored_control_version(Some(99));
    let request = ResumeRequest {
        id: 3,
        version: Some(1),
        expected: current,
        confirmation: Some(&confirmation),
    };
    assert_eq!(
        control.resume(
            &broker,
            true,
            ResumeRequest {
                version: None,
                ..request
            }
        ),
        Err(Error::Invalid)
    );
    assert_eq!(
        control.resume(&broker, true, ResumeRequest { id: 4, ..request }),
        Err(Error::Unavailable)
    );
    control.stop().unwrap();
    assert!(control.epoch().stop_generation > current.stop_generation);
    control.set_stored_control_version(Some(2));
    let confirmation = control.confirm_resume().unwrap();
    assert_eq!(
        control.resume(
            &broker,
            true,
            ResumeRequest {
                id: 5,
                expected: control.epoch(),
                confirmation: Some(&confirmation),
                ..request
            }
        ),
        Ok(())
    );
}

#[test]
fn broker_not_run_requires_separate_retry_with_fresh_grant_and_reservation() {
    let (mut broker, mut control, body) = setup();
    let mut world = World::new(body, at(10));
    control.bind_world(&world).unwrap();
    let old = started(&mut broker, &mut control, &world, body);
    assert_eq!(
        broker.confirm_reconciliation(&mut control, &world, 1),
        Ok(ActionState::NotRun)
    );
    assert_eq!(
        broker.prepare(&mut control, 1, body, units(1), Some(&old)),
        Ok(ActionState::NotRun)
    );
    assert_eq!(
        broker.retry(&mut control, 1, units(1), &old),
        Err(Error::Stale)
    );
    let fresh = control.grant(body).unwrap();
    assert_eq!(
        broker.retry(&mut control, 1, units(1), &fresh),
        Ok(ActionState::Prepared)
    );
    let start = broker.propose_start(&control, 1, &fresh).unwrap();
    broker.confirm_start(&mut control, &world, start).unwrap();
    assert_eq!(
        broker.effect(&mut control, &mut world, 1, &old, Stage::Copy),
        Err(Error::Denied)
    );
    assert_eq!(
        broker.effect(&mut control, &mut world, 1, &fresh, Stage::Copy),
        Ok(())
    );
    assert_eq!(world.observe().copy_calls, 1);
}

#[test]
fn broker_checkpoint_response_loss_preserves_history_and_fences_old_writer() {
    let (mut broker, mut control, body) = setup();
    let mut world = World::new(body, at(10));
    control.bind_world(&world).unwrap();
    let grant = control.grant(body).unwrap();
    broker
        .prepare(&mut control, 1, body, units(1), Some(&grant))
        .unwrap();
    let start = broker.propose_start(&control, 1, &grant).unwrap();
    control.lose_checkpoint_response_at(broker.snapshot().sequence() + 1);
    assert_eq!(
        broker.confirm_start(&mut control, &world, start),
        Err(Error::Unavailable)
    );
    assert_eq!(
        broker.effect(&mut control, &mut world, 1, &grant, Stage::Copy),
        Err(Error::Unavailable)
    );
    assert_eq!(world.observe().copy_calls, 0);
    let mut rebuilt = Broker::restore(broker.snapshot(), &mut control).unwrap();
    assert_eq!(rebuilt.state(1), Some(ActionState::Started));
    assert_eq!(rebuilt.purpose_usage(1), (units(0), units(1)));
    assert_eq!(
        rebuilt.confirm_reconciliation(&mut control, &world, 1),
        Ok(ActionState::NotRun)
    );
    assert_eq!(
        broker.confirm_reconciliation(&mut control, &world, 1),
        Err(Error::Unavailable)
    );
}

#[test]
fn broker_unconfirmed_preparation_cannot_start_or_consume_budget() {
    let (mut broker, mut control, body) = setup();
    let world = World::new(body, at(10));
    control.bind_world(&world).unwrap();
    let grant = control.grant(body).unwrap();
    control.interrupt_checkpoint_at(broker.snapshot().sequence() + 1);
    assert_eq!(
        broker.prepare(&mut control, 1, body, units(1), Some(&grant)),
        Err(Error::Unavailable)
    );
    assert_eq!(
        broker.propose_start(&control, 1, &grant).err(),
        Some(Error::Unavailable)
    );
    let rebuilt = Broker::restore(broker.snapshot(), &mut control).unwrap();
    assert_eq!(rebuilt.state(1), None);
    assert_eq!(rebuilt.purpose_usage(1), (units(0), units(0)));
    assert_eq!(world.observe().copy_calls, 0);
}

#[test]
fn broker_effect_fails_closed_on_uncontrolled_targets_or_source_replacement() {
    for fault in 0..4 {
        let (mut broker, mut control, body) = setup();
        let mut world = World::new(body, at(10));
        control.bind_world(&world).unwrap();
        let grant = started(&mut broker, &mut control, &world, body);
        let expected = match fault {
            0 => {
                world.set_effect_preconditions(false, true, true);
                Error::Denied
            }
            1 => {
                world.set_effect_preconditions(true, false, true);
                Error::Denied
            }
            2 => {
                world.set_effect_preconditions(true, true, false);
                Error::Denied
            }
            _ => {
                world.replace_source_parent(Target {
                    generation: 2,
                    ..body.source
                });
                Error::Stale
            }
        };
        assert_eq!(
            broker.effect(&mut control, &mut world, 1, &grant, Stage::Copy),
            Err(expected)
        );
        assert_eq!(world.observe().copy_calls, 0);
        assert_eq!(world.observe().source, Some(body.item));
    }
}

#[test]
fn broker_independent_reread_prevents_success_after_a_nominal_move() {
    let (mut broker, mut control, body) = setup();
    let mut world = World::new(body, at(10));
    control.bind_world(&world).unwrap();
    let grant = started(&mut broker, &mut control, &world, body);
    world.set_meter(Meter::Exact(units(1)));
    broker
        .effect(&mut control, &mut world, 1, &grant, Stage::Copy)
        .unwrap();
    broker
        .effect(&mut control, &mut world, 1, &grant, Stage::Remove)
        .unwrap();
    world.replace_destination_item(Some(SyntheticItem {
        content_id: body.item.content_id + 1,
        ..body.item
    }));
    assert_eq!(
        broker.confirm_reconciliation(&mut control, &world, 1),
        Ok(ActionState::Review)
    );
    assert_eq!(broker.finding(1), Some(Finding::Unknown));
    assert_eq!(world.observe().copy_calls, 1);
    assert_eq!(world.observe().remove_calls, 1);
}

#[test]
fn broker_not_run_cannot_escape_retry_accounting_via_another_key() {
    let (mut broker, mut control, body) = setup();
    let world = World::new(body, at(10));
    control.bind_world(&world).unwrap();
    let _ = started(&mut broker, &mut control, &world, body);
    assert_eq!(
        broker.confirm_reconciliation(&mut control, &world, 1),
        Ok(ActionState::NotRun)
    );
    let fresh = control.grant(body).unwrap();
    assert_eq!(
        broker.prepare(&mut control, 2, body, units(1), Some(&fresh)),
        Err(Error::KeyConflict)
    );
    assert_eq!(broker.state(2), None);
    assert_eq!(broker.purpose_usage(1), (units(0), units(0)));
}

#[test]
fn broker_snapshot_from_a_different_supervisor_cannot_replace_a_matching_history() {
    let (mut broker, mut control, body) = setup();
    let (mut other, mut separate, _) = setup();
    let world = World::new(body, at(10));
    let other_world = World::new(body, at(10));
    control.bind_world(&world).unwrap();
    separate.bind_world(&other_world).unwrap();
    let _ = started(&mut broker, &mut control, &world, body);
    let _ = started(&mut other, &mut separate, &other_world, body);
    assert_eq!(
        Broker::restore(other.snapshot(), &mut control).err(),
        Some(Error::Unavailable)
    );
    assert!(Broker::restore(broker.snapshot(), &mut control).is_ok());
}

#[test]
fn broker_same_boot_clock_regression_cannot_reopen_an_expired_window() {
    let (mut broker, mut control, body) = setup();
    let mut world = World::new(body, at(10));
    control.bind_world(&world).unwrap();
    let grant = started(&mut broker, &mut control, &world, body);
    world.set_clock(Some(at(60)));
    assert_eq!(
        broker.effect(&mut control, &mut world, 1, &grant, Stage::Copy),
        Err(Error::Stale)
    );
    world.set_clock(Some(at(59)));
    assert_eq!(
        broker.effect(&mut control, &mut world, 1, &grant, Stage::Copy),
        Err(Error::Unknown)
    );
    assert_eq!(world.observe().copy_calls, 0);
}

#[test]
fn broker_new_boot_requires_fresh_window_and_separate_resume() {
    let (mut broker, mut control, body) = setup();
    let mut world = World::new(body, at(10));
    control.bind_world(&world).unwrap();
    let old = started(&mut broker, &mut control, &world, body);
    let boot = |ms| Instant { boot_id: 2, ms };
    world.set_clock(Some(boot(5)));
    assert_eq!(
        broker.effect(&mut control, &mut world, 1, &old, Stage::Copy),
        Err(Error::Stale)
    );
    let mut broker = Broker::restore(broker.snapshot(), &mut control).unwrap();
    assert_eq!(
        broker.confirm_reconciliation(&mut control, &world, 1),
        Ok(ActionState::NotRun)
    );
    control.set_execution_window(boot(5), boot(10)).unwrap();
    assert_eq!(control.grant(body).err(), Some(Error::Stopped));
    let confirmation = control.confirm_resume().unwrap();
    control
        .resume(
            &broker,
            true,
            ResumeRequest {
                id: 1,
                version: Some(1),
                expected: control.epoch(),
                confirmation: Some(&confirmation),
            },
        )
        .unwrap();
    let fresh = control.grant(body).unwrap();
    broker.retry(&mut control, 1, units(1), &fresh).unwrap();
    let start = broker.propose_start(&control, 1, &fresh).unwrap();
    broker.confirm_start(&mut control, &world, start).unwrap();
    assert_eq!(
        broker.effect(&mut control, &mut world, 1, &fresh, Stage::Copy),
        Ok(())
    );
    assert_eq!(world.observe().copy_calls, 1);
}

#[test]
fn broker_migration_marker_blocks_transition_and_cannot_resume_itself() {
    let (mut broker, mut control, body) = setup();
    let world = World::new(body, at(10));
    control.bind_world(&world).unwrap();
    let _ = started(&mut broker, &mut control, &world, body);
    control.set_migration_marker(true).unwrap();
    assert_eq!(
        broker.confirm_reconciliation(&mut control, &world, 1),
        Err(Error::Unavailable)
    );
    let c = control.confirm_resume().unwrap();
    assert_eq!(
        control.resume(
            &broker,
            true,
            ResumeRequest {
                id: 1,
                version: Some(1),
                expected: control.epoch(),
                confirmation: Some(&c)
            }
        ),
        Err(Error::Unavailable)
    );
    control.stop().unwrap();
    control.set_migration_marker(false).unwrap();
    assert_eq!(control.grant(body).err(), Some(Error::Stopped));
    assert_eq!(broker.state(1), Some(ActionState::Started));
    assert_eq!(
        broker.confirm_reconciliation(&mut control, &world, 1),
        Ok(ActionState::NotRun)
    );
    assert_eq!(world.observe().copy_calls, 0);
}

#[test]
fn broker_copy_receipt_must_be_confirmed_before_removal() {
    let (mut broker, mut control, body) = setup();
    let mut world = World::new(body, at(10));
    control.bind_world(&world).unwrap();
    let grant = started(&mut broker, &mut control, &world, body);
    control.fail_record_at(broker.snapshot().sequence() + 1);
    assert_eq!(
        broker.effect(&mut control, &mut world, 1, &grant, Stage::Copy),
        Err(Error::Unavailable)
    );
    assert_eq!(
        broker.effect(&mut control, &mut world, 1, &grant, Stage::Remove),
        Err(Error::Unavailable)
    );
    assert_eq!(world.observe().copy_calls, 1);
    assert_eq!(world.observe().remove_calls, 0);
    assert_eq!(
        broker.confirm_reconciliation(&mut control, &world, 1),
        Ok(ActionState::Review)
    );
    assert_eq!(world.observe().source, Some(body.item));
}
