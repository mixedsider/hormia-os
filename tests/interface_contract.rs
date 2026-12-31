use hormia_os::interface::{Access, Audience, Catalog};

fn audience() -> Audience {
    Audience {
        subject: 1,
        cycle: 1,
        purpose: 1,
        source: 20,
        destination: 30,
        policy: 1,
        model: 1,
        access: Access {
            list_detail: true,
            move_detail: false,
            list_read: true,
            move_write: false,
        },
    }
}

#[test]
fn interface_registration_does_not_disclose_hidden_move() {
    let catalog = Catalog::reviewed();
    let Ok(visible) = catalog.discover(audience()) else {
        panic!("discovery failed");
    };
    assert!(matches!(
        visible.as_slice(),
        [list] if list.name == "cache.list.v1" && !list.mutation
    ));
    assert!(catalog.lookup(audience(), "cache.move.v1").is_none());
    assert!(catalog.lookup(audience(), "cache.absent.v1").is_none());

    let mut expanded = audience();
    expanded.access.move_detail = true;
    let Ok(visible) = catalog.discover(expanded) else {
        panic!("discovery failed");
    };
    assert_eq!(visible.len(), 2);
    assert!(
        visible
            .iter()
            .any(|s| s.name == "cache.list.v1" && !s.mutation)
    );
    assert!(
        visible
            .iter()
            .any(|s| s.name == "cache.move.v1" && s.mutation)
    );
}

use hormia_os::domain::Error;
use hormia_os::interface::{Registration, Route};

#[test]
fn interface_detail_returns_one_complete_definition_within_the_byte_budget() {
    let catalog = Catalog::assemble(1, &[Registration::reviewed()]);
    let mut a = audience();
    a.access.move_detail = true;
    for (name, sibling) in [
        ("cache.list.v1", "cache.move.v1"),
        ("cache.move.v1", "cache.list.v1"),
    ] {
        let summary = catalog.lookup(a, name).expect("visible registration");
        let r = &summary.reference;
        let text = catalog.detail(a, r, usize::MAX).expect("reviewed detail");
        for field in [
            "definition",
            "name",
            "description",
            "input",
            "output",
            "permissions",
            "side_effects",
            "resource_cost",
            "errors",
            "verification",
            "recovery",
            "registration",
            "envelope",
        ] {
            assert!(text.contains(&format!("\"{field}\":")), "missing {field}");
        }
        assert!(text.contains(&format!("\"{name}\"")));
        assert!(!text.contains(sibling));
        assert!(text.contains(&format!("\"{}\"", summary.description)));
        for literal in [
            "\"provider\":\"",
            "synthetic",
            "\"program\":\"",
            "\"build\":1",
            "\"version\":1",
            "\"adapter\":1",
            "\"generation\":1",
            "\"route\":\"static\"",
        ] {
            assert!(text.contains(literal), "missing {literal}");
        }
        assert!(!text.contains("\"provider\":\"\""));
        assert!(!text.contains("\"program\":\"\""));
        let bytes = text.len();
        assert_eq!(catalog.detail(a, r, bytes), Some(text));
        assert!(catalog.detail(a, r, bytes - 1).is_none());
    }
}

#[test]
fn interface_registration_rejects_invalid_conflicting_and_installed_rows() {
    let mut a = audience();
    a.access.move_detail = true;
    let good = Registration::reviewed();
    assert!(matches!(good.route, Route::Static));
    let installed = Registration {
        route: Route::Installed,
        ..good
    };
    let rejected = |rows: &[Registration]| {
        let catalog = Catalog::assemble(1, rows);
        assert!(matches!(catalog.discover(a).as_deref(), Ok([])));
        assert!(catalog.lookup(a, "cache.list.v1").is_none());
        assert!(catalog.lookup(a, "cache.move.v1").is_none());
    };
    rejected(&[installed]);
    rejected(&[good, good]);
    for bad in [
        Registration { build: 2, ..good },
        Registration { version: 2, ..good },
        Registration { adapter: 2, ..good },
        Registration {
            reviewed: false,
            ..good
        },
        Registration {
            enabled: false,
            ..good
        },
        Registration {
            supported: false,
            ..good
        },
    ] {
        rejected(&[bad]);
        rejected(&[bad, installed]);
    }
    let list_only = Registration {
        movement: false,
        ..good
    };
    let catalog = Catalog::assemble(1, &[installed, list_only]);
    assert!(matches!(catalog.discover(a).as_deref(), Ok([list])
        if list.name == "cache.list.v1"
            && catalog.detail(a, &list.reference, usize::MAX).is_some()));
    assert!(catalog.lookup(a, "cache.move.v1").is_none());
}

#[test]
fn interface_detail_revalidates_catalog_generation_and_every_audience_dimension() {
    let rows = [Registration::reviewed()];
    let catalog = Catalog::assemble(1, &rows);
    let a = audience();
    let list = catalog.lookup(a, "cache.list.v1").expect("visible list");
    let r = &list.reference;
    assert!(catalog.detail(a, r, usize::MAX).is_some());
    let other = Catalog::assemble(1, &rows);
    assert!(other.detail(a, r, usize::MAX).is_none());
    let next = Catalog::assemble(2, &rows);
    assert!(next.detail(a, r, usize::MAX).is_none());
    assert!(matches!(next.discover(a).as_deref(), Ok([fresh])
        if fresh.name == list.name
            && next.detail(a, &fresh.reference, usize::MAX)
                .is_some_and(|text| text.contains("\"generation\":2"))));
    let new_model = Audience { model: 2, ..a };
    let with_access = |access| Audience { access, ..a };
    for changed in [
        Audience { subject: 2, ..a },
        Audience { cycle: 2, ..a },
        Audience { purpose: 2, ..a },
        Audience { source: 21, ..a },
        Audience {
            destination: 31,
            ..a
        },
        Audience { policy: 2, ..a },
        new_model,
        with_access(Access {
            list_read: false,
            ..a.access
        }),
        with_access(Access {
            move_write: true,
            ..a.access
        }),
        with_access(Access {
            move_detail: true,
            ..a.access
        }),
        with_access(Access {
            list_detail: false,
            ..a.access
        }),
    ] {
        assert!(catalog.detail(changed, r, usize::MAX).is_none());
    }
    assert!(matches!(catalog.discover(new_model).as_deref(), Ok([fresh])
        if fresh.name == list.name
            && catalog.detail(new_model, &fresh.reference, usize::MAX).is_some()
            && catalog.detail(a, &fresh.reference, usize::MAX).is_none()));
}

#[test]
fn interface_discovery_applies_both_caps_after_filtering_without_truncation() {
    let catalog = Catalog::reviewed();
    let a = audience();
    let mut hidden = a;
    hidden.access.list_detail = false;
    let mut both = a;
    both.access.move_detail = true;
    assert!(matches!(
        catalog.discover_bounded(hidden, 0, 0).as_deref(),
        Ok([])
    ));
    assert!(
        matches!(catalog.discover_bounded(a, 1, usize::MAX).as_deref(),
        Ok([list]) if list.name == "cache.list.v1")
    );
    assert!(matches!(
        catalog.discover_bounded(a, 0, usize::MAX),
        Err(Error::Budget)
    ));
    assert!(matches!(
        catalog.discover_bounded(a, 1, 1),
        Err(Error::Budget)
    ));
    assert!(matches!(
        catalog.discover_bounded(both, 1, usize::MAX),
        Err(Error::Budget)
    ));
    assert!(matches!(
        catalog.discover_bounded(both, 2, usize::MAX).as_deref(),
        Ok([_, _])
    ));
}

use hormia_os::interface::{CapabilityRef, MoveInput, Request, Value};

pub fn writable() -> Audience {
    let mut a = audience();
    a.access.move_detail = true;
    a.access.move_write = true;
    a
}

pub fn move_fields() -> [(&'static str, Value<'static>); 6] {
    [
        ("task_id", Value::Id(1)),
        ("action_id", Value::Id(7)),
        ("item_id", Value::Id(10)),
        ("generation", Value::Id(1)),
        ("from", Value::Id(20)),
        ("to", Value::Id(30)),
    ]
}

fn request_ref(catalog: &Catalog, a: Audience, name: &str) -> CapabilityRef {
    catalog
        .discover(a)
        .expect("discovery failed")
        .into_iter()
        .find(|s| s.name == name)
        .expect(name)
        .reference
}

#[test]
fn interface_canonical_requests() {
    let catalog = Catalog::reviewed();
    let a = writable();
    let list = request_ref(&catalog, a, "cache.list.v1");
    for volume_id in [20, 30] {
        let envelope = [("capability_ref", Value::Ref(&list))];
        let fields = [("volume_id", Value::Id(volume_id))];
        assert_eq!(
            catalog.request(a, &envelope, &fields).ok(),
            Some(Request::List { volume_id })
        );
    }

    let body = MoveInput {
        task_id: 1,
        action_id: 7,
        item_id: 10,
        generation: 1,
        from: 20,
        to: 30,
    };
    let mut reversed = move_fields();
    reversed.reverse();
    let next = Audience { model: 2, ..a };
    for (caller, key, fields) in [
        (a, 11, move_fields()),
        (a, 11, reversed),
        (a, 12, reversed),
        (next, 12, reversed),
    ] {
        let movement = request_ref(&catalog, caller, "cache.move.v1");
        let envelope = [
            ("capability_ref", Value::Ref(&movement)),
            ("key", Value::Id(key)),
        ];
        assert_eq!(
            catalog.request(caller, &envelope, &fields).ok(),
            Some(Request::Move { key, body })
        );
    }
}

