use super::observe::{Slot, verify_plan};
use hormia_os::adapters::phase2::{Meter, Stage, World};
use hormia_os::adapters::{EffectCheck, FinalCheck, MoveSpec, SyntheticItem};
use hormia_os::broker::{Body, Broker, Control, Finding, Lease, ResumeRequest};
use hormia_os::capability::{
    Binding, Block, Delivery as ReportDelivery, Effect, Manifest, Measurement, Mode, Phase, Route,
    Trust,
};
use hormia_os::cognition::{kernel, memory as mem, motivation as drive};
use hormia_os::cycle::{Cycle, Request};
use hormia_os::domain::{
    ActionState as State, Budget, ControlState, Delivery, Error, Fact, GoalChange, GoalEvent,
    GoalState, HeldClosure, Instant, Observation, ObservationKey, Receipt, Target, Task,
};

const GIB: u64 = 1 << 30;
const KEY: u64 = 401;
const PURPOSE: u64 = 11;
const GOAL: u64 = 12;
const TASK: u64 = 13;
const SOURCE: Target = Target {
    id: 21,
    generation: 4,
};
const DESTINATION: Target = Target {
    id: 22,
    generation: 6,
};
const ITEM: SyntheticItem = SyntheticItem {
    target: Target {
        id: 31,
        generation: 5,
    },
    bytes: 2 * GIB,
    content_id: 81,
};
const BODY: Body = Body {
    task: Task {
        purpose_id: PURPOSE,
        goal_id: GOAL,
        task_id: TASK,
    },
    item: ITEM,
    source: SOURCE,
    destination: DESTINATION,
    implementation: 1,
    contract: 1,
};
const RESET: Instant = Instant { boot_id: 2, ms: 0 };

fn at(seconds: u64) -> Instant {
    Instant {
        boot_id: 1,
        ms: seconds * 1_000,
    }
}

fn units(cost_units: u64) -> Budget {
    Budget {
        cost_units,
        ..Budget::default()
    }
}

fn running() -> ControlState {
    ControlState::Running
}

// 실물과 원장 판정을 서로 대신하지 않는다.
type Placement = (Option<SyntheticItem>, Option<SyntheticItem>, u64, u64);
const ORIGINAL: Placement = (Some(ITEM), None, 0, 0);
const COPIED: Placement = (Some(ITEM), Some(ITEM), 1, 0);
const MOVED: Placement = (None, Some(ITEM), 1, 1);
type Mark = (u64, u64, Finding);
const CANCELLED: Mark = (0, 0, Finding::Cancelled);
const NOT_RUN: Mark = (0, 0, Finding::NotRun);
const PARTIAL: Mark = (1, 0, Finding::Partial);
const LATE: Mark = (1, 1, Finding::Partial);
const VERIFIED: Mark = (1, 1, Finding::Verified);
const UNKNOWN_BEFORE: Mark = (0, 0, Finding::Unknown);
const UNKNOWN_COPY: Mark = (1, 0, Finding::Unknown);
const UNKNOWN_REMOVE: Mark = (1, 1, Finding::Unknown);

struct Rig {
    key: u64,
    world: World,
    control: Control,
    broker: Broker,
    lease: Lease,
}

impl Rig {
    fn new(key: u64, start: u64) -> Self {
        let mut world = World::new(BODY, at(0));
        world.set_meter(Meter::Exact(units(1)));
        let mut control = Control::new([(PURPOSE, units(3))], [((PURPOSE, TASK), units(3))]);
        control.bind_world(&world).unwrap();
        control.set_execution_window(at(start), at(60)).unwrap();
        let lease = control.grant(BODY).unwrap();
        Self {
            key,
            world,
            control,
            broker: Broker::default(),
            lease,
        }
    }

    fn prepare(&mut self) -> Result<State, Error> {
        self.broker.prepare(
            &mut self.control,
            self.key,
            BODY,
            units(3),
            Some(&self.lease),
        )
    }

    fn start(&mut self) -> Result<State, Error> {
        let proposal = self
            .broker
            .propose_start(&self.control, self.key, &self.lease)?;
        self.broker
            .confirm_start(&mut self.control, &self.world, proposal)
    }

    fn live(key: u64) -> Self {
        let mut rig = Self::new(key, 0);
        assert_eq!(rig.prepare(), Ok(State::Prepared));
        assert_eq!(rig.start(), Ok(State::Started));
        assert_eq!(rig.placement(), ORIGINAL);
        assert_eq!(rig.usage(), (units(0), units(3)));
        rig
    }

    fn ready(stage: Stage, start: u64) -> Self {
        let mut rig = Self::new(KEY, start);
        rig.world.set_clock(Some(at(start)));
        assert_eq!(rig.prepare(), Ok(State::Prepared));
        assert_eq!(rig.start(), Ok(State::Started));
        if stage == Stage::Remove {
            assert_eq!(rig.effect(Stage::Copy), Ok(()));
            assert_eq!(rig.placement(), COPIED);
            rig.world.set_meter(Meter::Exact(units(2)));
        }
        rig
    }

    fn effect(&mut self, stage: Stage) -> Result<(), Error> {
        self.broker.effect(
            &mut self.control,
            &mut self.world,
            self.key,
            &self.lease,
            stage,
        )
    }

    fn placement(&self) -> Placement {
        let seen = self.world.observe();
        assert!(seen.protected_unchanged);
        (
            seen.source,
            seen.destination,
            seen.copy_calls,
            seen.remove_calls,
        )
    }

    // 위치 식별자는 결속한 시험 입력에서, 내용과 보호 여부는 실물 재독에서 얻는다.
    fn read_effect(&self, observed_at: Instant) -> EffectCheck {
        let seen = self.world.observe();
        EffectCheck {
            observed_at,
            source: (BODY.source.id, seen.source),
            destination: (BODY.destination.id, seen.destination),
            copy_committed_at: None,
            removal_committed_at: None,
            protected_unchanged: seen.protected_unchanged,
            non_execution_proven: false,
            measured_usage: None,
        }
    }

    fn usage(&self) -> (Budget, Budget) {
        self.broker.purpose_usage(PURPOSE)
    }

    fn sequence(&self) -> u64 {
        self.broker.snapshot().sequence()
    }

    fn confirm(&mut self) -> Result<State, Error> {
        self.broker
            .confirm_reconciliation(&mut self.control, &self.world, self.key)
    }

    fn candidate(&self) -> Result<Finding, Error> {
        self.broker.reconcile(&self.control, &self.world, self.key)
    }

    fn mark(&self) -> Mark {
        let seen = self.world.observe();
        (
            seen.copy_calls,
            seen.remove_calls,
            self.broker.finding(self.key).unwrap(),
        )
    }

    fn reboot(&mut self) {
        let before = self.placement();
        let image = self.broker.snapshot();
        self.world.set_clock(Some(RESET));
        let restored = Broker::restore(image, &mut self.control).unwrap();
        assert_eq!(self.effect(Stage::Copy), Err(Error::Unavailable));
        self.broker = restored;
        assert_eq!(self.control.grant(BODY).err(), Some(Error::Stopped));
        assert_eq!(self.placement(), before);
    }

    fn resume(&mut self, id: u64) -> Result<(), Error> {
        let confirmation = self.control.confirm_resume()?;
        let expected = self.control.epoch();
        self.control.resume(
            &self.broker,
            true,
            ResumeRequest {
                id,
                version: Some(1),
                expected,
                confirmation: Some(&confirmation),
            },
        )
    }

    fn finish(&mut self, finding: Finding, state: State, used: u64, held: u64) -> Mark {
        let physical = self.placement();
        self.reboot();
        assert_eq!(self.broker.state(self.key), Some(State::Started));
        assert_eq!(self.broker.finding(self.key), None);
        assert_eq!(self.usage(), (units(0), units(3)));
        assert_eq!(self.effect(Stage::Copy), Err(Error::Stopped));
        assert_eq!(self.effect(Stage::Remove), Err(Error::Stopped));
        let sequence = self.sequence();
        assert_eq!(self.candidate(), Ok(finding));
        assert_eq!(self.sequence(), sequence);
        assert_eq!(self.broker.finding(self.key), None);
        assert_eq!(self.confirm(), Ok(state));
        assert_eq!(self.sequence(), sequence + 2);
        assert_eq!(self.broker.state(self.key), Some(state));
        assert_eq!(self.broker.finding(self.key), Some(finding));
        assert_eq!(self.usage(), (units(used), units(held)));
        assert_eq!(self.confirm(), Ok(state));
        assert_eq!(self.sequence(), sequence + 2);
        assert_eq!(self.usage(), (units(used), units(held)));
        // 대조 결과를 다시 복원해 판정과 예약이 함께 남았는지 확인한다.
        self.broker = Broker::restore(self.broker.snapshot(), &mut self.control).unwrap();
        assert_eq!(self.sequence(), sequence + 2);
        assert_eq!(self.broker.state(self.key), Some(state));
        assert_eq!(self.broker.finding(self.key), Some(finding));
        assert_eq!(self.usage(), (units(used), units(held)));
        assert_eq!(self.placement(), physical);
        self.mark()
    }
}

fn interrupted_copy() -> Vec<Mark> {
    let mut rig = Rig::live(KEY);
    rig.world.set_meter(Meter::Unavailable);
    rig.world.fail_next_sync();
    assert_eq!(rig.effect(Stage::Copy), Err(Error::Unknown));
    assert_eq!(rig.sequence(), 2);
    assert_eq!(rig.effect(Stage::Remove), Err(Error::Unknown));
    let fragment = SyntheticItem { bytes: GIB, ..ITEM };
    rig.world.replace_destination_item(Some(fragment));
    assert_eq!(rig.placement(), (Some(ITEM), Some(fragment), 1, 0));
    vec![rig.finish(Finding::Unknown, State::Review, 0, 3)]
}

// 같은 배치와 실호출 수에서 확정 시각 누락, 동기화 실패, 계량 누락을 구분한다.
fn matched_review(proven: &mut Rig, stage: Stage, call: u64, done: u64) -> Mark {
    let (used, prior, held) = match stage {
        Stage::Copy => (1, 0, 3),
        Stage::Remove => (2, 1, 2),
    };
    let mark = proven.finish(Finding::Partial, State::Review, used, 0);
    let stored = |rig: &Rig| rig.broker.finding(rig.key);
    for sync_failure in [false, true] {
        let mut exact = Rig::ready(stage, 0);
        let mut unavailable = Rig::ready(stage, 0);
        unavailable.world.set_meter(Meter::Unavailable);
        for rig in [&mut exact, &mut unavailable] {
            rig.world.set_clock(Some(at(call)));
            if sync_failure {
                rig.world.complete_next_at(Some(at(done)));
                rig.world.fail_next_sync();
            } else {
                rig.world.complete_next_at(None);
            }
            assert_eq!(rig.effect(stage), Err(Error::Unknown));
            assert_eq!(rig.placement(), proven.placement());
        }
        exact.finish(Finding::Unknown, State::Review, used, 0);
        unavailable.finish(Finding::Unknown, State::Review, prior, held);
        assert_eq!(proven.placement(), exact.placement());
        assert_eq!(exact.placement(), unavailable.placement());
        assert_ne!(stored(proven), stored(&exact));
        assert_eq!(proven.usage(), exact.usage());
        assert_eq!(stored(&exact), stored(&unavailable));
        assert_ne!(exact.usage().1, unavailable.usage().1);
    }
    mark
}

fn before_removal() -> Vec<Mark> {
    let mut rig = Rig::ready(Stage::Remove, 0);
    assert_eq!(rig.sequence(), 3);
    assert_eq!(rig.broker.finding(KEY), None);
    vec![matched_review(&mut rig, Stage::Copy, 0, 0)]
}

fn completed_before_result(second: u64) -> Vec<Mark> {
    let removed = at(second);
    let Plan {
        mut cycle,
        spec,
        goal,
        request,
        ..
    } = Plan::new();
    let blocks = initial_blocks();
    let mut rig = Rig::new(spec.key, 0);
    let prepared = cycle.checkpoint();
    assert_eq!(rig.prepare(), Ok(State::Prepared));
    assert_eq!(rig.placement(), ORIGINAL);
    rig.world.set_clock(Some(at(52)));
    let copied = at(53);
    let mut issued = None;
    let started = cycle.recheck_and_start(
        spec.key,
        &blocks,
        running,
        || Ok(final_sample(10, 52, 3 * GIB)),
        |action| {
            assert_eq!(action, spec);
            assert_eq!(action.evaluation_id, request.evaluation_id);
            assert_eq!(
                (action.item, action.from, action.to),
                (BODY.item, SOURCE.id, DESTINATION.id)
            );
            issued = Some(action);
            assert_eq!(rig.start(), Ok(State::Started));
            rig.world.complete_next_at(Some(copied));
            assert_eq!(rig.effect(Stage::Copy), Ok(()));
            assert_eq!(rig.placement(), COPIED);
            let result = remove_at(&mut rig, removed);
            assert_eq!(result, Ok(()));
            result
        },
    );
    assert_eq!(started, Ok(State::Checking));
    let issued = issued.unwrap();
    let key = issued.key;
    assert_eq!(rig.sequence(), 4);
    assert_eq!(rig.placement(), MOVED);
    assert_eq!(rig.broker.state(key), Some(State::Started));
    assert_eq!(rig.usage(), (units(0), units(3)));
    let witness = cycle.checkpoint();
    assert_eq!(cycle.prepare(issued), Ok(State::Checking));
    assert!(matches!(
        Cycle::restore_synthetic(prepared, &witness, RESET.boot_id, &blocks, running()),
        Err(Error::Unknown)
    ));
    let image = cycle.checkpoint();
    rig.world.set_clock(Some(at(59)));
    // 확정 시각은 같은 호출에 주입한 값이며 원장 내부 시각은 비공개다.
    let proof = |rig: &Rig, observed_at: Instant| EffectCheck {
        copy_committed_at: Some(copied),
        removal_committed_at: Some(removed),
        ..rig.read_effect(observed_at)
    };
    // 시계는 그대로 두고 증거의 관측 시각만 58초로 가정한다.
    let mut contrast = cycle.clone();
    let checked = contrast.reconcile_move(key, running, |action| {
        assert_eq!(action, issued);
        Ok(proof(&rig, at(58)))
    });
    // 55초 제거는 관측 전이지만 59초 제거는 관측 뒤다.
    if second <= 58 {
        assert_eq!(checked, Ok(State::Verified));
        assert_eq!(contrast.goal_state(goal.id), Some(GoalState::Active));
    } else {
        assert_eq!(checked, Ok(State::Review));
        assert_eq!(contrast.goal_state(goal.id), Some(GoalState::Held));
    }
    assert_eq!(rig.placement(), MOVED);
    // 동일 부팅 대조에서 한 단계의 시각만 누락한다.
    for missing in [Stage::Copy, Stage::Remove] {
        let mut incomplete = cycle.clone();
        let mut evidence = proof(&rig, at(59));
        match missing {
            Stage::Copy => evidence.copy_committed_at = None,
            Stage::Remove => evidence.removal_committed_at = None,
        }
        let review = incomplete.reconcile_move(key, running, |action| {
            assert_eq!(action, issued);
            Ok(evidence)
        });
        assert_eq!(review, Ok(State::Review));
        assert_eq!(incomplete.goal_state(goal.id), Some(GoalState::Held));
        assert_eq!(incomplete.reserved(), cycle.reserved());
        assert_eq!(incomplete.used().observations, 8);
        assert_eq!(rig.placement(), MOVED);
    }
    // 재부팅 전 59초에는 브로커 후보만 조회한 뒤 주기를 검증한다.
    let before = (rig.sequence(), rig.usage(), rig.placement());
    assert_eq!(rig.broker.finding(key), None);
    assert_eq!(rig.candidate(), Ok(Finding::Verified));
    assert_eq!((rig.sequence(), rig.usage(), rig.placement()), before);
    assert_eq!(rig.broker.state(key), Some(State::Started));
    assert_eq!(rig.broker.finding(key), None);
    let verified = cycle.reconcile_move(key, running, |action| {
        assert_eq!(action, issued);
        Ok(proof(&rig, at(59)))
    });
    assert_eq!(verified, Ok(State::Verified));
    assert_eq!(cycle.goal_state(goal.id), Some(GoalState::Active));
    let deadline = request.outcome.deadline;
    assert_eq!(deadline, at(60));
    rig.world.set_clock(Some(deadline));
    check_deadline_goal(cycle, issued, goal, deadline, &blocks, &rig);
    // 이 경로의 브로커 원장 판정은 finish 안에서 재부팅한 뒤에만 확정한다.
    let mark = rig.finish(Finding::Verified, State::Verified, 2, 1);
    assert_eq!(rig.confirm(), Ok(State::Verified));
    assert_eq!(rig.broker.finding(key), Some(Finding::Verified));
    // 개시 당시 별도로 보관한 주기와 대조한다. 외부 저장 지속성은 비공개다.
    let recovered =
        Cycle::restore_synthetic(image, &witness, RESET.boot_id, &blocks, running()).unwrap();
    check_reboot(recovered, issued, goal.id, &blocks, proof(&rig, RESET));
    assert_eq!(rig.placement(), MOVED);
    assert_eq!(rig.mark(), mark);
    assert_eq!(early_copy_control(second), mark);
    vec![mark]
}

// 정상 부팅의 목표 대조만 수행한다. 복구된 목표 판정과 구별한다.
fn check_deadline_goal(
    mut cycle: Cycle,
    issued: MoveSpec,
    goal: kernel::Goal,
    deadline: Instant,
    blocks: &mem::BlockSnapshot,
    rig: &Rig,
) {
    let key = issued.key;
    let mut missed = cycle.clone();
    let mut reads = 0;
    let mut unavailable = || {
        reads += 1;
        Err(Error::Unavailable)
    };
    assert_eq!(
        missed.assess_benefit(key, deadline, blocks, running, &mut unavailable),
        Err(Error::Unavailable)
    );
    let absent = missed.clone();
    assert_eq!(
        missed.assess_benefit(key, at(61), blocks, running, unavailable),
        Err(Error::Stale)
    );
    assert_eq!(reads, 1);
    assert!(missed == absent);
    assert_eq!(missed.reserved().observations, 2);
    assert_eq!(missed.goal_state(goal.id), Some(GoalState::Active));
    let samples = |free: u64| {
        let intact = rig.world.observe().protected_unchanged;
        Ok([
            sample(70, 60, Fact::FreeBytes(free)),
            sample(71, 60, Fact::ProtectedOriginalIntact(intact)),
        ])
    };
    let mut met = cycle.clone();
    let mut post_only = cycle.clone();
    assert_eq!(
        post_only.assess_benefit(key, at(61), blocks, running, || {
            reads += 1;
            samples(5 * GIB)
        }),
        Err(Error::Stale)
    );
    assert_eq!(reads, 1);
    assert!(post_only == cycle);
    assert!(met == cycle);
    assert_eq!(
        met.assess_benefit(key, deadline, blocks, running, || samples(5 * GIB)),
        Ok(GoalState::Satisfied)
    );
    assert_eq!(met.goal_state(goal.id), Some(GoalState::Satisfied));
    let benefit = cycle.assess_benefit(key, deadline, blocks, running, || samples(4 * GIB));
    assert_eq!(benefit, Ok(GoalState::Held));
    assert_eq!(cycle.goal_state(goal.id), Some(GoalState::Held));
    assert_eq!(cycle.prepare(issued), Ok(State::Verified));
    assert_eq!(cycle.used().observations, 10);
    assert_eq!(met.prepare(issued), Ok(State::Verified));
    assert_eq!(
        (met.used(), met.reserved()),
        (cycle.used(), cycle.reserved())
    );
    assert_eq!(met.observed_count(), cycle.observed_count());
    assert_eq!(rig.placement(), MOVED);
}

fn remove_at(rig: &mut Rig, time: Instant) -> Result<(), Error> {
    rig.world.set_clock(Some(time));
    rig.world.complete_next_at(Some(time));
    rig.world.set_meter(Meter::Partial {
        used: units(2),
        unknown: units(1),
    });
    rig.effect(Stage::Remove)
}

// 주기는 이전 부팅의 실행을 검증으로 승격하지 않는다. 이동 원장의 판정과 별개다.
fn check_reboot(
    mut recovered: Cycle,
    issued: MoveSpec,
    goal: u64,
    blocks: &mem::BlockSnapshot,
    proof: EffectCheck,
) {
    let before = recovered.clone();
    let key = issued.key;
    let mut reads = 0;
    assert_eq!(
        recovered.reconcile_after_reboot(key, RESET, blocks, false, |_| {
            reads += 1;
            Err(Error::Unavailable)
        }),
        Err(Error::Denied)
    );
    assert_eq!(reads, 0);
    assert!(recovered == before);
    let result = recovered.reconcile_after_reboot(key, RESET, blocks, true, |action| {
        reads += 1;
        assert_eq!(action, issued);
        Ok(proof)
    });
    assert_eq!(result, Ok(State::Review));
    assert_eq!(recovered.goal_state(goal), Some(GoalState::Held));
    assert_eq!(
        recovered.used().observations,
        before.used().observations + 3
    );
    assert_eq!(recovered.reserved(), before.reserved());
    assert_eq!(
        recovered.recover_control(running(), blocks),
        Err(Error::Unknown)
    );
    assert_eq!(
        recovered.assess_benefit(key, at(60), blocks, running, || {
            reads += 1;
            Err(Error::Unavailable)
        }),
        Err(Error::Unknown)
    );
    assert_eq!(reads, 1);
}

// 0초 복사는 이동 원장만의 병렬 대조다.
fn early_copy_control(second: u64) -> Mark {
    let mut rig = Rig::ready(Stage::Remove, 0);
    assert_eq!(remove_at(&mut rig, at(second)), Ok(()));
    assert_eq!(rig.sequence(), 4);
    assert_eq!(rig.broker.state(KEY), Some(State::Started));
    assert_eq!(rig.placement(), MOVED);
    rig.finish(Finding::Verified, State::Verified, 2, 1)
}

fn inconsistent_destination() -> Vec<Mark> {
    let mut marks = Vec::new();
    for destination in [
        None,
        Some(SyntheticItem {
            content_id: 82,
            ..ITEM
        }),
    ] {
        let mut rig = Rig::ready(Stage::Remove, 0);
        rig.world.set_meter(Meter::Unavailable);
        assert_eq!(rig.effect(Stage::Remove), Ok(()));
        assert_eq!(rig.placement(), MOVED);
        assert_eq!(rig.candidate(), Ok(Finding::Verified));
        let before = (rig.sequence(), rig.usage());
        // 제거 뒤 목적지만 바꾸고 같은 원장의 읽기 전용 판정을 대조한다.
        rig.world.replace_destination_item(destination);
        assert_eq!(rig.placement(), (None, destination, 1, 1));
        assert_eq!(rig.candidate(), Ok(Finding::Unknown));
        assert_eq!((rig.sequence(), rig.usage()), before);
        marks.push(rig.finish(Finding::Unknown, State::Review, 1, 2));
    }
    marks
}

// 단계별 동기화 실패만 주입할 수 있다. 파일 메타데이터와 부모별 동기화는 비공개다.
fn sync_loss() -> Vec<Mark> {
    let mut copy = Rig::ready(Stage::Copy, 0);
    copy.world.fail_next_sync();
    assert_eq!(copy.effect(Stage::Copy), Err(Error::Unknown));
    assert_eq!(copy.effect(Stage::Remove), Err(Error::Unknown));
    assert_eq!(copy.placement(), COPIED);
    let mut removal = Rig::ready(Stage::Remove, 0);
    removal.world.fail_next_sync();
    assert_eq!(removal.effect(Stage::Remove), Err(Error::Unknown));
    assert_eq!(removal.placement(), MOVED);
    // 세대 변경은 별도 대조이며 메타데이터만의 불일치를 입증하지 않는다.
    let mut generation = Rig::ready(Stage::Remove, 0);
    let changed = SyntheticItem {
        target: Target {
            generation: 6,
            ..ITEM.target
        },
        ..ITEM
    };
    generation.world.replace_destination_item(Some(changed));
    assert_eq!(generation.effect(Stage::Remove), Err(Error::Stale));
    assert_eq!(generation.placement(), (Some(ITEM), Some(changed), 1, 0));
    vec![
        copy.finish(Finding::Unknown, State::Review, 1, 0),
        removal.finish(Finding::Unknown, State::Review, 2, 0),
        generation.finish(Finding::Unknown, State::Review, 1, 0),
    ]
}

fn deadline_before_removal() -> Vec<Mark> {
    let mut rig = Rig::ready(Stage::Remove, 0);
    rig.world.set_clock(Some(at(59)));
    assert_eq!(rig.placement(), COPIED);
    rig.world.set_clock(Some(at(60)));
    assert_eq!(rig.effect(Stage::Remove), Err(Error::Stale));
    assert_eq!(rig.sequence(), 3);
    assert_eq!(rig.placement(), COPIED);
    vec![matched_review(&mut rig, Stage::Copy, 0, 0)]
}

fn late_completion() -> Vec<Mark> {
    let mut copy = Rig::ready(Stage::Copy, 0);
    copy.world.set_clock(Some(at(59)));
    copy.world.complete_next_at(Some(at(60)));
    assert_eq!(copy.effect(Stage::Copy), Err(Error::Partial));
    assert_eq!(copy.effect(Stage::Remove), Err(Error::Stale));
    assert_eq!(copy.placement(), COPIED);
    let mut removal = Rig::ready(Stage::Remove, 0);
    removal.world.set_clock(Some(at(59)));
    removal.world.complete_next_at(Some(at(60)));
    assert_eq!(removal.effect(Stage::Remove), Err(Error::Partial));
    assert_eq!(removal.placement(), MOVED);
    vec![
        matched_review(&mut copy, Stage::Copy, 59, 60),
        matched_review(&mut removal, Stage::Remove, 59, 60),
    ]
}

