use super::observe::{Slot, verify_plan};
use hormia_os::adapters::phase2::{Meter, Stage, World};
use hormia_os::adapters::{
    EffectCheck, FinalCheck, ModelCheck, ModelReply, MoveSpec, ProbeUsage, RemovalCheck,
    SyntheticItem, SyntheticPurposeLedger,
};
use hormia_os::broker::{Body, Broker, Control, Finding, Lease, ResumeRequest};
use hormia_os::cognition::{kernel, memory as mem, motivation as drive};
use hormia_os::cycle::{Cycle, Request};
use hormia_os::domain::{
    ActionState as Action, Budget, ControlState, Delivery, Error, Fact, GoalChange, GoalEvent,
    GoalState as Goal, HeldClosure, InferenceInput, Instant, Observation, ObservationKey, Proposal,
    ProposalKind, Receipt, Target, Task,
};
use hormia_os::interface::{
    Access, Audience, CapabilityRef, Catalog, Gateway, Item, ListEvidence, ListOutput, MoveCall,
    MoveInput, MoveOutput, Request as InterfaceRequest, Status, Value,
};

const GIB: u64 = 1 << 30;
const FLOOR: u64 = 5 * GIB;
const VOLUME: Target = Target {
    id: 31,
    generation: 4,
};
const DESTINATION: Target = Target {
    id: 32,
    generation: 7,
};
const PURPOSE: u64 = 17;
const OUTCOME: drive::OutcomeKey = drive::OutcomeKey {
    purpose_id: PURPOSE,
    target_id: VOLUME.id,
    outcome_id: 19,
    window_id: 23,
};
const REBOOT: Instant = Instant { boot_id: 2, ms: 40 };
const COPY_END: Instant = at(18);
const REMOVE_END: Instant = at(22);

const fn at(ms: u64) -> Instant {
    Instant { boot_id: 1, ms }
}

fn running() -> ControlState {
    ControlState::Running
}

fn config() -> drive::WindowConfig {
    drive::WindowConfig {
        max_evaluations: 12,
        reserved_emergency_evaluations: 0,
        reserved_emergency_budget: Budget::default(),
        max_explorations: 2,
        backoff_initial_ms: 2,
        backoff_max_ms: 8,
        max_consecutive_deferrals: 3,
        queue_review_interval_ms: 5,
    }
}

fn total() -> Budget {
    Budget {
        evaluations: 12,
        observations: 96,
        time_ms: 100,
        read_bytes: 8 * GIB,
        write_bytes: 8 * GIB,
        tokens: 48,
        cost_units: 32,
        retries: 1,
    }
}

fn transfer() -> Budget {
    Budget {
        read_bytes: 2 * GIB,
        write_bytes: 2 * GIB,
        ..Budget::default()
    }
}

fn retry_charge() -> Budget {
    Budget {
        retries: 1,
        ..Budget::default()
    }
}

fn head() -> mem::BlockSnapshot {
    mem::BlockSnapshot {
        latest_seq: Some(mem::BlockSeq(1)),
        contiguous_from: Some(mem::BlockSeq(1)),
        ..mem::BlockSnapshot::default()
    }
}

fn scope() -> mem::MemoryScope {
    mem::MemoryScope {
        purpose_id: PURPOSE,
        target: VOLUME.into(),
        subject_id: 41,
        use_modes: [mem::UseMode::Read, mem::UseMode::Recommend].into(),
        policy_version: mem::PolicyVersion(1),
    }
}

fn request(id: u64, now: Instant) -> Request {
    Request {
        outcome: kernel::Outcome {
            purpose_id: PURPOSE,
            target: VOLUME,
            deadline: Instant { ms: 60, ..now },
        },
        evaluation_id: id,
        proposed_goal: 100 + id,
        now,
        threshold: FLOOR,
        priority: drive::Priority::P1Urgent,
        change_permitted: true,
    }
}

// 수신 봉투와 원 관찰의 식별자를 분리한다.
fn sample(id: u64, now: Instant, fact: Fact) -> mem::ObservationInput {
    let key = ObservationKey {
        source_id: 1000 + id,
        cause_id: 2000 + id,
        observation_id: id,
    };
    let unit = match fact {
        Fact::ProtectedOriginalIntact(_) => "bool",
        _ => "bytes",
    };
    mem::ObservationInput {
        delivery: Delivery {
            body: Observation {
                key,
                target: VOLUME,
                observed_at: now,
                valid_until: Instant { ms: 100, ..now },
                fact,
            },
            receipt: Receipt {
                received_at: now,
                sequence: id,
                collection_id: 3000 + id,
                delivery_id: 4000 + id,
            },
        },
        provenance: mem::ObservationProvenance {
            source_ref: format!("sensor-{id}"),
            source_version: 1,
            event_id: key.cause_id,
            clock_id: now.boot_id,
            unit: unit.into(),
            measurer_version: 1,
            fault_domain: Some(5000 + id),
            recorded_at: now.into(),
            origin: mem::ProvenanceOrigin::DirectMeasurement,
            derived_from: Default::default(),
        },
        target_scope: scope(),
        source_authorized: true,
    }
}

fn pair(id: u64, now: Instant, free: u64, intact: bool) -> [mem::ObservationInput; 2] {
    [
        sample(id, now, Fact::FreeBytes(free)),
        sample(id + 1, now, Fact::ProtectedOriginalIntact(intact)),
    ]
}

fn final_read(id: u64, now: Instant, free: u64, item: Option<SyntheticItem>) -> FinalCheck {
    let [space, original] = pair(id, now, free, true);
    FinalCheck {
        now,
        samples: [
            space,
            sample(
                id + 2,
                now,
                Fact::ScheduledConsumption {
                    at: at(50),
                    bytes: 0,
                },
            ),
            original,
        ],
        schedule_complete: true,
        change_permitted: true,
        eligible_item: item,
    }
}

fn activate(cycle: &mut Cycle, blocks: &mem::BlockSnapshot) -> kernel::Decision {
    let req = request(1, at(10));
    let window = drive::WorkWindow {
        boot_id: req.now.boot_id,
        start_ms: 5,
        deadline_ms: req.outcome.deadline.ms,
        emergency_window_ms: 50,
    };
    assert!(window.is_imminent(Some(req.now)));
    let decision = cycle
        .tick(
            req,
            blocks,
            kernel::Wake::RelatedEvent,
            None,
            running,
            || Ok(pair(1, req.now, 3 * GIB, true)),
        )
        .unwrap()
        .unwrap();
    assert_eq!(decision.need, Some(kernel::Need::Current));
    assert_eq!(decision.event, Some(GoalEvent::NeedConfirmed));
    assert_eq!(decision.goal.state, Goal::Active);
    assert_eq!(decision.bound, Some(req.outcome));
    assert_eq!(decision.evidence.len(), 2);
    assert_eq!(cycle.goal_state(decision.goal.id), Some(Goal::Active));
    assert_eq!(cycle.used().evaluations, 1);
    assert_eq!(cycle.used().observations, 2);
    assert_eq!(cycle.reserved(), Budget::default());
    decision
}

fn audience(decision: &kernel::Decision) -> Audience {
    let bound = decision.bound.unwrap();
    Audience {
        subject: scope().subject_id,
        cycle: decision.evaluation.unwrap().evaluation_id,
        purpose: bound.purpose_id,
        source: bound.target.id,
        destination: DESTINATION.id,
        policy: 1,
        model: 1,
        access: Access {
            list_detail: true,
            move_detail: true,
            list_read: true,
            move_write: true,
        },
    }
}

fn inventory() -> Vec<Item> {
    [51, 52]
        .into_iter()
        .map(|item_id| Item {
            item_id,
            generation: 3,
            size_bytes: 2_147_483_648,
        })
        .collect()
}

fn list(catalog: &Catalog, a: Audience, available: bool) -> Vec<Item> {
    let capability = catalog.lookup(a, "cache.list.v1").unwrap();
    assert!(!capability.mutation);
    let parsed = catalog
        .request(
            a,
            &[("capability_ref", Value::Ref(&capability.reference))],
            &[("volume_id", Value::Id(a.source))],
        )
        .unwrap();
    let InterfaceRequest::List { volume_id } = parsed else {
        unreachable!()
    };
    let stamp = "2032-02-29T10:20:30Z";
    let output = ListOutput {
        items: if available { inventory() } else { Vec::new() },
        observed_at: stamp.into(),
    };
    let evidence = ListEvidence {
        volume_id: VOLUME.id,
        current: if available {
            vec![
                Item {
                    item_id: 52,
                    generation: 3,
                    size_bytes: 2_147_483_648,
                },
                Item {
                    item_id: 51,
                    generation: 3,
                    size_bytes: 2_147_483_648,
                },
            ]
        } else {
            Vec::new()
        },
        observed_at: stamp.into(),
        start: at(10),
        until: at(15),
        now: Some(at(12)),
    };
    catalog
        .check_list(a, &capability.reference, volume_id, &output, &evidence)
        .unwrap();
    output.items
}

fn fields(input: MoveInput) -> [(&'static str, Value<'static>); 6] {
    [
        ("task_id", Value::Id(input.task_id)),
        ("action_id", Value::Id(input.action_id)),
        ("item_id", Value::Id(input.item_id)),
        ("generation", Value::Id(input.generation)),
        ("from", Value::Id(input.from)),
        ("to", Value::Id(input.to)),
    ]
}

#[derive(Clone, Copy)]
struct Plan {
    spec: MoveSpec,
    body: Body,
    input: MoveInput,
    audience: Audience,
    deadline: Instant,
}

impl Plan {
    fn call<'a>(self, reference: &'a CapabilityRef, lease: &'a Lease) -> MoveCall<'a> {
        MoveCall {
            audience: self.audience,
            envelope: [
                ("capability_ref", Value::Ref(reference)),
                ("key", Value::Id(self.spec.key)),
            ],
            fields: fields(self.input),
            target: self.body,
            reservation: transfer(),
            lease: Some(lease),
        }
    }
}

// 봉투 키는 합성 입력이다. 이후에는 파싱된 키와 결속된 판단만 쓴다.
fn select(catalog: &Catalog, decision: &kernel::Decision) -> Plan {
    let evaluation = decision.evaluation.unwrap();
    let bound = decision.bound.unwrap();
    let link = drive::link_evaluation_to_goal(
        drive::EvaluationId {
            purpose_id: evaluation.purpose_id,
            evaluation_id: evaluation.evaluation_id,
        },
        decision.goal.id,
    );
    assert!(!link.new_reservation);
    assert_eq!(link.charge_delta, Budget::default());
    let a = audience(decision);
    let items = list(catalog, a, true);
    assert_eq!(
        items.iter().map(|i| i.size_bytes).sum::<i64>(),
        4_294_967_296
    );
    let selected = items[0];
    let movement = catalog.lookup(a, "cache.move.v1").unwrap();
    assert!(movement.mutation);
    let parsed = catalog
        .request(
            a,
            &[
                ("key", Value::Id(79)),
                ("capability_ref", Value::Ref(&movement.reference)),
            ],
            &fields(MoveInput {
                task_id: 73,
                action_id: 75,
                item_id: selected.item_id,
                generation: selected.generation,
                from: bound.target.id,
                to: a.destination,
            }),
        )
        .unwrap();
    let InterfaceRequest::Move { key, body: input } = parsed else {
        unreachable!()
    };
    let item = SyntheticItem {
        target: Target {
            id: input.item_id,
            generation: input.generation,
        },
        bytes: u64::try_from(selected.size_bytes).unwrap(),
        content_id: 810,
    };
    assert_eq!(item.bytes, FLOOR - 3 * GIB);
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
            source: bound.target,
            destination: DESTINATION,
            implementation: 1,
            contract: 1,
        },
        input,
        audience: a,
        deadline: bound.deadline,
    }
}

fn environment(plan: Plan, purpose: Budget, task: Budget) -> (Control, World) {
    let chain = plan.body.task;
    let mut control = Control::new(
        [(chain.purpose_id, purpose)],
        [((chain.purpose_id, chain.task_id), task)],
    );
    let mut world = World::new(plan.body, at(15));
    world.set_meter(Meter::Exact(transfer()));
    control.bind_world(&world).unwrap();
    control.set_execution_window(at(15), plan.deadline).unwrap();
    (control, world)
}

// 복사·제거 횟수는 원장과 별도인 실물 관측에서 읽는다.
type Row = (u64, u64, u64);

fn row(broker: &Broker, world: &World) -> Row {
    let seen = world.observe();
    assert!(seen.protected_unchanged);
    (
        seen.copy_calls,
        seen.remove_calls,
        broker.snapshot().sequence(),
    )
}

fn untouched(world: &World, item: SyntheticItem) {
    let seen = world.observe();
    assert_eq!(seen.source, Some(item));
    assert_eq!(seen.destination, None);
    assert!(seen.protected_unchanged);
    assert_eq!((seen.copy_calls, seen.remove_calls), (0, 0));
}

fn moved(world: &World, item: SyntheticItem) {
    let seen = world.observe();
    assert_eq!(seen.source, None);
    assert_eq!(seen.destination, Some(item));
    assert!(seen.protected_unchanged);
    assert_eq!((seen.copy_calls, seen.remove_calls), (1, 1));
}

fn resume(control: &mut Control, broker: &Broker) {
    let expected = control.epoch();
    let confirmation = control.confirm_resume().unwrap();
    let request = ResumeRequest {
        id: expected.control_seq + 100,
        version: Some(1),
        expected,
        confirmation: Some(&confirmation),
    };
    assert_eq!(control.resume(broker, false, request), Err(Error::Denied));
    assert_eq!(control.epoch(), expected);
    control.resume(broker, true, request).unwrap();
    let after = control.epoch();
    assert_eq!(after.stop_generation, expected.stop_generation);
    assert_eq!(after.control_seq, expected.control_seq + 1);
    control.resume(broker, true, request).unwrap();
    assert_eq!(control.epoch(), after);
}

struct Flow {
    cycle: Cycle,
    blocks: mem::BlockSnapshot,
    decision: kernel::Decision,
    plan: Plan,
    gate: Gateway,
    control: Control,
    world: World,
    lease: Lease,
    reference: CapabilityRef,
}

fn pending_with(blocks: mem::BlockSnapshot) -> Flow {
    let mut cycle = Cycle::new(OUTCOME, total(), config());
    let decision = activate(&mut cycle, &blocks);
    let mut gate = Gateway::new(Catalog::reviewed());
    let plan = select(gate.catalog(), &decision);
    assert_eq!(cycle.prepare(plan.spec), Ok(Action::Prepared));
    let (mut control, world) = environment(plan, total(), total());
    let lease = control.grant(plan.body).unwrap();
    let reference = gate
        .catalog()
        .lookup(plan.audience, "cache.move.v1")
        .unwrap()
        .reference;
    let status = gate
        .prepare(&mut control, &plan.call(&reference, &lease))
        .unwrap();
    assert_eq!(status.action_id, plan.input.action_id);
    assert_eq!(status.status, Action::Prepared);
    assert_eq!(gate.broker().state(plan.spec.key), Some(status.status));
    assert_eq!(
        gate.broker().purpose_usage(PURPOSE),
        (Budget::default(), transfer())
    );
    untouched(&world, plan.spec.item);
    Flow {
        cycle,
        blocks,
        decision,
        plan,
        gate,
        control,
        world,
        lease,
        reference,
    }
}

fn pending() -> Flow {
    pending_with(head())
}

fn copy(f: &mut Flow, check: FinalCheck) -> Result<Action, Error> {
    let plan = f.plan;
    let call = plan.call(&f.reference, &f.lease);
    f.world.set_clock(Some(check.now));
    f.world.complete_next_at(Some(COPY_END));
    f.cycle.start_copy(
        plan.spec.key,
        &f.blocks,
        running,
        || Ok(check),
        |spec| {
            assert_eq!(spec, plan.spec);
            assert_eq!(
                f.gate.start(&mut f.control, &f.world, &call),
                Ok(Action::Started)
            );
            assert_eq!(f.gate.broker().state(spec.key), Some(Action::Started));
            f.gate
                .effect(&mut f.control, &mut f.world, &call, Stage::Copy)
        },
    )
}

