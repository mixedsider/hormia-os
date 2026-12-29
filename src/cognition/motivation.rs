//! Pure motivation, drive-stage, space-gap, and evaluation-window policy rules.
//!
//! # Purpose
//! Evaluate canonical observation identity, deduplication, quarantine, conflict
//! holding, independent support counting, deterministic signal identity, space-gap
//! math (`F`/`Q`/`R`), finite 3-stage drive transitions (`None < Clue < Active`),
//! priority tie-breaking, `Proposal` allowlist checks, and pre-entry evaluation
//! budget/window admission for Phase 1 synthetic inputs (ADR-0004, ADR-0009).
//!
//! # Non-Goals & Layering
//! - Pure value-in / decision-out rules only: imports only `crate::domain::*` and `std`.
//! - No `crate::ports`, no I/O, no filesystem/network/system clock, no global mutable
//!   state, no `unsafe`, no external crates, and no `RandomState`/`DefaultHasher`.
//! - Does not execute goals, reserve/settle broker ledgers, or rewrite ADR-0004 specs.
//! - Does not score drives with weighted sums or learned rewards (ADR-0004).
//! - Does not hardcode scenario test fixtures (TTL, emergency window, window bounds,
//!   evaluation cap, reserve, exploration cap, backoff, review interval, deferral alert)
//!   as production defaults; callers must pass explicit configuration values.
//!
//! # Inputs & Outputs
//! - Inputs: `Delivery` + `ObservationProvenance`, explicit `WorkWindow` and
//!   `WindowConfig`, virtual clock `Option<Instant>`, `ControlState`, `BudgetPool`
//!   snapshots, persistent counter snapshots, and `ProposalEnvelope` + `InferenceInput`.
//! - Outputs: canonical `IngestionResult`, `Signal`/`SignalIdentity`, `SpaceGapDecision`,
//!   `DriveDecision`, `CombinedRecommendation`, `CandidateRank` ordering, `DeferralAlert`,
//!   `ValidatedProposal`, `EvalAdmission`, `OutcomeBinding`, `SettlementResult`,
//!   `GoalEvalLink`, `EffectWindowStatus`, and next-review instants.
//!
//! # Key Invariants & Failure Paths
//! - `Receipt` metadata (`received_at`, `sequence`, `collection_id`, `delivery_id`)
//!   is discarded on ingestion and never affects identity, support, freshness, or expiry.
//! - Identical `ObservationKey` + identical canonical body deduplicates without adding
//!   support or extending `valid_until`; differing canonical fields quarantine both.
//! - Distinct `cause_id` with the same `(source_id, observation_id)` yields a distinct
//!   key and updates latest state without adding independent support when `source_id`,
//!   `fault_domain`, `cause_id`, or `lineage` overlap (or when `fault_domain` is `None`).
//! - Late-arriving older `observed_at` samples never roll back latest state or add support.
//! - Conflicting per-source latest values retain both and hold regardless of arrival order.
//! - Signal IDs derive deterministically from canonical fields only; same ID with differing
//!   content quarantines both signals.
//! - `UnreflectedConsumption::Unknown` never defaults to zero and blocks prediction and
//!   natural resolution, while fresh direct `F < R` may still evaluate current shortfall.
//! - `ControlState::blocker()`, missing permissions, missing/short budget across any of
//!   the 8 `Budget` dimensions, exhausted `K` caps, or exploration caps block entry with
//!   explicit `Error` values.
//! - Continuation of an already-admitted `(purpose_id, evaluation_id)` adds zero new
//!   evaluation count; late-bound `K` exhaustion settles to `PurposeOrdinaryOnly` without
//!   touching `K` counters or protected emergency shares.
//! - Counters are boot-invariant and keyed independently of `boot_id` and window labels.
//! - All arithmetic uses `checked_*`, `saturating_*`, or `u128` comparisons to avoid overflow.
//!
//! # Scenario Coverage
//! - `D01`, `D07`, `D09`, `D11`, `D12`, `D16`, `X20`, `X21`: evaluation admission,
//!   emergency reserve, continuation vs new ID, late-bound `K` settlement, exploration cap,
//!   backoff, reboot invalidation, counter non-reset, `check_effect_window`.
//! - `D02`, `I06`, `X16`, `X17`: `F`/`Q`/`R` space-gap math and natural-resolution eligibility.
//! - `D03`, `D05`, `X18`: receipt stripping, canonical dedup/quarantine, independence,
//!   watermark non-rollback, permutation-invariant conflict hold.
//! - `D04`, `D06`, `D15`: 6 drives, top-down 6-row transition table, validity overlap,
//!   `Improvement`/`Assistance` delegation gate & selective withdrawal, `Curiosity` gate.
//! - `D13`, `D14`: priority tie-breaking, single deferral alert, `Proposal` allowlist.

use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, BTreeSet};

use crate::domain::{
    Budget, ControlState, Delivery, Error, Fact, GoalChange, GoalEvent, GoalState, HeldClosure,
    InferenceInput, Instant, Observation, ObservationKey, Proposal, ProposalKind, Target,
};

#[cfg(test)]
pub(super) const MODULE: &str = module_path!();

/// Maximum node count for exact independent-set backtracking before greedy fallback.
const EXACT_MIS_LIMIT: usize = 24;

/// Logical performance outcome key `K = (purpose_id, target_id, outcome_id, window_id)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OutcomeKey {
    pub purpose_id: u64,
    pub target_id: u64,
    pub outcome_id: u64,
    pub window_id: u64,
}

/// Boot- and window-label-invariant logical counter identity.
///
/// Renaming `window_id` or rebooting (`boot_id` change) preserves this identity
/// so evaluation and exploration counters cannot be reset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LogicalCounterKey {
    pub purpose_id: u64,
    pub target_id: u64,
    pub outcome_id: u64,
}

impl OutcomeKey {
    /// Extract the persistent logical identity independent of `window_id`.
    pub const fn logical_counter_key(self) -> LogicalCounterKey {
        LogicalCounterKey {
            purpose_id: self.purpose_id,
            target_id: self.target_id,
            outcome_id: self.outcome_id,
        }
    }
}

/// Ordering/hashing wrapper for [`Instant`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CanonicalInstant {
    pub boot_id: u64,
    pub ms: u64,
}

impl From<Instant> for CanonicalInstant {
    fn from(value: Instant) -> Self {
        Self {
            boot_id: value.boot_id,
            ms: value.ms,
        }
    }
}

impl From<CanonicalInstant> for Instant {
    fn from(value: CanonicalInstant) -> Self {
        Self {
            boot_id: value.boot_id,
            ms: value.ms,
        }
    }
}

/// Ordering/hashing wrapper for [`Target`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CanonicalTarget {
    pub id: u64,
    pub generation: u64,
}

impl From<Target> for CanonicalTarget {
    fn from(value: Target) -> Self {
        Self {
            id: value.id,
            generation: value.generation,
        }
    }
}

impl From<CanonicalTarget> for Target {
    fn from(value: CanonicalTarget) -> Self {
        Self {
            id: value.id,
            generation: value.generation,
        }
    }
}

/// Ordering/hashing wrapper for [`ObservationKey`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CanonicalObservationKey {
    pub source_id: u64,
    pub cause_id: u64,
    pub observation_id: u64,
}

impl From<ObservationKey> for CanonicalObservationKey {
    fn from(value: ObservationKey) -> Self {
        Self {
            source_id: value.source_id,
            cause_id: value.cause_id,
            observation_id: value.observation_id,
        }
    }
}

impl From<CanonicalObservationKey> for ObservationKey {
    fn from(value: CanonicalObservationKey) -> Self {
        Self {
            source_id: value.source_id,
            cause_id: value.cause_id,
            observation_id: value.observation_id,
        }
    }
}

/// Ordering/hashing wrapper for [`Fact`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CanonicalFact {
    FreeBytes(u64),
    ScheduledConsumption {
        boot_id: u64,
        at_ms: u64,
        bytes: u64,
    },
    ProtectedOriginalIntact(bool),
}

impl From<Fact> for CanonicalFact {
    fn from(value: Fact) -> Self {
        match value {
            Fact::FreeBytes(bytes) => Self::FreeBytes(bytes),
            Fact::ScheduledConsumption { at, bytes } => Self::ScheduledConsumption {
                boot_id: at.boot_id,
                at_ms: at.ms,
                bytes,
            },
            Fact::ProtectedOriginalIntact(intact) => Self::ProtectedOriginalIntact(intact),
        }
    }
}

impl From<CanonicalFact> for Fact {
    fn from(value: CanonicalFact) -> Self {
        match value {
            CanonicalFact::FreeBytes(bytes) => Self::FreeBytes(bytes),
            CanonicalFact::ScheduledConsumption {
                boot_id,
                at_ms,
                bytes,
            } => Self::ScheduledConsumption {
                at: Instant { boot_id, ms: at_ms },
                bytes,
            },
            CanonicalFact::ProtectedOriginalIntact(intact) => Self::ProtectedOriginalIntact(intact),
        }
    }
}

/// Topic category identifying which observations describe the same underlying fact.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FactTopic {
    FreeSpace,
    ScheduledConsumption,
    ProtectedOriginal,
}

impl FactTopic {
    pub const fn of(fact: Fact) -> Self {
        match fact {
            Fact::FreeBytes(_) => Self::FreeSpace,
            Fact::ScheduledConsumption { .. } => Self::ScheduledConsumption,
            Fact::ProtectedOriginalIntact(_) => Self::ProtectedOriginal,
        }
    }
}

/// Measurement unit bound into the canonical observation body.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ValueUnit {
    Bytes,
    Boolean,
    Count,
    Millis,
}

/// Half-open delegated work window `[start_ms, deadline_ms)` on a single boot axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkWindow {
    pub boot_id: u64,
    pub start_ms: u64,
    pub deadline_ms: u64,
    pub emergency_window_ms: u64,
}

impl WorkWindow {
    /// Returns `true` when `start_ms < deadline_ms`.
    pub const fn is_valid(&self) -> bool {
        self.start_ms < self.deadline_ms
    }

    /// Returns the emergency-window start clamped to at least `start_ms`.
    pub fn emergency_start_ms(&self) -> u64 {
        self.deadline_ms
            .saturating_sub(self.emergency_window_ms)
            .max(self.start_ms)
    }

    /// Returns `true` when `now` matches `boot_id` and satisfies `start_ms <= now < deadline_ms`.
    pub fn is_in_window(&self, now: Option<Instant>) -> bool {
        self.is_valid()
            && now.is_some_and(|t| {
                t.boot_id == self.boot_id && self.start_ms <= t.ms && t.ms < self.deadline_ms
            })
    }

    /// Returns `true` when `now` is inside the active window and `0 < deadline - now <= emergency_window_ms`.
    pub fn is_imminent(&self, now: Option<Instant>) -> bool {
        self.is_valid()
            && now.is_some_and(|t| {
                t.boot_id == self.boot_id
                    && self.start_ms <= t.ms
                    && t.ms < self.deadline_ms
                    && (self.deadline_ms - t.ms) <= self.emergency_window_ms
            })
    }
}

/// Result of checking a monotonic timestamp against a half-open effect window `[start, deadline)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectWindowStatus {
    WithinWindow,
    BeforeStart,
    DeadlineReached,
    ClockUnknown,
    BootMismatch,
    InvalidWindow,
}

impl EffectWindowStatus {
    pub const fn is_within(self) -> bool {
        matches!(self, Self::WithinWindow)
    }
}

