use super::observe::verify_plan;
use hormia_os::adapters::{
    SyntheticItem,
    phase2::{Meter, Stage, World},
};
use hormia_os::broker::{Body, Broker, Control, Finding, Lease, ResumeRequest};
use hormia_os::capability::{
    Binding, Block, Change, Component, Delivery, Effect, FileGrade, Level, Manifest, Measurement,
    Mode, Phase, Proof, Role, Route, Trust,
};
use hormia_os::domain::{
    ActionState as Action, Budget, Error, GoalChange, GoalState as Goal, HeldClosure, Instant,
    Target, Task,
};
use hormia_os::interface::Registration;

const KEY: u64 = 71;
const SECOND: u64 = 72;
const THIRD: u64 = 73;
const CONFIG: Target = Target {
    id: 91,
    generation: 3,
};
const FIXED: Binding = Binding {
    route: Some(Route::Static),
    provider: 10,
    name: "cache.list.v1",
    version: 1,
    build: Target {
        id: 1,
        generation: 1,
    },
    catalog: 6,
};
const TOOL: Binding = Binding {
    route: Some(Route::Dynamic),
    provider: 11,
    name: "cache.list.v1",
    version: 1,
    build: Target {
        id: 301,
        generation: 2,
    },
    catalog: 7,
};
const NEXT: Binding = Binding {
    version: 2,
    build: Target {
        id: 302,
        generation: 3,
    },
    ..TOOL
};
const PIN: [u8; 4] = [12, 35, 46, 81];
const REPORT: [u64; 3] = [13, 17, 29];
const SEND: Delivery = Delivery {
    recipient: 81,
    fields: 5,
    until: 20,
};
const OFFICIAL: Proof = Proof::Official { published: true };
const DEBIAN: Proof = Proof::Debian {
    authenticated: true,
    scripts_reviewed: true,
};
const COMMUNITY: Proof = Proof::Community {
    reviewed: true,
    adopted: true,
};
const ROLES: [Role; 4] = [Role::Direct, Role::Transitive, Role::Toolchain, Role::Hook];
const ACQUIRED: [Effect; 8] = [
    Effect::Request,
    Effect::Receive,
    Effect::Seal,
    Effect::Inspect,
    Effect::Build,
    Effect::Register,
    Effect::Invoke,
    Effect::Publish,
];

fn bill(read_bytes: u64, cost_units: u64) -> Budget {
    Budget {
        read_bytes,
        cost_units,
        ..Budget::default()
    }
}

fn hold() -> Budget {
    bill(4, 8)
}

fn limit() -> Budget {
    bill(32, 64)
}

fn manifest(binding: Binding) -> Manifest {
    let components = ROLES
        .into_iter()
        .zip(1_u64..)
        .map(|(role, id)| Component {
            role,
            publisher: 20 + id,
            repository: 30 + id,
            release: Target {
                id: 100 + id,
                generation: 2,
            },
            content: 200 + id,
        })
        .collect();
    Manifest {
        build: binding.build,
        provider: binding.provider,
        name: binding.name,
        version: binding.version,
        catalog: binding.catalog,
        components,
        package: vec![12, 35, 46, 81],
        expected: vec![13, 17, 29],
    }
}

fn local(binding: Binding) -> Manifest {
    Manifest {
        components: Vec::new(),
        package: Vec::new(),
        ..manifest(binding)
    }
}

fn owner(m: &Manifest, mode: Mode, budget: Budget) -> Trust {
    let mut trust = Trust::new(mode, budget, CONFIG);
    trust.isolation(Some(CONFIG));
    for &component in &m.components {
        trust.review(component, OFFICIAL);
    }
    trust
}

fn delegated(m: &Manifest, budget: Budget) -> Trust {
    let mut trust = owner(m, Mode::Autonomous, budget);
    trust.delegate(m.clone(), false, 100);
    trust
}

fn point(trust: &Trust, key: u64, action: Action, phase: Phase, goal: Goal, rights: usize) {
    assert_eq!(trust.state(key), Some(action));
    assert_eq!(trust.phase(key), Some(phase));
    assert_eq!(trust.goal(key), Some(goal));
    assert_eq!(trust.rights(key), rights);
}

fn trace(trust: &Trust, key: u64) -> Vec<Effect> {
    trust
        .effects()
        .iter()
        .filter(|entry| entry.key == key)
        .map(|entry| entry.kind)
        .collect()
}

fn count(trust: &Trust, kind: Effect) -> usize {
    trust.effects().iter().filter(|e| e.kind == kind).count()
}

fn recorded(trust: &Trust, key: u64, kind: Effect) -> u64 {
    let entry = trust.effects().last().unwrap();
    assert_eq!((entry.key, entry.kind), (key, kind));
    entry.key
}

fn observations(trust: &Trust, key: u64) -> Vec<usize> {
    vec![
        trace(trust, key).len(),
        trust.received(key),
        trust.late(key),
        trust.rights(key),
        trust.deliveries().len(),
    ]
}

// 호출 흔적과 수신량은 제품에서 읽고, 비용과 상대방 응답만 별도로 공급한다.
fn witness(trust: &Trust, key: u64, used: Option<Budget>, accepted: Option<bool>) -> Measurement {
    Measurement {
        key,
        effects: trace(trust, key),
        received: trust.received(key),
        late: trust.late(key),
        used,
        accepted,
    }
}

fn reject(trust: &mut Trust, m: &Manifest, error: Error) {
    let before = trust.snapshot();
    assert_eq!(trust.prepare(KEY, m, hold()), Err(error));
    assert_eq!(trust.request(KEY), Err(Error::Denied));
    assert_eq!(trust.open(KEY), Err(Error::Denied));
    assert_eq!(trust.build(KEY, m.build), Err(Error::Denied));
    assert_eq!(trust.state(KEY), None);
    assert_eq!(trust.phase(KEY), None);
    assert_eq!(trust.goal(KEY), None);
    assert_eq!(trust.rights(KEY), 0);
    assert_eq!(trust.received(KEY), 0);
    assert_eq!(trust.late(KEY), 0);
    assert_eq!(trust.report(KEY), None);
    assert!(trust.effects().is_empty());
    assert!(trust.deliveries().is_empty());
    assert_eq!(trust.totals(), (Budget::default(), Budget::default()));
    assert_eq!(trust.snapshot(), before);
}

fn prepare(trust: &mut Trust, key: u64, m: &Manifest, reservation: Budget) {
    assert_eq!(trust.prepare(key, m, reservation), Ok(()));
    point(
        trust,
        key,
        Action::Prepared,
        Phase::Prepared,
        Goal::Active,
        0,
    );
    assert!(trace(trust, key).is_empty());
    assert_eq!(trust.report(key), None);
}

fn ready(m: &Manifest) -> Trust {
    let mut trust = delegated(m, limit());
    prepare(&mut trust, KEY, m, hold());
    assert_eq!(trust.totals(), (Budget::default(), hold()));
    trust
}

fn receive(trust: &mut Trust, key: u64) {
    assert_eq!(trust.request(key), Ok(()));
    let key = recorded(trust, key, Effect::Request);
    point(
        trust,
        key,
        Action::Started,
        Phase::Requested,
        Goal::Active,
        0,
    );
    assert_eq!(trust.arrive(key, &PIN), Err(Error::Stale));
    assert_eq!(trust.received(key), 0);
    assert_eq!(trust.open(key), Ok(()));
    let key = recorded(trust, key, Effect::Receive);
    assert_eq!(trust.arrive(key, &PIN[..2]), Ok(()));
    assert_eq!(trust.received(key), 2);
    assert_eq!(trust.arrive(key, &PIN[2..]), Ok(()));
    assert_eq!(trust.received(key), PIN.len());
    assert_eq!(trust.late(key), 0);
    point(
        trust,
        key,
        Action::Started,
        Phase::Receiving,
        Goal::Active,
        0,
    );
}

fn inspected(trust: &mut Trust, key: u64, m: &Manifest) {
    receive(trust, key);
    assert_eq!(trust.seal(key), Ok(()));
    let key = recorded(trust, key, Effect::Seal);
    assert_eq!(trust.phase(key), Some(Phase::Sealed));
    assert_eq!(trust.arrive(key, &[8]), Err(Error::Stale));
    assert_eq!(trust.received(key), PIN.len());
    assert_eq!(trust.inspect(key, &m.components), Ok(()));
    point(
        trust,
        key,
        Action::Started,
        Phase::Inspected,
        Goal::Active,
        0,
    );
    assert_eq!(trace(trust, key), ACQUIRED[..4]);
}

fn tested(trust: &mut Trust, key: u64, binding: Binding, sample: &[u64]) {
    assert_eq!(trust.build(key, binding.build), Ok(()));
    let key = recorded(trust, key, Effect::Build);
    assert_eq!(trust.phase(key), Some(Phase::Built));
    assert_eq!(trust.register(key, binding), Err(Error::Stale));
    assert_eq!(trust.verify(key, binding.build, Some(sample)), Ok(()));
    point(trust, key, Action::Started, Phase::Tested, Goal::Active, 0);
    assert_eq!(trust.invoke(key, binding), Err(Error::Stale));
}

fn register(trust: &mut Trust, key: u64, binding: Binding) {
    assert_eq!(trust.register(key, binding), Ok(()));
    let key = recorded(trust, key, Effect::Register);
    point(
        trust,
        key,
        Action::Started,
        Phase::Available,
        Goal::Active,
        0,
    );
    assert_eq!(trust.invoke(key, binding), Err(Error::Denied));
    assert_eq!(trust.report(key), None);
}

fn start_tool(trust: &mut Trust, key: u64, binding: Binding, child: bool) {
    assert_eq!(trust.authorize(key, binding, child), Ok(()));
    assert_eq!(trust.rights(key), if child { 2 } else { 1 });
    assert_eq!(trust.authorize(key, binding, false), Err(Error::Denied));
    assert_eq!(trust.invoke(key, binding), Ok(()));
    let key = recorded(trust, key, Effect::Invoke);
    point(
        trust,
        key,
        Action::Started,
        Phase::Running,
        Goal::Active,
        usize::from(child),
    );
    assert_eq!(trust.invoke(key, binding), Err(Error::Stale));
    assert_eq!(trust.report(key), None);
}

fn publish(trust: &mut Trust, key: u64, sample: &[u64]) {
    assert_eq!(trust.publish(key, sample), Ok(()));
    let key = recorded(trust, key, Effect::Publish);
    point(
        trust,
        key,
        Action::Started,
        Phase::Published,
        Goal::Active,
        0,
    );
    assert_eq!(trust.report(key), Some(sample));
    assert_eq!(trust.publish(key, sample), Err(Error::Stale));
    assert_eq!(trust.child(key), Err(Error::Stale));
    assert_eq!(trust.deliver(key, SEND), Err(Error::Denied));
}

fn available(trust: &mut Trust, key: u64, m: &Manifest) {
    inspected(trust, key, m);
    tested(trust, key, TOOL, &REPORT);
    register(trust, key, TOOL);
    assert_eq!(trace(trust, key), ACQUIRED[..6]);
}

fn published() -> Trust {
    let m = manifest(TOOL);
    let mut trust = ready(&m);
    available(&mut trust, KEY, &m);
    start_tool(&mut trust, KEY, TOOL, false);
    assert_eq!(trust.child(KEY), Err(Error::Denied));
    publish(&mut trust, KEY, &REPORT);
    assert_eq!(trace(&trust, KEY), ACQUIRED);
    assert!(trust.deliveries().is_empty());
    trust
}

fn verified(trust: &mut Trust, key: u64, usage: Budget) {
    let proof = witness(trust, key, Some(usage), Some(true));
    assert_eq!(trust.reconcile(proof.clone()), Ok(()));
    point(
        trust,
        key,
        Action::Verified,
        Phase::Published,
        Goal::Active,
        0,
    );
    assert_eq!(trust.reconcile(proof), Err(Error::Stale));
    assert_eq!(trust.approve_delivery(key, Some(SEND)), Err(Error::Stale));
    assert_eq!(trust.deliver(key, SEND), Err(Error::Denied));
}

// 격리 뒤에는 각 경계를 실제로 다시 호출해 잔여 권한을 검사한다.
fn fenced(trust: &mut Trust, key: u64) {
    let history = trust.effects().to_vec();
    let receipts = trust.deliveries();
    let totals = trust.totals();
    assert_eq!(trust.phase(key), Some(Phase::Quarantined));
    assert_eq!(trust.rights(key), 0);
    assert_eq!(trust.report(key), None);
    assert_eq!(trust.request(key), Err(Error::Stale));
    assert_eq!(trust.open(key), Err(Error::Stale));
    assert_eq!(trust.seal(key), Err(Error::Stale));
    assert_eq!(trust.inspect(key, &[]), Err(Error::Stale));
    assert_eq!(trust.build(key, TOOL.build), Err(Error::Stale));
    assert_eq!(
        trust.verify(key, TOOL.build, Some(&REPORT)),
        Err(Error::Stale)
    );
    assert_eq!(trust.register(key, TOOL), Err(Error::Stale));
    assert_eq!(trust.authorize(key, TOOL, true), Err(Error::Stale));
    assert_eq!(trust.invoke(key, TOOL), Err(Error::Stale));
    assert_eq!(trust.child(key), Err(Error::Stale));
    assert_eq!(trust.publish(key, &REPORT), Err(Error::Stale));
    assert_eq!(trust.approve_delivery(key, Some(SEND)), Err(Error::Stale));
    assert_eq!(trust.deliver(key, SEND), Err(Error::Stale));
    assert_eq!(trust.effects(), history.as_slice());
    assert_eq!(trust.deliveries(), receipts);
    assert_eq!(trust.totals(), totals);
}

fn without_grant(mode: Mode) -> Vec<usize> {
    let m = manifest(TOOL);
    let mut bare = Trust::new(mode, limit(), CONFIG);
    reject(&mut bare, &m, Error::Denied);
    let mut reviewed = owner(&m, mode, limit());
    reject(&mut reviewed, &m, Error::Denied);
    assert_eq!(reviewed.authorize(KEY, TOOL, true), Err(Error::Denied));
    vec![
        bare.effects().len(),
        reviewed.effects().len(),
        reviewed.rights(KEY),
    ]
}

fn static_read(trust: &mut Trust, key: u64) {
    let binding = trust.static_binding().unwrap();
    assert_eq!(binding, FIXED);
    assert_eq!(trust.invoke(key, binding), Err(Error::Denied));
    assert_eq!(trust.authorize(key, binding, true), Ok(()));
    assert_eq!(trust.rights(key), 1);
    assert_eq!(trust.invoke(key, binding), Ok(()));
    let key = recorded(trust, key, Effect::StaticRead);
    assert_eq!(trust.rights(key), 0);
    assert_eq!(trust.invoke(key, binding), Err(Error::Denied));
    assert_eq!(trust.child(key), Err(Error::Stale));
}