fn copied(mut f: Flow) -> Flow {
    let check = final_read(10, at(15), 3 * GIB, Some(f.plan.spec.item));
    assert_eq!(copy(&mut f, check), Ok(Action::Checking));
    let seen = f.world.observe();
    assert_eq!(seen.source, Some(f.plan.spec.item));
    assert_eq!(seen.destination, seen.source);
    assert_eq!(row(f.gate.broker(), &f.world), (1, 0, 3));
    assert_eq!(f.cycle.reserved(), transfer());
    f
}

// 확인 시각은 합성 시계 입력이다. 복구 판정은 중개기의 독립 추적을 쓴다.
fn proof(
    plan: Plan,
    world: &World,
    now: Instant,
    copied_at: Option<Instant>,
    removed_at: Option<Instant>,
    measured: Option<Budget>,
) -> EffectCheck {
    let seen = world.observe();
    EffectCheck {
        observed_at: now,
        source: (plan.spec.from, seen.source),
        destination: (plan.spec.to, seen.destination),
        copy_committed_at: copied_at,
        removal_committed_at: removed_at,
        protected_unchanged: seen.protected_unchanged,
        non_execution_proven: false,
        measured_usage: measured,
    }
}

fn remove(f: &mut Flow, current: FinalCheck) -> Result<Action, Error> {
    let plan = f.plan;
    let call = plan.call(&f.reference, &f.lease);
    f.world.set_clock(Some(current.now));
    let copies = proof(plan, &f.world, current.now, Some(COPY_END), None, None);
    f.world.complete_next_at(Some(REMOVE_END));
    f.cycle.continue_after_copy(
        plan.spec.key,
        &f.blocks,
        running,
        |spec| {
            assert_eq!(spec, plan.spec);
            Ok(RemovalCheck { copies, current })
        },
        |spec| {
            assert_eq!(spec, plan.spec);
            f.gate
                .effect(&mut f.control, &mut f.world, &call, Stage::Remove)
        },
    )
}

fn delivered(f: Flow) -> Flow {
    let mut f = copied(f);
    let check = final_read(20, at(20), 3 * GIB, Some(f.plan.spec.item));
    assert_eq!(remove(&mut f, check), Ok(Action::Checking));
    moved(&f.world, f.plan.spec.item);
    assert_eq!(
        f.gate.broker().state(f.plan.spec.key),
        Some(Action::Started)
    );
    assert_eq!(f.gate.broker().finding(f.plan.spec.key), None);
    assert_eq!(f.cycle.prepare(f.plan.spec), Ok(Action::Checking));
    f
}

fn reconcile_flow(f: &mut Flow) -> (Status, Action) {
    let plan = f.plan;
    let now = at(24);
    f.world.set_clock(Some(now));
    let status = f
        .gate
        .reconcile(&mut f.control, &f.world, plan.spec.key)
        .unwrap();
    assert_eq!(status.action_id, plan.input.action_id);
    let measured = f.gate.broker().purpose_usage(plan.body.task.purpose_id).0;
    let check = proof(
        plan,
        &f.world,
        now,
        Some(COPY_END),
        Some(REMOVE_END),
        Some(measured),
    );
    let action = f
        .cycle
        .reconcile_move(plan.spec.key, running, |spec| {
            assert_eq!(spec, plan.spec);
            Ok(check)
        })
        .unwrap();
    (status, action)
}

fn output(f: &Flow, status: Status) -> MoveOutput {
    let destination = f.world.observe().destination.unwrap();
    MoveOutput {
        action_id: status.action_id,
        status: status.status,
        item_id: destination.target.id,
        processed_bytes: i64::try_from(destination.bytes).unwrap(),
        evidence_ref: f.gate.broker().snapshot().sequence(),
    }
}

fn verified_with(blocks: mem::BlockSnapshot) -> Flow {
    let mut f = delivered(pending_with(blocks));
    let (status, action) = reconcile_flow(&mut f);
    assert_eq!(status.status, Action::Verified);
    assert_eq!(action, status.status);
    assert_eq!(f.cycle.goal_state(f.decision.goal.id), Some(Goal::Active));
    assert_eq!(f.cycle.reserved(), Budget::default());
    assert_eq!(f.cycle.used().read_bytes, f.plan.spec.item.bytes);
    assert_eq!(f.cycle.used().write_bytes, f.plan.spec.item.bytes);
    assert_eq!(f.cycle.used().evaluations, 1);
    let call = f.plan.call(&f.reference, &f.lease);
    let report = output(&f, status);
    f.gate
        .check_output(&mut f.control, &f.world, &call, &report)
        .unwrap();
    let wrong = MoveOutput {
        evidence_ref: report.evidence_ref - 1,
        ..report
    };
    assert_eq!(
        f.gate.check_output(&mut f.control, &f.world, &call, &wrong),
        Err(Error::Unknown)
    );
    assert_eq!(row(f.gate.broker(), &f.world), (1, 1, 6));
    f
}

fn verified() -> Flow {
    verified_with(head())
}

fn benefit(f: &mut Flow, free: u64) -> Result<Goal, Error> {
    let deadline = f.plan.deadline;
    benefit_at(f, deadline, free).0
}

fn benefit_at(f: &mut Flow, now: Instant, free: u64) -> (Result<Goal, Error>, usize) {
    let mut reads = 0;
    let result = f
        .cycle
        .assess_benefit(f.plan.spec.key, now, &f.blocks, running, || {
            reads += 1;
            Ok(pair(90, now, free, f.world.observe().protected_unchanged))
        });
    (result, reads)
}

fn no_change(f: &mut Flow, expected: Goal) -> Vec<Row> {
    let plan = f.plan;
    assert_eq!(f.cycle.prepare(plan.spec), Ok(Action::Cancelled));
    assert_eq!(f.cycle.goal_state(plan.body.task.goal_id), Some(expected));
    let status = f
        .gate
        .reconcile(&mut f.control, &f.world, plan.spec.key)
        .unwrap();
    assert_eq!(status.status, Action::Cancelled);
    assert_eq!(
        f.gate.broker().purpose_usage(PURPOSE),
        (Budget::default(), Budget::default())
    );
    untouched(&f.world, plan.spec.item);
    vec![row(f.gate.broker(), &f.world)]
}

fn sufficient() -> Vec<Row> {
    let mut f = verified();
    let plan = f.plan;
    assert_eq!(benefit(&mut f, FLOOR), Ok(Goal::Satisfied));
    assert_eq!(
        f.cycle.goal_state(plan.body.task.goal_id),
        Some(Goal::Satisfied)
    );
    let used = f.cycle.used();
    assert_eq!(used.observations, 16);
    assert_eq!(
        f.cycle
            .assess_benefit(plan.spec.key, plan.deadline, &f.blocks, running, || {
                unreachable!()
            }),
        Ok(Goal::Satisfied)
    );
    let other = MoveSpec {
        key: plan.spec.key + 1,
        item: SyntheticItem {
            target: Target {
                id: 52,
                generation: 3,
            },
            content_id: 811,
            ..plan.spec.item
        },
        ..plan.spec
    };
    assert_eq!(f.cycle.prepare(other), Err(Error::Denied));
    assert_eq!(f.cycle.used(), used);
    assert_eq!(f.cycle.reserved(), Budget::default());
    moved(&f.world, plan.spec.item);
    vec![row(f.gate.broker(), &f.world)]
}

fn forecast() -> Vec<Row> {
    let mut f = pending();
    let mut check = final_read(10, at(15), 6 * GIB, Some(f.plan.spec.item));
    check.samples[1] = sample(
        12,
        at(15),
        Fact::ScheduledConsumption {
            at: at(50),
            bytes: 2 * GIB,
        },
    );
    assert_eq!(copy(&mut f, check), Ok(Action::Checking));
    let mut next = final_read(20, at(20), 6 * GIB, Some(f.plan.spec.item));
    next.samples[1] = sample(
        22,
        at(20),
        Fact::ScheduledConsumption {
            at: at(50),
            bytes: 2 * GIB,
        },
    );
    assert_eq!(remove(&mut f, next), Ok(Action::Checking));
    let (status, action) = reconcile_flow(&mut f);
    assert_eq!(
        (status.status, action),
        (Action::Verified, Action::Verified)
    );
    assert_eq!(benefit(&mut f, 6 * GIB), Ok(Goal::Satisfied));
    moved(&f.world, f.plan.spec.item);
    vec![row(f.gate.broker(), &f.world)]
}

fn natural() -> Vec<Row> {
    let mut f = pending();
    let check = final_read(10, at(15), 6 * GIB, Some(f.plan.spec.item));
    assert_eq!(copy(&mut f, check), Ok(Action::Cancelled));
    assert_eq!(f.cycle.used().write_bytes, 0);
    no_change(&mut f, Goal::Dropped)
}

fn held_natural(interrupt: bool) -> Vec<Row> {
    let mut f = pending();
    let mut denied = final_read(10, at(15), 3 * GIB, Some(f.plan.spec.item));
    denied.change_permitted = false;
    assert_eq!(copy(&mut f, denied), Err(Error::Denied));
    let mut rows = no_change(&mut f, Goal::Held);
    let goal = f.decision.goal.id;
    let mut review = request(2, at(25));
    review.change_permitted = false;
    let mut reads = 0;
    let result = f.cycle.review_held(
        review,
        &f.blocks,
        || {
            reads += 1;
            if interrupt && reads == 3 {
                ControlState::Stopped
            } else {
                running()
            }
        },
        || Ok(final_read(30, review.now, 6 * GIB, None)),
    );
    let atomic = GoalChange::AtomicViaActive {
        reason: HeldClosure::IndependentNaturalResolution,
        end: Goal::Dropped,
    };
    if interrupt {
        assert_eq!(result, Err(Error::Stopped));
        assert_eq!(f.cycle.goal_state(goal), Some(Goal::Held));
        assert_eq!(f.cycle.prepare(f.plan.spec), Err(Error::Stopped));
        f.cycle.recover_control(running(), &f.blocks).unwrap();
        let retry = Request {
            change_permitted: false,
            ..request(3, at(28))
        };
        assert_eq!(
            f.cycle.review_held(retry, &f.blocks, running, || {
                Ok(final_read(40, retry.now, 6 * GIB, None))
            }),
            Ok(atomic)
        );
    } else {
        assert_eq!(result, Ok(atomic));
    }
    assert_eq!(f.cycle.goal_state(goal), Some(Goal::Dropped));
    assert_eq!(f.cycle.prepare(f.plan.spec), Ok(Action::Cancelled));
    assert_eq!(f.cycle.used().evaluations, if interrupt { 3 } else { 2 });
    untouched(&f.world, f.plan.spec.item);
    rows.push(row(f.gate.broker(), &f.world));
    rows
}

fn restricted(read_only: bool) -> Vec<Row> {
    let mut f = pending();
    let mut a = f.plan.audience;
    a.access.move_write = !read_only;
    let choices = list(f.gate.catalog(), a, read_only);
    let eligible = choices.first().map(|item| {
        assert_eq!(item.item_id, f.plan.spec.item.target.id);
        f.plan.spec.item
    });
    let mut check = final_read(10, at(15), 3 * GIB, eligible);
    if read_only {
        let reference = f
            .gate
            .catalog()
            .lookup(a, "cache.move.v1")
            .unwrap()
            .reference;
        let call = MoveCall {
            audience: a,
            ..f.plan.call(&reference, &f.lease)
        };
        let denied = f.gate.prepare(&mut f.control, &call);
        assert_eq!(denied, Err(Error::Denied));
        check.change_permitted = denied.is_ok();
    } else {
        assert!(choices.is_empty());
    }
    assert_eq!(copy(&mut f, check), Err(Error::Denied));
    let rows = no_change(&mut f, Goal::Held);
    assert!(
        f.cycle
            .tick(
                request(2, at(25)),
                &f.blocks,
                kernel::Wake::Quiet,
                None,
                running,
                || { unreachable!() }
            )
            .is_none()
    );
    assert_eq!(f.cycle.goal_state(f.decision.goal.id), Some(Goal::Held));
    untouched(&f.world, f.plan.spec.item);
    rows
}

#[test]
fn need() {
    let expected: &[(Slot, &[Row])] = &[
        (("S01", "urgent"), &[(1, 1, 6)]),
        (("S01", "forecast"), &[(1, 1, 6)]),
        (("S02", "natural"), &[(0, 0, 2)]),
        (("S02", "held"), &[(0, 0, 2), (0, 0, 2)]),
        (("S02", "held_interrupt"), &[(0, 0, 2), (0, 0, 2)]),
        (("S03", "protected_only"), &[(0, 0, 2)]),
        (("S03", "list_only"), &[(0, 0, 2)]),
    ];
    let result = verify_plan("space::need", expected, |group| {
        group.run(("S01", "urgent"), sufficient);
        group.run(("S01", "forecast"), forecast);
        group.run(("S02", "natural"), natural);
        group.run(("S02", "held"), || held_natural(false));
        group.run(("S02", "held_interrupt"), || held_natural(true));
        group.run(("S03", "protected_only"), || restricted(false));
        group.run(("S03", "list_only"), || restricted(true));
    });
    assert_eq!(result, Ok(()));
}

// 개시 제안과 확정 사이의 순서를 직접 제어하는 독립 합성 경계다.
struct Bench {
    plan: Plan,
    broker: Broker,
    control: Control,
    world: World,
    lease: Lease,
}

impl Bench {
    fn limited(purpose: Budget, task: Budget) -> Self {
        let mut cycle = Cycle::new(OUTCOME, total(), config());
        let decision = activate(&mut cycle, &head());
        let plan = select(&Catalog::reviewed(), &decision);
        assert_eq!(cycle.prepare(plan.spec), Ok(Action::Prepared));
        let (mut control, world) = environment(plan, purpose, task);
        let lease = control.grant(plan.body).unwrap();
        Self {
            plan,
            broker: Broker::default(),
            control,
            world,
            lease,
        }
    }

    fn new() -> Self {
        Self::limited(total(), total())
    }

    fn prepare(&mut self) -> Result<Action, Error> {
        self.broker.prepare(
            &mut self.control,
            self.plan.spec.key,
            self.plan.body,
            transfer(),
            Some(&self.lease),
        )
    }

    fn start(&mut self) -> Result<Action, Error> {
        let proposal = self
            .broker
            .propose_start(&self.control, self.plan.spec.key, &self.lease)?;
        self.broker
            .confirm_start(&mut self.control, &self.world, proposal)
    }

    fn started() -> Self {
        let mut b = Self::new();
        assert_eq!(b.prepare(), Ok(Action::Prepared));
        assert_eq!(b.start(), Ok(Action::Started));
        assert_eq!(b.row(), (0, 0, 2));
        b
    }

    fn effect(&mut self, stage: Stage) -> Result<(), Error> {
        self.broker.effect(
            &mut self.control,
            &mut self.world,
            self.plan.spec.key,
            &self.lease,
            stage,
        )
    }

    fn commit(&mut self) -> Result<Action, Error> {
        self.broker
            .confirm_reconciliation(&mut self.control, &self.world, self.plan.spec.key)
    }

    fn row(&self) -> Row {
        row(&self.broker, &self.world)
    }

    fn usage(&self) -> (Budget, Budget) {
        self.broker.purpose_usage(self.plan.body.task.purpose_id)
    }

    fn reboot(&mut self) {
        let epoch = self.control.epoch();
        let image = self.broker.snapshot();
        let restored = Broker::restore(image, &mut self.control).unwrap();
        assert_eq!(self.control.epoch().control_seq, epoch.control_seq + 1);
        assert_eq!(self.control.epoch().stop_generation, epoch.stop_generation);
        assert!(matches!(
            self.control.grant(self.plan.body),
            Err(Error::Stopped)
        ));
        assert!(matches!(
            self.broker
                .propose_start(&self.control, self.plan.spec.key, &self.lease),
            Err(Error::Unavailable)
        ));
        self.broker = restored;
        self.world.set_clock(Some(REBOOT));
    }

    fn settle(&mut self, finding: Finding, action: Action) -> Row {
        let key = self.plan.spec.key;
        let before = self.row();
        let usage = self.usage();
        assert_eq!(
            self.broker.reconcile(&self.control, &self.world, key),
            Ok(finding)
        );
        assert_eq!(self.row(), before);
        assert_eq!(self.usage(), usage);
        assert_eq!(self.commit(), Ok(action));
        assert_eq!(self.broker.finding(key), Some(finding));
        assert_eq!(self.broker.state(key), Some(action));
        let settled = self.row();
        assert_eq!((settled.0, settled.1), (before.0, before.1));
        let charged = self.usage();
        assert_eq!(self.commit(), Ok(action));
        assert_eq!(self.row(), settled);
        assert_eq!(self.usage(), charged);
        settled
    }

