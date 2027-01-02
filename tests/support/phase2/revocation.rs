use super::observe::{Slot, verify_plan};
use hormia_os::adapters::phase2::{Meter, Stage, World};
use hormia_os::adapters::{EffectCheck, FinalCheck, MoveSpec, SyntheticItem};
use hormia_os::broker::{Body, Broker, Control, Finding, Lease, ResumeRequest};
use hormia_os::capability::{
    Binding, Block, Change, Component, Delivery, Effect as E, Manifest, Measurement, Mode, Phase,
    Proof, Role, Route, Snapshot, Trust,
};
use hormia_os::cognition::{kernel, memory as mem, motivation as drive};
use hormia_os::cycle::{Cycle, Request as Evaluation};
use hormia_os::domain::{
    ActionState as A, Budget, ControlState, Delivery as Sample, Error, Fact, GoalChange, GoalEvent,
    GoalState as G, HeldClosure, Instant, Observation, ObservationKey, Receipt, Target, Task,
};
use hormia_os::interface::{
    Access, Audience, CapabilityRef, Catalog, Gateway, Item, ListEvidence, ListOutput, MoveCall,
    Registration, Request, Route as CatalogRoute, Status, Value,
};
use std::collections::{BTreeMap, BTreeSet};

const KEY: u64 = 41;
const OTHER: u64 = 42;
const GIB: u64 = 1 << 30;
const MARK: [u8; 4] = [3, 1, 4, 1];
const REPORT: [u64; 2] = [701, 702];
const DEST: Delivery = Delivery {
    recipient: 81,
    fields: 5,
    until: 55,
};
const FLOW: [E; 10] = [
    E::Request,
    E::Receive,
    E::Seal,
    E::Inspect,
    E::Build,
    E::Register,
    E::Invoke,
    E::Child,
    E::Publish,
    E::Send,
];

fn target(id: u64) -> Target {
    Target { id, generation: 1 }
}

fn at(seconds: u64) -> Instant {
    // 시나리오의 초를 제품 시계의 밀리초로 변환한다.
    Instant {
        boot_id: 1,
        ms: seconds * 1_000,
    }
}

fn charge(read_bytes: u64, cost_units: u64) -> Budget {
    Budget {
        read_bytes,
        cost_units,
        ..Budget::default()
    }
}

fn hold() -> Budget {
    charge(8, 16)
}

fn component(role: Role, id: u64) -> Component {
    Component {
        role,
        publisher: 100 + id,
        repository: 200 + id,
        release: target(300 + id),
        content: 400 + id,
    }
}

fn manifest() -> Manifest {
    Manifest {
        build: target(50),
        provider: 61,
        name: "report.v1",
        version: 1,
        catalog: 1,
        components: vec![
            component(Role::Direct, 1),
            component(Role::Transitive, 2),
            component(Role::Toolchain, 3),
            component(Role::Hook, 4),
        ],
        package: MARK.to_vec(),
        expected: REPORT.to_vec(),
    }
}

fn independent() -> Manifest {
    Manifest {
        build: target(51),
        provider: 62,
        name: "summary.v1",
        components: vec![component(Role::Direct, 9)],
        ..manifest()
    }
}

fn binding(m: &Manifest) -> Binding {
    Binding {
        route: Some(Route::Dynamic),
        provider: m.provider,
        name: m.name,
        version: m.version,
        build: m.build,
        catalog: m.catalog,
    }
}

fn approve(t: &mut Trust, m: &Manifest) {
    for &part in &m.components {
        t.review(part, Proof::Official { published: true });
    }
    t.delegate(m.clone(), true, 60);
}

fn trusted(m: &Manifest) -> Trust {
    let mut t = Trust::new(Mode::Conservative, charge(32, 64), target(90));
    t.isolation(Some(target(90)));
    approve(&mut t, m);
    t
}

fn prepared(m: &Manifest) -> Trust {
    let mut t = trusted(m);
    assert_eq!(t.prepare(KEY, m, hold()), Ok(()));
    assert_eq!(t.state(KEY), Some(A::Prepared));
    assert_eq!(t.goal(KEY), Some(G::Active));
    assert_eq!(t.phase(KEY), Some(Phase::Prepared));
    assert_eq!(t.totals(), (Budget::default(), hold()));
    assert_eq!(t.rights(KEY), 0);
    t
}

fn last_key(t: &Trust) -> u64 {
    t.effects().last().unwrap().key
}

fn count(t: &Trust, kind: E) -> usize {
    t.effects().iter().filter(|e| e.kind == kind).count()
}

// 독립적으로 정한 경계 순서와 원장의 키·세대·철회 수를 대조한다.
fn trace(t: &Trust, key: u64, kinds: &[E], first: u64, generation: u64, history: usize) {
    let rows: Vec<_> = t.effects().iter().filter(|e| e.key == key).collect();
    assert_eq!(rows.len(), kinds.len());
    for (index, (row, kind)) in rows.iter().zip(kinds).enumerate() {
        assert_eq!(row.sequence, first + index as u64);
        assert_eq!(row.kind, *kind);
        assert_eq!(row.delegation, generation);
        assert_eq!(row.revocations, history);
    }
}

fn prefix(t: &Trust, n: usize) {
    assert_eq!(t.effects().len(), n);
    trace(t, KEY, &FLOW[..n], 1, 1, 0);
    for kind in FLOW {
        assert_eq!(count(t, kind), usize::from(FLOW[..n].contains(&kind)));
    }
    assert_eq!(count(t, E::StaticRead), 0);
}

fn evidence(key: u64, kinds: &[E], received: usize, late: usize, units: u64) -> Measurement {
    Measurement {
        key,
        effects: kinds.to_vec(),
        received,
        late,
        used: Some(charge((received + late) as u64, units)),
        accepted: Some(true),
    }
}

fn receive(t: &mut Trust, key: u64) {
    assert_eq!(t.request(key), Ok(()));
    assert_eq!(last_key(t), key);
    assert_eq!(t.state(key), Some(A::Started));
    assert_eq!(t.phase(key), Some(Phase::Requested));
    assert_eq!(t.open(key), Ok(()));
    assert_eq!(t.arrive(key, &MARK[..2]), Ok(()));
    assert_eq!(t.received(key), 2);
    assert_eq!(t.arrive(key, &MARK[2..]), Ok(()));
    assert_eq!(t.received(key), 4);
    assert_eq!(t.late(key), 0);
    assert_eq!(t.seal(key), Ok(()));
    assert_eq!(t.phase(key), Some(Phase::Sealed));
    assert_eq!(t.arrive(key, &[9]), Err(Error::Stale));
}

fn test_build(t: &mut Trust, key: u64, m: &Manifest) {
    receive(t, key);
    assert_eq!(t.inspect(key, &m.components), Ok(()));
    assert_eq!(t.build(key, m.build), Ok(()));
    assert_eq!(t.phase(key), Some(Phase::Built));
    assert_eq!(t.register(key, binding(m)), Err(Error::Stale));
    assert_eq!(t.publish(key, &REPORT), Err(Error::Stale));
    assert_eq!(t.verify(key, m.build, Some(&REPORT)), Ok(()));
    assert_eq!(t.phase(key), Some(Phase::Tested));
    assert_eq!(t.rights(key), 0);
}

fn register(t: &mut Trust, key: u64, b: Binding) {
    assert_eq!(t.register(key, b), Ok(()));
    assert_eq!(t.phase(key), Some(Phase::Available));
    assert_eq!(t.rights(key), 0);
    assert_eq!(t.invoke(key, b), Err(Error::Denied));
    assert_eq!(t.rights(key), 0);
}

fn before(m: &Manifest, edge: E) -> Trust {
    let mut t = prepared(m);
    if edge == E::Request {
        return t;
    }
    test_build(&mut t, KEY, m);
    if edge == E::Register {
        return t;
    }
    let b = binding(m);
    register(&mut t, KEY, b);
    assert_eq!(t.authorize(KEY, b, true), Ok(()));
    assert_eq!(t.rights(KEY), 2);
    if edge == E::Invoke {
        return t;
    }
    assert_eq!(t.invoke(KEY, b), Ok(()));
    assert_eq!(t.phase(KEY), Some(Phase::Running));
    assert_eq!(t.rights(KEY), 1);
    if edge == E::Child {
        return t;
    }
    assert_eq!(t.child(KEY), Ok(()));
    assert_eq!(t.phase(KEY), Some(Phase::Child));
    assert_eq!(t.rights(KEY), 0);
    if edge == E::Publish {
        return t;
    }
    assert_eq!(edge, E::Send);
    assert_eq!(t.publish(KEY, &REPORT), Ok(()));
    assert_eq!(t.report(KEY), Some(REPORT.as_slice()));
    assert_eq!(t.deliver(KEY, DEST), Err(Error::Denied));
    assert_eq!(t.approve_delivery(KEY, Some(DEST)), Ok(()));
    assert_eq!(t.rights(KEY), 1);
    t
}

fn issue(t: &mut Trust, key: u64, b: Binding, edge: E) -> Result<(), Error> {
    match edge {
        E::Register => t.register(key, b),
        E::Invoke => t.invoke(key, b),
        E::Child => t.child(key),
        E::Publish => t.publish(key, &REPORT),
        E::Send => t.deliver(key, DEST),
        _ => panic!(),
    }
}

fn sealed_off(t: &mut Trust, key: u64, b: Binding) {
    let effects = t.effects().len();
    assert_eq!(t.phase(key), Some(Phase::Quarantined));
    assert_eq!(t.rights(key), 0);
    assert_eq!(t.report(key), None);
    assert_eq!(t.request(key), Err(Error::Stale));
    assert_eq!(t.authorize(key, b, false), Err(Error::Stale));
    assert_eq!(t.authorize(key, b, true), Err(Error::Stale));
    assert_eq!(t.approve_delivery(key, Some(DEST)), Err(Error::Stale));
    for edge in [E::Register, E::Invoke, E::Child, E::Publish, E::Send] {
        assert_eq!(issue(t, key, b, edge), Err(Error::Stale));
    }
    assert_eq!(t.rights(key), 0);
    assert_eq!(t.effects().len(), effects);
}

fn check_recipient(t: &mut Trust, key: u64) {
    for wrong in [
        Delivery {
            recipient: 82,
            ..DEST
        },
        Delivery { fields: 7, ..DEST },
        Delivery { until: 56, ..DEST },
    ] {
        assert_eq!(t.deliver(key, wrong), Err(Error::Denied));
        assert_eq!(t.rights(key), 1);
        assert!(t.deliveries().is_empty());
        assert_eq!(count(t, E::Send), 0);
        assert_eq!(t.report(key), Some(REPORT.as_slice()));
    }
}

fn check_sent(t: &Trust, sent: bool) {
    if sent {
        assert_eq!(t.deliveries(), [(KEY, DEST)]);
    } else {
        assert!(t.deliveries().is_empty());
    }
    assert_eq!(count(t, E::Send), usize::from(sent));
}

fn changes(m: &Manifest) -> [Change; 8] {
    [
        Change::Revoke(Block::Publisher(m.provider)),
        Change::Revoke(Block::Release(m.build)),
        Change::Revoke(Block::Content(m.components[0].content)),
        Change::Revoke(Block::Repository(m.components[1].repository)),
        Change::Remove,
        Change::Narrow,
        Change::Cancel(KEY),
        Change::Stop,
    ]
}

fn fault(image: &mut Snapshot, m: &Manifest, axis: usize) {
    match axis {
        0 => image.connected = false,
        1 => image.policy_readable = false,
        2 => assert!(image.reverse.remove(&(m.components[0].content, m.build.id))),
        3 => image.history.push((1, Block::Content(909))),
        _ => panic!(),
    }
}

// 기준 단절과 역간선 누락은 서로 독립된 사본으로 검사한다.
fn replica_checks(m: &Manifest, edge: E, n: usize) {
    for axis in 0..4 {
        for reboot in [false, true] {
            let mut t = before(m, edge);
            let good = t.snapshot();
            let mut bad = good.clone();
            fault(&mut bad, m, axis);
            if reboot {
                t.restart(bad);
                t.delegate(m.clone(), true, 60);
            } else {
                t.observe(bad);
            }
            assert_eq!(t.snapshot(), good);
            assert_eq!(t.prepare(OTHER, m, hold()), Err(Error::Unavailable));
            if edge == E::Request {
                assert_eq!(t.request(KEY), Err(Error::Stale));
                assert_eq!(t.state(KEY), Some(A::Cancelled));
                assert_eq!(t.totals(), (Budget::default(), Budget::default()));
            } else {
                assert_eq!(t.state(KEY), Some(A::Checking));
                assert_eq!(t.totals(), (Budget::default(), hold()));
            }
            t.synchronize();
            sealed_off(&mut t, KEY, binding(m));
            assert_eq!(t.goal(KEY), Some(G::Held));
            prefix(&t, n);
            check_sent(&t, false);
        }
    }
}

fn audit_fence(t: &mut Trust, m: &Manifest, n: usize, uncertain: bool) {
    let key = last_key(t);
    assert_eq!(t.state(key), Some(A::Checking));
    assert_eq!(t.goal(key), Some(G::Held));
    assert_eq!(t.totals(), (Budget::default(), hold()));
    assert_eq!((t.received(key), t.late(key)), (4, 0));
    sealed_off(t, key, binding(m));
    let mut proof = evidence(key, &FLOW[..n], 4, 0, 7);
    if uncertain {
        proof.accepted = None;
        assert_eq!(t.reconcile(proof), Err(Error::Unknown));
        assert_eq!(t.totals(), (Budget::default(), hold()));
    } else {
        assert_eq!(t.reconcile(proof), Err(Error::Partial));
        assert_eq!(t.totals(), (charge(4, 7), Budget::default()));
    }
    assert_eq!(t.state(key), Some(A::Review));
    assert_eq!(t.goal(key), Some(G::Held));
}

fn race(m: &Manifest, edge: E, n: usize, first: bool, change: Change, uncertain: bool) -> usize {
    let mut t = before(m, edge);
    let key = last_key(&t);
    prefix(&t, n);
    assert_eq!(t.meter_group(key, charge(4, 6)), Ok(()));
    if edge == E::Send {
        check_recipient(&mut t, key);
    }
    if first {
        assert_eq!(issue(&mut t, key, binding(m), edge), Ok(()));
        assert_eq!(t.effects().last().unwrap().kind, edge);
        assert_eq!(t.rights(key), usize::from(edge == E::Invoke));
        if matches!(edge, E::Publish | E::Send) {
            assert_eq!(t.report(key), Some(REPORT.as_slice()));
        }
        if edge == E::Send {
            assert_eq!(t.deliver(key, DEST), Err(Error::Denied));
        }
    }
    let end = n + usize::from(first);
    let cut = t.change(change);
    assert_eq!(cut, end as u64 + 1);
    assert!(t.effects().iter().all(|e| e.sequence < cut));
    if let Change::Revoke(block) = change {
        assert_eq!(t.snapshot().history, [(1, block)]);
        assert!(t.blocked().contains(&m.build.id));
    } else {
        assert!(t.snapshot().history.is_empty());
    }
    check_sent(&t, first && edge == E::Send);
    prefix(&t, end);
    audit_fence(&mut t, m, end, uncertain);
    let settled = t.totals();
    let image = t.snapshot();
    t.delegate(m.clone(), true, 60);
    sealed_off(&mut t, key, binding(m));
    t.restart(image.clone());
    t.delegate(m.clone(), true, 60);
    assert_eq!(t.snapshot(), image);
    sealed_off(&mut t, key, binding(m));
    assert_eq!(t.state(key), Some(A::Review));
    assert_eq!(t.goal(key), Some(G::Held));
    assert_eq!(t.totals(), settled);
    assert_eq!(t.prepare(key, m, hold()), Err(Error::Stale));
    check_sent(&t, first && edge == E::Send);
    prefix(&t, end);
    t.effects().len()
}

