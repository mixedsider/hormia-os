//! Ordered recovery regressions through the public Broker and its independent synthetic World.
//!
//! These schedules model deliveries to a single owner, not concurrent journal writers.
//! Reconciliation has no separately metered read API; task balance is observed through
//! admission limits. Stop-audit failure and half-persisted resume records cannot be injected.

use hormia_os::{
    adapters::{
        SyntheticItem,
        phase2::{Meter, Stage, World},
    },
    broker::{Body, Broker, Control, Epoch, Finding, Lease, ResumeRequest},
    domain::{ActionState, Budget, Error, Instant, Target, Task},
};

const PURPOSE: u64 = 71;
const TASK: u64 = 5;
const OTHER_TASK: u64 = 6;
const OLD: u64 = 101;
const NEW: u64 = 102;
const RESERVATION: u64 = 6;
const PURPOSE_LIMIT: u64 = 12;
const TASK_LIMIT: u64 = 10;

fn cost(cost_units: u64) -> Budget {
    Budget {
        cost_units,
        ..Budget::default()
    }
}

fn target(id: u64) -> Target {
    Target { id, generation: 3 }
}

fn time(ms: u64) -> Instant {
    Instant { boot_id: 1, ms }
}

struct Fixture {
    broker: Broker,
    control: Control,
    world: World,
    body: Body,
    original: Lease,
}

impl Fixture {
    fn new() -> Self {
        let body = Body {
            task: Task {
                purpose_id: PURPOSE,
                goal_id: 19,
                task_id: TASK,
            },
            item: SyntheticItem {
                target: target(17),
                bytes: 73,
                content_id: 31,
            },
            source: target(23),
            destination: target(29),
            implementation: 1,
            contract: 1,
        };
        let world = World::new(body, time(7));
        let mut control = Control::new(
            [(PURPOSE, cost(PURPOSE_LIMIT))],
            [
                ((PURPOSE, TASK), cost(TASK_LIMIT)),
                ((PURPOSE, OTHER_TASK), cost(PURPOSE_LIMIT)),
            ],
        );
        control.bind_world(&world).unwrap();
        let original = control.grant(body).unwrap();
        Self {
            broker: Broker::default(),
            control,
            world,
            body,
            original,
        }
    }

    fn prepare(&mut self) {
        assert_eq!(
            self.broker.prepare(
                &mut self.control,
                OLD,
                self.body,
                cost(RESERVATION),
                Some(&self.original)
            ),
            Ok(ActionState::Prepared)
        );
    }

    fn start(&mut self) {
        let proposal = self
            .broker
            .propose_start(&self.control, OLD, &self.original)
            .unwrap();
        assert_eq!(
            self.broker
                .confirm_start(&mut self.control, &self.world, proposal),
            Ok(ActionState::Started)
        );
    }

    fn effect(&mut self, stage: Stage, meter: Meter) -> Result<(), Error> {
        self.world.set_meter(meter);
        self.broker.effect(
            &mut self.control,
            &mut self.world,
            OLD,
            &self.original,
            stage,
        )
    }

    fn restore(&mut self) {
        self.broker = Broker::restore(self.broker.snapshot(), &mut self.control).unwrap();
    }

    fn sequence(&self) -> u64 {
        self.broker.snapshot().sequence()
    }

    fn usage(&self, used: u64, held: u64) {
        assert_eq!(
            self.broker.purpose_usage(PURPOSE),
            (cost(used), cost(held)),
            "purpose usage"
        );
    }

    fn physical(&self, source: bool, destination: bool, copy: u64, remove: u64) {
        let observed = self.world.observe();
        assert_eq!(observed.source, source.then_some(self.body.item));
        assert_eq!(observed.destination, destination.then_some(self.body.item));
        assert_eq!((observed.copy_calls, observed.remove_calls), (copy, remove));
        assert!(observed.protected_unchanged);
    }

    fn read_finding(&self, expected: Finding) {
        assert_eq!(
            self.broker.reconcile(&self.control, &self.world, OLD),
            Ok(expected)
        );
    }