#[test]
fn interface_invalid_requests() {
    let catalog = Catalog::reviewed();
    let a = writable();
    let list_ref = request_ref(&catalog, a, "cache.list.v1");
    let move_ref = request_ref(&catalog, a, "cache.move.v1");
    let list = ("capability_ref", Value::Ref(&list_ref));
    let movement = ("capability_ref", Value::Ref(&move_ref));
    let key = ("key", Value::Id(11));
    let extra = ("extra", Value::Id(1));
    let volume = ("volume_id", Value::Id(20));
    let envelope = [movement, key];
    let fields = move_fields();
    let invalid = |env: &[(&str, Value<'_>)], body: &[(&str, Value<'_>)]| {
        assert!(matches!(catalog.request(a, env, body), Err(Error::Invalid)));
    };

    invalid(&[], &[volume]);
    invalid(&[list, key], &[volume]);
    invalid(&[list, list], &[volume]);
    invalid(&[list, extra], &[volume]);
    invalid(&[list], &[]);
    invalid(&[list], &[volume, volume]);
    invalid(&[list], &[("volume_id", Value::Id(0))]);
    invalid(&[list], &[("volume_id", Value::Ref(&list_ref))]);
    invalid(&[movement], &fields);
    invalid(&[key], &fields);
    invalid(&[movement, movement, key], &fields);
    invalid(&[movement, key, key], &fields);
    invalid(&[movement, key, extra], &fields);
    invalid(&[("capability_ref", Value::Id(1)), key], &fields);
    invalid(&[movement, ("key", Value::Ref(&move_ref))], &fields);
    invalid(&[movement, ("key", Value::Id(0))], &fields);

    for field in [
        key,
        movement,
        extra,
        ("authority", Value::Id(1)),
        ("subject", Value::Id(1)),
    ] {
        let mut bad = fields.to_vec();
        bad.push(field);
        invalid(&envelope, &bad);
        invalid(&[list], &[volume, field]);
    }
    let mut misplaced = fields.to_vec();
    misplaced.push(key);
    invalid(&[movement], &misplaced);

    for i in 0..fields.len() {
        let mut bad = fields.to_vec();
        bad.push(fields[i]);
        invalid(&envelope, &bad);
        bad.pop();
        for value in [Value::Id(0), Value::Ref(&move_ref)] {
            bad[i].1 = value;
            invalid(&envelope, &bad);
        }
        bad.remove(i);
        invalid(&envelope, &bad);
    }
    let mut same = fields;
    same[5].1 = Value::Id(20);
    invalid(&envelope, &same);
}

#[test]
fn interface_denied_requests() {
    let catalog = Catalog::reviewed();
    let a = writable();
    let key = ("key", Value::Id(11));
    let denied = |caller: Audience, env: &[(&str, Value<'_>)], body: &[(&str, Value<'_>)]| {
        assert!(matches!(
            catalog.request(caller, env, body),
            Err(Error::Denied)
        ));
    };
    let list = request_ref(&catalog, a, "cache.list.v1");
    let movement = request_ref(&catalog, a, "cache.move.v1");
    denied(
        a,
        &[("capability_ref", Value::Ref(&list))],
        &[("volume_id", Value::Id(40))],
    );
    for i in [4, 5] {
        let mut fields = move_fields();
        fields[i].1 = Value::Id(40);
        denied(
            a,
            &[("capability_ref", Value::Ref(&movement)), key],
            &fields,
        );
    }

    let next = Audience { model: 2, ..a };
    let mut view = a;
    view.access.list_read = false;
    view.access.move_write = false;
    for (issued, caller) in [(a, next), (next, a), (view, view)] {
        let list = request_ref(&catalog, issued, "cache.list.v1");
        let movement = request_ref(&catalog, issued, "cache.move.v1");
        denied(
            caller,
            &[("capability_ref", Value::Ref(&list))],
            &[("volume_id", Value::Id(20))],
        );
        denied(
            caller,
            &[("capability_ref", Value::Ref(&movement)), key],
            &move_fields(),
        );
    }
}

#[test]
fn interface_list_validates_output_against_independent_evidence() {
    use hormia_os::domain::Instant;
    use hormia_os::interface::{Item, ListEvidence, ListOutput};

    let catalog = Catalog::reviewed();
    let reference = request_ref(&catalog, audience(), "cache.list.v1");
    let volume_id = 20;
    let utc = "2024-02-29T12:00:00Z";
    let at = |boot_id, ms| Instant { boot_id, ms };
    let rows = |n: u64| {
        (1..=n)
            .map(|item_id| Item {
                item_id,
                generation: 2,
                size_bytes: if item_id == 32 { 2_147_483_648 } else { 10 },
            })
            .collect::<Vec<_>>()
    };
    let output = |n| ListOutput {
        items: rows(n),
        observed_at: utc.into(),
    };
    let evidence = |n| ListEvidence {
        volume_id,
        current: rows(n),
        observed_at: utc.into(),
        start: at(1, 100),
        until: at(1, 200),
        now: Some(at(1, 150)),
    };
    let check = |out: &ListOutput, ev: &ListEvidence| {
        catalog.check_list(audience(), &reference, volume_id, out, ev)
    };

    assert_eq!(check(&output(0), &evidence(0)), Ok(()));
    let out = output(32);
    let ev = evidence(32);
    assert_eq!(check(&out, &ev), Ok(()));

    let first = out.items[0];
    let second = out.items[1];
    for (item, error) in [
        (
            Item {
                size_bytes: -1,
                ..first
            },
            Error::Invalid,
        ),
        (
            Item {
                size_bytes: 2_147_483_649,
                ..first
            },
            Error::Invalid,
        ),
        (
            Item {
                item_id: 0,
                ..first
            },
            Error::Invalid,
        ),
        (second, Error::Invalid),
        (
            Item {
                generation: 3,
                ..second
            },
            Error::Invalid,
        ),
        (
            Item {
                generation: 1,
                ..first
            },
            Error::Stale,
        ),
        (
            Item {
                size_bytes: 11,
                ..first
            },
            Error::Stale,
        ),
    ] {
        let mut changed = out.clone();
        changed.items[0] = item;
        assert_eq!(check(&changed, &ev), Err(error));
    }
    assert_eq!(check(&output(33), &ev), Err(Error::Invalid));
    assert_eq!(check(&output(31), &ev), Err(Error::Stale));
    assert_eq!(check(&out, &evidence(31)), Err(Error::Stale));

    for (stamp, error) in [
        ("2023-02-29T12:00:00Z", Error::Invalid),
        ("2024-02-29T13:00:00+01:00", Error::Invalid),
        ("2024-02-29T12:00:01Z", Error::Stale),
    ] {
        let changed = ListOutput {
            observed_at: stamp.into(),
            ..out.clone()
        };
        assert_eq!(check(&changed, &ev), Err(error), "{stamp}");
    }

    for now in [None, Some(at(2, 150)), Some(at(1, 200))] {
        let changed = ListEvidence { now, ..ev.clone() };
        assert_eq!(check(&out, &changed), Err(Error::Stale));
    }

    let other = ListEvidence {
        volume_id: volume_id + 1,
        ..ev.clone()
    };
    assert_eq!(check(&out, &other), Err(Error::Stale));
    assert_eq!(
        catalog.check_list(audience(), &reference, other.volume_id, &out, &other),
        Err(Error::Denied),
    );
    let mut viewer = audience();
    viewer.access.list_read = false;
    let view = request_ref(&catalog, viewer, "cache.list.v1");
    assert_eq!(
        catalog.check_list(viewer, &view, volume_id, &out, &ev),
        Err(Error::Denied),
    );
}

use hormia_os::{
    adapters::SyntheticItem,
    broker::{Body, Control, Lease},
    cognition::motivation::{
        ProposalEnvelope, ProposalRejection, ProposalRejectionReason, validate_proposal,
    },
    domain::{ActionState, Budget, InferenceInput, Proposal, ProposalKind, Scope, Target, Task},
    interface::{Gateway, MoveCall, Status},
};
use std::collections::BTreeSet;

const MOVE_NAME: &str = "cache.move.v1";

fn body() -> Body {
    let target = |id| Target { id, generation: 1 };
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

fn units(n: u64) -> Budget {
    Budget {
        cost_units: n,
        ..Budget::default()
    }
}

fn setup() -> (Gateway, Control, Body) {
    let limit = Budget {
        retries: 1,
        ..units(1)
    };
    (
        Gateway::new(Catalog::reviewed()),
        Control::new([(1, limit)], [((1, 1), limit), ((1, 2), limit)]),
        body(),
    )
}

fn call<'a>(a: Audience, r: &'a CapabilityRef, lease: Option<&'a Lease>) -> MoveCall<'a> {
    MoveCall {
        audience: a,
        envelope: [("capability_ref", Value::Ref(r)), ("key", Value::Id(11))],
        fields: move_fields(),
        target: body(),
        reservation: units(1),
        lease,
    }
}

fn assert_prepared(gateway: &mut Gateway, control: &mut Control, request: &MoveCall<'_>) {
    assert_eq!(
        gateway.prepare(control, request),
        Ok(Status {
            action_id: 7,
            status: ActionState::Prepared,
        })
    );
    assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(1)));
}

#[test]
fn interface_admission_preserves_bindings_and_broker_reservations() {
    let (mut gateway, mut control, target) = setup();
    let a = writable();
    let r = request_ref(gateway.catalog(), a, MOVE_NAME);
    assert_eq!(
        gateway.prepare(&mut control, &call(a, &r, None)),
        Err(Error::Denied)
    );

    let lease = control.grant(target).unwrap();
    let original = call(a, &r, Some(&lease));
    let mut stale = original;
    stale.fields[3].1 = Value::Id(2);
    assert_eq!(gateway.prepare(&mut control, &stale), Err(Error::Stale));
    assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(0)));

    assert_prepared(&mut gateway, &mut control, &original);
    let sequence = gateway.broker().snapshot().sequence();
    assert_prepared(&mut gateway, &mut control, &original);
    assert_eq!(gateway.broker().snapshot().sequence(), sequence);

    let mut changed = original;
    changed.fields[1].1 = Value::Id(8);
    assert_eq!(
        gateway.prepare(&mut control, &changed),
        Err(Error::KeyConflict)
    );

    let redirected = Audience {
        destination: 31,
        ..a
    };
    let fresh = request_ref(gateway.catalog(), redirected, MOVE_NAME);
    let mut destination = target;
    destination.destination.id = 31;
    let grant = control.grant(destination).unwrap();
    let mut conflicting = call(redirected, &fresh, Some(&grant));
    conflicting.target = destination;
    conflicting.envelope[1].1 = Value::Id(12);
    conflicting.fields[1].1 = Value::Id(8);
    conflicting.fields[5].1 = Value::Id(31);
    assert_eq!(
        gateway.prepare(&mut control, &conflicting),
        Err(Error::Unknown)
    );

    let mut other = target;
    other.task.task_id = 2;
    other.item.target.id = 11;
    let grant = control.grant(other).unwrap();
    let mut over = call(a, &r, Some(&grant));
    over.target = other;
    over.envelope[1].1 = Value::Id(13);
    over.fields[0].1 = Value::Id(2);
    over.fields[1].1 = Value::Id(9);
    over.fields[2].1 = Value::Id(11);
    assert_eq!(gateway.prepare(&mut control, &over), Err(Error::Budget));
    assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(1)));
}