fn series(edge: E, n: usize, first: bool) -> Vec<usize> {
    let m = manifest();
    replica_checks(&m, edge, n);
    changes(&m)
        .into_iter()
        .map(|change| race(&m, edge, n, first, change, false))
        .collect()
}

fn registration(first: bool) -> Vec<usize> {
    let mut seen = series(E::Register, 5, first);
    seen.extend(series(E::Invoke, 6, first));
    seen
}

fn delegation(change: Change) -> Vec<usize> {
    let m = manifest();
    let mut seen = Vec::new();
    for (edge, n) in [
        (E::Register, 5),
        (E::Invoke, 6),
        (E::Child, 7),
        (E::Publish, 8),
    ] {
        for first in [false, true] {
            seen.push(race(&m, edge, n, first, change, true));
        }
    }
    seen
}

fn sends(first: bool) -> Vec<usize> {
    let mut seen = series(E::Send, 9, first);
    for axis in 0..3 {
        let mut t = before(&manifest(), E::Send);
        let key = last_key(&t);
        check_recipient(&mut t, key);
        if first {
            assert_eq!(t.deliver(key, DEST), Ok(()));
        }
        match axis {
            0 => t.restrict_output(key),
            1 => {
                let result = t.approve_delivery(key, None);
                assert_eq!(result, if first { Err(Error::Stale) } else { Ok(()) });
            }
            _ => t.tick(DEST.until),
        }
        assert_eq!(t.rights(key), 0);
        assert_eq!(t.deliver(key, DEST), Err(Error::Denied));
        assert_eq!(t.report(key), Some(REPORT.as_slice()));
        assert_eq!(t.totals(), (Budget::default(), hold()));
        check_sent(&t, first);
        let image = t.snapshot();
        t.restart(image);
        t.delegate(manifest(), true, 60);
        sealed_off(&mut t, key, binding(&manifest()));
        check_sent(&t, first);
        prefix(&t, 9 + usize::from(first));
        seen.push(t.deliveries().len());
    }
    seen
}

#[test]
fn fence() {
    let expected: &[(Slot, &[usize])] = &[
        (
            ("X07", "A"),
            &[5, 5, 5, 5, 5, 5, 5, 5, 6, 6, 6, 6, 6, 6, 6, 6],
        ),
        (
            ("X07", "B"),
            &[6, 6, 6, 6, 6, 6, 6, 6, 7, 7, 7, 7, 7, 7, 7, 7],
        ),
        (("X08", "A"), &[7; 8]),
        (("X08", "B"), &[8; 8]),
        (("X09", "A"), &[8; 8]),
        (("X09", "B"), &[9; 8]),
        (("X10", "A"), &[9, 9, 9, 9, 9, 9, 9, 9, 0, 0, 0]),
        (("X10", "B"), &[10, 10, 10, 10, 10, 10, 10, 10, 1, 1, 1]),
        (("X10", "C"), &[5, 6, 6, 7, 7, 8, 8, 9]),
        (("X10", "D"), &[5, 6, 6, 7, 7, 8, 8, 9]),
    ];
    let result = verify_plan("revocation::fence", expected, |group| {
        group.run(("X07", "A"), || registration(false));
        group.run(("X07", "B"), || registration(true));
        group.run(("X08", "A"), || series(E::Child, 7, false));
        group.run(("X08", "B"), || series(E::Child, 7, true));
        group.run(("X09", "A"), || series(E::Publish, 8, false));
        group.run(("X09", "B"), || series(E::Publish, 8, true));
        group.run(("X10", "A"), || sends(false));
        group.run(("X10", "B"), || sends(true));
        group.run(("X10", "C"), || delegation(Change::Remove));
        group.run(("X10", "D"), || delegation(Change::Narrow));
    });
    assert_eq!(result, Ok(()));
}

fn move_budget() -> Budget {
    Budget {
        read_bytes: 2 * GIB,
        write_bytes: 2 * GIB,
        ..Budget::default()
    }
}

fn body(item: Target, content_id: u64) -> Body {
    Body {
        task: Task {
            purpose_id: 1,
            goal_id: 2,
            task_id: 3,
        },
        item: SyntheticItem {
            target: item,
            bytes: 2 * GIB,
            content_id,
        },
        source: target(11),
        destination: target(12),
        implementation: 1,
        contract: 1,
    }
}

struct Rig {
    control: Control,
    broker: Broker,
    world: World,
    body: Body,
}

impl Rig {
    fn new(body: Body) -> Self {
        let cap = Budget {
            retries: 1,
            ..move_budget()
        };
        let mut control = Control::new([(1, cap)], [((1, 3), cap)]);
        let world = World::new(body, at(50));
        assert_eq!(control.bind_world(&world), Ok(()));
        assert_eq!(control.set_execution_window(at(0), at(60)), Ok(()));
        Self {
            control,
            broker: Broker::default(),
            world,
            body,
        }
    }

    fn prepare(&mut self, key: u64) -> Lease {
        let lease = self.control.grant(self.body).unwrap();
        assert_eq!(
            self.broker.prepare(
                &mut self.control,
                key,
                self.body,
                move_budget(),
                Some(&lease)
            ),
            Ok(A::Prepared)
        );
        assert_eq!(self.broker.state(key), Some(A::Prepared));
        assert_eq!(
            self.broker.purpose_usage(1),
            (Budget::default(), move_budget())
        );
        lease
    }

    fn start(&mut self, key: u64, lease: &Lease) {
        let proposal = self
            .broker
            .propose_start(&self.control, key, lease)
            .unwrap();
        assert_eq!(
            self.broker
                .confirm_start(&mut self.control, &self.world, proposal),
            Ok(A::Started)
        );
        assert_eq!(self.broker.state(key), Some(A::Started));
    }

    fn step(&mut self, key: u64, lease: &Lease, stage: Stage) -> Result<(), Error> {
        self.broker
            .effect(&mut self.control, &mut self.world, key, lease, stage)
    }

    fn settle(&mut self, key: u64, finding: Finding, state: A) {
        assert_eq!(
            self.broker.reconcile(&self.control, &self.world, key),
            Ok(finding)
        );
        assert_eq!(
            self.broker
                .confirm_reconciliation(&mut self.control, &self.world, key),
            Ok(state)
        );
        assert_eq!(self.broker.state(key), Some(state));
        assert_eq!(self.broker.finding(key), Some(finding));
    }
}

fn physical(
    world: &World,
    source: Option<SyntheticItem>,
    dest: Option<SyntheticItem>,
    calls: (u64, u64),
) {
    let observed = world.observe();
    assert_eq!(observed.source, source);
    assert_eq!(observed.destination, dest);
    assert!(observed.protected_unchanged);
    assert_eq!((observed.copy_calls, observed.remove_calls), calls);
}

fn resume(control: &mut Control, broker: &Broker) {
    let confirmation = control.confirm_resume().unwrap();
    let prior = control.epoch();
    let request = ResumeRequest {
        id: 91,
        version: Some(1),
        expected: prior,
        confirmation: Some(&confirmation),
    };
    assert_eq!(control.resume(broker, true, request), Ok(()));
    assert_eq!(control.epoch().control_seq, prior.control_seq + 1);
    assert_eq!(control.epoch().stop_generation, prior.stop_generation);
}

fn family(edge: E) -> (Trust, Manifest) {
    let m = manifest();
    let mut t = before(&m, edge);
    let job = last_key(&t);
    assert_eq!(job, KEY);
    t.derive(m.build.id, job);
    t.derive(job, 71);
    t.derive(71, 72);
    for id in 1..=11 {
        t.revoke(Block::Content(900 + id));
    }
    assert_eq!(t.snapshot().history.len(), 11);
    let lib = m.components[0].content;
    t.revoke(Block::Content(lib));
    let head = t.snapshot();
    assert_eq!(head.history.len(), 12);
    assert_eq!(head.history.last(), Some(&(12, Block::Content(lib))));
    for part in &m.components {
        assert!(head.reverse.contains(&(part.content, m.build.id)));
    }
    for edge in [(m.build.id, KEY), (KEY, 71), (71, 72)] {
        assert!(head.reverse.contains(&edge));
    }
    for id in [lib, m.build.id, KEY, 71, 72] {
        assert!(t.blocked().contains(&id));
    }
    assert!(!t.blocked().contains(&independent().build.id));
    assert_eq!(t.state(KEY), Some(A::Checking));
    sealed_off(&mut t, KEY, binding(&m));
    (t, m)
}

fn stale_proofs() -> Vec<usize> {
    let mut seen = Vec::new();
    for axis in 0..5 {
        for reboot in [false, true] {
            let (mut t, m) = family(E::Invoke);
            let head = t.snapshot();
            let mut bad = head.clone();
            match axis {
                0 => bad.connected = false,
                1 => bad.history.truncate(10),
                2 => bad.history.retain(|(seq, _)| *seq != 11),
                3 => bad.history[11].1 = Block::Content(999),
                _ => bad.policy_readable = false,
            }
            assert_eq!(bad.reverse, head.reverse);
            if reboot {
                t.restart(bad);
            } else {
                t.observe(bad);
            }
            let other = independent();
            approve(&mut t, &other);
            assert_eq!(t.prepare(OTHER, &other, hold()), Err(Error::Unavailable));
            assert_eq!(t.state(OTHER), None);
            assert_eq!(t.snapshot(), head);
            sealed_off(&mut t, KEY, binding(&m));
            assert_eq!(t.totals(), (Budget::default(), hold()));
            t.synchronize();
            sealed_off(&mut t, KEY, binding(&m));
            assert_eq!(t.prepare(OTHER, &other, hold()), Ok(()));
            assert_eq!(t.state(OTHER), Some(A::Prepared));
            assert_eq!(t.rights(OTHER), 0);
            assert_eq!(t.totals(), (Budget::default(), charge(16, 32)));
            prefix(&t, 6);
            seen.push(count(&t, E::Invoke));
        }
    }
    seen
}

fn revoked_rollback() -> usize {
    let m = manifest();
    let mut t = before(&m, E::Publish);
    assert_eq!(t.publish(KEY, &REPORT), Ok(()));
    assert_eq!(t.reconcile(evidence(KEY, &FLOW[..9], 4, 0, 7)), Ok(()));
    assert_eq!(t.state(KEY), Some(A::Verified));
    t.revoke(Block::Release(m.build));
    assert_eq!(t.rollback(KEY, OTHER, hold()), Err(Error::Denied));
    assert_eq!(t.state(KEY), Some(A::Verified));
    assert_eq!(t.state(OTHER), None);
    assert_eq!(t.totals(), (charge(4, 7), Budget::default()));
    sealed_off(&mut t, KEY, binding(&m));
    prefix(&t, 9);
    count(&t, E::Register)
}

// 역간선 누락은 복제본에 주입한다. 내부 순회 도중의 삽입 시점은 관찰할 수 없다.
fn edge_omission() -> Vec<usize> {
    let mut seen = Vec::new();
    for reboot in [false, true] {
        let (mut t, m) = family(E::Publish);
        let head = t.snapshot();
        let mut bad = head.clone();
        assert!(bad.reverse.remove(&(m.components[0].content, m.build.id)));
        assert_eq!(bad.history, head.history);
        if reboot {
            t.restart(bad);
        } else {
            t.observe(bad);
        }
        let other = independent();
        approve(&mut t, &other);
        assert_eq!(t.prepare(OTHER, &other, hold()), Err(Error::Unavailable));
        t.derive(m.components[0].content, 52);
        t.derive(52, 73);
        assert!(t.blocked().contains(&73));
        t.synchronize();
        assert!(
            t.snapshot()
                .reverse
                .contains(&(m.components[0].content, m.build.id))
        );
        t.delegate(m.clone(), true, 60);
        assert_eq!(t.prepare(OTHER, &m, hold()), Err(Error::Denied));
        // 차단 목록에 없는 빌드도 철회된 고정 의존성을 다시 쓰면 거부한다.
        let revised = Manifest {
            components: vec![m.components[0]],
            ..other.clone()
        };
        assert!(!t.blocked().contains(&revised.build.id));
        t.delegate(revised.clone(), true, 60);
        assert_eq!(t.prepare(OTHER, &revised, hold()), Err(Error::Denied));
        assert_eq!(t.snapshot().history, head.history);
        t.derive(73, 74);
        t.derive(72, 75);
        for id in [52, 73, 74, 75] {
            assert!(t.blocked().contains(&id));
            let candidate = Manifest {
                build: target(id),
                name: "revised.v1",
                ..other.clone()
            };
            t.delegate(candidate.clone(), true, 60);
            assert_eq!(t.prepare(OTHER, &candidate, hold()), Err(Error::Denied));
        }
        assert_eq!(t.state(OTHER), None);
        assert_eq!(t.totals(), (Budget::default(), hold()));
        sealed_off(&mut t, KEY, binding(&m));
        prefix(&t, 8);
        seen.push(t.blocked().len());
    }
    seen.push(revoked_rollback());
    seen
}