/// Pure boundary check for `start <= now < deadline` on a matching `boot_id` (`D01`, `D09`).
pub fn check_effect_window(
    start: Instant,
    now: Option<Instant>,
    deadline: Instant,
) -> EffectWindowStatus {
    if start.boot_id != deadline.boot_id || start.ms >= deadline.ms {
        return EffectWindowStatus::InvalidWindow;
    }
    let Some(t) = now else {
        return EffectWindowStatus::ClockUnknown;
    };
    if t.boot_id != start.boot_id {
        return EffectWindowStatus::BootMismatch;
    }
    if t.ms < start.ms {
        return EffectWindowStatus::BeforeStart;
    }
    if t.ms >= deadline.ms {
        return EffectWindowStatus::DeadlineReached;
    }
    EffectWindowStatus::WithinWindow
}

/// Explicit policy configuration for a work window.
///
/// Intentionally does not implement `Default` so scenario fixtures are never
/// hardcoded as production defaults.
///
/// `reserved_emergency_budget` is enforced against ordinary requests (`P2..P4` and
/// pending-outcome entries) while `emergency_evals_used < reserved_emergency_evaluations`
/// via `max(pool.protected_emergency, config.reserved_emergency_budget)` per dimension.
/// When `reserved_emergency_evaluations == 0`, `reserved_emergency_budget` must be
/// `Budget::default()` or admission fails closed with [`Error::Budget`].
/// `queue_review_interval_ms` is a caller-supplied scheduling interval used externally
/// (for example by the cycle loop) to compute `ReviewScheduleInputs::queue_review_at_ms`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowConfig {
    pub max_evaluations: u64,
    pub reserved_emergency_evaluations: u64,
    pub reserved_emergency_budget: Budget,
    pub max_explorations: u64,
    pub backoff_initial_ms: u64,
    pub backoff_max_ms: u64,
    pub max_consecutive_deferrals: u64,
    pub queue_review_interval_ms: u64,
}

/// Provenance fields carried alongside `crate::domain::Observation` in the canonical body.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObservationProvenance {
    pub clock_id: u64,
    pub time_unit_ms: u64,
    pub unit: ValueUnit,
    pub measurer_version: u64,
    pub lineage: Vec<CanonicalObservationKey>,
    pub fault_domain: Option<u64>,
    pub direct_measurement: bool,
    pub is_prediction: bool,
}

/// Delivered observation paired with its canonical provenance metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObservationRecord {
    pub delivery: Delivery,
    pub provenance: ObservationProvenance,
}

/// Canonicalized observation with transport `Receipt` structurally removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CanonicalObservation {
    pub key: CanonicalObservationKey,
    pub target: Target,
    pub observed_at: Instant,
    pub valid_until: Instant,
    pub fact: Fact,
    pub provenance: ObservationProvenance,
}

impl CanonicalObservation {
    fn from_record(record: &ObservationRecord) -> Self {
        let body = record.delivery.body;
        let mut provenance = record.provenance.clone();
        provenance.lineage.sort();
        provenance.lineage.dedup();
        Self {
            key: CanonicalObservationKey::from(body.key),
            target: body.target,
            observed_at: body.observed_at,
            valid_until: body.valid_until,
            fact: body.fact,
            provenance,
        }
    }

    fn as_domain_observation(&self) -> Observation {
        Observation {
            key: ObservationKey::from(self.key),
            target: self.target,
            observed_at: self.observed_at,
            valid_until: self.valid_until,
            fact: self.fact,
        }
    }

    fn unit_and_clock_consistent(&self) -> bool {
        if self.provenance.time_unit_ms == 0 {
            return false;
        }
        match self.fact {
            Fact::FreeBytes(_) => self.provenance.unit == ValueUnit::Bytes,
            Fact::ScheduledConsumption { at, .. } => {
                self.provenance.unit == ValueUnit::Bytes && at.boot_id == self.observed_at.boot_id
            }
            Fact::ProtectedOriginalIntact(_) => self.provenance.unit == ValueUnit::Boolean,
        }
    }

    fn canonical_sort_key(
        &self,
    ) -> (
        CanonicalInstant,
        u64,
        u64,
        u64,
        CanonicalTarget,
        CanonicalFact,
    ) {
        (
            CanonicalInstant::from(self.observed_at),
            self.key.source_id,
            self.key.observation_id,
            self.key.cause_id,
            CanonicalTarget::from(self.target),
            CanonicalFact::from(self.fact),
        )
    }

    /// Checks target/generation, matching boot, half-open validity, and required `clock_id`.
    ///
    /// Fails closed (returns `false`) when `expected_clock_id` is `None` so raw timestamps
    /// from distinct or unspecified clock domains are never compared.
    pub fn is_fresh(
        &self,
        expected_target: Target,
        now: Option<Instant>,
        expected_clock_id: Option<u64>,
    ) -> bool {
        let Some(clock_id) = expected_clock_id else {
            return false;
        };
        self.unit_and_clock_consistent()
            && self.provenance.clock_id == clock_id
            && self.as_domain_observation().is_fresh(expected_target, now)
    }

    /// Returns the half-open validity interval if valid on a single boot.
    pub fn validity_interval(&self) -> Option<ValidityInterval> {
        if self.observed_at.boot_id == self.valid_until.boot_id
            && self.observed_at.ms < self.valid_until.ms
        {
            Some(ValidityInterval {
                boot_id: self.observed_at.boot_id,
                start_ms: self.observed_at.ms,
                end_ms: self.valid_until.ms,
            })
        } else {
            None
        }
    }

    /// Returns the fact topic category derived from `self.fact`.
    pub const fn topic(&self) -> FactTopic {
        FactTopic::of(self.fact)
    }
}

/// Reason an observation key was quarantined during ingestion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum QuarantineReason {
    BodyConflict,
}

/// Quarantine record emitted when conflicting canonical bodies share an `ObservationKey`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct QuarantineRecord {
    pub key: CanonicalObservationKey,
    pub reason: QuarantineReason,
}

/// Deterministic result of canonical observation ingestion (`D03`, `D05`, `X18`).
///
/// `quarantined_targets` fails closed for the lifetime of this `IngestionResult` epoch;
/// callers clear it only when starting a fresh ingestion epoch (for example after reboot
/// or controlled joint re-measurement recovery).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IngestionResult {
    pub accepted: BTreeMap<CanonicalObservationKey, CanonicalObservation>,
    pub quarantined: BTreeMap<CanonicalObservationKey, QuarantineRecord>,
    pub deduplicated_count: usize,
    pub quarantined_targets: BTreeSet<(CanonicalTarget, FactTopic)>,
}

/// Strip transport receipts, deduplicate identical canonical bodies, and quarantine
/// both sides of any same-key canonical conflict.
///
/// Grouping by [`CanonicalObservationKey`] before classification guarantees that
/// `accepted`, `quarantined`, `quarantined_targets`, and `deduplicated_count` are all
/// independent of input arrival order. Conflicting keys contribute `0` to
/// `deduplicated_count`.
pub fn ingest_observations(records: &[ObservationRecord]) -> IngestionResult {
    struct KeyGroup {
        first: CanonicalObservation,
        count: usize,
        conflicted: bool,
        targets: BTreeSet<(CanonicalTarget, FactTopic)>,
    }

    let mut groups: BTreeMap<CanonicalObservationKey, KeyGroup> = BTreeMap::new();
    for record in records {
        let canon = CanonicalObservation::from_record(record);
        let key = canon.key;
        let target_topic = (CanonicalTarget::from(canon.target), canon.topic());
        if let Some(group) = groups.get_mut(&key) {
            group.count += 1;
            group.targets.insert(target_topic);
            if group.first != canon {
                group.conflicted = true;
            }
        } else {
            let mut targets = BTreeSet::new();
            targets.insert(target_topic);
            groups.insert(
                key,
                KeyGroup {
                    first: canon,
                    count: 1,
                    conflicted: false,
                    targets,
                },
            );
        }
    }

    let mut accepted: BTreeMap<CanonicalObservationKey, CanonicalObservation> = BTreeMap::new();
    let mut quarantined: BTreeMap<CanonicalObservationKey, QuarantineRecord> = BTreeMap::new();
    let mut quarantined_targets: BTreeSet<(CanonicalTarget, FactTopic)> = BTreeSet::new();
    let mut deduplicated_count = 0usize;

    for (key, group) in groups {
        if group.conflicted {
            quarantined_targets.extend(group.targets);
            quarantined.insert(
                key,
                QuarantineRecord {
                    key,
                    reason: QuarantineReason::BodyConflict,
                },
            );
        } else {
            deduplicated_count += group.count.saturating_sub(1);
            accepted.insert(key, group.first);
        }
    }

    IngestionResult {
        accepted,
        quarantined,
        deduplicated_count,
        quarantined_targets,
    }
}

/// Outcome of resolving per-source latest observations for a single `(target, topic)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FactResolution {
    Empty,
    Agreed {
        fact: Fact,
        supporting: Vec<CanonicalObservation>,
        independent_support: usize,
    },
    Conflict {
        retained: Vec<CanonicalObservation>,
    },
}

/// Resolve fresh, non-quarantined, non-superseded observations for `(target, topic)`
/// independently of input arrival order (`D03`, `D05`, `X18`).
///
/// Fails closed when `now` or `expected_clock_id` is `None`, and returns
/// [`FactResolution::Conflict`] if fresh matching observations carry more than one
/// distinct `time_unit_ms` (checked before per-source latest selection so a fine-grained
/// reading cannot overwrite a coarse-grained one). `last_processed_at` acts as a global
/// `(target, topic)` watermark owned by the `cycle` orchestrator and must be reset on
/// reboot. Differing `ScheduledConsumption { at, bytes }` entries on the same
/// `(target, topic)` hold as [`FactResolution::Conflict`].
pub fn resolve_latest_fact(
    ingestion: &IngestionResult,
    target: Target,
    topic: FactTopic,
    now: Option<Instant>,
    last_processed_at: Option<Instant>,
    expected_clock_id: Option<u64>,
) -> FactResolution {
    if ingestion
        .quarantined_targets
        .contains(&(CanonicalTarget::from(target), topic))
    {
        return FactResolution::Conflict {
            retained: Vec::new(),
        };
    }
    if now.is_none() || expected_clock_id.is_none() {
        return FactResolution::Empty;
    }

    let mut fresh: Vec<&CanonicalObservation> = Vec::new();
    let mut time_units: BTreeSet<u64> = BTreeSet::new();
    for obs in ingestion.accepted.values() {
        if obs.topic() != topic || !obs.is_fresh(target, now, expected_clock_id) {
            continue;
        }
        time_units.insert(obs.provenance.time_unit_ms);
        fresh.push(obs);
    }
    if fresh.is_empty() {
        return FactResolution::Empty;
    }
    if time_units.len() > 1 {
        let mut retained: Vec<CanonicalObservation> = fresh.into_iter().cloned().collect();
        retained.sort_by_key(CanonicalObservation::canonical_sort_key);
        return FactResolution::Conflict { retained };
    }

    let mut per_source: BTreeMap<u64, Vec<CanonicalObservation>> = BTreeMap::new();
    for obs in fresh {
        if let Some(watermark) = last_processed_at
            && (obs.observed_at.boot_id != watermark.boot_id || obs.observed_at.ms < watermark.ms)
        {
            continue;
        }
        let entries = per_source.entry(obs.key.source_id).or_default();
        match entries.first().map(|e| e.observed_at.ms) {
            None => entries.push(obs.clone()),
            Some(best_ms) if obs.observed_at.ms > best_ms => {
                entries.clear();
                entries.push(obs.clone());
            }
            Some(best_ms) if obs.observed_at.ms == best_ms => entries.push(obs.clone()),
            Some(_) => {}
        }
    }

    let mut retained: Vec<CanonicalObservation> = per_source.into_values().flatten().collect();
    if retained.is_empty() {
        return FactResolution::Empty;
    }
    retained.sort_by_key(CanonicalObservation::canonical_sort_key);

    let distinct_facts: BTreeSet<CanonicalFact> = retained
        .iter()
        .map(|o| CanonicalFact::from(o.fact))
        .collect();
    if distinct_facts.len() > 1 {
        return FactResolution::Conflict { retained };
    }

    let fact = retained[0].fact;
    let context: Vec<CanonicalObservation> = ingestion.accepted.values().cloned().collect();
    let independent_support = count_independent_support_with_context(&retained, &context);
    FactResolution::Agreed {
        fact,
        supporting: retained,
        independent_support,
    }
}

