#[path = "support/phase2/observe.rs"]
mod observe;

use hormia_os::{
    adapters::{
        SyntheticItem,
        phase2::{Meter, Stage, World},
    },
    broker::{Body, Control, Finding},
    domain::{ActionState, Budget, Error, Instant, Target, Task},
    interface::{
        Access, Audience, CapabilityRef, Catalog, Gateway, MoveCall, MoveInput, MoveOutput,
        Request, Value,
    },
};
use observe::{Error as OracleError, Slot, verify, verify_plan};

#[test]
fn rt_oracle() {
    // 관측기 자체의 실패 대조군은 제품 판정과 분리한다.
    let first = ("SYNTHETIC", "copy");
    let second = ("SYNTHETIC", "remove");
    let expected: [(Slot, &[u64]); 2] = [(first, &[0, 1]), (second, &[1, 2])];
    let single = &expected[..1];

    assert_eq!(
        verify(&expected, |group| group.run(first, || vec![0, 1])),
        Err(OracleError::Missing)
    );
    assert_eq!(
        verify(single, |group| {
            for _ in 0..2 {
                group.run(first, || vec![0, 1]);
            }
        }),
        Err(OracleError::Duplicate)
    );
    assert_eq!(
        verify(single, |group| group.run(first, || vec![1, 0])),
        Err(OracleError::Mismatch)
    );
    assert_eq!(
        verify(single, |group| group.run(first, Vec::new)),
        Err(OracleError::Missing)
    );
    assert_eq!(
        verify(&[(first, &[])], |group| group.run(first, || vec![1])),
        Err(OracleError::Missing)
    );
    assert_eq!(verify::<u64>(&[], |_| {}), Err(OracleError::Missing));
    assert_eq!(
        verify(&expected, |group| {
            group.run(second, || vec![1, 2]);
            group.run(first, || vec![0, 1]);
        }),
        Ok(())
    );
}

const INPUT: MoveInput = MoveInput {
    task_id: 13,
    action_id: 14,
    item_id: 31,
    generation: 7,
    from: 21,
    to: 22,
};

fn move_fixture() -> (Body, Audience) {
    let target = |id, generation| Target { id, generation };
    let body = Body {
        task: Task {
            purpose_id: 11,
            goal_id: 12,
            task_id: INPUT.task_id,
        },
        item: SyntheticItem {
            target: target(INPUT.item_id, INPUT.generation),
            bytes: 32,
            content_id: 41,
        },
        source: target(INPUT.from, 2),
        destination: target(INPUT.to, 3),
        implementation: 1,
        contract: 1,
    };
    let audience = Audience {
        subject: 51,
        cycle: 52,
        purpose: body.task.purpose_id,
        source: body.source.id,
        destination: body.destination.id,
        policy: 1,
        model: 53,
        access: Access {
            list_detail: false,
            list_read: false,
            move_detail: true,
            move_write: true,
        },
    };
    (body, audience)
}

fn lookup_move(catalog: &Catalog, audience: Audience) -> CapabilityRef {
    let entries = catalog.discover(audience).unwrap();
    assert_eq!(entries.len(), 1);
    let advertised = &entries[0];
    assert!(advertised.mutation);
    assert_eq!(advertised.name, "cache.move.v1");
    let selected = catalog.lookup(audience, advertised.name).unwrap();
    assert_eq!(selected.name, advertised.name);
    assert!(selected.mutation);
    selected.reference
}

// 원장 상태와 독립 실물의 복사·제거 누계를 함께 보존한다.
type Reading = (ActionState, u64, u64);

fn read_move(
    gateway: &Gateway,
    key: u64,
    world: &World,
    source: Option<SyntheticItem>,
    destination: Option<SyntheticItem>,
) -> Reading {
    let actual = world.observe();
    assert_eq!(actual.source, source);
    assert_eq!(actual.destination, destination);
    assert!(actual.protected_unchanged);
    let state = gateway.broker().state(key).unwrap();
    (state, actual.copy_calls, actual.remove_calls)
}

fn finish_move(
    gateway: &mut Gateway,
    control: &mut Control,
    world: &mut World,
    call: &MoveCall<'_>,
    key: u64,
) -> [Reading; 5] {
    let item = Some(call.target.item);
    let purpose = call.audience.purpose;
    let used = Budget {
        read_bytes: 32,
        write_bytes: 32,
        ..Budget::default()
    };
    assert_eq!(
        gateway.start(control, world, call),
        Ok(ActionState::Started)
    );
    let started = read_move(gateway, key, world, item, None);

    world.set_meter(Meter::Exact(used));
    gateway.effect(control, world, call, Stage::Copy).unwrap();
    let copied = read_move(gateway, key, world, item, item);
    assert_eq!(
        gateway.broker().reconcile(control, world, key),
        Ok(Finding::Partial)
    );
    gateway.effect(control, world, call, Stage::Remove).unwrap();
    let moved = read_move(gateway, key, world, None, item);

    // 읽기 전용 대조는 검증 결과를 원장에 확정하지 않는다.
    assert_eq!(
        gateway.broker().reconcile(control, world, key),
        Ok(Finding::Verified)
    );
    assert_eq!(gateway.broker().finding(key), None);
    let status = gateway.reconcile(control, world, key).unwrap();
    assert_eq!(status.action_id, INPUT.action_id);
    assert_eq!(status.status, ActionState::Verified);
    assert_eq!(gateway.broker().finding(key), Some(Finding::Verified));
    let verified = read_move(gateway, key, world, None, item);

    let destination = world.observe().destination.unwrap();
    let output = MoveOutput {
        action_id: status.action_id,
        status: status.status,
        item_id: destination.target.id,
        processed_bytes: i64::try_from(destination.bytes).unwrap(),
        evidence_ref: gateway.broker().snapshot().sequence(),
    };
    assert_eq!(gateway.check_output(control, world, call, &output), Ok(()));
    let settled = (used, Budget::default());
    assert_eq!(gateway.broker().purpose_usage(purpose), settled);
    assert_eq!(gateway.prepare(control, call), Ok(status));
    assert_eq!(gateway.broker().snapshot().sequence(), output.evidence_ref);
    assert_eq!(gateway.broker().purpose_usage(purpose), settled);
    let replayed = read_move(gateway, key, world, None, item);
    [started, copied, moved, verified, replayed]
}

