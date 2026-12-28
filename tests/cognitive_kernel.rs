use GoalEvent::*;
use GoalState::*;
use hormia_os::{cognition::kernel::*, domain::*};

const fn at(ms: u64) -> Instant {
    Instant { boot_id: 1, ms }
}
const K: Outcome = Outcome {
    purpose_id: 1,
    target: Target {
        id: 7,
        generation: 2,
    },
    deadline: at(50),
};
const E: Evaluation = Evaluation {
    purpose_id: 1,
    evaluation_id: 3,
};
fn case(observations: &[Delivery]) -> Case<'_> {
    Case {
        outcome: K,
        goal: Goal {
            id: 42,
            state: Active,
        },
        control: ControlState::Running,
        admission: Admission::Bound(E, K, Ok(())),
        change_check: Ok(()),
        effect: Effect::NoChange,
        now: Some(at(10)),
        required: 5,
        observations,
        refuted: &[],
        prior_basis: &[],
        independent_recheck: true,
        schedule_complete: true,
    }
}
fn sample(n: u64, fact: Fact) -> Delivery {
    Delivery {
        body: Observation {
            key: ObservationKey {
                source_id: n,
                cause_id: n,
                observation_id: 1,
            },
            target: K.target,
            observed_at: at(5),
            valid_until: at(20),
            fact,
        },
        receipt: Receipt {
            received_at: at(10),
            sequence: 1,
            collection_id: 1,
            delivery_id: 1,
        },
    }
}
#[test]
fn gate_budget_before_evaluation() {
    let data = [sample(1, Fact::FreeBytes(2))];
    let mut c = case(&data);
    c.admission = Admission::Refused(Error::Budget);
    let d = assess(&c);
    assert_eq!((d.reason, d.event), (Some(Error::Budget), Some(Blocked)));
    assert_eq!((d.evaluation, d.need), (None, None));
    assert!(d.evidence.is_empty());
    c.goal.state = Absent;
    assert_eq!(assess(&c).event, None);
    for (stage, key) in [
        (Admission::Unbound(E, Error::Budget), None),
        (Admission::Bound(E, K, Err(Error::Budget)), Some(K)),
    ] {
        c.admission = stage;
        let d = assess(&c);
        assert_eq!(
            (d.evaluation, d.bound, d.reason, d.need),
            (Some(E), key, Some(Error::Budget), None)
        );
    }
}
#[test]
fn gate_control_and_binding() {
    let mut c = case(&[]);
    for control in [ControlState::Stopped, ControlState::Unknown] {
        c.control = control;
        let d = assess(&c);
        assert_eq!(
            (d.reason, d.event, d.evaluation),
            (control.blocker(), Some(Blocked), Some(E))
        );
    }
    c.control = ControlState::Running;
    c.admission = Admission::Bound(
        E,
        Outcome {
            deadline: at(51),
            ..K
        },
        Ok(()),
    );
    assert_eq!(assess(&c).reason, Some(Error::Invalid));
}