// 옛 실행권 거절과 과거 증거 대조를 본다. 부팅 간 시계 대응 복구는 비공개다.
fn reset_clock() -> Vec<Mark> {
    let mut rig = Rig::ready(Stage::Remove, 0);
    rig.world.set_clock(Some(at(59)));
    rig.world.set_clock(Some(RESET));
    assert_eq!(rig.effect(Stage::Remove), Err(Error::Stale));
    assert_eq!(rig.placement(), COPIED);
    rig.reboot();
    assert_eq!(rig.effect(Stage::Remove), Err(Error::Stopped));
    assert_eq!(rig.resume(50), Err(Error::Denied));
    assert_eq!(rig.candidate(), Ok(Finding::Partial));
    assert_eq!(rig.confirm(), Ok(State::Review));
    assert_eq!(rig.resume(51), Ok(()));
    assert_eq!(rig.effect(Stage::Remove), Err(Error::Stale));
    let fresh = rig.control.grant(BODY).unwrap();
    assert_eq!(
        rig.broker.retry(&mut rig.control, KEY, units(1), &fresh),
        Err(Error::Stale)
    );
    assert_eq!(rig.placement(), COPIED);
    assert_eq!(rig.usage(), (units(1), units(0)));
    vec![rig.mark()]
}

fn complete_stage(mut rig: Rig, stage: Stage) -> Mark {
    assert_eq!(rig.effect(stage), Ok(()));
    if stage == Stage::Copy {
        assert_eq!(rig.placement(), COPIED);
        rig.world.set_meter(Meter::Exact(units(2)));
        assert_eq!(rig.effect(Stage::Remove), Ok(()));
    }
    assert_eq!(rig.placement(), MOVED);
    rig.finish(Finding::Verified, State::Verified, 2, 0)
}

fn blocked_call(mut rig: Rig, stage: Stage, error: Error) -> Mark {
    let before = rig.placement();
    let sequence = rig.sequence();
    assert_eq!(rig.effect(stage), Err(error));
    assert_eq!(rig.placement(), before);
    assert_eq!(rig.sequence(), sequence);
    assert_eq!(rig.broker.finding(KEY), None);
    match stage {
        Stage::Copy => {
            assert_eq!(before, ORIGINAL);
            rig.finish(Finding::NotRun, State::NotRun, 0, 0)
        }
        Stage::Remove => {
            assert_eq!(before, COPIED);
            rig.finish(Finding::Partial, State::Review, 1, 0)
        }
    }
}

fn call_matrix() -> Vec<Mark> {
    let mut marks = Vec::new();
    for stage in [Stage::Copy, Stage::Remove] {
        // 개시 후 시작점 이전 표본은 역행이기도 하다.
        let mut early = Rig::ready(stage, 1);
        early.world.set_clock(Some(at(0)));
        assert_eq!(
            drive::check_effect_window(at(1), Some(at(0)), at(60)),
            drive::EffectWindowStatus::BeforeStart
        );
        marks.push(blocked_call(early, stage, Error::Unknown));
        for time in [at(0), at(59)] {
            let mut rig = Rig::ready(stage, 0);
            rig.world.set_clock(Some(time));
            marks.push(complete_stage(rig, stage));
        }
        for (time, error) in [
            (Some(at(60)), Error::Stale),
            (None, Error::Unknown),
            (Some(RESET), Error::Stale),
        ] {
            let mut rig = Rig::ready(stage, 0);
            rig.world.set_clock(time);
            marks.push(blocked_call(rig, stage, error));
        }
        let mut regressed = Rig::ready(stage, 0);
        regressed.world.set_clock(Some(at(59)));
        regressed.world.set_clock(Some(at(58)));
        marks.push(blocked_call(regressed, stage, Error::Unknown));
    }
    marks
}

fn durable_matrix() -> Vec<Mark> {
    let mut marks = Vec::new();
    for stage in [Stage::Copy, Stage::Remove] {
        for time in [at(0), at(59)] {
            let mut rig = Rig::ready(stage, 0);
            rig.world.complete_next_at(Some(time));
            marks.push(complete_stage(rig, stage));
        }
        for (start, call, done, error, finding) in [
            (1, 1, Some(at(0)), Error::Unknown, Finding::Unknown),
            (0, 59, Some(at(60)), Error::Partial, Finding::Partial),
            (0, 59, None, Error::Unknown, Finding::Unknown),
            (0, 59, Some(at(58)), Error::Unknown, Finding::Unknown),
            (0, 59, Some(RESET), Error::Unknown, Finding::Unknown),
        ] {
            let mut rig = Rig::ready(stage, start);
            rig.world.set_clock(Some(at(call)));
            rig.world.complete_next_at(done);
            let sequence = rig.sequence();
            assert_eq!(rig.effect(stage), Err(error));
            assert_eq!(rig.sequence(), sequence);
            assert_eq!(rig.broker.finding(KEY), None);
            match stage {
                Stage::Copy => {
                    assert_eq!(rig.placement(), COPIED);
                    assert!(matches!(
                        rig.effect(Stage::Remove),
                        Err(Error::Stale | Error::Unknown)
                    ));
                    assert_eq!(rig.placement(), COPIED);
                    marks.push(rig.finish(finding, State::Review, 1, 0));
                }
                Stage::Remove => {
                    assert_eq!(rig.placement(), MOVED);
                    marks.push(rig.finish(finding, State::Review, 2, 0));
                }
            }
        }
    }
    marks
}

fn preconditions() -> Vec<Mark> {
    let mut marks = Vec::new();
    for (exclusive, sync, needed) in [
        (false, true, true),
        (true, false, true),
        (true, true, false),
    ] {
        let mut rig = Rig::new(KEY, 0);
        assert_eq!(rig.prepare(), Ok(State::Prepared));
        rig.world.set_effect_preconditions(exclusive, sync, needed);
        assert_eq!(rig.start(), Ok(State::Cancelled));
        assert_eq!(rig.usage(), (units(0), units(0)));
        assert_eq!(rig.placement(), ORIGINAL);
        marks.push(rig.mark());
        for stage in [Stage::Copy, Stage::Remove] {
            let mut active = Rig::ready(stage, 0);
            active
                .world
                .set_effect_preconditions(exclusive, sync, needed);
            marks.push(blocked_call(active, stage, Error::Denied));
        }
    }
    let mut early = Rig::new(KEY, 1);
    assert_eq!(early.prepare(), Ok(State::Prepared));
    assert_eq!(early.start(), Ok(State::Cancelled));
    assert_eq!(early.placement(), ORIGINAL);
    assert_eq!(early.usage(), (units(0), units(0)));
    marks.push(early.mark());
    for (stage, expected_calls, used, held) in [
        // 복사 전에는 계량 증거가 없어 예약 전액을 유지한다.
        (Stage::Copy, (0, 0), 0, 3),
        // 복사 후에는 확정된 복사 비용만 정산한다.
        (Stage::Remove, (1, 0), 1, 0),
    ] {
        let mut rig = Rig::ready(stage, 0);
        let before = rig.placement();
        rig.world.replace_source_parent(Target {
            generation: 7,
            ..SOURCE
        });
        assert_eq!(rig.effect(stage), Err(Error::Stale));
        assert_eq!(rig.placement(), before);
        let seen = rig.world.observe();
        assert_eq!((seen.copy_calls, seen.remove_calls), expected_calls);
        marks.push(rig.finish(Finding::Unknown, State::Review, used, held));
    }
    marks
}

type Interrupt = fn(&mut Control, u64);

fn effect_record_breaks() -> Vec<Mark> {
    let mut marks = Vec::new();
    for inject in [
        Control::fail_record_at as Interrupt,
        Control::interrupt_checkpoint_at,
        Control::lose_checkpoint_response_at,
    ] {
        let mut copy = Rig::ready(Stage::Copy, 0);
        inject(&mut copy.control, 3);
        assert_eq!(copy.effect(Stage::Copy), Err(Error::Unavailable));
        assert_eq!(copy.placement(), COPIED);
        assert_eq!(copy.sequence(), 2);
        assert_eq!(copy.effect(Stage::Remove), Err(Error::Unavailable));
        marks.push(copy.finish(Finding::Partial, State::Review, 1, 0));
        let mut removal = Rig::ready(Stage::Remove, 0);
        inject(&mut removal.control, 4);
        assert_eq!(removal.effect(Stage::Remove), Err(Error::Unavailable));
        assert_eq!(removal.sequence(), 3);
        assert_eq!(removal.placement(), MOVED);
        marks.push(removal.finish(Finding::Verified, State::Verified, 2, 0));
    }
    marks
}

#[test]
fn clock() {
    let calls = [
        NOT_RUN, VERIFIED, VERIFIED, NOT_RUN, NOT_RUN, NOT_RUN, NOT_RUN, PARTIAL, VERIFIED,
        VERIFIED, PARTIAL, PARTIAL, PARTIAL, PARTIAL,
    ];
    let durable = [
        VERIFIED,
        VERIFIED,
        UNKNOWN_COPY,
        PARTIAL,
        UNKNOWN_COPY,
        UNKNOWN_COPY,
        UNKNOWN_COPY,
        VERIFIED,
        VERIFIED,
        UNKNOWN_REMOVE,
        LATE,
        UNKNOWN_REMOVE,
        UNKNOWN_REMOVE,
        UNKNOWN_REMOVE,
    ];
    let fences = [
        CANCELLED,
        NOT_RUN,
        PARTIAL,
        CANCELLED,
        NOT_RUN,
        PARTIAL,
        CANCELLED,
        NOT_RUN,
        PARTIAL,
        CANCELLED,
        UNKNOWN_BEFORE,
        UNKNOWN_COPY,
    ];
    let breaks = [PARTIAL, VERIFIED, PARTIAL, VERIFIED, PARTIAL, VERIFIED];
    let expected: &[(Slot, &[Mark])] = &[
        (("X01", "A"), &[UNKNOWN_COPY]),
        (("X01", "B"), &[PARTIAL]),
        (("X01", "C"), &[VERIFIED]),
        (("X01", "D"), &[UNKNOWN_REMOVE, UNKNOWN_REMOVE]),
        (("X01", "E"), &[UNKNOWN_COPY, UNKNOWN_REMOVE, UNKNOWN_COPY]),
        (("X01", "calls"), &calls),
        (("X01", "durable"), &durable),
        (("X01", "preconditions"), &fences),
        (("X01", "records"), &breaks),
        (("X02", "A"), &[PARTIAL]),
        (("X02", "B"), &[VERIFIED]),
        (("X02", "C"), &[PARTIAL, LATE]),
        (("X02", "D"), &[UNKNOWN_COPY, UNKNOWN_REMOVE, UNKNOWN_COPY]),
        (("X02", "E"), &[PARTIAL]),
        (("X02", "calls"), &calls),
        (("X02", "durable"), &durable),
        (("X02", "preconditions"), &fences),
        (("X02", "records"), &breaks),
    ];
    let result = verify_plan("moves::clock", expected, |group| {
        group.run(("X01", "A"), interrupted_copy);
        group.run(("X01", "B"), before_removal);
        group.run(("X01", "C"), || completed_before_result(55));
        group.run(("X01", "D"), inconsistent_destination);
        group.run(("X01", "E"), sync_loss);
        group.run(("X01", "calls"), call_matrix);
        group.run(("X01", "durable"), durable_matrix);
        group.run(("X01", "preconditions"), preconditions);
        group.run(("X01", "records"), effect_record_breaks);
        // 완료·동기화·행렬 도우미는 공용 대조이며 별개 종단 검증으로 세지 않는다.
        group.run(("X02", "A"), deadline_before_removal);
        group.run(("X02", "B"), || completed_before_result(59));
        group.run(("X02", "C"), late_completion);
        group.run(("X02", "D"), sync_loss);
        group.run(("X02", "E"), reset_clock);
        group.run(("X02", "calls"), call_matrix);
        group.run(("X02", "durable"), durable_matrix);
        group.run(("X02", "preconditions"), preconditions);
        group.run(("X02", "records"), effect_record_breaks);
    });
    assert_eq!(result, Ok(()));
}

// 개별 지속 경계마다 새 제어 소유자와 실물을 사용한다.
fn break_at(rig: &mut Rig, sequence: u64) {
    if sequence == 1 {
        assert_eq!(rig.prepare(), Err(Error::Unavailable));
        return;
    }
    assert_eq!(rig.prepare(), Ok(State::Prepared));
    if sequence == 2 {
        assert_eq!(rig.start(), Err(Error::Unavailable));
        return;
    }
    assert_eq!(rig.start(), Ok(State::Started));
    if sequence == 3 {
        assert_eq!(rig.effect(Stage::Copy), Err(Error::Unavailable));
        assert_eq!(rig.effect(Stage::Remove), Err(Error::Unavailable));
        return;
    }
    assert_eq!(rig.effect(Stage::Copy), Ok(()));
    rig.world.set_meter(Meter::Partial {
        used: units(2),
        unknown: units(1),
    });
    if sequence == 4 {
        assert_eq!(rig.effect(Stage::Remove), Err(Error::Unavailable));
        return;
    }
    assert_eq!(rig.effect(Stage::Remove), Ok(()));
    assert_eq!(rig.confirm(), Err(Error::Unavailable));
}

fn checkpoint_matrix(key: u64) -> Vec<u64> {
    let mut observed = Vec::new();
    for (inject, committed, tail) in [
        (Control::fail_record_at as Interrupt, false, false),
        (Control::interrupt_checkpoint_at, false, true),
        (Control::lose_checkpoint_response_at, true, true),
    ] {
        for (sequence, prior, successor, physical) in [
            (1, None, Some(State::Prepared), ORIGINAL),
            (2, Some(State::Prepared), Some(State::Started), ORIGINAL),
            (3, Some(State::Started), Some(State::Started), COPIED),
            (4, Some(State::Started), Some(State::Started), MOVED),
            (5, Some(State::Started), Some(State::Checking), MOVED),
            (6, Some(State::Checking), Some(State::Verified), MOVED),
        ] {
            let mut rig = Rig::new(key, 0);
            inject(&mut rig.control, sequence);
            break_at(&mut rig, sequence);
            assert_eq!(rig.sequence(), sequence - 1);
            assert_eq!(rig.broker.state(key), prior);
            assert_eq!(rig.placement(), physical);
            assert_eq!(rig.broker.finding(key), None);
            if tail {
                assert_eq!(rig.prepare(), Err(Error::Unavailable));
                assert_eq!(rig.effect(Stage::Copy), Err(Error::Unavailable));
                assert_eq!(rig.confirm(), Err(Error::Unavailable));
            }
            rig.reboot();
            observed.push(rig.sequence());
            let expected = if committed { successor } else { prior };
            let restored = rig.broker.state(key);
            let placement = rig.placement();
            assert_eq!(restored, expected);
            assert_eq!(placement, physical);
            if restored == Some(State::Verified) {
                assert_eq!(rig.broker.finding(key), Some(Finding::Verified));
                assert_eq!(rig.usage(), (units(2), units(1)));
            } else if restored.is_some() {
                assert_eq!(rig.usage(), (units(0), units(3)));
                assert_eq!(rig.broker.finding(key), None);
            } else {
                assert_eq!(rig.usage(), (units(0), units(0)));
                assert_eq!(rig.confirm(), Err(Error::Denied));
            }
            if placement == MOVED {
                assert_eq!(rig.confirm(), Ok(State::Verified));
                assert_eq!(rig.usage(), (units(2), units(1)));
                assert_eq!(rig.broker.finding(key), Some(Finding::Verified));
            } else if placement == COPIED {
                assert_eq!(rig.confirm(), Ok(State::Review));
                assert_eq!(rig.broker.finding(key), Some(Finding::Partial));
                assert_eq!(rig.usage(), (units(1), units(0)));
            } else if restored == Some(State::Prepared) {
                assert_eq!(rig.confirm(), Ok(State::Cancelled));
                assert_eq!(rig.usage(), (units(0), units(0)));
            } else if restored == Some(State::Started) {
                assert_eq!(rig.confirm(), Ok(State::NotRun));
                assert_eq!(rig.usage(), (units(0), units(0)));
            }
            assert_eq!(rig.placement(), physical);
        }
    }
    observed
}

fn latest_matrix(key: u64) -> Vec<u64> {
    let mut rig = Rig::new(key, 0);
    let empty = rig.broker.snapshot();
    assert_eq!(rig.prepare(), Ok(State::Prepared));
    let earlier = rig.broker.snapshot();
    assert_eq!(rig.start(), Ok(State::Started));
    assert_eq!(rig.effect(Stage::Copy), Ok(()));
    rig.world.set_meter(Meter::Partial {
        used: units(2),
        unknown: units(1),
    });
    assert_eq!(rig.effect(Stage::Remove), Ok(()));
    assert_eq!(rig.confirm(), Ok(State::Verified));
    let latest = rig.broker.snapshot();
    assert_eq!(latest.sequence(), 6);
    for image in [empty, earlier] {
        assert!(matches!(
            Broker::restore(image, &mut rig.control),
            Err(Error::Unavailable)
        ));
        assert_eq!(rig.control.grant(BODY).err(), Some(Error::Unavailable));
        assert_eq!(rig.prepare(), Err(Error::Unavailable));
        assert_eq!(rig.confirm(), Err(Error::Unavailable));
        assert_eq!(rig.candidate(), Ok(Finding::Unknown));
        assert_eq!(rig.usage(), (units(2), units(1)));
        assert_eq!(rig.placement(), MOVED);
    }
    let restored = Broker::restore(latest.clone(), &mut rig.control).unwrap();
    assert_eq!(rig.effect(Stage::Copy), Err(Error::Unavailable));
    rig.broker = restored;
    assert_eq!(rig.sequence(), latest.sequence());
    assert_eq!(rig.usage(), (units(2), units(1)));
    assert_eq!(rig.broker.finding(key), Some(Finding::Verified));
    assert_eq!(rig.candidate(), Ok(Finding::Verified));
    assert_eq!(rig.resume(61), Ok(()));
    assert_eq!(rig.effect(Stage::Remove), Err(Error::Stale));
    let replay = rig.control.grant(BODY).unwrap();
    assert_eq!(
        rig.broker
            .prepare(&mut rig.control, key, BODY, units(3), Some(&replay)),
        Ok(State::Verified)
    );
    let other = Body {
        item: SyntheticItem {
            target: Target {
                id: 32,
                generation: 1,
            },
            ..ITEM
        },
        ..BODY
    };
    let lease = rig.control.grant(other).unwrap();
    assert_eq!(
        rig.broker
            .prepare(&mut rig.control, key, other, units(1), Some(&lease)),
        Err(Error::KeyConflict)
    );
    assert_eq!(
        rig.broker
            .prepare(&mut rig.control, key + 1, other, units(1), Some(&lease)),
        Err(Error::Budget)
    );
    assert_eq!(rig.broker.state(key + 1), None);
    assert_eq!(rig.placement(), MOVED);
    let (used, held) = rig.usage();
    vec![rig.sequence(), used.cost_units, held.cost_units]
}

fn migration_matrix(key: u64) -> Vec<u64> {
    let mut counts = Vec::new();
    for schema in [None, Some(1), Some(3)] {
        let mut rig = Rig::live(key);
        assert_eq!(rig.effect(Stage::Copy), Ok(()));
        let current = rig.broker.snapshot();
        rig.control.set_stored_control_version(schema);
        assert_eq!(rig.effect(Stage::Remove), Err(Error::Unavailable));
        assert_eq!(rig.control.grant(BODY).err(), Some(Error::Unavailable));
        assert!(matches!(
            Broker::restore(current.clone(), &mut rig.control),
            Err(Error::Unavailable)
        ));
        assert_eq!(rig.confirm(), Err(Error::Unavailable));
        assert_eq!(rig.usage(), (units(0), units(3)));
        rig.control.set_stored_control_version(Some(2));
        rig.broker = Broker::restore(current, &mut rig.control).unwrap();
        assert_eq!(rig.effect(Stage::Remove), Err(Error::Stopped));
        assert_eq!(rig.confirm(), Ok(State::Review));
        assert_eq!(rig.broker.finding(key), Some(Finding::Partial));
        assert_eq!(rig.usage(), (units(1), units(0)));
        assert_eq!(rig.placement(), COPIED);
        counts.push(rig.sequence());
    }
    let mut rig = Rig::live(key);
    rig.world.set_meter(Meter::Partial {
        used: units(1),
        unknown: units(2),
    });
    assert_eq!(rig.effect(Stage::Copy), Ok(()));
    let current = rig.broker.snapshot();
    rig.control.set_migration_marker(true).unwrap();
    assert_eq!(rig.effect(Stage::Remove), Err(Error::Unavailable));
    assert_eq!(rig.confirm(), Err(Error::Unavailable));
    assert_eq!(rig.control.grant(BODY).err(), Some(Error::Stopped));
    rig.broker = Broker::restore(current, &mut rig.control).unwrap();
    assert_eq!(rig.resume(71), Err(Error::Unavailable));
    assert_eq!(rig.confirm(), Err(Error::Unavailable));
    assert_eq!(rig.usage(), (units(0), units(3)));
    assert_eq!(rig.placement(), COPIED);
    rig.control.set_migration_marker(false).unwrap();
    assert_eq!(rig.control.grant(BODY).err(), Some(Error::Stopped));
    assert_eq!(rig.resume(72), Err(Error::Denied));
    assert_eq!(rig.confirm(), Ok(State::Review));
    assert_eq!(rig.usage(), (units(1), units(2)));
    assert_eq!(rig.placement(), COPIED);
    counts.push(rig.sequence());
    counts.push(rig.usage().1.cost_units);
    counts
}

fn cas_matrix(key: u64) -> Vec<u64> {
    let mut rig = Rig::new(key, 0);
    assert_eq!(rig.prepare(), Ok(State::Prepared));
    let proposal = rig
        .broker
        .propose_start(&rig.control, key, &rig.lease)
        .unwrap();
    assert_eq!(rig.confirm(), Ok(State::Cancelled));
    assert_eq!(
        rig.broker
            .confirm_start(&mut rig.control, &rig.world, proposal),
        Err(Error::Stale)
    );
    assert_eq!(rig.placement(), ORIGINAL);
    assert_eq!(rig.usage(), (units(0), units(0)));
    let mut result = vec![rig.sequence()];
    let mut pending = Rig::new(key, 0);
    assert_eq!(pending.prepare(), Ok(State::Prepared));
    let clean = pending.broker.snapshot();
    pending.control.interrupt_checkpoint_at(2);
    assert_eq!(pending.start(), Err(Error::Unavailable));
    let uncertain = pending.broker.snapshot();
    pending.control.invalidate().unwrap();
    assert!(matches!(
        Broker::restore(uncertain, &mut pending.control),
        Err(Error::Unavailable)
    ));
    assert_eq!(pending.effect(Stage::Copy), Err(Error::Unavailable));
    assert_eq!(pending.usage(), (units(0), units(3)));
    pending.broker = Broker::restore(clean, &mut pending.control).unwrap();
    assert_eq!(pending.broker.state(key), Some(State::Prepared));
    result.push(pending.sequence());
    assert_eq!(pending.confirm(), Ok(State::Cancelled));
    assert_eq!(pending.placement(), ORIGINAL);
    assert_eq!(pending.usage(), (units(0), units(0)));
    let mut writer = Rig::new(key, 0);
    assert_eq!(writer.prepare(), Ok(State::Prepared));
    let delayed = writer
        .broker
        .propose_start(&writer.control, key, &writer.lease)
        .unwrap();
    let mut recovered = Broker::restore(writer.broker.snapshot(), &mut writer.control).unwrap();
    assert_eq!(
        writer
            .broker
            .confirm_start(&mut writer.control, &writer.world, delayed),
        Err(Error::Stopped)
    );
    assert_eq!(writer.confirm(), Err(Error::Unavailable));
    assert_eq!(
        recovered.confirm_reconciliation(&mut writer.control, &writer.world, key),
        Ok(State::Cancelled)
    );
    assert_eq!(writer.placement(), ORIGINAL);
    result.push(recovered.snapshot().sequence());
    result
}

const CHECKPOINTS: &[u64] = &[0, 1, 2, 3, 4, 5, 0, 1, 2, 3, 4, 5, 1, 2, 3, 4, 5, 6];
const LATEST: &[u64] = &[6, 2, 1];
const MIGRATION: &[u64] = &[5, 5, 5, 5, 2];
const CAS: &[u64] = &[2, 1, 2];

fn report_manifest() -> Manifest {
    Manifest {
        build: Target {
            id: 301,
            generation: 2,
        },
        provider: 302,
        name: "synthetic.report",
        version: 1,
        catalog: 303,
        components: vec![],
        package: vec![],
        expected: vec![17, 19],
    }
}

fn publish_report(trust: &mut Trust, manifest: &Manifest) -> Binding {
    let binding = Binding {
        route: Some(Route::Dynamic),
        provider: manifest.provider,
        name: manifest.name,
        version: manifest.version,
        build: manifest.build,
        catalog: manifest.catalog,
    };
    trust.delegate(manifest.clone(), true, 100);
    trust.prepare(KEY, manifest, units(3)).unwrap();
    assert_eq!(trust.totals(), (units(0), units(3)));
    trust.checkpoint(KEY).unwrap();
    assert_eq!(trust.state(KEY), Some(State::Started));
    assert!(trust.effects().is_empty());
    trust.build(KEY, manifest.build).unwrap();
    trust.verify(KEY, manifest.build, Some(&[17, 19])).unwrap();
    trust.register(KEY, binding).unwrap();
    trust.authorize(KEY, binding, false).unwrap();
    trust.invoke(KEY, binding).unwrap();
    trust.publish(KEY, &[17, 19]).unwrap();
    assert_eq!(trust.report(KEY), Some([17, 19].as_slice()));
    binding
}

