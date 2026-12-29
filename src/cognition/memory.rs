//! Pure synthetic memory lineage, correction, logical blocking, and context selection rules.
//!
//! # Purpose
//! Implements Phase 1 unprivileged, pure value-in/decision-out rules for Issue `#36`:
//! - Strongly typed record/revision/review/block-sequence identifiers and `Ord` wrappers
//!   over `crate::domain` values.
//! - Canonical observation ingestion with `Receipt` stripping, deduplication, collision
//!   quarantine, and independence checks (`M02`).
//! - Epistemic status transitions (`Observed`, `Hypothesis`, `Generalized`, `Refuted`,
//!   `Unconfirmed`), authorized observation correction, anti-rehabilitation enforcement,
//!   and lineage/reverse-index completeness verification (`M02`–`M06`).
//! - Independent control `BlockSeq` continuity validation, content-free `Tombstone`
//!   blocking, purpose-scoped `Revocation`, forgetting vs deletion distinction, and
//!   revision-substitution rejection (`M06`, `M07`, `M11`, `M12`, `M14`, `X04`–`X06`).
//! - Pre-filtered zero-leak search and token-budgeted context assembly with mandatory
//!   constraint/counterexample preservation and untrusted-data tagging (`M07`, `C11`).
//! - Serialization evaluation for all five boundaries (`ReadAdopt`, `GoalCommit`,
//!   `ConsolidationPublish`, `ActionStart`, `EffectStart`) under both `BlockFirst` and
//!   `UseFirst` orders, plus interrupted consolidation checkpoint continuity
//!   (`M07`, `M14`, `C09`, `C11`, `X04`, `X05`).
//! - Deletion conflict handoff when overlapping pending action recovery evidence (`M11`,
//!   `M13`) and goal re-review planning including atomic `Held -> Active -> Dropped`
//!   natural resolution verified via `crate::domain::GoalState::apply` (`M05`, `C09`,
//!   `X16`, `INV-08`).
//!
//! # Non-Goals & Exclusions
//! - No physical storage media deletion, retention policy, or backup wiping.
//! - No `crate::ports` imports, I/O, filesystem/network access, system clock, global
//!   mutable state, external crates, or `unsafe` code.
//! - No independent control writes, ledger mutations, or capability/permission grants.
//! - No vector, embedding, or similarity search as evidence or access authorization
//!   (`ADR-0005`).
//! - No `RandomState` or `DefaultHasher` for identity or ordering (`BTreeMap`/`BTreeSet`
//!   only).
//!
//! # Key Invariants
//! - `Revision` (cycle record/hypothesis revision), `ReviewRevision` (goal review cycle),
//!   and `BlockSeq` (independent control monotonic sequence) are distinct types; cycle
//!   revisions never advance `BlockSeq`.
//! - `Tombstone` is strictly content-free (no summary, payload, or fact text).
//! - Forgetting (`ForgetOutcome`) never reports `deletion_complete: true`, and logical
//!   deletion proposals never claim physical deletion completion.
//! - Unauthorized, blocked, tombstoned, revoked, expired, or non-matching records are
//!   excluded before lookup, ranking, counting, and error diagnostics (zero leak).
//! - All memory payloads remain `DataTrust::UntrustedData`; embedded instructions never
//!   grant permissions or alter scope/policy.
//! - `Unconfirmed` and `Refuted` records never auto-rehabilitate.
//! - `LineageBinding::Missing` always blocks use; `LineageBinding::Empty` means no memory
//!   was consulted.
//!
//! # Failure & Recovery Semantics
//! - Invalid or missing block continuity (`None`, gap, regression, stale `BlockSeq`) blocks
//!   the affected scope; `unknown_scope_fault` blocks all scopes.
//! - Revision substitution (`r2` into an `r1`-bound request) is always rejected.
//! - Mandatory context bundles exceeding `max_input_tokens - output_tokens` return
//!   `ContextError::MandatoryOverflow` rather than truncating constraints or
//!   counterexamples.
//! - Deletion overlapping pending/unresolved action recovery evidence (`Prepared`,
//!   `Started`, `Checking`, `Review`) returns `DeletionOutcome::ConflictHandoff` with
//!   action keys and reservations preserved and `deletion_complete: false`.

use std::collections::{BTreeMap, BTreeSet};

use crate::domain::{
    ActionEvent, ActionState, Delivery, Fact, GoalChange, GoalEvent, GoalState, HeldClosure,
    Instant, Observation, ObservationKey, Target,
};

#[cfg(test)]
pub(super) const MODULE: &str = module_path!();

/// Current synthetic memory record schema version.
pub const MEMORY_SCHEMA_VERSION: u32 = 1;

// ---------------------------------------------------------------------------
// Strongly typed identifiers & deterministic domain wrappers
// ---------------------------------------------------------------------------

/// Unique logical identifier for a memory entry. Never reused after deletion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct MemoryId(pub u64);

/// Cycle-managed record or hypothesis revision. Distinct from [`BlockSeq`] and
/// [`ReviewRevision`]; advancing a `Revision` never advances `BlockSeq`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Revision(pub u64);

/// Goal review cycle revision. Distinct from [`Revision`] and [`BlockSeq`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ReviewRevision(pub u64);

/// Independent control monotonic sequence number for corrections, deletions, and
/// revocations. Distinct from [`Revision`], [`ReviewRevision`], and ledger sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct BlockSeq(pub u64);

/// Policy version identifier. Past policy versions do not authorize current use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PolicyVersion(pub u64);

/// Monotonic instant wrapper deriving `Ord` for deterministic `BTreeMap`/`BTreeSet` keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct InstantKey {
    pub boot_id: u64,
    pub ms: u64,
}

impl From<Instant> for InstantKey {
    fn from(value: Instant) -> Self {
        Self {
            boot_id: value.boot_id,
            ms: value.ms,
        }
    }
}

impl From<InstantKey> for Instant {
    fn from(value: InstantKey) -> Self {
        Self {
            boot_id: value.boot_id,
            ms: value.ms,
        }
    }
}

/// Target identity and generation wrapper deriving `Ord`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TargetKey {
    pub id: u64,
    pub generation: u64,
}

impl From<Target> for TargetKey {
    fn from(value: Target) -> Self {
        Self {
            id: value.id,
            generation: value.generation,
        }
    }
}

impl From<TargetKey> for Target {
    fn from(value: TargetKey) -> Self {
        Self {
            id: value.id,
            generation: value.generation,
        }
    }
}

/// Canonical observation key wrapper `(source_id, cause_id, observation_id)` deriving `Ord`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ObservationKeyOrd {
    pub source_id: u64,
    pub cause_id: u64,
    pub observation_id: u64,
}

impl From<ObservationKey> for ObservationKeyOrd {
    fn from(value: ObservationKey) -> Self {
        Self {
            source_id: value.source_id,
            cause_id: value.cause_id,
            observation_id: value.observation_id,
        }
    }
}

impl From<ObservationKeyOrd> for ObservationKey {
    fn from(value: ObservationKeyOrd) -> Self {
        Self {
            source_id: value.source_id,
            cause_id: value.cause_id,
            observation_id: value.observation_id,
        }
    }
}

/// Origin lineage identifier preserved across summaries, derivatives, and new `MemoryId`s.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LineageKey {
    pub source_id: u64,
    pub cause_id: u64,
    pub origin_id: u64,
}

impl LineageKey {
    /// Build a lineage key directly from a domain [`ObservationKey`].
    pub const fn from_observation_key(key: ObservationKey) -> Self {
        Self {
            source_id: key.source_id,
            cause_id: key.cause_id,
            origin_id: key.observation_id,
        }
    }

    /// Build a lineage key from an ordered [`ObservationKeyOrd`].
    pub const fn from_obs_key_ord(key: ObservationKeyOrd) -> Self {
        Self {
            source_id: key.source_id,
            cause_id: key.cause_id,
            origin_id: key.observation_id,
        }
    }
}

/// Ordered wrapper around [`crate::domain::Fact`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum FactKey {
    FreeBytes(u64),
    ScheduledConsumption { at: InstantKey, bytes: u64 },
    ProtectedOriginalIntact(bool),
}

impl From<Fact> for FactKey {
    fn from(value: Fact) -> Self {
        match value {
            Fact::FreeBytes(bytes) => Self::FreeBytes(bytes),
            Fact::ScheduledConsumption { at, bytes } => Self::ScheduledConsumption {
                at: at.into(),
                bytes,
            },
            Fact::ProtectedOriginalIntact(intact) => Self::ProtectedOriginalIntact(intact),
        }
    }
}

/// Exact reference to a specific revision of a memory entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RecordRef {
    pub memory_id: MemoryId,
    pub revision: Revision,
}

// ---------------------------------------------------------------------------
// Memory schema, scope, relations & lineage binding
// ---------------------------------------------------------------------------

/// Logical memory tier (`memory-architecture.md`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MemoryKind {
    Working,
    Episodic,
    Semantic,
    Procedural,
}

/// Epistemic status of a memory revision. Logical deletion is tracked separately via
/// content-free [`Tombstone`] entries in [`BlockSnapshot`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MemoryStatus {
    Observed,
    Hypothesis,
    Generalized,
    Refuted,
    Unconfirmed,
}

/// Directed relationship between memory revisions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RelationKind {
    Supports,
    Contradicts,
    DerivedFrom,
    Supersedes,
    UsedBy,
}

/// Relationship edge linking a record to another [`RecordRef`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Relation {
    pub kind: RelationKind,
    pub target: RecordRef,
}

/// Permitted mode of memory use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum UseMode {
    Read,
    Recommend,
    Procedural,
    Execute,
}

/// Authorization and relevance scope attached to a memory record.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct MemoryScope {
    pub purpose_id: u64,
    pub target: TargetKey,
    pub subject_id: u64,
    pub use_modes: BTreeSet<UseMode>,
    pub policy_version: PolicyVersion,
}

impl MemoryScope {
    /// Compute the narrowest common allowed scope. Returns `None` if purpose, target
    /// (id and generation), subject, policy version, or permitted use modes do not overlap.
    pub fn intersect(&self, other: &Self) -> Option<Self> {
        if self.purpose_id != other.purpose_id
            || self.target != other.target
            || self.subject_id != other.subject_id
            || self.policy_version != other.policy_version
        {
            return None;
        }
        let use_modes: BTreeSet<UseMode> = self
            .use_modes
            .intersection(&other.use_modes)
            .copied()
            .collect();
        if use_modes.is_empty() {
            return None;
        }
        Some(Self {
            purpose_id: self.purpose_id,
            target: self.target,
            subject_id: self.subject_id,
            use_modes,
            policy_version: self.policy_version,
        })
    }

    /// Check whether this scope permits the given exact query fields.
    pub fn permits(
        &self,
        purpose_id: u64,
        subject_id: u64,
        target: TargetKey,
        use_mode: UseMode,
        policy_version: PolicyVersion,
    ) -> bool {
        self.purpose_id == purpose_id
            && self.subject_id == subject_id
            && self.target == target
            && self.policy_version == policy_version
            && self.use_modes.contains(&use_mode)
    }
}

/// Scope matcher used by content-free [`Tombstone`], [`Revocation`], and fault masks.
/// `None` acts as a wildcard on that dimension.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct ScopeMask {
    pub purpose_id: Option<u64>,
    pub target_id: Option<u64>,
    pub target_generation: Option<u64>,
    pub subject_id: Option<u64>,
    pub use_mode: Option<UseMode>,
}

impl ScopeMask {
    /// Matches every scope (used for global deletion tombstones or full-scope blocks).
    pub const fn all() -> Self {
        Self {
            purpose_id: None,
            target_id: None,
            target_generation: None,
            subject_id: None,
            use_mode: None,
        }
    }

    /// Return `true` if `scope` falls inside this mask.
    pub fn matches(&self, scope: &MemoryScope) -> bool {
        self.purpose_id.is_none_or(|p| p == scope.purpose_id)
            && self.target_id.is_none_or(|id| id == scope.target.id)
            && self
                .target_generation
                .is_none_or(|g| g == scope.target.generation)
            && self.subject_id.is_none_or(|s| s == scope.subject_id)
            && self.use_mode.is_none_or(|m| scope.use_modes.contains(&m))
    }
}

/// Purpose-to-action reference chain (`purpose_id -> goal_id -> task_id -> action_id`).
/// Must not carry `action_id` without `task_id`, or `task_id` without `goal_id`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TaskChainRef {
    pub purpose_id: u64,
    pub goal_id: Option<u64>,
    pub task_id: Option<u64>,
    pub action_id: Option<u64>,
}

impl TaskChainRef {
    /// Validate hierarchy completeness.
    pub const fn is_valid(&self) -> bool {
        let task_ok = self.task_id.is_none() || self.goal_id.is_some();
        let action_ok = self.action_id.is_none() || self.task_id.is_some();
        task_ok && action_ok
    }
}

/// Origin class of an observation or record source (`M02`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ProvenanceOrigin {
    DirectMeasurement,
    Summary,
    Replay,
    ModelInterpretation,
    ToolReply,
}

/// Pure representation of a structured memory record revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryRecord {
    pub schema_version: u32,
    pub memory_id: MemoryId,
    pub revision: Revision,
    pub kind: MemoryKind,
    pub status: MemoryStatus,
    pub scope: MemoryScope,
    pub valid_until: InstantKey,
    pub importance: u8,
    pub source_ref: String,
    pub source_version: u64,
    pub event_id: u64,
    pub obs_key: ObservationKeyOrd,
    pub observed_at: InstantKey,
    pub recorded_at: InstantKey,
    /// Transitive set of original source lineage keys backing this record.
    pub lineage: BTreeSet<LineageKey>,
    pub task_chain: Option<TaskChainRef>,
    /// Always treated as untrusted data, never executable instructions or authority.
    pub summary: String,
    pub conditions: Vec<String>,
    pub evidence_refs: Vec<RecordRef>,
    pub has_falsification_condition: bool,
    pub capability_version: Option<u64>,
    /// Always `true` for memory payloads; embedded instructions never grant authority.
    pub is_untrusted_data: bool,
    pub relations: Vec<Relation>,
    pub derived_inputs: Vec<RecordRef>,
    pub counterexample_refs: Vec<RecordRef>,
    /// Low-importance exclusion flag from default search. Never implies deletion completion.
    pub forgotten: bool,
}

/// Explicit lineage binding attached to goals, read adoptions, consolidations, and effects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LineageBinding {
    /// Explicitly confirms no memory record was consulted.
    Empty,
    /// Explicitly confirms no memory record was included while retaining query scope and verified `BlockSeq`.
    EmptyScoped {
        scope: MemoryScope,
        block_seq: BlockSeq,
    },
    /// Lineage was truncated, omitted, or unknown. Must block use.
    Missing,
    /// Complete binding to exact revisions, full origin lineage, scope, and verified `BlockSeq`.
    Bound {
        revisions: BTreeSet<RecordRef>,
        full_lineage: BTreeSet<LineageKey>,
        scope: MemoryScope,
        block_seq: BlockSeq,
    },
}

/// Reverse-dependency index (`parent -> direct dependents`). Treated as a hint whose
/// completeness must be verified against the authoritative record set (`M06`, `X11`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReverseIndex {
    pub dependents: BTreeMap<RecordRef, BTreeSet<RecordRef>>,
}

/// Result of scanning transitive dependents while auditing reverse-index completeness.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DependentScan {
    pub dependents: BTreeSet<RecordRef>,
    pub missing_index_edges: Vec<(RecordRef, RecordRef)>,
}

// ---------------------------------------------------------------------------
// Independent control blocks, content-free tombstones & revocations
// ---------------------------------------------------------------------------

/// Content-free logical deletion marker persisted by independent control (`M11`, `M12`).
/// Intentionally carries NO memory summary, fact payload, conditions, or raw text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Tombstone {
    pub lineage_key: LineageKey,
    pub target_scope: ScopeMask,
    pub block_seq: BlockSeq,
}

/// Purpose- or lineage-scoped access revocation (`M03`, `M11`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Revocation {
    pub scope: ScopeMask,
    pub lineage_key: Option<LineageKey>,
    pub block_seq: BlockSeq,
    pub revoked_below_policy: Option<PolicyVersion>,
}

impl Revocation {
    /// Return `true` if this revocation blocks `scope` and any key in `lineage`.
    pub fn matches(&self, scope: &MemoryScope, lineage: &BTreeSet<LineageKey>) -> bool {
        let policy_hit = self
            .revoked_below_policy
            .is_none_or(|min_v| scope.policy_version < min_v);
        let lineage_hit = self.lineage_key.is_none_or(|lk| lineage.contains(&lk));
        self.scope.matches(scope) && policy_hit && lineage_hit
    }
}

