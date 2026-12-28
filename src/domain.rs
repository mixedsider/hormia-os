//! Pure values and transitions for synthetic inputs.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Instant {
    pub boot_id: u64,
    pub ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub id: u64,
    pub generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObservationKey {
    pub source_id: u64,
    pub cause_id: u64,
    pub observation_id: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fact {
    FreeBytes(u64),
    ScheduledConsumption { at: Instant, bytes: u64 },
    ProtectedOriginalIntact(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Observation {
    pub key: ObservationKey,
    pub target: Target,
    pub observed_at: Instant,
    pub valid_until: Instant,
    pub fact: Fact,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Receipt {
    pub received_at: Instant,
    pub sequence: u64,
    pub collection_id: u64,
    pub delivery_id: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Delivery {
    pub body: Observation,
    pub receipt: Receipt,
}

impl Observation {
    /// Supply a trusted current sample, or None for an unknown or regressed clock.
    pub fn is_fresh(&self, expected: Target, now: Option<Instant>) -> bool {
        now.is_some_and(|t| {
            self.target == expected
                && self.observed_at.boot_id == t.boot_id
                && self.valid_until.boot_id == t.boot_id
                && (self.observed_at.ms..self.valid_until.ms).contains(&t.ms)
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoalState {
    Absent,
    Active,
    Held,
    Dropped,
    Satisfied,
}

/// Adjudicated facts only. Success requires verified change, independent pre-task
/// measurement and protected originals. Resolve pending effects before closure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoalEvent {
    NeedConfirmed,
    Blocked,
    HoldClearedAndNeedReconfirmed,
    ResolvedWithoutChange,
    VerifiedCriteriaMet,
    CloseHeld(HeldClosure),
}

/// All paths require no pending effects. Natural resolution requires inactive P0 and
/// fresh independent evidence without change. Success requires cleared holds and the
/// original success criteria. Human closure requires separately abandoning the goal
/// after reconciled partial cancellation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeldClosure {
    IndependentNaturalResolution,
    ReconciledVerifiedSuccess,
    SeparateHumanAbandonment,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoalChange {
    Direct(GoalState),
    AtomicViaActive { reason: HeldClosure, end: GoalState },
}

impl GoalState {
    pub fn apply(self, event: GoalEvent) -> Option<GoalChange> {
        use GoalChange::*;
        use GoalEvent::*;
        use GoalState::*;
        Some(match (self, event) {
            (Absent, NeedConfirmed) | (Held, HoldClearedAndNeedReconfirmed) => Direct(Active),
            (Active, Blocked) => Direct(Held),
            (Active, ResolvedWithoutChange) => Direct(Dropped),
            (Active, VerifiedCriteriaMet) => Direct(Satisfied),
            (Held, CloseHeld(reason)) => AtomicViaActive {
                reason,
                end: match reason {
                    HeldClosure::IndependentNaturalResolution
                    | HeldClosure::SeparateHumanAbandonment => Dropped,
                    HeldClosure::ReconciledVerifiedSuccess => Satisfied,
                },
            },
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionState {
    Absent,
    Prepared,
    Started,
    Checking,
    Verified,
    NotRun,
    Review,
    Cancelled,
}

/// Broker findings, never raw tool replies. Started proves neither execution nor non-
/// execution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionEvent {
    PreparationRecorded,
    FinalCheckPassed,
    CancelledBeforeStart,
    ReconciliationRequired,
    VerificationProven,
    NonExecutionProven,
    PartialEffect,
    UnknownEffect,
    SameKeyRetryQualified,
    RetryAbandoned,
    HumanAdjustmentRecorded,
    ReconciledHumanAbandonment,
}

impl ActionState {
    pub fn apply(self, event: ActionEvent) -> Option<Self> {
        use ActionEvent::*;
        use ActionState::*;
        Some(match (self, event) {
            (Absent, PreparationRecorded) | (NotRun, SameKeyRetryQualified) => Prepared,
            (Prepared, FinalCheckPassed) => Started,
            (Started, ReconciliationRequired) | (Review, HumanAdjustmentRecorded) => Checking,
            (Checking, VerificationProven) => Verified,
            (Checking, NonExecutionProven) => NotRun,
            (Checking, PartialEffect | UnknownEffect) => Review,
            (Prepared, CancelledBeforeStart)
            | (NotRun, RetryAbandoned)
            | (Review, ReconciledHumanAbandonment) => Cancelled,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Task {
    pub purpose_id: u64,
    pub goal_id: u64,
    pub task_id: u64,
}

/// Per-action progress within a task. No independent task lifecycle is specified.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskAction {
    pub task: Task,
    pub action_id: u64,
    pub state: ActionState,
}

impl TaskAction {
    pub fn apply(self, event: ActionEvent) -> Option<Self> {
        Some(Self {
            state: self.state.apply(event)?,
            ..self
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Denied,
    Budget,
    Stopped,
    Unavailable,
    Stale,
    KeyConflict,
    Partial,
    Unknown,
    ModelUnavailable,
}

impl Error {
    pub const fn code(self) -> &'static str {
        match self {
            Self::Invalid => "INVALID",
            Self::Denied => "DENIED",
            Self::Budget => "BUDGET",
            Self::Stopped => "STOPPED",
            Self::Unavailable => "UNAVAILABLE",
            Self::Stale => "STALE",
            Self::KeyConflict => "KEY_CONFLICT",
            Self::Partial => "PARTIAL",
            Self::Unknown => "UNKNOWN",
            Self::ModelUnavailable => "MODEL_UNAVAILABLE",
        }
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Budget {
    pub evaluations: u64,
    pub observations: u64,
    pub time_ms: u64,
    pub read_bytes: u64,
    pub write_bytes: u64,
    pub tokens: u64,
    pub cost_units: u64,
    pub retries: u64,
}

impl Budget {
    pub fn remaining(self, used: Self) -> Result<Self, Error> {
        self.combine(used, u64::checked_sub)
    }
    pub fn checked_add(self, other: Self) -> Result<Self, Error> {
        self.combine(other, u64::checked_add)
    }
    /// Subtract the still-protected emergency share from the remaining total.
    pub fn ordinary(self, protected: Self) -> Result<Self, Error> {
        self.remaining(protected)
    }
    fn combine(self, rhs: Self, op: fn(u64, u64) -> Option<u64>) -> Result<Self, Error> {
        Ok(Self {
            evaluations: op(self.evaluations, rhs.evaluations).ok_or(Error::Budget)?,
            observations: op(self.observations, rhs.observations).ok_or(Error::Budget)?,
            time_ms: op(self.time_ms, rhs.time_ms).ok_or(Error::Budget)?,
            read_bytes: op(self.read_bytes, rhs.read_bytes).ok_or(Error::Budget)?,
            write_bytes: op(self.write_bytes, rhs.write_bytes).ok_or(Error::Budget)?,
            tokens: op(self.tokens, rhs.tokens).ok_or(Error::Budget)?,
            cost_units: op(self.cost_units, rhs.cost_units).ok_or(Error::Budget)?,
            retries: op(self.retries, rhs.retries).ok_or(Error::Budget)?,
        })
    }
}

/// Expected inputs for a single operation. No permission is conveyed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    pub purpose_id: u64,
    pub evaluation_id: u64,
    pub target: Target,
    pub basis_version: u64,
    pub lineage: Vec<ObservationKey>,
    pub control_sequence: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadKind {
    FreeSpace,
    ConsumptionSchedule,
    ProtectedOriginal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadRequest {
    pub scope: Scope,
    pub kind: ReadKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InferenceInput {
    pub scope: Scope,
    pub candidate_id: u64,
    pub observations: Vec<Observation>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProposalKind {
    EnsureSpace,
    Observe,
    Sleep,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proposal {
    pub kind: ProposalKind,
    pub candidate_id: u64,
    pub observation_ids: Vec<u64>,
}

/// Move the item and generation identified by scope.target between volumes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionRequest {
    pub scope: Scope,
    pub goal_id: u64,
    pub task_id: u64,
    pub action_id: u64,
    pub key: u64,
    pub from: u64,
    pub to: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionOutcome {
    pub action_id: u64,
    pub state: ActionState,
    pub item: Target,
    pub processed_bytes: u64,
    pub evidence: Vec<ObservationKey>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GoalUpdate {
    pub scope: Scope,
    pub goal_id: u64,
    pub expected: GoalState,
    pub event: GoalEvent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlState {
    Running,
    Stopped,
    Unknown,
}

impl ControlState {
    /// Diagnostic only. A clear snapshot cannot grant permission for a later operation.
    pub fn blocker(self) -> Option<Error> {
        match self {
            Self::Running => None,
            Self::Stopped => Some(Error::Stopped),
            Self::Unknown => Some(Error::Unknown),
        }
    }
}

#[cfg(test)]
mod freshness {
    use super::*;
    fn at(ms: u64) -> Instant {
        Instant { boot_id: 1, ms }
    }
    const TARGET: Target = Target {
        id: 4,
        generation: 5,
    };
    fn sample() -> Observation {
        Observation {
            key: ObservationKey {
                source_id: 1,
                cause_id: 2,
                observation_id: 3,
            },
            target: TARGET,
            observed_at: at(10),
            valid_until: at(20),
            fact: Fact::FreeBytes(50),
        }
    }

    #[test]
    fn half_open_same_boot_only() {
        let obs = sample();
        for ms in [10, 19] {
            assert!(obs.is_fresh(TARGET, Some(at(ms))))
        }
        for ms in [9, 20, 21] {
            assert!(!obs.is_fresh(TARGET, Some(at(ms))))
        }
        assert!(!obs.is_fresh(TARGET, None));
        assert!(!obs.is_fresh(TARGET, Some(Instant { boot_id: 2, ms: 12 })));
        assert!(
            !Observation {
                valid_until: Instant { boot_id: 2, ms: 20 },
                ..obs
            }
            .is_fresh(TARGET, Some(at(12)))
        );
    }

    #[test]
    fn binds_both_target_and_generation() {
        let obs = sample();
        assert!(obs.is_fresh(TARGET, Some(at(12))));
        for target in [
            Target { id: 6, ..TARGET },
            Target {
                generation: 6,
                ..TARGET
            },
        ] {
            assert!(!obs.is_fresh(target, Some(at(12))))
        }
    }

    #[test]
    fn replay_changes_neither_key_nor_lifetime() {
        let delivery = |n| Delivery {
            body: sample(),
            receipt: Receipt {
                received_at: at(n),
                sequence: n,
                collection_id: n,
                delivery_id: n,
            },
        };
        let first = delivery(11);
        let replay = delivery(21);
        assert_ne!(first.receipt, replay.receipt);
        assert_eq!(first.body, replay.body);
        let key = first.body.key;
        assert_ne!(key, ObservationKey { cause_id: 9, ..key });
        assert_ne!(
            key,
            ObservationKey {
                source_id: 9,
                ..key
            }
        );
        assert_ne!(
            key,
            ObservationKey {
                observation_id: 9,
                ..key
            }
        );
        assert!(first.body.is_fresh(TARGET, Some(at(11))));
        assert!(!replay.body.is_fresh(TARGET, Some(at(21))));
    }
}

#[cfg(test)]
mod transitions {
    use super::*;
    use GoalEvent::*;
    use GoalState::*;
    #[test]
    fn goals_require_the_right_review() {
        assert_eq!(
            Absent.apply(NeedConfirmed),
            Some(GoalChange::Direct(Active))
        );
        assert_eq!(Active.apply(Blocked), Some(GoalChange::Direct(Held)));
        assert_eq!(
            Held.apply(HoldClearedAndNeedReconfirmed),
            Some(GoalChange::Direct(Active))
        );
        assert_eq!(
            Active.apply(ResolvedWithoutChange),
            Some(GoalChange::Direct(Dropped))
        );
        assert_eq!(
            Active.apply(VerifiedCriteriaMet),
            Some(GoalChange::Direct(Satisfied))
        );
        for state in [Absent, Held, Satisfied, Dropped] {
            for event in [ResolvedWithoutChange, VerifiedCriteriaMet, Blocked] {
                assert_eq!(state.apply(event), None)
            }
        }
        for state in [Held, Satisfied, Dropped] {
            assert_eq!(state.apply(NeedConfirmed), None)
        }
    }

    #[test]
    fn held_closure_is_one_change_with_both_steps() {
        for (reason, end) in [
            (HeldClosure::IndependentNaturalResolution, Dropped),
            (HeldClosure::ReconciledVerifiedSuccess, Satisfied),
            (HeldClosure::SeparateHumanAbandonment, Dropped),
        ] {
            assert_eq!(
                Held.apply(CloseHeld(reason)),
                Some(GoalChange::AtomicViaActive { reason, end })
            );
            for state in [Active, Absent, Satisfied, Dropped] {
                assert_eq!(state.apply(CloseHeld(reason)), None)
            }
        }
    }

    #[test]
    fn action_table_including_rejected_edges() {
        use ActionEvent::*;
        use ActionState::*;
        let edges = [
            (Absent, PreparationRecorded, Prepared),
            (Prepared, FinalCheckPassed, Started),
            (Prepared, CancelledBeforeStart, Cancelled),
            (Started, ReconciliationRequired, Checking),
            (Checking, VerificationProven, Verified),
            (Checking, NonExecutionProven, NotRun),
            (Checking, PartialEffect, Review),
            (Checking, UnknownEffect, Review),
            (NotRun, SameKeyRetryQualified, Prepared),
            (NotRun, RetryAbandoned, Cancelled),
            (Review, HumanAdjustmentRecorded, Checking),
            (Review, ReconciledHumanAbandonment, Cancelled),
        ];
        for state in [
            Absent, Prepared, Started, Checking, Verified, NotRun, Review, Cancelled,
        ] {
            for &(source, event, dest) in &edges {
                assert_eq!(
                    state.apply(event),
                    (state == source).then_some(dest),
                    "{state:?} {event:?}"
                )
            }
        }
    }

    #[test]
    fn task_preserves_lineage_through_action_progress() {
        let task = Task {
            purpose_id: 1,
            goal_id: 2,
            task_id: 3,
        };
        let linked = TaskAction {
            task,
            action_id: 4,
            state: ActionState::Absent,
        };
        let prepared = linked.apply(ActionEvent::PreparationRecorded).unwrap();
        assert_eq!(
            prepared,
            TaskAction {
                state: ActionState::Prepared,
                ..linked
            }
        );
        assert_eq!(prepared.apply(ActionEvent::VerificationProven), None);
    }
}

#[cfg(test)]
mod accounting {
    use super::*;
    fn all(n: u64) -> Budget {
        Budget {
            evaluations: n,
            observations: n,
            time_ms: n,
            read_bytes: n,
            write_bytes: n,
            tokens: n,
            cost_units: n,
            retries: n,
        }
    }

    #[test]
    fn exact_and_component_limits() {
        let limit = all(5);
        assert_eq!(limit.remaining(all(5)), Ok(all(0)));
        assert_eq!(all(2).checked_add(all(3)), Ok(limit));
        for one in [
            Budget {
                evaluations: 1,
                ..all(0)
            },
            Budget {
                observations: 1,
                ..all(0)
            },
            Budget {
                time_ms: 1,
                ..all(0)
            },
            Budget {
                read_bytes: 1,
                ..all(0)
            },
            Budget {
                write_bytes: 1,
                ..all(0)
            },
            Budget {
                tokens: 1,
                ..all(0)
            },
            Budget {
                cost_units: 1,
                ..all(0)
            },
            Budget {
                retries: 1,
                ..all(0)
            },
        ] {
            assert_eq!(all(0).checked_add(one), Ok(one));
            assert_eq!(all(0).remaining(one), Err(Error::Budget));
            assert_eq!(all(u64::MAX).checked_add(one), Err(Error::Budget));
        }
        assert_eq!(limit, all(5));
    }

    #[test]
    fn emergency_is_inside_total() {
        let total = all(5);
        let ordinary = total.ordinary(all(2)).unwrap();
        assert_eq!(ordinary, all(3));
        assert_eq!(ordinary.remaining(all(4)), Err(Error::Budget));
        assert_eq!(total.remaining(ordinary), Ok(all(2)));
        assert_eq!(total.ordinary(all(6)), Err(Error::Budget));
        assert_eq!(total.remaining(all(6)), Err(Error::Budget));
    }

    #[test]
    fn exact_error_codes() {
        use Error::*;
        assert_eq!(
            [
                Invalid,
                Denied,
                Budget,
                Stopped,
                Unavailable,
                Stale,
                KeyConflict,
                Partial,
                Unknown,
                ModelUnavailable
            ]
            .map(Error::code),
            [
                "INVALID",
                "DENIED",
                "BUDGET",
                "STOPPED",
                "UNAVAILABLE",
                "STALE",
                "KEY_CONFLICT",
                "PARTIAL",
                "UNKNOWN",
                "MODEL_UNAVAILABLE"
            ]
        );
    }
}
