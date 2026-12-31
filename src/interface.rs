//! 합성 기능의 정적 등록은 권한을 부여하지 않습니다.

use crate::domain::Error;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Access {
    pub list_detail: bool,
    pub move_detail: bool,
    pub list_read: bool,
    pub move_write: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Audience {
    pub subject: u64,
    pub cycle: u64,
    pub purpose: u64,
    pub source: u64,
    pub destination: u64,
    pub policy: u64,
    pub model: u64,
    pub access: Access,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Static,
    Installed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Registration {
    pub route: Route,
    pub build: u16,
    pub version: u16,
    pub adapter: u16,
    pub reviewed: bool,
    pub enabled: bool,
    pub supported: bool,
    pub list: bool,
    pub movement: bool,
}

impl Registration {
    pub const fn reviewed() -> Self {
        Self {
            route: Route::Static,
            build: 1,
            version: 1,
            adapter: 1,
            reviewed: true,
            enabled: true,
            supported: true,
            list: true,
            movement: true,
        }
    }
}

pub struct Catalog {
    instance: Arc<()>,
    generation: u64,
    list: bool,
    movement: bool,
}

pub struct CapabilityRef {
    instance: Arc<()>,
    generation: u64,
    audience: Audience,
    capability: &'static Builtin,
}

pub struct Summary {
    pub name: &'static str,
    pub description: &'static str,
    pub mutation: bool,
    pub reference: CapabilityRef,
}

struct Builtin {
    name: &'static str,
    description: &'static str,
    mutation: bool,
    visible: fn(&Catalog, Access) -> bool,
    detail: &'static str,
}

static BUILTINS: [Builtin; 2] = [
    Builtin {
        name: "cache.list.v1",
        description: "허용된 재생성 캐시만 조회한다. 보호 원본 탐색에는 쓰지 않는다.",
        mutation: false,
        visible: |catalog, access| catalog.list && access.list_detail,
        detail: include_str!("../schemas/capability/cache.list.v1.json"),
    },
    Builtin {
        name: "cache.move.v1",
        description: "공간 부족 시 재생성 캐시 하나만 다른 시험 볼륨으로 옮긴다. 보호 원본은 제외한다.",
        mutation: true,
        visible: |catalog, access| catalog.movement && access.move_detail,
        detail: include_str!("../schemas/capability/cache.move.v1.json"),
    },
];

impl Catalog {
    pub fn reviewed() -> Self {
        Self::assemble(1, &[Registration::reviewed()])
    }

    pub fn assemble(generation: u64, rows: &[Registration]) -> Self {
        // Static claims belong exclusively to the built-in synthetic/cache program.
        let registered = |claims: fn(&Registration) -> bool| {
            let mut candidates = rows
                .iter()
                .filter(|row| row.route == Route::Static && row.enabled && claims(row));
            let Some(row) = candidates.next() else {
                return false;
            };
            candidates.next().is_none()
                && row.build == 1
                && row.version == 1
                && row.adapter == 1
                && row.reviewed
                && row.supported
        };
        Self {
            instance: Arc::new(()),
            generation,
            list: registered(|row| row.list),
            movement: registered(|row| row.movement),
        }
    }

    pub fn discover(&self, a: Audience) -> Result<Vec<Summary>, Error> {
        self.discover_bounded(a, usize::MAX, usize::MAX)
    }

    /// Returns all visible summaries or a budget error, capped at 8 and 2048 bytes.
    /// Each costs the UTF-8 name and description lengths, one mutation byte,
    /// and the inline size of its opaque reference, excluding shared storage.
    pub fn discover_bounded(
        &self,
        a: Audience,
        max_count: usize,
        max_bytes: usize,
    ) -> Result<Vec<Summary>, Error> {
        let limit = max_count.min(8);
        let mut remaining = max_bytes.min(2048);
        let mut summaries = Vec::new();
        for entry in self.visible(a)? {
            if summaries.len() >= limit {
                return Err(Error::Budget);
            }
            let bytes = entry.name.len()
                + entry.description.len()
                + 1
                + std::mem::size_of::<CapabilityRef>();
            remaining = remaining.checked_sub(bytes).ok_or(Error::Budget)?;
            summaries.push(self.summary(a, entry));
        }
        Ok(summaries)
    }

    pub fn lookup(&self, a: Audience, name: &str) -> Option<Summary> {
        let entry = self.visible(a).ok()?.find(|entry| entry.name == name)?;
        Some(self.summary(a, entry))
    }

    pub fn detail(
        &self,
        a: Audience,
        reference: &CapabilityRef,
        max_bytes: usize,
    ) -> Option<String> {
        if !Arc::ptr_eq(&self.instance, &reference.instance)
            || self.generation != reference.generation
            || a != reference.audience
        {
            return None;
        }
        let entry = self
            .visible(a)
            .ok()?
            .find(|entry| std::ptr::eq(*entry, reference.capability))?;
        let (prefix, suffix) = entry.detail.split_once("\"generation\":1,")?;
        let text = format!("{prefix}\"generation\":{},{suffix}", self.generation);
        (text.len() <= max_bytes).then_some(text)
    }

    fn summary(&self, a: Audience, entry: &'static Builtin) -> Summary {
        Summary {
            name: entry.name,
            description: entry.description,
            mutation: entry.mutation,
            reference: CapabilityRef {
                instance: Arc::clone(&self.instance),
                generation: self.generation,
                audience: a,
                capability: entry,
            },
        }
    }

    fn visible(&self, a: Audience) -> Result<impl Iterator<Item = &'static Builtin>, Error> {
        if a.subject == 0
            || a.cycle == 0
            || a.purpose == 0
            || a.source == 0
            || a.destination == 0
            || a.policy == 0
            || a.model == 0
            || a.source == a.destination
        {
            return Err(Error::Invalid);
        }
        Ok(BUILTINS
            .iter()
            .filter(move |entry| (entry.visible)(self, a.access)))
    }
}

#[derive(Clone, Copy)]
pub enum Value<'a> {
    Id(u64),
    Ref(&'a CapabilityRef),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MoveInput {
    pub task_id: u64,
    pub action_id: u64,
    pub item_id: u64,
    pub generation: u64,
    pub from: u64,
    pub to: u64,
}

/// A parsed request is not an authority grant. Execution must freshly repeat
/// [`Catalog::request`] with the real policy audience and consult the `Broker`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    List { volume_id: u64 },
    Move { key: u64, body: MoveInput },
}