/// Value snapshot of independent control's monotonic block log (`M06`, `M07`, `M11`, `M12`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BlockSnapshot {
    pub latest_seq: Option<BlockSeq>,
    pub contiguous_from: Option<BlockSeq>,
    pub missing_seqs: BTreeSet<u64>,
    pub tombstones: BTreeSet<Tombstone>,
    pub revocations: BTreeSet<Revocation>,
    pub blocked_revisions: BTreeSet<RecordRef>,
    /// When `true`, block scope is unknown and ALL scopes must be blocked.
    pub unknown_scope_fault: bool,
    /// Known faulted scopes requiring blocking.
    pub faulted_scopes: BTreeSet<ScopeMask>,
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// Pure error codes for memory lineage, ingestion, transition, and block checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryError {
    UnsupportedSchema,
    UnauthorizedSource,
    UnauthorizedCorrection,
    OriginalRecheckRequired,
    ClockInvalid,
    StaleObservation,
    CrossBootLineage,
    EmptyScope,
    EmptyScopeIntersection,
    InvalidTaskChain,
    IncompleteLineage,
    MissingLineageParent,
    IncompleteReverseIndex,
    LineageCycle,
    UnusableParentStatus,
    BlockSeqUnknown,
    BlockHistoryGap,
    BlockSeqRegressed,
    BlockSeqStale {
        bound: BlockSeq,
        latest: BlockSeq,
    },
    UnknownScopeBlocked,
    ScopeFaultBlocked,
    TombstoneBlocked,
    RevocationBlocked,
    RevisionBlocked,
    RevisionSubstitution {
        expected: Revision,
        actual: Revision,
    },
    NonIncreasingRevision,
    InvalidStatusTransition,
    FalsificationConditionRequired,
    InsufficientIndependentRounds {
        found: usize,
        required: usize,
    },
    CounterexamplePresent,
    CounterexampleCoverageIncomplete,
    UntrustedCounterexample,
    DifferentPreconditions,
    AutoRehabilitationForbidden,
    DeletionTakesPrecedence,
    PolicyVersionMismatch,
    CheckpointStale,
}

// ---------------------------------------------------------------------------
// Observation ingestion (`M02`, `M11`, `M12`)
// ---------------------------------------------------------------------------

/// Source provenance metadata excluding delivery [`crate::domain::Receipt`].
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ObservationProvenance {
    pub source_ref: String,
    pub source_version: u64,
    pub event_id: u64,
    pub clock_id: u64,
    pub unit: String,
    pub measurer_version: u64,
    /// Common fault domain identifier; `None` means independence cannot be proven.
    pub fault_domain: Option<u64>,
    pub recorded_at: InstantKey,
    pub origin: ProvenanceOrigin,
    pub derived_from: BTreeSet<LineageKey>,
}

/// Incoming observation delivery wrapper. `delivery.receipt` is stripped during ingestion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObservationInput {
    pub delivery: Delivery,
    pub provenance: ObservationProvenance,
    pub target_scope: MemoryScope,
    pub source_authorized: bool,
}

/// Canonical observation content used for dedup and collision quarantine (`Receipt` excluded).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CanonicalObservationBody {
    pub key: ObservationKeyOrd,
    pub target: TargetKey,
    pub observed_at: InstantKey,
    pub valid_until: InstantKey,
    pub fact: FactKey,
    pub source_ref: String,
    pub source_version: u64,
    pub event_id: u64,
    pub clock_id: u64,
    pub unit: String,
    pub measurer_version: u64,
    pub fault_domain: Option<u64>,
    pub origin: ProvenanceOrigin,
    pub derived_from: BTreeSet<LineageKey>,
}

/// Deterministic in-memory observation ledger for canonical dedup and quarantine (`M02`).
///
/// Bound to a single `purpose_id` on the first state-mutating ingest to prevent
/// cross-purpose `Deduplicated`, `QuarantinedConflict`, or `seen_causes` leakage.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ObservationLedger {
    pub bound_purpose_id: Option<u64>,
    pub entries: BTreeMap<ObservationKeyOrd, CanonicalObservationBody>,
    pub quarantined: BTreeSet<ObservationKeyOrd>,
    pub latest_by_source_obs: BTreeMap<(u64, u64), ObservationKeyOrd>,
    pub seen_causes: BTreeSet<(u64, u64, u64)>,
    pub seen_fault_domains: BTreeSet<(u64, TargetKey, u64)>,
}

/// Decision returned by [`ingest_observation`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IngestOutcome {
    Accepted {
        key: ObservationKeyOrd,
        lineage: BTreeSet<LineageKey>,
        independent_support_added: bool,
        updated_latest: bool,
    },
    Deduplicated {
        key: ObservationKeyOrd,
        independent_support_added: bool,
    },
    QuarantinedConflict {
        key: ObservationKeyOrd,
    },
    AlreadyQuarantined {
        key: ObservationKeyOrd,
    },
    BlockedByTombstone {
        block_seq: BlockSeq,
    },
    BlockedByRevocation {
        block_seq: BlockSeq,
    },
    Rejected(MemoryError),
}

// ---------------------------------------------------------------------------
// Derivation & status transitions (`M02`–`M06`)
// ---------------------------------------------------------------------------

/// Input specification for [`derive_record`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeriveSpec {
    pub schema_version: u32,
    pub new_ref: RecordRef,
    pub kind: MemoryKind,
    pub status: MemoryStatus,
    pub parent_refs: Vec<RecordRef>,
    pub requested_scope: Option<MemoryScope>,
    pub importance: u8,
    pub source_ref: String,
    pub source_version: u64,
    pub event_id: u64,
    pub obs_key: ObservationKeyOrd,
    pub observed_at: InstantKey,
    pub recorded_at: InstantKey,
    pub task_chain: Option<TaskChainRef>,
    pub summary: String,
    pub conditions: Vec<String>,
    pub has_falsification_condition: bool,
    pub capability_version: Option<u64>,
    pub counterexample_refs: Vec<RecordRef>,
}

/// Evidence record representing a single verification round for `Hypothesis -> Generalized`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerificationRound {
    pub round_id: u64,
    pub preconditions_tag: String,
    pub prediction_tag: String,
    pub prediction_registered_at: InstantKey,
    pub verified_at: InstantKey,
    pub target: TargetKey,
    pub obs_keys: BTreeSet<ObservationKeyOrd>,
    pub cause_ids: BTreeSet<u64>,
    pub fault_domain: Option<u64>,
    pub origin: ProvenanceOrigin,
    pub action_verified: bool,
    pub matches_prediction: bool,
    pub derived_from_prior_round: bool,
    pub counterexample_present: bool,
}

/// Reason a record transitions to [`MemoryStatus::Unconfirmed`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnconfirmedReason {
    ConflictUnresolved,
    Expired,
    SourceLost,
    Revoked,
    SupportLost,
}

/// Epistemic status transition events matching `memory-architecture.md`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransitionEvent {
    /// Only [`ProvenanceOrigin::DirectMeasurement`] may record `MemoryStatus::Observed`.
    /// `ToolReply` proves delivery receipt only, and `Summary`, `Replay`, and
    /// `ModelInterpretation` are rejected with [`MemoryError::UnauthorizedSource`].
    RecordObserved {
        record: Box<MemoryRecord>,
        source_authorized: bool,
        origin: ProvenanceOrigin,
    },
    ProposeHypothesis {
        new_ref: RecordRef,
        conditions: Vec<String>,
        summary: String,
        has_falsification_condition: bool,
    },
    PromoteGeneralized {
        new_ref: RecordRef,
        expected_preconditions: String,
        expected_prediction: String,
        rounds: Vec<VerificationRound>,
        quarantined_keys: BTreeSet<ObservationKeyOrd>,
        counterexample_coverage_complete: bool,
    },
    Refute {
        new_ref: RecordRef,
        counterexample_ref: RecordRef,
        same_preconditions: bool,
        counterexample_trusted: bool,
        verified_action_ids: BTreeSet<u64>,
    },
    MarkUnconfirmed {
        new_ref: RecordRef,
        reason: UnconfirmedReason,
    },
    CorrectObserved {
        new_ref: RecordRef,
        authorized: bool,
        original_rechecked: bool,
        corrected_obs_key: ObservationKeyOrd,
        corrected_observed_at: InstantKey,
        corrected_valid_until: InstantKey,
        corrected_summary: String,
    },
    AttemptRehabilitate,
}

/// Decision produced by [`transition_status`]. Never mutates [`BlockSeq`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransitionOutcome {
    ObservedRecorded {
        record: MemoryRecord,
        block_seq_unchanged: bool,
    },
    HypothesisCreated {
        record: MemoryRecord,
        from_ref: RecordRef,
        block_seq_unchanged: bool,
    },
    Generalized {
        record: MemoryRecord,
        from_ref: RecordRef,
        independent_rounds: usize,
        conditional_recommendation_only: bool,
        block_seq_unchanged: bool,
    },
    Refuted {
        record: MemoryRecord,
        from_ref: RecordRef,
        counterexample_ref: RecordRef,
        preserved_verified_actions: BTreeSet<u64>,
        must_start_new_hypothesis: bool,
        block_seq_unchanged: bool,
    },
    Unconfirmed {
        record: MemoryRecord,
        from_ref: RecordRef,
        reason: UnconfirmedReason,
        is_falsehood: bool,
        block_seq_unchanged: bool,
    },
    Corrected {
        new_record: MemoryRecord,
        superseded_ref: RecordRef,
        dependent_rereviews: BTreeSet<RecordRef>,
        missing_index_edges: Vec<(RecordRef, RecordRef)>,
        block_seq_unchanged: bool,
    },
}

// ---------------------------------------------------------------------------
// Forgetting & index rebuild (`M11`, `M12`)
// ---------------------------------------------------------------------------

/// Result of marking low-importance items forgotten. Distinct from deletion completion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgetOutcome {
    pub forgotten_refs: BTreeSet<RecordRef>,
    /// Always `false`; forgetting never proves logical or physical deletion completion.
    pub deletion_complete: bool,
}

/// Result of rebuilding an index from historical records under current [`BlockSnapshot`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexRebuildOutcome {
    pub retained: BTreeSet<RecordRef>,
    pub tombstones_preserved: usize,
    /// Always `false`; index rebuild never proves physical deletion completion.
    pub deletion_complete: bool,
}

// ---------------------------------------------------------------------------
// Pre-filtered search & context assembly (`M07`, `C11`)
// ---------------------------------------------------------------------------

/// Trust tag separating policy-controlled constraints from untrusted memory data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DataTrust {
    PolicyControlled,
    UntrustedData,
}

/// Mandatory policy-controlled constraint or criterion packed before memory entries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyConstraint {
    pub label: String,
    pub text: String,
    pub token_cost: u64,
    pub trust: DataTrust,
}

/// Request for pre-filtered memory search and context assembly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextRequest {
    pub subject_id: u64,
    pub purpose_id: u64,
    pub target: TargetKey,
    pub use_mode: UseMode,
    pub policy_version: PolicyVersion,
    pub blocks: BlockSnapshot,
    pub bound_block_seq: Option<BlockSeq>,
    pub now: Option<Instant>,
    pub max_input_tokens: u64,
    pub output_tokens: u64,
    pub counterexample_coverage_complete: bool,
    pub expected_capability_version: Option<u64>,
    pub include_forgotten: bool,
    pub mandatory_header_tokens: u64,
    pub mandatory_constraints: Vec<PolicyConstraint>,
    pub success_criteria: Vec<PolicyConstraint>,
    pub drop_criteria: Vec<PolicyConstraint>,
    pub mandatory_refs: BTreeSet<RecordRef>,
    pub token_cost_overrides: BTreeMap<RecordRef, u64>,
}

/// A single memory record included in a [`ContextBundle`], always tagged untrusted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextItem {
    pub record_ref: RecordRef,
    pub status: MemoryStatus,
    pub kind: MemoryKind,
    pub summary: String,
    pub conditions: Vec<String>,
    pub token_cost: u64,
    pub mandatory: bool,
    pub is_counterexample: bool,
    pub trust: DataTrust,
}

/// Result of successful pre-filtered search and context packing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextBundle {
    pub purpose_id: u64,
    pub mandatory_constraints: Vec<PolicyConstraint>,
    pub success_criteria: Vec<PolicyConstraint>,
    pub drop_criteria: Vec<PolicyConstraint>,
    pub items: Vec<ContextItem>,
    pub used_tokens: u64,
    pub available_input_tokens: u64,
    /// Count of authorized, unblocked, eligible records only (zero leak of excluded items).
    pub considered_count: usize,
    /// Count of eligible optional records omitted due to token limit (zero leak).
    pub omitted_optional_count: usize,
    pub generalization_suppressed: bool,
    pub lineage_binding: LineageBinding,
}

/// Errors returned by [`search_and_build_context`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextError {
    BlockInvalid(MemoryError),
    TokenBudgetInvalid,
    MandatoryOverflow {
        required_tokens: u64,
        available_tokens: u64,
    },
    MissingMandatoryEvidence,
    ClockInvalid,
}

// ---------------------------------------------------------------------------
// Boundary serialization & consolidation checkpoint (`M07`, `M14`, `C09`, `C11`)
// ---------------------------------------------------------------------------

/// The five operation boundaries serialized with correction/deletion/revocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum BoundaryKind {
    ReadAdopt,
    GoalCommit,
    ConsolidationPublish,
    ActionStart,
    EffectStart,
}

/// Relative order between independent control blocking and boundary use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SerializationOrder {
    BlockFirst,
    UseFirst,
}

/// Durable checkpoint for interrupted memory consolidation (`M14`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsolidationCheckpoint {
    pub cursor_id: u64,
    pub input_revisions: BTreeSet<RecordRef>,
    pub full_lineage: BTreeSet<LineageKey>,
    pub scope: MemoryScope,
    pub policy_version: PolicyVersion,
    pub block_seq: BlockSeq,
}

/// Inputs describing a boundary serialization check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoundaryInput {
    pub kind: BoundaryKind,
    pub order: SerializationOrder,
    pub binding: LineageBinding,
    pub bound_revision: Option<Revision>,
    pub supplied_revision: Option<Revision>,
    pub blocks: BlockSnapshot,
    pub goal_state: Option<GoalState>,
    pub action_state: Option<ActionState>,
    pub durable_cursor: Option<ConsolidationCheckpoint>,
    pub candidate_cursor: Option<ConsolidationCheckpoint>,
    pub is_subsequent_effect: bool,
}

/// Pure decision produced by [`evaluate_boundary`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BoundaryOutcome {
    Proceed {
        verified_block_seq: BlockSeq,
    },
    RevisionMismatch {
        expected: Revision,
        actual: Revision,
    },
    Blocked {
        reason: MemoryError,
    },
    RejectedRead {
        reason: MemoryError,
    },
    RejectedGoalCommit {
        reason: MemoryError,
    },
    DiscardedConsolidation {
        preserved_cursor: Option<ConsolidationCheckpoint>,
        reason: MemoryError,
    },
    CancelPrepared {
        action_transition: Option<ActionState>,
        reason: MemoryError,
    },
    RejectedEffectStart {
        requires_review_if_prior_effect: bool,
        reason: MemoryError,
    },
    InvalidateAdoptedContext {
        forbid_subsequent_use: bool,
        reason: MemoryError,
    },
    GoalCommittedRereviewRequired {
        preserve_audit_history: bool,
        rereview_requested: bool,
        goal_terminal: bool,
        reason: MemoryError,
    },
    BlockPublishedConsolidation {
        preserved_cursor: Option<ConsolidationCheckpoint>,
        rereview_required: bool,
        reason: MemoryError,
    },
    QuarantineInFlight {
        forbid_subsequent_effect: bool,
        requires_review: bool,
        assume_not_run: bool,
        reason: MemoryError,
    },
}

// ---------------------------------------------------------------------------
// Deletion conflict handoff (`M11`, `M13`)
// ---------------------------------------------------------------------------

/// Recovery evidence reference held by a pending or unresolved action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingActionEvidence {
    pub action_id: u64,
    pub action_key: u64,
    pub reservation_id: u64,
    pub state: ActionState,
    pub scope: MemoryScope,
    pub required_lineage: BTreeSet<LineageKey>,
}

/// Goal reference considered during deletion impact analysis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct GoalRereviewTarget {
    pub goal_id: u64,
    pub state: GoalStateKey,
    pub review_revision: ReviewRevision,
}