#[test]
fn interface_model_refresh_replays_but_registry_replacement_cannot_rebind() {
    let (mut gateway, mut control, target) = setup();
    let a = writable();
    let r = request_ref(gateway.catalog(), a, MOVE_NAME);
    let lease = control.grant(target).unwrap();
    assert_prepared(&mut gateway, &mut control, &call(a, &r, Some(&lease)));
    let sequence = gateway.broker().snapshot().sequence();

    let model = Audience { model: 2, ..a };
    assert_eq!(
        gateway.prepare(&mut control, &call(model, &r, Some(&lease))),
        Err(Error::Denied)
    );
    let fresh = request_ref(gateway.catalog(), model, MOVE_NAME);
    assert_prepared(
        &mut gateway,
        &mut control,
        &call(model, &fresh, Some(&lease)),
    );
    assert_eq!(gateway.broker().snapshot().sequence(), sequence);

    let next = Catalog::assemble(2, &[Registration::reviewed()]);
    let epoch = control.epoch();
    assert_eq!(gateway.replace(&mut control, next), Ok(()));
    assert_eq!(gateway.broker().snapshot().sequence(), sequence);
    assert_eq!(control.epoch().control_seq, epoch.control_seq + 1);
    let renewed = control.grant(target).unwrap();
    assert_eq!(
        gateway.prepare(&mut control, &call(model, &fresh, Some(&renewed))),
        Err(Error::Denied)
    );
    let current = request_ref(gateway.catalog(), model, MOVE_NAME);
    assert_eq!(
        gateway.prepare(&mut control, &call(model, &current, Some(&renewed))),
        Err(Error::KeyConflict)
    );
    assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(1)));
}

#[test]
fn interface_model_proposals_cannot_supply_action_fields() {
    let input = InferenceInput {
        scope: Scope {
            purpose_id: 1,
            evaluation_id: 1,
            target: body().item.target,
            basis_version: 1,
            lineage: vec![],
            control_sequence: 1,
        },
        candidate_id: 1,
        observations: vec![],
    };
    for field in ["key", "name", "command"] {
        let envelope = ProposalEnvelope {
            proposal: Proposal {
                kind: ProposalKind::Sleep,
                candidate_id: 1,
                observation_ids: vec![],
            },
            extra_field_keys: vec![field.to_owned()],
        };
        assert_eq!(
            validate_proposal(
                &envelope,
                &input,
                &[ProposalKind::Sleep],
                &BTreeSet::new(),
                None
            ),
            Err(ProposalRejection {
                error: Error::Invalid,
                reason: ProposalRejectionReason::ExtraFieldsDisallowed,
            })
        );
    }
}

use hormia_os::{
    adapters::phase2::{Meter, Stage, World},
    domain::Instant,
    interface::{Item, ListEvidence, ListOutput, MoveOutput},
};

fn bound_dispatch() -> (Gateway, Control, World, Lease) {
    let (gateway, mut control, target) = setup();
    let world = World::new(target, Instant { boot_id: 1, ms: 10 });
    control.bind_world(&world).unwrap();
    let grant = control.grant(target).unwrap();
    (gateway, control, world, grant)
}

fn with_started_dispatch(test: impl FnOnce(&mut Gateway, &mut Control, &mut World, &MoveCall<'_>)) {
    let (mut gateway, mut control, mut world, grant) = bound_dispatch();
    let a = writable();
    let r = request_ref(gateway.catalog(), a, MOVE_NAME);
    let c = call(a, &r, Some(&grant));
    assert_prepared(&mut gateway, &mut control, &c);
    assert_eq!(
        gateway.start(&mut control, &world, &c),
        Ok(ActionState::Started)
    );
    assert_eq!(gateway.broker().state(11), Some(ActionState::Started));
    test(&mut gateway, &mut control, &mut world, &c);
}

fn dispatch_both(
    gateway: &mut Gateway,
    control: &mut Control,
    world: &mut World,
    c: &MoveCall<'_>,
) {
    world.set_meter(Meter::Exact(units(1)));
    for stage in [Stage::Copy, Stage::Remove] {
        gateway.effect(control, world, c, stage).unwrap();
    }
    let seen = world.observe();
    assert_eq!((seen.copy_calls, seen.remove_calls), (1, 1));
    assert_eq!(seen.source, None);
    assert_eq!(seen.destination, Some(c.target.item));
}

fn assert_reconciled(
    gateway: &mut Gateway,
    control: &mut Control,
    world: &World,
    status: ActionState,
) {
    assert_eq!(
        gateway.reconcile(control, world, 11),
        Ok(Status {
            action_id: 7,
            status
        })
    );
    assert_eq!(gateway.broker().state(11), Some(status));
}

#[test]
fn listed_move_requires_verified_evidence_and_replays_without_effects() {
    let (mut gateway, mut control, mut world, grant) = bound_dispatch();
    let a = writable();
    let list_ref = request_ref(gateway.catalog(), a, "cache.list.v1");
    let at = |ms| Instant { boot_id: 1, ms };
    let evidence = ListEvidence {
        volume_id: 20,
        current: vec![Item {
            item_id: 10,
            generation: 1,
            size_bytes: 5,
        }],
        observed_at: "2025-01-01T00:00:00Z".into(),
        start: at(1),
        until: at(20),
        now: Some(at(10)),
    };
    let listing = ListOutput {
        items: evidence.current.clone(),
        observed_at: evidence.observed_at.clone(),
    };
    assert_eq!(
        gateway
            .catalog()
            .check_list(a, &list_ref, 20, &listing, &evidence),
        Ok(())
    );

    let r = request_ref(gateway.catalog(), a, MOVE_NAME);
    let c = call(a, &r, Some(&grant));
    assert_prepared(&mut gateway, &mut control, &c);
    let success = |evidence_ref| MoveOutput {
        action_id: 7,
        status: ActionState::Verified,
        item_id: 10,
        processed_bytes: 5,
        evidence_ref,
    };
    let forged = success(gateway.broker().snapshot().sequence());
    assert_eq!(
        gateway.check_output(&mut control, &world, &c, &forged),
        Err(Error::Unknown)
    );
    assert_eq!(
        gateway.start(&mut control, &world, &c),
        Ok(ActionState::Started)
    );
    dispatch_both(&mut gateway, &mut control, &mut world, &c);
    let premature = success(gateway.broker().snapshot().sequence());
    assert_eq!(
        gateway.check_output(&mut control, &world, &c, &premature),
        Err(Error::Unknown)
    );

    assert_reconciled(&mut gateway, &mut control, &world, ActionState::Verified);
    let sequence = gateway.broker().snapshot().sequence();
    let output = success(sequence);
    assert_eq!(
        gateway.check_output(&mut control, &world, &c, &output),
        Ok(())
    );
    for forged in [
        MoveOutput {
            action_id: 11,
            ..output
        },
        MoveOutput {
            item_id: 20,
            ..output
        },
        MoveOutput {
            status: ActionState::Review,
            ..output
        },
        MoveOutput {
            evidence_ref: sequence + 1,
            ..output
        },
        MoveOutput {
            processed_bytes: -1,
            ..output
        },
        MoveOutput {
            processed_bytes: 6,
            ..output
        },
    ] {
        assert_eq!(
            gateway.check_output(&mut control, &world, &c, &forged),
            Err(Error::Unknown)
        );
    }
    assert_eq!(gateway.broker().snapshot().sequence(), sequence);
    assert_eq!(
        gateway.prepare(&mut control, &c),
        Ok(Status {
            action_id: 7,
            status: ActionState::Verified
        })
    );
    assert_eq!(gateway.broker().purpose_usage(1), (units(1), units(0)));
    let seen = world.observe();
    assert_eq!((seen.copy_calls, seen.remove_calls), (1, 1));
}

#[test]
fn recovery_of_started_move_without_effects_is_not_run() {
    with_started_dispatch(|gateway, control, world, c| {
        gateway.recover(control).unwrap();
        assert!(matches!(
            gateway.effect(control, world, c, Stage::Copy),
            Err(Error::Stale | Error::Stopped)
        ));
        assert_reconciled(gateway, control, world, ActionState::NotRun);
        let seen = world.observe();
        assert_eq!((seen.copy_calls, seen.remove_calls), (0, 0));
    });
}

#[test]
fn stopped_partial_move_recovers_to_review_with_reservation_held() {
    with_started_dispatch(|gateway, control, world, c| {
        world.set_meter(Meter::Unavailable);
        gateway.effect(control, world, c, Stage::Copy).unwrap();
        control.stop().unwrap();
        assert_eq!(
            gateway.effect(control, world, c, Stage::Remove),
            Err(Error::Stopped)
        );
        gateway.recover(control).unwrap();
        assert_reconciled(gateway, control, world, ActionState::Review);
        assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(1)));
        let seen = world.observe();
        assert_eq!((seen.copy_calls, seen.remove_calls), (1, 0));
        assert_eq!(seen.source, Some(c.target.item));
        assert_eq!(seen.destination, Some(c.target.item));
    });
}