fn receiver_case(current_available: bool) -> Vec<u64> {
    let configuration = Target {
        id: 281,
        generation: 1,
    };
    let mut trust = Trust::new(Mode::Balanced, units(3), configuration);
    trust.isolation(Some(configuration));
    let old_replica = trust.snapshot();
    trust.revoke(Block::Content(290));
    let manifest = report_manifest();
    let binding = publish_report(&mut trust, &manifest);
    let published = *trust.effects().last().unwrap();
    assert_eq!(published.kind, Effect::Publish);
    let key = published.key;
    let report = trust.report(key).unwrap().to_vec();
    assert_eq!(report, manifest.expected);
    assert_eq!(trust.phase(key), Some(Phase::Published));
    let delivery = ReportDelivery {
        recipient: 319,
        fields: report[0],
        until: 80,
    };
    // 발송과 이동은 같은 키로 병렬 대조할 뿐 하나의 원장이 아니다.
    let mut rig = Rig::new(key, 0);
    let backup = rig.broker.snapshot();
    assert_eq!(rig.prepare(), Ok(State::Prepared));
    assert_eq!(rig.start(), Ok(State::Started));
    let latest = rig.broker.snapshot();
    assert_eq!(backup.sequence(), 0);
    assert_eq!(latest.sequence(), 2);
    assert_eq!(rig.usage(), (units(0), units(3)));
    let publication = trust.snapshot();
    assert_ne!(old_replica, publication);
    let prior_effects = trust.effects().to_vec();
    trust.approve_delivery(key, Some(delivery)).unwrap();
    assert_eq!(trust.rights(key), 1);
    assert!(trust.deliveries().is_empty());
    for changed in [
        ReportDelivery {
            fields: report[1],
            ..delivery
        },
        ReportDelivery {
            recipient: binding.provider,
            ..delivery
        },
    ] {
        assert_eq!(trust.deliver(key, changed), Err(Error::Denied));
        assert_eq!(trust.rights(key), 1);
        assert_eq!(trust.report(key), Some(report.as_slice()));
        assert_eq!(trust.effects(), prior_effects.as_slice());
        assert!(trust.deliveries().is_empty());
        assert_eq!(trust.totals(), (units(0), units(3)));
    }
    assert_eq!(trust.deliver(key, delivery), Ok(()));
    let current_replica = trust.snapshot();
    assert_eq!(current_replica, publication);
    // 공개 발송 내역은 수신자와 필드만 보인다. 외부 도착·본문·응답 유실은 비공개다.
    let receipts = trust.deliveries();
    assert_eq!(receipts, vec![(KEY, delivery)]);
    let (sent_key, received) = receipts[0];
    assert_eq!(trust.rights(sent_key), 0);
    let issued = trust.effects().to_vec();
    let send = *issued.last().unwrap();
    assert_eq!((send.key, send.kind), (sent_key, Effect::Send));
    assert_eq!(send.sequence, published.sequence + 1);
    assert_eq!(send.delegation, published.delegation);
    assert_eq!(send.revocations, current_replica.history.len());
    assert_eq!(send.revocations, published.revocations);
    let (head, prefix) = current_replica.history.split_last().unwrap();
    assert_eq!(*head, (send.revocations, Block::Content(290)));
    assert_eq!(prefix, old_replica.history.as_slice());
    assert_eq!(received.fields, report[0]);
    assert_eq!(&issued[..prior_effects.len()], prior_effects.as_slice());
    assert!(issued.iter().all(|entry| entry.key == sent_key));
    let kinds: Vec<_> = issued.iter().map(|entry| entry.kind).collect();
    assert_eq!(
        kinds,
        vec![
            Effect::Build,
            Effect::Register,
            Effect::Invoke,
            Effect::Publish,
            Effect::Send,
        ]
    );
    assert_eq!(trust.deliver(sent_key, received), Err(Error::Denied));
    assert_eq!(
        trust.approve_delivery(sent_key, Some(received)),
        Err(Error::Stale)
    );
    assert!(matches!(
        Broker::restore(backup, &mut rig.control),
        Err(Error::Unavailable)
    ));
    assert_eq!(rig.confirm(), Err(Error::Unavailable));
    assert_eq!(rig.prepare(), Err(Error::Unavailable));
    assert_eq!(rig.usage(), (units(0), units(3)));
    assert_eq!(rig.placement(), ORIGINAL);
    // 복제본은 제어 이력이다. 발송 예약 자체를 구사본으로 되돌리는 경계는 없다.
    trust.restart(old_replica);
    assert_eq!(trust.snapshot(), current_replica);
    assert_eq!(trust.effects(), issued.as_slice());
    assert_eq!(trust.deliveries(), receipts);
    assert_eq!(trust.rights(sent_key), 0);
    assert_eq!(trust.totals(), (units(0), units(3)));
    assert_eq!(trust.state(sent_key), Some(State::Checking));
    assert_eq!(trust.phase(sent_key), Some(Phase::Quarantined));
    assert_eq!(trust.goal(sent_key), Some(GoalState::Held));
    assert_eq!(
        trust.prepare(sent_key, &manifest, units(3)),
        Err(Error::Stale)
    );
    assert_eq!(trust.deliver(sent_key, received), Err(Error::Stale));
    assert_eq!(trust.register(sent_key, binding), Err(Error::Stale));
    assert_eq!(
        trust.prepare(sent_key + 1, &manifest, units(3)),
        Err(Error::Unavailable)
    );
    assert_eq!(trust.state(sent_key + 1), None);
    trust.delegate(manifest.clone(), true, 100);
    assert_eq!(
        trust.prepare(sent_key + 1, &manifest, units(3)),
        Err(Error::Unavailable)
    );
    let mut observations = vec![
        u64::try_from(receipts.len()).unwrap(),
        rig.sequence(),
        trust.totals().1.cost_units,
    ];
    if current_available {
        rig.broker = Broker::restore(latest, &mut rig.control).unwrap();
        assert_eq!(rig.broker.state(sent_key), Some(State::Started));
        assert_eq!(rig.usage(), (units(0), units(3)));
        assert_eq!(rig.effect(Stage::Copy), Err(Error::Stopped));
        trust.observe(current_replica);
        assert_eq!(
            trust.prepare(sent_key + 1, &manifest, units(3)),
            Err(Error::Budget)
        );
        assert_eq!(trust.state(sent_key), Some(State::Checking));
        assert_eq!(trust.effects(), issued.as_slice());
        assert_eq!(trust.deliveries(), receipts);
        // 수신량은 패키지 기준이다. 발송 승인 응답과 인계 접수는 확인하지 못한다.
        let evidence = Measurement {
            key: send.key,
            effects: kinds,
            received: trust.received(sent_key),
            late: trust.late(sent_key),
            used: None,
            accepted: None,
        };
        assert_eq!(trust.reconcile(evidence.clone()), Err(Error::Unknown));
        assert_eq!(trust.reconcile(evidence), Err(Error::Stale));
        assert_eq!(trust.state(sent_key), Some(State::Review));
        assert_eq!(trust.goal(sent_key), Some(GoalState::Held));
        assert_eq!(trust.totals(), (units(0), units(3)));
        assert_eq!(trust.abandon(sent_key, true), Err(Error::Denied));
        trust.delegate(manifest.clone(), true, 100);
        assert_eq!(
            trust.prepare(sent_key + 1, &manifest, units(3)),
            Err(Error::Budget)
        );
        assert_eq!(trust.state(sent_key + 1), None);
        observations.push(rig.sequence());
    } else {
        assert_eq!(rig.control.grant(BODY).err(), Some(Error::Unavailable));
        assert_eq!(rig.effect(Stage::Copy), Err(Error::Unavailable));
        assert_eq!(trust.state(sent_key), Some(State::Checking));
        assert_eq!(
            trust.prepare(sent_key + 1, &manifest, units(1)),
            Err(Error::Unavailable)
        );
    }
    assert_eq!(trust.deliver(sent_key, received), Err(Error::Stale));
    assert_eq!(trust.deliver(sent_key + 1, received), Err(Error::Denied));
    assert_eq!(trust.register(sent_key, binding), Err(Error::Stale));
    assert_eq!(trust.authorize(sent_key, binding, false), Err(Error::Stale));
    assert_eq!(trust.report(sent_key), None);
    assert_eq!(
        trust.approve_delivery(sent_key, Some(received)),
        Err(Error::Stale)
    );
    // 미검증 등록본의 복귀 거절은 제어를 정지시키므로 마지막에 검사한다.
    assert_eq!(
        trust.rollback(send.key, sent_key + 1, units(3)),
        Err(Error::Denied)
    );
    assert_eq!(trust.state(sent_key + 1), None);
    assert_eq!(trust.phase(sent_key), Some(Phase::Quarantined));
    assert_eq!(trust.goal(sent_key), Some(GoalState::Held));
    assert_eq!(trust.rights(sent_key), 0);
    assert_eq!(trust.effects(), issued.as_slice());
    assert_eq!(trust.deliveries(), receipts);
    assert_eq!(trust.totals(), (units(0), units(3)));
    assert_eq!(rig.placement(), ORIGINAL);
    observations.extend([
        u64::try_from(trust.deliveries().len()).unwrap(),
        u64::try_from(trust.effects().len()).unwrap(),
        trust.totals().0.cost_units,
        trust.totals().1.cost_units,
    ]);
    observations
}

fn chain_setup(rig: &mut Rig) -> (Trust, Binding) {
    let configuration = Target {
        id: 300,
        generation: 1,
    };
    let mut trust = Trust::new(Mode::Balanced, units(3), configuration);
    trust.isolation(Some(configuration));
    let manifest = report_manifest();
    let binding = Binding {
        route: Some(Route::Dynamic),
        provider: manifest.provider,
        name: manifest.name,
        version: manifest.version,
        build: manifest.build,
        catalog: manifest.catalog,
    };
    trust.delegate(manifest.clone(), true, 100);
    assert_eq!(trust.prepare(rig.key, &manifest, units(3)), Ok(()));
    assert_eq!(
        trust.bind_move(&mut rig.broker, &mut rig.control, &rig.world, rig.key, BODY),
        Ok(())
    );
    assert_eq!(trust.state(rig.key), Some(State::Prepared));
    assert_eq!(trust.totals(), (units(0), units(3)));
    assert!(trust.effects().is_empty());
    (trust, binding)
}

fn chain_start(trust: &mut Trust, binding: Binding) -> Result<(), Error> {
    trust.checkpoint(KEY)?;
    trust.build(KEY, binding.build)?;
    trust.verify(KEY, binding.build, Some(&[17, 19]))?;
    trust.register(KEY, binding)?;
    trust.authorize(KEY, binding, false)?;
    trust.invoke(KEY, binding)
}

fn chain_join(rig: &mut Rig, trust: &mut Trust) -> Result<(), Error> {
    rig.confirm()?;
    trust.accept_move(&mut rig.broker, &mut rig.control, rig.key)
}

fn chain_abandon(rig: &mut Rig, trust: &mut Trust) -> Result<(), Error> {
    trust.abandon_move(
        &mut rig.broker,
        &mut rig.control,
        rig.key,
        hormia_os::broker::Abandonment {
            operator: 1,
            rationale: 2,
            residual_risk: 3,
        },
    )
}

fn chain_case(case: u8) {
    let mut rig = Rig::live(KEY);
    let (mut trust, binding) = chain_setup(&mut rig);
    if case < 2 {
        let mut peer = (case == 0).then(|| Rig::live(KEY));
        for mover in std::iter::once(&mut rig).chain(peer.iter_mut()) {
            mover.world.set_clock(Some(at(10)));
            assert_eq!(mover.effect(Stage::Copy), Ok(()));
            assert_eq!(mover.placement(), COPIED);
            mover.world.set_clock(Some(at(20)));
            mover.world.set_meter(Meter::Exact(units(2)));
            assert_eq!(mover.effect(Stage::Remove), Ok(()));
            assert_eq!(mover.confirm(), Ok(State::Verified));
            assert_eq!(mover.broker.state(mover.key), Some(State::Verified));
            assert_eq!(mover.mark(), VERIFIED);
            assert_eq!(mover.placement(), MOVED);
            assert_eq!(mover.usage(), (units(2), units(0)));
        }
        if let Some(mut other) = peer {
            // 같은 이력이라도 발급자는 다르다.
            assert_eq!(other.key, rig.key);
            assert_eq!(
                rig.broker
                    .reconcile(&other.control, &other.world, other.key),
                Err(Error::Denied)
            );
            assert_eq!(chain_join(&mut other, &mut trust), Err(Error::KeyConflict));
            assert_eq!(other.broker.state(other.key), Some(State::Verified));
            assert_eq!(other.mark(), VERIFIED);
            assert_eq!(other.placement(), MOVED);
            assert_eq!(other.usage(), (units(2), units(0)));
        } else {
            assert_eq!(chain_start(&mut trust, binding), Err(Error::Denied));
        }
        assert_eq!(rig.broker.state(rig.key), Some(State::Verified));
        assert_eq!(rig.mark(), VERIFIED);
        assert_eq!(rig.placement(), MOVED);
        assert_eq!(rig.usage(), (units(2), units(0)));
    } else {
        rig.world.set_clock(Some(at(10)));
        if case == 2 {
            rig.world.set_meter(Meter::Partial {
                used: units(1),
                unknown: units(2),
            });
        }
        assert_eq!(rig.effect(Stage::Copy), Ok(()));
        assert_eq!(rig.placement(), COPIED);
        if case == 2 {
            rig.reboot();
            assert_eq!(rig.broker.state(rig.key), Some(State::Started));
            assert_eq!(rig.usage(), (units(0), units(3)));
        }
        assert_eq!(rig.confirm(), Ok(State::Review));
        assert_eq!(rig.broker.state(rig.key), Some(State::Review));
        assert_eq!(rig.mark(), PARTIAL);
        assert_eq!(rig.placement(), COPIED);
        if case == 2 {
            assert_eq!(rig.usage(), (units(1), units(2)));
            // 이동만 복구하고 보고 위임은 철회하지 않았다.
            assert_eq!(trust.state(rig.key), Some(State::Prepared));
            assert_eq!(trust.goal(rig.key), Some(GoalState::Active));
            assert_eq!(trust.totals(), (units(0), units(3)));
            assert_eq!(chain_start(&mut trust, binding), Err(Error::Denied));
            assert_eq!(rig.broker.state(rig.key), Some(State::Review));
            assert_eq!(rig.usage(), (units(1), units(2)));
        } else {
            assert_eq!(rig.usage(), (units(1), units(0)));
            assert_eq!(chain_abandon(&mut rig, &mut trust), Ok(()));
            assert_eq!(rig.broker.state(rig.key), Some(State::Cancelled));
            assert_eq!(rig.mark(), PARTIAL);
            assert_eq!(rig.usage(), (units(1), units(0)));
            assert_eq!(trust.state(rig.key), Some(State::Cancelled));
            assert_eq!(trust.goal(rig.key), Some(GoalState::Held));
            assert!(trust.effects().is_empty());
            let totals = trust.totals();
            assert_eq!(totals.0, units(0));
            rig.world.set_clock(Some(at(20)));
            rig.world.set_meter(Meter::Exact(units(2)));
            assert!(rig.effect(Stage::Remove).is_err());
            assert_eq!(rig.placement(), COPIED);
            rig.reboot();
            assert!(rig.effect(Stage::Remove).is_err());
            assert!(chain_start(&mut trust, binding).is_err());
            assert_eq!(rig.broker.state(rig.key), Some(State::Cancelled));
            assert_eq!(rig.usage(), (units(1), units(0)));
            assert_eq!(trust.state(rig.key), Some(State::Cancelled));
            assert_eq!(trust.goal(rig.key), Some(GoalState::Held));
            assert_eq!(trust.totals(), totals);
        }
        assert_eq!(rig.mark(), PARTIAL);
        assert_eq!(rig.placement(), COPIED);
    }
    if case != 3 {
        assert_eq!(trust.state(rig.key), Some(State::Prepared));
        assert_eq!(trust.totals(), (units(0), units(3)));
    }
    assert!(trust.effects().is_empty());
}
fn chain_bound(stage: Stage) -> (Rig, Trust, Binding) {
    let mut rig = Rig::live(KEY);
    let (trust, binding) = chain_setup(&mut rig);
    rig.world.set_clock(Some(at(10)));
    rig.world.set_meter(Meter::Exact(units(1)));
    if stage == Stage::Remove {
        rig.effect(Stage::Copy).unwrap();
        rig.world.set_clock(Some(at(20)));
        rig.world.set_meter(Meter::Exact(units(2)));
    }
    assert_eq!(
        rig.placement(),
        if stage == Stage::Copy {
            ORIGINAL
        } else {
            COPIED
        }
    );
    (rig, trust, binding)
}
fn chain_history(rig: &Rig, trust: &Trust) -> (u64, [hormia_os::broker::Disposition; 2]) {
    let broker = rig.broker.disposition(&rig.control, KEY).unwrap();
    (rig.sequence(), [broker, trust.disposition(KEY).unwrap()])
}
fn chain_evidence(rig: &Rig, trust: &Trust, mark: Mark, used: u64, held: u64) {
    let receipt = trust.receipt(KEY).unwrap();
    assert!(receipt.issued_by(&rig.control));
    assert_eq!(
        (receipt.key(), receipt.body(), receipt.body().task),
        (KEY, BODY, BODY.task)
    );
    assert!(receipt.grant_id() != 0 && receipt.retry_count() == 0);
    assert_eq!((receipt.finding(), rig.mark()), (mark.2, mark));
    assert_eq!(
        receipt.state(),
        if mark == VERIFIED {
            State::Verified
        } else {
            State::Review
        }
    );
    assert_eq!(
        rig.placement(),
        if mark == VERIFIED { MOVED } else { COPIED }
    );
    assert_eq!(rig.usage(), (units(used), units(held)));
    assert_eq!((receipt.used(), receipt.pending()), rig.usage());
    assert_eq!(receipt.settled(), held == 0);
    let (call, durable) = receipt.timing(Stage::Copy).unwrap();
    assert_eq!(call, at(10));
    assert_eq!(durable, (mark != UNKNOWN_COPY).then_some(call));
    let removal = receipt.timing(Stage::Remove);
    assert_eq!(removal.map(|t| t.0), (mark == VERIFIED).then_some(at(20)));
    assert_eq!(removal.and_then(|t| t.1), removal.map(|t| t.0));
}
fn chain_delivery() -> ReportDelivery {
    ReportDelivery {
        recipient: 51,
        fields: 17,
        until: 90,
    }
}
fn chain_blocked(trust: &mut Trust, binding: Binding) {
    assert!(trust.prepare(KEY, &report_manifest(), units(3)).is_err());
    assert!(
        trust
            .prepare(KEY + 1, &report_manifest(), units(3))
            .is_err()
    );
    assert!(chain_start(trust, binding).is_err());
    assert!(trust.invoke(KEY, binding).is_err());
    assert!(trust.publish(KEY, &[17, 19]).is_err());
    assert!(trust.deliver(KEY, chain_delivery()).is_err());
    assert!(trust.effects().is_empty());
}
fn chain_moved() -> (Rig, Trust, Binding) {
    let (mut rig, trust, binding) = chain_bound(Stage::Remove);
    assert_eq!(rig.effect(Stage::Remove), Ok(()));
    assert_eq!(rig.confirm(), Ok(State::Verified));
    (rig, trust, binding)
}
fn chain_publish(accept: impl FnOnce(&mut Rig, &mut Trust)) -> (Rig, Trust, ReportDelivery) {
    use hormia_os::broker::Disposition::{Accepted, Pending};
    let (mut rig, mut trust, binding) = chain_moved();
    let seq = rig.sequence();
    assert_eq!(chain_history(&rig, &trust), (seq, [Pending; 2]));
    accept(&mut rig, &mut trust);
    assert_eq!(chain_history(&rig, &trust), (seq + 1, [Accepted; 2]));
    let (mut peer, _, _) = chain_moved();
    assert!(!trust.receipt(KEY).unwrap().issued_by(&peer.control));
    assert_eq!(chain_join(&mut peer, &mut trust), Err(Error::KeyConflict));
    assert_eq!(chain_join(&mut rig, &mut trust), Ok(()));
    assert_eq!(chain_history(&rig, &trust), (seq + 1, [Accepted; 2]));
    chain_evidence(&rig, &trust, VERIFIED, 2, 0);
    assert_eq!(trust.totals(), (units(0), units(3)));
    assert!(trust.effects().is_empty());
    assert_eq!(chain_start(&mut trust, binding), Ok(()));
    assert_eq!(trust.publish(KEY, &[17, 19]), Ok(()));
    assert_eq!(trust.report(KEY), Some([17, 19].as_slice()));
    let delivery = chain_delivery();
    let other = ReportDelivery {
        fields: 23,
        ..delivery
    };
    assert_eq!(trust.deliver(KEY, delivery), Err(Error::Denied));
    assert_eq!(trust.approve_delivery(KEY, Some(other)), Ok(()));
    assert_eq!(trust.deliver(KEY, other), Err(Error::Denied));
    assert_eq!(trust.approve_delivery(KEY, Some(delivery)), Ok(()));
    assert_eq!(trust.deliver(KEY, other), Err(Error::Denied));
    (rig, trust, delivery)
}
fn chain_published() -> (Rig, Trust, ReportDelivery) {
    chain_publish(|rig, trust| assert_eq!(chain_join(rig, trust), Ok(())))
}
fn chain_lost(confirmed: bool) -> (Rig, Trust, ReportDelivery) {
    use hormia_os::broker::Disposition::{Accepted, Pending};
    chain_publish(|rig, trust| {
        let stale = rig.broker.snapshot();
        let seq = stale.sequence();
        let after = if confirmed {
            rig.control.lose_checkpoint_response_at(seq + 1);
            (seq + 1, [Accepted, Pending])
        } else {
            rig.control.interrupt_checkpoint_at(seq + 1);
            (seq, [Pending; 2])
        };
        assert_eq!(chain_join(rig, trust), Err(Error::Unavailable));
        assert_eq!(
            (rig.sequence(), trust.disposition(KEY)),
            (seq, Some(Pending))
        );
        assert_eq!(
            rig.broker.disposition(&rig.control, KEY),
            Err(Error::Unavailable)
        );
        chain_evidence(rig, trust, VERIFIED, 2, 0);
        assert_eq!(trust.checkpoint(KEY), Err(Error::Denied));
        rig.reboot();
        assert_eq!(chain_history(rig, trust), after);
        assert_eq!(rig.resume(1), Ok(()));
        assert_eq!(chain_join(rig, trust), Ok(()));
        assert_eq!(
            Broker::restore(stale, &mut rig.control).err(),
            Some(Error::Unavailable)
        );
        rig.reboot();
        assert_eq!(rig.resume(2), Ok(()));
    })
}
fn chain_dispatch(trust: &mut Trust, delivery: ReportDelivery) -> Result<(), Error> {
    trust.deliver(KEY, delivery)
}
fn chain_observed(trust: &Trust, delivery: ReportDelivery) -> Measurement {
    assert_eq!(trust.deliveries(), vec![(KEY, delivery)]);
    let effects: Vec<_> = trust.effects().iter().map(|entry| entry.kind).collect();
    assert_eq!(
        effects,
        [
            Effect::Build,
            Effect::Register,
            Effect::Invoke,
            Effect::Publish,
            Effect::Send
        ]
    );
    Measurement {
        key: KEY,
        effects,
        received: trust.received(KEY),
        late: trust.late(KEY),
        used: None,
        accepted: None,
    }
}
fn chain_review(trust: &mut Trust, delivery: ReportDelivery) {
    for key in [KEY, KEY + 1] {
        assert!(trust.prepare(key, &report_manifest(), units(3)).is_err());
        assert!(trust.deliver(key, delivery).is_err());
    }
    assert_eq!(trust.state(KEY), Some(State::Review));
    assert_eq!(trust.totals(), (units(0), units(3)));
    assert_eq!(trust.deliveries(), vec![(KEY, delivery)]);
}
fn chain_flow() {
    use hormia_os::broker::Disposition::Accepted;
    for (mut rig, mut trust, delivery) in [chain_published(), chain_lost(true), chain_lost(false)] {
        assert_eq!(chain_dispatch(&mut trust, delivery), Ok(()));
        let trace = trust.effects().to_vec();
        let seq = rig.sequence();
        assert_eq!(trust.deliver(KEY, delivery), Err(Error::Denied));
        trust.restart(trust.snapshot());
        assert_eq!(trust.deliver(KEY, delivery), Err(Error::Stale));
        assert_eq!(
            trust.reconcile(chain_observed(&trust, delivery)),
            Err(Error::Unknown)
        );
        assert_eq!(chain_join(&mut rig, &mut trust), Ok(()));
        chain_review(&mut trust, delivery);
        assert_eq!(trust.effects(), trace.as_slice());
        assert_eq!(chain_history(&rig, &trust), (seq, [Accepted; 2]));
        chain_evidence(&rig, &trust, VERIFIED, 2, 0);
    }
}
fn chain_interrupt() {
    use hormia_os::broker::Disposition::Held;
    for (stage, state, mark, cost, outcome) in [
        (Stage::Copy, State::Review, PARTIAL, 1, Err(Error::Partial)),
        (Stage::Remove, State::Verified, VERIFIED, 2, Ok(())),
    ] {
        let (mut rig, mut trust, _) = chain_bound(stage);
        let seq = rig.sequence();
        rig.control.lose_checkpoint_response_at(seq + 1);
        assert_eq!(rig.effect(stage), Err(Error::Unavailable));
        assert_eq!(rig.confirm(), Err(Error::Unavailable));
        assert_eq!(rig.usage(), (units(0), units(3)));
        rig.reboot();
        assert_eq!(rig.sequence(), seq + 1);
        assert_eq!(rig.confirm(), Ok(state));
        assert_eq!(rig.resume(1), Ok(()));
        for _ in 0..2 {
            assert_eq!(chain_join(&mut rig, &mut trust), outcome);
            chain_evidence(&rig, &trust, mark, cost, 0);
        }
    }
    for (synced, result, mark, error, used, pending) in [
        (true, Ok(()), PARTIAL, Error::Partial, 0, 3),
        (
            false,
            Err(Error::Unknown),
            UNKNOWN_COPY,
            Error::Unknown,
            1,
            0,
        ),
    ] {
        let (mut rig, mut trust, binding) = chain_bound(Stage::Copy);
        if synced {
            rig.world.set_meter(Meter::Unavailable);
        } else {
            rig.world.fail_next_sync();
        }
        assert_eq!(rig.effect(Stage::Copy), result);
        rig.world.set_clock(Some(at(20)));
        rig.world.set_meter(Meter::Exact(units(2)));
        assert_eq!(rig.effect(Stage::Remove), Err(Error::Unknown));
        assert_eq!(rig.confirm(), Ok(State::Review));
        let seq = rig.sequence();
        for _ in 0..2 {
            assert_eq!(chain_join(&mut rig, &mut trust), Err(error));
            assert_eq!(chain_abandon(&mut rig, &mut trust), Err(Error::Denied));
            assert_eq!(chain_history(&rig, &trust), (seq + 1, [Held(error); 2]));
            chain_evidence(&rig, &trust, mark, used, pending);
            chain_blocked(&mut trust, binding);
            assert_eq!(trust.totals(), (units(0), units(3)));
        }
    }
}
fn chain_withdraw() {
    use hormia_os::broker::{
        Abandonment,
        Disposition::{Abandoned, Held},
    };
    let (mut rig, mut trust, binding) = chain_bound(Stage::Remove);
    assert_eq!(rig.confirm(), Ok(State::Review));
    let held = Held(Error::Partial);
    let seq = rig.sequence() + 1;
    for _ in 0..2 {
        assert_eq!(chain_join(&mut rig, &mut trust), Err(Error::Partial));
        assert_eq!(chain_history(&rig, &trust), (seq, [held; 2]));
        chain_blocked(&mut trust, binding);
    }
    let audit = Abandonment {
        operator: 1,
        rationale: 2,
        residual_risk: 3,
    };
    let invalid = Abandonment {
        operator: 0,
        ..audit
    };
    assert_eq!(
        trust.abandon_move(&mut rig.broker, &mut rig.control, KEY, invalid),
        Err(Error::Invalid)
    );
    rig.control.lose_checkpoint_response_at(seq + 1);
    assert_eq!(chain_abandon(&mut rig, &mut trust), Err(Error::Unavailable));
    assert_eq!(trust.disposition(KEY), Some(held));
    assert_eq!(trust.totals(), (units(0), units(3)));
    trust.restart(trust.snapshot());
    rig.reboot();
    assert_eq!(
        chain_history(&rig, &trust),
        (seq + 1, [Abandoned(audit), held])
    );
    assert_eq!(trust.abandon(KEY, true), Err(Error::Denied));
    for _ in 0..2 {
        assert_eq!(chain_abandon(&mut rig, &mut trust), Ok(()));
        trust.restart(trust.snapshot());
        let changed = Abandonment {
            residual_risk: 4,
            ..audit
        };
        assert_eq!(
            trust.abandon_move(&mut rig.broker, &mut rig.control, KEY, changed),
            Err(Error::KeyConflict)
        );
        assert_eq!(
            chain_history(&rig, &trust),
            (seq + 1, [Abandoned(audit); 2])
        );
        chain_blocked(&mut trust, binding);
        assert_eq!(trust.state(KEY), Some(State::Cancelled));
        assert_eq!(trust.goal(KEY), Some(GoalState::Held));
        assert_eq!(trust.totals(), (units(0), units(0)));
        assert_eq!(rig.broker.state(KEY), Some(State::Cancelled));
        chain_evidence(&rig, &trust, PARTIAL, 1, 0);
    }
    assert_eq!(trust.abandon(KEY, true), Ok(()));
    assert_eq!(trust.goal(KEY), Some(GoalState::Dropped));
    assert!(
        trust
            .goal(KEY)
            .is_some_and(|g| !matches!(g, GoalState::Held | GoalState::Active))
    );
}
fn chain_unwitnessed() {
    let (rig, mut trust, delivery) = chain_published();
    assert_eq!(chain_dispatch(&mut trust, delivery), Ok(()));
    chain_evidence(&rig, &trust, VERIFIED, 2, 0);
    let observed = chain_observed(&trust, delivery);
    assert_eq!((observed.received, observed.late), (0, 0));
    // 발송 기록은 수신 증거가 아니다.
    let claim = Measurement {
        used: Some(units(1)),
        accepted: Some(true),
        ..observed
    };
    assert_eq!(trust.reconcile(claim), Err(Error::Unknown));
    chain_review(&mut trust, delivery);
}
fn chain_expired() {
    use hormia_os::broker::Disposition::Pending;
    let (mut rig, mut trust, binding) = chain_moved();
    let sequence = rig.sequence();
    trust.restart(trust.snapshot());
    assert_eq!(trust.state(KEY), Some(State::Cancelled));
    assert_eq!(chain_join(&mut rig, &mut trust), Err(Error::Stale));
    assert_eq!(chain_history(&rig, &trust), (sequence, [Pending, Pending]));
    chain_blocked(&mut trust, binding);
    // 재위임은 취소된 보고를 되살리지 않는다.
    trust.delegate(report_manifest(), true, 100);
    assert!(chain_start(&mut trust, binding).is_err());
    assert!(trust.invoke(KEY, binding).is_err());
    assert!(trust.effects().is_empty());
    assert_eq!(rig.mark(), VERIFIED);
    assert_eq!(rig.placement(), MOVED);
    assert_eq!(rig.usage(), (units(2), units(0)));
}
fn chain_hold() {
    let (mut rig, mut trust, binding) = chain_bound(Stage::Copy);
    rig.world.set_meter(Meter::Unavailable);
    assert_eq!(rig.effect(Stage::Copy), Ok(()));
    assert_eq!(rig.confirm(), Ok(State::Review));
    assert_eq!(chain_join(&mut rig, &mut trust), Err(Error::Partial));
    let mark = rig.mark();
    assert_eq!(rig.placement(), COPIED);
    chain_evidence(&rig, &trust, mark, 0, 3);
    assert_eq!(trust.totals(), (units(0), units(3)));
    // 재기동은 미결 예약을 해제하지 않는다.
    trust.restart(trust.snapshot());
    assert_eq!(trust.totals(), (units(0), units(3)));
    assert_eq!(chain_abandon(&mut rig, &mut trust), Err(Error::Denied));
    chain_blocked(&mut trust, binding);
    chain_evidence(&rig, &trust, mark, 0, 3);
}