/// Ordered wrapper around [`crate::domain::GoalState`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum GoalStateKey {
    Absent,
    Active,
    Held,
    Dropped,
    Satisfied,
}

impl From<GoalState> for GoalStateKey {
    fn from(value: GoalState) -> Self {
        match value {
            GoalState::Absent => Self::Absent,
            GoalState::Active => Self::Active,
            GoalState::Held => Self::Held,
            GoalState::Dropped => Self::Dropped,
            GoalState::Satisfied => Self::Satisfied,
        }
    }
}

impl From<GoalStateKey> for GoalState {
    fn from(value: GoalStateKey) -> Self {
        match value {
            GoalStateKey::Absent => Self::Absent,
            GoalStateKey::Active => Self::Active,
            GoalStateKey::Held => Self::Held,
            GoalStateKey::Dropped => Self::Dropped,
            GoalStateKey::Satisfied => Self::Satisfied,
        }
    }
}

/// Request to evaluate logical deletion impact against pending action evidence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeletionRequest {
    pub lineage_key: LineageKey,
    pub target_scope: ScopeMask,
    pub proposed_block_seq: BlockSeq,
    pub affected_goals: Vec<GoalRereviewTarget>,
}

/// Outcome returned by [`evaluate_deletion_request`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeletionOutcome {
    ConflictHandoff {
        conflicting_action_ids: BTreeSet<u64>,
        preserve_keys: BTreeSet<u64>,
        preserve_reservations: BTreeSet<u64>,
        quarantine_scope: ScopeMask,
        quarantine_lineage: LineageKey,
        deletion_complete: bool,
        requires_human_handoff: bool,
    },
    LogicalBlockProposed {
        tombstone: Tombstone,
        affected_derivations: BTreeSet<RecordRef>,
        missing_index_edges: Vec<(RecordRef, RecordRef)>,
        goal_rereviews: BTreeSet<u64>,
        deletion_complete: bool,
    },
}

// ---------------------------------------------------------------------------
// Goal re-review planning (`M05`, `C09`, `X16`, `INV-08`)
// ---------------------------------------------------------------------------

/// Fresh direct observation evidence offered to prove natural resolution of a `Held` goal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NaturalResolutionEvidence {
    pub observation: Observation,
    pub origin: ProvenanceOrigin,
    pub expected_target: Target,
    pub now: Option<Instant>,
    pub scope: MemoryScope,
    pub no_change_needed: bool,
    pub protected_original_intact: bool,
}

/// Inputs for [`plan_goal_rereview`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GoalRereviewInput {
    pub goal_id: u64,
    pub state: GoalState,
    pub review_revision: ReviewRevision,
    pub p0_active: bool,
    pub evidence_lost: bool,
    pub caused_only_by_deletion_or_revocation: bool,
    pub pending_actions: Vec<ActionState>,
    pub verified_action_ids: BTreeSet<u64>,
    pub independent_natural_resolution: Option<NaturalResolutionEvidence>,
}

/// Pure goal re-review plan produced by [`plan_goal_rereview`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GoalRereviewPlan {
    TerminalUnchanged {
        goal_id: u64,
        state: GoalState,
        preserved_verified_actions: BTreeSet<u64>,
    },
    KeepReview {
        goal_id: u64,
        current_goal_state: GoalState,
        preserved_verified_actions: BTreeSet<u64>,
    },
    HoldPendingReconciliation {
        goal_id: u64,
        proposed_event: Option<GoalEvent>,
        preserved_verified_actions: BTreeSet<u64>,
    },
    AtomicNaturalResolution {
        goal_id: u64,
        event: GoalEvent,
        change: GoalChange,
        evidence_key: ObservationKeyOrd,
        preserved_verified_actions: BTreeSet<u64>,
    },
    HoldEvidenceLost {
        goal_id: u64,
        proposed_event: Option<GoalEvent>,
        preserved_verified_actions: BTreeSet<u64>,
    },
    NoChange {
        goal_id: u64,
        state: GoalState,
        preserved_verified_actions: BTreeSet<u64>,
    },
}

// ---------------------------------------------------------------------------
// Internal pure helpers
// ---------------------------------------------------------------------------

fn is_fresh_at(
    observed_at: InstantKey,
    valid_until: InstantKey,
    target: TargetKey,
    expected_target: TargetKey,
    now: Option<Instant>,
) -> bool {
    Observation {
        key: ObservationKey {
            source_id: 0,
            cause_id: 0,
            observation_id: 0,
        },
        target: target.into(),
        observed_at: observed_at.into(),
        valid_until: valid_until.into(),
        fact: Fact::FreeBytes(0),
    }
    .is_fresh(expected_target.into(), now)
}

fn earlier_instant(a: InstantKey, b: InstantKey) -> Option<InstantKey> {
    if a.boot_id != b.boot_id {
        return None;
    }
    Some(if a.ms <= b.ms { a } else { b })
}

fn max_tombstone_seq(
    blocks: &BlockSnapshot,
    scope: &MemoryScope,
    lineage: &BTreeSet<LineageKey>,
) -> Option<BlockSeq> {
    blocks
        .tombstones
        .iter()
        .filter(|t| t.target_scope.matches(scope) && lineage.contains(&t.lineage_key))
        .map(|t| t.block_seq)
        .max()
}

fn max_revocation_seq(
    blocks: &BlockSnapshot,
    scope: &MemoryScope,
    lineage: &BTreeSet<LineageKey>,
) -> Option<BlockSeq> {
    blocks
        .revocations
        .iter()
        .filter(|r| r.matches(scope, lineage))
        .map(|r| r.block_seq)
        .max()
}

fn check_record_blocked(
    blocks: &BlockSnapshot,
    rec_ref: RecordRef,
    scope: &MemoryScope,
    lineage: &BTreeSet<LineageKey>,
) -> Result<(), MemoryError> {
    if blocks.blocked_revisions.contains(&rec_ref) {
        return Err(MemoryError::RevisionBlocked);
    }
    if max_tombstone_seq(blocks, scope, lineage).is_some() {
        return Err(MemoryError::TombstoneBlocked);
    }
    if max_revocation_seq(blocks, scope, lineage).is_some() {
        return Err(MemoryError::RevocationBlocked);
    }
    Ok(())
}

fn effective_lineage(
    lineage: &BTreeSet<LineageKey>,
    obs_key: ObservationKeyOrd,
) -> BTreeSet<LineageKey> {
    let mut out = lineage.clone();
    out.insert(LineageKey::from_obs_key_ord(obs_key));
    out
}

fn direct_parents(record: &MemoryRecord) -> BTreeSet<RecordRef> {
    let mut parents: BTreeSet<RecordRef> = record.derived_inputs.iter().copied().collect();
    parents.extend(record.evidence_refs.iter().copied());
    for rel in &record.relations {
        if matches!(rel.kind, RelationKind::DerivedFrom | RelationKind::Supports) {
            parents.insert(rel.target);
        }
    }
    parents
}

fn linked_counterexamples(record: &MemoryRecord) -> BTreeSet<RecordRef> {
    let mut out: BTreeSet<RecordRef> = record.counterexample_refs.iter().copied().collect();
    for rel in &record.relations {
        if rel.kind == RelationKind::Contradicts {
            out.insert(rel.target);
        }
    }
    out
}

struct GroundedNodeInfo {
    anc_refs: BTreeSet<RecordRef>,
    eff_scope: MemoryScope,
    eff_lineage: BTreeSet<LineageKey>,
}

/// Compute the subset of `candidates` whose transitive parent graph (via [`direct_parents`])
/// is completely contained within `candidates`, acyclic, free of disjoint parent scopes or
/// scope escalation, and unblocked under the full inherited ancestor lineage and common scope.
fn compute_grounded_graph(
    candidates: &BTreeMap<RecordRef, &MemoryRecord>,
    blocks: &BlockSnapshot,
    request_scope: Option<&MemoryScope>,
) -> BTreeMap<RecordRef, GroundedNodeInfo> {
    let mut in_degree: BTreeMap<RecordRef, usize> = BTreeMap::new();
    let mut children_map: BTreeMap<RecordRef, BTreeSet<RecordRef>> = BTreeMap::new();
    let mut queue: Vec<RecordRef> = Vec::new();

    for (&node, record) in candidates {
        let parents = direct_parents(record);
        if parents.iter().any(|p| !candidates.contains_key(p)) {
            continue;
        }
        let deg = parents.len();
        in_degree.insert(node, deg);
        if deg == 0 {
            queue.push(node);
        } else {
            for p in parents {
                children_map.entry(p).or_default().insert(node);
            }
        }
    }

    let mut grounded: BTreeMap<RecordRef, GroundedNodeInfo> = BTreeMap::new();
    while let Some(node) = queue.pop() {
        if grounded.contains_key(&node) {
            continue;
        }
        let Some(&record) = candidates.get(&node) else {
            continue;
        };
        if record.scope.use_modes.is_empty() {
            continue;
        }
        let parents = direct_parents(record);
        let mut anc_refs = BTreeSet::new();
        let mut eff_lineage = effective_lineage(&record.lineage, record.obs_key);
        let mut p_iter = parents.iter();
        let eff_scope = if let Some(first_p) = p_iter.next() {
            let Some(first_info) = grounded.get(first_p) else {
                continue;
            };
            let mut parent_common = first_info.eff_scope.clone();
            let mut scope_ok = true;
            for p in p_iter {
                let Some(p_info) = grounded.get(p) else {
                    scope_ok = false;
                    break;
                };
                let Some(next) = parent_common.intersect(&p_info.eff_scope) else {
                    scope_ok = false;
                    break;
                };
                parent_common = next;
            }
            if !scope_ok {
                continue;
            }
            if parent_common.intersect(&record.scope).as_ref() != Some(&record.scope) {
                continue;
            }
            for p in &parents {
                let p_info = &grounded[p];
                anc_refs.insert(*p);
                anc_refs.extend(p_info.anc_refs.iter().copied());
                eff_lineage.extend(p_info.eff_lineage.iter().copied());
            }
            record.scope.clone()
        } else {
            record.scope.clone()
        };

        let check_scope = match request_scope {
            Some(req_sc) => {
                let Some(cs) = eff_scope.intersect(req_sc) else {
                    continue;
                };
                cs
            }
            None => eff_scope.clone(),
        };
        if blocks
            .faulted_scopes
            .iter()
            .any(|m| m.matches(&check_scope))
        {
            continue;
        }
        if check_record_blocked(blocks, node, &check_scope, &eff_lineage).is_err() {
            continue;
        }

        grounded.insert(
            node,
            GroundedNodeInfo {
                anc_refs,
                eff_scope,
                eff_lineage,
            },
        );
        if let Some(children) = children_map.get(&node) {
            for &child in children {
                if let Some(deg) = in_degree.get_mut(&child) {
                    *deg = deg.saturating_sub(1);
                    if *deg == 0 {
                        queue.push(child);
                    }
                }
            }
        }
    }
    grounded
}

fn retain_grounded_graph(
    eligible_map: &mut BTreeMap<RecordRef, &MemoryRecord>,
    blocks: &BlockSnapshot,
    request_scope: Option<&MemoryScope>,
) -> BTreeMap<RecordRef, GroundedNodeInfo> {
    let grounded = compute_grounded_graph(eligible_map, blocks, request_scope);
    eligible_map.retain(|r, _| grounded.contains_key(r));
    grounded
}

fn collect_store_reverse_edges(
    store: &BTreeMap<RecordRef, MemoryRecord>,
) -> BTreeMap<RecordRef, BTreeSet<RecordRef>> {
    let mut edges: BTreeMap<RecordRef, BTreeSet<RecordRef>> = BTreeMap::new();
    for (&child_ref, record) in store {
        if check_store_entry_ref(child_ref, record).is_err() {
            continue;
        }
        for parent in &record.derived_inputs {
            edges.entry(*parent).or_default().insert(child_ref);
        }
        for ev_ref in &record.evidence_refs {
            edges.entry(*ev_ref).or_default().insert(child_ref);
        }
        for rel in &record.relations {
            match rel.kind {
                RelationKind::DerivedFrom | RelationKind::Supports => {
                    edges.entry(rel.target).or_default().insert(child_ref);
                }
                RelationKind::UsedBy => {
                    edges.entry(child_ref).or_default().insert(rel.target);
                }
                RelationKind::Contradicts | RelationKind::Supersedes => {}
            }
        }
    }
    edges
}

struct AncestorSummary {
    all_refs: BTreeSet<RecordRef>,
    full_lineage: BTreeSet<LineageKey>,
    narrow_scope: Option<MemoryScope>,
    earliest_valid_until: Option<InstantKey>,
}

impl AncestorSummary {
    fn new() -> Self {
        Self {
            all_refs: BTreeSet::new(),
            full_lineage: BTreeSet::new(),
            narrow_scope: None,
            earliest_valid_until: None,
        }
    }
}

struct AncestorCtx<'a> {
    store: &'a BTreeMap<RecordRef, MemoryRecord>,
    blocks: &'a BlockSnapshot,
    reverse_index: Option<&'a ReverseIndex>,
    effective_scope: Option<&'a MemoryScope>,
    now: Option<Instant>,
}

fn record_ref_of(record: &MemoryRecord) -> RecordRef {
    RecordRef {
        memory_id: record.memory_id,
        revision: record.revision,
    }
}

fn check_store_entry_ref(expected: RecordRef, record: &MemoryRecord) -> Result<(), MemoryError> {
    let actual = record_ref_of(record);
    if actual.memory_id != expected.memory_id {
        return Err(MemoryError::IncompleteLineage);
    }
    if actual.revision != expected.revision {
        return Err(MemoryError::RevisionSubstitution {
            expected: expected.revision,
            actual: actual.revision,
        });
    }
    Ok(())
}

fn collect_and_check_ancestors(
    roots: &[RecordRef],
    ctx: &AncestorCtx<'_>,
    initial_visiting: &BTreeSet<RecordRef>,
    summary: &mut AncestorSummary,
) -> Result<(), MemoryError> {
    let mut visiting = initial_visiting.clone();
    let mut visited = BTreeSet::new();
    for &root in roots {
        visit_ancestors(root, ctx, &mut visiting, &mut visited, summary)?;
    }
    let narrow = summary
        .narrow_scope
        .as_ref()
        .ok_or(MemoryError::IncompleteLineage)?;
    let common_scope = match ctx.effective_scope {
        Some(req_scope) => narrow
            .intersect(req_scope)
            .ok_or(MemoryError::EmptyScopeIntersection)?,
        None => narrow.clone(),
    };
    if ctx
        .blocks
        .faulted_scopes
        .iter()
        .any(|mask| mask.matches(&common_scope))
    {
        return Err(MemoryError::ScopeFaultBlocked);
    }
    for &anc_ref in &summary.all_refs {
        let record = ctx
            .store
            .get(&anc_ref)
            .ok_or(MemoryError::MissingLineageParent)?;
        check_store_entry_ref(anc_ref, record)?;
        let eff_lineage = effective_lineage(&record.lineage, record.obs_key);
        check_record_blocked(ctx.blocks, anc_ref, &common_scope, &eff_lineage)?;
    }
    Ok(())
}

fn visit_ancestors(
    node_ref: RecordRef,
    ctx: &AncestorCtx<'_>,
    visiting: &mut BTreeSet<RecordRef>,
    visited: &mut BTreeSet<RecordRef>,
    summary: &mut AncestorSummary,
) -> Result<(), MemoryError> {
    if visiting.contains(&node_ref) {
        return Err(MemoryError::LineageCycle);
    }
    if visited.contains(&node_ref) {
        return Ok(());
    }
    let record = ctx
        .store
        .get(&node_ref)
        .ok_or(MemoryError::MissingLineageParent)?;
    check_store_entry_ref(node_ref, record)?;
    if record.schema_version != MEMORY_SCHEMA_VERSION {
        return Err(MemoryError::UnsupportedSchema);
    }
    if record.lineage.is_empty() || record.scope.use_modes.is_empty() {
        return Err(MemoryError::IncompleteLineage);
    }
    if record
        .task_chain
        .as_ref()
        .is_some_and(|chain| !chain.is_valid())
    {
        return Err(MemoryError::InvalidTaskChain);
    }
    if let Some(req_scope) = ctx.effective_scope {
        record
            .scope
            .intersect(req_scope)
            .ok_or(MemoryError::EmptyScopeIntersection)?;
    }
    if matches!(
        record.status,
        MemoryStatus::Unconfirmed | MemoryStatus::Refuted
    ) {
        return Err(MemoryError::UnusableParentStatus);
    }
    let eff_lineage = effective_lineage(&record.lineage, record.obs_key);
    visiting.insert(node_ref);
    summary.all_refs.insert(node_ref);
    summary.full_lineage.extend(eff_lineage);
    summary.narrow_scope = Some(match &summary.narrow_scope {
        None => record.scope.clone(),
        Some(acc) => acc
            .intersect(&record.scope)
            .ok_or(MemoryError::EmptyScopeIntersection)?,
    });
    summary.earliest_valid_until = Some(match summary.earliest_valid_until {
        None => record.valid_until,
        Some(acc) => {
            earlier_instant(acc, record.valid_until).ok_or(MemoryError::CrossBootLineage)?
        }
    });
    if ctx.now.is_none() {
        return Err(MemoryError::ClockInvalid);
    }

    for parent_ref in direct_parents(record) {
        if let Some(idx) = ctx.reverse_index {
            let indexed = idx
                .dependents
                .get(&parent_ref)
                .is_some_and(|deps| deps.contains(&node_ref));
            if !indexed {
                return Err(MemoryError::IncompleteReverseIndex);
            }
        }
        visit_ancestors(parent_ref, ctx, visiting, visited, summary)?;
    }

    visiting.remove(&node_ref);
    visited.insert(node_ref);
    Ok(())
}