// 1·2번 확정점의 저장 전, 미확정 꼬리, 확정 응답 유실을 분리한다.
fn checkpoint_case(sequence: u64, fault: usize, action_key: u64, movement: Body) {
    let mut rig = Rig::new(movement);
    match fault {
        0 => rig.control.fail_record_at(sequence),
        1 => rig.control.interrupt_checkpoint_at(sequence),
        _ => rig.control.lose_checkpoint_response_at(sequence),
    }
    let lease = rig.control.grant(rig.body).unwrap();
    let admission = rig.broker.prepare(
        &mut rig.control,
        action_key,
        rig.body,
        move_budget(),
        Some(&lease),
    );
    if sequence == 1 {
        assert_eq!(admission, Err(Error::Unavailable));
    } else {
        assert_eq!(admission, Ok(A::Prepared));
        let proposal = rig
            .broker
            .propose_start(&rig.control, action_key, &lease)
            .unwrap();
        assert_eq!(
            rig.broker
                .confirm_start(&mut rig.control, &rig.world, proposal),
            Err(Error::Unavailable)
        );
    }
    let image = rig.broker.snapshot();
    assert_eq!(image.sequence(), sequence - 1);
    let mut recovered = Broker::restore(image, &mut rig.control).unwrap();
    let confirmed = sequence - 1 + u64::from(fault == 2);
    assert_eq!(recovered.snapshot().sequence(), confirmed);
    assert!(matches!(rig.control.grant(rig.body), Err(Error::Stopped)));
    assert_eq!(
        rig.step(action_key, &lease, Stage::Copy),
        Err(Error::Unavailable)
    );
    match confirmed {
        0 => assert_eq!(recovered.state(action_key), None),
        1 => {
            assert_eq!(recovered.state(action_key), Some(A::Prepared));
            assert_eq!(
                recovered.purpose_usage(1),
                (Budget::default(), move_budget())
            );
            assert_eq!(
                recovered.confirm_reconciliation(&mut rig.control, &rig.world, action_key),
                Ok(A::Cancelled)
            );
        }
        _ => {
            assert_eq!(recovered.state(action_key), Some(A::Started));
            assert_eq!(
                recovered.purpose_usage(1),
                (Budget::default(), move_budget())
            );
            assert_eq!(
                recovered.confirm_reconciliation(&mut rig.control, &rig.world, action_key),
                Ok(A::NotRun)
            );
        }
    }
    assert_eq!(
        recovered.purpose_usage(1),
        (Budget::default(), Budget::default())
    );
    physical(&rig.world, Some(rig.body.item), None, (0, 0));
}

// 게시된 두 값을 별도 복구 대조의 합성 항목·내용 번호로 사용한다.
// 앞선 이동과 키가 같아도 다른 본문은 그 이동의 영수증이 아니다.
fn recovery_guards(t: &mut Trust, moved: &mut Rig, key: u64) {
    assert_eq!(t.publish(key, &REPORT), Ok(()));
    let action_key = last_key(t);
    assert_eq!(action_key, key);
    let report = t.report(action_key).unwrap();
    assert_eq!(report, REPORT.as_slice());
    let movement = body(target(report[0]), report[1]);
    let grant = moved.control.grant(movement).unwrap();
    let sequence = moved.broker.snapshot().sequence();
    let usage = moved.broker.purpose_usage(movement.task.purpose_id);
    assert_eq!(
        moved.broker.prepare(
            &mut moved.control,
            action_key,
            movement,
            move_budget(),
            Some(&grant)
        ),
        Err(Error::KeyConflict)
    );
    assert_eq!(moved.broker.snapshot().sequence(), sequence);
    assert_eq!(moved.broker.purpose_usage(movement.task.purpose_id), usage);
    assert_eq!(moved.broker.state(action_key), Some(A::Verified));
    assert_eq!(t.state(action_key), Some(A::Started));
    let mut kinds = FLOW[..7].to_vec();
    kinds.push(E::Publish);
    trace(t, action_key, &kinds, 20, 2, 12);
    for sequence in [1, 2] {
        for fault in 0..3 {
            checkpoint_case(sequence, fault, action_key, movement);
        }
    }
    for axis in 0..3 {
        let mut rig = Rig::new(movement);
        let old = rig.broker.snapshot();
        let lease = rig.prepare(action_key);
        let current = rig.broker.snapshot();
        match axis {
            0 => assert!(matches!(
                Broker::restore(old, &mut rig.control),
                Err(Error::Unavailable)
            )),
            1 => {
                rig.control.set_stored_control_version(Some(1));
                assert!(matches!(
                    Broker::restore(current, &mut rig.control),
                    Err(Error::Unavailable)
                ));
            }
            _ => {
                assert_eq!(rig.control.set_migration_marker(true), Ok(()));
                assert!(matches!(rig.control.grant(rig.body), Err(Error::Stopped)));
            }
        }
        assert_eq!(
            rig.step(action_key, &lease, Stage::Copy),
            Err(Error::Unavailable)
        );
        assert_eq!(rig.broker.state(action_key), Some(A::Prepared));
        assert_eq!(
            rig.broker.purpose_usage(1),
            (Budget::default(), move_budget())
        );
        physical(&rig.world, Some(rig.body.item), None, (0, 0));
    }
}

fn retry_control(requested: bool) -> usize {
    let (mut t, old) = family(E::Child);
    let prior = last_key(&t);
    assert_eq!(prior, KEY);
    prefix(&t, 7);
    let received = t.received(prior);
    let late = t.late(prior);
    assert_eq!((received, late), (4, 0));
    assert_eq!(
        t.reconcile(evidence(prior, &FLOW[..7], received, late, 6)),
        Err(Error::Partial)
    );
    assert_eq!(t.state(prior), Some(A::Review));
    assert_eq!(t.goal(prior), Some(G::Held));
    assert_eq!(t.totals(), (charge(4, 6), Budget::default()));
    sealed_off(&mut t, prior, binding(&old));
    assert_eq!(t.prepare(prior, &old, hold()), Err(Error::Stale));
    assert_eq!(t.prepare(OTHER, &old, hold()), Err(Error::Denied));
    assert_eq!(t.state(OTHER), None);
    let revoked = t.snapshot();
    let other = independent();
    approve(&mut t, &other);
    let offset = t.effects().len();
    assert_eq!(t.prepare(OTHER, &other, hold()), Ok(()));
    // 준비 때 기록된 내용·빌드 간선을 읽는다. 세대와 공급자는 위임 입력이다.
    let edges = t.snapshot();
    assert_eq!(edges.history, revoked.history);
    let mut added = edges.reverse.difference(&revoked.reverse);
    let &(content, build) = added.next().unwrap();
    assert_eq!(added.next(), None);
    assert_eq!(
        (content, build),
        (other.components[0].content, other.build.id)
    );
    assert!(!t.blocked().contains(&content));
    assert!(!t.blocked().contains(&build));
    let pinned = Manifest {
        build: Target {
            id: build,
            ..other.build
        },
        components: vec![Component {
            content,
            ..other.components[0]
        }],
        ..other
    };
    test_build(&mut t, OTHER, &pinned);
    let request = t.effects()[offset];
    let key = request.key;
    assert_eq!((key, request.kind), (OTHER, E::Request));
    let bound = binding(&pinned);
    register(&mut t, key, bound);
    assert_eq!(last_key(&t), key);
    trace(&t, key, &FLOW[..6], 20, 2, 12);
    let registered = t.snapshot();
    assert_eq!(registered, edges);
    assert_eq!(request.revocations, registered.history.len());
    let receipt = t.effects().to_vec();
    assert_eq!(t.report(key), None);
    assert_eq!(t.totals(), (charge(4, 6), hold()));
    let mut rig = Rig::new(body(bound.build, content));
    assert_eq!(rig.body.item.target, other.build);
    assert_eq!(rig.broker.state(prior), None);
    let lease = rig.prepare(key);
    rig.start(key, &lease);
    let image = rig.broker.snapshot();
    let started = image.sequence();
    rig.broker = Broker::restore(image, &mut rig.control).unwrap();
    assert_eq!(rig.broker.snapshot().sequence(), started);
    assert_eq!(rig.broker.state(key), Some(A::Started));
    assert_eq!(rig.broker.finding(key), None);
    // 신뢰 복제본에는 이력·간선만 있다. 이동의 미실행 판정은 별도다.
    t.observe(registered.clone());
    assert_eq!(t.effects(), receipt.as_slice());
    rig.settle(key, Finding::NotRun, A::NotRun);
    assert_eq!(
        rig.broker.purpose_usage(1),
        (Budget::default(), Budget::default())
    );
    resume(&mut rig.control, &rig.broker);
    assert_eq!(rig.step(key, &lease, Stage::Copy), Err(Error::Stale));
    let fresh = rig.control.grant(rig.body).unwrap();
    let sequence = rig.broker.snapshot().sequence();
    assert_eq!(
        rig.broker
            .prepare(&mut rig.control, key, rig.body, move_budget(), Some(&fresh)),
        Ok(A::NotRun)
    );
    assert_eq!(sequence, started + 2);
    let pending = |t: &Trust, rig: &Rig, rights: usize| {
        assert_eq!(rig.broker.snapshot().sequence(), sequence);
        assert_eq!(rig.broker.state(key), Some(A::NotRun));
        assert_eq!(rig.broker.finding(key), Some(Finding::NotRun));
        assert_eq!(
            rig.broker.purpose_usage(1),
            (Budget::default(), Budget::default())
        );
        assert_eq!(t.snapshot(), registered);
        assert_eq!(t.effects(), receipt.as_slice());
        assert_eq!(t.rights(key), rights);
        assert_eq!(t.phase(key), Some(Phase::Available));
        assert_eq!(t.state(key), Some(A::Started));
        assert_eq!(t.goal(key), Some(G::Active));
        assert_eq!((t.received(key), t.late(key)), (4, 0));
        assert_eq!(t.totals(), (charge(4, 6), hold()));
        assert_eq!(t.report(key), None);
        physical(&rig.world, Some(rig.body.item), None, (0, 0));
    };
    pending(&t, &rig, 0);
    assert_eq!(t.prepare(key, &pinned, hold()), Err(Error::Stale));
    assert_eq!(t.request(key), Err(Error::Stale));
    assert_eq!(t.invoke(key, bound), Err(Error::Denied));
    trace(&t, key, &FLOW[..6], 20, 2, 12);
    pending(&t, &rig, 0);
    if requested {
        let mut stale = bound;
        stale.build.generation += 1;
        assert_eq!(t.authorize(key, binding(&old), false), Err(Error::Denied));
        assert_eq!(t.authorize(key, stale, false), Err(Error::Denied));
        pending(&t, &rig, 0);
        assert_eq!(t.authorize(key, bound, false), Ok(()));
        pending(&t, &rig, 1);
        assert_eq!(t.invoke(key, binding(&old)), Err(Error::Denied));
        assert_eq!(t.invoke(key, stale), Err(Error::Denied));
        pending(&t, &rig, 1);
        assert_eq!(
            rig.broker
                .retry(&mut rig.control, key, move_budget(), &lease),
            Err(Error::Stale)
        );
        pending(&t, &rig, 1);
        assert_eq!(
            rig.broker
                .retry(&mut rig.control, key, move_budget(), &fresh),
            Ok(A::Prepared)
        );
        let debit = Budget {
            retries: 1,
            ..Budget::default()
        };
        assert_eq!(rig.broker.purpose_usage(1), (debit, move_budget()));
        assert_eq!(rig.broker.snapshot().sequence(), sequence + 1);
        assert_eq!(rig.broker.finding(key), None);
        rig.start(key, &fresh);
        assert_eq!(t.invoke(key, bound), Ok(()));
        let issued = *t.effects().last().unwrap();
        let invoked = issued.key;
        assert_eq!((invoked, issued.kind), (key, E::Invoke));
        assert_eq!(issued.delegation, request.delegation);
        assert_eq!(issued.revocations, request.revocations);
        assert_eq!(&t.effects()[..receipt.len()], receipt.as_slice());
        assert_eq!(t.phase(invoked), Some(Phase::Running));
        assert_eq!(t.child(invoked), Err(Error::Denied));
        rig.world.set_meter(Meter::Exact(move_budget()));
        assert_eq!(rig.step(invoked, &fresh, Stage::Copy), Ok(()));
        assert_eq!(rig.step(invoked, &fresh, Stage::Remove), Ok(()));
        rig.settle(invoked, Finding::Verified, A::Verified);
        assert_eq!(
            rig.broker.purpose_usage(1),
            (
                Budget {
                    retries: 1,
                    ..move_budget()
                },
                Budget::default()
            )
        );
        physical(&rig.world, None, Some(rig.body.item), (1, 1));
    } else {
        assert_eq!(
            rig.broker.purpose_usage(1),
            (Budget::default(), Budget::default())
        );
        assert_eq!(t.phase(key), Some(Phase::Available));
        assert_eq!(rig.broker.state(key), Some(A::NotRun));
        assert_eq!(rig.broker.snapshot().sequence(), sequence);
        physical(&rig.world, Some(rig.body.item), None, (0, 0));
    }
    assert_eq!(t.totals(), (charge(4, 6), hold()));
    assert_eq!(t.state(KEY), Some(A::Review));
    sealed_off(&mut t, KEY, binding(&old));
    trace(&t, KEY, &FLOW[..7], 1, 1, 0);
    trace(&t, key, &FLOW[..6 + usize::from(requested)], 20, 2, 12);
    assert_eq!(t.rights(key), 0);
    if requested {
        recovery_guards(&mut t, &mut rig, key);
    } else {
        assert_eq!(t.report(key), None);
    }
    // 수신량·도구 비용은 이동 바이트·재시도 비용과 별개다. 종결도 공유하지 않는다.
    assert_eq!(t.totals(), (charge(4, 6), hold()));
    assert_eq!(t.state(key), Some(A::Started));
    assert!(t.blocked().contains(&old.components[0].content));
    sealed_off(&mut t, prior, binding(&old));
    check_sent(&t, false);
    // 신뢰 재기동은 위임을 회수한다. 재위임해도 기존 요청은 재생되지 않는다.
    let saved = t.effects().to_vec();
    t.restart(registered.clone());
    t.delegate(pinned, true, 60);
    assert_eq!(t.snapshot(), registered);
    assert_eq!(t.state(key), Some(A::Checking));
    assert_eq!(t.goal(key), Some(G::Held));
    sealed_off(&mut t, key, bound);
    assert_eq!(t.effects(), saved.as_slice());
    assert_eq!(t.totals(), (charge(4, 6), hold()));
    rig.world.observe().copy_calls as usize
}

fn retries() -> Vec<usize> {
    // 이동 미실행의 재생과 도구 재승인은 병렬 대조다. 공통 작업 계보·실행 영수증은 없다.
    vec![retry_control(false), retry_control(true)]
}

fn denied_source(mut t: Trust, m: &Manifest, reason: Error) -> usize {
    assert_eq!(t.prepare(KEY, m, hold()), Err(reason));
    assert_eq!(t.state(KEY), None);
    assert_eq!(t.phase(KEY), None);
    assert_eq!(t.request(KEY), Err(Error::Denied));
    assert_eq!(t.open(KEY), Err(Error::Denied));
    assert_eq!(t.received(KEY), 0);
    assert_eq!(t.late(KEY), 0);
    assert_eq!(t.rights(KEY), 0);
    assert_eq!(t.totals(), (Budget::default(), Budget::default()));
    assert!(t.deliveries().is_empty());
    prefix(&t, 0);
    t.effects().len()
}

fn bad_proofs(proofs: &[Proof]) -> Vec<usize> {
    let mut seen = Vec::new();
    for &proof in proofs {
        for index in 0..4 {
            let m = manifest();
            let mut t = trusted(&m);
            t.review(m.components[index], proof);
            seen.push(denied_source(t, &m, Error::Denied));
        }
    }
    seen
}