fn chain_confirmed() {
    use hormia_os::capability::Recipient;
    let (_, mut stale, delivery) = chain_published();
    let mut target = Recipient::new(delivery.recipient);
    let before = stale.effects().to_vec();
    stale.restart(stale.snapshot());
    assert_eq!(stale.rights(KEY), 0);
    assert_eq!(
        stale.deliver_to(&mut target, KEY, delivery),
        Err(Error::Stale)
    );
    assert!(target.deliveries().is_empty());
    assert!(stale.deliveries().is_empty());
    assert_eq!(stale.effects(), before.as_slice());
    assert_eq!(stale.totals(), (units(0), units(3)));

    let (rig, mut live, grant) = chain_published();
    let (peer, mut lost, other) = chain_published();
    assert_eq!(grant, other);
    let mut wrong = Recipient::new(grant.recipient + 1);
    assert_eq!(live.deliver_to(&mut wrong, KEY, grant), Err(Error::Denied));
    assert!(wrong.deliveries().is_empty());
    assert_eq!(live.rights(KEY), 1);
    let mut second = Recipient::new(other.recipient);
    for (sender, to, request) in [
        (&mut live, &mut target, grant),
        (&mut lost, &mut second, other),
    ] {
        assert_eq!(sender.deliver_to(to, KEY, request), Ok(()));
        assert_eq!(sender.meter_group(KEY, units(1)), Ok(()));
        assert_eq!(sender.rights(KEY), 0);
        assert!(sender.deliver_to(to, KEY, request).is_err());
        assert_eq!(sender.totals(), (units(0), units(3)));
        assert_eq!(to.deliveries(), vec![(KEY, request)]);
        assert_eq!(sender.deliveries(), to.deliveries());
        assert!(!sender.has_delivery_receipt(KEY));
    }
    assert_eq!(live.effects(), lost.effects());
    assert_eq!(live.confirm_delivery(&second, KEY), Err(Error::KeyConflict));
    assert_eq!(live.state(KEY), Some(State::Started));
    assert_eq!(live.totals(), (units(0), units(3)));
    assert!(!live.has_delivery_receipt(KEY));

    let missing = chain_observed(&lost, other);
    assert_eq!(lost.reconcile(missing), Err(Error::Unknown));
    chain_review(&mut lost, other);
    lost.restart(lost.snapshot());
    chain_review(&mut lost, other);
    assert!(!lost.has_delivery_receipt(KEY));

    for (rig, mut sender, mut to, state, result) in [
        (rig, live, target, State::Verified, Ok(())),
        (peer, lost, second, State::Review, Err(Error::Unknown)),
    ] {
        let trace = sender.effects().to_vec();
        assert_eq!(sender.confirm_delivery(&to, KEY), result);
        assert_eq!(sender.totals(), (units(1), units(0)));
        for _ in 0..2 {
            assert_eq!(sender.confirm_delivery(&to, KEY), result);
            assert!(sender.has_delivery_receipt(KEY));
            assert_eq!(sender.state(KEY), Some(state));
            assert_ne!(sender.goal(KEY), Some(GoalState::Satisfied));
            assert!(sender.deliver_to(&mut to, KEY, grant).is_err());
            assert_eq!(sender.totals(), (units(1), units(0)));
            assert_eq!(sender.effects(), trace.as_slice());
            assert_eq!(to.deliveries(), vec![(KEY, grant)]);
            assert_eq!(sender.deliveries(), to.deliveries());
            chain_evidence(&rig, &sender, VERIFIED, 2, 0);
            sender.restart(sender.snapshot());
            assert!(sender.has_delivery_receipt(KEY));
            assert_eq!(sender.totals(), (units(1), units(0)));
        }
    }
}
fn chain_meter() {
    use hormia_os::capability::Recipient;
    let (_, mut trust, delivery) = chain_published();
    let mut recipient = Recipient::new(delivery.recipient);
    assert_eq!(trust.meter_group(KEY, units(1)), Ok(()));
    assert_eq!(trust.deliver_to(&mut recipient, KEY, delivery), Ok(()));
    let trace = trust.effects().to_vec();
    assert_eq!(trust.confirm_delivery(&recipient, KEY), Err(Error::Unknown));
    assert_eq!(trust.state(KEY), Some(State::Review));
    assert!(trust.has_delivery_receipt(KEY));
    assert_eq!(trust.totals(), (units(0), units(3)));
    assert!(trust.deliver_to(&mut recipient, KEY, delivery).is_err());
    assert_eq!(recipient.deliveries(), vec![(KEY, delivery)]);
    assert_eq!(trust.deliveries(), recipient.deliveries());
    assert_eq!(trust.effects(), trace.as_slice());
    trust.restart(trust.snapshot());
    assert!(trust.has_delivery_receipt(KEY));
    assert_eq!(trust.rights(KEY), 0);
    assert!(trust.deliver_to(&mut recipient, KEY, delivery).is_err());
    assert_eq!(trust.meter_group(KEY, units(2)), Ok(()));
    assert_eq!(trust.confirm_delivery(&recipient, KEY), Err(Error::Unknown));
    assert_eq!(trust.state(KEY), Some(State::Review));
    assert!(trust.has_delivery_receipt(KEY));
    assert_eq!(trust.totals(), (units(2), units(0)));
    assert!(trust.deliver_to(&mut recipient, KEY, delivery).is_err());
    assert_eq!(recipient.deliveries(), vec![(KEY, delivery)]);
    assert_eq!(trust.deliveries(), recipient.deliveries());
    assert_eq!(trust.effects(), trace.as_slice());
}
fn chain_closed() {
    let (mut rig, mut trust, _) = chain_bound(Stage::Remove);
    assert_eq!(rig.confirm(), Ok(State::Review));
    assert_eq!(chain_abandon(&mut rig, &mut trust), Ok(()));
    let mark = rig.mark();
    rig.reboot();
    assert_eq!(rig.resume(9871), Ok(()));
    let sequence = rig.sequence();
    let lease = rig.control.grant(BODY).unwrap();
    assert_eq!(
        rig.broker
            .prepare(&mut rig.control, KEY, BODY, units(1), Some(&lease)),
        Ok(State::Cancelled)
    );
    let mut next = BODY;
    next.destination.generation += 1;
    let grant = rig.control.grant(next).unwrap();
    assert_eq!(
        rig.broker
            .prepare(&mut rig.control, KEY + 1, next, units(1), Some(&grant)),
        Err(Error::KeyConflict)
    );
    assert_eq!(rig.sequence(), sequence);
    assert_eq!(rig.mark(), mark);
    assert_eq!(rig.placement(), COPIED);
    assert_eq!(rig.usage(), (units(1), units(0)));
}

fn receive_denied(trust: &mut Trust) {
    assert_eq!(trust.abandon(KEY, false), Err(Error::Denied));
    assert_eq!(trust.abandon(KEY, true), Err(Error::Denied));
}

fn partial_receive(case: u8) {
    use hormia_os::{
        broker::Disposition,
        capability::{Component, Proof, Role},
    };
    let mut rig = Rig::live(KEY);
    let configuration = Target {
        id: 300,
        generation: 1,
    };
    let source = Component {
        role: Role::Direct,
        publisher: 311,
        repository: 312,
        release: Target {
            id: 313,
            generation: 1,
        },
        content: 314,
    };
    let manifest = Manifest {
        components: vec![source],
        package: vec![1, 2, 3],
        ..report_manifest()
    };
    let limit = Budget {
        read_bytes: 3,
        ..units(3)
    };
    let mut trust = Trust::new(Mode::Balanced, limit, configuration);
    trust.isolation(Some(configuration));
    trust.review(source, Proof::Official { published: true });
    trust.delegate(manifest.clone(), true, 100);
    assert_eq!(trust.prepare(KEY, &manifest, limit), Ok(()));
    assert_eq!(
        trust.bind_move(&mut rig.broker, &mut rig.control, &rig.world, KEY, BODY),
        Ok(())
    );
    rig.world.set_clock(Some(at(10)));
    rig.world.set_meter(Meter::Exact(units(1)));
    assert_eq!(rig.effect(Stage::Copy), Ok(()));
    rig.world.set_clock(Some(at(20)));
    rig.world.set_meter(Meter::Exact(units(2)));
    assert_eq!(rig.effect(Stage::Remove), Ok(()));
    assert_eq!(chain_join(&mut rig, &mut trust), Ok(()));
    chain_evidence(&rig, &trust, VERIFIED, 2, 0);
    let history = chain_history(&rig, &trust);
    assert_eq!(history.1, [Disposition::Accepted; 2]);
    assert!(trust.effects().is_empty());

    assert_eq!(trust.request(KEY), Ok(()));
    assert_eq!(trust.open(KEY), Ok(()));
    let trace = trust.effects().to_vec();
    assert!(
        trace
            .iter()
            .map(|e| (e.key, e.kind))
            .eq([(KEY, Effect::Request), (KEY, Effect::Receive)])
    );
    assert_eq!(trust.arrive(KEY, &manifest.package[..1]), Ok(()));
    trust.revoke(Block::Publisher(source.publisher));
    assert_eq!((trust.received(KEY), trust.late(KEY)), (1, 0));
    assert_eq!(trust.state(KEY), Some(State::Checking));
    assert_eq!(trust.goal(KEY), Some(GoalState::Held));
    assert_eq!(trust.totals(), (units(0), limit));
    receive_denied(&mut trust);

    let used = Budget {
        read_bytes: 1,
        ..units(1)
    };
    let first = Measurement {
        key: KEY,
        effects: vec![Effect::Request, Effect::Receive],
        accepted: Some(true),
        received: trust.received(KEY),
        late: trust.late(KEY),
        used: (case != 5).then_some(used),
    };
    let finding = if case == 5 {
        Error::Unknown
    } else {
        Error::Partial
    };
    assert_eq!(trust.reconcile(first.clone()), Err(finding));
    assert_eq!(chain_abandon(&mut rig, &mut trust), Err(Error::Denied));
    let check = |trust: &Trust, state, goal, totals| {
        assert_eq!(
            (trust.state(KEY), trust.goal(KEY)),
            (Some(state), Some(goal))
        );
        assert_eq!(trust.phase(KEY), Some(Phase::Quarantined));
        assert_eq!(trust.finding(KEY), Some(finding));
        assert_eq!(trust.totals(), totals);
        assert_eq!(trust.effects(), trace.as_slice());
        assert_eq!(chain_history(&rig, trust), history);
        chain_evidence(&rig, trust, VERIFIED, 2, 0);
    };
    let mut totals = if case == 5 {
        (units(0), limit)
    } else {
        (used, units(0))
    };
    check(&trust, State::Review, GoalState::Held, totals);
    if matches!(case, 2..=4) {
        // 지연분까지 누적으로 다시 대조한다.
        assert_eq!(
            trust.arrive(KEY, &manifest.package[1..2]),
            Err(Error::Denied)
        );
        assert_eq!((trust.received(KEY), trust.late(KEY)), (1, 1));
        let pending = (
            used,
            Budget {
                read_bytes: 2,
                ..units(2)
            },
        );
        check(&trust, State::Review, GoalState::Held, pending);
        receive_denied(&mut trust);
        if case == 4 {
            trust.restart(trust.snapshot());
            receive_denied(&mut trust);
        }
        assert_eq!(trust.reconcile(first.clone()), Err(Error::Unknown));
        check(&trust, State::Review, GoalState::Held, pending);
        let cumulative = Budget {
            read_bytes: 2,
            ..units(1)
        };
        let latest = Measurement {
            late: trust.late(KEY),
            used: Some(cumulative),
            ..first
        };
        assert_eq!(trust.reconcile(latest), Err(Error::Partial));
        totals = (cumulative, units(0));
        check(&trust, State::Review, GoalState::Held, totals);
    }
    let close_goal = matches!(case, 1 | 3);
    let mut goal = if close_goal {
        GoalState::Dropped
    } else {
        GoalState::Held
    };
    let state = if case == 5 {
        receive_denied(&mut trust);
        State::Review
    } else {
        assert_eq!(trust.abandon(KEY, close_goal), Ok(()));
        State::Cancelled
    };
    check(&trust, state, goal, totals);
    if case == 4 {
        assert_eq!(trust.abandon(KEY, true), Ok(()));
        goal = GoalState::Dropped;
        check(&trust, state, goal, totals);
    }
    trust.restart(trust.snapshot());
    if case == 5 {
        receive_denied(&mut trust);
    }
    let binding = Binding {
        route: Some(Route::Dynamic),
        provider: manifest.provider,
        name: manifest.name,
        version: manifest.version,
        build: manifest.build,
        catalog: manifest.catalog,
    };
    assert!(trust.request(KEY).is_err());
    assert!(trust.open(KEY).is_err());
    assert!(trust.build(KEY, manifest.build).is_err());
    assert!(trust.invoke(KEY, binding).is_err());
    assert!(trust.publish(KEY, &manifest.expected).is_err());
    assert!(trust.deliver(KEY, chain_delivery()).is_err());
    assert!(trust.deliveries().is_empty());
    check(&trust, state, goal, totals);
}

fn closure_trust() -> (Trust, hormia_os::capability::Component) {
    use hormia_os::capability::{Component, Proof, Role};
    let configuration = Target {
        id: 300,
        generation: 1,
    };
    let source = Component {
        role: Role::Direct,
        publisher: 311,
        repository: 312,
        release: Target {
            id: 313,
            generation: 1,
        },
        content: 314,
    };
    let manifest = Manifest {
        components: vec![source],
        package: vec![1, 2, 3],
        ..report_manifest()
    };
    let limit = Budget {
        read_bytes: 3,
        ..units(3)
    };
    let mut trust = Trust::new(Mode::Balanced, limit, configuration);
    trust.isolation(Some(configuration));
    trust.review(source, Proof::Official { published: true });
    trust.delegate(manifest.clone(), true, 100);
    trust.prepare(KEY, &manifest, limit).unwrap();
    (trust, source)
}

fn closure_bind(plan: &mut Plan, rig: &mut Rig, trust: &mut Trust) {
    let chain = plan.root.task_chain.unwrap();
    assert_eq!(
        (plan.spec.key, rig.key, chain.action_id),
        (KEY, KEY, Some(KEY))
    );
    assert_eq!(plan.cycle.prepare(plan.spec), Ok(State::Prepared));
    assert_eq!(
        Task {
            purpose_id: chain.purpose_id,
            goal_id: chain.goal_id.unwrap(),
            task_id: chain.task_id.unwrap(),
        },
        BODY.task
    );
    trust
        .bind_move(&mut rig.broker, &mut rig.control, &rig.world, KEY, BODY)
        .unwrap();
    plan.cycle
        .bind_task(KEY, BODY, &rig.broker, &rig.control, &rig.world, trust)
        .unwrap();
}

fn closure_sync(plan: &mut Plan, rig: &Rig, trust: &Trust) {
    let spec = plan
        .cycle
        .sync_task(KEY, &rig.broker, &rig.control, &rig.world, trust)
        .unwrap();
    assert_eq!(spec, plan.spec);
}

fn closure_receive(
    trust: &mut Trust,
    source: &hormia_os::capability::Component,
    case: u8,
) -> (Budget, Budget) {
    trust.request(KEY).unwrap();
    trust.open(KEY).unwrap();
    trust.arrive(KEY, &[1]).unwrap();
    trust.revoke(Block::Publisher(source.publisher));
    assert_eq!((trust.received(KEY), trust.late(KEY)), (1, 0));
    let mut used = Budget {
        read_bytes: 1,
        ..units(1)
    };
    let first = Measurement {
        key: KEY,
        effects: vec![Effect::Request, Effect::Receive],
        accepted: Some(true),
        received: trust.received(KEY),
        late: trust.late(KEY),
        used: Some(used),
    };
    assert_eq!(trust.reconcile(first.clone()), Err(Error::Partial));
    assert_eq!(trust.totals(), (used, units(0)));
    if case >= 3 {
        let _ = trust.arrive(KEY, &[2]); // 지연분은 원장에서 확인한다.
        assert_eq!((trust.received(KEY), trust.late(KEY)), (1, 1));
        assert_eq!(trust.reconcile(first.clone()), Err(Error::Unknown));
        receive_denied(trust);
        assert_eq!(
            trust.abandon_audited(
                KEY,
                hormia_os::broker::Abandonment {
                    operator: 4,
                    rationale: 5,
                    residual_risk: 6
                }
            ),
            Err(Error::Denied)
        );
        let pending = (
            used,
            Budget {
                read_bytes: 2,
                ..units(2)
            },
        );
        assert_eq!(trust.totals(), pending);
        if case == 4 {
            return pending;
        }
        used.read_bytes = 2;
        let latest = Measurement {
            late: trust.late(KEY),
            used: Some(used),
            ..first
        };
        assert_eq!(trust.reconcile(latest), Err(Error::Partial));
    }
    trust
        .abandon_audited(
            KEY,
            hormia_os::broker::Abandonment {
                operator: 4,
                rationale: 5,
                residual_risk: 6,
            },
        )
        .unwrap();
    (used, units(0))
}

fn cycle_closure(case: u8) {
    use hormia_os::broker::{Abandonment, Disposition};
    let (mut plan, mut rig) = (Plan::new(), Rig::live(KEY));
    assert_eq!((plan.goal.id, plan.request.now), (GOAL, at(50)));
    let (mut trust, source) = closure_trust();
    closure_bind(&mut plan, &mut rig, &mut trust);
    let moved = case >= 2;
    let mut calls = 0;
    let started = plan.cycle.recheck_and_start(
        KEY,
        &initial_blocks(),
        running,
        || Ok(final_sample(10, 52, 3 * GIB)),
        |spec| {
            assert_eq!(spec, plan.spec);
            calls += 1;
            rig.world.set_clock(Some(at(52)));
            rig.world.set_meter(Meter::Exact(units(1)));
            rig.effect(Stage::Copy).unwrap();
            if moved {
                rig.world.set_clock(Some(at(53)));
                rig.world.set_meter(Meter::Exact(units(2)));
                rig.effect(Stage::Remove).unwrap();
            }
            Ok(())
        },
    );
    assert_eq!((started, calls), (Ok(State::Checking), 1));
    rig.world.set_clock(Some(at(55)));
    let (placement, mark, cost) = if moved {
        (MOVED, VERIFIED, 2)
    } else {
        (COPIED, PARTIAL, 1)
    };
    assert_eq!(
        chain_join(&mut rig, &mut trust),
        if moved { Ok(()) } else { Err(Error::Partial) }
    );
    assert_eq!(rig.placement(), placement);
    let commits = |trust: &Trust| {
        [Stage::Copy, Stage::Remove].map(|stage| {
            trust
                .receipt(KEY)
                .unwrap()
                .timing(stage)
                .and_then(|(_, d)| d)
        })
    };
    let times = commits(&trust);
    assert_eq!(times.map(|time| time.is_some()), [true, moved]);
    let disposition = if moved {
        Disposition::Accepted
    } else {
        chain_abandon(&mut rig, &mut trust).unwrap();
        Disposition::Abandoned(Abandonment {
            operator: 1,
            rationale: 2,
            residual_risk: 3,
        })
    };
    let history = chain_history(&rig, &trust);
    assert_eq!(history.1, [disposition; 2]);
    let evidence = |trust: &Trust| {
        let receipt = trust.receipt(KEY).unwrap();
        assert!(receipt.issued_by(&rig.control));
        assert_eq!(
            (receipt.key(), receipt.body(), receipt.body().task),
            (KEY, BODY, BODY.task)
        );
        assert!(receipt.grant_id() != 0 && receipt.retry_count() == 0);
        assert_eq!((receipt.finding(), rig.mark()), (mark.2, mark));
        assert_eq!(
            receipt.state(),
            if moved {
                State::Verified
            } else {
                State::Review
            }
        );
        assert_eq!(rig.placement(), placement);
        assert_eq!(rig.usage(), (units(cost), units(0)));
        assert_eq!((receipt.used(), receipt.pending()), rig.usage());
        assert!(receipt.settled());
        assert_eq!(receipt.timing(Stage::Copy), Some((at(52), Some(at(52)))));
        assert_eq!(
            receipt.timing(Stage::Remove),
            moved.then_some((at(53), Some(at(53))))
        );
    };
    evidence(&trust);
    let totals = if moved {
        closure_receive(&mut trust, &source, case)
    } else {
        (units(0), units(0))
    };
    let state = if case == 4 {
        State::Review
    } else {
        State::Cancelled
    };
    assert_eq!(
        (trust.state(KEY), trust.goal(KEY)),
        (Some(state), Some(GoalState::Held))
    );
    let goal = if matches!(case, 1 | 3) {
        trust.abandon(KEY, true).unwrap();
        GoalState::Dropped
    } else {
        GoalState::Held
    };
    let check = || {
        assert_eq!(rig.placement(), placement);
        assert_eq!(chain_history(&rig, &trust), history);
        assert_eq!(commits(&trust), times);
        evidence(&trust);
        assert_eq!(trust.totals(), totals);
        assert_eq!(
            (trust.state(KEY), trust.goal(KEY)),
            (Some(state), Some(goal))
        );
        if moved {
            assert_eq!(trust.finding(KEY), Some(Error::Partial));
            assert!(
                trust
                    .effects()
                    .iter()
                    .map(|e| (e.key, e.kind))
                    .eq([(KEY, Effect::Request), (KEY, Effect::Receive)])
            );
        } else {
            assert!(trust.effects().is_empty());
        }
    };
    check();
    closure_sync(&mut plan, &rig, &trust);
    check();
    assert_eq!(
        plan.cycle.prepare(plan.spec),
        Ok(if moved {
            State::Verified
        } else {
            State::Cancelled
        })
    );
    assert_eq!(plan.cycle.goal_state(GOAL), Some(goal));
    closure_replay(case, &mut plan, &mut rig, &mut trust);
}

