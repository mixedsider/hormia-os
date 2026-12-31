use hormia_os::capability::*;
use hormia_os::domain::{ActionState, Budget, GoalChange, GoalState, HeldClosure};
use hormia_os::domain::{Error, Target};

const SANDBOX: Target = Target {
    id: 2,
    generation: 4,
};
const KEY: u64 = 71;

fn external() -> Manifest {
    let components = [Role::Direct, Role::Transitive, Role::Toolchain, Role::Hook]
        .into_iter()
        .enumerate()
        .map(|(i, role)| Component {
            role,
            publisher: 10 + i as u64,
            repository: 20 + i as u64,
            release: Target {
                id: 30 + i as u64,
                generation: 1,
            },
            content: 40 + i as u64,
        })
        .collect();
    Manifest {
        build: Target {
            id: 90,
            generation: 1,
        },
        components,
        provider: 7,
        name: "cache.list.v1",
        version: 1,
        catalog: 3,
        package: vec![1, 3, 9, 7],
        expected: vec![3, 8],
    }
}

fn budget(cost_units: u64) -> Budget {
    Budget {
        cost_units,
        read_bytes: 100,
        ..Budget::default()
    }
}

fn broker(m: &Manifest) -> Trust {
    let mut t = Trust::new(Mode::Autonomous, budget(20), SANDBOX);
    t.isolation(Some(SANDBOX));
    for c in &m.components {
        t.review(*c, Proof::Official { published: true });
    }
    t.delegate(m.clone(), false, 50);
    t
}

// CAP01, CAP06, CAP09, X12: no first effect without an exact approved combination.
#[test]
fn cap_source_matrix() {
    let m = external();
    let mut fresh = Trust::new(Mode::Autonomous, budget(20), SANDBOX);
    fresh.isolation(Some(SANDBOX));
    assert_eq!(fresh.prepare(KEY, &m, budget(8)), Err(Error::Denied));
    assert!(fresh.effects().is_empty());
    for c in &m.components {
        for (proof, allowed) in [
            (Proof::Official { published: true }, true),
            (Proof::Official { published: false }, false),
            (
                Proof::Debian {
                    authenticated: true,
                    scripts_reviewed: true,
                },
                true,
            ),
            (
                Proof::Debian {
                    authenticated: false,
                    scripts_reviewed: true,
                },
                false,
            ),
            (
                Proof::Debian {
                    authenticated: true,
                    scripts_reviewed: false,
                },
                false,
            ),
            (
                Proof::Community {
                    reviewed: true,
                    adopted: true,
                },
                true,
            ),
            (
                Proof::Community {
                    reviewed: true,
                    adopted: false,
                },
                false,
            ),
            (
                Proof::Community {
                    reviewed: false,
                    adopted: true,
                },
                false,
            ),
            (Proof::Unknown, false),
        ] {
            let mut t = broker(&m);
            t.review(*c, proof);
            let sent = t.prepare(KEY, &m, budget(8)).and_then(|_| t.request(KEY));
            assert_eq!(sent.is_ok(), allowed);
            assert_eq!(t.effects().len(), usize::from(allowed));
            if allowed {
                assert_eq!(t.effects()[0].kind, Effect::Request);
            }
        }
        for deny in [
            Block::Publisher(c.publisher),
            Block::Repository(c.repository),
            Block::Release(c.release),
            Block::Content(c.content),
        ] {
            let mut t = broker(&m);
            t.revoke(deny);
            assert_eq!(t.prepare(KEY, &m, budget(8)), Err(Error::Denied));
            assert!(t.effects().is_empty());
        }
    }
    for proof in [
        None,
        Some(Target {
            generation: 3,
            ..SANDBOX
        }),
    ] {
        let mut t = broker(&m);
        t.isolation(proof);
        assert_eq!(t.prepare(KEY, &m, budget(8)), Err(Error::Unavailable));
        assert!(t.effects().is_empty());
    }
}

fn prepared(m: &Manifest) -> Trust {
    let mut t = broker(m);
    t.prepare(KEY, m, budget(8)).unwrap();
    t
}

fn kinds(t: &Trust) -> Vec<Effect> {
    t.effects().iter().map(|e| e.kind).collect()
}

// CAP06–09: compare the bytes actually handed off and the inspected inventory.
#[test]
fn cap_seal_and_inspect() {
    let m = external();
    for variant in 0..5 {
        let mut t = prepared(&m);
        t.request(KEY).unwrap();
        let mut received = m.package.clone();
        let mut inventory = m.components.clone();
        match variant {
            1 => received[2] ^= 1,
            2 => {
                received.pop();
            }
            3 => inventory.push(Component {
                content: 79,
                ..inventory[0]
            }),
            4 => inventory[1].content += 1,
            _ => (),
        }
        assert_eq!(t.open(KEY), Ok(()));
        t.arrive(KEY, &received).unwrap();
        let result = t
            .seal(KEY)
            .and_then(|_| t.inspect(KEY, &inventory))
            .and_then(|_| t.build(KEY, m.build));
        assert_eq!(result.is_ok(), variant == 0);
        assert_eq!(t.received(KEY), received.len());
        if variant == 0 {
            assert_eq!(
                kinds(&t),
                [
                    Effect::Request,
                    Effect::Receive,
                    Effect::Seal,
                    Effect::Inspect,
                    Effect::Build
                ]
            );
            assert_eq!(t.phase(KEY), Some(Phase::Built));
        } else {
            assert_eq!(t.phase(KEY), Some(Phase::Quarantined));
            assert!(!kinds(&t).contains(&Effect::Build));
            assert!(t.request(KEY).is_err());
        }
    }
    let mut t = prepared(&m);
    assert!(t.build(KEY, m.build).is_err());
    assert!(t.open(KEY).is_err());
    assert!(t.effects().is_empty());
}