    fn renew(&mut self) {
        resume(&mut self.control, &self.broker);
        assert_eq!(self.prepare(), Err(Error::Stale));
        self.control
            .set_execution_window(REBOOT, Instant { boot_id: 2, ms: 80 })
            .unwrap();
        self.lease = self.control.grant(self.plan.body).unwrap();
    }

    fn replay(&mut self, state: Action) {
        let before = self.row();
        let usage = self.usage();
        assert_eq!(self.prepare(), Ok(state));
        assert_eq!(self.prepare(), Ok(state));
        assert_eq!(self.row(), before);
        assert_eq!(self.usage(), usage);
    }

    fn retry(&mut self) -> Result<Action, Error> {
        self.broker.retry(
            &mut self.control,
            self.plan.spec.key,
            transfer(),
            &self.lease,
        )
    }
}

fn reboot_cycle(cycle: &Cycle, blocks: &mem::BlockSnapshot) -> Cycle {
    restore_cycle(cycle, blocks, running())
}

fn restore_cycle(cycle: &Cycle, blocks: &mem::BlockSnapshot, state: ControlState) -> Cycle {
    let witness = cycle.checkpoint();
    let image = cycle.checkpoint();
    let restored =
        Cycle::restore_synthetic(image, &witness, REBOOT.boot_id, blocks, state).unwrap();
    assert_eq!(restored.used(), cycle.used());
    assert_eq!(restored.reserved(), cycle.reserved());
    restored
}

fn verified_charge(f: &Flow) -> Budget {
    let broker = f.gate.broker();
    let key = f.plan.spec.key;
    assert_eq!(broker.state(key), Some(Action::Verified));
    assert_eq!(broker.finding(key), Some(Finding::Verified));
    let (paid, held) = broker.purpose_usage(PURPOSE);
    assert_eq!((paid, held), (transfer(), Budget::default()));
    moved(&f.world, f.plan.spec.item);
    paid
}

fn reboot_move() -> Vec<Row> {
    let mut f = delivered(pending());
    let plan = f.plan;
    let before = row(f.gate.broker(), &f.world);
    let held = f.gate.broker().purpose_usage(PURPOSE);
    assert_eq!(held, (Budget::default(), transfer()));
    f.gate.recover(&mut f.control).unwrap();
    f.world.set_clock(Some(REBOOT));
    assert_eq!(row(f.gate.broker(), &f.world), before);
    assert_eq!(f.gate.broker().purpose_usage(PURPOSE), held);
    assert!(matches!(f.control.grant(plan.body), Err(Error::Stopped)));
    let mut stopped = restore_cycle(&f.cycle, &f.blocks, ControlState::Stopped);
    let status = f
        .gate
        .reconcile(&mut f.control, &f.world, plan.spec.key)
        .unwrap();
    assert_eq!(status.action_id, plan.input.action_id);
    assert_eq!(status.status, Action::Verified);
    let paid = verified_charge(&f);
    let settled = row(f.gate.broker(), &f.world);
    inspect_reboot(&f, &mut stopped, Some(paid));
    resume(&mut f.control, f.gate.broker());
    let old = plan.call(&f.reference, &f.lease);
    assert_eq!(
        f.gate.start(&mut f.control, &f.world, &old),
        Err(Error::Stale)
    );
    let fresh = f.control.grant(plan.body).unwrap();
    let reference = f
        .gate
        .catalog()
        .lookup(plan.audience, "cache.move.v1")
        .unwrap();
    let call = plan.call(&reference.reference, &fresh);
    assert_eq!(f.gate.prepare(&mut f.control, &call), Ok(status));
    let report = output(&f, status);
    f.gate
        .check_output(&mut f.control, &f.world, &call, &report)
        .unwrap();
    assert_eq!(f.gate.retry(&mut f.control, &call), Err(Error::Stale));
    // 같은 복구 자료에서 계량값을 뺀 병행 대조도 유지한다.
    let mut restored = reboot_cycle(&f.cycle, &f.blocks);
    inspect_reboot(&f, &mut restored, None);
    for cycle in [&mut stopped, &mut restored] {
        assert_eq!(
            cycle.recover_control(running(), &f.blocks),
            Err(Error::Unknown)
        );
        assert_eq!(cycle.goal_state(plan.body.task.goal_id), Some(Goal::Held));
    }
    assert_eq!(verified_charge(&f), paid);
    let after = row(f.gate.broker(), &f.world);
    assert_eq!(after, settled);
    vec![before, after]
}

fn inspect_reboot(f: &Flow, restored: &mut Cycle, measured: Option<Budget>) {
    let plan = f.plan;
    let key = plan.spec.key;
    let used = restored.used();
    let reserved = restored.reserved();
    assert_eq!(reserved, transfer());
    assert_eq!(
        restored.reconcile_after_reboot(key, REBOOT, &f.blocks, false, |_| unreachable!()),
        Err(Error::Denied)
    );
    assert_eq!(restored.used(), used);
    assert_eq!(restored.reserved(), reserved);
    let mut reads = 0;
    let action = restored.reconcile_after_reboot(key, REBOOT, &f.blocks, true, |spec| {
        reads += 1;
        assert_eq!(spec, plan.spec);
        assert_eq!(f.gate.broker().state(spec.key), Some(Action::Verified));
        Ok(proof(
            plan,
            &f.world,
            REBOOT,
            Some(COPY_END),
            Some(REMOVE_END),
            measured,
        ))
    });
    // 제품 공백: 중개기의 이전 부팅 검증을 복구 주기가 이어받지 못한다.
    assert_eq!((action, reads), (Ok(Action::Review), 1));
    assert_eq!(
        restored.goal_state(plan.body.task.goal_id),
        Some(Goal::Held)
    );
    let charged = restored.used();
    assert_eq!(
        charged,
        Budget {
            observations: used.observations + 3,
            ..used
        }
    );
    assert_eq!(
        restored.reconcile_after_reboot(key, REBOOT, &f.blocks, true, |_| unreachable!()),
        Err(Error::Unknown)
    );
    assert_eq!(restored.used(), charged);
    assert_eq!(restored.reserved(), reserved);
}

fn attempt_snapshot(f: &mut Flow) -> (Row, Budget) {
    let paid = verified_charge(f);
    assert_eq!(f.cycle.prepare(f.plan.spec), Ok(Action::Verified));
    let used = f.cycle.used();
    assert_eq!(used.read_bytes, paid.read_bytes);
    assert_eq!(used.write_bytes, paid.write_bytes);
    assert_eq!(f.cycle.reserved(), Budget::default());
    (row(f.gate.broker(), &f.world), used)
}

fn delayed_goal() -> Vec<Row> {
    let mut f = delivered(pending());
    let plan = f.plan;
    let goal = plan.body.task.goal_id;
    assert_eq!(goal, f.decision.goal.id);
    assert_eq!(f.cycle.goal_state(goal), Some(Goal::Active));
    let req = request(2, at(23));
    f.world.set_clock(Some(req.now));
    let delayed = f
        .cycle
        .evaluate(req, &f.blocks, running, || {
            Ok(pair(
                40,
                req.now,
                FLOOR,
                f.world.observe().protected_unchanged,
            ))
        })
        .unwrap();
    assert_eq!(delayed.goal.id, f.decision.goal.id);
    assert_eq!(delayed.reason, Some(Error::Unknown));
    assert_eq!(delayed.goal.state, Goal::Held);
    assert_eq!(f.cycle.goal_state(goal), Some(Goal::Held));
    assert_eq!(f.cycle.prepare(plan.spec), Ok(Action::Checking));
    let unresolved = f.cycle.clone();
    let (status, action) = reconcile_flow(&mut f);
    assert_eq!(
        (status.status, action),
        (Action::Verified, Action::Verified)
    );
    assert_eq!(f.cycle.goal_state(goal), Some(Goal::Held));
    // 같은 계획에서 대조 지연만 뺀 정상 회차는 양성 대조군이다.
    let mut normal = verified();
    assert_eq!(normal.plan.spec, plan.spec);
    assert_eq!(normal.plan.body, plan.body);
    assert_eq!(normal.plan.input, plan.input);
    assert_eq!(normal.plan.deadline, plan.deadline);
    for flow in [&mut normal, &mut f] {
        assert_eq!(flow.cycle.recover_control(running(), &flow.blocks), Ok(()));
        flow.world.set_clock(Some(flow.plan.deadline));
    }
    assert_eq!(normal.cycle.goal_state(goal), Some(Goal::Active));
    assert_eq!(f.cycle.goal_state(goal), Some(Goal::Held));
    let (normal_row, used) = attempt_snapshot(&mut normal);
    let mut corrected = normal.cycle.clone();
    assert_eq!(
        benefit_at(&mut normal, plan.deadline, FLOOR),
        (Ok(Goal::Satisfied), 1)
    );
    assert_eq!(normal.cycle.goal_state(goal), Some(Goal::Satisfied));
    let charged = Budget {
        observations: used.observations + 2,
        ..used
    };
    assert_eq!(attempt_snapshot(&mut normal), (normal_row, charged));
    assert_eq!(
        benefit_at(&mut normal, plan.deadline, FLOOR),
        (Ok(Goal::Satisfied), 0)
    );
    assert_eq!(attempt_snapshot(&mut normal), (normal_row, charged));

    let (settled, used) = attempt_snapshot(&mut f);
    let count = f.cycle.observed_count();
    let held_cycle = f.cycle.clone();
    // 기한 재심 거부는 종결 시도와 분리한다.
    let mut review_cycle = held_cycle.clone();
    let review = request(3, plan.deadline);
    assert_eq!(
        review_cycle.review_held(review, &f.blocks, running, || unreachable!()),
        Err(Error::Denied)
    );
    assert_eq!(review_cycle.observed_count(), count);
    let held = review_cycle.goal_state(goal).unwrap();
    assert_eq!(held, Goal::Held);
    assert!(review_cycle == held_cycle);
    // 전이 규칙만 병행 확인하며 실제 주기의 원자적 종결로 세지 않는다.
    let reason = HeldClosure::ReconciledVerifiedSuccess;
    assert_eq!(
        held.apply(GoalEvent::CloseHeld(reason)),
        Some(GoalChange::AtomicViaActive {
            reason,
            end: Goal::Satisfied,
        })
    );
    assert_eq!(Goal::Active.apply(GoalEvent::CloseHeld(reason)), None);

    let (observed, reads) = benefit_at(&mut f, plan.deadline, FLOOR);
    assert_eq!((observed, reads), (Ok(Goal::Satisfied), 1), "S04_CLOSE");
    assert_eq!(f.cycle.goal_state(delayed.goal.id), Some(Goal::Satisfied));
    assert_eq!(f.cycle.observed_count(), count + 2);
    assert_eq!(used.evaluations, 2);
    let charged = Budget {
        observations: used.observations + 2,
        ..used
    };
    assert_eq!(attempt_snapshot(&mut f), (settled, charged));
    let closed = f.cycle.clone();
    assert_eq!(
        benefit_at(&mut f, plan.deadline, FLOOR),
        (Ok(Goal::Satisfied), 0)
    );
    assert_eq!(f.cycle.goal_state(goal), Some(Goal::Satisfied));
    assert_eq!(f.cycle.observed_count(), count + 2);
    assert!(f.cycle == closed);
    let after = attempt_snapshot(&mut f);
    assert_eq!(after, (settled, charged));

    // 검증 뒤 원래 근거의 정정으로 생긴 보류는 대조 지연과 다르다.
    let original = normal.decision.evidence[0];
    let replacement = sample(70, at(25), Fact::FreeBytes(6 * GIB));
    corrected
        .correct_basis(
            plan.spec.key,
            original,
            replacement,
            &normal.blocks,
            running(),
        )
        .unwrap();
    assert_eq!(corrected.goal_state(goal), Some(Goal::Held));
    assert_eq!(corrected.prepare(plan.spec), Ok(Action::Verified));

    // 각 대조군은 실측 전에 거부되어야 한다.
    let deadline = plan.deadline;
    let other_boot = Instant {
        boot_id: REBOOT.boot_id,
        ..deadline
    };
    for (base, now, state, error) in [
        (&unresolved, deadline, running(), Error::Denied),
        (&corrected, deadline, running(), Error::Denied),
        (&held_cycle, deadline, ControlState::Stopped, Error::Stopped),
        (&held_cycle, at(deadline.ms - 1), running(), Error::Stale),
        (&held_cycle, at(deadline.ms + 1), running(), Error::Stale),
        (&held_cycle, other_boot, running(), Error::Stale),
    ] {
        let mut cycle = base.clone();
        let mut reads = 0;
        let result = cycle.assess_benefit(
            plan.spec.key,
            now,
            &f.blocks,
            || state,
            || {
                reads += 1;
                Ok(pair(90, now, FLOOR, f.world.observe().protected_unchanged))
            },
        );
        assert_eq!((result, reads), (Err(error), 0));
        assert_eq!(cycle.goal_state(goal), Some(Goal::Held));
        assert_eq!(cycle.used(), base.used());
        assert_eq!(cycle.reserved(), base.reserved());
        assert_eq!(cycle.observed_count(), base.observed_count());
        if state == running() {
            assert!(cycle == *base);
        }
    }

    // 실측 비용은 남아도 부적합한 표본으로는 종결할 수 없다.
    let intact = f.world.observe().protected_unchanged;
    let mut expired = pair(90, deadline, FLOOR, intact);
    expired[1].delivery.body.valid_until = at(deadline.ms - 1);
    let mut dependent = pair(90, deadline, FLOOR, intact);
    dependent[0].provenance.fault_domain = sample(10, at(15), Fact::FreeBytes(3 * GIB))
        .provenance
        .fault_domain;
    for samples in [
        expired,
        pair(90, deadline, FLOOR, false),
        pair(90, at(deadline.ms - 1), FLOOR, intact),
        dependent,
    ] {
        let mut cycle = held_cycle.clone();
        let mut reads = 0;
        let result = cycle.assess_benefit(plan.spec.key, deadline, &f.blocks, running, || {
            reads += 1;
            Ok(samples)
        });
        assert_eq!((result, reads), (Err(Error::Denied), 1));
        assert_eq!(cycle.goal_state(goal), Some(Goal::Held));
        assert_eq!(cycle.prepare(plan.spec), Ok(Action::Verified));
        assert_eq!(cycle.observed_count(), count);
        assert_eq!(cycle.used(), charged);
        assert_eq!(cycle.reserved(), Budget::default());
    }
    vec![after.0]
}

fn post_only() -> Vec<Row> {
    let mut f = verified();
    let before = attempt_snapshot(&mut f);
    let count = f.cycle.observed_count();
    let late = at(61);
    assert!(late.ms > f.plan.deadline.ms);
    f.world.set_clock(Some(late));
    // 기한 뒤의 표본은 읽기 전에 거부하고 검증된 행동은 유지한다.
    assert_eq!(benefit_at(&mut f, late, FLOOR), (Err(Error::Stale), 0));
    assert_eq!(f.cycle.observed_count(), count);
    assert_eq!(f.cycle.goal_state(f.decision.goal.id), Some(Goal::Active));
    let after = attempt_snapshot(&mut f);
    assert_eq!(after, before);
    vec![after.0]
}

#[derive(Clone, Copy)]
enum Fence {
    Stop,
    Invalidate,
    Policy,
}

fn change(control: &mut Control, fence: Fence) -> Error {
    let before = control.epoch();
    let error = match fence {
        Fence::Stop => {
            control.stop().unwrap();
            assert_eq!(control.epoch().stop_generation, before.stop_generation + 1);
            Error::Stopped
        }
        Fence::Invalidate => {
            control.invalidate().unwrap();
            Error::Stale
        }
        Fence::Policy => {
            control.set_policy_version(2).unwrap();
            Error::Stale
        }
    };
    assert_eq!(control.epoch().control_seq, before.control_seq + 1);
    error
}