    fn settle(&mut self) -> Result<ActionState, Error> {
        self.broker
            .confirm_reconciliation(&mut self.control, &self.world, OLD)
    }

    fn stop_after_checking(&mut self) -> u64 {
        let before = self.sequence();
        self.control.fail_record_at(before + 2);
        assert_eq!(self.settle(), Err(Error::Unavailable));
        assert_eq!(self.broker.state(OLD), Some(ActionState::Checking));
        assert_eq!(self.sequence(), before + 1);
        self.sequence()
    }

    fn resume(&mut self) {
        let expected = self.control.epoch();
        let confirmation = self.control.confirm_resume().unwrap();
        assert_eq!(
            self.control.resume(
                &self.broker,
                true,
                ResumeRequest {
                    id: 1,
                    version: Some(1),
                    expected,
                    confirmation: Some(&confirmation),
                }
            ),
            Ok(())
        );
    }

    fn assert_replay(&mut self, expected: ActionState, new_key_error: Error) {
        let seq = self.sequence();
        let before = self.broker.purpose_usage(PURPOSE);
        assert_eq!(
            self.broker.prepare(
                &mut self.control,
                OLD,
                self.body,
                cost(1),
                Some(&self.original)
            ),
            Err(Error::Stale)
        );
        let fresh = self.control.grant(self.body).unwrap();
        assert_eq!(
            self.broker
                .prepare(&mut self.control, OLD, self.body, cost(1), Some(&fresh)),
            Ok(expected)
        );
        assert_eq!(
            self.broker
                .prepare(&mut self.control, NEW, self.body, cost(1), Some(&fresh)),
            Err(Error::KeyConflict)
        );
        let changed = Body {
            destination: target(37),
            ..self.body
        };
        let lease = self.control.grant(changed).unwrap();
        assert_eq!(
            self.broker
                .prepare(&mut self.control, OLD, changed, cost(1), Some(&lease)),
            Err(Error::KeyConflict)
        );
        assert_eq!(
            self.broker.prepare(
                &mut self.control,
                NEW,
                changed,
                cost(PURPOSE_LIMIT),
                Some(&lease)
            ),
            Err(new_key_error)
        );
        assert_eq!(self.broker.state(NEW), None);
        assert_eq!(self.sequence(), seq);
        assert_eq!(self.broker.purpose_usage(PURPOSE), before);
    }

    fn assert_headroom(&mut self, task_id: u64, remaining: u64) {
        let probe_key = 200 + task_id;
        let body = Body {
            item: SyntheticItem {
                target: target(43),
                ..self.body.item
            },
            task: Task {
                task_id,
                ..self.body.task
            },
            ..self.body
        };
        let lease = self.control.grant(body).unwrap();
        let seq = self.sequence();
        let before = self.broker.purpose_usage(PURPOSE);
        assert_eq!(
            self.broker.prepare(
                &mut self.control,
                probe_key,
                body,
                cost(remaining + 1),
                Some(&lease)
            ),
            Err(Error::Budget)
        );
        assert_eq!(self.broker.state(probe_key), None);
        assert_eq!(self.sequence(), seq);
        assert_eq!(
            self.broker.prepare(
                &mut self.control,
                probe_key,
                body,
                cost(remaining),
                Some(&lease)
            ),
            Ok(ActionState::Prepared)
        );
        assert_eq!(
            self.broker
                .confirm_reconciliation(&mut self.control, &self.world, probe_key),
            Ok(ActionState::Cancelled)
        );
        assert_eq!(self.sequence(), seq + 2);
        assert_eq!(self.broker.purpose_usage(PURPOSE), before);
    }
}