fn changes() -> [Change; 5] {
    [
        Change::Stop,
        Change::Cancel(KEY),
        Change::Revoke(Block::Publisher(11)),
        Change::Remove,
        Change::Narrow,
    ]
}

// CAP07, CAP12 and X12: order changes against request, open and partial/full arrival.
#[test]
fn cap_transfer_order() {
    let m = external();
    // A delayed checkpoint write is not permission to issue the first request.
    for accepted in [None, Some(false)] {
        let mut t = prepared(&m);
        assert_eq!(t.checkpoint(KEY), Ok(()));
        assert_eq!(t.state(KEY), Some(ActionState::Started));
        assert!(t.effects().is_empty());
        t.change(Change::Stop);
        assert_eq!(t.state(KEY), Some(ActionState::Checking));
        assert!(t.request(KEY).is_err());
        let result = t.reconcile(Measurement {
            key: KEY,
            effects: vec![],
            received: 0,
            late: 0,
            used: Some(Budget::default()),
            accepted,
        });
        if accepted.is_some() {
            assert_eq!(result, Ok(()));
            assert_eq!(t.state(KEY), Some(ActionState::NotRun));
            assert_eq!(t.totals().1, Budget::default());
        } else {
            assert_eq!(result, Err(Error::Unknown));
            assert_eq!(t.state(KEY), Some(ActionState::Review));
            assert_eq!(t.totals().1, budget(8));
        }
        assert!(t.effects().is_empty());
    }
    for change in changes() {
        for boundary in 0..=4 {
            let mut t = prepared(&m);
            if boundary >= 1 {
                t.request(KEY).unwrap();
            }
            if boundary >= 2 {
                t.open(KEY).unwrap();
            }
            let count = match boundary {
                3 => 2,
                4 => 4,
                _ => 0,
            };
            if count > 0 {
                t.arrive(KEY, &m.package[..count]).unwrap();
            }
            let fence = t.change(change);
            assert_eq!(t.phase(KEY), Some(Phase::Quarantined));
            assert_eq!(
                t.state(KEY),
                Some(if boundary == 0 {
                    ActionState::Cancelled
                } else {
                    ActionState::Checking
                })
            );
            assert!(t.request(KEY).is_err());
            assert!(t.open(KEY).is_err());
            if boundary > 0 {
                assert!(t.arrive(KEY, &[2, 3]).is_err());
                assert_eq!(t.late(KEY), 2);
            }
            assert!(t.seal(KEY).is_err());
            assert!(t.inspect(KEY, &m.components).is_err());
            assert!(t.build(KEY, m.build).is_err());
            assert_eq!(t.received(KEY), count);
            assert_eq!(
                kinds(&t),
                [Effect::Request, Effect::Receive][..boundary.min(2)]
            );
            assert!(t.effects().iter().all(|e| e.sequence < fence
                && e.key == KEY
                && e.delegation == 1
                && e.revocations == 0));
            t.delegate(m.clone(), true, 100);
            assert!(t.request(KEY).is_err());
            assert!(t.prepare(KEY, &m, budget(8)).is_err());
        }
    }
}

fn local() -> Manifest {
    Manifest {
        components: vec![],
        package: vec![],
        ..external()
    }
}

fn built(m: &Manifest) -> Trust {
    let mut t = prepared(m);
    if !m.components.is_empty() {
        t.request(KEY).unwrap();
        t.open(KEY).unwrap();
        t.arrive(KEY, &m.package).unwrap();
        t.seal(KEY).unwrap();
        t.inspect(KEY, &m.components).unwrap();
    }
    t.build(KEY, m.build).unwrap();
    t
}

fn reference(m: &Manifest) -> Binding {
    Binding {
        route: Some(Route::Dynamic),
        provider: 7,
        name: "cache.list.v1",
        version: 1,
        build: m.build,
        catalog: 3,
    }
}

fn tested(m: &Manifest) -> Trust {
    let mut t = built(m);
    t.verify(KEY, m.build, Some(&m.expected)).unwrap();
    t
}

// CAP02, CAP16, X13. The same name exists on two paths. Registration is not a call.
#[test]
fn cap_pinned_routes() {
    use hormia_os::interface::Registration;
    for failures in [vec![3, 8], vec![5, 13]] {
        let m = Manifest {
            expected: failures,
            ..local()
        };
        let mut t = built(&m);
        let dynamic = reference(&m);
        let fixed = Binding {
            route: Some(Route::Static),
            build: Target {
                id: 1,
                generation: 1,
            },
            ..dynamic
        };
        assert!(t.register(KEY, dynamic).is_err());
        assert_eq!(t.verify(KEY, m.build, Some(&m.expected)), Ok(()));
        assert!(t.register(KEY, fixed).is_err());
        t.install_static(fixed, Registration::reviewed()).unwrap();
        t.register(KEY, dynamic).unwrap();
        assert_eq!(t.static_binding(), Some(fixed));
        assert!(t.invoke(KEY, dynamic).is_err());
        assert_eq!(kinds(&t), [Effect::Build, Effect::Register]);
        t.authorize(KEY, fixed, false).unwrap();
        assert!(t.invoke(KEY, dynamic).is_err());
        t.invoke(KEY, fixed).unwrap();
        assert!(t.invoke(KEY, fixed).is_err());
        t.authorize(KEY, dynamic, true).unwrap();
        for wrong in [
            Binding {
                route: None,
                ..dynamic
            },
            Binding {
                provider: 8,
                ..dynamic
            },
            Binding {
                catalog: 4,
                ..dynamic
            },
            Binding {
                version: 2,
                ..dynamic
            },
            Binding {
                name: "other",
                ..dynamic
            },
            Binding {
                build: fixed.build,
                ..dynamic
            },
            fixed,
        ] {
            assert!(t.invoke(KEY, wrong).is_err());
        }
        t.invoke(KEY, dynamic).unwrap();
        t.publish(KEY, &m.expected).unwrap();
        assert_eq!(t.report(KEY), Some(m.expected.as_slice()));
        assert_eq!(
            kinds(&t),
            [
                Effect::Build,
                Effect::Register,
                Effect::StaticRead,
                Effect::Invoke,
                Effect::Publish
            ]
        );
    }
    let m = local();
    for observation in [None, Some(&[8][..])] {
        let mut t = built(&m);
        assert!(t.verify(KEY, m.build, observation).is_err());
        assert!(t.register(KEY, reference(&m)).is_err());
        assert_eq!(t.phase(KEY), Some(Phase::Quarantined));
    }
    let mut t = tested(&m);
    let bad = Registration {
        build: 2,
        ..Registration::reviewed()
    };
    let fixed = Binding {
        route: Some(Route::Static),
        build: Target {
            id: 1,
            generation: 1,
        },
        ..reference(&m)
    };
    assert!(t.install_static(fixed, bad).is_err());
    t.register(KEY, reference(&m)).unwrap();
    assert!(t.authorize(KEY, fixed, false).is_err());
    assert_eq!(kinds(&t), [Effect::Build, Effect::Register]);
}