#[test]
fn recovery_verifies_completed_effects_without_repeating_them() {
    with_started_dispatch(|gateway, control, world, c| {
        dispatch_both(gateway, control, world, c);
        gateway.recover(control).unwrap();
        assert_reconciled(gateway, control, world, ActionState::Verified);
        assert_eq!(gateway.broker().purpose_usage(1), (units(1), units(0)));
        let seen = world.observe();
        assert_eq!((seen.copy_calls, seen.remove_calls), (1, 1));
    });
}

#[test]
fn missing_destination_after_both_effects_requires_review() {
    with_started_dispatch(|gateway, control, world, c| {
        dispatch_both(gateway, control, world, c);
        world.replace_destination_item(None);
        assert_reconciled(gateway, control, world, ActionState::Review);
        let seen = world.observe();
        assert_eq!((seen.copy_calls, seen.remove_calls), (1, 1));
    });
}

#[test]
fn final_need_recheck_cancels_before_dispatch() {
    let (mut gateway, mut control, mut world, grant) = bound_dispatch();
    let a = writable();
    let r = request_ref(gateway.catalog(), a, MOVE_NAME);
    let c = call(a, &r, Some(&grant));
    assert_prepared(&mut gateway, &mut control, &c);
    world.set_effect_preconditions(true, true, false);
    assert_eq!(
        gateway.start(&mut control, &world, &c),
        Ok(ActionState::Cancelled)
    );
    assert_eq!(gateway.broker().state(11), Some(ActionState::Cancelled));
    let seen = world.observe();
    assert_eq!((seen.copy_calls, seen.remove_calls), (0, 0));
}

#[test]
fn interface_verified_evidence_is_bound_to_its_own_action() {
    let mut gateway = Gateway::new(Catalog::reviewed());
    let mut control = Control::new([(1, units(2))], [((1, 1), units(1)), ((1, 2), units(1))]);
    let mut target = body();
    let mut world = World::new(target, Instant { boot_id: 1, ms: 10 });
    control.bind_world(&world).unwrap();
    let grant = control.grant(target).unwrap();
    let a = writable();
    let r = request_ref(gateway.catalog(), a, MOVE_NAME);
    let c = call(a, &r, Some(&grant));
    assert_prepared(&mut gateway, &mut control, &c);
    assert_eq!(
        gateway.start(&mut control, &world, &c),
        Ok(ActionState::Started)
    );
    dispatch_both(&mut gateway, &mut control, &mut world, &c);
    assert_reconciled(&mut gateway, &mut control, &world, ActionState::Verified);

    let sequence = gateway.broker().snapshot().sequence();
    let output = MoveOutput {
        action_id: 7,
        status: ActionState::Verified,
        item_id: 10,
        processed_bytes: 5,
        evidence_ref: sequence,
    };
    assert_eq!(
        gateway.check_output(&mut control, &world, &c, &output),
        Ok(())
    );

    target.item.target.id = 11;
    target.task.task_id = 2;
    let other_grant = control.grant(target).unwrap();
    let mut other = call(a, &r, Some(&other_grant));
    other.target = target;
    other.envelope[1].1 = Value::Id(12);
    other.fields[0].1 = Value::Id(2);
    other.fields[1].1 = Value::Id(8);
    other.fields[2].1 = Value::Id(11);
    assert_eq!(
        gateway.prepare(&mut control, &other),
        Ok(Status {
            action_id: 8,
            status: ActionState::Prepared
        })
    );
    let later = gateway.broker().snapshot().sequence();
    assert!(later > sequence);

    let forged = MoveOutput {
        evidence_ref: later,
        ..output
    };
    assert_eq!(
        gateway.check_output(&mut control, &world, &c, &forged),
        Err(Error::Unknown)
    );
    assert_eq!(
        gateway.check_output(&mut control, &world, &c, &output),
        Ok(())
    );
    assert_eq!(gateway.broker().state(12), Some(ActionState::Prepared));
    assert_eq!(gateway.broker().snapshot().sequence(), later);
    let seen = world.observe();
    assert_eq!((seen.copy_calls, seen.remove_calls), (1, 1));
}

#[test]
fn interface_evidence_rechecks_the_bound_lease() {
    with_started_dispatch(|gateway, control, world, c| {
        dispatch_both(gateway, control, world, c);
        assert_reconciled(gateway, control, world, ActionState::Verified);
        let sequence = gateway.broker().snapshot().sequence();
        let usage = gateway.broker().purpose_usage(1);
        let output = MoveOutput {
            action_id: 7,
            status: ActionState::Verified,
            item_id: 10,
            processed_bytes: 5,
            evidence_ref: sequence,
        };
        assert_eq!(gateway.check_output(control, world, c, &output), Ok(()));

        let mut unrelated = Control::new([(1, units(1))], [((1, 1), units(1))]);
        let foreign_lease = unrelated.grant(c.target).unwrap();
        let foreign = MoveCall {
            lease: Some(&foreign_lease),
            ..*c
        };
        assert_eq!(
            gateway.check_output(control, world, &foreign, &output),
            Err(Error::Denied)
        );

        control.invalidate().unwrap();
        assert_eq!(
            gateway.check_output(control, world, c, &output),
            Err(Error::Stale)
        );
        assert_eq!(gateway.broker().snapshot().sequence(), sequence);
        assert_eq!(gateway.broker().purpose_usage(1), usage);
    });
}

#[test]
fn interface_conflict_does_not_disclose_another_subjects_key() {
    let (mut gateway, mut control, target) = setup();
    let audience = writable();
    let reference = request_ref(gateway.catalog(), audience, MOVE_NAME);
    let lease = control.grant(target).unwrap();
    let mut original = call(audience, &reference, Some(&lease));
    assert_prepared(&mut gateway, &mut control, &original);

    let state = gateway.broker().state(11);
    let sequence = gateway.broker().snapshot().sequence();

    original.fields[1].1 = Value::Id(8);
    assert_eq!(
        gateway.prepare(&mut control, &original),
        Err(Error::KeyConflict)
    );

    let (_, mut foreign_control, foreign_target) = setup();
    let foreign_lease = foreign_control.grant(foreign_target).unwrap();
    let mut changed = original;
    changed.lease = Some(&foreign_lease);
    assert_eq!(gateway.prepare(&mut control, &changed), Err(Error::Denied));

    control.invalidate().unwrap();
    changed.lease = Some(&lease);
    assert_eq!(gateway.prepare(&mut control, &changed), Err(Error::Stale));

    assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(1)));
    assert_eq!(gateway.broker().state(11), state);
    assert_eq!(gateway.broker().snapshot().sequence(), sequence);
}

#[test]
fn interface_pending_work_blocks_an_independent_move_until_resolution() {
    let mut gateway = Gateway::new(Catalog::reviewed());
    let mut control = Control::new([(1, units(2))], [((1, 1), units(1)), ((1, 2), units(1))]);
    let mut target = body();
    let world = World::new(target, Instant { boot_id: 1, ms: 10 });
    control.bind_world(&world).unwrap();
    let grant = control.grant(target).unwrap();
    let a = writable();
    let r = request_ref(gateway.catalog(), a, MOVE_NAME);
    let c = call(a, &r, Some(&grant));
    assert_prepared(&mut gateway, &mut control, &c);

    target.item.target.id = 11;
    target.task.task_id = 2;
    let other_grant = control.grant(target).unwrap();
    let mut other = call(a, &r, Some(&other_grant));
    other.target = target;
    other.envelope[1].1 = Value::Id(12);
    other.fields[0].1 = Value::Id(2);
    other.fields[1].1 = Value::Id(8);
    other.fields[2].1 = Value::Id(11);

    let assert_blocked = |gateway: &mut Gateway, control: &mut Control, request: &MoveCall<'_>| {
        let sequence = gateway.broker().snapshot().sequence();
        assert_eq!(gateway.prepare(control, request), Err(Error::Budget));
        assert_eq!(gateway.broker().snapshot().sequence(), sequence);
        assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(1)));
        assert_eq!(gateway.broker().state(11), Some(ActionState::Prepared));
        assert_eq!(gateway.broker().state(12), None);
    };
    assert_blocked(&mut gateway, &mut control, &other);

    let catalog = Catalog::assemble(2, &[Registration::reviewed()]);
    gateway.replace(&mut control, catalog).unwrap();
    let fresh_grant = control.grant(target).unwrap();
    let fresh_ref = request_ref(gateway.catalog(), a, MOVE_NAME);
    other.envelope[0].1 = Value::Ref(&fresh_ref);
    other.lease = Some(&fresh_grant);
    assert_blocked(&mut gateway, &mut control, &other);

    assert_reconciled(&mut gateway, &mut control, &world, ActionState::Cancelled);
    assert_eq!(
        gateway.prepare(&mut control, &other),
        Ok(Status {
            action_id: 8,
            status: ActionState::Prepared,
        })
    );
    assert_eq!(gateway.broker().state(12), Some(ActionState::Prepared));
    assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(1)));
}

#[test]
fn interface_over_budget_is_rejected_before_recording() {
    let (mut gateway, mut control, target) = setup();
    let world = World::new(target, Instant { boot_id: 1, ms: 10 });
    control.bind_world(&world).unwrap();
    let grant = control.grant(target).unwrap();
    let a = writable();
    let r = request_ref(gateway.catalog(), a, MOVE_NAME);
    let mut c = call(a, &r, Some(&grant));
    c.reservation = units(2);

    let sequence = gateway.broker().snapshot().sequence();
    assert_eq!(gateway.prepare(&mut control, &c), Err(Error::Budget));
    assert_eq!(gateway.broker().snapshot().sequence(), sequence);
    assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(0)));
    assert_eq!(gateway.broker().state(11), None);
}