fn closure_replay(case: u8, plan: &mut Plan, rig: &mut Rig, trust: &mut Trust) {
    use hormia_os::broker::{Abandonment, Disposition};
    let history = plan.cycle.task_history(KEY).to_vec();
    assert_eq!(history.len(), 1);
    let audit = &history[0];
    let receiver = audit.receiver;
    let (moved, late, dropped) = (case >= 2, case == 4, case == 1 || case == 3);
    let action = if moved {
        State::Verified
    } else {
        State::Cancelled
    };
    let goal = if dropped {
        GoalState::Dropped
    } else {
        GoalState::Held
    };
    let reason = HeldClosure::SeparateHumanAbandonment;
    assert_eq!(
        (audit.action, audit.closure),
        (action, dropped.then_some(reason))
    );
    assert_eq!(
        (receiver.action, receiver.goal),
        (
            if late {
                State::Review
            } else {
                State::Cancelled
            },
            goal
        )
    );
    assert_eq!(receiver.finding, moved.then_some(Error::Partial));
    assert_eq!(
        (receiver.received, receiver.late),
        (usize::from(moved), usize::from(matches!(case, 3 | 4)))
    );
    assert_eq!(
        (receiver.received, receiver.late),
        (trust.received(KEY), trust.late(KEY))
    );
    assert_eq!(
        (receiver.fresh, receiver.pending != units(0)),
        (!late, late)
    );
    assert!(!receiver.delivery_witnessed && (late || receiver.quarantined));
    if moved {
        assert_eq!(receiver.disposition, Disposition::Accepted);
        assert_eq!(receiver.abandonment.is_some(), !late);
        if !late {
            let why = receiver.abandonment.unwrap();
            assert!(why.operator != 0 && why.rationale != 0 && why.residual_risk != 0);
            assert_eq!((why.operator, why.rationale, why.residual_risk), (4, 5, 6));
        }
    } else {
        assert_eq!(
            receiver.disposition,
            Disposition::Abandoned(Abandonment {
                operator: 1,
                rationale: 2,
                residual_risk: 3
            })
        );
    }
    let check = |plan: &Plan, rig: &Rig, trust: &Trust, expected| {
        closure_evidence(plan, rig, trust, if moved { MOVED } else { COPIED }, true);
        assert_eq!(plan.cycle.goal_state(GOAL), Some(expected));
        assert_eq!(rig.usage(), (audit.used, audit.pending));
        assert_eq!(trust.totals(), (receiver.charged, receiver.pending));
        assert_eq!(trust.effects().len(), if moved { 2 } else { 0 });
        assert!(
            trust.deliveries().is_empty()
                && !trust.has_delivery_receipt(KEY)
                && trust.rights(KEY) == 0
        );
    };
    let ledger = chain_history(rig, trust);
    closure_sync(plan, rig, trust);
    assert_eq!(plan.cycle.task_history(KEY), history);
    check(plan, rig, trust, goal);
    closure_peer(plan, rig, trust);
    let mut reads = 0;
    assert_eq!(
        plan.cycle.review_held(
            Request {
                evaluation_id: 502,
                now: at(56),
                ..plan.request
            },
            &initial_blocks(),
            running,
            || {
                reads += 1;
                Err(Error::Unavailable)
            }
        ),
        Err(if dropped {
            Error::KeyConflict
        } else {
            Error::Denied
        })
    );
    assert_eq!(
        plan.cycle
            .assess_benefit(KEY, at(60), &initial_blocks(), running, || {
                reads += 1;
                Err(Error::Unavailable)
            }),
        Err(Error::Denied)
    );
    assert_eq!(reads, 0);
    plan.cycle = Cycle::restart_synthetic(
        plan.cycle.checkpoint(),
        &plan.cycle.checkpoint(),
        at(56),
        &initial_blocks(),
    )
    .unwrap();
    assert_eq!(plan.cycle.prepare(plan.spec), Err(Error::Stopped));
    closure_sync(plan, rig, trust);
    assert_eq!(
        plan.cycle.recover_control(running(), &initial_blocks()),
        if late { Err(Error::Unknown) } else { Ok(()) }
    );
    assert_eq!(
        plan.cycle.prepare(plan.spec),
        if late {
            Err(Error::Stopped)
        } else {
            Ok(action)
        }
    );
    assert_eq!(plan.cycle.task_history(KEY), history);
    assert_eq!(chain_history(rig, trust), ledger);
    check(plan, rig, trust, goal);
    if !late {
        closure_restore(plan, rig, trust);
        assert_eq!(plan.cycle.task_history(KEY), history);
        assert_eq!(plan.cycle.prepare(plan.spec), Ok(action));
        check(plan, rig, trust, goal);
        if !dropped {
            trust.abandon(KEY, true).unwrap();
            closure_sync(plan, rig, trust);
            closure_sync(plan, rig, trust);
            let next = plan.cycle.task_history(KEY);
            assert_eq!(next.len(), 2);
            assert_eq!(&next[..1], history);
            assert_eq!((next[1].action, next[1].closure), (action, Some(reason)));
            assert_eq!(
                (next[1].receiver.action, next[1].receiver.goal),
                (State::Cancelled, GoalState::Dropped)
            );
            assert_eq!(
                (next[1].grant_id, next[1].receiver.abandonment),
                (audit.grant_id, receiver.abandonment)
            );
            check(plan, rig, trust, GoalState::Dropped);
        }
    }
}

fn closure_evidence(plan: &Plan, rig: &Rig, trust: &Trust, placement: Placement, settled: bool) {
    let audit = plan.cycle.task_history(KEY).last().unwrap();
    let receiver = audit.receiver;
    let receipt = trust.receipt(KEY).unwrap();
    let (mark, predecessor, durable) = if placement == MOVED {
        (VERIFIED, State::Verified, at(53))
    } else {
        (PARTIAL, State::Review, at(52))
    };
    assert_eq!((rig.placement(), rig.mark()), (placement, mark));
    assert!(receipt.issued_by(&rig.control));
    assert_eq!(
        (
            audit.spec,
            audit.body,
            audit.attempt,
            audit.started_at,
            audit.deadline
        ),
        (plan.spec, BODY, 1, at(52), at(60))
    );
    assert_eq!(
        (audit.grant_id, audit.retry_count),
        (receipt.grant_id(), receipt.retry_count())
    );
    assert_eq!(
        (audit.copy, audit.removal),
        (receipt.timing(Stage::Copy), receipt.timing(Stage::Remove))
    );
    assert_eq!(
        (audit.receipt_state, audit.finding, audit.confirmed_at),
        (predecessor, mark.2, Some(durable))
    );
    assert_eq!(
        (receipt.state(), receipt.finding()),
        (audit.receipt_state, audit.finding)
    );
    assert_eq!((audit.used, audit.pending), rig.usage());
    assert_eq!((receipt.used(), receipt.pending()), rig.usage());
    assert_eq!((audit.settled, receipt.settled()), (settled, settled));
    assert_eq!(chain_history(rig, trust).1, [receiver.disposition; 2]);
    assert_eq!((receiver.charged, receiver.pending), trust.totals());
    assert_eq!(
        (Some(receiver.action), Some(receiver.goal), receiver.finding),
        (trust.state(KEY), trust.goal(KEY), trust.finding(KEY))
    );
    let bytes = Budget {
        read_bytes: ITEM.bytes,
        write_bytes: ITEM.bytes,
        ..Budget::default()
    };
    let (charged, pending) = if settled {
        (bytes, Budget::default())
    } else {
        (Budget::default(), bytes)
    };
    assert_eq!(
        plan.cycle.used(),
        Budget {
            evaluations: 1,
            observations: 5,
            ..charged
        }
    );
    assert_eq!(plan.cycle.reserved(), pending);
}

fn closure_peer(plan: &mut Plan, rig: &Rig, trust: &Trust) {
    let (mut peer, mut other) = (Plan::new(), Rig::live(KEY));
    let (mut independent, _) = closure_trust();
    closure_bind(&mut peer, &mut other, &mut independent);
    assert!(!trust.receipt(KEY).unwrap().issued_by(&other.control));
    assert_eq!(
        peer.cycle.recheck_and_start(
            KEY,
            &initial_blocks(),
            running,
            || Ok(final_sample(10, 52, 3 * GIB)),
            |spec| {
                assert_eq!(spec, peer.spec);
                Ok(())
            }
        ),
        Ok(State::Checking)
    );
    let before = (
        plan.cycle.clone(),
        peer.cycle.clone(),
        other.sequence(),
        independent.totals(),
    );
    assert!(
        peer.cycle
            .sync_task(KEY, &rig.broker, &rig.control, &rig.world, trust)
            .is_err()
    );
    assert!(
        plan.cycle
            .sync_task(
                KEY,
                &other.broker,
                &other.control,
                &other.world,
                &independent
            )
            .is_err()
    );
    assert_eq!(
        plan.cycle
            .sync_task(KEY, &other.broker, &other.control, &other.world, trust),
        Err(Error::KeyConflict)
    );
    assert!(plan.cycle == before.0 && peer.cycle == before.1);
    assert_eq!(
        (other.sequence(), independent.totals(), other.placement()),
        (before.2, before.3, ORIGINAL)
    );
    assert!(
        peer.cycle.task_history(KEY).is_empty()
            && independent.receipt(KEY).is_none()
            && independent.effects().is_empty()
    );
}

fn closure_restore(plan: &mut Plan, rig: &mut Rig, trust: &mut Trust) {
    let history = plan.cycle.task_history(KEY).to_vec();
    let costs = (
        plan.cycle.used(),
        plan.cycle.reserved(),
        rig.usage(),
        trust.totals(),
    );
    let counts = (
        rig.placement(),
        trust.effects().len(),
        trust.deliveries().len(),
    );
    rig.reboot();
    trust.restart(trust.snapshot());
    plan.cycle = Cycle::restore_synthetic(
        plan.cycle.checkpoint(),
        &plan.cycle.checkpoint(),
        RESET.boot_id,
        &initial_blocks(),
        ControlState::Stopped,
    )
    .unwrap();
    assert_eq!(plan.cycle.prepare(plan.spec), Err(Error::Stopped));
    closure_sync(plan, rig, trust);
    assert_eq!(plan.cycle.task_history(KEY), history);
    assert_eq!(rig.resume(90), Ok(()));
    assert_eq!(
        plan.cycle.recover_control(running(), &initial_blocks()),
        Ok(())
    );
    assert_eq!(plan.cycle.task_history(KEY), history);
    assert_eq!(
        (
            plan.cycle.used(),
            plan.cycle.reserved(),
            rig.usage(),
            trust.totals()
        ),
        costs
    );
    assert_eq!(
        (
            rig.placement(),
            trust.effects().len(),
            trust.deliveries().len()
        ),
        counts
    );
}

fn closure_start(plan: &mut Plan, rig: &mut Rig, measured: bool) {
    let started = plan.cycle.recheck_and_start(
        KEY,
        &initial_blocks(),
        running,
        || Ok(final_sample(10, 52, 3 * GIB)),
        |spec| {
            assert_eq!(spec, plan.spec);
            rig.world.set_clock(Some(at(52)));
            rig.world.set_meter(if measured {
                Meter::Exact(units(1))
            } else {
                Meter::Unavailable
            });
            rig.effect(Stage::Copy)?;
            if measured {
                rig.world.set_clock(Some(at(53)));
                rig.world.set_meter(Meter::Exact(units(2)));
                rig.effect(Stage::Remove)?;
            }
            Ok(())
        },
    );
    assert_eq!(started, Ok(State::Checking));
    rig.world.set_clock(Some(at(55)));
}

fn closure_unmeasured() {
    let (mut plan, mut rig) = (Plan::new(), Rig::live(KEY));
    let (mut trust, _) = closure_trust();
    closure_bind(&mut plan, &mut rig, &mut trust);
    closure_start(&mut plan, &mut rig, false);
    let reserved = plan.cycle.reserved();
    assert_eq!(chain_join(&mut rig, &mut trust), Err(Error::Partial));
    closure_sync(&mut plan, &rig, &trust);
    let history = plan.cycle.task_history(KEY).to_vec();
    assert_eq!(history.len(), 1);
    assert_eq!(
        (history[0].action, history[0].closure, history[0].pending),
        (State::Review, None, units(3))
    );
    assert_eq!(
        history[0].receiver.disposition,
        hormia_os::broker::Disposition::Held(Error::Partial)
    );
    assert_eq!(
        (plan.cycle.prepare(plan.spec), plan.cycle.goal_state(GOAL)),
        (Ok(State::Review), Some(GoalState::Held))
    );
    assert!(chain_abandon(&mut rig, &mut trust).is_err());
    assert!(trust.abandon(KEY, true).is_err());
    assert!(rig.resume(90).is_err());
    assert_eq!(
        plan.cycle.recover_control(running(), &initial_blocks()),
        Err(Error::Unknown)
    );
    let mut reads = 0;
    assert_eq!(
        plan.cycle.reconcile_move(KEY, running, |_| {
            reads += 1;
            Err(Error::Unavailable)
        }),
        Err(Error::Denied)
    );
    assert_eq!((reads, plan.cycle.reserved()), (0, reserved));
    assert_eq!(plan.cycle.task_history(KEY), history);
    assert!(trust.effects().is_empty() && trust.deliveries().is_empty());
    closure_evidence(&plan, &rig, &trust, COPIED, false);
}

fn closure_success() {
    let (mut plan, mut rig) = (Plan::new(), Rig::live(KEY));
    let (mut trust, binding) = chain_setup(&mut rig);
    assert_eq!(plan.cycle.prepare(plan.spec), Ok(State::Prepared));
    plan.cycle
        .bind_task(KEY, BODY, &rig.broker, &rig.control, &rig.world, &mut trust)
        .unwrap();
    closure_start(&mut plan, &mut rig, true);
    chain_join(&mut rig, &mut trust).unwrap();
    chain_start(&mut trust, binding).unwrap();
    trust.publish(KEY, &[17, 19]).unwrap();
    let grant = chain_delivery();
    trust.approve_delivery(KEY, Some(grant)).unwrap();
    let mut recipient = hormia_os::capability::Recipient::new(grant.recipient);
    trust.deliver_to(&mut recipient, KEY, grant).unwrap();
    trust.meter_group(KEY, units(1)).unwrap();
    trust.confirm_delivery(&recipient, KEY).unwrap();
    closure_sync(&mut plan, &rig, &trust);
    closure_evidence(&plan, &rig, &trust, MOVED, true);
    assert_eq!(plan.cycle.task_history(KEY).len(), 1);
    let audit = &plan.cycle.task_history(KEY)[0];
    assert_eq!(
        (
            audit.action,
            audit.closure,
            audit.receiver.action,
            audit.receiver.goal
        ),
        (State::Verified, None, State::Verified, GoalState::Active)
    );
    assert!(
        audit.receiver.delivery_witnessed && audit.receiver.fresh && !audit.receiver.quarantined
    );
    assert_eq!(
        (audit.receiver.finding, audit.receiver.pending),
        (None, Budget::default())
    );
    assert_eq!(plan.cycle.goal_state(GOAL), Some(GoalState::Active));
    assert_eq!(recipient.deliveries(), vec![(KEY, grant)]);
    assert_eq!(trust.deliveries(), recipient.deliveries());
    let mut reads = 0;
    for _ in 0..2 {
        assert_eq!(
            plan.cycle
                .assess_benefit(KEY, at(60), &initial_blocks(), running, || {
                    reads += 1;
                    Ok([
                        sample(40, 60, Fact::FreeBytes(6 * GIB)),
                        sample(41, 60, Fact::ProtectedOriginalIntact(true)),
                    ])
                }),
            Ok(GoalState::Satisfied)
        );
        assert_eq!(reads, 1);
    }
    assert_eq!(plan.cycle.goal_state(GOAL), Some(GoalState::Satisfied));
    let costs = (
        plan.cycle.used(),
        plan.cycle.reserved(),
        rig.usage(),
        trust.totals(),
    );
    let history = plan.cycle.task_history(KEY).to_vec();
    let placement = rig.placement();
    let effects = trust.effects().to_vec();
    rig.world.set_clock(Some(at(60)));
    rig.broker = Broker::restore(rig.broker.snapshot(), &mut rig.control).unwrap();
    trust.restart(trust.snapshot());
    plan.cycle = Cycle::restart_synthetic(
        plan.cycle.checkpoint(),
        &plan.cycle.checkpoint(),
        at(60),
        &initial_blocks(),
    )
    .unwrap();
    assert_eq!(plan.cycle.prepare(plan.spec), Err(Error::Stopped));
    closure_sync(&mut plan, &rig, &trust);
    assert_eq!(plan.cycle.task_history(KEY), history);
    assert_eq!(rig.resume(89), Ok(()));
    assert_eq!(
        plan.cycle.recover_control(running(), &initial_blocks()),
        Ok(())
    );
    closure_sync(&mut plan, &rig, &trust);
    assert_eq!(plan.cycle.task_history(KEY), history);
    assert_eq!(
        (
            plan.cycle.used(),
            plan.cycle.reserved(),
            rig.usage(),
            trust.totals()
        ),
        costs
    );
    assert_eq!(trust.effects(), effects);
    assert_eq!(rig.placement(), placement);
    assert_eq!(recipient.deliveries(), vec![(KEY, grant)]);
    assert_eq!(trust.deliveries(), recipient.deliveries());
    assert_eq!(plan.cycle.goal_state(GOAL), Some(GoalState::Satisfied));
    assert_eq!(plan.cycle.prepare(plan.spec), Ok(State::Verified));
    closure_restore(&mut plan, &mut rig, &mut trust);
    assert_eq!(
        (plan.cycle.prepare(plan.spec), plan.cycle.goal_state(GOAL)),
        (Ok(State::Verified), Some(GoalState::Satisfied))
    );
    assert_eq!(recipient.deliveries(), vec![(KEY, grant)]);
    assert_eq!(trust.deliveries(), recipient.deliveries());
}

fn closure_unknown() {
    let (mut plan, mut rig) = (Plan::new(), Rig::live(KEY));
    let (mut trust, source) = closure_trust();
    closure_bind(&mut plan, &mut rig, &mut trust);
    closure_start(&mut plan, &mut rig, true);
    chain_join(&mut rig, &mut trust).unwrap();
    trust.request(KEY).unwrap();
    trust.open(KEY).unwrap();
    trust.arrive(KEY, &[1]).unwrap();
    trust.revoke(Block::Publisher(source.publisher));
    assert_eq!(
        trust.reconcile(Measurement {
            key: KEY,
            effects: vec![Effect::Request, Effect::Receive],
            accepted: Some(true),
            received: trust.received(KEY),
            late: trust.late(KEY),
            used: None,
        }),
        Err(Error::Unknown)
    );
    let pending = Budget {
        read_bytes: 3,
        ..units(3)
    };
    assert_eq!(trust.totals(), (units(0), pending));
    let abandonment = hormia_os::broker::Abandonment {
        operator: 4,
        rationale: 5,
        residual_risk: 6,
    };
    assert_eq!(trust.abandon_audited(KEY, abandonment), Err(Error::Denied));
    assert_eq!(trust.abandon(KEY, true), Err(Error::Denied));
    closure_sync(&mut plan, &rig, &trust);
    let history = plan.cycle.task_history(KEY).to_vec();
    assert_eq!(history.len(), 1);
    let (audit, receiver) = (&history[0], history[0].receiver);
    assert_eq!(
        (receiver.action, receiver.finding, receiver.goal),
        (State::Review, Some(Error::Unknown), GoalState::Held)
    );
    assert_eq!((receiver.charged, receiver.pending), (units(0), pending));
    assert_eq!(
        (audit.action, audit.used, audit.closure),
        (State::Verified, units(2), None)
    );
    assert!(audit.copy.is_some() && audit.removal.is_some() && !receiver.delivery_witnessed);
    assert_eq!((receiver.received, receiver.late), (1, 0));
    let mut reads = 0;
    assert_eq!(
        plan.cycle
            .assess_benefit(KEY, at(60), &initial_blocks(), running, || {
                reads += 1;
                Err(Error::Unavailable)
            }),
        Err(Error::Denied)
    );
    assert_eq!(reads, 0);
    assert_eq!(plan.cycle.task_history(KEY), history.as_slice());
    plan.cycle = Cycle::restart_synthetic(
        plan.cycle.checkpoint(),
        &plan.cycle.checkpoint(),
        at(56),
        &initial_blocks(),
    )
    .unwrap();
    closure_sync(&mut plan, &rig, &trust);
    assert_eq!(
        plan.cycle.recover_control(running(), &initial_blocks()),
        Err(Error::Unknown)
    );
    assert_eq!(plan.cycle.task_history(KEY), history.as_slice());
    assert_eq!(trust.totals(), (units(0), pending));
    assert_eq!(plan.cycle.goal_state(GOAL), Some(GoalState::Held));
    assert!(
        trust
            .effects()
            .iter()
            .map(|entry| (entry.key, entry.kind))
            .eq([(KEY, Effect::Request), (KEY, Effect::Receive)])
    );
    assert!(trust.deliveries().is_empty());
}

fn closure_cut(moved: bool) {
    let (mut plan, mut rig) = (Plan::new(), Rig::live(KEY));
    let (mut trust, source) = closure_trust();
    closure_bind(&mut plan, &mut rig, &mut trust);
    if moved {
        closure_start(&mut plan, &mut rig, true);
        chain_join(&mut rig, &mut trust).unwrap();
        closure_receive(&mut trust, &source, 3);
    } else {
        plan.cycle
            .start_copy(
                KEY,
                &initial_blocks(),
                running,
                || Ok(final_sample(10, 52, 3 * GIB)),
                |spec| {
                    assert_eq!(spec, plan.spec);
                    rig.world.set_clock(Some(at(52)));
                    rig.world.set_meter(Meter::Exact(units(1)));
                    rig.effect(Stage::Copy)
                },
            )
            .unwrap();
        rig.world.set_clock(Some(at(55)));
        assert!(matches!(
            chain_join(&mut rig, &mut trust),
            Err(Error::Partial)
        ));
        chain_abandon(&mut rig, &mut trust).unwrap();
    }
    assert!(trust.abandon(KEY, true).is_ok());
    assert!(plan.cycle.task_history(KEY).is_empty());
    assert_eq!(
        plan.cycle.reserved(),
        Budget {
            read_bytes: ITEM.bytes,
            write_bytes: ITEM.bytes,
            ..Budget::default()
        }
    );
    rig.reboot();
    trust.restart(trust.snapshot());
    plan.cycle = Cycle::restore_synthetic(
        plan.cycle.checkpoint(),
        &plan.cycle.checkpoint(),
        RESET.boot_id,
        &initial_blocks(),
        ControlState::Stopped,
    )
    .unwrap();
    assert_eq!(
        plan.cycle
            .sync_task(KEY, &rig.broker, &rig.control, &rig.world, &trust),
        Ok(plan.spec)
    );
    assert_eq!(plan.cycle.goal_state(GOAL), Some(GoalState::Dropped));
    let history = plan.cycle.task_history(KEY).to_vec();
    assert_eq!(history.len(), 1);
    let action = if moved {
        State::Verified
    } else {
        State::Cancelled
    };
    assert_eq!(history[0].action, action);
    assert_eq!(
        history[0].closure,
        Some(HeldClosure::SeparateHumanAbandonment)
    );
    closure_evidence(
        &plan,
        &rig,
        &trust,
        if moved { MOVED } else { COPIED },
        true,
    );
    let costs = (
        plan.cycle.used(),
        plan.cycle.reserved(),
        rig.usage(),
        trust.totals(),
    );
    let counts = (
        rig.placement(),
        trust.effects().len(),
        trust.deliveries().len(),
    );
    assert_eq!(rig.resume(90), Ok(()));
    assert_eq!(
        plan.cycle.recover_control(running(), &initial_blocks()),
        Ok(())
    );
    assert_eq!(plan.cycle.prepare(plan.spec), Ok(action));
    closure_sync(&mut plan, &rig, &trust);
    assert_eq!(plan.cycle.task_history(KEY), history);
    assert_eq!(plan.cycle.goal_state(GOAL), Some(GoalState::Dropped));
    assert_eq!(
        (
            plan.cycle.used(),
            plan.cycle.reserved(),
            rig.usage(),
            trust.totals()
        ),
        costs
    );
    assert_eq!(
        (
            rig.placement(),
            trust.effects().len(),
            trust.deliveries().len()
        ),
        counts
    );
}