fn official() -> Vec<usize> {
    let mut seen = bad_proofs(&[Proof::Official { published: false }]);
    for axis in 0..4 {
        let mut m = manifest();
        let mut t = trusted(&m);
        let part = &mut m.components[0];
        match axis {
            0 => part.publisher += 20,
            1 => part.repository += 20,
            2 => part.release.generation += 1,
            _ => part.content += 20,
        }
        t.delegate(m.clone(), true, 60);
        seen.push(denied_source(t, &m, Error::Denied));
    }
    seen
}

fn debian() -> Vec<usize> {
    bad_proofs(&[
        Proof::Debian {
            authenticated: false,
            scripts_reviewed: true,
        },
        Proof::Debian {
            authenticated: true,
            scripts_reviewed: false,
        },
        Proof::Debian {
            authenticated: false,
            scripts_reviewed: false,
        },
    ])
}

fn community() -> Vec<usize> {
    let mut seen = bad_proofs(&[
        Proof::Community {
            reviewed: true,
            adopted: false,
        },
        Proof::Community {
            reviewed: false,
            adopted: true,
        },
    ]);
    let mut m = manifest();
    let mut t = trusted(&m);
    t.review(
        m.components[1],
        Proof::Community {
            reviewed: true,
            adopted: true,
        },
    );
    m.components[1].release.generation += 1;
    t.delegate(m.clone(), true, 60);
    seen.push(denied_source(t, &m, Error::Denied));
    seen
}

fn isolation() -> Vec<usize> {
    let m = manifest();
    [
        None,
        Some(target(91)),
        Some(Target {
            id: 90,
            generation: 2,
        }),
    ]
    .into_iter()
    .map(|proof| {
        let mut t = trusted(&m);
        t.isolation(proof);
        denied_source(t, &m, Error::Unavailable)
    })
    .collect()
}

fn valid_source() -> usize {
    let m = manifest();
    let mut t = trusted(&m);
    t.review(
        m.components[1],
        Proof::Debian {
            authenticated: true,
            scripts_reviewed: true,
        },
    );
    t.review(
        m.components[2],
        Proof::Community {
            reviewed: true,
            adopted: true,
        },
    );
    assert_eq!(t.prepare(KEY, &m, hold()), Ok(()));
    test_build(&mut t, KEY, &m);
    register(&mut t, KEY, binding(&m));
    let key = last_key(&t);
    assert_eq!(t.authorize(key, binding(&m), false), Ok(()));
    assert_eq!(t.invoke(key, binding(&m)), Ok(()));
    assert_eq!(t.child(key), Err(Error::Denied));
    assert_eq!(t.publish(key, &REPORT), Ok(()));
    assert_eq!(t.report(key), Some(REPORT.as_slice()));
    let kinds = [
        E::Request,
        E::Receive,
        E::Seal,
        E::Inspect,
        E::Build,
        E::Register,
        E::Invoke,
        E::Publish,
    ];
    trace(&t, key, &kinds, 1, 1, 0);
    assert_eq!(t.reconcile(evidence(key, &kinds, 4, 0, 7)), Ok(()));
    assert_eq!(t.state(key), Some(A::Verified));
    assert_eq!(t.rights(key), 0);
    assert_eq!(t.totals(), (charge(4, 7), Budget::default()));
    check_sent(&t, false);
    t.effects().len()
}

fn inventory_failure(axis: usize) -> usize {
    let m = manifest();
    let mut t = prepared(&m);
    if axis == 0 {
        receive(&mut t, KEY);
        let mut inventory = m.components.clone();
        inventory.push(component(Role::Hook, 8));
        assert_eq!(t.inspect(KEY, &inventory), Err(Error::Denied));
        prefix(&t, 4);
        assert_eq!(t.received(KEY), 4);
    } else {
        assert_eq!(t.request(KEY), Ok(()));
        assert_eq!(t.open(KEY), Ok(()));
        if axis == 1 {
            assert_eq!(t.arrive(KEY, &[3, 1, 4, 2]), Ok(()));
            assert_eq!(t.seal(KEY), Err(Error::Invalid));
            assert_eq!(t.received(KEY), 4);
        } else {
            assert_eq!(t.arrive(KEY, &[3, 1, 4, 1, 2]), Err(Error::Budget));
            assert_eq!(t.received(KEY), 0);
        }
        prefix(&t, 2);
    }
    assert_eq!(t.build(KEY, m.build), Err(Error::Stale));
    assert_eq!(t.state(KEY), Some(A::Checking));
    assert_eq!(t.totals(), (Budget::default(), hold()));
    sealed_off(&mut t, KEY, binding(&m));
    count(&t, E::Build)
}

fn pinned_matrix() -> Vec<usize> {
    let m = manifest();
    replica_checks(&m, E::Request, 0);
    let mut seen = vec![valid_source()];
    for part in &m.components {
        for block in [
            Block::Publisher(part.publisher),
            Block::Repository(part.repository),
            Block::Release(part.release),
            Block::Content(part.content),
        ] {
            let mut t = trusted(&m);
            t.revoke(block);
            assert!(t.blocked().contains(&part.content));
            seen.push(denied_source(t, &m, Error::Denied));
        }
    }
    for axis in 0..3 {
        seen.push(inventory_failure(axis));
    }
    seen
}

fn first_request(first: bool) -> Vec<usize> {
    let m = manifest();
    let mut seen = Vec::new();
    for part in &m.components {
        let mut t = prepared(&m);
        if first {
            assert_eq!(t.request(KEY), Ok(()));
        }
        let cut = t.change(Change::Revoke(Block::Publisher(part.publisher)));
        assert_eq!(cut, 1 + u64::from(first));
        assert_eq!(t.request(KEY), Err(Error::Stale));
        assert_eq!(t.open(KEY), Err(Error::Stale));
        assert_eq!(t.received(KEY), 0);
        if first {
            assert_eq!(t.arrive(KEY, &MARK[..2]), Err(Error::Denied));
            assert_eq!(t.late(KEY), 2);
            assert_eq!(t.state(KEY), Some(A::Checking));
            assert_eq!(
                t.reconcile(evidence(KEY, &[E::Request], 0, 2, 1)),
                Err(Error::Partial)
            );
            assert_eq!(t.totals(), (charge(2, 1), Budget::default()));
            assert_eq!(t.arrive(KEY, &MARK[2..]), Err(Error::Denied));
            assert_eq!(t.late(KEY), 4);
            assert_eq!(t.totals(), (charge(2, 1), charge(6, 15)));
            assert_eq!(t.abandon(KEY, false), Err(Error::Denied));
            assert_eq!(
                t.reconcile(evidence(KEY, &[E::Request], 0, 4, 2)),
                Err(Error::Partial)
            );
            assert_eq!(t.state(KEY), Some(A::Review));
            assert_eq!(t.totals(), (charge(4, 2), Budget::default()));
        } else {
            assert_eq!(t.arrive(KEY, &MARK), Err(Error::Stale));
            assert_eq!(t.late(KEY), 0);
            assert_eq!(t.state(KEY), Some(A::Cancelled));
            assert_eq!(t.totals(), (Budget::default(), Budget::default()));
        }
        assert_eq!(t.seal(KEY), Err(Error::Stale));
        assert_eq!(t.inspect(KEY, &m.components), Err(Error::Stale));
        assert_eq!(t.build(KEY, m.build), Err(Error::Stale));
        let image = t.snapshot();
        t.restart(image);
        t.delegate(m.clone(), true, 60);
        sealed_off(&mut t, KEY, binding(&m));
        prefix(&t, usize::from(first));
        seen.extend([count(&t, E::Request), count(&t, E::Receive), t.late(KEY)]);
    }
    seen
}

fn audience() -> Audience {
    Audience {
        subject: 63,
        cycle: 1,
        purpose: 1,
        source: 11,
        destination: 12,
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

fn fixed() -> Binding {
    Binding {
        route: Some(Route::Static),
        provider: audience().subject,
        name: "cache.list.v1",
        version: 1,
        build: target(1),
        catalog: 1,
    }
}

fn same_name() -> Manifest {
    Manifest {
        name: fixed().name,
        ..manifest()
    }
}

fn list_read(catalog: &Catalog, b: Binding) -> u64 {
    let a = audience();
    let summary = catalog.lookup(a, b.name).unwrap();
    assert!(!summary.mutation);
    let envelope = [("capability_ref", Value::Ref(&summary.reference))];
    let fields = [("volume_id", Value::Id(a.source))];
    let request = catalog.request(a, &envelope, &fields).unwrap();
    assert_eq!(request, Request::List { volume_id: 11 });
    let Request::List { volume_id } = request else {
        panic!()
    };
    let item = Item {
        item_id: 70,
        generation: 1,
        size_bytes: 2 * GIB as i64,
    };
    let output = ListOutput {
        items: vec![item],
        observed_at: "2026-01-01T00:00:50Z".into(),
    };
    let proof = ListEvidence {
        volume_id,
        current: vec![item],
        observed_at: "2026-01-01T00:00:50Z".into(),
        start: at(50),
        until: at(58),
        now: Some(at(51)),
    };
    assert_eq!(
        catalog.check_list(a, &summary.reference, volume_id, &output, &proof),
        Ok(())
    );
    volume_id
}

fn separate_routes() -> Vec<usize> {
    let m = same_name();
    let mut t = before(&m, E::Register);
    let row = Registration::reviewed();
    assert_eq!(t.install_static(fixed(), row), Ok(()));
    let read = t.static_binding().unwrap();
    let catalog = Catalog::assemble(read.catalog, &[row]);
    assert_eq!(list_read(&catalog, read), audience().source);
    register(&mut t, KEY, binding(&m));
    let key = last_key(&t);
    assert_eq!(t.invoke(key, read), Err(Error::Denied));
    assert_eq!(
        t.authorize(
            key,
            Binding {
                route: None,
                ..read
            },
            false
        ),
        Err(Error::Invalid)
    );
    assert_eq!(t.rights(key), 0);
    prefix(&t, 6);
    assert_eq!(t.authorize(key, read, true), Ok(()));
    assert_eq!(t.rights(key), 1);
    assert_eq!(t.invoke(key, binding(&m)), Err(Error::Denied));
    assert_eq!(t.invoke(key, read), Ok(()));
    assert_eq!(t.rights(key), 0);
    assert_eq!(t.invoke(key, read), Err(Error::Denied));
    assert_eq!(t.authorize(key, binding(&m), false), Ok(()));
    assert_eq!(t.invoke(key, read), Err(Error::Denied));
    assert_eq!(t.invoke(key, binding(&m)), Ok(()));
    assert_eq!(t.child(key), Err(Error::Denied));
    assert_eq!(t.totals(), (Budget::default(), hold()));
    assert_eq!(t.rights(key), 0);
    assert_eq!(t.phase(key), Some(Phase::Running));
    let mut kinds = FLOW[..6].to_vec();
    kinds.extend([E::StaticRead, E::Invoke]);
    trace(&t, key, &kinds, 1, 1, 0);
    vec![
        count(&t, E::Register),
        count(&t, E::StaticRead),
        count(&t, E::Invoke),
        t.rights(key),
    ]
}

fn bad_registrations() -> Vec<usize> {
    let row = Registration::reviewed();
    let mut seen = Vec::new();
    for bad in [
        Registration {
            route: CatalogRoute::Installed,
            ..row
        },
        Registration {
            reviewed: false,
            ..row
        },
        Registration {
            enabled: false,
            ..row
        },
        Registration {
            supported: false,
            ..row
        },
        Registration { build: 2, ..row },
        Registration { version: 2, ..row },
        Registration { adapter: 2, ..row },
    ] {
        let mut t = trusted(&same_name());
        assert_eq!(t.install_static(fixed(), bad), Err(Error::Denied));
        assert_eq!(t.static_binding(), None);
        let catalog = Catalog::assemble(1, &[bad]);
        assert!(catalog.lookup(audience(), fixed().name).is_none());
        seen.push(catalog.discover(audience()).unwrap().len());
    }
    let duplicate = Catalog::assemble(1, &[row, row]);
    assert!(duplicate.lookup(audience(), fixed().name).is_none());
    seen.push(duplicate.discover(audience()).unwrap().len());
    let m = same_name();
    let b = binding(&m);
    for bad in [
        Binding {
            build: target(52),
            ..b
        },
        Binding { provider: 62, ..b },
        Binding { catalog: 2, ..b },
        Binding { version: 2, ..b },
        Binding {
            name: "another.v1",
            ..b
        },
        Binding {
            route: Some(Route::Static),
            ..b
        },
        Binding { route: None, ..b },
    ] {
        let mut t = before(&m, E::Register);
        assert_eq!(t.register(KEY, bad), Err(Error::Denied));
        assert_eq!(t.phase(KEY), Some(Phase::Tested));
        assert_eq!(t.rights(KEY), 0);
        prefix(&t, 5);
        seen.push(count(&t, E::Register));
    }
    seen
}

fn move_call<'a>(
    reference: &'a CapabilityRef,
    key: u64,
    body: Body,
    lease: Option<&'a Lease>,
) -> MoveCall<'a> {
    MoveCall {
        audience: audience(),
        envelope: [
            ("capability_ref", Value::Ref(reference)),
            ("key", Value::Id(key)),
        ],
        fields: [
            ("task_id", Value::Id(body.task.task_id)),
            ("action_id", Value::Id(key + 100)),
            ("item_id", Value::Id(body.item.target.id)),
            ("generation", Value::Id(body.item.target.generation)),
            ("from", Value::Id(body.source.id)),
            ("to", Value::Id(body.destination.id)),
        ],
        target: body,
        reservation: move_budget(),
        lease,
    }
}

fn move_ref(gateway: &Gateway) -> CapabilityRef {
    let summary = gateway
        .catalog()
        .lookup(audience(), "cache.move.v1")
        .unwrap();
    assert!(summary.mutation);
    summary.reference
}

fn parsed_move(gateway: &Gateway, call: &MoveCall<'_>) -> (u64, hormia_os::interface::MoveInput) {
    let parsed = gateway
        .catalog()
        .request(call.audience, &call.envelope, &call.fields)
        .unwrap();
    let Request::Move { key, body } = parsed else {
        panic!()
    };
    assert_eq!(body.task_id, call.target.task.task_id);
    assert_eq!(body.item_id, call.target.item.target.id);
    assert_eq!(body.generation, call.target.item.target.generation);
    assert_eq!(
        (body.from, body.to),
        (call.target.source.id, call.target.destination.id)
    );
    assert_eq!(body.action_id, key + 100);
    (key, body)
}