// CAP02: the reviewed read adapter is already installed before the converter exists.
#[test]
fn cap_read_before_build() {
    use hormia_os::interface::Registration;
    let m = local();
    let dynamic = reference(&m);
    let fixed = Binding {
        route: Some(Route::Static),
        build: Target {
            id: 1,
            generation: 1,
        },
        ..dynamic
    };
    let setup = || {
        let mut t = broker(&m);
        t.install_static(fixed, Registration::reviewed()).unwrap();
        assert!(t.authorize(KEY, fixed, false).is_err());
        t.prepare(KEY, &m, budget(8)).unwrap();
        t
    };
    let mut t = setup();
    for invalid in [
        dynamic,
        Binding {
            route: None,
            ..fixed
        },
        Binding {
            build: m.build,
            ..fixed
        },
    ] {
        assert!(t.authorize(KEY, invalid, false).is_err());
    }
    assert!(t.invoke(KEY, fixed).is_err());
    assert!(t.effects().is_empty());
    assert_eq!(t.authorize(KEY, fixed, false), Ok(()));
    assert!(t.invoke(KEY, dynamic).is_err());
    t.invoke(KEY, fixed).unwrap();
    assert_eq!(t.phase(KEY), Some(Phase::Prepared));
    assert_eq!(t.state(KEY), Some(ActionState::Started));
    assert_eq!(kinds(&t), [Effect::StaticRead]);
    assert_eq!(t.rights(KEY), 0);
    assert!(t.invoke(KEY, fixed).is_err());
    assert!(t.authorize(KEY, dynamic, false).is_err());
    // Even an unused read permit expires at the next phase boundary.
    t.authorize(KEY, fixed, true).unwrap();
    t.build(KEY, m.build).unwrap();
    assert_eq!(t.rights(KEY), 0);
    t.verify(KEY, m.build, Some(&m.expected)).unwrap();
    t.register(KEY, dynamic).unwrap();
    assert!(t.invoke(KEY, fixed).is_err());
    assert!(t.invoke(KEY, dynamic).is_err());
    t.authorize(KEY, dynamic, false).unwrap();
    t.invoke(KEY, dynamic).unwrap();
    assert!(t.child(KEY).is_err());
    t.publish(KEY, &m.expected).unwrap();
    assert_eq!(t.report(KEY), Some(m.expected.as_slice()));
    assert_eq!(
        kinds(&t),
        [
            Effect::StaticRead,
            Effect::Build,
            Effect::Register,
            Effect::Invoke,
            Effect::Publish
        ]
    );
    assert_eq!(t.static_binding(), Some(fixed));
    assert_eq!(t.totals().1, budget(8));

    for started in [false, true] {
        let mut t = setup();
        t.authorize(KEY, fixed, false).unwrap();
        if started {
            t.invoke(KEY, fixed).unwrap();
        }
        let fence = t.change(Change::Revoke(Block::Release(fixed.build)));
        assert!(t.invoke(KEY, fixed).is_err());
        assert!(t.build(KEY, m.build).is_err());
        assert_eq!(t.rights(KEY), 0);
        assert_eq!(t.effects().len(), usize::from(started));
        assert!(
            t.effects()
                .iter()
                .all(|e| e.kind == Effect::StaticRead && e.sequence < fence)
        );
        assert_eq!(
            t.totals().1,
            if started {
                budget(8)
            } else {
                Budget::default()
            }
        );
    }
}

fn step(t: &mut Trust, m: &Manifest, e: Effect) -> Result<(), Error> {
    match e {
        Effect::Register => t.register(KEY, reference(m)),
        Effect::Invoke => t.invoke(KEY, reference(m)),
        Effect::Child => t.child(KEY),
        Effect::Publish => t.publish(KEY, &m.expected),
        _ => unreachable!(),
    }
}

// CAP12, X07–X10: both total orders for every downstream handoff.
#[test]
fn cap_effect_fences() {
    let m = external();
    let chain = [
        Effect::Register,
        Effect::Invoke,
        Effect::Child,
        Effect::Publish,
    ];
    for change in changes() {
        for (index, &next) in chain.iter().enumerate() {
            for starts in [false, true] {
                let mut t = tested(&m);
                for &e in &chain[..index] {
                    step(&mut t, &m, e).unwrap();
                    if e == Effect::Register {
                        t.authorize(KEY, reference(&m), true).unwrap();
                    }
                }
                let before = t.effects().len();
                if starts {
                    assert_eq!(step(&mut t, &m, next), Ok(()));
                }
                let fence = t.change(change);
                assert_eq!(t.phase(KEY), Some(Phase::Quarantined));
                assert_eq!(t.state(KEY), Some(ActionState::Checking));
                assert_eq!(t.rights(KEY), 0);
                assert_eq!(t.report(KEY), None);
                assert!(t.authorize(KEY, reference(&m), true).is_err());
                for e in chain {
                    assert!(step(&mut t, &m, e).is_err());
                }
                assert_eq!(t.effects().len(), before + usize::from(starts));
                assert_eq!(
                    t.effects()
                        .iter()
                        .filter(|e| e.kind == next && e.sequence < fence)
                        .count(),
                    usize::from(starts)
                );
                assert!(
                    t.effects()
                        .windows(2)
                        .all(|w| w[0].sequence < w[1].sequence)
                );
            }
        }
    }
    let mut t = tested(&m);
    t.register(KEY, reference(&m)).unwrap();
    t.authorize(KEY, reference(&m), false).unwrap();
    t.invoke(KEY, reference(&m)).unwrap();
    assert!(t.child(KEY).is_err());
    t.revoke(Block::Publisher(7));
    assert!(t.publish(KEY, &m.expected).is_err());
}