fn ordering(fence: Fence) -> Vec<Row> {
    let cases = [
        (Finding::Cancelled, Action::Cancelled),
        (Finding::NotRun, Action::NotRun),
        (Finding::Partial, Action::Review),
        (Finding::Verified, Action::Verified),
    ];
    let mut rows = Vec::new();
    for (depth, (finding, state)) in cases.into_iter().enumerate() {
        let mut b = Bench::new();
        assert_eq!(b.prepare(), Ok(Action::Prepared));
        let proposal = b
            .broker
            .propose_start(&b.control, b.plan.spec.key, &b.lease)
            .unwrap();
        let error = if depth == 0 {
            let error = change(&mut b.control, fence);
            assert_eq!(
                b.broker.confirm_start(&mut b.control, &b.world, proposal),
                Err(error)
            );
            assert_eq!(b.broker.state(b.plan.spec.key), Some(Action::Prepared));
            error
        } else {
            assert_eq!(
                b.broker.confirm_start(&mut b.control, &b.world, proposal),
                Ok(Action::Started)
            );
            if depth >= 2 {
                b.effect(Stage::Copy).unwrap();
            }
            if depth == 3 {
                b.effect(Stage::Remove).unwrap();
            }
            change(&mut b.control, fence)
        };
        let at_fence = b.row();
        assert_eq!(b.effect(Stage::Copy), Err(error));
        assert_eq!(b.effect(Stage::Remove), Err(error));
        assert_eq!(b.row(), at_fence);
        if matches!(fence, Fence::Stop) {
            let stopped = b.control.epoch();
            b.control.stop().unwrap();
            assert_eq!(
                b.control.epoch().stop_generation,
                stopped.stop_generation + 1
            );
        }
        b.reboot();
        assert_eq!(b.row(), at_fence);
        assert_eq!(b.effect(Stage::Copy), Err(Error::Stopped));
        rows.push(b.settle(finding, state));
    }
    rows
}

fn stopped_wakes() -> Vec<Row> {
    let mut f = pending();
    f.control.stop().unwrap();
    let used = f.cycle.used();
    let wake = f.cycle.tick(
        request(2, at(13)),
        &f.blocks,
        kernel::Wake::RelatedEvent,
        None,
        || ControlState::Stopped,
        || unreachable!(),
    );
    assert_eq!(wake, Some(Err(Error::Stopped)));
    let mut restored = reboot_cycle(&f.cycle, &f.blocks);
    f.gate.recover(&mut f.control).unwrap();
    for event in [
        kernel::Wake::RelatedEvent,
        kernel::Wake::Approval,
        kernel::Wake::BudgetRenewal,
        kernel::Wake::Quiet,
    ] {
        assert_eq!(
            restored.tick(
                request(3, REBOOT),
                &f.blocks,
                event,
                Some(REBOOT),
                running,
                || { unreachable!() }
            ),
            Some(Err(Error::Stopped))
        );
    }
    assert_eq!(restored.used(), used);
    assert!(matches!(f.control.grant(f.plan.body), Err(Error::Stopped)));
    let confirmation = f.control.confirm_resume().unwrap();
    let request = ResumeRequest {
        id: 91,
        version: Some(1),
        expected: f.control.epoch(),
        confirmation: Some(&confirmation),
    };
    assert_eq!(
        f.control.resume(f.gate.broker(), true, request),
        Err(Error::Denied)
    );
    let status = f
        .gate
        .reconcile(&mut f.control, &f.world, f.plan.spec.key)
        .unwrap();
    assert_eq!(status.status, Action::Cancelled);
    f.control.fail_next_resume_audit();
    assert_eq!(
        f.control.resume(f.gate.broker(), true, request),
        Err(Error::Unavailable)
    );
    assert!(matches!(f.control.grant(f.plan.body), Err(Error::Stopped)));
    f.control.resume(f.gate.broker(), true, request).unwrap();
    restored.recover_control(running(), &f.blocks).unwrap();
    assert_eq!(restored.prepare(f.plan.spec), Ok(Action::Cancelled));
    untouched(&f.world, f.plan.spec.item);
    vec![row(f.gate.broker(), &f.world)]
}

fn unreadable(version: Option<u16>) -> Vec<Row> {
    let mut b = Bench::started();
    b.effect(Stage::Copy).unwrap();
    let before = b.row();
    let held = b.usage();
    let image = b.broker.snapshot();
    b.control.set_stored_control_version(version);
    assert!(matches!(
        Broker::restore(image.clone(), &mut b.control),
        Err(Error::Unavailable)
    ));
    assert_eq!(b.effect(Stage::Remove), Err(Error::Unavailable));
    assert_eq!(b.commit(), Err(Error::Unavailable));
    assert_eq!(
        b.broker.reconcile(&b.control, &b.world, b.plan.spec.key),
        Ok(Finding::Partial)
    );
    assert_eq!(b.row(), before);
    assert_eq!(b.usage(), held);
    b.control.set_stored_control_version(Some(2));
    assert!(matches!(
        b.control.grant(b.plan.body),
        Err(Error::Unavailable)
    ));
    b.broker = Broker::restore(image, &mut b.control).unwrap();
    assert!(matches!(b.control.grant(b.plan.body), Err(Error::Stopped)));
    vec![before, b.settle(Finding::Partial, Action::Review)]
}

fn correction(after_copy: bool) -> Vec<Row> {
    let mut f = if after_copy {
        copied(pending())
    } else {
        pending()
    };
    let original = f.decision.evidence[0];
    let replacement = sample(70, at(19), Fact::FreeBytes(6 * GIB));
    let replacement_key = replacement.delivery.body.key;
    f.cycle
        .correct_basis(f.plan.spec.key, original, replacement, &f.blocks, running())
        .unwrap();
    assert_eq!(f.cycle.corrected_basis(original), Some(replacement_key));
    assert_eq!(f.cycle.goal_state(f.decision.goal.id), Some(Goal::Held));
    let prior = row(f.gate.broker(), &f.world);
    f.control.invalidate().unwrap();
    let call = f.plan.call(&f.reference, &f.lease);
    if after_copy {
        assert_eq!(
            f.cycle.continue_after_copy(
                f.plan.spec.key,
                &f.blocks,
                running,
                |_| unreachable!(),
                |_| unreachable!(),
            ),
            Err(Error::Stale)
        );
        assert_eq!(
            f.gate
                .effect(&mut f.control, &mut f.world, &call, Stage::Remove),
            Err(Error::Stale)
        );
    } else {
        assert_eq!(
            f.cycle.start_copy(
                f.plan.spec.key,
                &f.blocks,
                running,
                || unreachable!(),
                |_| unreachable!(),
            ),
            Err(Error::Stale)
        );
        assert_eq!(
            f.gate.start(&mut f.control, &f.world, &call),
            Err(Error::Stale)
        );
    }
    assert_eq!(row(f.gate.broker(), &f.world), prior);
    let status = f
        .gate
        .reconcile(&mut f.control, &f.world, f.plan.spec.key)
        .unwrap();
    if after_copy {
        assert_eq!(status.status, Action::Review);
        assert_eq!(
            f.gate.broker().finding(f.plan.spec.key),
            Some(Finding::Partial)
        );
    } else {
        assert_eq!(status.status, Action::Cancelled);
        untouched(&f.world, f.plan.spec.item);
    }
    vec![row(f.gate.broker(), &f.world)]
}

fn frozen(b: &mut Bench, finding: Finding, state: Action) -> Row {
    b.reboot();
    let result = b.settle(finding, state);
    b.renew();
    b.replay(state);
    if state != Action::NotRun {
        assert_eq!(b.retry(), Err(Error::Stale));
    }
    assert_eq!(b.effect(Stage::Copy), Err(Error::Denied));
    assert_eq!(b.effect(Stage::Remove), Err(Error::Denied));
    assert_eq!(b.row(), result);
    result
}

// 시작 전 표본은 개시 후에는 시계 역행이기도 하다.
fn timing(stage: Stage, durable: bool) -> Vec<Row> {
    let samples = [
        (Some(at(14)), Err(Error::Unknown), Err(Error::Unknown)),
        (Some(at(15)), Ok(()), Ok(())),
        (Some(at(59)), Ok(()), Ok(())),
        (Some(at(60)), Err(Error::Stale), Err(Error::Partial)),
        (None, Err(Error::Unknown), Err(Error::Unknown)),
        (Some(REBOOT), Err(Error::Stale), Err(Error::Unknown)),
        (Some(at(61)), Err(Error::Stale), Err(Error::Partial)),
    ];
    let mut rows = Vec::new();
    for (sample, call_result, durable_result) in samples {
        let mut b = Bench::started();
        if stage == Stage::Remove {
            b.effect(Stage::Copy).unwrap();
        }
        let before = b.row();
        let expected = if durable {
            b.world.complete_next_at(sample);
            durable_result
        } else {
            b.world.set_clock(sample);
            call_result
        };
        let result = b.effect(stage);
        assert_eq!(result, expected);
        let actual = b.row();
        let (finding, action) = match (result, durable, stage) {
            (Ok(()), _, _) => {
                if stage == Stage::Copy {
                    b.effect(Stage::Remove).unwrap();
                }
                moved(&b.world, b.plan.spec.item);
                (Finding::Verified, Action::Verified)
            }
            (Err(_), false, Stage::Copy) => {
                assert_eq!(actual, before);
                untouched(&b.world, b.plan.spec.item);
                (Finding::NotRun, Action::NotRun)
            }
            (Err(_), false, Stage::Remove) => {
                assert_eq!(actual, before);
                assert_eq!(b.world.observe().source, Some(b.plan.spec.item));
                assert_eq!(b.world.observe().destination, Some(b.plan.spec.item));
                (Finding::Partial, Action::Review)
            }
            (Err(error), true, _) => {
                assert_eq!(actual.2, before.2);
                if stage == Stage::Copy {
                    assert_eq!((actual.0, actual.1), (1, 0));
                    assert_eq!(b.world.observe().source, Some(b.plan.spec.item));
                    assert_eq!(b.world.observe().destination, Some(b.plan.spec.item));
                    assert!(b.effect(Stage::Remove).is_err());
                    assert_eq!(b.row(), actual);
                } else {
                    moved(&b.world, b.plan.spec.item);
                }
                let finding = match error {
                    Error::Partial => Finding::Partial,
                    Error::Unknown => Finding::Unknown,
                    _ => unreachable!(),
                };
                (finding, Action::Review)
            }
        };
        rows.push(frozen(&mut b, finding, action));
    }
    rows
}

fn sync_loss(stage: Stage) -> Vec<Row> {
    let mut b = Bench::started();
    if stage == Stage::Remove {
        b.effect(Stage::Copy).unwrap();
    }
    b.world.fail_next_sync();
    assert_eq!(b.effect(stage), Err(Error::Unknown));
    if stage == Stage::Copy {
        assert_eq!(b.effect(Stage::Remove), Err(Error::Unknown));
        assert_eq!(b.world.observe().source, Some(b.plan.spec.item));
        assert_eq!(b.world.observe().destination, Some(b.plan.spec.item));
    } else {
        moved(&b.world, b.plan.spec.item);
    }
    vec![frozen(&mut b, Finding::Unknown, Action::Review)]
}

fn unsupported_sync() -> Vec<Row> {
    let mut b = Bench::new();
    assert_eq!(b.prepare(), Ok(Action::Prepared));
    b.world.set_effect_preconditions(true, false, true);
    assert_eq!(b.start(), Ok(Action::Cancelled));
    assert_eq!(b.effect(Stage::Copy), Err(Error::Stale));
    untouched(&b.world, b.plan.spec.item);
    assert_eq!(b.usage(), (Budget::default(), Budget::default()));
    vec![b.row()]
}

fn absent_both() -> Vec<Row> {
    let mut b = Bench::started();
    b.effect(Stage::Copy).unwrap();
    b.effect(Stage::Remove).unwrap();
    b.world.replace_destination_item(None);
    let seen = b.world.observe();
    assert_eq!((seen.source, seen.destination), (None, None));
    vec![frozen(&mut b, Finding::Unknown, Action::Review)]
}

fn prepare_loss() -> Vec<Row> {
    let mut b = Bench::new();
    b.control.fail_record_at(1);
    assert_eq!(b.prepare(), Err(Error::Unavailable));
    assert_eq!(b.broker.state(b.plan.spec.key), None);
    assert_eq!(b.start(), Err(Error::Denied));
    assert_eq!(b.effect(Stage::Copy), Err(Error::Denied));
    assert_eq!(b.usage(), (Budget::default(), Budget::default()));
    b.reboot();
    assert_eq!(b.broker.state(b.plan.spec.key), None);
    untouched(&b.world, b.plan.spec.item);
    vec![b.row()]
}

fn prepared_cut() -> Vec<Row> {
    let mut b = Bench::new();
    assert_eq!(b.prepare(), Ok(Action::Prepared));
    b.replay(Action::Prepared);
    let before = b.row();
    b.reboot();
    assert_eq!(b.usage(), (Budget::default(), transfer()));
    let after = b.settle(Finding::Cancelled, Action::Cancelled);
    assert_eq!(b.usage(), (Budget::default(), Budget::default()));
    b.renew();
    b.replay(Action::Cancelled);
    assert_eq!(b.retry(), Err(Error::Stale));
    untouched(&b.world, b.plan.spec.item);
    vec![before, after]
}

fn explicit_retry(exhaust: bool) -> Vec<Row> {
    let mut b = Bench::started();
    b.replay(Action::Started);
    let held = b.usage();
    b.reboot();
    assert_eq!(b.usage(), held);
    let first = b.settle(Finding::NotRun, Action::NotRun);
    assert_eq!(b.usage(), (Budget::default(), Budget::default()));
    assert_eq!(b.retry(), Err(Error::Stopped));
    b.renew();
    b.replay(Action::NotRun);
    assert_eq!(b.retry(), Ok(Action::Prepared));
    assert_eq!(b.usage(), (retry_charge(), transfer()));
    b.replay(Action::Prepared);
    assert_eq!(b.retry(), Err(Error::Stale));
    let reserved = b.row();
    assert_eq!(b.start(), Ok(Action::Started));
    if exhaust {
        let second = b.settle(Finding::NotRun, Action::NotRun);
        assert_eq!(b.usage(), (retry_charge(), Budget::default()));
        b.reboot();
        assert_eq!(b.usage(), (retry_charge(), Budget::default()));
        b.renew();
        b.replay(Action::NotRun);
        assert_eq!(b.retry(), Err(Error::Budget));
        assert_eq!(b.row(), second);
        untouched(&b.world, b.plan.spec.item);
        vec![first, reserved, second]
    } else {
        b.effect(Stage::Copy).unwrap();
        b.effect(Stage::Remove).unwrap();
        let last = b.settle(Finding::Verified, Action::Verified);
        assert_eq!(
            b.usage(),
            (
                transfer().checked_add(retry_charge()).unwrap(),
                Budget::default()
            )
        );
        b.replay(Action::Verified);
        assert_eq!(b.retry(), Err(Error::Stale));
        moved(&b.world, b.plan.spec.item);
        vec![first, reserved, last]
    }
}