fn check_present_ancestors_unblocked(
    cur: &MemoryRecord,
    store: &BTreeMap<RecordRef, MemoryRecord>,
    blocks: &BlockSnapshot,
) -> Result<BTreeSet<LineageKey>, MemoryError> {
    let cur_ref = record_ref_of(cur);
    let mut visited = BTreeSet::new();
    let mut stack: Vec<RecordRef> = direct_parents(cur).into_iter().collect();
    let mut present_ancs: Vec<(RecordRef, &MemoryRecord)> = Vec::new();
    let mut ancestor_lineage = BTreeSet::new();
    let mut common_anc_scope: Option<MemoryScope> = None;

    while let Some(anc_ref) = stack.pop() {
        if anc_ref == cur_ref {
            return Err(MemoryError::LineageCycle);
        }
        if !visited.insert(anc_ref) {
            continue;
        }
        let Some(anc) = store.get(&anc_ref) else {
            continue;
        };
        check_store_entry_ref(anc_ref, anc)?;
        if anc.schema_version != MEMORY_SCHEMA_VERSION {
            return Err(MemoryError::UnsupportedSchema);
        }
        if anc.lineage.is_empty() {
            return Err(MemoryError::IncompleteLineage);
        }
        if anc
            .task_chain
            .as_ref()
            .is_some_and(|chain| !chain.is_valid())
        {
            return Err(MemoryError::InvalidTaskChain);
        }
        if anc.scope.use_modes.is_empty() {
            return Err(MemoryError::EmptyScope);
        }
        if matches!(
            anc.status,
            MemoryStatus::Unconfirmed | MemoryStatus::Refuted
        ) {
            return Err(MemoryError::UnusableParentStatus);
        }
        common_anc_scope = Some(match common_anc_scope {
            None => anc.scope.clone(),
            Some(acc) => acc
                .intersect(&anc.scope)
                .ok_or(MemoryError::EmptyScopeIntersection)?,
        });
        present_ancs.push((anc_ref, anc));
        stack.extend(direct_parents(anc));
    }

    if let Some(common) = common_anc_scope {
        if common.intersect(&cur.scope).as_ref() != Some(&cur.scope) {
            return Err(MemoryError::EmptyScopeIntersection);
        }
        if blocks
            .faulted_scopes
            .iter()
            .any(|mask| mask.matches(&cur.scope))
        {
            return Err(MemoryError::ScopeFaultBlocked);
        }
        for (anc_ref, anc) in present_ancs {
            let anc_eff_lineage = effective_lineage(&anc.lineage, anc.obs_key);
            check_record_blocked(blocks, anc_ref, &cur.scope, &anc_eff_lineage)?;
            ancestor_lineage.extend(anc_eff_lineage);
        }
    }

    Ok(ancestor_lineage)
}

fn check_ancestors_fresh(
    ancestor_refs: &BTreeSet<RecordRef>,
    store: &BTreeMap<RecordRef, MemoryRecord>,
    now: Option<Instant>,
) -> Result<(), MemoryError> {
    if now.is_none() {
        return Err(MemoryError::ClockInvalid);
    }
    for rec_ref in ancestor_refs {
        let record = store
            .get(rec_ref)
            .ok_or(MemoryError::MissingLineageParent)?;
        check_store_entry_ref(*rec_ref, record)?;
        if !is_fresh_at(
            record.observed_at,
            record.valid_until,
            record.scope.target,
            record.scope.target,
            now,
        ) {
            return Err(MemoryError::StaleObservation);
        }
    }
    Ok(())
}

fn ensure_next_revision(old_ref: RecordRef, new_ref: RecordRef) -> Result<(), MemoryError> {
    if new_ref.memory_id == old_ref.memory_id && new_ref.revision <= old_ref.revision {
        return Err(MemoryError::NonIncreasingRevision);
    }
    Ok(())
}

fn is_unresolved_action(state: ActionState) -> bool {
    matches!(
        state,
        ActionState::Prepared | ActionState::Started | ActionState::Checking | ActionState::Review
    )
}

fn record_rank_key(
    record: &MemoryRecord,
) -> (
    u8,
    std::cmp::Reverse<u8>,
    std::cmp::Reverse<InstantKey>,
    std::cmp::Reverse<InstantKey>,
    MemoryId,
    Revision,
) {
    match record.status {
        MemoryStatus::Observed => (
            0,
            std::cmp::Reverse(0),
            std::cmp::Reverse(record.observed_at),
            std::cmp::Reverse(record.recorded_at),
            record.memory_id,
            record.revision,
        ),
        MemoryStatus::Hypothesis => (
            1,
            std::cmp::Reverse(record.importance),
            std::cmp::Reverse(record.observed_at),
            std::cmp::Reverse(record.recorded_at),
            record.memory_id,
            record.revision,
        ),
        MemoryStatus::Generalized => (
            2,
            std::cmp::Reverse(record.importance),
            std::cmp::Reverse(record.observed_at),
            std::cmp::Reverse(record.recorded_at),
            record.memory_id,
            record.revision,
        ),
        MemoryStatus::Refuted | MemoryStatus::Unconfirmed => (
            3,
            std::cmp::Reverse(record.importance),
            std::cmp::Reverse(record.observed_at),
            std::cmp::Reverse(record.recorded_at),
            record.memory_id,
            record.revision,
        ),
    }
}

fn sum_constraint_tokens(items: &[PolicyConstraint]) -> Option<u64> {
    items
        .iter()
        .try_fold(0u64, |acc, item| acc.checked_add(item.token_cost))
}

#[derive(Clone)]
struct QualifiedRound {
    round_id: u64,
    fault_domain: u64,
    sensor_ids: BTreeSet<(u64, u64)>,
    obs_keys: BTreeSet<ObservationKeyOrd>,
    eff_causes: BTreeSet<u64>,
    round_lineage: BTreeSet<LineageKey>,
}

fn rounds_compatible(a: &QualifiedRound, b: &QualifiedRound) -> bool {
    a.round_id != b.round_id
        && a.fault_domain != b.fault_domain
        && a.sensor_ids.is_disjoint(&b.sensor_ids)
        && a.obs_keys.is_disjoint(&b.obs_keys)
        && a.eff_causes.is_disjoint(&b.eff_causes)
}

fn dfs_independent_rounds(
    idx: usize,
    candidates: &[QualifiedRound],
    compat: &[Vec<bool>],
    current: &mut Vec<usize>,
    best: &mut Vec<usize>,
) {
    if current.len() > best.len() {
        *best = current.clone();
    }
    if idx >= candidates.len() || current.len() + (candidates.len() - idx) <= best.len() {
        return;
    }
    for i in idx..candidates.len() {
        if current.len() + (candidates.len() - i) <= best.len() {
            break;
        }
        if current.iter().all(|&picked| compat[picked][i]) {
            current.push(i);
            dfs_independent_rounds(i + 1, candidates, compat, current, best);
            current.pop();
        }
    }
}

fn select_max_independent_rounds(candidates: &[QualifiedRound]) -> Vec<usize> {
    let n = candidates.len();
    if n == 0 {
        return Vec::new();
    }
    if n <= 24 {
        let compat: Vec<Vec<bool>> = (0..n)
            .map(|i| {
                (0..n)
                    .map(|j| i != j && rounds_compatible(&candidates[i], &candidates[j]))
                    .collect()
            })
            .collect();
        let mut current = Vec::new();
        let mut best = Vec::new();
        dfs_independent_rounds(0, candidates, &compat, &mut current, &mut best);
        return best;
    }

    let mut best: Vec<usize> = Vec::new();
    'outer: for i in 0..n {
        for j in (i + 1)..n {
            if rounds_compatible(&candidates[i], &candidates[j]) {
                best = vec![i, j];
                for k in (j + 1)..n {
                    if best
                        .iter()
                        .all(|&p| rounds_compatible(&candidates[p], &candidates[k]))
                    {
                        best.push(k);
                    }
                }
                break 'outer;
            }
        }
    }
    if best.is_empty() {
        best.push(0);
    }
    best
}

// ---------------------------------------------------------------------------
// Public pure functions
// ---------------------------------------------------------------------------

/// Validate independent control block snapshot continuity and optional bound/scope checks.
pub fn validate_block_snapshot(
    snapshot: &BlockSnapshot,
    expected_bound: Option<BlockSeq>,
    query_scope: Option<&MemoryScope>,
) -> Result<BlockSeq, MemoryError> {
    if snapshot.unknown_scope_fault {
        return Err(MemoryError::UnknownScopeBlocked);
    }
    let latest = snapshot.latest_seq.ok_or(MemoryError::BlockSeqUnknown)?;
    let contiguous_from = snapshot
        .contiguous_from
        .ok_or(MemoryError::BlockHistoryGap)?;
    if contiguous_from > latest {
        return Err(MemoryError::BlockSeqRegressed);
    }
    if !snapshot.missing_seqs.is_empty() {
        return Err(MemoryError::BlockHistoryGap);
    }
    if snapshot.tombstones.iter().any(|t| t.block_seq > latest)
        || snapshot.revocations.iter().any(|r| r.block_seq > latest)
    {
        return Err(MemoryError::BlockSeqRegressed);
    }
    if let Some(bound) = expected_bound {
        if bound > latest {
            return Err(MemoryError::BlockSeqRegressed);
        }
        if bound < latest {
            return Err(MemoryError::BlockSeqStale { bound, latest });
        }
        if bound < contiguous_from {
            return Err(MemoryError::BlockHistoryGap);
        }
    }
    if let Some(scope) = query_scope {
        if snapshot
            .faulted_scopes
            .iter()
            .any(|mask| mask.matches(scope))
        {
            return Err(MemoryError::ScopeFaultBlocked);
        }
    } else if snapshot.faulted_scopes.contains(&ScopeMask::all()) {
        return Err(MemoryError::ScopeFaultBlocked);
    }
    Ok(latest)
}

/// Reject substituting revision `supplied` into a request bound to `bound`.
pub fn check_revision_binding(bound: Revision, supplied: Revision) -> Result<(), MemoryError> {
    if bound != supplied {
        return Err(MemoryError::RevisionSubstitution {
            expected: bound,
            actual: supplied,
        });
    }
    Ok(())
}

/// Ingest an observation delivery after stripping `Receipt`, checking blocks, deduping,
/// quarantining collisions, and tracking independence (`M02`, `M11`, `M12`).
pub fn ingest_observation(
    ledger: &mut ObservationLedger,
    input: &ObservationInput,
    blocks: &BlockSnapshot,
    now: Option<Instant>,
) -> IngestOutcome {
    // Delivery receipt is intentionally never read or stored.
    let obs = &input.delivery.body;
    if !input.source_authorized {
        return IngestOutcome::Rejected(MemoryError::UnauthorizedSource);
    }
    if input.target_scope.use_modes.is_empty() {
        return IngestOutcome::Rejected(MemoryError::EmptyScope);
    }
    if obs.target != Target::from(input.target_scope.target) {
        return IngestOutcome::Rejected(MemoryError::EmptyScopeIntersection);
    }
    if let Err(err) = validate_block_snapshot(blocks, None, Some(&input.target_scope)) {
        return IngestOutcome::Rejected(err);
    }
    if let Some(bound_purpose) = ledger.bound_purpose_id
        && bound_purpose != input.target_scope.purpose_id
    {
        return IngestOutcome::Rejected(MemoryError::EmptyScopeIntersection);
    }

    let key = ObservationKeyOrd::from(obs.key);
    let mut lineage = input.provenance.derived_from.clone();
    lineage.insert(LineageKey::from_obs_key_ord(key));

    if let Some(block_seq) = max_tombstone_seq(blocks, &input.target_scope, &lineage) {
        return IngestOutcome::BlockedByTombstone { block_seq };
    }
    if let Some(block_seq) = max_revocation_seq(blocks, &input.target_scope, &lineage) {
        return IngestOutcome::BlockedByRevocation { block_seq };
    }

    let canonical = CanonicalObservationBody {
        key,
        target: obs.target.into(),
        observed_at: obs.observed_at.into(),
        valid_until: obs.valid_until.into(),
        fact: obs.fact.into(),
        source_ref: input.provenance.source_ref.clone(),
        source_version: input.provenance.source_version,
        event_id: input.provenance.event_id,
        clock_id: input.provenance.clock_id,
        unit: input.provenance.unit.clone(),
        measurer_version: input.provenance.measurer_version,
        fault_domain: input.provenance.fault_domain,
        origin: input.provenance.origin,
        derived_from: input.provenance.derived_from.clone(),
    };

    if ledger.quarantined.contains(&key) {
        return IngestOutcome::AlreadyQuarantined { key };
    }

    if let Some(existing) = ledger.entries.get(&key) {
        if existing == &canonical {
            return IngestOutcome::Deduplicated {
                key,
                independent_support_added: false,
            };
        }
        // Collision on canonical observation key quarantines both records.
        ledger.bound_purpose_id = Some(input.target_scope.purpose_id);
        ledger.entries.remove(&key);
        ledger.quarantined.insert(key);
        let sensor_id = (key.source_id, key.observation_id);
        if ledger.latest_by_source_obs.get(&sensor_id) == Some(&key) {
            let replacement = ledger
                .entries
                .iter()
                .filter(|(k, b)| {
                    if k.source_id != sensor_id.0
                        || k.observation_id != sensor_id.1
                        || b.origin != ProvenanceOrigin::DirectMeasurement
                        || !is_fresh_at(b.observed_at, b.valid_until, b.target, b.target, now)
                    {
                        return false;
                    }
                    let entry_lineage = effective_lineage(&b.derived_from, **k);
                    let entry_scope = MemoryScope {
                        target: b.target,
                        ..input.target_scope.clone()
                    };
                    max_tombstone_seq(blocks, &entry_scope, &entry_lineage).is_none()
                        && max_revocation_seq(blocks, &entry_scope, &entry_lineage).is_none()
                })
                .max_by_key(|(_, b)| b.observed_at)
                .map(|(k, _)| *k);
            match replacement {
                Some(rep) => {
                    ledger.latest_by_source_obs.insert(sensor_id, rep);
                }
                None => {
                    ledger.latest_by_source_obs.remove(&sensor_id);
                }
            }
        }
        return IngestOutcome::QuarantinedConflict { key };
    }

    if now.is_none() {
        return IngestOutcome::Rejected(MemoryError::ClockInvalid);
    }
    if !obs.is_fresh(obs.target, now) {
        return IngestOutcome::Rejected(MemoryError::StaleObservation);
    }

    let sensor_id = (key.source_id, key.observation_id);
    let same_sensor_seen = ledger.entries.iter().any(|(k, b)| {
        k.source_id == sensor_id.0
            && k.observation_id == sensor_id.1
            && b.origin == ProvenanceOrigin::DirectMeasurement
    }) || ledger
        .quarantined
        .iter()
        .any(|k| k.source_id == sensor_id.0 && k.observation_id == sensor_id.1);

    let cause_key = (
        input.target_scope.purpose_id,
        canonical.target.id,
        key.cause_id,
    );
    let cause_seen = ledger.seen_causes.contains(&cause_key);

    let fd_independent = match canonical.fault_domain {
        Some(fd) => {
            let fd_key = (input.target_scope.purpose_id, canonical.target, fd);
            !ledger.seen_fault_domains.contains(&fd_key)
        }
        None => false,
    };

    let is_direct = canonical.origin == ProvenanceOrigin::DirectMeasurement;
    let independent_support_added = is_direct
        && canonical.derived_from.is_empty()
        && !same_sensor_seen
        && !cause_seen
        && fd_independent;

    let updated_latest = if is_direct {
        match ledger
            .latest_by_source_obs
            .get(&sensor_id)
            .and_then(|k| ledger.entries.get(k))
        {
            None => {
                ledger.latest_by_source_obs.insert(sensor_id, key);
                true
            }
            Some(prev) => {
                let newer = canonical.observed_at > prev.observed_at;
                if newer {
                    ledger.latest_by_source_obs.insert(sensor_id, key);
                }
                newer
            }
        }
    } else {
        false
    };

    if is_direct {
        ledger.seen_causes.insert(cause_key);
        if let Some(fd) = canonical.fault_domain {
            ledger
                .seen_fault_domains
                .insert((input.target_scope.purpose_id, canonical.target, fd));
        }
    }
    ledger.bound_purpose_id = Some(input.target_scope.purpose_id);
    ledger.entries.insert(key, canonical);

    IngestOutcome::Accepted {
        key,
        lineage,
        independent_support_added,
        updated_latest,
    }
}