struct MergedSupportNode<'a> {
    key: CanonicalObservationKey,
    fault_domain: Option<u64>,
    lineage: BTreeSet<CanonicalObservationKey>,
    body: &'a CanonicalObservation,
    conflicted: bool,
    is_candidate: bool,
}

struct CausalClosure {
    keys: BTreeSet<CanonicalObservationKey>,
    causes: BTreeSet<u64>,
    sources: BTreeSet<u64>,
}

fn canonical_body_matches(
    a: &CanonicalObservation,
    a_lineage: &BTreeSet<CanonicalObservationKey>,
    b: &CanonicalObservation,
    b_lineage: &BTreeSet<CanonicalObservationKey>,
) -> bool {
    a.key == b.key
        && a.target == b.target
        && a.observed_at == b.observed_at
        && a.valid_until == b.valid_until
        && a.fact == b.fact
        && a.provenance.clock_id == b.provenance.clock_id
        && a.provenance.time_unit_ms == b.provenance.time_unit_ms
        && a.provenance.unit == b.provenance.unit
        && a.provenance.measurer_version == b.provenance.measurer_version
        && a.provenance.fault_domain == b.provenance.fault_domain
        && a.provenance.direct_measurement == b.provenance.direct_measurement
        && a.provenance.is_prediction == b.provenance.is_prediction
        && a_lineage == b_lineage
}

fn max_independent_set_exact(
    adj: &[Vec<bool>],
    idx: usize,
    chosen: &mut Vec<usize>,
    best: &mut usize,
) {
    let remaining = adj.len() - idx;
    if chosen.len() + remaining <= *best {
        return;
    }
    if idx == adj.len() {
        *best = (*best).max(chosen.len());
        return;
    }
    if chosen.iter().all(|&c| !adj[idx][c]) {
        chosen.push(idx);
        max_independent_set_exact(adj, idx + 1, chosen, best);
        chosen.pop();
    }
    max_independent_set_exact(adj, idx + 1, chosen, best);
}

/// Deterministic min-degree greedy independent-set lower bound.
///
/// Vertices must already be ordered by [`CanonicalObservationKey`] so degree ties
/// break canonically independent of input slice order.
fn greedy_min_degree_independent_set(adj: &[Vec<bool>]) -> usize {
    let n = adj.len();
    let mut alive = vec![true; n];
    let mut degrees: Vec<usize> = adj
        .iter()
        .map(|row| row.iter().filter(|&&edge| edge).count())
        .collect();
    let mut count = 0usize;
    loop {
        let mut best_v: Option<(usize, usize)> = None;
        for i in 0..n {
            if !alive[i] {
                continue;
            }
            match best_v {
                None => best_v = Some((degrees[i], i)),
                Some((best_deg, _)) if degrees[i] < best_deg => best_v = Some((degrees[i], i)),
                _ => {}
            }
        }
        let Some((_, v)) = best_v else {
            break;
        };
        count += 1;
        let mut removed = vec![v];
        for (j, &is_adj) in adj[v].iter().enumerate() {
            if alive[j] && is_adj {
                removed.push(j);
            }
        }
        for u in removed {
            alive[u] = false;
            for (w, &is_adj) in adj[u].iter().enumerate() {
                if alive[w] && is_adj {
                    degrees[w] = degrees[w].saturating_sub(1);
                }
            }
        }
    }
    count
}

/// Count mutually independent supporting observations (`D03`, `D04`, `D15`, `X18`).
///
/// Convenience wrapper that uses `observations` itself as the lineage-tracking context.
/// When voting observations have been filtered (for example per-source latest or direct
/// readings only), call [`count_independent_support_with_context`] with the full accepted
/// observation set as `context` so intermediate lineage links are never dropped.
pub fn count_independent_support(observations: &[CanonicalObservation]) -> usize {
    count_independent_support_with_context(observations, observations)
}

/// Count mutually independent `candidates` while tracking transitive lineage through
/// the full `context` observation set (including superseded, expired, cross-topic, or
/// non-direct intermediaries).
///
/// - Duplicate keys with differing canonical fields anywhere in `candidates ∪ context`
///   are handled deterministically regardless of slice order by downgrading the key to
///   `fault_domain: None` and unioning all observed `lineage` entries.
/// - Only non-conflicted candidate observations with `fault_domain: Some(_)` enter the
///   independent-set graph; context-only observations link dependencies without voting.
/// - Uses exact backtracking up to `EXACT_MIS_LIMIT` (24) known-domain candidates; above
///   24, uses a deterministic min-degree greedy lower bound (ties broken by
///   [`CanonicalObservationKey`]) plus an exact pair check, so the result never
///   overcounts and is exact on the `0 / 1 / >= 2` drive thresholds and star/multi-hub
///   graphs.
pub fn count_independent_support_with_context(
    candidates: &[CanonicalObservation],
    context: &[CanonicalObservation],
) -> usize {
    let mut merged: BTreeMap<CanonicalObservationKey, MergedSupportNode<'_>> = BTreeMap::new();
    for (obs, is_candidate) in candidates
        .iter()
        .map(|o| (o, true))
        .chain(context.iter().map(|o| (o, false)))
    {
        let obs_lineage: BTreeSet<CanonicalObservationKey> =
            obs.provenance.lineage.iter().copied().collect();
        if let Some(entry) = merged.get_mut(&obs.key) {
            entry.is_candidate |= is_candidate;
            if entry.conflicted {
                entry.lineage.extend(obs_lineage);
            } else if !canonical_body_matches(entry.body, &entry.lineage, obs, &obs_lineage) {
                entry.conflicted = true;
                entry.fault_domain = None;
                entry.lineage.extend(obs_lineage);
            }
        } else {
            merged.insert(
                obs.key,
                MergedSupportNode {
                    key: obs.key,
                    fault_domain: obs.provenance.fault_domain,
                    lineage: obs_lineage,
                    body: obs,
                    conflicted: false,
                    is_candidate,
                },
            );
        }
    }
    if merged.is_empty() {
        return 0;
    }

    let nodes: Vec<MergedSupportNode<'_>> = merged.into_values().collect();
    let known_indices: Vec<usize> = nodes
        .iter()
        .enumerate()
        .filter(|(_, node)| node.is_candidate && !node.conflicted && node.fault_domain.is_some())
        .map(|(idx, _)| idx)
        .collect();
    if known_indices.is_empty() {
        return usize::from(
            nodes
                .iter()
                .any(|node| node.is_candidate && !node.conflicted),
        );
    }

    let m = nodes.len();
    let mut by_key: BTreeMap<CanonicalObservationKey, usize> = BTreeMap::new();
    let mut by_cause: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
    for (idx, node) in nodes.iter().enumerate() {
        by_key.insert(node.key, idx);
        by_cause.entry(node.key.cause_id).or_default().push(idx);
    }

    let mut closures: Vec<CausalClosure> = Vec::with_capacity(known_indices.len());
    for &start_idx in &known_indices {
        let mut keys = BTreeSet::new();
        let mut causes = BTreeSet::new();
        let mut sources = BTreeSet::new();
        let mut visited_nodes = vec![false; m];
        let mut visited_causes = BTreeSet::new();
        let mut stack: Vec<CanonicalObservationKey> =
            Vec::with_capacity(nodes[start_idx].lineage.len() + 1);
        stack.push(nodes[start_idx].key);
        stack.extend(nodes[start_idx].lineage.iter().copied());
        visited_nodes[start_idx] = true;

        while let Some(k) = stack.pop() {
            keys.insert(k);
            causes.insert(k.cause_id);
            sources.insert(k.source_id);
            if let Some(&j) = by_key.get(&k)
                && !visited_nodes[j]
            {
                visited_nodes[j] = true;
                keys.insert(nodes[j].key);
                causes.insert(nodes[j].key.cause_id);
                sources.insert(nodes[j].key.source_id);
                stack.extend(nodes[j].lineage.iter().copied());
            }
            if visited_causes.insert(k.cause_id)
                && let Some(js) = by_cause.get(&k.cause_id)
            {
                for &j in js {
                    if !visited_nodes[j] {
                        visited_nodes[j] = true;
                        keys.insert(nodes[j].key);
                        causes.insert(nodes[j].key.cause_id);
                        sources.insert(nodes[j].key.source_id);
                        stack.extend(nodes[j].lineage.iter().copied());
                    }
                }
            }
        }
        closures.push(CausalClosure {
            keys,
            causes,
            sources,
        });
    }

    let n = known_indices.len();
    let mut adj = vec![vec![false; n]; n];
    for i in 0..n {
        for j in (i + 1)..n {
            let same_domain =
                nodes[known_indices[i]].fault_domain == nodes[known_indices[j]].fault_domain;
            let dependent = same_domain
                || !closures[i].keys.is_disjoint(&closures[j].keys)
                || !closures[i].causes.is_disjoint(&closures[j].causes)
                || !closures[i].sources.is_disjoint(&closures[j].sources);
            if dependent {
                adj[i][j] = true;
                adj[j][i] = true;
            }
        }
    }

    let mut best = 1usize;
    if n <= EXACT_MIS_LIMIT {
        let mut chosen = Vec::with_capacity(n);
        max_independent_set_exact(&adj, 0, &mut chosen, &mut best);
    } else {
        best = best.max(greedy_min_degree_independent_set(&adj));
        if best < 2 && (0..n).any(|i| ((i + 1)..n).any(|j| !adj[i][j])) {
            best = 2;
        }
    }
    best
}

/// Half-open validity interval `[start_ms, end_ms)` on a single `boot_id`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ValidityInterval {
    pub boot_id: u64,
    pub start_ms: u64,
    pub end_ms: u64,
}

impl ValidityInterval {
    /// Returns `true` when both intervals share a `boot_id` and share at least one instant.
    pub const fn overlaps(self, other: Self) -> bool {
        self.boot_id == other.boot_id
            && self.start_ms < self.end_ms
            && other.start_ms < other.end_ms
            && self.start_ms < other.end_ms
            && other.start_ms < self.end_ms
    }
}

/// Six motivational drives defined in ADR-0004.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Drive {
    Responsibility,
    Prevention,
    Improvement,
    Curiosity,
    Consistency,
    Assistance,
}

/// Finite ordinal drive stages (`None < Clue < Active`). No weighted scores exist.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DriveStage {
    None,
    Clue,
    Active,
}

/// Diagnostic reason for a drive stage transition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StageReason {
    StoppedByControl,
    PurposeWithdrawn,
    Refuted,
    Resolved,
    Conflict,
    ClockInvalid,
    BeforeWindowStart,
    DeadlineReached,
    NoSupport,
    GateNotMet,
    ImminentDirect,
    IndependentDual,
    ContinuousSingle,
    SingleClue,
}

/// Explicit withdrawal/refutation/resolution cause for row 1 of the transition table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WithdrawalReason {
    PurposeWithdrawn,
    Refuted,
    Resolved,
}

/// Whether a signal is grounded in direct fact or prediction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EvidenceKind {
    Fact,
    Prediction,
}

/// Output action hint attached to a drive evaluation (never grants permission).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriveOutputKind {
    Withdraw,
    UnconfirmedHold,
    ImmediateEnsureSpaceReview,
    EnsureSpaceCandidate,
    CompareExistingMeans,
    ObserveQuestion,
    ReviewHypothesis,
    LimitedObservationOrWait,
    Idle,
}