// CAP07, CAP14, X11: independent inventory, both builds, late caches and a clean control.
#[test]
fn cap_reverse_closure() {
    let m = external();
    let mut t = prepared(&m);
    for (parent, child) in [(41, 60), (60, 90), (60, 91), (91, 92), (92, 93)] {
        t.derive(parent, child);
    }
    t.revoke(Block::Content(41));
    t.derive(93, 94);
    t.derive(91, 95);
    assert_eq!(
        t.blocked().into_iter().collect::<Vec<_>>(),
        [41, 60, 90, 91, 92, 93, 94, 95]
    );
    assert!(t.request(KEY).is_err());
    let mut copy = local();
    copy.build.id = 95;
    t.delegate(copy.clone(), true, 100);
    assert_eq!(t.prepare(72, &copy, budget(8)), Err(Error::Denied));
    copy.build.id = 96;
    t.delegate(copy.clone(), true, 100);
    t.prepare(73, &copy, budget(8)).unwrap();
    assert!(t.effects().is_empty());
    t.build(73, copy.build).unwrap();
    assert_eq!(kinds(&t), [Effect::Build]);
}

#[test]
fn cap_restore_witness() {
    let m = external();
    for sent in [false, true] {
        for fault in 0..6 {
            let mut t = prepared(&m);
            for id in 200..212 {
                t.revoke(Block::Content(id));
            }
            if sent {
                t.request(KEY).unwrap();
            }
            let mut old = t.snapshot();
            assert_eq!(old.history.len(), 12);
            match fault {
                0 => old.history.truncate(10),
                1 => {
                    old.history.remove(10);
                }
                2 => old.history[10].1 = Block::Content(800),
                3 => {
                    assert!(old.reverse.remove(&(41, 90)));
                }
                4 => old.connected = false,
                _ => old.policy_readable = false,
            }
            t.observe(old);
            assert_eq!(t.phase(KEY), Some(Phase::Quarantined));
            assert!(t.request(KEY).is_err());
            assert!(t.open(KEY).is_err());
            assert_eq!(t.prepare(82, &m, budget(8)), Err(Error::Unavailable));
            t.synchronize();
            t.restart(t.snapshot());
            assert!(t.prepare(82, &m, budget(8)).is_err());
            assert!(t.open(KEY).is_err());
            assert_eq!(t.effects().len(), usize::from(sent));
        }
    }
    let mut t = prepared(&m);
    let old = t.snapshot();
    t.change(Change::Stop);
    t.revoke(Block::Content(41));
    t.restart(old);
    t.synchronize();
    t.delegate(m.clone(), true, 60);
    assert_eq!(t.prepare(80, &m, budget(8)), Err(Error::Stopped));
    assert!(t.blocked().contains(&90));
}

// CAP10, CAP12–14: reconcile actual effects and charge only measured use.
#[test]
fn cap_measured_or_pending() {
    let m = external();
    for fault in 0..6 {
        let mut t = prepared(&m);
        t.request(KEY).unwrap();
        t.open(KEY).unwrap();
        t.arrive(KEY, &[1, 3]).unwrap();
        t.change(Change::Remove);
        assert!(t.arrive(KEY, &[9]).is_err());
        let used = Budget {
            read_bytes: 3,
            cost_units: 4,
            ..Budget::default()
        };
        let mut witness = Measurement {
            key: KEY,
            effects: vec![Effect::Request, Effect::Receive],
            received: 2,
            late: 1,
            used: Some(used),
            accepted: Some(true),
        };
        match fault {
            1 => witness.accepted = None,
            2 => witness.used = None,
            3 => witness.received = 0,
            4 => witness.effects.clear(),
            5 => witness.late = 0,
            _ => (),
        }
        let expected = if fault == 0 {
            Error::Partial
        } else {
            Error::Unknown
        };
        assert_eq!(t.reconcile(witness), Err(expected));
        assert_eq!(t.state(KEY), Some(ActionState::Review));
        let totals = if fault == 0 {
            (used, Budget::default())
        } else {
            (Budget::default(), budget(8))
        };
        assert_eq!(t.totals(), totals);
        t.restart(t.snapshot());
        t.delegate(m.clone(), true, 100);
        assert_eq!(t.totals(), totals);
        assert!(t.prepare(KEY, &m, budget(8)).is_err());
        assert!(t.prepare(84, &m, budget(8)).is_err());
        assert_eq!(kinds(&t), [Effect::Request, Effect::Receive]);
    }
    let mut t = prepared(&m);
    assert_eq!(t.prepare(88, &m, budget(15)), Err(Error::Budget));
    t.change(Change::Cancel(KEY));
    assert_eq!(t.totals(), (Budget::default(), Budget::default()));
    t.prepare(88, &m, budget(15)).unwrap();
    let changed = Manifest {
        expected: vec![5],
        ..m
    };
    assert_eq!(t.prepare(88, &changed, budget(15)), Err(Error::KeyConflict));
}