/// Collect all transitive dependents of `root`, flagging any missing edges in `reverse_index`.
pub fn collect_affected_dependents(
    root: RecordRef,
    store: &BTreeMap<RecordRef, MemoryRecord>,
    reverse_index: Option<&ReverseIndex>,
) -> DependentScan {
    let store_edges = collect_store_reverse_edges(store);
    let mut missing_index_edges = BTreeSet::new();
    let mut dependents = BTreeSet::new();
    let mut queue = vec![root];
    let mut seen = BTreeSet::from([root]);

    while let Some(node) = queue.pop() {
        let mut next = BTreeSet::new();
        if let Some(children) = store_edges.get(&node) {
            for &child in children {
                if let Some(idx) = reverse_index {
                    let indexed = idx
                        .dependents
                        .get(&node)
                        .is_some_and(|set| set.contains(&child));
                    if !indexed {
                        missing_index_edges.insert((node, child));
                    }
                }
                next.insert(child);
            }
        }
        if let Some(idx) = reverse_index
            && let Some(indexed_children) = idx.dependents.get(&node)
        {
            next.extend(indexed_children.iter().copied());
        }
        for child in next {
            if seen.insert(child) {
                dependents.insert(child);
                queue.push(child);
            }
        }
    }

    DependentScan {
        dependents,
        missing_index_edges: missing_index_edges.into_iter().collect(),
    }
}

/// Verify completeness, freshness, scope intersection, cycle-freedom, and block compliance
/// of a [`LineageBinding`] against `store` and `blocks`.
pub fn verify_lineage_completeness(
    binding: &LineageBinding,
    store: &BTreeMap<RecordRef, MemoryRecord>,
    blocks: &BlockSnapshot,
    reverse_index: Option<&ReverseIndex>,
    expected_target: TargetKey,
    now: Option<Instant>,
) -> Result<(), MemoryError> {
    match binding {
        LineageBinding::Empty => {
            validate_block_snapshot(blocks, None, None)?;
            Ok(())
        }
        LineageBinding::EmptyScoped { scope, block_seq } => {
            if scope.use_modes.is_empty() {
                return Err(MemoryError::IncompleteLineage);
            }
            validate_block_snapshot(blocks, Some(*block_seq), Some(scope))?;
            if scope.target != expected_target {
                return Err(MemoryError::EmptyScopeIntersection);
            }
            if max_revocation_seq(blocks, scope, &BTreeSet::new()).is_some() {
                return Err(MemoryError::RevocationBlocked);
            }
            Ok(())
        }
        LineageBinding::Missing => Err(MemoryError::IncompleteLineage),
        LineageBinding::Bound {
            revisions,
            full_lineage,
            scope,
            block_seq,
        } => {
            if revisions.is_empty() || full_lineage.is_empty() || scope.use_modes.is_empty() {
                return Err(MemoryError::IncompleteLineage);
            }
            validate_block_snapshot(blocks, Some(*block_seq), Some(scope))?;
            if scope.target != expected_target {
                return Err(MemoryError::EmptyScopeIntersection);
            }
            if max_tombstone_seq(blocks, scope, full_lineage).is_some() {
                return Err(MemoryError::TombstoneBlocked);
            }
            if max_revocation_seq(blocks, scope, full_lineage).is_some() {
                return Err(MemoryError::RevocationBlocked);
            }

            let ctx = AncestorCtx {
                store,
                blocks,
                reverse_index,
                effective_scope: Some(scope),
                now,
            };
            let roots: Vec<RecordRef> = revisions.iter().copied().collect();
            let mut summary = AncestorSummary::new();
            collect_and_check_ancestors(&roots, &ctx, &BTreeSet::new(), &mut summary)?;
            check_ancestors_fresh(&summary.all_refs, store, now)?;
            let narrow = summary.narrow_scope.ok_or(MemoryError::IncompleteLineage)?;
            if narrow.intersect(scope).as_ref() != Some(scope) {
                return Err(MemoryError::EmptyScopeIntersection);
            }
            if !summary.full_lineage.is_subset(full_lineage) {
                return Err(MemoryError::IncompleteLineage);
            }
            Ok(())
        }
    }
}

/// Derive a new record inheriting all transitive input revisions and origin lineage,
/// narrowest scope intersection, and earliest same-boot `valid_until` (`M06`, `M11`, `M12`).
///
/// Creating [`MemoryStatus::Generalized`] directly is forbidden; promote a `Hypothesis` via
/// [`transition_status`] with [`TransitionEvent::PromoteGeneralized`] instead.
pub fn derive_record(
    spec: DeriveSpec,
    store: &BTreeMap<RecordRef, MemoryRecord>,
    blocks: &BlockSnapshot,
    reverse_index: Option<&ReverseIndex>,
    now: Option<Instant>,
) -> Result<MemoryRecord, MemoryError> {
    if spec.schema_version != MEMORY_SCHEMA_VERSION {
        return Err(MemoryError::UnsupportedSchema);
    }
    if spec.parent_refs.is_empty() {
        return Err(MemoryError::MissingLineageParent);
    }
    if matches!(
        spec.status,
        MemoryStatus::Generalized | MemoryStatus::Refuted | MemoryStatus::Unconfirmed
    ) {
        return Err(MemoryError::InvalidStatusTransition);
    }
    if spec.status == MemoryStatus::Hypothesis && !spec.has_falsification_condition {
        return Err(MemoryError::FalsificationConditionRequired);
    }
    if spec
        .task_chain
        .as_ref()
        .is_some_and(|chain| !chain.is_valid())
    {
        return Err(MemoryError::InvalidTaskChain);
    }
    validate_block_snapshot(blocks, None, spec.requested_scope.as_ref())?;

    let ctx = AncestorCtx {
        store,
        blocks,
        reverse_index,
        effective_scope: spec.requested_scope.as_ref(),
        now,
    };
    let initial_visiting = BTreeSet::from([spec.new_ref]);
    let mut summary = AncestorSummary::new();
    collect_and_check_ancestors(&spec.parent_refs, &ctx, &initial_visiting, &mut summary)?;
    if spec.status == MemoryStatus::Observed
        && summary.all_refs.iter().any(|anc_ref| {
            store
                .get(anc_ref)
                .is_some_and(|anc| anc.status != MemoryStatus::Observed)
        })
    {
        return Err(MemoryError::InvalidStatusTransition);
    }
    check_ancestors_fresh(&summary.all_refs, store, now)?;

    let mut scope = summary
        .narrow_scope
        .ok_or(MemoryError::EmptyScopeIntersection)?;
    if let Some(requested) = &spec.requested_scope {
        scope = scope
            .intersect(requested)
            .ok_or(MemoryError::EmptyScopeIntersection)?;
    }
    validate_block_snapshot(blocks, None, Some(&scope))?;

    let valid_until = summary
        .earliest_valid_until
        .ok_or(MemoryError::IncompleteLineage)?;
    if spec.observed_at.boot_id != valid_until.boot_id {
        return Err(MemoryError::CrossBootLineage);
    }
    if spec.observed_at.ms >= valid_until.ms {
        return Err(MemoryError::StaleObservation);
    }
    if let Some(current_now) = now
        && (spec.observed_at.boot_id != current_now.boot_id || spec.observed_at.ms > current_now.ms)
    {
        return Err(MemoryError::StaleObservation);
    }

    let mut lineage = summary.full_lineage;
    lineage.insert(LineageKey::from_obs_key_ord(spec.obs_key));
    check_record_blocked(blocks, spec.new_ref, &scope, &lineage)?;

    let unique_parents: BTreeSet<RecordRef> = spec.parent_refs.iter().copied().collect();
    let relations = unique_parents
        .iter()
        .copied()
        .map(|target| Relation {
            kind: RelationKind::DerivedFrom,
            target,
        })
        .collect();

    let candidate = MemoryRecord {
        schema_version: spec.schema_version,
        memory_id: spec.new_ref.memory_id,
        revision: spec.new_ref.revision,
        kind: spec.kind,
        status: spec.status,
        scope,
        valid_until,
        importance: spec.importance,
        source_ref: spec.source_ref,
        source_version: spec.source_version,
        event_id: spec.event_id,
        obs_key: spec.obs_key,
        observed_at: spec.observed_at,
        recorded_at: spec.recorded_at,
        lineage,
        task_chain: spec.task_chain,
        summary: spec.summary,
        conditions: spec.conditions,
        evidence_refs: summary.all_refs.into_iter().collect(),
        has_falsification_condition: spec.has_falsification_condition,
        capability_version: spec.capability_version,
        is_untrusted_data: true,
        relations,
        derived_inputs: unique_parents.into_iter().collect(),
        counterexample_refs: spec.counterexample_refs,
        forgotten: false,
    };

    if let Some(existing) = store.get(&spec.new_ref) {
        check_store_entry_ref(spec.new_ref, existing)?;
        if existing == &candidate {
            return Ok(candidate);
        }
        return Err(MemoryError::NonIncreasingRevision);
    }

    Ok(candidate)
}