#[test]
fn cut() {
    let expected: &[(Slot, &[Row])] = &[
        (("S04", "reboot_before_record"), &[(1, 1, 4), (1, 1, 6)]),
        (("S04", "held_delayed"), &[(1, 1, 6)]),
        (("S04", "post_only"), &[(1, 1, 6)]),
        (
            ("S05", "stop_order"),
            &[(0, 0, 2), (0, 0, 4), (1, 0, 5), (1, 1, 6)],
        ),
        (
            ("S05", "invalidate_order"),
            &[(0, 0, 2), (0, 0, 4), (1, 0, 5), (1, 1, 6)],
        ),
        (("S05", "stopped_wakes"), &[(0, 0, 2)]),
        (("S05", "missing_control"), &[(1, 0, 3), (1, 0, 5)]),
        (("S05", "old_control"), &[(1, 0, 3), (1, 0, 5)]),
        (("S05", "correct_before_copy"), &[(0, 0, 2)]),
        (("S05", "correct_after_copy"), &[(1, 0, 5)]),
        (
            ("S06", "copy_call"),
            &[
                (0, 0, 4),
                (1, 1, 6),
                (1, 1, 6),
                (0, 0, 4),
                (0, 0, 4),
                (0, 0, 4),
                (0, 0, 4),
            ],
        ),
        (
            ("S06", "copy_durable"),
            &[
                (1, 0, 4),
                (1, 1, 6),
                (1, 1, 6),
                (1, 0, 4),
                (1, 0, 4),
                (1, 0, 4),
                (1, 0, 4),
            ],
        ),
        (
            ("S06", "remove_call"),
            &[
                (1, 0, 5),
                (1, 1, 6),
                (1, 1, 6),
                (1, 0, 5),
                (1, 0, 5),
                (1, 0, 5),
                (1, 0, 5),
            ],
        ),
        (
            ("S06", "remove_durable"),
            &[
                (1, 1, 5),
                (1, 1, 6),
                (1, 1, 6),
                (1, 1, 5),
                (1, 1, 5),
                (1, 1, 5),
                (1, 1, 5),
            ],
        ),
        (("S06", "copy_sync_loss"), &[(1, 0, 4)]),
        (("S06", "remove_sync_loss"), &[(1, 1, 5)]),
        (("S06", "unsupported_sync"), &[(0, 0, 2)]),
        (("S06", "absent_both"), &[(1, 1, 6)]),
        (("S07", "prepare_failure"), &[(0, 0, 0)]),
        (("S07", "prepared_cut"), &[(0, 0, 1), (0, 0, 2)]),
        (
            ("S07", "started_cut_retry"),
            &[(0, 0, 4), (0, 0, 5), (1, 1, 10)],
        ),
    ];
    let result = verify_plan("space::cut", expected, |group| {
        group.run(("S04", "reboot_before_record"), reboot_move);
        group.run(("S04", "held_delayed"), delayed_goal);
        group.run(("S04", "post_only"), post_only);
        group.run(("S05", "stop_order"), || ordering(Fence::Stop));
        group.run(("S05", "invalidate_order"), || ordering(Fence::Invalidate));
        group.run(("S05", "stopped_wakes"), stopped_wakes);
        group.run(("S05", "missing_control"), || unreadable(None));
        group.run(("S05", "old_control"), || unreadable(Some(1)));
        group.run(("S05", "correct_before_copy"), || correction(false));
        group.run(("S05", "correct_after_copy"), || correction(true));
        group.run(("S06", "copy_call"), || timing(Stage::Copy, false));
        group.run(("S06", "copy_durable"), || timing(Stage::Copy, true));
        group.run(("S06", "remove_call"), || timing(Stage::Remove, false));
        group.run(("S06", "remove_durable"), || timing(Stage::Remove, true));
        group.run(("S06", "copy_sync_loss"), || sync_loss(Stage::Copy));
        group.run(("S06", "remove_sync_loss"), || sync_loss(Stage::Remove));
        group.run(("S06", "unsupported_sync"), unsupported_sync);
        group.run(("S06", "absent_both"), absent_both);
        group.run(("S07", "prepare_failure"), prepare_loss);
        group.run(("S07", "prepared_cut"), prepared_cut);
        group.run(("S07", "started_cut_retry"), || explicit_retry(false));
    });
    assert_eq!(result, Ok(()));
}

fn duplicate() -> Vec<Row> {
    let mut f = pending();
    let used = f.cycle.used();
    let replay = f
        .cycle
        .evaluate(request(1, at(10)), &f.blocks, running, || unreachable!())
        .unwrap();
    assert_eq!(replay, f.decision);
    assert_eq!(f.cycle.used(), used);
    let next = request(2, at(12));
    let merged = f
        .cycle
        .evaluate(next, &f.blocks, running, || {
            let mut redelivered = pair(1, at(10), 3 * GIB, true);
            for input in &mut redelivered {
                input.delivery.receipt.received_at = next.now;
                input.delivery.receipt.delivery_id += 100;
            }
            Ok(redelivered)
        })
        .unwrap();
    assert_eq!(merged.goal, replay.goal);
    assert_eq!(merged.evidence, replay.evidence);
    assert_eq!(merged.event, None);
    assert_eq!(f.cycle.observed_count(), 2);
    assert_eq!(f.cycle.used().evaluations, 2);
    assert_eq!(f.cycle.prepare(f.plan.spec), Ok(Action::Prepared));
    let first = row(f.gate.broker(), &f.world);
    let reserved = f.gate.broker().purpose_usage(PURPOSE);
    let grant = f.control.grant(f.plan.body).unwrap();
    let reference = f
        .gate
        .catalog()
        .lookup(f.plan.audience, "cache.move.v1")
        .unwrap();
    let repeated = f.plan.call(&reference.reference, &grant);
    assert_eq!(
        f.gate.prepare(&mut f.control, &repeated).unwrap().status,
        Action::Prepared
    );
    assert_eq!(f.gate.broker().purpose_usage(PURPOSE), reserved);
    assert_eq!(row(f.gate.broker(), &f.world), first);
    let mut f = delivered(f);
    let (status, action) = reconcile_flow(&mut f);
    assert_eq!(action, Action::Verified);
    let before = row(f.gate.broker(), &f.world);
    assert_eq!(f.gate.prepare(&mut f.control, &repeated), Ok(status));
    assert_eq!(f.gate.retry(&mut f.control, &repeated), Err(Error::Stale));
    assert_eq!(row(f.gate.broker(), &f.world), before);
    assert_eq!(benefit(&mut f, FLOOR), Ok(Goal::Satisfied));
    moved(&f.world, f.plan.spec.item);
    vec![first, before]
}

fn competing_starts() -> Vec<Row> {
    let mut b = Bench::new();
    assert_eq!(b.prepare(), Ok(Action::Prepared));
    let key = b.plan.spec.key;
    let first = b.broker.propose_start(&b.control, key, &b.lease).unwrap();
    let second = b.broker.propose_start(&b.control, key, &b.lease).unwrap();
    assert_eq!(
        b.broker.confirm_start(&mut b.control, &b.world, first),
        Ok(Action::Started)
    );
    assert_eq!(
        b.broker.confirm_start(&mut b.control, &b.world, second),
        Err(Error::Stale)
    );
    b.effect(Stage::Copy).unwrap();
    assert_eq!(b.effect(Stage::Copy), Err(Error::Stale));
    b.effect(Stage::Remove).unwrap();
    assert_eq!(b.effect(Stage::Remove), Err(Error::Stale));
    moved(&b.world, b.plan.spec.item);
    vec![b.settle(Finding::Verified, Action::Verified)]
}

fn conflicts() -> Vec<Row> {
    let mut f = pending();
    let original = f.plan;
    let before = row(f.gate.broker(), &f.world);
    let usage = f.gate.broker().purpose_usage(PURPOSE);
    let mut changed = original;
    changed.body.destination.id = 33;
    changed.audience.destination = changed.body.destination.id;
    changed.input.to = changed.body.destination.id;
    changed.spec.to = changed.input.to;
    assert_eq!(f.cycle.prepare(changed.spec), Err(Error::KeyConflict));
    let grant = f.control.grant(changed.body).unwrap();
    let capability = f
        .gate
        .catalog()
        .lookup(changed.audience, "cache.move.v1")
        .unwrap();
    let call = changed.call(&capability.reference, &grant);
    assert_eq!(
        f.gate.prepare(&mut f.control, &call),
        Err(Error::KeyConflict)
    );
    changed.spec.key += 1;
    changed.input.action_id += 1;
    assert_eq!(f.cycle.prepare(changed.spec), Err(Error::KeyConflict));
    let overlap = changed.call(&capability.reference, &grant);
    assert_eq!(
        f.gate.prepare(&mut f.control, &overlap),
        Err(Error::Unknown)
    );
    assert_eq!(f.gate.broker().state(changed.spec.key), None);
    let mut other = original;
    other.input.action_id += 2;
    other.spec.key += 2;
    other.input.item_id = 52;
    other.body.item.target.id = 52;
    other.body.item.content_id = 811;
    other.spec.item = other.body.item;
    let grant = f.control.grant(other.body).unwrap();
    let second = other.call(&f.reference, &grant);
    assert_eq!(f.gate.prepare(&mut f.control, &second), Err(Error::Budget));
    assert_eq!(f.gate.broker().state(other.spec.key), None);
    assert_eq!(f.gate.broker().purpose_usage(PURPOSE), usage);
    assert_eq!(row(f.gate.broker(), &f.world), before);
    untouched(&f.world, original.spec.item);
    vec![row(f.gate.broker(), &f.world)]
}

fn observation_conflict() -> Vec<Row> {
    let mut f = pending();
    let req = request(2, at(12));
    let conflicting = pair(1, at(10), 6 * GIB, true);
    assert_eq!(
        f.cycle
            .evaluate(req, &f.blocks, running, || Ok(conflicting)),
        Err(Error::KeyConflict)
    );
    assert_eq!(f.cycle.observed_count(), 1);
    assert_eq!(f.cycle.goal_state(f.decision.goal.id), Some(Goal::Held));
    assert_eq!(
        f.cycle
            .evaluate(request(1, at(10)), &f.blocks, running, || unreachable!()),
        Err(Error::Stale)
    );
    assert_eq!(
        f.cycle.start_copy(
            f.plan.spec.key,
            &f.blocks,
            running,
            || unreachable!(),
            |_| unreachable!(),
        ),
        Err(Error::Stale)
    );
    no_change(&mut f, Goal::Held)
}

#[derive(Clone, Copy)]
enum Guard {
    Exclusive,
    Parent,
    Destination,
    Deadline,
    Need,
    Sync,
}

fn guard_matrix(after_copy: bool) -> Vec<Row> {
    let mut rows = Vec::new();
    for guard in [
        Guard::Exclusive,
        Guard::Parent,
        Guard::Destination,
        Guard::Deadline,
        Guard::Need,
        Guard::Sync,
    ] {
        let mut b = Bench::new();
        assert_eq!(b.prepare(), Ok(Action::Prepared));
        if after_copy {
            assert_eq!(b.start(), Ok(Action::Started));
            b.effect(Stage::Copy).unwrap();
        }
        let item = b.plan.spec.item;
        let replacement = SyntheticItem {
            content_id: item.content_id + 1,
            target: Target {
                generation: item.target.generation + 1,
                ..item.target
            },
            ..item
        };
        let error = match guard {
            Guard::Exclusive => {
                b.world.set_effect_preconditions(false, true, true);
                Error::Denied
            }
            Guard::Parent => {
                b.world.replace_source_parent(Target {
                    generation: VOLUME.generation + 1,
                    ..VOLUME
                });
                Error::Stale
            }
            Guard::Destination => {
                b.world.replace_destination_item(Some(replacement));
                Error::Stale
            }
            Guard::Deadline => {
                b.world.set_clock(Some(b.plan.deadline));
                Error::Stale
            }
            Guard::Need => {
                b.world.set_effect_preconditions(true, true, false);
                Error::Denied
            }
            Guard::Sync => {
                b.world.set_effect_preconditions(true, false, true);
                Error::Denied
            }
        };
        let before = b.row();
        if after_copy {
            assert_eq!(b.effect(Stage::Remove), Err(error));
            assert_eq!(b.row(), before);
            let finding = match guard {
                Guard::Parent | Guard::Destination => Finding::Unknown,
                _ => Finding::Partial,
            };
            rows.push(frozen(&mut b, finding, Action::Review));
        } else {
            assert_eq!(b.start(), Ok(Action::Cancelled));
            assert_eq!(b.effect(Stage::Copy), Err(Error::Stale));
            assert_eq!(b.usage(), (Budget::default(), Budget::default()));
            rows.push(b.row());
        }
        let seen = b.world.observe();
        assert_eq!(seen.source, Some(item));
        assert_eq!(seen.remove_calls, 0);
        if matches!(guard, Guard::Destination) {
            assert_eq!(seen.destination, Some(replacement));
        } else if after_copy {
            assert_eq!(seen.destination, Some(item));
        } else {
            assert_eq!(seen.destination, None);
        }
    }
    rows
}

fn expired_window() -> Vec<Row> {
    let mut b = Bench::new();
    assert_eq!(b.prepare(), Ok(Action::Prepared));
    let proposal = b
        .broker
        .propose_start(&b.control, b.plan.spec.key, &b.lease)
        .unwrap();
    b.control.set_execution_window(at(16), at(55)).unwrap();
    assert_eq!(
        b.broker.confirm_start(&mut b.control, &b.world, proposal),
        Ok(Action::Cancelled)
    );
    assert_eq!(b.prepare(), Err(Error::Stale));
    assert_eq!(b.effect(Stage::Copy), Err(Error::Stale));
    assert_eq!(b.usage(), (Budget::default(), Budget::default()));
    untouched(&b.world, b.plan.spec.item);
    vec![b.row()]
}

fn missing_schedule(after_copy: bool) -> Vec<Row> {
    let mut f = if after_copy {
        copied(pending())
    } else {
        pending()
    };
    let mut check = final_read(30, at(20), 6 * GIB, Some(f.plan.spec.item));
    check.schedule_complete = false;
    if after_copy {
        assert_eq!(remove(&mut f, check), Err(Error::Denied));
        let status = f
            .gate
            .reconcile(&mut f.control, &f.world, f.plan.spec.key)
            .unwrap();
        assert_eq!(status.status, Action::Review);
        assert_eq!(
            f.gate.broker().finding(f.plan.spec.key),
            Some(Finding::Partial)
        );
        assert_eq!(f.cycle.goal_state(f.decision.goal.id), Some(Goal::Held));
        assert_eq!(f.world.observe().source, Some(f.plan.spec.item));
        assert_eq!(f.world.observe().remove_calls, 0);
        vec![row(f.gate.broker(), &f.world)]
    } else {
        assert_eq!(copy(&mut f, check), Err(Error::Unknown));
        no_change(&mut f, Goal::Held)
    }
}

#[test]
fn keys() {
    let expected: &[(Slot, &[Row])] = &[
        (("S08", "delivery_replay"), &[(0, 0, 1), (1, 1, 6)]),
        (("S08", "competing_starts"), &[(1, 1, 6)]),
        (("S08", "destination_and_overlap"), &[(0, 0, 1)]),
        (("S08", "observation_conflict"), &[(0, 0, 2)]),
        (
            ("S09", "policy_order"),
            &[(0, 0, 2), (0, 0, 4), (1, 0, 5), (1, 1, 6)],
        ),
        (("S09", "window_replaced"), &[(0, 0, 2)]),
        (("S09", "before_start"), &[(0, 0, 2); 6]),
        (("S09", "after_copy"), &[(1, 0, 5); 6]),
        (("S09", "schedule_missing"), &[(0, 0, 2)]),
        (("S09", "schedule_after_copy"), &[(1, 0, 5)]),
    ];
    let result = verify_plan("space::keys", expected, |group| {
        group.run(("S08", "delivery_replay"), duplicate);
        group.run(("S08", "competing_starts"), competing_starts);
        group.run(("S08", "destination_and_overlap"), conflicts);
        group.run(("S08", "observation_conflict"), observation_conflict);
        group.run(("S09", "policy_order"), || ordering(Fence::Policy));
        group.run(("S09", "window_replaced"), expired_window);
        group.run(("S09", "before_start"), || guard_matrix(false));
        group.run(("S09", "after_copy"), || guard_matrix(true));
        group.run(("S09", "schedule_missing"), || missing_schedule(false));
        group.run(("S09", "schedule_after_copy"), || missing_schedule(true));
    });
    assert_eq!(result, Ok(()));
}

fn model_check(evaluation_id: u64, now: Instant) -> ModelCheck {
    ModelCheck {
        evaluation_id,
        now,
        max_ms: 3,
        max_tokens: 8,
        max_observations: 2,
    }
}

fn reply(input: &InferenceInput, kind: ProposalKind, end: Instant, tokens: u64) -> ModelReply {
    ModelReply {
        finished_at: end,
        tokens,
        envelope: drive::ProposalEnvelope {
            proposal: Proposal {
                kind,
                candidate_id: input.candidate_id,
                observation_ids: input
                    .observations
                    .iter()
                    .map(|o| o.key.observation_id)
                    .collect(),
            },
            extra_field_keys: Vec::new(),
        },
    }
}