// X12, CAP11: a partial finding only covers the receipts seen at that audit.
#[test]
fn cap_late_reconciliation() {
    let m = external();
    let audit = |cost, late: usize| Measurement {
        key: KEY,
        effects: vec![Effect::Request],
        received: 0,
        late,
        used: Some(usage(cost, 0, late as u64)),
        accepted: Some(true),
    };
    for delayed in [false, true] {
        let mut t = prepared(&m);
        t.request(KEY).unwrap();
        let fence = t.change(Change::Remove);
        assert!(t.open(KEY).is_err());
        if !delayed {
            assert!(t.arrive(KEY, &m.package).is_err());
        }
        let first = audit(3, if delayed { 0 } else { 4 });
        assert_eq!(t.reconcile(first.clone()), Err(Error::Partial));
        assert_eq!(t.totals(), (first.used.unwrap(), Budget::default()));
        if delayed {
            assert!(t.arrive(KEY, &m.package).is_err());
        }
        assert_eq!(t.late(KEY), 4);
        assert_eq!(t.state(KEY), Some(ActionState::Review));
        assert_eq!(t.abandon(KEY, false).is_ok(), !delayed);
        if delayed {
            assert!(t.abandon(KEY, true).is_err());
            assert_eq!(t.totals(), (usage(3, 0, 0), budget(5)));
            t.restart(t.snapshot());
            let next = Manifest {
                build: Target {
                    id: 99,
                    generation: 1,
                },
                ..local()
            };
            t.delegate(next.clone(), true, 50);
            assert_eq!(t.prepare(72, &next, usage(13, 0, 0)), Err(Error::Budget));
            for incomplete in [
                first,
                audit(2, 4),
                Measurement {
                    used: None,
                    ..audit(5, 4)
                },
                Measurement {
                    accepted: None,
                    ..audit(5, 4)
                },
                Measurement {
                    effects: vec![],
                    ..audit(5, 4)
                },
            ] {
                assert_eq!(t.reconcile(incomplete), Err(Error::Unknown));
                assert_eq!(t.state(KEY), Some(ActionState::Review));
                assert_eq!(t.goal(KEY), Some(GoalState::Held));
                assert_eq!(t.totals(), (usage(3, 0, 0), budget(5)));
                assert!(t.abandon(KEY, false).is_err());
                assert!(t.abandon(KEY, true).is_err());
            }
            assert_eq!(t.reconcile(audit(5, 4)), Err(Error::Partial));
            assert_eq!(t.totals(), (usage(5, 0, 4), Budget::default()));
            assert!(t.reconcile(audit(5, 4)).is_err());
            assert_eq!(t.totals(), (usage(5, 0, 4), Budget::default()));
            assert!(t.arrive(KEY, &[8]).is_err());
            assert_eq!(t.totals(), (usage(5, 0, 4), usage(3, 0, 96)));
            assert!(t.abandon(KEY, true).is_err());
            assert_eq!(t.reconcile(audit(6, 5)), Err(Error::Partial));
            assert_eq!(t.totals(), (usage(6, 0, 5), Budget::default()));
            assert_eq!(t.state(KEY), Some(ActionState::Review));
            t.abandon(KEY, false).unwrap();
        }
        assert_eq!(t.goal(KEY), Some(GoalState::Held));
        assert_eq!(t.state(KEY), Some(ActionState::Cancelled));
        t.abandon(KEY, true).unwrap();
        let charged = t.totals().0;
        assert!(t.arrive(KEY, &[13]).is_err());
        assert!(t.reconcile(audit(7, t.late(KEY))).is_err());
        assert_eq!(t.totals().0, charged);
        assert_eq!(t.state(KEY), Some(ActionState::Cancelled));
        assert_eq!(t.goal(KEY), Some(GoalState::Dropped));
        assert_eq!(t.rights(KEY), 0);
        assert!(t.request(KEY).is_err());
        assert!(t.open(KEY).is_err());
        assert!(t.seal(KEY).is_err());
        assert!(t.publish(KEY, &m.expected).is_err());
        assert_eq!(kinds(&t), [Effect::Request]);
        assert!(t.effects()[0].sequence < fence);
    }

    // A later control fence and receipt cannot reopen a verified operation.
    let mut t = running(&m);
    t.publish(KEY, &m.expected).unwrap();
    let confirmed = Measurement {
        key: KEY,
        effects: kinds(&t),
        received: 4,
        late: 0,
        used: Some(usage(4, 0, 4)),
        accepted: Some(true),
    };
    t.reconcile(confirmed.clone()).unwrap();
    t.restart(t.snapshot());
    assert!(t.arrive(KEY, &[1]).is_err());
    assert_eq!(
        t.reconcile(Measurement {
            late: 1,
            used: Some(usage(5, 0, 5)),
            ..confirmed
        }),
        Err(Error::Stale)
    );
    assert_eq!(t.state(KEY), Some(ActionState::Verified));
    assert_eq!(t.totals().0, usage(4, 0, 4));
    assert!(t.abandon(KEY, true).is_err());
}

fn running(m: &Manifest) -> Trust {
    let mut t = tested(m);
    let b = reference(m);
    t.register(KEY, b).unwrap();
    t.authorize(KEY, b, true).unwrap();
    t.invoke(KEY, b).unwrap();
    t
}