#[test]
fn recovery_replays_old_key_after_two_restarts_without_replaying_effects() {
    for (finding, terminal, used, held, copied, removed) in [
        (Finding::Unknown, ActionState::Review, 0, 6, 1, 0),
        (Finding::NotRun, ActionState::NotRun, 0, 0, 0, 0),
        (Finding::Verified, ActionState::Verified, 3, 0, 1, 1),
    ] {
        let mut f = Fixture::new();
        f.usage(0, 0);
        f.prepare();
        let prepared = f.sequence();
        // Deliver the waiting independent grant while the first action is still Prepared.
        let waiting = f.control.grant(f.body).unwrap();
        assert_eq!(
            f.broker.prepare(
                &mut f.control,
                OLD,
                f.body,
                cost(RESERVATION),
                Some(&waiting)
            ),
            Ok(ActionState::Prepared)
        );
        assert_eq!(f.sequence(), prepared);
        f.usage(0, 6);
        f.start();
        assert_eq!(f.sequence(), prepared + 1);
        match finding {
            Finding::Unknown => {
                f.world.fail_next_sync();
                assert_eq!(
                    f.effect(Stage::Copy, Meter::Unavailable),
                    Err(Error::Unknown)
                );
            }
            Finding::NotRun => {}
            Finding::Verified => {
                f.world.complete_next_at(Some(time(12)));
                assert_eq!(f.effect(Stage::Copy, Meter::Exact(cost(1))), Ok(()));
                f.world.set_clock(Some(time(18)));
                f.world.complete_next_at(Some(time(24)));
                assert_eq!(f.effect(Stage::Remove, Meter::Exact(cost(3))), Ok(()));
            }
            _ => unreachable!(),
        }
        let before_restore = f.sequence();
        f.restore();
        assert_eq!(f.sequence(), before_restore);
        assert_eq!(f.broker.state(OLD), Some(ActionState::Started));
        f.read_finding(finding);
        assert_eq!(f.sequence(), before_restore);
        let checking = f.stop_after_checking();
        f.usage(0, 6);
        f.restore();
        assert_eq!(f.sequence(), checking);
        assert_eq!(f.broker.state(OLD), Some(ActionState::Checking));
        assert_eq!(f.settle(), Ok(terminal));
        assert_eq!(f.broker.finding(OLD), Some(finding));
        assert_eq!(f.sequence(), checking + 1);
        assert_eq!(
            f.broker.purpose_usage(PURPOSE),
            (cost(used), cost(held)),
            "recovered meter settlement"
        );
        f.resume();
        f.assert_replay(
            terminal,
            if terminal == ActionState::Verified {
                Error::Budget
            } else {
                Error::Unknown
            },
        );
        // Task balance is private; same-task and sibling-task admission isolate both limits.
        f.assert_headroom(TASK, TASK_LIMIT - used - held);
        f.assert_headroom(OTHER_TASK, PURPOSE_LIMIT - used - held);
        f.physical(removed == 0, copied != 0, copied, removed);
    }
}

#[test]
fn settlement_restart_distinguishes_lost_ack_orphan_tail_and_unreadable_point() {
    for fault in ["lost-ack", "orphan-tail", "unreadable-point"] {
        let mut f = Fixture::new();
        f.prepare();
        f.start();
        assert_eq!(
            f.effect(
                Stage::Copy,
                Meter::Partial {
                    used: cost(3),
                    unknown: cost(2)
                }
            ),
            Ok(())
        );
        let checking = f.stop_after_checking();
        f.usage(0, 6);
        match fault {
            "orphan-tail" => f.control.interrupt_checkpoint_at(checking + 1),
            _ => f.control.lose_checkpoint_response_at(checking + 1),
        }
        assert_eq!(f.settle(), Err(Error::Unavailable));
        assert_eq!(f.sequence(), checking);
        assert_eq!(f.broker.state(OLD), Some(ActionState::Checking));
        let image = f.broker.snapshot();
        if fault == "unreadable-point" {
            f.control.set_stored_control_version(None);
            assert!(matches!(
                Broker::restore(image, &mut f.control),
                Err(Error::Unavailable)
            ));
            // Partial physical evidence is diagnostic only; do not infer authoritative balance.
            f.read_finding(Finding::Partial);
            assert_eq!(f.settle(), Err(Error::Unavailable));
            assert_eq!(
                f.broker
                    .prepare(&mut f.control, NEW, f.body, cost(1), Some(&f.original)),
                Err(Error::Unavailable)
            );
            assert_eq!(f.sequence(), checking);
            assert_eq!(f.broker.state(NEW), None);
            f.usage(0, 6); // last locally visible accounting only
        } else {
            let live = Broker::restore(image, &mut f.control).unwrap();
            let mut delayed_writer = std::mem::replace(&mut f.broker, live);
            let (state, sequence, used, held) = if fault == "lost-ack" {
                (ActionState::Review, checking + 1, 3, 2)
            } else {
                (ActionState::Checking, checking, 0, 6)
            };
            assert_eq!(
                f.broker.state(OLD),
                Some(state),
                "confirmed checkpoint selected on restart"
            );
            assert_eq!(f.sequence(), sequence);
            f.usage(used, held);
            assert_eq!(
                delayed_writer.confirm_reconciliation(&mut f.control, &f.world, OLD),
                Err(Error::Unavailable)
            );
            assert_eq!(delayed_writer.snapshot().sequence(), checking);
            assert_eq!(f.sequence(), sequence);
            // The orphan remains Checking until explicitly settled; the confirmed case is a no-op.
            for _ in 0..2 {
                assert_eq!(f.settle(), Ok(ActionState::Review));
                assert_eq!(f.sequence(), checking + 1);
                f.usage(3, 2);
            }
            assert_eq!(f.broker.finding(OLD), Some(Finding::Partial));
            f.resume();
            f.assert_replay(ActionState::Review, Error::Unknown);
            f.assert_headroom(TASK, 5);
            f.assert_headroom(OTHER_TASK, 7);
        }
        f.physical(true, true, 1, 0);
    }
}