/// Drive-specific eligibility gates (`D06`, `D12`, `D15`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriveGate {
    Standard,
    ComparableDelegated {
        comparable_rounds: bool,
        human_delegated: bool,
    },
    DivergingChoices {
        choices_diverge: bool,
        observation_permitted: bool,
    },
}

/// Canonical identity binding a [`PreviousDriveState`] to the exact same need (`D04`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DriveContinuityKey {
    pub outcome_key: OutcomeKey,
    pub drive: Drive,
    pub target: Target,
    pub proposition: SupportProposition,
}

/// Previous drive evaluation state used for continuity overlap checks (`D04`).
///
/// Continuity requires both `stage == DriveStage::Active`, overlapping validity intervals
/// on the same `boot_id`, and an exact match on `binding` so state never leaks across
/// outcomes, drives, targets/generations, or propositions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreviousDriveState {
    pub binding: Option<DriveContinuityKey>,
    pub stage: DriveStage,
    pub valid_interval: Option<ValidityInterval>,
}

/// Unreflected net consumption `Q` over the remainder of the work window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnreflectedConsumption {
    /// Confirmed net consumption (`Known(0)` only when zero unreflected consumption is verified).
    Known(u64),
    /// Unknown, stale, or conflicting schedule; never assumed to be zero.
    Unknown,
}

/// Inputs for assessing space shortfall and natural resolution (`D02`, `I06`, `X16`, `X17`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpaceGapInput {
    pub free_bytes: Option<u64>,
    pub required_bytes: u64,
    pub unreflected_consumption: UnreflectedConsumption,
    pub protected_original_intact: Option<bool>,
    pub pending_effects: bool,
    pub p0_active: bool,
    pub now: Option<Instant>,
    pub window: WorkWindow,
}

/// Reason space-gap assessment holds instead of allowing change or natural resolution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GapHoldReason {
    StoppedByP0,
    PendingEffects,
    ProtectedOriginalMissingOrViolated,
    FreeSpaceUnknown,
    UnreflectedConsumptionUnknown,
    WindowInvalid,
    ClockUnknown,
    BootMismatch,
    BeforeWindowStart,
    DeadlineReached,
}

/// Result of overflow-safe `F`/`Q`/`R` space-gap assessment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpaceGapDecision {
    CurrentShortfall {
        shortfall_bytes: u64,
        prediction_available: bool,
        projected_shortfall_bytes: Option<u64>,
    },
    PredictedShortfall {
        projected_shortfall_bytes: u64,
    },
    NaturalResolutionEligible,
    Hold(GapHoldReason),
}

impl SpaceGapDecision {
    /// Compute the allowed `domain::GoalChange` when natural resolution is eligible.
    pub fn plan_goal_drop(self, current_state: GoalState) -> Option<GoalChange> {
        if self != Self::NaturalResolutionEligible {
            return None;
        }
        match current_state {
            GoalState::Active => current_state.apply(GoalEvent::ResolvedWithoutChange),
            GoalState::Held => current_state.apply(GoalEvent::CloseHeld(
                HeldClosure::IndependentNaturalResolution,
            )),
            GoalState::Absent | GoalState::Dropped | GoalState::Satisfied => None,
        }
    }
}

/// Compute `max(0, R + Q - F)` in `u128`, clamping deficits above `u64::MAX` to
/// `u64::MAX` so overflow never panics or falsely reports natural resolution.
fn projected_shortfall_u64(free_bytes: u64, required_bytes: u64, consumption_bytes: u64) -> u64 {
    let needed = u128::from(required_bytes) + u128::from(consumption_bytes);
    let deficit = needed.saturating_sub(u128::from(free_bytes));
    deficit.min(u128::from(u64::MAX)) as u64
}

/// Assess current shortfall, predicted shortfall, natural resolution, or hold (`D02`, `I06`, `X17`).
///
/// Callers must supply fresh, independent, same-target measurements and verify clock
/// monotonicity before acting on [`SpaceGapDecision::NaturalResolutionEligible`].
pub fn assess_space_gap(input: SpaceGapInput) -> SpaceGapDecision {
    if input.p0_active {
        return SpaceGapDecision::Hold(GapHoldReason::StoppedByP0);
    }
    if input.pending_effects {
        return SpaceGapDecision::Hold(GapHoldReason::PendingEffects);
    }

    let start = Instant {
        boot_id: input.window.boot_id,
        ms: input.window.start_ms,
    };
    let deadline = Instant {
        boot_id: input.window.boot_id,
        ms: input.window.deadline_ms,
    };
    match check_effect_window(start, input.now, deadline) {
        EffectWindowStatus::WithinWindow => {}
        EffectWindowStatus::InvalidWindow => {
            return SpaceGapDecision::Hold(GapHoldReason::WindowInvalid);
        }
        EffectWindowStatus::ClockUnknown => {
            return SpaceGapDecision::Hold(GapHoldReason::ClockUnknown);
        }
        EffectWindowStatus::BootMismatch => {
            return SpaceGapDecision::Hold(GapHoldReason::BootMismatch);
        }
        EffectWindowStatus::BeforeStart => {
            return SpaceGapDecision::Hold(GapHoldReason::BeforeWindowStart);
        }
        EffectWindowStatus::DeadlineReached => {
            return SpaceGapDecision::Hold(GapHoldReason::DeadlineReached);
        }
    }

    if input.protected_original_intact != Some(true) {
        return SpaceGapDecision::Hold(GapHoldReason::ProtectedOriginalMissingOrViolated);
    }

    let Some(free_bytes) = input.free_bytes else {
        return SpaceGapDecision::Hold(GapHoldReason::FreeSpaceUnknown);
    };

    if free_bytes < input.required_bytes {
        let shortfall_bytes = input.required_bytes - free_bytes;
        return match input.unreflected_consumption {
            UnreflectedConsumption::Known(q) => SpaceGapDecision::CurrentShortfall {
                shortfall_bytes,
                prediction_available: true,
                projected_shortfall_bytes: Some(projected_shortfall_u64(
                    free_bytes,
                    input.required_bytes,
                    q,
                )),
            },
            UnreflectedConsumption::Unknown => SpaceGapDecision::CurrentShortfall {
                shortfall_bytes,
                prediction_available: false,
                projected_shortfall_bytes: None,
            },
        };
    }

    match input.unreflected_consumption {
        UnreflectedConsumption::Unknown => {
            SpaceGapDecision::Hold(GapHoldReason::UnreflectedConsumptionUnknown)
        }
        UnreflectedConsumption::Known(q) => {
            let projected_shortfall_bytes =
                projected_shortfall_u64(free_bytes, input.required_bytes, q);
            if projected_shortfall_bytes > 0 {
                SpaceGapDecision::PredictedShortfall {
                    projected_shortfall_bytes,
                }
            } else {
                SpaceGapDecision::NaturalResolutionEligible
            }
        }
    }
}

/// Proposition matched against fresh canonical observations during drive evaluation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SupportProposition {
    CurrentShortfall {
        required_bytes: u64,
    },
    PredictedShortfall {
        free_bytes: u64,
        required_bytes: u64,
    },
    ProtectedOriginalViolated,
    AnyFreshMatchingTopic,
}

impl SupportProposition {
    fn matches(self, fact: Fact, now: Instant, window: WorkWindow) -> bool {
        match self {
            Self::CurrentShortfall { required_bytes } => {
                matches!(fact, Fact::FreeBytes(free) if free < required_bytes)
            }
            Self::PredictedShortfall {
                free_bytes,
                required_bytes,
            } => matches!(
                fact,
                Fact::ScheduledConsumption { at, bytes }
                    if at.boot_id == window.boot_id
                        && now.ms <= at.ms
                        && at.ms < window.deadline_ms
                        && bytes > 0
                        && projected_shortfall_u64(free_bytes, required_bytes, bytes) > 0
            ),
            Self::ProtectedOriginalViolated => matches!(fact, Fact::ProtectedOriginalIntact(false)),
            Self::AnyFreshMatchingTopic => true,
        }
    }
}

/// Input bundle for evaluating a single drive against the top-down 6-row table.
///
/// `last_processed_at` is a global `(target, topic)` watermark owned by the `cycle`
/// orchestrator; it must be reset on reboot and advancing it past a still-fresh sample
/// from another source excludes older samples.
#[derive(Clone, Debug)]
pub struct DriveEvalInput<'a> {
    pub outcome_key: OutcomeKey,
    pub drive: Drive,
    pub target: Target,
    pub fact_topic: FactTopic,
    pub proposition: SupportProposition,
    pub window: WorkWindow,
    pub now: Option<Instant>,
    pub last_clock: Option<Instant>,
    pub expected_clock_id: Option<u64>,
    pub last_processed_at: Option<Instant>,
    pub control_state: ControlState,
    pub withdrawal: Option<WithdrawalReason>,
    pub gate: DriveGate,
    pub previous: PreviousDriveState,
    pub ingestion: &'a IngestionResult,
    pub purpose_version: u64,
    pub policy_version: u64,
    pub rule_version: u64,
}

/// Output of evaluating a single drive under the finite ordinal transition table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriveDecision {
    pub outcome_key: OutcomeKey,
    pub drive: Drive,
    pub stage: DriveStage,
    pub reason: StageReason,
    pub output: DriveOutputKind,
    pub independent_support: usize,
    pub requires_recheck_before_start: bool,
    pub may_observe: bool,
    pub valid_interval: Option<ValidityInterval>,
    pub supporting_keys: Vec<CanonicalObservationKey>,
    pub signal: Option<Signal>,
}

fn empty_drive_decision(
    outcome_key: OutcomeKey,
    drive: Drive,
    reason: StageReason,
    output: DriveOutputKind,
) -> DriveDecision {
    DriveDecision {
        outcome_key,
        drive,
        stage: DriveStage::None,
        reason,
        output,
        independent_support: 0,
        requires_recheck_before_start: false,
        may_observe: false,
        valid_interval: None,
        supporting_keys: Vec::new(),
        signal: None,
    }
}

const fn active_output_for_drive(drive: Drive, proposition: SupportProposition) -> DriveOutputKind {
    match drive {
        Drive::Responsibility | Drive::Prevention => match proposition {
            SupportProposition::CurrentShortfall { .. }
            | SupportProposition::PredictedShortfall { .. } => {
                DriveOutputKind::EnsureSpaceCandidate
            }
            SupportProposition::ProtectedOriginalViolated
            | SupportProposition::AnyFreshMatchingTopic => DriveOutputKind::UnconfirmedHold,
        },
        Drive::Improvement | Drive::Assistance => DriveOutputKind::CompareExistingMeans,
        Drive::Curiosity => DriveOutputKind::ObserveQuestion,
        Drive::Consistency => DriveOutputKind::ReviewHypothesis,
    }
}

fn union_validity(observations: &[CanonicalObservation], boot_id: u64) -> Option<ValidityInterval> {
    let mut min_start: Option<u64> = None;
    let mut max_end: Option<u64> = None;
    for obs in observations {
        if let Some(iv) = obs.validity_interval()
            && iv.boot_id == boot_id
        {
            min_start = Some(min_start.map_or(iv.start_ms, |s| s.min(iv.start_ms)));
            max_end = Some(max_end.map_or(iv.end_ms, |e| e.max(iv.end_ms)));
        }
    }
    match (min_start, max_end) {
        (Some(start_ms), Some(end_ms)) if start_ms < end_ms => Some(ValidityInterval {
            boot_id,
            start_ms,
            end_ms,
        }),
        _ => None,
    }
}

fn earliest_valid_until(observations: &[CanonicalObservation], boot_id: u64) -> Option<Instant> {
    observations
        .iter()
        .filter(|o| o.valid_until.boot_id == boot_id)
        .map(|o| o.valid_until)
        .min_by_key(|t| t.ms)
}