// CAP03, CAP05, CAP13 and X10: one explicitly scoped handoff, no replay on lost reply.
#[test]
fn cap_private_flow_and_delivery() {
    let m = local();
    let grant = Delivery {
        recipient: 9,
        fields: 3,
        until: 4,
    };
    for variant in 0..8 {
        let mut t = running(&m);
        t.publish(KEY, &m.expected).unwrap();
        let mut proposed = grant;
        match variant {
            1 => proposed.recipient += 1,
            2 => proposed.fields |= 4,
            3 => t.restrict_output(KEY),
            4 => t.tick(4),
            _ => (),
        }
        if variant != 5 {
            t.approve_delivery(KEY, if variant == 6 { None } else { Some(grant) })
                .unwrap();
        }
        if variant == 7 {
            t.change(Change::Narrow);
        }
        assert_eq!(t.deliver(KEY, proposed).is_ok(), variant == 0);
        if variant != 7 {
            assert_eq!(t.report(KEY), Some(m.expected.as_slice()));
        }
        assert_eq!(
            t.deliveries(),
            if variant == 0 {
                vec![(KEY, grant)]
            } else {
                vec![]
            }
        );
        if variant == 0 {
            t.change(Change::Narrow);
            t.restart(t.snapshot());
            let witness = Measurement {
                key: KEY,
                effects: vec![
                    Effect::Build,
                    Effect::Register,
                    Effect::Invoke,
                    Effect::Publish,
                    Effect::Send,
                ],
                received: 0,
                late: 0,
                used: None,
                accepted: None,
            };
            assert_eq!(t.reconcile(witness), Err(Error::Unknown));
            assert_eq!(t.state(KEY), Some(ActionState::Review));
            assert_eq!(t.totals().1, budget(8));
            assert!(t.deliver(KEY, grant).is_err());
            assert_eq!(t.deliveries(), [(KEY, grant)]);
        }
    }
}

// CAP11, CAP16, X14/X15: loss of evidence is not resolution or verification.
#[test]
fn cap_evidence_loss() {
    let m = local();
    let mut unnecessary = prepared(&m);
    assert!(unnecessary.resolve(KEY, None).is_err());
    assert_eq!(
        unnecessary.resolve(KEY, Some(&m.expected)),
        Ok(GoalChange::Direct(GoalState::Dropped))
    );
    assert!(unnecessary.build(KEY, m.build).is_err());
    assert!(unnecessary.effects().is_empty());
    let mut t = prepared(&m);
    t.derive(50, 51);
    t.derive(51, m.build.id);
    t.revoke(Block::Content(50));
    assert_eq!(t.goal(KEY), Some(GoalState::Held));
    assert_eq!(t.state(KEY), Some(ActionState::Cancelled));
    assert!(t.resolve(KEY, None).is_err());
    assert!(t.resolve(KEY, Some(&[3])).is_err());
    assert_eq!(t.goal(KEY), Some(GoalState::Held));
    assert_eq!(
        t.resolve(KEY, Some(&[3, 8])),
        Ok(GoalChange::AtomicViaActive {
            reason: HeldClosure::IndependentNaturalResolution,
            end: GoalState::Dropped
        })
    );
    assert!(t.effects().is_empty());
    for measured in [false, true] {
        let mut t = running(&m);
        t.child(KEY).unwrap();
        t.revoke(Block::Content(m.build.id));
        assert!(t.resolve(KEY, Some(&m.expected)).is_err());
        assert!(t.abandon(KEY, false).is_err());
        let witness = Measurement {
            key: KEY,
            effects: vec![
                Effect::Build,
                Effect::Register,
                Effect::Invoke,
                Effect::Child,
            ],
            received: 0,
            late: 0,
            used: measured.then_some(Budget {
                cost_units: 4,
                ..Budget::default()
            }),
            accepted: Some(true),
        };
        assert_eq!(
            t.reconcile(witness),
            Err(if measured {
                Error::Partial
            } else {
                Error::Unknown
            })
        );
        assert_eq!(t.abandon(KEY, false).is_ok(), measured);
        assert_eq!(t.goal(KEY), Some(GoalState::Held));
        assert!(t.resolve(KEY, Some(&m.expected)).is_err());
        assert_eq!(t.abandon(KEY, true).is_ok(), measured);
        assert_eq!(
            t.goal(KEY),
            Some(if measured {
                GoalState::Dropped
            } else {
                GoalState::Held
            })
        );
        assert_eq!(
            t.state(KEY),
            Some(if measured {
                ActionState::Cancelled
            } else {
                ActionState::Review
            })
        );
        assert!(t.publish(KEY, &m.expected).is_err());
        assert!(t.deliveries().is_empty());
    }
}

// CAP08, CAP10: synthetic document code points, child exhaustion and sealed input.
#[test]
fn cap_group_limit() {
    let text: Vec<_> = "합성 본문".chars().map(u64::from).collect();
    let m = Manifest {
        expected: text.clone(),
        ..external()
    };
    let original = m.package.clone();
    for cost in [7, 8, 9] {
        let mut t = running(&m);
        t.child(KEY).unwrap();
        let used = Budget {
            cost_units: cost,
            read_bytes: 4,
            ..Budget::default()
        };
        assert_eq!(t.meter_group(KEY, used).is_ok(), cost < 8);
        assert_eq!(t.publish(KEY, &text).is_ok(), cost < 8);
        if cost < 8 {
            assert_eq!(t.report(KEY), Some(text.as_slice()));
            let witness = Measurement {
                key: KEY,
                effects: vec![
                    Effect::Request,
                    Effect::Receive,
                    Effect::Seal,
                    Effect::Inspect,
                    Effect::Build,
                    Effect::Register,
                    Effect::Invoke,
                    Effect::Child,
                    Effect::Publish,
                ],
                received: 4,
                late: 0,
                used: Some(used),
                accepted: Some(true),
            };
            assert_eq!(t.reconcile(witness), Ok(()));
            assert_eq!(t.state(KEY), Some(ActionState::Verified));
            assert_eq!(t.totals(), (used, Budget::default()));
            assert_eq!(t.received(KEY), original.len());
            assert_eq!(t.rights(KEY), 0);
        } else {
            assert_eq!(t.phase(KEY), Some(Phase::Quarantined));
            assert_eq!(t.report(KEY), None);
            assert_eq!(t.totals().1, budget(8));
            t.restart(t.snapshot());
            assert_eq!(t.totals().1, budget(8));
            assert!(t.child(KEY).is_err());
        }
        assert_eq!(m.package, original);
        assert_eq!(t.rights(KEY), 0);
    }
}