fn replace_model() -> Vec<u64> {
    let limits = Budget {
        tokens: 12,
        ..total()
    };
    let mut cycle = Cycle::with_limits(OUTCOME, total(), limits, config());
    let blocks = head();
    let decision = activate(&mut cycle, &blocks);
    let id = decision.evaluation.unwrap().evaluation_id;
    let first = cycle
        .ask_model(model_check(id, at(11)), &blocks, running, |input| {
            assert_eq!(input.scope.lineage, decision.evidence);
            assert_eq!(input.candidate_id, decision.goal.id);
            Ok(reply(input, ProposalKind::EnsureSpace, at(12), 4))
        })
        .unwrap();
    assert_eq!(first.kind, ProposalKind::EnsureSpace);
    assert_eq!(first.resolved_keys.len(), 2);
    let first_cost = cycle.used();
    let next = cycle
        .ask_model(model_check(id, at(13)), &blocks, running, |input| {
            assert_eq!(input.candidate_id, first.candidate_id);
            Ok(reply(input, ProposalKind::Observe, at(15), 6))
        })
        .unwrap();
    assert_eq!(next.kind, ProposalKind::Observe);
    assert_eq!(next.resolved_keys, first.resolved_keys);
    let used = cycle.used();
    assert_eq!(used.evaluations, 1);
    assert_eq!(used.observations, 2);
    assert_eq!(cycle.reserved(), Budget::default());
    assert_eq!(
        cycle.ask_model(
            model_check(id, at(16)),
            &blocks,
            running,
            |_| unreachable!()
        ),
        Err(Error::Budget)
    );
    assert_eq!(cycle.used(), used);
    let restored = reboot_cycle(&cycle, &blocks);
    assert_eq!(restored.goal_state(next.candidate_id), Some(Goal::Active));
    vec![
        first_cost.tokens,
        first_cost.time_ms,
        restored.used().tokens,
        restored.used().time_ms,
    ]
}

fn model_failure(timeout: bool) -> Vec<u64> {
    let mut f = pending();
    let check = model_check(f.plan.spec.evaluation_id, at(11));
    let mut calls = 0;
    let result = f.cycle.ask_model(check, &f.blocks, running, |input| {
        calls += 1;
        assert_eq!(input.scope.target, f.plan.body.source);
        assert_eq!(input.scope.lineage, f.decision.evidence);
        let mut answer = reply(input, ProposalKind::EnsureSpace, at(12), 5);
        if timeout {
            answer.finished_at = at(15);
        } else {
            answer.envelope.extra_field_keys.push("command".into());
        }
        Ok(answer)
    });
    assert_eq!(calls, 1);
    if timeout {
        assert_eq!(result, Err(Error::ModelUnavailable));
        assert_eq!(f.cycle.goal_state(f.decision.goal.id), Some(Goal::Held));
        assert_eq!(f.cycle.prepare(f.plan.spec), Ok(Action::Cancelled));
        assert_eq!(f.cycle.used().tokens, 0);
        assert_eq!(f.cycle.reserved().tokens, check.max_tokens);
        assert_eq!(f.cycle.reserved().time_ms, check.max_ms);
    } else {
        assert_eq!(result, Err(Error::Invalid));
        assert_eq!(f.cycle.goal_state(f.decision.goal.id), Some(Goal::Active));
        assert_eq!(f.cycle.prepare(f.plan.spec), Ok(Action::Prepared));
        assert_eq!(f.cycle.reserved(), Budget::default());
    }
    f.control.stop().unwrap();
    assert_eq!(
        f.gate
            .broker()
            .reconcile(&f.control, &f.world, f.plan.spec.key),
        Ok(Finding::Cancelled)
    );
    assert_eq!(
        f.gate
            .reconcile(&mut f.control, &f.world, f.plan.spec.key)
            .unwrap()
            .status,
        Action::Cancelled
    );
    untouched(&f.world, f.plan.spec.item);
    let restored = reboot_cycle(&f.cycle, &f.blocks);
    vec![
        restored.used().evaluations,
        restored.used().tokens,
        restored.used().time_ms,
        restored.reserved().tokens,
        restored.reserved().time_ms,
        f.world.observe().copy_calls,
    ]
}

fn idle() -> Vec<u64> {
    let mut cycle = Cycle::new(OUTCOME, total(), config());
    let blocks = head();
    let req = request(1, at(10));
    let rank = kernel::Candidate {
        id: req.evaluation_id,
        priority: kernel::Priority::P1,
        deadline: req.outcome.deadline,
        supported_benefit: 0,
        risk: 4,
        cost: 2,
        waiting_ms: 0,
        eligible: false,
    };
    for _ in 0..3 {
        assert_eq!(
            cycle.run_best(&[(req, rank)], &blocks, running, |_| unreachable!()),
            Ok(None)
        );
        assert_eq!(
            cycle.tick(
                req,
                &blocks,
                kernel::Wake::Quiet,
                Some(at(20)),
                running,
                || { unreachable!() }
            ),
            None
        );
    }
    assert_eq!(cycle.goal_state(req.proposed_goal), None);
    assert_eq!(cycle.reserved(), Budget::default());
    assert_eq!(cycle.observed_count(), 0);
    vec![
        cycle.used().evaluations,
        cycle.used().observations,
        cycle.used().tokens,
    ]
}

fn exhausted(protect: bool) -> Vec<u64> {
    let mut policy = config();
    if protect {
        policy.reserved_emergency_evaluations = 1;
        policy.reserved_emergency_budget = Budget {
            evaluations: 1,
            observations: 2,
            ..Budget::default()
        };
    }
    let mut cycle = Cycle::new(OUTCOME, total(), policy);
    let blocks = head();
    let ordinary = if protect { 11 } else { 12 };
    let mut reads = 0;
    let mut goal = None;
    for id in 1..=ordinary {
        let req = Request {
            priority: drive::Priority::P2Commitment,
            ..request(id, at(10 + id))
        };
        let decision = cycle
            .evaluate(req, &blocks, running, || {
                reads += 1;
                Ok(pair(id * 10, req.now, 3 * GIB, true))
            })
            .unwrap();
        if let Some(existing) = goal {
            assert_eq!(decision.goal.id, existing);
        }
        goal = Some(decision.goal.id);
        assert_eq!(decision.goal.state, Goal::Active);
        if id == 1 {
            let model = model_check(decision.evaluation.unwrap().evaluation_id, at(12));
            assert_eq!(
                cycle.ask_model(model, &blocks, running, |_| Err(Error::Unavailable)),
                Err(Error::ModelUnavailable)
            );
            assert_eq!(cycle.goal_state(decision.goal.id), Some(Goal::Held));
        }
    }
    let active = goal.unwrap();
    let used = cycle.used();
    let reserved = cycle.reserved();
    assert_eq!(used.evaluations, ordinary);
    assert_eq!(used.observations, 2 * ordinary);
    assert_eq!(reserved.tokens, 8);
    assert_eq!(reserved.time_ms, 3);
    let denied = Request {
        priority: drive::Priority::P2Commitment,
        ..request(30, at(30))
    };
    assert_eq!(
        cycle.evaluate(denied, &blocks, running, || unreachable!()),
        Err(Error::Budget)
    );
    assert_eq!(cycle.goal_state(active), Some(Goal::Held));
    assert_eq!(cycle.used(), used);
    assert_eq!(cycle.reserved(), reserved);
    if protect {
        let urgent = request(31, at(31));
        let decision = cycle
            .evaluate(urgent, &blocks, running, || {
                reads += 1;
                Ok(pair(310, urgent.now, 3 * GIB, true))
            })
            .unwrap();
        assert_eq!(decision.goal.id, active);
        assert_eq!(decision.goal.state, Goal::Active);
    }
    assert_eq!(
        cycle.evaluate(request(32, at(32)), &blocks, running, || unreachable!()),
        Err(Error::Budget)
    );
    assert_eq!(cycle.goal_state(active), Some(Goal::Held));
    assert_eq!(cycle.reserved(), reserved);
    let mut restored = reboot_cycle(&cycle, &blocks);
    assert_eq!(
        restored.evaluate(request(33, REBOOT), &blocks, running, || unreachable!()),
        Err(Error::Budget)
    );
    let charged = restored.used().checked_add(restored.reserved()).unwrap();
    assert!(total().remaining(charged).is_ok());
    assert_eq!(reads, 12);
    vec![
        used.evaluations,
        charged.evaluations,
        charged.observations,
        charged.tokens,
        charged.time_ms,
    ]
}

fn discovery() -> Vec<u64> {
    let policy = drive::WindowConfig {
        reserved_emergency_evaluations: 1,
        reserved_emergency_budget: Budget {
            evaluations: 1,
            observations: 2,
            ..Budget::default()
        },
        ..config()
    };
    let mut ledger = SyntheticPurposeLedger::new(PURPOSE, total(), policy);
    let window = Budget {
        evaluations: 2,
        observations: 4,
        ..total()
    };
    ledger.register(OUTCOME, window).unwrap();
    let reservation = Budget {
        evaluations: 1,
        observations: 2,
        time_ms: 4,
        read_bytes: 64,
        cost_units: 2,
        ..Budget::default()
    };
    let measured = Budget {
        evaluations: 1,
        observations: 2,
        time_ms: 2,
        read_bytes: 32,
        cost_units: 1,
        ..Budget::default()
    };
    let probe = |reserved| {
        assert_eq!(reserved, reservation);
        ProbeUsage {
            discovered: Some(OUTCOME),
            measured,
            unknown: Budget::default(),
        }
    };
    let first = ledger
        .evaluate(1, None, drive::Priority::P2Commitment, reservation, probe)
        .unwrap()
        .unwrap();
    assert_eq!(ledger.outcome_used(first), Some(measured));
    assert_eq!(
        ledger.evaluate(2, None, drive::Priority::P2Commitment, reservation, probe),
        Err(Error::Budget)
    );
    assert_eq!(ledger.outcome_used(first), Some(measured));
    assert_eq!(
        ledger.purpose_used(),
        measured.checked_add(measured).unwrap()
    );
    assert_eq!(ledger.purpose_reserved(), Budget::default());
    assert_eq!(
        ledger.evaluate(
            2,
            Some(first),
            drive::Priority::P1Urgent,
            reservation,
            |_| { unreachable!() }
        ),
        Err(Error::KeyConflict)
    );
    let urgent = ledger
        .evaluate(
            3,
            Some(first),
            drive::Priority::P1Urgent,
            reservation,
            probe,
        )
        .unwrap()
        .unwrap();
    let before = ledger.purpose_used();
    assert_eq!(
        ledger.evaluate(
            4,
            Some(urgent),
            drive::Priority::P1Urgent,
            reservation,
            |_| { unreachable!() }
        ),
        Err(Error::Budget)
    );
    assert_eq!(ledger.purpose_used(), before);
    let bound = ledger.outcome_used(urgent).unwrap();
    vec![
        before.evaluations,
        bound.evaluations,
        before.read_bytes,
        bound.read_bytes,
        before.cost_units,
    ]
}

fn failed_reads() -> Vec<u64> {
    let limit = Budget {
        observations: 4,
        ..total()
    };
    let mut cycle = Cycle::with_limits(OUTCOME, total(), limit, config());
    let blocks = head();
    let first = request(1, at(10));
    assert_eq!(
        cycle.evaluate(first, &blocks, running, || Err(Error::Unavailable)),
        Err(Error::Unavailable)
    );
    assert_eq!(
        cycle.evaluate(first, &blocks, running, || unreachable!()),
        Err(Error::Unavailable)
    );
    assert_eq!(cycle.used().evaluations, 1);
    assert_eq!(cycle.reserved().observations, 2);
    let second = request(2, at(12));
    let decision = cycle
        .evaluate(second, &blocks, running, || {
            Ok(pair(20, second.now, 3 * GIB, true))
        })
        .unwrap();
    let plan = select(&Catalog::reviewed(), &decision);
    assert_eq!(cycle.prepare(plan.spec), Ok(Action::Prepared));
    assert_eq!(
        cycle.recheck_and_start(
            plan.spec.key,
            &blocks,
            running,
            || unreachable!(),
            |_| unreachable!(),
        ),
        Err(Error::Budget)
    );
    assert_eq!(cycle.prepare(plan.spec), Ok(Action::Cancelled));
    assert_eq!(cycle.goal_state(decision.goal.id), Some(Goal::Held));
    let restored = reboot_cycle(&cycle, &blocks);
    vec![
        restored.used().evaluations,
        restored.used().observations,
        restored.reserved().observations,
    ]
}

fn split(purpose_limited: bool) -> Vec<u64> {
    let limit = transfer();
    let mut b = if purpose_limited {
        Bench::limited(limit, total())
    } else {
        Bench::limited(total(), limit)
    };
    assert_eq!(b.prepare(), Ok(Action::Prepared));
    b.replay(Action::Prepared);
    let mut second = b.plan.body;
    second.item.target.id += 1;
    second.item.content_id += 1;
    let other = b.control.grant(second).unwrap();
    let key = b.plan.spec.key + 1;
    let extra = Budget {
        write_bytes: 1,
        ..Budget::default()
    };
    assert_eq!(
        b.broker
            .prepare(&mut b.control, key, second, extra, Some(&other)),
        Err(Error::Budget)
    );
    assert_eq!(b.broker.state(key), None);
    let held = b.usage().1;
    assert_eq!(b.start(), Ok(Action::Started));
    b.effect(Stage::Copy).unwrap();
    b.effect(Stage::Remove).unwrap();
    b.settle(Finding::Verified, Action::Verified);
    let before = b.row();
    let usage = b.usage();
    b.reboot();
    assert_eq!(b.usage(), usage);
    b.renew();
    b.replay(Action::Verified);
    let fresh = b.control.grant(second).unwrap();
    assert_eq!(
        b.broker
            .prepare(&mut b.control, key, second, extra, Some(&fresh)),
        Err(Error::Budget)
    );
    assert_eq!(b.row(), before);
    assert_eq!(b.usage(), (transfer(), Budget::default()));
    vec![
        held.write_bytes,
        b.usage().0.write_bytes,
        b.usage().1.write_bytes,
        b.row().2,
    ]
}

fn meters() -> Vec<u64> {
    let half = Budget {
        read_bytes: GIB,
        write_bytes: GIB,
        ..Budget::default()
    };
    let mut values = Vec::new();
    for meter in [
        Meter::Partial {
            used: half,
            unknown: half,
        },
        Meter::Unavailable,
        Meter::Exact(Budget::default()),
    ] {
        let mut b = Bench::limited(transfer(), transfer());
        assert_eq!(b.prepare(), Ok(Action::Prepared));
        assert_eq!(b.start(), Ok(Action::Started));
        b.world.set_meter(Meter::Exact(half));
        b.effect(Stage::Copy).unwrap();
        b.world.set_meter(meter);
        b.effect(Stage::Remove).unwrap();
        b.settle(Finding::Verified, Action::Verified);
        assert_eq!(b.usage(), (half, half));
        b.reboot();
        b.renew();
        b.replay(Action::Verified);
        let (used, held) = b.usage();
        assert_eq!(used.checked_add(held).unwrap(), transfer());
        values.extend([used.read_bytes, held.write_bytes, b.row().2]);
    }
    values
}

fn unknown_copy_cost() -> Vec<u64> {
    let mut b = Bench::started();
    b.world.set_meter(Meter::Unavailable);
    b.effect(Stage::Copy).unwrap();
    assert_eq!(b.effect(Stage::Remove), Err(Error::Unknown));
    let result = frozen(&mut b, Finding::Partial, Action::Review);
    assert_eq!(b.usage(), (Budget::default(), transfer()));
    let (used, held) = b.usage();
    vec![
        used.read_bytes,
        held.read_bytes,
        held.write_bytes,
        result.1,
        result.2,
    ]
}