/// Execute an epistemic status transition without mutating [`BlockSeq`] (`M02`–`M06`).
pub fn transition_status(
    current: Option<&MemoryRecord>,
    event: TransitionEvent,
    store: &BTreeMap<RecordRef, MemoryRecord>,
    blocks: &BlockSnapshot,
    reverse_index: Option<&ReverseIndex>,
    now: Option<Instant>,
) -> Result<TransitionOutcome, MemoryError> {
    if let Some(cur) = current {
        let from_ref = record_ref_of(cur);
        if let Some(stored_from) = store.get(&from_ref) {
            check_store_entry_ref(from_ref, stored_from)?;
            if stored_from != cur {
                return Err(MemoryError::NonIncreasingRevision);
            }
        }
        if matches!(
            cur.status,
            MemoryStatus::Unconfirmed | MemoryStatus::Refuted
        ) {
            return Err(match event {
                TransitionEvent::AttemptRehabilitate
                | TransitionEvent::PromoteGeneralized { .. }
                | TransitionEvent::ProposeHypothesis { .. }
                | TransitionEvent::RecordObserved { .. }
                | TransitionEvent::CorrectObserved { .. } => {
                    MemoryError::AutoRehabilitationForbidden
                }
                TransitionEvent::Refute { .. } | TransitionEvent::MarkUnconfirmed { .. } => {
                    MemoryError::InvalidStatusTransition
                }
            });
        }
        if cur.scope.use_modes.is_empty() {
            return Err(MemoryError::EmptyScope);
        }
    }

    match (current, event) {
        (
            None,
            TransitionEvent::RecordObserved {
                mut record,
                source_authorized,
                origin,
            },
        ) => {
            if !source_authorized || origin != ProvenanceOrigin::DirectMeasurement {
                return Err(MemoryError::UnauthorizedSource);
            }
            if record.schema_version != MEMORY_SCHEMA_VERSION {
                return Err(MemoryError::UnsupportedSchema);
            }
            if record.status != MemoryStatus::Observed {
                return Err(MemoryError::InvalidStatusTransition);
            }
            if record.lineage.is_empty() || record.scope.use_modes.is_empty() {
                return Err(MemoryError::IncompleteLineage);
            }
            if record
                .task_chain
                .as_ref()
                .is_some_and(|chain| !chain.is_valid())
            {
                return Err(MemoryError::InvalidTaskChain);
            }
            validate_block_snapshot(blocks, None, Some(&record.scope))?;
            let rec_ref = record_ref_of(&record);
            let mut eff_lineage = effective_lineage(&record.lineage, record.obs_key);
            if !direct_parents(&record).is_empty() {
                let ancestor_lineage = check_present_ancestors_unblocked(&record, store, blocks)?;
                eff_lineage.extend(ancestor_lineage);
            }
            check_record_blocked(blocks, rec_ref, &record.scope, &eff_lineage)?;
            if now.is_none() {
                return Err(MemoryError::ClockInvalid);
            }
            if !is_fresh_at(
                record.observed_at,
                record.valid_until,
                record.scope.target,
                record.scope.target,
                now,
            ) {
                return Err(MemoryError::StaleObservation);
            }
            record.lineage = eff_lineage;
            record.is_untrusted_data = true;
            record.forgotten = false;
            if let Some(existing) = store.get(&rec_ref) {
                check_store_entry_ref(rec_ref, existing)?;
                if existing != &*record {
                    return Err(MemoryError::NonIncreasingRevision);
                }
            }
            Ok(TransitionOutcome::ObservedRecorded {
                record: *record,
                block_seq_unchanged: true,
            })
        }
        (
            Some(cur),
            TransitionEvent::ProposeHypothesis {
                new_ref,
                conditions,
                summary,
                has_falsification_condition,
            },
        ) => {
            if cur.status != MemoryStatus::Observed {
                return Err(MemoryError::InvalidStatusTransition);
            }
            if !has_falsification_condition {
                return Err(MemoryError::FalsificationConditionRequired);
            }
            let from_ref = record_ref_of(cur);
            ensure_next_revision(from_ref, new_ref)?;
            validate_block_snapshot(blocks, None, Some(&cur.scope))?;
            let cur_lineage = effective_lineage(&cur.lineage, cur.obs_key);
            check_record_blocked(blocks, from_ref, &cur.scope, &cur_lineage)?;
            let ancestor_lineage = check_present_ancestors_unblocked(cur, store, blocks)?;
            if blocks.blocked_revisions.contains(&new_ref) {
                return Err(MemoryError::RevisionBlocked);
            }
            if now.is_none() {
                return Err(MemoryError::ClockInvalid);
            }
            if !is_fresh_at(
                cur.observed_at,
                cur.valid_until,
                cur.scope.target,
                cur.scope.target,
                now,
            ) {
                return Err(MemoryError::StaleObservation);
            }

            let mut record = cur.clone();
            record.memory_id = new_ref.memory_id;
            record.revision = new_ref.revision;
            record.status = MemoryStatus::Hypothesis;
            record.kind = MemoryKind::Semantic;
            record.conditions = conditions;
            record.summary = summary;
            record.lineage = cur_lineage;
            record.lineage.extend(ancestor_lineage);
            record.has_falsification_condition = true;
            record.is_untrusted_data = true;
            record.forgotten = false;
            record.derived_inputs = vec![from_ref];
            record.evidence_refs = vec![from_ref];
            record.relations = vec![Relation {
                kind: RelationKind::DerivedFrom,
                target: from_ref,
            }];
            if let Some(existing) = store.get(&new_ref) {
                check_store_entry_ref(new_ref, existing)?;
                if existing != &record {
                    return Err(MemoryError::NonIncreasingRevision);
                }
            }
            Ok(TransitionOutcome::HypothesisCreated {
                record,
                from_ref,
                block_seq_unchanged: true,
            })
        }
        (
            Some(cur),
            TransitionEvent::PromoteGeneralized {
                new_ref,
                expected_preconditions,
                expected_prediction,
                rounds,
                quarantined_keys,
                counterexample_coverage_complete,
            },
        ) => {
            if cur.status != MemoryStatus::Hypothesis {
                return Err(MemoryError::InvalidStatusTransition);
            }
            if !cur.has_falsification_condition {
                return Err(MemoryError::FalsificationConditionRequired);
            }
            if !counterexample_coverage_complete {
                return Err(MemoryError::CounterexampleCoverageIncomplete);
            }
            let from_ref = record_ref_of(cur);
            ensure_next_revision(from_ref, new_ref)?;
            validate_block_snapshot(blocks, None, Some(&cur.scope))?;
            let cur_lineage = effective_lineage(&cur.lineage, cur.obs_key);
            check_record_blocked(blocks, from_ref, &cur.scope, &cur_lineage)?;
            let ancestor_lineage = check_present_ancestors_unblocked(cur, store, blocks)?;
            if blocks.blocked_revisions.contains(&new_ref)
                || direct_parents(cur)
                    .iter()
                    .any(|p| blocks.blocked_revisions.contains(p))
            {
                return Err(MemoryError::RevisionBlocked);
            }
            let current_now = now.ok_or(MemoryError::ClockInvalid)?;
            if !is_fresh_at(
                cur.observed_at,
                cur.valid_until,
                cur.scope.target,
                cur.scope.target,
                Some(current_now),
            ) {
                return Err(MemoryError::StaleObservation);
            }

            // Check already-linked counterexamples (direct links on `cur` plus reverse
            // `Contradicts` edges in `store` targeting `from_ref`) BEFORE scanning `rounds`.
            let mut existing_ce_refs = linked_counterexamples(cur);
            for (&ce_ref, ce_rec) in store {
                if ce_rec
                    .relations
                    .iter()
                    .any(|rel| rel.kind == RelationKind::Contradicts && rel.target == from_ref)
                {
                    check_store_entry_ref(ce_ref, ce_rec)?;
                    existing_ce_refs.insert(ce_ref);
                }
            }
            for ce_ref in existing_ce_refs {
                if let Some(ce_rec) = store.get(&ce_ref) {
                    check_store_entry_ref(ce_ref, ce_rec)?;
                    let ce_lineage = effective_lineage(&ce_rec.lineage, ce_rec.obs_key);
                    let ce_quarantined = quarantined_keys.contains(&ce_rec.obs_key);
                    let ce_blocked = blocks.blocked_revisions.contains(&ce_ref)
                        || check_record_blocked(blocks, ce_ref, &cur.scope, &ce_lineage).is_err()
                        || matches!(
                            check_present_ancestors_unblocked(ce_rec, store, blocks),
                            Err(MemoryError::TombstoneBlocked
                                | MemoryError::RevocationBlocked
                                | MemoryError::RevisionBlocked
                                | MemoryError::ScopeFaultBlocked)
                        );
                    if ce_quarantined || ce_blocked {
                        return Err(MemoryError::CounterexampleCoverageIncomplete);
                    }
                    if !matches!(
                        ce_rec.status,
                        MemoryStatus::Refuted | MemoryStatus::Unconfirmed
                    ) {
                        return Err(MemoryError::CounterexamplePresent);
                    }
                } else if blocks.blocked_revisions.contains(&ce_ref) {
                    return Err(MemoryError::CounterexampleCoverageIncomplete);
                } else {
                    return Err(MemoryError::CounterexamplePresent);
                }
            }

            // Any trustworthy counterexample under the same preconditions blocks promotion.
            // If any observation key in a counterexample round is quarantined or blocked, fail
            // closed rather than silently skipping it.
            for r in &rounds {
                if r.origin == ProvenanceOrigin::DirectMeasurement
                    && r.preconditions_tag == expected_preconditions
                    && r.target == cur.scope.target
                    && (r.counterexample_present
                        || (r.action_verified
                            && !r.matches_prediction
                            && r.prediction_tag == expected_prediction))
                {
                    let round_lineage: BTreeSet<LineageKey> = r
                        .obs_keys
                        .iter()
                        .copied()
                        .map(LineageKey::from_obs_key_ord)
                        .collect();
                    let any_quarantined = r.obs_keys.iter().any(|k| quarantined_keys.contains(k));
                    let any_blocked = !round_lineage.is_empty()
                        && (max_tombstone_seq(blocks, &cur.scope, &round_lineage).is_some()
                            || max_revocation_seq(blocks, &cur.scope, &round_lineage).is_some());
                    if any_quarantined || any_blocked {
                        return Err(MemoryError::CounterexampleCoverageIncomplete);
                    }
                    return Err(MemoryError::CounterexamplePresent);
                }
            }

            let mut candidates: Vec<QualifiedRound> = Vec::new();
            for r in &rounds {
                let Some(fd) = r.fault_domain else {
                    continue;
                };
                if r.origin != ProvenanceOrigin::DirectMeasurement
                    || r.derived_from_prior_round
                    || !r.action_verified
                    || !r.matches_prediction
                    || r.counterexample_present
                    || r.preconditions_tag != expected_preconditions
                    || r.prediction_tag != expected_prediction
                    || r.target != cur.scope.target
                    || r.prediction_registered_at.boot_id != r.verified_at.boot_id
                    || r.prediction_registered_at.ms > r.verified_at.ms
                    || r.verified_at.boot_id != current_now.boot_id
                    || r.verified_at.ms > current_now.ms
                    || r.obs_keys.is_empty()
                    || r.cause_ids.is_empty()
                {
                    continue;
                }
                let round_lineage: BTreeSet<LineageKey> = r
                    .obs_keys
                    .iter()
                    .copied()
                    .map(LineageKey::from_obs_key_ord)
                    .collect();
                if r.obs_keys.iter().any(|k| quarantined_keys.contains(k))
                    || max_tombstone_seq(blocks, &cur.scope, &round_lineage).is_some()
                    || max_revocation_seq(blocks, &cur.scope, &round_lineage).is_some()
                {
                    continue;
                }
                let mut eff_causes = r.cause_ids.clone();
                eff_causes.extend(r.obs_keys.iter().map(|k| k.cause_id));
                let sensor_ids: BTreeSet<(u64, u64)> = r
                    .obs_keys
                    .iter()
                    .map(|k| (k.source_id, k.observation_id))
                    .collect();
                candidates.push(QualifiedRound {
                    round_id: r.round_id,
                    fault_domain: fd,
                    sensor_ids,
                    obs_keys: r.obs_keys.clone(),
                    eff_causes,
                    round_lineage,
                });
            }

            candidates.sort_by(|a, b| {
                (
                    a.round_id,
                    a.fault_domain,
                    &a.obs_keys,
                    &a.eff_causes,
                    &a.sensor_ids,
                )
                    .cmp(&(
                        b.round_id,
                        b.fault_domain,
                        &b.obs_keys,
                        &b.eff_causes,
                        &b.sensor_ids,
                    ))
            });
            let picked = select_max_independent_rounds(&candidates);
            let qualified = picked.len();
            if qualified < 2 {
                return Err(MemoryError::InsufficientIndependentRounds {
                    found: qualified,
                    required: 2,
                });
            }

            let mut evidence_lineage = cur_lineage;
            evidence_lineage.extend(ancestor_lineage);
            for idx in picked {
                evidence_lineage.extend(candidates[idx].round_lineage.iter().copied());
            }

            let mut record = cur.clone();
            record.memory_id = new_ref.memory_id;
            record.revision = new_ref.revision;
            record.status = MemoryStatus::Generalized;
            record.lineage = evidence_lineage;
            record.is_untrusted_data = true;
            record.forgotten = false;
            record.relations.push(Relation {
                kind: RelationKind::Supersedes,
                target: from_ref,
            });
            if let Some(existing) = store.get(&new_ref) {
                check_store_entry_ref(new_ref, existing)?;
                if existing != &record {
                    return Err(MemoryError::NonIncreasingRevision);
                }
            }
            Ok(TransitionOutcome::Generalized {
                record,
                from_ref,
                independent_rounds: qualified,
                conditional_recommendation_only: true,
                block_seq_unchanged: true,
            })
        }
        (
            Some(cur),
            TransitionEvent::Refute {
                new_ref,
                counterexample_ref,
                same_preconditions,
                counterexample_trusted,
                verified_action_ids,
            },
        ) => {
            if !matches!(
                cur.status,
                MemoryStatus::Hypothesis | MemoryStatus::Generalized
            ) {
                return Err(MemoryError::InvalidStatusTransition);
            }
            if !same_preconditions {
                return Err(MemoryError::DifferentPreconditions);
            }
            if !counterexample_trusted {
                return Err(MemoryError::UntrustedCounterexample);
            }
            let from_ref = record_ref_of(cur);
            ensure_next_revision(from_ref, new_ref)?;
            validate_block_snapshot(blocks, None, Some(&cur.scope))?;
            let cur_lineage = effective_lineage(&cur.lineage, cur.obs_key);
            if max_tombstone_seq(blocks, &cur.scope, &cur_lineage).is_some() {
                return Err(MemoryError::DeletionTakesPrecedence);
            }
            if blocks.blocked_revisions.contains(&new_ref)
                || blocks.blocked_revisions.contains(&counterexample_ref)
            {
                return Err(MemoryError::RevisionBlocked);
            }
            if let Some(ce_rec) = store.get(&counterexample_ref) {
                check_store_entry_ref(counterexample_ref, ce_rec)?;
                let ce_lineage = effective_lineage(&ce_rec.lineage, ce_rec.obs_key);
                check_record_blocked(blocks, counterexample_ref, &ce_rec.scope, &ce_lineage)?;
                if matches!(
                    ce_rec.status,
                    MemoryStatus::Unconfirmed | MemoryStatus::Refuted
                ) {
                    return Err(MemoryError::UntrustedCounterexample);
                }
            }

            let mut record = cur.clone();
            record.memory_id = new_ref.memory_id;
            record.revision = new_ref.revision;
            record.status = MemoryStatus::Refuted;
            record.lineage = cur_lineage;
            record.is_untrusted_data = true;
            record.counterexample_refs.push(counterexample_ref);
            record.relations.push(Relation {
                kind: RelationKind::Contradicts,
                target: counterexample_ref,
            });
            record.relations.push(Relation {
                kind: RelationKind::Supersedes,
                target: from_ref,
            });
            if let Some(existing) = store.get(&new_ref) {
                check_store_entry_ref(new_ref, existing)?;
                if existing != &record {
                    return Err(MemoryError::NonIncreasingRevision);
                }
            }
            Ok(TransitionOutcome::Refuted {
                record,
                from_ref,
                counterexample_ref,
                preserved_verified_actions: verified_action_ids,
                must_start_new_hypothesis: true,
                block_seq_unchanged: true,
            })
        }
        (Some(cur), TransitionEvent::MarkUnconfirmed { new_ref, reason }) => {
            if !matches!(
                cur.status,
                MemoryStatus::Observed | MemoryStatus::Hypothesis | MemoryStatus::Generalized
            ) {
                return Err(MemoryError::InvalidStatusTransition);
            }
            validate_block_snapshot(blocks, None, Some(&cur.scope))?;
            let cur_lineage = effective_lineage(&cur.lineage, cur.obs_key);
            if max_tombstone_seq(blocks, &cur.scope, &cur_lineage).is_some() {
                return Err(MemoryError::DeletionTakesPrecedence);
            }
            let from_ref = record_ref_of(cur);
            ensure_next_revision(from_ref, new_ref)?;
            if blocks.blocked_revisions.contains(&new_ref) {
                return Err(MemoryError::RevisionBlocked);
            }

            let mut record = cur.clone();
            record.memory_id = new_ref.memory_id;
            record.revision = new_ref.revision;
            record.status = MemoryStatus::Unconfirmed;
            record.lineage = cur_lineage;
            record.is_untrusted_data = true;
            record.relations.push(Relation {
                kind: RelationKind::Supersedes,
                target: from_ref,
            });
            if let Some(existing) = store.get(&new_ref) {
                check_store_entry_ref(new_ref, existing)?;
                if existing != &record {
                    return Err(MemoryError::NonIncreasingRevision);
                }
            }
            Ok(TransitionOutcome::Unconfirmed {
                record,
                from_ref,
                reason,
                is_falsehood: false,
                block_seq_unchanged: true,
            })
        }
        (
            Some(cur),
            TransitionEvent::CorrectObserved {
                new_ref,
                authorized,
                original_rechecked,
                corrected_obs_key,
                corrected_observed_at,
                corrected_valid_until,
                corrected_summary,
            },
        ) => {
            if cur.status != MemoryStatus::Observed {
                return Err(MemoryError::InvalidStatusTransition);
            }
            if !authorized {
                return Err(MemoryError::UnauthorizedCorrection);
            }
            if !original_rechecked {
                return Err(MemoryError::OriginalRecheckRequired);
            }
            let from_ref = record_ref_of(cur);
            if new_ref.memory_id != from_ref.memory_id || new_ref.revision <= from_ref.revision {
                return Err(MemoryError::NonIncreasingRevision);
            }
            validate_block_snapshot(blocks, None, Some(&cur.scope))?;
            let cur_lineage = effective_lineage(&cur.lineage, cur.obs_key);
            if max_tombstone_seq(blocks, &cur.scope, &cur_lineage).is_some() {
                return Err(MemoryError::DeletionTakesPrecedence);
            }
            if blocks.blocked_revisions.contains(&new_ref) {
                return Err(MemoryError::RevisionBlocked);
            }
            let new_lineage = BTreeSet::from([LineageKey::from_obs_key_ord(corrected_obs_key)]);
            if max_tombstone_seq(blocks, &cur.scope, &new_lineage).is_some() {
                return Err(MemoryError::TombstoneBlocked);
            }
            if max_revocation_seq(blocks, &cur.scope, &new_lineage).is_some() {
                return Err(MemoryError::RevocationBlocked);
            }
            if now.is_none() {
                return Err(MemoryError::ClockInvalid);
            }
            if !is_fresh_at(
                corrected_observed_at,
                corrected_valid_until,
                cur.scope.target,
                cur.scope.target,
                now,
            ) {
                return Err(MemoryError::StaleObservation);
            }

            let scan = collect_affected_dependents(from_ref, store, reverse_index);
            let mut new_record = cur.clone();
            new_record.memory_id = new_ref.memory_id;
            new_record.revision = new_ref.revision;
            new_record.status = MemoryStatus::Observed;
            new_record.obs_key = corrected_obs_key;
            new_record.observed_at = corrected_observed_at;
            new_record.valid_until = corrected_valid_until;
            new_record.summary = corrected_summary;
            new_record.lineage = new_lineage;
            new_record.is_untrusted_data = true;
            new_record.forgotten = false;
            new_record.derived_inputs.clear();
            new_record.evidence_refs.clear();
            new_record.relations = vec![Relation {
                kind: RelationKind::Supersedes,
                target: from_ref,
            }];
            if let Some(existing) = store.get(&new_ref) {
                check_store_entry_ref(new_ref, existing)?;
                if existing != &new_record {
                    return Err(MemoryError::NonIncreasingRevision);
                }
            }

            Ok(TransitionOutcome::Corrected {
                new_record,
                superseded_ref: from_ref,
                dependent_rereviews: scan.dependents,
                missing_index_edges: scan.missing_index_edges,
                block_seq_unchanged: true,
            })
        }
        _ => Err(MemoryError::InvalidStatusTransition),
    }
}

/// Mark records with `importance < min_importance` forgotten without claiming deletion.
pub fn forget_low_importance(records: &mut [MemoryRecord], min_importance: u8) -> ForgetOutcome {
    let mut forgotten_refs = BTreeSet::new();
    for record in records {
        if record.importance < min_importance {
            record.forgotten = true;
            forgotten_refs.insert(RecordRef {
                memory_id: record.memory_id,
                revision: record.revision,
            });
        }
    }
    ForgetOutcome {
        forgotten_refs,
        deletion_complete: false,
    }
}

/// Reject reconstructing any record or derivative matching tombstones or revocations (`M11`, `M12`).
pub fn attempt_ledger_reconstruction(
    candidate: &MemoryRecord,
    blocks: &BlockSnapshot,
) -> Result<(), MemoryError> {
    if candidate.schema_version != MEMORY_SCHEMA_VERSION {
        return Err(MemoryError::UnsupportedSchema);
    }
    if candidate.lineage.is_empty() {
        return Err(MemoryError::IncompleteLineage);
    }
    if candidate.scope.use_modes.is_empty() {
        return Err(MemoryError::EmptyScope);
    }
    if candidate
        .task_chain
        .as_ref()
        .is_some_and(|chain| !chain.is_valid())
    {
        return Err(MemoryError::InvalidTaskChain);
    }
    validate_block_snapshot(blocks, None, Some(&candidate.scope))?;
    let rec_ref = RecordRef {
        memory_id: candidate.memory_id,
        revision: candidate.revision,
    };
    let eff_lineage = effective_lineage(&candidate.lineage, candidate.obs_key);
    check_record_blocked(blocks, rec_ref, &candidate.scope, &eff_lineage)?;
    if matches!(
        candidate.status,
        MemoryStatus::Refuted | MemoryStatus::Unconfirmed
    ) {
        return Err(MemoryError::UnusableParentStatus);
    }
    Ok(())
}