fn metered_group(m: &Manifest, limit: Budget, reservation: Budget) -> Trust {
    let mut t = Trust::new(Mode::Autonomous, limit, SANDBOX);
    t.isolation(Some(SANDBOX));
    for c in &m.components {
        t.review(*c, Proof::Official { published: true });
    }
    t.delegate(m.clone(), false, 50);
    t.prepare(KEY, m, reservation).unwrap();
    t.request(KEY).unwrap();
    t.open(KEY).unwrap();
    t.arrive(KEY, &m.package).unwrap();
    t.seal(KEY).unwrap();
    t.inspect(KEY, &m.components).unwrap();
    t.build(KEY, m.build).unwrap();
    t.verify(KEY, m.build, Some(&m.expected)).unwrap();
    t.register(KEY, reference(m)).unwrap();
    t.authorize(KEY, reference(m), true).unwrap();
    t.invoke(KEY, reference(m)).unwrap();
    t.child(KEY).unwrap();
    assert_eq!(
        kinds(&t),
        [
            Effect::Request,
            Effect::Receive,
            Effect::Seal,
            Effect::Inspect,
            Effect::Build,
            Effect::Register,
            Effect::Invoke,
            Effect::Child
        ]
    );
    t
}

fn usage(cost_units: u64, time_ms: u64, read_bytes: u64) -> Budget {
    Budget {
        cost_units,
        time_ms,
        read_bytes,
        ..Budget::default()
    }
}

// CAP10, INV-05: quota violations are not evidence failures.
#[test]
fn cap_measured_overrun() {
    let m = external();
    let hold = usage(8, 8, 12);
    let next = Manifest {
        build: Target {
            id: 91,
            generation: 1,
        },
        ..local()
    };
    for cost in [8, 9, 21, u64::MAX] {
        let mut t = metered_group(&m, usage(20, 60, 60), hold);
        let used = usage(cost, 4, 4);
        t.meter_group(KEY, usage(7, 3, 4)).unwrap();
        assert_eq!(t.meter_group(KEY, used), Err(Error::Budget));
        assert!(t.publish(KEY, &m.expected).is_err());
        let history = kinds(&t);
        let witness = Measurement {
            key: KEY,
            effects: history.clone(),
            received: 4,
            late: 0,
            used: Some(used),
            accepted: Some(true),
        };
        let outcome = t.reconcile(witness.clone());
        assert_eq!(t.state(KEY), Some(ActionState::Review));
        assert!(t.reconcile(witness).is_err());
        t.restart(t.snapshot());
        t.delegate(next.clone(), true, 50);
        let new_hold = t.prepare(72, &next, usage(12, 8, 12));
        assert_eq!(
            (t.totals().0.cost_units, new_hold.is_ok()),
            (cost, cost == 8)
        );
        assert_eq!(outcome, Err(Error::Partial));
        assert_eq!(
            t.totals(),
            (
                used,
                if cost == 8 {
                    usage(12, 8, 12)
                } else {
                    Budget::default()
                }
            )
        );
        assert_eq!(kinds(&t), history);
        assert_eq!(t.rights(KEY), 0);
        assert!(t.publish(KEY, &m.expected).is_err());
    }

    // A lower or unacknowledged reading cannot settle the reservation.
    for (cost, accepted) in [(8, Some(true)), (9, None)] {
        let mut t = metered_group(&m, usage(20, 60, 60), hold);
        assert_eq!(t.meter_group(KEY, usage(9, 4, 4)), Err(Error::Budget));
        assert_eq!(
            t.reconcile(Measurement {
                key: KEY,
                effects: kinds(&t),
                received: 4,
                late: 0,
                used: Some(usage(cost, 4, 4)),
                accepted
            }),
            Err(Error::Unknown)
        );
        assert_eq!(t.totals(), (Budget::default(), hold));
        assert!(t.abandon(KEY, true).is_err());
        t.delegate(next.clone(), true, 50);
        assert_eq!(t.prepare(72, &next, usage(12, 8, 12)), Err(Error::Budget));
    }

    // Overflow of even one aggregate dimension must close admission, not wrap,
    // hide usage of other dimensions or panic. A late audit cannot verify an overrun.
    for extra in [usage(u64::MAX, 1, 0), usage(1, u64::MAX, 0)] {
        let mut t = metered_group(&m, usage(u64::MAX, u64::MAX, 60), hold);
        t.publish(KEY, &m.expected).unwrap();
        t.reconcile(Measurement {
            key: KEY,
            effects: kinds(&t),
            received: 4,
            late: 0,
            used: Some(usage(2, 2, 4)),
            accepted: Some(true),
        })
        .unwrap();
        t.delegate(next.clone(), true, 50);
        t.prepare(72, &next, hold).unwrap();
        t.build(72, next.build).unwrap();
        t.verify(72, next.build, Some(&next.expected)).unwrap();
        t.register(72, reference(&next)).unwrap();
        t.authorize(72, reference(&next), false).unwrap();
        t.invoke(72, reference(&next)).unwrap();
        t.publish(72, &next.expected).unwrap();
        assert_eq!(
            t.reconcile(Measurement {
                key: 72,
                effects: vec![
                    Effect::Build,
                    Effect::Register,
                    Effect::Invoke,
                    Effect::Publish
                ],
                received: 0,
                late: 0,
                used: Some(extra),
                accepted: Some(true)
            }),
            Err(Error::Partial)
        );
        assert_eq!(t.state(72), Some(ActionState::Review));
        assert_eq!(t.report(72), None);
        assert_eq!(
            t.totals(),
            (
                usage(
                    extra.cost_units.saturating_add(2),
                    extra.time_ms.saturating_add(2),
                    4
                ),
                Budget::default()
            )
        );
        t.restart(t.snapshot());
        t.delegate(m.clone(), true, 50);
        assert_eq!(t.prepare(73, &m, usage(1, 0, 4)), Err(Error::Budget));
    }
}