fn paired_routes() -> Vec<usize> {
    let mut m = local(TOOL);
    let mut trust = delegated(&m, limit());
    assert_eq!(
        trust.install_static(FIXED, Registration::reviewed()),
        Ok(())
    );
    assert_eq!(
        trust.install_static(FIXED, Registration::reviewed()),
        Err(Error::Denied)
    );
    let original = trust.static_binding();
    for (key, input) in [(KEY, [13, 17, 29]), (SECOND, [31, 37, 41])] {
        m.expected = input.to_vec();
        if key == SECOND {
            trust.delegate(m.clone(), false, 100);
        }
        prepare(&mut trust, key, &m, hold());
        assert_eq!(trust.request(key), Err(Error::Denied));
        assert_eq!(trust.authorize(key, TOOL, false), Err(Error::Stale));
        static_read(&mut trust, key);
        assert_eq!(trust.phase(key), Some(Phase::Prepared));
        tested(&mut trust, key, TOOL, &input);
        for wrong in [
            FIXED,
            Binding {
                route: None,
                ..TOOL
            },
            Binding { catalog: 8, ..TOOL },
            Binding {
                provider: 19,
                ..TOOL
            },
            Binding { version: 2, ..TOOL },
            Binding {
                build: NEXT.build,
                ..TOOL
            },
        ] {
            assert_eq!(trust.register(key, wrong), Err(Error::Denied));
            assert_eq!(trust.phase(key), Some(Phase::Tested));
            assert_eq!(trust.rights(key), 0);
        }
        register(&mut trust, key, TOOL);
        let ambiguous = Binding {
            route: None,
            ..TOOL
        };
        assert_eq!(trust.authorize(key, ambiguous, false), Err(Error::Invalid));
        assert_eq!(trust.invoke(key, ambiguous), Err(Error::Invalid));
        assert_eq!(trust.authorize(key, NEXT, false), Err(Error::Denied));
        assert_eq!(trust.authorize(key, TOOL, false), Ok(()));
        assert_eq!(trust.invoke(key, FIXED), Err(Error::Denied));
        assert_eq!(trust.authorize(key, FIXED, false), Err(Error::Denied));
        assert_eq!(trust.rights(key), 1);
        assert_eq!(trust.invoke(key, TOOL), Ok(()));
        publish(&mut trust, key, &input);
        assert_eq!(trust.report(key), Some(input.as_slice()));
        verified(&mut trust, key, bill(0, 2));
        assert_eq!(trust.static_binding(), original);
        assert_eq!(
            trace(&trust, key),
            [
                Effect::StaticRead,
                Effect::Build,
                Effect::Register,
                Effect::Invoke,
                Effect::Publish,
            ]
        );
    }
    assert_eq!(trust.totals(), (bill(0, 4), Budget::default()));
    assert!(trust.deliveries().is_empty());
    vec![
        count(&trust, Effect::StaticRead),
        count(&trust, Effect::Register),
        count(&trust, Effect::Publish),
        count(&trust, Effect::Send),
    ]
}

fn invalid_static_rows() -> Vec<usize> {
    let row = Registration::reviewed();
    let mut starts = Vec::new();
    for bad in [
        Registration { build: 2, ..row },
        Registration { adapter: 2, ..row },
        Registration { version: 2, ..row },
        Registration {
            reviewed: false,
            ..row
        },
        Registration {
            supported: false,
            ..row
        },
        Registration {
            enabled: false,
            ..row
        },
        Registration { list: false, ..row },
        Registration {
            route: hormia_os::interface::Route::Installed,
            ..row
        },
    ] {
        let m = local(TOOL);
        let mut trust = ready(&m);
        assert_eq!(trust.install_static(FIXED, bad), Err(Error::Denied));
        assert_eq!(trust.static_binding(), None);
        assert_eq!(trust.authorize(KEY, FIXED, false), Err(Error::Denied));
        tested(&mut trust, KEY, TOOL, &REPORT);
        register(&mut trust, KEY, TOOL);
        assert_eq!(trust.invoke(KEY, FIXED), Err(Error::Denied));
        start_tool(&mut trust, KEY, TOOL, false);
        publish(&mut trust, KEY, &REPORT);
        assert_eq!(count(&trust, Effect::StaticRead), 0);
        assert_eq!(count(&trust, Effect::Register), 1);
        starts.push(count(&trust, Effect::Invoke));
    }
    starts
}

fn route_revocation(static_used: bool, revoke_static: bool) -> Vec<usize> {
    let m = local(TOOL);
    let mut trust = ready(&m);
    trust
        .install_static(FIXED, Registration::reviewed())
        .unwrap();
    if static_used {
        static_read(&mut trust, KEY);
    }
    tested(&mut trust, KEY, TOOL, &REPORT);
    register(&mut trust, KEY, TOOL);
    trust.authorize(KEY, TOOL, true).unwrap();
    assert_eq!(trust.rights(KEY), 2);
    if revoke_static {
        trust.revoke(Block::Release(FIXED.build));
        assert_eq!(trust.static_binding(), None);
        if static_used {
            fenced(&mut trust, KEY);
        } else {
            assert_eq!(trust.invoke(KEY, FIXED), Err(Error::Denied));
            assert_eq!(trust.invoke(KEY, TOOL), Ok(()));
            publish(&mut trust, KEY, &REPORT);
        }
    } else {
        trust.revoke(Block::Release(TOOL.build));
        assert_eq!(trust.static_binding(), Some(FIXED));
        fenced(&mut trust, KEY);
        let next = local(NEXT);
        trust.delegate(next.clone(), false, 100);
        prepare(&mut trust, SECOND, &next, hold());
        assert_eq!(trust.invoke(SECOND, TOOL), Err(Error::Stale));
        static_read(&mut trust, SECOND);
        assert_eq!(trust.report(SECOND), None);
    }
    assert!(trust.deliveries().is_empty());
    vec![
        count(&trust, Effect::StaticRead),
        count(&trust, Effect::Invoke),
        trust.rights(KEY),
    ]
}

enum Dispatch {
    Silent,
    Declined,
    Once,
    Changed(Delivery),
    Invalid(Delivery),
    Expired,
    Withdrawn,
}

fn dispatch(case: Dispatch) -> Vec<usize> {
    let mut trust = published();
    let key = recorded(&trust, KEY, Effect::Publish);
    match case {
        Dispatch::Silent => assert_eq!(trust.deliver(key, SEND), Err(Error::Denied)),
        Dispatch::Declined => {
            trust.approve_delivery(key, None).unwrap();
            assert_eq!(trust.deliver(key, SEND), Err(Error::Denied));
        }
        Dispatch::Once => {
            trust.approve_delivery(key, Some(SEND)).unwrap();
            assert_eq!(trust.rights(key), 1);
            assert_eq!(trust.deliver(key, SEND), Ok(()));
            let sent = recorded(&trust, key, Effect::Send);
            assert_eq!(trust.deliveries(), [(sent, SEND)]);
            assert_eq!(trust.deliver(sent, SEND), Err(Error::Denied));
            assert_eq!(trust.approve_delivery(sent, Some(SEND)), Err(Error::Stale));
        }
        Dispatch::Changed(request) => {
            trust.approve_delivery(key, Some(SEND)).unwrap();
            assert_eq!(trust.deliver(key, request), Err(Error::Denied));
            assert_eq!(trust.rights(key), 1);
            assert!(trust.deliveries().is_empty());
            trust.approve_delivery(key, None).unwrap();
        }
        Dispatch::Invalid(grant) => {
            trust.approve_delivery(key, Some(grant)).unwrap();
            assert_eq!(trust.deliver(key, grant), Err(Error::Denied));
            trust.approve_delivery(key, None).unwrap();
        }
        Dispatch::Expired => {
            trust.approve_delivery(key, Some(SEND)).unwrap();
            assert_eq!(trust.rights(key), 1);
            trust.tick(SEND.until);
            assert_eq!(trust.rights(key), 0);
            trust.tick(1);
            trust.approve_delivery(key, Some(SEND)).unwrap();
            assert_eq!(trust.deliver(key, SEND), Err(Error::Denied));
        }
        Dispatch::Withdrawn => {
            trust.approve_delivery(key, Some(SEND)).unwrap();
            assert_eq!(trust.rights(key), 1);
            trust.approve_delivery(key, None).unwrap();
            assert_eq!(trust.deliver(key, SEND), Err(Error::Denied));
        }
    }
    assert_eq!(trust.report(key), Some(REPORT.as_slice()));
    assert_eq!(trust.rights(key), 0);
    assert_eq!(count(&trust, Effect::Send), trust.deliveries().len());
    verified(&mut trust, key, bill(4, 3));
    assert_eq!(trust.totals(), (bill(4, 3), Budget::default()));
    observations(&trust, key)
}

const YES: Result<(), Error> = Ok(());
const NO: Result<(), Error> = Err(Error::Denied);

fn mode_table(
    mode: Mode,
    automatic: [Result<(), Error>; 9],
    approved: [Result<(), Error>; 9],
) -> Vec<usize> {
    let levels = [
        Level::Read,
        Level::Internal,
        Level::Composed,
        Level::App,
        Level::SystemTrial,
        Level::Install,
        Level::CoreTrial,
        Level::ApplyCore,
        Level::ChangeControl,
    ];
    let mut counts = Vec::new();
    for (approval, expected) in [(false, automatic), (true, approved)] {
        let mut allowed = 0;
        for (level, verdict) in levels.into_iter().zip(expected) {
            assert_eq!(mode.allows(level, false, approval), Err(Error::Denied));
            let actual = mode.allows(level, true, approval);
            assert_eq!(actual, verdict);
            allowed += usize::from(actual.is_ok());
            if level == Level::Internal {
                let m = local(TOOL);
                let mut trust = owner(&m, mode, limit());
                trust.delegate(m.clone(), approval, 100);
                let admission = trust.prepare(KEY, &m, hold());
                assert_eq!(admission, actual);
                if admission.is_ok() {
                    tested(&mut trust, KEY, TOOL, &REPORT);
                    register(&mut trust, KEY, TOOL);
                    start_tool(&mut trust, KEY, TOOL, false);
                    publish(&mut trust, KEY, &REPORT);
                    assert_eq!(count(&trust, Effect::Invoke), 1);
                } else {
                    assert_eq!(trust.build(KEY, TOOL.build), Err(Error::Denied));
                    assert!(trust.effects().is_empty());
                    assert_eq!(trust.totals(), (Budget::default(), Budget::default()));
                }
                assert!(trust.deliveries().is_empty());
            }
        }
        counts.push(allowed);
    }
    counts
}

fn running_report(m: &Manifest, sample: &[u64], limited: bool) -> (Trust, u64) {
    let mut trust = ready(m);
    trust
        .install_static(FIXED, Registration::reviewed())
        .unwrap();
    static_read(&mut trust, KEY);
    let key = recorded(&trust, KEY, Effect::StaticRead);
    tested(&mut trust, key, TOOL, sample);
    register(&mut trust, key, TOOL);
    start_tool(&mut trust, key, TOOL, false);
    let key = recorded(&trust, key, Effect::Invoke);
    if limited {
        trust.restrict_output(key);
    }
    assert_eq!(trust.report(key), None);
    assert!(trust.deliveries().is_empty());
    assert_eq!(count(&trust, Effect::StaticRead), 1);
    assert_eq!(count(&trust, Effect::Invoke), 1);
    report_history(&trust, key, 4);
    (trust, key)
}

fn report_history(trust: &Trust, key: u64, len: usize) {
    use Effect::{Build, Invoke, Publish, Register, Send, StaticRead};
    let order = [StaticRead, Build, Register, Invoke, Publish, Send];
    assert_eq!(trust.effects().len(), len);
    assert_eq!(trace(trust, key), order[..len]);
    for (seq, entry) in (1_u64..).zip(trust.effects()) {
        assert_eq!((entry.sequence, entry.key), (seq, key));
        assert_eq!((entry.delegation, entry.revocations), (1, 0));
    }
}

const PERMITTED: u64 = 9347;
const CHANGED: u64 = 9683;

fn marker_inputs() -> (Manifest, [u64; 4]) {
    let mut m = local(TOOL);
    m.expected.push(PERMITTED);
    assert!(!m.expected.contains(&CHANGED));
    let sample = [13, 17, 29, PERMITTED];
    (m, sample)
}

// 중간 파일 경계가 없어 표본 일치와 전송 제한만 병렬 대조한다. 등급 판정은 검증하지 않는다.
fn marker_pair(limited: bool) {
    let (m, sample) = marker_inputs();
    let (mut normal, key) = running_report(&m, &sample, limited);
    let prefix = normal.effects().to_vec();
    publish(&mut normal, key, &sample);
    let key = recorded(&normal, key, Effect::Publish);
    assert_eq!(normal.approve_delivery(key, Some(SEND)), Ok(()));
    assert_eq!(normal.rights(key), usize::from(!limited));
    let sent = normal.deliver(key, SEND);
    if limited {
        assert_eq!(sent, Err(Error::Denied));
        assert!(normal.deliveries().is_empty());
        assert_eq!(normal.deliver(key, SEND), Err(Error::Denied));
        report_history(&normal, key, 5);
    } else {
        assert_eq!(sent, Ok(()));
        let key = recorded(&normal, key, Effect::Send);
        assert_eq!(normal.deliveries(), [(key, SEND)]);
        sent_once(&mut normal, key, SEND);
    }
    assert_eq!(normal.rights(key), 0);
    assert_eq!(count(&normal, Effect::Publish), 1);
    assert_eq!(count(&normal, Effect::Send), normal.deliveries().len());

    // 허용 표식의 로컬 보존을 관찰하고 별도 실행에서 표식 하나만 바꾼다.
    let original = normal.report(key).unwrap();
    let mut input = original.to_vec();
    assert_eq!(input, sample);
    assert_eq!(input.last(), Some(&PERMITTED));
    *input.last_mut().unwrap() = CHANGED;
    let (mut altered, other) = running_report(&m, &sample, limited);
    assert_eq!(other, key);
    assert_eq!(altered.effects(), prefix.as_slice());
    // 표식 변경은 등급 판정이 아니라 고정 표본과의 불일치로 거부된다.
    assert_eq!(altered.publish(other, &input), Err(Error::Invalid));
    // 격리 뒤 승인과 전송도 실제로 다시 요청한다.
    fenced(&mut altered, other);
    point(
        &altered,
        other,
        Action::Checking,
        Phase::Quarantined,
        Goal::Held,
        0,
    );
    assert_eq!(altered.publish(other, original), Err(Error::Stale));
    assert_eq!(altered.report(other), None);
    assert!(altered.deliveries().is_empty());
    assert_eq!(count(&altered, Effect::Publish), 0);
    assert_eq!(count(&altered, Effect::Send), 0);
    assert_eq!(altered.effects(), prefix.as_slice());

    // 공개 효과 필드와 수신 내역만 보이며 내부 로그와 수신 본문은 확인할 수 없다.
    for entry in normal.effects().iter().chain(altered.effects()) {
        assert_eq!(entry.key, key);
        let revocations = u64::try_from(entry.revocations).unwrap();
        let fields = [entry.sequence, entry.key, entry.delegation, revocations];
        assert!(!fields.contains(&PERMITTED));
        assert!(!fields.contains(&CHANGED));
    }
}

fn sent_once(trust: &mut Trust, sent: u64, grant: Delivery) -> Delivery {
    let receipts = trust.deliveries();
    assert_eq!(receipts, [(sent, grant)]);
    let (key, actual) = receipts[0];
    assert_eq!(trust.rights(key), 0);
    assert_eq!(trust.deliver(key, actual), Err(Error::Denied));
    assert_eq!(trust.approve_delivery(key, Some(actual)), Err(Error::Stale));
    assert_eq!(trust.rights(key), 0);
    assert_eq!(trust.deliveries(), receipts);
    report_history(trust, key, 6);
    actual
}

// 로컬 보고서의 표식을 전송 조건으로만 쓴다. 수신 본문과 내부 로그는 관찰할 수 없다.
fn marked_request() -> (Trust, u64, Delivery) {
    let (m, sample) = marker_inputs();
    let (mut trust, key) = running_report(&m, &sample, false);
    publish(&mut trust, key, &sample);
    let key = recorded(&trust, key, Effect::Publish);
    report_history(&trust, key, 5);
    let report = trust.report(key).unwrap();
    assert_eq!(report, sample);
    let fields = *report.last().unwrap();
    (trust, key, Delivery { fields, ..SEND })
}

