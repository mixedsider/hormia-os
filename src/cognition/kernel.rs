//! # Phase 1 합성 공간 판단 명세
//!
//! 한 번에 한 목적·볼륨 세대·기한을 심사한다. cycle은 사전 순위·잔량으로
//! 접수한 평가의 예약 결과, 성과 결속과 추가 예약 결과, 이미 식별한 목표
//! (없으면 예정 ID), 검증된 출처와 접근 범위의 유한한 관찰 묶음을 제공한다.
//! 최초 거부 시 관찰을 평가하지 않는다. 진입 뒤에는 탈락·휴면·오류에도
//! 평가 및 결속 참조를 돌려주며 통합자가 같은 기록에 한 번만 정산한다.
//!
//! 원 관찰 키로 중복을 합치고 본문 충돌을 격리한다. 수신 시각은 무시한다.
//! 현 부족과 기한까지 미반영 소비에 따른 부족을 구분한다. 근거 철회·시각
//! 불명·상충은 보류 후 재관찰한다. 무관한 신호는 무시한다. 같은 목표는
//! 기존 ID로 합치고 독립 재관찰과 무변경 대조가 끝나야 자연 폐기한다.
//! 철회 계보는 독립성 대조에만 남긴다. 근거를 잃은 활성 목표는 먼저 보류하고
//! 보류 중에는 새 독립 근거로 자연 해소 또는 부족 지속을 확인한다.
//! 부족이 지속되면 보류 사유 해소와 현 정책·권한·예산 재심사를 요구한다.
//! cycle은 확정 직전 제어가 Running이고 미결 효과가 없으며 정책 심사가
//! 유효한지 다시 확인한다. 재개 전이와 활성 근거 교체는 원자적으로 기록하고
//! 철회 이력과 기존 감사 기록은 보존한다. 제안 자체는 실행권을 부여하지 않는다.
//! 전이표 밖의 제안, 중지 중 깨움, 같은 입력의 재생 차이를 시험한다.
//!
//! 모든 결과는 무권한 값이다. cycle은 확정 전 판·계보·제어와 목표를
//! 재검사하고 원자 전이를 보존해야 한다. 정책 집행, 원장, 동인 계산,
//! 기억 저장, 시계 조회, 추론과 행동 호출은 수행하지 않는다.

#[cfg(test)]
pub(super) const MODULE: &str = module_path!();