#[test]
fn failed_resume_audit_and_new_stop_fence_a_held_continuation() {
    for resume_before_stop in [false, true] {
        let mut f = Fixture::new();
        f.prepare();
        f.start();
        assert_eq!(f.effect(Stage::Copy, Meter::Unavailable), Ok(()));
        assert_eq!(f.settle(), Ok(ActionState::Review));
        let seq = f.sequence();
        f.restore();
        let before = f.control.epoch();
        let confirmation = f.control.confirm_resume().unwrap();
        let request = ResumeRequest {
            id: 42,
            version: Some(1),
            expected: before,
            confirmation: Some(&confirmation),
        };
        f.control.fail_next_resume_audit();
        assert_eq!(
            f.control.resume(&f.broker, true, request),
            Err(Error::Unavailable),
            "resume must fail before becoming active when audit fails"
        );
        assert_eq!(f.control.epoch(), before);
        assert!(matches!(f.control.grant(f.body), Err(Error::Stopped)));
        assert_eq!(f.sequence(), seq);
        let after_resume = if resume_before_stop {
            let active = Epoch {
                control_seq: before.control_seq + 1,
                ..before
            };
            assert_eq!(f.control.resume(&f.broker, true, request), Ok(()));
            assert_eq!(f.control.epoch(), active);
            assert!(f.control.grant(f.body).is_ok());
            assert_eq!(
                f.broker.effect(
                    &mut f.control,
                    &mut f.world,
                    OLD,
                    &f.original,
                    Stage::Remove
                ),
                Err(Error::Stale)
            );
            assert_eq!(f.control.resume(&f.broker, true, request), Ok(()));
            assert_eq!(f.control.epoch(), active);
            active
        } else {
            before
        };
        f.control.stop().unwrap();
        let stopped = Epoch {
            control_seq: after_resume.control_seq + 1,
            stop_generation: before.stop_generation + 1,
        };
        assert_eq!(f.control.epoch(), stopped);
        assert_eq!(
            f.control.resume(&f.broker, true, request),
            Err(if resume_before_stop {
                Error::Stopped
            } else {
                Error::Stale
            })
        );
        assert_eq!(f.control.epoch(), stopped);
        assert!(matches!(f.control.grant(f.body), Err(Error::Stopped)));
        assert_eq!(
            f.broker.effect(
                &mut f.control,
                &mut f.world,
                OLD,
                &f.original,
                Stage::Remove
            ),
            Err(Error::Stopped)
        );
        f.read_finding(Finding::Partial);
        assert_eq!(f.sequence(), seq);
        assert_eq!(f.broker.state(OLD), Some(ActionState::Review));
        f.usage(0, 6);
        f.physical(true, true, 1, 0);
    }
}