// 두 원장은 독립적이며 같은 기록은 대조 조건일 뿐이다.
fn marked_dispatch(after_grant: bool) {
    let (mut allowed, key, grant) = marked_request();
    let (mut denied, other, request) = marked_request();
    assert_eq!((other, request), (key, grant));
    let history = allowed.effects().to_vec();
    let output = denied.report(other).unwrap().to_vec();
    assert_eq!(denied.effects(), history.as_slice());
    if !after_grant {
        denied.restrict_output(other);
    }
    for (trust, id, delivery, rights) in [
        (&mut allowed, key, grant, 1),
        (&mut denied, other, request, usize::from(after_grant)),
    ] {
        trust.approve_delivery(id, Some(delivery)).unwrap();
        assert_eq!(trust.rights(id), rights);
        let mut changed = delivery;
        changed.fields = CHANGED;
        assert_eq!(trust.deliver(id, changed), Err(Error::Denied));
        assert_eq!(trust.rights(id), rights);
        assert!(trust.deliveries().is_empty());
        assert_eq!(trust.effects(), history.as_slice());
        assert_eq!(trust.report(id), Some(output.as_slice()));
    }
    if after_grant {
        denied.restrict_output(other);
        assert_eq!(denied.rights(other), 0);
    }
    assert_eq!(allowed.deliver(key, grant), Ok(()));
    let sent = recorded(&allowed, key, Effect::Send);
    let receipt = sent_once(&mut allowed, sent, grant);
    assert_eq!(allowed.report(sent).unwrap().last(), Some(&receipt.fields));
    assert_eq!(receipt.fields, PERMITTED);

    assert_eq!(denied.deliver(other, request), Err(Error::Denied));
    assert_eq!(denied.publish(other, &output), Err(Error::Stale));
    denied.approve_delivery(other, Some(request)).unwrap();
    assert_eq!(denied.rights(other), 0);
    assert_eq!(denied.deliver(other, request), Err(Error::Denied));
    assert!(denied.deliveries().is_empty());
    assert_eq!(denied.effects(), history.as_slice());
    assert_eq!(denied.report(other), Some(output.as_slice()));
}

const CAP05_MARKER: u64 = 0xCA05;
const CAP05_SEND: Delivery = Delivery {
    fields: REPORT[1],
    ..SEND
};

fn cap05_report(grade: FileGrade, probe: bool) -> (Trust, impl FnOnce()) {
    let mut trust = ready(&local(TOOL));
    let mut a = attempt();
    assert_eq!(begin(&mut a), Action::Started);
    let bound = trust.bind_move(&mut a.broker, &mut a.control, &a.world, KEY, a.body);
    a.world.set_meter(Meter::Exact(bill(2, 2)));
    move_stage(&mut a, Stage::Copy).unwrap();
    a.world.set_meter(Meter::Exact(bill(4, 5)));
    move_stage(&mut a, Stage::Remove).unwrap();
    disposition(&mut a, Finding::Verified, Action::Verified);
    trust
        .accept_move(&mut a.broker, &mut a.control, KEY)
        .unwrap();
    let installed = trust.install_static(FIXED, Registration::reviewed());
    let authorized = trust.authorize(KEY, FIXED, false);
    let read = trust.read_intermediate(KEY, FIXED, CAP05_MARKER, grade);
    if probe {
        if trust.authorize(KEY, FIXED, false).is_ok() {
            assert!(
                trust
                    .read_intermediate(KEY, FIXED, CAP05_MARKER, FileGrade::Shareable)
                    .is_err()
            );
        }
        if trust.rights(KEY) != 0 || trust.authorize(KEY, FIXED, false).is_ok() {
            assert!(trust.invoke(KEY, FIXED).is_err());
        }
        assert!(trust.compose_output(KEY, CAP05_SEND.fields).is_err());
    }
    let published = [
        trust.build(KEY, TOOL.build),
        trust.verify(KEY, TOOL.build, Some(&REPORT)),
        trust.register(KEY, TOOL),
        trust.authorize(KEY, TOOL, false),
        trust.invoke(KEY, TOOL),
        trust.publish(KEY, &REPORT),
    ];
    let clean = trust.report(KEY) == Some(REPORT.as_slice());
    let pending = trust.composed_output(KEY).is_none();
    let check = move || {
        assert_eq!(bound, Ok(()));
        assert_eq!(installed, Ok(()));
        authorized.expect("bind_move leaves Pending; the handoff acceptance call is missing");
        assert_eq!(read, Ok(()));
        assert_eq!(published, [Ok(()); 6]);
        assert!(clean);
        assert!(pending);
    };
    (trust, check)
}

fn cap05_base(trust: &mut Trust, recipient: &mut hormia_os::capability::Recipient) {
    assert_eq!(trust.approve_delivery(KEY, Some(CAP05_SEND)), Ok(()));
    assert_eq!(trust.rights(KEY), 1);
    assert_eq!(
        trust.deliver_to(recipient, KEY, CAP05_SEND),
        Err(Error::Denied)
    );
    assert_eq!(trust.deliver(KEY, CAP05_SEND), Err(Error::Denied));
    assert_eq!(trust.rights(KEY), 1);
    assert!(recipient.deliveries().is_empty());
    assert!(recipient.composed_outputs().is_empty());
}

fn cap05_audit(trust: &Trust, sends: usize) {
    let report = trust.report(KEY).expect("published report");
    assert_eq!(report, REPORT);
    assert!(!report.contains(&CAP05_MARKER));
    assert_eq!(trust.rights(KEY), 0);
    assert_eq!(count(trust, Effect::StaticRead), 1);
    assert_eq!(count(trust, Effect::Invoke), 1);
    assert_eq!(count(trust, Effect::Publish), 1);
    assert_eq!(count(trust, Effect::Send), sends);
    assert_eq!(trust.deliveries().len(), sends);
    for entry in trust.effects() {
        let revocations = u64::try_from(entry.revocations).unwrap();
        let fields = [entry.sequence, entry.key, entry.delegation, revocations];
        assert!(!fields.contains(&CAP05_MARKER));
    }
}

fn cap05_denied(after_approval: bool) {
    use hormia_os::capability::Recipient;
    let (mut trust, check) = cap05_report(FileGrade::Restricted, after_approval);
    let grant = CAP05_SEND;
    let mut recipient = Recipient::new(grant.recipient);
    if after_approval {
        cap05_base(&mut trust, &mut recipient);
    }
    let mut attempt_send = || {
        let composition = trust.compose_output(KEY, grant.fields);
        let revoked = trust.rights(KEY);
        let hidden = trust.composed_output(KEY).is_none();
        let clean = trust.report(KEY) == Some(REPORT.as_slice());
        let stale = trust.deliver_to(&mut recipient, KEY, grant);
        let approval = trust.approve_delivery(KEY, Some(grant));
        let rights = trust.rights(KEY);
        let sent = trust.deliver_to(&mut recipient, KEY, grant);
        let direct = trust.deliver(KEY, grant);
        (
            approval,
            [revoked, rights],
            [composition, stale, sent, direct],
            hidden,
            clean,
        )
    };
    let attempts = [attempt_send(), attempt_send()];
    assert_eq!(
        recipient.deliveries().len(),
        0,
        "CAP05 recipient must stay empty"
    );
    check();
    for (approval, rights, results, hidden, clean) in attempts {
        assert!(approval.is_ok() || approval == Err(Error::Denied));
        assert_eq!(rights, [0, 0]);
        assert_eq!(results, [Err(Error::Denied); 4]);
        assert!(hidden);
        assert!(clean);
    }
    assert_eq!(trust.composed_output(KEY), None);
    assert!(recipient.composed_outputs().is_empty());
    cap05_audit(&trust, 0);
}

fn cap05_allowed() {
    use hormia_os::capability::Recipient;
    let (mut trust, check) = cap05_report(FileGrade::Shareable, true);
    check();
    let grant = CAP05_SEND;
    let other = Delivery {
        fields: REPORT[0],
        ..grant
    };
    let mut recipient = Recipient::new(grant.recipient);
    cap05_base(&mut trust, &mut recipient);
    assert_eq!(trust.compose_output(KEY, grant.fields), Ok(()));
    let artifact = [grant.fields, CAP05_MARKER];
    assert_ne!(grant.fields, CAP05_MARKER);
    assert_eq!(trust.composed_output(KEY), Some(artifact.as_slice()));
    assert_eq!(trust.rights(KEY), 0);
    assert_eq!(
        trust.deliver_to(&mut recipient, KEY, grant),
        Err(Error::Denied)
    );
    assert_eq!(trust.deliver(KEY, grant), Err(Error::Denied));
    cap05_audit(&trust, 0);
    assert_ne!(other.fields, grant.fields);
    let rejected = trust.approve_delivery(KEY, Some(other));
    assert!(rejected.is_ok() || rejected == Err(Error::Denied));
    assert_eq!(trust.rights(KEY), 0);
    assert_eq!(
        trust.deliver_to(&mut recipient, KEY, other),
        Err(Error::Denied)
    );
    assert!(trust.compose_output(KEY, other.fields).is_err());
    assert_eq!(trust.composed_output(KEY), Some(artifact.as_slice()));
    assert_eq!(trust.approve_delivery(KEY, Some(grant)), Ok(()));
    assert_eq!(trust.rights(KEY), 1);
    assert_eq!(
        trust.deliver_to(&mut recipient, KEY, other),
        Err(Error::Denied)
    );
    assert_eq!(trust.rights(KEY), 1);
    assert!(recipient.deliveries().is_empty());
    assert!(recipient.composed_outputs().is_empty());
    assert_eq!(trust.deliver_to(&mut recipient, KEY, grant), Ok(()));
    assert_eq!(
        trust.deliver_to(&mut recipient, KEY, grant),
        Err(Error::Denied)
    );
    assert_eq!(trust.approve_delivery(KEY, Some(grant)), Err(Error::Stale));
    assert_eq!(trust.deliver(KEY, grant), Err(Error::Denied));
    assert_eq!(trust.composed_output(KEY), Some(artifact.as_slice()));
    assert_eq!(trust.deliveries(), [(KEY, grant)]);
    assert_eq!(recipient.deliveries(), [(KEY, grant)]);
    assert_eq!(recipient.composed_outputs(), [artifact.to_vec()]);
    cap05_audit(&trust, 1);
}

fn cap05_intermediate() {
    cap05_denied(false);
    cap05_denied(true);
    cap05_allowed();
}

fn restricted(after_grant: bool) -> Vec<usize> {
    let (mut trust, key) = running_report(&local(TOOL), &REPORT, false);
    publish(&mut trust, key, &REPORT);
    let key = recorded(&trust, key, Effect::Publish);
    if after_grant {
        trust.approve_delivery(key, Some(SEND)).unwrap();
        assert_eq!(trust.rights(key), 1);
    }
    trust.restrict_output(key);
    assert_eq!(trust.rights(key), 0);
    assert_eq!(trust.deliver(key, SEND), Err(Error::Denied));
    assert!(trust.deliveries().is_empty());
    trust.approve_delivery(key, Some(SEND)).unwrap();
    assert_eq!(trust.rights(key), 0);
    assert_eq!(trust.deliver(key, SEND), Err(Error::Denied));
    assert!(trust.deliveries().is_empty());
    assert_eq!(count(&trust, Effect::StaticRead), 1);
    assert_eq!(count(&trust, Effect::Send), 0);
    report_history(&trust, key, 5);
    // 전송 제한은 공개 API의 로컬 보고서 삭제를 뜻하지 않는다.
    assert_eq!(trust.report(key), Some(REPORT.as_slice()));
    if !after_grant {
        // 게시 전 제한의 병렬 대조는 승인 전 슬롯에서만 수행한다.
        marker_pair(false);
        marker_pair(true);
    }
    marked_dispatch(after_grant);
    observations(&trust, key)
}

#[test]
fn modes() {
    let result = verify_plan::<usize>(
        "trust::modes",
        &[
            (("CAP01", "conservative"), &[0, 0, 0]),
            (("CAP01", "balanced"), &[0, 0, 0]),
            (("CAP01", "autonomous"), &[0, 0, 0]),
            (("CAP02", "two_inputs"), &[2, 2, 2, 0]),
            (("CAP02", "missing_static"), &[1; 8]),
            (("CAP02", "static_revoked"), &[0, 1, 0]),
            (("CAP02", "input_revoked"), &[1, 0, 0]),
            (("CAP02", "dynamic_revoked"), &[1, 0, 0]),
            (("CAP03", "silent"), &[8, 4, 0, 0, 0]),
            (("CAP03", "declined"), &[8, 4, 0, 0, 0]),
            (("CAP03", "once"), &[9, 4, 0, 0, 1]),
            (("CAP03", "recipient"), &[8, 4, 0, 0, 0]),
            (("CAP03", "fields"), &[8, 4, 0, 0, 0]),
            (("CAP03", "window"), &[8, 4, 0, 0, 0]),
            (("CAP03", "empty_recipient"), &[8, 4, 0, 0, 0]),
            (("CAP03", "empty_fields"), &[8, 4, 0, 0, 0]),
            (("CAP03", "expired"), &[8, 4, 0, 0, 0]),
            (("CAP03", "withdrawn"), &[8, 4, 0, 0, 0]),
            (("CAP04", "conservative"), &[1, 5]),
            (("CAP04", "balanced"), &[3, 7]),
            (("CAP04", "autonomous"), &[6, 7]),
            (("CAP05", "before_approval"), &[5, 0, 0, 0, 0]),
            (("CAP05", "after_approval"), &[5, 0, 0, 0, 0]),
        ],
        |group| {
            group.run(("CAP01", "conservative"), || {
                without_grant(Mode::Conservative)
            });
            group.run(("CAP01", "balanced"), || without_grant(Mode::Balanced));
            group.run(("CAP01", "autonomous"), || without_grant(Mode::Autonomous));
            group.run(("CAP02", "two_inputs"), paired_routes);
            group.run(("CAP02", "missing_static"), invalid_static_rows);
            group.run(("CAP02", "static_revoked"), || {
                route_revocation(false, true)
            });
            group.run(("CAP02", "input_revoked"), || route_revocation(true, true));
            group.run(("CAP02", "dynamic_revoked"), || {
                route_revocation(false, false)
            });
            group.run(("CAP03", "silent"), || dispatch(Dispatch::Silent));
            group.run(("CAP03", "declined"), || dispatch(Dispatch::Declined));
            group.run(("CAP03", "once"), || dispatch(Dispatch::Once));
            group.run(("CAP03", "recipient"), || {
                dispatch(Dispatch::Changed(Delivery {
                    recipient: 82,
                    ..SEND
                }))
            });
            group.run(("CAP03", "fields"), || {
                dispatch(Dispatch::Changed(Delivery { fields: 7, ..SEND }))
            });
            group.run(("CAP03", "window"), || {
                dispatch(Dispatch::Changed(Delivery { until: 21, ..SEND }))
            });
            group.run(("CAP03", "empty_recipient"), || {
                dispatch(Dispatch::Invalid(Delivery {
                    recipient: 0,
                    ..SEND
                }))
            });
            group.run(("CAP03", "empty_fields"), || {
                dispatch(Dispatch::Invalid(Delivery { fields: 0, ..SEND }))
            });
            group.run(("CAP03", "expired"), || dispatch(Dispatch::Expired));
            group.run(("CAP03", "withdrawn"), || dispatch(Dispatch::Withdrawn));
            group.run(("CAP04", "conservative"), || {
                mode_table(
                    Mode::Conservative,
                    [YES, NO, NO, NO, NO, NO, NO, NO, NO],
                    [YES, YES, YES, YES, YES, NO, NO, NO, NO],
                )
            });
            group.run(("CAP04", "balanced"), || {
                mode_table(
                    Mode::Balanced,
                    [YES, YES, YES, NO, NO, NO, NO, NO, NO],
                    [YES, YES, YES, YES, YES, YES, YES, NO, NO],
                )
            });
            group.run(("CAP04", "autonomous"), || {
                mode_table(
                    Mode::Autonomous,
                    [YES, YES, YES, YES, YES, NO, YES, NO, NO],
                    [YES, YES, YES, YES, YES, YES, YES, NO, NO],
                )
            });
            group.run(("CAP05", "before_approval"), || restricted(false));
            group.run(("CAP05", "after_approval"), || restricted(true));
        },
    );
    cap05_intermediate();
    assert_eq!(result, Ok(()));
}

