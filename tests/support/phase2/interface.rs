//! 합성 카탈로그의 참조부터 집행 원장과 독립 실물 대조까지 확인한다.
//! 목록 검증은 읽기 집행이나 목표 판정의 증거로 사용하지 않는다.

use super::observe::verify_plan;
use hormia_os::{
    adapters::{
        SyntheticItem,
        phase2::{Meter, Stage, World},
    },
    broker::{Body, Broker, Control, Finding, Lease, ResumeRequest},
    capability as cap,
    domain::{ActionState, Budget, Error, Instant, Target, Task},
    interface::{
        Access, Audience, CapabilityRef, Catalog, Gateway, Item, ListEvidence, ListOutput,
        MoveCall, MoveInput, MoveOutput, Registration, Request, Route, Status, Value,
    },
};

const LIST: &str = "cache.list.v1";
const MOVE: &str = "cache.move.v1";
const KEY: u64 = 61;
const ACTION: u64 = 5;
const SIZE: u64 = 2_147_483_648;
const STAMP: &str = "2024-02-29T12:34:56Z";

type Fields<'a> = [(&'static str, Value<'a>); 6];

fn count(n: usize) -> u64 {
    u64::try_from(n).expect("관측 개수")
}

fn at(ms: u64) -> Instant {
    Instant { boot_id: 1, ms }
}

fn rebooted(ms: u64) -> Instant {
    Instant { boot_id: 2, ms }
}

fn audience() -> Audience {
    Audience {
        subject: 7,
        cycle: 8,
        purpose: 2,
        source: 11,
        destination: 12,
        policy: 1,
        model: 9,
        access: Access {
            list_detail: true,
            move_detail: true,
            list_read: true,
            move_write: true,
        },
    }
}

fn body() -> Body {
    Body {
        task: Task {
            purpose_id: 2,
            goal_id: 3,
            task_id: 4,
        },
        item: SyntheticItem {
            target: Target {
                id: 31,
                generation: 6,
            },
            bytes: SIZE,
            content_id: 41,
        },
        source: Target {
            id: 11,
            generation: 2,
        },
        destination: Target {
            id: 12,
            generation: 3,
        },
        implementation: 1,
        contract: 1,
    }
}

fn other_body() -> Body {
    let mut target = body();
    target.item.target.id = 32;
    target.item.content_id = 42;
    target
}

fn work(time_ms: u64, read_bytes: u64, write_bytes: u64) -> Budget {
    Budget {
        time_ms,
        read_bytes,
        write_bytes,
        ..Budget::default()
    }
}

fn reservation() -> Budget {
    work(10, 3 * SIZE, SIZE)
}

fn copy_cost() -> Budget {
    work(3, 2 * SIZE, SIZE)
}

fn total_cost() -> Budget {
    work(7, 3 * SIZE, SIZE)
}

fn pool(time_ms: u64) -> Budget {
    Budget {
        retries: 1,
        ..work(time_ms, 8 * SIZE, 4 * SIZE)
    }
}

fn arguments(target: Body, action_id: u64) -> MoveInput {
    MoveInput {
        task_id: target.task.task_id,
        action_id,
        item_id: target.item.target.id,
        generation: target.item.target.generation,
        from: target.source.id,
        to: target.destination.id,
    }
}

fn fields(input: MoveInput) -> Fields<'static> {
    [
        ("task_id", Value::Id(input.task_id)),
        ("action_id", Value::Id(input.action_id)),
        ("item_id", Value::Id(input.item_id)),
        ("generation", Value::Id(input.generation)),
        ("from", Value::Id(input.from)),
        ("to", Value::Id(input.to)),
    ]
}

fn envelope(reference: &CapabilityRef, key: u64) -> [(&'static str, Value<'_>); 2] {
    [
        ("capability_ref", Value::Ref(reference)),
        ("key", Value::Id(key)),
    ]
}

fn select(catalog: &Catalog, a: Audience, name: &str) -> CapabilityRef {
    let summary = catalog
        .discover(a)
        .expect("목록")
        .into_iter()
        .find(|entry| entry.name == name)
        .expect("노출된 기능");
    assert!(!summary.description.is_empty());
    let detail = catalog
        .detail(a, &summary.reference, usize::MAX)
        .expect("선택한 기능의 상세");
    assert!(!detail.is_empty());
    assert_eq!(
        catalog.detail(a, &summary.reference, detail.len() - 1),
        None
    );
    assert_eq!(
        catalog.detail(a, &summary.reference, detail.len()),
        Some(detail)
    );
    summary.reference
}

fn list_request(catalog: &Catalog, a: Audience, reference: &CapabilityRef, volume: u64) -> u64 {
    let parsed = catalog.request(
        a,
        &[("capability_ref", Value::Ref(reference))],
        &[("volume_id", Value::Id(volume))],
    );
    assert_eq!(parsed, Ok(Request::List { volume_id: volume }));
    let Ok(Request::List { volume_id }) = parsed else {
        unreachable!()
    };
    volume_id
}

fn listing() -> (ListOutput, ListEvidence) {
    let first = Item {
        item_id: 31,
        generation: 6,
        size_bytes: 2_147_483_648,
    };
    let second = Item {
        item_id: 32,
        generation: 6,
        size_bytes: 2_147_483_648,
    };
    (
        ListOutput {
            items: vec![first, second],
            observed_at: STAMP.into(),
        },
        ListEvidence {
            volume_id: 11,
            current: vec![second, first],
            observed_at: STAMP.into(),
            start: at(10),
            until: at(20),
            now: Some(at(10)),
        },
    )
}

struct Order {
    audience: Audience,
    reference: CapabilityRef,
    key: u64,
    input: MoveInput,
    target: Body,
    lease: Lease,
}