fn start_case(stop_before_start: bool) -> Vec<Reading> {
    let (target, audience) = move_fixture();
    let mut gateway = Gateway::new(Catalog::reviewed());
    let reference = lookup_move(gateway.catalog(), audience);
    let envelope = |key| {
        [
            ("capability_ref", Value::Ref(&reference)),
            ("key", Value::Id(key)),
        ]
    };
    let fields = |input: MoveInput| {
        [
            ("task_id", Value::Id(input.task_id)),
            ("action_id", Value::Id(input.action_id)),
            ("item_id", Value::Id(input.item_id)),
            ("generation", Value::Id(input.generation)),
            ("from", Value::Id(input.from)),
            ("to", Value::Id(input.to)),
        ]
    };
    let parsed = gateway
        .catalog()
        .request(audience, &envelope(71), &fields(INPUT))
        .unwrap();
    let Request::Move { key, body } = parsed else {
        panic!("이동 요청이 아님");
    };
    assert_eq!(key, 71);
    assert_eq!(body, INPUT);

    let zero = Budget::default();
    let reservation = Budget {
        read_bytes: 64,
        write_bytes: 64,
        ..zero
    };
    let purpose = audience.purpose;
    let mut control = Control::new(
        [(purpose, reservation)],
        [((purpose, target.task.task_id), reservation)],
    );
    let mut world = World::new(target, Instant { boot_id: 1, ms: 5 });
    control.bind_world(&world).unwrap();
    let lease = control.grant(target).unwrap();
    let call = MoveCall {
        audience,
        envelope: envelope(key),
        fields: fields(body),
        target,
        reservation,
        lease: Some(&lease),
    };

    let item = Some(target.item);
    let admitted = gateway.prepare(&mut control, &call).unwrap();
    assert_eq!(admitted.action_id, body.action_id);
    assert_eq!(admitted.status, ActionState::Prepared);
    let mut trace = vec![read_move(&gateway, key, &world, item, None)];
    let sequence = gateway.broker().snapshot().sequence();
    let held = (zero, reservation);
    assert_eq!(gateway.broker().purpose_usage(purpose), held);
    assert_eq!(gateway.prepare(&mut control, &call), Ok(admitted));
    assert_eq!(gateway.broker().snapshot().sequence(), sequence);
    assert_eq!(gateway.broker().purpose_usage(purpose), held);
    trace.push(read_move(&gateway, key, &world, item, None));

    if stop_before_start {
        control.stop().unwrap();
        assert_eq!(
            gateway.start(&mut control, &world, &call),
            Err(Error::Stopped)
        );
        assert_eq!(gateway.prepare(&mut control, &call), Err(Error::Stopped));
        assert_eq!(gateway.broker().snapshot().sequence(), sequence);
        assert_eq!(gateway.broker().purpose_usage(purpose), held);
        trace.push(read_move(&gateway, key, &world, item, None));

        // 중지 자체가 아니라 미개시 대조가 예약을 해제한다.
        let cancelled = gateway.reconcile(&mut control, &world, key).unwrap();
        assert_eq!(cancelled.action_id, admitted.action_id);
        assert_eq!(cancelled.status, ActionState::Cancelled);
        assert_eq!(gateway.broker().finding(key), Some(Finding::Cancelled));
        assert_eq!(gateway.broker().purpose_usage(purpose), (zero, zero));
        trace.push(read_move(&gateway, key, &world, item, None));
    } else {
        trace.extend(finish_move(
            &mut gateway,
            &mut control,
            &mut world,
            &call,
            key,
        ));
    }
    trace
}

#[test]
fn rt_start() {
    use ActionState::{Cancelled, Prepared, Started, Verified};

    // 같은 준비를 재접수해도 개시 권한은 다시 검사한다.
    // 합성 경계의 연결 시험이며 동시 제출과 충돌은 별도 범위다.
    let replay = ("I07", "verified_replay");
    let stopped = ("I07", "stop_before_start");
    let expected: &[(Slot, &[Reading])] = &[
        (
            replay,
            &[
                (Prepared, 0, 0),
                (Prepared, 0, 0),
                (Started, 0, 0),
                (Started, 1, 0),
                (Started, 1, 1),
                (Verified, 1, 1),
                (Verified, 1, 1),
            ],
        ),
        (
            stopped,
            &[
                (Prepared, 0, 0),
                (Prepared, 0, 0),
                (Prepared, 0, 0),
                (Cancelled, 0, 0),
            ],
        ),
    ];
    assert_eq!(
        verify_plan("rt_start", expected, |group| {
            group.run(replay, || start_case(false));
            group.run(stopped, || start_case(true));
        }),
        Ok(())
    );
}

#[path = "support/phase2/interface.rs"]
mod interface;

#[path = "support/phase2/trust.rs"]
mod trust;

#[path = "support/phase2/space.rs"]
mod space;

#[path = "support/phase2/moves.rs"]
mod moves;

#[path = "support/phase2/goals.rs"]
mod goals;

#[path = "support/phase2/revocation.rs"]
mod revocation;