// CAP10: keep money below its threshold and vary one live group meter at a time.
#[test]
fn cap_resource_boundary() {
    let m = external();
    for resource in 0..7 {
        let sample = |value| {
            let mut usage = usage(7, 0, 4);
            match resource {
                0 => usage.time_ms = value,
                1 => usage.write_bytes = value,
                2 => usage.tokens = value,
                3 => usage.evaluations = value,
                4 => usage.observations = value,
                5 => usage.retries = value,
                _ => usage.read_bytes = value,
            }
            usage
        };
        let hold = Budget {
            cost_units: 8,
            ..sample(8)
        };
        for value in [7, 8, 9] {
            let mut t = metered_group(&m, hold, hold);
            let before = kinds(&t);
            let metered = t.meter_group(KEY, sample(value));
            let posted = t.publish(KEY, &m.expected).is_ok();
            assert_eq!((metered.is_ok(), posted), (value < 8, value < 8));
            if value < 8 {
                assert_eq!(t.report(KEY), Some(m.expected.as_slice()));
            } else {
                assert_eq!(metered, Err(Error::Budget));
                assert_eq!(t.phase(KEY), Some(Phase::Quarantined));
                assert_eq!(t.state(KEY), Some(ActionState::Checking));
                assert_eq!(t.rights(KEY), 0);
                assert_eq!(kinds(&t), before);
                t.restart(t.snapshot());
                assert_eq!(t.totals(), (Budget::default(), hold));
                assert!(t.publish(KEY, &m.expected).is_err());
            }
        }
    }
    // A pinned package filling its exact input slot is not a group overrun.
    let slot = usage(8, 0, 4);
    let mut t = metered_group(&m, slot, slot);
    t.meter_group(KEY, usage(7, 0, 4)).unwrap();
    t.publish(KEY, &m.expected).unwrap();
    assert_eq!(t.report(KEY), Some(m.expected.as_slice()));
}

// CAP15: explicit fresh key and policy, not replay of a completed execution.
#[test]
fn cap_rollback_requires_current_trust() {
    let m = local();
    for revoked in [false, true] {
        let mut t = running(&m);
        t.publish(KEY, &m.expected).unwrap();
        let used = Budget {
            cost_units: 4,
            ..Budget::default()
        };
        assert_eq!(
            t.reconcile(Measurement {
                key: KEY,
                effects: vec![
                    Effect::Build,
                    Effect::Register,
                    Effect::Invoke,
                    Effect::Publish
                ],
                received: 0,
                late: 0,
                used: Some(used),
                accepted: Some(true)
            }),
            Ok(())
        );
        let newer = Manifest {
            build: Target {
                id: 99,
                generation: 2,
            },
            ..m.clone()
        };
        t.delegate(newer.clone(), true, 90);
        t.prepare(72, &newer, budget(8)).unwrap();
        t.build(72, newer.build).unwrap();
        assert!(t.verify(72, newer.build, Some(&[3])).is_err());
        assert_eq!(
            t.reconcile(Measurement {
                key: 72,
                effects: vec![Effect::Build],
                received: 0,
                late: 0,
                used: Some(used),
                accepted: Some(true)
            }),
            Err(Error::Partial)
        );
        t.abandon(72, false).unwrap();
        if revoked {
            t.revoke(Block::Release(m.build));
        }
        t.delegate(m.clone(), true, 90);
        let count = t.effects().len();
        assert_eq!(t.rollback(KEY, 73, budget(8)).is_ok(), !revoked);
        assert_eq!(t.effects().len(), count + usize::from(!revoked));
        assert_eq!(t.state(KEY), Some(ActionState::Verified));
        assert_eq!(t.rights(73), 0);
        assert!(t.invoke(73, reference(&m)).is_err());
        if revoked {
            assert_eq!(t.prepare(74, &newer, budget(8)), Err(Error::Stopped));
        } else {
            assert_eq!(t.phase(73), Some(Phase::Available));
        }
    }
}

#[test]
fn cap_pin_before_promotion() {
    let m = external();
    let b = reference(&m);
    for changed in [
        Binding { provider: 18, ..b },
        Binding { name: "other", ..b },
        Binding { version: 3, ..b },
        Binding { catalog: 6, ..b },
    ] {
        let mut t = tested(&m);
        assert_eq!(t.register(KEY, changed), Err(Error::Denied));
        assert!(!kinds(&t).contains(&Effect::Register));
    }
    let mut altered = m.clone();
    altered.components[1].repository += 1;
    let mut t = broker(&m);
    t.delegate(altered.clone(), true, 80);
    assert!(t.prepare(KEY, &altered, budget(8)).is_err());
    assert!(t.effects().is_empty());
    let mut t = tested(&m);
    t.register(KEY, b).unwrap();
    t.authorize(KEY, b, true).unwrap();
    assert_eq!(t.rights(KEY), 2);
    t.tick(50);
    assert_eq!(t.rights(KEY), 0);
    assert!(t.invoke(KEY, b).is_err());
    assert!(!kinds(&t).contains(&Effect::Invoke));
}

// CAP01, CAP04. Each cell is tested with and without a separate owner decision.
#[test]
fn cap_mode_does_not_delegate() {
    use Level::*;
    use Mode::*;
    let levels = [
        Read,
        Internal,
        Composed,
        App,
        SystemTrial,
        Install,
        CoreTrial,
        ApplyCore,
    ];
    for (mode, row) in [
        (Conservative, b"yaaaannn"),
        (Balanced, b"yyyaaaan"),
        (Autonomous, b"yyyyyayn"),
    ] {
        for (level, expected) in levels.into_iter().zip(row) {
            for approved in [false, true] {
                assert_eq!(mode.allows(level, false, approved), Err(Error::Denied));
                let ok = *expected == b'y' || (*expected == b'a' && approved);
                assert_eq!(mode.allows(level, true, approved).is_ok(), ok);
                assert_eq!(
                    mode.allows(ChangeControl, true, approved),
                    Err(Error::Denied)
                );
            }
        }
    }
}
