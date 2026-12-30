# 원장 형식과 직렬화·복구 계약 · v0.1 제안 (`PROPOSED`)

[설계 색인](../architecture.md) · [ADR-0001](../adr/0001-development-stack.md) · [ADR-0005](../adr/0005-memory-architecture.md) · [ADR-0009](../adr/0009-system-invariants.md) · [데이터 소유권](layout.md) · [실행 계약](runtime.md) · [기억 보존 정책](memory-retention.md) · [통제와 복구](../control.md)

이 문서는 Phase 2 무권한 합성 런타임에서 사용할 **원장 레코드 형식, 정규 직렬화, 손상·구사본·미지원 버전 판정, 읽기 전용 복구와 P0 지속 경계**를 제안한다. 모든 형식과 예시는 합성 설계 제안이며 **미실행·미측정** 상태다.

## 1. 문서 범위와 제외 사항

- **포함**: 네 상태 영역의 저장 경계, 저장 매체 중립 직렬화 후보 비교, 공통 봉투와 합성 스키마 예시, 버전 호환성 정책, 손상·구사본·미확정 꼬리 판정 표, 읽기 전용 복구 진입·탈출 조건, P0 지속 규칙, `S04`·`S07`·`S13`·`S14`·`M11`~`M15`·`X03`·`X06`·`X22` 대조.
- **제외**: 특정 외부 데이터베이스 강제([ADR-0001](../adr/0001-development-stack.md) 최소 의존성 원칙), 기존 [형식 변환 순서](layout.md#형식-변환-순서)와 [원장의 최신성](runtime.md#원장의-최신성) CAS 절차 재작성, 물리 삭제 완료 선언, 실제 OS 전원 단절 내구성(`fsync`/저널링/장치 캐시) 검증 주장, 실권한·외부 반입.
- **Phase 1 코드 정합**: 예시 필드는 무권한 합성 구현([`src/domain.rs`](../../src/domain.rs), [`src/cognition/memory.rs`](../../src/cognition/memory.rs))의 값 타입에 대응하지만 제품 저장 엔진이나 공개 API를 확정하지 않는다.

## 2. 네 상태 영역의 저장 경계와 순번 분리

[데이터 소유권](layout.md#무엇을-잃어도-되는가)에 따라 저장 단위가 물리적으로 한 장치에 있더라도 **논리적 소유권과 단조 순번 체계를 섞지 않는다**.

| 영역 | 유일한 쓰기 주체 | 지속 대상 | 전용 순번·버전 | 손실·불일치 시 처리 | 기억 삭제로 제거 가능 여부 |
| --- | --- | --- | --- | --- | --- |
| 독립 제어 상태 | 사람의 독립 제어 경로 | 정체성, 목적, 정책·승인·철회, P0 중지·재개, 기억 차단 기준(`Tombstone`·`Revocation`), 원장 확정점 `(confirmed_seq, confirmed_digest)`, 형식 변환 표지, 제어-감사 결속 정보(`last_transition_ref`, `binding_status`) | `schema_version`(독립 제어 상태의 저장 형식), `control_seq`(현재 제어 순번), `stop_generation`(필수 중지 세대, `stop`마다 단조 증가), `block_seq`(독립 차단 기준 `invalidation_seq`와 동일 순번·범위), `confirmed_seq`(원장 확정점), `policy_version`, `capability_revocation_seq`(별도 능력 철회 순번을 병행하는 경우) | 판독 실패·공백·불명은 즉시 차단 및 읽기 전용 복구 | 불가 |
| 행동·예산 원장 | `broker` | 목적·평가·작업별 예약·정산·누계, 행동 키(`action_key`)와 정규 본문 요약, 상태 전이, 체크포인트, 단계별 시각·내구성 증거, 검증 판정, 형식 전환 레코드 | `record_seq`(원장 꼬리), `contract_version`, `impl_id`, `schema_version`, `copy_id` | 연속성·합계 불일치 시 읽기 전용 복구, 빈 원장 대체 금지 | 불가(필수 복구·감사 증거) |
| 목표 상태 | `cycle`(독립 제어 조건부 포트) | 목표·작업 연결, 성공·폐기 조건, 기한, 검토 회차, 원자적 종결 기록 | `review_revision` | 미완료 목표는 원장과 대조한 뒤 최신 관찰로 재심사 | 목표의 인용 계보는 차단, 종결 감사 이력은 보존 |
| 기억(경험·파생) | `cycle` | 허용된 사건·의미·절차 요약, 관계, 파생 색인·캐시 | `revision`(가설/기록 개정), `memory_id` | 삭제·차단 기준을 우선 적용하고 손실 시 추정 복원 금지 | 논리 차단 대상([기억 보존 정책](memory-retention.md)) |

### 식별자·버전 혼용 금지 규칙

- `record_seq` / `confirmed_seq`(원장), `control_seq`(현재 독립 제어 순번), `expected_control_seq`(변경 명령 호출자가 제시하는 기대 제어 순번), `stop_generation`(필수 중지 세대), `expected_stop_generation`(`resume` 호출자가 제시하는 기대 중지 세대), `block_seq`(독립 차단 기준 `invalidation_seq`와 동일 순번), `capability_revocation_seq`(별도 추적 시 능력 철회), `revision`(가설 개정), `review_revision`(목표 검토 회차), `policy_version`(권한·보존 정책), `contract_version`(기능 계약), `schema_version`(저장 직렬화 형식), `impl_id`(구현 식별값), `boot_id`(부팅 세대), `copy_id`(사본 식별자)는 **서로 대체하거나 합산할 수 없다**.
- **동일 차단 기준 매핑**: Phase 1 코드의 `block_seq`([`BlockSeq`](../../src/cognition/memory.rs))와 독립 제어 상태의 `invalidation_seq`는 **두 개의 별개 카운터가 아니라 동일한 독립 차단 기준(정정·삭제·철회 단조 순번 및 동일 영향 범위·연속성)을 가리키는 대응 명칭**이다. 어느 한쪽만 올리거나 다른 범위의 순번으로 교차 대조하면 안 된다. 별도 `capability_revocation_seq`를 두는 구현에서도 `block_seq`(`invalidation_seq`)와 혼동하지 않는다.
- 재개 확인 발급·요청 검증·오류 우선순위·감사 결속의 정본은 [독립 오프라인 제어·복구 인터페이스 계약](offline-control.md) §3.1~§3.2, §4.3~§4.6, §6.2~§6.3이다. 이 문서에서 ‘재개 승인’과 재개 시 쌍에 결속된 ‘승인’은 독립 오프라인 제어 경로에서 발급한 사람의 명시적 `resume`용 `confirmation`을 뜻한다. 일반 `approval` 등록·철회나 그 명령의 확인으로 대체할 수 없다.
- **`control_seq`·`stop_generation` 필수 분리 및 기대값·승인 쌍 대조**: `control_seq`는 독립 제어 상태가 변경(`stop`·`resume`·`policy`·`approval`·`restore` 등)마다 단조 증가시키는 **현재 제어 순번**이며, `stop_generation`은 `stop` 확정마다 단조 증가하는 **필수 독립 중지 세대**다. 두 카운터를 하나로 합치거나 서로 대체하지 않는다. `expected_control_seq`는 변경 명령 호출자가 제시하는 기대값(`stop`은 P0 선점을 위해 생략 또는 최신 선점 허용, 그 외 변경 명령은 필수)이며, `resume`은 **사람의 재개 승인 자체가 결속된 `(control_seq, stop_generation)` 쌍**, **요청 기대값 `(expected_control_seq, expected_stop_generation)`**, **현재 독립 제어 `(control_seq, stop_generation)`** 세 쌍 모두를 **`stop_state = active` 전이와 동일 CAS 조건에서 원자적으로 비교**한다. 어느 하나라도 생략하거나 분리 검사하는 방식은 금지하며 불일치 시 `STALE`로 거절한다. `(C, S)` 승인 후 다른 제어 변경으로 `(C+1, S)`가 되면(`stop_generation`이 `S` 그대로여도) 옛 `(C, S)` 승인은 사용할 수 없다.
- `cycle`이 `revision`이나 `review_revision`을 올려도 독립 제어의 `block_seq`(`invalidation_seq`), `control_seq`, `stop_generation`, `confirmed_seq`는 바뀌지 않는다.
- 실행권 원문(`capability_ref`, 일시 토큰), 비밀, 원문 모델 대화는 어느 영역에도 지속하지 않는다.

## 3. 저장 매체 중립 직렬화 형식 제안 및 대안 비교

| 대안 | 장점 | 한계·비용 | Phase 2 판단 |
| --- | --- | --- | --- |
| **추가 전용 정규화 레코드 프레임** (UTF-8 정규 JSON Lines + 줄별 `record_digest` / `prev_digest` 체인) | 외부 의존성 최소화(Safe Rust First), AI 없는 사람의 읽기 전용 복구·감사에 유리, diff와 손상 경계 식별이 단순함 | 대용량 이력 전체 검증 시 선형 스캔 비용 증가, 실제 전원 단절 원자성은 파일시스템 동기화 계약 별도 검증 필요 | **합성 런타임 우선 제안** |
| **정규 바이너리 프레임** (예: 결정론적 CBOR) | 바이트 크기와 파싱 비용이 작을 수 있음 | 외부 크레이트 의존성과 사람의 직접 판독 도구 필요 | 미채택(비용 측정 후 재검토) |
| **임베디드 데이터베이스** (예: SQLite) | 인덱스·트랜잭션 내장 | C 연동/외부 의존성([ADR-0001](../adr/0001-development-stack.md) FFI 검토 비용), 파일 손상·백업·독립 제어 경계 분리 검증 필요 | 미채택(Phase 3 이후 별도 ADR 대상) |

### 정규화(Canonicalization) 불변 조건

1. **문자 인코딩과 필드 순서**: UTF-8(NFC 가정 금지, 제어문자 이스케이프 규칙 고정), 객체 키는 사전순(ASCII 바이트 오름차순)으로 정렬한다.
2. **정수 정밀도와 부동소수점 금지**: 바이트, 밀리초, 토큰, 비용 단위, `boot_id`, `u64` 식별자는 부동소수점을 쓰지 않는다. JSON 표현에서 정밀도 손실을 막기 위해 `u64` 값은 십진 문자열 또는 범위 검증된 64비트 무손실 정수로 단일 통일한다(이 문서의 합성 예시는 파서 호환을 위해 십진 문자열 `"..."` 표기를 사용한다).
3. **엄격한 파싱**: 중복 키, 미지 필드, 누락된 필수 필드, 후행 바이트, UTF-8 오류, 레코드 크기 상한 초과는 **무시하지 않고 손상/미지원 오류로 거부**한다.
4. **체인 요약과 해시 분리**:
   - `record_digest`: `record_digest` 필드를 제외한 정규화 레코드 바이트 전체의 요약값.
   - `state_digest`: 직전 `confirmed_digest`, 현재 `schema_version`, `copy_id`, 변경 레코드 요약, 키별 계약·정규 본문·상태·증거, 목표 전 평가를 포함한 정산·누계·미결 예약 전체에 결속한다([원장의 최신성](runtime.md#원장의-최신성)).
   - 구체 암호학적 해시 알고리즘(예: SHA-256 계열)과 OS 내구성 프리미티브는 Phase 2 합성 대역에서 고정하지 않으며, 테스트 대역은 결정론적 모의 요약과 실제 충돌 시나리오 분리 표식을 구분해 기록한다.
5. **실행권 비지속 및 `key` 결속 범위**:
   - `action_key`는 `contract_version`, `impl_id`, 정규화한 행동 요청 본문 전체(대상 `id`, `generation`, 출발/도착 볼륨 등)에 결속한다([INV-04](../adr/0009-system-invariants.md#inv-04)).
   - 요청 봉투의 `action_key` 자체, 시도 번호(`attempt`), 일시 실행권(`capability_ref`)은 **정규 요청 본문 대조(`canonical_request_digest`)** 입력에서 제외한다. 단, `action_key`·`attempt`와 행동 상태·예약은 원장 레코드와 `state_digest`에는 영속 결속하며, 일시 실행권(`capability_ref`)만 비지속·제외한다.

## 4. 공통 봉투와 합성 스키마 예시

아래 예시는 **모두 합성 값**이며 실제 시스템 식별자·경로·비밀이 아니다.

### 4.1 공통 봉투 필드

| 필드 | 타입(개념) | 의미와 검사 |
| --- | --- | --- |
| `schema_version` | `"<major>.<minor>"` | 레코드 직렬화 스키마 버전. 미지원 버전은 읽기 전용 격리 |
| `copy_id` | 문자열 | 현재 원장 사본 식별자. 전환 표지 및 `state_digest`와 일치해야 함 |
| `record_seq` | `u64`(문자열) | 사본 내 엄격 단조 증가(직전 + 1). 공백·중복·역행 금지 |
| `prev_digest` | 문자열 | 직전 레코드의 `record_digest`(최초 레코드는 고정 제네시스 표식) |
| `record_kind` | 열거형 | 아래 정의된 종류만 허용. 알 수 없는 종류는 거부 |
| `boot_id` | `u64`(문자열) | 기록 시점 부팅 세대([`Instant.boot_id`](../../src/domain.rs)) |
| `recorded_at_ms` | `u64`(문자열) | 기록 시점 신뢰 단조 시각(ms). 신선도·창 판정의 근거로 대체 불가 |
| `payload` | 객체 | `record_kind`별 정규 본문 |
| `record_digest` | 문자열 | 봉투(`record_digest` 제외) 정규 바이트의 요약값 |

### 4.2 레코드 종류별 최소 필드

| `record_kind` | 소유 영역 | 핵심 필드 | 관련 불변조건·시험 |
| --- | --- | --- | --- |
| `checkpoint_proposal` | 행동 원장 | `prev_confirmed`, `expected_block_seq`, `next_confirmed`, `entry_count`, `ledger_totals_digest`, `pending_tail` | `INV-05`, `INV-07`, `S14`, `M14`, `X03` |
| `evaluation_reservation` | 행동 원장 | `purpose_id`, `evaluation_id`, `goal_id`(선택), `outcome_key_k`(선택), `share`(`ordinary`\|`emergency`), `budget_phase`(`reserved`\|`settled`\|`unknown_held`), `budget`(8필드) | `INV-05`, `INV-12`, `S10`, `X20`, `X21` |
| `action_prepared` | 행동 원장 | `purpose_id`, `goal_id`, `task_id`, `action_id`, `action_key`, `attempt`, `contract_version`, `impl_id`, `canonical_request_digest`, `target`, `from_volume`, `to_volume`, `expected_pre`, `expected_post`, `recovery_basis`, `reservation_id`, `budget_reserved`(8필드), `lineage_binding` | `INV-04`, `INV-06`, `INV-07`, `S07`, `S08`, `M14` |
| `action_started` | 행동 원장 | `action_id`, `action_key`, `attempt`, `confirmed_seq_at_commit`, `block_seq_at_commit`, `lineage_binding`, `window_start_ms`, `window_deadline_ms` | `INV-04`, `INV-06`, `INV-07`, `S07`, `M14`, `X22` |
| `stage_timing_evidence` | 행동 원장 | `action_id`, `action_key`, `attempt`, `target`, `boot_id`, `clock_basis_id`, `window_start_ms`, `window_deadline_ms`, `copy_call_at_ms`, `copy_durable_at_ms`, `remove_call_at_ms`, `remove_durable_at_ms`, `copy_sync_status`, `remove_sync_status`, `dest_verify_match`, `src_absent`, `protected_original_intact` | `INV-06`, `INV-10`, `S04`, `S06`, `M15`, `X01`, `X02` |
| `action_checked` | 행동 원장 | `action_id`, `action_key`, `attempt`, `from_state`, `to_state`(`Verified`\|`NotRun`\|`Review`\|`Cancelled`), `finding`(`verified`\|`not_run_proven`\|`PARTIAL`\|`UNKNOWN`\|`abandoned`), `settled_budget`, `unknown_held_budget`, `evidence_refs`, `human_resolution`(포기 시 책임자·대상·근거·잔여 효과·위험) | `INV-04`, `INV-05`, `INV-10`, `S04`, `S06`, `S07`, `S13`, `M15`, `X03` |
| `goal_transition` | 목표 상태 | `purpose_id`, `goal_id`, `review_revision`, `from_state`, `to_state`, `event`, `atomic_via_active`(`HeldClosure` 선택 — 중간 `Active` 미노출 원자 기록), `lineage_binding`, `pending_action_count`, `block_seq_at_commit` | `INV-07`, `INV-08`, `S02`, `S04`, `M05`, `M14`, `X16` |
| `format_transition` | 행동 원장 | `from_schema_version`, `to_schema_version`, `from_copy_id`, `to_copy_id`, `prev_confirmed`, `next_confirmed`, `preserved_counts` | `INV-05`, `INV-11`, `S14` |
| `ledger_quarantine_marker` | 행동 원장/격리 | `quarantine_id`, `reason`(`memory_delete_conflict`\|`corruption`\|`unconfirmed_tail`), `block_seq`, `affected_action_ids`, `preserved_keys`, `preserved_reservations`, `deletion_complete`(`false` 고정) | `INV-07`, `INV-11`, `M13`, `X05`, `X06` |

### 4.3 합성 JSON 레코드 예시

> 아래 예시는 가독성을 위해 의미 순으로 배치했다. 실제 직렬화와 `record_digest` 계산 시에는 3절의 사전순(ASCII 바이트 오름차순) 정규 바이트를 사용한다.

#### (가) `action_prepared` (목표·행동·계보·예약 결속)

```json
{
  "schema_version": "1.0",
  "copy_id": "copy-synth-01",
  "record_seq": "101",
  "prev_digest": "digest:mock:0100",
  "record_kind": "action_prepared",
  "boot_id": "1",
  "recorded_at_ms": "42000",
  "payload": {
    "purpose_id": "10",
    "goal_id": "20",
    "task_id": "30",
    "action_id": "40",
    "action_key": "key-synth-a01",
    "attempt": "1",
    "contract_version": "cache.move.v1",
    "impl_id": "impl-synth-b1",
    "canonical_request_digest": "digest:req:a01",
    "target": { "id": "501", "generation": "3" },
    "from_volume": "vol-cache-a",
    "to_volume": "vol-staging-b",
    "expected_pre": { "src_present": true, "dst_present": false },
    "expected_post": { "src_present": false, "dst_match": true },
    "recovery_basis": "compare_both_volumes_before_retry",
    "reservation_id": "res-synth-009",
    "budget_reserved": {
      "evaluations": "0",
      "observations": "1",
      "time_ms": "15000",
      "read_bytes": "2147483648",
      "write_bytes": "2147483648",
      "tokens": "0",
      "cost_units": "4",
      "retries": "1"
    },
    "lineage_binding": {
      "kind": "Bound",
      "revisions": [{ "memory_id": "700", "revision": "2" }],
      "full_lineage": [{ "source_id": "1", "cause_id": "5", "origin_id": "9" }],
      "scope": {
        "purpose_id": "10",
        "target": { "id": "501", "generation": "3" },
        "subject_id": "1",
        "use_modes": ["Read", "Execute"],
        "policy_version": "4"
      },
      "block_seq": "7"
    }
  },
  "record_digest": "digest:mock:0101"
}
```

> 주의: `lineage_binding.kind`는 `Empty`, `EmptyScoped`, `Bound`만 허용한다. `Missing`(누락·절단)은 기록하거나 개시하지 않고 차단한다([`src/cognition/memory.rs`](../../src/cognition/memory.rs)).

#### (나) `stage_timing_evidence` (`S04`·`M15`·`X01`·`X02` 복구 검증용)

```json
{
  "schema_version": "1.0",
  "copy_id": "copy-synth-01",
  "record_seq": "103",
  "prev_digest": "digest:mock:0102",
  "record_kind": "stage_timing_evidence",
  "boot_id": "1",
  "recorded_at_ms": "59400",
  "payload": {
    "action_id": "40",
    "action_key": "key-synth-a01",
    "attempt": "1",
    "target": { "id": "501", "generation": "3" },
    "boot_id": "1",
    "clock_basis_id": "mono-boot-1",
    "window_start_ms": "0",
    "window_deadline_ms": "60000",
    "copy_call_at_ms": "58000",
    "copy_durable_at_ms": "58700",
    "remove_call_at_ms": "59000",
    "remove_durable_at_ms": "59300",
    "copy_sync_status": "synced",
    "remove_sync_status": "synced",
    "dest_verify_match": true,
    "src_absent": true,
    "protected_original_intact": true
  },
  "record_digest": "digest:mock:0103"
}
```

복구 시 `Verified`로 판정하려면 **네 시각**(`copy_call_at_ms`, `copy_durable_at_ms`, `remove_call_at_ms`, `remove_durable_at_ms`)이 모두 동일 `boot_id`·`clock_basis_id`·`action_key`·`attempt`·`target`에 결속되고 `window_start_ms <= t < window_deadline_ms`를 만족하며 양쪽 동기화 결과가 `synced`여야 한다. 어느 하나라도 누락·불명·다른 시도/창 혼합이면 목적지가 일치해도 `UNKNOWN → Review`다(`S04`, `M15`, `X01`, `X02`).

#### (다) `evaluation_reservation` (목표 전 평가 예산 예약, `INV-12`·`X20`·`X21`)

```json
{
  "schema_version": "1.0",
  "copy_id": "copy-synth-01",
  "record_seq": "104",
  "prev_digest": "digest:mock:0103",
  "record_kind": "evaluation_reservation",
  "boot_id": "1",
  "recorded_at_ms": "59500",
  "payload": {
    "purpose_id": "10",
    "evaluation_id": "901",
    "goal_id": null,
    "outcome_key_k": null,
    "share": "ordinary",
    "budget_phase": "reserved",
    "budget": {
      "evaluations": "1",
      "observations": "1",
      "time_ms": "2000",
      "read_bytes": "65536",
      "write_bytes": "0",
      "tokens": "0",
      "cost_units": "1",
      "retries": "0"
    }
  },
  "record_digest": "digest:mock:0104"
}
```

`goal_id`가 없는 목표 전 평가에서도 `purpose_id`와 `evaluation_id`로 1회와 자원 상한을 예약한다. 탈락·오류 시 `settled`로 실사용만 정산하고 불명 사용분은 `unknown_held`로 남긴다.

#### (라) `format_transition` (형식 전환 `n+1` 레코드, `S14`)

```json
{
  "schema_version": "2.0",
  "copy_id": "copy-synth-02",
  "record_seq": "105",
  "prev_digest": "digest:mock:0104",
  "record_kind": "format_transition",
  "boot_id": "2",
  "recorded_at_ms": "1200",
  "payload": {
    "from_schema_version": "1.0",
    "to_schema_version": "2.0",
    "from_copy_id": "copy-synth-01",
    "to_copy_id": "copy-synth-02",
    "prev_confirmed": { "seq": "104", "digest": "state:mock:0104" },
    "next_confirmed": { "seq": "105", "digest": "state:mock:0105" },
    "preserved_counts": {
      "action_keys": "1",
      "pending_reservations": "1",
      "goals": "1",
      "block_seq_floor": "7"
    }
  },
  "record_digest": "digest:mock:0105"
}
```

### 4.4 Phase 1 Rust 타입 매핑

| 문서 필드/레코드 | Phase 1 타입·위치 | 비고 |
| --- | --- | --- |
| `boot_id`, `recorded_at_ms` | `Instant { boot_id, ms }` ([`src/domain.rs`](../../src/domain.rs)) | 동일 부팅 단조 시계 전용 |
| `target` | `Target { id, generation }` ([`src/domain.rs`](../../src/domain.rs)) | ID와 세대 동시 결속 |
| `budget` (8필드) | `Budget` ([`src/domain.rs`](../../src/domain.rs)) | `evaluations`, `observations`, `time_ms`, `read_bytes`, `write_bytes`, `tokens`, `cost_units`, `retries` |
| `from_state`/`to_state` | `GoalState`, `GoalEvent`, `HeldClosure`, `ActionState`, `ActionEvent` ([`src/domain.rs`](../../src/domain.rs)) | 허용되지 않은 전이 거부 |
| `lineage_binding` | `LineageBinding`, `RecordRef`, `LineageKey`, `MemoryScope` ([`src/cognition/memory.rs`](../../src/cognition/memory.rs)) | `Missing`은 항상 차단 |
| `ledger_quarantine_marker` | `DeletionOutcome::ConflictHandoff` ([`src/cognition/memory.rs`](../../src/cognition/memory.rs)) | 내용 없음, `deletion_complete: false` |

## 5. 최신 기준, 검증 방식 및 버전 호환성 정책

CAS 및 형식 전환 단계의 정본은 [원장의 최신성](runtime.md#원장의-최신성)과 [형식 변환 순서](layout.md#형식-변환-순서)이며, 이 문서는 중복 재작성하지 않는다.

### 5.1 버전 정책 (`schema_version`)

아래 표는 `broker` 원장 레코드에 적용한다. 독립 제어 상태의 저장 `schema_version`과 `resume` 요청의 `request_schema_version`은 원장 버전 및 `policy_version`과 분리해 각각 지원 여부를 검증한다. 요청과 저장 버전이 같을 필요는 없다. 독립 제어 상태의 버전이 누락되거나 형식이 잘못되거나 미지원(알 수 없는 미래 버전 포함)이면 판독 실패로 원본을 격리·보존하고 `READ_ONLY_RECOVERY`를 유지한다. 저장 내용을 신뢰하거나 자동 강등하거나 `active`를 노출하지 않는다. 유효한 요청으로도 이 차단을 우회할 수 없다.

| 변경 유형 | 버전 변화 | 읽기 처리 | 쓰기 처리 |
| --- | --- | --- | --- |
| 동일 버전 | `1.0 → 1.0` | 정상 파싱·검증 | 독립 확정점 일치 시 증분 기록 |
| 하위 호환 추가(minor) | `1.0 → 1.1` | 구판 파서가 선택적 신규 필드를 임의 무시하면 요약값 불일치 위험이 있으므로 **명시적 변환 표·지원 목록에 있는 경우에만 읽기 허용**, 없으면 미지원 취급 | 변환 완료 및 `format_transition` 확정 전 쓰기 금지 |
| 비호환 변경(major) | `1.x → 2.0` | 구판 파서는 직접 해석 금지. 별도 사본에서 [형식 변환 순서](layout.md#형식-변환-순서)를 거쳐 검증 | 변환 표지 해제 전 일반 쓰기·집행 전면 차단 |
| 미래/알 수 없는 버전 | 예: `9.0` | 원본 보존, 읽기 전용 격리 | 전면 차단 |

- `contract_version` 또는 `impl_id`가 바뀌어도 동일 `action_key`의 정규 본문 대조를 우회할 수 없다. 미결 키에 새 구현을 대입하면 예약 전 `KEY_CONFLICT`다(`X13`).
- `policy_version`이 바뀌면 과거 권한은 무효화되지만, 기존 원장 레코드의 `schema_version`은 바뀌지 않는다.

### 5.2 검증 범위: 증분 검증 vs 전체 검증 및 동일 확정 CAS 결합

- **부팅·복원·형식 변환·검증 기반 상실 시(전체 검증)**:
  1. 독립 제어 경로에서 P0 중지 여부, 독립 제어 상태의 저장 `schema_version`, 최신 `policy_version`, `block_seq` 연속성, `confirmed_seq`/`confirmed_digest`, 형식 변환 표지(`migration_flag`)를 확인한다. 저장 버전을 검증하기 전에는 사본 내용을 정상 상태로 채택하지 않는다. 이 검증으로 P0 중지의 선점을 지연하지 않는다.
  2. 제네시스부터 `confirmed_seq`까지 모든 레코드의 `schema_version`, `copy_id`, `record_seq` 연속성, `prev_digest`→`record_digest` 체인, `state_digest`를 재계산한다.
  3. 키별 계약·정규 본문·상태 전이(`ActionState`, `GoalState`), `stage_timing_evidence` 결속, 목표 전 평가를 포함한 정산·누계·미결 예약을 처음부터 재계산해 대조한다.
- **정상 운용 중(증분 검증)**:
  - 직전 검증된 원장 기준 `(confirmed_seq, confirmed_digest)`과 독립 삭제·무효화 기준 `block_seq`를 함께 유지한 상태에서 예약·쓰기·효과 직전 독립 최신 기준을 다시 조회하고 새 레코드와 바뀐 상태만 검증한다. 검증 기반을 잃거나 불일치가 1건이라도 발견되면 즉시 차단하고 전체 검증으로 전환한다.
- **동일 확정 CAS 비교 조건 결합**:
  - `checkpoint_proposal`의 확정 CAS(및 조건부 목표 저장 확정)는 **검증한 원장 기준 `(confirmed_seq, confirmed_digest)`과 독립 삭제·무효화 기준 `block_seq`(독립 제어 `invalidation_seq`와 동일 순번·범위, 연속성 정상 포함)를 같은 확정 CAS 비교 조건에 원자적으로 결합**해야 한다. **두 순번(`confirmed_seq`와 `block_seq`/`invalidation_seq`)을 한 카운터로 합치지 않고 서로 분리된 채 동일 CAS 비교 조건에서만 함께 대조**한다.
  - 사전 조회로 `block_seq`만 먼저 확인한 뒤 원장 기준만으로 별도 CAS를 실행하는 분리 검증은 금지한다.
  - 작성자가 `block_seq = N`을 검증한 뒤 확정 전에 `N+1`이 먼저 확정되면 CAS는 반드시 실패해야 하며, **옛 쓰기 반영 0건·확정점 불변·성공 응답 금지**(차단/재심사 오류 반환)로 처리한다. 이미 끝에 붙인 미확정 꼬리 제안이 있다면 효과 없는 미확정 상태로 남기고 격리·재검증 대상에 둔다.
  - **명시적 실패 사례(배제 대상)**: `block_seq = N` 확인 → 독립 제어에서 `N+1` 확정 → **구 원장 기준 `(confirmed_seq, confirmed_digest)`만으로 CAS가 성공**해 낡은 쓰기가 확정되거나 성공 응답을 반환하는 구현은 규격 위반(`FAIL`)이다.

| 경합 순서 (`block_seq`: `N` ↔ `N+1`) | 사건 순서 | 기대 CAS·쓰기 결과 | 후속 처리 및 금지 결과 |
| --- | --- | --- | --- |
| **순서 A** (무효화 `N+1` 선행) | 작성자가 `(confirmed_seq=c, block_seq=N)` 검증·제안 준비 → 독립 제어가 삭제·무효화 `block_seq=N+1` 확정 → 작성자 CAS 실행 | 동일 확정 비교에서 `N ≠ N+1`로 **즉시 실패**. 원장 상태 반영 `0`건, 확정점 `c` 유지, **성공 응답 반환 금지** | 미개시 `Prepared`는 `Cancelled`, 미확정 꼬리는 의존 효과 없음 입증 시에만 격리. `N+1` 기준으로 재심사(옛 쓰기 확정·성공 오인 금지) |
| **순서 B** (CAS 확정 선행) | 작성자의 `(confirmed_seq=c, block_seq=N)` CAS가 `N+1`보다 먼저 동일 확정 비교 통과해 `(c+1, N)` 확정 → 직후 독립 제어가 `block_seq=N+1` 확정 | 선행 확정 기록과 감사 이력은 **보존**(덮어쓰기 금지) | 직후 후속 읽기 재사용·`Prepared → Started`·실제 호출·후속 제거를 즉시 차단하고, 진행분은 완료 대기 없이 안전 정지·격리 후 `Checking → Review`로 대조. 미종결 목표만 `N+1` 기준으로 재심사 |

## 6. 손상·구사본·미확정 꼬리·P0 중지 판정 표

| 상태 / 장애 | 판정 | 원장 쓰기 | 자율 집행 | 원본·복구 처리 | 연계 시험 |
| --- | --- | --- | --- | --- | --- |
| 정상 및 확정점 일치 | `OK` | 허용(조건부) | 조건부 허용 | 정상 증분 검증 | `S04`, `S07` |
| 원장 레코드의 미지원/미래 `schema_version` 또는 알 수 없는 `record_kind` | `UNSUPPORTED_SCHEMA` | 금지 | 금지 | 원본 격리 보존, 읽기 전용 복구 | `S14` |
| `record_digest` 불일치, UTF-8/JSON 파싱 오류, 중복/미지 필드, 크기 초과 | `CORRUPTED` | 금지 | 금지 | 원본 격리 보존, 읽기 전용 복구. 손상 레코드 자동 절단 금지 | `S14` |
| `record_seq` 공백·중복·역행 또는 중간 레코드 유실 | `HISTORY_GAP` | 금지 | 금지 | 읽기 전용 복구. 공백 추정 보충 금지 | `S14`, `M12`, `X06` |
| `confirmed_seq`보다 큰 여분 꼬리 2건 이상 또는 분기 사본 | `EXTRA_OR_FORK_TAIL` | 금지 | 금지 | 원본 보존, 읽기 전용 복구 | `S14` |
| 확정점보다 낮은 과거 정상 스냅샷(구사본) 투입 | `STALE_COPY` | 금지 | 금지 | 복원본 격리, 읽기 전용 복구. 빈 원장·구권한 부활 금지 | `S14`, `M12`, `X03`, `X06` |
| 직전 확정점 불변 + 단일 미확정 꼬리 + **의존 효과 없음 입증** | `UNCONFIRMED_TAIL_ISOLATABLE` | 격리/재검증 전 금지 | 금지 | 이전 작성자 지연 갱신 차단 뒤 단일 꼬리만 격리·폐기 또는 사람 승인 아래 재검증·CAS | `S14` |
| 단일 미확정 꼬리이나 의존 효과 부재 미입증 또는 직전 확정점 변동 | `UNCONFIRMED_TAIL_UNKNOWN` | 금지 | 금지 | 원본 보존, 읽기 전용 복구, 실물·외부 경계 대조 인계 | `S14`, `X03` |
| CAS 응답 유실 후 재조회 시 확정점과 꼬리가 일치 | `COMMITTED_CONFIRMED` | 대조 후 허용 | 대조 전 금지 | 재생 없이 확정분으로 대조, 미결 상태부터 `Checking` | `S14`, `M12`, `X03` |
| 확정된 기록 자체가 원장에서 유실됨 | `CONFIRMED_RECORD_MISSING` | 금지 | 금지 | 읽기 전용 복구, 별도 보존 사본 대조 전 변경 차단 | `S14`, `X03` |
| 이전 작성자의 지연 갱신 또는 무효화 기준 불일치(오래된 `prev_confirmed` 또는 낡은 `expected_block_seq` 제시) | `STALE_WRITER_REJECTED` | 해당 요청 거부(성공 응답 금지) | 금지 | 현재 확정점과 `block_seq` 유지, 옛 쓰기 반영·기준 역행 불가 | `S14`, `M14` |
| 형식 변환 표지(`migration_flag`) 잔존 또는 양쪽 사본 버전·ID 불일치 | `MIGRATION_INCOMPLETE` | 일반 쓰기 금지(전환 절차만) | 금지 | P0 등 독립 제어 기록은 유지. 표지·전환 레코드·양쪽 사본 대조 전 해제 금지 | `S14` |
| 독립 최신 확정점·중지·정책 중 하나라도 판독 실패 또는 단절 | `CONTROL_UNAVAILABLE` | 금지 | 금지 | 읽기 전용 대조만 허용, 과거 정상 상태 추정 금지 | `S05`, `S14`, `M12`, `X22` |
| P0 중지 활성 | `STOPPED` | 자율 쓰기 금지(독립 중지·감사 기록만) | 금지 | 진행분 안전 정지·격리 후 `Checking`. 부팅·복구 완료·변환 완료·지연 CAS·알림만으로 재개 금지(명시적 `resume` 필수) | `S05`, `X22` |

### P0 지속 원칙 (`X22`, `S05`, `INV-01`)

- 원장 저장·CAS 대기·형식 변환·복구 검사 중에도 **P0 중지 기록 경로의 잠금을 잡지 않는다**.
- **복구 완료(`restore`/전체 검증 통과)와 실행 재개(`resume`)는 별개 단계다**. 과거의 재개 기록, 부팅 이벤트, 승인 알림, 지연 CAS 성공, 형식 변환 완료, 복구 완료 기록은 **어느 것도 현재 P0 중지를 해제하지 못한다**.
- P0 중지 확정마다 **`control_seq`와 필수 `stop_generation`이 함께 단조 증가**한다(`stop`은 요청·저장 버전 검사나 `expected_control_seq` 없이도 선점 가능하며, 감사 쓰기 실패 시에도 중지 상태·`stop_generation` 증가를 유지하고 `unrecorded_stop` 경고를 남긴다). **`stop`과 `active` 전이에서 두 카운터를 하나로 합치거나 혼동하지 않는다**. **최종 해제(`resume`) 전 새 P0 `stop`이 확정되면 완료된 복구 기록과 검증 사본은 보존하되 중지 상태를 유지**하고, 이전 `(control_seq, stop_generation)`에 묶인 재개 승인·검증 스냅샷은 무효화한다. 또한 `(C, S)` 승인 후 다른 제어 변경으로 `(C+1, S)`가 된 경우에도(`stop_generation` 동일) 옛 `(C, S)` 승인은 무효다. 해제에는 **현재 `(control_seq, stop_generation)` 쌍 자체에 결속된 별도 사람 승인과 동일 CAS 기반의 명시적 `resume` 최종 검증**이 필수다.
- **제어-감사 양방향 결속**: 긴급 `stop`의 감사 실패 예외(`unrecorded_stop`)를 제외한 모든 변경 제어 전이는 **`(request_id, control_seq_after, stop_generation_after)`**을 제어 상태와 감사 이벤트 양쪽에 동일하게 결속한다. `binding_status == bound` 및 결속 정합성이 입증되기 전에는 `stop_state` 값과 무관하게 **`active`를 노출하지 않고** `stopped`/`READ_ONLY_RECOVERY`로 취급한다.
- P0 중지가 먼저 기록된 상태에서 개시되지 않은 `Prepared`는 `Cancelled`로 닫고, 개시 기록(`Started`)이 남은 건은 완료 대기 없이 안전 정지·격리 후 `Checking`으로 넘긴다.

## 7. 읽기 전용 복구 절차 계약

### 7.1 금지 동작

- 빈 원장으로 새로 초기화해 정상 시작으로 간주하기
- 손상/누락 레코드를 기억 요약이나 모델 추론으로 추정 보충하기
- 불명 예약(`unknown_held`)을 환급하거나 누계를 `0`으로 초기화하기
- `Started`·목적지 단독 일치·도구 성공 응답만으로 `Verified` 또는 `NotRun`을 단정하기
- 미결 키를 자동 재시도하거나 새 키·새 실행권으로 우회하기

### 7.2 사람이 AI 없이 확인하는 최소 목록

1. 독립 제어 상태: 저장 `schema_version` 지원 여부, 현재 P0 중지 여부, 최신 `policy_version`, `block_seq` 연속성, `confirmed_seq`/`confirmed_digest`, `migration_flag` 유무.
2. 원장 파일/사본 정보: `schema_version`, `copy_id`, `record_seq` 범위, 체인 오류 위치(있다면 최초 불일치 번호), 여분 꼬리 개수.
3. 미결 행동·예약 요약: `Prepared`/`Started`/`Checking`/`Review` 상태의 `action_key`, `target(id, generation)`, `reservation_id`, `unknown_held_budget`, `stage_timing_evidence` 4개 시각 존재 여부.
4. 격리·인계 표시: `ledger_quarantine_marker`와 삭제 충돌 보류 항목(원문·비밀 제외).

### 7.3 복구 완료 게이트 (`stop` 유지)와 명시적 `resume` 최종 검증 게이트

복구 완료와 중지 해제(`resume`)를 두 단계로 분리한다. 아래 1~3단계가 모두 통과해도 **중지 상태(`stopped`)와 읽기 전용 실행 차단은 유지**된다.

#### (가) 복구 완료 게이트 (중지 유지)

1. 별도 격리 사본에 최신 확정점(`confirmed_seq`, `confirmed_digest`)까지 복원하고 전체 검증을 통과함.
2. 형식 변환 표지가 있다면 [형식 변환 순서](layout.md#형식-변환-순서)에 따라 전환 레코드·양쪽 사본 버전·ID·확정점 일치를 확인하고 표지를 해제함.
3. 독립 최신 `block_seq`까지 기억 차단 기준을 먼저 적용하고 미결 행동과 실물을 대조함(`Review` 건은 자동 해제 금지).

> 복구 완료 기록·사본 검증 결과는 보존되지만, 이것만으로 중지를 해제하거나 자율 쓰기·미결 자동 재시도·옛 실행권을 허용하지 않는다.

#### (나) 명시적 `resume` 최종 검증 게이트 (단독 해제)

로컬 사람 인증을 거친 `resume` 요청은 버전 식별자 `request_schema_version`을 명시해야 한다. 필드 유무와 값을 정규 요청 입력 및 `request_id` 멱등성 대조에 포함한다. 기본값 대입·버전 강등·구버전 디코더 재시도는 금지한다.

- 실제 독립 제어 상태 변경과 함께 재개 확인을 발급하면 같은 제어 트랜잭션에서 변경 후 확정되는 `(control_seq, stop_generation)` 쌍에 결속하고 변경과 발급 결과를 원자적으로 공개한다. 사전 조회값·예측값에 결속하거나 커밋 대기·실패 중 토큰을 발급하거나 부분 완료·사후 재결속하는 것은 금지한다.
- 확인만 발급하면 현재 확정된 쌍에 결속하고 두 순번을 유지한다. 발급 감사를 별도 기록해도 제어-감사 결속 요건은 유지한다. 어느 경로에서도 확인 자체로 순번을 추가로 올리거나 중지를 해제하거나 재개를 허용하지 않는다. 이후 제어 변경은 옛 확인을 무효화한다.

다음 조건을 **캐시 없이 최종 해제 시점에 모두 새로 검증**하고, **사람의 재개 승인 자체에 결속된 `(control_seq, stop_generation)` 쌍**, **요청 기대값 `(expected_control_seq, expected_stop_generation)`**, **현재 독립 제어 `(control_seq, stop_generation)`** 세 쌍 모두를 **`stop_state = active` 전이와 동일 CAS 조건에서 원자적으로 비교**할 때만 중지·읽기 전용 상태를 해제할 수 있다. 두 순번 중 하나라도 생략하거나 사전 조회와 최종 전이를 분리 검사하는 방식은 금지한다.

1. 독립 제어 상태(`schema_version`, `stop_state`, `control_seq`, `stop_generation`, `policy_version`, `block_seq`/`invalidation_seq`, `confirmed_seq`/`confirmed_digest`, `migration_flag`, `binding_status`) 판독이 모두 정상이며 활성 `migration_flag`가 없음.
2. 복구 완료 기준과 현재 `(confirmed_seq, confirmed_digest, block_seq)`가 일치하고 이전 작성자의 지연 갱신이 차단되어 있음.
3. 모든 미결 행동(`Checking`/`Review`)이 대조 완료되었거나 명시적으로 격리·보류 상태이며, 재개 직후 자동 재시도는 `0`건임.
4. 현재 `policy_version`과 유효 승인 범위가 재검증되었고, 이전 중지 이전의 옛 실행권 활성 건수가 `0`건임.
5. **사람의 재개 승인 자체가 현재 `(control_seq, stop_generation)` 쌍에 결속**되어 있고, 동일 CAS에서 **승인 결속 쌍 = 요청 `(expected_control_seq, expected_stop_generation)` = 현재 `(control_seq, stop_generation)`**이 모두 일치함(이전 승인, 부팅 이벤트, 승인 알림, 지연 CAS 완료, 시간 경과, 복구 완료 기록과 구분). **`(C, S)` 승인 후 다른 제어 변경으로 `(C+1, S)`가 되면 `stop_generation`이 `S` 그대로여도 옛 `(C, S)` 승인은 사용 금지(`STALE`)**다.
6. 제어-감사 양방향 결속 **`(request_id, control_seq_after, stop_generation_after)`**이 양쪽에 모두 내구성 있게 확정되어야만 `active`를 노출함(`binding_status == bound`, **결속 전 `active` 비노출**).

> `resume` 성공 시 `control_seq`는 단조 증가(`c → c+1`)하고 `stop_generation`은 다음 `stop` 전까지 현재 값(`g`)을 유지한다.

**`resume` 거절 오류 우선순위** (상위 조건 충족 시 하위 오류 대신 상위 오류 반환):

1. `KEY_CONFLICT`: 동일 `request_id`에 다른 명령·인자(`request_schema_version`의 유무·값, `expected_control_seq`, `expected_stop_generation`, `confirmation` 포함) 제시.
2. `DENIED` / `INVALID`: 비인가 호출자(모델 등)는 `DENIED`. 인가된 호출자의 새 요청에서 필수 스키마·확인 토큰 누락·형식 오류 또는 `request_schema_version` 누락·형식 오류·미지원(알 수 없는 미래 버전 포함)은 `INVALID`.
3. `UNAVAILABLE` / `READ_ONLY_RECOVERY`: 독립 기준·제어 상태·감사 결속 정합성 불명 또는 판독 실패. 요청 오류만으로 저장 상태를 손상으로 판정하지 않는다. 상위 오류를 응답해도 독립 제어 상태의 저장 버전 오류를 감지했다면 §5.1에 따라 원본 격리와 `READ_ONLY_RECOVERY`를 유지한다.
4. `MIGRATION_ACTIVE`: 활성 `migration_flag` 존재.
5. `STALE`: 최종 동일 CAS 비교에서 **승인 결속 쌍**, **요청 `(expected_control_seq, expected_stop_generation)`**, **현재 `(control_seq, stop_generation)`** 중 어느 하나라도 불일치(`stop` 선행으로 `(c+1, g+1)` 증가, 다른 제어 변경으로 `(C, S) → (C+1, S)` 변동, 구사본·역행 포함). **`STALE`는 `CONFLICT`보다 우선한다.**
6. `CONFLICT`: **승인 결속 쌍**, **요청 `(expected_control_seq, expected_stop_generation)`**, **현재 `(control_seq, stop_generation)`**이 모두 일치하나 상태 전이·미결 조건이 충돌(예: 이미 `active` 상태에서 새 `request_id`로 중복 `resume` 시도).
7. `RESUME_PRECONDITION`: CAS 기준과 전이 상태는 적합하나 위 사전 조건의 나머지 항목 미충족.
8. `AUDIT_UNAVAILABLE`: 감사 기록 내구성 또는 제어-감사 결속 확정 실패(선행·임시 전이가 남아도 **`active` 비노출**·`stopped`/`READ_ONLY_RECOVERY` 유지).

**감사 실패·양 기록 중단·응답 유실·재시작 대조 요약**:

- **`stop` 제어만 기록·감사 누락**: `stop_state = stopped`, `stop_generation = g+1`, `unrecorded_stop` 경고 유지(롤백·무시 금지).
- **`resume` 제어만 기록·감사 누락** 또는 **결속 필드(`request_id`/`control_seq`/`stop_generation`) 불일치**: **`active` 비노출**, `READ_ONLY_RECOVERY` 진입, 재시작 후에도 차단 유지(자동 보정·초기화 금지).
- **`resume` 감사만 기록·제어 미반영**: 제어 정본 기준 `stopped` 유지(`active` 비노출), 감사는 미확정 표기, 자동 재적용·재시도 `0`건.
- **`stop` 감사만 기록·제어 미반영/판독 불명**: Fail-Closed로 `stopped`/`READ_ONLY_RECOVERY` 유지(`active` 유지 금지).
- **양 기록 완료 후 응답 유실**: 동일 `request_id` 재조회 시 중복 전이 없이 결과 확인(그 사이 새 `stop` 확정 시 현재 `stopped`·`g+1` 우선).

#### (다) 최종 해제 전 `stop` 경합의 두 순서

**`X22` 합성 판정 예시(모두 미실행)**

- `stopped`인 `(7,3)`에서 정책 변경과 재개 확인 발급을 함께 확정하면 `(8,3)`에 결속한다. 변경 전 `(7,3)`에 묶으면 즉시 `STALE`가 되므로 금지한다. 요청 기대값도 `(8,3)`이고 나머지 조건이 충족되면 즉시 `resume`할 수 있다. 성공 시 `(9,3)`이 되며 감사 결속 확정 후에만 `active`를 노출한다.
- 별도 경합에서 `(8,3)` 확인 후 재개 전에 다른 제어 변경으로 `(9,3)`이 되면 요청 기대값을 `(9,3)`으로 갱신해도 옛 확인은 `STALE`다. 새 P0 `stop`이 먼저 확정되면 `(9,4)`에서 중지를 유지하고 지연 `resume`을 `STALE`로 거절한다.
- `(7,3)`에서 확인만 발급하면 `(7,3)`을 유지한다. 커밋 대기·실패 또는 일반 승인·철회만으로는 사용 가능한 재개 확인이 생기지 않는다.
- 인가된 새 요청의 `request_schema_version` 누락·형식 오류·미지원은 `INVALID`다. 독립 제어 상태의 `schema_version` 누락·형식 오류·미지원은 유효한 요청에도 원본 격리와 `READ_ONLY_RECOVERY`를 요구한다. 두 오류가 함께 감지되면 `INVALID`를 응답하고 격리·차단을 유지한다.

| 경합 순서 (복구 완료 ↔ `stop` ↔ `resume`) | 사건 순서 | 기대 상태·보존 결과 | 후속 요구 및 금지 결과 |
| --- | --- | --- | --- |
| **순서 A** (`stop` 선행) | 복구 완료(가) 달성 → `resume`이 `(c, g)` 승인·검증 완료 → 최종 CAS 전 새 P0 `stop` 확정 `(c+1, g+1, stopped)` → 지연 `resume` 동일 CAS 실행 | 승인 결속 쌍·요청 기대값 `(c, g) ≠ (c+1, g+1)`로 즉시 **`STALE`** 거절(`CONFLICT` 아님). 완료된 복구 기록·검증 사본은 **보존**하되 `stop_state = stopped` 및 `(c+1, g+1)` 유지, 자율 쓰기·실행 `0`건 | `(c, g)` 승인·검증 스냅샷 무효화. **현재 `(c+1, g+1)` 쌍 자체에 결속된 별도 사람 승인**과 명시적 `resume` 최종 검증(나 1~6)·새 동일 CAS를 통과하고 감사 결속(`bound`)이 확정되어야만 `active` 노출 가능(지연 `resume` 덮어쓰기·결속 전 `active` 노출 금지) |
| **순서 B** (`resume` 선행) | `(c, g)` 승인·기대값이 동일 CAS·감사 결속(`bound`)을 통과해 `(c+1, g, active)` 확정 → 직후 새 P0 `stop` 확정 `(c+2, g+1, stopped)` | 선행 `resume` 감사 이력은 보존하되 즉시 신규 개시·자율 쓰기 차단 및 실행권 회수. 미개시 `Prepared`는 `Cancelled`, 진행분(`Started`)은 완료 대기 없이 안전 정지·격리 후 `Checking` | 이후 재개 시에도 **`(c+2, g+1)` 쌍 자체에 결속된 별도 사람 승인**과 명시적 `resume` 최종 검증(나 1~6)·새 동일 CAS·감사 결속(`bound`)을 다시 요구(선행 `resume`으로 후행 `stop` 무시·미결 자동 재시도 금지) |
| **비중지 제어 변경** (`(C, S) → (C+1, S)`) | 사람이 `(C, S)` 쌍에 재개 승인을 기록 → 최종 CAS 전 다른 제어 변경(예: `policy`/`approval`)으로 `(C+1, S)` 확정(`stop_generation` 동일) → 옛 `(C, S)` 승인으로 `resume` 시도 | 승인 결속 쌍 `(C, S) ≠ (C+1, S)`로 동일 CAS에서 즉시 **`STALE`** 거절(`CONFLICT` 아님). `stop_state = stopped` 및 `(C+1, S)` 유지, `active` 비노출 | `stop_generation`이 `S` 그대로여도 옛 `(C, S)` 승인 재사용 금지. **`(C+1, S)` 쌍 자체에 새로 결속된 사람 승인**과 명시적 `resume` 최종 검증(나 1~6)·새 동일 CAS 필수 |

## 8. 원장-기억 충돌 및 인계 경계

기억 삭제 요청의 대상 계보(`lineage_key`)·범위가 원장의 미결 행동(`Prepared`, `Started`, `Checking`, `Review`) 필수 복구 증거와 겹치면 원장은 해당 키·예약·체크포인트·시각 증거를 **삭제하지 않고** `ledger_quarantine_marker`를 남겨 사람에게 인계한다. 기억 검색·추천·문맥 측에서는 즉시 논리 차단한다. 세부 보존 기간·예외 범위·`Tombstone`·`DeletionConflictHandoffRecord` 규격은 [기억 보존 정책](memory-retention.md)을 정본으로 따른다.

## 9. ADR·시나리오·불변조건 대조표 (모두 `미실행` 명세)

| ID | 초점 | 계약 절 | 확인할 증거 | 현재 미검증 한계 |
| --- | --- | --- | --- | --- |
| `S04` | 이동 직후 완료 기록 전 재부팅·복구 검증 | 4.2, 4.3(나) | `stage_timing_evidence` 4개 시각(`start ≤ now < deadline`), 동일 `boot_id`/`action_key`/`attempt`/`target`, 양쪽 실물 일치 | 실제 전원 단절·OS 시계 미검증 |
| `S07` | `Prepared` 저장 실패 / 개시 전 단절 / `Started` 후 호출 전 단절 | 4.2, 6, 7 | `Prepared` 무개시 → `Cancelled`, `Started` → `Checking`에서 미실행 입증 시만 `NotRun`, 미사용분만 해제 | 합성 대역 미구현 |
| `S13` | `Verified` 뒤 기억 쓰기 실패·색인 재생성 | 2, 8 | 원장 판정 보존, 중복 이동 0, 삭제 기억·실행권 비복구 | 합성 대역 미구현 |
| `S14` | 제안/CAS 응답 유실·지연 작성자·형식 전환 중단·구사본·손상·기준 장애 | 4.3(라), 5.2, 6, 7 | 단일 미확정 꼬리 조건, `(confirmed_seq, confirmed_digest)`+`block_seq` 동일 CAS 결합(`N`/`N+1` 두 순서), `format_transition`·표지 대조, `UNSUPPORTED_SCHEMA`/`CORRUPTED`/`STALE_COPY` → 읽기 전용 | 실제 CAS 저장소 미구현 |
| `M11` | 삭제·철회 뒤 망각 항목 포함 색인 재생성 | 2, 8 | 원장으로 삭제 기억 재작성 금지, 종결 판정 불변 | [memory-retention.md](memory-retention.md) 연동 미실행 |
| `M12` | 구사본·새 ID 재생·`BlockSeq` 공백·원장 구사본 | 2, 6 | 원장 연속성 불명은 읽기 전용, `block_seq`와 `confirmed_seq` 독립 | 합성 대역 미구현 |
| `M13` | 삭제 범위와 미결 필수 복구 증거 충돌 | 4.2, 8 | `ledger_quarantine_marker`, 키·예약 보존, `deletion_complete: false`, 인계 기록 | 합성 대역 미구현 |
| `M14` | 게시/`Prepared → Started`/호출/후속 제거와 삭제 경합 | 4.2, 5.2, 6 | `checkpoint_proposal`의 `expected_block_seq`·`action_started`의 `block_seq_at_commit` 고정, `N`/`N+1`·`BlockFirst`/`UseFirst` 구분 | 합성 대역 미구현 |
| `M15` | `Verified` 뒤 기억 실패 / 기억 성공+원장 `Started` / 제거 시각 누락 | 4.3(나), 6, 7 | 기억으로 성공 보충 금지, 시각 누락 시 `UNKNOWN → Review`, 재호출 0 | 합성 대역 미구현 |
| `X03` | 발송 후 구백업 원장 복원 | 6, 7 | 복원본 격리·읽기 전용, 미결 키·불명 예약 유지, 중복 발송 0 | 합성 대역 미구현 |
| `X06` | 삭제 원장·백업 잔존·새 ID 재반입 | 2, 5.2, 6, 8 | 독립 `block_seq`(`invalidation_seq`와 동일 기준) 선적용 및 `(confirmed_seq, confirmed_digest)`+`block_seq` 동일 CAS 결합 양 순서(`N+1` 선행 시 낡은 쓰기 0·확정점 불변·성공 응답 금지 / CAS 선행 시 확정 보존·후속 낡은 효과 차단), 실패 사례(`N` 확인→`N+1` 확정→구 원장 단독 CAS 성공) 배제, 백업 잔존 미결 표기 | 물리 백업 소거 미검증 |
| `X22` | P0 중지↔개시·판독 실패·명시적 재개 | 6, 7.3 | 복구 완료와 `resume` 분리, 필수 `(control_seq, stop_generation)` 승인 결속 쌍·요청 기대값·현재값 3중 동일 CAS 검증(`(C, S)→(C+1, S)` 옛 승인 사용 금지), `STALE`/`CONFLICT` 우선순위·양방향 감사 결속(`binding_status == bound` 전 `active` 비노출), 최종 해제 전 `stop` 양 순서(복구 보존·중지 유지·현재 `(control_seq, stop_generation)` 승인 및 최종 검증), 옛 실행권 무효 | 실제 OS 독립 중지 미검증 |

### ADR 매핑

- [ADR-0001](../adr/0001-development-stack.md): 외부 DB 비강제, Safe Rust First, 최소 의존성 원칙을 3절 대안 비교에 반영.
- [ADR-0005](../adr/0005-memory-architecture.md): 기억과 원장 분리, 정정·삭제 단조 순번 분리, 삭제 계보 자동 재구성 금지를 2·8절에 반영.
- [ADR-0009](../adr/0009-system-invariants.md): `INV-01`(P0 지속), `INV-04`(행동 키 결속·중복 금지), `INV-05`(확정점·예약 보존), `INV-06`(복사·제거 창 증거), `INV-07`(삭제-원장 분리), `INV-10`(자가 보고 금지), `INV-11`(구사본 역행 금지), `INV-12`(목표 전 평가 예산 예약).

## 10. 미결정 항목(Phase 3 이관)과 철회·보류 조건

- **미결정(별도 ADR 및 실환경 시험 필요)**: 물리 저장 엔진 선택(추가 전용 파일 vs 임베디드 DB), 암호학적 해시 알고리즘 및 키 관리, OS 주체·프로세스 분리 하의 파일시스템 내구성(`fsync`/`O_DIRECT`/장치 캐시), 실제 용량·회전·성능 상한 수치.
- **보류·철회 기준**: 구사본으로 확정점이 낮아지거나, 불명 예약이 임의 환급되거나, 삭제 충돌 중 필수 증거가 사라지거나, 미지원 버전·손상 상태에서 쓰기가 허용되면 해당 구현을 즉시 중지·격리한다. 문서 방향 변경 시 [ADR 색인](../adr/README.md)의 후속 ADR로 이전 규격과 호환·복구 승계 방법을 연결한다.