fn replace_reviewed(row: Registration) -> (Rig, Gateway, u64, Body, Option<Lease>) {
    let mut rig = Rig::new(body(target(70), 501));
    let mut gateway = Gateway::new(Catalog::reviewed());
    let old = move_ref(&gateway);
    let bare = move_call(&old, KEY, rig.body, None);
    let (key, input) = parsed_move(&gateway, &bare);
    assert_eq!(gateway.prepare(&mut rig.control, &bare), Err(Error::Denied));
    assert_eq!(gateway.broker().state(key), None);
    assert_eq!(
        gateway.broker().purpose_usage(1),
        (Budget::default(), Budget::default())
    );
    let lease = rig.control.grant(bare.target).unwrap();
    let live = MoveCall {
        lease: Some(&lease),
        ..bare
    };
    let initial = gateway.prepare(&mut rig.control, &live).unwrap();
    assert_eq!(initial.action_id, input.action_id);
    assert_eq!(
        initial,
        Status {
            action_id: 141,
            status: A::Prepared
        }
    );
    assert!(row.reviewed && row.enabled && row.supported && row.list && row.movement);
    assert!(row.route == CatalogRoute::Static);
    assert_eq!((row.version, row.adapter), (1, 1));
    let read = Binding {
        build: target(u64::from(row.build)),
        catalog: 2,
        ..fixed()
    };
    let catalog = Catalog::assemble(read.catalog, &[row]);
    if row.build == 2 {
        assert!(catalog.lookup(audience(), "cache.move.v1").is_none());
    }
    let image = gateway.broker().snapshot();
    let epoch = rig.control.epoch();
    let unchanged = |gateway: &Gateway, rig: &Rig| {
        let broker = gateway.broker();
        assert_eq!(broker.snapshot().sequence(), image.sequence());
        assert_eq!(broker.state(key), Some(initial.status));
        assert_eq!(broker.finding(key), None);
        assert_eq!(broker.state(OTHER), None);
        assert_eq!(
            broker.purpose_usage(1),
            (Budget::default(), live.reservation)
        );
        physical(&rig.world, Some(live.target.item), None, (0, 0));
    };
    unchanged(&gateway, &rig);
    let same = Catalog::assemble(fixed().catalog, &[row]);
    assert_eq!(gateway.replace(&mut rig.control, same), Err(Error::Stale));
    assert_eq!(rig.control.epoch(), epoch);
    assert_eq!(parsed_move(&gateway, &live), (key, input));
    assert_eq!(gateway.replace(&mut rig.control, catalog), Ok(()));
    let replaced = rig.control.epoch();
    assert_eq!(replaced.control_seq, epoch.control_seq + 1);
    assert_eq!(replaced.stop_generation, epoch.stop_generation);
    unchanged(&gateway, &rig);
    assert_eq!(
        gateway.start(&mut rig.control, &rig.world, &live),
        Err(Error::Stale)
    );
    assert_eq!(gateway.broker().state(key), Some(A::Prepared));
    let current = gateway.catalog().lookup(audience(), "cache.move.v1");
    assert_eq!(current.is_some(), row.build == 1);
    let fresh = rig.control.grant(live.target).unwrap();
    let stale = MoveCall {
        lease: Some(&fresh),
        ..live
    };
    assert_eq!(gateway.retry(&mut rig.control, &stale), Err(Error::Stale));
    let mut next = live.target;
    next.task.goal_id = 8;
    let replay = if row.build == 1 {
        let summary = current.as_ref().unwrap();
        assert!(summary.mutation);
        let reference = &summary.reference;
        let call = move_call(reference, key, live.target, Some(&fresh));
        assert_eq!(parsed_move(&gateway, &call), (key, input));
        let inherited = MoveCall {
            lease: live.lease,
            ..call
        };
        assert_eq!(
            gateway.retry(&mut rig.control, &inherited),
            Err(Error::Stale)
        );
        unchanged(&gateway, &rig);
        assert_eq!(
            gateway.retry(&mut rig.control, &call),
            Err(Error::KeyConflict)
        );
        unchanged(&gateway, &rig);
        let separate = rig.control.grant(next).unwrap();
        let pending = move_call(reference, OTHER, next, Some(&separate));
        assert_eq!(parsed_move(&gateway, &pending).0, OTHER);
        assert_eq!(
            gateway.prepare(&mut rig.control, &pending),
            Err(Error::Unknown)
        );
        Some((call, separate))
    } else {
        assert_eq!(row.build, 2);
        None
    };
    unchanged(&gateway, &rig);
    assert_eq!(rig.control.epoch(), replaced);
    assert_eq!(gateway.broker().snapshot().sequence(), 1);
    assert_eq!(gateway.broker().state(OTHER), None);
    assert_eq!(
        gateway.broker().purpose_usage(1),
        (Budget::default(), move_budget())
    );
    assert_eq!(gateway.recover(&mut rig.control), Ok(()));
    let recovered = rig.control.epoch();
    assert_eq!(recovered.control_seq, replaced.control_seq + 1);
    assert_eq!(recovered.stop_generation, replaced.stop_generation);
    assert!(matches!(
        rig.control.grant(live.target),
        Err(Error::Stopped)
    ));
    unchanged(&gateway, &rig);
    assert_eq!(gateway.broker().state(key), Some(A::Prepared));
    assert_eq!(
        gateway.broker().purpose_usage(1),
        (Budget::default(), move_budget())
    );
    physical(&rig.world, Some(rig.body.item), None, (0, 0));
    let cancelled = gateway
        .reconcile(&mut rig.control, &rig.world, key)
        .unwrap();
    assert_eq!(
        cancelled,
        Status {
            action_id: initial.action_id,
            status: A::Cancelled
        }
    );
    assert_eq!(
        gateway.broker().purpose_usage(1),
        (Budget::default(), Budget::default())
    );
    resume(&mut rig.control, gateway.broker());
    assert_eq!(gateway.retry(&mut rig.control, &live), Err(Error::Stale));
    // 읽기 등록부는 같은 검토 행을 쓰는 병렬 대조이며 이동 권한을 발급하지 않는다.
    let mut registry = trusted(&same_name());
    if row.build == 1 {
        let (call, _) = replay.as_ref().unwrap();
        assert_eq!(
            gateway.start(&mut rig.control, &rig.world, call),
            Err(Error::Stale)
        );
        assert_eq!(registry.install_static(read, row), Ok(()));
        let installed = registry.static_binding().unwrap();
        assert_eq!(installed, read);
        assert_eq!(list_read(gateway.catalog(), installed), audience().source);
    } else {
        assert_eq!(registry.install_static(read, row), Err(Error::Denied));
        assert_eq!(registry.static_binding(), None);
        assert!(gateway.catalog().discover(audience()).unwrap().is_empty());
    }
    assert_eq!(gateway.broker().state(key), Some(A::Cancelled));
    assert_eq!(gateway.broker().finding(key), Some(Finding::Cancelled));
    assert_eq!(gateway.broker().snapshot().sequence(), 2);
    assert_eq!(
        gateway.broker().purpose_usage(1),
        (Budget::default(), Budget::default())
    );
    physical(&rig.world, Some(rig.body.item), None, (0, 0));
    (rig, gateway, key, next, replay.map(|(_, grant)| grant))
}

fn replacement() -> Vec<usize> {
    let first = Registration::reviewed();
    assert_eq!(first.build, 1);
    // 검토된 두 번째 빌드는 악성 입력이 아니라 내장 구현 미지원 사례다.
    let second = Registration { build: 2, ..first };
    let (mut rig, gateway, key, _, previous) = replace_reviewed(second);
    assert!(previous.is_none());
    assert!(
        gateway
            .catalog()
            .lookup(audience(), "cache.move.v1")
            .is_none()
    );
    let candidate = Body {
        implementation: second.build,
        ..rig.body
    };
    assert!(matches!(rig.control.grant(candidate), Err(Error::Invalid)));
    assert_eq!(gateway.broker().state(key), Some(A::Cancelled));
    assert_eq!(gateway.broker().finding(key), Some(Finding::Cancelled));
    assert_eq!(gateway.broker().state(OTHER), None);
    assert_eq!(gateway.broker().snapshot().sequence(), 2);
    physical(&rig.world, Some(rig.body.item), None, (0, 0));
    assert_eq!(
        gateway.broker().purpose_usage(1),
        (Budget::default(), Budget::default())
    );
    // 정상 재조회·새 예약은 첫 빌드의 목록 세대 교체만 검증한다.
    let (mut rig, mut gateway, key, next, previous) = replace_reviewed(first);
    let renewed = move_ref(&gateway);
    let approval = rig.control.grant(rig.body).unwrap();
    let obsolete = move_call(&renewed, key, rig.body, Some(&approval));
    assert_eq!(
        gateway.retry(&mut rig.control, &obsolete),
        Err(Error::KeyConflict)
    );
    assert_eq!(
        gateway.broker().purpose_usage(1),
        (Budget::default(), Budget::default())
    );
    // 같은 재조회 참조·본문에서 복구 전 승인만 새 승인으로 바꾼다.
    let inherited = move_call(&renewed, OTHER, next, previous.as_ref());
    let (new_key, request) = parsed_move(&gateway, &inherited);
    assert_eq!((new_key, request.action_id), (OTHER, 142));
    assert_eq!(
        gateway.prepare(&mut rig.control, &inherited),
        Err(Error::Stale)
    );
    assert_eq!(gateway.broker().state(new_key), None);
    assert_eq!(gateway.broker().snapshot().sequence(), 2);
    assert_eq!(
        gateway.broker().purpose_usage(1),
        (Budget::default(), Budget::default())
    );
    physical(&rig.world, Some(rig.body.item), None, (0, 0));
    let approval = rig.control.grant(inherited.target).unwrap();
    let new_call = MoveCall {
        lease: Some(&approval),
        ..inherited
    };
    assert_eq!(parsed_move(&gateway, &new_call), (new_key, request));
    assert_eq!(
        gateway.prepare(&mut rig.control, &new_call),
        Ok(Status {
            action_id: request.action_id,
            status: A::Prepared
        })
    );
    assert_eq!(gateway.broker().state(key), Some(A::Cancelled));
    assert_eq!(gateway.broker().state(new_key), Some(A::Prepared));
    assert_eq!(
        gateway.broker().purpose_usage(1),
        (Budget::default(), move_budget())
    );
    physical(&rig.world, Some(rig.body.item), None, (0, 0));
    let observed = rig.world.observe();
    vec![
        gateway.broker().snapshot().sequence() as usize,
        observed.copy_calls as usize,
        observed.remove_calls as usize,
    ]
}

fn route_failures() -> Vec<usize> {
    let m = same_name();
    let row = Registration::reviewed();
    let mut seen = Vec::new();
    for axis in 0..6 {
        let mut t = prepared(&m);
        if axis != 0 {
            assert_eq!(t.install_static(fixed(), row), Ok(()));
        }
        if axis == 1 {
            assert_eq!(t.authorize(KEY, binding(&m), false), Err(Error::Stale));
            assert_eq!(t.invoke(KEY, fixed()), Err(Error::Denied));
        } else {
            test_build(&mut t, KEY, &m);
            if axis == 2 {
                let wrong = Binding {
                    version: 2,
                    ..binding(&m)
                };
                assert_eq!(t.register(KEY, wrong), Err(Error::Denied));
                assert_eq!(t.authorize(KEY, binding(&m), false), Err(Error::Stale));
            } else {
                register(&mut t, KEY, binding(&m));
                match axis {
                    0 => assert_eq!(t.authorize(KEY, fixed(), false), Err(Error::Denied)),
                    3 => {
                        t.revoke(Block::Publisher(fixed().provider));
                        assert_eq!(t.static_binding(), None);
                        assert_eq!(t.invoke(KEY, fixed()), Err(Error::Denied));
                        assert_eq!(t.invoke(KEY, binding(&m)), Err(Error::Denied));
                    }
                    4 => {
                        t.revoke(Block::Publisher(m.provider));
                        assert_eq!(t.static_binding(), Some(fixed()));
                        sealed_off(&mut t, KEY, binding(&m));
                        assert_eq!(t.invoke(KEY, fixed()), Err(Error::Stale));
                    }
                    _ => {
                        let wrong = Binding {
                            build: target(2),
                            ..fixed()
                        };
                        assert_eq!(t.authorize(KEY, wrong, false), Err(Error::Denied));
                        assert_eq!(t.invoke(KEY, binding(&m)), Err(Error::Denied));
                    }
                }
            }
        }
        assert_eq!(t.rights(KEY), 0);
        assert_eq!(t.totals(), (Budget::default(), hold()));
        assert_eq!(count(&t, E::Invoke), 0);
        assert_eq!(count(&t, E::StaticRead), 0);
        assert_eq!(count(&t, E::Publish), 0);
        check_sent(&t, false);
        seen.push(count(&t, E::Register));
    }
    seen
}

