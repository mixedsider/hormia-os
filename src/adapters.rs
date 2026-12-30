//! Values crossing the synthetic Phase 1 effect boundary. No host I/O.

pub mod phase2;

use crate::{
    cognition::{memory::ObservationInput, motivation::ProposalEnvelope},
    domain::{Budget, Instant, Target},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SyntheticItem {
    pub target: Target,
    pub bytes: u64,
    pub content_id: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MoveSpec {
    pub key: u64,
    pub evaluation_id: u64,
    pub item: SyntheticItem,
    pub from: u64,
    pub to: u64,
}

pub struct FinalCheck {
    pub now: Instant,
    pub samples: [ObservationInput; 3],
    pub schedule_complete: bool,
    pub change_permitted: bool,
    pub eligible_item: Option<SyntheticItem>,
}

/// Independent reads of the exact planned source, destination and protected set.
pub struct EffectCheck {
    pub observed_at: Instant,
    pub source: (u64, Option<SyntheticItem>),
    pub destination: (u64, Option<SyntheticItem>),
    pub copy_committed_at: Option<Instant>,
    pub removal_committed_at: Option<Instant>,
    pub protected_unchanged: bool,
    pub non_execution_proven: bool,
    pub measured_usage: Option<Budget>,
}

#[derive(Clone, Copy)]
pub struct ModelCheck {
    pub evaluation_id: u64,
    pub now: Instant,
    pub max_ms: u64,
    pub max_tokens: u64,
    pub max_observations: usize,
}

pub struct ModelReply {
    pub finished_at: Instant,
    pub tokens: u64,
    pub envelope: ProposalEnvelope,
}

pub struct RemovalCheck {
    pub copies: EffectCheck,
    pub current: FinalCheck,
}

#[derive(Clone, Copy)]
pub struct SyntheticIntervention {
    pub fixture_id: u64,
    pub human_ms: u64,
    pub alerts: u64,
    pub cost_units: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyntheticComparison {
    PreferCycle,
    PreferSimpleRule,
    NoSuccessfulTrial,
}

use crate::cognition::motivation as drive;
use crate::domain::Error;
use std::collections::BTreeMap;

pub struct ProbeUsage {
    pub discovered: Option<drive::OutcomeKey>,
    pub measured: Budget,
    pub unknown: Budget,
}

/// Synthetic broker ledger for discovery before an outcome key is known.
#[derive(Clone, PartialEq, Eq)]
pub struct SyntheticPurposeLedger {
    purpose: u64,
    config: drive::WindowConfig,
    pool: drive::BudgetPool,
    windows: BTreeMap<drive::LogicalCounterKey, WindowLedger>,
    entries: BTreeMap<drive::EvaluationId, drive::ExistingEvalRecord>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct WindowLedger {
    pool: drive::BudgetPool,
    entered: u64,
    urgent: u64,
}

impl SyntheticPurposeLedger {
    pub fn new(purpose: u64, total: Budget, config: drive::WindowConfig) -> Self {
        Self {
            purpose,
            config,
            pool: empty_pool(total),
            windows: BTreeMap::new(),
            entries: BTreeMap::new(),
        }
    }

    pub fn register(&mut self, outcome: drive::OutcomeKey, total: Budget) -> Result<(), Error> {
        if outcome.purpose_id != self.purpose {
            return Err(Error::Denied);
        }
        let index = outcome.logical_counter_key();
        if self.windows.contains_key(&index) {
            return Err(Error::KeyConflict);
        }
        self.windows.insert(
            index,
            WindowLedger {
                pool: empty_pool(total),
                entered: 0,
                urgent: 0,
            },
        );
        Ok(())
    }

    pub fn purpose_used(&self) -> Budget {
        self.pool.used
    }
    pub fn purpose_reserved(&self) -> Budget {
        self.pool.pending_reserved
    }
    pub fn outcome_used(&self, key: drive::OutcomeKey) -> Option<Budget> {
        Some(self.windows.get(&key.logical_counter_key())?.pool.used)
    }

    pub(crate) fn sync_cycle(
        &mut self,
        key: drive::OutcomeKey,
        snapshot: drive::EvalUsageSnapshot,
    ) -> Result<(), Error> {
        self.pool = snapshot.purpose_budget.ok_or(Error::Invalid)?;
        self.windows.insert(
            key.logical_counter_key(),
            WindowLedger {
                pool: snapshot.outcome_budget.ok_or(Error::Invalid)?,
                entered: snapshot.outcome_evals_used,
                urgent: snapshot.emergency_evals_used,
            },
        );
        self.entries = snapshot.existing_eval_ids;
        Ok(())
    }

    pub(crate) fn cycle_usage(&self, key: drive::OutcomeKey) -> drive::EvalUsageSnapshot {
        self.snapshot(Some(key))
    }

    pub fn evaluate(
        &mut self,
        sequence: u64,
        known: Option<drive::OutcomeKey>,
        priority: drive::Priority,
        cost: Budget,
        probe: impl FnOnce(Budget) -> ProbeUsage,
    ) -> Result<Option<drive::OutcomeKey>, Error> {
        let id = drive::EvaluationId {
            purpose_id: self.purpose,
            evaluation_id: sequence,
        };
        if self.entries.contains_key(&id) {
            return Err(Error::KeyConflict);
        }
        if cost.evaluations != 1 || cost.tokens != 0 {
            return Err(Error::Invalid);
        }
        let request = drive::EvalRequest {
            eval_id: id,
            outcome_key: known,
            priority,
            request_budget: cost,
            is_exploration: false,
            permitted: true,
            control_state: crate::domain::ControlState::Running,
            now: None,
        };
        let admission =
            drive::admit_evaluation(&request, Some(&self.config), &self.snapshot(known))?;
        self.pool.pending_reserved = self.pool.pending_reserved.checked_add(cost)?;
        self.entries.insert(
            id,
            drive::ExistingEvalRecord {
                outcome_key: known,
                priority,
            },
        );
        let mut settlement = match admission {
            drive::EvalAdmission::Admitted {
                outcome_key,
                new_outcome_evals_used,
                new_emergency_evals_used,
                settlement,
                ..
            } => {
                self.reserve_outcome(
                    outcome_key,
                    cost,
                    new_outcome_evals_used,
                    new_emergency_evals_used,
                )?;
                settlement
            }
            drive::EvalAdmission::AdmittedPendingOutcome { settlement, .. } => settlement,
            drive::EvalAdmission::ContinueExisting { .. } => return Err(Error::Invalid),
        };
        let result = probe(cost);
        let mut disposition = Ok(known);
        if let Some(discovered) = result.discovered {
            if let Some(existing) = known {
                if existing.logical_counter_key() != discovered.logical_counter_key() {
                    disposition = Err(Error::KeyConflict);
                }
            } else {
                match drive::bind_outcome_after_entry(
                    id,
                    discovered,
                    priority,
                    cost,
                    Some(&self.config),
                    &self.snapshot(Some(discovered)),
                ) {
                    Ok(binding) => {
                        self.reserve_outcome(
                            discovered,
                            cost,
                            binding.new_outcome_evals_used,
                            binding.new_emergency_evals_used,
                        )?;
                        self.entries.get_mut(&id).ok_or(Error::Invalid)?.outcome_key =
                            Some(discovered);
                        settlement = binding.settlement;
                        disposition = Ok(Some(discovered));
                    }
                    Err(rejected) => disposition = Err(rejected.error),
                }
            }
        }
        let charged = match drive::settle_evaluation(
            id,
            settlement,
            cost,
            result.measured,
            result.unknown,
            false,
        ) {
            Ok(usage) => usage,
            Err(problem) => {
                disposition = Err(problem);
                let entry = Budget {
                    evaluations: 1,
                    ..Budget::default()
                };
                drive::settle_evaluation(
                    id,
                    settlement,
                    cost,
                    entry,
                    cost.remaining(entry)?,
                    false,
                )?
            }
        };
        settle_pool(&mut self.pool, cost, charged)?;
        if let drive::SettlementPlan::LinkedToOutcome(key) = settlement {
            let window = self
                .windows
                .get_mut(&key.logical_counter_key())
                .ok_or(Error::Unknown)?;
            settle_pool(&mut window.pool, cost, charged)?;
        }
        disposition
    }

    fn reserve_outcome(
        &mut self,
        outcome: drive::OutcomeKey,
        cost: Budget,
        entered: u64,
        urgent: u64,
    ) -> Result<(), Error> {
        let window = self
            .windows
            .get_mut(&outcome.logical_counter_key())
            .ok_or(Error::Budget)?;
        window.pool.pending_reserved = window.pool.pending_reserved.checked_add(cost)?;
        window.entered = entered;
        window.urgent = urgent;
        Ok(())
    }

    fn snapshot(&self, outcome: Option<drive::OutcomeKey>) -> drive::EvalUsageSnapshot {
        let key = outcome.map(drive::OutcomeKey::logical_counter_key);
        let window = key.and_then(|k| self.windows.get(&k));
        drive::EvalUsageSnapshot {
            purpose_budget: Some(self.pool),
            outcome_budget: window.map(|w| w.pool),
            outcome_evals_used: window.map_or(0, |w| w.entered),
            emergency_evals_used: window.map_or(0, |w| w.urgent),
            explorations_used: 0,
            backoff_until: None,
            existing_eval_ids: self.entries.clone(),
            counter_key: key,
        }
    }
}

fn empty_pool(total: Budget) -> drive::BudgetPool {
    drive::BudgetPool {
        total,
        used: Budget::default(),
        pending_reserved: Budget::default(),
        protected_emergency: Budget::default(),
    }
}

fn settle_pool(
    pool: &mut drive::BudgetPool,
    cost: Budget,
    charged: drive::SettlementResult,
) -> Result<(), Error> {
    pool.used = pool
        .used
        .checked_add(charged.charged.remaining(charged.retained_unknown)?)?;
    pool.pending_reserved = pool
        .pending_reserved
        .remaining(cost)?
        .checked_add(charged.retained_unknown)?;
    Ok(())
}