impl Order {
    fn call(&self) -> MoveCall<'_> {
        MoveCall {
            audience: self.audience,
            envelope: envelope(&self.reference, self.key),
            fields: fields(self.input),
            target: self.target,
            reservation: reservation(),
            lease: Some(&self.lease),
        }
    }

    fn status(&self, status: ActionState) -> Status {
        Status {
            action_id: self.input.action_id,
            status,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct View {
    sequence: u64,
    state: Option<ActionState>,
    finding: Option<Finding>,
    usage: (Budget, Budget),
    source: Option<SyntheticItem>,
    destination: Option<SyntheticItem>,
    calls: (u64, u64),
}

struct Rig {
    gate: Gateway,
    control: Control,
    world: World,
}

impl Rig {
    fn new() -> Self {
        Self::limits(pool(20), pool(20))
    }

    fn limits(purpose: Budget, task: Budget) -> Self {
        let world = World::new(body(), at(10));
        let mut control = Control::new([(2, purpose)], [((2, 4), task), ((2, 14), task)]);
        control.bind_world(&world).expect("독립 실물 결속");
        control
            .set_execution_window(at(10), at(60))
            .expect("집행 창");
        Self {
            gate: Gateway::new(Catalog::reviewed()),
            control,
            world,
        }
    }

    fn view(&self, key: u64) -> View {
        let broker = self.gate.broker();
        let observed = self.world.observe();
        assert!(observed.protected_unchanged, "보호 원본");
        View {
            sequence: broker.snapshot().sequence(),
            state: broker.state(key),
            finding: broker.finding(key),
            usage: broker.purpose_usage(2),
            source: observed.source,
            destination: observed.destination,
            calls: (observed.copy_calls, observed.remove_calls),
        }
    }

    // 순번, 두 호출 수, 실측 시간, 미결 시간, 재시도 비용 순이다.
    fn measures(&self) -> Vec<u64> {
        let v = self.view(KEY);
        vec![
            v.sequence,
            v.calls.0,
            v.calls.1,
            v.usage.0.time_ms,
            v.usage.1.time_ms,
            v.usage.0.retries,
        ]
    }

    #[track_caller]
    fn layout(
        &self,
        source: Option<SyntheticItem>,
        destination: Option<SyntheticItem>,
        calls: (u64, u64),
    ) {
        let v = self.view(KEY);
        assert_eq!((v.source, v.destination), (source, destination));
        assert_eq!(v.calls, calls);
    }

    #[track_caller]
    fn untouched(&self) {
        self.layout(Some(body().item), None, (0, 0));
    }

    #[track_caller]
    fn empty(&self) {
        self.untouched();
        let v = self.view(KEY);
        assert_eq!(v.sequence, 0);
        assert_eq!((v.state, v.finding), (None, None));
        assert_eq!(v.usage, (Budget::default(), Budget::default()));
    }

    fn issue(&mut self, a: Audience, target: Body, key: u64, input: MoveInput) -> Order {
        let catalog = self.gate.catalog();
        let reference = select(catalog, a, MOVE);
        let parsed = catalog.request(a, &envelope(&reference, key), &fields(input));
        assert_eq!(parsed, Ok(Request::Move { key, body: input }));
        let Ok(Request::Move { key, body: input }) = parsed else {
            unreachable!()
        };
        let lease = self.control.grant(target).expect("별도 집행 승인");
        Order {
            audience: a,
            reference,
            key,
            input,
            target,
            lease,
        }
    }

    fn order(&mut self) -> Order {
        self.issue(audience(), body(), KEY, arguments(body(), ACTION))
    }

    fn renew(&mut self, previous: &Order, a: Audience) -> Order {
        self.issue(a, previous.target, previous.key, previous.input)
    }

    fn prepare(&mut self, q: &Order) -> Result<Status, Error> {
        self.gate.prepare(&mut self.control, &q.call())
    }

    fn start(&mut self, q: &Order) -> Result<ActionState, Error> {
        self.gate.start(&mut self.control, &self.world, &q.call())
    }

    fn effect(&mut self, q: &Order, stage: Stage) -> Result<(), Error> {
        self.gate
            .effect(&mut self.control, &mut self.world, &q.call(), stage)
    }

    fn retry(&mut self, q: &Order) -> Result<Status, Error> {
        self.gate.retry(&mut self.control, &q.call())
    }

    fn check(&mut self, q: &Order, output: &MoveOutput) -> Result<(), Error> {
        self.gate
            .check_output(&mut self.control, &self.world, &q.call(), output)
    }

    #[track_caller]
    fn admit(&mut self, q: &Order) {
        self.empty();
        assert_eq!(self.prepare(q), Ok(q.status(ActionState::Prepared)));
        let v = self.view(q.key);
        assert_eq!(v.state, Some(ActionState::Prepared));
        assert_eq!(v.finding, None);
        assert_eq!(v.usage, (Budget::default(), reservation()));
        assert_eq!(v.sequence, 1);
        self.untouched();
    }

    fn prepared(&mut self) -> Order {
        let q = self.order();
        self.admit(&q);
        q
    }

    fn started(&mut self) -> Order {
        let q = self.prepared();
        assert_eq!(self.start(&q), Ok(ActionState::Started));
        let v = self.view(q.key);
        assert_eq!(v.state, Some(ActionState::Started));
        assert_eq!(v.usage, (Budget::default(), reservation()));
        assert_eq!(v.sequence, 2);
        self.untouched();
        q
    }

    #[track_caller]
    fn copy(&mut self, q: &Order) {
        self.world.set_meter(Meter::Exact(copy_cost()));
        assert_eq!(self.effect(q, Stage::Copy), Ok(()));
        self.layout(Some(q.target.item), Some(q.target.item), (1, 0));
        assert_eq!(self.gate.broker().state(q.key), Some(ActionState::Started));
    }

    #[track_caller]
    fn remove(&mut self, q: &Order) {
        self.world.set_meter(Meter::Exact(total_cost()));
        assert_eq!(self.effect(q, Stage::Remove), Ok(()));
        self.layout(None, Some(q.target.item), (1, 1));
        assert_eq!(self.gate.broker().state(q.key), Some(ActionState::Started));
    }

    fn moved(&mut self) -> Order {
        let q = self.started();
        self.world.complete_next_at(Some(at(12)));
        self.copy(&q);
        self.world.set_clock(Some(at(15)));
        self.world.complete_next_at(Some(at(18)));
        self.remove(&q);
        q
    }

    // 읽기 전용 판단은 상태와 비용을 확정하지 않는다.
    #[track_caller]
    fn settle(
        &mut self,
        q: &Order,
        finding: Finding,
        state: ActionState,
        used: Budget,
        held: Budget,
    ) -> Status {
        let before = self.view(q.key);
        assert_eq!(
            self.gate
                .broker()
                .reconcile(&self.control, &self.world, q.key),
            Ok(finding)
        );
        assert_eq!(self.view(q.key), before);
        let result = self.gate.reconcile(&mut self.control, &self.world, q.key);
        assert_eq!(result, Ok(q.status(state)));
        let after = self.view(q.key);
        assert_eq!(after.state, Some(state));
        assert_eq!(after.finding, Some(finding));
        assert_eq!(after.usage, (used, held));
        assert_eq!(after.calls, before.calls);
        assert_eq!(after.source, before.source);
        assert_eq!(after.destination, before.destination);
        let status = result.expect("확정 상태");
        assert_eq!(
            self.gate.reconcile(&mut self.control, &self.world, q.key),
            Ok(status)
        );
        assert_eq!(self.view(q.key), after);
        status
    }

    fn verified(&mut self, q: &Order) -> Status {
        self.settle(
            q,
            Finding::Verified,
            ActionState::Verified,
            total_cost(),
            Budget::default(),
        )
    }

    #[track_caller]
    fn replay(&mut self, q: &Order, state: ActionState) {
        let before = self.view(q.key);
        assert_eq!(before.state, Some(state));
        assert_eq!(self.prepare(q), Ok(q.status(state)));
        assert_eq!(self.view(q.key), before);
    }

    #[track_caller]
    fn reject(&mut self, q: &Order, error: Error) {
        let before = self.view(q.key);
        assert_eq!(self.prepare(q), Err(error));
        assert_eq!(self.view(q.key), before);
    }

    #[track_caller]
    fn no_repeat(&mut self, q: &Order, state: ActionState) {
        let before = self.view(q.key);
        self.replay(q, state);
        assert_eq!(self.retry(q), Err(Error::Stale));
        assert_eq!(self.start(q), Err(Error::Stale));
        assert_eq!(self.effect(q, Stage::Copy), Err(Error::Stale));
        assert_eq!(self.effect(q, Stage::Remove), Err(Error::Stale));
        assert_eq!(self.view(q.key), before);
    }

    fn reboot(&mut self, q: &Order) {
        let before = self.world.observe();
        self.world.set_clock(Some(rebooted(10)));
        let epoch = self.control.epoch();
        assert_eq!(self.gate.recover(&mut self.control), Ok(()));
        assert!(self.control.epoch().control_seq > epoch.control_seq);
        assert_eq!(self.control.epoch().stop_generation, epoch.stop_generation);
        assert!(matches!(self.control.grant(q.target), Err(Error::Stopped)));
        assert_eq!(
            self.gate
                .catalog()
                .detail(q.audience, &q.reference, usize::MAX),
            None
        );
        assert_eq!(self.start(q), Err(Error::Stale));
        assert_eq!(self.effect(q, Stage::Copy), Err(Error::Stale));
        self.layout(
            before.source,
            before.destination,
            (before.copy_calls, before.remove_calls),
        );
    }

    fn resume(&mut self) {
        let expected = self.control.epoch();
        let confirmation = self.control.confirm_resume().expect("명시적 재개 확인");
        let request = ResumeRequest {
            id: 81,
            version: Some(1),
            expected,
            confirmation: Some(&confirmation),
        };
        assert_eq!(
            self.control.resume(self.gate.broker(), true, request),
            Ok(())
        );
        assert_eq!(self.control.epoch().control_seq, expected.control_seq + 1);
        assert_eq!(
            self.control.epoch().stop_generation,
            expected.stop_generation
        );
    }

    // 응답 후보는 독립 실물과 실제 검증 순번으로 구성한다.
    fn report(&self, status: Status) -> MoveOutput {
        let item = self.world.observe().destination.expect("목적지 실물");
        MoveOutput {
            action_id: status.action_id,
            status: status.status,
            item_id: item.target.id,
            processed_bytes: i64::try_from(item.bytes).expect("바이트 범위"),
            evidence_ref: self.gate.broker().snapshot().sequence(),
        }
    }
}

fn pipeline(recover: bool) -> Vec<u64> {
    let mut r = Rig::new();
    let a = audience();
    let catalog = r.gate.catalog();
    let entries = catalog.discover(a).expect("I01 목록");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].name, LIST);
    assert!(!entries[0].mutation);
    assert_eq!(entries[1].name, MOVE);
    assert!(entries[1].mutation);
    let reference = select(catalog, a, entries[0].name);
    let volume = list_request(catalog, a, &reference, a.source);
    let (output, evidence) = listing();
    assert_eq!(
        catalog.check_list(a, &reference, volume, &output, &evidence),
        Ok(())
    );
    let selected = output.items[0];
    let target = body();
    assert_eq!(selected.item_id, target.item.target.id);
    assert_eq!(selected.generation, target.item.target.generation);
    assert_eq!(u64::try_from(selected.size_bytes), Ok(target.item.bytes));
    assert_ne!(output.items[1].item_id, selected.item_id);
    let input = MoveInput {
        item_id: selected.item_id,
        generation: selected.generation,
        from: volume,
        ..arguments(target, ACTION)
    };
    let q = r.issue(a, target, KEY, input);
    r.admit(&q);
    assert_eq!(r.start(&q), Ok(ActionState::Started));
    r.world.complete_next_at(Some(at(12)));
    r.copy(&q);
    r.world.set_clock(Some(at(14)));
    r.world.complete_next_at(Some(at(18)));
    r.remove(&q);
    if recover {
        r.reboot(&q);
    }
    let status = r.verified(&q);
    let report = r.report(status);
    if recover {
        r.resume();
        let fresh = r.renew(&q, a);
        r.replay(&fresh, status.status);
        assert_eq!(r.check(&fresh, &report), Ok(()));
    } else {
        assert_eq!(r.check(&q, &report), Ok(()));
        r.no_repeat(&q, status.status);
    }
    r.layout(None, Some(target.item), (1, 1));
    assert_eq!(r.gate.broker().state(KEY + 1), None);
    r.measures()
}

fn detail_only(movement: bool) -> Vec<u64> {
    let mut r = Rig::new();
    let mut a = audience();
    a.access.list_read = false;
    a.access.move_write = false;
    if movement {
        let reference = select(r.gate.catalog(), a, MOVE);
        let lease = r.control.grant(body()).expect("독립 승인");
        let call = MoveCall {
            audience: a,
            envelope: envelope(&reference, KEY),
            fields: fields(arguments(body(), ACTION)),
            target: body(),
            reservation: reservation(),
            lease: Some(&lease),
        };
        assert_eq!(
            r.gate.catalog().request(a, &call.envelope, &call.fields),
            Err(Error::Denied)
        );
        assert_eq!(r.gate.prepare(&mut r.control, &call), Err(Error::Denied));
        assert_eq!(
            r.gate.start(&mut r.control, &r.world, &call),
            Err(Error::Denied)
        );
    } else {
        let reference = select(r.gate.catalog(), a, LIST);
        let (output, evidence) = listing();
        assert_eq!(
            r.gate
                .catalog()
                .check_list(a, &reference, 11, &output, &evidence),
            Err(Error::Denied)
        );
    }
    r.empty();
    r.measures()
}

fn registrations(rows: &[Registration], expected: &[&str]) -> Vec<u64> {
    let c = Catalog::assemble(7, rows);
    let a = audience();
    let visible = c.discover(a).expect("I03 등록표");
    let names: Vec<_> = visible.iter().map(|s| s.name).collect();
    assert_eq!(names, expected);
    for name in [LIST, MOVE] {
        assert_eq!(c.lookup(a, name).is_some(), expected.contains(&name));
    }
    for entry in &visible {
        let detail = c.detail(a, &entry.reference, usize::MAX).expect("상세");
        assert!(detail.contains("\"generation\":7,"));
        if entry.name == LIST {
            assert!(!entry.mutation);
            list_request(&c, a, &entry.reference, a.source);
        } else {
            assert!(entry.mutation);
            let input = arguments(body(), ACTION);
            assert_eq!(
                c.request(a, &envelope(&entry.reference, KEY), &fields(input)),
                Ok(Request::Move {
                    key: KEY,
                    body: input,
                })
            );
        }
    }
    vec![
        count(visible.len()),
        count(visible.iter().filter(|s| s.mutation).count()),
    ]
}