#[test]
fn interface_only_explicit_same_key_retry_can_reopen_not_run() {
    with_started_dispatch(|gateway, control, world, original| {
        gateway.recover(control).unwrap();
        assert_reconciled(gateway, control, world, ActionState::NotRun);
        let seen = world.observe();
        assert_eq!((seen.copy_calls, seen.remove_calls), (0, 0));

        let confirmation = control.confirm_resume().unwrap();
        let resume = hormia_os::broker::ResumeRequest {
            id: 1,
            version: Some(1),
            expected: control.epoch(),
            confirmation: Some(&confirmation),
        };
        control.resume(gateway.broker(), true, resume).unwrap();

        let a = writable();
        let new_ref = request_ref(gateway.catalog(), a, MOVE_NAME);
        let new_lease = control.grant(original.target).unwrap();
        let mut new_call = call(a, &new_ref, Some(&new_lease));
        assert_eq!(
            gateway.prepare(control, &new_call),
            Ok(Status {
                action_id: 7,
                status: ActionState::NotRun,
            })
        );

        new_call.fields[1].1 = Value::Id(8);
        assert_eq!(gateway.retry(control, &new_call), Err(Error::KeyConflict));
        new_call.fields[1].1 = Value::Id(7);
        new_call.reservation = units(0);
        assert_eq!(gateway.retry(control, &new_call), Err(Error::Budget));
        new_call.reservation = units(1);

        let stale_call = MoveCall {
            envelope: original.envelope,
            ..new_call
        };
        assert_eq!(gateway.retry(control, &stale_call), Err(Error::Stale));
        assert_eq!(gateway.broker().state(11), Some(ActionState::NotRun));
        assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(0)));

        assert_eq!(
            gateway.retry(control, &new_call),
            Ok(Status {
                action_id: 7,
                status: ActionState::Prepared,
            })
        );
        assert_eq!(
            gateway.broker().purpose_usage(1),
            (
                Budget {
                    retries: 1,
                    ..units(0)
                },
                units(1)
            )
        );
        assert_eq!(gateway.retry(control, &new_call), Err(Error::Stale));
        assert_eq!(
            gateway.start(control, world, &new_call),
            Ok(ActionState::Started)
        );
        dispatch_both(gateway, control, world, &new_call);
        assert_reconciled(gateway, control, world, ActionState::Verified);
    });
}

#[test]
fn interface_lost_admission_and_unreadable_control_preserve_the_pin() {
    let (mut gateway, mut control, world, grant) = bound_dispatch();
    let a = writable();
    let r = request_ref(gateway.catalog(), a, MOVE_NAME);
    let c = call(a, &r, Some(&grant));

    control.lose_checkpoint_response_at(1);
    assert_eq!(gateway.prepare(&mut control, &c), Err(Error::Unavailable));
    control.set_stored_control_version(None);
    assert!(matches!(
        gateway.recover(&mut control),
        Err(Error::Unavailable)
    ));
    let seen = world.observe();
    assert_eq!((seen.copy_calls, seen.remove_calls), (0, 0));

    control.set_stored_control_version(Some(2));
    gateway.recover(&mut control).unwrap();
    assert_eq!(gateway.broker().state(11), Some(ActionState::Prepared));
    assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(1)));
    assert_eq!(gateway.start(&mut control, &world, &c), Err(Error::Stale));
    assert_reconciled(&mut gateway, &mut control, &world, ActionState::Cancelled);
    let seen = world.observe();
    assert_eq!((seen.copy_calls, seen.remove_calls), (0, 0));
    assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(0)));
}

fn check_policy_boundary(step: u8) {
    let (mut gateway, mut control, mut world, grant) = bound_dispatch();
    let mut a = writable();
    let r = request_ref(gateway.catalog(), a, MOVE_NAME);
    let c = call(a, &r, Some(&grant));
    assert_prepared(&mut gateway, &mut control, &c);

    let pending = if step == 0 {
        ActionState::Prepared
    } else {
        assert_eq!(
            gateway.start(&mut control, &world, &c),
            Ok(ActionState::Started)
        );
        ActionState::Started
    };
    let counts = if step == 2 {
        world.set_meter(Meter::Exact(units(1)));
        gateway
            .effect(&mut control, &mut world, &c, Stage::Copy)
            .unwrap();
        (1, 0)
    } else {
        (0, 0)
    };
    let records = gateway.broker().snapshot().sequence();

    a.policy = 2;
    let fresh = request_ref(gateway.catalog(), a, MOVE_NAME);
    let changed = call(a, &fresh, Some(&grant));
    let mut attempt = |request: &MoveCall<'_>| match step {
        0 => gateway.start(&mut control, &world, request).map(|_| ()),
        1 => gateway.effect(&mut control, &mut world, request, Stage::Copy),
        _ => gateway.effect(&mut control, &mut world, request, Stage::Remove),
    };
    assert_eq!(attempt(&changed), Err(Error::Stale));
    assert!(matches!(attempt(&c), Err(Error::Stale | Error::Denied)));

    let broker = gateway.broker();
    assert_eq!(broker.snapshot().sequence(), records);
    assert_eq!(broker.purpose_usage(1), (units(0), units(1)));
    assert_eq!(broker.state(11), Some(pending));
    let seen = world.observe();
    assert_eq!((seen.copy_calls, seen.remove_calls), counts);
}

#[test]
fn interface_policy_change_blocks_start() {
    check_policy_boundary(0);
}

#[test]
fn interface_policy_change_blocks_copy() {
    check_policy_boundary(1);
}

#[test]
fn interface_policy_change_blocks_remove() {
    check_policy_boundary(2);
}

#[test]
fn interface_foreign_subject_cannot_distinguish_pending_keys() {
    let (mut gateway, mut control, world, grant) = bound_dispatch();
    let a = writable();
    let r = request_ref(gateway.catalog(), a, MOVE_NAME);
    let original = call(a, &r, Some(&grant));
    assert_prepared(&mut gateway, &mut control, &original);
    let sequence = gateway.broker().snapshot().sequence();

    let mut changed = original;
    changed.audience.destination = 31;
    changed.target.destination.id = 31;
    changed.fields[5].1 = Value::Id(31);
    let redirected = request_ref(gateway.catalog(), changed.audience, MOVE_NAME);
    let redirected_grant = control.grant(changed.target).unwrap();
    changed.envelope[0].1 = Value::Ref(&redirected);
    changed.lease = Some(&redirected_grant);

    for base in [changed, original] {
        let mut probe = base;
        probe.audience.subject = 2;
        let fresh = request_ref(gateway.catalog(), probe.audience, MOVE_NAME);
        probe.envelope[0].1 = Value::Ref(&fresh);
        probe.fields[1].1 = Value::Id(8);
        let occupied = gateway.prepare(&mut control, &probe);
        probe.envelope[1].1 = Value::Id(12);
        let empty = gateway.prepare(&mut control, &probe);
        assert_eq!(occupied, empty);
        assert_eq!(occupied, Err(Error::Denied));
        assert_eq!(empty, Err(Error::Denied));
    }

    assert_eq!(gateway.broker().snapshot().sequence(), sequence);
    assert_eq!(gateway.broker().state(11), Some(ActionState::Prepared));
    assert_eq!(gateway.broker().state(12), None);
    assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(1)));
    let seen = world.observe();
    assert_eq!((seen.copy_calls, seen.remove_calls), (0, 0));

    assert_prepared(&mut gateway, &mut control, &original);
    assert_eq!(
        gateway.prepare(&mut control, &changed),
        Err(Error::KeyConflict)
    );
    assert_reconciled(&mut gateway, &mut control, &world, ActionState::Cancelled);

    let foreign = Audience { subject: 2, ..a };
    let fresh = request_ref(gateway.catalog(), foreign, MOVE_NAME);
    let mut target = body();
    target.item.target.id = 11;
    target.task.task_id = 2;
    let next_grant = control.grant(target).unwrap();
    let mut next = call(foreign, &fresh, Some(&next_grant));
    next.target = target;
    next.envelope[1].1 = Value::Id(12);
    next.fields[1].1 = Value::Id(8);
    for (name, value) in &mut next.fields {
        match *name {
            "task" | "task_id" => *value = Value::Id(2),
            "item" | "item_id" => *value = Value::Id(11),
            _ => {}
        }
    }
    assert_eq!(
        gateway.prepare(&mut control, &next),
        Ok(Status {
            action_id: 8,
            status: ActionState::Prepared,
        })
    );
}

fn resume_after_recovery(gateway: &Gateway, control: &mut Control, id: u64) {
    let confirmation = control.confirm_resume().unwrap();
    let resume = hormia_os::broker::ResumeRequest {
        id,
        version: Some(1),
        expected: control.epoch(),
        confirmation: Some(&confirmation),
    };
    control.resume(gateway.broker(), true, resume).unwrap();
}

#[test]
fn interface_recovery_drops_only_unconfirmed_admission() {
    for fail_record in [true, false] {
        for (key, action_id) in [(11, 8), (12, 7)] {
            let (mut gateway, mut control, world, grant) = bound_dispatch();
            let a = writable();
            let r = request_ref(gateway.catalog(), a, MOVE_NAME);
            let c = call(a, &r, Some(&grant));
            if fail_record {
                control.fail_record_at(1);
            } else {
                control.interrupt_checkpoint_at(1);
            }
            assert_eq!(gateway.prepare(&mut control, &c), Err(Error::Unavailable));
            gateway.recover(&mut control).unwrap();
            assert_eq!(gateway.broker().state(11), None);
            assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(0)));
            assert_eq!(gateway.broker().snapshot().sequence(), 0);

            resume_after_recovery(&gateway, &mut control, 1);
            let r = request_ref(gateway.catalog(), a, MOVE_NAME);
            let grant = control.grant(c.target).unwrap();
            let mut c = call(a, &r, Some(&grant));
            c.envelope[1].1 = Value::Id(key);
            c.fields[1].1 = Value::Id(action_id);
            assert_eq!(
                gateway.prepare(&mut control, &c),
                Ok(Status {
                    action_id,
                    status: ActionState::Prepared,
                })
            );
            assert_eq!(gateway.broker().state(key), Some(ActionState::Prepared));
            assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(1)));
            let seen = world.observe();
            assert_eq!((seen.copy_calls, seen.remove_calls), (0, 0));
        }
    }
}

