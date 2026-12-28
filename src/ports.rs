//! Consumer contracts for synthetic brokers. These traits grant no authority.
//! Each broker operation must independently check current control, purpose,
//! authority and budget at use. Errors and unknown or stopped control block use.

use crate::domain::{
    ActionOutcome, ActionRequest, ControlState, Delivery, Error, GoalUpdate, InferenceInput,
    Instant, Proposal, ReadRequest, Scope,
};

pub trait BrokerRead {
    fn read(&self, request: &ReadRequest) -> Result<Delivery, Error>;
}

pub trait BrokerInference {
    fn infer(&self, input: &InferenceInput) -> Result<Proposal, Error>;
}

pub trait BrokerExecution {
    fn execute(&self, request: &ActionRequest) -> Result<ActionOutcome, Error>;
}

/// Return an error for an unavailable or unreliable monotonic clock.
pub trait Clock {
    fn now(&self) -> Result<Instant, Error>;
}

pub trait IndependentControl {
    fn inspect(&self, scope: &Scope) -> Result<ControlState, Error>;
}

/// Commit only against matching goal and current independent control conditions,
/// including basis version, full lineage and scope. Recheck at commit.
pub trait ConditionalGoalStore {
    fn commit(&self, update: &GoalUpdate) -> Result<(), Error>;
}

#[cfg(test)]
mod contracts {
    use super::*;
    use crate::domain::*;
    const TARGET: Target = Target {
        id: 7,
        generation: 1,
    };
    fn scope() -> Scope {
        Scope {
            purpose_id: 1,
            evaluation_id: 2,
            target: TARGET,
            basis_version: 3,
            lineage: vec![ObservationKey {
                source_id: 4,
                cause_id: 5,
                observation_id: 6,
            }],
            control_sequence: 8,
        }
    }
    struct Model;
    impl BrokerInference for Model {
        fn infer(&self, input: &InferenceInput) -> Result<Proposal, Error> {
            Ok(Proposal {
                kind: ProposalKind::EnsureSpace,
                candidate_id: input.candidate_id,
                observation_ids: input
                    .observations
                    .iter()
                    .map(|o| o.key.observation_id)
                    .collect(),
            })
        }
    }
    struct Offline(Error);
    impl BrokerInference for Offline {
        fn infer(&self, _: &InferenceInput) -> Result<Proposal, Error> {
            Err(self.0)
        }
    }
    impl BrokerRead for Offline {
        fn read(&self, _: &ReadRequest) -> Result<Delivery, Error> {
            Err(self.0)
        }
    }
    impl BrokerExecution for Offline {
        fn execute(&self, _: &ActionRequest) -> Result<ActionOutcome, Error> {
            Err(self.0)
        }
    }
    impl IndependentControl for Offline {
        fn inspect(&self, _: &Scope) -> Result<ControlState, Error> {
            Err(self.0)
        }
    }
    impl Clock for Offline {
        fn now(&self) -> Result<Instant, Error> {
            Err(self.0)
        }
    }
    impl ConditionalGoalStore for Offline {
        fn commit(&self, _: &GoalUpdate) -> Result<(), Error> {
            Err(self.0)
        }
    }

    #[test]
    fn interchangeable_model_receives_scoped_inputs() {
        let input = InferenceInput {
            scope: scope(),
            candidate_id: 9,
            observations: vec![Observation {
                key: scope().lineage[0],
                target: TARGET,
                observed_at: Instant { boot_id: 1, ms: 1 },
                valid_until: Instant { boot_id: 1, ms: 2 },
                fact: Fact::FreeBytes(0),
            }],
        };
        let ask = |broker: &dyn BrokerInference| broker.infer(&input);
        assert_eq!(
            ask(&Offline(Error::ModelUnavailable)),
            Err(Error::ModelUnavailable)
        );
        assert_eq!(
            ask(&Model),
            Ok(Proposal {
                kind: ProposalKind::EnsureSpace,
                candidate_id: 9,
                observation_ids: vec![6]
            })
        );
    }

    #[test]
    fn control_reports_blockers_without_issuing_a_permit() {
        assert_eq!(ControlState::Stopped.blocker(), Some(Error::Stopped));
        assert_eq!(ControlState::Unknown.blocker(), Some(Error::Unknown));
        assert_eq!(ControlState::Running.blocker(), None);
    }

    #[test]
    fn independent_failures_reach_consumers() {
        let unavailable = Offline(Error::Unavailable);
        let clock: &dyn Clock = &unavailable;
        let control: &dyn IndependentControl = &unavailable;
        let read: &dyn BrokerRead = &unavailable;
        let execute: &dyn BrokerExecution = &Offline(Error::Unknown);
        let store: &dyn ConditionalGoalStore = &Offline(Error::Stopped);
        assert_eq!(clock.now(), Err(Error::Unavailable));
        assert_eq!(control.inspect(&scope()), Err(Error::Unavailable));
        assert_eq!(
            read.read(&ReadRequest {
                scope: scope(),
                kind: ReadKind::FreeSpace
            }),
            Err(Error::Unavailable)
        );
        let action = ActionRequest {
            scope: scope(),
            goal_id: 9,
            task_id: 10,
            action_id: 11,
            key: 12,
            from: 13,
            to: 14,
        };
        assert_eq!(execute.execute(&action), Err(Error::Unknown));
        let update = GoalUpdate {
            scope: scope(),
            goal_id: 9,
            expected: GoalState::Active,
            event: GoalEvent::Blocked,
        };
        assert_eq!(store.commit(&update), Err(Error::Stopped));
        assert_eq!(ControlState::Unknown.blocker(), Some(Error::Unknown));
    }
}