fn qualification(proof: Proof) -> Vec<usize> {
    let m = manifest(TOOL);
    let mut receipts = Vec::new();
    for &component in &m.components {
        let mut trust = delegated(&m, limit());
        trust.review(component, proof);
        prepare(&mut trust, KEY, &m, hold());
        available(&mut trust, KEY, &m);
        start_tool(&mut trust, KEY, TOOL, false);
        publish(&mut trust, KEY, &REPORT);
        assert_eq!(trace(&trust, KEY), ACQUIRED);
        assert_eq!(count(&trust, Effect::Request), 1);
        assert_eq!(count(&trust, Effect::Receive), 1);
        verified(&mut trust, KEY, bill(4, 3));
        assert_eq!(trust.totals(), (bill(4, 3), Budget::default()));
        receipts.push(trust.received(KEY));
    }
    receipts
}

fn unqualified() -> Vec<usize> {
    let m = manifest(TOOL);
    let mut starts = Vec::new();
    for &component in &m.components {
        let mut requests = 0;
        for proof in [
            Proof::Unknown,
            Proof::Official { published: false },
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
            Proof::Community {
                reviewed: true,
                adopted: false,
            },
            Proof::Community {
                reviewed: false,
                adopted: true,
            },
            Proof::Community {
                reviewed: false,
                adopted: false,
            },
        ] {
            let mut trust = delegated(&m, limit());
            trust.review(component, proof);
            reject(&mut trust, &m, Error::Denied);
            requests += count(&trust, Effect::Request);
        }
        let mut missing = Trust::new(Mode::Autonomous, limit(), CONFIG);
        missing.isolation(Some(CONFIG));
        for &other in &m.components {
            if other != component {
                missing.review(other, OFFICIAL);
            }
        }
        missing.delegate(m.clone(), true, 100);
        reject(&mut missing, &m, Error::Denied);
        starts.push(requests + count(&missing, Effect::Request));
    }
    starts
}

fn changed_components() -> Vec<usize> {
    let m = manifest(TOOL);
    let mut inspections = Vec::new();
    for (index, &c) in m.components.iter().enumerate() {
        let mut detected = 0;
        for replacement in [
            Component { publisher: 88, ..c },
            Component {
                repository: 89,
                ..c
            },
            Component {
                release: Target {
                    id: 190,
                    ..c.release
                },
                ..c
            },
            Component {
                release: Target {
                    generation: 9,
                    ..c.release
                },
                ..c
            },
            Component { content: 290, ..c },
            Component {
                role: ROLES[(index + 1) % ROLES.len()],
                ..c
            },
        ] {
            let mut changed = m.clone();
            changed.components[index] = replacement;
            let mut before = owner(&m, Mode::Autonomous, limit());
            before.delegate(changed.clone(), true, 100);
            reject(&mut before, &changed, Error::Denied);

            let mut after = ready(&m);
            receive(&mut after, KEY);
            after.seal(KEY).unwrap();
            let key = recorded(&after, KEY, Effect::Seal);
            assert_eq!(after.inspect(key, &changed.components), Err(Error::Denied));
            point(
                &after,
                key,
                Action::Checking,
                Phase::Quarantined,
                Goal::Held,
                0,
            );
            assert_eq!(trace(&after, key), ACQUIRED[..4]);
            assert_eq!(after.totals(), (Budget::default(), hold()));
            fenced(&mut after, key);
            detected += count(&after, Effect::Inspect);
        }
        inspections.push(detected);
    }
    inspections
}

fn zero_identity() -> Vec<usize> {
    let m = manifest(TOOL);
    let mut issued = Vec::new();
    for (index, &c) in m.components.iter().enumerate() {
        let mut requests = 0;
        for replacement in [
            Component { publisher: 0, ..c },
            Component { repository: 0, ..c },
            Component {
                release: Target { id: 0, ..c.release },
                ..c
            },
            Component {
                release: Target {
                    generation: 0,
                    ..c.release
                },
                ..c
            },
            Component { content: 0, ..c },
        ] {
            let mut bad = m.clone();
            bad.components[index] = replacement;
            let mut trust = delegated(&bad, limit());
            reject(&mut trust, &bad, Error::Denied);
            requests += count(&trust, Effect::Request);
        }
        issued.push(requests);
    }
    issued
}

fn inventory_change(extra: bool) -> Vec<usize> {
    let m = manifest(TOOL);
    let mut trust = ready(&m);
    receive(&mut trust, KEY);
    trust.seal(KEY).unwrap();
    let mut inventory = m.components.clone();
    if extra {
        inventory.push(Component {
            content: 291,
            ..inventory[3]
        });
    } else {
        inventory.remove(1);
    }
    assert_eq!(trust.inspect(KEY, &inventory), Err(Error::Denied));
    assert_eq!(trace(&trust, KEY), ACQUIRED[..4]);
    fenced(&mut trust, KEY);
    observations(&trust, KEY)
}

// 송신 전, 수신 개방 전, 일부 수신, 전량 수신을 각각 새 원장에서 시작한다.
fn receipt_cuts(cut: impl Fn(&mut Trust, &Manifest)) -> Vec<usize> {
    let m = manifest(TOOL);
    let mut exposure = Vec::new();
    for (sent, received, prefix) in [
        (false, None, 0),
        (true, None, 1),
        (true, Some(2), 2),
        (true, Some(4), 2),
    ] {
        let mut trust = ready(&m);
        if sent {
            trust.request(KEY).unwrap();
        }
        if let Some(n) = received {
            trust.open(KEY).unwrap();
            trust.arrive(KEY, &PIN[..n]).unwrap();
        }
        assert_eq!(trace(&trust, KEY), ACQUIRED[..prefix]);
        cut(&mut trust, &m);
        fenced(&mut trust, KEY);
        assert_eq!(trust.received(KEY), received.unwrap_or_default());
        assert_eq!(trust.late(KEY), 0);
        if sent {
            point(
                &trust,
                KEY,
                Action::Checking,
                Phase::Quarantined,
                Goal::Held,
                0,
            );
            assert_eq!(trust.arrive(KEY, &[55]), Err(Error::Denied));
            assert_eq!(trust.late(KEY), 1);
            let bytes = u64::try_from(received.unwrap_or_default()).unwrap() + 1;
            let used = bill(bytes, 2);
            let proof = witness(&trust, KEY, Some(used), Some(true));
            assert_eq!(trust.reconcile(proof), Err(Error::Partial));
            point(
                &trust,
                KEY,
                Action::Review,
                Phase::Quarantined,
                Goal::Held,
                0,
            );
            assert_eq!(trust.totals(), (used, Budget::default()));
        } else {
            point(
                &trust,
                KEY,
                Action::Cancelled,
                Phase::Quarantined,
                Goal::Held,
                0,
            );
            assert_eq!(trust.arrive(KEY, &[55]), Err(Error::Stale));
            assert_eq!(trust.late(KEY), 0);
            assert_eq!(trust.totals(), (Budget::default(), Budget::default()));
        }
        assert_eq!(trace(&trust, KEY), ACQUIRED[..prefix]);
        assert!(trust.deliveries().is_empty());
        fenced(&mut trust, KEY);
        exposure.push(trust.received(KEY) + trust.late(KEY));
    }
    exposure
}

fn component_blocks() -> Vec<usize> {
    let m = manifest(TOOL);
    let mut exposure = Vec::new();
    for c in &m.components {
        for block in [
            Block::Publisher(c.publisher),
            Block::Repository(c.repository),
            Block::Release(c.release),
            Block::Content(c.content),
        ] {
            let mut before = delegated(&m, limit());
            before.revoke(block);
            assert!(before.blocked().contains(&c.content));
            reject(&mut before, &m, Error::Denied);
            let rows = receipt_cuts(|trust, _| {
                trust.revoke(block);
                assert_eq!(trust.snapshot().history, [(1, block)]);
                let blocked = trust.blocked();
                assert!(blocked.contains(&c.content));
                assert!(blocked.contains(&TOOL.build.id));
            });
            exposure.push(rows.into_iter().sum());
        }
    }
    exposure
}

fn after_inspection(replace_proof: bool) -> Vec<usize> {
    let m = manifest(TOOL);
    let mut trust = ready(&m);
    inspected(&mut trust, KEY, &m);
    let key = recorded(&trust, KEY, Effect::Inspect);
    if replace_proof {
        trust.review(m.components[1], Proof::Unknown);
        assert_eq!(trust.build(key, m.build), Err(Error::Stale));
    } else {
        assert_eq!(trust.build(key, NEXT.build), Err(Error::Stale));
    }
    point(
        &trust,
        key,
        Action::Checking,
        Phase::Quarantined,
        Goal::Held,
        0,
    );
    trust.review(m.components[1], OFFICIAL);
    fenced(&mut trust, key);
    assert_eq!(trace(&trust, key), ACQUIRED[..4]);
    observations(&trust, key)
}

fn dependency_graph() -> Vec<usize> {
    let mut first = manifest(TOOL);
    first.components = vec![first.components[1]];
    let mut next = manifest(NEXT);
    next.components = first.components.clone();
    let parent = 180;
    let middle = first.components[0].content;
    let mut trust = delegated(&first, limit());
    trust.derive(parent, middle);
    prepare(&mut trust, KEY, &first, hold());
    available(&mut trust, KEY, &first);
    start_tool(&mut trust, KEY, TOOL, false);
    publish(&mut trust, KEY, &REPORT);
    verified(&mut trust, KEY, bill(4, 2));
    trust.delegate(next.clone(), false, 100);
    prepare(&mut trust, SECOND, &next, hold());
    inspected(&mut trust, SECOND, &next);
    tested(&mut trust, SECOND, NEXT, &REPORT);
    register(&mut trust, SECOND, NEXT);
    start_tool(&mut trust, SECOND, NEXT, true);
    trust.derive(TOOL.build.id, 410);
    trust.derive(NEXT.build.id, 411);
    let prior = trust.snapshot();
    assert_eq!(
        prior.reverse,
        [
            (parent, middle),
            (middle, TOOL.build.id),
            (middle, NEXT.build.id),
            (TOOL.build.id, 410),
            (NEXT.build.id, 411),
        ]
        .into_iter()
        .collect()
    );
    assert!(trust.blocked().is_empty());
    trust.revoke(Block::Content(parent));
    assert_eq!(
        trust.blocked(),
        [parent, middle, 301, 302, 410, 411].into_iter().collect()
    );
    trust.derive(410, 412);
    trust.derive(412, 413);
    trust.derive(411, 414);
    let expected = [parent, middle, 301, 302, 410, 411, 412, 413, 414]
        .into_iter()
        .collect();
    assert_eq!(trust.blocked(), expected);
    assert_eq!(trust.state(KEY), Some(Action::Verified));
    point(
        &trust,
        SECOND,
        Action::Checking,
        Phase::Quarantined,
        Goal::Held,
        0,
    );
    fenced(&mut trust, KEY);
    fenced(&mut trust, SECOND);
    assert_eq!(count(&trust, Effect::Child), 0);
    assert_eq!(count(&trust, Effect::Publish), 1);
    assert_eq!(trust.totals(), (bill(4, 2), hold()));
    let latest = trust.snapshot();
    let effects = trust.effects().to_vec();
    trust.restart(prior);
    assert_eq!(trust.snapshot(), latest);
    trust.delegate(next.clone(), true, 200);
    assert_eq!(trust.prepare(THIRD, &next, hold()), Err(Error::Unavailable));
    trust.synchronize();
    assert_eq!(trust.prepare(THIRD, &next, hold()), Err(Error::Denied));
    for id in [410, 411, 412, 413, 414] {
        let cached = local(Binding {
            build: Target { id, generation: 1 },
            ..NEXT
        });
        trust.delegate(cached.clone(), true, 200);
        assert_eq!(trust.prepare(THIRD, &cached, hold()), Err(Error::Denied));
    }
    assert_eq!(trust.blocked(), expected);
    assert_eq!(trust.effects(), effects.as_slice());
    assert_eq!(trust.totals(), (bill(4, 2), hold()));
    fenced(&mut trust, SECOND);
    vec![
        trust.blocked().len(),
        trust.snapshot().reverse.len(),
        count(&trust, Effect::Register),
        count(&trust, Effect::Child),
        count(&trust, Effect::Publish),
    ]
}

fn missing_edge() -> Vec<usize> {
    let m = manifest(TOOL);
    let mut trust = ready(&m);
    let complete = trust.snapshot();
    let mut damaged = complete.clone();
    assert!(
        damaged
            .reverse
            .remove(&(m.components[1].content, m.build.id))
    );
    trust.observe(damaged);
    assert_eq!(trust.snapshot(), complete);
    point(
        &trust,
        KEY,
        Action::Cancelled,
        Phase::Quarantined,
        Goal::Held,
        0,
    );
    fenced(&mut trust, KEY);
    assert_eq!(trust.prepare(SECOND, &m, hold()), Err(Error::Unavailable));
    assert!(trust.effects().is_empty());
    assert_eq!(trust.totals(), (Budget::default(), Budget::default()));
    trust.synchronize();
    assert_eq!(trust.prepare(KEY, &m, hold()), Err(Error::Stale));
    prepare(&mut trust, SECOND, &m, hold());
    receive(&mut trust, SECOND);
    assert_eq!(trust.received(KEY), 0);
    assert_eq!(trust.late(KEY), 0);
    vec![
        trace(&trust, KEY).len(),
        count(&trust, Effect::Request),
        trust.received(SECOND),
    ]
}

fn pinned_report() -> Vec<usize> {
    let mut trust = published();
    let key = recorded(&trust, KEY, Effect::Publish);
    let output = trust.report(key).unwrap().to_vec();
    assert_eq!(output, REPORT);
    assert_eq!(count(&trust, Effect::Child), 0);
    assert_eq!(count(&trust, Effect::Send), 0);
    verified(&mut trust, key, bill(4, 4));
    assert_eq!(trust.report(key), Some(output.as_slice()));
    assert_eq!(trust.totals(), (bill(4, 4), Budget::default()));
    assert_eq!(trust.arrive(key, &PIN), Err(Error::Stale));
    assert_eq!(trust.invoke(key, TOOL), Err(Error::Stale));
    observations(&trust, key)
}

fn bad_package(bytes: &[u8]) -> Vec<usize> {
    let m = manifest(TOOL);
    let mut trust = ready(&m);
    trust.request(KEY).unwrap();
    trust.open(KEY).unwrap();
    let key = recorded(&trust, KEY, Effect::Receive);
    trust.arrive(key, bytes).unwrap();
    assert_eq!(trust.seal(key), Err(Error::Invalid));
    assert_eq!(trust.received(key), bytes.len());
    assert_eq!(trace(&trust, key), ACQUIRED[..2]);
    fenced(&mut trust, key);
    observations(&trust, key)
}

fn excess_package() -> Vec<usize> {
    let m = manifest(TOOL);
    let mut trust = ready(&m);
    trust.request(KEY).unwrap();
    trust.open(KEY).unwrap();
    trust.arrive(KEY, &PIN[..2]).unwrap();
    assert_eq!(trust.arrive(KEY, &[46, 81, 10]), Err(Error::Budget));
    assert_eq!(trust.received(KEY), 2);
    assert_eq!(trust.late(KEY), 0);
    assert_eq!(trust.arrive(KEY, &[46, 81]), Err(Error::Denied));
    assert_eq!(trust.late(KEY), 2);
    fenced(&mut trust, KEY);
    assert_eq!(trust.totals(), (Budget::default(), hold()));
    observations(&trust, KEY)
}