fn facts(free: u64, q: u64) -> [Delivery; 3] {
    [
        sample(1, Fact::FreeBytes(free)),
        sample(2, Fact::ProtectedOriginalIntact(true)),
        sample(
            3,
            Fact::ScheduledConsumption {
                at: at(40),
                bytes: q,
            },
        ),
    ]
}
#[test]
fn facts_unknown_freshness() {
    let mut data = facts(6, 0);
    data[0].receipt.received_at = at(20);
    for now in [
        None,
        Some(at(20)),
        Some(at(4)),
        Some(Instant { boot_id: 2, ms: 10 }),
        Some(at(50)),
    ] {
        let d = assess(&Case { now, ..case(&data) });
        assert_eq!(
            d.reason,
            Some(if now.is_none() {
                Error::Unknown
            } else {
                Error::Stale
            })
        );
        assert_eq!(d.event, Some(Blocked));
    }
    data[0].body.target.generation += 1;
    assert_eq!(assess(&case(&data)).reason, Some(Error::Stale));
}
#[test]
fn facts_unrelated_signals() {
    let mut data = facts(3, 0);
    for x in &mut data {
        x.body.target.id += 1;
    }
    let d = assess(&case(&data));
    assert_eq!((d.event, d.need, d.reason), (None, None, None));
    assert!(d.evidence.is_empty());
    assert_eq!(d.evaluation, Some(E));
}
#[test]
fn facts_shortage_schedule_and_protection() {
    for (free, q, need) in [
        (5, 0, Need::Sufficient),
        (6, 2, Need::Forecast),
        (3, 0, Need::Current),
        (6, u64::MAX, Need::Forecast),
    ] {
        assert_eq!(assess(&case(&facts(free, q))).need, Some(need));
    }
    let data = facts(6, 0);
    let mut c = case(&data[..2]);
    c.schedule_complete = false;
    assert_eq!(assess(&c).reason, Some(Error::Unknown));
    let low = facts(3, 0);
    c.observations = &low[..2];
    assert_eq!(assess(&c).need, Some(Need::Current));
    c.observations = &low[..1];
    assert_eq!(assess(&c).event, Some(Blocked));
}
#[test]
fn facts_deterministic_replay_and_conflict() {
    let mut data = facts(6, 2).to_vec();
    let first = assess(&case(&data));
    assert_eq!(first.evidence.len(), 3);
    let mut copy = data[0];
    copy.receipt.delivery_id = 23;
    data.push(copy);
    data.reverse();
    assert_eq!(assess(&case(&data)), first);
    data[0].body.target.id += 1;
    let d = assess(&case(&data));
    assert_eq!(d.quarantine, vec![copy.body.key]);
    assert_eq!(
        (d.reason, d.event),
        (Some(Error::KeyConflict), Some(Blocked))
    );
    data.reverse();
    assert_eq!(assess(&case(&data)), d);
}
#[test]
fn facts_refutation_and_sensor_updates() {
    let mut data = facts(3, 0).to_vec();
    let lost = [data[0].body.key];
    assert_eq!(
        assess(&Case {
            refuted: &lost,
            ..case(&data)
        })
        .reason,
        Some(Error::Stale)
    );
    let mut new = sample(4, Fact::FreeBytes(6));
    new.body.observed_at = at(8);
    data.push(new);
    assert_eq!(assess(&case(&data)).reason, Some(Error::Unknown));
    data[3].body.key.source_id = 1;
    let d = assess(&case(&data));
    assert_eq!(d.need, Some(Need::Sufficient));
    assert!(!d.evidence.contains(&lost[0]));
}
#[test]
fn goals_forbidden_transitions() {
    for state in [Dropped, Satisfied] {
        let mut c = case(&[]);
        let data = facts(3, 0);
        c.observations = &data;
        c.goal.state = state;
        let d = assess(&c);
        assert_eq!((d.event, d.reason), (None, Some(Error::Invalid)));
    }
    let data = facts(6, 0);
    let mut c = case(&data);
    c.goal.state = Held;
    c.change_check = Err(Error::Denied);
    let event = assess(&c).event.unwrap();
    assert_ne!(event, ResolvedWithoutChange);
    let reason = HeldClosure::IndependentNaturalResolution;
    assert_eq!(
        Held.apply(event),
        Some(GoalChange::AtomicViaActive {
            reason,
            end: Dropped
        })
    );
}
#[test]
fn goals_merge_hold_resume_and_policy_denial() {
    let data = facts(3, 0);
    let mut c = case(&data);
    for (state, event) in [
        (Absent, Some(NeedConfirmed)),
        (Active, None),
        (Held, Some(HoldClearedAndNeedReconfirmed)),
    ] {
        c.goal.state = state;
        let d = assess(&c);
        assert_eq!((d.goal.id, d.event, d.reason), (42, event, None));
    }
    for e in [Error::Denied, Error::Budget, Error::ModelUnavailable] {
        c.change_check = Err(e);
        c.goal.state = Active;
        assert_eq!(
            (assess(&c).event, assess(&c).reason),
            (Some(Blocked), Some(e))
        );
        c.goal.state = Held;
        assert_eq!(assess(&c).event, None);
    }
}
#[test]
fn goals_partial_vs_known_no_effect() {
    let data = facts(6, 0);
    let mut c = case(&data);
    assert_eq!(assess(&c).event, Some(ResolvedWithoutChange));
    for (effect, e) in [
        (Effect::Partial, Error::Partial),
        (Effect::Unknown, Error::Unknown),
    ] {
        c.effect = effect;
        let d = assess(&c);
        assert_eq!((d.event, d.reason), (Some(Blocked), Some(e)));
    }
    c.effect = Effect::NoChange;
    c.goal.state = Absent;
    assert_eq!(assess(&c).event, None);
}
#[test]
fn goals_independence_required() {
    let data = facts(6, 0);
    let mut c = case(&data);
    c.independent_recheck = false;
    assert_eq!(assess(&c).reason, Some(Error::Unknown));
    c.independent_recheck = true;
    for (source_id, cause_id) in [(1, 9), (9, 1)] {
        let prior = [ObservationKey {
            source_id,
            cause_id,
            observation_id: 4,
        }];
        assert_eq!(
            assess(&Case {
                prior_basis: &prior,
                ..c
            })
            .event,
            Some(Blocked)
        );
    }
}