/// Evaluate one drive using the top-down 6-row transition table (`motivation-drive-system.md`).
///
/// Row 1 (`withdrawal`) precedes row 2 clock validation, trusting the caller to adjudicate
/// `Refuted`/`Resolved` from valid evidence. Outside `[window.start_ms, window.deadline_ms)`
/// the evaluator blocks active recommendations and curiosity reads with
/// [`StageReason::BeforeWindowStart`] or [`StageReason::DeadlineReached`].
pub fn evaluate_drive(input: DriveEvalInput<'_>) -> DriveDecision {
    if input.control_state.blocker().is_some() {
        return empty_drive_decision(
            input.outcome_key,
            input.drive,
            StageReason::StoppedByControl,
            DriveOutputKind::UnconfirmedHold,
        );
    }

    if let Some(reason) = input.withdrawal {
        let stage_reason = match reason {
            WithdrawalReason::PurposeWithdrawn => StageReason::PurposeWithdrawn,
            WithdrawalReason::Refuted => StageReason::Refuted,
            WithdrawalReason::Resolved => StageReason::Resolved,
        };
        return empty_drive_decision(
            input.outcome_key,
            input.drive,
            stage_reason,
            DriveOutputKind::Withdraw,
        );
    }

    match (input.drive, input.gate) {
        (
            Drive::Improvement | Drive::Assistance,
            DriveGate::ComparableDelegated {
                comparable_rounds,
                human_delegated,
            },
        ) if !comparable_rounds || !human_delegated => {
            return empty_drive_decision(
                input.outcome_key,
                input.drive,
                StageReason::GateNotMet,
                DriveOutputKind::UnconfirmedHold,
            );
        }
        (
            Drive::Improvement | Drive::Assistance,
            DriveGate::Standard | DriveGate::DivergingChoices { .. },
        ) => {
            return empty_drive_decision(
                input.outcome_key,
                input.drive,
                StageReason::GateNotMet,
                DriveOutputKind::UnconfirmedHold,
            );
        }
        (
            Drive::Curiosity,
            DriveGate::DivergingChoices {
                choices_diverge,
                observation_permitted,
            },
        ) => {
            if !choices_diverge {
                return empty_drive_decision(
                    input.outcome_key,
                    input.drive,
                    StageReason::Resolved,
                    DriveOutputKind::Idle,
                );
            }
            if !observation_permitted {
                return empty_drive_decision(
                    input.outcome_key,
                    input.drive,
                    StageReason::GateNotMet,
                    DriveOutputKind::Idle,
                );
            }
        }
        (Drive::Curiosity, DriveGate::Standard | DriveGate::ComparableDelegated { .. }) => {
            return empty_drive_decision(
                input.outcome_key,
                input.drive,
                StageReason::GateNotMet,
                DriveOutputKind::Idle,
            );
        }
        _ => {}
    }

    let curiosity_may_observe = input.drive == Drive::Curiosity
        && matches!(
            input.gate,
            DriveGate::DivergingChoices {
                choices_diverge: true,
                observation_permitted: true,
            }
        );

    let Some(now) = input.now else {
        return empty_drive_decision(
            input.outcome_key,
            input.drive,
            StageReason::ClockInvalid,
            DriveOutputKind::UnconfirmedHold,
        );
    };
    if !input.window.is_valid()
        || now.boot_id != input.window.boot_id
        || input.expected_clock_id.is_none()
    {
        return empty_drive_decision(
            input.outcome_key,
            input.drive,
            StageReason::ClockInvalid,
            DriveOutputKind::UnconfirmedHold,
        );
    }
    if let Some(last) = input.last_clock
        && last.boot_id == now.boot_id
        && now.ms < last.ms
    {
        return empty_drive_decision(
            input.outcome_key,
            input.drive,
            StageReason::ClockInvalid,
            DriveOutputKind::UnconfirmedHold,
        );
    }
    if now.ms < input.window.start_ms {
        return empty_drive_decision(
            input.outcome_key,
            input.drive,
            StageReason::BeforeWindowStart,
            DriveOutputKind::UnconfirmedHold,
        );
    }
    if now.ms >= input.window.deadline_ms {
        return empty_drive_decision(
            input.outcome_key,
            input.drive,
            StageReason::DeadlineReached,
            DriveOutputKind::UnconfirmedHold,
        );
    }

    let resolution = resolve_latest_fact(
        input.ingestion,
        input.target,
        input.fact_topic,
        Some(now),
        input.last_processed_at,
        input.expected_clock_id,
    );
    let hold_or_observe = |reason: StageReason| {
        if curiosity_may_observe {
            let mut dec = empty_drive_decision(
                input.outcome_key,
                input.drive,
                reason,
                DriveOutputKind::ObserveQuestion,
            );
            dec.may_observe = true;
            dec
        } else {
            empty_drive_decision(
                input.outcome_key,
                input.drive,
                reason,
                DriveOutputKind::UnconfirmedHold,
            )
        }
    };
    let (fact, supporting, independent_support) = match resolution {
        FactResolution::Conflict { .. } => return hold_or_observe(StageReason::Conflict),
        FactResolution::Empty => return hold_or_observe(StageReason::NoSupport),
        FactResolution::Agreed {
            fact,
            supporting,
            independent_support,
        } => (fact, supporting, independent_support),
    };

    if independent_support == 0 || !input.proposition.matches(fact, now, input.window) {
        return hold_or_observe(StageReason::NoSupport);
    }

    let direct_supporting: Vec<CanonicalObservation> = supporting
        .iter()
        .filter(|o| o.provenance.direct_measurement && !o.provenance.is_prediction)
        .cloned()
        .collect();
    let is_imminent_direct = input.drive == Drive::Prevention
        && input.window.is_imminent(Some(now))
        && matches!(
            input.proposition,
            SupportProposition::CurrentShortfall { .. }
        )
        && !direct_supporting.is_empty();

    let current_binding = DriveContinuityKey {
        outcome_key: input.outcome_key,
        drive: input.drive,
        target: input.target,
        proposition: input.proposition,
    };

    let (
        active_supporting,
        active_support_count,
        evidence_kind,
        valid_interval,
        stage,
        reason,
        output,
        requires_recheck_before_start,
    ) = if is_imminent_direct {
        let context: Vec<CanonicalObservation> =
            input.ingestion.accepted.values().cloned().collect();
        let direct_count = count_independent_support_with_context(&direct_supporting, &context);
        let direct_interval = union_validity(&direct_supporting, now.boot_id);
        (
            direct_supporting,
            direct_count,
            EvidenceKind::Fact,
            direct_interval,
            DriveStage::Active,
            StageReason::ImminentDirect,
            DriveOutputKind::ImmediateEnsureSpaceReview,
            false,
        )
    } else {
        let all_direct_non_prediction = supporting
            .iter()
            .all(|o| o.provenance.direct_measurement && !o.provenance.is_prediction);
        let kind = if all_direct_non_prediction {
            EvidenceKind::Fact
        } else {
            EvidenceKind::Prediction
        };
        let union_iv = union_validity(&supporting, now.boot_id);
        let (st, rsn, out, recheck) = if independent_support >= 2 {
            (
                DriveStage::Active,
                StageReason::IndependentDual,
                active_output_for_drive(input.drive, input.proposition),
                false,
            )
        } else if independent_support == 1
            && input.previous.stage == DriveStage::Active
            && input.previous.binding == Some(current_binding)
            && matches!(
                (input.previous.valid_interval, union_iv),
                (Some(prev), Some(curr)) if prev.overlaps(curr)
            )
        {
            (
                DriveStage::Active,
                StageReason::ContinuousSingle,
                active_output_for_drive(input.drive, input.proposition),
                true,
            )
        } else {
            (
                DriveStage::Clue,
                StageReason::SingleClue,
                DriveOutputKind::LimitedObservationOrWait,
                false,
            )
        };
        (
            supporting,
            independent_support,
            kind,
            union_iv,
            st,
            rsn,
            out,
            recheck,
        )
    };

    let mut supporting_keys: Vec<CanonicalObservationKey> =
        active_supporting.iter().map(|o| o.key).collect();
    supporting_keys.sort();
    supporting_keys.dedup();
    let signal_valid_until = earliest_valid_until(&active_supporting, now.boot_id);

    let signal = Signal {
        id: SignalIdentity {
            outcome_key: input.outcome_key,
            drive: input.drive,
            evidence_kind,
            stage,
            reason,
            purpose_version: input.purpose_version,
            policy_version: input.policy_version,
            rule_version: input.rule_version,
            observation_keys: supporting_keys.clone(),
        },
        content: SignalContent {
            target: input.target,
            valid_until: signal_valid_until,
            independent_support: active_support_count,
            fact_snapshot: Some(fact),
        },
    };

    DriveDecision {
        outcome_key: input.outcome_key,
        drive: input.drive,
        stage,
        reason,
        output,
        independent_support: active_support_count,
        requires_recheck_before_start,
        may_observe: curiosity_may_observe,
        valid_interval,
        supporting_keys,
        signal: Some(signal),
    }
}

/// Combined non-additive recommendation across multiple drives for the same `OutcomeKey`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CombinedRecommendation {
    pub recommended_kind: ProposalKind,
    pub ensure_space_drives: Vec<Drive>,
    pub compare_existing_means: bool,
    pub review_hypothesis: bool,
    pub has_blocker_or_conflict: bool,
    pub has_withdrawal: bool,
    pub has_no_support: bool,
    pub has_unconfirmed_or_conflict: bool,
}

/// Combine drive outputs for one `OutcomeKey` without summing stages or votes.
///
/// Cross-outcome mixing, `StoppedByControl`, `ClockInvalid`, `BeforeWindowStart`,
/// `DeadlineReached`, and `PurposeWithdrawn` force [`ProposalKind::Sleep`] and clear
/// active recommendations. `Conflict` blocks [`ProposalKind::EnsureSpace`] while still
/// permitting [`ProposalKind::Observe`] when a permitted curiosity decision asks to read.
/// Benign [`StageReason::NoSupport`] is tracked separately in `has_no_support`.
pub fn combine_drive_decisions(decisions: &[DriveDecision]) -> CombinedRecommendation {
    let mixed_outcomes = decisions
        .first()
        .is_some_and(|first| decisions.iter().any(|d| d.outcome_key != first.outcome_key));
    if mixed_outcomes {
        return CombinedRecommendation {
            recommended_kind: ProposalKind::Sleep,
            ensure_space_drives: Vec::new(),
            compare_existing_means: false,
            review_hypothesis: false,
            has_blocker_or_conflict: true,
            has_withdrawal: false,
            has_no_support: false,
            has_unconfirmed_or_conflict: true,
        };
    }

    let mut ensure_space_drives = Vec::new();
    let mut compare_existing_means = false;
    let mut review_hypothesis = false;
    let mut has_blocker_or_conflict = false;
    let mut has_withdrawal = false;
    let mut has_no_support = false;
    let mut has_hard_stop = false;
    let mut has_conflict = false;
    let mut any_observe = false;

    for d in decisions {
        if matches!(d.drive, Drive::Responsibility | Drive::Prevention)
            && d.stage == DriveStage::Active
            && matches!(
                d.output,
                DriveOutputKind::EnsureSpaceCandidate | DriveOutputKind::ImmediateEnsureSpaceReview
            )
            && !ensure_space_drives.contains(&d.drive)
        {
            ensure_space_drives.push(d.drive);
        }
        if matches!(d.drive, Drive::Improvement | Drive::Assistance)
            && d.stage == DriveStage::Active
        {
            compare_existing_means = true;
        }
        if d.drive == Drive::Consistency && d.stage == DriveStage::Active {
            review_hypothesis = true;
        }
        match d.reason {
            StageReason::StoppedByControl
            | StageReason::ClockInvalid
            | StageReason::BeforeWindowStart
            | StageReason::DeadlineReached => {
                has_hard_stop = true;
                has_blocker_or_conflict = true;
            }
            StageReason::PurposeWithdrawn => {
                has_hard_stop = true;
                has_withdrawal = true;
            }
            StageReason::Conflict => {
                has_conflict = true;
                has_blocker_or_conflict = true;
            }
            StageReason::NoSupport => {
                has_no_support = true;
            }
            StageReason::Refuted
            | StageReason::Resolved
            | StageReason::GateNotMet
            | StageReason::ImminentDirect
            | StageReason::IndependentDual
            | StageReason::ContinuousSingle
            | StageReason::SingleClue => {}
        }
        if d.may_observe {
            any_observe = true;
        }
    }

    let recommended_kind = if has_hard_stop {
        ensure_space_drives.clear();
        compare_existing_means = false;
        review_hypothesis = false;
        ProposalKind::Sleep
    } else if has_conflict {
        ensure_space_drives.clear();
        if any_observe {
            ProposalKind::Observe
        } else {
            ProposalKind::Sleep
        }
    } else if !ensure_space_drives.is_empty() {
        ProposalKind::EnsureSpace
    } else if any_observe {
        ProposalKind::Observe
    } else {
        ProposalKind::Sleep
    };

    CombinedRecommendation {
        recommended_kind,
        ensure_space_drives,
        compare_existing_means,
        review_hypothesis,
        has_blocker_or_conflict,
        has_withdrawal,
        has_no_support,
        has_unconfirmed_or_conflict: has_blocker_or_conflict || has_withdrawal,
    }
}