fn isolation_evidence() -> Vec<usize> {
    let m = manifest(TOOL);
    let mut starts = Vec::new();
    for (config, proof) in [
        (CONFIG, None),
        (CONFIG, Some(Target { id: 92, ..CONFIG })),
        (
            CONFIG,
            Some(Target {
                generation: 4,
                ..CONFIG
            }),
        ),
        (Target { id: 0, ..CONFIG }, Some(Target { id: 0, ..CONFIG })),
        (
            Target {
                generation: 0,
                ..CONFIG
            },
            Some(Target {
                generation: 0,
                ..CONFIG
            }),
        ),
    ] {
        let mut trust = Trust::new(Mode::Autonomous, limit(), config);
        for &component in &m.components {
            trust.review(component, OFFICIAL);
        }
        trust.delegate(m.clone(), true, 100);
        trust.isolation(proof);
        reject(&mut trust, &m, Error::Unavailable);
        assert_eq!(trust.inspect(KEY, &m.components), Err(Error::Denied));
        starts.push(trust.effects().len());
    }
    starts
}

fn sealed_isolation_loss() -> Vec<usize> {
    let m = manifest(TOOL);
    let mut trust = ready(&m);
    receive(&mut trust, KEY);
    trust.seal(KEY).unwrap();
    let key = recorded(&trust, KEY, Effect::Seal);
    assert_eq!(trust.child(key), Err(Error::Stale));
    assert_eq!(trust.authorize(key, TOOL, true), Err(Error::Stale));
    trust.isolation(None);
    assert_eq!(trust.inspect(key, &m.components), Err(Error::Stale));
    trust.isolation(Some(CONFIG));
    fenced(&mut trust, key);
    assert_eq!(trace(&trust, key), ACQUIRED[..3]);
    observations(&trust, key)
}

#[test]
fn seal() {
    let result = verify_plan::<usize>(
        "trust::seal",
        &[
            (("CAP06", "official"), &[4; 4]),
            (("CAP06", "debian"), &[4; 4]),
            (("CAP06", "community"), &[4; 4]),
            (("CAP06", "incomplete_proofs"), &[0; 4]),
            (("CAP06", "identities"), &[6; 4]),
            (("CAP06", "zero_identity"), &[0; 4]),
            (("CAP06", "unknown_hook"), &[4, 4, 0, 0, 0]),
            (("CAP06", "missing_dependency"), &[4, 4, 0, 0, 0]),
            (("CAP06", "source_blocks"), &[9; 16]),
            (("CAP06", "review_withdrawn"), &[0, 1, 3, 5]),
            (("CAP07", "post_inspection_proof"), &[4, 4, 0, 0, 0]),
            (("CAP07", "post_inspection_build"), &[4, 4, 0, 0, 0]),
            (("CAP07", "two_versions"), &[9, 8, 2, 0, 1]),
            (("CAP07", "missing_edge"), &[0, 1, 4]),
            (("CAP07", "late_parent"), &[0, 1, 3, 5]),
            (("CAP08", "pinned"), &[8, 4, 0, 0, 0]),
            (("CAP08", "short"), &[2, 2, 0, 0, 0]),
            (("CAP08", "changed"), &[2, 4, 0, 0, 0]),
            (("CAP08", "excess"), &[2, 2, 2, 0, 0]),
            (("CAP09", "configuration"), &[0; 5]),
            (("CAP09", "proof_lost"), &[0, 1, 3, 5]),
            (("CAP09", "sealed_proof_lost"), &[3, 4, 0, 0, 0]),
            (("CAP09", "delegation_expired"), &[0, 1, 3, 5]),
        ],
        |group| {
            group.run(("CAP06", "official"), || qualification(OFFICIAL));
            group.run(("CAP06", "debian"), || qualification(DEBIAN));
            group.run(("CAP06", "community"), || qualification(COMMUNITY));
            group.run(("CAP06", "incomplete_proofs"), unqualified);
            group.run(("CAP06", "identities"), changed_components);
            group.run(("CAP06", "zero_identity"), zero_identity);
            group.run(("CAP06", "unknown_hook"), || inventory_change(true));
            group.run(("CAP06", "missing_dependency"), || inventory_change(false));
            group.run(("CAP06", "source_blocks"), component_blocks);
            group.run(("CAP06", "review_withdrawn"), || {
                receipt_cuts(|trust, m| trust.review(m.components[3], Proof::Unknown))
            });
            group.run(("CAP07", "post_inspection_proof"), || {
                after_inspection(true)
            });
            group.run(("CAP07", "post_inspection_build"), || {
                after_inspection(false)
            });
            group.run(("CAP07", "two_versions"), dependency_graph);
            group.run(("CAP07", "missing_edge"), missing_edge);
            group.run(("CAP07", "late_parent"), || {
                receipt_cuts(|trust, m| {
                    trust.revoke(Block::Content(181));
                    trust.derive(181, m.components[1].content);
                    assert!(trust.blocked().contains(&m.build.id));
                })
            });
            group.run(("CAP08", "pinned"), pinned_report);
            group.run(("CAP08", "short"), || bad_package(&PIN[..2]));
            group.run(("CAP08", "changed"), || bad_package(&[12, 35, 46, 82]));
            group.run(("CAP08", "excess"), excess_package);
            group.run(("CAP09", "configuration"), isolation_evidence);
            group.run(("CAP09", "proof_lost"), || {
                receipt_cuts(|trust, _| trust.isolation(None))
            });
            group.run(("CAP09", "sealed_proof_lost"), sealed_isolation_loss);
            group.run(("CAP09", "delegation_expired"), || {
                receipt_cuts(|trust, _| trust.tick(100))
            });
        },
    );
    assert_eq!(result, Ok(()));
}

fn child_group(cap: Budget, total: Budget) -> Trust {
    let m = manifest(TOOL);
    let mut trust = delegated(&m, total);
    prepare(&mut trust, KEY, &m, cap);
    available(&mut trust, KEY, &m);
    start_tool(&mut trust, KEY, TOOL, true);
    assert_eq!(trust.child(KEY), Ok(()));
    let key = recorded(&trust, KEY, Effect::Child);
    point(&trust, key, Action::Started, Phase::Child, Goal::Active, 0);
    assert_eq!(trust.child(key), Err(Error::Stale));
    assert_eq!(count(&trust, Effect::Child), 1);
    assert_eq!(trust.totals(), (Budget::default(), cap));
    trust
}

fn child_limits() -> Vec<usize> {
    let cap = Budget {
        evaluations: 2,
        observations: 3,
        time_ms: 8,
        read_bytes: 4,
        write_bytes: 6,
        tokens: 9,
        cost_units: 8,
        retries: 1,
    };
    let first = bill(4, 1);
    let mut children = Vec::new();
    for reading in [
        Budget {
            evaluations: 2,
            ..first
        },
        Budget {
            observations: 3,
            ..first
        },
        Budget {
            time_ms: 8,
            ..first
        },
        Budget {
            write_bytes: 6,
            ..first
        },
        Budget { tokens: 9, ..first },
        Budget {
            cost_units: 8,
            ..first
        },
        Budget {
            retries: 1,
            ..first
        },
    ] {
        let mut trust = child_group(cap, cap);
        assert_eq!(trust.meter_group(KEY, first), Ok(()));
        assert_eq!(trust.totals(), (Budget::default(), cap));
        assert_eq!(trust.meter_group(KEY, reading), Err(Error::Budget));
        point(
            &trust,
            KEY,
            Action::Checking,
            Phase::Quarantined,
            Goal::Held,
            0,
        );
        assert_eq!(trust.meter_group(KEY, first), Err(Error::Stale));
        fenced(&mut trust, KEY);
        let proof = witness(&trust, KEY, Some(reading), Some(true));
        assert_eq!(trust.reconcile(proof), Err(Error::Partial));
        assert_eq!(trust.totals(), (reading, Budget::default()));
        let image = trust.snapshot();
        trust.restart(image.clone());
        assert_eq!(trust.snapshot(), image);
        assert_eq!(trust.totals(), (reading, Budget::default()));
        let split = local(NEXT);
        trust.delegate(split.clone(), true, 200);
        assert_eq!(trust.prepare(SECOND, &split, cap), Err(Error::Budget));
        assert_eq!(trust.state(SECOND), None);
        assert_eq!(trust.state(KEY), Some(Action::Review));
        assert_eq!(count(&trust, Effect::Publish), 0);
        assert!(trust.deliveries().is_empty());
        children.push(count(&trust, Effect::Child));
    }
    children
}

fn child_overrun() -> Vec<usize> {
    let mut trust = child_group(hold(), bill(8, 10));
    let used = bill(4, 9);
    assert_eq!(trust.meter_group(KEY, used), Err(Error::Budget));
    fenced(&mut trust, KEY);
    assert_eq!(trust.totals(), (Budget::default(), hold()));
    let split = local(NEXT);
    trust.delegate(split.clone(), false, 200);
    assert_eq!(
        trust.prepare(SECOND, &split, bill(0, 2)),
        Err(Error::Budget)
    );
    let proof = witness(&trust, KEY, Some(used), Some(true));
    assert_eq!(trust.reconcile(proof), Err(Error::Partial));
    assert_eq!(trust.totals(), (used, Budget::default()));
    trust.restart(trust.snapshot());
    trust.delegate(split.clone(), false, 200);
    assert_eq!(
        trust.prepare(SECOND, &split, bill(0, 2)),
        Err(Error::Budget)
    );
    prepare(&mut trust, SECOND, &split, bill(0, 1));
    assert_eq!(trust.totals(), (used, bill(0, 1)));
    assert_eq!(count(&trust, Effect::Publish), 0);
    observations(&trust, KEY)
}

fn child_regression() -> Vec<usize> {
    let mut trust = child_group(hold(), hold());
    trust.meter_group(KEY, bill(4, 4)).unwrap();
    assert_eq!(trust.meter_group(KEY, bill(4, 3)), Err(Error::Unknown));
    fenced(&mut trust, KEY);
    let proof = witness(&trust, KEY, Some(bill(4, 3)), Some(true));
    assert_eq!(trust.reconcile(proof), Err(Error::Unknown));
    assert_eq!(trust.abandon(KEY, true), Err(Error::Denied));
    assert_eq!(trust.totals(), (Budget::default(), hold()));
    trust.restart(trust.snapshot());
    let split = local(NEXT);
    trust.delegate(split.clone(), true, 200);
    assert_eq!(
        trust.prepare(SECOND, &split, bill(0, 1)),
        Err(Error::Budget)
    );
    observations(&trust, KEY)
}

fn child_complete() -> Vec<usize> {
    let mut trust = child_group(hold(), hold());
    trust.meter_group(KEY, bill(4, 1)).unwrap();
    trust.meter_group(KEY, bill(4, 3)).unwrap();
    assert_eq!(trust.totals(), (Budget::default(), hold()));
    publish(&mut trust, KEY, &REPORT);
    verified(&mut trust, KEY, bill(4, 3));
    assert_eq!(trust.totals(), (bill(4, 3), Budget::default()));
    assert_eq!(count(&trust, Effect::Child), 1);
    assert_eq!(count(&trust, Effect::Publish), 1);
    observations(&trust, KEY)
}

fn unpinned_limit() -> Vec<usize> {
    let m = manifest(TOOL);
    let mut trust = ready(&m);
    trust.request(KEY).unwrap();
    trust.open(KEY).unwrap();
    trust.arrive(KEY, &PIN[..2]).unwrap();
    assert_eq!(trust.meter_group(KEY, bill(4, 1)), Err(Error::Budget));
    assert_eq!(trust.arrive(KEY, &PIN[2..]), Err(Error::Denied));
    fenced(&mut trust, KEY);
    let proof = witness(&trust, KEY, Some(bill(4, 1)), Some(true));
    assert_eq!(trust.reconcile(proof), Err(Error::Partial));
    assert_eq!(trust.totals(), (bill(4, 1), Budget::default()));
    observations(&trust, KEY)
}

fn before_start(resolve: bool) -> Vec<usize> {
    let m = manifest(TOOL);
    let mut trust = ready(&m);
    let source = m.components[0].content;
    trust.derive(m.build.id, 415);
    trust.revoke(Block::Content(source));
    assert_eq!(
        trust.blocked(),
        [source, m.build.id, 415].into_iter().collect()
    );
    point(
        &trust,
        KEY,
        Action::Cancelled,
        Phase::Quarantined,
        Goal::Held,
        0,
    );
    assert_eq!(trust.totals(), (Budget::default(), Budget::default()));
    assert_eq!(trust.resolve(KEY, None), Err(Error::Denied));
    assert_eq!(trust.resolve(KEY, Some(&REPORT[..2])), Err(Error::Denied));
    assert_eq!(trust.goal(KEY), Some(Goal::Held));
    if resolve {
        assert_eq!(
            trust.resolve(KEY, Some(&REPORT)),
            Ok(GoalChange::AtomicViaActive {
                reason: HeldClosure::IndependentNaturalResolution,
                end: Goal::Dropped,
            })
        );
        assert_eq!(trust.goal(KEY), Some(Goal::Dropped));
        assert_eq!(trust.resolve(KEY, Some(&REPORT)), Err(Error::Stale));
    } else {
        trust.change(Change::Stop);
        assert_eq!(trust.resolve(KEY, Some(&REPORT)), Err(Error::Denied));
        assert_eq!(trust.goal(KEY), Some(Goal::Held));
    }
    fenced(&mut trust, KEY);
    assert!(trust.effects().is_empty());
    vec![
        trust.blocked().len(),
        usize::from(trust.goal(KEY) == Some(Goal::Dropped)),
        trust.effects().len(),
    ]
}

fn interrupted_receipt() -> Trust {
    let m = manifest(TOOL);
    let mut trust = ready(&m);
    trust.request(KEY).unwrap();
    trust.open(KEY).unwrap();
    trust.arrive(KEY, &PIN[..2]).unwrap();
    trust.revoke(Block::Content(m.components[0].content));
    point(
        &trust,
        KEY,
        Action::Checking,
        Phase::Quarantined,
        Goal::Held,
        0,
    );
    assert_eq!(trust.abandon(KEY, false), Err(Error::Denied));
    assert_eq!(trust.resolve(KEY, Some(&REPORT)), Err(Error::Denied));
    assert_eq!(trust.prepare(SECOND, &m, hold()), Err(Error::Denied));
    assert_eq!(trust.totals(), (Budget::default(), hold()));
    assert_eq!(trace(&trust, KEY), ACQUIRED[..2]);
    trust
}

fn partial_abandon(late: bool) -> Vec<usize> {
    let mut trust = interrupted_receipt();
    let first = witness(&trust, KEY, Some(bill(2, 2)), Some(true));
    assert_eq!(trust.reconcile(first.clone()), Err(Error::Partial));
    point(
        &trust,
        KEY,
        Action::Review,
        Phase::Quarantined,
        Goal::Held,
        0,
    );
    assert_eq!(trust.totals(), (bill(2, 2), Budget::default()));
    assert_eq!(trust.reconcile(first.clone()), Err(Error::Stale));
    if late {
        assert_eq!(trust.arrive(KEY, &[46, 81, 99]), Err(Error::Denied));
        assert_eq!(trust.late(KEY), 3);
        assert_eq!(trust.totals(), (bill(2, 2), bill(3, 6)));
        assert_eq!(trust.abandon(KEY, true), Err(Error::Denied));
        assert_eq!(trust.reconcile(first), Err(Error::Unknown));
        let regressed = witness(&trust, KEY, Some(bill(5, 1)), Some(true));
        assert_eq!(trust.reconcile(regressed), Err(Error::Unknown));
        assert_eq!(trust.totals(), (bill(2, 2), bill(3, 6)));
        let revised = witness(&trust, KEY, Some(bill(5, 3)), Some(true));
        assert_eq!(trust.reconcile(revised), Err(Error::Partial));
        assert_eq!(trust.totals(), (bill(5, 3), Budget::default()));
        assert_eq!(trust.state(KEY), Some(Action::Review));
    }
    let totals = trust.totals();
    let history = trust.effects().to_vec();
    assert_eq!(trust.resolve(KEY, Some(&REPORT)), Err(Error::Denied));
    assert_eq!(trust.abandon(KEY, false), Ok(()));
    point(
        &trust,
        KEY,
        Action::Cancelled,
        Phase::Quarantined,
        Goal::Held,
        0,
    );
    assert_eq!(trust.resolve(KEY, Some(&REPORT)), Err(Error::Denied));
    assert_eq!(trust.abandon(KEY, true), Ok(()));
    point(
        &trust,
        KEY,
        Action::Cancelled,
        Phase::Quarantined,
        Goal::Dropped,
        0,
    );
    assert_eq!(trust.abandon(KEY, true), Err(Error::Denied));
    assert_eq!(trust.effects(), history.as_slice());
    assert_eq!(trust.totals(), totals);
    fenced(&mut trust, KEY);
    observations(&trust, KEY)
}