#[test]
fn interface_recovery_keeps_confirmed_admission_after_lost_reply() {
    let (mut gateway, mut control, world, grant) = bound_dispatch();
    let a = writable();
    let r = request_ref(gateway.catalog(), a, MOVE_NAME);
    let c = call(a, &r, Some(&grant));
    control.lose_checkpoint_response_at(1);
    assert_eq!(gateway.prepare(&mut control, &c), Err(Error::Unavailable));

    control.set_stored_control_version(None);
    assert!(gateway.recover(&mut control).is_err());
    control.set_stored_control_version(Some(2));
    gateway.recover(&mut control).unwrap();
    assert_eq!(gateway.broker().state(11), Some(ActionState::Prepared));
    assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(1)));
    assert_reconciled(&mut gateway, &mut control, &world, ActionState::Cancelled);

    resume_after_recovery(&gateway, &mut control, 1);
    let r = request_ref(gateway.catalog(), a, MOVE_NAME);
    let grant = control.grant(c.target).unwrap();
    let mut c = call(a, &r, Some(&grant));
    assert_eq!(
        gateway.prepare(&mut control, &c),
        Ok(Status {
            action_id: 7,
            status: ActionState::Cancelled,
        })
    );
    c.fields[1].1 = Value::Id(8);
    assert_eq!(gateway.prepare(&mut control, &c), Err(Error::KeyConflict));
    let seen = world.observe();
    assert_eq!((seen.copy_calls, seen.remove_calls), (0, 0));
}

#[test]
fn interface_recovery_pins_only_the_verified_transition() {
    let charged = (units(1), units(0));
    for (offset, state, usage) in [
        (1, ActionState::Checking, (units(0), units(1))),
        (2, ActionState::Verified, charged),
    ] {
        let mut gateway = Gateway::new(Catalog::reviewed());
        let mut control = Control::new([(1, units(2))], [((1, 1), units(1)), ((1, 2), units(1))]);
        let target = body();
        let mut world = World::new(target, Instant { boot_id: 1, ms: 10 });
        control.bind_world(&world).unwrap();
        let grant = control.grant(target).unwrap();
        let a = writable();
        let r = request_ref(gateway.catalog(), a, MOVE_NAME);
        let c = call(a, &r, Some(&grant));
        assert_prepared(&mut gateway, &mut control, &c);
        assert_eq!(
            gateway.start(&mut control, &world, &c),
            Ok(ActionState::Started)
        );
        dispatch_both(&mut gateway, &mut control, &mut world, &c);

        let before = gateway.broker().snapshot().sequence();
        control.lose_checkpoint_response_at(before + offset);
        assert_eq!(
            gateway.reconcile(&mut control, &world, 11),
            Err(Error::Unavailable)
        );
        gateway.recover(&mut control).unwrap();
        assert_eq!(gateway.broker().state(11), Some(state));
        assert_eq!(gateway.broker().snapshot().sequence(), before + offset);
        assert_eq!(gateway.broker().purpose_usage(1), usage);
        assert_reconciled(&mut gateway, &mut control, &world, ActionState::Verified);
        assert_eq!(gateway.broker().snapshot().sequence(), before + 2);
        assert_eq!(gateway.broker().purpose_usage(1), charged);

        resume_after_recovery(&gateway, &mut control, 1);
        let grant = control.grant(target).unwrap();
        let r = request_ref(gateway.catalog(), a, MOVE_NAME);
        let c = call(a, &r, Some(&grant));
        let output = MoveOutput {
            action_id: 7,
            status: ActionState::Verified,
            item_id: 10,
            processed_bytes: 5,
            evidence_ref: before + 2,
        };
        assert_eq!(
            gateway.check_output(&mut control, &world, &c, &output),
            Ok(())
        );
        let checking = MoveOutput {
            evidence_ref: before + 1,
            ..output
        };
        assert_eq!(
            gateway.check_output(&mut control, &world, &c, &checking),
            Err(Error::Unknown)
        );

        let mut second = target;
        second.item.target.id = 11;
        second.task.task_id = 2;
        let other_grant = control.grant(second).unwrap();
        let mut other = call(a, &r, Some(&other_grant));
        other.target = second;
        other.envelope[1].1 = Value::Id(12);
        other.fields[0].1 = Value::Id(2);
        other.fields[1].1 = Value::Id(8);
        other.fields[2].1 = Value::Id(11);
        assert_eq!(
            gateway.prepare(&mut control, &other),
            Ok(Status {
                action_id: 8,
                status: ActionState::Prepared,
            })
        );
        assert_eq!(gateway.broker().purpose_usage(1), (units(1), units(1)));
        assert_reconciled(&mut gateway, &mut control, &world, ActionState::Verified);
        assert_eq!(gateway.broker().purpose_usage(1), (units(1), units(1)));
        assert_eq!(
            gateway.reconcile(&mut control, &world, 12).unwrap().status,
            ActionState::Cancelled
        );
        let later = gateway.broker().snapshot().sequence();
        assert!(later > before + 2);
        assert_eq!(gateway.broker().purpose_usage(1), charged);

        gateway.recover(&mut control).unwrap();
        resume_after_recovery(&gateway, &mut control, 2);
        let grant = control.grant(target).unwrap();
        let r = request_ref(gateway.catalog(), a, MOVE_NAME);
        let c = call(a, &r, Some(&grant));
        let forged = MoveOutput {
            evidence_ref: later,
            ..output
        };
        assert_eq!(
            gateway.check_output(&mut control, &world, &c, &forged),
            Err(Error::Unknown)
        );
        assert_eq!(
            gateway.check_output(&mut control, &world, &c, &output),
            Ok(())
        );
        assert_eq!(gateway.broker().purpose_usage(1), charged);
        let seen = world.observe();
        assert_eq!((seen.copy_calls, seen.remove_calls), (1, 1));
    }
}

#[test]
fn interface_move_envelope_shape_precedes_reference_freshness() {
    let (mut gateway, mut control, mut world, grant) = bound_dispatch();
    let a = writable();
    let r = request_ref(gateway.catalog(), a, MOVE_NAME);
    let other_ref = request_ref(&Catalog::reviewed(), a, MOVE_NAME);
    let mut valid = call(a, &r, Some(&grant));
    assert_prepared(&mut gateway, &mut control, &valid);

    let cap = valid.envelope[0];
    let key = ("key", Value::Ref(&other_ref));
    for envelope in [[cap, key], [key, cap]] {
        let bad = MoveCall { envelope, ..valid };
        assert!(matches!(
            gateway.catalog().request(a, &bad.envelope, &bad.fields),
            Err(Error::Invalid)
        ));
        assert_eq!(gateway.prepare(&mut control, &bad), Err(Error::Invalid));
        assert_eq!(gateway.retry(&mut control, &bad), Err(Error::Invalid));
        assert_eq!(
            gateway.start(&mut control, &world, &bad),
            Err(Error::Invalid)
        );
        assert_eq!(
            gateway.effect(&mut control, &mut world, &bad, Stage::Copy),
            Err(Error::Invalid)
        );
    }

    let stale = call(a, &other_ref, Some(&grant));
    assert_eq!(gateway.retry(&mut control, &stale), Err(Error::Stale));
    assert_eq!(
        gateway.start(&mut control, &world, &stale),
        Err(Error::Stale)
    );
    assert_eq!(
        gateway.effect(&mut control, &mut world, &stale, Stage::Copy),
        Err(Error::Stale)
    );
    let seen = world.observe();
    assert_eq!((seen.copy_calls, seen.remove_calls), (0, 0));
    assert_eq!(gateway.broker().state(11), Some(ActionState::Prepared));
    assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(1)));

    valid.envelope.swap(0, 1);
    assert_prepared(&mut gateway, &mut control, &valid);
    assert_eq!(
        gateway.start(&mut control, &world, &valid),
        Ok(ActionState::Started)
    );
    world.set_meter(Meter::Exact(units(1)));
    gateway
        .effect(&mut control, &mut world, &valid, Stage::Copy)
        .unwrap();
    let seen = world.observe();
    assert_eq!((seen.copy_calls, seen.remove_calls), (1, 0));
}

#[test]
fn interface_remove_checkpoint_classifies_lost_and_unconfirmed_replies() {
    for confirmed in [true, false] {
        with_started_dispatch(|gateway, control, world, c| {
            world.set_meter(Meter::Exact(units(1)));
            gateway.effect(control, world, c, Stage::Copy).unwrap();
            let next = gateway.broker().snapshot().sequence() + 1;
            if confirmed {
                control.lose_checkpoint_response_at(next);
            } else {
                control.interrupt_checkpoint_at(next);
            }
            assert_eq!(
                gateway.effect(control, world, c, Stage::Remove),
                Err(Error::Unknown)
            );
            let assert_moved = |world: &World| {
                let seen = world.observe();
                assert_eq!((seen.copy_calls, seen.remove_calls), (1, 1));
                assert_eq!(seen.source, None);
                assert_eq!(seen.destination, Some(c.target.item));
            };
            assert_moved(world);
            assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(1)));
            assert_eq!(gateway.broker().state(11), Some(ActionState::Started));
            assert!(gateway.effect(control, world, c, Stage::Remove).is_err());
            assert_moved(world);

            gateway.recover(control).unwrap();
            assert_eq!(
                gateway.broker().snapshot().sequence(),
                if confirmed { next } else { next - 1 }
            );
            assert_moved(world);
            assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(1)));
            assert_reconciled(gateway, control, world, ActionState::Verified);
            let settled = gateway.broker().snapshot().sequence();
            assert_eq!(gateway.broker().purpose_usage(1), (units(1), units(0)));
            assert_reconciled(gateway, control, world, ActionState::Verified);
            assert_eq!(gateway.broker().snapshot().sequence(), settled);
            assert_eq!(gateway.broker().purpose_usage(1), (units(1), units(0)));
            assert_moved(world);
        });
    }
}

