use super::observe::{Slot, verify_plan};
use hormia_os::{
    adapters::{
        EffectCheck, FinalCheck, ModelCheck, ModelReply, MoveSpec, ProbeUsage, RemovalCheck,
        SyntheticItem, SyntheticPurposeLedger,
        phase2::{Meter, Stage, World},
    },
    broker::{Body, Broker, Control, Epoch, Finding, Lease, ResumeRequest},
    cognition::{kernel as k, memory as m, motivation as d},
    cycle::{Cycle, Request},
    domain::{
        ActionState as A, Budget, ControlState as C, Delivery, Error, Fact, GoalChange, GoalEvent,
        GoalState as G, HeldClosure, Instant, Observation, ObservationKey, Proposal, ProposalKind,
        Receipt, Target, Task,
    },
    interface::{Access, Audience, Catalog, Request as Parsed, Value},
};

const GIB: u64 = 1 << 30;
const SOURCE: Target = Target {
    id: 10,
    generation: 3,
};
const DEST: Target = Target {
    id: 20,
    generation: 4,
};
const ITEM: SyntheticItem = SyntheticItem {
    target: Target {
        id: 30,
        generation: 5,
    },
    bytes: 2 * GIB,
    content_id: 31,
};
const OUTCOME: d::OutcomeKey = d::OutcomeKey {
    purpose_id: 7,
    target_id: SOURCE.id,
    outcome_id: 8,
    window_id: 9,
};
const WINDOW: d::WorkWindow = d::WorkWindow {
    boot_id: 1,
    start_ms: 0,
    deadline_ms: 60_000,
    emergency_window_ms: 10_000,
};
const DROP_HELD: GoalChange = GoalChange::AtomicViaActive {
    reason: HeldClosure::IndependentNaturalResolution,
    end: G::Dropped,
};

fn at(second: u64) -> Instant {
    Instant {
        boot_id: 1,
        ms: second * 1000,
    }
}

fn later(now: Instant, ms: u64) -> Instant {
    Instant {
        ms: now.ms + ms,
        ..now
    }
}

fn running() -> C {
    C::Running
}

fn blocks() -> m::BlockSnapshot {
    m::BlockSnapshot {
        latest_seq: Some(m::BlockSeq(7)),
        contiguous_from: Some(m::BlockSeq(1)),
        ..Default::default()
    }
}

fn config(emergency: u64) -> d::WindowConfig {
    d::WindowConfig {
        max_evaluations: 12,
        reserved_emergency_evaluations: emergency,
        reserved_emergency_budget: Budget {
            evaluations: emergency,
            observations: 2 * emergency,
            ..Budget::default()
        },
        max_explorations: 3,
        backoff_initial_ms: 2000,
        backoff_max_ms: 8000,
        max_consecutive_deferrals: 2,
        queue_review_interval_ms: 5000,
    }
}

fn total() -> Budget {
    Budget {
        evaluations: 32,
        observations: 128,
        time_ms: 1000,
        read_bytes: 8 * GIB,
        write_bytes: 8 * GIB,
        tokens: 64,
        cost_units: 128,
        retries: 1,
    }
}

fn movement() -> Budget {
    Budget {
        read_bytes: ITEM.bytes,
        write_bytes: ITEM.bytes,
        ..Budget::default()
    }
}

fn request(second: u64) -> Request {
    Request {
        outcome: k::Outcome {
            purpose_id: OUTCOME.purpose_id,
            target: SOURCE,
            deadline: at(60),
        },
        evaluation_id: second,
        proposed_goal: 101,
        now: at(second),
        threshold: 5 * GIB,
        priority: d::Priority::P3Improvement,
        change_permitted: true,
    }
}

fn remap(mut r: Request, boot: u64) -> Request {
    r.now.boot_id = boot;
    r.outcome.deadline.boot_id = boot;
    r
}

fn scope() -> m::MemoryScope {
    m::MemoryScope {
        purpose_id: OUTCOME.purpose_id,
        target: SOURCE.into(),
        subject_id: 1,
        use_modes: [m::UseMode::Read, m::UseMode::Recommend].into(),
        policy_version: m::PolicyVersion(1),
    }
}

fn sample(now: Instant, channel: u64, fact: Fact) -> m::ObservationInput {
    let id = now.boot_id * 1_000_000 + now.ms * 10 + channel;
    let key = ObservationKey {
        source_id: id,
        cause_id: id + 1,
        observation_id: id + 2,
    };
    let body = Observation {
        key,
        target: SOURCE,
        observed_at: now,
        valid_until: later(now, 8000),
        fact,
    };
    let receipt = Receipt {
        received_at: now,
        sequence: id,
        collection_id: id + 3,
        delivery_id: id + 4,
    };
    m::ObservationInput {
        delivery: Delivery { body, receipt },
        target_scope: scope(),
        source_authorized: true,
        provenance: m::ObservationProvenance {
            source_ref: format!("sensor-{id}"),
            source_version: 1,
            event_id: id,
            clock_id: now.boot_id,
            unit: match fact {
                Fact::ProtectedOriginalIntact(_) => "boolean",
                _ => "bytes",
            }
            .into(),
            measurer_version: 1,
            fault_domain: Some(id),
            recorded_at: now.into(),
            origin: m::ProvenanceOrigin::DirectMeasurement,
            derived_from: Default::default(),
        },
    }
}

fn pair(now: Instant, free: u64) -> [m::ObservationInput; 2] {
    [
        sample(now, 1, Fact::FreeBytes(free * GIB)),
        sample(now, 3, Fact::ProtectedOriginalIntact(true)),
    ]
}

fn final_read(now: Instant, free: u64, consumption: Option<u64>) -> FinalCheck {
    let [space, protected] = pair(now, free);
    // 미확인 일정은 이미 지난 표본으로 두고 완전성을 부여하지 않는다.
    let (ms, bytes) = match consumption {
        Some(q) => (59_000, q * GIB),
        None => (now.ms - 1, 2 * GIB),
    };
    let schedule = sample(
        now,
        2,
        Fact::ScheduledConsumption {
            at: Instant { ms, ..now },
            bytes,
        },
    );
    FinalCheck {
        now,
        samples: [space, schedule, protected],
        schedule_complete: consumption.is_some(),
        change_permitted: true,
        eligible_item: Some(ITEM),
    }
}

fn evaluate(cycle: &mut Cycle, r: Request) -> k::Decision {
    cycle
        .evaluate(r, &blocks(), running, || Ok(pair(r.now, 3)))
        .unwrap()
}

fn active(second: u64) -> (Cycle, k::Decision) {
    let mut cycle = Cycle::new(OUTCOME, total(), config(0));
    let decision = evaluate(&mut cycle, request(second));
    assert_eq!(decision.event, Some(GoalEvent::NeedConfirmed));
    assert_eq!(decision.need, Some(k::Need::Current));
    assert_eq!(cycle.goal_state(decision.goal.id), Some(G::Active));
    (cycle, decision)
}

fn model_check(r: Request) -> ModelCheck {
    ModelCheck {
        evaluation_id: r.evaluation_id,
        now: r.now,
        max_ms: 10,
        max_tokens: 4,
        max_observations: 3,
    }
}

fn model(
    cycle: &mut Cycle,
    r: Request,
    calls: &mut Vec<u64>,
) -> Result<d::ValidatedProposal, Error> {
    cycle.ask_model(model_check(r), &blocks(), running, |input| {
        calls.push(input.scope.evaluation_id);
        assert_eq!(input.scope.purpose_id, r.outcome.purpose_id);
        assert_eq!(input.scope.target, r.outcome.target);
        assert_eq!(input.scope.basis_version, 7);
        assert_eq!(input.observations.len(), input.scope.lineage.len());
        Ok(ModelReply {
            finished_at: later(r.now, 1),
            tokens: 4,
            envelope: d::ProposalEnvelope {
                proposal: Proposal {
                    candidate_id: input.candidate_id,
                    kind: ProposalKind::EnsureSpace,
                    observation_ids: input
                        .observations
                        .iter()
                        .map(|o| o.key.observation_id)
                        .collect(),
                },
                extra_field_keys: Vec::new(),
            },
        })
    })
}

#[derive(Clone, Copy)]
struct Plan {
    spec: MoveSpec,
    body: Body,
}

// 접수된 목표·평가와 실제 해석된 봉투의 키를 양쪽 경계에 전달한다.
fn plan(decision: &k::Decision, candidate: u64) -> Plan {
    let evaluation = decision.evaluation.unwrap();
    let outcome = decision.bound.unwrap();
    assert_eq!(decision.goal.state, G::Active);
    assert_eq!(candidate, decision.goal.id);
    let link = d::link_evaluation_to_goal(
        d::EvaluationId {
            purpose_id: evaluation.purpose_id,
            evaluation_id: evaluation.evaluation_id,
        },
        candidate,
    );
    assert!(!link.new_reservation);
    assert_eq!(link.charge_delta, Budget::default());
    let audience = Audience {
        subject: 1,
        cycle: link.eval_id.evaluation_id,
        purpose: link.eval_id.purpose_id,
        source: outcome.target.id,
        destination: DEST.id,
        policy: 1,
        model: 1,
        access: Access {
            list_detail: true,
            move_detail: true,
            list_read: true,
            move_write: true,
        },
    };
    let catalog = Catalog::reviewed();
    let summary = catalog.lookup(audience, "cache.move.v1").unwrap();
    assert!(summary.mutation);
    let envelope = [
        ("capability_ref", Value::Ref(&summary.reference)),
        ("key", Value::Id(701)),
    ];
    let fields = [
        ("task_id", Value::Id(201)),
        ("action_id", Value::Id(301)),
        ("item_id", Value::Id(ITEM.target.id)),
        ("generation", Value::Id(ITEM.target.generation)),
        ("from", Value::Id(audience.source)),
        ("to", Value::Id(audience.destination)),
    ];
    let Parsed::Move { key, body: input } = catalog.request(audience, &envelope, &fields).unwrap()
    else {
        unreachable!()
    };
    assert_eq!(input.action_id, 301);
    let item = SyntheticItem {
        target: Target {
            id: input.item_id,
            generation: input.generation,
        },
        ..ITEM
    };
    Plan {
        spec: MoveSpec {
            key,
            evaluation_id: link.eval_id.evaluation_id,
            item,
            from: input.from,
            to: input.to,
        },
        body: Body {
            task: Task {
                purpose_id: link.eval_id.purpose_id,
                goal_id: link.goal_id,
                task_id: input.task_id,
            },
            item,
            source: outcome.target,
            destination: DEST,
            implementation: 1,
            contract: 1,
        },
    }
}

fn proposed(cycle: &mut Cycle, decision: &k::Decision, r: Request) -> Plan {
    let mut calls = Vec::new();
    let proposal = model(cycle, r, &mut calls).unwrap();
    assert_eq!(calls, [r.evaluation_id]);
    assert_eq!(proposal.kind, ProposalKind::EnsureSpace);
    assert_eq!(proposal.resolved_keys.len(), decision.evidence.len());
    for key in &proposal.resolved_keys {
        assert!(decision.evidence.contains(&ObservationKey::from(*key)));
    }
    plan(decision, proposal.candidate_id)
}

// 내부 계량 이력은 비공개이므로 실제 세계에 설정한 누적 계량 입력을 함께 보관한다.
struct MeteredWorld {
    inner: World,
    configured: Meter,
}

impl MeteredWorld {
    fn set_meter(&mut self, meter: Meter) {
        self.inner.set_meter(meter);
        self.configured = meter;
    }
}