#[test]
fn schedule_priority_ties() {
    use Priority::*;
    let a = Candidate {
        id: 10,
        priority: P2,
        deadline: at(90),
        supported_benefit: 5,
        risk: 5,
        cost: 4,
        waiting_ms: 10,
        eligible: true,
    };
    let challenger = Candidate { id: 20, ..a };
    for b in [
        Candidate {
            priority: P1,
            ..challenger
        },
        Candidate {
            deadline: at(80),
            ..challenger
        },
        Candidate {
            supported_benefit: 6,
            ..challenger
        },
        Candidate {
            risk: 4,
            ..challenger
        },
        Candidate {
            cost: 3,
            ..challenger
        },
        Candidate {
            waiting_ms: 11,
            ..challenger
        },
        Candidate { id: 1, ..a },
    ] {
        for queue in [[a, b], [b, a]] {
            assert_eq!(select(ControlState::Running, at(10), &queue), Some(b.id))
        }
    }
    let queue = [
        Candidate {
            id: 1,
            priority: P1,
            eligible: false,
            ..a
        },
        Candidate {
            id: 3,
            priority: P3,
            ..a
        },
        Candidate {
            id: 4,
            priority: P4,
            ..a
        },
    ];
    assert_eq!(select(ControlState::Running, at(10), &queue), Some(3));
    assert_eq!(select(ControlState::Stopped, at(10), &queue), None);
    assert_eq!(select(ControlState::Running, at(90), &queue), None);
}
#[test]
fn schedule_relevant_waking() {
    use ControlState::*;
    for wake in [Wake::RelatedEvent, Wake::Approval, Wake::BudgetRenewal] {
        assert!(request_evaluation(Running, wake, at(10), None));
        for state in [Stopped, Unknown] {
            assert!(!request_evaluation(state, wake, at(10), Some(at(10))))
        }
    }
    for review in [None, Some(at(11)), Some(Instant { boot_id: 2, ms: 1 })] {
        assert!(!request_evaluation(Running, Wake::Quiet, at(10), review))
    }
    assert!(request_evaluation(
        Running,
        Wake::Quiet,
        at(10),
        Some(at(10))
    ));
}
#[test]
fn schedule_backoff() {
    assert_eq!(next_review(at(10), 2, 0, at(50)), Some(at(12)));
    assert_eq!(next_review(at(10), 2, 2, at(50)), Some(at(18)));
    assert_eq!(next_review(at(10), 2, u32::MAX, at(50)), Some(at(50)));
    assert_eq!(next_review(at(50), 2, 1, at(50)), None);
}

#[test]
fn review_partial_precedes_missing_evidence() {
    let mut c = case(&[]);
    c.effect = Effect::Partial;
    let d = assess(&c);
    assert_eq!((d.event, d.reason), (Some(Blocked), Some(Error::Partial)));
}

#[test]
fn review_conflicting_sources_preserve_both_references() {
    let mut data = facts(6, 0).to_vec();
    data.push(sample(4, Fact::FreeBytes(3)));
    let d = assess(&case(&data));
    assert_eq!(d.reason, Some(Error::Unknown));
    assert!(d.evidence.contains(&data[0].body.key));
    assert!(d.evidence.contains(&data[3].body.key));
}

#[test]
fn review_invalid_threshold_cannot_close() {
    let data = facts(6, 0);
    let d = assess(&Case {
        required: 0,
        ..case(&data)
    });
    assert_eq!((d.event, d.reason), (Some(Blocked), Some(Error::Invalid)));
}

#[test]
fn refuted_lineage_allows_only_independent_held_closure() {
    let old = sample(9, Fact::FreeBytes(3));
    let lost = [old.body.key];
    let data = facts(6, 0);
    let low = facts(3, 0);
    let mut c = Case {
        prior_basis: &lost,
        refuted: &lost,
        ..case(&data)
    };
    let d = assess(&c);
    assert_eq!((d.event, d.reason), (Some(Blocked), Some(Error::Stale)));
    c.goal.state = Held;
    c.observations = &low;
    let d = assess(&c);
    assert_eq!((d.event, d.reason), (None, Some(Error::Stale)));
    c.observations = &data;
    c.change_check = Err(Error::Denied);
    let closed = assess(&c);
    assert_eq!(
        closed.event,
        Some(CloseHeld(HeldClosure::IndependentNaturalResolution))
    );
    assert_eq!((closed.reason, closed.need), (None, Some(Need::Sufficient)));
    assert_eq!(closed.evidence, data.map(|x| x.body.key));
    let mut replay = data.to_vec();
    replay.push(old);
    for _ in 0..2 {
        replay.reverse();
        assert_eq!(
            assess(&Case {
                observations: &replay,
                ..c
            }),
            closed
        );
    }
    for blocked in [
        Case {
            independent_recheck: false,
            ..c
        },
        Case {
            schedule_complete: false,
            ..c
        },
        Case {
            effect: Effect::Partial,
            ..c
        },
        Case {
            effect: Effect::Unknown,
            ..c
        },
        Case {
            control: ControlState::Stopped,
            ..c
        },
        Case {
            now: Some(at(20)),
            ..c
        },
        Case {
            observations: &data[1..],
            ..c
        },
    ] {
        assert_eq!(assess(&blocked).event, None);
    }
    let mut related = data;
    related[0].body.key.cause_id = old.body.key.cause_id;
    assert_eq!(
        assess(&Case {
            observations: &related,
            ..c
        })
        .event,
        None
    );
}