#[test]
fn interface_copy_checkpoint_is_unknown_but_prestart_failure_is_unavailable() {
    let (mut gateway, mut control, world, grant) = bound_dispatch();
    let a = writable();
    let r = request_ref(gateway.catalog(), a, MOVE_NAME);
    let c = call(a, &r, Some(&grant));
    assert_prepared(&mut gateway, &mut control, &c);
    let next = gateway.broker().snapshot().sequence() + 1;
    control.fail_record_at(next);
    assert_eq!(
        gateway.start(&mut control, &world, &c),
        Err(Error::Unavailable)
    );
    assert_eq!(gateway.broker().state(11), Some(ActionState::Prepared));
    let seen = world.observe();
    assert_eq!((seen.copy_calls, seen.remove_calls), (0, 0));

    with_started_dispatch(|gateway, control, world, c| {
        let next = gateway.broker().snapshot().sequence() + 1;
        control.lose_checkpoint_response_at(next);
        assert_eq!(
            gateway.effect(control, world, c, Stage::Copy),
            Err(Error::Unknown)
        );
        assert!(gateway.effect(control, world, c, Stage::Remove).is_err());
        let seen = world.observe();
        assert_eq!((seen.copy_calls, seen.remove_calls), (1, 0));
        assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(1)));
        gateway.recover(control).unwrap();
        assert_reconciled(gateway, control, world, ActionState::Review);
        let seen = world.observe();
        assert_eq!((seen.copy_calls, seen.remove_calls), (1, 0));
    });
}

#[test]
fn interface_owner_replay_and_conflict_survive_later_foreign_reservation() {
    let (mut gateway, mut control, world, grant) = bound_dispatch();
    let a = writable();
    let r = request_ref(gateway.catalog(), a, MOVE_NAME);
    let original = call(a, &r, Some(&grant));
    assert_prepared(&mut gateway, &mut control, &original);
    assert_reconciled(&mut gateway, &mut control, &world, ActionState::Cancelled);

    let mut target = original.target;
    target.destination.id = 31;
    let mut changed = a;
    changed.destination = 31;
    let mut other = changed;
    other.subject = 2;
    let other_ref = request_ref(gateway.catalog(), other, MOVE_NAME);
    let other_grant = control.grant(target).unwrap();
    let mut foreign = call(other, &other_ref, Some(&other_grant));
    foreign.target = target;
    foreign.envelope[1].1 = Value::Id(12);
    foreign.fields[1].1 = Value::Id(8);
    foreign.fields[5].1 = Value::Id(31);
    assert_eq!(
        gateway.prepare(&mut control, &foreign),
        Ok(Status {
            action_id: 8,
            status: ActionState::Prepared,
        })
    );

    let sequence = gateway.broker().snapshot().sequence();
    assert_eq!(
        gateway.prepare(&mut control, &original),
        Ok(Status {
            action_id: 7,
            status: ActionState::Cancelled,
        })
    );
    let changed_ref = request_ref(gateway.catalog(), changed, MOVE_NAME);
    let changed_grant = control.grant(target).unwrap();
    let mut conflict = call(changed, &changed_ref, Some(&changed_grant));
    conflict.target = target;
    conflict.fields[5].1 = Value::Id(31);
    assert_eq!(
        gateway.prepare(&mut control, &conflict),
        Err(Error::KeyConflict)
    );
    assert_eq!(gateway.broker().snapshot().sequence(), sequence);
    assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(1)));
    let seen = world.observe();
    assert_eq!((seen.copy_calls, seen.remove_calls), (0, 0));
}

#[test]
fn interface_policy_replay_is_read_only() {
    for step in 0..3 {
        let (mut gateway, mut control, mut world, grant) = bound_dispatch();
        let a = writable();
        let r = request_ref(gateway.catalog(), a, MOVE_NAME);
        let original = call(a, &r, Some(&grant));
        assert_prepared(&mut gateway, &mut control, &original);
        let status = if step == 0 {
            ActionState::Prepared
        } else {
            assert_eq!(
                gateway.start(&mut control, &world, &original),
                Ok(ActionState::Started)
            );
            ActionState::Started
        };
        if step == 2 {
            world.set_meter(Meter::Exact(units(1)));
            gateway
                .effect(&mut control, &mut world, &original, Stage::Copy)
                .unwrap();
        }
        let sequence = gateway.broker().snapshot().sequence();
        control.invalidate().unwrap();
        let current = Audience { policy: 2, ..a };
        control.set_policy_version(current.policy).unwrap();
        let fresh = request_ref(gateway.catalog(), current, MOVE_NAME);
        let renewed = control.grant(body()).unwrap();
        let replay = call(current, &fresh, Some(&renewed));
        let epoch = control.epoch();
        assert_eq!(
            gateway.prepare(&mut control, &replay),
            Ok(Status {
                action_id: 7,
                status
            })
        );
        assert_eq!(control.epoch(), epoch);
        assert_eq!(gateway.broker().snapshot().sequence(), sequence);
        assert_eq!(gateway.broker().state(11), Some(status));
        assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(1)));
        let attempt = match step {
            0 => gateway.start(&mut control, &world, &replay).map(|_| ()),
            1 => gateway.effect(&mut control, &mut world, &replay, Stage::Copy),
            _ => gateway.effect(&mut control, &mut world, &replay, Stage::Remove),
        };
        assert_eq!(attempt, Err(Error::Stale));
        assert_eq!(gateway.broker().snapshot().sequence(), sequence);
        let seen = world.observe();
        assert_eq!(
            (seen.copy_calls, seen.remove_calls),
            (u64::from(step == 2), 0)
        );
    }
}

#[test]
fn interface_absent_admission_forgets_policy() {
    let (mut gateway, mut control, world, grant) = bound_dispatch();
    let a = writable();
    let r = request_ref(gateway.catalog(), a, MOVE_NAME);
    control.fail_record_at(1);
    assert_eq!(
        gateway.prepare(&mut control, &call(a, &r, Some(&grant))),
        Err(Error::Unavailable)
    );
    assert_eq!(gateway.broker().state(11), None);
    assert_eq!(gateway.broker().snapshot().sequence(), 0);
    assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(0)));

    control.invalidate().unwrap();
    let current = Audience { policy: 2, ..a };
    control.set_policy_version(current.policy).unwrap();
    let fresh = request_ref(gateway.catalog(), current, MOVE_NAME);
    let renewed = control.grant(body()).unwrap();
    let request = call(current, &fresh, Some(&renewed));
    let epoch = control.epoch();
    for _ in 0..2 {
        assert_prepared(&mut gateway, &mut control, &request);
        assert_eq!(gateway.broker().snapshot().sequence(), 1);
        assert_eq!(control.epoch(), epoch);
    }
    assert_eq!(
        gateway.start(&mut control, &world, &request),
        Ok(ActionState::Started)
    );
    let seen = world.observe();
    assert_eq!((seen.copy_calls, seen.remove_calls), (0, 0));
}

#[test]
fn interface_uncertain_admission_waits_for_recovery() {
    for confirmed in [false, true] {
        let (mut gateway, mut control, world, grant) = bound_dispatch();
        let a = writable();
        let r = request_ref(gateway.catalog(), a, MOVE_NAME);
        let request = call(a, &r, Some(&grant));
        if confirmed {
            control.lose_checkpoint_response_at(1);
        } else {
            control.interrupt_checkpoint_at(1);
        }
        for _ in 0..2 {
            assert_eq!(
                gateway.prepare(&mut control, &request),
                Err(Error::Unavailable)
            );
            assert_eq!(gateway.broker().snapshot().sequence(), 0);
        }
        for _ in 0..2 {
            gateway.recover(&mut control).unwrap();
            assert_eq!(
                gateway.broker().state(11),
                confirmed.then_some(ActionState::Prepared)
            );
            assert_eq!(gateway.broker().snapshot().sequence(), u64::from(confirmed));
            assert_eq!(
                gateway.broker().purpose_usage(1),
                (units(0), units(u64::from(confirmed)))
            );
        }
        if confirmed {
            for _ in 0..2 {
                assert_reconciled(&mut gateway, &mut control, &world, ActionState::Cancelled);
                assert_eq!(gateway.broker().snapshot().sequence(), 2);
                assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(0)));
            }
        }
        let seen = world.observe();
        assert_eq!((seen.copy_calls, seen.remove_calls), (0, 0));
    }
}

#[test]
fn interface_bound_generation_conflicts() {
    let (mut gateway, mut control, mut world, grant) = bound_dispatch();
    let a = writable();
    let r = request_ref(gateway.catalog(), a, MOVE_NAME);
    let request = call(a, &r, Some(&grant));
    let mut changed = request;
    changed.fields[3].1 = Value::Id(2);
    assert_eq!(gateway.prepare(&mut control, &changed), Err(Error::Stale));
    assert_prepared(&mut gateway, &mut control, &request);
    let sequence = gateway.broker().snapshot().sequence();
    let mut unbound = changed;
    unbound.envelope[1].1 = Value::Id(12);
    assert_eq!(gateway.prepare(&mut control, &unbound), Err(Error::Stale));
    for (generation, error) in [(2, Error::KeyConflict), (0, Error::Invalid)] {
        changed.fields[3].1 = Value::Id(generation);
        assert_eq!(gateway.prepare(&mut control, &changed), Err(error));
        assert_eq!(gateway.retry(&mut control, &changed), Err(error));
        assert_eq!(gateway.start(&mut control, &world, &changed), Err(error));
        assert_eq!(
            gateway.effect(&mut control, &mut world, &changed, Stage::Copy),
            Err(error)
        );
    }
    assert_eq!(gateway.broker().state(11), Some(ActionState::Prepared));
    assert_eq!(gateway.broker().snapshot().sequence(), sequence);
    assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(1)));
    let seen = world.observe();
    assert_eq!((seen.copy_calls, seen.remove_calls), (0, 0));
}

