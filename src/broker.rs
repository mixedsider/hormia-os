//! Deterministic, unprivileged execution broker for synthetic data only.

use crate::{
    adapters::{
        SyntheticItem,
        phase2::{Meter, Stage, Timing, World},
    },
    domain::{ActionEvent, ActionState, Budget, Error, Instant, Target, Task},
};
use std::{collections::BTreeMap, sync::Arc};

/// Canonical synthetic move input. Envelope key and execution authority are separate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Body {
    pub task: Task,
    pub item: SyntheticItem,
    pub source: Target,
    pub destination: Target,
    pub implementation: u16,
    pub contract: u16,
}

#[derive(Default)]
pub struct Broker {
    ledger: Snapshot,
    writer: u64,
    tail: Option<Tail>,
    issuer: Option<Arc<()>>,
}

#[derive(Clone, Default, PartialEq, Eq)]
struct Snapshot {
    sequence: u64,
    entries: BTreeMap<u64, Entry>,
    history: Vec<(u64, Entry)>,
}

#[derive(Clone)]
pub struct RecoveryImage {
    base: Snapshot,
    tail: Option<Tail>,
    issuer: Option<Arc<()>>,
}

impl RecoveryImage {
    pub fn sequence(&self) -> u64 {
        self.base.sequence
    }
}

#[derive(Clone)]
struct Tail {
    fence: Fence,
    next: Snapshot,
}