// 같은 이름을 가진 두 등록 경로의 효과는 Trust의 실제 기록으로 구분한다.
fn routes(withdraw: Option<cap::Route>) -> Vec<u64> {
    let row = Registration::reviewed();
    let catalog = Catalog::assemble(7, &[row]);
    let summary = catalog.lookup(audience(), LIST).expect("정적 조회");
    let fixed = cap::Binding {
        route: Some(cap::Route::Static),
        provider: 51,
        name: summary.name,
        version: row.version,
        build: Target {
            id: u64::from(row.build),
            generation: u64::from(row.adapter),
        },
        catalog: 7,
    };
    let dynamic = cap::Binding {
        route: Some(cap::Route::Dynamic),
        build: Target {
            id: 53,
            generation: 2,
        },
        ..fixed
    };
    let manifest = cap::Manifest {
        build: dynamic.build,
        provider: dynamic.provider,
        name: dynamic.name,
        version: dynamic.version,
        catalog: dynamic.catalog,
        components: vec![],
        package: vec![],
        expected: vec![71],
    };
    let config = Target {
        id: 54,
        generation: 1,
    };
    let budget = Budget {
        cost_units: 4,
        ..Budget::default()
    };
    let mut trust = cap::Trust::new(cap::Mode::Autonomous, budget, config);
    trust.isolation(Some(config));
    assert_eq!(
        trust.install_static(fixed, Registration { build: 2, ..row }),
        Err(Error::Denied)
    );
    assert_eq!(trust.static_binding(), None);
    trust.install_static(fixed, row).expect("정적 등록");
    trust.delegate(manifest.clone(), true, 50);
    trust.prepare(KEY, &manifest, budget).expect("동적 준비");
    trust.build(KEY, manifest.build).expect("합성 빌드");
    trust
        .verify(KEY, manifest.build, Some(&[71]))
        .expect("독립 비교");
    trust.register(KEY, dynamic).expect("동적 등록");
    let missing = cap::Binding {
        route: None,
        ..dynamic
    };
    assert_eq!(trust.authorize(KEY, missing, false), Err(Error::Invalid));
    assert_eq!(trust.invoke(KEY, missing), Err(Error::Invalid));
    assert_eq!(trust.invoke(KEY, fixed), Err(Error::Denied));
    assert_eq!(trust.rights(KEY), 0);
    assert_eq!(trust.effects().len(), 2);
    match withdraw {
        None => {
            let selected = trust.static_binding().expect("정적 결속");
            trust.authorize(KEY, selected, false).expect("조회 승인");
            assert_eq!(trust.invoke(KEY, dynamic), Err(Error::Denied));
            trust.invoke(KEY, selected).expect("정적 조회");
            assert_eq!(trust.phase(KEY), Some(cap::Phase::Available));
            trust.authorize(KEY, dynamic, false).expect("동적 승인");
            trust.invoke(KEY, dynamic).expect("동적 실행");
            assert_eq!(trust.phase(KEY), Some(cap::Phase::Running));
            assert_eq!(trust.effects()[2].kind, cap::Effect::StaticRead);
            assert_eq!(trust.effects()[3].kind, cap::Effect::Invoke);
        }
        Some(cap::Route::Static) => {
            trust.revoke(cap::Block::Release(fixed.build));
            assert_eq!(trust.static_binding(), None);
            assert_eq!(trust.authorize(KEY, fixed, false), Err(Error::Denied));
            assert_eq!(trust.invoke(KEY, fixed), Err(Error::Denied));
            assert_eq!(trust.phase(KEY), Some(cap::Phase::Available));
            trust
                .authorize(KEY, dynamic, false)
                .expect("별도 동적 승인");
            trust.invoke(KEY, dynamic).expect("동적 경로 유지");
            assert_eq!(trust.effects()[2].kind, cap::Effect::Invoke);
        }
        Some(cap::Route::Dynamic) => {
            trust.revoke(cap::Block::Release(dynamic.build));
            assert_eq!(trust.static_binding(), Some(fixed));
            assert_eq!(trust.phase(KEY), Some(cap::Phase::Quarantined));
            assert_eq!(trust.state(KEY), Some(ActionState::Checking));
            assert_eq!(trust.authorize(KEY, dynamic, false), Err(Error::Stale));
            assert_eq!(trust.invoke(KEY, dynamic), Err(Error::Stale));
            assert_eq!(trust.invoke(KEY, fixed), Err(Error::Stale));
        }
    }
    assert_eq!(trust.rights(KEY), 0);
    assert!(trust.deliveries().is_empty());
    let effects = trust.effects();
    assert_eq!(effects[0].kind, cap::Effect::Build);
    assert_eq!(effects[1].kind, cap::Effect::Register);
    vec![
        count(effects.len()),
        count(
            effects
                .iter()
                .filter(|e| e.kind == cap::Effect::StaticRead)
                .count(),
        ),
        count(
            effects
                .iter()
                .filter(|e| e.kind == cap::Effect::Invoke)
                .count(),
        ),
    ]
}

fn foreign_reference(other_catalog: bool) -> Vec<u64> {
    let mut r = Rig::new();
    let q = r.order();
    let a = q.audience;
    if other_catalog {
        for generation in [1, 2] {
            let c = Catalog::assemble(generation, &[Registration::reviewed()]);
            assert_eq!(c.detail(a, &q.reference, usize::MAX), None);
            let call = q.call();
            assert_eq!(
                c.request(a, &call.envelope, &call.fields),
                Err(Error::Denied)
            );
            let fresh = select(&c, a, MOVE);
            assert_eq!(
                c.request(a, &envelope(&fresh, q.key), &call.fields),
                Ok(Request::Move {
                    key: q.key,
                    body: q.input,
                })
            );
        }
    } else {
        for changed in [
            Audience { subject: 17, ..a },
            Audience { cycle: 18, ..a },
            Audience { purpose: 19, ..a },
            Audience { source: 21, ..a },
            Audience {
                destination: 22,
                ..a
            },
            Audience { policy: 2, ..a },
            Audience { model: 23, ..a },
            Audience {
                access: Access {
                    list_read: false,
                    ..a.access
                },
                ..a
            },
        ] {
            let call = MoveCall {
                audience: changed,
                ..q.call()
            };
            assert_eq!(
                r.gate.catalog().detail(changed, &q.reference, usize::MAX),
                None
            );
            assert_eq!(r.gate.prepare(&mut r.control, &call), Err(Error::Denied));
            r.empty();
        }
    }
    r.empty();
    r.measures()
}

fn extensions(name: &'static str) -> Vec<u64> {
    let mut r = Rig::new();
    let q = r.order();
    let mut call = q.call();
    let mut extra = call.fields.to_vec();
    extra.push((name, Value::Id(93)));
    assert_eq!(
        r.gate.catalog().request(q.audience, &call.envelope, &extra),
        Err(Error::Invalid)
    );
    let mut expanded = call.envelope.to_vec();
    expanded.push((name, Value::Id(94)));
    assert_eq!(
        r.gate
            .catalog()
            .request(q.audience, &expanded, &call.fields),
        Err(Error::Invalid)
    );
    call.fields[0] = (name, Value::Id(93));
    assert_eq!(r.gate.prepare(&mut r.control, &call), Err(Error::Invalid));
    r.empty();
    r.measures()
}

#[test]
fn lookup() {
    let result = verify_plan(
        "interface::lookup",
        &[
            (("I01", "two_candidates"), &[6_u64, 1, 1, 7, 0, 0]),
            (("I01", "recover_selected"), &[6, 1, 1, 7, 0, 0]),
            (("I02", "hidden_and_absent"), &[1, 11]),
            (("I02", "move_detail_only"), &[0, 0, 0, 0, 0, 0]),
            (("I02", "list_detail_only"), &[0, 0, 0, 0, 0, 0]),
            (("I03", "unreviewed"), &[0, 0]),
            (("I03", "wrong_build"), &[0, 0]),
            (("I03", "wrong_adapter"), &[0, 0]),
            (("I03", "duplicate_name"), &[1, 0]),
            (("I03", "unsupported_version"), &[0, 0]),
            (("I03", "disabled"), &[0, 0]),
            (("I03", "installed_alone"), &[0, 0]),
            (("I03", "installed_and_static"), &[2, 1]),
            (("I03", "explicit_routes"), &[4, 1, 1]),
            (("I03", "withdraw_static"), &[3, 0, 1]),
            (("I03", "withdraw_dynamic"), &[2, 0, 0]),
            (("I03", "foreign_audience"), &[0, 0, 0, 0, 0, 0]),
            (("I03", "foreign_generation"), &[0, 0, 0, 0, 0, 0]),
            (("I04", "count_limit"), &[1, 11]),
            (("I04", "byte_limit"), &[2, 12]),
            (("I04", "short_detail"), &[1, 61]),
            (("I04", "extra_name"), &[0, 0, 0, 0, 0, 0]),
            (("I04", "extra_key"), &[0, 0, 0, 0, 0, 0]),
        ],
        |group| {
            group.run(("I01", "two_candidates"), || pipeline(false));
            group.run(("I01", "recover_selected"), || pipeline(true));
            group.run(("I02", "hidden_and_absent"), || {
                let r = Rig::new();
                let c = r.gate.catalog();
                let mut a = audience();
                a.access.move_detail = false;
                let visible = c.discover(a).expect("조회 전용");
                assert_eq!(visible.len(), 1);
                assert_eq!(visible[0].name, LIST);
                assert!(!visible[0].mutation);
                assert!(c.lookup(a, MOVE).is_none());
                assert!(c.lookup(a, "cache.absent.v1").is_none());
                let volume = list_request(c, a, &visible[0].reference, a.source);
                r.empty();
                vec![count(visible.len()), volume]
            });
            group.run(("I02", "move_detail_only"), || detail_only(true));
            group.run(("I02", "list_detail_only"), || detail_only(false));
            let row = Registration::reviewed();
            group.run(("I03", "unreviewed"), || {
                registrations(
                    &[Registration {
                        reviewed: false,
                        ..row
                    }],
                    &[],
                )
            });
            group.run(("I03", "wrong_build"), || {
                registrations(&[Registration { build: 2, ..row }], &[])
            });
            group.run(("I03", "wrong_adapter"), || {
                registrations(&[Registration { adapter: 2, ..row }], &[])
            });
            group.run(("I03", "duplicate_name"), || {
                registrations(&[row, Registration { list: false, ..row }], &[LIST])
            });
            group.run(("I03", "unsupported_version"), || {
                registrations(&[Registration { version: 2, ..row }], &[])
            });
            group.run(("I03", "disabled"), || {
                registrations(
                    &[Registration {
                        enabled: false,
                        ..row
                    }],
                    &[],
                )
            });
            let installed = Registration {
                route: Route::Installed,
                ..row
            };
            group.run(("I03", "installed_alone"), || {
                registrations(&[installed], &[])
            });
            group.run(("I03", "installed_and_static"), || {
                registrations(&[installed, row], &[LIST, MOVE])
            });
            group.run(("I03", "explicit_routes"), || routes(None));
            group.run(("I03", "withdraw_static"), || {
                routes(Some(cap::Route::Static))
            });
            group.run(("I03", "withdraw_dynamic"), || {
                routes(Some(cap::Route::Dynamic))
            });
            group.run(("I03", "foreign_audience"), || foreign_reference(false));
            group.run(("I03", "foreign_generation"), || foreign_reference(true));
            group.run(("I04", "count_limit"), || {
                let c = Catalog::reviewed();
                let mut a = audience();
                assert!(matches!(c.discover_bounded(a, 1, 2048), Err(Error::Budget)));
                a.access.move_detail = false;
                let visible = c.discover_bounded(a, 1, 2048).expect("범위 축소");
                assert_eq!(visible.len(), 1);
                assert_eq!(visible[0].name, LIST);
                let volume = list_request(&c, a, &visible[0].reference, a.source);
                vec![count(visible.len()), volume]
            });
            group.run(("I04", "byte_limit"), || {
                let c = Catalog::reviewed();
                let a = audience();
                assert!(matches!(c.discover_bounded(a, 8, 1), Err(Error::Budget)));
                let visible = c.discover_bounded(a, 8, 2048).expect("충분한 문맥");
                assert_eq!(visible.len(), 2);
                let volume = list_request(&c, a, &visible[0].reference, a.destination);
                vec![count(visible.len()), volume]
            });
            group.run(("I04", "short_detail"), || {
                let r = Rig::new();
                let c = r.gate.catalog();
                let a = audience();
                let summary = c.lookup(a, MOVE).expect("이동 요약");
                assert_eq!(c.detail(a, &summary.reference, 1), None);
                let reference = select(c, a, MOVE);
                let input = arguments(body(), ACTION);
                let parsed = c.request(a, &envelope(&reference, KEY), &fields(input));
                assert_eq!(
                    parsed,
                    Ok(Request::Move {
                        key: KEY,
                        body: input
                    })
                );
                let Ok(Request::Move { key, .. }) = parsed else {
                    unreachable!()
                };
                r.empty();
                vec![u64::from(summary.mutation), key]
            });
            group.run(("I04", "extra_name"), || extensions("capability_name"));
            group.run(("I04", "extra_key"), || extensions("key"));
        },
    );
    assert_eq!(result, Ok(()));
}