#[test]
fn interface_replaced_generation_is_stale() {
    for replacement in 0..3 {
        let (mut gateway, mut control, target) = setup();
        let mut actual = target;
        match replacement {
            0 => actual.item.target.generation += 1,
            1 => actual.source.generation += 1,
            _ => actual.destination.generation += 1,
        }
        let world = World::new(actual, Instant { boot_id: 1, ms: 10 });
        control.bind_world(&world).unwrap();
        let grant = control.grant(target).unwrap();
        let a = writable();
        let r = request_ref(gateway.catalog(), a, MOVE_NAME);
        let request = call(a, &r, Some(&grant));
        assert_prepared(&mut gateway, &mut control, &request);
        assert_eq!(
            gateway.start(&mut control, &world, &request),
            Err(Error::Stale)
        );
        assert_eq!(gateway.broker().state(11), Some(ActionState::Cancelled));
        assert_eq!(gateway.broker().snapshot().sequence(), 2);
        assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(0)));
        let seen = world.observe();
        assert_eq!((seen.copy_calls, seen.remove_calls), (0, 0));
    }
}

#[test]
fn interface_failed_cancellation_is_unavailable() {
    for replaced in [false, true] {
        let (mut gateway, mut control, mut world, grant) = bound_dispatch();
        let a = writable();
        let r = request_ref(gateway.catalog(), a, MOVE_NAME);
        let request = call(a, &r, Some(&grant));
        assert_prepared(&mut gateway, &mut control, &request);
        if replaced {
            let mut parent = body().source;
            parent.generation += 1;
            world.replace_source_parent(parent);
            control.fail_record_at(2);
            assert_eq!(
                gateway.start(&mut control, &world, &request),
                Err(Error::Unavailable)
            );
            assert_eq!(gateway.broker().state(11), Some(ActionState::Prepared));
            assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(1)));
        } else {
            world.set_effect_preconditions(true, true, false);
            assert_eq!(
                gateway.start(&mut control, &world, &request),
                Ok(ActionState::Cancelled)
            );
            assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(0)));
        }
        let seen = world.observe();
        assert_eq!((seen.copy_calls, seen.remove_calls), (0, 0));
    }
}

#[test]
fn interface_renewed_policy_retry() {
    with_started_dispatch(|gateway, control, world, original| {
        gateway.recover(control).unwrap();
        assert_reconciled(gateway, control, world, ActionState::NotRun);
        let current = Audience {
            policy: 2,
            ..original.audience
        };
        let r = request_ref(gateway.catalog(), current, MOVE_NAME);
        let stopped = call(current, &r, original.lease);
        assert_eq!(gateway.retry(control, &stopped), Err(Error::Stopped));
        resume_after_recovery(gateway, control, 1);

        let previous = control.grant(original.target).unwrap();
        let previous_ref = request_ref(gateway.catalog(), original.audience, MOVE_NAME);
        let previous_call = call(original.audience, &previous_ref, Some(&previous));
        assert_eq!(
            gateway.prepare(control, &previous_call),
            Ok(Status {
                action_id: 7,
                status: ActionState::NotRun,
            })
        );
        let sequence = gateway.broker().snapshot().sequence();
        control.invalidate().unwrap();
        assert_eq!(
            gateway.retry(control, &call(current, &r, Some(&previous))),
            Err(Error::Stale)
        );
        assert_eq!(gateway.broker().snapshot().sequence(), sequence);
        assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(0)));

        control.set_policy_version(current.policy).unwrap();
        let renewed = control.grant(original.target).unwrap();
        let fresh = call(current, &r, Some(&renewed));
        assert_eq!(
            gateway.retry(control, &fresh),
            Ok(Status {
                action_id: 7,
                status: ActionState::Prepared,
            })
        );
        assert_eq!(
            gateway.start(control, world, &fresh),
            Ok(ActionState::Started)
        );
        dispatch_both(gateway, control, world, &fresh);
        assert_reconciled(gateway, control, world, ActionState::Verified);
    });
}

fn check_retry_policy(queried: bool) {
    for revised in [false, true] {
        with_started_dispatch(|gateway, control, world, original| {
            assert_reconciled(gateway, control, world, ActionState::NotRun);
            if revised {
                // A general revision revokes grants but does not select a policy.
                control.invalidate().unwrap();
            }
            let lease = control.grant(original.target).unwrap();
            let same = MoveCall {
                lease: Some(&lease),
                ..*original
            };
            let epoch = control.epoch();
            let sequence = gateway.broker().snapshot().sequence();
            if queried {
                assert_eq!(
                    gateway.prepare(control, &same),
                    Ok(Status {
                        action_id: 7,
                        status: ActionState::NotRun,
                    })
                );
            }
            let changed = Audience {
                policy: 2,
                ..original.audience
            };
            let r = request_ref(gateway.catalog(), changed, MOVE_NAME);
            let request = call(changed, &r, Some(&lease));
            assert_eq!(gateway.retry(control, &request), Err(Error::Stale));
            assert_eq!(control.epoch(), epoch);
            assert_eq!(gateway.broker().snapshot().sequence(), sequence);
            assert_eq!(gateway.broker().state(11), Some(ActionState::NotRun));
            assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(0)));
            let seen = world.observe();
            assert_eq!((seen.copy_calls, seen.remove_calls), (0, 0));
            assert_eq!(seen.source, Some(original.target.item));
            assert_eq!(seen.destination, None);
            assert_eq!(
                gateway.retry(control, &same),
                Ok(Status {
                    action_id: 7,
                    status: ActionState::Prepared,
                })
            );
            assert_eq!(
                gateway.start(control, world, &same),
                Ok(ActionState::Started)
            );
            dispatch_both(gateway, control, world, &same);
            assert_reconciled(gateway, control, world, ActionState::Verified);
        });
    }
}

#[test]
fn queried_lease() {
    check_retry_policy(true);
}

#[test]
fn unused_lease() {
    check_retry_policy(false);
}

#[test]
fn policy_reissue() {
    let (mut gateway, mut control, mut world, lease) = bound_dispatch();
    let a = writable();
    let changed = Audience { policy: 37, ..a };
    let next = request_ref(gateway.catalog(), changed, MOVE_NAME);
    let mismatch = call(changed, &next, Some(&lease));
    let epoch = control.epoch();
    assert_eq!(gateway.prepare(&mut control, &mismatch), Err(Error::Stale));
    assert_eq!(control.epoch(), epoch);
    assert_eq!(gateway.broker().snapshot().sequence(), 0);
    assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(0)));
    let r = request_ref(gateway.catalog(), a, MOVE_NAME);
    let original = call(a, &r, Some(&lease));
    assert_prepared(&mut gateway, &mut control, &original);
    assert_eq!(
        gateway.start(&mut control, &world, &original),
        Ok(ActionState::Started)
    );
    assert_reconciled(&mut gateway, &mut control, &world, ActionState::NotRun);

    let sequence = gateway.broker().snapshot().sequence();
    let unused = control.grant(original.target).unwrap();
    let previous = call(a, &r, Some(&unused));
    assert_eq!(control.set_policy_version(0), Err(Error::Invalid));
    assert_eq!(control.epoch(), epoch);
    control.set_policy_version(changed.policy).unwrap();
    assert_eq!(control.epoch().control_seq, epoch.control_seq + 1);
    assert_eq!(gateway.retry(&mut control, &previous), Err(Error::Stale));
    assert_eq!(
        gateway.retry(&mut control, &call(changed, &next, Some(&unused))),
        Err(Error::Stale)
    );
    // Restoring the same policy number cannot restore an earlier grant.
    control.set_policy_version(a.policy).unwrap();
    assert_eq!(gateway.retry(&mut control, &previous), Err(Error::Stale));
    control.set_policy_version(changed.policy).unwrap();
    let renewed = control.grant(original.target).unwrap();
    let fresh = call(changed, &next, Some(&renewed));
    let epoch = control.epoch();
    control.set_policy_version(changed.policy).unwrap();
    assert_eq!(
        gateway.retry(&mut control, &call(a, &r, Some(&renewed))),
        Err(Error::Stale)
    );
    assert_eq!(
        gateway.prepare(&mut control, &fresh),
        Ok(Status {
            action_id: 7,
            status: ActionState::NotRun
        })
    );
    assert_eq!(control.epoch(), epoch);
    assert_eq!(gateway.broker().snapshot().sequence(), sequence);
    assert_eq!(gateway.broker().state(11), Some(ActionState::NotRun));
    assert_eq!(gateway.broker().purpose_usage(1), (units(0), units(0)));
    let seen = world.observe();
    assert_eq!((seen.copy_calls, seen.remove_calls), (0, 0));
    assert_eq!(
        gateway.retry(&mut control, &fresh),
        Ok(Status {
            action_id: 7,
            status: ActionState::Prepared
        })
    );
    assert_eq!(
        gateway.start(&mut control, &world, &fresh),
        Ok(ActionState::Started)
    );
    dispatch_both(&mut gateway, &mut control, &mut world, &fresh);
    assert_reconciled(&mut gateway, &mut control, &world, ActionState::Verified);

    control.stop().unwrap();
    assert_eq!(gateway.prepare(&mut control, &fresh), Err(Error::Stopped));
    gateway.recover(&mut control).unwrap();
    resume_after_recovery(&gateway, &mut control, 1);
    let r = request_ref(gateway.catalog(), changed, MOVE_NAME);
    assert_eq!(
        gateway.prepare(&mut control, &call(changed, &r, Some(&renewed))),
        Err(Error::Stale)
    );
    let restored = control.grant(original.target).unwrap();
    let replay = call(changed, &r, Some(&restored));
    let sequence = gateway.broker().snapshot().sequence();
    assert_eq!(
        gateway.prepare(&mut control, &replay),
        Ok(Status {
            action_id: 7,
            status: ActionState::Verified
        })
    );
    assert_eq!(gateway.broker().snapshot().sequence(), sequence);
}