/// Rebuild an index view strictly excluding tombstoned, revoked, blocked, mixed-derivative,
/// cyclic, duplicate-conflicting, out-of-scope, or stale records (`M11`, `M12`).
pub fn rebuild_index_from_records(
    records: &[MemoryRecord],
    blocks: &BlockSnapshot,
    request_scope: &MemoryScope,
    now: Option<Instant>,
) -> Result<IndexRebuildOutcome, MemoryError> {
    validate_block_snapshot(blocks, None, Some(request_scope))?;
    if now.is_none() {
        return Err(MemoryError::ClockInvalid);
    }

    let mut seen_refs: BTreeMap<RecordRef, &MemoryRecord> = BTreeMap::new();
    let mut excluded_refs: BTreeSet<RecordRef> = BTreeSet::new();
    let mut eligible_map: BTreeMap<RecordRef, &MemoryRecord> = BTreeMap::new();

    for record in records {
        let rec_ref = record_ref_of(record);
        if let Some(prev) = seen_refs.get(&rec_ref) {
            if *prev != record {
                excluded_refs.insert(rec_ref);
            }
        } else {
            seen_refs.insert(rec_ref, record);
        }

        let Some(common_scope) = record.scope.intersect(request_scope) else {
            excluded_refs.insert(rec_ref);
            continue;
        };
        let eff_lineage = effective_lineage(&record.lineage, record.obs_key);
        if record.schema_version != MEMORY_SCHEMA_VERSION
            || record.lineage.is_empty()
            || record.scope.use_modes.is_empty()
            || record
                .task_chain
                .as_ref()
                .is_some_and(|chain| !chain.is_valid())
            || matches!(
                record.status,
                MemoryStatus::Unconfirmed | MemoryStatus::Refuted
            )
            || !is_fresh_at(
                record.observed_at,
                record.valid_until,
                record.scope.target,
                request_scope.target,
                now,
            )
            || check_record_blocked(blocks, rec_ref, &common_scope, &eff_lineage).is_err()
        {
            excluded_refs.insert(rec_ref);
            continue;
        }
        eligible_map.insert(rec_ref, record);
    }

    for r in &excluded_refs {
        eligible_map.remove(r);
    }

    // Kahn's topological peeling excludes missing parents, mixed derivatives, cycles,
    // self-loops, disjoint parent scopes, scope escalation, and ancestor-lineage blocks.
    retain_grounded_graph(&mut eligible_map, blocks, Some(request_scope));

    Ok(IndexRebuildOutcome {
        retained: eligible_map.into_keys().collect(),
        tombstones_preserved: blocks.tombstones.len(),
        deletion_complete: false,
    })
}

/// Deterministically estimate token cost for a memory record when no override is supplied.
pub fn default_token_cost(record: &MemoryRecord) -> u64 {
    let summary_len = u64::try_from(record.summary.len()).unwrap_or(u64::MAX);
    let cond_len = record.conditions.iter().fold(0u64, |acc, c| {
        acc.saturating_add(u64::try_from(c.len()).unwrap_or(u64::MAX))
    });
    summary_len.saturating_add(cond_len).max(1)
}

/// Pre-filter records before lookup/ranking/counting and build a token-budgeted context
/// bundle with mandatory constraints and counterexamples preserved (`M07`, `C11`).
pub fn search_and_build_context(
    records: &[MemoryRecord],
    request: &ContextRequest,
) -> Result<ContextBundle, ContextError> {
    let query_scope = MemoryScope {
        purpose_id: request.purpose_id,
        target: request.target,
        subject_id: request.subject_id,
        use_modes: BTreeSet::from([request.use_mode]),
        policy_version: request.policy_version,
    };
    let verified_seq =
        validate_block_snapshot(&request.blocks, request.bound_block_seq, Some(&query_scope))
            .map_err(ContextError::BlockInvalid)?;
    let available_input_tokens = request
        .max_input_tokens
        .checked_sub(request.output_tokens)
        .ok_or(ContextError::TokenBudgetInvalid)?;
    if request.now.is_none() {
        return Err(ContextError::ClockInvalid);
    }
    if request
        .mandatory_constraints
        .iter()
        .chain(request.success_criteria.iter())
        .chain(request.drop_criteria.iter())
        .any(|c| c.trust != DataTrust::PolicyControlled)
    {
        return Err(ContextError::BlockInvalid(MemoryError::UnauthorizedSource));
    }

    // Pre-filter strictly BEFORE ranking, counting, or building any diagnostics.
    // Locally eligible Generalized records stay in `eligible_map` until after duplicate-ref
    // removal and Kahn's cycle/parent/common-scope peeling so excluded mixed/cyclic
    // derivatives never leak via `generalization_suppressed`.
    let mut seen_refs: BTreeMap<RecordRef, &MemoryRecord> = BTreeMap::new();
    let mut excluded_refs: BTreeSet<RecordRef> = BTreeSet::new();
    let mut eligible_map: BTreeMap<RecordRef, &MemoryRecord> = BTreeMap::new();
    let mut forgotten_pool: BTreeMap<RecordRef, &MemoryRecord> = BTreeMap::new();

    for record in records {
        let rec_ref = record_ref_of(record);
        if let Some(prev) = seen_refs.get(&rec_ref) {
            if *prev != record {
                excluded_refs.insert(rec_ref);
            }
        } else {
            seen_refs.insert(rec_ref, record);
        }

        let eff_lineage = effective_lineage(&record.lineage, record.obs_key);
        if record.schema_version != MEMORY_SCHEMA_VERSION
            || record.lineage.is_empty()
            || record.scope.use_modes.is_empty()
            || record
                .task_chain
                .as_ref()
                .is_some_and(|chain| !chain.is_valid())
            || !record.scope.permits(
                request.purpose_id,
                request.subject_id,
                request.target,
                request.use_mode,
                request.policy_version,
            )
            || !is_fresh_at(
                record.observed_at,
                record.valid_until,
                record.scope.target,
                request.target,
                request.now,
            )
            || matches!(
                record.status,
                MemoryStatus::Unconfirmed | MemoryStatus::Refuted
            )
            || check_record_blocked(&request.blocks, rec_ref, &query_scope, &eff_lineage).is_err()
        {
            excluded_refs.insert(rec_ref);
            continue;
        }
        if record.kind == MemoryKind::Procedural
            && (record.capability_version.is_none()
                || record.capability_version != request.expected_capability_version)
        {
            excluded_refs.insert(rec_ref);
            continue;
        }
        if record.forgotten && !request.include_forgotten {
            if record.status != MemoryStatus::Generalized
                || request.counterexample_coverage_complete
            {
                forgotten_pool.insert(rec_ref, record);
            }
            continue;
        }
        eligible_map.insert(rec_ref, record);
    }

    for r in &excluded_refs {
        eligible_map.remove(r);
        forgotten_pool.remove(r);
    }

    // Remove missing parents, mixed derivatives, cycles, self-loops, disjoint parent
    // scopes, scope escalation, and ancestor-lineage blocks FIRST.
    retain_grounded_graph(&mut eligible_map, &request.blocks, Some(&query_scope));

    let mut generalization_suppressed = false;
    if !request.counterexample_coverage_complete {
        let gen_refs: Vec<RecordRef> = eligible_map
            .iter()
            .filter(|(_, record)| record.status == MemoryStatus::Generalized)
            .map(|(&r, _)| r)
            .collect();
        if !gen_refs.is_empty() {
            generalization_suppressed = true;
            for r in gen_refs {
                eligible_map.remove(&r);
            }
            retain_grounded_graph(&mut eligible_map, &request.blocks, Some(&query_scope));
        }
    }

    // Build grounded subset of forgotten records (only usable if referenced as counterexamples).
    let mut grounded_forgotten: BTreeMap<RecordRef, &MemoryRecord> = forgotten_pool;
    loop {
        let mut union_map = eligible_map.clone();
        for (&r, &rec) in &grounded_forgotten {
            union_map.entry(r).or_insert(rec);
        }
        let grounded_union =
            compute_grounded_graph(&union_map, &request.blocks, Some(&query_scope));
        let prev_elig_len = eligible_map.len();
        let prev_forg_len = grounded_forgotten.len();
        grounded_forgotten.retain(|r, _| grounded_union.contains_key(r));

        let gen_missing_ce: Vec<RecordRef> = eligible_map
            .iter()
            .filter(|(_, record)| {
                record.status == MemoryStatus::Generalized
                    && linked_counterexamples(record).iter().any(|ce| {
                        !eligible_map.contains_key(ce) && !grounded_forgotten.contains_key(ce)
                    })
            })
            .map(|(&r, _)| r)
            .collect();
        if !gen_missing_ce.is_empty() {
            generalization_suppressed = true;
            for r in gen_missing_ce {
                eligible_map.remove(&r);
            }
            retain_grounded_graph(&mut eligible_map, &request.blocks, Some(&query_scope));
        }

        let forg_gen_missing_ce: Vec<RecordRef> = grounded_forgotten
            .iter()
            .filter(|(_, record)| {
                record.status == MemoryStatus::Generalized
                    && linked_counterexamples(record).iter().any(|ce| {
                        !eligible_map.contains_key(ce) && !grounded_forgotten.contains_key(ce)
                    })
            })
            .map(|(&r, _)| r)
            .collect();
        for r in forg_gen_missing_ce {
            grounded_forgotten.remove(&r);
        }

        if eligible_map.len() == prev_elig_len && grounded_forgotten.len() == prev_forg_len {
            break;
        }
    }

    // Collect authorized counterexamples linked from surviving eligible records, rescuing
    // authorized, fresh, unblocked, grounded `forgotten` counterexamples (and their forgotten
    // ancestors) so linked counterexamples are never silently dropped.
    let mut counterexample_refs: BTreeSet<RecordRef> = BTreeSet::new();
    let mut mandatory_rescued_refs: BTreeSet<RecordRef> = BTreeSet::new();
    let mut scan_queue: Vec<RecordRef> = eligible_map.keys().copied().collect();
    let mut scanned: BTreeSet<RecordRef> = BTreeSet::new();

    while let Some(rec_ref) = scan_queue.pop() {
        if !scanned.insert(rec_ref) {
            continue;
        }
        let Some(&record) = eligible_map.get(&rec_ref) else {
            continue;
        };
        for ce_ref in linked_counterexamples(record) {
            if eligible_map.contains_key(&ce_ref) {
                counterexample_refs.insert(ce_ref);
                continue;
            }
            if grounded_forgotten.contains_key(&ce_ref) {
                counterexample_refs.insert(ce_ref);
                let mut pull_stack = vec![ce_ref];
                while let Some(pull_ref) = pull_stack.pop() {
                    if eligible_map.contains_key(&pull_ref) {
                        continue;
                    }
                    if let Some(pulled_rec) = grounded_forgotten.remove(&pull_ref) {
                        for p in direct_parents(pulled_rec) {
                            if !eligible_map.contains_key(&p) {
                                pull_stack.push(p);
                            }
                        }
                        mandatory_rescued_refs.insert(pull_ref);
                        eligible_map.insert(pull_ref, pulled_rec);
                        scan_queue.push(pull_ref);
                    }
                }
            }
        }
    }

    // Final grounded graph (including rescued counterexamples and their ancestors).
    let eligible_graph =
        retain_grounded_graph(&mut eligible_map, &request.blocks, Some(&query_scope));

    // All mandatory_refs must survive filtering, suppression, grounding, and rescue.
    if !request
        .mandatory_refs
        .iter()
        .all(|r| eligible_map.contains_key(r))
    {
        return Err(ContextError::MissingMandatoryEvidence);
    }

    // Deterministic ranking over ONLY the authorized eligible slice.
    let mut eligible: Vec<&MemoryRecord> = eligible_map.into_values().collect();
    eligible.sort_by_key(|rec| record_rank_key(rec));
    let considered_count = eligible.len();

    let mut mandatory_set: BTreeSet<RecordRef> = BTreeSet::new();
    for rec in &eligible {
        let rec_ref = record_ref_of(rec);
        if request.mandatory_refs.contains(&rec_ref)
            || counterexample_refs.contains(&rec_ref)
            || mandatory_rescued_refs.contains(&rec_ref)
        {
            mandatory_set.insert(rec_ref);
        }
    }
    if let Some(latest_obs) = eligible
        .iter()
        .filter(|rec| {
            rec.status == MemoryStatus::Observed && (!rec.forgotten || request.include_forgotten)
        })
        .max_by_key(|rec| {
            (
                rec.observed_at,
                rec.recorded_at,
                rec.memory_id,
                rec.revision,
            )
        })
    {
        mandatory_set.insert(record_ref_of(latest_obs));
    }

    let cost_of = |rec: &MemoryRecord| -> u64 {
        let rec_ref = record_ref_of(rec);
        request
            .token_cost_overrides
            .get(&rec_ref)
            .copied()
            .unwrap_or_else(|| default_token_cost(rec))
    };

    let mandatory_policy_tokens = request
        .mandatory_header_tokens
        .checked_add(sum_constraint_tokens(&request.mandatory_constraints).ok_or(
            ContextError::MandatoryOverflow {
                required_tokens: u64::MAX,
                available_tokens: available_input_tokens,
            },
        )?)
        .and_then(|t| t.checked_add(sum_constraint_tokens(&request.success_criteria)?))
        .and_then(|t| t.checked_add(sum_constraint_tokens(&request.drop_criteria)?))
        .ok_or(ContextError::MandatoryOverflow {
            required_tokens: u64::MAX,
            available_tokens: available_input_tokens,
        })?;

    let mut used_tokens = mandatory_policy_tokens;
    let mut mandatory_items = Vec::new();
    let mut optional_candidates = Vec::new();

    for rec in eligible {
        let rec_ref = record_ref_of(rec);
        let token_cost = cost_of(rec);
        let is_mandatory = mandatory_set.contains(&rec_ref);
        let item = ContextItem {
            record_ref: rec_ref,
            status: rec.status,
            kind: rec.kind,
            summary: rec.summary.clone(),
            conditions: rec.conditions.clone(),
            token_cost,
            mandatory: is_mandatory,
            is_counterexample: counterexample_refs.contains(&rec_ref),
            trust: DataTrust::UntrustedData,
        };
        if is_mandatory {
            used_tokens =
                used_tokens
                    .checked_add(token_cost)
                    .ok_or(ContextError::MandatoryOverflow {
                        required_tokens: u64::MAX,
                        available_tokens: available_input_tokens,
                    })?;
            mandatory_items.push((item, effective_lineage(&rec.lineage, rec.obs_key)));
        } else {
            optional_candidates.push((item, effective_lineage(&rec.lineage, rec.obs_key)));
        }
    }

    if used_tokens > available_input_tokens {
        return Err(ContextError::MandatoryOverflow {
            required_tokens: used_tokens,
            available_tokens: available_input_tokens,
        });
    }

    let mut items = Vec::with_capacity(mandatory_items.len() + optional_candidates.len());
    let mut bound_revisions = BTreeSet::new();
    let mut bound_lineage = BTreeSet::new();
    let bind_item = |rec_ref: RecordRef,
                     fallback_lineage: BTreeSet<LineageKey>,
                     bound_revisions: &mut BTreeSet<RecordRef>,
                     bound_lineage: &mut BTreeSet<LineageKey>| {
        bound_revisions.insert(rec_ref);
        if let Some(info) = eligible_graph.get(&rec_ref) {
            bound_revisions.extend(info.anc_refs.iter().copied());
            bound_lineage.extend(info.eff_lineage.iter().copied());
        } else {
            bound_lineage.extend(fallback_lineage);
        }
    };
    for (item, lineage) in mandatory_items {
        bind_item(
            item.record_ref,
            lineage,
            &mut bound_revisions,
            &mut bound_lineage,
        );
        items.push(item);
    }

    let mut omitted_optional_count = 0usize;
    for (item, lineage) in optional_candidates {
        match used_tokens.checked_add(item.token_cost) {
            Some(next) if next <= available_input_tokens => {
                used_tokens = next;
                bind_item(
                    item.record_ref,
                    lineage,
                    &mut bound_revisions,
                    &mut bound_lineage,
                );
                items.push(item);
            }
            _ => {
                omitted_optional_count += 1;
            }
        }
    }

    let included_refs: BTreeSet<RecordRef> = items.iter().map(|i| i.record_ref).collect();
    if !request
        .mandatory_refs
        .iter()
        .all(|r| included_refs.contains(r))
    {
        return Err(ContextError::MissingMandatoryEvidence);
    }

    let lineage_binding = if bound_revisions.is_empty() {
        LineageBinding::EmptyScoped {
            scope: query_scope,
            block_seq: verified_seq,
        }
    } else {
        LineageBinding::Bound {
            revisions: bound_revisions,
            full_lineage: bound_lineage,
            scope: query_scope,
            block_seq: verified_seq,
        }
    };

    Ok(ContextBundle {
        purpose_id: request.purpose_id,
        mandatory_constraints: request.mandatory_constraints.clone(),
        success_criteria: request.success_criteria.clone(),
        drop_criteria: request.drop_criteria.clone(),
        items,
        used_tokens,
        available_input_tokens,
        considered_count,
        omitted_optional_count,
        generalization_suppressed,
        lineage_binding,
    })
}