fn late_report(trust: &Trust, read_bytes: u64, cost: u64) -> Measurement {
    Measurement {
        key: KEY,
        effects: vec![Effect::Request, Effect::Receive],
        accepted: Some(true),
        received: trust.received(KEY),
        late: trust.late(KEY),
        used: Some(Budget {
            read_bytes,
            ..units(cost)
        }),
    }
}

fn late_arrival(trust: &mut Trust) -> (Budget, Budget) {
    assert_eq!(trust.arrive(KEY, &[2]), Err(Error::Denied));
    assert_eq!((trust.received(KEY), trust.late(KEY)), (1, 1));
    let pending = (
        Budget {
            read_bytes: 1,
            ..units(1)
        },
        Budget {
            read_bytes: 2,
            ..units(2)
        },
    );
    assert_eq!(trust.totals(), pending);
    pending
}

fn unaudited_late() {
    let mut rig = Rig::live(KEY);
    let (mut trust, source) = closure_trust();
    trust
        .bind_move(&mut rig.broker, &mut rig.control, &rig.world, KEY, BODY)
        .unwrap();
    rig.world.set_clock(Some(at(10)));
    rig.world.set_meter(Meter::Exact(units(1)));
    rig.effect(Stage::Copy).unwrap();
    rig.world.set_clock(Some(at(20)));
    rig.world.set_meter(Meter::Exact(units(2)));
    rig.effect(Stage::Remove).unwrap();
    chain_join(&mut rig, &mut trust).unwrap();
    trust.request(KEY).unwrap();
    trust.open(KEY).unwrap();
    trust.arrive(KEY, &[1]).unwrap();
    trust.revoke(Block::Publisher(source.publisher));
    assert_eq!(
        trust.reconcile(late_report(&trust, 1, 1)),
        Err(Error::Partial)
    );
    trust.abandon(KEY, false).unwrap();
    let pending = late_arrival(&mut trust);
    assert_eq!(
        trust.reconcile(late_report(&trust, 2, 2)),
        Err(Error::Stale)
    );
    assert_eq!(trust.totals(), pending);
}

fn late_sync(plan: &mut Plan, rig: &Rig, trust: &Trust, fresh: bool, goal: GoalState) {
    let prefix = plan.cycle.task_history(KEY).to_vec();
    closure_sync(plan, rig, trust);
    closure_sync(plan, rig, trust);
    assert_eq!(plan.cycle.prepare(plan.spec), Err(Error::Stopped));
    let history = plan.cycle.task_history(KEY);
    assert_eq!(history.len(), prefix.len() + 1);
    assert_eq!(&history[..prefix.len()], prefix);
    let (first, audit) = (&history[0], history.last().unwrap());
    let receiver = audit.receiver;
    let why = receiver.abandonment.unwrap();
    assert_eq!((why.operator, why.rationale, why.residual_risk), (4, 5, 6));
    assert_eq!(
        (audit.grant_id, receiver.abandonment),
        (first.grant_id, first.receiver.abandonment)
    );
    assert_eq!(
        (receiver.action, receiver.goal, receiver.finding),
        (State::Cancelled, goal, Some(Error::Partial))
    );
    assert_eq!(
        (receiver.received, receiver.late, receiver.fresh),
        (1, 1, fresh)
    );
    assert_eq!((receiver.charged, receiver.pending), trust.totals());
    assert!(receiver.quarantined && !receiver.delivery_witnessed);
    assert_eq!(
        receiver.disposition,
        hormia_os::broker::Disposition::Accepted
    );
    assert_eq!(audit.receipt_state, State::Verified);
    assert_eq!(audit.action, State::Verified);
    assert_eq!(plan.cycle.goal_state(GOAL), Some(goal));
    assert_eq!(
        audit.closure,
        (goal == GoalState::Dropped).then_some(HeldClosure::SeparateHumanAbandonment)
    );
    closure_evidence(plan, rig, trust, MOVED, true);
}

fn audited_late(sync_first: bool, reboot: bool) {
    let (mut plan, mut rig) = (Plan::new(), Rig::live(KEY));
    let (mut trust, source) = closure_trust();
    closure_bind(&mut plan, &mut rig, &mut trust);
    closure_start(&mut plan, &mut rig, true);
    chain_join(&mut rig, &mut trust).unwrap();
    let first = closure_receive(&mut trust, &source, 2);
    if sync_first {
        closure_sync(&mut plan, &rig, &trust);
    }
    let prefix = plan.cycle.task_history(KEY).to_vec();
    assert_eq!(prefix.len(), usize::from(sync_first));
    let (placement, effects) = (rig.placement(), trust.effects().to_vec());
    let old = late_report(&trust, 1, 1);
    let claim = Measurement {
        late: 1,
        ..late_report(&trust, 2, 2)
    };
    assert_eq!(trust.reconcile(claim), Err(Error::Stale));
    assert_eq!(trust.totals(), first);
    let pending = late_arrival(&mut trust);
    assert_eq!(trust.abandon(KEY, true), Err(Error::Denied));

    // 지연 수신 뒤 재측정 전에 복원한다.
    trust.restart(trust.snapshot());
    plan.cycle = if reboot {
        rig.reboot();
        Cycle::restore_synthetic(
            plan.cycle.checkpoint(),
            &plan.cycle.checkpoint(),
            RESET.boot_id,
            &initial_blocks(),
            ControlState::Stopped,
        )
    } else {
        rig.world.set_clock(Some(at(56)));
        rig.broker = Broker::restore(rig.broker.snapshot(), &mut rig.control).unwrap();
        Cycle::restart_synthetic(
            plan.cycle.checkpoint(),
            &plan.cycle.checkpoint(),
            at(56),
            &initial_blocks(),
        )
    }
    .unwrap();
    assert_eq!(plan.cycle.prepare(plan.spec), Err(Error::Stopped));
    assert_eq!(plan.cycle.task_history(KEY), prefix);
    assert_eq!(trust.totals(), pending);
    late_sync(&mut plan, &rig, &trust, false, GoalState::Held);
    assert_eq!(
        plan.cycle.recover_control(running(), &initial_blocks()),
        Err(Error::Unknown)
    );
    assert_eq!(plan.cycle.prepare(plan.spec), Err(Error::Stopped));
    let costs = (plan.cycle.used(), plan.cycle.reserved(), rig.usage());
    let stale = plan.cycle.task_history(KEY).to_vec();

    let latest = late_report(&trust, 2, 2);
    assert_eq!(
        trust.reconcile(Measurement {
            key: KEY + 1,
            ..latest.clone()
        }),
        Err(Error::Invalid)
    );
    for bad in [
        Measurement {
            late: old.late,
            ..latest.clone()
        },
        Measurement {
            received: 0,
            ..latest.clone()
        },
        Measurement {
            effects: vec![Effect::Request],
            ..latest.clone()
        },
        Measurement {
            accepted: None,
            ..latest.clone()
        },
        Measurement {
            accepted: Some(false),
            ..latest.clone()
        },
        Measurement {
            used: None,
            ..latest.clone()
        },
        late_report(&trust, 1, 2),
        late_report(&trust, 2, 0),
    ] {
        assert!(matches!(
            trust.reconcile(bad),
            Err(Error::Unknown | Error::Stale)
        ));
        assert_eq!(trust.totals(), pending);
        assert_eq!(trust.abandon(KEY, true), Err(Error::Denied));
    }
    closure_sync(&mut plan, &rig, &trust);
    assert_eq!(plan.cycle.task_history(KEY), stale);
    assert_eq!(trust.reconcile(latest.clone()), Err(Error::Partial));
    let paid = (
        Budget {
            read_bytes: 2,
            ..units(2)
        },
        units(0),
    );
    assert_eq!(trust.totals(), paid);
    assert_eq!(trust.reconcile(latest), Err(Error::Stale));
    assert_eq!(trust.reconcile(old), Err(Error::Stale));
    assert_eq!(trust.totals(), paid);
    late_sync(&mut plan, &rig, &trust, true, GoalState::Held);

    // 목표 포기는 정산과 별개다.
    assert!(
        trust
            .abandon_audited(KEY, stale[0].receiver.abandonment.unwrap())
            .is_err()
    );
    trust.abandon(KEY, true).unwrap();
    late_sync(&mut plan, &rig, &trust, true, GoalState::Dropped);
    let history = plan.cycle.task_history(KEY).to_vec();
    assert!(trust.abandon(KEY, true).is_err());
    rig.resume(89).unwrap();
    plan.cycle
        .recover_control(running(), &initial_blocks())
        .unwrap();
    assert_eq!(
        plan.cycle.prepare(plan.spec),
        Ok(history.last().unwrap().action)
    );
    assert_eq!(plan.cycle.prepare(plan.spec), Ok(State::Verified));
    assert_eq!(plan.cycle.goal_state(GOAL), Some(GoalState::Dropped));
    assert!(trust.request(KEY).is_err() && trust.open(KEY).is_err());
    assert!(trust.publish(KEY, &[1, 2, 3]).is_err());
    assert!(trust.publish(KEY, &[17, 19]).is_err());
    assert!(trust.report(KEY).is_none());
    assert!(trust.deliver(KEY, chain_delivery()).is_err());
    assert!(trust.deliveries().is_empty() && trust.rights(KEY) == 0);
    closure_sync(&mut plan, &rig, &trust);
    assert_eq!(plan.cycle.task_history(KEY), history);
    assert_eq!(trust.effects(), effects);
    assert_eq!((rig.placement(), trust.totals()), (placement, paid));
    assert_eq!(
        (plan.cycle.used(), plan.cycle.reserved(), rig.usage()),
        costs
    );
    assert_eq!(
        chain_history(&rig, &trust).1,
        [hormia_os::broker::Disposition::Accepted; 2]
    );
    closure_evidence(&plan, &rig, &trust, MOVED, true);
}
#[test]
fn ledger() {
    chain_case(0);
    chain_case(1);
    chain_case(2);
    chain_case(3);
    chain_flow();
    chain_interrupt();
    chain_withdraw();
    chain_unwitnessed();
    chain_expired();
    chain_hold();
    chain_confirmed();
    chain_meter();
    chain_closed();
    partial_receive(0);
    partial_receive(1);
    partial_receive(2);
    partial_receive(3);
    partial_receive(4);
    partial_receive(5);
    cycle_closure(0);
    cycle_closure(1);
    cycle_closure(2);
    cycle_closure(3);
    cycle_closure(4);
    closure_unmeasured();
    closure_success();
    closure_cut(false);
    closure_cut(true);
    closure_unknown();
    unaudited_late();
    audited_late(false, false);
    audited_late(false, true);
    audited_late(true, false);
    audited_late(true, true);
    let expected: &[(Slot, &[u64])] = &[
        (("X03", "A"), &[1, 2, 3, 1, 5, 0, 3]),
        (("X03", "B"), &[1, 2, 3, 2, 1, 5, 0, 3]),
        (("X03", "checkpoints"), CHECKPOINTS),
        (("X03", "latest"), LATEST),
        (("X03", "migration"), MIGRATION),
        (("X03", "cas"), CAS),
    ];
    let result = verify_plan("moves::ledger", expected, |group| {
        group.run(("X03", "A"), || receiver_case(false));
        group.run(("X03", "B"), || receiver_case(true));
        // 아래 이동 원장 행렬은 발송 복구와 별도의 공용 대조다.
        group.run(("X03", "checkpoints"), || checkpoint_matrix(KEY));
        group.run(("X03", "latest"), || latest_matrix(KEY));
        group.run(("X03", "migration"), || migration_matrix(KEY));
        group.run(("X03", "cas"), || cas_matrix(KEY));
    });
    assert_eq!(result, Ok(()));
}

fn scope() -> mem::MemoryScope {
    mem::MemoryScope {
        purpose_id: PURPOSE,
        target: SOURCE.into(),
        subject_id: 42,
        use_modes: [mem::UseMode::Read].into(),
        policy_version: mem::PolicyVersion(1),
    }
}

fn initial_blocks() -> mem::BlockSnapshot {
    mem::BlockSnapshot {
        latest_seq: Some(mem::BlockSeq(7)),
        contiguous_from: Some(mem::BlockSeq(1)),
        ..mem::BlockSnapshot::default()
    }
}

fn sample(id: u64, second: u64, fact: Fact) -> mem::ObservationInput {
    let now = at(second);
    mem::ObservationInput {
        delivery: Delivery {
            body: Observation {
                key: ObservationKey {
                    source_id: id,
                    cause_id: id + 100,
                    observation_id: id + 200,
                },
                target: SOURCE,
                observed_at: now,
                valid_until: at(second + 8),
                fact,
            },
            receipt: Receipt {
                received_at: now,
                sequence: id,
                collection_id: 45,
                delivery_id: id + 300,
            },
        },
        provenance: mem::ObservationProvenance {
            source_ref: format!("sample-{id}"),
            source_version: 1,
            event_id: id,
            clock_id: now.boot_id,
            unit: match fact {
                Fact::ProtectedOriginalIntact(_) => "boolean",
                _ => "bytes",
            }
            .into(),
            measurer_version: 1,
            fault_domain: Some(id + 400),
            recorded_at: now.into(),
            origin: mem::ProvenanceOrigin::DirectMeasurement,
            derived_from: Default::default(),
        },
        target_scope: scope(),
        source_authorized: true,
    }
}

fn final_sample(id: u64, second: u64, free: u64) -> FinalCheck {
    FinalCheck {
        now: at(second),
        samples: [
            sample(id, second, Fact::FreeBytes(free)),
            sample(
                id + 1,
                second,
                Fact::ScheduledConsumption {
                    at: at(58),
                    bytes: 0,
                },
            ),
            sample(id + 2, second, Fact::ProtectedOriginalIntact(true)),
        ],
        schedule_complete: true,
        change_permitted: true,
        eligible_item: Some(ITEM),
    }
}

fn new_cycle() -> Cycle {
    Cycle::new(
        drive::OutcomeKey {
            purpose_id: PURPOSE,
            target_id: SOURCE.id,
            outcome_id: 91,
            window_id: 92,
        },
        Budget {
            evaluations: 8,
            observations: 40,
            read_bytes: 8 * GIB,
            write_bytes: 8 * GIB,
            ..Budget::default()
        },
        drive::WindowConfig {
            max_evaluations: 8,
            reserved_emergency_evaluations: 0,
            reserved_emergency_budget: Budget::default(),
            max_explorations: 0,
            backoff_initial_ms: 100,
            backoff_max_ms: 500,
            max_consecutive_deferrals: 2,
            queue_review_interval_ms: 100,
        },
    )
}

fn record_ref(record: &mem::MemoryRecord) -> mem::RecordRef {
    mem::RecordRef {
        memory_id: record.memory_id,
        revision: record.revision,
    }
}

fn observed_record(input: &mem::ObservationInput, id: u64) -> mem::MemoryRecord {
    let blocks = initial_blocks();
    let now = input.delivery.body.observed_at;
    let mut ledger = mem::ObservationLedger::default();
    let mem::IngestOutcome::Accepted {
        key,
        lineage,
        independent_support_added: true,
        updated_latest: true,
    } = mem::ingest_observation(&mut ledger, input, &blocks, Some(now))
    else {
        panic!("독립 관찰 미채택")
    };
    let accepted = &ledger.entries[&key];
    let record = mem::MemoryRecord {
        schema_version: mem::MEMORY_SCHEMA_VERSION,
        memory_id: mem::MemoryId(id),
        revision: mem::Revision(1),
        kind: mem::MemoryKind::Episodic,
        status: mem::MemoryStatus::Observed,
        scope: input.target_scope.clone(),
        valid_until: accepted.valid_until,
        importance: 2,
        source_ref: accepted.source_ref.clone(),
        source_version: accepted.source_version,
        event_id: accepted.event_id,
        obs_key: key,
        observed_at: accepted.observed_at,
        recorded_at: input.provenance.recorded_at,
        lineage,
        task_chain: Some(mem::TaskChainRef {
            purpose_id: PURPOSE,
            goal_id: Some(GOAL),
            task_id: Some(TASK),
            action_id: Some(KEY),
        }),
        summary: format!("measurement-{id}"),
        conditions: vec![],
        evidence_refs: vec![],
        has_falsification_condition: false,
        capability_version: None,
        is_untrusted_data: true,
        relations: vec![],
        derived_inputs: vec![],
        counterexample_refs: vec![],
        forgotten: false,
    };
    let outcome = mem::transition_status(
        None,
        mem::TransitionEvent::RecordObserved {
            record: Box::new(record),
            source_authorized: input.source_authorized,
            origin: input.provenance.origin,
        },
        &Default::default(),
        &blocks,
        None,
        Some(now),
    )
    .unwrap();
    let mem::TransitionOutcome::ObservedRecorded {
        record,
        block_seq_unchanged: true,
    } = outcome
    else {
        panic!("원 관찰 기록 실패")
    };
    record
}

fn summary_record(root: &mem::MemoryRecord) -> mem::MemoryRecord {
    let store = [(record_ref(root), root.clone())].into();
    let summary = mem::derive_record(
        mem::DeriveSpec {
            schema_version: mem::MEMORY_SCHEMA_VERSION,
            new_ref: mem::RecordRef {
                memory_id: mem::MemoryId(102),
                revision: mem::Revision(1),
            },
            kind: mem::MemoryKind::Semantic,
            status: mem::MemoryStatus::Hypothesis,
            parent_refs: vec![record_ref(root)],
            requested_scope: Some(root.scope.clone()),
            importance: 1,
            source_ref: "summary".into(),
            source_version: 1,
            event_id: 202,
            obs_key: sample(202, 51, Fact::FreeBytes(3 * GIB))
                .delivery
                .body
                .key
                .into(),
            observed_at: at(51).into(),
            recorded_at: at(51).into(),
            task_chain: root.task_chain,
            summary: "derived-space".into(),
            conditions: vec!["same-window".into()],
            has_falsification_condition: true,
            capability_version: None,
            counterexample_refs: vec![],
        },
        &store,
        &initial_blocks(),
        None,
        Some(at(51)),
    )
    .unwrap();
    assert_eq!(summary.derived_inputs, vec![record_ref(root)]);
    assert!(root.lineage.is_subset(&summary.lineage));
    assert_eq!(summary.lineage.len(), 2);
    summary
}

fn context_request(blocks: &mem::BlockSnapshot) -> mem::ContextRequest {
    mem::ContextRequest {
        subject_id: 42,
        purpose_id: PURPOSE,
        target: SOURCE.into(),
        use_mode: mem::UseMode::Read,
        policy_version: mem::PolicyVersion(1),
        blocks: blocks.clone(),
        bound_block_seq: blocks.latest_seq,
        now: Some(at(54)),
        max_input_tokens: 200,
        output_tokens: 20,
        counterexample_coverage_complete: true,
        expected_capability_version: None,
        include_forgotten: true,
        mandatory_header_tokens: 3,
        mandatory_constraints: vec![],
        success_criteria: vec![],
        drop_criteria: vec![],
        mandatory_refs: Default::default(),
        token_cost_overrides: Default::default(),
    }
}

struct Plan {
    cycle: Cycle,
    request: Request,
    spec: MoveSpec,
    goal: kernel::Goal,
    root: mem::MemoryRecord,
    child: mem::MemoryRecord,
    binding: mem::LineageBinding,
}

impl Plan {
    fn new() -> Self {
        let mut cycle = new_cycle();
        let blocks = initial_blocks();
        let request = Request {
            outcome: kernel::Outcome {
                purpose_id: PURPOSE,
                target: SOURCE,
                deadline: at(60),
            },
            evaluation_id: 501,
            proposed_goal: GOAL,
            now: at(50),
            threshold: 5 * GIB,
            priority: drive::Priority::P1Urgent,
            change_permitted: true,
        };
        let free = sample(1, 50, Fact::FreeBytes(3 * GIB));
        let protected = sample(2, 50, Fact::ProtectedOriginalIntact(true));
        let decision = cycle
            .evaluate(request, &blocks, running, || {
                Ok([free.clone(), protected.clone()])
            })
            .unwrap();
        assert_eq!(decision.goal.state, GoalState::Active);
        assert_eq!(decision.event, Some(GoalEvent::NeedConfirmed));
        assert_eq!(decision.need, Some(kernel::Need::Current));
        assert_eq!(decision.reason, None);
        assert_eq!(
            decision.evidence,
            vec![free.delivery.body.key, protected.delivery.body.key]
        );
        let root = observed_record(&free, 101);
        assert_eq!(root.obs_key, decision.evidence[0].into());
        let child = summary_record(&root);
        let records = [root.clone(), child.clone()];
        let context = mem::search_and_build_context(&records, &context_request(&blocks)).unwrap();
        assert_eq!(context.considered_count, 2);
        assert_eq!(context.items.len(), 2);
        let binding = context.lineage_binding;
        let store = [
            (record_ref(&root), root.clone()),
            (record_ref(&child), child.clone()),
        ]
        .into();
        assert_eq!(
            mem::verify_lineage_completeness(
                &binding,
                &store,
                &blocks,
                None,
                SOURCE.into(),
                Some(at(54)),
            ),
            Ok(())
        );
        let chain = root.task_chain.unwrap();
        assert_eq!(chain.goal_id, Some(decision.goal.id));
        let spec = MoveSpec {
            key: chain.action_id.unwrap(),
            evaluation_id: decision.evaluation.unwrap().evaluation_id,
            item: ITEM,
            from: decision.bound.unwrap().target.id,
            to: DESTINATION.id,
        };
        assert_eq!(cycle.prepare(spec), Ok(State::Prepared));
        assert_eq!(cycle.observed_count(), 2);
        assert_eq!(cycle.reserved(), Budget::default());
        Self {
            cycle,
            request,
            spec,
            goal: decision.goal,
            root,
            child,
            binding,
        }
    }

    fn root_key(&self) -> mem::LineageKey {
        mem::LineageKey::from_obs_key_ord(self.root.obs_key)
    }

    fn deletion(&self) -> mem::DeletionRequest {
        mem::DeletionRequest {
            lineage_key: self.root_key(),
            target_scope: mem::ScopeMask {
                purpose_id: Some(self.root.scope.purpose_id),
                target_id: Some(self.root.scope.target.id),
                target_generation: Some(self.root.scope.target.generation),
                ..mem::ScopeMask::all()
            },
            proposed_block_seq: mem::BlockSeq(8),
            affected_goals: vec![mem::GoalRereviewTarget {
                goal_id: self.goal.id,
                state: self.cycle.goal_state(self.goal.id).unwrap().into(),
                review_revision: mem::ReviewRevision(3),
            }],
        }
    }

    fn corrected_record(&self, key: ObservationKey) -> mem::MemoryRecord {
        let store = [
            (record_ref(&self.root), self.root.clone()),
            (record_ref(&self.child), self.child.clone()),
        ]
        .into();
        let corrected = mem::transition_status(
            Some(&self.root),
            mem::TransitionEvent::CorrectObserved {
                new_ref: mem::RecordRef {
                    memory_id: self.root.memory_id,
                    revision: mem::Revision(2),
                },
                authorized: true,
                original_rechecked: true,
                corrected_obs_key: key.into(),
                corrected_observed_at: at(53).into(),
                corrected_valid_until: at(61).into(),
                corrected_summary: "remeasured-space".into(),
            },
            &store,
            &initial_blocks(),
            Some(&mem::ReverseIndex::default()),
            Some(at(53)),
        )
        .unwrap();
        let mem::TransitionOutcome::Corrected {
            new_record,
            superseded_ref,
            dependent_rereviews,
            missing_index_edges,
            block_seq_unchanged: true,
        } = corrected
        else {
            panic!("정정 전이 실패")
        };
        assert_eq!(superseded_ref, record_ref(&self.root));
        assert_eq!(dependent_rereviews, [record_ref(&self.child)].into());
        assert_eq!(
            missing_index_edges,
            vec![(superseded_ref, record_ref(&self.child))]
        );
        assert_eq!(new_record.obs_key, key.into());
        assert!(!new_record.lineage.contains(&self.root_key()));
        new_record
    }

    fn correct(&mut self) -> mem::MemoryRecord {
        // 재실측 표본은 독립 입력이며 외부 공간 반환 자체는 관찰하지 못한다.
        let replacement = sample(30, 53, Fact::FreeBytes(6 * GIB));
        let old = self.root.obs_key.into();
        let new = replacement.delivery.body.key;
        assert_eq!(
            self.cycle.correct_basis(
                self.spec.key,
                old,
                replacement,
                &initial_blocks(),
                running(),
            ),
            Ok(())
        );
        assert_eq!(self.cycle.corrected_basis(old), Some(new));
        assert_eq!(self.cycle.goal_state(self.goal.id), Some(GoalState::Held));
        self.corrected_record(self.cycle.corrected_basis(old).unwrap())
    }

    // 정정 전이와 별도로 주입하는 차단 기준이며 저장 완료를 뜻하지 않는다.
    fn correction_head(&self) -> mem::BlockSnapshot {
        mem::BlockSnapshot {
            latest_seq: Some(mem::BlockSeq(8)),
            blocked_revisions: [record_ref(&self.root), record_ref(&self.child)].into(),
            ..initial_blocks()
        }
    }

