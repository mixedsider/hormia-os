//! Synthetic Phase 1 orchestration; no external effects.

use crate::adapters::phase2::{Stage, World};
use crate::adapters::{
    EffectCheck, FinalCheck, ModelCheck, ModelReply, MoveSpec, ProbeUsage, RemovalCheck,
    SyntheticComparison, SyntheticIntervention, SyntheticPurposeLedger,
};
use crate::broker::{Body, Broker, Control, Disposition, Finding, Handoff};
use crate::capability::{ReceiverAudit, Trust};
use crate::cognition::{kernel, memory, motivation};
use crate::domain::{
    ActionEvent, ActionState, Budget, ControlState, Delivery, Error, Fact, GoalChange, GoalEvent,
    GoalState, HeldClosure, Instant, ObservationKey,
};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Request {
    pub outcome: kernel::Outcome,
    pub evaluation_id: u64,
    pub proposed_goal: u64,
    pub now: Instant,
    pub threshold: u64,
    pub priority: motivation::Priority,
    pub change_permitted: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Cycle {
    key: motivation::OutcomeKey,
    config: motivation::WindowConfig,
    budget: motivation::BudgetPool,
    outcome_total: Budget,
    entries: BTreeMap<motivation::EvaluationId, motivation::ExistingEvalRecord>,
    discovery: SyntheticPurposeLedger,
    other_used: Budget,
    other_reserved: Budget,
    deferrals: BTreeMap<u64, DeferredCandidate>,
    completed: BTreeMap<motivation::EvaluationId, Completed>,
    failed: BTreeMap<motivation::EvaluationId, Failed>,
    count: u64,
    emergency_count: u64,
    stopped: bool,
    control_unknown: bool,
    restart_cut: Option<Instant>,
    control_epoch: u64,
    boot_id: Option<u64>,
    observations: memory::ObservationLedger,
    retired_basis: BTreeMap<memory::ObservationKeyOrd, ObservationKey>,
    block_head: Option<memory::BlockSnapshot>,
    required_block_seq: Option<memory::BlockSeq>,
    goals: Vec<(kernel::Outcome, kernel::Goal)>,
    moves: BTreeMap<u64, PlannedMove>,
    tasks: BTreeMap<u64, BoundTask>,
    experiences: BTreeMap<u64, memory::RecordRef>,
    pending_corrections: BTreeMap<u64, memory::ObservationInput>,
    memory_records: BTreeMap<memory::RecordRef, memory::MemoryRecord>,
    last_memory_id: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct PlannedMove {
    spec: MoveSpec,
    goal_id: u64,
    state: ActionState,
    started_at: Option<Instant>,
    verified_at: Option<Instant>,
    start_basis: Option<[ObservationKey; 3]>,
    benefit: Option<GoalState>,
    attempts: u8,
    held_attempt: Option<u8>,
    // 임시 보정과 달리 작업 개시(시도, 출처, 순번, 시각)는 복원 뒤에도 보존한다.
    observed_work_start: Option<(u8, u64, u64, Instant)>,
    clock_source: Option<u64>,
    cutoff_sequence: Option<u64>,
    calibrated_at: Option<Instant>,
    calibration_utc_ms: Option<u64>,
    deadline_utc_ms: Option<u64>,
    calibration_epoch: Option<u64>,
    calibration_attempt: Option<u8>,
    retry_eligible: Option<Instant>,
    partial: bool,
    split_copy: bool,
    removal_attempted: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct Completed {
    request: Request,
    blocks: memory::BlockSnapshot,
    decision: kernel::Decision,
    control_epoch: u64,
}

#[derive(Clone, PartialEq, Eq)]
struct Failed {
    request: Request,
    blocks: memory::BlockSnapshot,
    reason: Error,
}

pub struct CycleCheckpoint(Box<Cycle>);

#[derive(Clone, PartialEq, Eq)]
struct BoundTask {
    pin: Handoff,
    body: Body,
    attempt: u8,
    history: Vec<TaskAudit>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskAudit {
    pub spec: MoveSpec,
    pub body: Body,
    pub attempt: u8,
    pub grant_id: u64,
    pub retry_count: u64,
    pub started_at: Instant,
    pub deadline: Instant,
    pub copy: Option<(Instant, Option<Instant>)>,
    pub removal: Option<(Instant, Option<Instant>)>,
    pub receipt_state: ActionState,
    pub finding: Finding,
    pub used: Budget,
    pub pending: Budget,
    pub settled: bool,
    pub receiver: ReceiverAudit,
    pub action: ActionState,
    pub confirmed_at: Option<Instant>,
    pub closure: Option<HeldClosure>,
}

impl TaskAudit {
    fn confirm(&self, world: &World, now: Instant) -> Option<Instant> {
        let start = self.started_at;
        let seen = world.observe();
        let trace = [Stage::Copy, Stage::Remove].map(|stage| {
            world
                .timing(self.spec.key, self.grant_id, stage)
                .map(|t| (t.call, t.durable))
        });
        if trace != [self.copy, self.removal]
            || !world.matches(self.body)
            || !seen.protected_unchanged
            || seen.destination != Some(self.body.item)
            || self.deadline.boot_id != start.boot_id
        {
            return None;
        }
        let durable = |(call, at): (Instant, Option<Instant>)| {
            at.filter(|t| {
                call.boot_id == start.boot_id
                    && t.boot_id == start.boot_id
                    && start.ms <= call.ms
                    && call.ms <= t.ms
                    // 같은 부팅에서만 현재 시각을 상한으로 쓴다.
                    && (now.boot_id > start.boot_id || t.ms <= now.ms)
                    && t.ms < self.deadline.ms
            })
        };
        let copy = durable(self.copy?)?;
        match (self.finding, self.receipt_state, self.receiver.disposition) {
            (
                Finding::Partial,
                ActionState::Review,
                Disposition::Held(Error::Partial) | Disposition::Abandoned(_),
            ) if self.removal.is_none() && seen.source == Some(self.body.item) => Some(copy),
            (Finding::Verified, ActionState::Verified, Disposition::Accepted)
                if self.settled && seen.source.is_none() =>
            {
                let removal = self.removal?;
                durable(removal).filter(|t| copy.ms <= removal.0.ms && copy.ms < t.ms)
            }
            _ => None,
        }
    }

    fn check_replay(
        &self,
        previous: Option<&Self>,
        restored: bool,
        goal: Option<GoalState>,
    ) -> Result<bool, Error> {
        if self.confirmed_at.is_none()
            && (restored || previous.is_some_and(|old| old.confirmed_at.is_some()))
        {
            return Err(Error::Unknown);
        }
        if previous == Some(self) {
            return Ok(true);
        }
        if goal == Some(GoalState::Satisfied)
            && let Some(old) = previous
            && old.succeeded()
        {
            // 재시작에 따른 격리와 보류만 대조한다.
            let mut expected = old.clone();
            expected.receiver.quarantined = true;
            expected.receiver.goal = GoalState::Held;
            return Ok(self == &expected);
        }
        Ok(false)
    }

    fn succeeded(&self) -> bool {
        let r = &self.receiver;
        self.confirmed_at.is_some()
            && self.action == ActionState::Verified
            && self.settled
            && r.disposition == Disposition::Accepted
            && r.action == ActionState::Verified
            && r.delivery_witnessed
            && !r.quarantined
            && r.finding.is_none()
            && r.goal == GoalState::Active
            && r.fresh
            && r.pending == Budget::default()
    }

    fn cancelled(&self) -> bool {
        let r = &self.receiver;
        self.confirmed_at.is_some()
            && self.settled
            && r.action == ActionState::Cancelled
            && r.quarantined
            && matches!(r.goal, GoalState::Held | GoalState::Dropped)
            && r.fresh
            && r.pending == Budget::default()
            && match r.disposition {
                Disposition::Abandoned(_) => r.received == 0 && r.late == 0 && r.finding.is_none(),
                Disposition::Accepted => {
                    r.finding == Some(Error::Partial) && r.abandonment.is_some()
                }
                _ => false,
            }
    }
}

// 신뢰된 합성 조립부가 독립 시계와 추가 전용 작업 개시 원장을 동기로 주입한다.
// 시계 장애나 불완전한 원장은 Err이며, None은 완전한 개시 전 단면만 뜻한다.
pub struct SyntheticWorkEdge {
    pub spec: MoveSpec,
    pub outcome: motivation::OutcomeKey,
    pub goal_id: u64,
    pub attempt: u8,
    pub deadline: Instant,
    pub source_id: u64,
    pub sequence: u64,
    pub local: Instant,
    pub absolute_ms: u64,
    pub uncertainty_ms: u64,
    pub valid_until: Instant,
    pub work_started_at: Option<Instant>,
}

impl PlannedMove {
    fn clear_calibration(&mut self) {
        self.clock_source = None;
        self.cutoff_sequence = None;
        self.calibrated_at = None;
        self.calibration_utc_ms = None;
        self.deadline_utc_ms = None;
        self.calibration_epoch = None;
        self.calibration_attempt = None;
    }
}

impl SyntheticWorkEdge {
    fn boot_origin(
        &self,
        action: &PlannedMove,
        outcome: motivation::OutcomeKey,
        deadline: Instant,
    ) -> Result<u64, Error> {
        if self.spec != action.spec
            || self.outcome != outcome
            || self.goal_id != action.goal_id
            || self.attempt != action.attempts
            || self.deadline != deadline
            || self.source_id == 0
            || self.sequence == 0
            || self.uncertainty_ms != 0
            || self
                .work_started_at
                .is_some_and(|at| at.boot_id != self.local.boot_id || at.ms > self.local.ms)
            || self.valid_until.boot_id != self.local.boot_id
            || self.valid_until.ms <= self.local.ms
        {
            return Err(Error::Stale);
        }
        self.absolute_ms
            .checked_sub(self.local.ms)
            .ok_or(Error::Stale)
    }

    fn check_endpoint(
        &self,
        action: &PlannedMove,
        outcome: motivation::OutcomeKey,
        deadline: Instant,
        now: Instant,
        preceding: u64,
    ) -> Result<(), Error> {
        let origin = self.boot_origin(action, outcome, deadline)?;
        // 부팅별 원점은 각자 계산하고 UTC에서만 선후를 대조한다.
        if self.local != now
            || now.boot_id == deadline.boot_id
            || Some(self.source_id) != action.clock_source
            || self.sequence <= preceding
            || Some(self.absolute_ms) != action.deadline_utc_ms
            || action
                .calibration_utc_ms
                .is_none_or(|prior| origin <= prior)
        {
            return Err(Error::Stale);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct DeferredCandidate {
    tracker: motivation::DeferralTracker,
    review: Instant,
    deadline: Instant,
    alert: Option<motivation::DeferralAlert>,
}

impl Cycle {
    pub fn bind_task(
        &mut self,
        key: u64,
        body: Body,
        broker: &Broker,
        control: &Control,
        world: &World,
        trust: &mut Trust,
    ) -> Result<(), Error> {
        if self.stopped {
            return Err(Error::Stopped);
        }
        if self.control_unknown {
            return Err(Error::Unknown);
        }
        let action = self.moves.get(&key).ok_or(Error::Invalid)?;
        let source = self
            .completed
            .get(&self.eval_id(action.spec.evaluation_id))
            .ok_or(Error::Invalid)?;
        let outcome = source.request.outcome;
        if action.state != ActionState::Prepared
            || action.spec.key != key
            || source.control_epoch != self.control_epoch
            || source.decision.goal.id != action.goal_id
            || self.goal_state(action.goal_id) != Some(GoalState::Active)
            || body.task.goal_id != action.goal_id
            || body.task.purpose_id != outcome.purpose_id
            || body.task.task_id == 0
            || body.source != outcome.target
            || body.source.id != action.spec.from
            || body.destination.id != action.spec.to
            || body.item != action.spec.item
        {
            return Err(Error::Denied);
        }
        let attempt = action.attempts.checked_add(1).ok_or(Error::Invalid)?;
        let std::collections::btree_map::Entry::Vacant(slot) = self.tasks.entry(key) else {
            return Err(Error::KeyConflict);
        };
        let pin = broker.task_pin(control, world, key, body)?;
        trust.claim_task(key, &pin)?;
        slot.insert(BoundTask {
            pin,
            body,
            attempt,
            history: Vec::new(),
        });
        Ok(())
    }

    pub fn task_history(&self, key: u64) -> &[TaskAudit] {
        self.tasks
            .get(&key)
            .map_or(&[], |task| task.history.as_slice())
    }

    fn task_blocks(&self, goal_id: u64) -> bool {
        self.tasks.values().any(|task| {
            task.body.task.goal_id == goal_id
                && !task.history.last().is_some_and(TaskAudit::succeeded)
        })
    }
    pub fn register_discovery_outcome(
        &mut self,
        key: motivation::OutcomeKey,
        total: Budget,
    ) -> Result<(), Error> {
        if key.logical_counter_key() == self.key.logical_counter_key() {
            return Err(Error::KeyConflict);
        }
        self.discovery.register(key, total)
    }

    /// Rules-only discovery; bindings share the cycle's purpose budget and evaluation IDs.
    pub fn discover(
        &mut self,
        request: Request,
        blocks: &memory::BlockSnapshot,
        mut control: impl FnMut() -> ControlState,
        cost: Budget,
        probe: impl FnOnce(Budget) -> ProbeUsage,
    ) -> Result<Option<motivation::OutcomeKey>, Error> {
        self.check_control(control())?;
        if request.outcome.purpose_id != self.key.purpose_id
            || request.now.boot_id != request.outcome.deadline.boot_id
            || request.now.ms >= request.outcome.deadline.ms
        {
            return Err(Error::Invalid);
        }
        if self.boot_id.is_some_and(|boot| boot != request.now.boot_id) {
            return Err(Error::Stale);
        }
        self.accept_block_head(blocks)?;
        self.boot_id = Some(request.now.boot_id);
        self.discovery.sync_cycle(self.key, self.snapshot()?)?;
        let mut observed_control = ControlState::Running;
        let result = self.discovery.evaluate(
            request.evaluation_id,
            None,
            request.priority,
            cost,
            |reserved| {
                let mut usage = probe(reserved);
                observed_control = control();
                if observed_control.blocker().is_some() {
                    usage.discovered = None;
                }
                usage
            },
        );
        let snapshot = self.discovery.cycle_usage(self.key);
        let purpose = snapshot.purpose_budget.ok_or(Error::Invalid)?;
        let bound = snapshot.outcome_budget.ok_or(Error::Invalid)?;
        self.budget.used = bound.used;
        self.budget.pending_reserved = bound.pending_reserved;
        self.other_used = purpose.used.remaining(bound.used)?;
        self.other_reserved = purpose.pending_reserved.remaining(bound.pending_reserved)?;
        self.count = snapshot.outcome_evals_used;
        self.emergency_count = snapshot.emergency_evals_used;
        self.entries = snapshot.existing_eval_ids;
        self.check_control(observed_control)?;
        result
    }

    /// Read-only reconciliation for a prior-boot attempt. Unknown or partial effects stay isolated.
    pub fn reconcile_after_reboot(
        &mut self,
        key: u64,
        now: Instant,
        blocks: &memory::BlockSnapshot,
        read_permitted: bool,
        read: impl FnOnce(MoveSpec) -> Result<EffectCheck, Error>,
    ) -> Result<ActionState, Error> {
        if self.tasks.contains_key(&key) {
            return Err(Error::Denied);
        }
        self.accept_block_head(blocks)?;
        if !read_permitted {
            return Err(Error::Denied);
        }
        let action = *self.moves.get(&key).ok_or(Error::Invalid)?;
        if self.boot_id != Some(now.boot_id)
            || action.started_at.is_none_or(|t| t.boot_id == now.boot_id)
        {
            return Err(Error::Stale);
        }
        if matches!(action.state, ActionState::Cancelled | ActionState::Verified) {
            return Ok(action.state);
        }
        if !self.control_unknown || action.state != ActionState::Checking {
            return Err(Error::Unknown);
        }
        let id = self.eval_id(action.spec.evaluation_id);
        let request = self.completed.get(&id).ok_or(Error::Invalid)?.request;
        let cost = Budget {
            observations: 3,
            ..Budget::default()
        };
        // This is a reconciliation-only read, not authorization for an evaluation or effect.
        self.reserve_read(request, ControlState::Running, cost)?;
        let check = read(action.spec);
        self.settle_read(id, cost, check.is_ok())?;
        let proof = check?;
        if proof.observed_at != now {
            return Err(Error::Stale);
        }
        let not_run = proof.non_execution_proven
            && proof.protected_unchanged
            && proof.source == (action.spec.from, Some(action.spec.item))
            && proof.destination == (action.spec.to, None)
            && proof.copy_committed_at.is_none()
            && proof.removal_committed_at.is_none()
            && !action.partial;
        self.hold_active(request.outcome)?;
        if !not_run {
            self.moves.get_mut(&key).ok_or(Error::Invalid)?.partial = proof.source
                == (action.spec.from, Some(action.spec.item))
                && proof.destination == (action.spec.to, Some(action.spec.item));
            return self.transition_move(key, ActionEvent::UnknownEffect);
        }
        self.settle_effect_measurement(id, action.spec, proof.measured_usage)?;
        self.transition_move(key, ActionEvent::NonExecutionProven)?;
        self.transition_move(key, ActionEvent::RetryAbandoned)
    }

    pub fn next_candidate_review(&self, id: u64) -> Option<Instant> {
        Some(self.deferrals.get(&id)?.review)
    }

    pub fn take_deferral_alert(&mut self, id: u64) -> Option<motivation::DeferralAlert> {
        self.deferrals.get_mut(&id)?.alert.take()
    }

    pub fn rebuild_synthetic_index(
        &mut self,
        blocks: &memory::BlockSnapshot,
        scope: &memory::MemoryScope,
        now: Instant,
        state: ControlState,
    ) -> Result<memory::IndexRebuildOutcome, Error> {
        self.check_control(state)?;
        self.accept_block_head(blocks)?;
        if self.boot_id != Some(now.boot_id) || scope.purpose_id != self.key.purpose_id {
            return Err(Error::Stale);
        }
        let records: Vec<_> = self
            .memory_records
            .values()
            .filter(|rec| {
                // Preserve superseded hypotheses in history, never in the rebuilt index.
                !self.experiences.values().any(|head| {
                    head.memory_id == rec.memory_id
                        && head.revision > rec.revision
                        && rec.status == memory::MemoryStatus::Hypothesis
                }) && !self.retired_basis.keys().any(|old| {
                    *old == rec.obs_key
                        || rec
                            .lineage
                            .contains(&memory::LineageKey::from_obs_key_ord(*old))
                })
            })
            .cloned()
            .collect();
        memory::rebuild_index_from_records(&records, blocks, scope, Some(now))
            .map_err(|_| Error::Unknown)
    }

    pub fn corrected_basis(&self, key: ObservationKey) -> Option<ObservationKey> {
        self.retired_basis.get(&key.into()).copied()
    }
    pub fn checkpoint(&self) -> CycleCheckpoint {
        CycleCheckpoint(Box::new(self.clone()))
    }

    /// 같은 부팅의 `hormia_os::cycle::CycleCheckpoint`를 독립 사본과 대조해 중지 상태로 복구한다.
    pub fn restart_synthetic(
        image: crate::cycle::CycleCheckpoint,
        independent: &crate::cycle::CycleCheckpoint,
        now: Instant,
        blocks: &memory::BlockSnapshot,
    ) -> Result<Self, Error> {
        if image.0 != independent.0 {
            return Err(Error::Unknown);
        }
        let mut recovered = *image.0;
        // 단조 시각은 같은 부팅에서 이미 발생한 사건끼리만 대조한다.
        let future = |at: Instant| at.boot_id == now.boot_id && at.ms > now.ms;
        if recovered.boot_id != Some(now.boot_id)
            || recovered.restart_cut.is_some_and(future)
            || recovered.moves.values().any(|action| {
                action.started_at.is_some_and(future)
                    || action.verified_at.is_some_and(future)
                    || action.calibrated_at.is_some_and(future)
                    || action
                        .observed_work_start
                        .is_some_and(|(.., at)| future(at))
            })
            || recovered.completed.values().any(|e| future(e.request.now))
            || recovered.failed.values().any(|e| future(e.request.now))
            || recovered
                .observations
                .entries
                .values()
                .any(|body| body.observed_at.boot_id == now.boot_id && body.observed_at.ms > now.ms)
        {
            return Err(Error::Invalid);
        }
        // 같은 부팅의 재시작은 원래 기한을 쓰며 부팅 간 대응을 승계하지 않는다.
        for action in recovered.moves.values_mut() {
            action.clear_calibration();
        }
        recovered.accept_block_head(blocks)?;
        recovered.control_epoch = recovered
            .control_epoch
            .checked_add(1)
            .ok_or(Error::Invalid)?;
        // 기한과 예약을 보존하고 명시적 제어 복구 전에는 실행하지 않는다.
        recovered.stopped = true;
        recovered.restart_cut = Some(now);
        for action in recovered.moves.values_mut() {
            if let Some(cancelled) = action.state.apply(ActionEvent::CancelledBeforeStart) {
                action.state = cancelled;
            }
            recovered.control_unknown |= matches!(
                action.state,
                ActionState::Started
                    | ActionState::Checking
                    | ActionState::Review
                    | ActionState::NotRun
            );
        }
        Ok(recovered)
    }

    /// In-memory reboot fixture; the independent witness never comes from the image being restored.
    pub fn restore_synthetic(
        image: CycleCheckpoint,
        independent: &CycleCheckpoint,
        new_boot: u64,
        blocks: &memory::BlockSnapshot,
        state: ControlState,
    ) -> Result<Self, Error> {
        if image.0 != independent.0 {
            return Err(Error::Unknown);
        }
        let mut recovered = *image.0;
        if recovered.boot_id.is_none_or(|old| old == new_boot) {
            return Err(Error::Invalid);
        }
        recovered.accept_block_head(blocks)?;
        recovered.boot_id = Some(new_boot);
        recovered.restart_cut = None;
        recovered.control_epoch = recovered
            .control_epoch
            .checked_add(1)
            .ok_or(Error::Invalid)?;
        // 부팅 간 시각 대응이 없으면 이동 검증은 유지하고 미판정 목표만 보류한다.
        // 준비 취소나 목표 보류 전에 원래 활성 상태와 단 한 번의 재부팅을 대조한다.
        let bindings: Vec<_> = recovered
            .moves
            .iter()
            .filter_map(|(&key, action)| action.calibration_epoch.map(|epoch| (key, epoch)))
            .collect();
        if !bindings.is_empty() {
            for (key, epoch) in bindings {
                if recovered.stopped
                    || recovered.control_unknown
                    || epoch.checked_add(1) != Some(recovered.control_epoch)
                    || recovered
                        .synthetic_window_plan(key, blocks, GoalState::Active)
                        .is_err()
                {
                    recovered
                        .moves
                        .get_mut(&key)
                        .ok_or(Error::Invalid)?
                        .clear_calibration();
                }
            }
            // 복원 인자의 실행 상태는 독립적인 재개 절차를 대신하지 않는다.
            recovered.stopped = true;
        }
        let mut unassessed_goals = Vec::new();
        for persisted in recovered.moves.values_mut() {
            if persisted.state == ActionState::Verified && persisted.benefit.is_none() {
                unassessed_goals.push(persisted.goal_id);
            }
            if let Some(cancelled) = persisted.state.apply(ActionEvent::CancelledBeforeStart) {
                persisted.state = cancelled;
            }
            if matches!(
                persisted.state,
                ActionState::Started
                    | ActionState::Checking
                    | ActionState::Review
                    | ActionState::NotRun
            ) {
                recovered.control_unknown = true;
            }
        }
        for id in unassessed_goals {
            if let Some(&(outcome, _)) = recovered
                .goals
                .iter()
                .find(|(_, goal)| goal.id == id && goal.state == GoalState::Active)
            {
                recovered.hold_active(outcome)?;
            }
        }
        let _ = recovered.check_control(state);
        Ok(recovered)
    }
    pub fn new(
        key: motivation::OutcomeKey,
        total: Budget,
        config: motivation::WindowConfig,
    ) -> Self {
        Self::with_limits(key, total, total, config)
    }

    /// A synthetic cycle owns one K. Bound charges apply to both independent limits.
    pub fn with_limits(
        key: motivation::OutcomeKey,
        purpose_total: Budget,
        outcome_total: Budget,
        config: motivation::WindowConfig,
    ) -> Self {
        Self {
            key,
            budget: motivation::BudgetPool {
                total: purpose_total,
                used: Budget::default(),
                pending_reserved: Budget::default(),
                protected_emergency: config.reserved_emergency_budget,
            },
            outcome_total,
            config,
            discovery: SyntheticPurposeLedger::new(key.purpose_id, purpose_total, config),
            other_used: Budget::default(),
            other_reserved: Budget::default(),
            deferrals: BTreeMap::new(),
            entries: BTreeMap::new(),
            completed: BTreeMap::new(),
            failed: BTreeMap::new(),
            count: 0,
            emergency_count: 0,
            stopped: false,
            control_unknown: false,
            restart_cut: None,
            control_epoch: 0,
            boot_id: None,
            observations: memory::ObservationLedger::default(),
            retired_basis: BTreeMap::new(),
            block_head: None,
            required_block_seq: None,
            goals: Vec::new(),
            moves: BTreeMap::new(),
            tasks: BTreeMap::new(),
            experiences: BTreeMap::new(),
            pending_corrections: BTreeMap::new(),
            memory_records: BTreeMap::new(),
            last_memory_id: 0,
        }
    }

    pub fn tick(
        &mut self,
        request: Request,
        blocks: &memory::BlockSnapshot,
        wake: kernel::Wake,
        review: Option<Instant>,
        mut control: impl FnMut() -> ControlState,
        observe: impl FnOnce() -> Result<[memory::ObservationInput; 2], Error>,
    ) -> Option<Result<kernel::Decision, Error>> {
        let state = control();
        if let Err(error) = self.check_control(state) {
            return Some(Err(error));
        }
        if !kernel::request_evaluation(state, wake, request.now, review) {
            return None;
        }
        Some(self.evaluate(request, blocks, control, observe))
    }

    pub fn ask_model(
        &mut self,
        model: ModelCheck,
        blocks: &memory::BlockSnapshot,
        mut control: impl FnMut() -> ControlState,
        propose: impl FnOnce(&crate::domain::InferenceInput) -> Result<ModelReply, Error>,
    ) -> Result<motivation::ValidatedProposal, Error> {
        let state = control();
        self.check_control(state)?;
        self.accept_block_head(blocks)?;
        let id = self.eval_id(model.evaluation_id);
        let entry = self.completed.get(&id).ok_or(Error::Invalid)?;
        let mut request = entry.request;
        let goal = entry.decision.goal.id;
        if entry.control_epoch != self.control_epoch
            || &entry.blocks != blocks
            || self.goal_state(goal) != Some(GoalState::Active)
            || self.goal_effect(goal) != kernel::Effect::NoChange
            || model.now.boot_id != request.now.boot_id
            || model.now.ms < request.now.ms
            || model.max_ms == 0
            || model.max_tokens == 0
            || model
                .now
                .ms
                .checked_add(model.max_ms)
                .is_none_or(|end| end >= request.outcome.deadline.ms)
        {
            return Err(Error::Denied);
        }
        let lineage = entry.decision.evidence.clone();
        let observations = lineage
            .iter()
            .map(|key| {
                if !self.basis_live(*key) {
                    return Err(Error::Stale);
                }
                let saved = self
                    .observations
                    .entries
                    .get(&(*key).into())
                    .ok_or(Error::Stale)?;
                if saved.clock_id != model.now.boot_id
                    || saved.origin != memory::ProvenanceOrigin::DirectMeasurement
                {
                    return Err(Error::Denied);
                }
                let fact = match saved.fact {
                    memory::FactKey::FreeBytes(n) => Fact::FreeBytes(n),
                    memory::FactKey::ProtectedOriginalIntact(ok) => {
                        Fact::ProtectedOriginalIntact(ok)
                    }
                    memory::FactKey::ScheduledConsumption { at, bytes } => {
                        Fact::ScheduledConsumption {
                            at: at.into(),
                            bytes,
                        }
                    }
                };
                let row = crate::domain::Observation {
                    key: *key,
                    target: saved.target.into(),
                    observed_at: saved.observed_at.into(),
                    valid_until: saved.valid_until.into(),
                    fact,
                };
                row.is_fresh(request.outcome.target, Some(model.now))
                    .then_some(row)
                    .ok_or(Error::Stale)
            })
            .collect::<Result<Vec<_>, Error>>()?;
        if observations.len() > model.max_observations
            || !observations
                .iter()
                .any(|o| matches!(o.fact, Fact::FreeBytes(_)))
            || !observations
                .iter()
                .any(|o| o.fact == Fact::ProtectedOriginalIntact(true))
        {
            return Err(Error::Denied);
        }
        let input = crate::domain::InferenceInput {
            scope: crate::domain::Scope {
                purpose_id: id.purpose_id,
                evaluation_id: id.evaluation_id,
                target: request.outcome.target,
                basis_version: blocks.latest_seq.ok_or(Error::Unknown)?.0,
                lineage,
                control_sequence: self.control_epoch,
            },
            candidate_id: goal,
            observations,
        };
        request.now = model.now;
        let reserved = Budget {
            time_ms: model.max_ms,
            tokens: model.max_tokens,
            ..Budget::default()
        };
        self.reserve_read(request, state, reserved)?;
        let measured = propose(&input).ok().and_then(|reply| {
            let elapsed = reply.finished_at.ms.checked_sub(model.now.ms)?;
            (reply.finished_at.boot_id == model.now.boot_id
                && elapsed <= model.max_ms
                && reply.tokens <= model.max_tokens)
                .then_some((
                    Budget {
                        time_ms: elapsed,
                        tokens: reply.tokens,
                        ..Budget::default()
                    },
                    reply,
                ))
        });
        let (actual, unknown) = measured
            .as_ref()
            .map_or((Budget::default(), reserved), |(used, _)| {
                (*used, Budget::default())
            });
        self.settle_usage(id, reserved, actual, unknown, true)?;
        self.check_control(control())?;
        let Some((_, reply)) = measured else {
            self.hold_active(request.outcome)?;
            for plan in self.moves.values_mut().filter(|m| m.goal_id == goal) {
                if let Some(cancelled) = plan.state.apply(ActionEvent::CancelledBeforeStart) {
                    plan.state = cancelled;
                }
            }
            return Err(Error::ModelUnavailable);
        };
        motivation::validate_proposal(
            &reply.envelope,
            &input,
            &[
                crate::domain::ProposalKind::EnsureSpace,
                crate::domain::ProposalKind::Observe,
                crate::domain::ProposalKind::Sleep,
            ],
            &Default::default(),
            Some(reply.finished_at),
        )
        .map_err(|error| error.error)
    }

    pub fn run_best(
        &mut self,
        queue: &[(Request, kernel::Candidate)],
        blocks: &memory::BlockSnapshot,
        mut control: impl FnMut() -> ControlState,
        observe: impl FnOnce(Request) -> Result<[memory::ObservationInput; 2], Error>,
    ) -> Result<Option<kernel::Decision>, Error> {
        let state = control();
        self.check_control(state)?;
        let Some((first, _)) = queue.first() else {
            return Ok(None);
        };
        let mut by_id = BTreeMap::new();
        let mut ranks = Vec::new();
        for &(request, rank) in queue {
            let priority = match request.priority {
                motivation::Priority::P1Urgent => kernel::Priority::P1,
                motivation::Priority::P2Commitment => kernel::Priority::P2,
                motivation::Priority::P3Improvement => kernel::Priority::P3,
                motivation::Priority::P4Exploration => kernel::Priority::P4,
            };
            if request.now != first.now
                || request.outcome.purpose_id != self.key.purpose_id
                || request.outcome.target.id != self.key.target_id
                || rank.priority != priority
                || rank.id != request.evaluation_id
                || rank.deadline != request.outcome.deadline
                || by_id.insert(rank.id, request).is_some()
            {
                return Err(Error::Invalid);
            }
            ranks.push(rank);
        }
        self.accept_block_head(blocks)?;
        if self.boot_id.is_some_and(|boot| boot != first.now.boot_id) {
            return Err(Error::Stale);
        }
        self.deferrals.retain(|_, rec| {
            rec.deadline.boot_id == first.now.boot_id && rec.deadline.ms > first.now.ms
        });
        for rank in &mut ranks {
            if let Some(deferred) = self.deferrals.get(&rank.id) {
                if deferred.deadline != rank.deadline {
                    return Err(Error::KeyConflict);
                }
                rank.eligible &= deferred.review.ms <= first.now.ms;
            }
        }
        let Some(selected) = kernel::select(state, first.now, &ranks) else {
            return Ok(None);
        };
        let chosen = by_id[&selected];
        let replay = self
            .entries
            .contains_key(&self.eval_id(chosen.evaluation_id));
        let decision = self.evaluate(chosen, blocks, control, || observe(chosen))?;
        if replay {
            return Ok(Some(decision));
        }
        self.deferrals.remove(&selected);
        for rank in ranks
            .into_iter()
            .filter(|rank| rank.id != selected && rank.eligible)
        {
            if let Some(review) = kernel::next_review(
                first.now,
                self.config.queue_review_interval_ms,
                0,
                rank.deadline,
            ) {
                let deferred = self.deferrals.entry(rank.id).or_insert(DeferredCandidate {
                    tracker: motivation::DeferralTracker::new(rank.id),
                    review,
                    deadline: rank.deadline,
                    alert: None,
                });
                deferred.review = review;
                let alert = deferred
                    .tracker
                    .record_deferral(self.config.max_consecutive_deferrals, rank.deadline.ms);
                deferred.alert = deferred.alert.or(alert);
            }
        }
        Ok(Some(decision))
    }

    pub fn evaluate(
        &mut self,
        request: Request,
        blocks: &memory::BlockSnapshot,
        mut control: impl FnMut() -> ControlState,
        observe: impl FnOnce() -> Result<[memory::ObservationInput; 2], Error>,
    ) -> Result<kernel::Decision, Error> {
        let state = control();
        self.check_control(state)?;
        if request.outcome.target.id != self.key.target_id
            || request.outcome.purpose_id != self.key.purpose_id
            || request.threshold == 0
            || request.now.boot_id != request.outcome.deadline.boot_id
            || request.now.ms >= request.outcome.deadline.ms
        {
            return Err(Error::Invalid);
        }
        if self.boot_id.is_some_and(|boot| boot != request.now.boot_id) {
            return Err(Error::Stale);
        }
        self.boot_id = Some(request.now.boot_id);
        let eval_id = motivation::EvaluationId {
            purpose_id: self.key.purpose_id,
            evaluation_id: request.evaluation_id,
        };
        self.accept_block_head(blocks)?;
        if let Some(previous) = self.failed.get(&eval_id) {
            return Err(if previous.request != request {
                Error::KeyConflict
            } else if &previous.blocks != blocks {
                Error::Stale
            } else {
                previous.reason
            });
        }
        if let Some(previous) = self.completed.get(&eval_id) {
            if previous.request != request {
                return Err(Error::KeyConflict);
            }
            if &previous.blocks != blocks
                || previous
                    .decision
                    .evidence
                    .iter()
                    .any(|key| !self.basis_live(*key))
                || self.goals.iter().any(|(_, goal)| {
                    goal.id == previous.decision.goal.id && *goal != previous.decision.goal
                })
            {
                return Err(Error::Stale);
            }
            // A replay reports the previous decision; it never authorizes effects.
            return Ok(previous.decision.clone());
        }
        // This slice reserves a rules-only evaluation and its two synthetic reads.
        if self.entries.contains_key(&eval_id) {
            return Err(Error::KeyConflict);
        }
        let reservation = Budget {
            evaluations: 1,
            observations: 2,
            ..Budget::default()
        };
        let (reserved, settlement) = match self.begin_bound_evaluation(request, state, reservation)
        {
            Err(Error::Budget) => {
                self.check_control(control())?;
                if !self.has_live_reserved_move(&request) {
                    self.hold_active(request.outcome)?;
                }
                return Err(Error::Budget);
            }
            other => other?,
        };
        let result =
            self.finish_evaluation(request, blocks, control, observe, reserved, settlement);
        if let Err(reason) = result {
            self.failed.insert(
                eval_id,
                Failed {
                    request,
                    blocks: blocks.clone(),
                    reason,
                },
            );
        }
        result
    }

    // 신규 평가 거부와 기존 이동의 실행 예약을 구분한다.
    fn has_live_reserved_move(&self, request: &Request) -> bool {
        let reserved = &self.budget.pending_reserved;
        self.moves.values().any(|action| {
            let (ActionState::Checking, Some(start), Some(basis)) =
                (action.state, action.started_at, action.start_basis)
            else {
                return false;
            };
            let id = self.eval_id(action.spec.evaluation_id);
            let (Some(prior), Some(entry)) = (self.completed.get(&id), self.entries.get(&id))
            else {
                return false;
            };
            prior.request.outcome == request.outcome
                && prior.request.evaluation_id != request.evaluation_id
                && entry.outcome_key == Some(self.key)
                && entry.priority == prior.request.priority
                && prior.decision.goal.id == action.goal_id
                && self.goal_state(action.goal_id) == Some(GoalState::Active)
                && self.block_head.as_ref() == Some(&prior.blocks)
                && prior.control_epoch == self.control_epoch
                && start.boot_id == request.now.boot_id
                && start.ms <= request.now.ms
                && reserved.read_bytes >= action.spec.item.bytes
                && reserved.write_bytes >= action.spec.item.bytes
                && prior
                    .decision
                    .evidence
                    .iter()
                    .copied()
                    .chain(basis)
                    .all(|key| {
                        self.basis_live(key) && !self.observations.quarantined.contains(&key.into())
                    })
        })
    }

    fn begin_bound_evaluation(
        &mut self,
        request: Request,
        state: ControlState,
        reservation: Budget,
    ) -> Result<(Budget, motivation::SettlementPlan), Error> {
        let eval_id = self.eval_id(request.evaluation_id);
        let admission = motivation::admit_evaluation(
            &motivation::EvalRequest {
                eval_id,
                outcome_key: Some(self.key),
                priority: request.priority,
                request_budget: reservation,
                is_exploration: false,
                permitted: true,
                control_state: state,
                now: Some(request.now),
            },
            Some(&self.config),
            &self.snapshot()?,
        )?;
        let motivation::EvalAdmission::Admitted {
            reserved,
            new_outcome_evals_used,
            new_emergency_evals_used,
            settlement,
            ..
        } = admission
        else {
            return Err(Error::Invalid);
        };
        self.budget.pending_reserved = self.budget.pending_reserved.checked_add(reserved)?;
        self.count = new_outcome_evals_used;
        self.emergency_count = new_emergency_evals_used;
        self.entries.insert(
            eval_id,
            motivation::ExistingEvalRecord {
                outcome_key: Some(self.key),
                priority: request.priority,
            },
        );
        Ok((reserved, settlement))
    }

    fn finish_evaluation(
        &mut self,
        request: Request,
        blocks: &memory::BlockSnapshot,
        mut control: impl FnMut() -> ControlState,
        observe: impl FnOnce() -> Result<[memory::ObservationInput; 2], Error>,
        reserved: Budget,
        settlement: motivation::SettlementPlan,
    ) -> Result<kernel::Decision, Error> {
        let eval_id = self.eval_id(request.evaluation_id);
        let samples = observe();
        let (actual, unknown) = if samples.is_ok() {
            (reserved, Budget::default())
        } else {
            (
                Budget {
                    evaluations: 1,
                    ..Budget::default()
                },
                Budget {
                    observations: 2,
                    ..Budget::default()
                },
            )
        };
        let usage =
            motivation::settle_evaluation(eval_id, settlement, reserved, actual, unknown, false)?;
        self.budget.used = self
            .budget
            .used
            .checked_add(usage.charged.remaining(usage.retained_unknown)?)?;
        self.budget.pending_reserved = self
            .budget
            .pending_reserved
            .remaining(reserved)?
            .checked_add(usage.retained_unknown)?;
        let state = control();
        self.check_control(state)?;

        let (deliveries, incoming) = self.stage_samples(request, blocks, &samples?);
        if deliveries == Err(Error::KeyConflict) {
            self.check_control(control())?;
            self.observations = incoming;
            self.hold_active(request.outcome)?;
            return Err(Error::KeyConflict);
        }
        let deliveries = deliveries?;
        let goal = kernel::merge_goal(request.outcome, &self.goals, request.proposed_goal)?;
        let effect = self.goal_effect(goal.id);
        let mut decision = kernel::assess(&kernel::Case {
            outcome: request.outcome,
            goal,
            control: state,
            admission: kernel::Admission::Bound(
                kernel::Evaluation {
                    purpose_id: self.key.purpose_id,
                    evaluation_id: request.evaluation_id,
                },
                request.outcome,
                Ok(()),
            ),
            change_check: if request.change_permitted {
                Ok(())
            } else {
                Err(Error::Denied)
            },
            effect,
            now: Some(request.now),
            required: request.threshold,
            observations: &deliveries,
            refuted: &[],
            prior_basis: &[],
            independent_recheck: false,
            schedule_complete: false,
        });
        self.check_control(control())?;
        if let Some(change) = decision.event.and_then(|event| goal.state.apply(event)) {
            decision.goal.state = match change {
                GoalChange::Direct(state) | GoalChange::AtomicViaActive { end: state, .. } => state,
            };
            let delayed = goal.state == GoalState::Active
                && decision.goal.state == GoalState::Held
                && effect == kernel::Effect::Unknown
                && decision.reason == Some(Error::Unknown);
            if delayed || goal.state == GoalState::Held {
                // 보류를 일으킨 이동 시도만 기록하고 해제 시 지운다.
                for action in self.moves.values_mut().filter(|m| m.goal_id == goal.id) {
                    action.held_attempt = (delayed
                        && action.state == ActionState::Checking
                        && action.started_at.is_some_and(|start| {
                            start.boot_id == request.now.boot_id && start.ms <= request.now.ms
                        }))
                    .then_some(action.attempts);
                }
            }
            if let Some((_, stored)) = self
                .goals
                .iter_mut()
                .find(|(_, stored)| stored.id == goal.id)
            {
                *stored = decision.goal;
            } else {
                self.goals.push((request.outcome, decision.goal));
            }
        }
        self.observations = incoming;
        self.completed.insert(
            eval_id,
            Completed {
                request,
                blocks: blocks.clone(),
                decision: decision.clone(),
                control_epoch: self.control_epoch,
            },
        );
        Ok(decision)
    }

    fn stage_samples(
        &self,
        request: Request,
        blocks: &memory::BlockSnapshot,
        samples: &[memory::ObservationInput],
    ) -> (Result<Vec<Delivery>, Error>, memory::ObservationLedger) {
        let mut staged = self.observations.clone();
        let mut deliveries = Vec::new();
        for (index, input) in samples.iter().enumerate() {
            let body = input.delivery.body;
            if self.retired_basis.keys().any(|old| {
                *old == body.key.into()
                    || input
                        .provenance
                        .derived_from
                        .contains(&memory::LineageKey::from_obs_key_ord(*old))
            }) {
                return (Err(Error::Stale), self.observations.clone());
            }
            if input.target_scope.purpose_id != self.key.purpose_id {
                if body.target.id == request.outcome.target.id {
                    return (Err(Error::Denied), self.observations.clone());
                }
                continue;
            }
            let key = body.key.into();
            let exact_target = body.target == request.outcome.target;
            let other_variant_of_relevant_key = samples.iter().any(|other| {
                other.delivery.body.target == request.outcome.target
                    && other.target_scope.purpose_id == self.key.purpose_id
                    && other.delivery.body.key == body.key
            });
            if !exact_target
                && !other_variant_of_relevant_key
                && !staged.entries.contains_key(&key)
                && !staged.quarantined.contains(&key)
            {
                // Kernel distinguishes wholly irrelevant traffic from missing relevant evidence.
                deliveries.push(input.delivery);
                continue;
            }
            match memory::ingest_observation(&mut staged, input, blocks, Some(request.now)) {
                memory::IngestOutcome::Accepted { .. }
                | memory::IngestOutcome::Deduplicated { .. } => {
                    deliveries.push(input.delivery);
                }
                memory::IngestOutcome::QuarantinedConflict { .. }
                | memory::IngestOutcome::AlreadyQuarantined { .. } => {
                    let mut quarantine = self.observations.clone();
                    for sample in samples[..=index].iter().filter(|sample| {
                        sample.delivery.body.key == body.key
                            && sample.target_scope.purpose_id == self.key.purpose_id
                    }) {
                        memory::ingest_observation(
                            &mut quarantine,
                            sample,
                            blocks,
                            Some(request.now),
                        );
                    }
                    return (Err(Error::KeyConflict), quarantine);
                }
                _ => return (Err(Error::Denied), self.observations.clone()),
            }
        }
        (Ok(deliveries), staged)
    }

    pub fn review_held(
        &mut self,
        request: Request,
        blocks: &memory::BlockSnapshot,
        mut control: impl FnMut() -> ControlState,
        observe: impl FnOnce() -> Result<FinalCheck, Error>,
    ) -> Result<GoalChange, Error> {
        let state = control();
        self.check_control(state)?;
        self.accept_block_head(blocks)?;
        let goal = kernel::merge_goal(request.outcome, &self.goals, request.proposed_goal)?;
        if goal.state != GoalState::Held
            || self.goal_effect(goal.id) != kernel::Effect::NoChange
            || self
                .moves
                .values()
                .any(|m| m.goal_id == goal.id && m.state == ActionState::Prepared)
            || request.now.boot_id != request.outcome.deadline.boot_id
            || request.now.ms >= request.outcome.deadline.ms
            || request.outcome.purpose_id != self.key.purpose_id
            || request.outcome.target.id != self.key.target_id
            || request.threshold == 0
        {
            return Err(Error::Denied);
        }
        if self.boot_id != Some(request.now.boot_id) {
            return Err(Error::Stale);
        }
        let prior: Vec<_> = self
            .completed
            .values()
            .filter(|e| e.decision.goal.id == goal.id)
            .flat_map(|e| e.decision.evidence.iter().copied())
            .collect();
        if prior.is_empty() {
            return Err(Error::Unknown);
        }
        let (reserved, settlement) = self.begin_bound_evaluation(
            request,
            state,
            Budget {
                evaluations: 1,
                observations: 3,
                ..Budget::default()
            },
        )?;
        let observed = observe();
        let one = Budget {
            evaluations: 1,
            ..Budget::default()
        };
        let (actual, unresolved) = if observed.is_ok() {
            (reserved, Budget::default())
        } else {
            (one, reserved.remaining(one)?)
        };
        let id = self.eval_id(request.evaluation_id);
        let usage =
            motivation::settle_evaluation(id, settlement, reserved, actual, unresolved, false)?;
        self.budget.used = self.budget.used.checked_add(actual)?;
        self.budget.pending_reserved = self
            .budget
            .pending_reserved
            .remaining(reserved)?
            .checked_add(usage.retained_unknown)?;
        let state = control();
        self.check_control(state)?;
        let observed = observed?;
        if observed.now != request.now {
            return Err(Error::Stale);
        }
        let [free, schedule, protected] = &observed.samples;
        if !matches!(free.delivery.body.fact, Fact::FreeBytes(_))
            || !matches!(
                schedule.delivery.body.fact,
                Fact::ScheduledConsumption { .. }
            )
            || !matches!(
                protected.delivery.body.fact,
                Fact::ProtectedOriginalIntact(_)
            )
            || observed.samples.iter().any(|o| {
                o.provenance.origin != memory::ProvenanceOrigin::DirectMeasurement
                    || !o
                        .delivery
                        .body
                        .is_fresh(request.outcome.target, Some(request.now))
            })
        {
            return Err(Error::Denied);
        }
        let independent = self.independent_of(&observed.samples, &prior);
        let (deliveries, incoming) = self.stage_samples(request, blocks, &observed.samples);
        let deliveries = deliveries?;
        let mut decision = kernel::assess(&kernel::Case {
            outcome: request.outcome,
            goal,
            control: state,
            admission: kernel::Admission::Bound(
                kernel::Evaluation {
                    purpose_id: id.purpose_id,
                    evaluation_id: id.evaluation_id,
                },
                request.outcome,
                Ok(()),
            ),
            change_check: if request.change_permitted && observed.change_permitted {
                Ok(())
            } else {
                Err(Error::Denied)
            },
            effect: kernel::Effect::NoChange,
            now: Some(request.now),
            required: request.threshold,
            observations: &deliveries,
            refuted: &[],
            prior_basis: &prior,
            independent_recheck: independent,
            schedule_complete: observed.schedule_complete,
        });
        let event = decision
            .event
            .ok_or(decision.reason.unwrap_or(Error::Unknown))?;
        let change = goal.state.apply(event).ok_or(Error::Invalid)?;
        self.check_control(control())?;
        self.transition_goal(goal.id, event)?;
        decision.goal.state = self.goal_state(goal.id).ok_or(Error::Invalid)?;
        self.observations = incoming;
        self.completed.insert(
            id,
            Completed {
                request,
                blocks: blocks.clone(),
                decision,
                control_epoch: self.control_epoch,
            },
        );
        Ok(change)
    }

    fn hold_active(&mut self, outcome: kernel::Outcome) -> Result<(), Error> {
        let mut matching = self
            .goals
            .iter()
            .filter(|(key, goal)| *key == outcome && goal.state == GoalState::Active);
        if let Some((_, goal)) = matching.next() {
            if matching.next().is_some() {
                return Err(Error::KeyConflict);
            }
            self.transition_goal(goal.id, GoalEvent::Blocked)?;
        }
        Ok(())
    }

    pub fn prepare(&mut self, spec: MoveSpec) -> Result<ActionState, Error> {
        if self.stopped {
            return Err(Error::Stopped);
        }
        if self.control_unknown {
            return Err(Error::Unknown);
        }
        if let Some(saved) = self.moves.get(&spec.key) {
            return if saved.spec == spec {
                Ok(saved.state)
            } else {
                Err(Error::KeyConflict)
            };
        }
        if self.block_head.as_ref().and_then(|head| head.latest_seq) < self.required_block_seq {
            return Err(Error::Unknown);
        }
        let source = self
            .completed
            .get(&self.eval_id(spec.evaluation_id))
            .ok_or(Error::Invalid)?;
        let goal_id = source.decision.goal.id;
        if self.goal_state(source.decision.goal.id) != Some(GoalState::Active)
            || source.decision.goal.state != GoalState::Active
            || !matches!(
                source.decision.need,
                Some(kernel::Need::Current | kernel::Need::Forecast)
            )
            || !source.request.change_permitted
            || spec.from != source.request.outcome.target.id
            || spec.from == spec.to
            || spec.item.bytes == 0
            || spec.item.target.id == source.request.outcome.target.id
            || self.block_head.as_ref() != Some(&source.blocks)
            || source.control_epoch != self.control_epoch
        {
            return Err(Error::Denied);
        }
        if self.moves.values().any(|m| {
            (m.goal_id == goal_id || m.spec.item.target.id == spec.item.target.id)
                && matches!(
                    m.state,
                    ActionState::Prepared
                        | ActionState::Started
                        | ActionState::Checking
                        | ActionState::Review
                        | ActionState::NotRun
                )
        }) {
            return Err(Error::KeyConflict);
        }
        let state = ActionState::Absent
            .apply(ActionEvent::PreparationRecorded)
            .ok_or(Error::Invalid)?;
        self.moves.insert(
            spec.key,
            PlannedMove {
                spec,
                goal_id,
                state,
                started_at: None,
                verified_at: None,
                start_basis: None,
                benefit: None,
                attempts: 0,
                held_attempt: None,
                observed_work_start: None,
                clock_source: None,
                cutoff_sequence: None,
                calibrated_at: None,
                calibration_utc_ms: None,
                deadline_utc_ms: None,
                calibration_epoch: None,
                calibration_attempt: None,
                retry_eligible: None,
                partial: false,
                split_copy: false,
                removal_attempted: false,
            },
        );
        Ok(state)
    }

    pub fn recheck_and_start(
        &mut self,
        key: u64,
        blocks: &memory::BlockSnapshot,
        mut control: impl FnMut() -> ControlState,
        read: impl FnOnce() -> Result<FinalCheck, Error>,
        apply: impl FnOnce(MoveSpec) -> Result<(), Error>,
    ) -> Result<ActionState, Error> {
        let state = control();
        self.check_control(state)?;
        self.accept_block_head(blocks)?;
        let action = *self.moves.get(&key).ok_or(Error::Invalid)?;
        if action.state != ActionState::Prepared {
            return Ok(action.state);
        }
        let eval_id = self.eval_id(action.spec.evaluation_id);
        let record = self.completed.get(&eval_id).ok_or(Error::Invalid)?;
        let request = record.request;
        let prior = record.decision.evidence.clone();
        let goal = record.decision.goal;
        if &record.blocks != blocks
            || self.goal_state(goal.id) != Some(GoalState::Active)
            || prior.iter().any(|key| !self.basis_live(*key))
        {
            self.check_control(control())?;
            self.transition_move(key, ActionEvent::CancelledBeforeStart)?;
            self.hold_active(request.outcome)?;
            return Err(Error::Stale);
        }
        let cost = Budget {
            observations: 3,
            ..Budget::default()
        };
        if let Err(error) = self.reserve_read(request, state, cost) {
            self.check_control(control())?;
            return self.cancel_and_hold(key, request.outcome, error);
        }
        let sampled = read();
        self.settle_read(eval_id, cost, sampled.is_ok())?;
        let state = control();
        self.check_control(state)?;
        let sample = match sampled {
            Ok(value) => value,
            Err(error) => return self.cancel_and_hold(key, request.outcome, error),
        };
        let [free, schedule, protected] = &sample.samples;
        if sample.now.boot_id != request.now.boot_id
            || sample.now.ms <= request.now.ms
            || action.retry_eligible.is_some_and(|earliest| {
                sample.now.boot_id != earliest.boot_id || sample.now.ms < earliest.ms
            })
            || !matches!(free.delivery.body.fact, Fact::FreeBytes(_))
            || !matches!(
                schedule.delivery.body.fact,
                Fact::ScheduledConsumption { .. }
            )
            || !matches!(
                protected.delivery.body.fact,
                Fact::ProtectedOriginalIntact(_)
            )
        {
            return self.cancel_and_hold(key, request.outcome, Error::Invalid);
        }
        let mut incoming = self.observations.clone();
        for input in &sample.samples {
            if input.delivery.body.target != request.outcome.target
                || input.target_scope.purpose_id != self.key.purpose_id
                || !matches!(
                    input.provenance.origin,
                    memory::ProvenanceOrigin::DirectMeasurement
                )
                || !matches!(
                    memory::ingest_observation(&mut incoming, input, blocks, Some(sample.now)),
                    memory::IngestOutcome::Accepted { .. }
                        | memory::IngestOutcome::Deduplicated { .. }
                )
            {
                return self.cancel_and_hold(key, request.outcome, Error::Denied);
            }
        }
        let distinct_fault_domains = self.independent_of(&sample.samples, &prior);
        let actual_deliveries = sample.samples.each_ref().map(|input| input.delivery);
        let decision = kernel::assess(&kernel::Case {
            outcome: request.outcome,
            goal,
            control: state,
            admission: kernel::Admission::Bound(
                kernel::Evaluation {
                    purpose_id: self.key.purpose_id,
                    evaluation_id: request.evaluation_id,
                },
                request.outcome,
                Ok(()),
            ),
            change_check: if sample.change_permitted {
                Ok(())
            } else {
                Err(Error::Denied)
            },
            effect: kernel::Effect::NoChange,
            now: Some(sample.now),
            required: request.threshold,
            observations: &actual_deliveries,
            refuted: &[],
            prior_basis: &prior,
            independent_recheck: distinct_fault_domains,
            schedule_complete: sample.schedule_complete,
        });
        let state = control();
        self.check_control(state)?;
        if decision.event == Some(GoalEvent::ResolvedWithoutChange) {
            let state = self.transition_move(key, ActionEvent::CancelledBeforeStart)?;
            self.transition_goal(goal.id, GoalEvent::ResolvedWithoutChange)?;
            self.observations = incoming;
            return Ok(state);
        }
        let rejection = decision.reason.or_else(|| {
            (!matches!(
                decision.need,
                Some(kernel::Need::Current | kernel::Need::Forecast)
            ) || sample.eligible_item != Some(action.spec.item))
            .then_some(Error::Denied)
        });
        if let Some(reason) = rejection {
            self.transition_move(key, ActionEvent::CancelledBeforeStart)?;
            self.transition_goal(goal.id, GoalEvent::Blocked)?;
            self.observations = incoming;
            return Err(reason);
        }
        let effect_cost = Budget {
            read_bytes: action.spec.item.bytes,
            write_bytes: action.spec.item.bytes,
            ..Budget::default()
        };
        if let Err(reason) = self.reserve_read(request, state, effect_cost) {
            self.transition_move(key, ActionEvent::CancelledBeforeStart)?;
            self.transition_goal(goal.id, GoalEvent::Blocked)?;
            return Err(reason);
        }
        self.observations = incoming;
        self.transition_move(key, ActionEvent::FinalCheckPassed)?;
        let active = self.moves.get_mut(&key).ok_or(Error::Invalid)?;
        active.started_at = Some(sample.now);
        active.start_basis = Some(actual_deliveries.map(|d| d.body.key));
        active.attempts += 1;
        active.held_attempt = None;
        active.split_copy = false;
        active.removal_attempted = false;
        // Tool replies never settle effect usage or prove physical effects.
        let _ = apply(action.spec);
        self.transition_move(key, ActionEvent::ReconciliationRequired)?;
        let _ = self.check_control(control());
        Ok(ActionState::Checking)
    }

    pub fn correct_basis(
        &mut self,
        key: u64,
        original: ObservationKey,
        replacement: memory::ObservationInput,
        blocks: &memory::BlockSnapshot,
        state: ControlState,
    ) -> Result<(), Error> {
        self.check_control(state)?;
        self.accept_block_head(blocks)?;
        let action = *self.moves.get(&key).ok_or(Error::Invalid)?;
        let id = self.eval_id(action.spec.evaluation_id);
        let evaluated = self.completed.get(&id).ok_or(Error::Invalid)?;
        let mut request = evaluated.request;
        let measured = replacement.delivery.body;
        let old = self
            .observations
            .entries
            .get(&original.into())
            .ok_or(Error::Stale)?;
        if &evaluated.blocks != blocks
            || !evaluated.decision.evidence.contains(&original)
            || !self.basis_live(original)
            || replacement.provenance.origin != memory::ProvenanceOrigin::DirectMeasurement
            || replacement.target_scope.purpose_id != id.purpose_id
            || !replacement.source_authorized
            || measured.key.source_id == original.source_id
            || measured.key.cause_id == original.cause_id
            || !matches!((old.fact, measured.fact), (memory::FactKey::FreeBytes(old), Fact::FreeBytes(new)) if old != new)
            || !measured.is_fresh(request.outcome.target, Some(measured.observed_at))
            || old.observed_at.boot_id != measured.observed_at.boot_id
            || old.observed_at.ms >= measured.observed_at.ms
            || !self.independent_of(std::slice::from_ref(&replacement), &[original])
        {
            return Err(Error::Denied);
        }
        request.now = measured.observed_at;
        let (accepted, staged) =
            self.stage_samples(request, blocks, std::slice::from_ref(&replacement));
        accepted?;
        self.hold_active(request.outcome)?;
        self.observations = staged;
        self.retired_basis.insert(original.into(), measured.key);
        Ok(())
    }

    fn basis_live(&self, key: ObservationKey) -> bool {
        self.observations
            .entries
            .get(&key.into())
            .is_some_and(|known| {
                !self.retired_basis.keys().any(|old| {
                    *old == key.into()
                        || known
                            .derived_from
                            .contains(&memory::LineageKey::from_obs_key_ord(*old))
                })
            })
    }

    pub fn start_copy(
        &mut self,
        key: u64,
        blocks: &memory::BlockSnapshot,
        control: impl FnMut() -> ControlState,
        read: impl FnOnce() -> Result<FinalCheck, Error>,
        copy: impl FnOnce(MoveSpec) -> Result<(), Error>,
    ) -> Result<ActionState, Error> {
        let prepared = self
            .moves
            .get(&key)
            .is_some_and(|m| m.state == ActionState::Prepared);
        let result = self.recheck_and_start(key, blocks, control, read, copy)?;
        if prepared && result == ActionState::Checking {
            let move_ = self.moves.get_mut(&key).ok_or(Error::Invalid)?;
            move_.split_copy = true;
            move_.removal_attempted = false;
        }
        Ok(result)
    }

    pub fn continue_after_copy(
        &mut self,
        key: u64,
        blocks: &memory::BlockSnapshot,
        mut control: impl FnMut() -> ControlState,
        read: impl FnOnce(MoveSpec) -> Result<RemovalCheck, Error>,
        remove: impl FnOnce(MoveSpec) -> Result<(), Error>,
    ) -> Result<ActionState, Error> {
        let state = control();
        self.check_control(state)?;
        self.accept_block_head(blocks)?;
        let action = *self.moves.get(&key).ok_or(Error::Invalid)?;
        if !action.split_copy || action.state != ActionState::Checking {
            return Err(Error::Denied);
        }
        if action.removal_attempted {
            return Ok(ActionState::Checking);
        }
        let id = self.eval_id(action.spec.evaluation_id);
        let evaluated = self.completed.get(&id).ok_or(Error::Invalid)?;
        let mut request = evaluated.request;
        if &evaluated.blocks != blocks
            || evaluated.control_epoch != self.control_epoch
            || self.goal_state(action.goal_id) != Some(GoalState::Active)
            || evaluated
                .decision
                .evidence
                .iter()
                .any(|key| !self.basis_live(*key))
            || action
                .start_basis
                .is_none_or(|keys| keys.iter().any(|key| !self.basis_live(*key)))
        {
            self.hold_active(request.outcome)?;
            return Err(Error::Stale);
        }
        let start = action.started_at.ok_or(Error::Unknown)?;
        let observation_cost = Budget {
            observations: 6,
            ..Budget::default()
        };
        self.reserve_read(request, state, observation_cost)?;
        let proof = read(action.spec);
        self.settle_read(id, observation_cost, proof.is_ok())?;
        let state = control();
        self.check_control(state)?;
        let RemovalCheck { copies, current } = proof?;
        if copies.source != (action.spec.from, Some(action.spec.item))
            || copies.destination != (action.spec.to, Some(action.spec.item))
            || !copies.protected_unchanged
            || copies.non_execution_proven
            || copies.removal_committed_at.is_some()
            || copies.observed_at != current.now
            || current.now.boot_id != start.boot_id
            || copies.copy_committed_at.is_none_or(|t| {
                t.boot_id != start.boot_id || t.ms < start.ms || t.ms > current.now.ms
            })
            || current.now.ms >= request.outcome.deadline.ms
            || !current.change_permitted
            || current.eligible_item != Some(action.spec.item)
        {
            self.hold_active(request.outcome)?;
            return Err(Error::Denied);
        }
        request.now = current.now;
        let (deliveries, incoming) = self.stage_samples(request, blocks, &current.samples);
        let assessment = kernel::assess(&kernel::Case {
            outcome: request.outcome,
            goal: kernel::Goal {
                id: action.goal_id,
                state: GoalState::Active,
            },
            control: state,
            admission: kernel::Admission::Bound(
                kernel::Evaluation {
                    purpose_id: id.purpose_id,
                    evaluation_id: id.evaluation_id,
                },
                request.outcome,
                Ok(()),
            ),
            change_check: Ok(()),
            effect: kernel::Effect::NoChange,
            now: Some(current.now),
            required: request.threshold,
            observations: &deliveries?,
            refuted: &[],
            prior_basis: &[],
            independent_recheck: false,
            schedule_complete: current.schedule_complete,
        });
        let [free, schedule, protected] = &current.samples;
        if !matches!(
            assessment.need,
            Some(kernel::Need::Current | kernel::Need::Forecast)
        ) || assessment.reason.is_some()
            || !matches!(free.delivery.body.fact, Fact::FreeBytes(_))
            || !matches!(
                schedule.delivery.body.fact,
                Fact::ScheduledConsumption { .. }
            )
            || protected.delivery.body.fact != Fact::ProtectedOriginalIntact(true)
            || current.samples.iter().any(|o| {
                o.provenance.origin != memory::ProvenanceOrigin::DirectMeasurement
                    || !o
                        .delivery
                        .body
                        .is_fresh(request.outcome.target, Some(current.now))
            })
        {
            self.hold_active(request.outcome)?;
            return Err(Error::Denied);
        }
        self.check_control(control())?;
        self.observations = incoming;
        self.moves
            .get_mut(&key)
            .ok_or(Error::Invalid)?
            .removal_attempted = true;
        let _ = remove(action.spec);
        let _ = self.check_control(control());
        Ok(ActionState::Checking)
    }

    fn cancel_and_hold(
        &mut self,
        key: u64,
        outcome: kernel::Outcome,
        reason: Error,
    ) -> Result<ActionState, Error> {
        self.transition_move(key, ActionEvent::CancelledBeforeStart)?;
        self.hold_active(outcome)?;
        Err(reason)
    }

    fn independent_of(
        &self,
        samples: &[memory::ObservationInput],
        basis: &[ObservationKey],
    ) -> bool {
        samples.iter().all(|candidate| {
            let root = memory::LineageKey::from_observation_key(candidate.delivery.body.key);
            let mut candidate_lineage = candidate.provenance.derived_from.clone();
            candidate_lineage.insert(root);
            candidate.provenance.fault_domain.is_some()
                && basis.iter().all(|key| {
                    self.observations
                        .entries
                        .get(&(*key).into())
                        .is_some_and(|known| {
                            let previous_root = memory::LineageKey::from_observation_key(*key);
                            known.fault_domain.is_some()
                                && known.fault_domain != candidate.provenance.fault_domain
                                && !candidate_lineage.contains(&previous_root)
                                && candidate_lineage.is_disjoint(&known.derived_from)
                        })
                })
        })
    }

    // 같은 부팅에서 중개기가 별도로 허가한 독립 읽기만 받는다.
    pub fn reconcile_after_restart(
        &mut self,
        key: u64,
        now: Instant,
        blocks: &memory::BlockSnapshot,
        read: impl FnOnce(MoveSpec) -> Result<EffectCheck, Error>,
    ) -> Result<ActionState, Error> {
        let stale = |at: Instant| at.boot_id != now.boot_id || at.ms > now.ms;
        if self.boot_id != Some(now.boot_id) || self.restart_cut.is_none_or(stale) {
            return Err(Error::Stale);
        }
        if !self.stopped || !self.control_unknown {
            return Err(Error::Unknown);
        }
        if self.tasks.contains_key(&key) {
            return Err(Error::Denied);
        }
        if self.block_head.as_ref() != Some(blocks) {
            return Err(Error::Stale);
        }
        self.accept_block_head(blocks)?;
        let action = *self.moves.get(&key).ok_or(Error::Invalid)?;
        let started = action.started_at.ok_or(Error::Stale)?;
        if stale(started) || action.verified_at.is_some_and(stale) {
            return Err(Error::Stale);
        }
        match action.state {
            ActionState::Verified => return Ok(action.state),
            ActionState::Checking => {}
            _ => return Err(Error::Unknown),
        }
        let id = self.eval_id(action.spec.evaluation_id);
        let request = self.completed.get(&id).ok_or(Error::Invalid)?.request;
        let cost = Budget {
            observations: 3,
            ..Budget::default()
        };
        // Running은 읽기 예산에만 쓰며 중지 상태는 유지한다.
        self.reserve_read(request, ControlState::Running, cost)?;
        let check = read(action.spec);
        self.settle_read(id, cost, check.is_ok())?;
        let proof = check?;
        if proof.observed_at != now {
            return Err(Error::Stale);
        }
        self.consume_move_check(key, &action, started, &request, Some(proof), true)
    }

    pub fn reconcile_move(
        &mut self,
        key: u64,
        mut control: impl FnMut() -> ControlState,
        read: impl FnOnce(MoveSpec) -> Result<EffectCheck, Error>,
    ) -> Result<ActionState, Error> {
        if self.tasks.contains_key(&key) {
            return Err(Error::Denied);
        }
        let state = control();
        self.check_control(state)?;
        let action = *self.moves.get(&key).ok_or(Error::Invalid)?;
        if action.state != ActionState::Checking {
            return Ok(action.state);
        }
        let started = action.started_at.ok_or(Error::Unknown)?;
        let id = self.eval_id(action.spec.evaluation_id);
        let request = self.completed.get(&id).ok_or(Error::Invalid)?.request;
        let cost = Budget {
            observations: 3,
            ..Budget::default()
        };
        self.reserve_read(request, state, cost)?;
        let check = read(action.spec);
        self.settle_read(id, cost, check.is_ok())?;
        self.check_control(control())?;
        self.consume_move_check(key, &action, started, &request, check.ok(), false)
    }

    fn consume_move_check(
        &mut self,
        key: u64,
        action: &PlannedMove,
        started: Instant,
        request: &Request,
        observed: Option<EffectCheck>,
        after_restart: bool,
    ) -> Result<ActionState, Error> {
        let id = self.eval_id(action.spec.evaluation_id);
        let partial = observed.as_ref().is_some_and(|seen| {
            seen.source == (action.spec.from, Some(action.spec.item))
                && seen.destination == (action.spec.to, Some(action.spec.item))
                && seen.observed_at.boot_id == started.boot_id
                && seen.observed_at.ms > started.ms
        });
        let proven = observed.as_ref().filter(|seen| {
            let deadline = request.outcome.deadline;
            seen.protected_unchanged
                && (!action.split_copy || action.removal_attempted)
                && !seen.non_execution_proven
                && seen.source == (action.spec.from, None)
                && seen.destination == (action.spec.to, Some(action.spec.item))
                && seen
                    .copy_committed_at
                    .zip(seen.removal_committed_at)
                    .is_some_and(|(copy, remove)| {
                        [copy, remove, seen.observed_at, deadline]
                            .iter()
                            .all(|t| t.boot_id == started.boot_id)
                            && started.ms <= copy.ms
                            && copy.ms < remove.ms
                            && remove.ms <= seen.observed_at.ms
                            && remove.ms < deadline.ms
                    })
        });
        if let Some(seen) = proven {
            self.settle_effect_measurement(id, action.spec, seen.measured_usage)?;
            let state = self.transition_move(key, ActionEvent::VerificationProven)?;
            self.moves.get_mut(&key).ok_or(Error::Invalid)?.verified_at = Some(seen.observed_at);
            Ok(state)
        } else if let Some(seen) = observed.filter(|seen| {
            seen.non_execution_proven
                && seen.protected_unchanged
                && seen.source == (action.spec.from, Some(action.spec.item))
                && seen.destination == (action.spec.to, None)
                && seen.copy_committed_at.is_none()
                && seen.removal_committed_at.is_none()
                && seen.observed_at.boot_id == started.boot_id
                && seen.observed_at.ms > started.ms
                && (!after_restart || !action.partial)
        }) {
            self.settle_effect_measurement(id, action.spec, seen.measured_usage)?;
            let not_run = self.transition_move(key, ActionEvent::NonExecutionProven)?;
            let delay = motivation::compute_backoff_ms(u64::from(action.attempts), &self.config);
            // 재시작 대조에서 미실행이 확인돼도 재시도를 열지 않는다.
            let earliest = (!after_restart && delay > 0)
                .then(|| seen.observed_at.ms.checked_add(delay))
                .flatten();
            if let Some(ms) =
                earliest.filter(|ms| action.attempts == 1 && *ms < request.outcome.deadline.ms)
            {
                self.moves
                    .get_mut(&key)
                    .ok_or(Error::Invalid)?
                    .retry_eligible = Some(Instant {
                    ms,
                    ..seen.observed_at
                });
                Ok(not_run)
            } else {
                self.hold_active(request.outcome)?;
                self.transition_move(key, ActionEvent::RetryAbandoned)
            }
        } else {
            let state = self.transition_move(
                key,
                if partial {
                    ActionEvent::PartialEffect
                } else {
                    ActionEvent::UnknownEffect
                },
            )?;
            self.moves.get_mut(&key).ok_or(Error::Invalid)?.partial = partial;
            self.hold_active(request.outcome)?;
            Ok(state)
        }
    }

    fn settle_effect_measurement(
        &mut self,
        id: motivation::EvaluationId,
        spec: MoveSpec,
        measured: Option<Budget>,
    ) -> Result<(), Error> {
        let reserved = Budget {
            read_bytes: spec.item.bytes,
            write_bytes: spec.item.bytes,
            ..Budget::default()
        };
        if let Some(known) = measured {
            self.settle_usage(id, reserved, known, Budget::default(), false)?;
        }
        Ok(())
    }

    pub fn qualify_retry(
        &mut self,
        key: u64,
        now: Instant,
        state: ControlState,
    ) -> Result<ActionState, Error> {
        self.check_control(state)?;
        let action = *self.moves.get(&key).ok_or(Error::Invalid)?;
        if action.state != ActionState::NotRun {
            return Err(Error::Denied);
        }
        let earliest = action.retry_eligible.ok_or(Error::Invalid)?;
        let eval_id = self.eval_id(action.spec.evaluation_id);
        let saved = self.completed.get(&eval_id).ok_or(Error::Invalid)?;
        let mut request = saved.request;
        if now.boot_id != earliest.boot_id
            || now.ms < earliest.ms
            || now.ms >= request.outcome.deadline.ms
            || self.block_head.as_ref() != Some(&saved.blocks)
            || self.goal_state(action.goal_id) != Some(GoalState::Active)
        {
            return Err(Error::Stale);
        }
        request.now = now;
        let cost = Budget {
            retries: 1,
            ..Budget::default()
        };
        self.reserve_read(request, state, cost)?;
        self.settle_read(eval_id, cost, true)?;
        self.transition_move(key, ActionEvent::SameKeyRetryQualified)
    }

    fn synthetic_window_plan(
        &self,
        key: u64,
        blocks: &memory::BlockSnapshot,
        required: GoalState,
    ) -> Result<(PlannedMove, Request), Error> {
        let action = *self.moves.get(&key).ok_or(Error::Invalid)?;
        let evaluated = self
            .completed
            .get(&self.eval_id(action.spec.evaluation_id))
            .ok_or(Error::Stale)?;
        let request = evaluated.request;
        if action.spec.key != key
            || action.state != ActionState::Verified
            || action.benefit.is_some()
            || action.attempts == 0
            || action
                .observed_work_start
                .is_some_and(|(attempt, ..)| attempt == action.attempts)
            || action
                .calibration_attempt
                .is_some_and(|attempt| attempt != action.attempts)
            || action.spec.evaluation_id != request.evaluation_id
            || action.goal_id != evaluated.decision.goal.id
            || !request.change_permitted
            || evaluated.control_epoch != action.calibration_epoch.unwrap_or(self.control_epoch)
            || &evaluated.blocks != blocks
            || self.block_head.as_ref() != Some(blocks)
            || !self.goals.iter().any(|(outcome, goal)| {
                *outcome == request.outcome && goal.id == action.goal_id && goal.state == required
            })
        {
            return Err(Error::Stale);
        }
        if self
            .goals
            .iter()
            .any(|(_, goal)| self.goal_effect(goal.id) != kernel::Effect::NoChange)
            || self.moves.values().any(|other| {
                other.goal_id == action.goal_id
                    && other.spec.key != key
                    && (other
                        .state
                        .apply(ActionEvent::CancelledBeforeStart)
                        .is_some()
                        || (other.state == ActionState::Verified && other.benefit.is_none()))
            })
        {
            return Err(Error::Stale);
        }
        let basis = action.start_basis.ok_or(Error::Stale)?;
        if evaluated
            .decision
            .evidence
            .iter()
            .copied()
            .chain(basis)
            .any(|key| !self.basis_live(key) || self.observations.quarantined.contains(&key.into()))
        {
            return Err(Error::Stale);
        }
        Ok((action, request))
    }

    // 검증 뒤 한 번만 결합하며 독립 체크포인트가 기준점과 원래 기한을 함께 증명한다.
    pub fn bind_synthetic_window(
        &mut self,
        key: u64,
        blocks: &memory::BlockSnapshot,
        mut control: impl FnMut() -> ControlState,
        clock: impl FnOnce() -> Result<SyntheticWorkEdge, Error>,
    ) -> Result<(), Error> {
        self.check_control(control())?;
        self.accept_block_head(blocks)?;
        let (action, request) = self.synthetic_window_plan(key, blocks, GoalState::Active)?;
        let deadline = request.outcome.deadline;
        let started = action.started_at.ok_or(Error::Stale)?;
        let verified = action.verified_at.ok_or(Error::Stale)?;
        if action.calibration_epoch.is_some()
            || self.boot_id != Some(deadline.boot_id)
            || request.now.boot_id != deadline.boot_id
            || started.boot_id != deadline.boot_id
            || verified.boot_id != deadline.boot_id
            || request.now.ms > started.ms
            || started.ms > verified.ms
            || verified.ms >= deadline.ms
        {
            return Err(Error::Stale);
        }
        let edge = clock()?;
        self.check_control(control())?;
        let origin = edge.boot_origin(&action, self.key, deadline)?;
        if edge.local.boot_id != deadline.boot_id
            || edge.work_started_at.is_some()
            || edge.local.ms <= verified.ms
            || edge.local.ms >= deadline.ms
            || edge.valid_until.ms <= deadline.ms
        {
            return Err(Error::Stale);
        }
        let absolute_deadline = origin.checked_add(deadline.ms).ok_or(Error::Stale)?;
        let plan = self.moves.get_mut(&key).ok_or(Error::Invalid)?;
        plan.clock_source = Some(edge.source_id);
        plan.cutoff_sequence = Some(edge.sequence);
        plan.calibrated_at = Some(edge.local);
        plan.calibration_utc_ms = Some(edge.absolute_ms);
        plan.deadline_utc_ms = Some(absolute_deadline);
        plan.calibration_epoch = Some(self.control_epoch);
        plan.calibration_attempt = Some(action.attempts);
        Ok(())
    }

    // 재부팅 한 번과 명시적 재개 한 번만 인정하며 실행권은 만들지 않는다.
    pub fn assess_recovered_synthetic(
        &mut self,
        key: u64,
        now: Instant,
        blocks: &memory::BlockSnapshot,
        mut control: impl FnMut() -> ControlState,
        mut clock: impl FnMut() -> Result<SyntheticWorkEdge, Error>,
        read: impl FnOnce() -> Result<[memory::ObservationInput; 2], Error>,
    ) -> Result<GoalState, Error> {
        self.check_control(control())?;
        self.accept_block_head(blocks)?;
        let (action, request) = self.synthetic_window_plan(key, blocks, GoalState::Held)?;
        let deadline = request.outcome.deadline;
        if self.boot_id != Some(now.boot_id)
            || now.boot_id == deadline.boot_id
            || action.calibration_attempt != Some(action.attempts)
            || action
                .calibration_epoch
                .and_then(|epoch| epoch.checked_add(2))
                != Some(self.control_epoch)
        {
            return Err(Error::Stale);
        }
        let record_cut = |cycle: &mut Self, edge: &SyntheticWorkEdge, preceding: u64| {
            edge.check_endpoint(&action, cycle.key, deadline, now, preceding)?;
            // 검증된 단면의 순번은 이후 판정이 실패해도 되돌리지 않는다.
            let planned = cycle.moves.get_mut(&key).ok_or(Error::Invalid)?;
            planned.cutoff_sequence = Some(edge.sequence);
            if let Some(at) = edge.work_started_at {
                planned.observed_work_start =
                    Some((edge.attempt, edge.source_id, edge.sequence, at));
                return Err(Error::Stale);
            }
            Ok(())
        };
        let cutoff = action.cutoff_sequence.ok_or(Error::Stale)?;
        let before = clock()?;
        record_cut(self, &before, cutoff)?;
        let state = control();
        self.check_control(state)?;
        // 종료 단면의 실패를 읽기 실패로 바꾸지 않아 실측 비용을 보존한다.
        let mut after = Err(Error::Stale);
        let pair = self.measure_benefit_pair(&action, now, blocks, &mut control, state, || {
            let samples = read();
            after = clock();
            samples
        });
        let closing = after.and_then(|edge| record_cut(self, &edge, before.sequence));
        let pair = pair?;
        closing?;
        self.commit_measured_benefit(
            key,
            now,
            blocks,
            control,
            (action.goal_id, request.threshold),
            pair,
        )
    }

    pub fn assess_benefit(
        &mut self,
        key: u64,
        now: Instant,
        blocks: &memory::BlockSnapshot,
        mut control: impl FnMut() -> ControlState,
        read: impl FnOnce() -> Result<[memory::ObservationInput; 2], Error>,
    ) -> Result<GoalState, Error> {
        let state = control();
        self.check_control(state)?;
        let action = *self.moves.get(&key).ok_or(Error::Invalid)?;
        let id = self.eval_id(action.spec.evaluation_id);
        let evaluated = self.completed.get(&id).ok_or(Error::Invalid)?;
        let request = evaluated.request;
        let goal_id = evaluated.decision.goal.id;
        if self.boot_id != Some(now.boot_id) || now != request.outcome.deadline {
            return Err(Error::Stale);
        }
        if action.benefit.is_none() && self.task_blocks(goal_id) {
            return Err(Error::Denied);
        }
        if let Some(result) = action.benefit {
            let same_basis = &evaluated.blocks == blocks;
            self.accept_block_head(blocks)?;
            if self.pending_corrections.contains_key(&key) {
                self.check_control(control())?;
                self.finish_benefit_correction(key, goal_id, blocks, now)?;
            } else if !same_basis {
                return Err(Error::Stale);
            }
            return Ok(result);
        }
        let goal = self.goal_state(goal_id).ok_or(Error::Denied)?;
        let reconciled_hold = goal == GoalState::Held
            && action.goal_id == goal_id
            && action.state == ActionState::Verified
            && action.held_attempt == Some(action.attempts)
            && self.boot_id == Some(now.boot_id)
            && evaluated.control_epoch == self.control_epoch
            && self.goal_effect(goal_id) == kernel::Effect::NoChange
            && action.start_basis.is_some_and(|basis| {
                evaluated
                    .decision
                    .evidence
                    .iter()
                    .copied()
                    .chain(basis)
                    .all(|key| {
                        self.basis_live(key) && !self.observations.quarantined.contains(&key.into())
                    })
            });
        if goal != GoalState::Active && !reconciled_hold {
            return Err(Error::Denied);
        }
        let (free, incoming, measured) =
            self.measure_verified(action, now, blocks, &mut control, state, read)?;
        self.commit_measured_benefit(
            key,
            now,
            blocks,
            control,
            (goal_id, request.threshold),
            (free, incoming, measured),
        )
    }

    fn commit_measured_benefit(
        &mut self,
        key: u64,
        now: Instant,
        blocks: &memory::BlockSnapshot,
        mut control: impl FnMut() -> ControlState,
        (goal_id, threshold): (u64, u64),
        (free, incoming, measured): (u64, memory::ObservationLedger, memory::ObservationInput),
    ) -> Result<GoalState, Error> {
        self.check_control(control())?;
        let reconciled_hold = self.goal_state(goal_id) == Some(GoalState::Held);
        if free >= threshold {
            let event = if reconciled_hold {
                GoalEvent::CloseHeld(crate::domain::HeldClosure::ReconciledVerifiedSuccess)
            } else {
                GoalEvent::VerifiedCriteriaMet
            };
            self.transition_goal(goal_id, event)?;
        } else if !reconciled_hold {
            self.transition_goal(goal_id, GoalEvent::Blocked)?;
        }
        let new_state = self.goal_state(goal_id).ok_or(Error::Invalid)?;
        let action = self.moves.get_mut(&key).ok_or(Error::Invalid)?;
        action.benefit = Some(new_state);
        action.clear_calibration();
        self.observations = incoming;
        if new_state == GoalState::Held && self.experiences.contains_key(&key) {
            self.pending_corrections.insert(key, measured);
            self.check_control(control())?;
            self.finish_benefit_correction(key, goal_id, blocks, now)?;
        }
        Ok(new_state)
    }

    fn finish_benefit_correction(
        &mut self,
        key: u64,
        goal_id: u64,
        blocks: &memory::BlockSnapshot,
        now: Instant,
    ) -> Result<(), Error> {
        let measured = self
            .pending_corrections
            .get(&key)
            .ok_or(Error::Invalid)?
            .clone();
        self.refute_experience(key, goal_id, &measured, blocks, now)?;
        self.pending_corrections.remove(&key);
        Ok(())
    }

    pub fn compare_synthetic_intervention(
        &self,
        key: u64,
        simple_met: bool,
        simple: SyntheticIntervention,
        observed: SyntheticIntervention,
    ) -> Result<SyntheticComparison, Error> {
        if simple.fixture_id == 0 || simple.fixture_id != observed.fixture_id {
            return Err(Error::Invalid);
        }
        let action = self.moves.get(&key).ok_or(Error::Invalid)?;
        if self.pending_corrections.contains_key(&key) {
            return Err(Error::Unknown);
        }
        let cycle_met = match action.benefit {
            Some(GoalState::Satisfied) => true,
            Some(GoalState::Held) => false,
            _ => return Err(Error::Unknown),
        };
        let lower = [observed.human_ms, observed.alerts, observed.cost_units];
        let baseline = [simple.human_ms, simple.alerts, simple.cost_units];
        let improves = lower
            .iter()
            .zip(baseline)
            .all(|(&trial, plain)| trial <= plain)
            && lower != baseline;
        Ok(match (cycle_met, simple_met) {
            (true, false) => SyntheticComparison::PreferCycle,
            (true, true) if improves => SyntheticComparison::PreferCycle,
            (_, true) => SyntheticComparison::PreferSimpleRule,
            (false, false) => SyntheticComparison::NoSuccessfulTrial,
        })
    }

    pub fn record_experience(
        &mut self,
        key: u64,
        now: Instant,
        blocks: &memory::BlockSnapshot,
        control: impl FnMut() -> ControlState,
        read: impl FnOnce() -> Result<[memory::ObservationInput; 2], Error>,
    ) -> Result<memory::RecordRef, Error> {
        self.record_experience_with_store(key, now, blocks, control, read, |_, _| Ok(()))
    }

    /// 합성 저장은 재진입 없이 두 기록을 원자적으로 확정하며 오류 시 둘 다 남기지 않는다.
    pub fn record_experience_with_store(
        &mut self,
        key: u64,
        now: Instant,
        blocks: &memory::BlockSnapshot,
        mut control: impl FnMut() -> ControlState,
        read: impl FnOnce() -> Result<[memory::ObservationInput; 2], Error>,
        store: impl FnOnce(&memory::MemoryRecord, &memory::MemoryRecord) -> Result<(), Error>,
    ) -> Result<memory::RecordRef, Error> {
        let state = control();
        self.check_control(state)?;
        let action = *self.moves.get(&key).ok_or(Error::Invalid)?;
        let evaluated = self
            .completed
            .get(&self.eval_id(action.spec.evaluation_id))
            .ok_or(Error::Invalid)?;
        let goal_id = evaluated.decision.goal.id;
        let request = evaluated.request;
        if self.boot_id != Some(now.boot_id)
            || now.boot_id != request.outcome.deadline.boot_id
            || action.benefit.is_some()
            || now.ms >= request.outcome.deadline.ms
            || &evaluated.blocks != blocks
        {
            return Err(Error::Stale);
        }
        // Evidence of the effect remains immutable. A new benefit hypothesis needs an active goal.
        if self.goal_state(goal_id) != Some(GoalState::Active) {
            return Err(Error::Denied);
        }
        if let Some(reference) = self.experiences.get(&key) {
            return Ok(*reference);
        }
        let (free, incoming, measured) =
            self.measure_verified(action, now, blocks, &mut control, state, read)?;
        if free < request.threshold {
            return Err(Error::Denied);
        }
        let (mut records, observed_ref) =
            self.experience_observation(key, goal_id, &measured, blocks, now)?;
        let hypothesis_ref = memory::RecordRef {
            revision: memory::Revision(2),
            ..observed_ref
        };
        let result = memory::transition_status(
            records.get(&observed_ref),
            memory::TransitionEvent::ProposeHypothesis {
                new_ref: hypothesis_ref,
                conditions: vec![
                    "same synthetic purpose, target generation and task deadline".into(),
                ],
                summary: "Free space may remain above the required floor until the task starts"
                    .into(),
                has_falsification_condition: true,
            },
            &records,
            blocks,
            None,
            Some(now),
        )
        .map_err(|_| Error::Denied)?;
        let memory::TransitionOutcome::HypothesisCreated { record, .. } = result else {
            return Err(Error::Invalid);
        };
        let observed = records.get(&observed_ref).ok_or(Error::Invalid)?;
        self.check_control(control())?;
        // 저장 실패 시 실측 비용만 남기고 관찰과 기록은 공개하지 않는다.
        store(observed, &record)?;
        records.insert(hypothesis_ref, record);
        self.memory_records = records;
        self.last_memory_id = observed_ref.memory_id.0;
        self.experiences.insert(key, hypothesis_ref);
        self.observations = incoming;
        Ok(hypothesis_ref)
    }

    pub fn experience_status(&self, key: u64) -> Option<memory::MemoryStatus> {
        let current = self.experiences.get(&key)?;
        Some(self.memory_records.get(current)?.status)
    }

    fn refute_experience(
        &mut self,
        key: u64,
        goal_id: u64,
        measured: &memory::ObservationInput,
        blocks: &memory::BlockSnapshot,
        now: Instant,
    ) -> Result<(), Error> {
        let current = *self.experiences.get(&key).ok_or(Error::Invalid)?;
        let (mut records, counterexample_ref) =
            self.experience_observation(key, goal_id, measured, blocks, now)?;
        let new_ref = memory::RecordRef {
            revision: memory::Revision(current.revision.0.checked_add(1).ok_or(Error::Invalid)?),
            ..current
        };
        let result = memory::transition_status(
            records.get(&current),
            memory::TransitionEvent::Refute {
                new_ref,
                counterexample_ref,
                same_preconditions: true,
                counterexample_trusted: true,
                verified_action_ids: self
                    .moves
                    .iter()
                    .filter_map(|(&id, action)| {
                        (action.state == ActionState::Verified).then_some(id)
                    })
                    .collect(),
            },
            &records,
            blocks,
            None,
            Some(now),
        )
        .map_err(|_| Error::Denied)?;
        let memory::TransitionOutcome::Refuted {
            record,
            preserved_verified_actions,
            ..
        } = result
        else {
            return Err(Error::Invalid);
        };
        if !preserved_verified_actions.contains(&key) {
            return Err(Error::Invalid);
        }
        records.insert(new_ref, record);
        self.memory_records = records;
        self.last_memory_id = counterexample_ref.memory_id.0;
        self.experiences.insert(key, new_ref);
        Ok(())
    }

    fn experience_observation(
        &self,
        key: u64,
        goal_id: u64,
        input: &memory::ObservationInput,
        blocks: &memory::BlockSnapshot,
        now: Instant,
    ) -> Result<
        (
            BTreeMap<memory::RecordRef, memory::MemoryRecord>,
            memory::RecordRef,
        ),
        Error,
    > {
        let body = input.delivery.body;
        let Fact::FreeBytes(bytes) = body.fact else {
            return Err(Error::Invalid);
        };
        let memory_id = memory::MemoryId(self.last_memory_id.checked_add(1).ok_or(Error::Invalid)?);
        let id = memory::RecordRef {
            memory_id,
            revision: memory::Revision(1),
        };
        let mut lineage = input.provenance.derived_from.clone();
        lineage.insert(memory::LineageKey::from_observation_key(body.key));
        let record = memory::MemoryRecord {
            schema_version: memory::MEMORY_SCHEMA_VERSION,
            memory_id,
            revision: id.revision,
            kind: memory::MemoryKind::Episodic,
            status: memory::MemoryStatus::Observed,
            scope: input.target_scope.clone(),
            valid_until: body.valid_until.into(),
            importance: 1,
            source_ref: input.provenance.source_ref.clone(),
            source_version: input.provenance.source_version,
            event_id: input.provenance.event_id,
            obs_key: body.key.into(),
            observed_at: body.observed_at.into(),
            recorded_at: input.provenance.recorded_at,
            lineage,
            task_chain: Some(memory::TaskChainRef {
                purpose_id: self.key.purpose_id,
                goal_id: Some(goal_id),
                task_id: Some(key),
                action_id: Some(key),
            }),
            summary: format!("Independent synthetic free space: {bytes} bytes"),
            conditions: Vec::new(),
            evidence_refs: Vec::new(),
            has_falsification_condition: false,
            capability_version: None,
            is_untrusted_data: true,
            relations: Vec::new(),
            derived_inputs: Vec::new(),
            counterexample_refs: Vec::new(),
            forgotten: false,
        };
        let mut records = self.memory_records.clone();
        let result = memory::transition_status(
            None,
            memory::TransitionEvent::RecordObserved {
                record: Box::new(record),
                source_authorized: input.source_authorized,
                origin: input.provenance.origin,
            },
            &records,
            blocks,
            None,
            Some(now),
        )
        .map_err(|_| Error::Denied)?;
        let memory::TransitionOutcome::ObservedRecorded { record, .. } = result else {
            return Err(Error::Invalid);
        };
        records.insert(id, record);
        Ok((records, id))
    }

    fn measure_verified(
        &mut self,
        action: PlannedMove,
        now: Instant,
        blocks: &memory::BlockSnapshot,
        control: &mut impl FnMut() -> ControlState,
        state: ControlState,
        read: impl FnOnce() -> Result<[memory::ObservationInput; 2], Error>,
    ) -> Result<(u64, memory::ObservationLedger, memory::ObservationInput), Error> {
        self.accept_block_head(blocks)?;
        let verified = action.verified_at.ok_or(Error::Denied)?;
        let id = self.eval_id(action.spec.evaluation_id);
        let evaluated = self.completed.get(&id).ok_or(Error::Invalid)?;
        let request = evaluated.request;
        if self.boot_id != Some(now.boot_id)
            || action.state != ActionState::Verified
            || verified.boot_id != now.boot_id
            || verified.ms >= now.ms
            || request.outcome.deadline.boot_id != now.boot_id
            || now.ms > request.outcome.deadline.ms
            || &evaluated.blocks != blocks
        {
            return Err(Error::Stale);
        }
        self.measure_benefit_pair(&action, now, blocks, control, state, read)
    }

    // 기한 대조만 경로별로 수행하고 예약·정산·표본 검증은 공유한다.
    fn measure_benefit_pair(
        &mut self,
        action: &PlannedMove,
        now: Instant,
        blocks: &memory::BlockSnapshot,
        control: &mut impl FnMut() -> ControlState,
        state: ControlState,
        read: impl FnOnce() -> Result<[memory::ObservationInput; 2], Error>,
    ) -> Result<(u64, memory::ObservationLedger, memory::ObservationInput), Error> {
        let id = self.eval_id(action.spec.evaluation_id);
        let evaluated = self.completed.get(&id).ok_or(Error::Invalid)?;
        let mut request = evaluated.request;
        let mut basis = evaluated.decision.evidence.clone();
        basis.extend(action.start_basis.ok_or(Error::Unknown)?);
        request.now = now;
        let cost = Budget {
            observations: 2,
            ..Budget::default()
        };
        self.reserve_read(request, state, cost)?;
        let samples = read();
        self.settle_read(id, cost, samples.is_ok())?;
        self.check_control(control())?;
        let samples = samples?;
        let [space, protected] = &samples;
        let Fact::FreeBytes(free) = space.delivery.body.fact else {
            return Err(Error::Invalid);
        };
        if protected.delivery.body.fact != Fact::ProtectedOriginalIntact(true)
            || samples.iter().any(|input| {
                let body = input.delivery.body;
                body.observed_at != now
                    || !body.is_fresh(request.outcome.target, Some(now))
                    || input.provenance.origin != memory::ProvenanceOrigin::DirectMeasurement
                    || input.provenance.fault_domain.is_none()
                    || basis.iter().any(|key| {
                        key.source_id == body.key.source_id
                            || key.cause_id == body.key.cause_id
                            || self
                                .observations
                                .entries
                                .get(&(*key).into())
                                .is_none_or(|known| {
                                    known.fault_domain.is_none()
                                        || known.fault_domain == input.provenance.fault_domain
                                })
                    })
            })
        {
            return Err(Error::Denied);
        }
        let (deliveries, incoming) = self.stage_samples(request, blocks, &samples);
        if deliveries?.len() != samples.len() {
            return Err(Error::Denied);
        }
        Ok((free, incoming, space.clone()))
    }

    fn eval_id(&self, evaluation_id: u64) -> motivation::EvaluationId {
        motivation::EvaluationId {
            purpose_id: self.key.purpose_id,
            evaluation_id,
        }
    }

    fn snapshot(&self) -> Result<motivation::EvalUsageSnapshot, Error> {
        Ok(motivation::EvalUsageSnapshot {
            purpose_budget: Some(motivation::BudgetPool {
                used: self.budget.used.checked_add(self.other_used)?,
                pending_reserved: self
                    .budget
                    .pending_reserved
                    .checked_add(self.other_reserved)?,
                ..self.budget
            }),
            outcome_budget: Some(motivation::BudgetPool {
                total: self.outcome_total,
                ..self.budget
            }),
            outcome_evals_used: self.count,
            emergency_evals_used: self.emergency_count,
            explorations_used: 0,
            backoff_until: None,
            existing_eval_ids: self.entries.clone(),
            counter_key: Some(self.key.logical_counter_key()),
        })
    }

    fn reserve_read(
        &mut self,
        request: Request,
        state: ControlState,
        cost: Budget,
    ) -> Result<(), Error> {
        let admission = motivation::admit_evaluation(
            &motivation::EvalRequest {
                eval_id: self.eval_id(request.evaluation_id),
                outcome_key: Some(self.key),
                priority: request.priority,
                request_budget: cost,
                is_exploration: false,
                permitted: true,
                control_state: state,
                now: Some(request.now),
            },
            Some(&self.config),
            &self.snapshot()?,
        )?;
        let motivation::EvalAdmission::ContinueExisting { extra_reserved, .. } = admission else {
            return Err(Error::Invalid);
        };
        self.budget.pending_reserved = self.budget.pending_reserved.checked_add(extra_reserved)?;
        Ok(())
    }

    fn settle_read(
        &mut self,
        id: motivation::EvaluationId,
        cost: Budget,
        measured: bool,
    ) -> Result<(), Error> {
        let zero = Budget::default();
        let (actual, unknown) = if measured { (cost, zero) } else { (zero, cost) };
        self.settle_usage(id, cost, actual, unknown, false)
    }

    fn settle_usage(
        &mut self,
        id: motivation::EvaluationId,
        cost: Budget,
        actual: Budget,
        unknown: Budget,
        model_called: bool,
    ) -> Result<(), Error> {
        let usage = motivation::settle_evaluation(
            id,
            motivation::SettlementPlan::LinkedToOutcome(self.key),
            cost,
            actual,
            unknown,
            model_called,
        )?;
        self.budget.used = self
            .budget
            .used
            .checked_add(usage.charged.remaining(usage.retained_unknown)?)?;
        self.budget.pending_reserved = self
            .budget
            .pending_reserved
            .remaining(cost)?
            .checked_add(usage.retained_unknown)?;
        Ok(())
    }

    fn transition_move(&mut self, key: u64, event: ActionEvent) -> Result<ActionState, Error> {
        let action = self.moves.get_mut(&key).ok_or(Error::Invalid)?;
        action.state = action.state.apply(event).ok_or(Error::Invalid)?;
        Ok(action.state)
    }

    fn transition_goal(&mut self, id: u64, event: GoalEvent) -> Result<(), Error> {
        let goal = self
            .goals
            .iter_mut()
            .find_map(|(_, goal)| (goal.id == id).then_some(goal))
            .ok_or(Error::Invalid)?;
        let change = goal.state.apply(event).ok_or(Error::Invalid)?;
        if goal.state == GoalState::Held {
            for action in self.moves.values_mut().filter(|m| m.goal_id == id) {
                action.held_attempt = None;
            }
        }
        goal.state = match change {
            GoalChange::Direct(state) | GoalChange::AtomicViaActive { end: state, .. } => state,
        };
        Ok(())
    }

    fn goal_effect(&self, goal_id: u64) -> kernel::Effect {
        let mut effect = if self.task_blocks(goal_id) {
            kernel::Effect::Unknown
        } else {
            kernel::Effect::NoChange
        };
        for action in self
            .moves
            .values()
            .filter(|action| action.goal_id == goal_id)
        {
            match action.state {
                ActionState::Review if action.partial => return kernel::Effect::Partial,
                ActionState::Review
                | ActionState::Started
                | ActionState::Checking
                | ActionState::NotRun => effect = kernel::Effect::Unknown,
                _ => {}
            }
        }
        effect
    }

    pub fn goal_state(&self, id: u64) -> Option<GoalState> {
        self.goals
            .iter()
            .find_map(|(_, goal)| (goal.id == id).then_some(goal.state))
    }

    /// Explicit synthetic recovery, not a wake signal. Old preparations are not reusable.
    pub fn recover_control(
        &mut self,
        state: ControlState,
        blocks: &memory::BlockSnapshot,
    ) -> Result<(), Error> {
        if let Some(reason) = state.blocker() {
            let _ = self.check_control(state);
            return Err(reason);
        }
        self.accept_block_head(blocks)?;
        if self.tasks.values().any(|task| {
            task.history
                .last()
                .is_none_or(|e| !e.succeeded() && !e.cancelled())
        }) || self.moves.values().any(|m| {
            matches!(
                m.state,
                ActionState::Started
                    | ActionState::Checking
                    | ActionState::Review
                    | ActionState::NotRun
            )
        }) {
            return Err(Error::Unknown);
        }
        if self.stopped || self.control_unknown {
            self.control_epoch = self.control_epoch.checked_add(1).ok_or(Error::Invalid)?;
            for action in self.moves.values_mut() {
                if let Some(cancelled) = action.state.apply(ActionEvent::CancelledBeforeStart) {
                    action.state = cancelled;
                }
            }
        }
        self.stopped = false;
        self.control_unknown = false;
        self.restart_cut = None;
        Ok(())
    }

    fn accept_block_head(&mut self, blocks: &memory::BlockSnapshot) -> Result<(), Error> {
        self.required_block_seq = self.required_block_seq.max(blocks.latest_seq);
        let latest =
            memory::validate_block_snapshot(blocks, None, None).map_err(|_| Error::Unknown)?;
        if Some(latest) < self.required_block_seq {
            return Err(Error::Unknown);
        }
        if let Some(previous) = &self.block_head {
            let previous_seq = previous.latest_seq.ok_or(Error::Unknown)?;
            if latest < previous_seq
                || (latest == previous_seq && blocks != previous)
                || blocks
                    .contiguous_from
                    .is_none_or(|first| first > previous_seq)
                || !previous.tombstones.is_subset(&blocks.tombstones)
                || !previous.revocations.is_subset(&blocks.revocations)
                || !previous
                    .blocked_revisions
                    .is_subset(&blocks.blocked_revisions)
            {
                return Err(Error::Unknown);
            }
        }
        self.block_head = Some(blocks.clone());
        Ok(())
    }

    fn check_control(&mut self, state: ControlState) -> Result<(), Error> {
        self.stopped |= state == ControlState::Stopped;
        self.control_unknown |= state == ControlState::Unknown;
        if self.stopped {
            return Err(Error::Stopped);
        }
        if self.control_unknown {
            return Err(Error::Unknown);
        }
        Ok(())
    }

    pub fn observed_count(&self) -> usize {
        self.observations.entries.len()
    }

    pub fn used(&self) -> Budget {
        self.budget
            .used
            .checked_add(self.other_used)
            .expect("admission bounds aggregate use")
    }

    pub fn reserved(&self) -> Budget {
        self.budget
            .pending_reserved
            .checked_add(self.other_reserved)
            .expect("admission bounds aggregate reservations")
    }

    pub fn sync_task(
        &mut self,
        key: u64,
        broker: &Broker,
        control: &Control,
        world: &World,
        trust: &Trust,
    ) -> Result<MoveSpec, Error> {
        let task = self.tasks.get(&key).ok_or(Error::Denied)?;
        let action = self.moves.get(&key).ok_or(Error::Invalid)?;
        let spec = action.spec;
        let started_at = action.started_at.ok_or(Error::Stale)?;
        if action.attempts != task.attempt
            || !matches!(
                action.state,
                ActionState::Checking
                    | ActionState::Review
                    | ActionState::Verified
                    | ActionState::Cancelled
            )
        {
            return Err(Error::Denied);
        }
        let (receipt, receiver) = trust.task_evidence(key, &task.pin)?;
        if !receipt.matches(&task.pin)
            || !receipt.issued_by(control)
            || receipt.key() != key
            || receipt.body() != task.body
            || receiver.disposition == Disposition::Pending
            || broker.disposition(control, key)? != receiver.disposition
        {
            return Err(Error::KeyConflict);
        }
        broker.check_task_receipt(control, world, receipt)?;
        let deadline = self
            .completed
            .get(&self.eval_id(spec.evaluation_id))
            .ok_or(Error::Invalid)?
            .request
            .outcome
            .deadline;
        let mut audit = TaskAudit {
            spec,
            body: task.body,
            attempt: task.attempt,
            started_at,
            deadline,
            grant_id: receipt.grant_id(),
            retry_count: receipt.retry_count(),
            copy: receipt.timing(Stage::Copy),
            removal: receipt.timing(Stage::Remove),
            receipt_state: receipt.state(),
            finding: receipt.finding(),
            receiver,
            used: receipt.used(),
            pending: receipt.pending(),
            settled: receipt.settled(),
            action: action.state,
            confirmed_at: None,
            closure: None,
        };
        if action.split_copy
            && !action.removal_attempted
            && (audit.removal.is_some()
                || audit.finding == Finding::Verified
                || audit.receipt_state == ActionState::Verified)
        {
            return Err(Error::Denied);
        }
        let now = world.now()?;
        if self.boot_id != Some(now.boot_id) || now.boot_id < started_at.boot_id {
            return Err(Error::Unknown);
        }
        let restored = now.boot_id > started_at.boot_id;
        audit.confirmed_at = audit.confirm(world, now);
        if audit.cancelled() && audit.receiver.goal == GoalState::Dropped {
            audit.closure = Some(HeldClosure::SeparateHumanAbandonment);
        }
        if audit.check_replay(
            task.history.last(),
            restored,
            self.goal_state(action.goal_id),
        )? {
            return Ok(spec);
        }
        // 정산과 두 종결을 한 사본에 반영한다.
        let mut next = self.clone();
        next.apply_task_movement(&mut audit)?;
        let goal = action.goal_id;
        let succeeded = audit.succeeded();
        if restored && succeeded {
            return Err(Error::Unknown);
        }
        if !succeeded && next.goal_state(goal) == Some(GoalState::Active) {
            next.transition_goal(goal, GoalEvent::Blocked)?;
            next.moves.get_mut(&key).ok_or(Error::Invalid)?.held_attempt = Some(task.attempt);
        }
        if let Some(reason) = audit.closure
            && next.goal_state(goal) == Some(GoalState::Held)
        {
            next.transition_goal(goal, GoalEvent::CloseHeld(reason))?;
        }
        next.tasks
            .get_mut(&key)
            .ok_or(Error::Invalid)?
            .history
            .push(audit);
        *self = next;
        Ok(spec)
    }

    fn apply_task_movement(&mut self, audit: &mut TaskAudit) -> Result<(), Error> {
        let Some(at) = audit.confirmed_at else {
            return Ok(());
        };
        let key = audit.spec.key;
        if audit.action == ActionState::Checking && audit.finding == Finding::Partial {
            audit.action = self.transition_move(key, ActionEvent::PartialEffect)?;
            self.moves.get_mut(&key).ok_or(Error::Invalid)?.partial = true;
        }
        let event = match audit.action {
            ActionState::Checking if audit.finding == Finding::Verified => {
                ActionEvent::VerificationProven
            }
            ActionState::Review if audit.finding == Finding::Partial && audit.cancelled() => {
                ActionEvent::ReconciledHumanAbandonment
            }
            _ => return Ok(()),
        };
        // 대조된 사본의 실제 바이트만 이동 예약에서 정산한다.
        let bytes = audit.body.item.bytes;
        let measured = Budget {
            read_bytes: bytes,
            write_bytes: bytes,
            ..Budget::default()
        };
        self.settle_effect_measurement(
            self.eval_id(audit.spec.evaluation_id),
            audit.spec,
            Some(measured),
        )?;
        audit.action = self.transition_move(key, event)?;
        if audit.action == ActionState::Verified {
            self.moves.get_mut(&key).ok_or(Error::Invalid)?.verified_at = Some(at);
        }
        Ok(())
    }
}