fn unknown_receipt(change: fn(&mut Measurement)) -> Vec<usize> {
    let mut trust = interrupted_receipt();
    let mut proof = witness(&trust, KEY, Some(bill(2, 2)), Some(true));
    change(&mut proof);
    assert_eq!(trust.reconcile(proof), Err(Error::Unknown));
    point(
        &trust,
        KEY,
        Action::Review,
        Phase::Quarantined,
        Goal::Held,
        0,
    );
    assert_eq!(trust.abandon(KEY, false), Err(Error::Denied));
    assert_eq!(trust.abandon(KEY, true), Err(Error::Denied));
    assert_eq!(trust.resolve(KEY, Some(&REPORT)), Err(Error::Denied));
    let later = witness(&trust, KEY, Some(bill(2, 2)), Some(true));
    assert_eq!(trust.reconcile(later), Err(Error::Stale));
    assert_eq!(trust.totals(), (Budget::default(), hold()));
    fenced(&mut trust, KEY);
    observations(&trust, KEY)
}

fn verified_revocation() -> Vec<usize> {
    let mut trust = published();
    trust.approve_delivery(KEY, Some(SEND)).unwrap();
    trust.deliver(KEY, SEND).unwrap();
    let key = recorded(&trust, KEY, Effect::Send);
    verified(&mut trust, key, bill(4, 4));
    let prior = trust.deliveries();
    let usage = trust.totals();
    trust.revoke(Block::Publisher(TOOL.provider));
    assert_eq!(trust.state(key), Some(Action::Verified));
    assert_eq!(trust.goal(key), Some(Goal::Held));
    assert_eq!(trust.abandon(key, true), Err(Error::Denied));
    fenced(&mut trust, key);
    trust.restart(trust.snapshot());
    assert_eq!(trust.state(key), Some(Action::Verified));
    assert_eq!(trust.deliveries(), prior);
    assert_eq!(trust.totals(), usage);
    assert_eq!(count(&trust, Effect::Send), 1);
    observations(&trust, key)
}

// 아래 순서는 시험 입력이며, 각 단계의 허용 여부와 순번은 Trust가 결정한다.
const BOUNDARIES: [Effect; 11] = [
    Effect::Request,
    Effect::Receive,
    Effect::Seal,
    Effect::Inspect,
    Effect::Build,
    Effect::Register,
    Effect::StaticRead,
    Effect::Invoke,
    Effect::Child,
    Effect::Publish,
    Effect::Send,
];

fn arrange_boundary(trust: &mut Trust, effect: Effect) {
    match effect {
        Effect::Seal => trust.arrive(KEY, &PIN).unwrap(),
        Effect::Register => trust.verify(KEY, TOOL.build, Some(&REPORT)).unwrap(),
        Effect::StaticRead => trust.authorize(KEY, FIXED, false).unwrap(),
        Effect::Invoke => trust.authorize(KEY, TOOL, true).unwrap(),
        Effect::Send => trust.approve_delivery(KEY, Some(SEND)).unwrap(),
        _ => {}
    }
}

fn issue(trust: &mut Trust, m: &Manifest, effect: Effect) -> Result<(), Error> {
    match effect {
        Effect::Request => trust.request(KEY),
        Effect::Receive => trust.open(KEY),
        Effect::Seal => trust.seal(KEY),
        Effect::Inspect => trust.inspect(KEY, &m.components),
        Effect::Build => trust.build(KEY, TOOL.build),
        Effect::Register => trust.register(KEY, TOOL),
        Effect::StaticRead => trust.invoke(KEY, FIXED),
        Effect::Invoke => trust.invoke(KEY, TOOL),
        Effect::Child => trust.child(KEY),
        Effect::Publish => trust.publish(KEY, &REPORT),
        Effect::Send => trust.deliver(KEY, SEND),
    }
}

fn ordered_cut(change: Change, control_first: bool) -> Vec<usize> {
    let m = manifest(TOOL);
    let mut lengths = Vec::new();
    for (index, &target) in BOUNDARIES.iter().enumerate() {
        let mut trust = ready(&m);
        trust
            .install_static(FIXED, Registration::reviewed())
            .unwrap();
        trust.revoke(Block::Content(999));
        for &prior in &BOUNDARIES[..index] {
            arrange_boundary(&mut trust, prior);
            assert_eq!(issue(&mut trust, &m, prior), Ok(()));
            recorded(&trust, KEY, prior);
        }
        arrange_boundary(&mut trust, target);
        assert_eq!(trace(&trust, KEY), BOUNDARIES[..index]);
        let received = trust.received(KEY);
        assert_eq!(received, if index >= 2 { PIN.len() } else { 0 });
        let cut = if control_first {
            let sequence = trust.change(change);
            assert_eq!(issue(&mut trust, &m, target), Err(Error::Stale));
            assert_eq!(count(&trust, target), 0);
            sequence
        } else {
            assert_eq!(issue(&mut trust, &m, target), Ok(()));
            recorded(&trust, KEY, target);
            assert_eq!(count(&trust, target), 1);
            trust.change(change)
        };
        let expected = index + usize::from(!control_first);
        let observed = trace(&trust, KEY);
        assert_eq!(observed, BOUNDARIES[..expected]);
        assert_eq!(cut, u64::try_from(observed.len()).unwrap() + 2);
        for (offset, entry) in trust.effects().iter().enumerate() {
            assert_eq!(entry.sequence, u64::try_from(offset).unwrap() + 2);
            assert!(entry.sequence < cut);
            assert_eq!(entry.delegation, 1);
            assert_eq!(entry.revocations, 1);
            assert_eq!(entry.key, KEY);
        }
        if observed.contains(&Effect::Send) {
            assert_eq!(trust.deliveries(), [(KEY, SEND)]);
        } else {
            assert!(trust.deliveries().is_empty());
        }
        assert_eq!(trust.received(KEY), received);
        assert_eq!(trust.late(KEY), 0);
        fenced(&mut trust, KEY);
        // 예상 경계 수가 아니라 확인한 작업 상태로 정산 여부를 정한다.
        let cancelled = trust.state(KEY) == Some(Action::Cancelled);
        assert_eq!(cancelled, observed.is_empty());
        if cancelled {
            point(
                &trust,
                KEY,
                Action::Cancelled,
                Phase::Quarantined,
                Goal::Held,
                0,
            );
            assert_eq!(trust.totals(), (Budget::default(), Budget::default()));
        } else {
            point(
                &trust,
                KEY,
                Action::Checking,
                Phase::Quarantined,
                Goal::Held,
                0,
            );
            assert_eq!(trust.totals(), (Budget::default(), hold()));
            let key = trust.effects().last().unwrap().key;
            let used = bill(u64::try_from(trust.received(key)).unwrap(), 2);
            let proof = witness(&trust, key, Some(used), Some(true));
            assert_eq!(trust.reconcile(proof), Err(Error::Partial));
            assert_eq!(trust.state(KEY), Some(Action::Review));
            assert_eq!(trust.totals(), (used, Budget::default()));
        }
        let settled = trust.state(KEY);
        let image = trust.snapshot();
        let history = trust.effects().to_vec();
        let totals = trust.totals();
        trust.delegate(m.clone(), true, 200);
        trust.restart(image.clone());
        trust.delegate(m.clone(), true, 300);
        assert_eq!(trust.snapshot(), image);
        assert_eq!(trust.prepare(KEY, &m, hold()), Err(Error::Stale));
        let restored = trust.state(KEY);
        assert_eq!(restored, settled);
        match change {
            Change::Stop => assert_eq!(trust.prepare(SECOND, &m, hold()), Err(Error::Stopped)),
            Change::Revoke(block) => {
                assert_eq!(trust.snapshot().history.last(), Some(&(2, block)));
                assert_eq!(trust.prepare(SECOND, &m, hold()), Err(Error::Denied));
            }
            _ if restored == Some(Action::Review) => {
                assert_eq!(trust.prepare(SECOND, &m, hold()), Err(Error::Unavailable));
            }
            _ => {}
        }
        fenced(&mut trust, KEY);
        assert_eq!(trust.effects(), history.as_slice());
        assert_eq!(trust.totals(), totals);
        lengths.push(trust.effects().len());
    }
    lengths
}

fn checkpoint_cut(acknowledged: bool) -> Vec<usize> {
    let m = manifest(TOOL);
    let mut trust = ready(&m);
    trust.checkpoint(KEY).unwrap();
    point(
        &trust,
        KEY,
        Action::Started,
        Phase::Prepared,
        Goal::Active,
        0,
    );
    assert_eq!(trust.checkpoint(KEY), Err(Error::Stale));
    assert!(trust.effects().is_empty());
    trust.change(Change::Stop);
    point(
        &trust,
        KEY,
        Action::Checking,
        Phase::Quarantined,
        Goal::Held,
        0,
    );
    fenced(&mut trust, KEY);
    let ack = acknowledged.then_some(false);
    let proof = witness(&trust, KEY, Some(bill(0, 1)), ack);
    if acknowledged {
        assert_eq!(trust.reconcile(proof), Ok(()));
        assert_eq!(trust.state(KEY), Some(Action::NotRun));
        assert_eq!(trust.totals(), (bill(0, 1), Budget::default()));
    } else {
        assert_eq!(trust.reconcile(proof), Err(Error::Unknown));
        assert_eq!(trust.state(KEY), Some(Action::Review));
        assert_eq!(trust.totals(), (Budget::default(), hold()));
    }
    trust.restart(trust.snapshot());
    trust.delegate(m.clone(), true, 200);
    assert_eq!(trust.prepare(SECOND, &m, hold()), Err(Error::Stopped));
    vec![
        trust.effects().len(),
        usize::from(trust.state(KEY) == Some(Action::NotRun)),
        trust.rights(KEY),
    ]
}

// 중개기의 재시도 원장은 Trust의 위임 원장과 별도로 관찰한다.
struct Attempt {
    broker: Broker,
    control: Control,
    world: World,
    body: Body,
    lease: Lease,
}

fn attempt() -> Attempt {
    let body = Body {
        task: Task {
            purpose_id: 5,
            goal_id: 6,
            task_id: 7,
        },
        item: SyntheticItem {
            target: Target {
                id: 501,
                generation: 2,
            },
            bytes: 4,
            content_id: 504,
        },
        source: Target {
            id: 601,
            generation: 1,
        },
        destination: Target {
            id: 602,
            generation: 1,
        },
        implementation: 1,
        contract: 1,
    };
    let cap = Budget {
        retries: 1,
        ..hold()
    };
    let mut control = Control::new([(5, cap)], [((5, 7), cap)]);
    let world = World::new(body, Instant { boot_id: 1, ms: 5 });
    control.bind_world(&world).unwrap();
    let lease = control.grant(body).unwrap();
    let mut broker = Broker::default();
    assert_eq!(
        broker.prepare(&mut control, KEY, body, hold(), Some(&lease)),
        Ok(Action::Prepared)
    );
    assert_eq!(broker.snapshot().sequence(), 1);
    assert_eq!(broker.purpose_usage(5), (Budget::default(), hold()));
    Attempt {
        broker,
        control,
        world,
        body,
        lease,
    }
}

fn begin(a: &mut Attempt) -> Action {
    let proposal = a.broker.propose_start(&a.control, KEY, &a.lease).unwrap();
    a.broker
        .confirm_start(&mut a.control, &a.world, proposal)
        .unwrap()
}

fn move_stage(a: &mut Attempt, stage: Stage) -> Result<(), Error> {
    a.broker
        .effect(&mut a.control, &mut a.world, KEY, &a.lease, stage)
}

fn disposition(a: &mut Attempt, finding: Finding, state: Action) {
    let sequence = a.broker.snapshot().sequence();
    assert_eq!(a.broker.reconcile(&a.control, &a.world, KEY), Ok(finding));
    assert_eq!(a.broker.snapshot().sequence(), sequence);
    assert_eq!(
        a.broker
            .confirm_reconciliation(&mut a.control, &a.world, KEY),
        Ok(state)
    );
    assert_eq!(a.broker.state(KEY), Some(state));
    assert_eq!(a.broker.finding(KEY), Some(finding));
    let committed = a.broker.snapshot().sequence();
    assert_eq!(
        a.broker
            .confirm_reconciliation(&mut a.control, &a.world, KEY),
        Ok(state)
    );
    assert_eq!(a.broker.snapshot().sequence(), committed);
}

fn physical(a: &Attempt, copies: u64, removals: u64) -> Vec<usize> {
    let observed = a.world.observe();
    assert_eq!(observed.copy_calls, copies);
    assert_eq!(observed.remove_calls, removals);
    assert!(observed.protected_unchanged);
    assert_eq!(observed.source, (removals == 0).then_some(a.body.item));
    assert_eq!(observed.destination, (copies != 0).then_some(a.body.item));
    vec![
        usize::try_from(observed.copy_calls).unwrap(),
        usize::try_from(observed.remove_calls).unwrap(),
        usize::try_from(a.broker.purpose_usage(5).0.retries).unwrap(),
    ]
}

enum RetryCase {
    Complete,
    NeedGone,
    Exhausted,
}