    fn boundary(&self, blocks: &mem::BlockSnapshot) -> mem::BoundaryInput {
        mem::BoundaryInput {
            kind: mem::BoundaryKind::ActionStart,
            order: mem::SerializationOrder::BlockFirst,
            binding: self.binding.clone(),
            bound_revision: Some(self.root.revision),
            supplied_revision: Some(self.root.revision),
            blocks: blocks.clone(),
            goal_state: Some(self.goal.state),
            action_state: Some(State::Prepared),
            durable_cursor: None,
            candidate_cursor: None,
            is_subsequent_effect: false,
        }
    }
}

fn deletion_head(tombstone: mem::Tombstone) -> mem::BlockSnapshot {
    mem::BlockSnapshot {
        latest_seq: Some(tombstone.block_seq),
        tombstones: [tombstone].into(),
        ..initial_blocks()
    }
}

fn basis_store(plan: &Plan) -> std::collections::BTreeMap<mem::RecordRef, mem::MemoryRecord> {
    [
        (record_ref(&plan.root), plan.root.clone()),
        (record_ref(&plan.child), plan.child.clone()),
    ]
    .into()
}

// 논리 차단 제안을 다음 검사에 전달할 뿐 독립 원장 기록이나 폐기를 증명하지 않는다.
fn archive_deletion(plan: &Plan) -> mem::BlockSnapshot {
    let store = basis_store(plan);
    let request = plan.deletion();
    let result =
        mem::evaluate_deletion_request(&request, &[], &store, Some(&mem::ReverseIndex::default()));
    let mem::DeletionOutcome::LogicalBlockProposed {
        tombstone,
        affected_derivations,
        missing_index_edges,
        goal_rereviews,
        deletion_complete: false,
    } = result
    else {
        panic!("삭제 차단 제안 누락")
    };
    assert_eq!(tombstone.lineage_key, plan.root_key());
    assert_eq!(tombstone.block_seq, mem::BlockSeq(8));
    assert_eq!(
        affected_derivations,
        [record_ref(&plan.root), record_ref(&plan.child)].into()
    );
    assert_eq!(
        missing_index_edges,
        vec![(record_ref(&plan.root), record_ref(&plan.child))]
    );
    assert_eq!(goal_rereviews, [plan.goal.id].into());
    deletion_head(tombstone)
}

fn pending_deletion(plan: &Plan, rig: &Rig) -> (u64, mem::BlockSnapshot) {
    let request = plan.deletion();
    let mem::LineageBinding::Bound {
        full_lineage,
        scope,
        ..
    } = &plan.binding
    else {
        panic!("결속 계보 누락")
    };
    let action_id = plan.root.task_chain.unwrap().action_id.unwrap();
    assert_eq!(action_id, rig.key);
    let usage = rig.usage();
    assert_eq!(scope, &plan.root.scope);
    assert_eq!(full_lineage, &plan.child.lineage);
    assert_eq!(plan.child.task_chain, plan.root.task_chain);
    // 예약 번호는 별도 시험 입력이며 이동 원장의 예약 식별자는 비공개다.
    let pending = mem::PendingActionEvidence {
        action_id,
        action_key: rig.key,
        reservation_id: 611,
        state: rig.broker.state(rig.key).unwrap(),
        scope: scope.clone(),
        required_lineage: full_lineage.clone(),
    };
    let store = basis_store(plan);
    let index = mem::ReverseIndex::default();
    let outcome = mem::evaluate_deletion_request(&request, &[pending], &store, Some(&index));
    let mem::DeletionOutcome::ConflictHandoff {
        conflicting_action_ids,
        preserve_keys,
        preserve_reservations,
        quarantine_scope,
        quarantine_lineage,
        deletion_complete: false,
        requires_human_handoff: true,
    } = outcome
    else {
        panic!("필수 증거 충돌 인계 누락")
    };
    assert_eq!(conflicting_action_ids, [KEY].into());
    assert_eq!(preserve_keys, [plan.spec.key].into());
    assert_eq!(preserve_reservations, [611].into());
    assert_eq!(quarantine_lineage, plan.root_key());
    assert_eq!(quarantine_scope, request.target_scope);
    assert_eq!(rig.usage(), usage);
    // 같은 원본·파생본에서 미결 증거만 뺀 제안과 비교한다. 인계 접수는 비공개다.
    let proposed = archive_deletion(plan);
    // 격리 범위의 차단 표식은 별도 주입이며 삭제 완료가 아니다.
    let blocks = deletion_head(mem::Tombstone {
        lineage_key: quarantine_lineage,
        target_scope: quarantine_scope,
        block_seq: request.proposed_block_seq,
    });
    assert_eq!(blocks, proposed);
    (*preserve_keys.first().unwrap(), blocks)
}

#[derive(Clone, Copy)]
enum Edit {
    Correction,
    Deletion,
}

fn invalidate_plan(
    plan: &mut Plan,
    rig: &mut Rig,
    edit: Edit,
) -> (u64, mem::BlockSnapshot, mem::MemoryRecord) {
    assert_eq!(rig.usage(), (units(0), units(3)));
    let change = match edit {
        Edit::Correction => {
            let replacement = plan.correct();
            assert_eq!(
                replacement.relations,
                vec![mem::Relation {
                    kind: mem::RelationKind::Supersedes,
                    target: record_ref(&plan.root),
                }]
            );
            let root = replacement.relations[0].target;
            let mut retired =
                mem::collect_affected_dependents(root, &basis_store(plan), None).dependents;
            retired.insert(root);
            let blocks = mem::BlockSnapshot {
                blocked_revisions: retired,
                latest_seq: Some(mem::BlockSeq(8)),
                ..initial_blocks()
            };
            assert_eq!(blocks, plan.correction_head());
            assert_eq!(
                plan.cycle.corrected_basis(plan.root.obs_key.into()),
                Some(replacement.obs_key.into())
            );
            (plan.spec.key, blocks, replacement)
        }
        Edit::Deletion => {
            // 대체 거절용 정정본은 삭제 결과가 아닌 별도 대조 자료다.
            let replacement =
                plan.corrected_record(sample(30, 53, Fact::FreeBytes(6 * GIB)).delivery.body.key);
            let (key, blocks) = pending_deletion(plan, rig);
            (key, blocks, replacement)
        }
    };
    assert_eq!(change.0, rig.key);
    let reason = match edit {
        Edit::Correction => mem::MemoryError::RevisionBlocked,
        Edit::Deletion => {
            assert_eq!(plan.cycle.corrected_basis(plan.root.obs_key.into()), None);
            mem::MemoryError::TombstoneBlocked
        }
    };
    for record in [&plan.root, &plan.child] {
        assert_eq!(
            mem::attempt_ledger_reconstruction(record, &initial_blocks()),
            Ok(())
        );
        assert_eq!(
            mem::attempt_ledger_reconstruction(record, &change.1),
            Err(reason)
        );
    }
    // 이동 실행권 무효화는 독립 주입이다. 정정·삭제와의 원자적 연동은 검증하지 않는다.
    let before = rig.control.epoch();
    rig.control.invalidate().unwrap();
    assert_eq!(rig.control.epoch().control_seq, before.control_seq + 1);
    assert_eq!(rig.control.epoch().stop_generation, before.stop_generation);
    change
}

fn reject_substitution(
    plan: &Plan,
    blocks: &mem::BlockSnapshot,
    replacement: &mem::MemoryRecord,
    state: State,
) {
    assert_eq!(
        mem::attempt_ledger_reconstruction(replacement, blocks),
        Ok(())
    );
    let mut input = plan.boundary(blocks);
    input.kind = mem::BoundaryKind::EffectStart;
    input.action_state = Some(state);
    input.is_subsequent_effect = true;
    input.supplied_revision = Some(replacement.revision);
    assert_eq!(
        mem::evaluate_boundary(&input),
        mem::BoundaryOutcome::RevisionMismatch {
            expected: mem::Revision(1),
            actual: mem::Revision(2),
        }
    );
    input.supplied_revision = None;
    assert_eq!(
        mem::evaluate_boundary(&input),
        mem::BoundaryOutcome::Blocked {
            reason: mem::MemoryError::IncompleteLineage,
        }
    );
    input.supplied_revision = input.bound_revision;
    input.binding = mem::LineageBinding::Missing;
    assert_eq!(
        mem::evaluate_boundary(&input),
        mem::BoundaryOutcome::Blocked {
            reason: mem::MemoryError::IncompleteLineage,
        }
    );
}

// 병렬 대조는 주기의 호출 경계까지만 진행한다. 실제 실행권은 별도로 검사한다.
fn edit_at(
    plan: &mut Plan,
    rig: &mut Rig,
    edit: Edit,
    stage: Stage,
) -> (u64, mem::BlockSnapshot, mem::MemoryRecord) {
    let prior = plan.cycle.clone();
    let change = invalidate_plan(plan, rig, edit);
    let initial = initial_blocks();
    // 정정은 차단 순번을 그대로 두고, 삭제는 같은 주기에 차단 기준만 바꾼다.
    let head = match edit {
        Edit::Correction => &initial,
        Edit::Deletion => &change.1,
    };
    let probe = |mut cycle: Cycle, blocks: &mem::BlockSnapshot| {
        let mut reads = 0;
        let mut calls = Vec::new();
        let mut read = || {
            reads += 1;
            Ok(final_sample(40, 54, 3 * GIB))
        };
        let stop = |spec: MoveSpec| {
            calls.push(spec);
            Err(Error::Unavailable)
        };
        let result = match stage {
            Stage::Copy => cycle.recheck_and_start(change.0, blocks, running, read, stop),
            Stage::Remove => cycle.continue_after_copy(
                change.0,
                blocks,
                running,
                |spec| {
                    assert_eq!(spec, plan.spec);
                    Ok(hormia_os::adapters::RemovalCheck {
                        copies: EffectCheck {
                            copy_committed_at: Some(at(52)),
                            ..rig.read_effect(at(54))
                        },
                        current: read()?,
                    })
                },
                stop,
            ),
        };
        (result, reads, calls)
    };
    let before = (rig.placement(), rig.sequence(), rig.usage());
    assert_eq!(
        probe(prior, &initial),
        (Ok(State::Checking), 1, vec![plan.spec])
    );
    assert_eq!(
        probe(plan.cycle.clone(), head),
        (Err(Error::Stale), 0, Vec::new())
    );
    assert_eq!((rig.placement(), rig.sequence(), rig.usage()), before);
    change
}

fn start_blocked(edit: Edit) -> Vec<u64> {
    let mut plan = Plan::new();
    let mut rig = Rig::new(plan.spec.key, 0);
    assert_eq!(rig.prepare(), Ok(State::Prepared));
    let proposal = rig
        .broker
        .propose_start(&rig.control, rig.key, &rig.lease)
        .unwrap();
    let (key, blocks, replacement) = edit_at(&mut plan, &mut rig, edit, Stage::Copy);
    // 개시 전에는 후속 효과 요청을 가정한 별도 대조이며 실제 행동은 아직 준비 상태다.
    reject_substitution(&plan, &blocks, &replacement, State::Checking);
    assert_eq!(
        rig.broker
            .confirm_start(&mut rig.control, &rig.world, proposal),
        Err(Error::Stale)
    );
    assert_eq!(rig.sequence(), 1);
    assert_eq!(rig.broker.state(key), Some(State::Prepared));
    assert_eq!(rig.usage(), (units(0), units(3)));
    let mut reads = 0;
    let mut calls = 0;
    let result = plan.cycle.recheck_and_start(
        key,
        &blocks,
        running,
        || {
            reads += 1;
            Ok(final_sample(40, 54, 3 * GIB))
        },
        |spec| {
            calls += 1;
            assert_eq!(spec.key, rig.key);
            rig.effect(Stage::Copy)
        },
    );
    assert_eq!(result, Err(Error::Stale));
    assert_eq!((reads, calls), (0, 0));
    assert_eq!(plan.cycle.prepare(plan.spec), Ok(State::Cancelled));
    assert_eq!(plan.cycle.goal_state(plan.goal.id), Some(GoalState::Held));
    assert_eq!(rig.confirm(), Ok(State::Cancelled));
    assert_eq!(rig.broker.finding(key), Some(Finding::Cancelled));
    assert_eq!(rig.usage(), (units(0), units(0)));
    assert_eq!(rig.placement(), ORIGINAL);
    assert_eq!(plan.cycle.used().evaluations, 1);
    assert_eq!(plan.cycle.used().observations, 2);
    assert_eq!(plan.cycle.reserved(), Budget::default());
    if matches!(edit, Edit::Correction) {
        let review = Request {
            evaluation_id: 502,
            now: at(54),
            change_permitted: false,
            ..plan.request
        };
        assert_eq!(
            plan.cycle.review_held(review, &blocks, running, || {
                Ok(final_sample(60, 54, 6 * GIB))
            }),
            Ok(GoalChange::AtomicViaActive {
                reason: HeldClosure::IndependentNaturalResolution,
                end: GoalState::Dropped,
            })
        );
        assert_eq!(
            plan.cycle.goal_state(plan.goal.id),
            Some(GoalState::Dropped)
        );
        assert_eq!(plan.cycle.used().evaluations, 2);
        assert_eq!(plan.cycle.used().observations, 5);
    } else {
        assert_eq!(plan.cycle.goal_state(plan.goal.id), Some(GoalState::Held));
        assert_eq!(plan.cycle.corrected_basis(plan.root.obs_key.into()), None);
    }
    assert_eq!(rig.placement(), ORIGINAL);
    assert_eq!(plan.cycle.reserved(), Budget::default());
    let seen = rig.world.observe();
    vec![
        seen.copy_calls,
        seen.remove_calls,
        rig.sequence(),
        plan.cycle.used().evaluations,
        plan.cycle.used().observations,
        rig.usage().1.cost_units,
    ]
}

fn copy_with_cycle(plan: &mut Plan, rig: &mut Rig) -> (MoveSpec, State) {
    let mut issued = Vec::new();
    rig.world.set_clock(Some(at(52)));
    rig.world.set_meter(Meter::Partial {
        used: units(1),
        unknown: units(2),
    });
    let result = plan.cycle.start_copy(
        plan.spec.key,
        &initial_blocks(),
        running,
        || Ok(final_sample(10, 52, 3 * GIB)),
        |spec| {
            issued.push(spec);
            assert_eq!(spec.item, ITEM);
            assert_eq!(spec.from, SOURCE.id);
            assert_eq!(spec.to, DESTINATION.id);
            assert_eq!(spec.key, rig.key);
            assert_eq!(rig.start(), Ok(State::Started));
            let copied = rig.effect(Stage::Copy);
            assert_eq!(copied, Ok(()));
            copied
        },
    );
    assert_eq!(result, Ok(State::Checking));
    assert_eq!(issued, vec![plan.spec]);
    assert_eq!(rig.placement(), COPIED);
    assert_eq!(rig.broker.state(rig.key), Some(State::Started));
    assert_eq!(plan.cycle.used().observations, 5);
    assert_eq!(
        plan.cycle.reserved(),
        Budget {
            read_bytes: ITEM.bytes,
            write_bytes: ITEM.bytes,
            ..Budget::default()
        }
    );
    (issued[0], result.unwrap())
}

fn reject_removal(plan: &mut Plan, rig: &mut Rig, key: u64, blocks: &mem::BlockSnapshot) {
    let mut reads = 0;
    let mut calls = 0;
    let usage = plan.cycle.used();
    let reserved = plan.cycle.reserved();
    let result = plan.cycle.continue_after_copy(
        key,
        blocks,
        running,
        |_| {
            reads += 1;
            Err(Error::Unavailable)
        },
        |spec| {
            calls += 1;
            assert_eq!(spec.key, rig.key);
            rig.effect(Stage::Remove)
        },
    );
    assert_eq!(result, Err(Error::Stale));
    assert_eq!((reads, calls), (0, 0));
    assert_eq!(plan.cycle.used(), usage);
    assert_eq!(plan.cycle.reserved(), reserved);
    assert_eq!(plan.cycle.prepare(plan.spec), Ok(State::Checking));
    assert_eq!(plan.cycle.goal_state(plan.goal.id), Some(GoalState::Held));
    assert_eq!(rig.effect(Stage::Remove), Err(Error::Stale));
    assert_eq!(rig.placement(), COPIED);
    assert_eq!(rig.sequence(), 3);
    assert_eq!(rig.usage(), (units(0), units(3)));
}

fn reconcile_copies(plan: &mut Plan, rig: &Rig, key: u64) {
    let mut reads = 0;
    let result = plan.cycle.reconcile_move(key, running, |spec| {
        reads += 1;
        assert_eq!(spec, plan.spec);
        Ok(rig.read_effect(at(55)))
    });
    assert_eq!(result, Ok(State::Review));
    assert_eq!(reads, 1);
    assert_eq!(plan.cycle.prepare(plan.spec), Ok(State::Review));
    assert_eq!(plan.cycle.goal_state(plan.goal.id), Some(GoalState::Held));
    assert_eq!(plan.cycle.used().observations, 8);
    assert_eq!(plan.cycle.reserved().read_bytes, ITEM.bytes);
    assert_eq!(plan.cycle.reserved().write_bytes, ITEM.bytes);
    assert_eq!(
        plan.cycle.qualify_retry(key, at(56), running()),
        Err(Error::Denied)
    );
}

fn copy_first(edit: Edit) -> Vec<u64> {
    let mut plan = Plan::new();
    let mut rig = Rig::new(plan.spec.key, 0);
    assert_eq!(rig.prepare(), Ok(State::Prepared));
    let backup = rig.broker.snapshot();
    let (issued, state) = copy_with_cycle(&mut plan, &mut rig);
    let (key, blocks, replacement) = edit_at(&mut plan, &mut rig, edit, Stage::Remove);
    assert_eq!(key, issued.key);
    reject_substitution(&plan, &blocks, &replacement, state);
    reject_removal(&mut plan, &mut rig, key, &blocks);
    let witness = plan.cycle.checkpoint();
    // 구사본·최신본 대조는 이동 원장에서 수행하고 주기 증거는 따로 보관한다.
    let current = rig.broker.snapshot();
    assert!(matches!(
        Broker::restore(backup, &mut rig.control),
        Err(Error::Unavailable)
    ));
    assert_eq!(rig.candidate(), Ok(Finding::Partial));
    assert_eq!(rig.confirm(), Err(Error::Unavailable));
    assert_eq!(rig.effect(Stage::Remove), Err(Error::Unavailable));
    assert_eq!(rig.usage(), (units(0), units(3)));
    rig.broker = Broker::restore(current, &mut rig.control).unwrap();
    assert_eq!(rig.broker.state(key), Some(State::Started));
    assert_eq!(rig.effect(Stage::Remove), Err(Error::Stopped));
    assert_eq!(rig.confirm(), Ok(State::Review));
    assert_eq!(rig.broker.finding(key), Some(Finding::Partial));
    assert_eq!(rig.usage(), (units(1), units(2)));
    if matches!(edit, Edit::Deletion) {
        let (preserved, quarantined) = pending_deletion(&plan, &rig);
        assert_eq!((preserved, &quarantined), (key, &blocks));
        assert_eq!(rig.usage(), (units(1), units(2)));
    }
    let recovered = Cycle::restore_synthetic(
        plan.cycle.checkpoint(),
        &witness,
        RESET.boot_id,
        &blocks,
        running(),
    )
    .unwrap();
    // 같은 실물에 대한 원래 주기와 복구 주기의 대조다. 예약 원장은 서로 다르다.
    reconcile_copies(&mut plan, &rig, key);
    let mut review_reads = 0;
    assert_eq!(
        plan.cycle.review_held(
            Request {
                evaluation_id: 503,
                now: at(56),
                ..plan.request
            },
            &blocks,
            running,
            || {
                review_reads += 1;
                Ok(final_sample(80, 56, 6 * GIB))
            },
        ),
        Err(Error::Denied)
    );
    assert_eq!(review_reads, 0);
    assert_eq!(plan.cycle.goal_state(plan.goal.id), Some(GoalState::Held));
    assert_eq!(rig.placement(), COPIED);
    let records = [plan.root.clone(), plan.child.clone(), replacement];
    let index = mem::rebuild_index_from_records(&records, &blocks, &scope(), Some(at(55))).unwrap();
    assert_eq!(index.retained, [record_ref(&records[2])].into());
    assert!(!index.deletion_complete);
    let context = mem::search_and_build_context(&records, &context_request(&blocks)).unwrap();
    assert_eq!(context.items.len(), 1);
    assert_eq!(context.items[0].record_ref, record_ref(&records[2]));
    assert_eq!(
        context,
        mem::search_and_build_context(&records[2..], &context_request(&blocks)).unwrap()
    );
    rig.world.set_clock(Some(RESET));
    check_reboot(
        recovered,
        issued,
        plan.goal.id,
        &blocks,
        EffectCheck {
            copy_committed_at: Some(at(52)),
            ..rig.read_effect(RESET)
        },
    );
    assert_eq!(rig.placement(), COPIED);
    assert_eq!(rig.confirm(), Ok(State::Review));
    assert_eq!(rig.usage(), (units(1), units(2)));
    let seen = rig.world.observe();
    vec![
        seen.copy_calls,
        seen.remove_calls,
        rig.sequence(),
        rig.usage().0.cost_units,
        rig.usage().1.cost_units,
        plan.cycle.used().observations,
        u64::try_from(index.retained.len()).unwrap(),
    ]
}

fn revision_only() -> Vec<u64> {
    let plan = Plan::new();
    let blocks = initial_blocks();
    let store = [(record_ref(&plan.root), plan.root.clone())].into();
    let outcome = mem::transition_status(
        Some(&plan.root),
        mem::TransitionEvent::ProposeHypothesis {
            new_ref: mem::RecordRef {
                memory_id: plan.root.memory_id,
                revision: mem::Revision(2),
            },
            conditions: vec!["same-generation".into()],
            summary: "space-hypothesis".into(),
            has_falsification_condition: true,
        },
        &store,
        &blocks,
        None,
        Some(at(52)),
    )
    .unwrap();
    let mem::TransitionOutcome::HypothesisCreated {
        record,
        from_ref,
        block_seq_unchanged: true,
    } = outcome
    else {
        panic!("가설 개정 실패")
    };
    assert_eq!(from_ref, record_ref(&plan.root));
    assert_eq!(record.revision, mem::Revision(2));
    assert_eq!(record.status, mem::MemoryStatus::Hypothesis);
    let mut values = vec![record.revision.0];
    for review_revision in [mem::ReviewRevision(3), mem::ReviewRevision(4)] {
        let review = mem::GoalRereviewInput {
            goal_id: plan.goal.id,
            state: plan.goal.state,
            review_revision,
            p0_active: false,
            evidence_lost: true,
            caused_only_by_deletion_or_revocation: true,
            pending_actions: vec![],
            verified_action_ids: Default::default(),
            independent_natural_resolution: None,
        };
        let result = mem::plan_goal_rereview(&review, &blocks, &Default::default());
        assert_eq!(
            result,
            mem::GoalRereviewPlan::HoldEvidenceLost {
                goal_id: GOAL,
                proposed_event: Some(GoalEvent::Blocked),
                preserved_verified_actions: Default::default(),
            }
        );
        let mem::GoalRereviewPlan::HoldEvidenceLost {
            proposed_event: Some(event),
            ..
        } = result
        else {
            panic!("재심사 사건 누락")
        };
        assert_eq!(
            plan.goal.state.apply(event),
            Some(GoalChange::Direct(GoalState::Held))
        );
        let boundary = mem::evaluate_boundary(&plan.boundary(&blocks));
        assert_eq!(
            boundary,
            mem::BoundaryOutcome::Proceed {
                verified_block_seq: mem::BlockSeq(7),
            }
        );
        let mem::BoundaryOutcome::Proceed { verified_block_seq } = boundary else {
            panic!("독립 순번 확인 실패")
        };
        values.push(verified_block_seq.0);
    }
    assert_eq!(plan.cycle.goal_state(GOAL), Some(GoalState::Active));
    assert_eq!(plan.cycle.used().observations, 2);
    values
}

// 직렬화 순서별 공개 판정 대조이며 실제 동시 개시나 저장 순서의 관측은 아니다.
fn boundary_orders(edit: Edit) -> Vec<u64> {
    use mem::BoundaryKind::{ActionStart, EffectStart, GoalCommit, ReadAdopt};
    use mem::BoundaryOutcome as Outcome;
    use mem::SerializationOrder::{BlockFirst, UseFirst};

    let mut values = Vec::new();
    for (kind, subsequent) in [
        (ReadAdopt, false),
        (GoalCommit, false),
        (ActionStart, false),
        (EffectStart, false),
        (EffectStart, true),
    ] {
        for order in [BlockFirst, UseFirst] {
            let plan = Plan::new();
            let (blocks, reason) = match edit {
                Edit::Correction => (plan.correction_head(), mem::MemoryError::RevisionBlocked),
                Edit::Deletion => (archive_deletion(&plan), mem::MemoryError::TombstoneBlocked),
            };
            let mut input = plan.boundary(&initial_blocks());
            input.kind = kind;
            input.order = order;
            input.is_subsequent_effect = subsequent;
            if kind == EffectStart {
                input.action_state = Some(State::Started);
            }
            assert_eq!(
                mem::evaluate_boundary(&input),
                Outcome::Proceed {
                    verified_block_seq: mem::BlockSeq(7),
                }
            );
            input.blocks = blocks.clone();
            let actual = mem::evaluate_boundary(&input);
            let quarantine = Outcome::QuarantineInFlight {
                forbid_subsequent_effect: true,
                requires_review: true,
                assume_not_run: false,
                reason,
            };
            match (kind, order) {
                (ReadAdopt, BlockFirst) => {
                    assert_eq!(actual, Outcome::RejectedRead { reason });
                }
                (ReadAdopt, UseFirst) => assert_eq!(
                    actual,
                    Outcome::InvalidateAdoptedContext {
                        forbid_subsequent_use: true,
                        reason,
                    }
                ),
                (GoalCommit, BlockFirst) => {
                    assert_eq!(actual, Outcome::RejectedGoalCommit { reason });
                }
                (GoalCommit, UseFirst) => assert_eq!(
                    actual,
                    Outcome::GoalCommittedRereviewRequired {
                        preserve_audit_history: true,
                        rereview_requested: true,
                        goal_terminal: false,
                        reason,
                    }
                ),
                (ActionStart, BlockFirst) => assert_eq!(
                    actual,
                    Outcome::CancelPrepared {
                        action_transition: Some(State::Cancelled),
                        reason,
                    }
                ),
                (ActionStart | EffectStart, UseFirst) => assert_eq!(actual, quarantine),
                (EffectStart, BlockFirst) => assert_eq!(
                    actual,
                    Outcome::RejectedEffectStart {
                        requires_review_if_prior_effect: subsequent,
                        reason,
                    }
                ),
                (mem::BoundaryKind::ConsolidationPublish, _) => unreachable!(),
            }
            let verified = mem::validate_block_snapshot(&blocks, None, Some(&scope())).unwrap();
            values.push(verified.0);
            assert_eq!(plan.cycle.used().observations, 2);
            assert_eq!(plan.cycle.reserved(), Budget::default());
        }
    }
    values
}