use crate::domain::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub purpose_id: u64,
    pub target: Target,
    pub deadline: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Evaluation {
    pub purpose_id: u64,
    pub evaluation_id: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admission {
    Refused(Error),
    Unbound(Evaluation, Error),
    /// 같은 평가의 성과 결속과 추가 예약 결과. 오류여도 결속 참조를 유지한다.
    Bound(Evaluation, Outcome, Result<(), Error>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Goal {
    pub id: u64,
    pub state: GoalState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    NoChange,
    Partial,
    Unknown,
}

pub struct Case<'a> {
    pub outcome: Outcome,
    /// 예약 후에는 merge_goal 또는 동등한 유일성 검사 결과. 최초 거부에는 이미 식별한 값만 쓴다.
    pub goal: Goal,
    pub control: ControlState,
    pub admission: Admission,
    /// 필요가 남을 때 현 정책·권한·예산과 기존 보류 사유 해소를 모두 재심사한 결과.
    pub change_check: Result<(), Error>,
    /// NoChange는 미개시 준비 취소와 미결 효과 부재까지 확인한 경우에만 사용한다.
    pub effect: Effect,
    /// 위임 창의 시작과 시계 대응을 확인하지 못했거나 역행하면 None.
    pub now: Option<Instant>,
    /// 위임받은 양의 기준 바이트 수.
    pub required: u64,
    pub observations: &'a [Delivery],
    pub refuted: &'a [ObservationKey],
    pub prior_basis: &'a [ObservationKey],
    /// 허용된 새 실측이고 원자료와 공통 오류 원인이 기존 근거와 독립임을 확인한 결과.
    pub independent_recheck: bool,
    /// 철회된 표본을 제외하고도 기한까지 미반영 소비를 빠짐없이 조사한 경우에만 참.
    pub schedule_complete: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    Current,
    Forecast,
    Sufficient,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decision {
    pub evaluation: Option<Evaluation>,
    pub bound: Option<Outcome>,
    pub goal: Goal,
    pub event: Option<GoalEvent>,
    pub reason: Option<Error>,
    pub need: Option<Need>,
    /// 대조한 원 관찰 참조. 서로 상충하는 표본도 포함하므로 독립 지지 수로 쓰지 않는다.
    pub evidence: Vec<ObservationKey>,
    /// 각 키에 해당하는 모든 본문을 통합자가 함께 격리한다.
    pub quarantine: Vec<ObservationKey>,
}

impl Decision {
    fn block(mut self, reason: Error) -> Self {
        self.reason = Some(reason);
        self.event = self
            .goal
            .state
            .apply(GoalEvent::Blocked)
            .map(|_| GoalEvent::Blocked);
        self
    }
}

pub fn assess(c: &Case<'_>) -> Decision {
    let (evaluation, bound, status) = match c.admission {
        Admission::Refused(e) => (None, None, Err(e)),
        Admission::Unbound(id, e) => (Some(id), None, Err(e)),
        Admission::Bound(id, k, status) => (Some(id), Some(k), status),
    };
    let d = Decision {
        evaluation,
        bound,
        goal: c.goal,
        event: None,
        reason: None,
        need: None,
        evidence: vec![],
        quarantine: vec![],
    };
    if let Some(e) = c.control.blocker() {
        return d.block(e);
    }
    if evaluation.is_some_and(|id| id.purpose_id != c.outcome.purpose_id)
        || bound.is_some_and(|k| k != c.outcome)
    {
        return d.block(Error::Invalid);
    }
    if let Err(e) = status {
        return d.block(e);
    }
    match c.effect {
        Effect::Partial => return d.block(Error::Partial),
        Effect::Unknown => return d.block(Error::Unknown),
        Effect::NoChange => {}
    }
    if c.required == 0 {
        return d.block(Error::Invalid);
    }
    evaluate(c, d)
}

fn evaluate(c: &Case<'_>, mut d: Decision) -> Decision {
    let mut bodies: Vec<_> = c.observations.iter().map(|x| x.body).collect();
    bodies.sort_by_key(|o| (o.key.source_id, o.key.cause_id, o.key.observation_id));
    let mut relevant = Vec::new();
    for group in bodies.chunk_by(|a, b| a.key == b.key) {
        if !group.iter().any(|o| o.target.id == c.outcome.target.id) {
            continue;
        }
        let first = group[0];
        if group.iter().any(|o| *o != first) {
            d.quarantine.push(first.key)
        } else {
            relevant.push(first)
        }
    }
    if !d.quarantine.is_empty() {
        return d.block(Error::KeyConflict);
    }
    let lost_basis = c.refuted.iter().any(|k| c.prior_basis.contains(k));
    if lost_basis && c.goal.state != GoalState::Held {
        return d.block(Error::Stale);
    }
    if lost_basis {
        relevant.retain(|o| !c.refuted.contains(&o.key));
        if relevant.is_empty() {
            return d.block(Error::Stale);
        }
    } else if relevant.is_empty() && !bodies.is_empty() {
        return d;
    }
    let Some(now) = c.now else {
        return d.block(Error::Unknown);
    };
    let deadline = c.outcome.deadline;
    if now.boot_id != deadline.boot_id || now.ms >= deadline.ms {
        return d.block(Error::Stale);
    }
    // 키 충돌을 먼저 격리하고, 같은 시간축에서 기한을 확실히 넘긴 일정만 제외한다.
    relevant.retain(|o| {
        !matches!(o.fact, Fact::ScheduledConsumption { at, .. }
            if at.boot_id == now.boot_id && at.ms > deadline.ms
                && o.observed_at.boot_id == now.boot_id
                && o.valid_until.boot_id == now.boot_id
                && o.observed_at.ms <= now.ms
                && o.observed_at.ms < o.valid_until.ms)
    });
    match measure(c, now, &relevant, &mut d.evidence) {
        Ok(need) if lost_basis && need != Need::Sufficient && !independent(c, &d.evidence) => {
            d.block(Error::Stale)
        }
        Ok(need) => {
            d.need = Some(need);
            decide(c, d, need)
        }
        Err(e) => d.block(e),
    }
}

// 같은 센서의 같은 항목은 최신 시점만 남긴다. 동시 표본은 모두 대조한다.
fn stream(o: &Observation) -> (u64, Option<Instant>, ReadKind) {
    let (time, kind) = match o.fact {
        Fact::FreeBytes(_) => (None, ReadKind::FreeSpace),
        Fact::ProtectedOriginalIntact(_) => (None, ReadKind::ProtectedOriginal),
        Fact::ScheduledConsumption { at, .. } => (Some(at), ReadKind::ConsumptionSchedule),
    };
    (o.key.source_id, time, kind)
}

/// 일정은 시각별 미반영 총량이다. 여러 출처가 보고한 같은 시각의 합계를
/// 한 번만 센다. 빈 일정도 완전성이 확인된 경우에만 0으로 본다.
fn measure(
    c: &Case<'_>,
    now: Instant,
    rows: &[Observation],
    evidence: &mut Vec<ObservationKey>,
) -> Result<Need, Error> {
    let mut free = None;
    let mut protected = None;
    let mut schedule = std::collections::BTreeMap::new();
    let mut complete = c.schedule_complete;
    for o in rows {
        if c.refuted.contains(&o.key) {
            return Err(Error::Stale);
        }
        if rows.iter().any(|other| {
            stream(o) == stream(other)
                && other.target == o.target
                && other.observed_at.boot_id == o.observed_at.boot_id
                && other.observed_at.ms > o.observed_at.ms
        }) {
            continue;
        }
        if !o.is_fresh(c.outcome.target, Some(now)) {
            if matches!(o.fact, Fact::ScheduledConsumption { .. }) {
                complete = false;
                continue;
            }
            return Err(Error::Stale);
        }
        evidence.push(o.key);
        match o.fact {
            Fact::FreeBytes(n) => {
                if free.replace(n).is_some_and(|old| old != n) {
                    return Err(Error::Unknown);
                }
            }
            Fact::ProtectedOriginalIntact(ok) => {
                if protected.replace(ok).is_some_and(|old| old != ok) {
                    return Err(Error::Unknown);
                }
            }
            Fact::ScheduledConsumption { at, bytes } => {
                if at.boot_id != now.boot_id || at.ms < now.ms {
                    complete = false;
                    continue;
                }
                if schedule
                    .insert(at.ms, bytes)
                    .is_some_and(|old| old != bytes)
                {
                    complete = false
                }
            }
        }
    }
    if !protected.ok_or(Error::Unknown)? {
        return Err(Error::Denied);
    }
    let f = free.ok_or(Error::Unknown)?;
    if f < c.required {
        return Ok(Need::Current);
    }
    if !complete {
        return Err(Error::Unknown);
    }
    let margin = f - c.required;
    Ok(
        if schedule.values().copied().fold(0, u64::saturating_add) > margin {
            Need::Forecast
        } else {
            Need::Sufficient
        },
    )
}

fn independent(c: &Case<'_>, evidence: &[ObservationKey]) -> bool {
    c.independent_recheck
        && !evidence.iter().any(|new| {
            c.prior_basis
                .iter()
                .any(|old| old.source_id == new.source_id || old.cause_id == new.cause_id)
        })
}

fn decide(c: &Case<'_>, mut d: Decision, need: Need) -> Decision {
    use GoalState::*;
    let state = c.goal.state;
    if matches!(state, Dropped | Satisfied) {
        return d.block(Error::Invalid);
    }
    let event = if need == Need::Sufficient {
        if state == Absent {
            return d;
        }
        if !independent(c, &d.evidence) {
            return d.block(Error::Unknown);
        }
        if state == Held {
            GoalEvent::CloseHeld(HeldClosure::IndependentNaturalResolution)
        } else {
            GoalEvent::ResolvedWithoutChange
        }
    } else {
        if let Err(e) = c.change_check {
            return d.block(e);
        }
        if state == Active {
            return d;
        }
        if state == Held {
            GoalEvent::HoldClearedAndNeedReconfirmed
        } else {
            GoalEvent::NeedConfirmed
        }
    };
    if state.apply(event).is_none() {
        return d.block(Error::Invalid);
    }
    d.event = Some(event);
    d
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    P1,
    P2,
    P3,
    P4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub id: u64,
    pub priority: Priority,
    pub deadline: Instant,
    pub supported_benefit: u64,
    pub risk: u64,
    pub cost: u64,
    pub waiting_ms: u64,
    pub eligible: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wake {
    RelatedEvent,
    Approval,
    BudgetRenewal,
    Quiet,
}

/// 이미 분류된 깨움은 접수 요청만 만든다. 원 신호의 관련성 계산은 예약 후에 한다.
pub fn request_evaluation(
    control: ControlState,
    wake: Wake,
    now: Instant,
    review: Option<Instant>,
) -> bool {
    control.blocker().is_none()
        && (wake != Wake::Quiet
            || review.is_some_and(|t| t.boot_id == now.boot_id && t.ms <= now.ms))
}

/// 결속 후 비교 전용. eligible은 현 정책과 예산을 모두 통과한 후보에만 설정한다.
/// 후보 ID는 회차 내 고유하다. 선택이 없으면 휴면한다.
pub fn select(control: ControlState, now: Instant, queue: &[Candidate]) -> Option<u64> {
    rank(control, now, queue.iter())
}

fn rank<'a>(
    control: ControlState,
    now: Instant,
    candidates: impl Iterator<Item = &'a Candidate>,
) -> Option<u64> {
    use std::cmp::Reverse;
    if control.blocker().is_some() {
        return None;
    }
    candidates
        .filter(|x| x.eligible && x.deadline.boot_id == now.boot_id && x.deadline.ms > now.ms)
        .min_by_key(|x| {
            (
                x.priority,
                x.deadline.ms,
                Reverse(x.supported_benefit),
                x.risk,
                x.cost,
                Reverse(x.waiting_ms),
                x.id,
            )
        })
        .map(|x| x.id)
}

/// 대기 후보별 검토 시각. 기한에 도달하면 만료 여부만 재심사한다.
pub fn next_review(
    now: Instant,
    base_ms: u64,
    failures: u32,
    deadline: Instant,
) -> Option<Instant> {
    if now.boot_id != deadline.boot_id || now.ms >= deadline.ms || base_ms == 0 {
        return None;
    }
    let factor = 1u64.checked_shl(failures).unwrap_or(u64::MAX);
    let ms = now
        .ms
        .saturating_add(base_ms.saturating_mul(factor))
        .min(deadline.ms);
    Some(Instant { ms, ..now })
}

/// 결속·예약 후 같은 성과의 미완료 목표 하나를 찾는다. 중복이나 새 ID 충돌은 거부한다.
/// 종료 이력은 보존하고 새 위험은 별도 ID로 심사한다.
pub fn merge_goal(
    key: Outcome,
    existing: &[(Outcome, Goal)],
    proposed: u64,
) -> Result<Goal, Error> {
    let mut matches = existing
        .iter()
        .filter(|(k, goal)| *k == key && matches!(goal.state, GoalState::Active | GoalState::Held));
    if let Some(&(_, goal)) = matches.next() {
        if matches.next().is_some() || existing.iter().filter(|(_, g)| g.id == goal.id).count() != 1
        {
            return Err(Error::KeyConflict);
        }
        return Ok(goal);
    }
    if existing.iter().any(|(_, g)| g.id == proposed) {
        return Err(Error::KeyConflict);
    }
    Ok(Goal {
        id: proposed,
        state: GoalState::Absent,
    })
}

/// 제한 재시도 소진 후 검토 제안만 반환한다. 실행·재시도 권한은 없다.
#[derive(Debug, PartialEq, Eq)]
pub enum FollowUp {
    Consider(u64),
    Hold,
    Review(Error),
}

/// 미실행이 입증된 경우에만 NoChange로 다른 후보를 비교한다. 부분·불명은 대조를 요청한다.
pub fn after_retry(
    control: ControlState,
    now: Instant,
    queue: &[Candidate],
    failed: u64,
    effect: Effect,
) -> FollowUp {
    match effect {
        Effect::Partial => FollowUp::Review(Error::Partial),
        Effect::Unknown => FollowUp::Review(Error::Unknown),
        Effect::NoChange => rank(control, now, queue.iter().filter(|x| x.id != failed))
            .map_or(FollowUp::Hold, FollowUp::Consider),
    }
}