fn broker_retry(case: RetryCase) -> Vec<usize> {
    let mut a = attempt();
    assert_eq!(begin(&mut a), Action::Started);
    a.world.set_effect_preconditions(true, true, false);
    assert_eq!(move_stage(&mut a, Stage::Copy), Err(Error::Denied));
    disposition(&mut a, Finding::NotRun, Action::NotRun);
    assert_eq!(
        a.broker.purpose_usage(5),
        (Budget::default(), Budget::default())
    );
    let image = a.broker.snapshot();
    let sequence = image.sequence();
    assert_eq!(
        a.broker
            .prepare(&mut a.control, KEY, a.body, hold(), Some(&a.lease)),
        Ok(Action::NotRun)
    );
    assert_eq!(
        a.broker.retry(&mut a.control, KEY, hold(), &a.lease),
        Err(Error::Stale)
    );
    assert_eq!(a.broker.snapshot().sequence(), sequence);
    a.broker = Broker::restore(image, &mut a.control).unwrap();
    assert_eq!(a.broker.snapshot().sequence(), sequence);
    assert_eq!(a.broker.finding(KEY), Some(Finding::NotRun));
    assert!(matches!(a.control.grant(a.body), Err(Error::Stopped)));
    let confirmation = a.control.confirm_resume().unwrap();
    let request = ResumeRequest {
        id: 8,
        version: Some(1),
        expected: a.control.epoch(),
        confirmation: Some(&confirmation),
    };
    a.control.resume(&a.broker, true, request).unwrap();
    assert_eq!(
        a.broker.retry(&mut a.control, KEY, hold(), &a.lease),
        Err(Error::Stale)
    );
    let fresh = a.control.grant(a.body).unwrap();
    assert_eq!(
        a.broker
            .retry(&mut a.control, KEY, Budget::default(), &fresh),
        Err(Error::Budget)
    );
    assert_eq!(
        a.broker.retry(&mut a.control, SECOND, hold(), &fresh),
        Err(Error::Denied)
    );
    assert_eq!(
        a.broker
            .prepare(&mut a.control, SECOND, a.body, hold(), Some(&fresh)),
        Err(Error::KeyConflict)
    );
    let different = Body {
        destination: Target {
            id: 603,
            generation: 1,
        },
        ..a.body
    };
    let other = a.control.grant(different).unwrap();
    assert_eq!(
        a.broker
            .prepare(&mut a.control, KEY, different, hold(), Some(&other)),
        Err(Error::KeyConflict)
    );
    assert_eq!(a.broker.snapshot().sequence(), sequence);
    assert_eq!(
        a.broker.retry(&mut a.control, KEY, hold(), &fresh),
        Ok(Action::Prepared)
    );
    a.lease = fresh;
    let charge = Budget {
        retries: 1,
        ..Budget::default()
    };
    assert_eq!(a.broker.purpose_usage(5), (charge, hold()));
    assert_eq!(a.broker.finding(KEY), None);
    assert_eq!(
        a.broker.retry(&mut a.control, KEY, hold(), &a.lease),
        Err(Error::Stale)
    );
    match case {
        RetryCase::NeedGone => {
            assert_eq!(begin(&mut a), Action::Cancelled);
            assert_eq!(a.broker.finding(KEY), Some(Finding::Cancelled));
            assert_eq!(move_stage(&mut a, Stage::Copy), Err(Error::Stale));
            assert_eq!(a.broker.purpose_usage(5), (charge, Budget::default()));
            physical(&a, 0, 0)
        }
        RetryCase::Exhausted => {
            a.world.set_effect_preconditions(true, true, true);
            assert_eq!(begin(&mut a), Action::Started);
            disposition(&mut a, Finding::NotRun, Action::NotRun);
            let next = a.control.grant(a.body).unwrap();
            assert_eq!(
                a.broker.retry(&mut a.control, KEY, hold(), &next),
                Err(Error::Budget)
            );
            assert_eq!(a.broker.state(KEY), Some(Action::NotRun));
            assert_eq!(a.broker.purpose_usage(5), (charge, Budget::default()));
            physical(&a, 0, 0)
        }
        RetryCase::Complete => {
            a.world.set_effect_preconditions(true, true, true);
            assert_eq!(begin(&mut a), Action::Started);
            assert_eq!(move_stage(&mut a, Stage::Remove), Err(Error::Stale));
            a.world.set_meter(Meter::Exact(bill(2, 2)));
            move_stage(&mut a, Stage::Copy).unwrap();
            a.world.set_meter(Meter::Exact(bill(4, 5)));
            move_stage(&mut a, Stage::Remove).unwrap();
            disposition(&mut a, Finding::Verified, Action::Verified);
            let usage = Budget {
                retries: 1,
                ..bill(4, 5)
            };
            assert_eq!(a.broker.purpose_usage(5), (usage, Budget::default()));
            let next = a.control.grant(a.body).unwrap();
            assert_eq!(
                a.broker.retry(&mut a.control, KEY, hold(), &next),
                Err(Error::Stale)
            );
            let image = a.broker.snapshot();
            let sequence = image.sequence();
            a.broker = Broker::restore(image, &mut a.control).unwrap();
            assert_eq!(a.broker.snapshot().sequence(), sequence);
            assert_eq!(a.broker.purpose_usage(5), (usage, Budget::default()));
            assert_eq!(a.broker.finding(KEY), Some(Finding::Verified));
            physical(&a, 1, 1)
        }
    }
}

fn broker_stop(first: bool) -> Vec<usize> {
    let mut a = attempt();
    let proposal = a.broker.propose_start(&a.control, KEY, &a.lease).unwrap();
    if first {
        a.control.stop().unwrap();
        assert_eq!(
            a.broker.confirm_start(&mut a.control, &a.world, proposal),
            Err(Error::Stopped)
        );
        assert_eq!(a.broker.state(KEY), Some(Action::Prepared));
    } else {
        assert_eq!(
            a.broker.confirm_start(&mut a.control, &a.world, proposal),
            Ok(Action::Started)
        );
        a.control.stop().unwrap();
    }
    assert_eq!(move_stage(&mut a, Stage::Copy), Err(Error::Stopped));
    let image = a.broker.snapshot();
    let sequence = image.sequence();
    let epoch = a.control.epoch();
    a.broker = Broker::restore(image, &mut a.control).unwrap();
    assert_eq!(a.broker.snapshot().sequence(), sequence);
    assert_eq!(a.control.epoch().stop_generation, epoch.stop_generation);
    assert!(a.control.epoch().control_seq > epoch.control_seq);
    assert_eq!(move_stage(&mut a, Stage::Copy), Err(Error::Stopped));
    if first {
        disposition(&mut a, Finding::Cancelled, Action::Cancelled);
    } else {
        disposition(&mut a, Finding::NotRun, Action::NotRun);
    }
    assert_eq!(
        a.broker.purpose_usage(5),
        (Budget::default(), Budget::default())
    );
    physical(&a, 0, 0)
}

#[test]
fn cutoff() {
    let result = verify_plan::<usize>(
        "trust::cutoff",
        &[
            (("CAP10", "child_caps"), &[1; 7]),
            (("CAP10", "child_overrun"), &[8, 4, 0, 0, 0]),
            (("CAP10", "child_regression"), &[8, 4, 0, 0, 0]),
            (("CAP10", "child_complete"), &[9, 4, 0, 0, 0]),
            (("CAP10", "unpinned"), &[2, 2, 2, 0, 0]),
            (("CAP10", "retry_complete"), &[1, 1, 1]),
            (("CAP10", "retry_need_gone"), &[0, 0, 1]),
            (("CAP10", "retry_exhausted"), &[0, 0, 1]),
            (("CAP11", "held"), &[3, 0, 0]),
            (("CAP11", "natural"), &[3, 1, 0]),
            (("CAP11", "partial"), &[2, 2, 0, 0, 0]),
            (("CAP11", "late_audit"), &[2, 2, 3, 0, 0]),
            (("CAP11", "no_ack"), &[2, 2, 0, 0, 0]),
            (("CAP11", "negative_ack"), &[2, 2, 0, 0, 0]),
            (("CAP11", "no_meter"), &[2, 2, 0, 0, 0]),
            (("CAP11", "missing_effect"), &[2, 2, 0, 0, 0]),
            (("CAP11", "wrong_receipt"), &[2, 2, 0, 0, 0]),
            (("CAP11", "wrong_late"), &[2, 2, 0, 0, 0]),
            (("CAP11", "wrong_charge"), &[2, 2, 0, 0, 0]),
            (("CAP11", "verified"), &[9, 4, 0, 0, 1]),
            (("CAP12", "stop_first"), &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10]),
            (
                ("CAP12", "stop_second"),
                &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
            ),
            (
                ("CAP12", "cancel_first"),
                &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
            ),
            (
                ("CAP12", "cancel_second"),
                &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
            ),
            (
                ("CAP12", "revoke_first"),
                &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
            ),
            (
                ("CAP12", "revoke_second"),
                &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
            ),
            (
                ("CAP12", "remove_first"),
                &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
            ),
            (
                ("CAP12", "remove_second"),
                &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
            ),
            (
                ("CAP12", "narrow_first"),
                &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
            ),
            (
                ("CAP12", "narrow_second"),
                &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
            ),
            (("CAP12", "stop_receiving"), &[0, 1, 3, 5]),
            (("CAP12", "cancel_receiving"), &[0, 1, 3, 5]),
            (("CAP12", "remove_receiving"), &[0, 1, 3, 5]),
            (("CAP12", "narrow_receiving"), &[0, 1, 3, 5]),
            (("CAP12", "checkpoint_not_run"), &[0, 1, 0]),
            (("CAP12", "checkpoint_unknown"), &[0, 0, 0]),
            (("CAP12", "broker_stop_first"), &[0, 0, 0]),
            (("CAP12", "broker_start_first"), &[0, 0, 0]),
        ],
        |group| {
            group.run(("CAP10", "child_caps"), child_limits);
            group.run(("CAP10", "child_overrun"), child_overrun);
            group.run(("CAP10", "child_regression"), child_regression);
            group.run(("CAP10", "child_complete"), child_complete);
            group.run(("CAP10", "unpinned"), unpinned_limit);
            group.run(("CAP10", "retry_complete"), || {
                broker_retry(RetryCase::Complete)
            });
            group.run(("CAP10", "retry_need_gone"), || {
                broker_retry(RetryCase::NeedGone)
            });
            group.run(("CAP10", "retry_exhausted"), || {
                broker_retry(RetryCase::Exhausted)
            });
            group.run(("CAP11", "held"), || before_start(false));
            group.run(("CAP11", "natural"), || before_start(true));
            group.run(("CAP11", "partial"), || partial_abandon(false));
            group.run(("CAP11", "late_audit"), || partial_abandon(true));
            group.run(("CAP11", "no_ack"), || {
                unknown_receipt(|w| w.accepted = None)
            });
            group.run(("CAP11", "negative_ack"), || {
                unknown_receipt(|w| w.accepted = Some(false))
            });
            group.run(("CAP11", "no_meter"), || unknown_receipt(|w| w.used = None));
            group.run(("CAP11", "missing_effect"), || {
                unknown_receipt(|w| {
                    w.effects.pop();
                })
            });
            group.run(("CAP11", "wrong_receipt"), || {
                unknown_receipt(|w| w.received = 1)
            });
            group.run(("CAP11", "wrong_late"), || unknown_receipt(|w| w.late = 1));
            group.run(("CAP11", "wrong_charge"), || {
                unknown_receipt(|w| w.used = Some(bill(1, 2)))
            });
            group.run(("CAP11", "verified"), verified_revocation);
            group.run(("CAP12", "stop_first"), || ordered_cut(Change::Stop, true));
            group.run(("CAP12", "stop_second"), || {
                ordered_cut(Change::Stop, false)
            });
            group.run(("CAP12", "cancel_first"), || {
                ordered_cut(Change::Cancel(KEY), true)
            });
            group.run(("CAP12", "cancel_second"), || {
                ordered_cut(Change::Cancel(KEY), false)
            });
            group.run(("CAP12", "revoke_first"), || {
                ordered_cut(Change::Revoke(Block::Publisher(TOOL.provider)), true)
            });
            group.run(("CAP12", "revoke_second"), || {
                ordered_cut(Change::Revoke(Block::Publisher(TOOL.provider)), false)
            });
            group.run(("CAP12", "remove_first"), || {
                ordered_cut(Change::Remove, true)
            });
            group.run(("CAP12", "remove_second"), || {
                ordered_cut(Change::Remove, false)
            });
            group.run(("CAP12", "narrow_first"), || {
                ordered_cut(Change::Narrow, true)
            });
            group.run(("CAP12", "narrow_second"), || {
                ordered_cut(Change::Narrow, false)
            });
            group.run(("CAP12", "stop_receiving"), || {
                receipt_cuts(|trust, _| {
                    trust.change(Change::Stop);
                })
            });
            group.run(("CAP12", "cancel_receiving"), || {
                receipt_cuts(|trust, _| {
                    trust.change(Change::Cancel(KEY));
                })
            });
            group.run(("CAP12", "remove_receiving"), || {
                receipt_cuts(|trust, _| {
                    trust.change(Change::Remove);
                })
            });
            group.run(("CAP12", "narrow_receiving"), || {
                receipt_cuts(|trust, _| {
                    trust.change(Change::Narrow);
                })
            });
            group.run(("CAP12", "checkpoint_not_run"), || checkpoint_cut(true));
            group.run(("CAP12", "checkpoint_unknown"), || checkpoint_cut(false));
            group.run(("CAP12", "broker_stop_first"), || broker_stop(true));
            group.run(("CAP12", "broker_start_first"), || broker_stop(false));
        },
    );
    assert_eq!(result, Ok(()));
}

fn lost_delivery(missing_meter: bool) -> Vec<usize> {
    let mut trust = published();
    trust.approve_delivery(KEY, Some(SEND)).unwrap();
    trust.deliver(KEY, SEND).unwrap();
    let receipts = trust.deliveries();
    assert_eq!(receipts, [(KEY, SEND)]);
    let (key, delivery) = receipts[0];
    assert_eq!(recorded(&trust, key, Effect::Send), key);
    let history = trust.effects().to_vec();
    let image = trust.snapshot();
    assert_eq!(trust.totals(), (Budget::default(), hold()));
    trust.restart(image.clone());
    assert_eq!(trust.snapshot(), image);
    point(
        &trust,
        key,
        Action::Checking,
        Phase::Quarantined,
        Goal::Held,
        0,
    );
    assert_eq!(trust.deliveries(), receipts);
    assert_eq!(trust.deliver(key, delivery), Err(Error::Stale));
    let used = (!missing_meter).then_some(bill(4, 4));
    let evidence = witness(&trust, key, used, None);
    assert_eq!(trust.reconcile(evidence), Err(Error::Unknown));
    point(
        &trust,
        key,
        Action::Review,
        Phase::Quarantined,
        Goal::Held,
        0,
    );
    assert_eq!(trust.abandon(key, true), Err(Error::Denied));
    let m = manifest(TOOL);
    trust.delegate(m.clone(), true, 200);
    assert_eq!(trust.prepare(key, &m, hold()), Err(Error::Stale));
    assert_eq!(trust.prepare(SECOND, &m, hold()), Err(Error::Unavailable));
    trust.restart(trust.snapshot());
    fenced(&mut trust, key);
    assert_eq!(trust.totals(), (Budget::default(), hold()));
    assert_eq!(trust.deliveries(), receipts);
    assert_eq!(trust.effects(), history.as_slice());
    observations(&trust, key)
}

fn lost_supplier() -> Vec<usize> {
    let m = manifest(TOOL);
    let mut trust = ready(&m);
    trust.request(KEY).unwrap();
    let key = recorded(&trust, KEY, Effect::Request);
    trust.restart(trust.snapshot());
    assert_eq!(trust.arrive(key, &PIN), Err(Error::Denied));
    assert_eq!(trust.received(key), 0);
    assert_eq!(trust.late(key), PIN.len());
    let evidence = witness(&trust, key, Some(bill(4, 2)), None);
    assert_eq!(trust.reconcile(evidence), Err(Error::Unknown));
    assert_eq!(trust.totals(), (Budget::default(), hold()));
    assert_eq!(trust.state(key), Some(Action::Review));
    assert_eq!(trace(&trust, key), [Effect::Request]);
    fenced(&mut trust, key);
    observations(&trust, key)
}

fn broker_tail(stage: Stage, confirmed: bool) -> Vec<usize> {
    let mut a = attempt();
    assert_eq!(begin(&mut a), Action::Started);
    a.world.set_meter(Meter::Exact(bill(2, 2)));
    if stage == Stage::Remove {
        move_stage(&mut a, Stage::Copy).unwrap();
        a.world.set_meter(Meter::Exact(bill(4, 5)));
    }
    let base = a.broker.snapshot().sequence();
    if confirmed {
        a.control.lose_checkpoint_response_at(base + 1);
    } else {
        a.control.interrupt_checkpoint_at(base + 1);
    }
    assert_eq!(move_stage(&mut a, stage), Err(Error::Unavailable));
    let image = a.broker.snapshot();
    assert_eq!(image.sequence(), base);
    assert_eq!(a.broker.state(KEY), Some(Action::Started));
    assert_eq!(a.broker.purpose_usage(5), (Budget::default(), hold()));
    let candidate = a.broker.reconcile(&a.control, &a.world, KEY).unwrap();
    if stage == Stage::Copy {
        assert_eq!(candidate, Finding::Partial);
    } else {
        assert_eq!(candidate, Finding::Unknown);
    }
    assert_eq!(
        a.broker
            .confirm_reconciliation(&mut a.control, &a.world, KEY),
        Err(Error::Unavailable)
    );
    a.broker = Broker::restore(image, &mut a.control).unwrap();
    assert_eq!(a.broker.snapshot().sequence(), base + u64::from(confirmed));
    assert_eq!(move_stage(&mut a, stage), Err(Error::Stopped));
    if stage == Stage::Copy {
        disposition(&mut a, Finding::Partial, Action::Review);
        assert_eq!(a.broker.purpose_usage(5), (bill(2, 2), Budget::default()));
        physical(&a, 1, 0)
    } else {
        disposition(&mut a, Finding::Verified, Action::Verified);
        assert_eq!(a.broker.purpose_usage(5), (bill(4, 5), Budget::default()));
        physical(&a, 1, 1)
    }
}