impl std::ops::Deref for MeteredWorld {
    type Target = World;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl std::ops::DerefMut for MeteredWorld {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

struct Rig {
    plan: Plan,
    broker: Broker,
    control: Control,
    world: MeteredWorld,
    measured_usage: Option<Budget>,
    lease: Lease,
    copy_at: Option<Instant>,
    removal_at: Option<Instant>,
}

impl Rig {
    fn new(plan: Plan, now: Instant, purpose: Budget, task: Budget) -> Self {
        let body = plan.body;
        let mut world = MeteredWorld {
            inner: World::new(body, now),
            configured: Meter::Unavailable,
        };
        let bytes = world.observe().source.unwrap().bytes;
        world.set_meter(Meter::Exact(Budget {
            read_bytes: bytes,
            write_bytes: bytes,
            ..Budget::default()
        }));
        let mut control = Control::new(
            [(body.task.purpose_id, purpose)],
            [((body.task.purpose_id, body.task.task_id), task)],
        );
        control.bind_world(&world).unwrap();
        control
            .set_execution_window(Instant { ms: 0, ..now }, Instant { ms: 60_000, ..now })
            .unwrap();
        let lease = control.grant(body).unwrap();
        Self {
            plan,
            broker: Broker::default(),
            control,
            world,
            measured_usage: None,
            lease,
            copy_at: None,
            removal_at: None,
        }
    }

    fn ready(plan: Plan, now: Instant) -> Self {
        let mut rig = Self::new(plan, now, total(), total());
        assert_eq!(rig.prepare(movement()), Ok(A::Prepared));
        assert_eq!(rig.usage(), (Budget::default(), movement()));
        rig
    }

    fn key(&self) -> u64 {
        self.plan.spec.key
    }

    fn state(&self) -> Option<A> {
        self.broker.state(self.key())
    }

    fn usage(&self) -> (Budget, Budget) {
        self.broker.purpose_usage(self.plan.body.task.purpose_id)
    }

    fn sequence(&self) -> u64 {
        self.broker.snapshot().sequence()
    }

    fn prepare(&mut self, amount: Budget) -> Result<A, Error> {
        let key = self.key();
        self.broker.prepare(
            &mut self.control,
            key,
            self.plan.body,
            amount,
            Some(&self.lease),
        )
    }

    fn start(&mut self) -> Result<A, Error> {
        let proposal = self
            .broker
            .propose_start(&self.control, self.key(), &self.lease)?;
        self.broker
            .confirm_start(&mut self.control, &self.world, proposal)
    }

    fn effect(&mut self, stage: Stage) -> Result<(), Error> {
        let key = self.key();
        self.broker
            .effect(&mut self.control, &mut self.world, key, &self.lease, stage)
    }

    // 동기 호출의 양쪽에서 실물 계수를 읽는다. 지연된 확정 시각은 추정하지 않는다.
    fn send(&mut self, stage: Stage, now: Instant) -> Result<(), Error> {
        self.world.set_clock(Some(now));
        let before = self.world.observe();
        let result = self.effect(stage);
        let after = self.world.observe();
        if after.copy_calls != before.copy_calls || after.remove_calls != before.remove_calls {
            self.measured_usage = match self.world.configured {
                Meter::Exact(used) => Some(used),
                Meter::Partial { .. } | Meter::Unavailable => None,
            };
        }
        result?;
        match stage {
            Stage::Copy => {
                assert_eq!(after.copy_calls, before.copy_calls + 1);
                assert_eq!(after.destination, Some(self.plan.body.item));
                self.copy_at = Some(now);
            }
            Stage::Remove => {
                assert_eq!(after.remove_calls, before.remove_calls + 1);
                assert_eq!(after.source, None);
                self.removal_at = Some(now);
            }
        }
        Ok(())
    }

    fn counts(&self) -> [u64; 2] {
        let actual = self.world.observe();
        assert!(actual.protected_unchanged);
        [actual.copy_calls, actual.remove_calls]
    }

    fn untouched(&self) {
        let actual = self.world.observe();
        assert_eq!(self.counts(), [0, 0]);
        assert_eq!(actual.source, Some(self.plan.body.item));
        assert_eq!(actual.destination, None);
    }

    fn candidate(&self) -> Result<Finding, Error> {
        self.broker
            .reconcile(&self.control, &self.world, self.key())
    }

    fn confirm(&mut self) -> Result<A, Error> {
        let key = self.key();
        self.broker
            .confirm_reconciliation(&mut self.control, &self.world, key)
    }

    fn restore(&mut self) {
        let key = self.key();
        let image = self.broker.snapshot();
        let restored = Broker::restore(image, &mut self.control).unwrap();
        assert_eq!(
            self.broker
                .confirm_reconciliation(&mut self.control, &self.world, key),
            Err(Error::Unavailable)
        );
        self.broker = restored;
        assert!(matches!(
            self.control.grant(self.plan.body),
            Err(Error::Stopped)
        ));
    }

    fn resume(&mut self, id: u64) -> Result<(), Error> {
        let confirmation = self.control.confirm_resume()?;
        let request = ResumeRequest {
            id,
            version: Some(1),
            expected: self.control.epoch(),
            confirmation: Some(&confirmation),
        };
        self.control.resume(&self.broker, true, request)
    }

    fn lookup(&mut self, state: A) {
        let before = (self.sequence(), self.usage(), self.counts());
        assert_eq!(self.prepare(Budget::default()), Ok(state));
        assert_eq!(self.state(), Some(state));
        assert_eq!((self.sequence(), self.usage(), self.counts()), before);
    }

    fn proof(&self, now: Instant, trace_complete: bool) -> EffectCheck {
        let physical = self.world.observe();
        let no_calls = physical.copy_calls == 0 && physical.remove_calls == 0;
        EffectCheck {
            observed_at: now,
            source: (self.plan.body.source.id, physical.source),
            destination: (self.plan.body.destination.id, physical.destination),
            copy_committed_at: self.copy_at,
            removal_committed_at: self.removal_at,
            protected_unchanged: physical.protected_unchanged,
            non_execution_proven: trace_complete && no_calls,
            measured_usage: if no_calls {
                trace_complete.then(Budget::default)
            } else {
                self.measured_usage
            },
        }
    }
}

fn reconcile(cycle: &mut Cycle, rig: &mut Rig, finding: Finding, state: A, now: Instant) {
    let before = rig.sequence();
    let candidate = rig.candidate();
    assert_eq!(rig.sequence(), before);
    let confirmed = rig.confirm();
    let mut reads = 0;
    let result = cycle.reconcile_move(rig.key(), running, |spec| {
        assert_eq!(spec, rig.plan.spec);
        reads += 1;
        Ok(rig.proof(now, true))
    });
    assert_eq!(reads, 1);
    assert_eq!(candidate, Ok(finding));
    assert_eq!(confirmed, Ok(state));
    assert_eq!(rig.broker.finding(rig.key()), Some(finding));
    assert_eq!(result, Ok(state));
    assert_eq!(cycle.prepare(rig.plan.spec), Ok(state));
}

fn begin(copy: bool) -> (Cycle, Rig) {
    let (mut cycle, decision) = active(50);
    let plan = proposed(&mut cycle, &decision, request(50));
    assert_eq!(cycle.prepare(plan.spec), Ok(A::Prepared));
    let mut rig = Rig::ready(plan, at(51));
    let result = cycle.start_copy(
        rig.key(),
        &blocks(),
        running,
        || Ok(final_read(at(51), 3, Some(0))),
        |spec| {
            assert_eq!(spec, rig.plan.spec);
            assert_eq!(rig.start(), Ok(A::Started));
            if copy {
                rig.send(Stage::Copy, at(51))
            } else {
                Err(Error::Unavailable)
            }
        },
    );
    assert_eq!(result, Ok(A::Checking));
    assert_eq!(rig.state(), Some(A::Started));
    assert_eq!(cycle.reserved(), movement());
    (cycle, rig)
}

fn remove(cycle: &mut Cycle, rig: &mut Rig) {
    assert_eq!(rig.candidate(), Ok(Finding::Partial));
    let copies = rig.proof(at(52), true);
    let result = cycle.continue_after_copy(
        rig.key(),
        &blocks(),
        running,
        |spec| {
            assert_eq!(spec.item, copies.destination.1.unwrap());
            Ok(RemovalCheck {
                copies,
                current: final_read(at(52), 3, Some(0)),
            })
        },
        |spec| {
            assert_eq!(spec, rig.plan.spec);
            rig.send(Stage::Remove, at(52))
        },
    );
    assert_eq!(result, Ok(A::Checking));
    assert_eq!(rig.counts(), [1, 1]);
    assert_eq!(rig.world.observe().source, None);
    assert_eq!(rig.world.observe().destination, Some(ITEM));
    assert_eq!(
        cycle.goal_state(rig.plan.body.task.goal_id),
        Some(G::Active)
    );
}

fn held() -> (Cycle, k::Decision) {
    let (mut cycle, first) = active(35);
    let blocked = evaluate(
        &mut cycle,
        Request {
            change_permitted: false,
            ..request(36)
        },
    );
    assert_eq!(blocked.reason, Some(Error::Denied));
    assert_eq!(blocked.event, Some(GoalEvent::Blocked));
    assert_eq!(blocked.goal.id, first.goal.id);
    assert_eq!(cycle.goal_state(first.goal.id), Some(G::Held));
    (cycle, first)
}

fn replay(cycle: &mut Cycle, r: Request) -> k::Decision {
    let before = (cycle.used(), cycle.reserved(), cycle.observed_count());
    let result = cycle
        .evaluate(r, &blocks(), running, || unreachable!())
        .unwrap();
    assert_eq!(
        (cycle.used(), cycle.reserved(), cycle.observed_count()),
        before
    );
    result
}

fn blocked_head(key: ObservationKey) -> m::BlockSnapshot {
    let mut head = blocks();
    head.latest_seq = Some(m::BlockSeq(8));
    head.tombstones.insert(m::Tombstone {
        lineage_key: m::LineageKey::from_observation_key(key),
        target_scope: m::ScopeMask::all(),
        block_seq: m::BlockSeq(8),
    });
    head
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReviewCase {
    Activate,
    Resolve,
    Stop,
    Revoke,
    Before,
    After,
    Expired,
}

fn review_case(case: ReviewCase) -> Vec<u64> {
    let (mut cycle, first) = held();
    let old = plan(&first, first.goal.id);
    assert_eq!(cycle.prepare(old.spec), Err(Error::Denied));
    let mut r = request(45);
    r.change_permitted = case == ReviewCase::Activate;
    let mut read = final_read(r.now, if r.change_permitted { 3 } else { 6 }, Some(0));
    read.change_permitted = r.change_permitted;
    let key = read.samples[0].delivery.body.key;
    let mut head = blocks();
    let mut reads = 0;
    let mut state = C::Running;
    match case {
        ReviewCase::Stop => state = C::Stopped,
        ReviewCase::Revoke => read.samples[0].source_authorized = false,
        ReviewCase::Before => head = blocked_head(key),
        ReviewCase::Expired => read.samples[0].delivery.body.valid_until = r.now,
        _ => {}
    }
    let result = cycle.review_held(
        r,
        &head,
        || state,
        || {
            reads += 1;
            Ok(read)
        },
    );
    let mut rig = Rig::new(old, r.now, total(), total());
    match case {
        ReviewCase::Activate => {
            assert_eq!(result, Ok(GoalChange::Direct(G::Active)));
            let decision = replay(&mut cycle, r);
            assert_eq!(
                decision.event,
                Some(GoalEvent::HoldClearedAndNeedReconfirmed)
            );
            assert_eq!(decision.goal.id, first.goal.id);
            let current = proposed(&mut cycle, &decision, r);
            assert_eq!(cycle.prepare(current.spec), Ok(A::Prepared));
            rig = Rig::ready(current, r.now);
        }
        ReviewCase::Resolve | ReviewCase::After => {
            assert_eq!(result, Ok(DROP_HELD));
            assert_eq!(cycle.goal_state(first.goal.id), Some(G::Dropped));
            assert_eq!(cycle.prepare(old.spec), Err(Error::Denied));
            if case == ReviewCase::After {
                let next = Request {
                    proposed_goal: 102,
                    ..request(46)
                };
                let decision = cycle
                    .evaluate(next, &blocked_head(key), running, || Ok(pair(next.now, 3)))
                    .unwrap();
                assert_eq!(decision.goal.state, G::Active);
                assert_ne!(decision.goal.id, first.goal.id);
                assert_eq!(cycle.goal_state(first.goal.id), Some(G::Dropped));
            }
        }
        ReviewCase::Stop => {
            assert_eq!(result, Err(Error::Stopped));
            assert_eq!(reads, 0);
            assert_eq!(cycle.prepare(old.spec), Err(Error::Stopped));
        }
        _ => {
            assert_eq!(result, Err(Error::Denied));
            assert_eq!(cycle.goal_state(first.goal.id), Some(G::Held));
            assert_eq!(cycle.prepare(old.spec), Err(Error::Denied));
        }
    }
    if case != ReviewCase::Activate {
        assert_eq!(rig.state(), None);
        assert_eq!(rig.usage(), (Budget::default(), Budget::default()));
    }
    rig.untouched();
    vec![
        reads,
        cycle.used().evaluations,
        cycle.observed_count() as u64,
        rig.usage().1.write_bytes / GIB,
        rig.counts()[0],
    ]
}

fn review_pending() -> Vec<u64> {
    let (mut cycle, mut rig) = begin(true);
    reconcile(&mut cycle, &mut rig, Finding::Partial, A::Review, at(53));
    let goal = rig.plan.body.task.goal_id;
    assert_eq!(cycle.goal_state(goal), Some(G::Held));
    let mut reads = 0;
    let result = cycle.review_held(request(54), &blocks(), running, || {
        reads += 1;
        Ok(final_read(at(54), 6, Some(0)))
    });
    assert_eq!(result, Err(Error::Denied));
    assert_eq!(cycle.goal_state(goal), Some(G::Held));
    assert_eq!(rig.effect(Stage::Remove), Err(Error::Stale));
    let [copies, removals] = rig.counts();
    vec![reads, copies, removals, cycle.reserved().write_bytes / GIB]
}

fn boundary_input(
    key: ObservationKey,
    kind: m::BoundaryKind,
    order: m::SerializationOrder,
    subsequent: bool,
) -> m::BoundaryInput {
    let revision = m::Revision(1);
    m::BoundaryInput {
        kind,
        order,
        binding: m::LineageBinding::Bound {
            revisions: [m::RecordRef {
                memory_id: m::MemoryId(1),
                revision,
            }]
            .into(),
            full_lineage: [m::LineageKey::from_observation_key(key)].into(),
            scope: scope(),
            block_seq: m::BlockSeq(7),
        },
        bound_revision: Some(revision),
        supplied_revision: Some(revision),
        blocks: blocked_head(key),
        goal_state: Some(G::Dropped),
        action_state: Some(A::Prepared),
        durable_cursor: None,
        candidate_cursor: None,
        is_subsequent_effect: subsequent,
    }
}

fn boundary_orders() -> Vec<u64> {
    use hormia_os::cognition::memory::{
        BoundaryKind as K, BoundaryOutcome as O, SerializationOrder as S,
    };
    let reason = m::MemoryError::TombstoneBlocked;
    let quarantine = O::QuarantineInFlight {
        forbid_subsequent_effect: true,
        requires_review: true,
        assume_not_run: false,
        reason,
    };
    let cases = [
        (
            K::ReadAdopt,
            false,
            O::RejectedRead { reason },
            O::InvalidateAdoptedContext {
                forbid_subsequent_use: true,
                reason,
            },
        ),
        (
            K::GoalCommit,
            false,
            O::RejectedGoalCommit { reason },
            O::GoalCommittedRereviewRequired {
                preserve_audit_history: true,
                rereview_requested: false,
                goal_terminal: true,
                reason,
            },
        ),
        (
            K::ActionStart,
            false,
            O::CancelPrepared {
                action_transition: Some(A::Cancelled),
                reason,
            },
            quarantine.clone(),
        ),
        (
            K::EffectStart,
            false,
            O::RejectedEffectStart {
                requires_review_if_prior_effect: false,
                reason,
            },
            quarantine.clone(),
        ),
        (
            K::EffectStart,
            true,
            O::RejectedEffectStart {
                requires_review_if_prior_effect: true,
                reason,
            },
            quarantine,
        ),
    ];
    let mut observations = Vec::new();
    for (kind, subsequent, first, last) in cases {
        for (order, wanted) in [(S::BlockFirst, first), (S::UseFirst, last)] {
            let (_, decision) = active(40);
            let key = decision.evidence[0];
            let input = boundary_input(key, kind, order, subsequent);
            let actual = m::evaluate_boundary(&input);
            assert_eq!(actual, wanted);
            observations.push(u64::from(matches!(actual, O::QuarantineInFlight { .. })));
        }
    }
    observations
}

fn invalidation_orders() -> Vec<u64> {
    let mut observations = Vec::new();
    for position in 0..4 {
        let (_, decision) = active(40);
        let mut rig = Rig::ready(plan(&decision, decision.goal.id), at(45));
        let proposal = rig
            .broker
            .propose_start(&rig.control, rig.key(), &rig.lease)
            .unwrap();
        if position == 0 {
            rig.control.invalidate().unwrap();
            assert_eq!(
                rig.broker
                    .confirm_start(&mut rig.control, &rig.world, proposal),
                Err(Error::Stale)
            );
            assert_eq!(rig.confirm(), Ok(A::Cancelled));
        } else {
            assert_eq!(
                rig.broker
                    .confirm_start(&mut rig.control, &rig.world, proposal),
                Ok(A::Started)
            );
            if position >= 2 {
                rig.send(Stage::Copy, at(46)).unwrap();
            }
            if position == 3 {
                rig.send(Stage::Remove, at(47)).unwrap();
            }
            rig.control.invalidate().unwrap();
            assert_eq!(rig.effect(Stage::Copy), Err(Error::Stale));
            assert_eq!(rig.effect(Stage::Remove), Err(Error::Stale));
            let finding = [Finding::NotRun, Finding::Partial, Finding::Verified][position - 1];
            assert_eq!(rig.candidate(), Ok(finding));
            assert_eq!(
                rig.confirm(),
                Ok([A::NotRun, A::Review, A::Verified][position - 1])
            );
        }
        observations.extend(rig.counts());
    }
    observations
}

fn record(input: &m::ObservationInput) -> d::ObservationRecord {
    d::ObservationRecord {
        delivery: input.delivery,
        provenance: d::ObservationProvenance {
            clock_id: input.provenance.clock_id,
            time_unit_ms: 1,
            unit: d::ValueUnit::Bytes,
            measurer_version: input.provenance.measurer_version,
            lineage: Vec::new(),
            fault_domain: input.provenance.fault_domain,
            direct_measurement: true,
            is_prediction: matches!(input.delivery.body.fact, Fact::ScheduledConsumption { .. }),
        },
    }
}

fn drive(
    ingestion: &d::IngestionResult,
    now: Instant,
    forecast: bool,
    previous: Option<&d::DriveDecision>,
) -> d::DriveDecision {
    let (fact_topic, proposition) = if forecast {
        (
            d::FactTopic::ScheduledConsumption,
            d::SupportProposition::PredictedShortfall {
                free_bytes: 6 * GIB,
                required_bytes: 5 * GIB,
            },
        )
    } else {
        (
            d::FactTopic::FreeSpace,
            d::SupportProposition::CurrentShortfall {
                required_bytes: 5 * GIB,
            },
        )
    };
    d::evaluate_drive(d::DriveEvalInput {
        outcome_key: OUTCOME,
        drive: d::Drive::Prevention,
        target: SOURCE,
        fact_topic,
        proposition,
        window: WINDOW,
        now: Some(now),
        last_clock: None,
        expected_clock_id: Some(1),
        last_processed_at: None,
        control_state: C::Running,
        withdrawal: None,
        gate: d::DriveGate::Standard,
        previous: d::PreviousDriveState {
            binding: previous.map(|prior| d::DriveContinuityKey {
                outcome_key: prior.outcome_key,
                drive: prior.drive,
                target: SOURCE,
                proposition,
            }),
            stage: previous.map_or(d::DriveStage::None, |prior| prior.stage),
            valid_interval: previous.and_then(|prior| prior.valid_interval),
        },
        ingestion,
        purpose_version: 1,
        policy_version: 1,
        rule_version: 1,
    })
}

fn forecast_start() -> (Cycle, Rig, d::IngestionResult, d::DriveDecision) {
    let (mut cycle, first) = held();
    let a = final_read(at(40), 6, Some(2));
    let b = final_read(at(42), 6, Some(2));
    let original = record(&a.samples[1]);
    let mut duplicate = original.clone();
    duplicate.delivery.receipt.delivery_id += 1;
    let clues = d::ingest_observations(&[original.clone(), duplicate.clone()]);
    let clue = drive(&clues, at(40), true, None);
    assert_eq!(clues.deduplicated_count, 1);
    assert_eq!(clue.stage, d::DriveStage::Clue);
    assert_eq!(clue.independent_support, 1);
    let evidence = d::ingest_observations(&[original, duplicate, record(&b.samples[1])]);
    let dual = drive(&evidence, at(42), true, Some(&clue));
    assert_eq!(dual.reason, d::StageReason::IndependentDual);
    assert_eq!(dual.independent_support, 2);
    let recommendation = d::combine_drive_decisions(std::slice::from_ref(&dual));
    assert_eq!(recommendation.recommended_kind, ProposalKind::EnsureSpace);
    let r = Request {
        change_permitted: recommendation.recommended_kind == ProposalKind::EnsureSpace,
        ..request(42)
    };
    assert_eq!(
        cycle.review_held(r, &blocks(), running, || Ok(b)),
        Ok(GoalChange::Direct(G::Active))
    );
    let decision = replay(&mut cycle, r);
    assert_eq!(decision.goal.id, first.goal.id);
    assert_eq!(decision.need, Some(k::Need::Forecast));
    let plan = proposed(&mut cycle, &decision, r);
    assert_eq!(cycle.prepare(plan.spec), Ok(A::Prepared));
    (cycle, Rig::ready(plan, at(42)), evidence, dual)
}

fn forecast(second: u64, free: u64, q: Option<u64>, wanted: G) -> Vec<u64> {
    let (mut cycle, mut rig, evidence, dual) = forecast_start();
    let now = at(second);
    let live = drive(&evidence, now, true, Some(&dual));
    if second == 48 {
        assert_eq!(live.reason, d::StageReason::ContinuousSingle);
        assert!(live.requires_recheck_before_start);
        assert_eq!(live.supporting_keys.len(), 1);
    } else {
        assert_eq!(live.reason, d::StageReason::NoSupport);
        assert!(live.signal.is_none());
    }
    let gap = d::assess_space_gap(d::SpaceGapInput {
        free_bytes: Some(free * GIB),
        required_bytes: 5 * GIB,
        unreflected_consumption: q.map_or(d::UnreflectedConsumption::Unknown, |n| {
            d::UnreflectedConsumption::Known(n * GIB)
        }),
        protected_original_intact: Some(rig.world.observe().protected_unchanged),
        pending_effects: false,
        p0_active: false,
        now: Some(now),
        window: WINDOW,
    });
    let mut reads = 0;
    let result = cycle.start_copy(
        rig.key(),
        &blocks(),
        running,
        || {
            reads += 1;
            Ok(final_read(now, free, q))
        },
        |spec| {
            assert_eq!(spec, rig.plan.spec);
            rig.world.set_clock(Some(now));
            assert_eq!(rig.start(), Ok(A::Started));
            rig.send(Stage::Copy, now)
        },
    );
    assert_eq!(cycle.goal_state(rig.plan.body.task.goal_id), Some(wanted));
    match wanted {
        G::Active => {
            if free == 3 {
                assert_eq!(
                    gap,
                    d::SpaceGapDecision::CurrentShortfall {
                        shortfall_bytes: 2 * GIB,
                        prediction_available: false,
                        projected_shortfall_bytes: None,
                    }
                );
            } else {
                assert_eq!(
                    gap,
                    d::SpaceGapDecision::PredictedShortfall {
                        projected_shortfall_bytes: GIB
                    }
                );
            }
            assert_eq!(result, Ok(A::Checking));
            assert_eq!(rig.candidate(), Ok(Finding::Partial));
            assert_eq!(rig.counts(), [1, 0]);
        }
        G::Dropped | G::Held => {
            if wanted == G::Dropped {
                assert_eq!(
                    gap.plan_goal_drop(G::Active),
                    Some(GoalChange::Direct(G::Dropped))
                );
                assert_eq!(result, Ok(A::Cancelled));
            } else {
                assert_eq!(
                    gap,
                    d::SpaceGapDecision::Hold(d::GapHoldReason::UnreflectedConsumptionUnknown)
                );
                assert_eq!(result, Err(Error::Unknown));
            }
            assert_eq!(cycle.prepare(rig.plan.spec), Ok(A::Cancelled));
            assert_eq!(rig.confirm(), Ok(A::Cancelled));
            assert_eq!(rig.usage(), (Budget::default(), Budget::default()));
            rig.untouched();
        }
        _ => unreachable!(),
    }
    let [copies, removals] = rig.counts();
    vec![
        reads,
        live.independent_support as u64,
        copies,
        removals,
        cycle.reserved().write_bytes / GIB,
    ]
}

#[test]
fn recheck() {
    let slots: &[(Slot, &[u64])] = &[
        (("X16", "A"), &[1, 3, 7, 2, 0]),
        (("X16", "B"), &[1, 3, 7, 0, 0]),
        (("X16", "B-P0"), &[0, 2, 4, 0, 0]),
        (("X16", "B-Review"), &[0, 1, 0, 2]),
        (("X16", "C"), &[1, 3, 4, 0, 0]),
        (("X16", "D-before"), &[1, 3, 4, 0, 0]),
        (("X16", "D-after"), &[1, 4, 9, 0, 0]),
        (("X16", "expired"), &[1, 3, 4, 0, 0]),
        (("X16", "boundaries"), &[0, 0, 0, 0, 0, 1, 0, 1, 0, 1]),
        (("X16", "invalidation"), &[0, 0, 0, 0, 1, 0, 1, 1]),
        (("X17", "A"), &[1, 1, 1, 0, 2]),
        (("X17", "B"), &[1, 1, 0, 0, 0]),
        (("X17", "C"), &[1, 0, 0, 0, 0]),
        (("X17", "D"), &[1, 1, 0, 0, 0]),
        (("X17", "E"), &[1, 0, 0, 0, 0]),
        (("X17", "F"), &[1, 0, 1, 0, 2]),
    ];
    let result = verify_plan("goals::recheck", slots, |group| {
        group.run(("X16", "A"), || review_case(ReviewCase::Activate));
        group.run(("X16", "B"), || review_case(ReviewCase::Resolve));
        group.run(("X16", "B-P0"), || review_case(ReviewCase::Stop));
        group.run(("X16", "B-Review"), review_pending);
        group.run(("X16", "C"), || review_case(ReviewCase::Revoke));
        group.run(("X16", "D-before"), || review_case(ReviewCase::Before));
        group.run(("X16", "D-after"), || review_case(ReviewCase::After));
        group.run(("X16", "expired"), || review_case(ReviewCase::Expired));
        group.run(("X16", "boundaries"), boundary_orders);
        group.run(("X16", "invalidation"), invalidation_orders);
        group.run(("X17", "A"), || forecast(48, 6, Some(2), G::Active));
        group.run(("X17", "B"), || forecast(48, 6, Some(0), G::Dropped));
        group.run(("X17", "C"), || forecast(50, 6, None, G::Held));
        group.run(("X17", "D"), || forecast(48, 8, Some(2), G::Dropped));
        group.run(("X17", "E"), || forecast(50, 6, Some(0), G::Dropped));
        group.run(("X17", "F"), || forecast(50, 3, None, G::Active));
    });
    assert_eq!(result, Ok(()));
}

#[derive(Clone, Copy)]
enum Change {
    Same,
    Received,
    Collection,
    Delivery,
    Sequence,
    Value,
    Time,
    NewId,
    NewCause,
}

fn changed(original: &m::ObservationInput, change: Change) -> m::ObservationInput {
    let mut next = original.clone();
    let delivery = &mut next.delivery;
    match change {
        Change::Same => {}
        Change::Received => delivery.receipt.received_at = at(44),
        Change::Collection => delivery.receipt.collection_id += 1,
        Change::Delivery => delivery.receipt.delivery_id += 1,
        Change::Sequence => delivery.receipt.sequence += 1,
        Change::Value => delivery.body.fact = Fact::FreeBytes(6 * GIB),
        Change::Time => delivery.body.observed_at = at(44),
        Change::NewId | Change::NewCause => {
            delivery.body.observed_at = at(44);
            delivery.body.valid_until = at(52);
            delivery.receipt.received_at = at(44);
            next.provenance.recorded_at = at(44).into();
            next.provenance.event_id += 100;
            if matches!(change, Change::NewId) {
                delivery.body.key.observation_id += 100;
            } else {
                delivery.body.key.cause_id += 100;
            }
        }
    }
    next
}

fn source_identity(change: Change) -> Vec<u64> {
    let [original, protected] = pair(at(40), 3);
    let next = changed(&original, change);
    let mut ledger = m::ObservationLedger::default();
    let accepted = m::ingest_observation(&mut ledger, &original, &blocks(), Some(at(40)));
    assert!(matches!(
        accepted,
        m::IngestOutcome::Accepted {
            independent_support_added: true,
            ..
        }
    ));
    let status = m::ingest_observation(&mut ledger, &next, &blocks(), Some(at(44)));
    let initial = d::ingest_observations(&[record(&original)]);
    let merged = d::ingest_observations(&[record(&original), record(&next)]);
    let prior = drive(&initial, at(44), false, None);
    let actual = drive(&merged, at(44), false, None);
    let (mut cycle, decision) = active(40);
    assert_eq!(replay(&mut cycle, request(40)), decision);
    let result = cycle.evaluate(request(44), &blocks(), running, || {
        Ok([next.clone(), protected])
    });
    let key = next.delivery.body.key.into();
    match change {
        Change::Value | Change::Time => {
            assert_eq!(status, m::IngestOutcome::QuarantinedConflict { key });
            assert_eq!(
                m::ingest_observation(&mut ledger, &original, &blocks(), Some(at(44))),
                m::IngestOutcome::AlreadyQuarantined { key }
            );
            assert!(ledger.entries.is_empty());
            assert!(ledger.latest_by_source_obs.is_empty());
            assert_eq!(actual.reason, d::StageReason::Conflict);
            assert_eq!(actual.output, d::DriveOutputKind::UnconfirmedHold);
            assert_eq!(result, Err(Error::KeyConflict));
            assert_eq!(cycle.goal_state(decision.goal.id), Some(G::Held));
            assert_eq!(
                cycle.evaluate(request(40), &blocks(), running, || unreachable!()),
                Err(Error::Stale)
            );
        }
        Change::NewId | Change::NewCause => {
            assert!(matches!(
                status,
                m::IngestOutcome::Accepted {
                    independent_support_added: false,
                    updated_latest: true,
                    ..
                }
            ));
            let current = result.unwrap();
            assert_eq!(current.goal.id, decision.goal.id);
            assert!(current.evidence.contains(&next.delivery.body.key));
            assert_eq!(actual.independent_support, 1);
            let signal = actual.signal.as_ref().unwrap();
            assert_ne!(signal.id, prior.signal.unwrap().id);
            assert_eq!(signal.content.valid_until, Some(at(52)));
            assert_eq!(signal.id.observation_keys, [next.delivery.body.key.into()]);
            assert_eq!(
                drive(&merged, at(52), false, None).reason,
                d::StageReason::NoSupport
            );
        }
        _ => {
            assert_eq!(
                status,
                m::IngestOutcome::Deduplicated {
                    key,
                    independent_support_added: false
                }
            );
            assert_eq!(result.unwrap().goal, decision.goal);
            assert_eq!(actual.signal, prior.signal);
            let signal = actual.signal.as_ref().unwrap();
            assert_eq!(signal.content.valid_until, Some(at(48)));
            let registry = d::register_signals(&[signal.clone(), prior.signal.unwrap()]);
            assert_eq!(registry.accepted.len(), 1);
            assert_eq!(registry.deduplicated_count, 1);
            assert_eq!(
                drive(&merged, at(48), false, None).reason,
                d::StageReason::NoSupport
            );
            let mut calls = Vec::new();
            let old = Request {
                now: at(48),
                ..request(40)
            };
            assert_eq!(model(&mut cycle, old, &mut calls), Err(Error::Stale));
            assert!(calls.is_empty());
        }
    }
    assert_eq!(cycle.used().evaluations, 2);
    vec![
        ledger.entries.len() as u64,
        ledger.quarantined.len() as u64,
        merged.deduplicated_count as u64,
        actual.independent_support as u64,
        cycle.observed_count() as u64,
    ]
}

fn body_conflicts() -> Vec<u64> {
    let (mut cycle, decision) = active(40);
    let plan = proposed(&mut cycle, &decision, request(40));
    let mut rig = Rig::ready(plan, at(41));
    let body = plan.body;
    let key = rig.key();
    assert_eq!(cycle.prepare(plan.spec), Ok(A::Prepared));
    rig.lookup(A::Prepared);
    let mut conflicts = 0;
    let rows = [
        Body {
            source: Target {
                generation: 8,
                ..SOURCE
            },
            ..body
        },
        Body {
            source: Target { id: 11, ..SOURCE },
            ..body
        },
        Body {
            destination: Target { id: 21, ..DEST },
            ..body
        },
        Body {
            destination: Target {
                generation: 9,
                ..DEST
            },
            ..body
        },
        Body {
            item: SyntheticItem {
                content_id: 32,
                ..ITEM
            },
            ..body
        },
        Body {
            item: SyntheticItem { bytes: GIB, ..ITEM },
            ..body
        },
        Body {
            item: SyntheticItem {
                target: Target {
                    generation: 6,
                    ..ITEM.target
                },
                ..ITEM
            },
            ..body
        },
        Body {
            task: Task {
                goal_id: 102,
                ..body.task
            },
            ..body
        },
    ];
    for changed_body in rows {
        let grant = rig.control.grant(changed_body).unwrap();
        let result = rig.broker.prepare(
            &mut rig.control,
            key,
            changed_body,
            movement(),
            Some(&grant),
        );
        assert_eq!(result, Err(Error::KeyConflict));
        conflicts += u64::from(result == Err(Error::KeyConflict));
        assert_eq!(
            rig.broker.prepare(
                &mut rig.control,
                key + 1,
                changed_body,
                movement(),
                Some(&grant)
            ),
            Err(Error::Unknown)
        );
    }
    for invalid in [
        Body {
            contract: 2,
            ..body
        },
        Body {
            implementation: 2,
            ..body
        },
    ] {
        assert!(matches!(rig.control.grant(invalid), Err(Error::Invalid)));
    }
    assert_eq!(
        rig.broker.prepare(
            &mut rig.control,
            key + 1,
            body,
            movement(),
            Some(&rig.lease)
        ),
        Err(Error::KeyConflict)
    );
    assert_eq!(
        cycle.prepare(MoveSpec {
            to: 21,
            ..plan.spec
        }),
        Err(Error::KeyConflict)
    );
    assert_eq!(
        cycle.prepare(MoveSpec {
            key: key + 1,
            ..plan.spec
        }),
        Err(Error::KeyConflict)
    );
    assert_eq!(rig.broker.state(key + 1), None);
    assert_eq!(rig.usage(), (Budget::default(), movement()));
    rig.untouched();
    vec![
        conflicts,
        rig.sequence(),
        rig.usage().1.write_bytes / GIB,
        rig.counts()[0],
    ]
}

fn reboot_identity() -> Vec<u64> {
    let (mut cycle, decision) = active(40);
    let plan = proposed(&mut cycle, &decision, request(40));
    assert_eq!(cycle.prepare(plan.spec), Ok(A::Prepared));
    let mut rig = Rig::ready(plan, at(41));
    let used = cycle.used();
    let witness = cycle.checkpoint();
    let mut recovered =
        Cycle::restore_synthetic(cycle.checkpoint(), &witness, 2, &blocks(), C::Running).unwrap();
    assert_eq!(recovered.used(), used);
    assert_eq!(recovered.prepare(plan.spec), Ok(A::Cancelled));
    assert_eq!(
        recovered.evaluate(request(40), &blocks(), running, || unreachable!()),
        Err(Error::Stale)
    );
    rig.restore();
    assert_eq!(rig.state(), Some(A::Prepared));
    assert_eq!(rig.usage().1, movement());
    assert_eq!(rig.prepare(movement()), Err(Error::Stopped));
    assert_eq!(rig.confirm(), Ok(A::Cancelled));
    rig.resume(1).unwrap();
    assert_eq!(rig.prepare(movement()), Err(Error::Stale));
    rig.lease = rig.control.grant(plan.body).unwrap();
    rig.lookup(A::Cancelled);
    rig.untouched();
    vec![
        recovered.used().evaluations,
        recovered.used().tokens,
        rig.sequence(),
        rig.usage().1.write_bytes,
        rig.counts()[0],
    ]
}

fn retry_approved() -> Vec<u64> {
    let (mut cycle, mut rig) = begin(false);
    rig.untouched();
    rig.restore();
    assert_eq!(rig.resume(1), Err(Error::Denied));
    reconcile(&mut cycle, &mut rig, Finding::NotRun, A::NotRun, at(52));
    let key = rig.key();
    assert_eq!(rig.usage(), (Budget::default(), Budget::default()));
    assert_eq!(cycle.reserved(), Budget::default());
    rig.resume(2).unwrap();
    assert_eq!(
        rig.broker
            .retry(&mut rig.control, key, movement(), &rig.lease),
        Err(Error::Stale)
    );
    rig.lease = rig.control.grant(rig.plan.body).unwrap();
    rig.lookup(A::NotRun);
    assert_eq!(
        rig.broker.prepare(
            &mut rig.control,
            key + 1,
            rig.plan.body,
            movement(),
            Some(&rig.lease)
        ),
        Err(Error::KeyConflict)
    );
    assert_eq!(
        cycle.qualify_retry(key, at(53), C::Running),
        Err(Error::Stale)
    );
    assert_eq!(
        rig.broker
            .retry(&mut rig.control, key, Budget::default(), &rig.lease),
        Err(Error::Budget)
    );
    rig.untouched();
    assert_eq!(
        cycle.qualify_retry(key, at(54), C::Running),
        Ok(A::Prepared)
    );
    assert_eq!(
        rig.broker
            .retry(&mut rig.control, key, movement(), &rig.lease),
        Ok(A::Prepared)
    );
    assert_eq!(rig.usage().0.retries, 1);
    assert_eq!(rig.usage().1, movement());
    rig.lookup(A::Prepared);
    let result = cycle.recheck_and_start(
        key,
        &blocks(),
        running,
        || Ok(final_read(at(54), 3, Some(0))),
        |spec| {
            assert_eq!(spec, rig.plan.spec);
            rig.world.set_clock(Some(at(54)));
            assert_eq!(rig.start(), Ok(A::Started));
            rig.send(Stage::Copy, at(54))?;
            rig.send(Stage::Remove, at(55))
        },
    );
    assert_eq!(result, Ok(A::Checking));
    reconcile(&mut cycle, &mut rig, Finding::Verified, A::Verified, at(56));
    rig.lookup(A::Verified);
    assert_eq!(
        cycle.qualify_retry(key, at(57), C::Running),
        Err(Error::Denied)
    );
    assert_eq!(
        rig.broker
            .retry(&mut rig.control, key, movement(), &rig.lease),
        Err(Error::Stale)
    );
    let [copies, removals] = rig.counts();
    vec![
        cycle.used().retries,
        rig.usage().0.retries,
        copies,
        removals,
        rig.usage().1.write_bytes,
    ]
}

fn no_resend(cycle: &mut Cycle, rig: &mut Rig) {
    let key = rig.key();
    let before = (rig.counts(), rig.usage(), rig.sequence());
    rig.lookup(A::Review);
    assert_eq!(
        cycle.qualify_retry(key, at(57), C::Running),
        Err(Error::Denied)
    );
    let grant = rig.control.grant(rig.plan.body).unwrap();
    assert_eq!(
        rig.broker.retry(&mut rig.control, key, movement(), &grant),
        Err(Error::Stale)
    );
    assert_eq!(
        rig.broker.prepare(
            &mut rig.control,
            key,
            rig.plan.body,
            movement(),
            Some(&grant)
        ),
        Ok(A::Review)
    );
    assert_eq!(
        rig.broker.prepare(
            &mut rig.control,
            key + 1,
            rig.plan.body,
            movement(),
            Some(&grant)
        ),
        Err(Error::KeyConflict)
    );
    assert_eq!(
        cycle.recheck_and_start(
            key,
            &blocks(),
            running,
            || unreachable!(),
            |_| unreachable!()
        ),
        Ok(A::Review)
    );
    assert_eq!((rig.counts(), rig.usage(), rig.sequence()), before);
    assert_eq!(cycle.goal_state(rig.plan.body.task.goal_id), Some(G::Held));
}

fn trace_gap() -> Vec<u64> {
    let (mut cycle, mut rig) = begin(false);
    rig.restore();
    // 같은 실물에서 추적 공백 전후의 미호출 증거를 대조한다.
    assert_eq!(rig.candidate(), Ok(Finding::NotRun));
    let complete = rig.proof(at(53), true);
    assert!(complete.non_execution_proven);
    assert_eq!(complete.measured_usage, Some(Budget::default()));
    rig.control.set_stored_control_version(None);
    assert_eq!(rig.candidate(), Ok(Finding::Unknown));
    assert_eq!(rig.confirm(), Err(Error::Unavailable));
    assert_eq!(rig.state(), Some(A::Started));
    let key = rig.key();
    // 출발지 사본만으로 미호출 증명을 만들지 않는다.
    assert_eq!(
        cycle.reconcile_move(key, running, |spec| {
            assert_eq!(spec, rig.plan.spec);
            let gap = rig.proof(at(53), false);
            assert_eq!(gap.source, complete.source);
            assert_eq!(gap.destination, complete.destination);
            assert!(!gap.non_execution_proven);
            assert_eq!(gap.measured_usage, None);
            Ok(gap)
        }),
        Ok(A::Review)
    );
    assert_eq!(cycle.prepare(rig.plan.spec), Ok(A::Review));
    assert_eq!(
        cycle.qualify_retry(key, at(55), C::Running),
        Err(Error::Denied)
    );
    assert_eq!(rig.prepare(movement()), Err(Error::Unavailable));
    assert_eq!(rig.effect(Stage::Copy), Err(Error::Unavailable));
    assert_eq!(rig.usage().1, movement());
    rig.untouched();
    vec![
        rig.counts()[0],
        rig.counts()[1],
        cycle.reserved().write_bytes / GIB,
        rig.usage().1.write_bytes / GIB,
    ]
}

fn isolated(intact: bool) -> Vec<u64> {
    let (mut cycle, mut rig) = begin(true);
    let copied = rig.proof(at(53), true);
    assert_eq!(copied.destination, (DEST.id, Some(ITEM)));
    assert_eq!(copied.measured_usage, Some(movement()));
    assert_eq!(rig.candidate(), Ok(Finding::Partial));
    let finding = if intact {
        Finding::Partial
    } else {
        rig.world.replace_destination_item(Some(SyntheticItem {
            content_id: 88,
            ..ITEM
        }));
        Finding::Unknown
    };
    reconcile(&mut cycle, &mut rig, finding, A::Review, at(53));
    // 목적지 내용이 달라져도 이미 기록한 호출과 계량은 사라지지 않는다.
    let observed = rig.proof(at(53), true);
    assert_eq!(observed.destination == copied.destination, intact);
    assert_eq!(observed.copy_committed_at, Some(at(51)));
    assert_eq!(observed.removal_committed_at, None);
    assert_eq!(observed.measured_usage, copied.measured_usage);
    assert_eq!(observed.measured_usage, Some(rig.usage().0));
    assert!(!observed.non_execution_proven);
    assert_eq!(rig.effect(Stage::Copy), Err(Error::Stale));
    assert_eq!(rig.effect(Stage::Remove), Err(Error::Stale));
    no_resend(&mut cycle, &mut rig);
    rig.restore();
    assert_eq!(rig.candidate(), Ok(finding));
    rig.resume(1).unwrap();
    rig.lease = rig.control.grant(rig.plan.body).unwrap();
    no_resend(&mut cycle, &mut rig);
    let [copies, removals] = rig.counts();
    vec![
        copies,
        removals,
        rig.usage().0.write_bytes / GIB,
        cycle.used().retries,
    ]
}

#[test]
fn identity() {
    let slots: &[(Slot, &[u64])] = &[
        (("X18", "same"), &[1, 0, 1, 1, 2]),
        (("X18", "received_at"), &[1, 0, 1, 1, 2]),
        (("X18", "collection_id"), &[1, 0, 1, 1, 2]),
        (("X18", "delivery_id"), &[1, 0, 1, 1, 2]),
        (("X18", "sequence"), &[1, 0, 1, 1, 2]),
        (("X18", "value"), &[0, 1, 0, 0, 1]),
        (("X18", "observed_at"), &[0, 1, 0, 0, 1]),
        (("X18", "new_id"), &[2, 0, 0, 1, 3]),
        (("X18", "new_cause"), &[2, 0, 0, 1, 3]),
        (("X18", "body"), &[8, 1, 2, 0]),
        (("X18", "reboot"), &[1, 4, 2, 0, 0]),
        (("X19", "A"), &[1, 1, 1, 1, 0]),
        (("X19", "B"), &[0, 0, 2, 2]),
        (("X19", "partial"), &[1, 0, 2, 0]),
        (("X19", "unknown"), &[1, 0, 2, 0]),
    ];
    let result = verify_plan("goals::identity", slots, |group| {
        group.run(("X18", "same"), || source_identity(Change::Same));
        group.run(("X18", "received_at"), || source_identity(Change::Received));
        group.run(("X18", "collection_id"), || {
            source_identity(Change::Collection)
        });
        group.run(("X18", "delivery_id"), || source_identity(Change::Delivery));
        group.run(("X18", "sequence"), || source_identity(Change::Sequence));
        group.run(("X18", "value"), || source_identity(Change::Value));
        group.run(("X18", "observed_at"), || source_identity(Change::Time));
        group.run(("X18", "new_id"), || source_identity(Change::NewId));
        group.run(("X18", "new_cause"), || source_identity(Change::NewCause));
        group.run(("X18", "body"), body_conflicts);
        group.run(("X18", "reboot"), reboot_identity);
        group.run(("X19", "A"), retry_approved);
        group.run(("X19", "B"), trace_gap);
        group.run(("X19", "partial"), || isolated(true));
        group.run(("X19", "unknown"), || isolated(false));
    });
    assert_eq!(result, Ok(()));
}

fn rank(r: Request, priority: k::Priority) -> (Request, k::Candidate) {
    (
        r,
        k::Candidate {
            id: r.evaluation_id,
            priority,
            deadline: r.outcome.deadline,
            supported_benefit: 5,
            risk: 1,
            cost: 4,
            waiting_ms: 0,
            eligible: true,
        },
    )
}

fn queue() -> Vec<u64> {
    let mut cycle = Cycle::new(OUTCOME, total(), config(0));
    let mut reads = Vec::new();
    let mut calls = Vec::new();
    let mut goals = Vec::new();
    for second in [50, 55] {
        let urgent = Request {
            priority: d::Priority::P1Urgent,
            ..request(second)
        };
        let waiting = Request {
            evaluation_id: 99,
            ..request(second)
        };
        let rows = [
            rank(waiting, k::Priority::P3),
            rank(urgent, k::Priority::P1),
        ];
        let decision = cycle
            .run_best(&rows, &blocks(), running, |selected| {
                reads.push(selected.evaluation_id);
                Ok(pair(selected.now, 3))
            })
            .unwrap()
            .unwrap();
        assert_eq!(
            decision.evaluation.unwrap().evaluation_id,
            urgent.evaluation_id
        );
        let proposal = model(&mut cycle, urgent, &mut calls).unwrap();
        let linked = plan(&decision, proposal.candidate_id);
        assert_eq!(linked.spec.evaluation_id, urgent.evaluation_id);
        goals.push(linked.body.task.goal_id);
        assert_eq!(cycle.next_candidate_review(99), Some(at(second + 5)));
        if second == 50 {
            assert_eq!(cycle.take_deferral_alert(99), None);
        }
    }
    assert_eq!(reads, [50, 55]);
    assert_eq!(calls, reads);
    assert_eq!(goals, [101, 101]);
    let alert = cycle.take_deferral_alert(99).unwrap();
    assert_eq!(alert.candidate_id, 99);
    assert_eq!(alert.deadline_ms, at(60).ms);
    assert_eq!(cycle.take_deferral_alert(99), None);
    assert_eq!(cycle.reserved(), Budget::default());
    vec![
        reads.len() as u64,
        calls.len() as u64,
        alert.consecutive_deferrals,
        cycle.used().evaluations,
        cycle.used().tokens,
    ]
}

fn denied_candidate() -> Vec<u64> {
    let limit = Budget {
        observations: 3,
        ..total()
    };
    let mut cycle = Cycle::with_limits(OUTCOME, total(), limit, config(0));
    let first = evaluate(&mut cycle, request(40));
    let plan = plan(&first, first.goal.id);
    let mut reads = 0;
    let result = cycle.run_best(
        &[rank(request(44), k::Priority::P3)],
        &blocks(),
        running,
        |r| {
            reads += 1;
            Ok(pair(r.now, 3))
        },
    );
    assert_eq!(result, Err(Error::Budget));
    assert_eq!(cycle.goal_state(first.goal.id), Some(G::Held));
    let mut calls = Vec::new();
    assert_eq!(
        model(&mut cycle, request(40), &mut calls),
        Err(Error::Denied)
    );
    let task = Budget {
        cost_units: 3,
        ..total()
    };
    let mut rig = Rig::new(plan, at(44), total(), task);
    assert_eq!(
        rig.prepare(Budget {
            cost_units: 4,
            ..movement()
        }),
        Err(Error::Budget)
    );
    assert_eq!(rig.state(), None);
    rig.untouched();
    vec![
        reads,
        calls.len() as u64,
        cycle.used().evaluations,
        rig.sequence(),
        rig.counts()[0],
    ]
}

fn probe_cost() -> Budget {
    Budget {
        evaluations: 1,
        observations: 2,
        time_ms: 4,
        read_bytes: 8,
        write_bytes: 2,
        cost_units: 4,
        ..Budget::default()
    }
}

fn discovery() -> Vec<u64> {
    let mut ledger = SyntheticPurposeLedger::new(OUTCOME.purpose_id, total(), config(0));
    ledger.register(OUTCOME, total()).unwrap();
    let mut entries = Vec::new();
    let cost = probe_cost();
    let measured = Budget {
        time_ms: 2,
        cost_units: 3,
        ..cost
    };
    let missing = cost.remaining(measured).unwrap();
    for (id, discovered, unknown) in [
        (1, None, Budget::default()),
        (2, Some(OUTCOME), Budget::default()),
        (3, Some(OUTCOME), Budget::default()),
        (4, None, missing),
    ] {
        let result = ledger.evaluate(id, None, d::Priority::P3Improvement, cost, |reserved| {
            assert_eq!(reserved, cost);
            entries.push(id);
            ProbeUsage {
                discovered,
                measured,
                unknown,
            }
        });
        assert_eq!(result, Ok(discovered));
        assert_eq!(ledger.purpose_used().evaluations, id);
        assert_eq!(ledger.purpose_used().cost_units, id * 3);
    }
    assert_eq!(
        ledger.evaluate(
            3,
            None,
            d::Priority::P3Improvement,
            cost,
            |_| unreachable!()
        ),
        Err(Error::KeyConflict)
    );
    assert_eq!(ledger.purpose_reserved(), missing);
    let bound = ledger.outcome_used(OUTCOME).unwrap();
    assert_eq!(bound, measured.checked_add(measured).unwrap());
    let used = ledger.purpose_used();
    assert_eq!(used.tokens, 0);
    assert_eq!(used.read_bytes, 32);
    assert_eq!(used.write_bytes, 8);
    vec![
        entries.len() as u64,
        used.evaluations,
        used.cost_units,
        ledger.purpose_reserved().cost_units,
        bound.evaluations,
        bound.cost_units,
    ]
}

fn pool(total: Budget) -> d::BudgetPool {
    d::BudgetPool {
        total,
        used: Budget::default(),
        pending_reserved: Budget::default(),
        protected_emergency: Budget::default(),
    }
}

fn usage_snapshot(limit: Budget) -> d::EvalUsageSnapshot {
    d::EvalUsageSnapshot {
        purpose_budget: Some(pool(limit)),
        outcome_budget: Some(pool(limit)),
        outcome_evals_used: 0,
        emergency_evals_used: 0,
        explorations_used: 0,
        backoff_until: None,
        existing_eval_ids: Default::default(),
        counter_key: Some(OUTCOME.logical_counter_key()),
    }
}

fn admission(id: u64, cost: Budget) -> d::EvalRequest {
    d::EvalRequest {
        eval_id: d::EvaluationId {
            purpose_id: OUTCOME.purpose_id,
            evaluation_id: id,
        },
        outcome_key: Some(OUTCOME),
        priority: d::Priority::P3Improvement,
        request_budget: cost,
        is_exploration: false,
        permitted: true,
        control_state: C::Running,
        now: Some(at(40)),
    }
}

fn reservation_axes() -> Vec<u64> {
    let cost = Budget {
        tokens: 4,
        retries: 1,
        ..probe_cost()
    };
    let request = admission(1, cost);
    let cfg = config(0);
    let full = d::admit_evaluation(&request, Some(&cfg), &usage_snapshot(cost)).unwrap();
    let d::EvalAdmission::Admitted {
        reserved,
        settlement,
        eval_id,
        ..
    } = full
    else {
        unreachable!()
    };
    assert_eq!(reserved, cost);
    let settled =
        d::settle_evaluation(eval_id, settlement, reserved, cost, Budget::default(), true).unwrap();
    assert_eq!(settled.charged, cost);
    assert_eq!(settled.released, Budget::default());
    let limits = [
        Budget {
            evaluations: 0,
            ..cost
        },
        Budget {
            observations: 1,
            ..cost
        },
        Budget { time_ms: 3, ..cost },
        Budget {
            read_bytes: 7,
            ..cost
        },
        Budget {
            write_bytes: 1,
            ..cost
        },
        Budget { tokens: 3, ..cost },
        Budget {
            cost_units: 3,
            ..cost
        },
        Budget { retries: 0, ..cost },
    ];
    let mut rejected = Vec::new();
    for limit in limits {
        let mut count = 0;
        for purpose in [true, false] {
            let mut snapshot = usage_snapshot(cost);
            if purpose {
                snapshot.purpose_budget = Some(pool(limit));
            } else {
                snapshot.outcome_budget = Some(pool(limit));
            }
            let result = d::admit_evaluation(&request, Some(&cfg), &snapshot);
            assert_eq!(result, Err(Error::Budget));
            count += u64::from(result.is_err());
        }
        rejected.push(count);
    }
    assert_eq!(
        d::admit_evaluation(&request, None, &usage_snapshot(cost)),
        Err(Error::Budget)
    );
    rejected
}

fn additional_budget() -> Vec<u64> {
    let mut observed = Vec::new();
    for (purpose, bound) in [(8, 8), (7, 8), (8, 7)] {
        let initial = probe_cost();
        let mut snapshot = usage_snapshot(total());
        let mut entry = admission(1, initial);
        entry.outcome_key = None;
        let cfg = config(0);
        let admitted = d::admit_evaluation(&entry, Some(&cfg), &snapshot).unwrap();
        let d::EvalAdmission::AdmittedPendingOutcome {
            eval_id, reserved, ..
        } = admitted
        else {
            unreachable!()
        };
        let binding = d::bind_outcome_after_entry(
            eval_id,
            OUTCOME,
            entry.priority,
            reserved,
            Some(&cfg),
            &snapshot,
        )
        .unwrap();
        assert_eq!(binding.new_outcome_evals_used, 1);
        let usage = d::settle_evaluation(
            eval_id,
            binding.settlement,
            reserved,
            initial,
            Budget::default(),
            false,
        )
        .unwrap();
        snapshot.outcome_evals_used = binding.new_outcome_evals_used;
        snapshot.existing_eval_ids.insert(
            binding.eval_id,
            d::ExistingEvalRecord {
                outcome_key: Some(binding.outcome_key),
                priority: entry.priority,
            },
        );
        snapshot.purpose_budget = Some(d::BudgetPool {
            used: usage.charged,
            ..pool(Budget {
                cost_units: purpose,
                ..total()
            })
        });
        snapshot.outcome_budget = Some(d::BudgetPool {
            used: usage.charged,
            ..pool(Budget {
                cost_units: bound,
                ..total()
            })
        });
        let extra = Budget {
            observations: 1,
            cost_units: 4,
            ..Budget::default()
        };
        let continuation = admission(binding.eval_id.evaluation_id, extra);
        let result = d::admit_evaluation(&continuation, Some(&cfg), &snapshot);
        if purpose == 8 && bound == 8 {
            let d::EvalAdmission::ContinueExisting {
                extra_reserved,
                new_evaluation_count,
                ..
            } = result.unwrap()
            else {
                unreachable!()
            };
            assert_eq!(extra_reserved, extra);
            assert_eq!(new_evaluation_count, 0);
            let charged = d::settle_evaluation(
                eval_id,
                binding.settlement,
                extra_reserved,
                extra,
                Budget::default(),
                false,
            )
            .unwrap();
            observed.push(charged.charged.cost_units);
        } else {
            assert_eq!(result, Err(Error::Budget));
            observed.push(u64::from(result.is_ok()));
        }
    }
    observed
}

fn late_binding() -> Vec<u64> {
    let mut ledger = SyntheticPurposeLedger::new(OUTCOME.purpose_id, total(), config(1));
    ledger.register(OUTCOME, total()).unwrap();
    let cost = probe_cost();
    let mut entered = Vec::new();
    for id in 1..=11 {
        let result = ledger.evaluate(
            id,
            Some(OUTCOME),
            d::Priority::P3Improvement,
            cost,
            |reserved| {
                entered.push(id);
                ProbeUsage {
                    discovered: Some(OUTCOME),
                    measured: reserved,
                    unknown: Budget::default(),
                }
            },
        );
        assert_eq!(result, Ok(Some(OUTCOME)));
    }
    let before = ledger.outcome_used(OUTCOME).unwrap();
    assert_eq!(before.evaluations, 11);
    assert_eq!(
        ledger.evaluate(
            12,
            Some(OUTCOME),
            d::Priority::P3Improvement,
            cost,
            |_| unreachable!()
        ),
        Err(Error::Budget)
    );
    let late = ledger.evaluate(13, None, d::Priority::P3Improvement, cost, |reserved| {
        entered.push(13);
        ProbeUsage {
            discovered: Some(OUTCOME),
            measured: reserved,
            unknown: Budget::default(),
        }
    });
    assert_eq!(late, Err(Error::Budget));
    assert_eq!(ledger.outcome_used(OUTCOME), Some(before));
    assert_eq!(ledger.purpose_used(), before.checked_add(cost).unwrap());
    let urgent = ledger.evaluate(14, Some(OUTCOME), d::Priority::P1Urgent, cost, |reserved| {
        entered.push(14);
        ProbeUsage {
            discovered: None,
            measured: reserved,
            unknown: Budget::default(),
        }
    });
    assert_eq!(urgent, Ok(Some(OUTCOME)));
    assert!(!entered.contains(&12));
    let outcome = ledger.outcome_used(OUTCOME).unwrap();
    assert_eq!(ledger.purpose_reserved(), Budget::default());
    vec![
        entered.len() as u64,
        ledger.purpose_used().evaluations,
        outcome.evaluations,
        outcome.cost_units,
    ]
}

// 탐색 표시와 대기 만료를 검사하는 단독 진입 대조다. 복원 증거와 구분한다.
fn exploration() -> Vec<u64> {
    let mut snapshot = usage_snapshot(total());
    let cfg = config(0);
    let mut entered = Vec::new();
    for id in 1..=3 {
        let mut r = admission(id, probe_cost());
        r.is_exploration = true;
        r.priority = d::Priority::P4Exploration;
        let actual = d::admit_evaluation(&r, Some(&cfg), &snapshot).unwrap();
        let d::EvalAdmission::Admitted {
            new_explorations_used,
            new_outcome_evals_used,
            eval_id,
            reserved,
            settlement,
            ..
        } = actual
        else {
            unreachable!()
        };
        assert_eq!(eval_id, r.eval_id);
        assert_eq!(new_explorations_used, id);
        assert_eq!(new_outcome_evals_used, id);
        assert_eq!(settlement, d::SettlementPlan::LinkedToOutcome(OUTCOME));
        let usage = d::settle_evaluation(
            eval_id,
            settlement,
            reserved,
            reserved,
            Budget::default(),
            false,
        )
        .unwrap();
        snapshot.explorations_used = new_explorations_used;
        snapshot.outcome_evals_used = new_outcome_evals_used;
        for pool in [&mut snapshot.purpose_budget, &mut snapshot.outcome_budget] {
            let pool = pool.as_mut().unwrap();
            pool.used = pool.used.checked_add(usage.charged).unwrap();
        }
        snapshot.existing_eval_ids.insert(
            eval_id,
            d::ExistingEvalRecord {
                outcome_key: r.outcome_key,
                priority: r.priority,
            },
        );
        entered.push(new_explorations_used);
    }
    snapshot.backoff_until = Some(at(41));
    let mut next = admission(4, probe_cost());
    next.is_exploration = true;
    next.priority = d::Priority::P4Exploration;
    next.now = Some(at(42));
    assert_eq!(
        d::admit_evaluation(&next, Some(&cfg), &snapshot),
        Err(Error::Budget)
    );
    assert_eq!(snapshot.purpose_budget.unwrap().used.evaluations, 3);
    assert_eq!(snapshot.outcome_budget, snapshot.purpose_budget);
    restored_probes(&snapshot, &next);
    // 같은 시각·키·비용에서 탐색 표시만 빼면 일반 평가 여유가 있다.
    next.is_exploration = false;
    assert!(matches!(
        d::admit_evaluation(&next, Some(&cfg), &snapshot),
        Ok(d::EvalAdmission::Admitted {
            new_outcome_evals_used: 4,
            new_explorations_used: 3,
            ..
        })
    ));
    entered
}

fn no_entry(cycle: &mut Cycle, r: Request, reason: Error) {
    let before = (cycle.used(), cycle.reserved(), cycle.observed_count());
    let mut reads = 0;
    let result = cycle.evaluate(r, &blocks(), running, || {
        reads += 1;
        Ok(pair(r.now, 3))
    });
    assert_eq!(result, Err(reason));
    assert_eq!(reads, 0);
    assert_eq!(
        (cycle.used(), cycle.reserved(), cycle.observed_count()),
        before
    );
}

fn discover_probe(
    cycle: &mut Cycle,
    r: Request,
    reads: &mut Vec<u64>,
) -> Result<Option<d::OutcomeKey>, Error> {
    cycle.discover(r, &blocks(), running, probe_cost(), |reserved| {
        assert_eq!(reserved, probe_cost());
        reads.push(r.evaluation_id);
        ProbeUsage {
            discovered: Some(OUTCOME),
            measured: reserved,
            unknown: Budget::default(),
        }
    })
}

fn probe_prefix(limit: Budget) -> (Cycle, Vec<u64>) {
    let mut cycle = Cycle::with_limits(OUTCOME, total(), limit, config(0));
    let mut reads = Vec::new();
    for id in 1..=3 {
        let r = Request {
            priority: d::Priority::P4Exploration,
            ..request(id)
        };
        assert_eq!(discover_probe(&mut cycle, r, &mut reads), Ok(Some(OUTCOME)));
        assert_eq!(cycle.used().evaluations, id);
        assert_eq!(cycle.reserved(), Budget::default());
    }
    assert_eq!(reads, [1, 2, 3]);
    (cycle, reads)
}

fn fourth_probe(id: u64) -> Request {
    let until = remap(request(41), 2).now;
    let r = Request {
        evaluation_id: id,
        priority: d::Priority::P4Exploration,
        ..remap(request(42), 2)
    };
    assert_eq!(r.now.boot_id, until.boot_id);
    assert_eq!(r.now.ms, until.ms + 1000);
    r
}

// 복원 회차에는 탐색 표시·대기 상태를 넣을 수 없다. 우선순위만 같은 요청을 계측한다.
fn restored_probes(snapshot: &d::EvalUsageSnapshot, next: &d::EvalRequest) {
    // 별도 대조에서만 키의 관측 몫을 네 건으로 제한해 실제 차감을 판별한다.
    let limit = Budget {
        observations: 8,
        ..total()
    };
    let (source, mut reads) = probe_prefix(limit);
    let (independent, _) = probe_prefix(limit);
    let witness = independent.checkpoint();
    let mut restored =
        Cycle::restore_synthetic(source.checkpoint(), &witness, 2, &blocks(), C::Running).unwrap();
    let before = restored.used();
    assert_eq!(before, source.used());
    assert_eq!(before, snapshot.purpose_budget.unwrap().used);
    assert_eq!(restored.reserved(), source.reserved());
    let key = next.outcome_key.unwrap();
    let r = fourth_probe(next.eval_id.evaluation_id);
    assert_eq!(r.outcome.purpose_id, key.purpose_id);
    assert_eq!(r.outcome.target.id, key.target_id);
    assert_eq!(r.priority, next.priority);
    assert_eq!(r.now.ms, next.now.unwrap().ms);
    assert_ne!(r.now.boot_id, next.now.unwrap().boot_id);
    assert!(!reads.contains(&r.evaluation_id));

    // 같은 복원 지점의 선결합 대조다. 두 경로 모두 탐색 횟수 보호의 증거는 아니다.
    let mut bound = restored.clone();
    let mut bound_reads = 0;
    let direct = bound.evaluate(r, &blocks(), running, || {
        bound_reads += 1;
        Ok(pair(r.now, 3))
    });
    let prior = reads.len();
    let observed = discover_probe(&mut restored, r, &mut reads);
    assert_eq!(observed.as_ref().err(), direct.as_ref().err());
    assert_eq!(reads.len() - prior, bound_reads);
    assert_eq!(restored.used().evaluations, reads.len() as u64);
    assert_eq!(bound.used().evaluations, restored.used().evaluations);
    assert_eq!(bound.used().observations, restored.used().observations);
    assert_eq!(bound.reserved(), Budget::default());
    assert_eq!(restored.reserved(), Budget::default());

    // 키별 누계는 별도 공개 원장으로 교차 대조한다. 복원 내부 원장의 판독은 아니다.
    let mut ledger = SyntheticPurposeLedger::new(key.purpose_id, total(), config(0));
    ledger.register(key, limit).unwrap();
    let mut metered = Vec::new();
    for id in [1, 2, 3, r.evaluation_id] {
        let result = ledger.evaluate(id, Some(key), r.priority, probe_cost(), |reserved| {
            metered.push(id);
            ProbeUsage {
                discovered: None,
                measured: reserved,
                unknown: Budget::default(),
            }
        });
        if id == r.evaluation_id {
            assert_eq!(result, observed);
        } else {
            assert_eq!(result, Ok(Some(key)));
        }
    }
    assert_eq!(reads, metered);
    assert_eq!(restored.used(), ledger.purpose_used());
    assert_eq!(ledger.outcome_used(key), Some(restored.used()));
    assert_eq!(ledger.purpose_reserved(), restored.reserved());
    // 네 번째 조회가 발생하면 차감과 후속 차단만 확인한다. 탐색 거부로 집계하지 않는다.
    if let Ok(decision) = direct {
        assert_eq!(decision.bound, Some(r.outcome));
        assert_eq!(decision.evaluation.unwrap().evaluation_id, r.evaluation_id);
        assert_eq!(bound_reads, 1);
        assert_eq!(restored.used(), before.checked_add(probe_cost()).unwrap());
        assert_eq!(restored.used().observations, limit.observations);
        assert!(total().remaining(restored.used()).unwrap().observations >= 2);
        no_entry(&mut restored, remap(request(43), 2), Error::Budget);
        no_entry(&mut bound, remap(request(43), 2), Error::Budget);
    } else {
        assert_eq!(observed, Err(Error::Budget));
        assert_eq!(bound_reads, 0);
        assert_eq!(restored.used(), before);
        assert_eq!(bound.used(), before);
    }
}

fn prefill(emergency: u64) -> (Cycle, Vec<u64>) {
    let mut cycle = Cycle::new(OUTCOME, total(), config(emergency));
    let mut reads = Vec::new();
    for second in 1..=13 {
        let r = Request {
            priority: if emergency == 0 && second <= 3 {
                d::Priority::P4Exploration
            } else {
                d::Priority::P3Improvement
            },
            change_permitted: false,
            ..request(second)
        };
        let result = cycle.evaluate(r, &blocks(), running, || {
            reads.push(r.evaluation_id);
            Ok(pair(r.now, 3))
        });
        if second <= 12 - emergency {
            let decision = result.unwrap();
            assert_eq!(decision.reason, Some(Error::Denied));
            assert_eq!(decision.goal.state, G::Absent);
            assert_eq!(reads.len() as u64, second);
            assert_eq!(cycle.used().evaluations, second);
        } else {
            assert_eq!(result, Err(Error::Budget));
            assert_eq!(reads.len() as u64, 12 - emergency);
        }
    }
    assert_eq!(cycle.used().evaluations, 12 - emergency);
    assert_eq!(cycle.used().observations, 2 * (12 - emergency));
    assert_eq!(cycle.goal_state(101), None);
    assert_eq!(cycle.reserved(), Budget::default());
    (cycle, reads)
}

fn restored_cap(emergency: u64, late: bool) -> (Cycle, Vec<u64>) {
    let (cycle, mut reads) = prefill(emergency);
    let (independent, witness_reads) = prefill(emergency);
    assert_eq!(reads, (1..=12 - emergency).collect::<Vec<_>>());
    assert_eq!(reads, witness_reads);
    let witness = independent.checkpoint();
    let mut restored =
        Cycle::restore_synthetic(cycle.checkpoint(), &witness, 2, &blocks(), C::Running).unwrap();
    assert_eq!(restored.used(), cycle.used());
    assert_eq!(restored.reserved(), cycle.reserved());
    assert_eq!(restored.observed_count(), cycle.observed_count());
    if emergency == 0 {
        // 앞의 세 건과 같은 키다. 여기서는 이미 열두 건이 차서 탐색 상한과 구별할 수 없다.
        let fourth = fourth_probe(42);
        assert!(!reads.contains(&fourth.evaluation_id));
        assert_eq!(fourth.outcome.target.id, OUTCOME.target_id);
        assert_eq!(fourth.outcome.purpose_id, OUTCOME.purpose_id);
        assert!(fourth.now.ms < at(48).ms);
        no_entry(&mut restored, fourth, Error::Budget);
    }
    if late {
        let before = restored.used();
        let prior = reads.len();
        let r = remap(request(48), 2);
        assert_eq!(
            discover_probe(&mut restored, r, &mut reads),
            Err(Error::Budget)
        );
        assert_eq!(reads.len(), prior + 1);
        assert_eq!(reads.last(), Some(&r.evaluation_id));
        assert_eq!(restored.used(), before.checked_add(probe_cost()).unwrap());
        assert_eq!(restored.reserved(), cycle.reserved());
        assert_eq!(restored.observed_count(), cycle.observed_count());
    }
    no_entry(&mut restored, request(49), Error::Stale);
    no_entry(&mut restored, remap(request(49), 2), Error::Budget);
    (restored, reads)
}

fn split_at_cap(cycle: &mut Cycle, rig: &mut Rig, split: Request) {
    let spec = rig.plan.spec;
    let goal = rig.plan.body.task.goal_id;
    assert_eq!((split.now.boot_id, split.now.ms), (2, 51_000));
    assert_ne!(split.evaluation_id, spec.evaluation_id);
    assert_eq!(split.outcome.target, rig.plan.body.source);
    assert_eq!(split.outcome.purpose_id, rig.plan.body.task.purpose_id);
    assert_eq!(cycle.goal_state(goal), Some(G::Active));
    assert_eq!(cycle.prepare(spec), Ok(A::Checking));
    let usage = (cycle.used(), cycle.reserved(), cycle.observed_count());
    let physical = (rig.control.epoch(), move_view(rig));
    rig.world.set_clock(Some(split.now));
    no_entry(cycle, split, Error::Budget);
    let mut calls = Vec::new();
    assert_eq!(model(cycle, split, &mut calls), Err(Error::Invalid));
    let replacement = Request {
        evaluation_id: spec.evaluation_id,
        ..split
    };
    assert_eq!(model(cycle, replacement, &mut calls), Err(Error::Denied));
    assert!(calls.is_empty());
    assert_eq!(cycle.prepare(spec), Ok(A::Checking));
    assert_eq!(
        (cycle.used(), cycle.reserved(), cycle.observed_count()),
        usage
    );
    assert_eq!((rig.control.epoch(), move_view(rig)), physical);
}

type MoveView = (
    MoveSpec,
    Body,
    Option<A>,
    Option<Finding>,
    u64,
    (Budget, Budget),
    [u64; 2],
    [Option<SyntheticItem>; 2],
    [Option<Instant>; 2],
);

// 공개 원장과 실물을 함께 읽는다. 내부 호출 이력이나 내구 시각을 합성하지 않는다.
fn move_view(rig: &Rig) -> MoveView {
    let seen = rig.world.observe();
    assert!(seen.protected_unchanged);
    (
        rig.plan.spec,
        rig.plan.body,
        rig.state(),
        rig.broker.finding(rig.key()),
        rig.sequence(),
        rig.usage(),
        [seen.copy_calls, seen.remove_calls],
        [seen.source, seen.destination],
        [rig.copy_at, rig.removal_at],
    )
}

impl Rig {
    // 동기 인계의 진입·반환만 관측하며 실행 도중의 중지는 확인할 수 없다.
    fn tracked_send(&mut self, stage: Stage, now: Instant) -> Result<(), Error> {
        let spec = self.plan.spec;
        let live = |rig: &Rig| {
            assert_eq!(rig.plan.spec, spec);
            assert_eq!(rig.broker.state(spec.key), Some(A::Started));
            assert_eq!(rig.broker.finding(spec.key), None);
            (rig.control.epoch(), rig.usage())
        };
        let entry = live(self);
        let sequence = self.sequence();
        let calls = self.counts();
        assert_eq!(self.world.observe().source, Some(spec.item));
        let result = self.send(stage, now);
        assert_eq!(live(self), entry);
        assert_eq!(self.sequence(), sequence + 1);
        let history = match stage {
            Stage::Copy => ([0, 0], [1, 0]),
            Stage::Remove => ([1, 0], [1, 1]),
        };
        assert_eq!((calls, self.counts()), history);
        assert_eq!(self.world.observe().destination, Some(spec.item));
        result
    }
}

fn start_urgent_copy(cycle: &mut Cycle, plan: Plan, start: Instant) -> Rig {
    let mut rig = Rig::ready(plan, start);
    let initial = cycle.used();
    let mut checks = 0;
    let started = cycle.start_copy(
        rig.key(),
        &blocks(),
        running,
        || {
            checks += 1;
            Ok(final_read(start, 3, Some(0)))
        },
        |spec| {
            assert_eq!(spec, plan.spec);
            assert_eq!(rig.start(), Ok(A::Started));
            rig.tracked_send(Stage::Copy, start)
        },
    );
    assert_eq!(started, Ok(A::Checking));
    assert_eq!(checks, 1);
    assert_eq!(rig.copy_at, Some(start));
    assert_eq!(rig.counts(), [1, 0]);
    assert_eq!(rig.candidate(), Ok(Finding::Partial));
    assert_eq!(cycle.used().observations, initial.observations + 3);
    assert_eq!(cycle.reserved(), movement());
    rig
}

// 복사와 제거 사이에 별개 평가를 요청한다.
fn ordered_split(mut cycle: Cycle, plan: Plan, start: Instant, split: Request) {
    let initial = cycle.used();
    let mut rig = start_urgent_copy(&mut cycle, plan, start);
    assert!(rig.copy_at.unwrap().ms < split.now.ms);
    split_at_cap(&mut cycle, &mut rig, split);
    let after_split = cycle.goal_state(plan.body.task.goal_id);
    let now = later(split.now, 1);
    rig.world.set_clock(Some(now));
    let copies = rig.proof(now, true);
    assert_eq!(copies.copy_committed_at, Some(start));
    assert_eq!(copies.removal_committed_at, None);
    assert_eq!(copies.source, (plan.spec.from, Some(plan.spec.item)));
    assert_eq!(copies.destination, (plan.spec.to, Some(plan.spec.item)));
    assert!(copies.observed_at.ms > split.now.ms);
    let before = cycle.used();
    let mut reads = 0;
    let mut removals = 0;
    let continued = cycle.continue_after_copy(
        rig.key(),
        &blocks(),
        running,
        |spec| {
            reads += 1;
            assert_eq!(spec, plan.spec);
            Ok(RemovalCheck {
                copies,
                current: final_read(now, 3, Some(0)),
            })
        },
        |spec| {
            removals += 1;
            assert_eq!(spec, plan.spec);
            rig.tracked_send(Stage::Remove, now)
        },
    );
    assert_eq!(
        (after_split, continued, reads, removals),
        (Some(G::Active), Ok(A::Checking), 1, 1),
        "X21_CONTINUE"
    );
    assert_eq!(rig.removal_at, Some(now));
    assert_eq!(rig.counts(), [1, 1]);
    assert_eq!(cycle.goal_state(plan.body.task.goal_id), Some(G::Active));
    assert_eq!(cycle.reserved(), movement());
    assert_eq!(cycle.used().observations, before.observations + 6);
    let check = later(now, 1);
    reconcile(&mut cycle, &mut rig, Finding::Verified, A::Verified, check);
    assert_eq!(cycle.reserved(), Budget::default());
    assert_eq!(cycle.used().observations, before.observations + 9);
    assert_eq!(cycle.used().read_bytes, initial.read_bytes + ITEM.bytes);
    assert_eq!(cycle.used().write_bytes, initial.write_bytes + ITEM.bytes);
    assert_eq!(rig.counts(), [1, 1]);
    assert_eq!(cycle.used().evaluations, initial.evaluations);
    assert_eq!(cycle.used().tokens, initial.tokens);
    assert_eq!(rig.usage(), (movement(), Budget::default()));
    stop_resume_verified(&mut cycle, &mut rig, split.outcome.deadline);
}

// 동기 제거 반환과 검증이 끝난 뒤 같은 실행을 중지하고 재개한다.
fn stop_resume_verified(cycle: &mut Cycle, rig: &mut Rig, deadline: Instant) {
    let settled = move_view(rig);
    let usage = (cycle.used(), cycle.reserved(), cycle.observed_count());
    let guard = |cycle: &mut Cycle, rig: &mut Rig, epoch: Epoch, denied: Error| {
        assert_eq!(rig.start().unwrap_err(), denied);
        assert_eq!(rig.effect(Stage::Copy).unwrap_err(), denied);
        assert_eq!(rig.effect(Stage::Remove).unwrap_err(), denied);
        assert_eq!(rig.candidate(), Ok(Finding::Verified));
        assert_eq!(cycle.prepare(rig.plan.spec), Ok(A::Verified));
        assert_eq!(rig.control.epoch(), epoch);
        assert_eq!(move_view(rig), settled);
        assert_eq!(
            (cycle.used(), cycle.reserved(), cycle.observed_count()),
            usage
        );
    };
    let stopped = stop(rig);
    assert_eq!(rig.prepare(movement()), Err(Error::Stopped));
    guard(cycle, rig, stopped, Error::Stopped);
    explicit_resume(rig);
    let live = rig.control.epoch();
    rig.lookup(A::Verified);
    guard(cycle, rig, live, Error::Denied);
    // 60초에도 새 임대의 발급 번호가 달라 시각 검사 전에 거부된다.
    assert_eq!(deadline.ms, 60_000);
    rig.world.set_clock(Some(deadline));
    guard(cycle, rig, live, Error::Denied);
}

fn urgent_flow(cycle: &mut Cycle, decision: &k::Decision, urgent: Request, late: bool) -> [u64; 2] {
    let plan = proposed(cycle, decision, urgent);
    let before = cycle.used().evaluations;
    assert_eq!((urgent.now.boot_id, urgent.now.ms), (2, 50_000));
    assert_eq!(
        plan.spec.evaluation_id,
        decision.evaluation.unwrap().evaluation_id
    );
    assert_eq!(plan.spec.evaluation_id, urgent.evaluation_id);
    assert_eq!(plan.body.task.goal_id, decision.goal.id);
    assert_eq!(cycle.prepare(plan.spec), Ok(A::Prepared));
    let split = Request {
        priority: d::Priority::P1Urgent,
        ..remap(request(51), 2)
    };
    let now = later(urgent.now, 999);
    assert_eq!(later(now, 1), split.now);
    ordered_split(cycle.clone(), plan, now, split);
    let revoked = *decision.evidence.first().unwrap();
    blocked_urgent_copy(cycle.clone(), plan, now, revoked);
    // 기존 성공 대조는 51초에 제거가 먼저 반환되고 같은 시각에 신규 요청이 온다.
    let mut rig = Rig::ready(plan, now);
    let mut checks = 0;
    assert_eq!(
        cycle.recheck_and_start(
            rig.key(),
            &blocks(),
            running,
            || {
                checks += 1;
                Ok(final_read(now, 3, Some(0)))
            },
            |spec| {
                assert_eq!(spec, plan.spec);
                assert_eq!(rig.start(), Ok(A::Started));
                rig.tracked_send(Stage::Copy, now)?;
                rig.tracked_send(Stage::Remove, later(now, 1))
            }
        ),
        Ok(A::Checking)
    );
    assert_eq!(checks, 1);
    assert_eq!(rig.copy_at, Some(now));
    assert_eq!(rig.removal_at, Some(split.now));
    assert_eq!(rig.counts(), [1, 1]);
    assert_eq!(rig.candidate(), Ok(Finding::Verified));
    assert_eq!(cycle.reserved(), movement());
    split_at_cap(cycle, &mut rig, split);
    assert_eq!(cycle.goal_state(plan.body.task.goal_id), Some(G::Active));
    reconcile(
        cycle,
        &mut rig,
        Finding::Verified,
        A::Verified,
        later(split.now, 2),
    );
    assert_eq!(rig.usage(), (movement(), Budget::default()));
    assert_eq!(cycle.used().evaluations, before);
    assert_eq!(cycle.reserved(), Budget::default());
    assert_eq!(
        cycle.used().write_bytes,
        ITEM.bytes + if late { probe_cost().write_bytes } else { 0 }
    );
    stop_resume_verified(cycle, &mut rig, split.outcome.deadline);
    rig.counts()
}

// 별도 대조에서는 평가 근거를 차단해 부분 사본의 격리를 확인한다.
fn blocked_urgent_copy(mut cycle: Cycle, plan: Plan, start: Instant, revoked: ObservationKey) {
    let mut rig = start_urgent_copy(&mut cycle, plan, start);
    assert_eq!(cycle.goal_state(plan.body.task.goal_id), Some(G::Active));
    let now = later(start, 1);
    rig.world.set_clock(Some(now));
    let before = (cycle.used(), cycle.reserved(), cycle.observed_count());
    let broker = (rig.control.epoch(), move_view(&rig));
    let mut reads = 0;
    let mut removals = 0;
    let rejected = cycle.continue_after_copy(
        rig.key(),
        &blocked_head(revoked),
        running,
        |_| {
            reads += 1;
            Err(Error::Unavailable)
        },
        |_| {
            removals += 1;
            Err(Error::Unavailable)
        },
    );
    assert_eq!(rejected, Err(Error::Stale));
    assert_eq!((reads, removals), (0, 0));
    assert_eq!((rig.control.epoch(), move_view(&rig)), broker);
    assert_eq!(rig.counts(), [1, 0]);
    assert_eq!(
        (cycle.used(), cycle.reserved(), cycle.observed_count()),
        before
    );
    let check = later(now, 1);
    reconcile(&mut cycle, &mut rig, Finding::Partial, A::Review, check);
    assert_eq!(cycle.reserved(), movement());
    assert_eq!(
        cycle.used(),
        Budget {
            observations: before.0.observations + 3,
            ..before.0
        }
    );
    assert_eq!(rig.counts(), [1, 0]);
    assert_eq!(rig.usage(), (movement(), Budget::default()));
}

fn cap_case(emergency: u64, late: bool) -> Vec<u64> {
    let (mut cycle, mut reads) = restored_cap(emergency, late);
    let urgent = Request {
        priority: d::Priority::P1Urgent,
        ..remap(request(50), 2)
    };
    let before = (cycle.used(), cycle.reserved(), cycle.observed_count());
    let prior = reads.len();
    let mut keys = Vec::new();
    let result = cycle.evaluate(urgent, &blocks(), running, || {
        reads.push(urgent.evaluation_id);
        let samples = pair(urgent.now, 3);
        keys.extend(samples.each_ref().map(|sample| sample.delivery.body.key));
        Ok(samples)
    });
    if emergency == 0 {
        assert_eq!(result, Err(Error::Budget));
        assert_eq!(reads.len(), prior);
        assert!(keys.is_empty());
        assert_eq!(
            (cycle.used(), cycle.reserved(), cycle.observed_count()),
            before
        );
        let next = Request {
            priority: d::Priority::P1Urgent,
            ..remap(request(51), 2)
        };
        no_entry(&mut cycle, next, Error::Budget);
        assert_eq!(cycle.goal_state(101), None);
        assert_eq!(cycle.used().tokens, 0);
        assert_eq!(
            cycle.used().write_bytes,
            if late { probe_cost().write_bytes } else { 0 }
        );
        vec![
            reads.len() as u64,
            cycle.used().evaluations,
            cycle.used().tokens,
            cycle.used().write_bytes,
        ]
    } else {
        let decision = result.unwrap();
        assert_eq!(decision.goal.state, G::Active);
        assert_eq!(decision.bound, Some(urgent.outcome));
        assert_eq!(reads.len(), prior + 1);
        assert_eq!(keys.len(), 2);
        assert!(keys.iter().all(|key| decision.evidence.contains(key)));
        assert_eq!(cycle.used().evaluations, before.0.evaluations + 1);
        assert_eq!(cycle.used().observations, before.0.observations + 2);
        assert_eq!(cycle.reserved(), before.1);
        assert_eq!(cycle.observed_count(), before.2 + 2);
        let admitted = decision.evaluation.unwrap();
        assert_eq!(admitted.evaluation_id, 50);
        assert_eq!(admitted.purpose_id, urgent.outcome.purpose_id);
        assert_eq!(&reads[prior..], &[admitted.evaluation_id]);
        let [copies, removals] = urgent_flow(&mut cycle, &decision, urgent, late);
        assert_eq!(cycle.used().evaluations, reads.len() as u64);
        vec![
            reads.len() as u64,
            cycle.used().evaluations,
            cycle.used().tokens,
            copies,
            removals,
        ]
    }
}

fn pending_limit() -> Vec<u64> {
    let limit = Budget {
        observations: 10,
        time_ms: 10,
        cost_units: 10,
        ..total()
    };
    let mut cycle = Cycle::new(OUTCOME, limit, config(0));
    let first = evaluate(&mut cycle, request(40));
    let plan = plan(&first, first.goal.id);
    assert_eq!(cycle.prepare(plan.spec), Ok(A::Prepared));
    let cost = Budget {
        evaluations: 1,
        observations: 8,
        time_ms: 10,
        cost_units: 10,
        ..Budget::default()
    };
    let measured = Budget {
        evaluations: 1,
        observations: 4,
        time_ms: 6,
        cost_units: 6,
        ..Budget::default()
    };
    assert_eq!(
        cycle.discover(request(41), &blocks(), running, cost, |reserved| {
            ProbeUsage {
                discovered: None,
                measured,
                unknown: reserved.remaining(measured).unwrap(),
            }
        }),
        Ok(None)
    );
    let used = cycle.used();
    let pending = cycle.reserved();
    assert_eq!((used.observations, pending.observations), (6, 4));
    assert_eq!((used.cost_units, pending.cost_units), (6, 4));
    let mut calls = Vec::new();
    assert_eq!(
        model(&mut cycle, request(40), &mut calls),
        Err(Error::Budget)
    );
    let mut reads = 0;
    assert_eq!(
        cycle.recheck_and_start(
            plan.spec.key,
            &blocks(),
            running,
            || {
                reads += 1;
                Ok(final_read(at(42), 3, Some(0)))
            },
            |_| unreachable!()
        ),
        Err(Error::Budget)
    );
    assert_eq!(
        cycle.evaluate(request(43), &blocks(), running, || unreachable!()),
        Err(Error::Budget)
    );
    assert_eq!(cycle.goal_state(first.goal.id), Some(G::Held));
    assert_eq!((cycle.used(), cycle.reserved()), (used, pending));
    let remaining = limit.remaining(used.checked_add(pending).unwrap()).unwrap();
    let mut rig = Rig::new(plan, at(43), remaining, total());
    assert_eq!(
        rig.prepare(Budget {
            cost_units: 1,
            ..movement()
        }),
        Err(Error::Budget)
    );
    rig.control.stop().unwrap();
    assert_eq!(rig.prepare(movement()), Err(Error::Stopped));
    rig.untouched();
    vec![
        used.cost_units,
        pending.cost_units,
        calls.len() as u64,
        reads,
        rig.counts()[0],
    ]
}

fn retained_meter() -> Vec<u64> {
    let (_, decision) = active(40);
    let plan = plan(&decision, decision.goal.id);
    let amount = Budget {
        cost_units: 10,
        ..movement()
    };
    let mut rig = Rig::new(plan, at(41), amount, amount);
    assert_eq!(rig.prepare(amount), Ok(A::Prepared));
    assert_eq!(rig.start(), Ok(A::Started));
    let used = Budget {
        cost_units: 6,
        ..movement()
    };
    let unknown = Budget {
        cost_units: 4,
        ..Budget::default()
    };
    rig.world.set_meter(Meter::Partial { used, unknown });
    rig.tracked_send(Stage::Copy, at(42)).unwrap();
    let partial = move_view(&rig);
    let epoch = rig.control.epoch();
    assert_eq!(rig.effect(Stage::Remove), Err(Error::Unknown));
    assert_eq!(move_view(&rig), partial);
    rig.restore();
    assert_eq!(move_view(&rig), partial);
    assert_eq!(rig.control.epoch().control_seq, epoch.control_seq + 1);
    assert_eq!(rig.confirm(), Ok(A::Review));
    assert_eq!(rig.usage(), (used, unknown));
    let settled = move_view(&rig);
    rig.resume(1).unwrap();
    assert_eq!(rig.control.epoch().control_seq, epoch.control_seq + 2);
    assert_eq!(rig.control.epoch().stop_generation, epoch.stop_generation);
    assert_eq!(move_view(&rig), settled);
    let next = Body {
        item: SyntheticItem {
            target: Target {
                id: 41,
                ..ITEM.target
            },
            ..ITEM
        },
        ..plan.body
    };
    let grant = rig.control.grant(next).unwrap();
    let key = rig.key();
    let charge = Budget {
        cost_units: 1,
        ..Budget::default()
    };
    assert_eq!(
        rig.broker
            .prepare(&mut rig.control, key + 1, next, charge, Some(&grant)),
        Err(Error::Budget)
    );
    assert_eq!(rig.usage(), (used, unknown));
    let [copies, removals] = rig.counts();
    vec![
        rig.usage().0.cost_units,
        rig.usage().1.cost_units,
        copies,
        removals,
    ]
}

#[derive(Clone, Copy)]
enum Cut {
    Write,
    Tail,
    Reply,
}

fn checkpoint_step(rig: &mut Rig, sequence: u64) -> Result<(), Error> {
    assert_eq!(rig.prepare(movement())?, A::Prepared);
    assert_eq!(rig.start()?, A::Started);
    rig.send(Stage::Copy, at(43))?;
    rig.send(Stage::Remove, at(44))?;
    assert!(sequence >= 5);
    assert_eq!(rig.confirm()?, A::Verified);
    Ok(())
}

fn checkpoint_cut(cut: Cut, sequence: u64, calls: [u64; 2]) -> u64 {
    let (_, decision) = active(40);
    let mut rig = Rig::new(plan(&decision, decision.goal.id), at(41), total(), total());
    match cut {
        Cut::Write => rig.control.fail_record_at(sequence),
        Cut::Tail => rig.control.interrupt_checkpoint_at(sequence),
        Cut::Reply => rig.control.lose_checkpoint_response_at(sequence),
    }
    assert_eq!(checkpoint_step(&mut rig, sequence), Err(Error::Unavailable));
    assert_eq!(rig.sequence(), sequence - 1);
    assert_eq!(rig.counts(), calls);
    if !matches!(cut, Cut::Write) {
        assert_eq!(rig.effect(Stage::Copy), Err(Error::Unavailable));
        assert_eq!(rig.prepare(movement()), Err(Error::Unavailable));
    }
    rig.restore();
    let restored = rig.sequence();
    let wanted = match cut {
        Cut::Reply => sequence,
        _ => sequence - 1,
    };
    assert_eq!(restored, wanted);
    let states = [
        None,
        Some(A::Prepared),
        Some(A::Started),
        Some(A::Started),
        Some(A::Started),
        Some(A::Checking),
        Some(A::Verified),
    ];
    assert_eq!(rig.state(), states[restored as usize]);
    if restored == 0 {
        assert_eq!(rig.usage(), (Budget::default(), Budget::default()));
        assert_eq!(rig.confirm(), Err(Error::Denied));
    } else {
        let disposition = match (restored, calls) {
            (1, _) => A::Cancelled,
            (_, [0, 0]) => A::NotRun,
            (_, [1, 0]) => A::Review,
            (_, [1, 1]) => A::Verified,
            _ => unreachable!(),
        };
        if restored < 6 {
            assert_eq!(rig.usage().1, movement());
        }
        assert_eq!(rig.confirm(), Ok(disposition));
        assert_eq!(rig.usage().1, Budget::default());
        assert_eq!(rig.usage().0.write_bytes, calls[0] * ITEM.bytes);
    }
    assert_eq!(rig.counts(), calls);
    restored
}

fn checkpoints() -> Vec<u64> {
    let mut observed = Vec::new();
    for cut in [Cut::Write, Cut::Tail, Cut::Reply] {
        for (sequence, calls) in [
            (1, [0, 0]),
            (2, [0, 0]),
            (3, [1, 0]),
            (4, [1, 1]),
            (5, [1, 1]),
            (6, [1, 1]),
        ] {
            observed.push(checkpoint_cut(cut, sequence, calls));
        }
    }
    observed
}

fn stale_images() -> Vec<u64> {
    let mut observed = Vec::new();
    for variant in 0..4 {
        let (_, decision) = active(40);
        let plan = plan(&decision, decision.goal.id);
        let mut rig = Rig::ready(plan, at(41));
        let prior = rig.broker.snapshot();
        let image = match variant {
            0 => {
                assert_eq!(rig.start(), Ok(A::Started));
                prior
            }
            1 => Rig::ready(plan, at(41)).broker.snapshot(),
            2 => {
                rig.control.interrupt_checkpoint_at(2);
                assert_eq!(rig.start(), Err(Error::Unavailable));
                rig.control.invalidate().unwrap();
                rig.broker.snapshot()
            }
            _ => {
                rig.control.set_stored_control_version(Some(1));
                prior
            }
        };
        let before = (rig.sequence(), rig.usage());
        assert!(matches!(
            Broker::restore(image, &mut rig.control),
            Err(Error::Unavailable)
        ));
        assert_eq!(rig.confirm(), Err(Error::Unavailable));
        assert_eq!(rig.prepare(movement()), Err(Error::Unavailable));
        assert_eq!(rig.effect(Stage::Copy), Err(Error::Unavailable));
        assert_eq!(rig.candidate(), Ok(Finding::Unknown));
        assert_eq!((rig.sequence(), rig.usage()), before);
        rig.untouched();
        observed.push(rig.usage().1.write_bytes / GIB);
    }
    observed
}

fn cycle_images() -> Vec<u64> {
    let (mut cycle, _) = active(40);
    let prior = cycle.checkpoint();
    let _ = evaluate(&mut cycle, request(41));
    let witness = cycle.checkpoint();
    assert!(matches!(
        Cycle::restore_synthetic(prior, &witness, 2, &blocks(), C::Running),
        Err(Error::Unknown)
    ));
    let mut gap = blocks();
    gap.missing_seqs.insert(6);
    assert!(matches!(
        Cycle::restore_synthetic(cycle.checkpoint(), &witness, 2, &gap, C::Running),
        Err(Error::Unknown)
    ));
    let mut restored =
        Cycle::restore_synthetic(cycle.checkpoint(), &witness, 2, &blocks(), C::Stopped).unwrap();
    let r = remap(request(43), 2);
    assert_eq!(
        restored.evaluate(r, &blocks(), running, || unreachable!()),
        Err(Error::Stopped)
    );
    assert_eq!(restored.used(), cycle.used());
    vec![
        restored.used().evaluations,
        restored.used().observations,
        restored.reserved().evaluations,
    ]
}

#[test]
fn cap() {
    let slots: &[(Slot, &[u64])] = &[
        (("X20", "A"), &[2, 2, 2, 2, 8]),
        (("X20", "B"), &[0, 0, 1, 0, 0]),
        (("X20", "C"), &[4, 4, 12, 1, 2, 6]),
        (("X20", "C-reservation"), &[2, 2, 2, 2, 2, 2, 2, 2]),
        (("X20", "C-extra"), &[4, 0, 0]),
        (("X20", "D"), &[13, 13, 12, 48]),
        (("X21", "A"), &[12, 12, 0, 0]),
        (("X21", "A-exploration"), &[1, 2, 3]),
        (("X21", "A-late"), &[13, 13, 0, 2]),
        (("X21", "B"), &[12, 12, 4, 1, 1]),
        (("X21", "B-late"), &[13, 13, 4, 1, 1]),
        (("X21", "C"), &[6, 4, 0, 0, 0]),
        (("X21", "C-meter"), &[6, 4, 1, 0]),
        (
            ("X21", "checkpoint"),
            &[0, 1, 2, 3, 4, 5, 0, 1, 2, 3, 4, 5, 1, 2, 3, 4, 5, 6],
        ),
        (("X21", "stale-image"), &[2, 2, 2, 2]),
        (("X21", "cycle-image"), &[2, 4, 0]),
    ];
    let result = verify_plan("goals::cap", slots, |group| {
        group.run(("X20", "A"), queue);
        group.run(("X20", "B"), denied_candidate);
        group.run(("X20", "C"), discovery);
        group.run(("X20", "C-reservation"), reservation_axes);
        group.run(("X20", "C-extra"), additional_budget);
        group.run(("X20", "D"), late_binding);
        group.run(("X21", "A"), || cap_case(0, false));
        // 단독 탐색 상한과 복원 후 우선순위 대조를 분리한다.
        group.run(("X21", "A-exploration"), exploration);
        group.run(("X21", "A-late"), || cap_case(0, true));
        // 두 긴급 변형의 완료 수치는 제거 선행 대조에서만 가져온다.
        group.run(("X21", "B"), || cap_case(1, false));
        group.run(("X21", "B-late"), || cap_case(1, true));
        group.run(("X21", "C"), pending_limit);
        group.run(("X21", "C-meter"), retained_meter);
        // 중지 시험과 공유하는 복원 대조로, 별도 종단 실행으로 세지 않는다.
        group.run(("X21", "checkpoint"), checkpoints);
        group.run(("X21", "stale-image"), stale_images);
        group.run(("X21", "cycle-image"), cycle_images);
    });
    assert_eq!(result, Ok(()));
}

fn stop(rig: &mut Rig) -> Epoch {
    let before = rig.control.epoch();
    let entry = move_view(rig);
    rig.control.stop().unwrap();
    let after = rig.control.epoch();
    assert_eq!(move_view(rig), entry);
    assert_eq!(after.control_seq, before.control_seq + 1);
    assert_eq!(after.stop_generation, before.stop_generation + 1);
    assert!(matches!(
        rig.control.grant(rig.plan.body),
        Err(Error::Stopped)
    ));
    after
}

fn explicit_resume(rig: &mut Rig) {
    let epoch = rig.control.epoch();
    let settled = move_view(rig);
    let confirmation = rig.control.confirm_resume().unwrap();
    let request = ResumeRequest {
        id: 10,
        version: Some(1),
        expected: epoch,
        confirmation: Some(&confirmation),
    };
    assert_eq!(
        rig.control.resume(&rig.broker, false, request),
        Err(Error::Denied)
    );
    assert_eq!(rig.control.epoch(), epoch);
    rig.control.fail_next_resume_audit();
    assert_eq!(
        rig.control.resume(&rig.broker, true, request),
        Err(Error::Unavailable)
    );
    assert_eq!(rig.prepare(movement()), Err(Error::Stopped));
    assert_eq!(rig.control.epoch(), epoch);
    assert_eq!(move_view(rig), settled);
    assert_eq!(rig.control.resume(&rig.broker, true, request), Ok(()));
    assert_eq!(move_view(rig), settled);
    let live = rig.control.epoch();
    assert_eq!(live.stop_generation, epoch.stop_generation);
    assert_eq!(live.control_seq, epoch.control_seq + 1);
    assert_eq!(rig.control.resume(&rig.broker, true, request), Ok(()));
    assert_eq!(rig.control.epoch(), live);
    assert_eq!(rig.prepare(movement()), Err(Error::Stale));
    assert_eq!(rig.effect(Stage::Copy), Err(Error::Stale));
    rig.lease = rig.control.grant(rig.plan.body).unwrap();
    assert_eq!(rig.control.epoch(), live);
    assert_eq!(move_view(rig), settled);
}

const BEFORE_START: u64 = 0;
const START_CONFIRMED_BEFORE_COPY: u64 = 1;
const COPY_RETURNED_BEFORE_REMOVAL: u64 = 2;
const REMOVAL_RETURNED: u64 = 3;

// 동기 호출의 반환 경계만 관측한다. 호출 도중 중단이나 응답 지연은 재현하지 않는다.
fn stop_at_boundary(rig: &mut Rig, position: u64) -> Epoch {
    let (state, calls, source, destination) = match position {
        BEFORE_START => (A::Prepared, [0, 0], Some(ITEM), None),
        START_CONFIRMED_BEFORE_COPY => (A::Started, [0, 0], Some(ITEM), None),
        COPY_RETURNED_BEFORE_REMOVAL => (A::Started, [1, 0], Some(ITEM), Some(ITEM)),
        REMOVAL_RETURNED => (A::Started, [1, 1], None, Some(ITEM)),
        _ => unreachable!(),
    };
    let inspect = |rig: &Rig| {
        let physical = rig.world.observe();
        assert!(physical.protected_unchanged);
        assert_eq!([physical.copy_calls, physical.remove_calls], calls);
        assert_eq!(
            (physical.source, physical.destination),
            (source, destination)
        );
        assert_eq!(rig.state(), Some(state));
        assert_eq!(rig.sequence(), position + 1);
        assert_eq!(rig.broker.finding(rig.key()), None);
        assert_eq!(rig.usage(), (Budget::default(), movement()));
    };
    inspect(rig);
    let epoch = stop(rig);
    inspect(rig);
    epoch
}

// 네 중지 순서만 구분한다. 공통 체크포인트·옛 이미지 재실행은 별도 순서가 아니다.
fn stop_order(position: u64) -> Vec<u64> {
    let (_, decision) = active(40);
    let mut rig = Rig::ready(plan(&decision, decision.goal.id), at(41));
    let entry = (rig.control.epoch(), move_view(&rig));
    let proposal = rig
        .broker
        .propose_start(&rig.control, rig.key(), &rig.lease)
        .unwrap();
    assert_eq!((rig.control.epoch(), move_view(&rig)), entry);
    rig.untouched();
    assert_eq!(rig.state(), Some(A::Prepared));
    let epoch = if position == BEFORE_START {
        let epoch = stop_at_boundary(&mut rig, position);
        assert_eq!(
            rig.broker
                .confirm_start(&mut rig.control, &rig.world, proposal),
            Err(Error::Stopped)
        );
        assert_eq!(rig.state(), Some(A::Prepared));
        assert_eq!(move_view(&rig), entry.1);
        assert_eq!(rig.control.epoch(), epoch);
        epoch
    } else {
        assert_eq!(
            rig.broker
                .confirm_start(&mut rig.control, &rig.world, proposal),
            Ok(A::Started)
        );
        assert_eq!(rig.control.epoch(), entry.0);
        assert_eq!(rig.sequence(), entry.1.4 + 1);
        assert_eq!(rig.broker.state(entry.1.0.key), Some(A::Started));
        rig.untouched();
        if position >= COPY_RETURNED_BEFORE_REMOVAL {
            rig.tracked_send(Stage::Copy, at(42)).unwrap();
            assert_eq!(rig.counts(), [1, 0]);
            assert_eq!(rig.copy_at, Some(at(42)));
        }
        if position == REMOVAL_RETURNED {
            assert_eq!(rig.candidate(), Ok(Finding::Partial));
            rig.tracked_send(Stage::Remove, at(43)).unwrap();
            assert_eq!(rig.removal_at, Some(at(43)));
        }
        stop_at_boundary(&mut rig, position)
    };
    let before = rig.counts();
    let stopped = move_view(&rig);
    assert_eq!(epoch.control_seq, entry.0.control_seq + 1);
    assert_eq!(epoch.stop_generation, entry.0.stop_generation + 1);
    assert_eq!(rig.effect(Stage::Copy), Err(Error::Stopped));
    assert_eq!(rig.effect(Stage::Remove), Err(Error::Stopped));
    assert_eq!(rig.counts(), before);
    rig.world.set_clock(Some(at(55)));
    let confirmation = rig.control.confirm_resume().unwrap();
    assert_eq!(rig.prepare(movement()), Err(Error::Stopped));
    assert_eq!(rig.control.epoch(), epoch);
    assert_eq!(rig.resume(1), Err(Error::Denied));
    assert_eq!((rig.control.epoch(), move_view(&rig)), (epoch, stopped));
    rig.restore();
    let recovered = rig.control.epoch();
    assert_eq!(recovered.stop_generation, epoch.stop_generation);
    assert_eq!(recovered.control_seq, epoch.control_seq + 1);
    assert_eq!(move_view(&rig), stopped);
    assert_eq!(rig.prepare(movement()), Err(Error::Stopped));
    assert_eq!(rig.resume(2), Err(Error::Denied));
    assert_eq!((rig.control.epoch(), move_view(&rig)), (recovered, stopped));
    assert_eq!(rig.counts(), before);
    assert_eq!(rig.usage(), (Budget::default(), movement()));
    let (finding, state) = match position {
        BEFORE_START => (Finding::Cancelled, A::Cancelled),
        START_CONFIRMED_BEFORE_COPY => (Finding::NotRun, A::NotRun),
        COPY_RETURNED_BEFORE_REMOVAL => (Finding::Partial, A::Review),
        REMOVAL_RETURNED => (Finding::Verified, A::Verified),
        _ => unreachable!(),
    };
    assert_eq!(rig.candidate(), Ok(finding));
    assert_eq!(rig.confirm(), Ok(state));
    assert_eq!(rig.broker.finding(rig.key()), Some(finding));
    assert_eq!(rig.counts(), before);
    assert_eq!(rig.usage().1, Budget::default());
    assert_eq!(rig.usage().0.write_bytes, before[0] * ITEM.bytes);
    // 복원 전 알림은 대조 뒤에도 무효다. 재개와 새 권한 발급의 순서만 확인한다.
    let stale = ResumeRequest {
        id: 3,
        version: Some(1),
        expected: recovered,
        confirmation: Some(&confirmation),
    };
    assert_eq!(
        rig.control.resume(&rig.broker, true, stale),
        Err(Error::Stale)
    );
    assert_eq!(rig.control.epoch(), recovered);
    assert!(matches!(
        rig.control.grant(rig.plan.body),
        Err(Error::Stopped)
    ));
    let settled = (rig.sequence(), rig.usage());
    explicit_resume(&mut rig);
    assert_eq!(rig.control.epoch().control_seq, recovered.control_seq + 1);
    rig.lookup(state);
    assert_eq!(rig.start(), Err(Error::Denied));
    assert_eq!(rig.effect(Stage::Copy), Err(Error::Denied));
    assert_eq!(rig.effect(Stage::Remove), Err(Error::Denied));
    assert_eq!((rig.sequence(), rig.usage()), settled);
    assert_eq!(rig.counts(), before);
    let physical = rig.world.observe();
    if position < COPY_RETURNED_BEFORE_REMOVAL {
        rig.untouched();
    } else {
        assert_eq!(physical.destination, Some(ITEM));
        assert_eq!(
            physical.source.is_some(),
            position == COPY_RETURNED_BEFORE_REMOVAL
        );
    }
    vec![
        epoch.stop_generation,
        physical.copy_calls,
        physical.remove_calls,
        rig.usage().1.write_bytes,
    ]
}

fn control_faults() -> Vec<u64> {
    let mut observed = Vec::new();
    for version in [None, Some(1), Some(3)] {
        let (_, decision) = active(40);
        let mut rig = Rig::ready(plan(&decision, decision.goal.id), at(41));
        assert_eq!(rig.start(), Ok(A::Started));
        rig.tracked_send(Stage::Copy, at(42)).unwrap();
        let epoch = stop(&mut rig);
        let stopped = move_view(&rig);
        let image = rig.broker.snapshot();
        rig.control.set_stored_control_version(version);
        assert_eq!(rig.candidate(), Ok(Finding::Partial));
        assert_eq!(rig.confirm(), Err(Error::Unavailable));
        assert!(matches!(
            Broker::restore(image.clone(), &mut rig.control),
            Err(Error::Unavailable)
        ));
        assert_eq!(rig.effect(Stage::Remove), Err(Error::Unavailable));
        assert!(matches!(
            rig.control.confirm_resume(),
            Err(Error::Unavailable)
        ));
        assert_eq!(move_view(&rig), stopped);
        assert_eq!(rig.control.epoch().control_seq, epoch.control_seq + 1);
        rig.control.set_stored_control_version(Some(2));
        assert_eq!(rig.prepare(movement()), Err(Error::Unavailable));
        rig.broker = Broker::restore(image, &mut rig.control).unwrap();
        assert_eq!(move_view(&rig), stopped);
        assert_eq!(rig.control.epoch().control_seq, epoch.control_seq + 2);
        assert_eq!(rig.control.epoch().stop_generation, epoch.stop_generation);
        assert_eq!(rig.prepare(movement()), Err(Error::Stopped));
        assert_eq!(rig.confirm(), Ok(A::Review));
        explicit_resume(&mut rig);
        rig.lookup(A::Review);
        observed.extend(rig.counts());
    }
    observed
}

fn migration() -> Vec<u64> {
    let (_, decision) = active(40);
    let mut rig = Rig::ready(plan(&decision, decision.goal.id), at(41));
    let before = rig.usage();
    rig.control.set_migration_marker(true).unwrap();
    assert_eq!(rig.start(), Err(Error::Unavailable));
    assert_eq!(rig.confirm(), Err(Error::Unavailable));
    assert_eq!(rig.resume(1), Err(Error::Unavailable));
    rig.restore();
    assert_eq!(rig.confirm(), Err(Error::Unavailable));
    assert_eq!(rig.usage(), before);
    rig.control.set_migration_marker(false).unwrap();
    assert_eq!(rig.prepare(movement()), Err(Error::Stopped));
    assert_eq!(rig.resume(2), Err(Error::Denied));
    assert_eq!(rig.confirm(), Ok(A::Cancelled));
    explicit_resume(&mut rig);
    rig.lookup(A::Cancelled);
    rig.untouched();
    vec![rig.sequence(), rig.usage().1.write_bytes, rig.counts()[0]]
}

// 모델 경계의 제어 재판독 대조이며 실행 중 강제 중단의 증거는 아니다.
fn model_stop() -> Vec<u64> {
    let (mut cycle, decision) = active(50);
    let rig = Rig::ready(plan(&decision, decision.goal.id), at(50));
    let epoch = rig.control.epoch();
    let ready = move_view(&rig);
    let shared = std::cell::RefCell::new(rig);
    let mut checks = Vec::new();
    let calls = std::cell::Cell::new(0_u64);
    let result = cycle.ask_model(
        model_check(request(50)),
        &blocks(),
        || {
            let mut rig = shared.borrow_mut();
            assert_eq!(move_view(&rig), ready);
            checks.push((rig.control.epoch(), rig.key(), calls.get()));
            if checks.len() == 1 {
                C::Running
            } else {
                stop(&mut rig);
                C::Stopped
            }
        },
        |input| {
            let rig = shared.borrow();
            calls.set(calls.get() + 1);
            assert_eq!((rig.control.epoch(), move_view(&rig)), (epoch, ready));
            assert_eq!(input.candidate_id, decision.goal.id);
            assert_eq!(input.scope.evaluation_id, rig.plan.spec.evaluation_id);
            assert_eq!(input.scope.purpose_id, rig.plan.body.task.purpose_id);
            assert_eq!(input.scope.target, rig.plan.body.source);
            assert_eq!(input.scope.lineage, decision.evidence);
            Err(Error::ModelUnavailable)
        },
    );
    let mut rig = shared.into_inner();
    assert_eq!(checks, [(epoch, rig.key(), 0), (epoch, rig.key(), 1)]);
    assert_eq!(result, Err(Error::Stopped));
    assert_eq!(rig.control.epoch().control_seq, epoch.control_seq + 1);
    assert_eq!(move_view(&rig), ready);
    assert_eq!(rig.start(), Err(Error::Stopped));
    no_entry(&mut cycle, request(51), Error::Stopped);
    let wake = cycle.tick(
        request(51),
        &blocks(),
        k::Wake::Approval,
        None,
        running,
        || unreachable!(),
    );
    assert_eq!(wake, Some(Err(Error::Stopped)));
    assert_eq!(cycle.prepare(rig.plan.spec), Err(Error::Stopped));
    assert_eq!(rig.confirm(), Ok(A::Cancelled));
    explicit_resume(&mut rig);
    assert_eq!(cycle.recover_control(C::Running, &blocks()), Ok(()));
    assert_eq!(cycle.prepare(rig.plan.spec), Err(Error::Denied));
    let mut retries = Vec::new();
    assert_eq!(
        model(&mut cycle, request(50), &mut retries),
        Err(Error::Denied)
    );
    assert!(retries.is_empty());
    rig.untouched();
    vec![
        checks.len() as u64,
        calls.get(),
        cycle.reserved().tokens,
        cycle.reserved().time_ms,
        rig.counts()[0],
    ]
}

fn mismatch() -> Vec<u64> {
    let (mut cycle, mut rig) = begin(true);
    remove(&mut cycle, &mut rig);
    let key = rig.key();
    assert_eq!(
        cycle.assess_benefit(key, at(60), &blocks(), running, || unreachable!()),
        Err(Error::Denied)
    );
    let different = SyntheticItem {
        content_id: 901,
        ..ITEM
    };
    rig.world.replace_destination_item(Some(different));
    reconcile(&mut cycle, &mut rig, Finding::Unknown, A::Review, at(53));
    let observed = rig.proof(at(53), true);
    assert_eq!(observed.destination, (DEST.id, Some(different)));
    assert_eq!(observed.copy_committed_at, Some(at(51)));
    assert_eq!(observed.removal_committed_at, Some(at(52)));
    assert_eq!(observed.measured_usage, Some(movement()));
    assert_eq!(observed.measured_usage, Some(rig.usage().0));
    assert!(!observed.non_execution_proven);
    no_resend(&mut cycle, &mut rig);
    assert_eq!(rig.world.observe().destination, Some(different));
    assert_eq!(rig.world.observe().source, None);
    assert_eq!(
        cycle.assess_benefit(key, at(60), &blocks(), running, || unreachable!()),
        Err(Error::Denied)
    );
    let [copies, removals] = rig.counts();
    vec![
        copies,
        removals,
        cycle.reserved().write_bytes / GIB,
        rig.usage().0.write_bytes / GIB,
    ]
}

fn verified() -> (Cycle, Rig) {
    let (mut cycle, mut rig) = begin(true);
    remove(&mut cycle, &mut rig);
    reconcile(&mut cycle, &mut rig, Finding::Verified, A::Verified, at(53));
    assert_eq!(
        cycle.goal_state(rig.plan.body.task.goal_id),
        Some(G::Active)
    );
    assert_eq!(rig.usage(), (movement(), Budget::default()));
    assert_eq!(cycle.reserved(), Budget::default());
    rig.lookup(A::Verified);
    (cycle, rig)
}

// 새 세대 크기는 별도 대역에서 읽고 작업 개시 순서는 합성 일지로 대조한다.
fn deadline_samples(rig: &Rig, deadline: Instant, regrow: bool) -> [m::ObservationInput; 2] {
    let physical = rig.world.observe();
    let moved = physical.destination.unwrap();
    assert_eq!(moved, rig.plan.spec.item);
    assert_eq!(physical.source, None);
    assert!(physical.protected_unchanged);
    let mut available = 3 * GIB + moved.bytes;
    if regrow {
        let mut next = rig.plan.body;
        next.item = moved;
        next.item.target.generation += 1;
        let generated = World::new(
            next,
            Instant {
                ms: deadline.ms.checked_sub(1_000).unwrap(),
                ..deadline
            },
        );
        let cache = generated.observe().source.unwrap();
        assert_eq!(cache.target.id, moved.target.id);
        assert_eq!(cache.target.generation, moved.target.generation + 1);
        assert_eq!(cache.bytes, 2 * GIB);
        available -= cache.bytes;
    }
    [
        sample(deadline, 1, Fact::FreeBytes(available)),
        sample(
            deadline,
            3,
            Fact::ProtectedOriginalIntact(physical.protected_unchanged),
        ),
    ]
}

// 첫 부팅 시계에서 기한 실측과 가설 반박을 대조한다.
fn benefit(free: u64, wanted: G) -> Vec<u64> {
    let (mut cycle, mut rig) = verified();
    let key = rig.key();
    let goal = rig.plan.body.task.goal_id;
    let reference = cycle
        .record_experience(key, at(54), &blocks(), running, || Ok(pair(at(54), 5)))
        .unwrap();
    assert_eq!(reference.revision, m::Revision(2));
    assert_eq!(
        cycle.experience_status(key),
        Some(m::MemoryStatus::Hypothesis)
    );
    assert_eq!(cycle.goal_state(goal), Some(G::Active));
    // 중개 원장만 재기동하는 별도 대조다. 목표 주기는 그대로 둔다.
    if free == 3 {
        rig.restore();
        assert_eq!(rig.candidate(), Ok(Finding::Verified));
        assert_eq!(rig.confirm(), Ok(A::Verified));
        explicit_resume(&mut rig);
        rig.lookup(A::Verified);
    }
    let mut reads = Vec::new();
    let used = cycle.used();
    let observed = cycle.observed_count();
    let effect = (rig.control.epoch(), move_view(&rig));
    let mut rejected = 0;
    let mut unexpected = || {
        rejected += 1;
        Err(Error::Unavailable)
    };
    assert_eq!(
        cycle.assess_benefit(key, at(59), &blocks(), running, &mut unexpected),
        Err(Error::Stale)
    );
    let samples = deadline_samples(&rig, at(60), free == 3);
    rig.world.set_clock(Some(at(60)));
    let actual = cycle.assess_benefit(key, at(60), &blocks(), running, || {
        let space = samples[0].delivery.body;
        assert_eq!(space.target, rig.plan.body.source);
        assert_eq!(space.fact, Fact::FreeBytes(free * GIB));
        assert_eq!(
            samples[1].delivery.body.fact,
            Fact::ProtectedOriginalIntact(true)
        );
        reads.push(space.observed_at.ms);
        Ok(samples)
    });
    assert_eq!(actual, Ok(wanted));
    assert_eq!(cycle.goal_state(goal), Some(wanted));
    assert_eq!(
        cycle.assess_benefit(key, at(60), &blocks(), running, &mut unexpected),
        actual
    );
    assert_eq!(
        cycle.assess_benefit(key, at(61), &blocks(), running, unexpected),
        Err(Error::Stale)
    );
    assert_eq!(rejected, 0);
    assert_eq!(cycle.observed_count(), observed + 2);
    assert_eq!(
        cycle.used(),
        Budget {
            observations: used.observations + 2,
            ..used
        }
    );
    assert_eq!(cycle.prepare(rig.plan.spec), Ok(A::Verified));
    assert_eq!(rig.broker.finding(key), Some(Finding::Verified));
    if free == 3 {
        assert_eq!(cycle.experience_status(key), Some(m::MemoryStatus::Refuted));
    } else {
        assert_eq!(
            cycle.experience_status(key),
            Some(m::MemoryStatus::Hypothesis)
        );
    }
    no_entry(&mut cycle, request(60), Error::Invalid);
    assert_eq!(cycle.reserved(), Budget::default());
    let blocked = if free == 3 {
        Error::Denied
    } else {
        Error::Stale
    };
    assert_eq!(rig.effect(Stage::Copy), Err(blocked));
    assert_eq!(rig.effect(Stage::Remove), Err(blocked));
    assert_eq!((rig.control.epoch(), move_view(&rig)), effect);
    assert_eq!(reads, [60_000]);
    let [copies, removals] = rig.counts();
    vec![
        copies,
        removals,
        reads[0],
        u64::from(actual == Ok(G::Satisfied)),
        cycle.used().evaluations,
    ]
}

// 여기서는 경험 표본 읽기만 실패한다. 저장 실패는 별도 합성 저장 호출에서 확인한다.
fn restart_input(fail_read: bool) -> (Cycle, Rig, u64) {
    let (mut cycle, rig) = verified();
    let key = rig.key();
    let before = move_view(&rig);
    let usage = (cycle.used(), cycle.observed_count());
    let mut reads = 0;
    if fail_read {
        let failed = cycle.record_experience(key, at(54), &blocks(), running, || {
            reads += 1;
            Err(Error::Unavailable)
        });
        assert_eq!(failed, Err(Error::Unavailable));
        assert_eq!(cycle.reserved().observations, 2);
    }
    assert_eq!(reads, u64::from(fail_read));
    assert_eq!(cycle.experience_status(key), None);
    assert_eq!((cycle.used(), cycle.observed_count()), usage);
    assert_eq!(
        cycle.reserved(),
        Budget {
            observations: 2 * reads,
            ..Budget::default()
        }
    );
    assert_eq!(move_view(&rig), before);
    (cycle, rig, reads)
}

fn restore_verified_move(
    cycle: &Cycle,
    rig: &mut Rig,
    witness: &hormia_os::cycle::CycleCheckpoint,
) -> Cycle {
    let key = rig.key();
    let goal = rig.plan.body.task.goal_id;
    let before = rig.sequence();
    let reserved = cycle.reserved();
    let used = cycle.used();
    let checkpoint = cycle.checkpoint();
    let boot = remap(request(55), 2);
    rig.restore();
    rig.world.set_clock(Some(boot.now));
    rig.control
        .set_execution_window(Instant { ms: 0, ..boot.now }, boot.outcome.deadline)
        .unwrap();
    assert_eq!(rig.confirm(), Ok(A::Verified));
    assert_eq!(rig.sequence(), before);
    explicit_resume(rig);
    rig.lookup(A::Verified);
    let mut rebooted =
        Cycle::restore_synthetic(checkpoint, witness, 2, &blocks(), C::Running).unwrap();
    assert_eq!(rebooted.goal_state(goal), Some(G::Held));
    assert_eq!(
        rebooted.reconcile_after_reboot(key, boot.now, &blocks(), true, |_| unreachable!()),
        Ok(A::Verified)
    );
    assert_eq!(rebooted.goal_state(goal), Some(G::Held));
    assert_eq!(rebooted.prepare(rig.plan.spec), Ok(A::Verified));
    assert_eq!(rebooted.reserved(), reserved);
    assert_eq!(rebooted.used(), used);
    assert_eq!(rebooted.experience_status(key), None);
    assert_eq!(rig.broker.state(key), Some(A::Verified));
    assert_eq!(rig.counts(), [1, 1]);
    assert_eq!(rebooted.observed_count(), cycle.observed_count());
    rebooted
}

fn probe_restored_benefit(
    source: &Cycle,
    rig: &Rig,
    original: Instant,
    boundary: Request,
    samples: &[m::ObservationInput; 2],
    wanted: G,
) {
    let key = rig.key();
    let goal = rig.plan.body.task.goal_id;
    let state = if original.boot_id == boundary.now.boot_id {
        G::Active
    } else {
        G::Held
    };
    assert_eq!(source.goal_state(goal), Some(state));
    assert_eq!(rig.copy_at.unwrap().boot_id, original.boot_id);
    assert_eq!(rig.removal_at.unwrap().boot_id, original.boot_id);
    let used = source.used();
    let reserved = source.reserved();
    let observed = source.observed_count();
    let deadline = boundary.outcome.deadline;
    assert_eq!(boundary.now, deadline);
    assert_eq!(boundary.outcome.target, rig.plan.body.source);
    assert_eq!(boundary.outcome.purpose_id, rig.plan.body.task.purpose_id);
    let effect = (rig.control.epoch(), move_view(rig));
    let early = Instant {
        ms: at(59).ms,
        ..deadline
    };
    // 시각 대응이 없으면 이전 부팅의 기한도 읽기 전에 거부한다.
    for now in [early, deadline, later(deadline, 1000)]
        .into_iter()
        .chain((original.boot_id != deadline.boot_id).then_some(original))
    {
        let mut probe = source.clone();
        let (expected, calls, state): (Result<G, Error>, usize, G) =
            if now == original && now == deadline {
                (Ok(wanted), 1, wanted)
            } else {
                (Err(Error::Stale), 0, state)
            };
        let mut reads = 0;
        let actual = probe.assess_benefit(key, now, &blocks(), running, || {
            reads += 1;
            for input in samples {
                assert_eq!(input.delivery.body.target, rig.plan.body.source);
                assert_eq!(input.delivery.body.observed_at, now);
                assert_eq!(input.delivery.receipt.received_at, now);
                assert_eq!(input.provenance.clock_id, now.boot_id);
            }
            assert_eq!(
                samples[1].delivery.body.fact,
                Fact::ProtectedOriginalIntact(true)
            );
            Ok((*samples).clone())
        });
        assert_eq!(actual, expected);
        assert_eq!(reads, calls);
        assert_eq!(probe.goal_state(goal), Some(state));
        assert_eq!(probe.observed_count(), observed + 2 * calls);
        assert_eq!(
            probe.used(),
            Budget {
                observations: used.observations + 2 * calls as u64,
                ..used
            }
        );
        assert_eq!(probe.reserved(), reserved);
        assert_eq!(probe.prepare(rig.plan.spec), Ok(A::Verified));
        assert_eq!(probe.experience_status(key), None);
        if now == deadline {
            no_entry(&mut probe, boundary, Error::Invalid);
        }
        assert_eq!((rig.control.epoch(), move_view(rig)), effect);
    }
    assert_eq!(rig.broker.state(key), Some(A::Verified));
    assert_eq!(rig.broker.finding(key), Some(Finding::Verified));
    assert_eq!(rig.usage(), (movement(), Budget::default()));
    assert_eq!(rig.counts(), [1, 1]);
}

// 이전 목표의 기한을 바꾸지 않고 두 번째 부팅에서 새 목표와 이동을 만든다.
fn verified_on_second_boot() -> (Cycle, Rig, Instant) {
    let mut cycle = Cycle::new(OUTCOME, total(), config(0));
    let r = remap(request(50), 2);
    assert_eq!(cycle.goal_state(r.proposed_goal), None);
    let decision = evaluate(&mut cycle, r);
    assert_eq!(decision.event, Some(GoalEvent::NeedConfirmed));
    assert_eq!(decision.bound, Some(r.outcome));
    let deadline = decision.bound.unwrap().deadline;
    let plan = proposed(&mut cycle, &decision, r);
    assert_eq!(cycle.prepare(plan.spec), Ok(A::Prepared));
    let mut rig = start_urgent_copy(&mut cycle, plan, remap(request(51), 2).now);
    let now = remap(request(52), 2).now;
    rig.world.set_clock(Some(now));
    let copies = rig.proof(now, true);
    let result = cycle.continue_after_copy(
        rig.key(),
        &blocks(),
        running,
        |spec| {
            assert_eq!(spec, plan.spec);
            Ok(RemovalCheck {
                copies,
                current: final_read(now, 3, Some(0)),
            })
        },
        |spec| {
            assert_eq!(spec, plan.spec);
            rig.tracked_send(Stage::Remove, now)
        },
    );
    assert_eq!(result, Ok(A::Checking));
    reconcile(
        &mut cycle,
        &mut rig,
        Finding::Verified,
        A::Verified,
        later(now, 1000),
    );
    assert_eq!(cycle.reserved(), Budget::default());
    (cycle, rig, deadline)
}

fn restart_benefits(fail_read: bool) -> Vec<u64> {
    let (mut source, mut rig, reads) = restart_input(fail_read);
    let original = replay(&mut source, request(50)).bound.unwrap().deadline;
    let witness = restart_input(fail_read).0.checkpoint();
    let cases = [(true, 3, G::Held), (false, 5, G::Satisfied)];
    // 같은 원본에서 판정만 분기한다. 증인은 별도 실행에서 얻는다.
    for (regrow, free, wanted) in cases {
        let samples = deadline_samples(&rig, original, regrow);
        assert_eq!(samples[0].delivery.body.fact, Fact::FreeBytes(free * GIB));
        probe_restored_benefit(&source, &rig, original, request(60), &samples, wanted);
    }
    let mut rebooted = restore_verified_move(&source, &mut rig, &witness);
    let index = rebooted
        .rebuild_synthetic_index(
            &blocks(),
            &scope(),
            Instant {
                boot_id: 2,
                ms: 55_000,
            },
            C::Running,
        )
        .unwrap();
    assert!(index.retained.is_empty());
    let (local, mut fresh, local_deadline) = verified_on_second_boot();
    let boundary = remap(request(60), 2);
    assert_eq!(local_deadline, boundary.now);
    assert_ne!(original.boot_id, local_deadline.boot_id);
    assert_eq!(original.ms, local_deadline.ms);
    assert_eq!(fresh.plan.spec, rig.plan.spec);
    assert_eq!(fresh.plan.body, rig.plan.body);
    rig.world.set_clock(Some(boundary.now));
    fresh.world.set_clock(Some(boundary.now));
    // 시각 대응이 없는 이전 목표는 이동 검증과 별개로 보류한다.
    // 같은 표본이라도 새 부팅에서 만든 목표만 이 기한에 판정한다.
    for (regrow, free, wanted) in cases {
        let samples = deadline_samples(&rig, boundary.now, regrow);
        let current = deadline_samples(&fresh, boundary.now, regrow);
        assert!(samples == current);
        assert_eq!(samples[0].delivery.body.fact, Fact::FreeBytes(free * GIB));
        probe_restored_benefit(&rebooted, &rig, original, boundary, &samples, wanted);
        probe_restored_benefit(&local, &fresh, local_deadline, boundary, &current, wanted);
    }
    let [copies, removals] = rig.counts();
    vec![
        reads,
        rebooted.reserved().observations,
        copies,
        removals,
        index.retained.len() as u64,
    ]
}

fn quota_store(
    limit: usize,
    writes: &mut usize,
    published: &mut Vec<m::MemoryRecord>,
) -> impl FnOnce(&m::MemoryRecord, &m::MemoryRecord) -> Result<(), Error> {
    move |observed, hypothesis| {
        *writes += 1;
        // 두 레코드를 함께 수용할 때만 공개한다.
        let batch = [observed.clone(), hypothesis.clone()];
        if published.len() + batch.len() > limit {
            return Err(Error::Unavailable);
        }
        published.extend(batch);
        Ok(())
    }
}

fn experience_totals(cycle: &Cycle) -> (Budget, Budget, usize) {
    (cycle.used(), cycle.reserved(), cycle.observed_count())
}

fn failed_store() -> (Cycle, Rig) {
    let (mut cycle, mut rig) = verified();
    let key = rig.key();
    let (used, reserved, count) = experience_totals(&cycle);
    let (mut reads, mut writes, mut published) = (0, 0, Vec::new());
    let result = Cycle::record_experience_with_store(
        &mut cycle,
        key,
        at(54),
        &blocks(),
        running,
        || {
            reads += 1;
            Ok(pair(at(54), 5))
        },
        quota_store(1, &mut writes, &mut published),
    );
    assert_eq!(writes, 1);
    assert_eq!(result, Err(Error::Unavailable));
    assert!(published.is_empty());
    assert_eq!(cycle.experience_status(key), None);
    assert_eq!(reads, 1);
    // 독립 실행에서 표본 두 건을 정상 실측한 비용과 대조한다.
    let mut measured = verified().0;
    measured
        .record_experience(key, at(54), &blocks(), running, || Ok(pair(at(54), 5)))
        .unwrap();
    assert!(measured.used() != used);
    let cost = Budget {
        observations: 2,
        ..Budget::default()
    };
    assert_eq!(measured.used(), used.checked_add(cost).unwrap());
    assert_eq!(measured.observed_count(), count + 2);
    assert_eq!(
        experience_totals(&cycle),
        (measured.used(), reserved, count)
    );
    rig.lookup(A::Verified);
    assert_eq!(rig.usage(), (movement(), Budget::default()));
    (cycle, rig)
}

fn check_no_store(
    cycle: &mut Cycle,
    key: u64,
    now: Instant,
    expected: Result<m::RecordRef, Error>,
    reads: usize,
) {
    let (mut attempts, mut writes) = (0, 0);
    let result = Cycle::record_experience_with_store(
        cycle,
        key,
        now,
        &blocks(),
        running,
        || {
            attempts += 1;
            Err(Error::Unavailable)
        },
        |_, _| {
            writes += 1;
            Err(Error::Unavailable)
        },
    );
    assert_eq!(result, expected);
    assert_eq!((attempts, writes), (reads, 0));
}

fn store_contract() {
    let (mut cycle, rig) = failed_store();
    let key = rig.key();
    let charged = cycle.used();
    let (mut writes, mut published) = (0, Vec::new());
    let reference = Cycle::record_experience_with_store(
        &mut cycle,
        key,
        at(55),
        &blocks(),
        running,
        || Ok(pair(at(55), 5)),
        quota_store(2, &mut writes, &mut published),
    )
    .unwrap();
    assert_eq!((writes, published.len()), (1, 2));
    assert_eq!(published[0].status, m::MemoryStatus::Observed);
    assert_eq!(published[1].status, m::MemoryStatus::Hypothesis);
    assert_eq!(published[1].memory_id, reference.memory_id);
    assert_eq!(cycle.experience_status(key), Some(published[1].status));
    let committed = experience_totals(&cycle);
    check_no_store(&mut cycle, key, at(56), Ok(reference), 0);
    assert_eq!(experience_totals(&cycle), committed);
    assert_eq!(rig.usage(), (movement(), Budget::default()));

    // 독립 실행에서도 같은 저장 실패 뒤 기억만 보완한다.
    let (mut second, peer) = failed_store();
    let (mut saves, mut records) = (0, Vec::new());
    let saved = Cycle::record_experience_with_store(
        &mut second,
        peer.key(),
        at(55),
        &blocks(),
        running,
        || Ok(pair(at(55), 5)),
        quota_store(2, &mut saves, &mut records),
    )
    .unwrap();
    assert_eq!((saves, records.len()), (1, 2));
    assert_eq!(saved.memory_id, published[1].memory_id);
    assert_eq!(saved, reference);
    assert_eq!(experience_totals(&second), committed);
    let witness: hormia_os::cycle::CycleCheckpoint = second.checkpoint();
    let mut restored =
        Cycle::restore_synthetic(cycle.checkpoint(), &witness, 2, &blocks(), C::Stopped).unwrap();
    assert_eq!(
        restored.experience_status(key),
        Some(m::MemoryStatus::Hypothesis)
    );
    assert_eq!(experience_totals(&restored), committed);
    let now = Instant {
        boot_id: 2,
        ..at(1)
    };
    let mut rig = rig;
    rig.restore();
    rig.world.set_clock(Some(now));
    assert_eq!(rig.confirm(), Ok(A::Verified));
    explicit_resume(&mut rig);
    restored.recover_control(C::Running, &blocks()).unwrap();
    // 재부팅 뒤에는 기억만 보존하고 이전 키의 실행권은 승계하지 않는다.
    check_no_store(&mut restored, key, at(56), Err(Error::Stale), 0);
    check_no_store(&mut restored, key, now, Err(Error::Stale), 0);
    assert_eq!(
        restored.experience_status(key),
        Some(m::MemoryStatus::Hypothesis)
    );
    assert_eq!(
        restored.goal_state(rig.plan.body.task.goal_id),
        Some(G::Held)
    );
    assert_eq!(restored.prepare(rig.plan.spec), Ok(A::Verified));
    assert_eq!(rig.usage(), (movement(), Budget::default()));
    assert_eq!(experience_totals(&restored), committed);
    assert_eq!(rig.counts(), [1, 1]);

    // 읽기 불명은 예약으로 남고 사전 거부는 예약도 만들지 않는다.
    let (mut unread, other) = verified();
    let initial = experience_totals(&unread);
    check_no_store(&mut unread, other.key(), at(54), Err(Error::Unavailable), 1);
    assert_eq!(unread.used(), initial.0);
    assert_eq!(
        unread.used().checked_add(unread.reserved()).unwrap(),
        charged
    );
    assert_eq!(unread.observed_count(), initial.2);
    assert_eq!(unread.experience_status(other.key()), None);
    let (mut expired, other) = verified();
    check_no_store(&mut expired, other.key(), at(60), Err(Error::Stale), 0);
    assert_eq!(experience_totals(&expired), initial);
}

fn restart_contract() {
    let (source, rig) = verified();
    let independent = verified().0.checkpoint();
    let (now, head) = (at(55), blocks());
    let restart = |time| Cycle::restart_synthetic(source.checkpoint(), &independent, time, &head);
    let result = restart(now);
    assert!(result.is_ok());
    let mut stopped = result.unwrap();
    check_no_store(&mut stopped, rig.key(), now, Err(Error::Stopped), 0);
    assert_eq!(experience_totals(&stopped), experience_totals(&source));
    let pending_witness = begin(true).0.checkpoint();
    assert!(matches!(
        Cycle::restart_synthetic(source.checkpoint(), &pending_witness, now, &head),
        Err(Error::Unknown)
    ));
    assert!(matches!(
        restart(Instant { boot_id: 2, ..now }),
        Err(Error::Invalid)
    ));
    assert!(restart(at(52)).is_err());
    assert!(matches!(
        Cycle::restore_synthetic(
            source.checkpoint(),
            &independent,
            now.boot_id,
            &head,
            C::Stopped
        ),
        Err(Error::Invalid)
    ));

    for (regrow, free, wanted) in [(true, 3, G::Held), (false, 5, G::Satisfied)] {
        let (mut source, mut rig) = failed_store();
        let key = rig.key();
        let original = replay(&mut source, request(50)).bound.unwrap().deadline;
        assert_eq!(original, at(60));
        let witness = failed_store().0.checkpoint();
        let mut restored =
            Cycle::restart_synthetic(source.checkpoint(), &witness, now, &head).unwrap();
        check_no_store(&mut restored, key, now, Err(Error::Stopped), 0);
        assert_eq!(experience_totals(&restored), experience_totals(&source));
        rig.restore();
        rig.world.set_clock(Some(now));
        rig.broker
            .confirm_reconciliation(&mut rig.control, &rig.world, key)
            .unwrap();
        assert_eq!(rig.state(), Some(A::Verified));
        explicit_resume(&mut rig);
        restored.recover_control(C::Running, &head).unwrap();
        rig.lookup(A::Verified);
        assert_eq!(restored.experience_status(key), None);
        assert_eq!(experience_totals(&restored), experience_totals(&source));
        // 이동 직후가 아니라 원래 작업 경계의 표본으로 판정한다.
        rig.world.set_clock(Some(original));
        let samples = deadline_samples(&rig, original, regrow);
        assert_eq!(samples[0].delivery.body.fact, Fact::FreeBytes(free * GIB));
        probe_restored_benefit(&restored, &rig, original, request(60), &samples, wanted);
        assert_eq!(rig.usage(), (movement(), Budget::default()));
    }

    let pending = begin(true).0;
    let mut checking =
        Cycle::restart_synthetic(pending.checkpoint(), &pending_witness, now, &head).unwrap();
    assert_eq!(checking.reserved(), movement());
    assert_eq!(
        checking.recover_control(C::Running, &head),
        Err(Error::Unknown)
    );
    assert_eq!(experience_totals(&checking), experience_totals(&pending));
}

fn reconcile_pending() {
    for (complete, expected) in [(true, A::Verified), (false, A::Review)] {
        let run = || {
            let (mut cycle, mut rig) = begin(true);
            if complete {
                remove(&mut cycle, &mut rig);
            }
            (cycle, rig)
        };
        let (source, mut rig) = run();
        let witness: hormia_os::cycle::CycleCheckpoint = run().0.checkpoint();
        let key = rig.key();
        let calls = rig.counts();
        let before = experience_totals(&source);
        let mut recovered =
            Cycle::restart_synthetic(source.checkpoint(), &witness, at(54), &blocks()).unwrap();
        rig.restore();
        rig.world.set_clock(Some(at(55)));
        assert_eq!(rig.confirm(), Ok(expected));
        assert_eq!(rig.counts(), calls);
        assert_eq!(
            recovered.recover_control(C::Running, &blocks()),
            Err(Error::Unknown)
        );
        assert_eq!(experience_totals(&recovered), before);
        let pending = recovered.clone();
        let mut reads = 0;
        let result = recovered.reconcile_after_restart(key, at(55), &blocks(), |spec| {
            assert_eq!(spec, rig.plan.spec);
            reads += 1;
            Ok(rig.proof(at(55), true))
        });
        assert_eq!(result, Ok(expected));
        assert_eq!(reads, 1);
        let settled = experience_totals(&recovered);
        assert_eq!(recovered.prepare(rig.plan.spec), Err(Error::Stopped));
        assert_eq!(rig.effect(Stage::Copy), Err(Error::Stopped));

        // 다른 부팅이나 재시작 경계 이전에는 읽기도 예약하지 않는다.
        for now in [
            Instant {
                boot_id: 2,
                ..at(55)
            },
            at(53),
        ] {
            let mut refused = pending.clone();
            let mut attempts = 0;
            let result = refused.reconcile_after_restart(key, now, &blocks(), |_| {
                attempts += 1;
                Ok(rig.proof(at(55), true))
            });
            assert_eq!(result, Err(Error::Stale));
            assert_eq!(attempts, 0);
            assert_eq!(experience_totals(&refused), before);
        }

        if complete {
            assert_eq!(recovered.reserved(), Budget::default());
            let repeated = recovered.reconcile_after_restart(key, at(55), &blocks(), |_| {
                reads += 1;
                Ok(rig.proof(at(55), true))
            });
            assert_eq!(repeated, Ok(A::Verified));
            assert_eq!(reads, 1);
            assert_eq!(experience_totals(&recovered), settled);
            explicit_resume(&mut rig);
            recovered.recover_control(C::Running, &blocks()).unwrap();
            assert_eq!(recovered.prepare(rig.plan.spec), Ok(A::Verified));
            rig.lookup(A::Verified);
            assert_eq!(rig.usage(), (movement(), Budget::default()));
        } else {
            assert_eq!(
                recovered.goal_state(rig.plan.body.task.goal_id),
                Some(G::Held)
            );
            assert_eq!(recovered.reserved(), movement());
            assert_eq!(
                recovered.recover_control(C::Running, &blocks()),
                Err(Error::Unknown)
            );
        }
        assert_eq!(experience_totals(&recovered), settled);
        assert_eq!(rig.state(), Some(expected));
        assert_eq!(rig.counts(), calls);
    }
}

// 한 작업의 시계 관찰과 개시 기록만 순서대로 누적한다.
struct WorkClock {
    spec: MoveSpec,
    goal_id: u64,
    deadline: Instant,
    cuts: Vec<Instant>,
    starts: Vec<Instant>,
}

impl WorkClock {
    fn cut(&mut self, local: Instant) -> Result<hormia_os::cycle::SyntheticWorkEdge, Error> {
        let origin = match local.boot_id {
            1 => 1_000_000,
            2 => 1_056_000,
            _ => return Err(Error::Unavailable),
        };
        self.cuts.push(local);
        Ok(hormia_os::cycle::SyntheticWorkEdge {
            spec: self.spec,
            outcome: OUTCOME,
            goal_id: self.goal_id,
            attempt: 1,
            deadline: self.deadline,
            source_id: 71,
            sequence: self.cuts.len() as u64,
            local,
            absolute_ms: origin + local.ms,
            uncertainty_ms: 0,
            valid_until: later(local, 8_000),
            work_started_at: self.starts.first().copied(),
        })
    }
}

fn calibrated_move() -> (Cycle, Rig, WorkClock) {
    let (mut cycle, rig) = failed_store();
    let deadline = replay(&mut cycle, request(50)).bound.unwrap().deadline;
    assert_eq!(deadline, at(60));
    let mut clock = WorkClock {
        spec: rig.plan.spec,
        goal_id: rig.plan.body.task.goal_id,
        deadline,
        cuts: Vec::new(),
        starts: Vec::new(),
    };
    cycle
        .bind_synthetic_window(rig.key(), &blocks(), running, || clock.cut(at(54)))
        .unwrap();
    (cycle, rig, clock)
}

fn window_contract() {
    enum Case {
        Clean,
        Source,
        Plan,
        Goal,
        Attempt,
        Window,
        Deadline,
        Uncertain,
        ExpiredClock,
        Early,
        Late,
        OldBoot,
        OldTime,
        OldSequence,
        Repeat,
        Drift,
        Started,
        During,
        ExpiredSample,
    }

    for (regrow, free, wanted) in [(true, 3, G::Held), (false, 5, G::Satisfied)] {
        let (source, mut rig, seed) = calibrated_move();
        // 증인은 같은 조건의 독립 실행에서 얻는다.
        let witness: hormia_os::cycle::CycleCheckpoint = calibrated_move().0.checkpoint();
        let key = rig.key();
        let head = blocks();
        let now = Instant {
            boot_id: 2,
            ms: 4_000,
        };
        let mut restored =
            Cycle::restore_synthetic(source.checkpoint(), &witness, 2, &head, C::Stopped).unwrap();
        let before = experience_totals(&source);
        assert_eq!(experience_totals(&restored), before);
        assert_eq!(restored.goal_state(seed.goal_id), Some(G::Held));
        let sequence = rig.sequence();
        rig.restore();
        rig.world.set_clock(Some(Instant { ms: 1_000, ..now }));
        rig.control
            .set_execution_window(Instant { ms: 0, ..now }, now)
            .unwrap();
        assert_eq!(rig.confirm(), Ok(A::Verified));
        explicit_resume(&mut rig);
        restored.recover_control(C::Running, &head).unwrap();
        rig.world.set_clock(Some(now));
        let resumed = restored.clone();
        let fork = || WorkClock {
            cuts: seed.cuts.clone(),
            starts: seed.starts.clone(),
            ..seed
        };
        let run = |cycle: &mut Cycle, mut clock: WorkClock, case: Case| {
            let time = match case {
                Case::Early => Instant { ms: 3_999, ..now },
                Case::Late => later(now, 1),
                _ => now,
            };
            if matches!(case, Case::Started) {
                clock.starts.push(time);
            }
            let clock = std::cell::RefCell::new(clock);
            let mut reads = Vec::new();
            let result = cycle.assess_recovered_synthetic(
                key,
                time,
                &head,
                running,
                || {
                    let local = if matches!(case, Case::OldBoot) {
                        seed.deadline
                    } else {
                        time
                    };
                    let mut edge = clock.borrow_mut().cut(local)?;
                    match case {
                        Case::Source => edge.source_id += 1,
                        Case::Plan => edge.spec.item.target.generation += 1,
                        Case::Goal => edge.goal_id += 1,
                        Case::Attempt => edge.attempt += 1,
                        Case::Window => edge.outcome.window_id += 1,
                        Case::Deadline => edge.deadline.ms += 1,
                        Case::Uncertain => edge.uncertainty_ms = 1,
                        Case::ExpiredClock => edge.valid_until = local,
                        Case::OldTime => edge.absolute_ms = 1_054_000,
                        Case::OldSequence => edge.sequence = 1,
                        Case::Repeat if edge.sequence == 3 => edge.sequence = 2,
                        Case::Drift if edge.sequence == 3 => edge.absolute_ms += 1,
                        _ => {}
                    }
                    Ok(edge)
                },
                || {
                    let mut journal = clock.borrow_mut();
                    let mut input = deadline_samples(&rig, time, regrow);
                    reads.push((journal.cuts.len(), input[0].delivery.body.fact));
                    if matches!(case, Case::During) {
                        journal.starts.push(time);
                    }
                    if matches!(case, Case::ExpiredSample) {
                        input[0].delivery.body.valid_until = time;
                    }
                    Ok(input)
                },
            );
            (result, reads, clock.into_inner())
        };

        let (result, reads, clock) = run(&mut restored, fork(), Case::Clean);
        assert_eq!(result, Ok(wanted));
        assert_eq!(reads, [(2, Fact::FreeBytes(free * GIB))]);
        assert_eq!(clock.cuts, [at(54), now, now]);
        assert!(clock.starts.is_empty());
        assert_eq!(restored.goal_state(seed.goal_id), Some(wanted));
        assert_eq!(restored.experience_status(key), None);
        let after = experience_totals(&restored);
        assert!(after.0 != before.0);
        let cost = Budget {
            observations: 2,
            ..Budget::default()
        };
        assert_eq!(after.0, before.0.checked_add(cost).unwrap());
        assert_eq!(after.2, before.2 + 2);
        assert_eq!(after.1, before.1);
        let (duplicate, repeated, mut clock) = run(&mut restored, clock, Case::Clean);
        assert_eq!(duplicate, Err(Error::Stale));
        assert!(repeated.is_empty());
        assert_eq!(restored.goal_state(seed.goal_id), Some(wanted));
        assert_eq!(experience_totals(&restored), after);
        clock.starts.push(now);
        assert_eq!(clock.cut(now).unwrap().work_started_at, Some(now));
        assert_eq!(restored.prepare(rig.plan.spec), Ok(A::Verified));

        let mut stopped =
            Cycle::restore_synthetic(source.checkpoint(), &witness, 2, &head, C::Running).unwrap();
        let (result, reads, _) = run(&mut stopped, fork(), Case::Clean);
        assert_eq!(result, Err(Error::Stopped));
        assert!(reads.is_empty());
        assert_eq!(experience_totals(&stopped), before);

        // 시계 오류는 작업 미개시의 증거가 아니다.
        let mut unavailable = resumed.clone();
        let (mut cuts, mut reads) = (0, 0);
        let result = unavailable.assess_recovered_synthetic(
            key,
            now,
            &head,
            running,
            || {
                cuts += 1;
                Err(Error::Unavailable)
            },
            || {
                reads += 1;
                Err(Error::Denied)
            },
        );
        assert_eq!(result, Err(Error::Unavailable));
        assert_eq!((cuts, reads), (1, 0));
        assert_eq!(unavailable.goal_state(seed.goal_id), Some(G::Held));
        assert_eq!(experience_totals(&unavailable), before);

        // 같은 재개 지점에서 분기하며 읽기 뒤의 거부도 실측 비용을 남긴다.
        for (case, calls, error) in [
            (Case::Source, 0, Error::Stale),
            (Case::Plan, 0, Error::Stale),
            (Case::Goal, 0, Error::Stale),
            (Case::Attempt, 0, Error::Stale),
            (Case::Window, 0, Error::Stale),
            (Case::Deadline, 0, Error::Stale),
            (Case::Uncertain, 0, Error::Stale),
            (Case::ExpiredClock, 0, Error::Stale),
            (Case::Early, 0, Error::Stale),
            (Case::Late, 0, Error::Stale),
            (Case::OldBoot, 0, Error::Stale),
            (Case::OldTime, 0, Error::Stale),
            (Case::OldSequence, 0, Error::Stale),
            (Case::Repeat, 1, Error::Stale),
            (Case::Drift, 1, Error::Stale),
            (Case::Started, 0, Error::Stale),
            (Case::During, 1, Error::Stale),
            (Case::ExpiredSample, 1, Error::Denied),
        ] {
            let mut trial = resumed.clone();
            let cost = if calls == 0 { &before.0 } else { &after.0 };
            let (result, reads, _) = run(&mut trial, fork(), case);
            assert_eq!(result, Err(error));
            assert_eq!(reads.len(), calls);
            assert_eq!(trial.goal_state(seed.goal_id), Some(G::Held));
            assert_eq!(&trial.used(), cost);
            assert_eq!(trial.reserved(), before.1);
            assert_eq!(trial.observed_count(), before.2);
            assert_eq!(trial.experience_status(key), None);
        }

        // 표본이 만료돼도 읽기 비용과 사용한 순번은 되돌리지 않는다.
        let mut trial = resumed.clone();
        let (result, reads, clock) = run(&mut trial, fork(), Case::ExpiredSample);
        assert_eq!(result, Err(Error::Denied));
        assert_eq!(reads, [(2, Fact::FreeBytes(free * GIB))]);
        assert_eq!(clock.cuts, [at(54), now, now]);
        assert_eq!(trial.goal_state(seed.goal_id), Some(G::Held));
        let charged = (after.0, before.1, before.2);
        assert_eq!(experience_totals(&trial), charged);
        let (duplicate, repeated, _) = run(&mut trial, fork(), Case::Clean);
        assert_eq!(duplicate, Err(Error::Stale));
        assert!(repeated.is_empty());
        assert_eq!(experience_totals(&trial), charged);
        assert_eq!(trial.goal_state(seed.goal_id), Some(G::Held));
        let (result, reads, clock) = run(&mut trial, clock, Case::Clean);
        assert_eq!(result, Ok(wanted));
        assert_eq!(reads, [(4, Fact::FreeBytes(free * GIB))]);
        assert_eq!(clock.cuts, [at(54), now, now, now, now]);
        assert!(clock.starts.is_empty());
        assert_eq!(trial.goal_state(seed.goal_id), Some(wanted));
        let twice = after.0.checked_add(cost).unwrap();
        assert_eq!(experience_totals(&trial), (twice, before.1, before.2 + 2));
        assert_eq!(trial.prepare(rig.plan.spec), Ok(A::Verified));

        // 작업 개시 뒤에는 더 높은 순번으로도 다시 읽지 않는다.
        let mut trial = resumed;
        let (result, reads, clock) = run(&mut trial, fork(), Case::During);
        assert_eq!(result, Err(Error::Stale));
        assert_eq!(reads.len(), 1);
        assert_eq!(clock.cuts, [at(54), now, now]);
        assert_eq!(clock.starts, [now]);
        let (duplicate, repeated, _) = run(&mut trial, clock, Case::Clean);
        assert_eq!(duplicate, Err(Error::Stale));
        assert!(repeated.is_empty());
        assert_eq!(trial.goal_state(seed.goal_id), Some(G::Held));
        assert_eq!(experience_totals(&trial), charged);
        assert_eq!(rig.broker.state(key), Some(A::Verified));
        assert_eq!(rig.sequence(), sequence);
        assert_eq!(rig.counts(), [1, 1]);
        assert_eq!(rig.usage(), (movement(), Budget::default()));
    }
}

fn assess_start_cuts(
    cycle: &mut Cycle,
    rig: &Rig,
    now: Instant,
    [opening, closing]: [hormia_os::cycle::SyntheticWorkEdge; 2],
    expired: bool,
) -> (Result<G, Error>, usize) {
    // 종료 단면은 실측 중에만 큐에 들어온다.
    let cuts = std::cell::RefCell::new(std::collections::VecDeque::from([opening]));
    let mut reads = 0;
    let result = cycle.assess_recovered_synthetic(
        rig.key(),
        now,
        &blocks(),
        running,
        || cuts.borrow_mut().pop_front().ok_or(Error::Unavailable),
        || {
            reads += 1;
            let mut samples = deadline_samples(rig, now, false);
            assert_eq!(samples[0].delivery.body.fact, Fact::FreeBytes(5 * GIB));
            if expired {
                samples[0].delivery.body.valid_until = now;
            }
            cuts.borrow_mut().push_back(closing);
            Ok(samples)
        },
    );
    (result, reads)
}

fn start_order(during: bool) {
    let (source, mut rig, seed) = calibrated_move();
    let witness = calibrated_move().0.checkpoint();
    let head = blocks();
    let now = Instant {
        boot_id: 2,
        ms: 4_000,
    };
    let mut cycle =
        Cycle::restore_synthetic(source.checkpoint(), &witness, 2, &head, C::Stopped).unwrap();
    let mut peer =
        Cycle::restore_synthetic(witness, &source.checkpoint(), 2, &head, C::Stopped).unwrap();
    let sequence = rig.sequence();
    rig.restore();
    rig.world.set_clock(Some(Instant { ms: 1_000, ..now }));
    rig.control
        .set_execution_window(Instant { ms: 0, ..now }, now)
        .unwrap();
    assert_eq!(rig.confirm(), Ok(A::Verified));
    explicit_resume(&mut rig);
    cycle.recover_control(running(), &head).unwrap();
    peer.recover_control(running(), &head).unwrap();
    rig.world.set_clock(Some(now));

    // 개시 단면의 위치가 이미 발생한 읽기 횟수다.
    let index = usize::from(during);
    let first = if during { [12, 15] } else { [14, 15] };
    let older = if during { [13, 14] } else { [12, 13] };
    let cuts = |numbers: [u64; 2], started: bool| {
        let mut clock = WorkClock {
            cuts: seed.cuts.clone(),
            starts: seed.starts.clone(),
            ..seed
        };
        numbers.map(|sequence| {
            if started && sequence == first[index] {
                clock.starts.push(now);
            }
            let mut edge = clock.cut(now).unwrap();
            edge.sequence = sequence;
            edge
        })
    };
    let read = |c: &mut Cycle, pair| assess_start_cuts(c, &rig, now, pair, false);
    let check = |c: &mut Cycle, goal, totals| {
        assert_eq!(c.goal_state(seed.goal_id), Some(goal));
        assert_eq!(experience_totals(c), totals);
        assert_eq!(c.prepare(rig.plan.spec), Ok(A::Verified));
        assert_eq!(rig.broker.state(rig.key()), Some(A::Verified));
        assert_eq!(rig.sequence(), sequence);
        assert_eq!(rig.counts(), [1, 1]);
        assert_eq!(rig.usage(), (movement(), Budget::default()));
    };

    let before = experience_totals(&source);
    let mut clean = cycle.clone();
    assert_eq!(read(&mut clean, cuts(older, false)), (Ok(G::Satisfied), 1));
    let paid = clean.used();
    assert_ne!(paid, before.0);
    check(&mut clean, G::Satisfied, (paid, before.1, before.2 + 2));
    let held = if during {
        (paid, before.1, before.2)
    } else {
        before
    };
    let stale = |c: &mut Cycle, pair, expected| {
        let (result, reads) = read(c, pair);
        assert_eq!(result, Err(Error::Stale));
        assert_eq!(reads, expected);
        check(c, G::Held, held);
    };

    // 검증되지 않은 개시는 이전 순번의 정상 근거를 막지 않는다.
    let invalid: [fn(&mut hormia_os::cycle::SyntheticWorkEdge); 5] = [
        |e| e.attempt += 1,
        |e| e.source_id += 1,
        |e| e.valid_until = e.local,
        |e| e.work_started_at = Some(at(4)),
        |e| e.work_started_at = Some(later(e.local, 1)),
    ];
    for change in invalid {
        let mut trial = cycle.clone();
        let mut pair = cuts(first, true);
        change(&mut pair[index]);
        stale(&mut trial, pair, index);
        assert_eq!(read(&mut trial, cuts(older, false)), (Ok(G::Satisfied), 1));
        let used = trial.used();
        assert_eq!(
            used.checked_add(before.0).unwrap(),
            held.0.checked_add(paid).unwrap()
        );
        check(&mut trial, G::Satisfied, (used, before.1, before.2 + 2));
    }

    // 보정 삭제 뒤에도 관측 비용이 같은 미개시 대조군과 구별해야 한다.
    let expired_fork = during.then(|| cycle.clone());
    let mut neutral = cycle.clone();
    let mut other = peer.clone();
    if during {
        for c in [&mut neutral, &mut other] {
            let denied = assess_start_cuts(c, &rig, now, cuts(first, false), true);
            assert_eq!(denied, (Err(Error::Denied), 1));
            check(c, G::Held, held);
        }
    }
    // 미리 준비한 빈 단면은 순번과 무관하게 개시를 취소하지 못한다.
    let retries = || [cuts(older, false), cuts([16, 17], false)];
    let pending = retries();
    let again = retries();
    stale(&mut cycle, cuts(first, true), index);
    let image = cycle.checkpoint();
    for pair in pending {
        stale(&mut cycle, pair, 0);
    }

    stale(&mut peer, cuts(first, true), index);

    // 실측 거부도 종료 단면의 개시와 읽기 비용을 지우지 못한다.
    if let Some(mut expired) = expired_fork {
        let denied = assess_start_cuts(&mut expired, &rig, now, cuts(first, true), true);
        assert_eq!(denied, (Err(Error::Denied), 1));
        check(&mut expired, G::Held, held);
        stale(&mut expired, cuts([16, 17], false), 0);
    }

    let peer_image = peer.checkpoint();
    let earlier = Instant {
        ms: now.ms - 1,
        ..now
    };
    assert!(matches!(
        Cycle::restart_synthetic(cycle.checkpoint(), &peer_image, earlier, &head),
        Err(Error::Invalid)
    ));

    let third = Instant {
        boot_id: 3,
        ms: 1_000,
    };
    let reboot = |image, witness| {
        let mut c =
            Cycle::restore_synthetic(image, witness, third.boot_id, &head, C::Stopped).unwrap();
        c.recover_control(running(), &head).unwrap();
        check(&mut c, G::Held, held);
        c
    };
    let mut started = reboot(cycle.checkpoint(), &peer_image);
    let unstarted = reboot(neutral.checkpoint(), &other.checkpoint());
    assert!(started != unstarted);

    // 절대 기한은 유지하고 새 부팅의 경과 시각만 줄인다.
    let mut higher = cuts([16, 17], false);
    for edge in &mut higher {
        edge.local = third;
        edge.valid_until = later(third, 8_000);
    }
    let retry = assess_start_cuts(&mut started, &rig, third, higher, false);
    assert_eq!(retry, (Err(Error::Stale), 0));
    check(&mut started, G::Held, held);
    let restart = |image, witness: &Cycle| {
        let mut c = Cycle::restart_synthetic(image, &witness.checkpoint(), now, &head).unwrap();
        c.recover_control(running(), &head).unwrap();
        check(&mut c, G::Held, held);
        c
    };
    let mut restored = restart(image, &peer);
    let neutral = restart(neutral.checkpoint(), &other);
    assert!(restored != neutral);
    for pair in again {
        stale(&mut restored, pair, 0);
    }
}

fn experience_read_failure() -> Vec<u64> {
    start_order(false);
    start_order(true);
    reconcile_pending();
    window_contract();
    restart_contract();
    store_contract();
    assert_eq!(restart_benefits(false), [0, 0, 1, 1, 0]);
    restart_benefits(true)
}

fn stale_benefit() -> Vec<u64> {
    let mut observed = Vec::new();
    for variant in 0..6 {
        let (mut cycle, rig) = verified();
        let mut samples = pair(at(60), 5);
        match variant {
            0 => samples[0].delivery.body.valid_until = at(60),
            1 => samples[0].delivery.body.observed_at = at(59),
            2 => samples[1].delivery.body.fact = Fact::ProtectedOriginalIntact(false),
            3 => samples[0].delivery.body.target.generation += 1,
            4 => samples[0].provenance.origin = m::ProvenanceOrigin::ToolReply,
            _ => samples[0].provenance.fault_domain = pair(at(50), 3)[0].provenance.fault_domain,
        }
        let mut reads = 0;
        let result = cycle.assess_benefit(rig.key(), at(60), &blocks(), running, || {
            reads += 1;
            Ok(samples)
        });
        assert_eq!(result, Err(Error::Denied));
        assert_eq!(
            cycle.goal_state(rig.plan.body.task.goal_id),
            Some(G::Active)
        );
        assert_eq!(cycle.prepare(rig.plan.spec), Ok(A::Verified));
        assert_eq!(rig.counts(), [1, 1]);
        observed.push(reads);
    }
    observed
}

fn durability() -> Vec<u64> {
    let mut observed = Vec::new();
    for stage in [Stage::Copy, Stage::Remove] {
        for missing in [false, true] {
            let (_, decision) = active(40);
            let mut rig = Rig::ready(plan(&decision, decision.goal.id), at(41));
            assert_eq!(rig.start(), Ok(A::Started));
            if stage == Stage::Remove {
                rig.send(Stage::Copy, at(42)).unwrap();
            }
            if missing {
                rig.world.fail_next_sync();
                assert_eq!(rig.effect(stage), Err(Error::Unknown));
            } else {
                rig.world.complete_next_at(Some(at(60)));
                assert_eq!(rig.effect(stage), Err(Error::Partial));
            }
            rig.restore();
            let finding = if missing {
                Finding::Unknown
            } else {
                Finding::Partial
            };
            assert_eq!(rig.candidate(), Ok(finding));
            assert_eq!(rig.confirm(), Ok(A::Review));
            assert_eq!(rig.broker.finding(rig.key()), Some(finding));
            rig.resume(1).unwrap();
            rig.lease = rig.control.grant(rig.plan.body).unwrap();
            rig.lookup(A::Review);
            assert_eq!(rig.effect(Stage::Remove), Err(Error::Denied));
            observed.extend(rig.counts());
        }
    }
    observed
}

#[test]
fn latch() {
    let slots: &[(Slot, &[u64])] = &[
        (("X22", "A"), &[1, 0, 0, 0]),
        (("X22", "A-started"), &[1, 0, 0, 0]),
        (("X22", "B"), &[1, 1, 0, 0]),
        (("X22", "B-removed"), &[1, 1, 1, 0]),
        (("X22", "C"), &[1, 0, 1, 0, 1, 0]),
        (("X22", "migration"), &[2, 0, 0]),
        (("X22", "model"), &[2, 1, 4, 10, 0]),
        (
            ("X22", "checkpoint"),
            &[0, 1, 2, 3, 4, 5, 0, 1, 2, 3, 4, 5, 1, 2, 3, 4, 5, 6],
        ),
        (("X22", "stale-image"), &[2, 2, 2, 2]),
        (("X23", "A"), &[1, 1, 2, 2]),
        (("X23", "B"), &[1, 1, 60000, 0, 1]),
        (("X23", "B-memory"), &[1, 2, 1, 1, 0]),
        (("X23", "C"), &[1, 1, 60000, 1, 1]),
        (("X23", "stale"), &[1, 1, 1, 1, 1, 1]),
        (("X23", "durability"), &[1, 0, 1, 0, 1, 1, 1, 1]),
    ];
    let result = verify_plan("goals::latch", slots, |group| {
        group.run(("X22", "A"), || stop_order(0));
        group.run(("X22", "A-started"), || stop_order(1));
        group.run(("X22", "B"), || stop_order(2));
        group.run(("X22", "B-removed"), || stop_order(3));
        group.run(("X22", "C"), control_faults);
        group.run(("X22", "migration"), migration);
        group.run(("X22", "model"), model_stop);
        group.run(("X22", "checkpoint"), checkpoints);
        group.run(("X22", "stale-image"), stale_images);
        group.run(("X23", "A"), mismatch);
        group.run(("X23", "B"), || benefit(3, G::Held));
        // 복구 후 읽기 전 거절은 목표 검증 성공으로 세지 않는다.
        group.run(("X23", "B-memory"), experience_read_failure);
        group.run(("X23", "C"), || benefit(5, G::Satisfied));
        group.run(("X23", "stale"), stale_benefit);
        group.run(("X23", "durability"), durability);
    });
    assert_eq!(result, Ok(()));
}
