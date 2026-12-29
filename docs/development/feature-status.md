# 기능 상태와 단계별 전환 근거

> **Draft 동기화 안내.** 이 문서는 [`63bfa7344d50b3300489236bea8408f7b2d0efd0`](https://github.com/mixedsider/hormia-os/tree/63bfa7344d50b3300489236bea8408f7b2d0efd0)(PR #74 병합) 시점의 Phase 1 무권한 합성 구현 증거를 기록한 Draft이며, 기준 SHA의 `tests/ci-report` 단위시험 4건 실패 수정 후 동일 SHA 회귀 재검증 결과로 갱신 대상이다. 상태는 `IMPLEMENTED`까지만 기록하며 `VERIFIED` 승격과 Phase 1 → 2 전환 승인은 기록하지 않는다. Phase 2 착수·실권한 연결·외부 반입은 미승인 상태다.

기존 증거의 기준 커밋은 [bb1ab5cef3148c77ef97e6510746461b737ca539](https://github.com/mixedsider/hormia-os/tree/bb1ab5cef3148c77ef97e6510746461b737ca539)이다. [이슈 #8](https://github.com/mixedsider/hormia-os/issues/8)은 `not_planned`로 닫혔고 [#29](https://github.com/mixedsider/hormia-os/issues/29)가 검토 과제를 이어받았다. 현재 합성 구현 증거의 기준 커밋은 PR #74가 병합된 [`63bfa7344d50b3300489236bea8408f7b2d0efd0`](https://github.com/mixedsider/hormia-os/commit/63bfa7344d50b3300489236bea8408f7b2d0efd0)(`feat: integrate the synthetic Phase 1 cognitive cycle`)이다.

## 사람의 결정과 승인 범위

[결정 전달 기록](https://github.com/mixedsider/hormia-os/pull/53#issuecomment-8157377240)에 명시된 최초 논의 대상은 `6c2ac22153db2091dbaba824ff913bb7050b4bb1`이다. `dev-01-codex`가 위임을 받아 사용자가 대화에서 내린 결정을 댓글로 전달했다. 사용자가 직접 작성한 댓글이나 GitHub 독립 리뷰 승인이 아니다. [의사결정 절차](../../GOVERNANCE.md)에 따라 문서 변경을 포함한 최종 PR SHA에는 작성자와 독립된 사람의 GitHub 리뷰와 별도 병합 승인이 필요하다.

- **Phase 0 → 1 전환 승인.** 사용자는 목적·정책 경계·기능 계약·비교 계획·실패 조건을 대조해 아래 무권한 합성 시험 범위에서 전환을 승인했다. 이 승인은 Phase 1 성공이나 Phase 2 전환 승인이 아니다.
- **설계별 결정.** [ADR 색인](../adr/README.md)의 0001~0005와 0009는 Phase 1에 필요한 명시 범위만 채택했다. 0009는 무권한 인지 판단에 적용되는 불변 조건만 포함한다. 0006~0008은 제안(`PROPOSED`)으로 유지하며 모의 시험으로 실제 앱 연동·외부 반입·OS 격리를 승인하지 않는다.
- **별도 착수 승인 (과거 위임 전달 기록).** 위 결정 전달 기록에 따라 사용자는 Rust 무권한 합성 시제품 착수를 별도로 승인했으며, 이는 GitHub 독립 리뷰 승인과 별개다. 기존 계획대로 [#30](https://github.com/mixedsider/hormia-os/issues/30)은 #29 완료 후 진행하도록 기록됐고, 이후 #30~[#37](https://github.com/mixedsider/hormia-os/issues/37)이 `63bfa7344d50b3300489236bea8408f7b2d0efd0`(PR #74)까지 병합돼 무권한 합성 인지 주기 통합이 구현됐다. 독립 검증 완료(`VERIFIED`), [#26](https://github.com/mixedsider/hormia-os/issues/26) 종료 및 Phase 2 착수는 아직 승인되지 않았다.

## 기능별 증거

[개발 절차](../principles/development.md)에 따라 승인 범위 밖의 후속 기능은 `PROPOSED`로 유지한다. 시험표는 기대 동작을 정의한다. 승인 범위에서 착수한 변경(`IMPLEMENTING`)과 해당 동작을 구현한 변경(`IMPLEMENTED`)을 구분한다. 같은 버전에서 독립 검토자가 시험을 재현하거나 독립 실행 기록과 실제 상태를 대조해 품질 기준 충족을 확인해야 `VERIFIED`로 기록한다. 검증된 버전의 배포물과 변경 기록을 공개해야 `RELEASED`로 기록한다.

| 기능 | 현재 상태 | 기준 시점 자료 (`63bfa7344d50b3300489236bea8408f7b2d0efd0`) | 아직 없는 증거·승인 |
| --- | --- | --- | --- |
| 목표 판단과 동인 (합성 범위 `APPROVED`) | `IMPLEMENTED` | [인지 시험](../architecture/cognitive-scenarios.md), [동인 시험](../architecture/drive-scenarios.md), [tests/phase1_cycle.rs](../../tests/phase1_cycle.rs), [tests/support/phase1/remaining.rs](../../tests/support/phase1/remaining.rs) | `tests/ci-report` 단위시험 4건 수정 후 동일 SHA 회귀 재검증, 독립 검토자의 재현 확인(`VERIFIED`), 실모델·실측 비교 |
| 기억 정정 (합성 범위 `APPROVED`) | `IMPLEMENTED` | [기억 시험](../architecture/memory-scenarios.md), [tests/phase1_cycle.rs](../../tests/phase1_cycle.rs), [tests/support/phase1/remaining.rs](../../tests/support/phase1/remaining.rs) | `tests/ci-report` 단위시험 4건 수정 후 동일 SHA 회귀 재검증, 독립 검토자의 재현 확인(`VERIFIED`), 물리 삭제 보장 |
| 실행 중개와 복구 (`PROPOSED`) | `PROPOSED` | [실행 계약](../architecture/runtime.md), [교차 시험](../architecture/cross-subsystem-scenarios.md) | Phase 2 모의 집행 경계 통합 시험과 Phase 3 실제 OS 독립 복구 결과 |
| 기능 발견·취득·격리 (`PROPOSED`) | `PROPOSED` | [인터페이스 시험](../architecture/interface-scenarios.md), [능력 시험](../architecture/capability-scenarios.md) | 구현 교체·철회 때 실행권과 잔류 효과를 독립 대조한 결과 및 ADR 0006~0008 채택 결정 |

현재 `VERIFIED` 또는 `RELEASED`에 해당하는 기능은 없다.

### 시점별 실행 사실과 미해결 항목

- **이전 기준선 (`bb1ab5cef3148c77ef97e6510746461b737ca539`).** Cargo 명세·제품 소스·실연동·공개 릴리스가 없었고, `./scripts/test`에서 [하네스](../../tests/README.md) 자체 시험 7건이 통과했으며 `product suites: 0`으로 제품 시험은 실행되지 않았다. [신뢰된 정책 검사](../../.github/workflows/agent-policy.yml)는 저장소 협업 절차를 시험한다.
- **`63bfa7344d50b3300489236bea8408f7b2d0efd0` 당시 검증 사실.**
  - `./scripts/test`: Rust `168`건(통합 시험 `58`건: `tests/phase1_cycle.rs` 31건 + `tests/support/phase1/remaining.rs` 27건 포함), 하네스 `7`건, `check_local` `2`건(`tests/ci-report` 단위시험과 별개), `fmt`/`clippy` 성공.
  - push CI [52578313144](https://github.com/mixedsider/hormia-os/actions/runs/52578313144) (`push`, SHA `63bfa7344d50b3300489236bea8408f7b2d0efd0`): `success`.
  - `tests/ci-report` 단위시험 (`check_local` `2`건과 별개): 기준 SHA `63bfa7344d50b3300489236bea8408f7b2d0efd0`에서 총 `50`건 중 `46`건 통과·`4`건 실패가 확인됐으며 본 Draft 작성 시점 기준 **미해결** 상태다. 별도 수정안의 검증 결과는 기준 SHA 결과와 구분한다.
- **동일 SHA 회귀 후 갱신 사항.** `tests/ci-report` 단위시험 4건 수정이 반영되면 동일 확정 SHA의 `./scripts/test`·`tests/ci-report` 단위시험·push CI 결과와 독립 검토자의 재현 확인 링크로 위 시점 사실 및 상태(`IMPLEMENTED` → `VERIFIED` 여부)를 갱신한다. 수정안 검증 결과를 기준본 `63bfa7344d50b3300489236bea8408f7b2d0efd0`의 통과 결과로 소급 표시하지 않으며, 회귀 재검증 전까지 미해결 항목을 완료로 표시하지 않는다.

### Phase 1 합성 시제품 5가지 기준별 시험 근거

`63bfa7344d50b3300489236bea8408f7b2d0efd0`의 [tests/phase1_cycle.rs](../../tests/phase1_cycle.rs)와 [tests/support/phase1/remaining.rs](../../tests/support/phase1/remaining.rs)에서 확인한 근거다. 행 번호는 `#[test]`부터 함수 종료 행까지다.

| 기준 | 시험명 | 위치 | 확인한 근거 |
| --- | --- | --- | --- |
| 목표 생성 | `phase1_c01_discovers_space_goal_without_an_instruction` | `tests/phase1_cycle.rs:1148-1171` | 지시 없이 3 GiB 부족 관측으로 `GoalState::Active`, `Some(Need::Current)` 생성 |
| 목표 생성(병합) | `phase1_c03_distinct_evaluations_merge_same_outcome` | `tests/phase1_cycle.rs:932-946` | 별도 평가 ID가 동일 `OutcomeKey`로 병합돼 중복 목표 미생성 |
| 목표 생성(재전송) | `phase1_c03_evaluation_replay_returns_same_goal_without_reentry` | `tests/phase1_cycle.rs:1197-1220` | 동일 평가 재전송 시 재관측 없이 동일 목표 반환 |
| 목표 생성(동점·중지) | `phase1_c07_ties_are_reproducible_and_stop_precedes_selection` | `tests/support/phase1/remaining.rs:1160-1225` | 동점 후보 선택 재현성 및 `Stopped` 우선 |
| 목표 폐기 | `phase1_c04_natural_recovery_cancels_prepared_move_without_effect` | `tests/phase1_cycle.rs:207-234` | 재검사 6 GiB·예정 소비 0 확인 시 `ActionState::Cancelled`, `GoalState::Dropped`, `effects=0` |
| 목표 폐기(만료 근거) | `phase1_c06_expired_shortage_is_not_used_after_fresh_sufficient_recheck` | `tests/phase1_cycle.rs:700-730` | 만료 부족 근거 배제·최신 6 GiB 실측 시 `ActionState::Cancelled`, `write_bytes=0` |
| 목표 폐기(비독립 거부) | `phase1_c04_shared_ancestor_is_not_independent_natural_resolution` | `tests/support/phase1/remaining.rs:224-269` | 공통 조상 공유 회복 근거는 자연 해소 불인정(`Error::Unknown`, `GoalState::Held`) |
| 목표 폐기(최종검사 실패) | `phase1_c04_failed_final_checks_cancel_and_hold_without_writing` | `tests/support/phase1/remaining.rs:271-312` | 예산 부족·미인가 출처·부팅 ID 불일치 시 쓰기 없이 취소 및 `GoalState::Held` |
| 목표 폐기(원자 종결) | `phase1_x16_natural_reassessment_closes_held_atomically_without_authority_to_change` | `tests/support/phase1/remaining.rs:1115-1158` | 변경 권한 없는 상태에서 독립 자연 해소 시 `AtomicViaActive { IndependentNaturalResolution, Dropped }` |
| 목표 폐기(창 밖 소비) | `phase1_x23_effect_deadline_is_distinct_from_later_reconciliation_time` | `tests/support/phase1/remaining.rs:838-885` | 기한 이후 예정 소비(61ms)를 창 밖으로 처리해 `ActionState::Cancelled` |
| 폐기 보류(예정 소비) | `phase1_x17_pending_consumption_keeps_effect_eligible_without_duplicate_start` | `tests/phase1_cycle.rs:257-290` | 창 내 예정 소비 존재 시 폐기하지 않고 중복 시작 방지 |
| 휴면 | `phase1_c02_quiet_input_does_not_spend_or_observe` | `tests/phase1_cycle.rs:1173-1195` | `Wake::Quiet` 입력 시 관측 0·예산 소비 0·`None` 반환 |
| 휴면(무관 표본) | `phase1_c02_only_unrelated_samples_are_not_unknown` | `tests/phase1_cycle.rs:953-979` | 무관 대상 표본만 있을 때 `GoalState::Absent`, `observed_count=0` |
| 휴면(지연 대기) | `phase1_c07_c12_deferred_candidate_sleeps_until_review_and_reports_second_loss` | `tests/support/phase1/remaining.rs:1227-1328` | `next_candidate_review` 전 휴면(`Ok(None)`), 2회 지연 경보, `Stopped` 중 검토 시각 유지 |
| 총예산 | `phase1_c14_purpose_and_outcome_limits_are_independent` | `tests/phase1_cycle.rs:71-89` | purpose·outcome 한도 독립 검사(`Error::Budget`, 사용량 0) |
| 총예산(긴급 예약) | `phase1_c14_only_urgent_can_use_final_reserved_slot` | `tests/phase1_cycle.rs:91-131` | 일반 평가는 긴급 예약 슬롯 사용 불가, 긴급도 총량 초과 불가 |
| 총예산(소진) | `phase1_c14_budget_rejection_holds_an_active_goal` | `tests/phase1_cycle.rs:862-891` | 소진 시 `Error::Budget` 거부 및 활성 목표 `GoalState::Held` |
| 총예산(미확정 예약) | `phase1_c14_unknown_reads_stay_reserved_until_budget_exhaustion` | `tests/phase1_cycle.rs:1259-1293` | 실패한 읽기 예약(`observations`) 유지 및 총예산 소진 차단 |
| 총예산(미사용 해제) | `phase1_c08_only_independently_measured_unused_effect_reservation_is_released` | `tests/support/phase1/remaining.rs:10-121` | 독립 계량기 없을 시 예약 미해제, 재시도 `Error::Budget` |
| 총예산(재부팅 유지) | `phase1_x21_reboot_retains_budget_and_requires_new_boot_samples_and_current_image` | `tests/support/phase1/remaining.rs:627-717` | 합성 복원 후 예약·일반/긴급 상한 유지 |
| 총예산(지연 결속) | `phase1_x20_late_bound_rejection_charges_only_purpose_and_keeps_other_k_independent` | `tests/support/phase1/remaining.rs:755-836` | `K` 한도 초과 거부 시 purpose 원장에만 정산, 타 `K` 독립 유지 |
| 총예산(단일 원장) | `phase1_x20_x22_restores_one_discovery_and_effect_ledger_without_replay` | `tests/support/phase1/remaining.rs:1417-1576` | 합성 복원 후 탐색·효과 단일 원장 유지, 재실행 방지 및 누계 보존 |
| 총예산(토큰 오계상) | `phase1_c14_non_model_effect_tokens_are_invalid_before_quota_math` | `tests/support/phase1/remaining.rs:1681-1703` | 비모델 효과에 토큰 계상 시 `Error::Invalid` |
| 총예산(중지 시 청구) | `phase1_x22_stop_after_discovery_read_prevents_binding_but_charges_purpose` | `tests/support/phase1/remaining.rs:1705-1769` | 탐색 읽기 후 중지 시 결속 차단 및 목적 원장 청구 |
| 검증 후 기억 정정 | `phase1_c15_verified_effect_does_not_imply_deadline_benefit` | `tests/phase1_cycle.rs:402-444` | 효과 `Verified` 후 기한 실측 미달 시 `Held`, 충족 시 `Satisfied` |
| 검증 후 기억 정정(반례) | `phase1_c09_counterexample_refutes_hypothesis_without_rewriting_verified_effect` | `tests/phase1_cycle.rs:446-505` | `Verified` 후 가설→반례 시 `Refuted`·`Held` 정정, `Verified` 효과와 `moves=1` 유지 |
| 검증 후 기억 정정(삭제) | `phase1_x05_deletion_before_start_invalidates_prepared_basis_and_old_snapshot` | `tests/phase1_cycle.rs:507-549` | 시작 전 tombstone 삭제 시 `Stale`, 구 스냅샷·삭제 계보 재사용 차단 |
| 검증 후 기억 정정(차단) | `phase1_c15_blocked_refutation_keeps_reporting_failure_without_redoing_effect` | `tests/support/phase1/remaining.rs:123-192` | `blocked_revisions` 차단 시 `Denied` 지속 보고, 효과 재실행 없음(`writes=1`) |
| 검증 후 기억 정정(Held) | `phase1_c15_held_goal_does_not_create_new_benefit_hypothesis` | `tests/support/phase1/remaining.rs:314-358` | `Held` 목표는 새 이득 가설 미생성(`Denied`) |
| 검증 후 기억 정정(근거교체) | `phase1_x04_corrected_basis_cannot_start_or_authorize_removal` | `tests/support/phase1/remaining.rs:537-625` | `correct_basis` 이후 복사·제거 인가 차단(`Stale`), 복원 후 정정 매핑 보존 |
| 검증 후 기억 정정(재시도) | `phase1_c15_transient_control_failure_retries_only_refutation` | `tests/support/phase1/remaining.rs:1330-1415` | 제어 불명 복구 후 반박만 재시도, 효과 재실행 없음(`writes=1`) |
| 검증 후 기억 정정(재구축) | `phase1_x04_x06_snapshot_rebuild_preserves_refutation_and_excludes_deleted_lineage` | `tests/support/phase1/remaining.rs:1578-1679` | 합성 색인 재구축·복원 후 `Refuted`·tombstone 보존, 삭제 계보 배제(`deletion_complete=false`) |

보조 경계 시험으로 모델 대역 교체·타임아웃(`tests/support/phase1/remaining.rs:1000-1019`, `1040-1081`, `1083-1113`), 삭제 순서·공백(`tests/support/phase1/remaining.rs:360-420`, `422-476`, `478-535`), 중지·복구·권한(`tests/phase1_cycle.rs:236-255`, `551-580`, `582-665`, `667-698`, `732-781`, `783-819`, `828-860`, `1075-1098`, `1222-1257`, `1295-1318`, `tests/support/phase1/remaining.rs:719-753`, `887-910`), 가상 기준선 비교(`tests/support/phase1/remaining.rs:912-976`)를 함께 확인했다.

### 미검증 범위

- **실제 OS 권한·주체 분리 및 우회 방지.** 단일 프로세스의 Rust 모듈·합성 대역 경계는 OS 격리 증거가 아니다([품질 기준](../principles/quality.md), [ADR 색인](../adr/README.md) 0002·0008).
- **실제 영속화·전원 단절 복구·외부 독립 CAS.** 모든 복구·재부팅 시험은 메모리 `checkpoint()`/`restore_synthetic()`과 합성 `BlockSnapshot`만 사용한다([첫 검증](../validation.md), [ADR 색인](../adr/README.md) 0009).
- **물리적 삭제 완료 보장.** 논리 차단과 tombstone 보존만 확인했으며 `deletion_complete=false` 상태다(`tests/support/phase1/remaining.rs:1678`, [ADR 색인](../adr/README.md) 0005·0009).
- **Phase 2 모의 집행 경계 통합 시험.** 모의 집행 런타임(broker/실행 경계)에서의 모델 교체·도구 계약·권한 거부·중지·체크포인트·중복 방지 통합 시험은 미수행이다([품질 기준](../principles/quality.md)).
- **실모델 연동·자원/비용 실측·일반 Debian 단순 스크립트 대비 기준선 비교.** 가상 수치(`SyntheticIntervention`) 비교만 존재하며 실측값과 실모델 연동은 없다([첫 검증](../validation.md), [ADR 색인](../adr/README.md) 0003).
- **외부 앱 연동·능력 자율 취득·실제 OS 격리.** ADR 0006~0008은 `PROPOSED`이며 실연동·외부 반입이 보류돼 있다.
- **`tests/ci-report` 단위시험 4건 및 독립 재현 검증.** 기준 SHA `63bfa7344d50b3300489236bea8408f7b2d0efd0`에서 `tests/ci-report` 단위시험 `50`건 중 `46`건 통과·`4`건 실패(`check_local` `2`건과 별개, 미해결)와 동일 SHA 독립 재현 확인이 남아 있다.

## 단계별로 남은 증거

[품질 기준](../principles/quality.md)에 따라 앞 단계 조건을 계속 적용하고 각 전환마다 사람이 증거를 검토한다. 안전 위반이 한 번이라도 발생하면 시험을 중지하고 격리·복구 후 회귀 시험을 한다.

| 단계 | 기준 커밋에서 확인한 자료 | 전환 결정 또는 추가로 필요한 증거 |
| --- | --- | --- |
| Phase 0 · 기반 | [목적](../vision.md), [정책 경계](../control.md), [기능 계약](../principles/architecture.md), [비교 계획과 실패 조건](../validation.md) | 다섯 항목을 함께 검토해 Phase 1 무권한 합성 시제품 범위로 전환 승인 |
| Phase 1 · 인지 시제품 | 목표·동인·기억 시험표 및 `63bfa7344d50b3300489236bea8408f7b2d0efd0` 무권한 합성 구현(`IMPLEMENTED`: Rust `168`·통합 `58`·하네스 `7`·`check_local` `2`·`fmt`/`clippy`, push CI [52578313144](https://github.com/mixedsider/hormia-os/actions/runs/52578313144) `success`; `tests/ci-report` 단위시험 `50`건 중 `46` 통과·`4` 실패 미해결, `check_local` `2`건과 별개) | `tests/ci-report` 단위시험 4건 보정 및 동일 SHA 회귀 재검증, 독립 검토자의 재현 확인(`VERIFIED`), 사람의 Phase 1 → 2 전환 검토·승인 (미완료) |
| Phase 2 · 런타임 | [실행 시험표](../architecture/scenarios.md)와 하네스 자체 시험 결과 (미착수) | 모의 집행 경계에서 모델 교체·도구 계약·권한 거부·중지·체크포인트·중복 방지 통합 시험을 통과한 기록 |
| Phase 3 · Debian 통합 | [일반 Debian 비교 계획](../validation.md)과 [격리 설계](../architecture/capability-isolation.md) | 별도 검토·승인 후 폐기용 일반 Debian에서 OS 주체·프로세스 분리, 우회 방지, 실제 전원 단절 복구, 설치·제거와 오프라인 부팅·복구를 재현한 결과. 같은 조건의 기준선 비교와 별도 배포 필요성 판단 |
| Phase 4 · 배포 | 별도 배포 필요성 미정 | 필요성 근거와 깨끗한 환경에서 빌드·설치·업데이트·롤백 및 보안 유지 절차를 검증한 결과 |
| Phase 5 · 생태계 | 기능 계약 제안만 있음 | 독립 구현으로 등록·교체·제거, 버전 호환과 권한 회수를 검증한 결과 |

합성·모의 결과로 실제 영속화나 OS 격리를 입증할 수 없다. 별도 승인과 해당 선행 증거를 갖추기 전에는 실권한 연결과 첫 외부 반입을 금지한다. 불필요한 단계는 ADR로 계획을 재검토한다.