impl Snapshot {
    fn valid(&self) -> bool {
        u64::try_from(self.history.len()).ok() == Some(self.sequence)
            && self.history.iter().cloned().collect::<BTreeMap<_, _>>() == self.entries
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finding {
    Verified,
    NotRun,
    Partial,
    Unknown,
    Cancelled,
}

#[derive(Clone, PartialEq, Eq)]
struct Entry {
    body: Body,
    state: ActionState,
    grant_id: u64,
    used: Budget,
    retry_count: u64,
    held: Budget,
    window: Window,
    finding: Option<Finding>,
    evidence: [Option<Timing>; 2],
    handoff: Option<Handoff>,
    disposition: Disposition,
    accounted: bool,
}

struct Origin {
    issuer: Arc<()>,
    key: u64,
    body: Body,
    grant_id: u64,
    retry_count: u64,
}

// 결속마다 별개의 주소를 보존한다.
#[derive(Clone)]
pub(crate) struct Handoff(Arc<Origin>);

impl PartialEq for Handoff {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Handoff {}

impl Handoff {
    fn matches(&self, issuer: &Arc<()>, key: u64, entry: &Entry) -> bool {
        let pin = &self.0;
        Arc::ptr_eq(&pin.issuer, issuer)
            && pin.key == key
            && pin.body == entry.body
            && pin.grant_id == entry.grant_id
            && pin.retry_count == entry.retry_count
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Abandonment {
    pub operator: u64,
    pub rationale: u64,
    pub residual_risk: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disposition {
    Pending,
    Accepted,
    Held(Error),
    Abandoned(Abandonment),
}

// 영수증은 실행 권한이 아니다.
#[derive(Clone)]
pub struct ExecutionReceipt {
    issuer: Arc<()>,
    key: u64,
    entry: Entry,
    finding: Finding,
}

impl ExecutionReceipt {
    pub fn key(&self) -> u64 {
        self.key
    }
    pub fn body(&self) -> Body {
        self.entry.body
    }
    pub fn grant_id(&self) -> u64 {
        self.entry.grant_id
    }
    pub fn retry_count(&self) -> u64 {
        self.entry.retry_count
    }
    pub fn state(&self) -> ActionState {
        self.entry.state
    }
    pub fn finding(&self) -> Finding {
        self.finding
    }
    pub fn used(&self) -> Budget {
        self.entry.used
    }
    pub fn pending(&self) -> Budget {
        self.entry.held
    }
    pub fn settled(&self) -> bool {
        self.entry.accounted && self.entry.held == Budget::default()
    }
    pub fn timing(&self, stage: Stage) -> Option<(Instant, Option<Instant>)> {
        let t = self.entry.evidence[match stage {
            Stage::Copy => 0,
            Stage::Remove => 1,
        }]?;
        Some((t.call, t.durable))
    }
    pub fn issued_by(&self, control: &Control) -> bool {
        Arc::ptr_eq(&self.issuer, &control.issuer)
    }
    pub(crate) fn matches(&self, pin: &Handoff) -> bool {
        self.entry.handoff.as_ref() == Some(pin) && pin.matches(&self.issuer, self.key, &self.entry)
    }
}

pub struct Lease {
    issuer: Arc<()>,
    id: u64,
    body: Body,
    fence: Fence,
    window: Window,
}

impl Lease {
    pub(crate) fn policy_version(&self) -> u64 {
        self.fence.policy_version
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Window {
    boot: u64,
    start: u64,
    deadline: u64,
}

impl Window {
    fn contains(self, at: Instant) -> bool {
        at.boot_id == self.boot && (self.start..self.deadline).contains(&at.ms)
    }

    fn durable(self, t: Timing) -> Result<Instant, Error> {
        let done = t.durable.ok_or(Error::Unknown)?;
        if done.boot_id != t.call.boot_id || done.ms < t.call.ms {
            return Err(Error::Unknown);
        }
        if !self.contains(t.call) || !self.contains(done) {
            return Err(Error::Partial);
        }
        Ok(done)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Epoch {
    pub control_seq: u64,
    pub stop_generation: u64,
}

pub struct ResumeConfirmation {
    issuer: Arc<()>,
    id: u64,
    epoch: Epoch,
}

#[derive(Clone, Copy)]
pub struct ResumeRequest<'a> {
    pub id: u64,
    pub version: Option<u16>,
    pub expected: Epoch,
    pub confirmation: Option<&'a ResumeConfirmation>,
}

#[derive(PartialEq, Eq)]
struct ResumeInput {
    version: Option<u16>,
    expected: Epoch,
    confirmation: Option<(u64, Epoch, bool)>,
}

struct ResumeRecord {
    input: ResumeInput,
    bound: Option<Epoch>,
}

enum ResumeFailure {
    Conflict,
    Migration,
    Preconditions,
}

impl From<ResumeFailure> for Error {
    fn from(reason: ResumeFailure) -> Self {
        match reason {
            ResumeFailure::Conflict => Self::Invalid,
            ResumeFailure::Migration => Self::Unavailable,
            ResumeFailure::Preconditions => Self::Denied,
        }
    }
}

// Copied at grant, start proposal and checkpoint creation. The policy is
// independent of the revision that also fences a return to an earlier version.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Fence {
    epoch: Epoch,
    block_seq: u64,
    policy_version: u64,
}

pub struct StartProposal {
    issuer: Arc<()>,
    previous: Snapshot,
    fence: Fence,
    key: u64,
}

/// The trusted synthetic supervisor owns grants and the latest checkpoint, outside
/// the broker snapshot. Constructed and driven by the harness, never by a proposal.
pub struct Control {
    issuer: Arc<()>,
    issued: u64,
    fence: Fence,
    stopped: bool,
    world: Option<Arc<()>>,
    writer: u64,
    read_only: bool,
    fail_at: Option<u64>,
    interrupt_at: Option<u64>,
    lose_response_at: Option<u64>,
    stored_schema: Option<u16>,
    migration: bool,
    execution_window: Window,
    confirmation_id: u64,
    resume_log: BTreeMap<u64, ResumeRecord>,
    audit_binding: Option<(u64, Epoch)>,
    fail_resume_audit: bool,
    purpose_limits: BTreeMap<u64, Budget>,
    task_limits: BTreeMap<(u64, u64), Budget>,
    confirmed: Snapshot,
}

impl Control {
    pub fn new(
        purposes: impl IntoIterator<Item = (u64, Budget)>,
        tasks: impl IntoIterator<Item = ((u64, u64), Budget)>,
    ) -> Self {
        Self {
            issuer: Arc::new(()),
            issued: 0,
            fence: Fence {
                epoch: Epoch::default(),
                block_seq: 0,
                policy_version: 1,
            },
            stopped: false,
            world: None,
            writer: 0,
            read_only: false,
            fail_at: None,
            interrupt_at: None,
            lose_response_at: None,
            stored_schema: Some(2),
            migration: false,
            execution_window: Window {
                boot: 1,
                start: 0,
                deadline: 60,
            },
            confirmation_id: 0,
            resume_log: BTreeMap::new(),
            audit_binding: None,
            fail_resume_audit: false,
            purpose_limits: purposes.into_iter().collect(),
            task_limits: tasks.into_iter().collect(),
            confirmed: Snapshot::default(),
        }
    }

    pub fn grant(&mut self, body: Body) -> Result<Lease, Error> {
        self.running()?;
        if !self
            .task_limits
            .contains_key(&(body.task.purpose_id, body.task.task_id))
            || !self.purpose_limits.contains_key(&body.task.purpose_id)
        {
            return Err(Error::Denied);
        }
        if body.source.id == body.destination.id || body.implementation != 1 || body.contract != 1 {
            return Err(Error::Invalid);
        }
        self.issued = self.issued.checked_add(1).ok_or(Error::Unavailable)?;
        Ok(Lease {
            issuer: Arc::clone(&self.issuer),
            id: self.issued,
            body,
            fence: self.fence,
            window: self.execution_window,
        })
    }

    pub fn bind_world(&mut self, world: &World) -> Result<(), Error> {
        if self.world.is_some() || self.confirmed.sequence != 0 || self.issued != 0 {
            return Err(Error::Stale);
        }
        self.world = Some(Arc::clone(world.identity()));
        Ok(())
    }

    fn world(&self, world: &World) -> Result<(), Error> {
        if !self
            .world
            .as_ref()
            .is_some_and(|id| Arc::ptr_eq(id, world.identity()))
        {
            return Err(Error::Denied);
        }
        Ok(())
    }

    fn authorize(&self, body: Body, lease: Option<&Lease>) -> Result<u64, Error> {
        let lease = lease.ok_or(Error::Denied)?;
        if !Arc::ptr_eq(&self.issuer, &lease.issuer) || body != lease.body {
            return Err(Error::Denied);
        }
        self.running()?;
        if lease.fence != self.fence {
            return Err(Error::Stale);
        }
        Ok(lease.id)
    }

    fn running(&self) -> Result<(), Error> {
        self.control_read()?;
        if self.stopped {
            return Err(Error::Stopped);
        }
        if self.migration {
            return Err(ResumeFailure::Migration.into());
        }
        Ok(())
    }

    fn control_read(&self) -> Result<(), Error> {
        if self.read_only || self.stored_schema != Some(2) {
            return Err(Error::Unavailable);
        }
        if let Some((id, epoch)) = self.audit_binding
            && self.resume_log.get(&id).and_then(|record| record.bound) != Some(epoch)
        {
            return Err(Error::Unavailable);
        }
        Ok(())
    }

    pub fn epoch(&self) -> Epoch {
        self.fence.epoch
    }

    /// Trusted synthetic policy transition. Control starts at version 1 and
    /// revokes all outstanding grants only when the version changes.
    pub fn set_policy_version(&mut self, version: u64) -> Result<(), Error> {
        self.control_read()?;
        if version == 0 {
            return Err(Error::Invalid);
        }
        if version != self.fence.policy_version {
            self.invalidate()?;
            self.fence.policy_version = version;
        }
        Ok(())
    }

    /// Replace the trusted virtual window and invalidate all older leases.
    pub fn set_execution_window(&mut self, start: Instant, deadline: Instant) -> Result<(), Error> {
        self.control_read()?;
        if start.boot_id != deadline.boot_id || start.ms >= deadline.ms {
            return Err(Error::Invalid);
        }
        if start.boot_id < self.execution_window.boot {
            return Err(Error::Stale);
        }
        self.invalidate()?;
        self.execution_window = Window {
            boot: start.boot_id,
            start: start.ms,
            deadline: deadline.ms,
        };
        Ok(())
    }

    /// Only a trusted synthetic control event can set or clear this marker.
    /// Clearing it does not release the stop latch.
    pub fn set_migration_marker(&mut self, active: bool) -> Result<(), Error> {
        self.control_read()?;
        self.invalidate()?;
        self.migration = active;
        if active {
            self.stopped = true;
        }
        Ok(())
    }

    /// Trusted fixture input for independent control-storage failure/recovery.
    pub fn set_stored_control_version(&mut self, version: Option<u16>) {
        self.stored_schema = version;
        if version != Some(2) {
            self.stopped = true;
        }
    }

    pub fn fail_next_resume_audit(&mut self) {
        self.fail_resume_audit = true;
    }

    /// Trusted human simulator. Issuing confirmation does not mutate either epoch.
    pub fn confirm_resume(&mut self) -> Result<ResumeConfirmation, Error> {
        self.control_read()?;
        if !self.stopped {
            return Err(ResumeFailure::Conflict.into());
        }
        self.confirmation_id = self
            .confirmation_id
            .checked_add(1)
            .ok_or(Error::Unavailable)?;
        Ok(ResumeConfirmation {
            issuer: Arc::clone(&self.issuer),
            id: self.confirmation_id,
            epoch: self.epoch(),
        })
    }

    /// `authenticated` is the synthetic local operator verdict, not model input.
    /// No detailed verdict is observable before it is true.
    pub fn resume(
        &mut self,
        broker: &Broker,
        authenticated: bool,
        request: ResumeRequest<'_>,
    ) -> Result<(), Error> {
        if !authenticated {
            return Err(Error::Denied);
        }
        let input = ResumeInput {
            version: request.version,
            expected: request.expected,
            confirmation: request
                .confirmation
                .map(|c| (c.id, c.epoch, Arc::ptr_eq(&c.issuer, &self.issuer))),
        };
        if let Some(prior) = self.resume_log.get(&request.id) {
            if prior.input != input {
                return Err(Error::KeyConflict);
            }
            if let Some(bound) = prior.bound {
                broker.latest(self)?;
                self.running()?;
                if self.epoch() != bound || self.audit_binding != Some((request.id, bound)) {
                    return Err(Error::Stale);
                }
                return Ok(());
            }
        } else {
            self.resume_log
                .insert(request.id, ResumeRecord { input, bound: None });
        }
        if request.version != Some(1) || request.id == 0 {
            return Err(Error::Invalid);
        }
        let confirmation = request.confirmation.ok_or(Error::Invalid)?;
        if !Arc::ptr_eq(&self.issuer, &confirmation.issuer) {
            return Err(Error::Invalid);
        }
        self.control_read()?;
        if self.migration {
            return Err(ResumeFailure::Migration.into());
        }
        // An unverified independent baseline takes precedence over generation
        // comparisons and state conflicts, even for an otherwise well-formed request.
        broker.latest(self)?;
        let present = self.epoch();
        if confirmation.epoch != present || request.expected != present {
            return Err(Error::Stale);
        }
        if !self.stopped {
            return Err(ResumeFailure::Conflict.into());
        }
        if self.world.is_none()
            || self.confirmed.entries.values().any(|e| {
                matches!(
                    e.state,
                    ActionState::Prepared | ActionState::Started | ActionState::Checking
                )
            })
        {
            return Err(ResumeFailure::Preconditions.into());
        }
        if std::mem::take(&mut self.fail_resume_audit) {
            return Err(Error::Unavailable);
        }
        let after = Epoch {
            control_seq: present
                .control_seq
                .checked_add(1)
                .ok_or(Error::Unavailable)?,
            stop_generation: present.stop_generation,
        };
        // Atomic synthetic transaction: confirmation, expected and live pairs above
        // share this exclusive owner; activate only after both records are bound.
        self.resume_log
            .get_mut(&request.id)
            .ok_or(Error::Unavailable)?
            .bound = Some(after);
        self.audit_binding = Some((request.id, after));
        self.fence.epoch = after;
        self.stopped = false;
        Ok(())
    }

    pub fn stop(&mut self) -> Result<(), Error> {
        self.stopped = true;
        let epoch = self.fence.epoch;
        self.fence.epoch = Epoch {
            control_seq: epoch.control_seq.checked_add(1).ok_or(Error::Unavailable)?,
            stop_generation: epoch
                .stop_generation
                .checked_add(1)
                .ok_or(Error::Unavailable)?,
        };
        Ok(())
    }

    pub fn invalidate(&mut self) -> Result<(), Error> {
        let Some((control_seq, block_seq)) = self
            .fence
            .epoch
            .control_seq
            .checked_add(1)
            .zip(self.fence.block_seq.checked_add(1))
        else {
            self.stopped = true;
            return Err(Error::Unavailable);
        };
        self.fence.epoch.control_seq = control_seq;
        self.fence.block_seq = block_seq;
        Ok(())
    }

    /// Inject one failure before the named checkpoint can be committed.
    pub fn fail_record_at(&mut self, sequence: u64) {
        self.fail_at = Some(sequence);
    }

    /// Persist the candidate without ever sending the confirm CAS.
    pub fn interrupt_checkpoint_at(&mut self, sequence: u64) {
        self.interrupt_at = Some(sequence);
    }

    /// Persist and confirm the candidate, but do not let the writer observe the response.
    pub fn lose_checkpoint_response_at(&mut self, sequence: u64) {
        self.lose_response_at = Some(sequence);
    }

    fn confirm_checkpoint(
        &mut self,
        writer: u64,
        previous: &Snapshot,
        tail: &Tail,
    ) -> Result<(), Error> {
        self.control_read()?;
        if self.writer != writer || self.confirmed != *previous || tail.fence != self.fence {
            return Err(Error::Stale);
        }
        self.confirmed = tail.next.clone();
        Ok(())
    }
}

impl Broker {
    pub(crate) fn task_pin(
        &self,
        control: &Control,
        world: &World,
        key: u64,
        body: Body,
    ) -> Result<Handoff, Error> {
        self.latest(control)?;
        control.running()?;
        control.world(world)?;
        let entry = self.ledger.entries.get(&key).ok_or(Error::KeyConflict)?;
        let pin = entry.handoff.as_ref().ok_or(Error::KeyConflict)?;
        if !pin.matches(&control.issuer, key, entry)
            || entry.body != body
            || entry.state != ActionState::Started
            || entry.disposition != Disposition::Pending
            || entry.grant_id == 0
            || entry.evidence != [None, None]
            || !world.matches(body)
            || [Stage::Copy, Stage::Remove]
                .into_iter()
                .any(|stage| world.timing(key, entry.grant_id, stage).is_some())
        {
            return Err(Error::Stale);
        }
        Ok(pin.clone())
    }
    pub(crate) fn bind_move(
        &mut self,
        control: &mut Control,
        world: &World,
        key: u64,
        expected: Body,
        receiver: &mut Option<Handoff>,
    ) -> Result<(), Error> {
        self.latest(control)?;
        control.world(world)?;
        let mut entry = self
            .ledger
            .entries
            .get(&key)
            .ok_or(Error::KeyConflict)?
            .clone();
        if entry.body != expected
            || receiver
                .as_ref()
                .is_some_and(|p| !p.matches(&control.issuer, key, &entry))
        {
            return Err(Error::KeyConflict);
        }
        if entry.handoff.is_some() {
            return (entry.handoff.as_ref() == receiver.as_ref())
                .then_some(())
                .ok_or(Error::KeyConflict);
        }
        control.running()?;
        if entry.state != ActionState::Started
            || !world.matches(expected)
            || [Stage::Copy, Stage::Remove]
                .into_iter()
                .any(|stage| world.timing(key, entry.grant_id, stage).is_some())
        {
            return Err(Error::Stale);
        }
        // 응답 유실에도 같은 수신자만 재시도한다.
        let pin = receiver.get_or_insert_with(|| {
            Handoff(Arc::new(Origin {
                issuer: Arc::clone(&control.issuer),
                key,
                body: expected,
                grant_id: entry.grant_id,
                retry_count: entry.retry_count,
            }))
        });
        entry.handoff = Some(pin.clone());
        self.record(control, key, entry)
    }

    pub(crate) fn check_task_receipt(
        &self,
        control: &Control,
        world: &World,
        receipt: &ExecutionReceipt,
    ) -> Result<(), Error> {
        control.world(world)?;
        let entry = self
            .ledger
            .entries
            .get(&receipt.key())
            .ok_or(Error::KeyConflict)?;
        let state = if matches!(entry.disposition, Disposition::Abandoned(_)) {
            ActionState::Cancelled
        } else {
            receipt.state()
        };
        if entry.state != state
            || entry.handoff != receipt.entry.handoff
            || entry.body != receipt.body()
            || entry.grant_id != receipt.grant_id()
            || entry.retry_count != receipt.retry_count()
            || entry.evidence != receipt.entry.evidence
            || entry.finding != Some(receipt.finding())
            || entry.used != receipt.used()
            || entry.held != receipt.pending()
            || entry.accounted != receipt.entry.accounted
        {
            return Err(Error::KeyConflict);
        }
        Ok(())
    }
    pub fn receipt(&self, control: &Control, key: u64) -> Result<ExecutionReceipt, Error> {
        self.latest(control)?;
        let entry = self.ledger.entries.get(&key).ok_or(Error::KeyConflict)?;
        if !matches!(entry.state, ActionState::Verified | ActionState::Review) {
            return Err(Error::Stale);
        }
        Ok(ExecutionReceipt {
            issuer: Arc::clone(&control.issuer),
            key,
            entry: entry.clone(),
            finding: entry.finding.ok_or(Error::Unknown)?,
        })
    }

    pub fn disposition(&self, control: &Control, key: u64) -> Result<Disposition, Error> {
        self.latest(control)?;
        self.ledger
            .entries
            .get(&key)
            .filter(|e| e.handoff.is_some())
            .map(|e| e.disposition)
            .ok_or(Error::KeyConflict)
    }

    pub(crate) fn acknowledge(
        &mut self,
        control: &mut Control,
        receipt: &ExecutionReceipt,
        audit: Option<Abandonment>,
    ) -> Result<Disposition, Error> {
        self.latest(control)?;
        let key = receipt.key;
        let current = self.ledger.entries.get(&key).ok_or(Error::KeyConflict)?;
        let mut next = receipt.entry.clone();
        if !receipt.issued_by(control) || next.handoff.is_none() || next.handoff != current.handoff
        {
            return Err(Error::KeyConflict);
        }
        if let Disposition::Abandoned(prior) = current.disposition {
            return (audit == Some(prior))
                .then_some(current.disposition)
                .ok_or(Error::KeyConflict);
        }
        next.disposition = current.disposition;
        if &next != current {
            return Err(Error::KeyConflict);
        }
        next.disposition = if let Some(a) = audit {
            if [a.operator, a.rationale, a.residual_risk].contains(&0) {
                return Err(Error::Invalid);
            }
            if next.state != ActionState::Review
                || receipt.finding != Finding::Partial
                || !matches!(next.evidence, [Some(_), None])
                || !receipt.settled()
            {
                return Err(Error::Denied);
            }
            next.state = next
                .state
                .apply(ActionEvent::ReconciledHumanAbandonment)
                .ok_or(Error::Stale)?;
            Disposition::Abandoned(a)
        } else {
            if current.disposition != Disposition::Pending {
                return Ok(current.disposition);
            }
            control.running()?;
            match receipt.finding {
                Finding::Verified
                    if next.state == ActionState::Verified
                        && receipt.settled()
                        && matches!(next.evidence, [Some(_), Some(_)]) =>
                {
                    Disposition::Accepted
                }
                Finding::Partial => Disposition::Held(Error::Partial),
                _ => Disposition::Held(Error::Unknown),
            }
        };
        let outcome = next.disposition;
        self.record(control, key, next)?;
        Ok(outcome)
    }
    pub fn prepare(
        &mut self,
        control: &mut Control,
        key: u64,
        body: Body,
        reservation: Budget,
        lease: Option<&Lease>,
    ) -> Result<ActionState, Error> {
        let grant_id = control.authorize(body, lease)?;
        self.latest(control)?;
        if let Some(entry) = self.ledger.entries.get(&key) {
            return if entry.body == body {
                Ok(entry.state)
            } else {
                Err(Error::KeyConflict)
            };
        }
        if self.ledger.entries.values().any(|entry| {
            entry.body == body
                || (entry.body.task == body.task
                    && matches!(entry.disposition, Disposition::Abandoned(_)))
        }) {
            return Err(Error::KeyConflict);
        }
        self.reserve(control, key, body, reservation)?;
        self.record(
            control,
            key,
            Entry {
                body,
                state: ActionState::Prepared,
                grant_id,
                used: Budget::default(),
                retry_count: 0,
                held: reservation,
                window: lease.ok_or(Error::Denied)?.window,
                finding: None,
                evidence: [None, None],
                handoff: None,
                disposition: Disposition::Pending,
                accounted: false,
            },
        )?;
        Ok(ActionState::Prepared)
    }

    pub fn retry(
        &mut self,
        control: &mut Control,
        key: u64,
        reservation: Budget,
        lease: &Lease,
    ) -> Result<ActionState, Error> {
        self.latest(control)?;
        let mut entry = self.ledger.entries.get(&key).ok_or(Error::Denied)?.clone();
        let grant_id = control.authorize(entry.body, Some(lease))?;
        if entry.state != ActionState::NotRun
            || entry.handoff.is_some()
            || grant_id <= entry.grant_id
            || entry.held != Budget::default()
        {
            return Err(Error::Stale);
        }
        if reservation == Budget::default() {
            return Err(Error::Budget);
        }
        let retry_charge = Budget {
            retries: 1,
            ..Budget::default()
        };
        self.reserve(
            control,
            key,
            entry.body,
            reservation.checked_add(retry_charge)?,
        )?;
        entry.state = ActionState::Prepared;
        entry.grant_id = grant_id;
        entry.window = lease.window;
        entry.retry_count = entry.retry_count.checked_add(1).ok_or(Error::Budget)?;
        entry.held = reservation;
        entry.finding = None;
        entry.evidence = [None, None];
        self.record(control, key, entry)?;
        Ok(ActionState::Prepared)
    }

    pub fn state(&self, key: u64) -> Option<ActionState> {
        Some(self.ledger.entries.get(&key)?.state)
    }

    pub(crate) fn pending_admission(&self, key: u64) -> bool {
        self.tail
            .as_ref()
            .is_some_and(|tail| tail.next.entries.contains_key(&key))
    }

    pub fn finding(&self, key: u64) -> Option<Finding> {
        self.ledger.entries.get(&key)?.finding
    }

    pub fn snapshot(&self) -> RecoveryImage {
        RecoveryImage {
            base: self.ledger.clone(),
            tail: self.tail.clone(),
            issuer: self.issuer.clone(),
        }
    }

    /// Reconstruct against the supervisor's independent latest checkpoint. A failed
    /// reconstruction cannot reset accounting or leave another writer able to start.
    pub fn restore(image: RecoveryImage, control: &mut Control) -> Result<Self, Error> {
        control.stopped = true;
        control.read_only = true;
        control.writer = control.writer.checked_add(1).ok_or(Error::Unavailable)?;
        control.fence.epoch.control_seq = control
            .fence
            .epoch
            .control_seq
            .checked_add(1)
            .ok_or(Error::Unavailable)?;
        let same_issuer = image
            .issuer
            .as_ref()
            .map_or(image.base.sequence == 0 && image.tail.is_none(), |id| {
                Arc::ptr_eq(id, &control.issuer)
            });
        if control.stored_schema != Some(2) || !image.base.valid() || !same_issuer {
            return Err(Error::Unavailable);
        }
        let checked = if let Some(tail) = image.tail {
            if image.base.sequence.checked_add(1) != Some(tail.next.sequence)
                || !tail.next.valid()
                || !tail.next.history.starts_with(&image.base.history)
            {
                return Err(Error::Unavailable);
            }
            if tail.next == control.confirmed {
                tail.next // Confirmed; do not repeat the CAS.
            } else if image.base == control.confirmed
                && tail.fence.block_seq == control.fence.block_seq
            {
                // A single, never-confirmed candidate cannot have gated an effect:
                // `latest` requires no outstanding tail and a confirmed reread.
                image.base
            } else {
                return Err(Error::Unavailable);
            }
        } else {
            if control.confirmed != image.base {
                return Err(Error::Unavailable);
            }
            image.base
        };
        control.read_only = false;
        Ok(Self {
            ledger: checked,
            writer: control.writer,
            tail: None,
            issuer: Some(Arc::clone(&control.issuer)),
        })
    }

    /// Read-only candidate from the bound physical oracle and the local image.
    /// An unavailable checkpoint permits positive evidence of a partial effect,
    /// not proof of non-execution, final success or any ledger mutation.
    pub fn reconcile(&self, control: &Control, world: &World, key: u64) -> Result<Finding, Error> {
        control.world(world)?;
        if !self
            .issuer
            .as_ref()
            .is_some_and(|id| Arc::ptr_eq(id, &control.issuer))
        {
            return Err(Error::Denied);
        }
        let mut entry = self.ledger.entries.get(&key).ok_or(Error::Denied)?.clone();
        let live = matches!(entry.state, ActionState::Started | ActionState::Checking);
        let finding = match entry.state {
            ActionState::Prepared => Finding::Cancelled,
            ActionState::Started | ActionState::Checking => entry.recheck(world, key),
            _ => entry.finding.unwrap_or(Finding::Unknown),
        };
        if self.latest(control).is_ok() || (live && finding == Finding::Partial) {
            Ok(finding)
        } else {
            Ok(Finding::Unknown)
        }
    }

    /// Recheck the evidence on the current confirmed checkpoint and persist a
    /// disposition. No prior diagnostic candidate grants authority to commit.
    pub fn confirm_reconciliation(
        &mut self,
        control: &mut Control,
        world: &World,
        key: u64,
    ) -> Result<ActionState, Error> {
        control.world(world)?;
        self.latest(control)?;
        let mut entry = self.ledger.entries.get(&key).ok_or(Error::Denied)?.clone();
        match entry.state {
            ActionState::Prepared => {
                entry.finding = Some(Finding::Cancelled);
                entry.state = ActionState::Cancelled;
                entry.held = Budget::default();
            }
            ActionState::Started | ActionState::Checking => {
                if entry.state == ActionState::Started {
                    entry.state = ActionState::Checking;
                    self.record(control, key, entry.clone())?;
                }
                let finding = entry.recheck(world, key);
                entry.finding = Some(finding);
                entry.state = match finding {
                    Finding::Verified => ActionState::Verified,
                    Finding::NotRun => ActionState::NotRun,
                    _ => ActionState::Review,
                };
                let (used, unknown) = if finding == Finding::NotRun {
                    (Budget::default(), Budget::default())
                } else {
                    let copy = world
                        .meter(key, entry.grant_id, Stage::Copy)
                        .unwrap_or(Meter::Unavailable);
                    let removal = world.meter(key, entry.grant_id, Stage::Remove);
                    // 잔여량이 0이어도 부분 측정은 확정값이 아니다.
                    entry.accounted = match (entry.evidence, copy, removal) {
                        ([Some(_), None], Meter::Exact(used), None) => {
                            entry.held.remaining(used).is_ok()
                        }
                        ([Some(_), Some(_)], Meter::Exact(first), Some(Meter::Exact(total))) => {
                            total.remaining(first).is_ok() && entry.held.remaining(total).is_ok()
                        }
                        _ => false,
                    };
                    settle(entry.held, copy, removal)
                };
                entry.used = used;
                entry.held = unknown;
            }
            state => return Ok(state),
        }
        let state = entry.state;
        self.record(control, key, entry)?;
        Ok(state)
    }

    /// Each tiny in-memory handoff is exclusive with respect to the independent
    /// control owner. There is no long I/O inside this synthetic boundary.
    pub fn effect(
        &mut self,
        control: &mut Control,
        world: &mut World,
        key: u64,
        lease: &Lease,
        stage: Stage,
    ) -> Result<(), Error> {
        control.world(world)?;
        self.latest(control)?;
        let entry = self.ledger.entries.get(&key).ok_or(Error::Denied)?;
        if control.authorize(entry.body, Some(lease))? != entry.grant_id {
            return Err(Error::Denied);
        }
        if entry.state != ActionState::Started {
            return Err(Error::Stale);
        }
        world.permits_effect(entry.body)?;
        let now = world.now()?;
        if !entry.window.contains(now) {
            return Err(Error::Stale);
        }
        if stage == Stage::Remove {
            let copy = world
                .timing(key, entry.grant_id, Stage::Copy)
                .ok_or(Error::Stale)?;
            if now.ms < entry.window.durable(copy)?.ms {
                return Err(Error::Stale);
            }
            if entry.evidence[0] != Some(copy) {
                return Err(Error::Unavailable);
            }
            match world.meter(key, entry.grant_id, Stage::Copy) {
                Some(Meter::Exact(used)) => {
                    entry.held.remaining(used)?;
                }
                _ => return Err(Error::Unknown),
            }
        }
        self.check_limits(control, entry.body, Budget::default())?;
        let evidence = world.apply(key, entry.grant_id, stage, now)?;
        entry.window.durable(evidence)?;
        let mut updated = entry.clone();
        updated.evidence[match stage {
            Stage::Copy => 0,
            Stage::Remove => 1,
        }] = Some(evidence);
        self.record(control, key, updated)
    }

    pub fn propose_start(
        &self,
        control: &Control,
        key: u64,
        lease: &Lease,
    ) -> Result<StartProposal, Error> {
        self.latest(control)?;
        let entry = self.ledger.entries.get(&key).ok_or(Error::Denied)?;
        if control.authorize(entry.body, Some(lease))? != entry.grant_id {
            return Err(Error::Denied);
        }
        if entry.state != ActionState::Prepared {
            return Err(Error::Stale);
        }
        Ok(StartProposal {
            issuer: Arc::clone(&control.issuer),
            previous: self.ledger.clone(),
            fence: control.fence,
            key,
        })
    }

    pub fn confirm_start(
        &mut self,
        control: &mut Control,
        world: &World,
        proposal: StartProposal,
    ) -> Result<ActionState, Error> {
        control.running()?;
        control.world(world)?;
        // The independent control owner compares the previous checkpoint and block
        // fence in the same synchronous operation that publishes the next checkpoint.
        if !Arc::ptr_eq(&control.issuer, &proposal.issuer)
            || proposal.previous != control.confirmed
            || proposal.previous != self.ledger
            || proposal.fence.epoch.stop_generation != control.fence.epoch.stop_generation
            || proposal.fence.policy_version != control.fence.policy_version
        {
            return Err(Error::Stale);
        }
        self.latest(control)?;
        let mut entry = self
            .ledger
            .entries
            .get(&proposal.key)
            .ok_or(Error::Stale)?
            .clone();
        let window_replaced = entry.window != control.execution_window;
        if !window_replaced && proposal.fence != control.fence {
            return Err(Error::Stale);
        }
        let physical = world.observe();
        if window_replaced
            || world.permits_effect(entry.body).is_err()
            || !world.now().is_ok_and(|now| entry.window.contains(now))
            || physical.source != Some(entry.body.item)
            || physical.destination.is_some()
            || self
                .check_limits(control, entry.body, Budget::default())
                .is_err()
        {
            // The still-current Prepared checkpoint proves the effect was never
            // handed off. Prior retry charges are not part of this reservation.
            entry.state = ActionState::Cancelled;
            entry.finding = Some(Finding::Cancelled);
            entry.held = Budget::default();
            self.record(control, proposal.key, entry)?;
            return Ok(ActionState::Cancelled);
        }
        entry.state = ActionState::Started;
        self.record(control, proposal.key, entry)?;
        Ok(ActionState::Started)
    }

    fn latest(&self, control: &Control) -> Result<(), Error> {
        control.control_read()?;
        if control.migration {
            return Err(ResumeFailure::Migration.into());
        }
        if self.tail.is_some()
            || self.writer != control.writer
            || self.ledger != control.confirmed
            || self
                .issuer
                .as_ref()
                .is_some_and(|id| !Arc::ptr_eq(id, &control.issuer))
        {
            return Err(Error::Unavailable);
        }
        Ok(())
    }

    fn record(&mut self, control: &mut Control, key: u64, entry: Entry) -> Result<(), Error> {
        self.latest(control)?;
        let mut candidate = self.ledger.clone();
        candidate.sequence = candidate
            .sequence
            .checked_add(1)
            .ok_or(Error::Unavailable)?;
        if control.fail_at == Some(candidate.sequence) {
            control.fail_at = None;
            return Err(Error::Unavailable);
        }
        candidate.history.push((key, entry.clone()));
        candidate.entries.insert(key, entry);
        let sequence = candidate.sequence;
        self.issuer = Some(Arc::clone(&control.issuer));
        self.tail = Some(Tail {
            fence: control.fence,
            next: candidate,
        });
        if control.interrupt_at == Some(sequence) {
            control.interrupt_at = None;
            return Err(Error::Unavailable);
        }
        let tail = self.tail.as_ref().ok_or(Error::Unavailable)?;
        control.confirm_checkpoint(self.writer, &self.ledger, tail)?;
        if control.lose_response_at == Some(sequence) {
            control.lose_response_at = None;
            return Err(Error::Unavailable);
        }
        if control.confirmed != tail.next {
            return Err(Error::Unavailable);
        }
        self.ledger = self.tail.take().ok_or(Error::Unavailable)?.next;
        Ok(())
    }

    fn reserve(&self, control: &Control, key: u64, body: Body, cost: Budget) -> Result<(), Error> {
        if cost == Budget::default() {
            return Err(Error::Budget);
        }
        if self.ledger.entries.iter().any(|(existing_key, e)| {
            *existing_key != key
                && e.body.item.target.id == body.item.target.id
                && matches!(
                    e.state,
                    ActionState::Prepared
                        | ActionState::Started
                        | ActionState::Checking
                        | ActionState::Review
                        | ActionState::NotRun
                )
        }) {
            return Err(Error::Unknown);
        }
        self.check_limits(control, body, cost)
    }

    fn check_limits(&self, control: &Control, body: Body, cost: Budget) -> Result<(), Error> {
        let purpose = body.task.purpose_id;
        let task = body.task.task_id;
        let purpose_limit = control.purpose_limits.get(&purpose).ok_or(Error::Denied)?;
        let task_limit = control
            .task_limits
            .get(&(purpose, task))
            .ok_or(Error::Denied)?;
        for (limit, filter) in [(purpose_limit, None), (task_limit, Some(task))] {
            let (used, held) = self.totals(purpose, filter)?;
            limit.remaining(used.checked_add(held)?.checked_add(cost)?)?;
        }
        Ok(())
    }

    fn totals(&self, purpose: u64, task: Option<u64>) -> Result<(Budget, Budget), Error> {
        self.usage_rows(purpose, task).try_fold(
            (Budget::default(), Budget::default()),
            |(used, held), e| {
                Ok((
                    used.checked_add(e.used)?.checked_add(e.retry_charge())?,
                    held.checked_add(e.held)?,
                ))
            },
        )
    }

    fn usage_rows(&self, purpose: u64, task: Option<u64>) -> impl Iterator<Item = &Entry> {
        self.ledger.entries.values().filter(move |e| {
            e.body.task.purpose_id == purpose && task.is_none_or(|t| e.body.task.task_id == t)
        })
    }

    pub fn purpose_usage(&self, purpose: u64) -> (Budget, Budget) {
        // The read view can saturate; admission uses checked totals and fails closed.
        self.usage_rows(purpose, None).fold(
            (Budget::default(), Budget::default()),
            |(used, held), e| {
                (
                    saturating_add(saturating_add(used, e.used), e.retry_charge()),
                    saturating_add(held, e.held),
                )
            },
        )
    }
}

impl Entry {
    fn retry_charge(&self) -> Budget {
        Budget {
            retries: self.retry_count,
            ..Budget::default()
        }
    }

    fn recheck(&mut self, world: &World, key: u64) -> Finding {
        let observed = [
            world.timing(key, self.grant_id, Stage::Copy),
            world.timing(key, self.grant_id, Stage::Remove),
        ];
        if self
            .evidence
            .iter()
            .zip(observed)
            .any(|(prior, observed)| prior.is_some() && *prior != observed)
        {
            return Finding::Unknown;
        }
        self.evidence = observed;
        self.classify(world)
    }

    fn classify(&self, world: &World) -> Finding {
        let actual = world.observe();
        if !world.matches(self.body) {
            return Finding::Unknown;
        }
        let item = Some(self.body.item);
        match self.evidence {
            [None, None] if actual.source == item && actual.destination.is_none() => {
                Finding::NotRun
            }
            [Some(copy), remove] if actual.destination == item => {
                let copy_ok = self.window.durable(copy);
                match (copy_ok, remove, actual.source) {
                    (Ok(_), None, source) if source == item => Finding::Partial,
                    (Ok(done), Some(remove), None) if done.ms <= remove.call.ms => {
                        match self.window.durable(remove) {
                            Ok(_) => Finding::Verified,
                            Err(Error::Partial) => Finding::Partial,
                            Err(_) => Finding::Unknown,
                        }
                    }
                    (Err(Error::Partial), None, source) if source == item => Finding::Partial,
                    _ => Finding::Unknown,
                }
            }
            _ => Finding::Unknown,
        }
    }
}

fn settle(reserved: Budget, copy: Meter, removal: Option<Meter>) -> (Budget, Budget) {
    let copied = match copy {
        Meter::Exact(used) | Meter::Partial { used, .. } => used,
        Meter::Unavailable => Budget::default(),
    };
    let (reported, unknown) = match removal.unwrap_or(copy) {
        Meter::Exact(used) => (used, Budget::default()),
        Meter::Partial { used, unknown } => (used, unknown),
        Meter::Unavailable => {
            return (
                copied,
                combine_budget(reserved, copied, u64::saturating_sub),
            );
        }
    };
    // The removal meter is cumulative. A regressing reading cannot erase a
    // confirmed cost or release any residual whose non-use it failed to prove.
    if reported.remaining(copied).is_err() {
        let used = combine_budget(reported, copied, u64::max);
        let unproven = combine_budget(reserved, used, u64::saturating_sub);
        return (used, combine_budget(unknown, unproven, u64::max));
    }
    (reported, unknown)
}

fn saturating_add(a: Budget, b: Budget) -> Budget {
    combine_budget(a, b, u64::saturating_add)
}

fn combine_budget(a: Budget, b: Budget, op: fn(u64, u64) -> u64) -> Budget {
    Budget {
        evaluations: op(a.evaluations, b.evaluations),
        observations: op(a.observations, b.observations),
        time_ms: op(a.time_ms, b.time_ms),
        read_bytes: op(a.read_bytes, b.read_bytes),
        write_bytes: op(a.write_bytes, b.write_bytes),
        tokens: op(a.tokens, b.tokens),
        cost_units: op(a.cost_units, b.cost_units),
        retries: op(a.retries, b.retries),
    }
}