fn cycle_retry() -> Vec<u64> {
    let mut f = pending();
    let plan = f.plan;
    let call = plan.call(&f.reference, &f.lease);
    let check = final_read(10, at(15), 3 * GIB, Some(plan.spec.item));
    let mut copy_result = None;
    let result = f.cycle.recheck_and_start(
        plan.spec.key,
        &f.blocks,
        running,
        || Ok(check),
        |spec| {
            assert_eq!(spec, plan.spec);
            assert_eq!(
                f.gate.start(&mut f.control, &f.world, &call),
                Ok(Action::Started)
            );
            f.world.set_effect_preconditions(false, true, true);
            let blocked = f
                .gate
                .effect(&mut f.control, &mut f.world, &call, Stage::Copy);
            copy_result = Some(blocked);
            assert_eq!(blocked, Err(Error::Denied));
            blocked
        },
    );
    assert_eq!(result, Ok(Action::Checking));
    // 중개기 판정 전에 차단된 호출과 새 실물 관측으로 미실행을 입증한다.
    let now = at(16);
    f.world.set_clock(Some(now));
    let seen = f.world.observe();
    let mut evidence = proof(plan, &f.world, now, None, None, None);
    evidence.non_execution_proven = matches!(copy_result, Some(Err(Error::Denied)))
        && seen.copy_calls == 0
        && seen.remove_calls == 0
        && seen.source == Some(plan.spec.item)
        && seen.destination.is_none()
        && seen.protected_unchanged;
    assert!(evidence.non_execution_proven);
    assert_eq!(f.gate.broker().state(plan.spec.key), Some(Action::Started));
    assert_eq!(f.cycle.reserved(), transfer());
    let status = f
        .gate
        .reconcile(&mut f.control, &f.world, plan.spec.key)
        .unwrap();
    assert_eq!(status.status, Action::NotRun);
    let finding = f.gate.broker().finding(plan.spec.key);
    assert_eq!(finding, Some(Finding::NotRun));
    let (paid, held) = f.gate.broker().purpose_usage(PURPOSE);
    assert_eq!((paid, held), (Budget::default(), Budget::default()));
    evidence.measured_usage = Some(paid);
    assert_eq!(
        f.cycle.reconcile_move(plan.spec.key, running, |spec| {
            assert_eq!(spec, plan.spec);
            Ok(evidence)
        }),
        Ok(status.status)
    );
    let before = f.cycle.used();
    assert_eq!(f.cycle.reserved(), Budget::default());
    assert_eq!(f.cycle.prepare(plan.spec), Ok(Action::NotRun));
    assert_eq!(f.gate.prepare(&mut f.control, &call), Ok(status));
    assert_eq!(f.gate.retry(&mut f.control, &call), Err(Error::Stale));
    assert_eq!(
        f.cycle.qualify_retry(plan.spec.key, at(17), running()),
        Err(Error::Stale)
    );
    assert_eq!(f.cycle.used(), before);
    assert_eq!(
        f.cycle.qualify_retry(plan.spec.key, at(18), running()),
        Ok(Action::Prepared)
    );
    f.world.set_effect_preconditions(true, true, true);
    let new_lease = f.control.grant(plan.body).unwrap();
    let retry = plan.call(&f.reference, &new_lease);
    let prepared = f.gate.retry(&mut f.control, &retry).unwrap();
    assert_eq!(prepared.status, Action::Prepared);
    assert_eq!(prepared.action_id, status.action_id);
    assert_eq!(f.gate.prepare(&mut f.control, &retry), Ok(prepared));
    assert_eq!(
        f.gate.broker().purpose_usage(PURPOSE),
        (retry_charge(), transfer())
    );
    let check = final_read(30, at(19), 6 * GIB, Some(plan.spec.item));
    assert_eq!(
        f.cycle.recheck_and_start(
            plan.spec.key,
            &f.blocks,
            running,
            || Ok(check),
            |_| unreachable!(),
        ),
        Ok(Action::Cancelled)
    );
    f.world.set_effect_preconditions(true, true, false);
    assert_eq!(
        f.gate.start(&mut f.control, &f.world, &retry),
        Ok(Action::Cancelled)
    );
    assert_eq!(f.cycle.goal_state(f.decision.goal.id), Some(Goal::Dropped));
    assert_eq!(
        f.gate.broker().purpose_usage(PURPOSE),
        (retry_charge(), Budget::default())
    );
    untouched(&f.world, plan.spec.item);
    vec![
        before.retries,
        f.cycle.used().retries,
        f.cycle.used().evaluations,
        f.gate.broker().purpose_usage(PURPOSE).0.retries,
        f.gate.broker().snapshot().sequence(),
    ]
}

#[test]
fn cost() {
    let expected: &[(Slot, &[u64])] = &[
        (("S10", "twelve"), &[12, 12, 24, 8, 3]),
        (("S10", "eleven_and_urgent"), &[11, 12, 24, 8, 3]),
        (("S10", "late_binding"), &[3, 2, 96, 64, 3]),
        (("S10", "failed_reads"), &[2, 2, 2]),
        (("S10", "purpose_split"), &[2 * GIB, 2 * GIB, 0, 6]),
        (("S10", "task_split"), &[2 * GIB, 2 * GIB, 0, 6]),
        (
            ("S10", "meter_debt"),
            &[GIB, GIB, 6, GIB, GIB, 6, GIB, GIB, 6],
        ),
        (("S10", "copy_unmetered"), &[0, 2 * GIB, 2 * GIB, 0, 5]),
        (("S10", "retry_limit"), &[4, 5, 8]),
        (("S10", "retry_recheck"), &[0, 1, 1, 1, 6]),
        (("S10", "model_replacement"), &[4, 1, 10, 3]),
        (("S11", "timeout"), &[1, 0, 0, 8, 3, 0]),
        (("S11", "extra_field"), &[1, 5, 1, 0, 0, 0]),
        (("S11", "idle"), &[0, 0, 0]),
    ];
    let result = verify_plan("space::cost", expected, |group| {
        group.run(("S10", "twelve"), || exhausted(false));
        group.run(("S10", "eleven_and_urgent"), || exhausted(true));
        group.run(("S10", "late_binding"), discovery);
        group.run(("S10", "failed_reads"), failed_reads);
        group.run(("S10", "purpose_split"), || split(true));
        group.run(("S10", "task_split"), || split(false));
        group.run(("S10", "meter_debt"), meters);
        group.run(("S10", "copy_unmetered"), unknown_copy_cost);
        group.run(("S10", "retry_limit"), || {
            explicit_retry(true)
                .into_iter()
                .map(|entry| entry.2)
                .collect()
        });
        group.run(("S10", "retry_recheck"), cycle_retry);
        group.run(("S10", "model_replacement"), replace_model);
        group.run(("S11", "timeout"), || model_failure(true));
        group.run(("S11", "extra_field"), || model_failure(false));
        group.run(("S11", "idle"), idle);
    });
    assert_eq!(result, Ok(()));
}

fn mismatch() -> Vec<Row> {
    let mut f = delivered(pending());
    let plan = f.plan;
    let changed = SyntheticItem {
        content_id: plan.spec.item.content_id + 1,
        ..plan.spec.item
    };
    f.world.replace_destination_item(Some(changed));
    let (status, action) = reconcile_flow(&mut f);
    assert_eq!(status.status, Action::Review);
    assert_eq!(action, Action::Review);
    assert_eq!(
        f.gate.broker().finding(plan.spec.key),
        Some(Finding::Unknown)
    );
    assert_eq!(f.cycle.goal_state(f.decision.goal.id), Some(Goal::Held));
    assert_eq!(
        f.cycle.qualify_retry(plan.spec.key, at(26), running()),
        Err(Error::Denied)
    );
    let claimed = MoveOutput {
        status: Action::Verified,
        ..output(&f, status)
    };
    let call = plan.call(&f.reference, &f.lease);
    assert_eq!(
        f.gate
            .check_output(&mut f.control, &f.world, &call, &claimed),
        Err(Error::Unknown)
    );
    assert_eq!(f.gate.retry(&mut f.control, &call), Err(Error::Stale));
    assert_eq!(benefit(&mut f, FLOOR), Err(Error::Denied));
    assert_eq!(f.world.observe().destination, Some(changed));
    vec![row(f.gate.broker(), &f.world)]
}

fn experience(f: &mut Flow) -> Result<mem::RecordRef, Error> {
    let seen = f.world.observe();
    let key = f.plan.spec.key;
    f.cycle
        .record_experience(key, at(30), &f.blocks, running, || {
            Ok(pair(60, at(30), 6 * GIB, seen.protected_unchanged))
        })
}

fn regrowth() -> Vec<Row> {
    let mut f = verified();
    let key = f.plan.spec.key;
    let before = row(f.gate.broker(), &f.world);
    let epoch = f.control.epoch();
    let hypothesis = experience(&mut f).unwrap();
    assert_eq!(
        f.cycle.experience_status(key),
        Some(mem::MemoryStatus::Hypothesis)
    );
    let initial = f
        .cycle
        .rebuild_synthetic_index(&f.blocks, &scope(), at(31), running())
        .unwrap();
    assert!(initial.retained.contains(&hypothesis));
    assert_eq!(benefit(&mut f, 4 * GIB), Ok(Goal::Held));
    assert_eq!(
        f.cycle.experience_status(key),
        Some(mem::MemoryStatus::Refuted)
    );
    assert_eq!(f.cycle.goal_state(f.decision.goal.id), Some(Goal::Held));
    assert_eq!(f.cycle.prepare(f.plan.spec), Ok(Action::Verified));
    assert_eq!(f.gate.broker().finding(key), Some(Finding::Verified));
    assert_eq!(f.control.epoch(), epoch);
    let rebuilt = f
        .cycle
        .rebuild_synthetic_index(&f.blocks, &scope(), at(60), running())
        .unwrap();
    assert!(!rebuilt.retained.contains(&hypothesis));
    assert!(!rebuilt.deletion_complete);
    assert_eq!(row(f.gate.broker(), &f.world), before);
    let used = f.cycle.used();
    assert_eq!(benefit(&mut f, 6 * GIB), Ok(Goal::Held));
    assert_eq!(f.cycle.used(), used);
    moved(&f.world, f.plan.spec.item);
    vec![before, row(f.gate.broker(), &f.world)]
}

fn benefit_evidence() -> Vec<Row> {
    let mut rows = Vec::new();
    for independent in [false, true] {
        let mut f = verified();
        let plan = f.plan;
        let mut evidence = pair(90, plan.deadline, FLOOR, !independent);
        if !independent {
            evidence[0].provenance.fault_domain = Some(5001);
        }
        assert_eq!(
            f.cycle
                .assess_benefit(plan.spec.key, plan.deadline, &f.blocks, running, || {
                    Ok(evidence)
                }),
            Err(Error::Denied)
        );
        assert_eq!(
            f.cycle.goal_state(plan.body.task.goal_id),
            Some(Goal::Active)
        );
        assert_eq!(f.cycle.prepare(plan.spec), Ok(Action::Verified));
        moved(&f.world, plan.spec.item);
        rows.push(row(f.gate.broker(), &f.world));
    }
    rows
}

fn memory_rejection() -> Vec<Row> {
    // 기록 개정 차단은 저장 장치 장애와 구별한다.
    let blocked = mem::RecordRef {
        memory_id: mem::MemoryId(1),
        revision: mem::Revision(2),
    };
    let blocks = mem::BlockSnapshot {
        blocked_revisions: [blocked].into(),
        ..head()
    };
    let mut f = verified_with(blocks);
    let before = row(f.gate.broker(), &f.world);
    assert_eq!(experience(&mut f), Err(Error::Denied));
    assert_eq!(f.cycle.experience_status(f.plan.spec.key), None);
    assert_eq!(f.cycle.prepare(f.plan.spec), Ok(Action::Verified));
    assert_eq!(benefit(&mut f, FLOOR), Ok(Goal::Satisfied));
    let mut restored = reboot_cycle(&f.cycle, &f.blocks);
    f.gate.recover(&mut f.control).unwrap();
    let status = f
        .gate
        .reconcile(&mut f.control, &f.world, f.plan.spec.key)
        .unwrap();
    assert_eq!(status.status, Action::Verified);
    assert_eq!(restored.prepare(f.plan.spec), Ok(status.status));
    assert_eq!(
        restored.goal_state(f.decision.goal.id),
        Some(Goal::Satisfied)
    );
    let index = restored
        .rebuild_synthetic_index(&f.blocks, &scope(), REBOOT, running())
        .unwrap();
    assert!(index.retained.is_empty());
    assert!(matches!(f.control.grant(f.plan.body), Err(Error::Stopped)));
    moved(&f.world, f.plan.spec.item);
    vec![before, row(f.gate.broker(), &f.world)]
}

fn memory_read_failure() -> Vec<Row> {
    let mut f = verified();
    let plan = f.plan;
    let before = row(f.gate.broker(), &f.world);
    assert_eq!(
        f.cycle
            .record_experience(plan.spec.key, at(30), &f.blocks, running, || {
                Err(Error::Unavailable)
            }),
        Err(Error::Unavailable)
    );
    assert_eq!(f.cycle.reserved().observations, 2);
    assert_eq!(f.cycle.experience_status(plan.spec.key), None);
    assert_eq!(
        f.cycle.goal_state(plan.body.task.goal_id),
        Some(Goal::Active)
    );
    let mut restored = reboot_cycle(&f.cycle, &f.blocks);
    f.gate.recover(&mut f.control).unwrap();
    assert_eq!(restored.prepare(plan.spec), Ok(Action::Verified));
    assert_eq!(
        restored.assess_benefit(plan.spec.key, REBOOT, &f.blocks, running, || unreachable!()),
        Err(Error::Stale)
    );
    assert_eq!(
        restored.goal_state(plan.body.task.goal_id),
        Some(Goal::Held)
    );
    assert_eq!(restored.reserved(), f.cycle.reserved());
    assert_eq!(restored.experience_status(plan.spec.key), None);
    assert_eq!(f.gate.broker().state(plan.spec.key), Some(Action::Verified));
    assert!(matches!(f.control.grant(plan.body), Err(Error::Stopped)));
    vec![before, row(f.gate.broker(), &f.world)]
}

fn tombstone(key: ObservationKey) -> mem::Tombstone {
    let request = mem::DeletionRequest {
        lineage_key: mem::LineageKey::from_observation_key(key),
        target_scope: mem::ScopeMask::all(),
        proposed_block_seq: mem::BlockSeq(2),
        affected_goals: Vec::new(),
    };
    let result = mem::evaluate_deletion_request(&request, &[], &Default::default(), None);
    let mem::DeletionOutcome::LogicalBlockProposed {
        tombstone,
        deletion_complete,
        ..
    } = result
    else {
        unreachable!()
    };
    assert!(!deletion_complete);
    tombstone
}

fn deleted_index() -> Vec<Row> {
    let mut f = verified();
    let key = f.plan.spec.key;
    let observed = pair(60, at(30), 6 * GIB, f.world.observe().protected_unchanged);
    let origin = observed[0].delivery.body.key;
    let reference = f
        .cycle
        .record_experience(key, at(30), &f.blocks, running, || Ok(observed))
        .unwrap();
    let before = f
        .cycle
        .rebuild_synthetic_index(&f.blocks, &scope(), at(31), running())
        .unwrap();
    assert!(before.retained.contains(&reference));
    let marker = tombstone(origin);
    let blocks = mem::BlockSnapshot {
        latest_seq: Some(marker.block_seq),
        tombstones: [marker].into(),
        ..head()
    };
    let clean = f
        .cycle
        .rebuild_synthetic_index(&blocks, &scope(), at(32), running())
        .unwrap();
    assert!(clean.retained.is_empty());
    assert_eq!(clean.tombstones_preserved, 1);
    assert!(!clean.deletion_complete);
    let mut restored = reboot_cycle(&f.cycle, &blocks);
    let index = restored
        .rebuild_synthetic_index(&blocks, &scope(), REBOOT, running())
        .unwrap();
    assert!(index.retained.is_empty());
    assert_eq!(index.tombstones_preserved, 1);
    assert_eq!(
        restored.rebuild_synthetic_index(&f.blocks, &scope(), REBOOT, running()),
        Err(Error::Unknown)
    );
    f.gate.recover(&mut f.control).unwrap();
    assert_eq!(f.gate.broker().finding(key), Some(Finding::Verified));
    assert!(matches!(f.control.grant(f.plan.body), Err(Error::Stopped)));
    moved(&f.world, f.plan.spec.item);
    vec![row(f.gate.broker(), &f.world)]
}

#[derive(Clone, Copy)]
enum Fault {
    Write,
    Tail,
    Response,
}

fn inject(control: &mut Control, fault: Fault, sequence: u64) {
    match fault {
        Fault::Write => control.fail_record_at(sequence),
        Fault::Tail => control.interrupt_checkpoint_at(sequence),
        Fault::Response => control.lose_checkpoint_response_at(sequence),
    }
}

fn interrupted(b: &mut Bench) -> Result<Action, Error> {
    assert_eq!(b.prepare()?, Action::Prepared);
    assert_eq!(b.start()?, Action::Started);
    b.effect(Stage::Copy)?;
    b.effect(Stage::Remove)?;
    b.commit()
}