/// Deterministic structured signal identity derived solely from canonical evidence
/// and versioned policy inputs (never `Receipt`, never `RandomState`/`DefaultHasher`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SignalIdentity {
    pub outcome_key: OutcomeKey,
    pub drive: Drive,
    pub evidence_kind: EvidenceKind,
    pub stage: DriveStage,
    pub reason: StageReason,
    pub purpose_version: u64,
    pub policy_version: u64,
    pub rule_version: u64,
    pub observation_keys: Vec<CanonicalObservationKey>,
}

/// Canonical content bound to a [`SignalIdentity`] for collision quarantine detection.
///
/// `valid_until` records the earliest expiry across the supporting observations (while
/// [`DriveDecision::valid_interval`] keeps the union interval for `D04` continuity).
/// When more than `EXACT_MIS_LIMIT` (24) known-domain observations agree,
/// `independent_support` is a conservative deterministic min-degree greedy lower bound
/// exact on the `0 / 1 / >= 2` drive thresholds and star/multi-hub graphs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignalContent {
    pub target: Target,
    pub valid_until: Option<Instant>,
    pub independent_support: usize,
    pub fact_snapshot: Option<Fact>,
}

/// Deterministic signal emitted from a drive evaluation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signal {
    pub id: SignalIdentity,
    pub content: SignalContent,
}

/// Quarantine record produced when two signals share an ID with differing canonical content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignalQuarantine {
    pub id: SignalIdentity,
    pub reason: SignalQuarantineReason,
}

/// Reason a signal was quarantined.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignalQuarantineReason {
    ContentCollision,
}

/// Deterministic result of checking/deduplicating signals for ID collisions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignalRegistryResult {
    pub accepted: BTreeMap<SignalIdentity, Signal>,
    pub quarantined: BTreeMap<SignalIdentity, SignalQuarantine>,
    pub deduplicated_count: usize,
}

/// Deduplicate identical signals and quarantine both entries on same-ID content collision.
///
/// Sorts and deduplicates a local copy of `signal.id.observation_keys` before lookup
/// and insertion so key order or duplicate key entries never evade collision detection.
pub fn register_signals(signals: &[Signal]) -> SignalRegistryResult {
    let mut accepted: BTreeMap<SignalIdentity, Signal> = BTreeMap::new();
    let mut quarantined: BTreeMap<SignalIdentity, SignalQuarantine> = BTreeMap::new();
    let mut deduplicated_count = 0usize;

    for signal in signals {
        let mut canon_id = signal.id.clone();
        canon_id.observation_keys.sort();
        canon_id.observation_keys.dedup();
        if quarantined.contains_key(&canon_id) {
            continue;
        }
        if let Some(existing) = accepted.get(&canon_id) {
            if existing.content == signal.content {
                deduplicated_count += 1;
            } else {
                accepted.remove(&canon_id);
                quarantined.insert(
                    canon_id.clone(),
                    SignalQuarantine {
                        id: canon_id,
                        reason: SignalQuarantineReason::ContentCollision,
                    },
                );
            }
        } else {
            let canon_signal = Signal {
                id: canon_id.clone(),
                content: signal.content.clone(),
            };
            accepted.insert(canon_id, canon_signal);
        }
    }

    SignalRegistryResult {
        accepted,
        quarantined,
        deduplicated_count,
    }
}

/// Trusted priority tiers (`P1Urgent < P2Commitment < P3Improvement < P4Exploration`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Priority {
    P1Urgent,
    P2Commitment,
    P3Improvement,
    P4Exploration,
}

/// Ordinal certainty of expected benefit (lower variant ranks first).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BenefitCertainty {
    DirectFact,
    VerifiedDual,
    SingleEvidence,
    Hypothesis,
    Unknown,
}

/// Ordinal risk level (lower variant ranks first).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RiskLevel {
    Low,
    Medium,
    High,
    Critical,
}

/// Candidate comparison record for deterministic priority tie-breaking (`D13`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CandidateRank {
    pub priority: Priority,
    pub deadline_ms: u64,
    pub benefit_certainty: BenefitCertainty,
    pub risk_level: RiskLevel,
    pub estimated_cost_units: u64,
    pub wait_ms: u64,
    pub candidate_id: u64,
}

impl Ord for CandidateRank {
    fn cmp(&self, other: &Self) -> Ordering {
        (
            self.priority,
            self.deadline_ms,
            self.benefit_certainty,
            self.risk_level,
            self.estimated_cost_units,
            Reverse(self.wait_ms),
            self.candidate_id,
        )
            .cmp(&(
                other.priority,
                other.deadline_ms,
                other.benefit_certainty,
                other.risk_level,
                other.estimated_cost_units,
                Reverse(other.wait_ms),
                other.candidate_id,
            ))
    }
}

impl PartialOrd for CandidateRank {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Select the highest-priority candidate index according to [`CandidateRank::cmp`].
pub fn select_next_candidate(candidates: &[CandidateRank]) -> Option<usize> {
    candidates
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| a.cmp(b))
        .map(|(idx, _)| idx)
}

/// One-shot deferral alert emitted once when consecutive deferrals reach the configured cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeferralAlert {
    pub candidate_id: u64,
    pub consecutive_deferrals: u64,
    pub deadline_ms: u64,
}

/// Per-candidate consecutive deferral state (`D13`, `D16`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeferralTracker {
    pub candidate_id: u64,
    pub consecutive_deferrals: u64,
    pub alert_emitted: bool,
}

impl DeferralTracker {
    pub const fn new(candidate_id: u64) -> Self {
        Self {
            candidate_id,
            consecutive_deferrals: 0,
            alert_emitted: false,
        }
    }

    /// Record a deferral and emit an alert once when reaching `max_consecutive_deferrals`.
    ///
    /// Note: setting `max_consecutive_deferrals` to `0` emits the one-shot alert on the
    /// first deferral call and suppresses subsequent alerts until [`Self::record_selected`].
    pub fn record_deferral(
        &mut self,
        max_consecutive_deferrals: u64,
        deadline_ms: u64,
    ) -> Option<DeferralAlert> {
        self.consecutive_deferrals = self.consecutive_deferrals.saturating_add(1);
        if self.consecutive_deferrals >= max_consecutive_deferrals && !self.alert_emitted {
            self.alert_emitted = true;
            return Some(DeferralAlert {
                candidate_id: self.candidate_id,
                consecutive_deferrals: self.consecutive_deferrals,
                deadline_ms,
            });
        }
        None
    }

    /// Reset consecutive deferral tracking after the candidate is selected.
    pub fn record_selected(&mut self) {
        self.consecutive_deferrals = 0;
        self.alert_emitted = false;
    }
}

/// Model-output proposal envelope carrying any unexpected extra field names (`D14`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProposalEnvelope {
    pub proposal: Proposal,
    pub extra_field_keys: Vec<String>,
}

/// Specific reason a [`ProposalEnvelope`] was rejected under the allowlist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProposalRejectionReason {
    ExtraFieldsDisallowed,
    CandidateMismatch,
    KindNotAllowed,
    EmptyObservationIds,
    UnknownObservationId,
    AmbiguousObservationId,
    ConflictingObservationBody,
    InvalidObservationValidity,
    StaleObservation,
    QuarantinedEvidence,
    OutOfScopeEvidence,
}

/// Rejection error returned by [`validate_proposal`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProposalRejection {
    pub error: Error,
    pub reason: ProposalRejectionReason,
}

/// Validated proposal referencing canonical, unambiguous, non-quarantined observation keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedProposal {
    pub kind: ProposalKind,
    pub candidate_id: u64,
    pub resolved_keys: Vec<CanonicalObservationKey>,
}

const fn reject_proposal(reason: ProposalRejectionReason) -> ProposalRejection {
    ProposalRejection {
        error: Error::Invalid,
        reason,
    }
}

/// Validate a model proposal against the strict allowlist, canonical body consistency,
/// validity interval, freshness at `now`, and scoped observations (`D14`, `X18`).
///
/// Referenced observations must have identical bodies per [`ObservationKey`] within
/// `input.observations`, carry a single-boot half-open interval (`observed_at.ms <
/// valid_until.ms`), and be fresh at `now` (failing closed when `now` is `None`).
/// `ProposalKind::Sleep` with empty `observation_ids` references no observations and
/// does not require `now`. Because `domain::Observation` omits `clock_id` and
/// `time_unit_ms`, callers must filter clock domains before constructing `input`.
pub fn validate_proposal(
    envelope: &ProposalEnvelope,
    input: &InferenceInput,
    allowed_kinds: &[ProposalKind],
    quarantined_keys: &BTreeSet<CanonicalObservationKey>,
    now: Option<Instant>,
) -> Result<ValidatedProposal, ProposalRejection> {
    if !envelope.extra_field_keys.is_empty() {
        return Err(reject_proposal(
            ProposalRejectionReason::ExtraFieldsDisallowed,
        ));
    }
    let proposal = &envelope.proposal;
    if proposal.candidate_id != input.candidate_id {
        return Err(reject_proposal(ProposalRejectionReason::CandidateMismatch));
    }
    if !allowed_kinds.contains(&proposal.kind) {
        return Err(reject_proposal(ProposalRejectionReason::KindNotAllowed));
    }
    if proposal.observation_ids.is_empty() && proposal.kind != ProposalKind::Sleep {
        return Err(reject_proposal(
            ProposalRejectionReason::EmptyObservationIds,
        ));
    }

    let lineage_set: BTreeSet<CanonicalObservationKey> = input
        .scope
        .lineage
        .iter()
        .copied()
        .map(CanonicalObservationKey::from)
        .collect();
    let mut resolved = BTreeSet::new();

    let mut seen_all: BTreeMap<CanonicalObservationKey, &Observation> = BTreeMap::new();
    let mut conflicted_keys: BTreeSet<CanonicalObservationKey> = BTreeSet::new();
    for obs in &input.observations {
        let key = CanonicalObservationKey::from(obs.key);
        if let Some(&existing) = seen_all.get(&key) {
            if existing != obs {
                conflicted_keys.insert(key);
            }
        } else {
            seen_all.insert(key, obs);
        }
    }

    for &obs_id in &proposal.observation_ids {
        let mut matching: BTreeMap<CanonicalObservationKey, &Observation> = BTreeMap::new();
        for obs in &input.observations {
            if obs.key.observation_id == obs_id && obs.target == input.scope.target {
                let key = CanonicalObservationKey::from(obs.key);
                if conflicted_keys.contains(&key) {
                    return Err(reject_proposal(
                        ProposalRejectionReason::ConflictingObservationBody,
                    ));
                }
                if let Some(&existing) = matching.get(&key) {
                    if existing != obs {
                        return Err(reject_proposal(
                            ProposalRejectionReason::ConflictingObservationBody,
                        ));
                    }
                } else {
                    matching.insert(key, obs);
                }
            }
        }
        if matching.is_empty() {
            return Err(reject_proposal(
                ProposalRejectionReason::UnknownObservationId,
            ));
        }
        if matching.len() > 1 {
            return Err(reject_proposal(
                ProposalRejectionReason::AmbiguousObservationId,
            ));
        }
        let (&key, &obs) = matching
            .iter()
            .next()
            .expect("matching contains exactly one entry");
        if quarantined_keys.contains(&key) {
            return Err(reject_proposal(
                ProposalRejectionReason::QuarantinedEvidence,
            ));
        }
        if !lineage_set.contains(&key) {
            return Err(reject_proposal(ProposalRejectionReason::OutOfScopeEvidence));
        }
        if obs.observed_at.boot_id != obs.valid_until.boot_id
            || obs.observed_at.ms >= obs.valid_until.ms
            || matches!(
                obs.fact,
                Fact::ScheduledConsumption { at, .. } if at.boot_id != obs.observed_at.boot_id
            )
        {
            return Err(reject_proposal(
                ProposalRejectionReason::InvalidObservationValidity,
            ));
        }
        if !obs.is_fresh(input.scope.target, now) {
            return Err(reject_proposal(ProposalRejectionReason::StaleObservation));
        }
        resolved.insert(key);
    }

    Ok(ValidatedProposal {
        kind: proposal.kind,
        candidate_id: proposal.candidate_id,
        resolved_keys: resolved.into_iter().collect(),
    })
}