/// Verify whether interrupted consolidation may resume from `durable` checkpoint (`M14`).
pub fn can_resume_consolidation(
    durable: &ConsolidationCheckpoint,
    current_revisions: &BTreeSet<RecordRef>,
    current_policy_version: PolicyVersion,
    blocks: &BlockSnapshot,
) -> Result<BlockSeq, MemoryError> {
    if durable.scope.use_modes.is_empty() {
        return Err(MemoryError::EmptyScope);
    }
    if !durable.input_revisions.is_empty() && durable.full_lineage.is_empty() {
        return Err(MemoryError::IncompleteLineage);
    }
    let latest = validate_block_snapshot(blocks, Some(durable.block_seq), Some(&durable.scope))?;
    if durable.policy_version != current_policy_version
        || durable.scope.policy_version != current_policy_version
    {
        return Err(MemoryError::PolicyVersionMismatch);
    }
    if durable.input_revisions != *current_revisions {
        return Err(MemoryError::CheckpointStale);
    }
    if durable
        .input_revisions
        .iter()
        .any(|r| blocks.blocked_revisions.contains(r))
    {
        return Err(MemoryError::RevisionBlocked);
    }
    if max_tombstone_seq(blocks, &durable.scope, &durable.full_lineage).is_some() {
        return Err(MemoryError::TombstoneBlocked);
    }
    if max_revocation_seq(blocks, &durable.scope, &durable.full_lineage).is_some() {
        return Err(MemoryError::RevocationBlocked);
    }
    Ok(latest)
}

/// Evaluate boundary serialization under `BlockFirst` or `UseFirst` across all five
/// operation boundaries (`M07`, `M14`, `C09`, `C11`, `X04`, `X05`).
pub fn evaluate_boundary(input: &BoundaryInput) -> BoundaryOutcome {
    match (input.bound_revision, input.supplied_revision) {
        (Some(bound), Some(supplied)) => {
            if let Err(MemoryError::RevisionSubstitution { expected, actual }) =
                check_revision_binding(bound, supplied)
            {
                return BoundaryOutcome::RevisionMismatch { expected, actual };
            }
        }
        (Some(_), None) | (None, Some(_)) => {
            return BoundaryOutcome::Blocked {
                reason: MemoryError::IncompleteLineage,
            };
        }
        (None, None) => {}
    }

    let (revisions, full_lineage, bound_scope, bound_seq_opt) = match &input.binding {
        LineageBinding::Empty => (None, None, None, None),
        LineageBinding::EmptyScoped { scope, block_seq } => {
            if scope.use_modes.is_empty() {
                return BoundaryOutcome::Blocked {
                    reason: MemoryError::IncompleteLineage,
                };
            }
            (None, None, Some(scope), Some(*block_seq))
        }
        LineageBinding::Missing => {
            return BoundaryOutcome::Blocked {
                reason: MemoryError::IncompleteLineage,
            };
        }
        LineageBinding::Bound {
            revisions,
            full_lineage,
            scope,
            block_seq,
        } => {
            if revisions.is_empty() || full_lineage.is_empty() || scope.use_modes.is_empty() {
                return BoundaryOutcome::Blocked {
                    reason: MemoryError::IncompleteLineage,
                };
            }
            (
                Some(revisions),
                Some(full_lineage),
                Some(scope),
                Some(*block_seq),
            )
        }
    };

    let empty_lineage = BTreeSet::new();
    let empty_revs = BTreeSet::new();

    let (latest_opt, block_reason) = match validate_block_snapshot(&input.blocks, None, bound_scope)
    {
        Ok(latest) => {
            let reason = if let Some(bound_seq) = bound_seq_opt
                && bound_seq > latest
            {
                Some(MemoryError::BlockSeqRegressed)
            } else if let (Some(scope), Some(lin)) = (bound_scope, full_lineage)
                && max_tombstone_seq(&input.blocks, scope, lin).is_some()
            {
                Some(MemoryError::TombstoneBlocked)
            } else if let Some(scope) = bound_scope
                && max_revocation_seq(&input.blocks, scope, full_lineage.unwrap_or(&empty_lineage))
                    .is_some()
            {
                Some(MemoryError::RevocationBlocked)
            } else if let Some(revs) = revisions
                && revs
                    .iter()
                    .any(|r| input.blocks.blocked_revisions.contains(r))
            {
                Some(MemoryError::RevisionBlocked)
            } else if let Some(bound_seq) = bound_seq_opt
                && bound_seq < latest
            {
                Some(MemoryError::BlockSeqStale {
                    bound: bound_seq,
                    latest,
                })
            } else {
                None
            };
            (Some(latest), reason)
        }
        Err(reason) => (None, Some(reason)),
    };

    let Some(reason) = block_reason else {
        let Some(latest) = latest_opt else {
            return BoundaryOutcome::Blocked {
                reason: MemoryError::BlockSeqUnknown,
            };
        };
        if input.kind == BoundaryKind::ConsolidationPublish {
            match (&input.durable_cursor, &input.candidate_cursor) {
                (Some(_), None) | (None, Some(_)) => {
                    return BoundaryOutcome::DiscardedConsolidation {
                        preserved_cursor: input.durable_cursor.clone(),
                        reason: MemoryError::CheckpointStale,
                    };
                }
                (Some(durable), Some(candidate)) => {
                    if durable != candidate {
                        return BoundaryOutcome::DiscardedConsolidation {
                            preserved_cursor: input.durable_cursor.clone(),
                            reason: MemoryError::CheckpointStale,
                        };
                    }
                    if let Err(reason) = can_resume_consolidation(
                        durable,
                        revisions.unwrap_or(&empty_revs),
                        bound_scope.map_or(durable.policy_version, |s| s.policy_version),
                        &input.blocks,
                    ) {
                        return BoundaryOutcome::DiscardedConsolidation {
                            preserved_cursor: input.durable_cursor.clone(),
                            reason,
                        };
                    }
                    if let (Some(scope), Some(bound_seq)) = (bound_scope, bound_seq_opt) {
                        if let Some(lin) = full_lineage {
                            if durable.scope != *scope
                                || durable.full_lineage != *lin
                                || durable.block_seq != bound_seq
                            {
                                return BoundaryOutcome::DiscardedConsolidation {
                                    preserved_cursor: input.durable_cursor.clone(),
                                    reason: MemoryError::CheckpointStale,
                                };
                            }
                        } else if !durable.input_revisions.is_empty()
                            || durable.scope != *scope
                            || durable.block_seq != bound_seq
                        {
                            return BoundaryOutcome::DiscardedConsolidation {
                                preserved_cursor: input.durable_cursor.clone(),
                                reason: MemoryError::CheckpointStale,
                            };
                        }
                    } else if !durable.input_revisions.is_empty() {
                        return BoundaryOutcome::DiscardedConsolidation {
                            preserved_cursor: input.durable_cursor.clone(),
                            reason: MemoryError::CheckpointStale,
                        };
                    }
                }
                (None, None) => {}
            }
        }
        return BoundaryOutcome::Proceed {
            verified_block_seq: latest,
        };
    };

    match (input.kind, input.order) {
        (BoundaryKind::ReadAdopt, SerializationOrder::BlockFirst) => {
            BoundaryOutcome::RejectedRead { reason }
        }
        (BoundaryKind::ReadAdopt, SerializationOrder::UseFirst) => {
            BoundaryOutcome::InvalidateAdoptedContext {
                forbid_subsequent_use: true,
                reason,
            }
        }
        (BoundaryKind::GoalCommit, SerializationOrder::BlockFirst) => {
            BoundaryOutcome::RejectedGoalCommit { reason }
        }
        (BoundaryKind::GoalCommit, SerializationOrder::UseFirst) => {
            let goal_terminal = matches!(
                input.goal_state,
                Some(GoalState::Satisfied | GoalState::Dropped)
            );
            BoundaryOutcome::GoalCommittedRereviewRequired {
                preserve_audit_history: true,
                rereview_requested: !goal_terminal,
                goal_terminal,
                reason,
            }
        }
        (BoundaryKind::ConsolidationPublish, SerializationOrder::BlockFirst) => {
            BoundaryOutcome::DiscardedConsolidation {
                preserved_cursor: input.durable_cursor.clone(),
                reason,
            }
        }
        (BoundaryKind::ConsolidationPublish, SerializationOrder::UseFirst) => {
            BoundaryOutcome::BlockPublishedConsolidation {
                preserved_cursor: input.durable_cursor.clone(),
                rereview_required: true,
                reason,
            }
        }
        (BoundaryKind::ActionStart, SerializationOrder::BlockFirst) => match input.action_state {
            Some(ActionState::Prepared) => BoundaryOutcome::CancelPrepared {
                action_transition: ActionState::Prepared.apply(ActionEvent::CancelledBeforeStart),
                reason,
            },
            Some(ActionState::Started | ActionState::Checking | ActionState::Review) => {
                BoundaryOutcome::QuarantineInFlight {
                    forbid_subsequent_effect: true,
                    requires_review: true,
                    assume_not_run: false,
                    reason,
                }
            }
            Some(
                ActionState::Verified
                | ActionState::NotRun
                | ActionState::Cancelled
                | ActionState::Absent,
            )
            | None => BoundaryOutcome::Blocked { reason },
        },
        (BoundaryKind::ActionStart, SerializationOrder::UseFirst)
        | (BoundaryKind::EffectStart, SerializationOrder::UseFirst) => {
            BoundaryOutcome::QuarantineInFlight {
                forbid_subsequent_effect: true,
                requires_review: true,
                assume_not_run: false,
                reason,
            }
        }
        (BoundaryKind::EffectStart, SerializationOrder::BlockFirst) => {
            BoundaryOutcome::RejectedEffectStart {
                requires_review_if_prior_effect: input.is_subsequent_effect,
                reason,
            }
        }
    }
}

/// Evaluate logical deletion against pending action recovery evidence (`M11`, `M13`).
pub fn evaluate_deletion_request(
    request: &DeletionRequest,
    pending_actions: &[PendingActionEvidence],
    store: &BTreeMap<RecordRef, MemoryRecord>,
    reverse_index: Option<&ReverseIndex>,
) -> DeletionOutcome {
    let mut conflicting_action_ids = BTreeSet::new();
    let mut preserve_keys = BTreeSet::new();
    let mut preserve_reservations = BTreeSet::new();

    for action in pending_actions {
        if is_unresolved_action(action.state)
            && action.required_lineage.contains(&request.lineage_key)
            && request.target_scope.matches(&action.scope)
        {
            conflicting_action_ids.insert(action.action_id);
            preserve_keys.insert(action.action_key);
            preserve_reservations.insert(action.reservation_id);
        }
    }

    if !conflicting_action_ids.is_empty() {
        return DeletionOutcome::ConflictHandoff {
            conflicting_action_ids,
            preserve_keys,
            preserve_reservations,
            quarantine_scope: request.target_scope,
            quarantine_lineage: request.lineage_key,
            deletion_complete: false,
            requires_human_handoff: true,
        };
    }

    let mut affected_derivations = BTreeSet::new();
    let mut missing_index_edges = BTreeSet::new();
    for (&rec_ref, record) in store {
        let eff_lineage = effective_lineage(&record.lineage, record.obs_key);
        if eff_lineage.contains(&request.lineage_key) && request.target_scope.matches(&record.scope)
        {
            affected_derivations.insert(rec_ref);
            let body_ref = record_ref_of(record);
            if body_ref != rec_ref {
                affected_derivations.insert(body_ref);
            }
            let scan = collect_affected_dependents(rec_ref, store, reverse_index);
            affected_derivations.extend(scan.dependents);
            missing_index_edges.extend(scan.missing_index_edges);
        }
    }

    let goal_rereviews = request
        .affected_goals
        .iter()
        .filter(|g| matches!(g.state, GoalStateKey::Active | GoalStateKey::Held))
        .map(|g| g.goal_id)
        .collect();

    DeletionOutcome::LogicalBlockProposed {
        tombstone: Tombstone {
            lineage_key: request.lineage_key,
            target_scope: request.target_scope,
            block_seq: request.proposed_block_seq,
        },
        affected_derivations,
        missing_index_edges: missing_index_edges.into_iter().collect(),
        goal_rereviews,
        deletion_complete: false,
    }
}

/// Plan goal re-review under evidence loss, partial effect, or independent natural
/// resolution (`M05`, `C09`, `X16`, `INV-08`).
pub fn plan_goal_rereview(
    input: &GoalRereviewInput,
    blocks: &BlockSnapshot,
    quarantined_keys: &BTreeSet<ObservationKeyOrd>,
) -> GoalRereviewPlan {
    if matches!(input.state, GoalState::Satisfied | GoalState::Dropped) {
        return GoalRereviewPlan::TerminalUnchanged {
            goal_id: input.goal_id,
            state: input.state,
            preserved_verified_actions: input.verified_action_ids.clone(),
        };
    }

    if input.pending_actions.contains(&ActionState::Review) {
        return GoalRereviewPlan::KeepReview {
            goal_id: input.goal_id,
            current_goal_state: input.state,
            preserved_verified_actions: input.verified_action_ids.clone(),
        };
    }

    if input.pending_actions.iter().any(|s| {
        matches!(
            s,
            ActionState::Prepared | ActionState::Started | ActionState::Checking
        )
    }) {
        let proposed_event = input
            .state
            .apply(GoalEvent::Blocked)
            .map(|_| GoalEvent::Blocked);
        return GoalRereviewPlan::HoldPendingReconciliation {
            goal_id: input.goal_id,
            proposed_event,
            preserved_verified_actions: input.verified_action_ids.clone(),
        };
    }

    if input.state == GoalState::Held
        && !input.p0_active
        && !input.caused_only_by_deletion_or_revocation
        && let Some(ev) = &input.independent_natural_resolution
    {
        let obs_key = ObservationKeyOrd::from(ev.observation.key);
        let obs_lineage = BTreeSet::from([LineageKey::from_obs_key_ord(obs_key)]);
        let scope_ok = ev.observation.target == Target::from(ev.scope.target)
            && ev.scope.use_modes.contains(&UseMode::Read)
            && validate_block_snapshot(blocks, None, Some(&ev.scope)).is_ok()
            && max_tombstone_seq(blocks, &ev.scope, &obs_lineage).is_none()
            && max_revocation_seq(blocks, &ev.scope, &obs_lineage).is_none();
        let fact_ok = !matches!(ev.observation.fact, Fact::ProtectedOriginalIntact(false));
        let evidence_valid = ev.origin == ProvenanceOrigin::DirectMeasurement
            && ev.no_change_needed
            && ev.protected_original_intact
            && fact_ok
            && !quarantined_keys.contains(&obs_key)
            && ev.observation.is_fresh(ev.expected_target, ev.now)
            && scope_ok;
        if evidence_valid {
            let event = GoalEvent::CloseHeld(HeldClosure::IndependentNaturalResolution);
            if let Some(change) = input.state.apply(event) {
                return GoalRereviewPlan::AtomicNaturalResolution {
                    goal_id: input.goal_id,
                    event,
                    change,
                    evidence_key: obs_key,
                    preserved_verified_actions: input.verified_action_ids.clone(),
                };
            }
        }
    }

    if input.evidence_lost
        || (input.state == GoalState::Held && input.caused_only_by_deletion_or_revocation)
    {
        let proposed_event = input
            .state
            .apply(GoalEvent::Blocked)
            .map(|_| GoalEvent::Blocked);
        return GoalRereviewPlan::HoldEvidenceLost {
            goal_id: input.goal_id,
            proposed_event,
            preserved_verified_actions: input.verified_action_ids.clone(),
        };
    }

    GoalRereviewPlan::NoChange {
        goal_id: input.goal_id,
        state: input.state,
        preserved_verified_actions: input.verified_action_ids.clone(),
    }
}