#[test]
fn graph() {
    let expected: &[(Slot, &[usize])] = &[
        (("X11", "A"), &[0; 10]),
        (("X11", "B"), &[20, 20, 1]),
        (("X11", "C"), &[0, 1]),
        (("X12", "A"), &[0; 8]),
        (("X12", "B"), &[0; 12]),
        (("X12", "C"), &[0; 9]),
        (("X12", "D"), &[0; 4]),
        (("X12", "E"), &[0; 3]),
        (
            ("X12", "F"),
            &[8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        ),
        (("X12", "G"), &[0; 12]),
        (("X12", "H"), &[1, 0, 4, 1, 0, 4, 1, 0, 4, 1, 0, 4]),
        (("X13", "A"), &[1, 1, 1, 0]),
        (("X13", "B"), &[0; 15]),
        (("X13", "C"), &[3, 0, 0]),
        (("X13", "D"), &[1, 0, 0, 1, 1, 1]),
    ];
    let result = verify_plan("revocation::graph", expected, |group| {
        group.run(("X11", "A"), stale_proofs);
        group.run(("X11", "B"), edge_omission);
        group.run(("X11", "C"), retries);
        group.run(("X12", "A"), official);
        group.run(("X12", "B"), debian);
        group.run(("X12", "C"), community);
        group.run(("X12", "D"), || bad_proofs(&[Proof::Unknown]));
        group.run(("X12", "E"), isolation);
        group.run(("X12", "F"), pinned_matrix);
        group.run(("X12", "G"), || first_request(false));
        group.run(("X12", "H"), || first_request(true));
        group.run(("X13", "A"), separate_routes);
        group.run(("X13", "B"), bad_registrations);
        group.run(("X13", "C"), replacement);
        group.run(("X13", "D"), route_failures);
    });
    assert_eq!(result, Ok(()));
}

fn head(seq: u64) -> mem::BlockSnapshot {
    mem::BlockSnapshot {
        latest_seq: Some(mem::BlockSeq(seq)),
        contiguous_from: Some(mem::BlockSeq(1)),
        ..mem::BlockSnapshot::default()
    }
}

fn scope() -> mem::MemoryScope {
    mem::MemoryScope {
        purpose_id: 1,
        target: target(11).into(),
        subject_id: 63,
        use_modes: BTreeSet::from([mem::UseMode::Read, mem::UseMode::Recommend]),
        policy_version: mem::PolicyVersion(1),
    }
}

fn observation(id: u64, ms: u64, fact: Fact) -> mem::ObservationInput {
    let now = at(ms);
    let key = ObservationKey {
        source_id: id,
        cause_id: id + 1000,
        observation_id: id + 2000,
    };
    mem::ObservationInput {
        delivery: Sample {
            body: Observation {
                key,
                target: target(11),
                observed_at: now,
                valid_until: at(ms + 8),
                fact,
            },
            receipt: Receipt {
                received_at: now,
                sequence: id,
                collection_id: ms,
                delivery_id: id,
            },
        },
        provenance: mem::ObservationProvenance {
            source_ref: "synthetic".into(),
            source_version: 1,
            event_id: id,
            clock_id: 1,
            unit: "sample".into(),
            measurer_version: 1,
            fault_domain: Some(id),
            recorded_at: now.into(),
            origin: mem::ProvenanceOrigin::DirectMeasurement,
            derived_from: BTreeSet::new(),
        },
        target_scope: scope(),
        source_authorized: true,
    }
}

fn record_ref(revision: u64) -> mem::RecordRef {
    mem::RecordRef {
        memory_id: mem::MemoryId(31),
        revision: mem::Revision(revision),
    }
}

fn original(input: &mem::ObservationInput) -> mem::MemoryRecord {
    let sample = input.delivery.body;
    mem::MemoryRecord {
        schema_version: mem::MEMORY_SCHEMA_VERSION,
        memory_id: record_ref(1).memory_id,
        revision: record_ref(1).revision,
        kind: mem::MemoryKind::Episodic,
        status: mem::MemoryStatus::Observed,
        scope: input.target_scope.clone(),
        valid_until: sample.valid_until.into(),
        importance: 1,
        source_ref: "synthetic-pdf".into(),
        source_version: 1,
        event_id: input.provenance.event_id,
        obs_key: sample.key.into(),
        observed_at: sample.observed_at.into(),
        recorded_at: input.provenance.recorded_at,
        lineage: BTreeSet::from([mem::LineageKey::from_observation_key(sample.key)]),
        task_chain: Some(mem::TaskChainRef {
            purpose_id: 1,
            goal_id: Some(2),
            task_id: Some(3),
            action_id: Some(KEY),
        }),
        summary: "합성 문서의 제안 표식".into(),
        conditions: vec![],
        evidence_refs: vec![],
        has_falsification_condition: false,
        capability_version: None,
        is_untrusted_data: true,
        relations: vec![],
        derived_inputs: vec![],
        counterexample_refs: vec![],
        forgotten: false,
    }
}

fn query(blocks: mem::BlockSnapshot) -> mem::ContextRequest {
    let s = scope();
    mem::ContextRequest {
        subject_id: s.subject_id,
        purpose_id: s.purpose_id,
        target: s.target,
        use_mode: mem::UseMode::Recommend,
        policy_version: s.policy_version,
        bound_block_seq: blocks.latest_seq,
        blocks,
        now: Some(at(52)),
        max_input_tokens: 512,
        output_tokens: 32,
        counterexample_coverage_complete: true,
        expected_capability_version: None,
        include_forgotten: false,
        mandatory_header_tokens: 4,
        mandatory_constraints: vec![],
        success_criteria: vec![],
        drop_criteria: vec![],
        mandatory_refs: BTreeSet::new(),
        token_cost_overrides: BTreeMap::new(),
    }
}

struct Basis {
    records: [mem::MemoryRecord; 2],
    binding: mem::LineageBinding,
    root: mem::LineageKey,
}

fn basis(input: &mem::ObservationInput) -> Basis {
    let blocks = head(7);
    let mut store = BTreeMap::new();
    let event = mem::TransitionEvent::RecordObserved {
        record: Box::new(original(input)),
        source_authorized: input.source_authorized,
        origin: input.provenance.origin,
    };
    let outcome = mem::transition_status(None, event, &store, &blocks, None, Some(at(50))).unwrap();
    let mem::TransitionOutcome::ObservedRecorded {
        record,
        block_seq_unchanged,
    } = outcome
    else {
        panic!()
    };
    assert!(block_seq_unchanged);
    let root = mem::LineageKey::from_obs_key_ord(record.obs_key);
    store.insert(record_ref(1), record.clone());
    let event = mem::TransitionEvent::ProposeHypothesis {
        new_ref: record_ref(2),
        conditions: vec!["합성 자료".into()],
        summary: "검토 전 요약 표식".into(),
        has_falsification_condition: true,
    };
    let outcome =
        mem::transition_status(Some(&record), event, &store, &blocks, None, Some(at(50))).unwrap();
    let mem::TransitionOutcome::HypothesisCreated {
        record: summary,
        from_ref,
        block_seq_unchanged,
    } = outcome
    else {
        panic!()
    };
    assert_eq!(from_ref, record_ref(1));
    assert!(block_seq_unchanged);
    assert_eq!(summary.derived_inputs, [from_ref]);
    store.insert(record_ref(2), summary.clone());
    let records = [record, summary];
    let index = mem::rebuild_index_from_records(&records, &blocks, &scope(), Some(at(50))).unwrap();
    assert_eq!(
        index.retained,
        BTreeSet::from([record_ref(1), record_ref(2)])
    );
    let bundle = mem::search_and_build_context(&records, &query(blocks.clone())).unwrap();
    assert_eq!(bundle.items.len(), 2);
    assert!(
        bundle
            .items
            .iter()
            .all(|item| item.trust == mem::DataTrust::UntrustedData)
    );
    assert_eq!(
        mem::verify_lineage_completeness(
            &bundle.lineage_binding,
            &store,
            &blocks,
            None,
            scope().target,
            Some(at(52))
        ),
        Ok(())
    );
    Basis {
        records,
        binding: bundle.lineage_binding,
        root,
    }
}

impl Basis {
    fn store(&self) -> BTreeMap<mem::RecordRef, mem::MemoryRecord> {
        BTreeMap::from([
            (record_ref(1), self.records[0].clone()),
            (record_ref(2), self.records[1].clone()),
        ])
    }

    fn revoke(&self) -> mem::BlockSnapshot {
        let mut blocks = head(8);
        blocks.revocations.insert(mem::Revocation {
            scope: mem::ScopeMask::all(),
            lineage_key: Some(self.root),
            block_seq: mem::BlockSeq(8),
            revoked_below_policy: None,
        });
        let rebuilt =
            mem::rebuild_index_from_records(&self.records, &blocks, &scope(), Some(at(52)))
                .unwrap();
        assert!(rebuilt.retained.is_empty());
        assert!(!rebuilt.deletion_complete);
        let mut request = query(blocks.clone());
        let bundle = mem::search_and_build_context(&self.records, &request).unwrap();
        assert!(bundle.items.is_empty());
        assert_eq!(bundle.considered_count, 0);
        request.mandatory_refs.insert(record_ref(2));
        assert_eq!(
            mem::search_and_build_context(&self.records, &request),
            Err(mem::ContextError::MissingMandatoryEvidence)
        );
        for row in &self.records {
            assert_eq!(
                mem::attempt_ledger_reconstruction(row, &blocks),
                Err(mem::MemoryError::RevocationBlocked)
            );
        }
        blocks
    }

    fn correction(&self, blocks: &mem::BlockSnapshot, replacement: &mem::ObservationInput) {
        let sample = replacement.delivery.body;
        let event = mem::TransitionEvent::CorrectObserved {
            new_ref: record_ref(3),
            authorized: true,
            original_rechecked: true,
            corrected_obs_key: sample.key.into(),
            corrected_observed_at: sample.observed_at.into(),
            corrected_valid_until: sample.valid_until.into(),
            corrected_summary: "독립 재측정".into(),
        };
        let reverse = mem::ReverseIndex::default();
        let outcome = mem::transition_status(
            Some(&self.records[0]),
            event,
            &self.store(),
            blocks,
            Some(&reverse),
            Some(at(52)),
        )
        .unwrap();
        let mem::TransitionOutcome::Corrected {
            new_record,
            superseded_ref,
            dependent_rereviews,
            missing_index_edges,
            block_seq_unchanged,
        } = outcome
        else {
            panic!()
        };
        assert_eq!(superseded_ref, record_ref(1));
        assert_eq!(dependent_rereviews, BTreeSet::from([record_ref(2)]));
        assert_eq!(missing_index_edges, [(record_ref(1), record_ref(2))]);
        assert!(block_seq_unchanged);
        assert!(!new_record.lineage.contains(&self.root));
        let mut records = self.records.to_vec();
        records.push(new_record);
        let index =
            mem::rebuild_index_from_records(&records, blocks, &scope(), Some(at(52))).unwrap();
        assert_eq!(index.retained, BTreeSet::from([record_ref(3)]));
    }

    fn boundary(
        &self,
        blocks: &mem::BlockSnapshot,
        state: A,
        kind: mem::BoundaryKind,
        order: mem::SerializationOrder,
    ) -> mem::BoundaryOutcome {
        mem::evaluate_boundary(&mem::BoundaryInput {
            kind,
            order,
            binding: self.binding.clone(),
            bound_revision: Some(self.records[1].revision),
            supplied_revision: Some(self.records[1].revision),
            blocks: blocks.clone(),
            goal_state: None,
            action_state: Some(state),
            durable_cursor: None,
            candidate_cursor: None,
            is_subsequent_effect: kind == mem::BoundaryKind::EffectStart,
        })
    }

    fn handoff(&self, key: u64, state: A) {
        let chain = self.records[1].task_chain.unwrap();
        assert_eq!(chain.action_id, Some(key));
        // 미결 증거와 예약 번호는 주입값이다. 인계 판정만 관찰하며 실제 인수증은 없다.
        let pending = mem::PendingActionEvidence {
            action_id: chain.action_id.unwrap(),
            action_key: key,
            reservation_id: 93,
            state,
            scope: self.records[1].scope.clone(),
            required_lineage: self.records[1].lineage.clone(),
        };
        let request = mem::DeletionRequest {
            lineage_key: self.root,
            target_scope: mem::ScopeMask::all(),
            proposed_block_seq: mem::BlockSeq(9),
            affected_goals: vec![],
        };
        assert_eq!(
            mem::evaluate_deletion_request(&request, &[pending], &self.store(), None),
            mem::DeletionOutcome::ConflictHandoff {
                conflicting_action_ids: BTreeSet::from([KEY]),
                preserve_keys: BTreeSet::from([KEY]),
                preserve_reservations: BTreeSet::from([93]),
                quarantine_scope: mem::ScopeMask::all(),
                quarantine_lineage: self.root,
                deletion_complete: false,
                requires_human_handoff: true,
            }
        );
    }
}

fn running() -> ControlState {
    ControlState::Running
}

fn cycle() -> Cycle {
    let key = drive::OutcomeKey {
        purpose_id: 1,
        target_id: 11,
        outcome_id: 21,
        window_id: 22,
    };
    let limit = Budget {
        evaluations: 12,
        observations: 32,
        ..move_budget()
    };
    let config = drive::WindowConfig {
        max_evaluations: 12,
        reserved_emergency_evaluations: 1,
        reserved_emergency_budget: Budget::default(),
        max_explorations: 0,
        backoff_initial_ms: 1,
        backoff_max_ms: 4,
        max_consecutive_deferrals: 2,
        queue_review_interval_ms: 1,
    };
    Cycle::new(key, limit, config)
}

fn evaluation(id: u64, ms: u64) -> Evaluation {
    Evaluation {
        outcome: kernel::Outcome {
            purpose_id: 1,
            target: target(11),
            deadline: at(60),
        },
        evaluation_id: id,
        proposed_goal: 2,
        now: at(ms),
        threshold: 5 * GIB,
        priority: drive::Priority::P1Urgent,
        change_permitted: true,
    }
}

fn final_check(ms: u64, free: u64, item: Option<SyntheticItem>) -> FinalCheck {
    // 시각별로 이벤트 ID 구간을 나누고 세 신호를 구분한다.
    let event_base = 90 + ms * 10;
    FinalCheck {
        now: at(ms),
        samples: [
            observation(event_base + 1, ms, Fact::FreeBytes(free)),
            observation(
                event_base + 2,
                ms,
                Fact::ScheduledConsumption {
                    at: at(59),
                    bytes: 0,
                },
            ),
            observation(event_base + 3, ms, Fact::ProtectedOriginalIntact(true)),
        ],
        schedule_complete: true,
        change_permitted: item.is_some(),
        eligible_item: item,
    }
}

struct Trial {
    basis: Basis,
    trust: Trust,
    cycle: Cycle,
    spec: MoveSpec,
    goal: u64,
    original: ObservationKey,
}

fn trial(edge: E) -> Trial {
    let m = manifest();
    let source = observation(m.components[0].publisher, 50, Fact::FreeBytes(3 * GIB));
    let basis = basis(&source);
    let mut summary = observation(501, 50, source.delivery.body.fact);
    summary.provenance.origin = mem::ProvenanceOrigin::Summary;
    summary.provenance.derived_from = basis.records[1].lineage.clone();
    let original = summary.delivery.body.key;
    let protected = observation(502, 50, Fact::ProtectedOriginalIntact(true));
    let mut cycle = cycle();
    let decision = cycle
        .evaluate(evaluation(31, 50), &head(7), running, || {
            Ok([summary, protected])
        })
        .unwrap();
    assert_eq!(decision.need, Some(kernel::Need::Current));
    assert_eq!(decision.goal.state, G::Active);
    assert!(decision.evidence.contains(&original));
    let chain = basis.records[1].task_chain.unwrap();
    assert_eq!(chain.goal_id, Some(decision.goal.id));
    let trust = before(&m, edge);
    let spec = MoveSpec {
        key: chain.action_id.unwrap(),
        evaluation_id: decision.evaluation.unwrap().evaluation_id,
        item: body(target(70), 501).item,
        from: decision.bound.unwrap().target.id,
        to: 12,
    };
    let state = cycle.prepare(spec).unwrap();
    assert_eq!(state, A::Prepared);
    assert_eq!(cycle.goal_state(decision.goal.id), Some(G::Active));
    assert_eq!(
        cycle.used(),
        Budget {
            evaluations: 1,
            observations: 2,
            ..Budget::default()
        }
    );
    assert_eq!(cycle.reserved(), Budget::default());
    assert_eq!(
        basis.boundary(
            &head(7),
            state,
            mem::BoundaryKind::ActionStart,
            mem::SerializationOrder::BlockFirst
        ),
        mem::BoundaryOutcome::Proceed {
            verified_block_seq: mem::BlockSeq(7)
        }
    );
    Trial {
        basis,
        trust,
        cycle,
        spec,
        goal: decision.goal.id,
        original,
    }
}

fn rereview(goal_id: u64, state: G, action: A) -> mem::GoalRereviewInput {
    mem::GoalRereviewInput {
        goal_id,
        state,
        review_revision: mem::ReviewRevision(4),
        p0_active: false,
        evidence_lost: true,
        caused_only_by_deletion_or_revocation: true,
        pending_actions: vec![action],
        verified_action_ids: BTreeSet::new(),
        independent_natural_resolution: None,
    }
}

fn loss_before_start(trial: &mut Trial) -> mem::BlockSnapshot {
    let key = trial.spec.key;
    let state = trial.trust.state(key).unwrap();
    assert_eq!(state, A::Prepared);
    let blocks = trial.basis.revoke();
    let correction = observation(504, 51, Fact::FreeBytes(4 * GIB));
    trial.basis.correction(&blocks, &correction);
    let fresh_key = correction.delivery.body.key;
    assert_eq!(
        trial
            .cycle
            .correct_basis(key, trial.original, correction, &head(7), running()),
        Ok(())
    );
    assert_eq!(trial.cycle.corrected_basis(trial.original), Some(fresh_key));
    assert_eq!(trial.cycle.goal_state(trial.goal), Some(G::Held));
    assert_eq!(
        trial.basis.boundary(
            &blocks,
            state,
            mem::BoundaryKind::ActionStart,
            mem::SerializationOrder::BlockFirst
        ),
        mem::BoundaryOutcome::CancelPrepared {
            action_transition: Some(A::Cancelled),
            reason: mem::MemoryError::RevocationBlocked,
        }
    );
    trial
        .trust
        .revoke(Block::Publisher(trial.basis.root.source_id));
    assert_eq!(trial.trust.state(key), Some(A::Cancelled));
    assert_eq!(trial.trust.goal(key), Some(G::Held));
    assert_eq!(trial.trust.resolve(key, None), Err(Error::Denied));
    let mut reads = 0;
    let mut calls = 0;
    let outcome = trial.cycle.recheck_and_start(
        key,
        &blocks,
        running,
        || {
            reads += 1;
            Err(Error::Unknown)
        },
        |_| {
            calls += 1;
            Ok(())
        },
    );
    assert_eq!(outcome, Err(Error::Stale));
    assert_eq!((reads, calls), (0, 0));
    assert_eq!(trial.cycle.prepare(trial.spec), Ok(A::Cancelled));
    assert_eq!(trial.trust.totals(), (Budget::default(), Budget::default()));
    blocks
}

fn natural_change() -> GoalChange {
    GoalChange::AtomicViaActive {
        reason: HeldClosure::IndependentNaturalResolution,
        end: G::Dropped,
    }
}

fn review_evidence(trial: &mut Trial, blocks: &mem::BlockSnapshot, free: Option<u64>) -> usize {
    let key = trial.spec.key;
    let mut plan = rereview(
        trial.goal,
        trial.trust.goal(key).unwrap(),
        trial.trust.state(key).unwrap(),
    );
    let mut request = evaluation(32, 52);
    request.change_permitted = false;
    let mut reads = 0;
    let result = trial.cycle.review_held(request, blocks, running, || {
        reads += 1;
        let check = final_check(52, free.ok_or(Error::Unknown)?, None);
        let sample = &check.samples[0];
        plan.caused_only_by_deletion_or_revocation = false;
        plan.independent_natural_resolution = Some(mem::NaturalResolutionEvidence {
            observation: sample.delivery.body,
            origin: sample.provenance.origin,
            expected_target: request.outcome.target,
            now: Some(check.now),
            scope: sample.target_scope.clone(),
            no_change_needed: free == Some(6 * GIB),
            protected_original_intact: true,
        });
        Ok(check)
    });
    assert_eq!(reads, 1);
    let review = mem::plan_goal_rereview(&plan, blocks, &BTreeSet::new());
    if free == Some(6 * GIB) {
        assert_eq!(result, Ok(natural_change()));
        let sample = plan.independent_natural_resolution.unwrap();
        assert_eq!(
            review,
            mem::GoalRereviewPlan::AtomicNaturalResolution {
                goal_id: trial.goal,
                event: GoalEvent::CloseHeld(HeldClosure::IndependentNaturalResolution),
                change: natural_change(),
                evidence_key: sample.observation.key.into(),
                preserved_verified_actions: BTreeSet::new(),
            }
        );
        let independent_report = [701, 702];
        assert_eq!(trial.trust.resolve(key, Some(&independent_report)), result);
    } else {
        assert_eq!(
            result,
            Err(if free.is_some() {
                Error::Denied
            } else {
                Error::Unknown
            })
        );
        assert_eq!(
            review,
            mem::GoalRereviewPlan::HoldEvidenceLost {
                goal_id: trial.goal,
                proposed_event: None,
                preserved_verified_actions: BTreeSet::new(),
            }
        );
        let incomplete = [701];
        assert_eq!(
            trial
                .trust
                .resolve(key, free.map(|_| incomplete.as_slice())),
            Err(Error::Denied)
        );
    }
    reads
}

fn unstarted(free: Option<u64>) -> Vec<usize> {
    let mut trial = trial(E::Request);
    let blocks = loss_before_start(&mut trial);
    let reads = review_evidence(&mut trial, &blocks, free);
    let goal = if free == Some(6 * GIB) {
        G::Dropped
    } else {
        G::Held
    };
    let used = Budget {
        evaluations: 2,
        observations: if free.is_some() { 5 } else { 2 },
        ..Budget::default()
    };
    let pending = Budget {
        observations: if free.is_some() { 0 } else { 3 },
        ..Budget::default()
    };
    assert_eq!(trial.cycle.used(), used);
    assert_eq!(trial.cycle.reserved(), pending);
    let image = trial.cycle.checkpoint();
    let witness = trial.cycle.checkpoint();
    let mut restored = Cycle::restore_synthetic(image, &witness, 2, &blocks, running()).unwrap();
    assert_eq!(restored.prepare(trial.spec), Ok(A::Cancelled));
    assert_eq!(restored.goal_state(trial.goal), Some(goal));
    assert_eq!(restored.used(), used);
    assert_eq!(restored.reserved(), pending);
    let key = trial.spec.key;
    let saved = trial.trust.snapshot();
    trial.trust.restart(saved);
    assert_eq!(trial.trust.state(key), Some(A::Cancelled));
    assert_eq!(trial.trust.goal(key), Some(goal));
    assert_eq!(trial.trust.request(key), Err(Error::Stale));
    sealed_off(&mut trial.trust, key, binding(&manifest()));
    prefix(&trial.trust, 0);
    check_sent(&trial.trust, false);
    vec![
        reads,
        trial.trust.effects().len(),
        trial.trust.rights(key),
        restored.used().observations as usize,
        restored.reserved().observations as usize,
    ]
}

fn copy_start(trial: &mut Trial, rig: &mut Rig, meter: Meter) -> Lease {
    let key = last_key(&trial.trust);
    assert_eq!(key, trial.spec.key);
    let chain = trial.basis.records[1].task_chain.unwrap();
    let task = rig.body.task;
    assert_eq!(chain.purpose_id, task.purpose_id);
    assert_eq!(chain.goal_id, Some(task.goal_id));
    assert_eq!(chain.task_id, Some(task.task_id));
    assert_eq!(chain.action_id, Some(key));
    assert_eq!(trial.goal, task.goal_id);
    assert_eq!(trial.spec.item, rig.body.item);
    assert_eq!(
        (trial.spec.from, trial.spec.to),
        (rig.body.source.id, rig.body.destination.id)
    );
    let lease = rig.prepare(key);
    rig.start(key, &lease);
    rig.world.set_clock(Some(at(51)));
    rig.world.set_meter(meter);
    let item = rig.world.observe().source.unwrap();
    assert_eq!(item, trial.spec.item);
    let result = trial.cycle.start_copy(
        key,
        &head(7),
        running,
        || Ok(final_check(51, 3 * GIB, Some(item))),
        |spec| {
            assert_eq!(spec, trial.spec);
            let copied = rig.step(spec.key, &lease, Stage::Copy);
            assert_eq!(copied, Ok(()));
            copied
        },
    );
    assert_eq!(result, Ok(A::Checking));
    assert_eq!(trial.cycle.reserved(), move_budget());
    physical(&rig.world, Some(item), Some(item), (1, 0));
    assert_eq!(rig.broker.snapshot().sequence(), 3);
    lease
}

fn effect_proof(rig: &Rig, spec: MoveSpec, removal: Option<Instant>) -> EffectCheck {
    let observed = rig.world.observe();
    assert_eq!(spec.item, rig.body.item);
    assert_eq!(
        (spec.from, spec.to),
        (rig.body.source.id, rig.body.destination.id)
    );
    assert_eq!(observed.remove_calls, u64::from(removal.is_some()));
    // 단일 이동의 목적별 계량을 넘긴다. 시각은 합성 시계 값이며 내구 영수증은 비공개다.
    let (measured, held) = rig.broker.purpose_usage(rig.body.task.purpose_id);
    EffectCheck {
        observed_at: at(53),
        source: (spec.from, observed.source),
        destination: (spec.to, observed.destination),
        copy_committed_at: (observed.copy_calls == 1).then_some(at(51)),
        removal_committed_at: removal,
        protected_unchanged: observed.protected_unchanged,
        non_execution_proven: false,
        measured_usage: (held == Budget::default()).then_some(measured),
    }
}

fn stop_after_copy(trial: &mut Trial, rig: &mut Rig, lease: &Lease) -> mem::BlockSnapshot {
    let key = trial.spec.key;
    let blocks = trial.basis.revoke();
    let state = rig.broker.state(key).unwrap();
    assert_eq!(
        trial.basis.boundary(
            &blocks,
            state,
            mem::BoundaryKind::EffectStart,
            mem::SerializationOrder::UseFirst
        ),
        mem::BoundaryOutcome::QuarantineInFlight {
            forbid_subsequent_effect: true,
            requires_review: true,
            assume_not_run: false,
            reason: mem::MemoryError::RevocationBlocked,
        }
    );
    assert_eq!(
        trial.basis.boundary(
            &blocks,
            state,
            mem::BoundaryKind::EffectStart,
            mem::SerializationOrder::BlockFirst
        ),
        mem::BoundaryOutcome::RejectedEffectStart {
            requires_review_if_prior_effect: true,
            reason: mem::MemoryError::RevocationBlocked,
        }
    );
    revoke_source(trial, &blocks);
    assert_eq!(rig.control.invalidate(), Ok(()));
    assert_eq!(rig.step(key, lease, Stage::Remove), Err(Error::Stale));
    assert_eq!(trial.trust.state(key), Some(A::Checking));
    assert_eq!(trial.trust.goal(key), Some(G::Held));
    assert_eq!(trial.trust.abandon(key, true), Err(Error::Denied));
    assert_eq!(trial.trust.resolve(key, Some(&REPORT)), Err(Error::Denied));
    sealed_off(&mut trial.trust, key, binding(&manifest()));
    let mut reads = 0;
    let mut removes = 0;
    let result = trial.cycle.continue_after_copy(
        key,
        &blocks,
        running,
        |_| {
            reads += 1;
            Err(Error::Unknown)
        },
        |_| {
            removes += 1;
            Ok(())
        },
    );
    assert_eq!(result, Err(Error::Stale));
    assert_eq!((reads, removes), (0, 0));
    assert_eq!(trial.cycle.goal_state(trial.goal), Some(G::Held));
    blocks
}

fn partial_review(trial: &mut Trial, rig: &mut Rig, blocks: &mem::BlockSnapshot) {
    let key = trial.spec.key;
    rig.world.set_clock(Some(at(53)));
    assert_eq!(rig.broker.state(key), Some(A::Started));
    let before = rig.broker.snapshot().sequence();
    assert_eq!(
        rig.broker.reconcile(&rig.control, &rig.world, key),
        Ok(Finding::Partial)
    );
    assert_eq!(rig.broker.snapshot().sequence(), before);
    rig.settle(key, Finding::Partial, A::Review);
    assert_eq!(rig.broker.snapshot().sequence(), before + 2);
    let mut checks = 0_usize;
    let result = trial.cycle.reconcile_move(key, running, |spec| {
        checks += 1;
        assert_eq!(spec, trial.spec);
        physical(&rig.world, Some(spec.item), Some(spec.item), (1, 0));
        Ok(effect_proof(rig, spec, None))
    });
    assert_eq!(checks, 1);
    assert_eq!(result, Ok(A::Review));
    assert_eq!(trial.cycle.prepare(trial.spec), result);
    assert_eq!(
        trial.cycle.used(),
        Budget {
            evaluations: 1,
            observations: 8,
            ..Budget::default()
        }
    );
    assert_eq!(trial.cycle.reserved(), move_budget());
    prefix(&trial.trust, 8);
    let received = trial.trust.received(key);
    let late = trial.trust.late(key);
    assert_eq!((received, late), (4, 0));
    let proof = evidence(key, &FLOW[..8], received, late, 7);
    assert_eq!(trial.trust.reconcile(proof), Err(Error::Partial));
    assert_eq!(trial.trust.state(key), Some(A::Review));
    assert_eq!(trial.trust.totals(), (charge(4, 7), Budget::default()));
    let action = rig.broker.state(key).unwrap();
    trial.basis.handoff(key, action);
    let plan = rereview(
        trial.goal,
        trial.cycle.goal_state(trial.goal).unwrap(),
        action,
    );
    assert_eq!(
        mem::plan_goal_rereview(&plan, blocks, &BTreeSet::new()),
        mem::GoalRereviewPlan::KeepReview {
            goal_id: trial.goal,
            current_goal_state: G::Held,
            preserved_verified_actions: BTreeSet::new(),
        }
    );
    assert_eq!(trial.trust.resolve(key, Some(&REPORT)), Err(Error::Denied));
    assert_eq!(
        trial.cycle.recover_control(running(), blocks),
        Err(Error::Unknown)
    );
}

fn revoke_source(trial: &mut Trial, blocks: &mem::BlockSnapshot) {
    assert_eq!(blocks.revocations.len(), 1);
    let blocked = blocks.revocations.iter().next().unwrap();
    let source = blocked.lineage_key.unwrap();
    assert_eq!(source, trial.basis.root);
    assert_eq!(Some(blocked.block_seq), blocks.latest_seq);
    let block = Block::Publisher(source.source_id);
    trial.trust.revoke(block);
    assert_eq!(trial.trust.snapshot().history, [(1, block)]);
}

fn rejected_outputs(t: &mut Trust, receipt: &[hormia_os::capability::Entry], action: A, goal: G) {
    let key = receipt.last().unwrap().key;
    let unchanged = |t: &Trust| {
        assert_eq!(t.effects(), receipt);
        assert_eq!(t.state(key), Some(action));
        assert_eq!(t.goal(key), Some(goal));
        assert_eq!(t.phase(key), Some(Phase::Quarantined));
        assert_eq!((t.received(key), t.late(key)), (4, 0));
        assert_eq!(t.totals(), (charge(4, 7), Budget::default()));
        assert_eq!(t.rights(key), 0);
        assert_eq!(t.report(key), None);
        check_sent(t, false);
    };
    unchanged(t);
    assert_eq!(t.publish(key, &REPORT), Err(Error::Stale));
    assert_eq!(t.approve_delivery(key, Some(DEST)), Err(Error::Stale));
    assert_eq!(t.deliver(key, DEST), Err(Error::Stale));
    unchanged(t);
}

// 신뢰 원장의 포기와 이동 종결 사이의 인과 관계·원자적 중간 전이는 공개되지 않는다.
fn held_copy(
    trial: &mut Trial,
    rig: &mut Rig,
    blocks: &mem::BlockSnapshot,
    accounting: (Budget, Budget),
) {
    let key = trial.spec.key;
    let sequence = rig.broker.snapshot().sequence();
    assert_eq!(sequence, 5);
    assert_eq!(rig.broker.state(key), Some(A::Review));
    assert_eq!(rig.broker.finding(key), Some(Finding::Partial));
    rig.settle(key, Finding::Partial, A::Review);
    assert_eq!(rig.broker.snapshot().sequence(), sequence);
    assert_eq!(
        rig.broker.purpose_usage(rig.body.task.purpose_id),
        accounting
    );
    let mut reads = 0_usize;
    let state = trial.cycle.reconcile_move(key, running, |_| {
        reads += 1;
        Err(Error::Unknown)
    });
    assert_eq!(state, Ok(A::Review));
    assert_eq!(trial.cycle.prepare(trial.spec), Ok(A::Review));
    assert_eq!(
        trial.cycle.qualify_retry(key, at(54), running()),
        Err(Error::Denied)
    );
    let review = trial
        .cycle
        .review_held(evaluation(32, 54), blocks, running, || {
            reads += 1;
            Err(Error::Unknown)
        });
    assert_eq!(review, Err(Error::Denied));
    let mut removes = 0_usize;
    let continuation = trial.cycle.continue_after_copy(
        key,
        blocks,
        running,
        |_| {
            reads += 1;
            Err(Error::Unknown)
        },
        |_| {
            removes += 1;
            Err(Error::Unknown)
        },
    );
    assert_eq!(continuation, Err(Error::Denied));
    assert_eq!((reads, removes), (0, 0));
    assert_eq!(
        trial.cycle.recover_control(running(), blocks),
        Err(Error::Unknown)
    );
    assert_eq!(trial.cycle.goal_state(trial.goal), Some(G::Held));
    assert_eq!(trial.cycle.reserved(), move_budget());
    physical(&rig.world, Some(rig.body.item), Some(rig.body.item), (1, 0));
}

// 합성 항목 전체를 복사한 뒤 삭제 전에 중단한다. 바이트 일부 기록은 재현하지 않는다.
fn partial(close: Option<bool>) -> Vec<usize> {
    let mut trial = trial(E::Publish);
    let mut rig = Rig::new(body(trial.spec.item.target, trial.spec.item.content_id));
    let used = Budget {
        read_bytes: 2 * GIB,
        ..Budget::default()
    };
    let unknown = Budget {
        write_bytes: 2 * GIB,
        ..Budget::default()
    };
    let meter = if close.is_some() {
        Meter::Exact(move_budget())
    } else {
        Meter::Partial { used, unknown }
    };
    let lease = copy_start(&mut trial, &mut rig, meter);
    let receipt = trial.trust.effects().to_vec();
    let key = receipt.last().unwrap().key;
    assert_eq!(key, trial.spec.key);
    let blocks = stop_after_copy(&mut trial, &mut rig, &lease);
    let checking = trial.cycle.checkpoint();
    partial_review(&mut trial, &mut rig, &blocks);
    let reviewed = trial.cycle.checkpoint();
    let policy = trial.trust.snapshot();
    rejected_outputs(&mut trial.trust, &receipt, A::Review, G::Held);
    let accounting = rig.broker.purpose_usage(rig.body.task.purpose_id);
    let cycle_usage = trial.cycle.used();
    if let Some(close_goal) = close {
        assert_eq!(
            rig.broker.purpose_usage(1),
            (move_budget(), Budget::default())
        );
        assert_eq!(trial.trust.abandon(key, false), Ok(()));
        assert_eq!(trial.trust.state(key), Some(A::Cancelled));
        assert_eq!(trial.trust.goal(key), Some(G::Held));
        assert_eq!(trial.trust.resolve(key, Some(&REPORT)), Err(Error::Denied));
        rejected_outputs(&mut trial.trust, &receipt, A::Cancelled, G::Held);
        held_copy(&mut trial, &mut rig, &blocks, accounting);
        if close_goal {
            assert_eq!(trial.trust.abandon(key, true), Ok(()));
        }
    } else {
        assert_eq!(rig.broker.purpose_usage(1), (used, unknown));
    }
    let goal = if close == Some(true) {
        G::Dropped
    } else {
        G::Held
    };
    let action = if close.is_some() {
        A::Cancelled
    } else {
        A::Review
    };
    assert_eq!(trial.trust.state(key), Some(action));
    assert_eq!(trial.trust.goal(key), Some(goal));
    rejected_outputs(&mut trial.trust, &receipt, action, goal);
    prefix(&trial.trust, 8);
    check_sent(&trial.trust, false);
    let fresh = rig.control.grant(rig.body).unwrap();
    assert_eq!(
        rig.broker
            .retry(&mut rig.control, key, move_budget(), &fresh),
        Err(Error::Stale)
    );
    held_copy(&mut trial, &mut rig, &blocks, accounting);
    assert_eq!(trial.cycle.used(), cycle_usage);
    assert_eq!(trial.trust.snapshot(), policy);
    trial.trust.restart(policy.clone());
    assert_eq!(trial.trust.snapshot(), policy);
    assert_eq!(trial.trust.state(key), Some(action));
    assert_eq!(trial.trust.goal(key), Some(goal));
    assert_eq!(trial.trust.totals(), (charge(4, 7), Budget::default()));
    sealed_off(&mut trial.trust, key, binding(&manifest()));
    rejected_outputs(&mut trial.trust, &receipt, action, goal);
    prefix(&trial.trust, 8);
    check_sent(&trial.trust, false);
    let sequence = rig.broker.snapshot().sequence();
    rig.broker = Broker::restore(rig.broker.snapshot(), &mut rig.control).unwrap();
    assert_eq!(rig.broker.state(key), Some(A::Review));
    assert_eq!(rig.broker.finding(key), Some(Finding::Partial));
    assert_eq!(rig.broker.purpose_usage(1), accounting);
    assert_eq!(rig.broker.snapshot().sequence(), sequence);
    held_copy(&mut trial, &mut rig, &blocks, accounting);
    assert_eq!(trial.cycle.used(), cycle_usage);
    // 실제 대조 전후 체크포인트를 구분한다. 외부 독립 증인은 관찰할 수 없다.
    assert!(matches!(
        Cycle::restore_synthetic(trial.cycle.checkpoint(), &checking, 2, &blocks, running()),
        Err(Error::Unknown)
    ));
    let image = trial.cycle.checkpoint();
    let mut restored = Cycle::restore_synthetic(image, &reviewed, 2, &blocks, running()).unwrap();
    assert_eq!(restored.prepare(trial.spec), Err(Error::Unknown));
    assert_eq!(
        restored.recover_control(running(), &blocks),
        Err(Error::Unknown)
    );
    assert_eq!(restored.goal_state(trial.goal), Some(G::Held));
    assert_eq!(restored.used(), cycle_usage);
    assert_eq!(restored.reserved(), move_budget());
    physical(&rig.world, Some(rig.body.item), Some(rig.body.item), (1, 0));
    let observed = rig.world.observe();
    vec![
        observed.copy_calls as usize,
        observed.remove_calls as usize,
        count(&trial.trust, E::Child),
        count(&trial.trust, E::Publish),
        trial.trust.deliveries().len(),
        trial.trust.rights(key),
        accounting.1.write_bytes as usize,
    ]
}

fn complete_move(trial: &mut Trial, rig: &mut Rig) {
    let lease = copy_start(trial, rig, Meter::Exact(move_budget()));
    let key = trial.spec.key;
    let item = rig.body.item;
    let observed = rig.world.observe();
    rig.world.set_clock(Some(at(52)));
    let result = trial.cycle.continue_after_copy(
        key,
        &head(7),
        running,
        |spec| {
            Ok(hormia_os::adapters::RemovalCheck {
                copies: EffectCheck {
                    observed_at: at(52),
                    source: (spec.from, observed.source),
                    destination: (spec.to, observed.destination),
                    copy_committed_at: Some(at(51)),
                    removal_committed_at: None,
                    protected_unchanged: observed.protected_unchanged,
                    non_execution_proven: false,
                    measured_usage: Some(move_budget()),
                },
                current: final_check(52, 3 * GIB, Some(item)),
            })
        },
        |spec| rig.step(spec.key, &lease, Stage::Remove),
    );
    assert_eq!(result, Ok(A::Checking));
    physical(&rig.world, None, Some(item), (1, 1));
    rig.settle(key, Finding::Verified, A::Verified);
    assert_eq!(
        trial
            .cycle
            .reconcile_move(key, running, |spec| Ok(effect_proof(
                rig,
                spec,
                Some(at(52))
            ))),
        Ok(A::Verified)
    );
    assert_eq!(trial.trust.publish(key, &REPORT), Ok(()));
    assert_eq!(
        trial.trust.reconcile(evidence(key, &FLOW[..9], 4, 0, 7)),
        Ok(())
    );
    assert_eq!(trial.trust.state(key), Some(A::Verified));
    assert_eq!(
        trial
            .cycle
            .assess_benefit(key, at(60), &head(7), running, || Ok([
                observation(801, 60, Fact::FreeBytes(5 * GIB)),
                observation(802, 60, Fact::ProtectedOriginalIntact(true)),
            ])),
        Ok(G::Satisfied)
    );
    assert_eq!(
        trial.cycle.used(),
        Budget {
            evaluations: 1,
            observations: 16,
            ..move_budget()
        }
    );
    assert_eq!(trial.cycle.reserved(), Budget::default());
}

fn terminal() -> Vec<usize> {
    let mut trial = trial(E::Publish);
    let mut rig = Rig::new(body(trial.spec.item.target, trial.spec.item.content_id));
    complete_move(&mut trial, &mut rig);
    let key = trial.spec.key;
    let receipt = trial.trust.effects().to_vec();
    let sequence = rig.broker.snapshot().sequence();
    let usage = trial.cycle.used();
    assert_eq!(rig.broker.state(key), Some(A::Verified));
    assert_eq!(trial.trust.report(key), Some(REPORT.as_slice()));
    assert_eq!(trial.trust.goal(key), Some(G::Active));
    let mut reads = 0_usize;
    let mut replay = |cycle: &mut Cycle, blocks: &mem::BlockSnapshot| {
        cycle.assess_benefit(key, at(60), blocks, running, || {
            reads += 1;
            Err(Error::Unknown)
        })
    };
    assert_eq!(replay(&mut trial.cycle, &head(7)), Ok(G::Satisfied));
    let blocks = trial.basis.revoke();
    revoke_source(&mut trial, &blocks);
    assert_eq!(rig.control.invalidate(), Ok(()));
    assert_eq!(trial.cycle.recover_control(running(), &blocks), Ok(()));
    assert_eq!(replay(&mut trial.cycle, &blocks), Err(Error::Stale));
    assert_eq!(reads, 0);
    let action = trial.cycle.prepare(trial.spec).unwrap();
    let goal = trial.cycle.goal_state(trial.goal).unwrap();
    assert_eq!((action, goal), (A::Verified, G::Satisfied));
    let mut plan = rereview(trial.goal, goal, action);
    plan.verified_action_ids.insert(key);
    assert_eq!(
        mem::plan_goal_rereview(&plan, &blocks, &BTreeSet::new()),
        mem::GoalRereviewPlan::TerminalUnchanged {
            goal_id: trial.goal,
            state: G::Satisfied,
            preserved_verified_actions: BTreeSet::from([KEY]),
        }
    );
    assert_eq!(trial.trust.state(key), Some(A::Verified));
    assert_eq!(trial.trust.totals(), (charge(4, 7), Budget::default()));
    assert_eq!(rig.broker.finding(key), Some(Finding::Verified));
    assert_eq!(
        rig.broker.purpose_usage(1),
        (move_budget(), Budget::default())
    );
    // 종결된 목표는 주기의 Satisfied다. 신뢰 원장은 검증 행동을 보존하되 목표는 보류한다.
    assert_eq!(trial.trust.abandon(key, true), Err(Error::Denied));
    rejected_outputs(&mut trial.trust, &receipt, A::Verified, G::Held);
    sealed_off(&mut trial.trust, key, binding(&manifest()));
    prefix(&trial.trust, 9);
    check_sent(&trial.trust, false);
    let fresh = rig.control.grant(rig.body).unwrap();
    assert_eq!(
        rig.broker
            .retry(&mut rig.control, key, move_budget(), &fresh),
        Err(Error::Stale)
    );
    rig.settle(key, Finding::Verified, A::Verified);
    assert_eq!(rig.broker.snapshot().sequence(), sequence);
    assert_eq!(trial.cycle.prepare(trial.spec), Ok(A::Verified));
    assert_eq!(trial.cycle.goal_state(trial.goal), Some(G::Satisfied));
    assert_eq!(trial.cycle.used(), usage);
    assert_eq!(trial.cycle.reserved(), Budget::default());
    physical(&rig.world, None, Some(rig.body.item), (1, 1));
    let observed = rig.world.observe();
    vec![
        observed.copy_calls as usize,
        observed.remove_calls as usize,
        count(&trial.trust, E::Publish),
        trial.trust.rights(key),
        trial.trust.deliveries().len(),
    ]
}

#[test]
fn purge() {
    let expected: &[(Slot, &[usize])] = &[
        (("X14", "A"), &[1, 0, 0, 5, 0]),
        (("X14", "B"), &[1, 0, 0, 5, 0]),
        (("X14", "C"), &[1, 0, 0, 2, 3]),
        (("X15", "partial"), &[1, 0, 1, 0, 0, 0, 2_147_483_648]),
        (("X15", "action-only"), &[1, 0, 1, 0, 0, 0, 0]),
        (("X15", "goal-close"), &[1, 0, 1, 0, 0, 0, 0]),
        (("X15", "terminal"), &[1, 1, 1, 0, 0]),
    ];
    let result = verify_plan("revocation::purge", expected, |group| {
        group.run(("X14", "A"), || unstarted(Some(6 * GIB)));
        group.run(("X14", "B"), || unstarted(Some(3 * GIB)));
        group.run(("X14", "C"), || unstarted(None));
        // 자식·게시·발송은 신뢰 원장의 효과 기록이며 실제 격리·대기열 인수는 미관찰이다.
        group.run(("X15", "partial"), || partial(None));
        group.run(("X15", "action-only"), || partial(Some(false)));
        group.run(("X15", "goal-close"), || partial(Some(true)));
        group.run(("X15", "terminal"), terminal);
    });
    assert_eq!(result, Ok(()));
}