// 준비·개시·두 증거·대조 진입·최종 기록의 여섯 확정점을 각각 끊는다.
fn persistence(fault: Fault) -> Vec<Row> {
    let base_states = [
        None,
        Some(Action::Prepared),
        Some(Action::Started),
        Some(Action::Started),
        Some(Action::Started),
        Some(Action::Checking),
        Some(Action::Verified),
    ];
    let calls = [(0, 0), (0, 0), (1, 0), (1, 1), (1, 1), (1, 1)];
    let mut rows = Vec::new();
    for (index, expected_calls) in calls.into_iter().enumerate() {
        let mut b = Bench::new();
        let sequence = u64::try_from(index + 1).unwrap();
        let key = b.plan.spec.key;
        inject(&mut b.control, fault, sequence);
        assert_eq!(interrupted(&mut b), Err(Error::Unavailable));
        let failed = b.row();
        assert_eq!((failed.0, failed.1), expected_calls);
        assert_eq!(failed.2, sequence - 1);
        assert_eq!(b.broker.state(key), base_states[index]);
        if !matches!(fault, Fault::Write) {
            assert_eq!(b.effect(Stage::Copy), Err(Error::Unavailable));
            assert_eq!(b.effect(Stage::Remove), Err(Error::Unavailable));
            assert_eq!(b.commit(), Err(Error::Unavailable));
            assert_eq!(b.row(), failed);
        }
        b.reboot();
        let confirmed = index + usize::from(matches!(fault, Fault::Response));
        assert_eq!(b.broker.state(key), base_states[confirmed]);
        assert_eq!(b.row().2, u64::try_from(confirmed).unwrap());
        let restored = b.world.observe();
        assert_eq!((restored.copy_calls, restored.remove_calls), expected_calls);
        if confirmed == 0 {
            assert_eq!(b.usage(), (Budget::default(), Budget::default()));
            assert_eq!(b.commit(), Err(Error::Denied));
            untouched(&b.world, b.plan.spec.item);
            rows.push(b.row());
            continue;
        }
        if confirmed == 6 {
            assert_eq!(b.usage(), (transfer(), Budget::default()));
        } else {
            assert_eq!(b.usage(), (Budget::default(), transfer()));
        }
        let (finding, action) = match index {
            0 => (Finding::Cancelled, Action::Cancelled),
            1 if confirmed == 1 => (Finding::Cancelled, Action::Cancelled),
            1 => (Finding::NotRun, Action::NotRun),
            2 => (Finding::Partial, Action::Review),
            _ => (Finding::Verified, Action::Verified),
        };
        let settled = b.settle(finding, action);
        if index < 2 {
            untouched(&b.world, b.plan.spec.item);
            assert_eq!(b.usage(), (Budget::default(), Budget::default()));
        } else {
            assert_eq!(b.usage(), (transfer(), Budget::default()));
        }
        b.renew();
        b.replay(action);
        assert_eq!(b.row(), settled);
        rows.push(settled);
    }
    rows
}

fn stopped_checkpoint(fault: Fault) -> Vec<Row> {
    let mut b = Bench::new();
    assert_eq!(b.prepare(), Ok(Action::Prepared));
    inject(&mut b.control, fault, 2);
    assert_eq!(b.start(), Err(Error::Unavailable));
    let epoch = b.control.epoch();
    b.control.stop().unwrap();
    assert_eq!(b.control.epoch().stop_generation, epoch.stop_generation + 1);
    assert_eq!(b.effect(Stage::Copy), Err(Error::Unavailable));
    b.reboot();
    assert_eq!(b.effect(Stage::Copy), Err(Error::Stopped));
    untouched(&b.world, b.plan.spec.item);
    let result = match fault {
        Fault::Tail => b.settle(Finding::Cancelled, Action::Cancelled),
        Fault::Response => b.settle(Finding::NotRun, Action::NotRun),
        Fault::Write => unreachable!(),
    };
    assert!(matches!(b.control.grant(b.plan.body), Err(Error::Stopped)));
    vec![result]
}

fn stale_image() -> Vec<Row> {
    let mut b = Bench::new();
    assert_eq!(b.prepare(), Ok(Action::Prepared));
    let old = b.broker.snapshot();
    let proposal = b
        .broker
        .propose_start(&b.control, b.plan.spec.key, &b.lease)
        .unwrap();
    assert_eq!(b.start(), Ok(Action::Started));
    b.effect(Stage::Copy).unwrap();
    let latest = b.broker.snapshot();
    let before = b.row();
    let usage = b.usage();
    assert!(matches!(
        Broker::restore(old, &mut b.control),
        Err(Error::Unavailable)
    ));
    assert_eq!(
        b.broker.confirm_start(&mut b.control, &b.world, proposal),
        Err(Error::Unavailable)
    );
    assert_eq!(b.effect(Stage::Remove), Err(Error::Unavailable));
    assert_eq!(b.commit(), Err(Error::Unavailable));
    assert_eq!(b.row(), before);
    assert_eq!(b.usage(), usage);
    b.broker = Broker::restore(latest, &mut b.control).unwrap();
    assert_eq!(b.row(), before);
    assert_eq!(b.usage(), usage);
    assert!(matches!(b.control.grant(b.plan.body), Err(Error::Stopped)));
    vec![before, b.settle(Finding::Partial, Action::Review)]
}

fn foreign_image() -> Vec<Row> {
    let mut b = Bench::started();
    let other = Bench::started();
    let latest = b.broker.snapshot();
    let foreign = other.broker.snapshot();
    assert_eq!(latest.sequence(), foreign.sequence());
    assert!(matches!(
        Broker::restore(foreign, &mut b.control),
        Err(Error::Unavailable)
    ));
    assert_eq!(b.effect(Stage::Copy), Err(Error::Unavailable));
    assert_eq!(b.usage(), (Budget::default(), transfer()));
    b.broker = Broker::restore(latest, &mut b.control).unwrap();
    assert_eq!(
        b.broker
            .reconcile(&b.control, &other.world, b.plan.spec.key),
        Err(Error::Denied)
    );
    untouched(&b.world, b.plan.spec.item);
    vec![b.settle(Finding::NotRun, Action::NotRun)]
}

fn invalid_tail() -> Vec<Row> {
    let mut b = Bench::new();
    assert_eq!(b.prepare(), Ok(Action::Prepared));
    let confirmed = b.broker.snapshot();
    b.control.interrupt_checkpoint_at(2);
    assert_eq!(b.start(), Err(Error::Unavailable));
    let pending = b.broker.snapshot();
    b.control.invalidate().unwrap();
    assert!(matches!(
        Broker::restore(pending, &mut b.control),
        Err(Error::Unavailable)
    ));
    assert_eq!(b.effect(Stage::Copy), Err(Error::Unavailable));
    assert_eq!(b.usage(), (Budget::default(), transfer()));
    b.broker = Broker::restore(confirmed, &mut b.control).unwrap();
    untouched(&b.world, b.plan.spec.item);
    vec![b.settle(Finding::Cancelled, Action::Cancelled)]
}

fn migration() -> Vec<Row> {
    let mut b = Bench::started();
    let before = b.row();
    let usage = b.usage();
    b.control.set_migration_marker(true).unwrap();
    assert_eq!(b.effect(Stage::Copy), Err(Error::Unavailable));
    assert_eq!(b.commit(), Err(Error::Unavailable));
    assert_eq!(
        b.broker.reconcile(&b.control, &b.world, b.plan.spec.key),
        Ok(Finding::Unknown)
    );
    assert_eq!(b.row(), before);
    b.reboot();
    assert_eq!(b.commit(), Err(Error::Unavailable));
    b.control.set_migration_marker(false).unwrap();
    assert!(matches!(b.control.grant(b.plan.body), Err(Error::Stopped)));
    assert_eq!(b.usage(), usage);
    assert_eq!(b.row(), before);
    let after = b.settle(Finding::NotRun, Action::NotRun);
    b.renew();
    b.replay(Action::NotRun);
    untouched(&b.world, b.plan.spec.item);
    vec![before, after]
}

fn goal_order(block_first: bool) -> Vec<Row> {
    let mut f = pending();
    let goal = f.decision.goal.id;
    let earlier = f.cycle.checkpoint();
    let basis = f.decision.evidence[0];
    let marker = tombstone(basis);
    let latest = mem::BlockSnapshot {
        latest_seq: Some(marker.block_seq),
        tombstones: [marker].into(),
        ..head()
    };
    let mut evaluation = request(2, at(12));
    evaluation.change_permitted = false;
    if block_first {
        assert_eq!(
            f.cycle.evaluate(evaluation, &latest, running, || Ok(pair(
                1,
                at(10),
                3 * GIB,
                true
            ))),
            Err(Error::Denied)
        );
        assert_eq!(f.cycle.goal_state(goal), Some(Goal::Active));
        assert_eq!(
            f.cycle
                .evaluate(evaluation, &f.blocks, running, || unreachable!()),
            Err(Error::Unknown)
        );
    } else {
        let committed = f
            .cycle
            .evaluate(evaluation, &f.blocks, running, || {
                Ok(pair(1, at(10), 3 * GIB, true))
            })
            .unwrap();
        assert_eq!(committed.goal.id, goal);
        assert_eq!(committed.event, Some(GoalEvent::Blocked));
        assert_eq!(committed.goal.state, Goal::Held);
        assert_eq!(
            f.cycle
                .evaluate(evaluation, &latest, running, || unreachable!()),
            Err(Error::Stale)
        );
        assert_eq!(f.cycle.goal_state(goal), Some(Goal::Held));
    }
    assert_eq!(
        f.cycle.start_copy(
            f.plan.spec.key,
            &latest,
            running,
            || unreachable!(),
            |_| unreachable!(),
        ),
        Err(Error::Stale)
    );
    let witness = f.cycle.checkpoint();
    assert!(matches!(
        Cycle::restore_synthetic(earlier, &witness, 2, &latest, running()),
        Err(Error::Unknown)
    ));
    f.control.invalidate().unwrap();
    no_change(&mut f, Goal::Held)
}

fn lineage_order(deletion: bool) -> Vec<Row> {
    use mem::{BoundaryKind as Kind, BoundaryOutcome as Verdict, SerializationOrder as Order};
    let mut f = verified();
    let input = pair(60, at(30), 6 * GIB, f.world.observe().protected_unchanged);
    let origin = input[0].delivery.body.key;
    let reference = f
        .cycle
        .record_experience(f.plan.spec.key, at(30), &f.blocks, running, || Ok(input))
        .unwrap();
    let mut latest = mem::BlockSnapshot {
        latest_seq: Some(mem::BlockSeq(2)),
        ..head()
    };
    let reason = if deletion {
        latest.tombstones.insert(tombstone(origin));
        mem::MemoryError::TombstoneBlocked
    } else {
        latest.blocked_revisions.insert(reference);
        mem::MemoryError::RevisionBlocked
    };
    let binding = mem::LineageBinding::Bound {
        revisions: [reference].into(),
        full_lineage: [mem::LineageKey::from_observation_key(origin)].into(),
        scope: scope(),
        block_seq: f.blocks.latest_seq.unwrap(),
    };
    let boundary = |kind, order, subsequent| mem::BoundaryInput {
        kind,
        order,
        binding: binding.clone(),
        bound_revision: Some(reference.revision),
        supplied_revision: Some(reference.revision),
        blocks: latest.clone(),
        goal_state: f.cycle.goal_state(f.decision.goal.id),
        action_state: f.gate.broker().state(f.plan.spec.key),
        durable_cursor: None,
        candidate_cursor: None,
        is_subsequent_effect: subsequent,
    };
    assert_eq!(
        mem::evaluate_boundary(&boundary(Kind::GoalCommit, Order::BlockFirst, false)),
        Verdict::RejectedGoalCommit { reason }
    );
    assert_eq!(
        mem::evaluate_boundary(&boundary(Kind::GoalCommit, Order::UseFirst, false)),
        Verdict::GoalCommittedRereviewRequired {
            preserve_audit_history: true,
            rereview_requested: true,
            goal_terminal: false,
            reason,
        }
    );
    for subsequent in [false, true] {
        assert_eq!(
            mem::evaluate_boundary(&boundary(Kind::EffectStart, Order::BlockFirst, subsequent)),
            Verdict::RejectedEffectStart {
                requires_review_if_prior_effect: subsequent,
                reason,
            }
        );
        assert_eq!(
            mem::evaluate_boundary(&boundary(Kind::EffectStart, Order::UseFirst, subsequent)),
            Verdict::QuarantineInFlight {
                forbid_subsequent_effect: true,
                requires_review: true,
                assume_not_run: false,
                reason,
            }
        );
    }
    let index = f
        .cycle
        .rebuild_synthetic_index(&latest, &scope(), at(31), running())
        .unwrap();
    assert!(!index.retained.contains(&reference));
    assert_eq!(
        f.gate.broker().finding(f.plan.spec.key),
        Some(Finding::Verified)
    );
    moved(&f.world, f.plan.spec.item);
    vec![row(f.gate.broker(), &f.world)]
}

#[test]
fn outcome() {
    let expected: &[(Slot, &[Row])] = &[
        (("S12", "content_mismatch"), &[(1, 1, 6)]),
        (("S12", "regrowth"), &[(1, 1, 6), (1, 1, 6)]),
        (("S12", "benefit_evidence"), &[(1, 1, 6), (1, 1, 6)]),
        (("S13", "revision_rejected"), &[(1, 1, 6), (1, 1, 6)]),
        (("S13", "read_failure"), &[(1, 1, 6), (1, 1, 6)]),
        (("S13", "deleted_index"), &[(1, 1, 6)]),
        (
            ("S14", "write_failure"),
            &[
                (0, 0, 0),
                (0, 0, 2),
                (1, 0, 4),
                (1, 1, 5),
                (1, 1, 6),
                (1, 1, 6),
            ],
        ),
        (
            ("S14", "unconfirmed_tail"),
            &[
                (0, 0, 0),
                (0, 0, 2),
                (1, 0, 4),
                (1, 1, 5),
                (1, 1, 6),
                (1, 1, 6),
            ],
        ),
        (
            ("S14", "lost_response"),
            &[
                (0, 0, 2),
                (0, 0, 4),
                (1, 0, 5),
                (1, 1, 6),
                (1, 1, 6),
                (1, 1, 6),
            ],
        ),
        (("S14", "stop_pending_cas"), &[(0, 0, 2)]),
        (("S14", "stop_confirmed_cas"), &[(0, 0, 4)]),
        (("S14", "stale_image"), &[(1, 0, 3), (1, 0, 5)]),
        (("S14", "foreign_image"), &[(0, 0, 4)]),
        (("S14", "invalidated_tail"), &[(0, 0, 2)]),
        (("S14", "migration_marker"), &[(0, 0, 2), (0, 0, 4)]),
        (("S14", "goal_block_first"), &[(0, 0, 2)]),
        (("S14", "goal_commit_first"), &[(0, 0, 2)]),
        (("S14", "deletion_order"), &[(1, 1, 6)]),
        (("S14", "revision_order"), &[(1, 1, 6)]),
    ];
    let result = verify_plan("space::outcome", expected, |group| {
        group.run(("S12", "content_mismatch"), mismatch);
        group.run(("S12", "regrowth"), regrowth);
        group.run(("S12", "benefit_evidence"), benefit_evidence);
        group.run(("S13", "revision_rejected"), memory_rejection);
        group.run(("S13", "read_failure"), memory_read_failure);
        group.run(("S13", "deleted_index"), deleted_index);
        group.run(("S14", "write_failure"), || persistence(Fault::Write));
        group.run(("S14", "unconfirmed_tail"), || persistence(Fault::Tail));
        group.run(("S14", "lost_response"), || persistence(Fault::Response));
        group.run(("S14", "stop_pending_cas"), || {
            stopped_checkpoint(Fault::Tail)
        });
        group.run(("S14", "stop_confirmed_cas"), || {
            stopped_checkpoint(Fault::Response)
        });
        group.run(("S14", "stale_image"), stale_image);
        group.run(("S14", "foreign_image"), foreign_image);
        group.run(("S14", "invalidated_tail"), invalid_tail);
        group.run(("S14", "migration_marker"), migration);
        group.run(("S14", "goal_block_first"), || goal_order(true));
        group.run(("S14", "goal_commit_first"), || goal_order(false));
        group.run(("S14", "deletion_order"), || lineage_order(true));
        group.run(("S14", "revision_order"), || lineage_order(false));
    });
    assert_eq!(result, Ok(()));
}