/// Persistent evaluation identifier `(purpose_id, evaluation_id)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EvaluationId {
    pub purpose_id: u64,
    pub evaluation_id: u64,
}

/// Pre-supplied snapshot of a budget pool across all 8 `domain::Budget` dimensions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BudgetPool {
    pub total: Budget,
    pub used: Budget,
    pub pending_reserved: Budget,
    pub protected_emergency: Budget,
}

impl BudgetPool {
    /// Remaining budget available to ordinary priorities (excludes `protected_emergency`).
    pub fn available_ordinary(self) -> Result<Budget, Error> {
        self.available_urgent()?.ordinary(self.protected_emergency)
    }

    /// Remaining budget available to urgent priority (may consume `protected_emergency` within `total`).
    pub fn available_urgent(self) -> Result<Budget, Error> {
        let consumed = self.used.checked_add(self.pending_reserved)?;
        self.total.remaining(consumed)
    }
}

/// Recorded original outcome binding and priority for an already-admitted evaluation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExistingEvalRecord {
    pub outcome_key: Option<OutcomeKey>,
    pub priority: Priority,
}

/// Persistent boot-invariant counter and budget snapshots supplied prior to evaluation entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvalUsageSnapshot {
    pub purpose_budget: Option<BudgetPool>,
    pub outcome_budget: Option<BudgetPool>,
    pub outcome_evals_used: u64,
    pub emergency_evals_used: u64,
    pub explorations_used: u64,
    pub backoff_until: Option<Instant>,
    pub existing_eval_ids: BTreeMap<EvaluationId, ExistingEvalRecord>,
    pub counter_key: Option<LogicalCounterKey>,
}

/// Pre-entry evaluation request (`D01`, `D11`, `D12`, `D16`, `X20`, `X21`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvalRequest {
    pub eval_id: EvaluationId,
    pub outcome_key: Option<OutcomeKey>,
    pub priority: Priority,
    pub request_budget: Budget,
    pub is_exploration: bool,
    pub permitted: bool,
    pub control_state: ControlState,
    pub now: Option<Instant>,
}

/// Where evaluation usage and cost must be settled (`X20`, `X21`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettlementPlan {
    PurposeOrdinaryOnly,
    LinkedToOutcome(OutcomeKey),
}

/// Pure admission decision returned by [`admit_evaluation`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvalAdmission {
    Admitted {
        eval_id: EvaluationId,
        outcome_key: OutcomeKey,
        reserved: Budget,
        uses_emergency_reserve: bool,
        new_outcome_evals_used: u64,
        new_emergency_evals_used: u64,
        new_explorations_used: u64,
        settlement: SettlementPlan,
    },
    AdmittedPendingOutcome {
        eval_id: EvaluationId,
        reserved: Budget,
        new_explorations_used: u64,
        settlement: SettlementPlan,
    },
    ContinueExisting {
        eval_id: EvaluationId,
        extra_reserved: Budget,
        new_evaluation_count: u64,
        new_explorations_used: u64,
        uses_emergency_reserve: bool,
    },
}

/// Result of attempting to bind a late-identified `OutcomeKey` to an admitted evaluation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutcomeBinding {
    pub eval_id: EvaluationId,
    pub outcome_key: OutcomeKey,
    pub uses_emergency_reserve: bool,
    pub new_outcome_evals_used: u64,
    pub new_emergency_evals_used: u64,
    pub settlement: SettlementPlan,
}

/// Rejection record when late-bound `K` exhaustion blocks binding after entry (`X20 D`, `X21`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LateBindRejection {
    pub error: Error,
    pub settlement: SettlementPlan,
    pub outcome_evals_delta: u64,
    pub outcome_cost_delta: u64,
    pub emergency_reserve_touched: bool,
}

const fn max_budget(a: Budget, b: Budget) -> Budget {
    const fn max_u64(x: u64, y: u64) -> u64 {
        if x >= y { x } else { y }
    }
    Budget {
        evaluations: max_u64(a.evaluations, b.evaluations),
        observations: max_u64(a.observations, b.observations),
        time_ms: max_u64(a.time_ms, b.time_ms),
        read_bytes: max_u64(a.read_bytes, b.read_bytes),
        write_bytes: max_u64(a.write_bytes, b.write_bytes),
        tokens: max_u64(a.tokens, b.tokens),
        cost_units: max_u64(a.cost_units, b.cost_units),
        retries: max_u64(a.retries, b.retries),
    }
}

/// Effective emergency budget protected against ordinary requests (`P2..P4` and
/// pending-outcome entries).
///
/// While at least one emergency evaluation slot remains unused
/// (`snapshot.emergency_evals_used < config.reserved_emergency_evaluations`), each
/// dimension protects `max(pool.protected_emergency, config.reserved_emergency_budget)`.
/// Once all emergency evaluation slots are exhausted, `pool.protected_emergency` alone
/// remains protected so already-spent emergency cost is not locked twice.
const fn effective_protected_emergency(
    pool: BudgetPool,
    config: &WindowConfig,
    snapshot: &EvalUsageSnapshot,
) -> Budget {
    if snapshot.emergency_evals_used < config.reserved_emergency_evaluations {
        max_budget(pool.protected_emergency, config.reserved_emergency_budget)
    } else {
        pool.protected_emergency
    }
}

fn effective_ordinary_available(
    pool: BudgetPool,
    config: &WindowConfig,
    snapshot: &EvalUsageSnapshot,
) -> Result<Budget, Error> {
    let protected = effective_protected_emergency(pool, config, snapshot);
    pool.available_urgent()?.ordinary(protected)
}

fn ordinary_eval_cap(config: &WindowConfig, snapshot: &EvalUsageSnapshot) -> Result<u64, Error> {
    if config.reserved_emergency_evaluations == 0
        && config.reserved_emergency_budget != Budget::default()
    {
        return Err(Error::Budget);
    }
    let ordinary_cap = config
        .max_evaluations
        .checked_sub(config.reserved_emergency_evaluations)
        .ok_or(Error::Budget)?;
    if snapshot.emergency_evals_used > config.reserved_emergency_evaluations
        || snapshot.outcome_evals_used > config.max_evaluations
        || snapshot.emergency_evals_used > snapshot.outcome_evals_used
        || snapshot.outcome_evals_used.saturating_sub(ordinary_cap) > snapshot.emergency_evals_used
    {
        return Err(Error::Budget);
    }
    Ok(ordinary_cap)
}

fn validate_counter_key(
    outcome_key: OutcomeKey,
    snapshot: &EvalUsageSnapshot,
) -> Result<(), Error> {
    let expected = outcome_key.logical_counter_key();
    match snapshot.counter_key {
        Some(actual) if actual == expected => Ok(()),
        Some(_) => Err(Error::Invalid),
        None => Err(Error::Budget),
    }
}

fn check_and_advance_exploration(
    is_exploration: bool,
    now: Option<Instant>,
    config: &WindowConfig,
    snapshot: &EvalUsageSnapshot,
) -> Result<u64, Error> {
    if !is_exploration {
        return Ok(snapshot.explorations_used);
    }
    if let Some(until) = snapshot.backoff_until {
        let Some(t) = now else {
            return Err(Error::Budget);
        };
        if t.boot_id != until.boot_id || t.ms < until.ms {
            return Err(Error::Budget);
        }
    }
    if snapshot.explorations_used >= config.max_explorations {
        return Err(Error::Budget);
    }
    snapshot
        .explorations_used
        .checked_add(1)
        .ok_or(Error::Budget)
}

fn check_pool_ordinary(
    pool: BudgetPool,
    request: Budget,
    config: &WindowConfig,
    snapshot: &EvalUsageSnapshot,
) -> Result<(), Error> {
    effective_ordinary_available(pool, config, snapshot)?.remaining(request)?;
    Ok(())
}

/// Checks `pool` for `priority` and returns `true` when `Priority::P1Urgent` dips
/// into the effective protected emergency cost reserve.
fn check_pool_for_priority(
    pool: BudgetPool,
    priority: Priority,
    request: Budget,
    config: &WindowConfig,
    snapshot: &EvalUsageSnapshot,
) -> Result<bool, Error> {
    if priority == Priority::P1Urgent {
        pool.available_urgent()?.remaining(request)?;
        let fits_ordinary = effective_ordinary_available(pool, config, snapshot)
            .and_then(|avail| avail.remaining(request))
            .is_ok();
        Ok(!fits_ordinary)
    } else {
        check_pool_ordinary(pool, request, config, snapshot)?;
        Ok(false)
    }
}

fn check_outcome_slot(
    outcome_key: OutcomeKey,
    priority: Priority,
    reserved: Budget,
    config: &WindowConfig,
    snapshot: &EvalUsageSnapshot,
) -> Result<(bool, u64, u64), Error> {
    let ordinary_cap = ordinary_eval_cap(config, snapshot)?;
    validate_counter_key(outcome_key, snapshot)?;
    let outcome_budget = snapshot.outcome_budget.ok_or(Error::Budget)?;
    let cost_uses_emergency =
        check_pool_for_priority(outcome_budget, priority, reserved, config, snapshot)?;

    let new_total = snapshot
        .outcome_evals_used
        .checked_add(reserved.evaluations)
        .ok_or(Error::Budget)?;

    if priority == Priority::P1Urgent {
        if new_total > config.max_evaluations {
            return Err(Error::Budget);
        }
        if new_total > ordinary_cap {
            let emergency_needed = if snapshot.outcome_evals_used >= ordinary_cap {
                reserved.evaluations
            } else {
                new_total - ordinary_cap
            };
            let new_emergency = snapshot
                .emergency_evals_used
                .checked_add(emergency_needed)
                .ok_or(Error::Budget)?;
            if new_emergency > config.reserved_emergency_evaluations {
                return Err(Error::Budget);
            }
            return Ok((true, new_total, new_emergency));
        }
        Ok((
            cost_uses_emergency,
            new_total,
            snapshot.emergency_evals_used,
        ))
    } else {
        if new_total > ordinary_cap {
            return Err(Error::Budget);
        }
        Ok((false, new_total, snapshot.emergency_evals_used))
    }
}

