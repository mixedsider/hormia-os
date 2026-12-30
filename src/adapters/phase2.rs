//! In-memory effect adapter and independent read view; no host or device I/O.

use std::{collections::BTreeMap, sync::Arc};

use crate::{
    adapters::SyntheticItem,
    broker::Body,
    domain::{Budget, Error, Instant, Target},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    Copy,
    Remove,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Timing {
    pub call: Instant,
    pub durable: Option<Instant>,
}

/// Independent cumulative metering for one attempt, not the tool's response.
#[derive(Clone, Copy)]
pub enum Meter {
    Exact(Budget),
    Partial { used: Budget, unknown: Budget },
    Unavailable,
}

#[derive(Clone, Copy)]
pub struct Observation {
    pub source: Option<SyntheticItem>,
    pub destination: Option<SyntheticItem>,
    pub protected_unchanged: bool,
    pub copy_calls: u64,
    pub remove_calls: u64,
}

pub struct World {
    identity: Arc<()>,
    fixture: Body,
    exclusive: bool,
    sync_supported: bool,
    change_needed: bool,
    physical: Observation,
    clock: Option<Instant>,
    last_clock: Instant,
    clock_regressed: bool,
    next_clock: Option<Option<Instant>>,
    sync_failure: bool,
    trace: BTreeMap<(u64, u64, Stage), Timing>,
    next_meter: Meter,
    meters: BTreeMap<(u64, u64, Stage), Meter>,
}

impl World {
    pub fn new(body: Body, now: Instant) -> Self {
        Self {
            identity: Arc::new(()),
            fixture: body,
            exclusive: true,
            sync_supported: true,
            change_needed: true,
            physical: Observation {
                source: Some(body.item),
                destination: None,
                protected_unchanged: true,
                copy_calls: 0,
                remove_calls: 0,
            },
            clock: Some(now),
            next_clock: None,
            sync_failure: false,
            trace: BTreeMap::new(),
            last_clock: now,
            clock_regressed: false,
            next_meter: Meter::Unavailable,
            meters: BTreeMap::new(),
        }
    }

    pub fn observe(&self) -> Observation {
        self.physical
    }

    pub fn set_effect_preconditions(
        &mut self,
        exclusive: bool,
        sync_supported: bool,
        change_needed: bool,
    ) {
        self.exclusive = exclusive;
        self.sync_supported = sync_supported;
        self.change_needed = change_needed;
    }

    pub fn replace_source_parent(&mut self, target: Target) {
        self.fixture.source = target;
    }

    pub fn replace_destination_item(&mut self, item: Option<SyntheticItem>) {
        self.physical.destination = item;
    }

    pub fn set_clock(&mut self, now: Option<Instant>) {
        if let Some(sample) = now {
            if sample.boot_id > self.last_clock.boot_id {
                self.clock_regressed = false;
                self.last_clock = sample;
            } else if sample.boot_id < self.last_clock.boot_id || sample.ms < self.last_clock.ms {
                self.clock_regressed = true;
            } else {
                self.last_clock = sample;
            }
        }
        self.clock = now;
    }

    pub fn complete_next_at(&mut self, now: Option<Instant>) {
        self.next_clock = Some(now);
    }

    pub fn fail_next_sync(&mut self) {
        self.sync_failure = true;
    }

    pub fn set_meter(&mut self, meter: Meter) {
        self.next_meter = meter;
    }

    pub(crate) fn meter(&self, key: u64, attempt: u64, stage: Stage) -> Option<Meter> {
        self.meters.get(&(key, attempt, stage)).copied()
    }

    pub(crate) fn identity(&self) -> &Arc<()> {
        &self.identity
    }

    pub(crate) fn now(&self) -> Result<Instant, Error> {
        if self.clock_regressed {
            return Err(Error::Unknown);
        }
        self.clock.ok_or(Error::Unknown)
    }

    pub(crate) fn matches(&self, body: Body) -> bool {
        self.fixture.item == body.item
            && self.fixture.source == body.source
            && self.fixture.destination == body.destination
            && self.physical.protected_unchanged
    }

    pub(crate) fn permits_effect(&self, body: Body) -> Result<(), Error> {
        if !self.exclusive || !self.sync_supported || !self.change_needed {
            return Err(Error::Denied);
        }
        if !self.matches(body) {
            return Err(Error::Stale);
        }
        Ok(())
    }

    pub(crate) fn timing(&self, key: u64, attempt: u64, stage: Stage) -> Option<Timing> {
        self.trace.get(&(key, attempt, stage)).copied()
    }

    pub(crate) fn apply(
        &mut self,
        key: u64,
        attempt: u64,
        stage: Stage,
        call: Instant,
    ) -> Result<Timing, Error> {
        let index = (key, attempt, stage);
        if self.trace.contains_key(&index) {
            return Err(Error::Stale);
        }
        let item = self.fixture.item;
        if self.physical.source != Some(item) {
            return Err(Error::Stale);
        }
        match stage {
            Stage::Copy if self.physical.destination.is_none() => {
                self.physical.copy_calls = self
                    .physical
                    .copy_calls
                    .checked_add(1)
                    .ok_or(Error::Unavailable)?;
                self.physical.destination = Some(item);
            }
            Stage::Remove if self.physical.destination == Some(item) => {
                self.physical.remove_calls = self
                    .physical
                    .remove_calls
                    .checked_add(1)
                    .ok_or(Error::Unavailable)?;
                self.physical.source = None;
            }
            _ => return Err(Error::Stale),
        }
        if let Some(sample) = self.next_clock.take() {
            self.set_clock(sample);
        }
        let timing = Timing {
            call,
            durable: if std::mem::take(&mut self.sync_failure) {
                None
            } else {
                self.now().ok()
            },
        };
        self.trace.insert(index, timing);
        self.meters.insert(index, self.next_meter);
        Ok(timing)
    }
}