#[test]
fn merge_by_full_outcome_preserves_goal_and_evaluation() {
    let data = facts(3, 0);
    let held = Goal { id: 7, state: Held };
    let mut records = [
        (
            Outcome { purpose_id: 2, ..K },
            Goal {
                id: 1,
                state: Active,
            },
        ),
        (
            Outcome {
                target: Target {
                    generation: 3,
                    ..K.target
                },
                ..K
            },
            Goal { id: 2, state: Held },
        ),
        (
            Outcome {
                target: Target { id: 8, ..K.target },
                ..K
            },
            Goal { id: 3, state: Held },
        ),
        (
            Outcome {
                deadline: at(51),
                ..K
            },
            Goal {
                id: 4,
                state: Active,
            },
        ),
        (
            K,
            Goal {
                id: 5,
                state: Dropped,
            },
        ),
        (K, held),
    ];
    for _ in 0..records.len() {
        records.rotate_left(1);
        let goal = merge_goal(K, &records, 42).unwrap();
        let d = assess(&Case {
            goal,
            ..case(&data)
        });
        assert_eq!(
            (d.goal, d.event),
            (held, Some(HoldClearedAndNeedReconfirmed))
        );
        assert_eq!((d.evaluation, d.bound), (Some(E), Some(K)));
    }
    assert_eq!(
        merge_goal(K, &records[..5], 42),
        Ok(Goal {
            id: 42,
            state: Absent
        })
    );
}

#[test]
fn merge_rejects_ambiguous_goals_and_reused_ids() {
    let a = (
        K,
        Goal {
            id: 5,
            state: Active,
        },
    );
    let b = (K, Goal { id: 6, state: Held });
    assert_eq!(merge_goal(K, &[a], 42), Ok(a.1));
    let terminal = (
        K,
        Goal {
            state: Dropped,
            ..a.1
        },
    );
    for records in [[a, b], [b, a], [a, terminal], [terminal, a]] {
        assert_eq!(merge_goal(K, &records, 42), Err(Error::KeyConflict));
    }
    for state in [Satisfied, Dropped] {
        assert_eq!(
            merge_goal(K, &[(K, Goal { id: 42, state })], 42),
            Err(Error::KeyConflict)
        );
    }
}

fn eligible_candidate(id: u64) -> Candidate {
    Candidate {
        id,
        priority: Priority::P1,
        deadline: at(50),
        supported_benefit: 1,
        risk: 0,
        cost: 1,
        waiting_ms: 1,
        eligible: true,
    }
}

#[test]
fn retry_exhaustion_only_suggests_an_alternative_or_review() {
    let failed = eligible_candidate(1);
    let other = Candidate {
        id: 2,
        priority: Priority::P3,
        ..failed
    };
    let denied = Candidate {
        id: 3,
        eligible: false,
        ..failed
    };
    for q in [[failed, denied, other], [other, denied, failed]] {
        assert_eq!(
            after_retry(ControlState::Running, at(10), &q, 1, Effect::NoChange),
            FollowUp::Consider(2)
        );
        assert_eq!(
            after_retry(ControlState::Stopped, at(10), &q, 1, Effect::NoChange),
            FollowUp::Hold
        );
    }
    assert_eq!(
        after_retry(
            ControlState::Running,
            at(10),
            &[failed, denied],
            1,
            Effect::NoChange
        ),
        FollowUp::Hold
    );
}

#[test]
fn unresolved_effects_require_review_even_with_eligible_alternatives() {
    for (effect, reason) in [
        (Effect::Partial, Error::Partial),
        (Effect::Unknown, Error::Unknown),
    ] {
        assert_eq!(
            after_retry(
                ControlState::Running,
                at(10),
                &[eligible_candidate(2)],
                1,
                effect
            ),
            FollowUp::Review(reason)
        );
    }
}