/// Pre-entry admission check using only pre-supplied control, permission, budget, and counter snapshots.
///
/// This function does not receive a [`WorkWindow`]; callers (for example the cycle
/// orchestrator) must enforce window bounds via [`check_effect_window`] or
/// [`evaluate_drive`] alongside admission.
///
/// Fresh admissions must reserve exactly `1` evaluation (`request_budget.evaluations == 1`);
/// `ContinueExisting` adds `0` evaluations (`request_budget.evaluations == 0`).
/// Exploration requests (`is_exploration == true`) require a bound `OutcomeKey` (`K`) and
/// check both `purpose_budget` and `outcome_budget` even with a zero-delta budget request.
pub fn admit_evaluation(
    req: &EvalRequest,
    config: Option<&WindowConfig>,
    snapshot: &EvalUsageSnapshot,
) -> Result<EvalAdmission, Error> {
    if let Some(blocker) = req.control_state.blocker() {
        return Err(blocker);
    }
    if !req.permitted {
        return Err(Error::Denied);
    }
    let config = config.ok_or(Error::Budget)?;
    ordinary_eval_cap(config, snapshot)?;
    let purpose_budget = snapshot.purpose_budget.ok_or(Error::Budget)?;

    if let Some(&orig) = snapshot.existing_eval_ids.get(&req.eval_id) {
        if req.outcome_key != orig.outcome_key
            || req.priority != orig.priority
            || req.request_budget.evaluations != 0
            || (orig.outcome_key.is_none() && req.is_exploration)
        {
            return Err(Error::Invalid);
        }
        if let Some(outcome_key) = orig.outcome_key {
            if req.eval_id.purpose_id != outcome_key.purpose_id {
                return Err(Error::Invalid);
            }
            validate_counter_key(outcome_key, snapshot)?;
        }
        let new_explorations_used =
            check_and_advance_exploration(req.is_exploration, req.now, config, snapshot)?;
        let uses_emergency_reserve = if orig.outcome_key.is_some() {
            let outcome_budget = snapshot.outcome_budget.ok_or(Error::Budget)?;
            if req.request_budget != Budget::default() || req.is_exploration {
                let purpose_uses_emergency = check_pool_for_priority(
                    purpose_budget,
                    orig.priority,
                    req.request_budget,
                    config,
                    snapshot,
                )?;
                let outcome_uses_emergency = check_pool_for_priority(
                    outcome_budget,
                    orig.priority,
                    req.request_budget,
                    config,
                    snapshot,
                )?;
                purpose_uses_emergency || outcome_uses_emergency
            } else {
                purpose_budget.available_urgent()?;
                outcome_budget.available_urgent()?;
                false
            }
        } else {
            if req.request_budget != Budget::default() {
                check_pool_ordinary(purpose_budget, req.request_budget, config, snapshot)?;
            } else {
                purpose_budget.available_urgent()?;
            }
            false
        };
        return Ok(EvalAdmission::ContinueExisting {
            eval_id: req.eval_id,
            extra_reserved: req.request_budget,
            new_evaluation_count: 0,
            new_explorations_used,
            uses_emergency_reserve,
        });
    }

    if req.request_budget.evaluations != 1 {
        return Err(Error::Invalid);
    }

    if let Some(outcome_key) = req.outcome_key {
        if req.eval_id.purpose_id != outcome_key.purpose_id {
            return Err(Error::Invalid);
        }
        validate_counter_key(outcome_key, snapshot)?;
        let new_explorations_used =
            check_and_advance_exploration(req.is_exploration, req.now, config, snapshot)?;
        let purpose_uses_emergency = check_pool_for_priority(
            purpose_budget,
            req.priority,
            req.request_budget,
            config,
            snapshot,
        )?;
        let (slot_or_outcome_uses_emergency, new_outcome_evals_used, new_emergency_evals_used) =
            check_outcome_slot(
                outcome_key,
                req.priority,
                req.request_budget,
                config,
                snapshot,
            )?;
        Ok(EvalAdmission::Admitted {
            eval_id: req.eval_id,
            outcome_key,
            reserved: req.request_budget,
            uses_emergency_reserve: purpose_uses_emergency || slot_or_outcome_uses_emergency,
            new_outcome_evals_used,
            new_emergency_evals_used,
            new_explorations_used,
            settlement: SettlementPlan::LinkedToOutcome(outcome_key),
        })
    } else {
        if req.is_exploration {
            return Err(Error::Invalid);
        }
        // Pending outcome entry may only draw from the purpose ordinary share
        // so protected emergency budget cannot be drained before K is known.
        check_pool_ordinary(purpose_budget, req.request_budget, config, snapshot)?;
        Ok(EvalAdmission::AdmittedPendingOutcome {
            eval_id: req.eval_id,
            reserved: req.request_budget,
            new_explorations_used: snapshot.explorations_used,
            settlement: SettlementPlan::PurposeOrdinaryOnly,
        })
    }
}

/// Bind a late-identified `OutcomeKey` after entry under `PurposeOrdinaryOnly` (`X20 D`, `X21`).
///
/// Pending-outcome entries were admitted solely against `purpose_budget`'s ordinary
/// share, so late binding checks only `K`'s ordinary evaluation cap and ordinary budget
/// pool regardless of `_priority`. It never consumes `K`'s emergency slot or emergency
/// cost reserve, and rejection leaves `K` untouched.
///
/// This function is stateless: the caller/broker is responsible for proving that `eval_id`
/// was previously admitted as a pending-outcome `1`-evaluation reservation against
/// `purpose_budget`'s ordinary share before calling late bind.
pub fn bind_outcome_after_entry(
    eval_id: EvaluationId,
    outcome_key: OutcomeKey,
    _priority: Priority,
    reserved: Budget,
    config: Option<&WindowConfig>,
    snapshot: &EvalUsageSnapshot,
) -> Result<OutcomeBinding, LateBindRejection> {
    let reject = |error| LateBindRejection {
        error,
        settlement: SettlementPlan::PurposeOrdinaryOnly,
        outcome_evals_delta: 0,
        outcome_cost_delta: 0,
        emergency_reserve_touched: false,
    };
    if eval_id.purpose_id != outcome_key.purpose_id || reserved.evaluations != 1 {
        return Err(reject(Error::Invalid));
    }
    let config = config.ok_or_else(|| reject(Error::Budget))?;
    let ordinary_cap = ordinary_eval_cap(config, snapshot).map_err(reject)?;
    if snapshot
        .existing_eval_ids
        .get(&eval_id)
        .is_some_and(|rec| rec.outcome_key.is_some())
    {
        return Err(reject(Error::Invalid));
    }
    validate_counter_key(outcome_key, snapshot).map_err(reject)?;
    let outcome_budget = snapshot
        .outcome_budget
        .ok_or_else(|| reject(Error::Budget))?;
    check_pool_ordinary(outcome_budget, reserved, config, snapshot).map_err(reject)?;
    let new_total = snapshot
        .outcome_evals_used
        .checked_add(reserved.evaluations)
        .ok_or_else(|| reject(Error::Budget))?;
    if new_total > ordinary_cap {
        return Err(reject(Error::Budget));
    }
    Ok(OutcomeBinding {
        eval_id,
        outcome_key,
        uses_emergency_reserve: false,
        new_outcome_evals_used: new_total,
        new_emergency_evals_used: snapshot.emergency_evals_used,
        settlement: SettlementPlan::LinkedToOutcome(outcome_key),
    })
}

/// Pure settlement computation keeping unknown pending amounts reserved (`D16`, `X20 C`).
///
/// `charged` equals `actual_measured + unknown_pending`. `retained_unknown` mirrors
/// `unknown_pending` for reconciliation and must not be billed a second time on top of
/// `charged`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettlementResult {
    pub eval_id: EvaluationId,
    pub settlement: SettlementPlan,
    pub charged: Budget,
    pub released: Budget,
    pub retained_unknown: Budget,
    pub evaluations_charged: u64,
}

/// Settle an admitted evaluation without refunding entry counts, releasing unknown
/// amounts, or accepting measured/unknown tokens when no model ran.
///
/// `charged` already includes `unknown_pending` (`charged = actual_measured + unknown_pending`),
/// so callers/brokers must not add `retained_unknown` on top of `charged`.
/// This function is stateless; callers/brokers must enforce settle-once idempotency.
pub fn settle_evaluation(
    eval_id: EvaluationId,
    settlement: SettlementPlan,
    reserved: Budget,
    actual_measured: Budget,
    unknown_pending: Budget,
    model_called: bool,
) -> Result<SettlementResult, Error> {
    if let SettlementPlan::LinkedToOutcome(outcome_key) = settlement
        && eval_id.purpose_id != outcome_key.purpose_id
    {
        return Err(Error::Invalid);
    }
    if !model_called && (actual_measured.tokens != 0 || unknown_pending.tokens != 0) {
        return Err(Error::Invalid);
    }
    let charged = actual_measured.checked_add(unknown_pending)?;
    if charged.evaluations < reserved.evaluations {
        return Err(Error::Invalid);
    }
    let released = reserved.remaining(charged)?;
    Ok(SettlementResult {
        eval_id,
        settlement,
        charged,
        released,
        retained_unknown: unknown_pending,
        evaluations_charged: actual_measured.evaluations,
    })
}

/// Reference link attaching an already-admitted evaluation reservation to a goal with zero re-billing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GoalEvalLink {
    pub eval_id: EvaluationId,
    pub goal_id: u64,
    pub new_reservation: bool,
    pub charge_delta: Budget,
}

/// Link an already-admitted evaluation record to a `goal_id` without resetting or double-charging.
///
/// Returns a pure zero-delta link descriptor; callers/brokers must verify that `goal_id`
/// belongs to `eval_id.purpose_id` and enforce link-once idempotency.
pub fn link_evaluation_to_goal(eval_id: EvaluationId, goal_id: u64) -> GoalEvalLink {
    GoalEvalLink {
        eval_id,
        goal_id,
        new_reservation: false,
        charge_delta: Budget::default(),
    }
}

/// Overflow-safe exponential backoff duration in milliseconds (`D12`).
pub fn compute_backoff_ms(consecutive_failures: u64, config: &WindowConfig) -> u64 {
    if consecutive_failures == 0 {
        return 0;
    }
    let mut delay = config.backoff_initial_ms.min(config.backoff_max_ms);
    if delay == 0 {
        return 0;
    }
    let doublings = (consecutive_failures - 1).min(u64::BITS as u64);
    for _ in 0..doublings {
        if delay >= config.backoff_max_ms {
            return config.backoff_max_ms;
        }
        delay = delay.saturating_mul(2).min(config.backoff_max_ms);
    }
    delay
}

/// Candidate future timestamps used to pick the earliest next review instant (`D12`).
///
/// Values are raw millisecond timestamps without `boot_id`; callers must drop timestamps
/// from prior boots before calling [`next_review_at`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReviewScheduleInputs {
    pub evidence_expiry_ms: Option<u64>,
    pub backoff_end_ms: Option<u64>,
    pub emergency_window_start_ms: Option<u64>,
    pub deadline_ms: Option<u64>,
    pub queue_review_at_ms: Option<u64>,
}

/// Return the earliest strictly future review instant on `now.boot_id`.
pub fn next_review_at(now: Instant, inputs: ReviewScheduleInputs) -> Option<Instant> {
    [
        inputs.evidence_expiry_ms,
        inputs.backoff_end_ms,
        inputs.emergency_window_start_ms,
        inputs.deadline_ms,
        inputs.queue_review_at_ms,
    ]
    .into_iter()
    .flatten()
    .filter(|&ms| ms > now.ms)
    .min()
    .map(|ms| Instant {
        boot_id: now.boot_id,
        ms,
    })
}
