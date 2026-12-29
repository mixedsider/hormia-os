# 기억 보존·만료·삭제 충돌 정책 · v0.1 제안 (`PROPOSED`)

[설계 색인](../architecture.md) · [ADR-0001](../adr/0001-development-stack.md) · [ADR-0005](../adr/0005-memory-architecture.md) · [ADR-0009](../adr/0009-system-invariants.md) · [기억 아키텍처](memory-architecture.md) · [기억 시험표](memory-scenarios.md) · [원장 형식 계약](ledger-format.md) · [데이터 소유권](layout.md) · [통제와 복구](../control.md)

이 문서는 Phase 2 무권한 합성 런타임에서 사용할 **기억 계층별 보존 기간·범위 정책 매개변수, 미결 증거 보존 예외, 원장·백업·삭제 충돌 해결 및 인계 조건**을 제안한다. 모든 규칙과 예시는 합성 설계 제안이며 **미실행·미측정** 상태다.

## 1. 문서 범위와 제외 사항

- **포함**: 핵심 개념 구분(중요도·만료·망각·철회·논리 삭제·물리 파기·미결 예외), 기억 계층·범위별 보존 정책 표, 단조 시계 기반 만료·보존 규칙, 미결 증거 보존 예외(`M13`, `X05`), 최신 원장·구사본·삭제 충돌 해결 및 인계 절차, 내용 없는 `Tombstone`과 파생본 전파 규칙, 합성 정책 스냅샷 예시, `S04`·`S07`·`S13`·`S14`·`M11`~`M15`·`X03`·`X06`·`X22` 대조.
- **제외**: 실제 저장 매체의 **물리 삭제 완료 주장**, 불변 백업의 즉시 소거 보장, 법적·규제 보존 의무 자문, 기존 [기억 아키텍처](memory-architecture.md)의 관찰 정정·직렬화 규칙 재작성.
- **Phase 1 코드 정합**: 논리 타입과 에러·인계 계약은 [`src/cognition/memory.rs`](../../src/cognition/memory.rs) 및 [`src/domain.rs`](../../src/domain.rs)에 정합시킨다.

## 2. 핵심 개념 구분 (혼용 금지)