impl Catalog {
    fn parse_envelope<'a>(
        envelope: &[(&str, Value<'a>)],
        field_count: usize,
    ) -> Result<(&'a CapabilityRef, Option<u64>), Error> {
        Ok(match envelope {
            [("capability_ref", Value::Ref(reference))] if field_count == 1 => (*reference, None),
            [
                ("capability_ref", Value::Ref(reference)),
                ("key", Value::Id(key)),
            ]
            | [
                ("key", Value::Id(key)),
                ("capability_ref", Value::Ref(reference)),
            ] if field_count == 6 && *key != 0 => (*reference, Some(*key)),
            _ => return Err(Error::Invalid),
        })
    }

    pub fn request(
        &self,
        a: Audience,
        envelope: &[(&str, Value<'_>)],
        fields: &[(&str, Value<'_>)],
    ) -> Result<Request, Error> {
        let (reference, key) = Self::parse_envelope(envelope, fields.len())?;

        if !Arc::ptr_eq(&self.instance, &reference.instance)
            || self.generation != reference.generation
            || a != reference.audience
        {
            return Err(Error::Denied);
        }
        let entry = self
            .visible(a)?
            .find(|entry| std::ptr::eq(*entry, reference.capability))
            .ok_or(Error::Denied)?;

        // Exact arity plus every distinct required name excludes duplicates and extras.
        let id = |name: &str| match fields.iter().find(|(field, _)| *field == name) {
            Some((_, Value::Id(value))) if *value != 0 => Ok(*value),
            _ => Err(Error::Invalid),
        };

        match (entry.name, key) {
            ("cache.list.v1", None) => {
                let volume_id = id("volume_id")?;
                if !a.access.list_read || (volume_id != a.source && volume_id != a.destination) {
                    return Err(Error::Denied);
                }
                Ok(Request::List { volume_id })
            }
            ("cache.move.v1", Some(key)) => {
                let body = MoveInput {
                    task_id: id("task_id")?,
                    action_id: id("action_id")?,
                    item_id: id("item_id")?,
                    generation: id("generation")?,
                    from: id("from")?,
                    to: id("to")?,
                };
                if body.from == body.to {
                    return Err(Error::Invalid);
                }
                if !a.access.move_write || body.from != a.source || body.to != a.destination {
                    return Err(Error::Denied);
                }
                Ok(Request::Move { key, body })
            }
            _ => Err(Error::Invalid),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Item {
    pub item_id: u64,
    pub generation: u64,
    pub size_bytes: i64,
}

#[derive(Clone)]
pub struct ListOutput {
    pub items: Vec<Item>,
    pub observed_at: String,
}

#[derive(Clone)]
pub struct ListEvidence {
    pub volume_id: u64,
    pub current: Vec<Item>,
    pub observed_at: String,
    pub start: crate::domain::Instant,
    pub until: crate::domain::Instant,
    pub now: Option<crate::domain::Instant>,
}

impl Catalog {
    pub fn check_list(
        &self,
        a: Audience,
        reference: &CapabilityRef,
        volume_id: u64,
        output: &ListOutput,
        evidence: &ListEvidence,
    ) -> Result<(), Error> {
        fn valid_utc(stamp: &str) -> bool {
            let bytes = stamp.as_bytes();
            let pattern = b"####-##-##T##:##:##Z";
            if bytes.len() != pattern.len()
                || !bytes
                    .iter()
                    .zip(pattern)
                    .all(|(&byte, &expected)| match expected {
                        b'#' => byte.is_ascii_digit(),
                        _ => byte == expected,
                    })
            {
                return false;
            }

            let pair = |i: usize| 10 * (bytes[i] - b'0') + (bytes[i + 1] - b'0');
            let year = 100 * u16::from(pair(0)) + u16::from(pair(2));
            let days = match pair(5) {
                2 => match (year % 4, year % 100, year % 400) {
                    (0, 1.., _) | (_, _, 0) => 29,
                    _ => 28,
                },
                4 | 6 | 9 | 11 => 30,
                1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
                _ => return false,
            };
            year != 0
                && (1..=days).contains(&pair(8))
                && pair(11) < 24
                && pair(14) < 60
                && pair(17) < 60
        }

        let Request::List { volume_id } = self.request(
            a,
            &[("capability_ref", Value::Ref(reference))],
            &[("volume_id", Value::Id(volume_id))],
        )?
        else {
            return Err(Error::Invalid);
        };

        if output.items.len() > 32 || !valid_utc(&output.observed_at) {
            return Err(Error::Invalid);
        }
        for (i, item) in output.items.iter().enumerate() {
            if item.item_id == 0
                || item.generation == 0
                || !(0..=2_147_483_648).contains(&item.size_bytes)
                || output.items[..i]
                    .iter()
                    .any(|other| other.item_id == item.item_id)
            {
                return Err(Error::Invalid);
            }
        }

        let now = evidence.now.ok_or(Error::Stale)?;
        if evidence.volume_id != volume_id
            || evidence.observed_at != output.observed_at
            || evidence.start.boot_id != now.boot_id
            || evidence.until.boot_id != now.boot_id
            || !(evidence.start.ms..evidence.until.ms).contains(&now.ms)
            || evidence.current.len() != output.items.len()
            || !output
                .items
                .iter()
                .all(|item| evidence.current.contains(item))
        {
            return Err(Error::Stale);
        }
        Ok(())
    }
}

use crate::{broker, domain};

/// Trusted control supplies the current `audience`, selected `target`, `lease`, and `reservation`.
/// Only `envelope` and `fields` come from the untrusted request.
#[derive(Clone, Copy)]
pub struct MoveCall<'a> {
    pub audience: Audience,
    pub envelope: [(&'static str, Value<'a>); 2],
    pub fields: [(&'static str, Value<'a>); 6],
    pub target: broker::Body,
    pub reservation: domain::Budget,
    pub lease: Option<&'a broker::Lease>,
}

impl<'a> MoveCall<'a> {
    // The broker checks the grant against live control. A fresh reference must
    // independently match the policy captured when the lease was issued.
    fn checked_lease(&self) -> Result<&'a broker::Lease, Error> {
        let lease = self.lease.ok_or(Error::Denied)?;
        if lease.policy_version() != self.audience.policy {
            return Err(Error::Stale);
        }
        Ok(lease)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub action_id: u64,
    pub status: domain::ActionState,
}

#[derive(PartialEq, Eq)]
struct MoveBinding {
    input: MoveInput,
    subject: u64,
    target: broker::Body,
    generation: u64,
}

pub struct Gateway {
    catalog: Catalog,
    broker: broker::Broker,
    bindings: std::collections::BTreeMap<u64, MoveBinding>,
    attempt_policies: std::collections::BTreeMap<u64, u64>,
    verified_sequences: std::collections::BTreeMap<u64, u64>,
}

impl Gateway {
    pub fn new(catalog: Catalog) -> Self {
        Self {
            catalog,
            broker: broker::Broker::default(),
            bindings: std::collections::BTreeMap::new(),
            attempt_policies: std::collections::BTreeMap::new(),
            verified_sequences: std::collections::BTreeMap::new(),
        }
    }

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    /// Trusted control only; not a model endpoint.
    pub fn broker(&self) -> &broker::Broker {
        &self.broker
    }

    pub fn replace(&mut self, control: &mut broker::Control, next: Catalog) -> Result<(), Error> {
        if next.generation <= self.catalog.generation {
            return Err(Error::Stale);
        }
        control.invalidate()?;
        self.catalog = next;
        Ok(())
    }

    fn validate_binding(
        &mut self,
        control: &mut broker::Control,
        call: &MoveCall<'_>,
    ) -> Result<(u64, MoveBinding), Error> {
        let a = call.audience;
        let Request::Move { key, body: input } =
            self.catalog.request(a, &call.envelope, &call.fields)?
        else {
            return Err(Error::Invalid);
        };
        if call.lease.is_none() {
            return Err(Error::Denied);
        }

        let target = call.target;
        if a.subject == 0 || a.purpose == 0 || target.task.purpose_id != a.purpose {
            return Err(Error::Denied);
        }

        // The zero-budget probe checks authority and freshness without recording.
        let key_conflict =
            match self
                .broker
                .prepare(control, key, target, domain::Budget::default(), call.lease)
            {
                Ok(_) | Err(Error::Budget) => false,
                Err(Error::KeyConflict) => true,
                Err(error) => return Err(error),
            };

        // For a bound key, only its own owner matters.
        let hidden = match self.bindings.get(&key) {
            Some(owner) => owner.subject != a.subject,
            None => self.bindings.iter().any(|(&other_key, other)| {
                other.subject != a.subject
                    && (other.target == target
                        || (other.target.task.purpose_id == a.purpose
                            && other.input.action_id == input.action_id)
                        || (other.target.item.target.id == target.item.target.id
                            && matches!(
                                self.broker.state(other_key),
                                None | Some(
                                    domain::ActionState::Prepared
                                        | domain::ActionState::Started
                                        | domain::ActionState::Checking
                                        | domain::ActionState::Review
                                        | domain::ActionState::NotRun
                                )
                            )))
            }),
        };
        if hidden {
            return Err(Error::Denied);
        }
        if !self.bindings.contains_key(&key) && input.generation != target.item.target.generation {
            return Err(Error::Stale);
        }
        if key_conflict {
            return Err(Error::KeyConflict);
        }

        let binding = MoveBinding {
            input,
            subject: a.subject,
            target,
            generation: self.catalog.generation,
        };
        if let Some(previous) = self.bindings.get(&key) {
            if previous != &binding {
                return Err(Error::KeyConflict);
            }
        } else {
            if self.broker.state(key).is_some() {
                return Err(Error::Unavailable);
            }
            if self.bindings.values().any(|other| {
                other.target.task.purpose_id == a.purpose
                    && other.input.action_id == input.action_id
            }) {
                return Err(Error::KeyConflict);
            }
        }

        if input.task_id != target.task.task_id
            || input.from != a.source
            || input.to != a.destination
            || input.from != target.source.id
            || input.to != target.destination.id
            || input.item_id != target.item.target.id
        {
            return Err(Error::Denied);
        }
        if target.item.bytes > 2_147_483_648 || target.contract != 1 || target.implementation != 1 {
            return Err(Error::Invalid);
        }
        if self.broker.state(key).is_none() {
            self.check_change_slot(key, input.item_id)?;
        }
        Ok((key, binding))
    }

    fn check_change_slot(&self, key: u64, item_id: u64) -> Result<(), Error> {
        // The synthetic concurrency budget allows only one pending change across items.
        if self.bindings.iter().any(|(&other_key, other)| {
            other_key != key
                && other.input.item_id != item_id
                && matches!(
                    self.broker.state(other_key),
                    Some(
                        domain::ActionState::Prepared
                            | domain::ActionState::Started
                            | domain::ActionState::Checking
                            | domain::ActionState::Review
                    )
                )
        }) {
            return Err(Error::Budget);
        }
        Ok(())
    }

    pub fn prepare(
        &mut self,
        control: &mut broker::Control,
        call: &MoveCall<'_>,
    ) -> Result<Status, Error> {
        let (key, binding) = self.validate_binding(control, call)?;
        let lease = call.checked_lease()?;
        let action_id = binding.input.action_id;
        let result =
            self.broker
                .prepare(control, key, binding.target, call.reservation, Some(lease));
        // Pin an uncertain tail until recovery, but never a failed first write.
        if (result.is_ok() || self.broker.pending_admission(key))
            && let std::collections::btree_map::Entry::Vacant(entry) = self.bindings.entry(key)
        {
            entry.insert(binding);
            self.attempt_policies.insert(key, lease.policy_version());
        }
        Ok(Status {
            action_id,
            status: result?,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MoveOutput {
    pub action_id: u64,
    pub status: domain::ActionState,
    pub item_id: u64,
    pub processed_bytes: i64,
    pub evidence_ref: u64,
}

impl Gateway {
    fn dispatch_binding<'a>(
        &mut self,
        control: &mut broker::Control,
        call: &MoveCall<'a>,
    ) -> Result<(u64, &'a broker::Lease), Error> {
        let (reference, _) = Catalog::parse_envelope(&call.envelope, call.fields.len())?;
        if !Arc::ptr_eq(&reference.instance, &self.catalog.instance) {
            return Err(Error::Stale);
        }
        let (key, binding) = self.validate_binding(control, call)?;
        if self.bindings.get(&key) != Some(&binding) {
            return Err(Error::Denied);
        }
        // A status replay never changes the policy fence of a live attempt.
        if matches!(
            self.broker.state(key),
            Some(domain::ActionState::Prepared | domain::ActionState::Started)
        ) && self.attempt_policies.get(&key) != Some(&call.audience.policy)
        {
            // Fail closed for this attempt, not for unrelated grants. Only the
            // trusted supervisor can change policy or advance the control fence.
            self.attempt_policies.remove(&key);
            return Err(Error::Stale);
        }
        Ok((key, call.checked_lease()?))
    }

    /// Trusted explicit retry, not a scheduler. There are no automatic calls.
    /// `start` still performs the final need check.
    pub fn retry(
        &mut self,
        control: &mut broker::Control,
        call: &MoveCall<'_>,
    ) -> Result<Status, Error> {
        let (key, lease) = self.dispatch_binding(control, call)?;
        let binding = self.bindings.get(&key).ok_or(Error::Denied)?;
        if self.broker.state(key) == Some(domain::ActionState::NotRun) {
            self.check_change_slot(key, binding.input.item_id)?;
        }
        let action_id = binding.input.action_id;
        let status = self.broker.retry(control, key, call.reservation, lease)?;
        self.attempt_policies.insert(key, lease.policy_version());
        Ok(Status { action_id, status })
    }

    pub fn start(
        &mut self,
        control: &mut broker::Control,
        world: &crate::adapters::phase2::World,
        call: &MoveCall<'_>,
    ) -> Result<domain::ActionState, Error> {
        let (key, lease) = self.dispatch_binding(control, call)?;
        let proposal = self.broker.propose_start(control, key, lease)?;
        let status = self.broker.confirm_start(control, world, proposal)?;
        if status == domain::ActionState::Cancelled
            && world.permits_effect(call.target) == Err(Error::Stale)
        {
            return Err(Error::Stale);
        }
        Ok(status)
    }

    pub fn effect(
        &mut self,
        control: &mut broker::Control,
        world: &mut crate::adapters::phase2::World,
        call: &MoveCall<'_>,
        stage: crate::adapters::phase2::Stage,
    ) -> Result<(), Error> {
        let (key, lease) = self.dispatch_binding(control, call)?;
        // After world.apply, a recording failure or lost checkpoint CAS reply
        // can yield Unavailable, so retrying could repeat the effect.
        match self.broker.effect(control, world, key, lease, stage) {
            Err(Error::Unavailable) => Err(Error::Unknown),
            result => result,
        }
    }

    /// Trusted control only; not a model endpoint.
    pub fn recover(&mut self, control: &mut broker::Control) -> Result<(), Error> {
        self.catalog.instance = Arc::new(());
        let image = self.broker.snapshot();
        let base = image.sequence();
        let restored = broker::Broker::restore(image, control)?;
        // Restore keeps the local base or accepts exactly one confirmed tail record.
        // Only Checking -> Verified identifies a lost verification at that successor.
        if let Some(next) = base.checked_add(1)
            && restored.snapshot().sequence() == next
        {
            for &key in self.bindings.keys() {
                if self.broker.state(key) == Some(domain::ActionState::Checking)
                    && restored.state(key) == Some(domain::ActionState::Verified)
                {
                    self.verified_sequences.entry(key).or_insert(next);
                }
            }
        }
        self.broker = restored;
        // A lost reply can hide a successful confirmation, so only prune pins absent from the restored ledger.
        self.bindings
            .retain(|&key, _| self.broker.state(key).is_some());
        self.attempt_policies
            .retain(|&key, _| self.broker.state(key).is_some());
        Ok(())
    }

    /// Trusted control only; not a model endpoint.
    pub fn reconcile(
        &mut self,
        control: &mut broker::Control,
        world: &crate::adapters::phase2::World,
        key: u64,
    ) -> Result<Status, Error> {
        let binding = self.bindings.get(&key).ok_or(Error::Unknown)?;
        let action_id = binding.input.action_id;
        let was_verified = self.broker.state(key) == Some(domain::ActionState::Verified);
        let status = self.broker.confirm_reconciliation(control, world, key)?;
        if !was_verified && status == domain::ActionState::Verified {
            self.verified_sequences
                .entry(key)
                .or_insert_with(|| self.broker.snapshot().sequence());
        }
        Ok(Status { action_id, status })
    }

    pub fn check_output(
        &mut self,
        control: &mut broker::Control,
        world: &crate::adapters::phase2::World,
        call: &MoveCall<'_>,
        output: &MoveOutput,
    ) -> Result<(), Error> {
        let (key, binding) = self.validate_binding(control, call)?;
        call.checked_lease()?;
        if self.bindings.get(&key) != Some(&binding)
            || self.broker.state(key) != Some(domain::ActionState::Verified)
        {
            return Err(Error::Unknown);
        }

        let expected = MoveOutput {
            action_id: binding.input.action_id,
            status: domain::ActionState::Verified,
            item_id: binding.input.item_id,
            processed_bytes: i64::try_from(binding.target.item.bytes)
                .map_err(|_| Error::Unknown)?,
            evidence_ref: *self.verified_sequences.get(&key).ok_or(Error::Unknown)?,
        };
        if output.evidence_ref == 0 || output.processed_bytes < 0 || *output != expected {
            return Err(Error::Unknown);
        }

        if !matches!(
            self.broker.reconcile(control, world, key)?,
            broker::Finding::Verified
        ) {
            return Err(Error::Unknown);
        }
        let observed = world.observe();
        if observed.source.is_some()
            || observed.destination != Some(call.target.item)
            || !observed.protected_unchanged
        {
            return Err(Error::Unknown);
        }
        Ok(())
    }
}