fn stale_replica(stopped: bool) -> Vec<usize> {
    let m = manifest(TOOL);
    let mut trust = delegated(&m, hold());
    for id in 800..810 {
        trust.revoke(Block::Content(id));
    }
    trust.derive(850, 851);
    prepare(&mut trust, KEY, &m, hold());
    available(&mut trust, KEY, &m);
    start_tool(&mut trust, KEY, TOOL, true);
    let old = trust.snapshot();
    assert_eq!(old.history.len(), 10);
    assert_eq!(old.history.last(), Some(&(10, Block::Content(809))));
    trust.revoke(Block::Content(850));
    trust.revoke(Block::Release(NEXT.build));
    let latest = trust.snapshot();
    assert_eq!(latest.history.len(), 12);
    assert_eq!(latest.history[10], (11, Block::Content(850)));
    assert_eq!(latest.history[11], (12, Block::Release(NEXT.build)));
    assert_eq!(trust.rights(KEY), 1);
    if stopped {
        trust.change(Change::Stop);
    }
    let effects = trust.effects().to_vec();
    trust.restart(old.clone());
    assert_eq!(trust.snapshot(), latest);
    assert!(trust.blocked().contains(&851));
    fenced(&mut trust, KEY);
    let clean = local(Binding {
        build: Target {
            id: 303,
            generation: 1,
        },
        ..TOOL
    });
    trust.delegate(clean.clone(), true, 200);
    let unavailable = if stopped {
        Error::Stopped
    } else {
        Error::Unavailable
    };
    assert_eq!(trust.prepare(SECOND, &clean, hold()), Err(unavailable));
    let evidence = witness(&trust, KEY, None, None);
    assert_eq!(trust.reconcile(evidence), Err(Error::Unknown));
    assert_eq!(trust.totals(), (Budget::default(), hold()));
    trust.synchronize();
    assert_eq!(trust.snapshot(), latest);
    let cached = local(Binding {
        build: Target {
            id: 851,
            generation: 1,
        },
        ..TOOL
    });
    for prior in [cached, local(NEXT)] {
        trust.delegate(prior.clone(), true, 200);
        let denied = if stopped {
            Error::Stopped
        } else {
            Error::Denied
        };
        assert_eq!(trust.prepare(SECOND, &prior, hold()), Err(denied));
        assert_eq!(trust.state(SECOND), None);
    }
    trust.delegate(clean.clone(), true, 200);
    let blocked = if stopped {
        Error::Stopped
    } else {
        Error::Budget
    };
    assert_eq!(trust.prepare(SECOND, &clean, hold()), Err(blocked));
    trust.observe(old);
    assert_eq!(trust.prepare(SECOND, &clean, hold()), Err(unavailable));
    trust.synchronize();
    assert_eq!(trust.prepare(SECOND, &clean, hold()), Err(blocked));
    assert_eq!(trust.snapshot(), latest);
    assert_eq!(trust.effects(), effects.as_slice());
    assert_eq!(trust.totals(), (Budget::default(), hold()));
    assert_eq!(trust.state(KEY), Some(Action::Review));
    fenced(&mut trust, KEY);
    vec![
        trust.snapshot().history.len(),
        count(&trust, Effect::Child),
        count(&trust, Effect::Publish),
        trust.rights(KEY),
    ]
}

fn replica_fault(damage: fn(&mut hormia_os::capability::Snapshot)) -> Vec<usize> {
    receipt_cuts(|trust, m| {
        for id in 800..812 {
            trust.revoke(Block::Content(id));
        }
        let latest = trust.snapshot();
        let mut replica = latest.clone();
        damage(&mut replica);
        assert_ne!(replica, latest);
        trust.observe(replica);
        assert_eq!(trust.snapshot(), latest);
        assert_eq!(trust.prepare(SECOND, m, hold()), Err(Error::Unavailable));
        assert_eq!(trust.request(SECOND), Err(Error::Denied));
        assert_eq!(trust.open(SECOND), Err(Error::Denied));
        trust.synchronize();
        assert_eq!(trust.snapshot(), latest);
        assert_eq!(trust.prepare(KEY, m, hold()), Err(Error::Stale));
        assert_eq!(trust.phase(KEY), Some(Phase::Quarantined));
    })
}

fn failed_improvement() -> (Trust, Manifest) {
    let old = manifest(TOOL);
    let mut trust = published();
    verified(&mut trust, KEY, bill(4, 3));
    assert_eq!(trust.report(KEY), Some(REPORT.as_slice()));
    let next = manifest(NEXT);
    trust.delegate(next.clone(), false, 200);
    prepare(&mut trust, SECOND, &next, hold());
    inspected(&mut trust, SECOND, &next);
    trust.build(SECOND, NEXT.build).unwrap();
    let key = recorded(&trust, SECOND, Effect::Build);
    assert_eq!(
        trust.verify(key, NEXT.build, Some(&REPORT[..2])),
        Err(Error::Invalid)
    );
    assert_eq!(trust.register(key, NEXT), Err(Error::Stale));
    fenced(&mut trust, key);
    let audit = witness(&trust, key, Some(bill(4, 2)), Some(true));
    assert_eq!(trust.reconcile(audit), Err(Error::Partial));
    assert_eq!(trust.state(KEY), Some(Action::Verified));
    assert_eq!(trust.totals(), (bill(8, 5), Budget::default()));
    assert_eq!(count(&trust, Effect::Register), 1);
    assert_eq!(count(&trust, Effect::Publish), 1);
    (trust, old)
}

fn rollback_valid() -> Vec<usize> {
    let (mut trust, old) = failed_improvement();
    trust.revoke(Block::Content(909));
    let image = trust.snapshot();
    trust.delegate(old.clone(), false, 300);
    assert_eq!(trust.rollback(KEY, KEY, hold()), Err(Error::Stale));
    assert_eq!(trust.rollback(KEY, SECOND, hold()), Err(Error::KeyConflict));
    assert_eq!(trust.rollback(KEY, THIRD, hold()), Ok(()));
    let key = recorded(&trust, THIRD, Effect::Register);
    assert_eq!(trace(&trust, key), [Effect::Register]);
    assert_eq!(trust.snapshot(), image);
    point(
        &trust,
        key,
        Action::Started,
        Phase::Available,
        Goal::Active,
        0,
    );
    assert_eq!(trust.invoke(key, TOOL), Err(Error::Denied));
    assert_eq!(trust.authorize(key, NEXT, false), Err(Error::Denied));
    assert_eq!(trust.totals(), (bill(8, 5), hold()));
    start_tool(&mut trust, key, TOOL, false);
    publish(&mut trust, key, &REPORT);
    assert_eq!(trust.report(key), Some(old.expected.as_slice()));
    verified(&mut trust, key, bill(0, 2));
    assert_eq!(trust.totals(), (bill(8, 7), Budget::default()));
    assert_eq!(trust.state(SECOND), Some(Action::Review));
    assert_eq!(trust.snapshot().history, [(1, Block::Content(909))]);
    assert!(trust.deliveries().is_empty());
    vec![
        count(&trust, Effect::Build),
        count(&trust, Effect::Register),
        count(&trust, Effect::Publish),
        trust.received(key),
    ]
}

fn rollback_blocked(revoked: bool) -> Vec<usize> {
    let (mut trust, old) = failed_improvement();
    trust.delegate(old.clone(), false, 300);
    if revoked {
        trust.revoke(Block::Release(old.build));
        assert!(trust.blocked().contains(&old.build.id));
    } else {
        trust.review(old.components[2], Proof::Unknown);
    }
    let history = trust.snapshot();
    let effects = trust.effects().to_vec();
    assert_eq!(trust.rollback(KEY, THIRD, hold()), Err(Error::Denied));
    assert_eq!(trust.state(THIRD), None);
    assert_eq!(trust.rights(THIRD), 0);
    assert_eq!(trust.state(KEY), Some(Action::Verified));
    let clean = local(NEXT);
    trust.delegate(clean.clone(), true, 400);
    assert_eq!(trust.prepare(THIRD, &clean, hold()), Err(Error::Stopped));
    trust.restart(history.clone());
    trust.delegate(clean.clone(), true, 500);
    assert_eq!(trust.prepare(THIRD, &clean, hold()), Err(Error::Stopped));
    assert_eq!(trust.snapshot(), history);
    assert_eq!(trust.effects(), effects.as_slice());
    assert_eq!(trust.totals(), (bill(8, 5), Budget::default()));
    vec![
        count(&trust, Effect::Register),
        count(&trust, Effect::Publish),
        trust.rights(THIRD),
    ]
}

fn verification_failure(build: Target, sample: Option<&[u64]>) -> Vec<usize> {
    let m = manifest(TOOL);
    let mut trust = ready(&m);
    inspected(&mut trust, KEY, &m);
    trust.build(KEY, TOOL.build).unwrap();
    let key = recorded(&trust, KEY, Effect::Build);
    assert_eq!(trust.verify(key, build, sample), Err(Error::Invalid));
    point(
        &trust,
        key,
        Action::Checking,
        Phase::Quarantined,
        Goal::Held,
        0,
    );
    assert_eq!(trust.rollback(key, SECOND, hold()), Err(Error::Denied));
    assert_eq!(trust.state(SECOND), None);
    fenced(&mut trust, key);
    assert_eq!(trace(&trust, key), ACQUIRED[..5]);
    let audit = witness(&trust, key, Some(bill(4, 3)), Some(true));
    assert_eq!(trust.reconcile(audit), Err(Error::Partial));
    assert_eq!(trust.state(key), Some(Action::Review));
    assert_eq!(trust.totals(), (bill(4, 3), Budget::default()));
    observations(&trust, key)
}

fn publication_failure() -> Vec<usize> {
    let m = manifest(TOOL);
    let mut trust = ready(&m);
    available(&mut trust, KEY, &m);
    start_tool(&mut trust, KEY, TOOL, true);
    let key = recorded(&trust, KEY, Effect::Invoke);
    assert_eq!(trust.publish(key, &REPORT[..2]), Err(Error::Invalid));
    point(
        &trust,
        key,
        Action::Checking,
        Phase::Quarantined,
        Goal::Held,
        0,
    );
    fenced(&mut trust, key);
    assert_eq!(trace(&trust, key), ACQUIRED[..7]);
    let audit = witness(&trust, key, Some(bill(4, 3)), Some(true));
    assert_eq!(trust.reconcile(audit), Err(Error::Partial));
    assert_eq!(trust.state(key), Some(Action::Review));
    observations(&trust, key)
}

fn resolved_before_build() -> Vec<usize> {
    let m = local(TOOL);
    let mut trust = ready(&m);
    assert_eq!(trust.resolve(KEY, None), Err(Error::Denied));
    assert_eq!(trust.resolve(KEY, Some(&[13, 17])), Err(Error::Denied));
    point(
        &trust,
        KEY,
        Action::Prepared,
        Phase::Prepared,
        Goal::Active,
        0,
    );
    assert_eq!(trust.totals(), (Budget::default(), hold()));
    assert_eq!(
        trust.resolve(KEY, Some(&REPORT)),
        Ok(GoalChange::Direct(Goal::Dropped))
    );
    point(
        &trust,
        KEY,
        Action::Cancelled,
        Phase::Quarantined,
        Goal::Dropped,
        0,
    );
    assert_eq!(trust.totals(), (Budget::default(), Budget::default()));
    fenced(&mut trust, KEY);
    assert_eq!(trust.prepare(KEY, &m, hold()), Err(Error::Stale));
    assert!(trust.effects().is_empty());
    observations(&trust, KEY)
}

#[test]
fn settle() {
    let result = verify_plan::<usize>(
        "trust::settle",
        &[
            (("CAP13", "lost_delivery_ack"), &[9, 4, 0, 0, 1]),
            (("CAP13", "lost_delivery_meter"), &[9, 4, 0, 0, 1]),
            (("CAP13", "lost_supplier_ack"), &[1, 0, 4, 0, 0]),
            (("CAP13", "copy_unconfirmed"), &[1, 0, 0]),
            (("CAP13", "copy_confirmed"), &[1, 0, 0]),
            (("CAP13", "remove_unconfirmed"), &[1, 1, 0]),
            (("CAP13", "remove_confirmed"), &[1, 1, 0]),
            (("CAP14", "old_replica"), &[12, 0, 0, 0]),
            (("CAP14", "old_replica_stopped"), &[12, 0, 0, 0]),
            (("CAP14", "disconnected"), &[0, 1, 3, 5]),
            (("CAP14", "history_gap"), &[0, 1, 3, 5]),
            (("CAP14", "policy_unreadable"), &[0, 1, 3, 5]),
            (("CAP14", "reverse_gap"), &[0, 1, 3, 5]),
            (("CAP15", "valid_prior"), &[2, 2, 2, 0]),
            (("CAP15", "revoked_prior"), &[1, 1, 0]),
            (("CAP15", "unqualified_prior"), &[1, 1, 0]),
            (("CAP16", "missing_result"), &[5, 4, 0, 0, 0]),
            (("CAP16", "incomplete_result"), &[5, 4, 0, 0, 0]),
            (("CAP16", "wrong_result"), &[5, 4, 0, 0, 0]),
            (("CAP16", "wrong_build"), &[5, 4, 0, 0, 0]),
            (("CAP16", "wrong_publication"), &[7, 4, 0, 0, 0]),
            (("CAP16", "resolved"), &[0, 0, 0, 0, 0]),
        ],
        |group| {
            group.run(("CAP13", "lost_delivery_ack"), || lost_delivery(false));
            group.run(("CAP13", "lost_delivery_meter"), || lost_delivery(true));
            group.run(("CAP13", "lost_supplier_ack"), lost_supplier);
            group.run(("CAP13", "copy_unconfirmed"), || {
                broker_tail(Stage::Copy, false)
            });
            group.run(("CAP13", "copy_confirmed"), || {
                broker_tail(Stage::Copy, true)
            });
            group.run(("CAP13", "remove_unconfirmed"), || {
                broker_tail(Stage::Remove, false)
            });
            group.run(("CAP13", "remove_confirmed"), || {
                broker_tail(Stage::Remove, true)
            });
            group.run(("CAP14", "old_replica"), || stale_replica(false));
            group.run(("CAP14", "old_replica_stopped"), || stale_replica(true));
            group.run(("CAP14", "disconnected"), || {
                replica_fault(|image| image.connected = false)
            });
            group.run(("CAP14", "history_gap"), || {
                replica_fault(|image| {
                    image.history.remove(5);
                })
            });
            group.run(("CAP14", "policy_unreadable"), || {
                replica_fault(|image| image.policy_readable = false)
            });
            group.run(("CAP14", "reverse_gap"), || {
                replica_fault(|image| image.reverse.clear())
            });
            group.run(("CAP15", "valid_prior"), rollback_valid);
            group.run(("CAP15", "revoked_prior"), || rollback_blocked(true));
            group.run(("CAP15", "unqualified_prior"), || rollback_blocked(false));
            group.run(("CAP16", "missing_result"), || {
                verification_failure(TOOL.build, None)
            });
            group.run(("CAP16", "incomplete_result"), || {
                verification_failure(TOOL.build, Some(&REPORT[..2]))
            });
            group.run(("CAP16", "wrong_result"), || {
                verification_failure(TOOL.build, Some(&[13, 17, 30]))
            });
            group.run(("CAP16", "wrong_build"), || {
                verification_failure(NEXT.build, Some(&REPORT))
            });
            group.run(("CAP16", "wrong_publication"), publication_failure);
            group.run(("CAP16", "resolved"), resolved_before_build);
        },
    );
    assert_eq!(result, Ok(()));
}
