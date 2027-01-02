//! In-memory trust decisions over synthetic identifiers and data only.
//! No loader, external I/O, credentials, OS enforcement or real execution.
use crate::adapters::phase2::World;
use crate::broker::{Abandonment, Body, Broker, Control, Disposition, ExecutionReceipt, Handoff};
use crate::domain::{ActionEvent, ActionState, Budget, ControlState, Error, Target};
use crate::domain::{GoalChange, GoalEvent, GoalState, HeldClosure};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Direct,
    Transitive,
    Toolchain,
    Hook,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Component {
    pub role: Role,
    pub publisher: u64,
    pub repository: u64,
    pub release: Target,
    /// Opaque synthetic content identity, not a cryptographic digest.
    pub content: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Proof {
    Official {
        published: bool,
    },
    Debian {
        authenticated: bool,
        scripts_reviewed: bool,
    },
    Community {
        reviewed: bool,
        adopted: bool,
    },
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Block {
    Publisher(u64),
    Repository(u64),
    Release(Target),
    Content(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Stop,
    Cancel(u64),
    Revoke(Block),
    Remove,
    Narrow,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub history: Vec<(usize, Block)>,
    pub reverse: BTreeSet<(u64, u64)>,
    pub connected: bool,
    pub policy_readable: bool,
}

impl Trust {
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            history: self
                .history
                .iter()
                .enumerate()
                .map(|(i, b)| (i + 1, *b))
                .collect(),
            reverse: self
                .parents
                .iter()
                .map(|&(child, parent)| (parent, child))
                .collect(),
            connected: true,
            policy_readable: true,
        }
    }
    /// Inject a replica, never roll back the independent control or purpose ledger.
    pub fn observe(&mut self, image: Snapshot) {
        self.replica = image;
        self.invalidate();
    }
    pub fn synchronize(&mut self) {
        self.observe(self.snapshot());
    }
    pub fn restart(&mut self, image: Snapshot) {
        self.change(Change::Remove);
        self.observe(image);
    }
    pub fn derive(&mut self, parent: u64, child: u64) {
        self.parents.insert((child, parent));
        self.replica.reverse.insert((parent, child));
        self.invalidate();
    }

    /// Re-evaluate even after a sweep: late derivatives cannot escape a persistent deny.
    pub fn blocked(&self) -> BTreeSet<u64> {
        let mut blocked = BTreeSet::new();
        for block in &self.history {
            if let Block::Content(id) = block {
                blocked.insert(*id);
            }
            for (c, _) in &self.approvals {
                if block.matches(c) {
                    blocked.insert(c.content);
                }
            }
            for job in self.jobs.values() {
                if *block == Block::Release(job.manifest.build)
                    || *block == Block::Publisher(job.manifest.provider)
                {
                    blocked.insert(job.manifest.build.id);
                }
            }
        }
        loop {
            let size = blocked.len();
            for &(child, parent) in &self.parents {
                if blocked.contains(&parent) {
                    blocked.insert(child);
                }
            }
            if size == blocked.len() {
                return blocked;
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub build: Target,
    pub provider: u64,
    pub name: &'static str,
    pub version: u16,
    pub catalog: u64,
    pub components: Vec<Component>,
    pub package: Vec<u8>,
    pub expected: Vec<u64>,
}

impl Manifest {
    fn binding(&self) -> Binding {
        Binding {
            route: Some(Route::Dynamic),
            provider: self.provider,
            name: self.name,
            version: self.version,
            build: self.build,
            catalog: self.catalog,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Request,
    Receive,
    Seal,
    Inspect,
    Build,
    Register,
    StaticRead,
    Invoke,
    Child,
    Publish,
    Send,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileGrade {
    Shareable,
    Restricted,
}

struct Intermediate {
    source: Binding,
    marker: u64,
    grade: FileGrade,
    composed: Option<[u64; 2]>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Delivery {
    pub recipient: u64,
    pub fields: u64,
    pub until: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Shipment {
    grant: Delivery,
    payload: Option<[u64; 2]>,
}
pub struct Recipient {
    id: u64,
    arrivals: Vec<(Handoff, u64, Shipment)>,
}

impl Recipient {
    pub fn new(id: u64) -> Self {
        Self {
            id,
            arrivals: vec![],
        }
    }

    pub fn deliveries(&self) -> Vec<(u64, Delivery)> {
        self.arrivals
            .iter()
            .map(|(_, key, shipment)| (*key, shipment.grant))
            .collect()
    }

    pub fn composed_outputs(&self) -> Vec<Vec<u64>> {
        self.arrivals
            .iter()
            .filter_map(|(_, _, shipment)| shipment.payload.map(|payload| payload.to_vec()))
            .collect()
    }
    fn witnessed(&self, handoff: &Handoff, key: u64, delivery: Delivery) -> bool {
        self.id == delivery.recipient
            && self
                .arrivals
                .iter()
                .any(|(pin, k, shipment)| pin == handoff && *k == key && shipment.grant == delivery)
    }
}

impl Trust {
    pub fn tick(&mut self, now: u64) {
        self.now = self.now.max(now);
        self.invalidate();
    }
    pub fn restrict_output(&mut self, key: u64) {
        if let Some(j) = self.jobs.get_mut(&key) {
            j.restricted = true;
            j.delivery = None;
        }
    }
    fn shipment(&self, j: &Job, grant: Delivery) -> Result<Shipment, Error> {
        let payload = if j.intermediate.is_some() {
            let file = j.checked_file(self.static_binding())?;
            match file.composed {
                Some([field, _]) if field != grant.fields => return Err(Error::Denied),
                None if j.selected_field(grant.fields).is_none() => return Err(Error::Denied),
                payload => payload,
            }
        } else {
            None
        };
        Ok(Shipment { grant, payload })
    }
    pub fn approve_delivery(&mut self, key: u64, grant: Option<Delivery>) -> Result<(), Error> {
        let j = self.check(key, Phase::Published)?;
        if j.sent.is_some() || j.state != ActionState::Started {
            return Err(Error::Stale);
        }
        let approved = grant
            .map(|d| self.shipment(j, d))
            .transpose()?
            .filter(|s| s.grant.until > self.now && !j.restricted);
        self.jobs.get_mut(&key).expect("checked").delivery = approved;
        Ok(())
    }
    pub fn deliver(&mut self, key: u64, requested: Delivery) -> Result<(), Error> {
        self.send_delivery(key, requested, None)
    }

    fn send_delivery(
        &mut self,
        key: u64,
        requested: Delivery,
        destination: Option<(&mut Recipient, Handoff)>,
    ) -> Result<(), Error> {
        let j = self.check(key, Phase::Published)?;
        let approved = j.delivery.ok_or(Error::Denied)?;
        if j.restricted
            || j.sent.is_some()
            || self.shipment(j, requested)? != approved
            || (j.intermediate.is_some() && (destination.is_none() || approved.payload.is_none()))
            || requested.recipient == 0
            || requested.fields == 0
            || (j.link.is_some()
                && j.output
                    .as_ref()
                    .is_none_or(|fields| !fields.contains(&requested.fields)))
            || self.now >= requested.until
        {
            return Err(Error::Denied);
        }
        let j = self.jobs.get_mut(&key).expect("checked");
        j.delivery = None;
        j.sent = Some(approved.grant);
        self.record(key, Effect::Send, Phase::Published);
        if let Some((recipient, pin)) = destination {
            recipient.arrivals.push((pin, key, approved));
        }
        Ok(())
    }
    pub fn deliveries(&self) -> Vec<(u64, Delivery)> {
        self.jobs
            .iter()
            .filter_map(|(&key, j)| j.sent.map(|d| (key, d)))
            .collect()
    }

    pub fn deliver_to(
        &mut self,
        recipient: &mut Recipient,
        key: u64,
        requested: Delivery,
    ) -> Result<(), Error> {
        if recipient.id != requested.recipient {
            return Err(Error::Denied);
        }
        let job = self.jobs.get(&key).ok_or(Error::Denied)?;
        let pin = job.link.as_ref().ok_or(Error::Denied)?.handoff.clone();
        self.send_delivery(key, requested, Some((recipient, pin)))
    }

    pub fn has_delivery_receipt(&self, key: u64) -> bool {
        self.jobs
            .get(&key)
            .and_then(|j| j.link.as_ref())
            .is_some_and(|link| link.delivery_witnessed)
    }

    pub fn confirm_delivery(&mut self, recipient: &Recipient, key: u64) -> Result<(), Error> {
        if self.state(key) == Some(ActionState::Started) {
            self.check(key, Phase::Published)?;
        }
        let j = self.jobs.get_mut(&key).ok_or(Error::Invalid)?;
        let link = j.link.as_mut().ok_or(Error::Denied)?;
        let sent = j.sent.ok_or(Error::Denied)?;
        // 기존 위임은 발송 기록 대조에만 쓴다.
        let recorded = self
            .effects
            .iter()
            .any(|e| e.key == key && e.kind == Effect::Send && e.delegation == link.generation);
        if !recorded
            || !recipient.witnessed(&link.handoff, key, sent)
            || link.disposition != Disposition::Accepted
            || link.manifest != j.manifest
            || link.generation != j.generation
            || link.reservation != j.reservation
            || j.output.as_ref() != Some(&link.manifest.expected)
            || !link.manifest.expected.contains(&sent.fields)
        {
            return Err(Error::KeyConflict);
        }
        if link.delivery_witnessed && j.state == ActionState::Verified {
            return Ok(());
        }
        link.delivery_witnessed = true;
        let used = j.metered;
        let measured = (link.send_metered && !j.group_exhausted(used)).then_some(used);
        self.settle(key, measured, false)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Static,
    Dynamic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    pub route: Option<Route>,
    pub provider: u64,
    pub name: &'static str,
    pub version: u16,
    pub build: Target,
    pub catalog: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub sequence: u64,
    pub key: u64,
    pub kind: Effect,
    pub delegation: u64,
    pub revocations: usize,
}

impl Block {
    fn matches(self, c: &Component) -> bool {
        match self {
            Self::Publisher(v) => v == c.publisher,
            Self::Repository(v) => v == c.repository,
            Self::Release(v) => v == c.release,
            Self::Content(v) => v == c.content,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Prepared,
    Requested,
    Receiving,
    Sealed,
    Inspected,
    Built,
    Tested,
    Available,
    Running,
    Child,
    Published,
    Quarantined,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Measurement {
    pub key: u64,
    pub effects: Vec<Effect>,
    pub received: usize,
    pub late: usize,
    pub used: Option<Budget>,
    pub accepted: Option<bool>,
}

// Component-wise operations for reporting and for protecting unconfirmed usage.
// Admission itself uses checked subtraction, never a saturated total.
fn zip_budget(a: Budget, b: Budget, op: fn(u64, u64) -> u64) -> Budget {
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

struct Link {
    handoff: Handoff,
    manifest: Manifest,
    generation: u64,
    reservation: Budget,
    receipt: Option<ExecutionReceipt>,
    disposition: Disposition,
    delivery_witnessed: bool,
    send_metered: bool,
    claimed: bool,
    abandonment: Option<Abandonment>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReceiverAudit {
    pub disposition: Disposition,
    pub action: ActionState,
    pub goal: GoalState,
    pub finding: Option<Error>,
    pub received: usize,
    pub late: usize,
    pub charged: Budget,
    pub pending: Budget,
    pub fresh: bool,
    pub quarantined: bool,
    pub delivery_witnessed: bool,
    pub abandonment: Option<Abandonment>,
}

struct Job {
    link: Option<Link>,
    manifest: Manifest,
    reservation: Budget,
    // Append-only cumulative observations, not additive invoices.
    settlements: Vec<Budget>,
    metered: Budget,
    finding: Option<Error>,
    generation: u64,
    state: ActionState,
    goal: GoalState,
    phase: Phase,
    bytes: Vec<u8>,
    received: usize,
    late: usize,
    dynamic: Option<Binding>,
    static_input: Option<Binding>,
    registered: Option<Binding>,
    permit: Option<Binding>,
    child: bool,
    intermediate: Option<Intermediate>,
    output: Option<Vec<u64>>,
    restricted: bool,
    delivery: Option<Shipment>,
    sent: Option<Delivery>,
}

impl Job {
    fn selected_field(&self, field: u64) -> Option<u64> {
        let report = self.output.as_ref()?;
        if field == 0 || report != &self.manifest.expected {
            return None;
        }
        report.iter().copied().find(|&value| value == field)
    }

    fn checked_file(&self, trusted: Option<Binding>) -> Result<&Intermediate, Error> {
        let file = self.intermediate.as_ref().ok_or(Error::Denied)?;
        if self.restricted || self.static_input != Some(file.source) || trusted != Some(file.source)
        {
            return Err(Error::Denied);
        }
        if let Some([field, marker]) = file.composed
            && (file.grade != FileGrade::Shareable
                || marker != file.marker
                || self.selected_field(field).is_none())
        {
            return Err(Error::Denied);
        }
        Ok(file)
    }
    fn charged(&self) -> Budget {
        self.settlements.last().copied().unwrap_or_default()
    }

    fn receipts(&self) -> Option<u64> {
        u64::try_from(self.received.checked_add(self.late)?).ok()
    }

    fn receipts_changed(&self) -> bool {
        self.settlements
            .last()
            .is_some_and(|used| self.receipts() != Some(used.read_bytes))
    }

    fn pending(&self) -> Budget {
        if let Some(link) = &self.link
            && matches!(link.disposition, Disposition::Abandoned(_))
            && self.state == ActionState::Cancelled
            && self.settlements.is_empty()
        {
            return Budget::default();
        }
        if !self.settlements.is_empty() && !self.receipts_changed() {
            return Budget::default();
        }
        // New quarantined bytes make the previous audit insufficient. Protect
        // the unspent share again, including any bytes beyond the original hold.
        let mut exposure = self.reservation;
        exposure.read_bytes = exposure.read_bytes.max(self.receipts().unwrap_or(u64::MAX));
        zip_budget(exposure, self.charged(), u64::saturating_sub)
    }

    fn group_exhausted(&self, used: Budget) -> bool {
        let cap = self.reservation;
        // A zero allowance with zero usage is inactive. The exact pinned
        // receipt is an input contract, not a request for another byte.
        let pinned =
            self.received == self.manifest.package.len() && used.read_bytes == self.received as u64;
        cap.remaining(used).is_err()
            || [
                (cap.cost_units, used.cost_units),
                (cap.time_ms, used.time_ms),
                (cap.write_bytes, used.write_bytes),
                (cap.evaluations, used.evaluations),
                (cap.observations, used.observations),
                (cap.tokens, used.tokens),
                (cap.retries, used.retries),
            ]
            .into_iter()
            .any(|(limit, amount)| limit != 0 && amount == limit)
            || (!pinned && cap.read_bytes != 0 && used.read_bytes == cap.read_bytes)
    }
}

/// One purpose. The control side, not the candidate, supplies reviews and delegation.
pub struct Trust {
    mode: Mode,
    limit: Budget,
    configuration: Target,
    isolation: Option<Target>,
    approvals: Vec<(Component, Proof)>,
    history: Vec<Block>,
    parents: BTreeSet<(u64, u64)>,
    replica: Snapshot,
    grant: Option<(Manifest, bool, u64)>,
    effects: Vec<Entry>,
    jobs: BTreeMap<u64, Job>,
    control: ControlState,
    generation: u64,
    sequence: u64,
    now: u64,
    fixed: Option<Binding>,
}

impl Trust {
    pub fn new(mode: Mode, limit: Budget, configuration: Target) -> Self {
        Self {
            mode,
            limit,
            configuration,
            isolation: None,
            approvals: vec![],
            history: vec![],
            grant: None,
            effects: vec![],
            jobs: BTreeMap::new(),
            control: ControlState::Running,
            generation: 0,
            sequence: 0,
            now: 0,
            fixed: None,
            parents: BTreeSet::new(),
            replica: Snapshot {
                history: vec![],
                reverse: BTreeSet::new(),
                connected: true,
                policy_readable: true,
            },
        }
    }
    pub fn isolation(&mut self, proof: Option<Target>) {
        self.isolation = proof;
        if proof != Some(self.configuration) {
            self.invalidate();
        }
    }
    pub fn review(&mut self, component: Component, proof: Proof) {
        self.approvals.retain(|(c, _)| *c != component);
        self.approvals.push((component, proof));
        self.invalidate();
    }
    pub fn delegate(&mut self, m: Manifest, approved: bool, until: u64) {
        self.generation += 1;
        self.grant = Some((m, approved, until));
        self.invalidate();
    }
    pub fn revoke(&mut self, block: Block) {
        self.change(Change::Revoke(block));
    }
    pub fn bind_move(
        &mut self,
        broker: &mut Broker,
        control: &mut Control,
        world: &World,
        key: u64,
        expected: Body,
    ) -> Result<(), Error> {
        let job = self.jobs.get(&key).ok_or(Error::Invalid)?;
        if job.link.is_none() {
            self.check(key, Phase::Prepared)?;
            if job.state != ActionState::Prepared || job.permit.is_some() {
                return Err(Error::Stale);
            }
        }
        let mut pin = job.link.as_ref().map(|link| link.handoff.clone());
        let result = broker.bind_move(control, world, key, expected, &mut pin);
        if job.link.is_none()
            && let Some(handoff) = pin
        {
            let job = self.jobs.get_mut(&key).ok_or(Error::Invalid)?;
            job.link = Some(Link {
                handoff,
                manifest: job.manifest.clone(),
                generation: job.generation,
                reservation: job.reservation,
                receipt: None,
                disposition: Disposition::Pending,
                delivery_witnessed: false,
                send_metered: false,
                claimed: false,
                abandonment: None,
            });
        }
        result
    }

    fn task_link(&self, key: u64, pin: &Handoff) -> Result<(&Job, &Link), Error> {
        let job = self.jobs.get(&key).ok_or(Error::KeyConflict)?;
        let link = job.link.as_ref().ok_or(Error::KeyConflict)?;
        if &link.handoff != pin
            || link.manifest != job.manifest
            || link.generation != job.generation
            || link.reservation != job.reservation
        {
            return Err(Error::KeyConflict);
        }
        Ok((job, link))
    }

    pub(crate) fn claim_task(&mut self, key: u64, pin: &Handoff) -> Result<(), Error> {
        let (job, link) = self.task_link(key, pin)?;
        if link.claimed
            || link.receipt.is_some()
            || link.disposition != Disposition::Pending
            || job.state != ActionState::Prepared
            || job.phase != Phase::Prepared
            || job.goal != GoalState::Active
            || job.permit.is_some()
            || job.generation != self.generation
            || self.control != ControlState::Running
            || self.eligible(&job.manifest).is_err()
        {
            return Err(Error::Denied);
        }
        self.jobs
            .get_mut(&key)
            .and_then(|j| j.link.as_mut())
            .ok_or(Error::Invalid)?
            .claimed = true;
        Ok(())
    }

    pub(crate) fn task_evidence(
        &self,
        key: u64,
        pin: &Handoff,
    ) -> Result<(&ExecutionReceipt, ReceiverAudit), Error> {
        let (job, link) = self.task_link(key, pin)?;
        if !link.claimed {
            return Err(Error::Denied);
        }
        let receipt = link.receipt.as_ref().ok_or(Error::Unknown)?;
        let inactive = matches!(link.disposition, Disposition::Abandoned(_))
            && job.state == ActionState::Cancelled
            && job.receipts() == Some(0);
        Ok((
            receipt,
            ReceiverAudit {
                disposition: link.disposition,
                action: job.state,
                goal: job.goal,
                finding: job.finding,
                received: job.received,
                late: job.late,
                charged: job.charged(),
                pending: job.pending(),
                fresh: !job.receipts_changed() && (inactive || !job.settlements.is_empty()),
                quarantined: job.phase == Phase::Quarantined,
                delivery_witnessed: link.delivery_witnessed,
                abandonment: link.abandonment,
            },
        ))
    }
    pub fn receipt(&self, key: u64) -> Option<&ExecutionReceipt> {
        self.jobs.get(&key)?.link.as_ref()?.receipt.as_ref()
    }

    pub fn disposition(&self, key: u64) -> Option<Disposition> {
        Some(self.jobs.get(&key)?.link.as_ref()?.disposition)
    }

    pub fn finding(&self, key: u64) -> Option<Error> {
        self.jobs.get(&key)?.finding
    }

    pub fn accept_move(
        &mut self,
        broker: &mut Broker,
        control: &mut Control,
        key: u64,
    ) -> Result<(), Error> {
        self.exchange(broker, control, key, None)
    }

    pub fn abandon_move(
        &mut self,
        broker: &mut Broker,
        control: &mut Control,
        key: u64,
        audit: Abandonment,
    ) -> Result<(), Error> {
        self.exchange(broker, control, key, Some(audit))
    }

    fn exchange(
        &mut self,
        broker: &mut Broker,
        control: &mut Control,
        key: u64,
        audit: Option<Abandonment>,
    ) -> Result<(), Error> {
        let job = self.jobs.get_mut(&key).ok_or(Error::KeyConflict)?;
        let link = job.link.as_mut().ok_or(Error::KeyConflict)?;
        if link.manifest != job.manifest
            || link.generation != job.generation
            || link.reservation != job.reservation
        {
            return Err(Error::KeyConflict);
        }
        if audit.is_some()
            && (!matches!(job.state, ActionState::Prepared | ActionState::Cancelled)
                || self.effects.iter().any(|e| e.key == key))
        {
            return Err(Error::Denied);
        }
        // 증거 보관과 접수 확정을 구분한다.
        if link.receipt.is_none() {
            let receipt = broker.receipt(control, key)?;
            if !receipt.matches(&link.handoff) {
                return Err(Error::KeyConflict);
            }
            link.receipt = Some(receipt);
        }
        let receipt = link.receipt.as_ref().ok_or(Error::Unknown)?;
        if !receipt.issued_by(control) {
            return Err(Error::KeyConflict);
        }
        // 첫 접수에만 현재 위임을 확인한다.
        if audit.is_none() && broker.disposition(control, key)? == Disposition::Pending {
            let job = self.jobs.get(&key).ok_or(Error::KeyConflict)?;
            if job.state != ActionState::Prepared
                || job.phase != Phase::Prepared
                || job.generation != self.generation
                || job.permit.is_some()
                || self.eligible(&job.manifest).is_err()
            {
                return Err(Error::Stale);
            }
        }
        let link = self
            .jobs
            .get_mut(&key)
            .and_then(|j| j.link.as_mut())
            .ok_or(Error::KeyConflict)?;
        let receipt = link.receipt.as_ref().ok_or(Error::Unknown)?;
        link.disposition = broker.acknowledge(control, receipt, audit)?;
        match link.disposition {
            Disposition::Accepted => Ok(()),
            Disposition::Held(error) => Err(error),
            Disposition::Abandoned(_) => {
                self.quarantine(key);
                Ok(())
            }
            Disposition::Pending => Err(Error::Unavailable),
        }
    }

    pub fn state(&self, key: u64) -> Option<ActionState> {
        self.jobs.get(&key).map(|j| j.state)
    }
    pub fn late(&self, key: u64) -> usize {
        self.jobs.get(&key).map_or(0, |j| j.late)
    }
    /// The exclusive borrow orders control changes against individual effect starts.
    /// No waiting for data, a child or an approval inside a start.
    pub fn change(&mut self, change: Change) -> u64 {
        self.sequence += 1;
        match change {
            Change::Stop => self.control = ControlState::Stopped,
            Change::Cancel(key) => self.quarantine(key),
            Change::Revoke(block) => {
                self.history.push(block);
                self.replica.history.push((self.history.len(), block));
            }
            Change::Remove | Change::Narrow => {
                self.generation += 1;
                self.grant = None;
            }
        }
        self.invalidate();
        self.sequence
    }

    fn invalidate(&mut self) {
        let keys: Vec<_> = self
            .jobs
            .iter()
            .filter(|(_, j)| {
                j.generation != self.generation
                    || self.eligible(&j.manifest).is_err()
                    || j.dynamic
                        .into_iter()
                        .chain(j.static_input)
                        .chain(j.permit)
                        .any(|b| !self.trusted_binding(b))
            })
            .map(|(&key, _)| key)
            .collect();
        for key in keys {
            self.quarantine(key);
        }
    }
    pub fn effects(&self) -> &[Entry] {
        &self.effects
    }
    /// Monotone cumulative reading for the parent and all of its children.
    pub fn meter_group(&mut self, key: u64, used: Budget) -> Result<(), Error> {
        let j = self.jobs.get_mut(&key).ok_or(Error::Invalid)?;
        let mut late = false;
        if let Some(link) = &mut j.link
            && j.sent.is_some()
            && j.settlements.is_empty()
        {
            // 계측 실패 시 누적 하한만 남긴다.
            link.send_metered = false;
            late = j.state == ActionState::Review && link.delivery_witnessed;
        }
        if j.state != ActionState::Started && !late {
            return Err(Error::Stale);
        }
        if used.remaining(j.metered).is_err() {
            self.quarantine(key);
            return Err(Error::Unknown);
        }
        j.metered = used;
        if j.group_exhausted(used) {
            self.quarantine(key);
            return Err(Error::Budget);
        }
        if let Some(link) = &mut j.link {
            link.send_metered = j.sent.is_some() && used.cost_units != 0;
        }
        Ok(())
    }
    /// Re-register a previously verified exact version under a fresh key. No execution
    /// permission, control history or accounting is taken from that old job.
    pub fn rollback(&mut self, prior: u64, key: u64, reservation: Budget) -> Result<(), Error> {
        let old = self.jobs.get(&prior).ok_or(Error::Invalid)?;
        let binding = old.registered.ok_or(Error::Denied)?;
        if old.state != ActionState::Verified
            || !self.trusted_binding(binding)
            || self.eligible(&old.manifest).is_err()
        {
            self.change(Change::Stop);
            return Err(Error::Denied);
        }
        let manifest = old.manifest.clone();
        self.prepare(key, &manifest, reservation)?;
        self.jobs.get_mut(&key).expect("prepared").phase = Phase::Tested;
        if let Err(e) = self.register(key, binding) {
            self.quarantine(key);
            return Err(e);
        }
        Ok(())
    }
    /// Saturate only the overflowing fields of this view. Each job retains its
    /// own exact cumulative charge even if the aggregate cannot fit in a Budget.
    pub fn totals(&self) -> (Budget, Budget) {
        self.jobs
            .values()
            .fold((Budget::default(), Budget::default()), |(used, held), j| {
                (
                    zip_budget(used, j.charged(), u64::saturating_add),
                    zip_budget(held, j.pending(), u64::saturating_add),
                )
            })
    }

    fn remaining_budget(&self) -> Result<Budget, Error> {
        self.jobs.values().try_fold(self.limit, |remaining, job| {
            // A meter alone cannot release a hold, but its overrun cannot be
            // spent by a new job while independent evidence is outstanding.
            let charged = job.charged();
            let unconfirmed = zip_budget(job.metered, charged, u64::saturating_sub);
            let protected = zip_budget(job.pending(), unconfirmed, u64::max);
            remaining.remaining(charged)?.remaining(protected)
        })
    }

    /// Independent boundary trace plus supplier acknowledgement and metered usage.
    /// Incomplete evidence never refunds a reservation or erases a request.
    pub fn reconcile(&mut self, w: Measurement) -> Result<(), Error> {
        let j = self.jobs.get(&w.key).ok_or(Error::Invalid)?;
        // 발송자의 측정값은 수신 증거가 아니다.
        if j.link.is_some() && j.sent.is_some() {
            return self.settle(w.key, None, false);
        }
        let actual = self
            .effects
            .iter()
            .filter(|e| e.key == w.key)
            .map(|e| e.kind);
        let not_run = w.effects.is_empty() && w.accepted == Some(false);
        let measured = w.used.filter(|_| {
            actual.eq(w.effects.iter().copied())
                && (not_run || !w.effects.is_empty() && w.accepted == Some(true))
                && w.received == j.received
                && w.late == j.late
        });
        self.settle(w.key, measured, not_run)
    }

    fn settle(&mut self, key: u64, measured: Option<Budget>, not_run: bool) -> Result<(), Error> {
        let j = self.jobs.get_mut(&key).ok_or(Error::Invalid)?;
        let complete = j.phase == Phase::Published
            && j.state == ActionState::Started
            && j.output.as_ref() == Some(&j.manifest.expected);
        if complete {
            j.state = j
                .state
                .apply(ActionEvent::ReconciliationRequired)
                .ok_or(Error::Stale)?;
            j.delivery = None;
        }
        let audited_late_receive = j.state == ActionState::Cancelled
            && j.phase == Phase::Quarantined
            && j.finding == Some(Error::Partial)
            && j.sent.is_none()
            && j.late > 0
            && j.receipts_changed()
            && j.link.as_ref().is_some_and(|link| {
                link.claimed
                    && link.disposition == Disposition::Accepted
                    && link.abandonment.is_some()
            });
        let follow_up = audited_late_receive
            || (j.state == ActionState::Review
                && ((j.finding == Some(Error::Partial) && j.receipts_changed())
                    || (j.link.is_some() && j.sent.is_some() && j.finding.is_some())));
        if j.state != ActionState::Checking && !follow_up {
            return Err(Error::Stale);
        }
        let measured = measured.filter(|used| {
            j.receipts() == Some(used.read_bytes)
                && used.remaining(j.metered).is_ok()
                && used.remaining(j.charged()).is_ok()
        });
        // 후속 정산은 상태와 기존 판정을 유지하고 누적 사용량만 기록한다.
        if follow_up {
            let used = measured.ok_or(Error::Unknown)?;
            if j.settlements.last() != Some(&used) {
                j.settlements.push(used);
            }
            return Err(j.finding.unwrap_or(Error::Unknown));
        }
        let (event, finding) = if let Some(used) = measured {
            // A quota violation is itself evidence, not a missing measurement.
            let within_limit = j.reservation.remaining(used).is_ok();
            j.settlements.push(used);
            if within_limit && (not_run || complete && (j.link.is_none() || j.sent.is_some())) {
                let event = if not_run {
                    ActionEvent::NonExecutionProven
                } else {
                    ActionEvent::VerificationProven
                };
                j.state = j.state.apply(event).expect("checking");
                j.bytes.clear();
                return Ok(());
            }
            (ActionEvent::PartialEffect, Error::Partial)
        } else {
            (ActionEvent::UnknownEffect, Error::Unknown)
        };
        j.state = j.state.apply(event).expect("checking");
        j.finding = Some(finding);
        self.quarantine(key);
        Err(finding)
    }
    fn eligible(&self, m: &Manifest) -> Result<(), Error> {
        if let Some(e) = self.control.blocker() {
            return Err(e);
        }
        if self.replica != self.snapshot() {
            return Err(Error::Unavailable);
        }
        let blocked = self.blocked();
        if !self.trusted_binding(m.binding()) {
            return Err(Error::Denied);
        }
        let (allowed, approved, until) = self.grant.as_ref().ok_or(Error::Denied)?;
        self.mode.allows(
            Level::Internal,
            m == allowed && self.now < *until,
            *approved,
        )?;
        if self.isolation != Some(self.configuration)
            || self.configuration.id == 0
            || self.configuration.generation == 0
        {
            return Err(Error::Unavailable);
        }
        if m.build.id == 0
            || m.build.generation == 0
            || m.components.is_empty() != m.package.is_empty()
        {
            return Err(Error::Invalid);
        }
        for c in &m.components {
            let accepted = self.approvals.iter().any(|(p, proof)| {
                p == c
                    && matches!(
                        proof,
                        Proof::Official { published: true }
                            | Proof::Debian {
                                authenticated: true,
                                scripts_reviewed: true
                            }
                            | Proof::Community {
                                reviewed: true,
                                adopted: true
                            }
                    )
            });
            if !accepted
                || blocked.contains(&c.content)
                || [
                    c.publisher,
                    c.repository,
                    c.release.id,
                    c.release.generation,
                    c.content,
                ]
                .contains(&0)
                || self.history.iter().any(|b| b.matches(c))
            {
                return Err(Error::Denied);
            }
        }
        Ok(())
    }

    pub fn prepare(&mut self, key: u64, m: &Manifest, reservation: Budget) -> Result<(), Error> {
        if let Some(job) = self.jobs.get(&key) {
            return Err(if job.manifest == *m {
                Error::Stale
            } else {
                Error::KeyConflict
            });
        }
        self.eligible(m)?;
        self.remaining_budget()?.remaining(reservation)?;
        if self.jobs.values().any(|j| {
            j.manifest.build == m.build
                && (j.link.is_some()
                    || !matches!(j.state, ActionState::Verified | ActionState::Cancelled))
        }) {
            return Err(Error::Unavailable);
        }
        if key == 0
            || reservation.cost_units == 0
            || reservation.read_bytes < m.package.len() as u64
        {
            return Err(Error::Budget);
        }
        for c in &m.components {
            self.derive(c.content, m.build.id);
        }
        self.jobs.insert(
            key,
            Job {
                link: None,
                manifest: m.clone(),
                reservation,
                generation: self.generation,
                state: ActionState::Prepared,
                goal: GoalState::Active,
                phase: Phase::Prepared,
                bytes: vec![],
                received: 0,
                late: 0,
                dynamic: None,
                static_input: None,
                permit: None,
                child: false,
                intermediate: None,
                output: None,
                settlements: vec![],
                finding: None,
                metered: Budget::default(),
                registered: None,
                restricted: false,
                delivery: None,
                sent: None,
            },
        );
        Ok(())
    }

    fn check(&self, key: u64, phase: Phase) -> Result<&Job, Error> {
        let job = self.jobs.get(&key).ok_or(Error::Denied)?;
        if job
            .link
            .as_ref()
            .is_some_and(|link| link.disposition != Disposition::Accepted)
        {
            return Err(Error::Denied);
        }
        if job.generation != self.generation || job.phase != phase {
            return Err(Error::Stale);
        }
        self.eligible(&job.manifest)?;
        Ok(job)
    }

    fn record(&mut self, key: u64, kind: Effect, phase: Phase) {
        let job = self.jobs.get_mut(&key).expect("checked job");
        if job.state == ActionState::Prepared {
            job.state = job
                .state
                .apply(ActionEvent::FinalCheckPassed)
                .expect("prepared");
        }
        // A permit is for this boundary only, even if the next effect is a build.
        job.permit = None;
        job.phase = phase;
        self.sequence += 1;
        self.effects.push(Entry {
            sequence: self.sequence,
            key,
            kind,
            delegation: self.generation,
            revocations: self.history.len(),
        });
    }

    /// Optional boundary between recording Started and actual issue. A control
    /// event here wins over the later request, which must still pass check().
    pub fn checkpoint(&mut self, key: u64) -> Result<(), Error> {
        let state = self.check(key, Phase::Prepared)?.state;
        let next = state
            .apply(ActionEvent::FinalCheckPassed)
            .ok_or(Error::Stale)?;
        self.jobs.get_mut(&key).expect("checked").state = next;
        Ok(())
    }
    pub fn request(&mut self, key: u64) -> Result<(), Error> {
        if self
            .check(key, Phase::Prepared)?
            .manifest
            .components
            .is_empty()
        {
            return Err(Error::Denied);
        }
        self.record(key, Effect::Request, Phase::Requested);
        Ok(())
    }
    pub fn phase(&self, key: u64) -> Option<Phase> {
        self.jobs.get(&key).map(|j| j.phase)
    }
    pub fn goal(&self, key: u64) -> Option<GoalState> {
        self.jobs.get(&key).map(|j| j.goal)
    }
    /// Only a new independent report covering the entire failure set proves no need.
    pub fn resolve(&mut self, key: u64, observation: Option<&[u64]>) -> Result<GoalChange, Error> {
        let j = self.jobs.get(&key).ok_or(Error::Invalid)?;
        if self.control != ControlState::Running
            || self.replica != self.snapshot()
            || observation != Some(j.manifest.expected.as_slice())
            || j.finding.is_some()
            || j.link.is_some()
            || !matches!(j.state, ActionState::Prepared | ActionState::Cancelled)
        {
            return Err(Error::Denied);
        }
        let event = if j.goal == GoalState::Held {
            GoalEvent::CloseHeld(HeldClosure::IndependentNaturalResolution)
        } else {
            GoalEvent::ResolvedWithoutChange
        };
        let transition = j.goal.apply(event).ok_or(Error::Stale)?;
        self.jobs.get_mut(&key).expect("checked").goal = GoalState::Dropped;
        self.quarantine(key);
        Ok(transition)
    }

    /// Human adjustment only. Closing an action does not itself close the goal.
    pub fn abandon(&mut self, key: u64, close_goal: bool) -> Result<(), Error> {
        self.abandon_inner(key, close_goal, None)
    }

    pub fn abandon_audited(&mut self, key: u64, audit: Abandonment) -> Result<(), Error> {
        if [audit.operator, audit.rationale, audit.residual_risk].contains(&0) {
            return Err(Error::Invalid);
        }
        self.abandon_inner(key, false, Some(audit))
    }

    fn abandon_inner(
        &mut self,
        key: u64,
        close_goal: bool,
        audit: Option<Abandonment>,
    ) -> Result<(), Error> {
        let j = self.jobs.get_mut(&key).ok_or(Error::Invalid)?;
        let needs_audit = j.state == ActionState::Review
            && j.link
                .as_ref()
                .is_some_and(|link| link.claimed && link.disposition == Disposition::Accepted);
        if needs_audit != audit.is_some() {
            return Err(Error::Denied);
        }
        let reconciled = match j.link.as_ref().map(|link| link.disposition) {
            Some(Disposition::Abandoned(_)) => {
                close_goal && j.state == ActionState::Cancelled && j.pending() == Budget::default()
            }
            // 이동 인수는 유지하고 후속 수신만 포기한다.
            Some(Disposition::Accepted) => {
                j.sent.is_none()
                    && j.finding == Some(Error::Partial)
                    && j.phase == Phase::Quarantined
                    && (j.state == ActionState::Review
                        || (close_goal && j.state == ActionState::Cancelled))
                    && !j.settlements.is_empty()
                    && j.pending() == Budget::default()
                    && self
                        .effects
                        .iter()
                        .any(|e| e.key == key && e.kind == Effect::Receive)
            }
            Some(_) => false,
            None => j.finding == Some(Error::Partial),
        };
        if !reconciled || j.receipts_changed() || j.goal != GoalState::Held {
            return Err(Error::Denied);
        }
        if j.state == ActionState::Review {
            j.state = j
                .state
                .apply(ActionEvent::ReconciledHumanAbandonment)
                .ok_or(Error::Invalid)?;
        }
        if close_goal {
            let GoalChange::AtomicViaActive { end, .. } = j
                .goal
                .apply(GoalEvent::CloseHeld(HeldClosure::SeparateHumanAbandonment))
                .ok_or(Error::Stale)?
            else {
                return Err(Error::Invalid);
            };
            j.goal = end;
        }
        if let (Some(link), Some(audit)) = (&mut j.link, audit) {
            link.abandonment = Some(audit);
        }
        Ok(())
    }
    pub fn received(&self, key: u64) -> usize {
        self.jobs.get(&key).map_or(0, |j| j.received)
    }
    fn quarantine(&mut self, key: u64) {
        if let Some(job) = self.jobs.get_mut(&key) {
            job.phase = Phase::Quarantined;
            if let Some(GoalChange::Direct(next)) = job.goal.apply(GoalEvent::Blocked) {
                job.goal = next;
            }
            job.dynamic = None;
            job.permit = None;
            job.delivery = None;
            job.child = false;
            if job.state == ActionState::Prepared && job.link.is_none() {
                job.reservation = Budget::default();
            }
            job.state = job
                .state
                .apply(ActionEvent::CancelledBeforeStart)
                .or_else(|| job.state.apply(ActionEvent::ReconciliationRequired))
                .unwrap_or(job.state);
        }
    }
    pub fn open(&mut self, key: u64) -> Result<(), Error> {
        self.check(key, Phase::Requested)?;
        self.record(key, Effect::Receive, Phase::Receiving);
        Ok(())
    }
    pub fn arrive(&mut self, key: u64, data: &[u8]) -> Result<(), Error> {
        if self.phase(key) == Some(Phase::Quarantined)
            && self
                .effects
                .iter()
                .any(|e| e.key == key && e.kind == Effect::Request)
        {
            let j = self.jobs.get_mut(&key).expect("quarantined");
            j.late = j.late.saturating_add(data.len());
            return Err(Error::Denied);
        }
        let j = self.check(key, Phase::Receiving)?;
        if data.len() > j.manifest.package.len() - j.bytes.len() {
            self.quarantine(key);
            return Err(Error::Budget);
        }
        let job = self.jobs.get_mut(&key).expect("checked");
        job.bytes.extend_from_slice(data);
        job.received = job.bytes.len();
        Ok(())
    }
    pub fn seal(&mut self, key: u64) -> Result<(), Error> {
        let j = self.check(key, Phase::Receiving)?;
        if j.bytes != j.manifest.package {
            self.quarantine(key);
            return Err(Error::Invalid);
        }
        self.record(key, Effect::Seal, Phase::Sealed);
        Ok(())
    }
    pub fn inspect(&mut self, key: u64, inventory: &[Component]) -> Result<(), Error> {
        let matches = self.check(key, Phase::Sealed)?.manifest.components == inventory;
        self.record(key, Effect::Inspect, Phase::Inspected);
        if !matches {
            self.quarantine(key);
            return Err(Error::Denied);
        }
        Ok(())
    }
    pub fn build(&mut self, key: u64, artifact: Target) -> Result<(), Error> {
        let m = &self.jobs.get(&key).ok_or(Error::Denied)?.manifest;
        let phase = if m.components.is_empty() {
            Phase::Prepared
        } else {
            Phase::Inspected
        };
        if self.check(key, phase)?.manifest.build != artifact {
            self.quarantine(key);
            return Err(Error::Stale);
        }
        self.record(key, Effect::Build, Phase::Built);
        Ok(())
    }
}

impl Trust {
    /// Independent observation of the sealed build, never a tool's success flag.
    pub fn verify(
        &mut self,
        key: u64,
        build: Target,
        observed: Option<&[u64]>,
    ) -> Result<(), Error> {
        let m = &self.check(key, Phase::Built)?.manifest;
        if build != m.build || observed != Some(m.expected.as_slice()) {
            self.quarantine(key);
            return Err(Error::Invalid);
        }
        self.jobs.get_mut(&key).expect("checked").phase = Phase::Tested;
        Ok(())
    }

    pub fn register(&mut self, key: u64, b: Binding) -> Result<(), Error> {
        let m = &self.check(key, Phase::Tested)?.manifest;
        if b != m.binding()
            || self.jobs.values().any(|j| {
                j.dynamic
                    .is_some_and(|v| v.name == b.name && v.provider == b.provider)
            })
        {
            return Err(Error::Denied);
        }
        let j = self.jobs.get_mut(&key).expect("checked");
        j.dynamic = Some(b);
        j.registered = Some(b);
        self.record(key, Effect::Register, Phase::Available);
        Ok(())
    }

    fn trusted_binding(&self, b: Binding) -> bool {
        self.replica == self.snapshot()
            && self.control == ControlState::Running
            && b.catalog != 0
            && b.provider != 0
            && b.version != 0
            && !b.name.is_empty()
            && !self.history.contains(&Block::Publisher(b.provider))
            && !self.blocked().contains(&b.build.id)
            && !self.history.contains(&Block::Release(b.build))
    }

    /// Owner setup only. Reuse the existing static catalog's reviewed read adapter.
    pub fn install_static(
        &mut self,
        b: Binding,
        row: crate::interface::Registration,
    ) -> Result<(), Error> {
        use crate::interface::{Access, Audience, Catalog};
        let audience = Audience {
            subject: b.provider,
            cycle: 1,
            purpose: 1,
            source: 1,
            destination: 2,
            policy: 1,
            model: 1,
            access: Access {
                list_detail: true,
                list_read: true,
                move_detail: false,
                move_write: false,
            },
        };
        if self.fixed.is_some()
            || !self.trusted_binding(b)
            || b.route != Some(Route::Static)
            || b.build.id != u64::from(row.build)
            || b.build.generation != u64::from(row.adapter)
            || b.version != row.version
            || Catalog::assemble(b.catalog, &[row])
                .lookup(audience, b.name)
                .is_none()
        {
            return Err(Error::Denied);
        }
        self.fixed = Some(b);
        Ok(())
    }

    pub fn static_binding(&self) -> Option<Binding> {
        self.fixed.filter(|b| self.trusted_binding(*b))
    }

    fn resolve_binding(&self, key: u64, b: Binding) -> Result<&Job, Error> {
        let route = b.route.ok_or(Error::Invalid)?;
        let phase = match (route, self.phase(key)) {
            (Route::Static, Some(Phase::Prepared)) => Phase::Prepared,
            _ => Phase::Available,
        };
        let j = self.check(key, phase)?;
        let found = match route {
            Route::Static if j.intermediate.is_some() => return Err(Error::Denied),
            Route::Static => self.static_binding(),
            Route::Dynamic => j.dynamic,
        };
        if found != Some(b) || !self.trusted_binding(b) {
            return Err(Error::Denied);
        }
        Ok(j)
    }

    pub fn authorize(&mut self, key: u64, b: Binding, child: bool) -> Result<(), Error> {
        if self.resolve_binding(key, b)?.permit.is_some() {
            return Err(Error::Denied);
        }
        let j = self.jobs.get_mut(&key).expect("checked");
        j.permit = Some(b);
        j.child = child && b.route == Some(Route::Dynamic);
        Ok(())
    }

    pub fn invoke(&mut self, key: u64, b: Binding) -> Result<(), Error> {
        let j = self.resolve_binding(key, b)?;
        if j.permit != Some(b) {
            return Err(Error::Denied);
        }
        match b.route.ok_or(Error::Invalid)? {
            Route::Static => {
                let phase = j.phase;
                self.jobs.get_mut(&key).expect("checked").static_input = Some(b);
                self.record(key, Effect::StaticRead, phase);
            }
            Route::Dynamic => self.record(key, Effect::Invoke, Phase::Running),
        }
        Ok(())
    }

    pub fn read_intermediate(
        &mut self,
        key: u64,
        source: Binding,
        marker: u64,
        grade: FileGrade,
    ) -> Result<(), Error> {
        let j = self.jobs.get(&key).ok_or(Error::Denied)?;
        if marker == 0 || source.route != Some(Route::Static) || j.static_input.is_some() {
            return Err(Error::Denied);
        }
        self.invoke(key, source)?;
        self.jobs.get_mut(&key).expect("invoked").intermediate = Some(Intermediate {
            source,
            marker,
            grade,
            composed: None,
        });
        Ok(())
    }
    pub fn publish(&mut self, key: u64, observed: &[u64]) -> Result<(), Error> {
        let allowed = if self.phase(key) == Some(Phase::Child) {
            Phase::Child
        } else {
            Phase::Running
        };
        let j = self.check(key, allowed)?;
        if let Some(file) = &j.intermediate
            && file.grade == FileGrade::Restricted
            && observed.contains(&file.marker)
        {
            self.quarantine(key);
            return Err(Error::Denied);
        }
        if j.manifest.expected != observed {
            self.quarantine(key);
            return Err(Error::Invalid);
        }
        let j = self.jobs.get_mut(&key).expect("checked");
        j.output = Some(observed.to_vec());
        j.child = false;
        self.record(key, Effect::Publish, Phase::Published);
        Ok(())
    }

    pub fn report(&self, key: u64) -> Option<&[u64]> {
        self.check(key, Phase::Published).ok()?.output.as_deref()
    }
    pub fn compose_output(&mut self, key: u64, field: u64) -> Result<(), Error> {
        let j = self.check(key, Phase::Published)?;
        let file = j.checked_file(self.static_binding())?;
        if j.sent.is_some() || j.state != ActionState::Started || file.composed.is_some() {
            return Err(Error::Denied);
        }
        let selected = j.selected_field(field);
        let j = self.jobs.get_mut(&key).expect("checked");
        let file = j.intermediate.as_mut().ok_or(Error::Denied)?;
        if file.grade == FileGrade::Restricted {
            j.delivery = None;
            j.restricted = true;
            return Err(Error::Denied);
        }
        file.composed = Some([selected.ok_or(Error::Denied)?, file.marker]);
        j.delivery = None;
        Ok(())
    }

    pub fn composed_output(&self, key: u64) -> Option<&[u64]> {
        let j = self.check(key, Phase::Published).ok()?;
        let file = j.checked_file(self.static_binding()).ok()?;
        Some(file.composed.as_ref()?.as_slice())
    }
    pub fn rights(&self, key: u64) -> usize {
        self.jobs.get(&key).map_or(0, |j| {
            usize::from(j.permit.is_some())
                + usize::from(j.child)
                + usize::from(j.delivery.is_some_and(|s| s.grant.until > self.now))
        })
    }
    pub fn child(&mut self, key: u64) -> Result<(), Error> {
        if !self.check(key, Phase::Running)?.child {
            return Err(Error::Denied);
        }
        self.jobs.get_mut(&key).expect("checked").child = false;
        self.record(key, Effect::Child, Phase::Child);
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Conservative,
    Balanced,
    Autonomous,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Read,
    Internal,
    Composed,
    App,
    SystemTrial,
    Install,
    CoreTrial,
    ApplyCore,
    ChangeControl,
}

impl Mode {
    pub fn allows(self, level: Level, delegated: bool, approved: bool) -> Result<(), Error> {
        use Level::*;
        use Mode::*;
        let allowed = match (self, level) {
            (_, ApplyCore | ChangeControl) | (Conservative, Install | CoreTrial) => false,
            (_, Read)
            | (Autonomous, Internal | Composed | App | SystemTrial | CoreTrial)
            | (Balanced, Internal | Composed) => true,
            _ => approved,
        };
        (delegated && allowed).then_some(()).ok_or(Error::Denied)
    }
}