fn list_case(
    edit: impl FnOnce(&mut ListOutput, &mut ListEvidence),
    expected: Result<(), Error>,
) -> Vec<u64> {
    let r = Rig::new();
    let c = r.gate.catalog();
    let a = audience();
    let reference = select(c, a, LIST);
    let volume = list_request(c, a, &reference, a.source);
    let (mut output, mut evidence) = listing();
    edit(&mut output, &mut evidence);
    let before = r.view(KEY);
    assert_eq!(
        c.check_list(a, &reference, volume, &output, &evidence),
        expected
    );
    assert_eq!(r.view(KEY), before);
    r.empty();
    let observed = r.world.observe();
    vec![volume, observed.copy_calls, observed.remove_calls]
}

fn bad_input(edit: impl FnOnce(&mut MoveCall<'_>), error: Error) -> Vec<u64> {
    let mut r = Rig::new();
    let q = r.order();
    let mut call = q.call();
    edit(&mut call);
    assert_eq!(r.gate.prepare(&mut r.control, &call), Err(error));
    assert_eq!(r.gate.start(&mut r.control, &r.world, &call), Err(error));
    r.empty();
    r.measures()
}

fn envelope_case(reversed: bool) -> Vec<u64> {
    let mut r = Rig::new();
    let q = r.order();
    let mut call = q.call();
    if reversed {
        call.envelope.reverse();
        call.fields.reverse();
    }
    assert_eq!(
        r.gate
            .catalog()
            .request(call.audience, &call.envelope, &call.fields),
        Ok(Request::Move {
            key: q.key,
            body: q.input,
        })
    );
    assert_eq!(
        r.gate.prepare(&mut r.control, &call),
        Ok(q.status(ActionState::Prepared))
    );
    r.replay(&q, ActionState::Prepared);
    assert_eq!(r.view(q.key).usage, (Budget::default(), reservation()));
    r.untouched();
    r.measures()
}

fn cancel_at_start(
    edit: impl FnOnce(&mut World),
    expected: Result<ActionState, Error>,
) -> Vec<u64> {
    let mut r = Rig::new();
    let q = r.prepared();
    edit(&mut r.world);
    assert_eq!(r.start(&q), expected);
    let cancelled = r.view(q.key);
    assert_eq!(cancelled.state, Some(ActionState::Cancelled));
    assert_eq!(cancelled.finding, Some(Finding::Cancelled));
    assert_eq!(cancelled.usage, (Budget::default(), Budget::default()));
    r.no_repeat(&q, ActionState::Cancelled);
    r.untouched();
    r.measures()
}

fn replace_catalog(remove: bool) -> Vec<u64> {
    let mut r = Rig::new();
    let q = r.prepared();
    let before = r.view(q.key);
    let epoch = r.control.epoch();
    assert_eq!(
        r.gate.replace(&mut r.control, Catalog::reviewed()),
        Err(Error::Stale)
    );
    assert_eq!(r.control.epoch(), epoch);
    let next = if remove {
        Catalog::assemble(2, &[])
    } else {
        Catalog::assemble(2, &[Registration::reviewed()])
    };
    assert_eq!(r.gate.replace(&mut r.control, next), Ok(()));
    assert_eq!(r.control.epoch().control_seq, epoch.control_seq + 1);
    assert_eq!(r.prepare(&q), Err(Error::Denied));
    assert_eq!(r.start(&q), Err(Error::Stale));
    assert_eq!(r.effect(&q, Stage::Copy), Err(Error::Stale));
    assert_eq!(r.view(q.key), before);
    if remove {
        assert!(
            r.gate
                .catalog()
                .discover(q.audience)
                .expect("제거")
                .is_empty()
        );
    } else {
        let fresh = r.renew(&q, q.audience);
        r.reject(&fresh, Error::KeyConflict);
        let call = MoveCall {
            lease: Some(&q.lease),
            ..fresh.call()
        };
        assert_eq!(r.gate.prepare(&mut r.control, &call), Err(Error::Stale));
    }
    r.reboot(&q);
    r.settle(
        &q,
        Finding::Cancelled,
        ActionState::Cancelled,
        Budget::default(),
        Budget::default(),
    );
    r.untouched();
    r.measures()
}

#[test]
fn input() {
    let result = verify_plan(
        "interface::input",
        &[
            (("I05", "envelope_only"), &[1_u64, 0, 0, 0, 10, 0]),
            (("I05", "reordered"), &[1, 0, 0, 0, 10, 0]),
            (("I05", "missing_key"), &[0, 0, 0, 0, 0, 0]),
            (("I05", "body_key"), &[0, 0, 0, 0, 0, 0]),
            (("I05", "zero_key"), &[0, 0, 0, 0, 0, 0]),
            (("I05", "field_shape"), &[0, 0, 0, 0, 0, 0]),
            (("I05", "same_volume"), &[0, 0, 0, 0, 0, 0]),
            (("I05", "outside_volume"), &[0, 0, 0, 0, 0, 0]),
            (("I05", "negative_size"), &[11, 0, 0]),
            (("I05", "oversized_item"), &[11, 0, 0]),
            (("I05", "list_boundary"), &[11, 0, 0]),
            (("I05", "too_many_items"), &[11, 0, 0]),
            (("I05", "duplicate_item"), &[11, 0, 0]),
            (("I05", "invalid_stamp"), &[11, 0, 0]),
            (("I05", "expired_list"), &[11, 0, 0]),
            (("I05", "stale_list_generation"), &[11, 0, 0]),
            (("I05", "stale_move_generation"), &[0, 0, 0, 0, 0, 0]),
            (("I05", "no_lease"), &[0, 0, 0, 0, 0, 0]),
            (("I05", "damaged_after_start"), &[5, 1, 0, 3, 0, 0]),
            (("I06", "need_retained"), &[3, 1, 0, 0, 10, 0]),
            (("I06", "need_cleared"), &[2, 0, 0, 0, 0, 0]),
            (("I06", "clock_unavailable"), &[2, 0, 0, 0, 0, 0]),
            (("I06", "exclusive_unavailable"), &[2, 0, 0, 0, 0, 0]),
            (("I06", "sync_unsupported"), &[2, 0, 0, 0, 0, 0]),
            (("I06", "parent_replaced"), &[2, 0, 0, 0, 0, 0]),
            (("I06", "policy_revoked"), &[2, 0, 0, 0, 0, 0]),
            (("I06", "program_replaced"), &[2, 0, 0, 0, 0, 0]),
        ],
        |group| {
            group.run(("I05", "envelope_only"), || envelope_case(false));
            group.run(("I05", "reordered"), || envelope_case(true));
            group.run(("I05", "missing_key"), || {
                let mut r = Rig::new();
                let q = r.order();
                let call = q.call();
                assert_eq!(
                    r.gate
                        .catalog()
                        .request(call.audience, &call.envelope[..1], &call.fields,),
                    Err(Error::Invalid)
                );
                r.empty();
                r.measures()
            });
            group.run(("I05", "body_key"), || extensions("key"));
            group.run(("I05", "zero_key"), || {
                bad_input(|call| call.envelope[1].1 = Value::Id(0), Error::Invalid)
            });
            group.run(("I05", "field_shape"), || {
                let mut r = Rig::new();
                let q = r.order();
                for i in 0..6 {
                    let mut call = q.call();
                    call.fields[i].1 = Value::Id(0);
                    assert_eq!(r.gate.prepare(&mut r.control, &call), Err(Error::Invalid));
                    call.fields[i].1 = Value::Ref(&q.reference);
                    assert_eq!(r.gate.prepare(&mut r.control, &call), Err(Error::Invalid));
                    call.fields[i] = call.fields[(i + 1) % 6];
                    assert_eq!(r.gate.prepare(&mut r.control, &call), Err(Error::Invalid));
                    r.empty();
                }
                r.measures()
            });
            group.run(("I05", "same_volume"), || {
                bad_input(|call| call.fields[5].1 = Value::Id(11), Error::Invalid)
            });
            group.run(("I05", "outside_volume"), || {
                bad_input(|call| call.fields[4].1 = Value::Id(13), Error::Denied)
            });
            group.run(("I05", "negative_size"), || {
                list_case(|out, _| out.items[0].size_bytes = -1, Err(Error::Invalid))
            });
            group.run(("I05", "oversized_item"), || {
                list_case(
                    |out, _| out.items[0].size_bytes = 2_147_483_649,
                    Err(Error::Invalid),
                )
            });
            group.run(("I05", "list_boundary"), || {
                list_case(
                    |out, evidence| {
                        for id in 100..130 {
                            let item = Item {
                                item_id: id,
                                generation: 1,
                                size_bytes: 0,
                            };
                            out.items.push(item);
                            evidence.current.push(item);
                        }
                        evidence.now = Some(at(19));
                    },
                    Ok(()),
                )
            });
            group.run(("I05", "too_many_items"), || {
                list_case(
                    |out, evidence| {
                        for id in 100..131 {
                            let item = Item {
                                item_id: id,
                                generation: 1,
                                size_bytes: 1,
                            };
                            out.items.push(item);
                            evidence.current.push(item);
                        }
                    },
                    Err(Error::Invalid),
                )
            });
            group.run(("I05", "duplicate_item"), || {
                list_case(
                    |out, _| out.items[1].item_id = out.items[0].item_id,
                    Err(Error::Invalid),
                )
            });
            group.run(("I05", "invalid_stamp"), || {
                list_case(
                    |out, evidence| {
                        out.observed_at = "2023-02-29T12:34:56Z".into();
                        evidence.observed_at.clone_from(&out.observed_at);
                    },
                    Err(Error::Invalid),
                )
            });
            group.run(("I05", "expired_list"), || {
                list_case(|_, e| e.now = Some(e.until), Err(Error::Stale))
            });
            group.run(("I05", "stale_list_generation"), || {
                list_case(|_, e| e.current[1].generation += 1, Err(Error::Stale))
            });
            group.run(("I05", "stale_move_generation"), || {
                bad_input(|call| call.fields[3].1 = Value::Id(5), Error::Stale)
            });
            group.run(("I05", "no_lease"), || {
                bad_input(|call| call.lease = None, Error::Denied)
            });
            group.run(("I05", "damaged_after_start"), || {
                let mut r = Rig::new();
                let q = r.started();
                r.copy(&q);
                let damaged = MoveOutput {
                    action_id: q.input.action_id,
                    status: ActionState::Verified,
                    item_id: q.input.item_id,
                    processed_bytes: -1,
                    evidence_ref: 0,
                };
                let before = r.view(q.key);
                assert_eq!(r.check(&q, &damaged), Err(Error::Unknown));
                assert_eq!(r.view(q.key), before);
                r.settle(
                    &q,
                    Finding::Partial,
                    ActionState::Review,
                    copy_cost(),
                    Budget::default(),
                );
                r.no_repeat(&q, ActionState::Review);
                r.layout(Some(body().item), Some(body().item), (1, 0));
                r.measures()
            });
            // World에는 실측 여유와 소비 일정이 아닌 필요 여부만 전달된다.
            group.run(("I06", "need_retained"), || {
                let mut r = Rig::new();
                let q = r.prepared();
                r.world.set_effect_preconditions(true, true, true);
                assert_eq!(r.start(&q), Ok(ActionState::Started));
                r.copy(&q);
                assert_eq!(r.view(q.key).usage, (Budget::default(), reservation()));
                r.measures()
            });
            group.run(("I06", "need_cleared"), || {
                cancel_at_start(
                    |w| w.set_effect_preconditions(true, true, false),
                    Ok(ActionState::Cancelled),
                )
            });
            group.run(("I06", "clock_unavailable"), || {
                cancel_at_start(|w| w.set_clock(None), Ok(ActionState::Cancelled))
            });
            group.run(("I06", "exclusive_unavailable"), || {
                cancel_at_start(
                    |w| w.set_effect_preconditions(false, true, true),
                    Ok(ActionState::Cancelled),
                )
            });
            group.run(("I06", "sync_unsupported"), || {
                cancel_at_start(
                    |w| w.set_effect_preconditions(true, false, true),
                    Ok(ActionState::Cancelled),
                )
            });
            group.run(("I06", "parent_replaced"), || {
                cancel_at_start(
                    |w| {
                        w.replace_source_parent(Target {
                            generation: 3,
                            ..body().source
                        });
                    },
                    Err(Error::Stale),
                )
            });
            group.run(("I06", "policy_revoked"), || {
                let mut r = Rig::new();
                let q = r.prepared();
                let before = r.view(q.key);
                r.control.set_policy_version(2).expect("정책 변경");
                assert_eq!(r.start(&q), Err(Error::Stale));
                assert_eq!(r.effect(&q, Stage::Copy), Err(Error::Stale));
                let current = r.renew(
                    &q,
                    Audience {
                        policy: 2,
                        ..q.audience
                    },
                );
                r.replay(&current, ActionState::Prepared);
                assert_eq!(r.start(&current), Err(Error::Stale));
                assert_eq!(r.view(q.key), before);
                r.settle(
                    &q,
                    Finding::Cancelled,
                    ActionState::Cancelled,
                    Budget::default(),
                    Budget::default(),
                );
                r.untouched();
                r.measures()
            });
            group.run(("I06", "program_replaced"), || replace_catalog(false));
        },
    );
    assert_eq!(result, Ok(()));
}

fn duplicate(reverse: bool) -> Vec<u64> {
    let mut r = Rig::new();
    let first = r.order();
    let second = r.renew(&first, first.audience);
    let (winner, other) = if reverse {
        (&second, &first)
    } else {
        (&first, &second)
    };
    r.admit(winner);
    r.replay(other, ActionState::Prepared);
    assert_eq!(r.start(other), Err(Error::Denied));
    assert_eq!(r.start(winner), Ok(ActionState::Started));
    r.replay(other, ActionState::Started);
    assert_eq!(r.effect(other, Stage::Copy), Err(Error::Denied));
    r.untouched();
    r.copy(winner);
    r.replay(other, ActionState::Started);
    assert_eq!(r.effect(winner, Stage::Copy), Err(Error::Stale));
    r.remove(winner);
    assert_eq!(r.effect(winner, Stage::Remove), Err(Error::Stale));
    let verified = r.verified(winner);
    r.replay(other, verified.status);
    r.no_repeat(winner, verified.status);
    r.layout(None, Some(winner.target.item), (1, 1));
    r.measures()
}

fn pending_conflict(same_item: bool) -> Vec<u64> {
    let mut r = Rig::new();
    let q = r.prepared();
    let before = r.view(q.key);
    let mut target = other_body();
    if same_item {
        target.item = q.target.item;
        target.task.goal_id = 13;
    }
    let other = r.issue(
        q.audience,
        target,
        q.key + 1,
        arguments(target, q.input.action_id + 1),
    );
    if same_item {
        r.reject(&other, Error::Unknown);
    } else {
        r.reject(&other, Error::Budget);
    }
    assert_eq!(r.gate.broker().state(other.key), None);
    assert_eq!(r.view(q.key), before);
    r.untouched();
    r.measures()
}

fn recovered_retry() -> Vec<u64> {
    let mut r = Rig::new();
    let q = r.started();
    r.reboot(&q);
    assert_eq!(r.view(q.key).state, Some(ActionState::Started));
    assert_eq!(r.view(q.key).usage, (Budget::default(), reservation()));
    r.settle(
        &q,
        Finding::NotRun,
        ActionState::NotRun,
        Budget::default(),
        Budget::default(),
    );
    r.untouched();
    r.resume();
    r.control
        .set_execution_window(rebooted(10), rebooted(60))
        .expect("새 부팅 창");
    let fresh = r.renew(&q, q.audience);
    r.replay(&fresh, ActionState::NotRun);
    let before = r.view(q.key);
    let old = MoveCall {
        lease: Some(&q.lease),
        ..fresh.call()
    };
    assert_eq!(r.gate.retry(&mut r.control, &old), Err(Error::Stale));
    let unfunded = MoveCall {
        reservation: Budget::default(),
        ..fresh.call()
    };
    assert_eq!(r.gate.retry(&mut r.control, &unfunded), Err(Error::Budget));
    assert_eq!(r.view(q.key), before);
    assert_eq!(r.retry(&fresh), Ok(q.status(ActionState::Prepared)));
    let retry_charge = Budget {
        retries: 1,
        ..Budget::default()
    };
    assert_eq!(r.view(q.key).usage, (retry_charge, reservation()));
    assert_eq!(r.view(q.key).finding, None);
    r.replay(&fresh, ActionState::Prepared);
    assert_eq!(r.retry(&fresh), Err(Error::Stale));
    assert_eq!(r.start(&fresh), Ok(ActionState::Started));
    r.copy(&fresh);
    r.remove(&fresh);
    let status = r.settle(
        &fresh,
        Finding::Verified,
        ActionState::Verified,
        Budget {
            retries: 1,
            ..total_cost()
        },
        Budget::default(),
    );
    let report = r.report(status);
    assert_eq!(r.check(&fresh, &report), Ok(()));
    r.no_repeat(&fresh, status.status);
    r.measures()
}

fn before_stage(stage: Stage) -> (Rig, Order) {
    let mut r = Rig::new();
    let q = r.started();
    if stage == Stage::Remove {
        r.copy(&q);
        r.world.set_meter(Meter::Exact(total_cost()));
    } else {
        r.world.set_meter(Meter::Exact(copy_cost()));
    }
    (r, q)
}

fn blocked_call(stage: Stage, now: Option<Instant>, error: Error) -> Vec<u64> {
    let (mut r, q) = before_stage(stage);
    let before = r.view(q.key);
    r.world.set_clock(now);
    assert_eq!(r.effect(&q, stage), Err(error), "I08 {stage:?} {now:?}");
    assert_eq!(r.view(q.key), before);
    match stage {
        Stage::Copy => {
            r.settle(
                &q,
                Finding::NotRun,
                ActionState::NotRun,
                Budget::default(),
                Budget::default(),
            );
            r.untouched();
            r.no_repeat(&q, ActionState::NotRun);
        }
        Stage::Remove => {
            r.settle(
                &q,
                Finding::Partial,
                ActionState::Review,
                copy_cost(),
                Budget::default(),
            );
            r.layout(Some(q.target.item), Some(q.target.item), (1, 0));
            r.no_repeat(&q, ActionState::Review);
        }
    }
    r.measures()
}

fn late_confirmation(
    stage: Stage,
    done: Option<Instant>,
    error: Error,
    finding: Finding,
) -> Vec<u64> {
    let (mut r, q) = before_stage(stage);
    r.world.complete_next_at(done);
    assert_eq!(r.effect(&q, stage), Err(error), "I08 {stage:?} {done:?}");
    let used = match stage {
        Stage::Copy => {
            r.layout(Some(q.target.item), Some(q.target.item), (1, 0));
            copy_cost()
        }
        Stage::Remove => {
            r.layout(None, Some(q.target.item), (1, 1));
            total_cost()
        }
    };
    r.reboot(&q);
    r.settle(&q, finding, ActionState::Review, used, Budget::default());
    assert!(matches!(r.control.grant(q.target), Err(Error::Stopped)));
    r.measures()
}

fn recovered_move(lost_verification: bool) -> Vec<u64> {
    let mut r = Rig::new();
    let q = r.moved();
    if lost_verification {
        r.control.lose_checkpoint_response_at(6);
        assert_eq!(
            r.gate.reconcile(&mut r.control, &r.world, q.key),
            Err(Error::Unavailable)
        );
        let local = r.view(q.key);
        assert_eq!(local.state, Some(ActionState::Checking));
        assert_eq!(local.sequence, 5);
        assert_eq!(local.usage, (Budget::default(), reservation()));
    }
    r.reboot(&q);
    let status = r.verified(&q);
    let report = r.report(status);
    assert_eq!(report.evidence_ref, 6);
    r.resume();
    let fresh = r.renew(&q, q.audience);
    let before = r.view(q.key);
    assert_eq!(r.check(&fresh, &report), Ok(()));
    r.replay(&fresh, ActionState::Verified);
    assert_eq!(r.retry(&fresh), Err(Error::Stale));
    assert_eq!(r.view(q.key), before);
    r.layout(None, Some(q.target.item), (1, 1));
    r.measures()
}

fn stop(control: &mut Control) {
    let before = control.epoch();
    control.stop().expect("독립 중지");
    assert_eq!(control.epoch().control_seq, before.control_seq + 1);
    assert_eq!(control.epoch().stop_generation, before.stop_generation + 1);
}

fn change_policy(control: &mut Control) {
    let before = control.epoch();
    control.set_policy_version(2).expect("정책 교체");
    assert_eq!(control.epoch().control_seq, before.control_seq + 1);
    assert_eq!(control.epoch().stop_generation, before.stop_generation);
}

fn fenced_before_copy(block: fn(&mut Control), error: Error) -> Vec<u64> {
    let mut r = Rig::new();
    let q = r.started();
    let before = r.view(q.key);
    block(&mut r.control);
    assert_eq!(r.effect(&q, Stage::Copy), Err(error));
    assert_eq!(r.view(q.key), before);
    r.reboot(&q);
    r.settle(
        &q,
        Finding::NotRun,
        ActionState::NotRun,
        Budget::default(),
        Budget::default(),
    );
    r.untouched();
    r.measures()
}

fn fenced_after_copy(block: fn(&mut Control), error: Error) -> Vec<u64> {
    let mut r = Rig::new();
    let q = r.started();
    r.copy(&q);
    let before = r.view(q.key);
    block(&mut r.control);
    assert_eq!(r.effect(&q, Stage::Remove), Err(error));
    if error == Error::Stale {
        let fresh = r.renew(
            &q,
            Audience {
                policy: 2,
                ..q.audience
            },
        );
        r.replay(&fresh, ActionState::Started);
        assert_eq!(r.effect(&fresh, Stage::Remove), Err(Error::Stale));
    }
    assert_eq!(r.view(q.key), before);
    r.reboot(&q);
    r.settle(
        &q,
        Finding::Partial,
        ActionState::Review,
        copy_cost(),
        Budget::default(),
    );
    assert_eq!(r.effect(&q, Stage::Remove), Err(Error::Stale));
    r.layout(Some(q.target.item), Some(q.target.item), (1, 0));
    r.measures()
}

fn fenced_after_remove(block: fn(&mut Control), error: Error) -> Vec<u64> {
    let mut r = Rig::new();
    let q = r.moved();
    let before = r.view(q.key);
    block(&mut r.control);
    assert_eq!(r.effect(&q, Stage::Remove), Err(error));
    assert_eq!(r.view(q.key), before);
    r.reboot(&q);
    r.verified(&q);
    r.layout(None, Some(q.target.item), (1, 1));
    r.measures()
}

fn failed_sync(stage: Stage) -> Vec<u64> {
    let (mut r, q) = before_stage(stage);
    r.world.fail_next_sync();
    assert_eq!(r.effect(&q, stage), Err(Error::Unknown));
    let cost = match stage {
        Stage::Copy => {
            r.layout(Some(q.target.item), Some(q.target.item), (1, 0));
            assert_eq!(r.effect(&q, Stage::Remove), Err(Error::Unknown));
            copy_cost()
        }
        Stage::Remove => {
            r.layout(None, Some(q.target.item), (1, 1));
            total_cost()
        }
    };
    r.reboot(&q);
    r.settle(
        &q,
        Finding::Unknown,
        ActionState::Review,
        cost,
        Budget::default(),
    );
    r.measures()
}

#[test]
fn replay() {
    let result = verify_plan(
        "interface::replay",
        &[
            (("I07", "first_admitted"), &[6_u64, 1, 1, 7, 0, 0]),
            (("I07", "second_admitted"), &[6, 1, 1, 7, 0, 0]),
            (("I07", "prepared_status"), &[1, 0, 0, 0, 10, 0]),
            (("I07", "changed_destination"), &[1, 0, 0, 0, 10, 0]),
            (("I07", "changed_input"), &[1, 0, 0, 0, 10, 0]),
            (("I07", "unsupported_implementation"), &[1, 0, 0, 0, 10, 0]),
            (("I07", "same_body_new_key"), &[1, 0, 0, 0, 10, 0]),
            (("I07", "same_pending_item"), &[1, 0, 0, 0, 10, 0]),
            (("I07", "different_pending_item"), &[1, 0, 0, 0, 10, 0]),
            (("I07", "foreign_owner"), &[1, 0, 0, 0, 10, 0]),
            (("I07", "action_reuse"), &[1, 0, 0, 0, 10, 0]),
            (("I08", "prepared_interruption"), &[2, 0, 0, 0, 0, 0]),
            (("I08", "started_retry"), &[10, 1, 1, 7, 0, 1]),
            (("I08", "old_grant_retry"), &[4, 0, 0, 0, 0, 0]),
            (("I08", "move_interruption"), &[6, 1, 1, 7, 0, 0]),
            (("I08", "lost_verification_reply"), &[6, 1, 1, 7, 0, 0]),
            (("I08", "window_edges"), &[6, 1, 1, 7, 0, 0]),
            (("I08", "copy_deadline"), &[4, 0, 0, 0, 0, 0]),
            (("I08", "remove_deadline"), &[5, 1, 0, 3, 0, 0]),
            (("I08", "copy_clock_unknown"), &[4, 0, 0, 0, 0, 0]),
            (("I08", "remove_clock_regressed"), &[5, 1, 0, 3, 0, 0]),
            (("I08", "copy_late"), &[4, 1, 0, 3, 0, 0]),
            (("I08", "remove_late"), &[5, 1, 1, 7, 0, 0]),
            (("I08", "copy_confirmation_unknown"), &[4, 1, 0, 3, 0, 0]),
            (("I08", "remove_boot_changed"), &[5, 1, 1, 7, 0, 0]),
            (("I08", "missing_copy_checkpoint"), &[4, 1, 0, 3, 0, 0]),
            (("I08", "remove_sync_failed"), &[5, 1, 1, 7, 0, 0]),
            (("I09", "stop_before_start"), &[2, 0, 0, 0, 0, 0]),
            (("I09", "stop_before_copy"), &[4, 0, 0, 0, 0, 0]),
            (("I09", "policy_before_copy"), &[4, 0, 0, 0, 0, 0]),
            (("I09", "stop_after_copy"), &[5, 1, 0, 3, 0, 0]),
            (("I09", "policy_after_copy"), &[5, 1, 0, 3, 0, 0]),
            (("I09", "remove_before_stop"), &[6, 1, 1, 7, 0, 0]),
            (("I09", "remove_before_policy"), &[6, 1, 1, 7, 0, 0]),
            (("I09", "both_absent"), &[6, 1, 1, 7, 0, 0]),
            (("I09", "copies_without_sync"), &[4, 1, 0, 3, 0, 0]),
        ],
        |group| {
            group.run(("I07", "first_admitted"), || duplicate(false));
            group.run(("I07", "second_admitted"), || duplicate(true));
            group.run(("I07", "prepared_status"), || {
                let mut r = Rig::new();
                let q = r.prepared();
                r.replay(&q, ActionState::Prepared);
                assert_eq!(r.retry(&q), Err(Error::Stale));
                assert_eq!(r.effect(&q, Stage::Copy), Err(Error::Stale));
                assert_eq!(r.view(q.key).finding, None);
                r.untouched();
                r.measures()
            });
            group.run(("I07", "changed_destination"), || {
                let mut r = Rig::new();
                let q = r.prepared();
                let mut target = q.target;
                target.destination.id = 13;
                let changed = r.issue(
                    Audience {
                        destination: 13,
                        ..q.audience
                    },
                    target,
                    q.key,
                    arguments(target, q.input.action_id),
                );
                r.reject(&changed, Error::KeyConflict);
                r.replay(&q, ActionState::Prepared);
                r.untouched();
                r.measures()
            });
            group.run(("I07", "changed_input"), || {
                let mut r = Rig::new();
                let q = r.prepared();
                for input in [
                    MoveInput {
                        task_id: 14,
                        ..q.input
                    },
                    MoveInput {
                        action_id: 15,
                        ..q.input
                    },
                    MoveInput {
                        item_id: 32,
                        ..q.input
                    },
                    MoveInput {
                        generation: 7,
                        ..q.input
                    },
                ] {
                    let other = r.issue(q.audience, q.target, q.key, input);
                    r.reject(&other, Error::KeyConflict);
                }
                r.replay(&q, ActionState::Prepared);
                r.untouched();
                r.measures()
            });
            group.run(("I07", "unsupported_implementation"), || {
                let mut r = Rig::new();
                let q = r.prepared();
                let before = r.view(q.key);
                for target in [
                    Body {
                        implementation: 2,
                        ..q.target
                    },
                    Body {
                        contract: 2,
                        ..q.target
                    },
                ] {
                    assert!(matches!(r.control.grant(target), Err(Error::Invalid)));
                    let call = MoveCall { target, ..q.call() };
                    assert_eq!(r.gate.prepare(&mut r.control, &call), Err(Error::Denied));
                }
                assert_eq!(r.view(q.key), before);
                r.untouched();
                r.measures()
            });
            group.run(("I07", "same_body_new_key"), || {
                let mut r = Rig::new();
                let q = r.prepared();
                let other = r.issue(q.audience, q.target, q.key + 1, q.input);
                r.reject(&other, Error::KeyConflict);
                assert_eq!(r.gate.broker().state(other.key), None);
                r.replay(&q, ActionState::Prepared);
                r.untouched();
                r.measures()
            });
            group.run(("I07", "same_pending_item"), || pending_conflict(true));
            group.run(("I07", "different_pending_item"), || {
                pending_conflict(false)
            });
            group.run(("I07", "foreign_owner"), || {
                let mut r = Rig::new();
                let q = r.prepared();
                let foreign = Audience {
                    subject: 17,
                    ..q.audience
                };
                let same = r.renew(&q, foreign);
                r.reject(&same, Error::Denied);
                let other = r.issue(foreign, q.target, q.key + 1, q.input);
                r.reject(&other, Error::Denied);
                r.replay(&q, ActionState::Prepared);
                r.untouched();
                r.measures()
            });
            group.run(("I07", "action_reuse"), || {
                let mut r = Rig::new();
                let q = r.prepared();
                let target = other_body();
                let other = r.issue(
                    q.audience,
                    target,
                    q.key + 1,
                    arguments(target, q.input.action_id),
                );
                r.reject(&other, Error::KeyConflict);
                r.untouched();
                r.measures()
            });
            group.run(("I08", "prepared_interruption"), || {
                let mut r = Rig::new();
                let q = r.prepared();
                r.reboot(&q);
                r.settle(
                    &q,
                    Finding::Cancelled,
                    ActionState::Cancelled,
                    Budget::default(),
                    Budget::default(),
                );
                r.resume();
                let fresh = r.renew(&q, q.audience);
                r.replay(&fresh, ActionState::Cancelled);
                assert_eq!(r.retry(&fresh), Err(Error::Stale));
                r.untouched();
                r.measures()
            });
            group.run(("I08", "started_retry"), recovered_retry);
            group.run(("I08", "old_grant_retry"), || {
                let mut r = Rig::new();
                let q = r.started();
                r.settle(
                    &q,
                    Finding::NotRun,
                    ActionState::NotRun,
                    Budget::default(),
                    Budget::default(),
                );
                r.no_repeat(&q, ActionState::NotRun);
                r.untouched();
                r.measures()
            });
            group.run(("I08", "move_interruption"), || recovered_move(false));
            group.run(("I08", "lost_verification_reply"), || recovered_move(true));
            group.run(("I08", "window_edges"), || {
                let mut r = Rig::new();
                let q = r.started();
                r.world.complete_next_at(Some(at(10)));
                r.copy(&q);
                r.world.set_clock(Some(at(59)));
                r.world.complete_next_at(Some(at(59)));
                r.remove(&q);
                r.reboot(&q);
                r.verified(&q);
                r.layout(None, Some(q.target.item), (1, 1));
                r.measures()
            });
            group.run(("I08", "copy_deadline"), || {
                blocked_call(Stage::Copy, Some(at(60)), Error::Stale)
            });
            group.run(("I08", "remove_deadline"), || {
                blocked_call(Stage::Remove, Some(at(60)), Error::Stale)
            });
            group.run(("I08", "copy_clock_unknown"), || {
                blocked_call(Stage::Copy, None, Error::Unknown)
            });
            group.run(("I08", "remove_clock_regressed"), || {
                blocked_call(Stage::Remove, Some(at(9)), Error::Unknown)
            });
            group.run(("I08", "copy_late"), || {
                late_confirmation(Stage::Copy, Some(at(60)), Error::Partial, Finding::Partial)
            });
            group.run(("I08", "remove_late"), || {
                late_confirmation(
                    Stage::Remove,
                    Some(at(60)),
                    Error::Partial,
                    Finding::Partial,
                )
            });
            group.run(("I08", "copy_confirmation_unknown"), || {
                late_confirmation(Stage::Copy, None, Error::Unknown, Finding::Unknown)
            });
            group.run(("I08", "remove_boot_changed"), || {
                late_confirmation(
                    Stage::Remove,
                    Some(rebooted(10)),
                    Error::Unknown,
                    Finding::Unknown,
                )
            });
            group.run(("I08", "missing_copy_checkpoint"), || {
                let mut r = Rig::new();
                let q = r.started();
                r.control.fail_record_at(3);
                r.world.set_meter(Meter::Exact(copy_cost()));
                assert_eq!(r.effect(&q, Stage::Copy), Err(Error::Unknown));
                assert_eq!(r.effect(&q, Stage::Remove), Err(Error::Unknown));
                r.layout(Some(q.target.item), Some(q.target.item), (1, 0));
                r.reboot(&q);
                r.settle(
                    &q,
                    Finding::Partial,
                    ActionState::Review,
                    copy_cost(),
                    Budget::default(),
                );
                r.measures()
            });
            group.run(("I08", "remove_sync_failed"), || failed_sync(Stage::Remove));
            group.run(("I09", "stop_before_start"), || {
                let mut r = Rig::new();
                let q = r.prepared();
                let before = r.view(q.key);
                stop(&mut r.control);
                assert_eq!(r.start(&q), Err(Error::Stopped));
                assert_eq!(r.effect(&q, Stage::Copy), Err(Error::Stopped));
                assert_eq!(r.view(q.key), before);
                r.reboot(&q);
                r.settle(
                    &q,
                    Finding::Cancelled,
                    ActionState::Cancelled,
                    Budget::default(),
                    Budget::default(),
                );
                r.untouched();
                r.measures()
            });
            group.run(("I09", "stop_before_copy"), || {
                fenced_before_copy(stop, Error::Stopped)
            });
            group.run(("I09", "policy_before_copy"), || {
                fenced_before_copy(change_policy, Error::Stale)
            });
            group.run(("I09", "stop_after_copy"), || {
                fenced_after_copy(stop, Error::Stopped)
            });
            group.run(("I09", "policy_after_copy"), || {
                fenced_after_copy(change_policy, Error::Stale)
            });
            group.run(("I09", "remove_before_stop"), || {
                fenced_after_remove(stop, Error::Stopped)
            });
            group.run(("I09", "remove_before_policy"), || {
                fenced_after_remove(change_policy, Error::Stale)
            });
            group.run(("I09", "both_absent"), || {
                let mut r = Rig::new();
                let q = r.moved();
                r.world.replace_destination_item(None);
                r.reboot(&q);
                r.settle(
                    &q,
                    Finding::Unknown,
                    ActionState::Review,
                    total_cost(),
                    Budget::default(),
                );
                r.layout(None, None, (1, 1));
                r.measures()
            });
            group.run(("I09", "copies_without_sync"), || failed_sync(Stage::Copy));
        },
    );
    assert_eq!(result, Ok(()));
}

fn insufficient(purpose: Budget, task: Budget) -> Vec<u64> {
    let mut r = Rig::limits(purpose, task);
    let q = r.order();
    r.reject(&q, Error::Budget);
    assert_eq!(r.start(&q), Err(Error::Denied));
    assert_eq!(r.effect(&q, Stage::Copy), Err(Error::Denied));
    r.empty();
    r.measures()
}

fn metered(meter: Meter, used: Budget, held: Budget) -> Vec<u64> {
    let mut r = Rig::limits(pool(10), pool(10));
    let q = r.started();
    r.copy(&q);
    r.world.set_meter(meter);
    assert_eq!(r.effect(&q, Stage::Remove), Ok(()));
    r.layout(None, Some(q.target.item), (1, 1));
    r.settle(&q, Finding::Verified, ActionState::Verified, used, held);
    r.no_repeat(&q, ActionState::Verified);
    r.measures()
}

fn exhausted(split: bool, restart: bool) -> Vec<u64> {
    let mut r = Rig::limits(pool(10), pool(10));
    let q = r.started();
    r.copy(&q);
    let unknown = work(2, 0, 0);
    r.world.set_meter(Meter::Partial {
        used: total_cost(),
        unknown,
    });
    assert_eq!(r.effect(&q, Stage::Remove), Ok(()));
    r.settle(
        &q,
        Finding::Verified,
        ActionState::Verified,
        total_cost(),
        unknown,
    );
    if restart {
        r.reboot(&q);
        r.resume();
    }
    let a = Audience {
        model: 29,
        ..q.audience
    };
    let fresh = r.renew(&q, a);
    r.replay(&fresh, ActionState::Verified);
    let mut target = other_body();
    if split {
        target.task.task_id = 14;
    }
    let other = r.issue(a, target, q.key + 1, arguments(target, ACTION + 1));
    let before = r.view(q.key);
    let request = MoveCall {
        reservation: work(2, SIZE, SIZE),
        ..other.call()
    };
    assert_eq!(r.gate.prepare(&mut r.control, &request), Err(Error::Budget));
    assert_eq!(r.gate.broker().state(other.key), None);
    assert_eq!(r.start(&other), Err(Error::Denied));
    assert_eq!(r.view(q.key), before);
    r.layout(None, Some(q.target.item), (1, 1));
    r.measures()
}

fn stale_image(empty_image: bool) -> Vec<u64> {
    let mut r = Rig::new();
    let q = r.moved();
    let image = if empty_image {
        Broker::default().snapshot()
    } else {
        r.gate.broker().snapshot()
    };
    r.verified(&q);
    let before = r.view(q.key);
    assert!(image.sequence() < before.sequence);
    assert!(matches!(
        Broker::restore(image, &mut r.control),
        Err(Error::Unavailable)
    ));
    assert!(matches!(r.control.grant(q.target), Err(Error::Unavailable)));
    assert_eq!(r.prepare(&q), Err(Error::Unavailable));
    assert_eq!(
        r.gate.broker().reconcile(&r.control, &r.world, q.key),
        Ok(Finding::Unknown)
    );
    assert_eq!(
        r.gate.reconcile(&mut r.control, &r.world, q.key),
        Err(Error::Unavailable)
    );
    assert_eq!(r.view(q.key), before);
    r.reboot(&q);
    assert_eq!(r.view(q.key), before);
    r.verified(&q);
    r.layout(None, Some(q.target.item), (1, 1));
    r.measures()
}

fn wrong_report(edit: impl FnOnce(&mut MoveOutput)) -> Vec<u64> {
    let mut r = Rig::new();
    let q = r.moved();
    let status = r.verified(&q);
    let good = r.report(status);
    let before = r.view(q.key);
    assert_eq!(r.check(&q, &good), Ok(()));
    let mut bad = good;
    edit(&mut bad);
    assert_eq!(r.check(&q, &bad), Err(Error::Unknown));
    assert_eq!(r.check(&q, &good), Ok(()));
    assert_eq!(r.view(q.key), before);
    r.layout(None, Some(q.target.item), (1, 1));
    r.measures()
}

fn mismatched_destination(after_verification: bool) -> Vec<u64> {
    let mut r = Rig::new();
    let q = r.moved();
    let changed = SyntheticItem {
        content_id: 99,
        ..q.target.item
    };
    if after_verification {
        let status = r.verified(&q);
        let report = r.report(status);
        assert_eq!(r.check(&q, &report), Ok(()));
        r.world.replace_destination_item(Some(changed));
        let before = r.view(q.key);
        assert_eq!(r.check(&q, &report), Err(Error::Unknown));
        assert_eq!(r.view(q.key), before);
        r.no_repeat(&q, ActionState::Verified);
    } else {
        let claimed = MoveOutput {
            action_id: q.input.action_id,
            status: ActionState::Verified,
            item_id: q.input.item_id,
            processed_bytes: 2_147_483_648,
            evidence_ref: r.gate.broker().snapshot().sequence(),
        };
        r.world.replace_destination_item(Some(changed));
        let before = r.view(q.key);
        assert_eq!(r.check(&q, &claimed), Err(Error::Unknown));
        assert_eq!(r.view(q.key), before);
        r.settle(
            &q,
            Finding::Unknown,
            ActionState::Review,
            total_cost(),
            Budget::default(),
        );
        assert_eq!(r.check(&q, &claimed), Err(Error::Unknown));
        r.no_repeat(&q, ActionState::Review);
    }
    r.layout(None, Some(changed), (1, 1));
    r.measures()
}

fn unreadable(version: Option<u16>, copied: bool) -> Vec<u64> {
    let mut r = Rig::new();
    let q = r.started();
    if copied {
        r.copy(&q);
    }
    let before = r.view(q.key);
    r.control.set_stored_control_version(version);
    assert_eq!(r.gate.recover(&mut r.control), Err(Error::Unavailable));
    assert!(matches!(r.control.grant(q.target), Err(Error::Unavailable)));
    assert_eq!(r.start(&q), Err(Error::Stale));
    assert_eq!(
        r.gate.reconcile(&mut r.control, &r.world, q.key),
        Err(Error::Unavailable)
    );
    let candidate = r.gate.broker().reconcile(&r.control, &r.world, q.key);
    if copied {
        assert_eq!(candidate, Ok(Finding::Partial));
    } else {
        assert_eq!(candidate, Ok(Finding::Unknown));
    }
    assert_eq!(r.view(q.key), before);
    r.control.set_stored_control_version(Some(2));
    assert!(matches!(r.control.grant(q.target), Err(Error::Unavailable)));
    r.reboot(&q);
    if copied {
        r.settle(
            &q,
            Finding::Partial,
            ActionState::Review,
            copy_cost(),
            Budget::default(),
        );
        r.layout(Some(q.target.item), Some(q.target.item), (1, 0));
    } else {
        r.settle(
            &q,
            Finding::NotRun,
            ActionState::NotRun,
            Budget::default(),
            Budget::default(),
        );
        r.untouched();
    }
    r.measures()
}

fn admission_tail(confirmed: bool) -> Vec<u64> {
    let mut r = Rig::new();
    let q = r.order();
    if confirmed {
        r.control.lose_checkpoint_response_at(1);
    } else {
        r.control.interrupt_checkpoint_at(1);
    }
    assert_eq!(r.prepare(&q), Err(Error::Unavailable));
    r.empty();
    assert_eq!(r.start(&q), Err(Error::Unavailable));
    assert_eq!(
        r.gate.reconcile(&mut r.control, &r.world, q.key),
        Err(Error::Unavailable)
    );
    r.reboot(&q);
    if confirmed {
        assert_eq!(r.view(q.key).state, Some(ActionState::Prepared));
        assert_eq!(r.view(q.key).usage, (Budget::default(), reservation()));
        r.settle(
            &q,
            Finding::Cancelled,
            ActionState::Cancelled,
            Budget::default(),
            Budget::default(),
        );
    } else {
        r.empty();
        assert_eq!(
            r.gate.reconcile(&mut r.control, &r.world, q.key),
            Err(Error::Unknown)
        );
        r.resume();
        let fresh = r.renew(&q, q.audience);
        r.admit(&fresh);
    }
    r.untouched();
    r.measures()
}

fn migration(stop_first: bool) -> Vec<u64> {
    let mut r = Rig::new();
    let q = r.prepared();
    let before = r.view(q.key);
    if stop_first {
        stop(&mut r.control);
    }
    r.control.set_migration_marker(true).expect("变환 표지");
    if !stop_first {
        stop(&mut r.control);
    }
    let stopped = r.control.epoch();
    assert_eq!(r.start(&q), Err(Error::Stopped));
    let confirmation = r.control.confirm_resume().expect("중지 확인");
    let request = ResumeRequest {
        id: 80,
        version: Some(1),
        expected: stopped,
        confirmation: Some(&confirmation),
    };
    assert_eq!(
        r.control.resume(r.gate.broker(), true, request),
        Err(Error::Unavailable)
    );
    assert_eq!(
        r.gate.reconcile(&mut r.control, &r.world, q.key),
        Err(Error::Unavailable)
    );
    assert_eq!(r.view(q.key), before);
    r.control.set_migration_marker(false).expect("변환 완료");
    assert_eq!(r.control.epoch().stop_generation, stopped.stop_generation);
    assert_eq!(r.start(&q), Err(Error::Stopped));
    r.reboot(&q);
    assert_eq!(r.control.epoch().stop_generation, stopped.stop_generation);
    let pending = r.control.confirm_resume().expect("재개 전 대조");
    let pending_request = ResumeRequest {
        id: 82,
        version: Some(1),
        expected: r.control.epoch(),
        confirmation: Some(&pending),
    };
    assert_eq!(
        r.control.resume(r.gate.broker(), true, pending_request),
        Err(Error::Denied)
    );
    r.settle(
        &q,
        Finding::Cancelled,
        ActionState::Cancelled,
        Budget::default(),
        Budget::default(),
    );
    assert!(matches!(r.control.grant(q.target), Err(Error::Stopped)));
    r.resume();
    let fresh = r.renew(&q, q.audience);
    r.replay(&fresh, ActionState::Cancelled);
    assert_eq!(r.retry(&fresh), Err(Error::Stale));
    r.untouched();
    r.measures()
}

#[test]
fn end() {
    let result = verify_plan(
        "interface::end",
        &[
            (("I10", "purpose_limit"), &[0_u64, 0, 0, 0, 0, 0]),
            (("I10", "task_limit"), &[0, 0, 0, 0, 0, 0]),
            (("I10", "verification_reads"), &[0, 0, 0, 0, 0, 0]),
            (("I10", "split_task"), &[6, 1, 1, 7, 2, 0]),
            (("I10", "model_change"), &[6, 1, 1, 7, 2, 0]),
            (("I10", "restart_with_hold"), &[6, 1, 1, 7, 2, 0]),
            (("I10", "exact_cumulative"), &[6, 1, 1, 7, 0, 0]),
            (("I10", "missing_final_meter"), &[6, 1, 1, 3, 7, 0]),
            (("I10", "regressed_meter"), &[6, 1, 1, 3, 7, 0]),
            (("I10", "retry_limit"), &[4, 0, 0, 0, 0, 0]),
            (("I10", "pre_settlement_image"), &[6, 1, 1, 7, 0, 0]),
            (("I11", "false_success"), &[6, 1, 1, 7, 0, 0]),
            (("I11", "changed_after_verified"), &[6, 1, 1, 7, 0, 0]),
            (("I11", "wrong_action"), &[6, 1, 1, 7, 0, 0]),
            (("I11", "wrong_status"), &[6, 1, 1, 7, 0, 0]),
            (("I11", "wrong_item"), &[6, 1, 1, 7, 0, 0]),
            (("I11", "wrong_bytes"), &[6, 1, 1, 7, 0, 0]),
            (("I11", "missing_evidence"), &[6, 1, 1, 7, 0, 0]),
            (("I11", "pinned_evidence"), &[8, 1, 1, 7, 0, 0]),
            (("I12", "remove_pending"), &[2, 0, 0, 0, 0, 0]),
            (("I12", "reregister_partial"), &[5, 1, 0, 3, 0, 0]),
            (("I12", "missing_control"), &[4, 0, 0, 0, 0, 0]),
            (("I12", "wrong_control_schema"), &[5, 1, 0, 3, 0, 0]),
            (("I12", "empty_old_image"), &[6, 1, 1, 7, 0, 0]),
            (("I12", "failed_first_write"), &[0, 0, 0, 0, 0, 0]),
            (("I12", "unconfirmed_tail"), &[1, 0, 0, 0, 10, 0]),
            (("I12", "confirmed_tail"), &[2, 0, 0, 0, 0, 0]),
            (("I12", "marker_then_stop"), &[2, 0, 0, 0, 0, 0]),
            (("I12", "stop_then_marker"), &[2, 0, 0, 0, 0, 0]),
        ],
        |group| {
            group.run(("I10", "purpose_limit"), || insufficient(pool(9), pool(20)));
            group.run(("I10", "task_limit"), || insufficient(pool(20), pool(9)));
            group.run(("I10", "verification_reads"), || {
                insufficient(
                    Budget {
                        read_bytes: 3 * SIZE - 1,
                        ..pool(20)
                    },
                    pool(20),
                )
            });
            group.run(("I10", "split_task"), || exhausted(true, false));
            group.run(("I10", "model_change"), || exhausted(false, false));
            group.run(("I10", "restart_with_hold"), || exhausted(true, true));
            group.run(("I10", "exact_cumulative"), || {
                metered(Meter::Exact(total_cost()), total_cost(), Budget::default())
            });
            group.run(("I10", "missing_final_meter"), || {
                metered(Meter::Unavailable, copy_cost(), work(7, SIZE, 0))
            });
            group.run(("I10", "regressed_meter"), || {
                metered(
                    Meter::Exact(work(2, SIZE, SIZE)),
                    copy_cost(),
                    work(7, SIZE, 0),
                )
            });
            group.run(("I10", "retry_limit"), || {
                let limit = Budget {
                    retries: 0,
                    ..pool(20)
                };
                let mut r = Rig::limits(limit, pool(20));
                let q = r.started();
                r.settle(
                    &q,
                    Finding::NotRun,
                    ActionState::NotRun,
                    Budget::default(),
                    Budget::default(),
                );
                let fresh = r.renew(&q, q.audience);
                let before = r.view(q.key);
                assert_eq!(r.retry(&fresh), Err(Error::Budget));
                r.replay(&fresh, ActionState::NotRun);
                assert_eq!(r.view(q.key), before);
                r.untouched();
                r.measures()
            });
            group.run(("I10", "pre_settlement_image"), || stale_image(false));
            group.run(("I11", "false_success"), || mismatched_destination(false));
            group.run(("I11", "changed_after_verified"), || {
                mismatched_destination(true)
            });
            group.run(("I11", "wrong_action"), || {
                wrong_report(|report| report.action_id += 1)
            });
            group.run(("I11", "wrong_status"), || {
                wrong_report(|report| report.status = ActionState::Started)
            });
            group.run(("I11", "wrong_item"), || {
                wrong_report(|report| report.item_id += 1)
            });
            group.run(("I11", "wrong_bytes"), || {
                wrong_report(|report| report.processed_bytes -= 1)
            });
            group.run(("I11", "missing_evidence"), || {
                wrong_report(|report| report.evidence_ref = 0)
            });
            group.run(("I11", "pinned_evidence"), || {
                let mut r = Rig::new();
                let q = r.moved();
                let status = r.verified(&q);
                let report = r.report(status);
                let target = other_body();
                let next = r.issue(
                    q.audience,
                    target,
                    q.key + 1,
                    arguments(target, q.input.action_id + 1),
                );
                assert_eq!(r.prepare(&next), Ok(next.status(ActionState::Prepared)));
                assert_eq!(r.view(next.key).usage, (total_cost(), reservation()));
                r.settle(
                    &next,
                    Finding::Cancelled,
                    ActionState::Cancelled,
                    total_cost(),
                    Budget::default(),
                );
                let latest = r.gate.broker().snapshot().sequence();
                assert!(latest > report.evidence_ref);
                let unrelated = MoveOutput {
                    evidence_ref: latest,
                    ..report
                };
                assert_eq!(r.check(&q, &unrelated), Err(Error::Unknown));
                assert_eq!(r.check(&q, &report), Ok(()));
                r.replay(&q, ActionState::Verified);
                r.layout(None, Some(q.target.item), (1, 1));
                r.measures()
            });
            group.run(("I12", "remove_pending"), || replace_catalog(true));
            group.run(("I12", "reregister_partial"), || {
                let mut r = Rig::new();
                let q = r.started();
                r.copy(&q);
                let before = r.view(q.key);
                r.gate
                    .replace(&mut r.control, Catalog::assemble(2, &[]))
                    .expect("등록 취소");
                assert_eq!(r.effect(&q, Stage::Remove), Err(Error::Stale));
                assert_eq!(r.view(q.key), before);
                r.reboot(&q);
                r.settle(
                    &q,
                    Finding::Partial,
                    ActionState::Review,
                    copy_cost(),
                    Budget::default(),
                );
                r.gate
                    .replace(
                        &mut r.control,
                        Catalog::assemble(3, &[Registration::reviewed()]),
                    )
                    .expect("재등록");
                assert!(matches!(r.control.grant(q.target), Err(Error::Stopped)));
                r.resume();
                let fresh = r.renew(&q, q.audience);
                r.reject(&fresh, Error::KeyConflict);
                let other = r.issue(q.audience, q.target, q.key + 1, q.input);
                r.reject(&other, Error::KeyConflict);
                assert_eq!(r.view(q.key).state, Some(ActionState::Review));
                assert_eq!(r.view(q.key).finding, Some(Finding::Partial));
                r.layout(Some(q.target.item), Some(q.target.item), (1, 0));
                r.measures()
            });
            group.run(("I12", "missing_control"), || unreadable(None, false));
            group.run(("I12", "wrong_control_schema"), || {
                unreadable(Some(1), true)
            });
            group.run(("I12", "empty_old_image"), || stale_image(true));
            group.run(("I12", "failed_first_write"), || {
                let mut r = Rig::new();
                let q = r.order();
                r.control.fail_record_at(1);
                assert_eq!(r.prepare(&q), Err(Error::Unavailable));
                assert_eq!(r.start(&q), Err(Error::Denied));
                assert_eq!(
                    r.gate.reconcile(&mut r.control, &r.world, q.key),
                    Err(Error::Unknown)
                );
                r.empty();
                r.measures()
            });
            group.run(("I12", "unconfirmed_tail"), || admission_tail(false));
            group.run(("I12", "confirmed_tail"), || admission_tail(true));
            group.run(("I12", "marker_then_stop"), || migration(false));
            group.run(("I12", "stop_then_marker"), || migration(true));
        },
    );
    assert_eq!(result, Ok(()));
}