fn start_fence_orders(edit: Edit) -> Vec<u64> {
    let mut counts = Vec::new();
    for started in [false, true] {
        let mut plan = Plan::new();
        let mut rig = Rig::new(plan.spec.key, 0);
        assert_eq!(rig.prepare(), Ok(State::Prepared));
        let proposal = rig
            .broker
            .propose_start(&rig.control, rig.key, &rig.lease)
            .unwrap();
        if started {
            assert_eq!(
                rig.broker
                    .confirm_start(&mut rig.control, &rig.world, proposal),
                Ok(State::Started)
            );
            let (key, _, _) = invalidate_plan(&mut plan, &mut rig, edit);
            assert_eq!(rig.broker.state(key), Some(State::Started));
            assert_eq!(rig.effect(Stage::Copy), Err(Error::Stale));
            assert_eq!(rig.usage(), (units(0), units(3)));
            assert_eq!(rig.candidate(), Ok(Finding::NotRun));
            assert_eq!(rig.confirm(), Ok(State::NotRun));
            assert_eq!(rig.broker.finding(key), Some(Finding::NotRun));
        } else {
            let (key, _, _) = invalidate_plan(&mut plan, &mut rig, edit);
            assert_eq!(
                rig.broker
                    .confirm_start(&mut rig.control, &rig.world, proposal),
                Err(Error::Stale)
            );
            assert_eq!(rig.broker.state(key), Some(State::Prepared));
            assert_eq!(rig.confirm(), Ok(State::Cancelled));
            assert_eq!(rig.broker.finding(key), Some(Finding::Cancelled));
        }
        assert_eq!(rig.usage(), (units(0), units(0)));
        assert_eq!(rig.placement(), ORIGINAL);
        counts.extend([rig.sequence(), rig.world.observe().copy_calls]);
    }
    counts
}

fn restored_basis(edit: Edit) -> Vec<u64> {
    let mut plan = Plan::new();
    let prior = plan.cycle.clone();
    let witness = prior.checkpoint();
    let blocks = match edit {
        Edit::Correction => {
            let replacement = plan.correct();
            assert_eq!(replacement.revision, mem::Revision(2));
            plan.correction_head()
        }
        Edit::Deletion => archive_deletion(&plan),
    };
    let mut stale = prior.clone();
    let mut missing = blocks.clone();
    missing.missing_seqs.insert(6);
    assert_eq!(
        stale.recover_control(running(), &missing),
        Err(Error::Unknown)
    );
    assert_eq!(
        stale.recover_control(running(), &initial_blocks()),
        Err(Error::Unknown)
    );
    assert_eq!(stale.recover_control(running(), &blocks), Ok(()));
    let mut reads = 0;
    assert_eq!(
        stale.evaluate(plan.request, &blocks, running, || {
            reads += 1;
            Err(Error::Unavailable)
        }),
        Err(Error::Stale)
    );
    assert_eq!(reads, 0);
    assert_eq!(stale.used(), prior.used());
    assert!(matches!(
        Cycle::restore_synthetic(prior.checkpoint(), &witness, 2, &missing, running()),
        Err(Error::Unknown)
    ));
    let mut recovered =
        Cycle::restore_synthetic(prior.checkpoint(), &witness, 2, &blocks, running()).unwrap();
    assert_eq!(recovered.prepare(plan.spec), Ok(State::Cancelled));
    assert_eq!(recovered.used(), prior.used());
    assert_eq!(recovered.reserved(), prior.reserved());
    assert_eq!(
        recovered.rebuild_synthetic_index(&initial_blocks(), &scope(), RESET, running()),
        Err(Error::Unknown)
    );
    assert_eq!(
        mem::validate_block_snapshot(&blocks, Some(mem::BlockSeq(7)), Some(&scope())),
        Err(mem::MemoryError::BlockSeqStale {
            bound: mem::BlockSeq(7),
            latest: mem::BlockSeq(8),
        })
    );
    let mut gap = plan.boundary(&missing);
    gap.kind = mem::BoundaryKind::ReadAdopt;
    assert_eq!(
        mem::evaluate_boundary(&gap),
        mem::BoundaryOutcome::RejectedRead {
            reason: mem::MemoryError::BlockHistoryGap,
        }
    );
    vec![
        recovered.used().evaluations,
        recovered.used().observations,
        recovered.reserved().write_bytes,
        u64::try_from(recovered.observed_count()).unwrap(),
    ]
}

fn retired_replay() -> Vec<u64> {
    let mut plan = Plan::new();
    let replacement = plan.correct();
    let prior = plan.cycle.observed_count();
    let mut derived = sample(64, 54, Fact::FreeBytes(3 * GIB));
    derived.provenance.derived_from = plan.child.lineage.clone();
    derived.provenance.origin = mem::ProvenanceOrigin::Replay;
    let request = Request {
        evaluation_id: 504,
        now: at(54),
        ..plan.request
    };
    assert_eq!(
        plan.cycle
            .evaluate(request, &initial_blocks(), running, || {
                Ok([derived, sample(65, 54, Fact::ProtectedOriginalIntact(true))])
            }),
        Err(Error::Stale)
    );
    assert_eq!(plan.cycle.observed_count(), prior);
    assert_eq!(plan.cycle.goal_state(GOAL), Some(GoalState::Held));
    let mut calls = 0;
    assert_eq!(
        plan.cycle.recheck_and_start(
            plan.spec.key,
            &initial_blocks(),
            running,
            || Ok(final_sample(70, 55, 3 * GIB)),
            |_| {
                calls += 1;
                Err(Error::Unavailable)
            },
        ),
        Err(Error::Stale)
    );
    assert_eq!(calls, 0);
    assert_eq!(plan.cycle.prepare(plan.spec), Ok(State::Cancelled));
    assert_eq!(plan.cycle.reserved(), Budget::default());
    vec![
        replacement.revision.0,
        plan.cycle.used().evaluations,
        plan.cycle.used().observations,
        u64::try_from(plan.cycle.observed_count()).unwrap(),
    ]
}

fn cursor(binding: &mem::LineageBinding) -> mem::ConsolidationCheckpoint {
    let mem::LineageBinding::Bound {
        revisions,
        full_lineage,
        scope,
        block_seq,
    } = binding
    else {
        panic!("색인 전환 계보 누락")
    };
    mem::ConsolidationCheckpoint {
        cursor_id: 901,
        input_revisions: revisions.clone(),
        full_lineage: full_lineage.clone(),
        scope: scope.clone(),
        policy_version: scope.policy_version,
        block_seq: *block_seq,
    }
}

fn archive_records(plan: &Plan) -> [mem::MemoryRecord; 3] {
    let control = observed_record(&sample(90, 52, Fact::FreeBytes(6 * GIB)), 103);
    [plan.root.clone(), plan.child.clone(), control]
}

fn replay_sample(plan: &Plan) -> mem::ObservationInput {
    let mut replay = sample(95, 54, Fact::FreeBytes(3 * GIB));
    replay.provenance.origin = mem::ProvenanceOrigin::Replay;
    replay.provenance.derived_from = plan.child.lineage.clone();
    assert_ne!(
        mem::ObservationKeyOrd::from(replay.delivery.body.key),
        plan.root.obs_key
    );
    assert!(replay.provenance.derived_from.contains(&plan.root_key()));
    replay
}

// 결속에서 만든 커서로 게시 판정만 검사한다. 실제 색인 교체나 저장은 관측하지 못한다.
fn switch_index(
    plan: &Plan,
    blocks: &mem::BlockSnapshot,
    current: &mem::LineageBinding,
) -> mem::BlockSeq {
    let old = cursor(&plan.binding);
    let mut cutover = plan.boundary(blocks);
    cutover.kind = mem::BoundaryKind::ConsolidationPublish;
    cutover.durable_cursor = Some(old.clone());
    cutover.candidate_cursor = Some(old.clone());
    assert_eq!(
        mem::can_resume_consolidation(&old, &old.input_revisions, old.policy_version, blocks),
        Err(mem::MemoryError::BlockSeqStale {
            bound: mem::BlockSeq(7),
            latest: mem::BlockSeq(8),
        })
    );
    assert_eq!(
        mem::evaluate_boundary(&cutover),
        mem::BoundaryOutcome::DiscardedConsolidation {
            preserved_cursor: Some(old.clone()),
            reason: mem::MemoryError::TombstoneBlocked,
        }
    );
    cutover.order = mem::SerializationOrder::UseFirst;
    assert_eq!(
        mem::evaluate_boundary(&cutover),
        mem::BoundaryOutcome::BlockPublishedConsolidation {
            preserved_cursor: Some(old),
            rereview_required: true,
            reason: mem::MemoryError::TombstoneBlocked,
        }
    );
    let fresh = cursor(current);
    assert!(!fresh.full_lineage.contains(&plan.root_key()));
    assert_eq!(Some(fresh.block_seq), blocks.latest_seq);
    cutover.order = mem::SerializationOrder::BlockFirst;
    cutover.binding = current.clone();
    cutover.bound_revision = None;
    cutover.supplied_revision = None;
    cutover.durable_cursor = Some(fresh.clone());
    cutover.candidate_cursor = Some(fresh);
    let result = mem::evaluate_boundary(&cutover);
    assert_eq!(
        result,
        mem::BoundaryOutcome::Proceed {
            verified_block_seq: mem::BlockSeq(8),
        }
    );
    let mem::BoundaryOutcome::Proceed { verified_block_seq } = result else {
        panic!("최신 전환 대조 실패")
    };
    verified_block_seq
}

// 재구성과 문맥 조회의 대조다. 백업 잔존 목록과 캐시·인용의 실제 폐기는 비공개다.
fn replay_derivation(
    plan: &Plan,
    replay: &mem::ObservationInput,
    ledger: &mem::ObservationLedger,
    blocks: &mem::BlockSnapshot,
) -> mem::MemoryRecord {
    let mut prior = ledger.clone();
    let accepted = mem::ingest_observation(&mut prior, replay, &initial_blocks(), Some(at(54)));
    let row = &prior.entries[&mem::ObservationKeyOrd::from(replay.delivery.body.key)];
    assert_eq!(row.derived_from, plan.child.lineage);
    let spec = mem::DeriveSpec {
        schema_version: plan.child.schema_version,
        new_ref: mem::RecordRef {
            memory_id: mem::MemoryId(row.key.observation_id),
            revision: mem::Revision(1),
        },
        kind: plan.child.kind,
        status: plan.child.status,
        parent_refs: vec![record_ref(&plan.child)],
        requested_scope: Some(replay.target_scope.clone()),
        importance: plan.child.importance,
        source_ref: row.source_ref.clone(),
        source_version: row.source_version,
        event_id: row.event_id,
        obs_key: row.key,
        observed_at: row.observed_at,
        recorded_at: replay.provenance.recorded_at,
        task_chain: plan.child.task_chain,
        summary: plan.child.summary.clone(),
        conditions: plan.child.conditions.clone(),
        has_falsification_condition: plan.child.has_falsification_condition,
        capability_version: None,
        counterexample_refs: vec![],
    };
    let store = basis_store(plan);
    let record =
        mem::derive_record(spec.clone(), &store, &initial_blocks(), None, Some(at(54))).unwrap();
    assert_eq!(
        accepted,
        mem::IngestOutcome::Accepted {
            key: record.obs_key,
            lineage: record.lineage.clone(),
            independent_support_added: false,
            updated_latest: false,
        }
    );
    assert_eq!(
        mem::derive_record(spec, &store, blocks, None, Some(at(54))),
        Err(mem::MemoryError::TombstoneBlocked)
    );
    record
}

fn archive_current() -> Vec<u64> {
    let mut plan = Plan::new();
    let archive = archive_records(&plan);
    let old_index =
        mem::rebuild_index_from_records(&archive, &initial_blocks(), &scope(), Some(at(54)))
            .unwrap();
    assert_eq!(old_index.retained.len(), 3);
    let blocks = archive_deletion(&plan);
    let replay = replay_sample(&plan);
    let mut ledger = mem::ObservationLedger::default();
    let allowed = sample(90, 52, Fact::FreeBytes(6 * GIB));
    assert!(matches!(
        mem::ingest_observation(&mut ledger, &allowed, &blocks, Some(at(54))),
        mem::IngestOutcome::Accepted {
            independent_support_added: true,
            ..
        }
    ));
    assert!(ledger.entries.contains_key(&archive[2].obs_key));
    let before = ledger.clone();
    let replayed = replay_derivation(&plan, &replay, &ledger, &blocks);
    assert!(
        archive
            .iter()
            .all(|record| record.memory_id != replayed.memory_id)
    );
    assert_eq!(
        mem::attempt_ledger_reconstruction(&replayed, &blocks),
        Err(mem::MemoryError::TombstoneBlocked)
    );
    let mut expanded = archive.to_vec();
    expanded.push(replayed);
    let live =
        mem::rebuild_index_from_records(&expanded, &initial_blocks(), &scope(), Some(at(54)))
            .unwrap();
    assert_eq!(live.retained.len(), 4);
    assert!(live.retained.contains(&record_ref(&expanded[3])));
    assert_eq!(
        mem::ingest_observation(&mut ledger, &replay, &blocks, Some(at(54))),
        mem::IngestOutcome::BlockedByTombstone {
            block_seq: mem::BlockSeq(8),
        }
    );
    assert_eq!(ledger, before);
    let eval = Request {
        evaluation_id: 505,
        now: at(54),
        ..plan.request
    };
    assert_eq!(
        plan.cycle.evaluate(eval, &blocks, running, || {
            Ok([replay, sample(96, 54, Fact::ProtectedOriginalIntact(true))])
        }),
        Err(Error::Denied)
    );
    assert_eq!(plan.cycle.observed_count(), 2);
    assert_eq!(plan.cycle.used().evaluations, 2);
    assert_eq!(plan.cycle.used().observations, 4);
    assert_eq!(plan.cycle.reserved(), Budget::default());
    for record in &archive[..2] {
        assert_eq!(
            mem::attempt_ledger_reconstruction(record, &blocks),
            Err(mem::MemoryError::TombstoneBlocked)
        );
    }
    let index = mem::rebuild_index_from_records(&archive, &blocks, &scope(), Some(at(54))).unwrap();
    assert_eq!(index.retained, [record_ref(&archive[2])].into());
    assert_eq!(index.tombstones_preserved, 1);
    assert!(!index.deletion_complete);
    let mut request = context_request(&blocks);
    let control = mem::search_and_build_context(&archive[2..], &request).unwrap();
    let result = mem::search_and_build_context(&archive, &request).unwrap();
    assert_eq!(result, control);
    assert_eq!(
        mem::rebuild_index_from_records(&expanded, &blocks, &scope(), Some(at(54))),
        Ok(index.clone())
    );
    assert_eq!(
        mem::search_and_build_context(&expanded, &request),
        Ok(control)
    );
    let mut required = request.clone();
    required.mandatory_refs.insert(record_ref(&expanded[3]));
    assert_eq!(
        mem::search_and_build_context(&expanded, &required),
        Err(mem::ContextError::MissingMandatoryEvidence)
    );
    assert_eq!(result.considered_count, 1);
    assert_eq!(result.omitted_optional_count, 0);
    assert_eq!(result.items[0].record_ref, record_ref(&archive[2]));
    assert_eq!(result.items[0].status, mem::MemoryStatus::Observed);
    let retained: Vec<_> = archive
        .iter()
        .filter(|record| index.retained.contains(&record_ref(record)))
        .cloned()
        .collect();
    let candidate = mem::search_and_build_context(&retained, &request).unwrap();
    assert_eq!(candidate, result);
    let verified_seq = switch_index(&plan, &blocks, &candidate.lineage_binding);
    request.bound_block_seq = Some(verified_seq);
    request.mandatory_refs.insert(record_ref(&plan.child));
    assert_eq!(
        mem::search_and_build_context(&archive, &request),
        Err(mem::ContextError::MissingMandatoryEvidence)
    );
    assert_eq!(
        plan.cycle
            .rebuild_synthetic_index(&initial_blocks(), &scope(), at(54), running()),
        Err(Error::Unknown)
    );
    vec![
        u64::try_from(old_index.retained.len()).unwrap(),
        u64::try_from(index.retained.len()).unwrap(),
        u64::try_from(result.considered_count).unwrap(),
        u64::try_from(ledger.entries.len()).unwrap(),
        verified_seq.0,
        plan.cycle.used().observations,
    ]
}

// 범위별 거절과 전환 차단을 관찰한다. 실제 저장소의 격리 상태는 확인할 수 없다.
fn archive_gap() -> Vec<u64> {
    let mut counts = Vec::new();
    for fault in 0..5 {
        let plan = Plan::new();
        let archive = archive_records(&plan);
        let witness = plan.cycle.checkpoint();
        let latest = archive_deletion(&plan);
        let mut blocks = latest.clone();
        let reason = match fault {
            0 => {
                blocks.latest_seq = None;
                mem::MemoryError::BlockSeqUnknown
            }
            1 => {
                blocks.missing_seqs.insert(blocks.latest_seq.unwrap().0);
                mem::MemoryError::BlockHistoryGap
            }
            2 => {
                blocks.missing_seqs.insert(5);
                mem::MemoryError::BlockHistoryGap
            }
            3 => {
                blocks.unknown_scope_fault = true;
                mem::MemoryError::UnknownScopeBlocked
            }
            _ => {
                blocks.faulted_scopes.insert(mem::ScopeMask::all());
                mem::MemoryError::ScopeFaultBlocked
            }
        };
        let mut ledger = mem::ObservationLedger::default();
        assert_eq!(
            mem::ingest_observation(&mut ledger, &replay_sample(&plan), &blocks, Some(at(54))),
            mem::IngestOutcome::Rejected(reason)
        );
        assert_eq!(ledger, mem::ObservationLedger::default());
        assert_eq!(
            mem::rebuild_index_from_records(&archive, &blocks, &scope(), Some(at(54))),
            Err(reason)
        );
        assert_eq!(
            mem::search_and_build_context(&archive, &context_request(&blocks)),
            Err(mem::ContextError::BlockInvalid(reason))
        );
        let mut cutover = plan.boundary(&blocks);
        let old = cursor(&plan.binding);
        cutover.kind = mem::BoundaryKind::ConsolidationPublish;
        cutover.durable_cursor = Some(old.clone());
        cutover.candidate_cursor = Some(old.clone());
        assert_eq!(
            mem::evaluate_boundary(&cutover),
            mem::BoundaryOutcome::DiscardedConsolidation {
                preserved_cursor: Some(old),
                reason,
            }
        );
        // 허용 자료만 남은 실제 후보도 전환 직전 연속성이 끊기면 폐기한다.
        let live = mem::search_and_build_context(&archive, &context_request(&latest)).unwrap();
        assert_eq!(
            live,
            mem::search_and_build_context(&archive[2..], &context_request(&latest)).unwrap()
        );
        let fresh = cursor(&live.lineage_binding);
        cutover.binding = live.lineage_binding;
        cutover.bound_revision = None;
        cutover.supplied_revision = None;
        cutover.durable_cursor = Some(fresh.clone());
        cutover.candidate_cursor = Some(fresh.clone());
        cutover.blocks = latest.clone();
        assert_eq!(
            mem::evaluate_boundary(&cutover),
            mem::BoundaryOutcome::Proceed {
                verified_block_seq: mem::BlockSeq(8),
            }
        );
        cutover.blocks = blocks.clone();
        assert_eq!(
            mem::evaluate_boundary(&cutover),
            mem::BoundaryOutcome::DiscardedConsolidation {
                preserved_cursor: Some(fresh),
                reason,
            }
        );
        // 삭제 제안 전에 보관한 주기와 대조한다. 별도 저장소의 보존은 비공개다.
        let mut recovered = Cycle::restore_synthetic(
            plan.cycle.checkpoint(),
            &witness,
            RESET.boot_id,
            &latest,
            running(),
        )
        .unwrap();
        assert_eq!(recovered.prepare(plan.spec), Ok(State::Cancelled));
        assert_eq!(recovered.used(), plan.cycle.used());
        assert!(matches!(
            Cycle::restore_synthetic(
                plan.cycle.checkpoint(),
                &witness,
                RESET.boot_id,
                &blocks,
                running()
            ),
            Err(Error::Unknown)
        ));
        assert_eq!(plan.cycle.used().observations, 2);
        assert_eq!(plan.cycle.reserved(), Budget::default());
        counts.push(u64::try_from(ledger.entries.len()).unwrap());
    }
    let plan = Plan::new();
    let latest = archive_deletion(&plan);
    let mut stale_request = context_request(&initial_blocks());
    stale_request.bound_block_seq = latest.latest_seq;
    assert_eq!(
        mem::search_and_build_context(&archive_records(&plan), &stale_request),
        Err(mem::ContextError::BlockInvalid(
            mem::MemoryError::BlockSeqRegressed
        ))
    );
    counts.push(plan.cycle.used().evaluations);
    counts
}

#[test]
fn lineage() {
    let orders = [8_u64; 10];
    let expected: &[(Slot, &[u64])] = &[
        (("X04", "A"), &[0, 0, 2, 2, 5, 0]),
        (("X04", "B"), &[1, 0, 5, 1, 2, 8, 1]),
        (("X04", "revision"), &[2, 7, 7]),
        (("X04", "orders"), &orders),
        (("X04", "start-fence"), &[2, 0, 4, 0]),
        (("X04", "restore"), &[1, 2, 0, 2]),
        (("X04", "retired-replay"), &[2, 2, 4, 3]),
        (("X05", "A"), &[0, 0, 2, 1, 2, 0]),
        (("X05", "B"), &[1, 0, 5, 1, 2, 8, 1]),
        (("X05", "revision"), &[2, 7, 7]),
        (("X05", "orders"), &orders),
        (("X05", "start-fence"), &[2, 0, 4, 0]),
        (("X05", "restore"), &[1, 2, 0, 2]),
        (("X05", "checkpoints"), CHECKPOINTS),
        (("X05", "latest"), LATEST),
        (("X05", "migration"), MIGRATION),
        (("X05", "cas"), CAS),
        (("X06", "A"), &[3, 1, 1, 1, 8, 4]),
        (("X06", "B"), &[0, 0, 0, 0, 0, 1]),
        (("X06", "checkpoints"), CHECKPOINTS),
        (("X06", "latest"), LATEST),
        (("X06", "migration"), MIGRATION),
        (("X06", "cas"), CAS),
    ];
    let result = verify_plan("moves::lineage", expected, |group| {
        group.run(("X04", "A"), || start_blocked(Edit::Correction));
        group.run(("X04", "B"), || copy_first(Edit::Correction));
        group.run(("X04", "revision"), revision_only);
        group.run(("X04", "orders"), || boundary_orders(Edit::Correction));
        group.run(("X04", "start-fence"), || {
            start_fence_orders(Edit::Correction)
        });
        group.run(("X04", "restore"), || restored_basis(Edit::Correction));
        group.run(("X04", "retired-replay"), retired_replay);
        group.run(("X05", "A"), || start_blocked(Edit::Deletion));
        group.run(("X05", "B"), || copy_first(Edit::Deletion));
        // 개정 대조는 정정 사례와 공유하며 삭제 실행을 추가로 입증하지 않는다.
        group.run(("X05", "revision"), revision_only);
        group.run(("X05", "orders"), || boundary_orders(Edit::Deletion));
        group.run(("X05", "start-fence"), || {
            start_fence_orders(Edit::Deletion)
        });
        group.run(("X05", "restore"), || restored_basis(Edit::Deletion));
        // 공용 이동 원장 행렬은 계획 키만 받아 삭제 인계와 별도로 실행한다.
        group.run(("X05", "checkpoints"), || {
            checkpoint_matrix(Plan::new().spec.key)
        });
        group.run(("X05", "latest"), || latest_matrix(Plan::new().spec.key));
        group.run(("X05", "migration"), || {
            migration_matrix(Plan::new().spec.key)
        });
        group.run(("X05", "cas"), || cas_matrix(Plan::new().spec.key));
        group.run(("X06", "A"), archive_current);
        group.run(("X06", "B"), archive_gap);
        // 같은 원장 행렬의 재사용이며 보관본 전환과 결합된 복구는 아니다.
        group.run(("X06", "checkpoints"), || {
            checkpoint_matrix(Plan::new().spec.key)
        });
        group.run(("X06", "latest"), || latest_matrix(Plan::new().spec.key));
        group.run(("X06", "migration"), || {
            migration_matrix(Plan::new().spec.key)
        });
        group.run(("X06", "cas"), || cas_matrix(Plan::new().spec.key));
    });
    assert_eq!(result, Ok(()));
}