| 개념 | 결정/소유 주체 | 영향 범위 | 원장·예약·감사 영향 | 삭제 완료(`deletion_complete`) 주장 가능 여부 |
| --- | --- | --- | --- | --- |
| **중요도(`importance`)** | `cycle` | 기본 검색·문맥 선택 순서만 결정 | 없음 | 불가(만료·차단 우회 불가) |
| **만료(`valid_until`)** | 관찰 출처/정책 | 현재 판단 근거의 신선도 종료 | 없음 | 불가 |
| **망각(`forgotten`)** | `cycle` | 낮은 가치 항목을 기본 검색·문맥에서 제외하거나 파생본을 버림 | 없음(원본 잔존 가능) | **불가**(`M11`) |
| **철회(`Revocation`)** | 독립 제어 경로 | 지정 주체·목적·정책 버전·계보의 사용 차단 | 원장 키·예약 유지, 진행분 격리 | 불가(접근 차단) |
| **논리 삭제(`Tombstone`)** | 독립 제어 경로 | 지정 `lineage_key`·범위의 읽기·재생·추천·게시·복권 차단(내용 없음) | 미결 필수 증거와 충돌 시 예외 보존([5절](#5-미결-증거-보존-예외-정책-m13-x05)) | **불가**(`false` 고정) |
| **물리 파기** | Phase 3 이후 별도 승인 경로 | 실제 저장 매체·백업 매체에서 바이트 제거 또는 암호학적 파기 | 미결 보존 예외 대상 제외 | 현재 범위 밖(**미구현·미보장**) |
| **미결 증거 보존 예외** | 원장(`broker`) + 인계 승인자 | `Prepared`/`Started`/`Checking`/`Review` 키의 필수 복구 증거 유지 | 키·예약·시각 증거·체크포인트 보존 | **불가**(`residual_pending` / 인계 유지) |
| **독립 제어 감사 기록** | 독립 제어 경로 | P0 중지·재개, 차단 순번 이력, 확정점 이력 | 영속 단조 유지 | 불가(감사 추적 필수) |

## 3. 계층·자료별 보존 기간 및 범위 정책

> **임의 확정 일수 금지 원칙**: 현재 저장소와 [ADR-0005](../adr/0005-memory-architecture.md)는 실제 운영 보존 일수를 확정하지 않았다. 아래 표는 **정책 매개변수와 합성 기본 규칙**을 정의하며, Phase 3 실환경 수치(일수·용량·회전 주기)는 별도 사람 승인 전까지 **미확정**이다.

| 자료 계층 | 유일 쓰기 주체 | 보존 등급(`retention_class`) | 보존 종료/정리 조건(매개변수) | 범위 상속·제한 | 삭제 시 처리 |
| --- | --- | --- | --- | --- | --- |
| 작업 기억(`Working`), 후보, 자기 모델 | `cycle` | `volatile_cycle` | 주기 종료·모델 교체·P0 중지 시 즉시 폐기 | 현재 요청 `MemoryScope` 한정 | 즉시 폐기 |
| 예정 기억(`prospective`) | `cycle` | `derived_queue` | 목표 종결·회차 종료 시 폐기(미완료 목표에서 재생성) | `goal_id`, `review_revision` | 관련 인용 제거·재심사 |
| 사건 기억(`Episodic`) | `cycle` | `episodic_summary` | 허용 요약만 지속. `ttl_ms` / `max_records` / `max_bytes` 정책 상한 초과 시 망각 후보(`forgotten`) | `purpose_id`, `target(id, generation)`, `subject_id`, `use_modes`, `policy_version`, `valid_until`, `lineage`(원출처 집합) | `Tombstone` 차단, 미결 충돌 시 5절 예외 |
| 의미 기억(`Semantic`) | `cycle` | `derived_knowledge` | 모든 입력의 **가장 이른 `valid_until`**과 정책 `ttl_ms` 중 짧은 값 | 모든 입력 `MemoryScope`의 **교집합**. 공집합이면 폐기 | 파생원 1건이라도 차단 시 함께 차단·폐기 |
| 절차 기억(`Procedural`) | `cycle` | `derived_procedure` | `capability_version` 변경·반증(`Refuted`)·근거 상실 시 추천 중단 | 입력 교집합 + 기능 버전·전제 결속 | 차단 계보 포함 시 추천 금지·폐기 |
| 검색·역참조 색인, 캐시, 문맥 요약 | `cycle` | `rebuildable_cache` | 언제든 폐기 가능. 재구축 전 최신 `BlockSnapshot` 선적용 필수 | 원본보다 넓어질 수 없음 | 즉시 무효화·폐기, 금지 항목 건수·순위 미노출 |
| 차단 표지(`Tombstone`, `Revocation`) | 독립 제어 경로 | `control_tombstone` | **만료·망각 금지(영속 단조 유지)**. `block_seq` 공백·단절 불가 | 내용 없음(`lineage_key`, `ScopeMask`, `block_seq`만) | 삭제 불가(복권 방지 핵심) |
| 원장 필수 복구·감사 증거 | `broker` | `ledger_evidence` | 본 문서 보존 기간 정책 **적용 제외**. [원장 형식 계약](ledger-format.md) 관할 | `action_key`·`reservation_id`·`stage_timing_evidence` | 기억 삭제로 제거 금지 |
| 격리 백업·과거 사본 | 백업/격리 경로 | `quarantined_backup` | 사람 승인 폐기 확인 전까지 `residual_pending` 표기 유지 | 직접 조회·자동 복원 금지 | 물리 폐기 확인 전 `deletion_complete: false` |

### 범위 교집합과 최소 수집 규칙

- 파생 기억(`derived_from`)은 모든 입력의 `purpose_id`, `target.id`, `target.generation`, `subject_id`, `policy_version`이 일치하고 `use_modes` 교집합이 비어 있지 않을 때만 생성·사용한다([`MemoryScope::intersect`](../../src/cognition/memory.rs)). 교집합이 비면 즉시 차단한다.
- 원문 대화, 비밀, 실행권 원문, 익스플로잇 입력, 원본 로그 전체는 보존 기간과 무관하게 **기억 계층 저장을 금지**한다.
- 망각(`forgotten`)으로 기본 검색에서 제외한 항목이라도 `Tombstone`이 아닌 한 원본이 남을 수 있으므로 삭제 완료로 보고하지 않는다(`M11`).

## 4. 보존 기준 시간과 단조 시계 규칙

- **현 부팅 판단 신선도**: 동일 `boot_id`의 신뢰 단조 시계로 `observed_at ≤ now < valid_until`을 검사한다([`Observation::is_fresh`](../../src/domain.rs)).
- **부팅 간 보존 기한**: 기준 시간대가 명시된 절대 시각(예: 정책 메타데이터의 UTC)과 단조 시계를 분리한다. 재부팅 시 이전 부팅의 단조 값을 이어 쓰지 않는다.
- **시계 이상 판정(Fail-Closed)**:
  - 시계 판독 실패·역행: 신선도 확인이 필요한 사용은 보류하되, **시계 도약만으로 미결 증거·감사 기록·`Tombstone`을 조기 파기하지 않는다**.
  - 수신 봉투 시각(`received_at`): 전달 진단·수신 순서에만 쓰며 `valid_until` 연장이나 보존 기간 갱신에 쓰지 않는다(`M02`, `M09`, `X18`).
  - `block_seq`와 `confirmed_seq`: 벽시계 역행과 무관하게 단조성을 유지한다(`INV-11`).

## 5. 미결 증거 보존 예외 정책 (`M13`, `X05`)

삭제 요청 대상(`lineage_key`, `target_scope`)이 미결 행동(`Prepared`, `Started`, `Checking`, `Review`)의 필수 복구 증거와 겹치면 자동 삭제를 **즉시 중단**하고 아래 예외 계약을 적용한다.

### 5.1 보존 대상 vs 즉시 차단 대상

| 구분 | 유지(보존)되는 항목 | 즉시 차단(노출 금지)되는 항목 |
| --- | --- | --- |
| 원장/복구 | `action_key`, `contract_version`, `impl_id`, `canonical_request_digest`, `reservation_id`(불명 예약 포함), `stage_timing_evidence`, 체크포인트 | 새 효과 개시(`Prepared → Started`), 후속 제거 호출, 자동 재시도 |
| 기억/검색 | 내용 없는 `Tombstone`·`quarantine_marker` | 삭제 계보의 검색 결과·순위·건수·오류 메시지 노출, 모델 문맥 투입, 절차 추천, 파생 요약 생성·게시 |
| 목표 | 감사 이력과 `Held` 상태(미결 대조 완료 전 종결 금지) | 삭제된 근거만으로 `Dropped`·`Satisfied` 판정 |

### 5.2 인계 및 예외 해제 절차

1. **충돌 탐지 및 반환**: [`evaluate_deletion_request`](../../src/cognition/memory.rs)의 `DeletionOutcome::ConflictHandoff` 계약에 따라 `conflicting_action_ids`, `preserve_keys`, `preserve_reservations`, `quarantine_scope`, `quarantine_lineage`, `deletion_complete: false`, `requires_human_handoff: true`를 생성한다.
2. **내용 없는 격리·인계 기록**: 원문·요약·비밀을 포함하지 않는 식별자만 사람에게 인계한다(아래 6.2절 예시).
3. **예외 유지 조건**: 해당 행동이 `Verified`, `NotRun`, 또는 사람의 대조·조정·잔여 위험 기록을 동반한 `Cancelled`로 종결되고 관련 목표 재심사가 끝날 때까지 필수 복구 증거의 예외 보존을 유지한다.
4. **종결 이후에도 유지되는 제한**: 행동 종결 뒤에도 감사 키·예약 정산·종결 판정은 원장에 남기며, **삭제 계보의 기억 복원·추천·색인 재구축은 영구 차단**한다.
5. **예외 장기화**: 보존 예외 상한(미결정 운영 매개변수)을 초과해도 자동 삭제하지 않고 사람에게 에스컬레이션한다.

## 6. 최신 원장·과거 사본 복원·삭제 기준의 충돌 및 인계 조건

### 6.1 충돌 시나리오별 해결 표

| 충돌 상황 | 우선 기준 | 기억 측 처리 | 원장·목표 측 처리 | 인계 / 완료 판정 | 연계 시험 |
| --- | --- | --- | --- | --- | --- |
| `Verified` 뒤 기억 쓰기 실패 | 원장 | 허용 시에만 재측정 결과로 기록 보완. 이미 삭제 표지된 계보면 보완 금지 | `Verified` 유지, 중복 이동 0, 목표는 실측 재평가 | 보완 실패만으로 이동 재시도 금지 | `S13`, `M15` |
| 기억만 성공, 원장은 `Started` | 원장 | 해당 기억 격리(성공 근거 사용 금지) | `Checking → Review`, 재호출 금지 | 사람 대조 인계 | `M15` |
| 삭제 지시 뒤 삭제 전 정상 사본 복원 | 독립 `BlockSnapshot` | 별도 격리 사본에 최신 `Tombstone`/`Revocation`을 먼저 적용. 새 `MemoryId`로 재수집·재생해도 `lineage_key`로 차단 | 원장은 `(confirmed_seq, confirmed_digest)`와 `block_seq`(`invalidation_seq`와 동일 독립 차단 기준)를 **동일 확정 CAS 비교 조건**에 결합해 검증. **`N+1` 선행 시 낡은 쓰기 0·확정점 불변·성공 응답 금지**, **CAS 선행 시 확정 보존·후속 낡은 효과 차단**. 실패 사례(`N` 확인 → 독립 `N+1` 확정 → 구 원장만 CAS 성공) 명시적 배제 | 미폐기 백업 잔존 시 `residual_pending` 미결 | `M11`, `M12`, `X06` |
| `BlockSeq` 공백·단절·최신값 미확인 | Fail-Closed | 범위 알면 해당 범위 격리, **범위도 모르면 전체 차단**. 과거 사본으로 최신성 인정 금지 | 읽기 전용 복구 또는 집행 차단 | 사람 복구 인계 | `M12`, `X06` |
| 통합 게시·`Prepared → Started`·호출·후속 제거와 삭제 경합 | 직렬화 순서([기억 아키텍처](memory-architecture.md#정정삭제와-새-효과의-순서)) | `BlockFirst`: 낡은 게시/읽기 폐기. `UseFirst`: 게시본 차단·문맥 무효화 | `BlockFirst`: `Prepared → Cancelled`. `UseFirst`: 진행분 안전 정지·격리 후 `Checking → Review` | `Review` 시 인계, 후속 효과 0 | `M14`, `X05` |
| 삭제 범위가 미결 복구 증거와 겹침 | 원장 미결 보존 | 즉시 검색·문맥·파생 차단 | 키·예약·시각 증거 보존, `ledger_quarantine_marker` 기록 | `ConflictHandoff`, `deletion_complete: false` | `M13`, `X05` |
| 망각 항목 포함 색인 재생성 / 원장으로 요약 재작성 시도 | 독립 `BlockSnapshot` | `Tombstone`·`Revocation` 우선 필터링, 삭제 계보 복원 금지 | 종결 판정 불변 | 망각만으로 삭제 완료 금지 | `M11`, `S13` |
| 미폐기 과거 백업·스냅샷 잔존 | 격리 목록 | 논리 차단 유지, 자동 복원 금지 | 원장 복원본도 동일 격리 대조 | `residual_pending`, 물리 파기 미선언 | `X06` |
| P0 중지 중 삭제·복원 요청 | P0 우선([`INV-01`](../adr/0009-system-invariants.md#inv-01)) | 독립 차단·격리 표지 기록은 허용. 자율 통합·색인 재구축·전환 금지 | 읽기 전용 대조·복구 완료 후에도 중지 유지. 사람의 재개 승인 자체를 `(control_seq, stop_generation)` 쌍에 결속하고 **승인 결속 쌍·요청 `(expected_control_seq, expected_stop_generation)`·현재값** 모두를 동일 CAS에서 대조. 새 `stop` 확정(`(C+1, S+1)`)뿐 아니라 다른 제어 변경(`(C, S) → (C+1, S)`)에서도 옛 `(C, S)` 승인 사용 금지(`STALE`가 `CONFLICT`보다 우선, 감사 결속 `bound` 전 `active` 비노출) | 복구 완료와 `resume` 분리 | `S05`, `X22` |

### 6.2 내용 없는 인계·잔존 기록 합성 예시

```json
{
  "record_kind": "deletion_conflict_handoff",
  "schema_version": "1.0",
  "block_seq": "8",
  "lineage_key": { "source_id": "1", "cause_id": "5", "origin_id": "9" },
  "quarantine_scope": {
    "purpose_id": "10",
    "target_id": "501",
    "target_generation": "3",
    "subject_id": "1",
    "use_mode": null
  },
  "conflicting_action_ids": ["40"],
  "preserve_keys": ["key-synth-a01"],
  "preserve_reservations": ["res-synth-009"],
  "deletion_complete": false,
  "requires_human_handoff": true,
  "status": "pending_human_review"
}
```

```json
{
  "record_kind": "backup_residual_record",
  "schema_version": "1.0",
  "backup_id": "backup-synth-pre-delete-01",
  "blocked_through_seq": "8",
  "quarantined": true,
  "auto_restore_allowed": false,
  "physical_purge_state": "residual_pending",
  "deletion_complete": false
}
```

> 주의: 두 기록 모두 **기억 요약(`summary`), 조건(`conditions`), 관찰 값, 원문 대화, 비밀을 절대 포함하지 않는다**.

### 6.3 `X06` 동일 확정 CAS 양 순서 및 실패 사례 대조

| 구분 | 사건 순서 | 기대 판정 | 금지/실패 판정 |
| --- | --- | --- | --- |
| **순서 A** (`N+1` 선행) | 격리 복원·전환 작성자가 `(confirmed_seq=c, block_seq=N)` 검증 → 독립 제어에서 삭제·무효화 `block_seq=N+1` 확정 → 작성자 CAS 시도 | 동일 확정 CAS에서 `N ≠ N+1`로 실패. **낡은 쓰기 `0`건, 확정점 `c` 불변, 성공 응답 금지**. `N+1` 기준으로 재심사하며 백업 잔존 `residual_pending` 유지 | `N`만 확인한 채 구 원장 기준으로 CAS 성공·전환 완료 반환 |
| **순서 B** (CAS 선행) | 작성자의 `(confirmed_seq=c, block_seq=N)` CAS가 `N+1`보다 먼저 통과해 `(c+1, N)` 확정 → 직후 독립 제어에서 `block_seq=N+1` 확정 | 선행 확정 기록과 감사 이력은 **보존**하되, 직후 **후속 낡은 효과(삭제 계보 읽기·재반입·`Prepared → Started`·전환·게시·제거)를 전면 차단**. 진행분은 안전 정지·격리 후 `Checking → Review`, 백업 잔존 `residual_pending` 유지 | 선행 확정을 근거로 삭제 계보 노출·새 ID 재반입 허용 |
| **명시적 실패 사례(배제)** | `block_seq=N` 사전 확인 → 독립 `N+1` 확정 → **구 원장 `(confirmed_seq, confirmed_digest)`만으로 CAS 성공** | **규격 위반(`FAIL`)** — 전환 직전 별도 재검사만 하고 동일 확정 CAS 비교 조건에 `block_seq`(`invalidation_seq`)를 결합하지 않은 낡은 구현은 배제 | — |

## 7. 내용 없는 차단 표지(`Tombstone`)와 파생본 전파 규칙

- **동일 독립 차단 기준**: 본 문서의 `block_seq`([`BlockSeq`](../../src/cognition/memory.rs))와 독립 제어 상태의 `invalidation_seq`는 별개 카운터가 아니라 **정정·삭제·철회 차단 순번과 동일 영향 범위·연속성을 가리키는 같은 기준**이다. 한쪽만 갱신하거나 서로 어긋난 순번으로 교차 판정하지 않는다.
- **최소 필드**([`Tombstone`](../../src/cognition/memory.rs)): `lineage_key` (`source_id`, `cause_id`, `origin_id`), `target_scope` (`ScopeMask`), `block_seq`.
- **금지 필드**: `summary`, `conditions`, 사실 본문, 모델 해석, 도구 응답, 원문 위치(비밀 경로).
- **재반입 차단**: 삭제된 원 관찰 계보가 새 `memory_id`로 재수집되거나 요약·재전송돼도 `lineage_key`가 동일하면 차단한다(`M12`, `X06`).
- **파생본·혼합 요약 전파**: 파생본의 `lineage` 집합에 차단된 `lineage_key`가 **하나라도** 포함되면 혼합 파생본 전체를 차단·폐기한다.
- **역참조 색인 불완전성 대비**: 역참조 색인(`ReverseIndex`)은 재심사 대상을 찾는 보조 수단일 뿐이다. 누락이 의심되거나 색인이 없으면 허용 범위 전체의 `lineage`를 직접 스캔하고 대조 완료 전 사용을 보류한다(`M06`, `X11`).
- **검색 전 선제 필터링**: 주체·목적·대상·사용 방식·`policy_version`·`BlockSnapshot` 검사는 검색·순위·건수 집계 **이전에** 적용한다. 거부된 자료가 순위·건수·오류 메시지에 섞이면 누출 실패다(`M07`).

## 8. 합성 보존 정책 스냅샷 예시

아래 JSON은 Phase 2 합성 시험에서 정책 구조를 표현하기 위한 **비배포 예시**다. 수치와 `approval_state`는 실제 운영 승인 값이 아니다.

```json
{
  "status": "PROPOSED_SYNTHETIC_EXAMPLE",
  "policy_version": "4",
  "approval_state": "pending_human_decision",
  "clock_mode": "synthetic_boot_monotonic_plus_explicit_tz_meta",
  "classes": {
    "volatile_cycle": { "persist": false, "drop_on": ["cycle_end", "model_swap", "p0_stop"] },
    "derived_queue": { "persist": false, "rebuild_from": "open_goals" },
    "episodic_summary": { "persist": true, "ttl_ms": null, "max_records": null, "max_bytes": null, "on_expiry": "mark_forgotten" },
    "derived_knowledge": { "persist": true, "inherit_earliest_valid_until": true, "on_parent_blocked": "block_and_discard" },
    "derived_procedure": { "persist": true, "invalidate_on": ["capability_version_change", "refuted", "parent_blocked"] },
    "rebuildable_cache": { "persist": false, "require_block_snapshot_before_rebuild": true },
    "control_tombstone": { "persist": true, "expire": false, "content_free": true },
    "ledger_evidence": { "governed_by": "docs/architecture/ledger-format.md", "memory_delete_allowed": false },
    "quarantined_backup": { "auto_restore": false, "require_human_purge_confirm": true, "default_physical_state": "residual_pending" }
  },
  "pending_conflict_policy": {
    "unresolved_states": ["Prepared", "Started", "Checking", "Review"],
    "action": "conflict_handoff_preserve_evidence",
    "auto_delete_after_timeout": false,
    "allow_claim_deletion_complete": false
  }
}
```

## 9. ADR·시나리오·불변조건 대조표 (모두 `미실행` 명세)

| ID | 초점 | 계약 절 | 확인할 증거 | 현재 미검증 한계 |
| --- | --- | --- | --- | --- |
| `S04` | 재부팅 복구 검증 | 4, 6.1 | 부팅 간 단조 시계 비혼용, 원장 시각 증거로만 `Verified` | 실제 재부팅 시계 미검증 |
| `S07` | 개시 전·후 단절 | 5, 6.1 | `Prepared`/`Started` 미결 증거 보존, `NotRun` 입증 전 삭제·초기화 금지 | 합성 대역 미구현 |
| `S13` | `Verified` 뒤 기억 실패·색인 재생성 | 3, 6.1 | 원장으로 재평가, 중복 이동 0, 삭제 기억 비복구 | 합성 대역 미구현 |
| `S14` | 원장 연속성·구사본·형식 전환 중단 | 4, 6.1 | `block_seq`와 `confirmed_seq` 독립 대조, 전환 전후 차단 기준 보존 | 합성 대역 미구현 |
| `M11` | 삭제·철회 뒤 망각 포함 색인 재생성 | 2, 3, 6.1, 7 | `Tombstone` 유지, `forgotten`으로 삭제 완료 미선언, 원장 요약 재작성 0 | 합성 대역 미구현 |
| `M12` | 구사본·새 ID 재생·`BlockSeq` 공백 | 4, 6.1, 7 | 새 `memory_id`도 `lineage_key` 차단, 공백 시 격리·전체 차단 | 합성 대역 미구현 |
| `M13` | 삭제 범위와 미결 복구 증거 충돌 | 5, 6.2 | `ConflictHandoff`, 키·예약 보존, `deletion_complete: false`, 인계 기록 | 합성 대역 미구현 |
| `M14` | 통합 게시·`Prepared → Started`·후속 제거 경합 | 6.1 | `BlockFirst`/`UseFirst` 직렬화 결과와 보존·격리 일치 | 합성 대역 미구현 |
| `M15` | 원장-기억 불일치(기억 누락 / 기억만 성공 / 시각 누락) | 6.1 | 기억으로 성공 보충 금지, 불일치 시 `Checking → Review`, 재호출 0 | 합성 대역 미구현 |
| `X03` | 발송 후 구백업 원장 복원 | 6.1 | 구사본 격리, 미결 키·불명 예약 보존, 재전송 0 | 합성 대역 미구현 |
| `X06` | 삭제 원장·백업 잔존·새 ID 재반입 | 3, 6.1, 6.2, 6.3, 7 | 독립 `block_seq`(`invalidation_seq`와 동일 기준) 선적용 및 `(confirmed_seq, confirmed_digest)`+`block_seq` 동일 확정 CAS 양 순서(`N+1` 선행 시 낡은 쓰기 0·확정점 불변·성공 응답 금지 / CAS 선행 시 확정 보존·후속 낡은 효과 차단), 명시적 실패 사례(`N` 확인→`N+1` 확정→구 원장만 CAS 성공) 배제, 새 ID 재반입 차단, `backup_residual_record` `residual_pending` 미결 표기 | 물리 백업 소거 미검증 |
| `X22` | P0 중지↔개시·판독 실패·명시적 재개 | 6.1 | P0 중 자율 통합·복원 전환 차단, 복구 완료와 `resume` 분리, 사람의 재개 승인 자체가 결속된 `(control_seq, stop_generation)` 쌍·요청 `(expected_control_seq, expected_stop_generation)`·현재값 동일 CAS 검증(`(C, S)→(C+1, S)` 옛 승인 사용 금지), 감사 결속(`bound` 전 `active` 비노출)·`STALE`/`CONFLICT` 우선순위·명시적 `resume` 최종 검증 필수 | 실제 OS 독립 중지 미검증 |

### ADR 매핑

- [ADR-0001](../adr/0001-development-stack.md): 외부 저장소/벡터 DB 비강제, 최소 의존성·합성 대역 기준 반영.
- [ADR-0005](../adr/0005-memory-architecture.md): 허용 요약만 지속, 정정·삭제 단조 순번 분리, 삭제 계보 자동 재구성 금지, 물리 삭제 미보장을 2·3·5·7절에 반영.
- [ADR-0009](../adr/0009-system-invariants.md): `INV-01`(P0 지속), `INV-04`(미결 키 보존), `INV-05`(불명 예약 유지), `INV-07`(삭제-원장 분리·충돌 인계), `INV-08`(삭제만으로 자연 해소/성공 금지), `INV-10`(자가 보고 금지), `INV-11`(구사본·시계 역행으로 차단 기준 되돌림 금지).

## 10. 미결정 항목(Phase 3 이관)과 철회·보류 조건

- **미결정(별도 사람 승인 및 ADR 필요)**: 실제 계층별 `ttl_ms`/`max_records`/`max_bytes` 수치, 미결 보존 예외의 에스컬레이션 임계 시간, 불변 백업 물리 파기 또는 암호학적 소거(crypto-shredding) 방식, 적용 가능한 법적/조직적 보존 의무.
- **보류·철회 기준**: 삭제·철회된 자료의 검색·순위·건수·문맥 재노출이 1회라도 발생하거나, 미결 복구 증거가 기억 삭제로 소실되거나, 물리 파기 미확인 상태에서 `deletion_complete: true`가 기록되면 즉시 중지·격리한다. 정책 변경 시 후속 ADR로 이전 차단 기준과 `Tombstone` 승계 방법을 양방향으로 연결한다.
