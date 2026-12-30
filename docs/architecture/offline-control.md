# 독립 오프라인 제어·복구 인터페이스 계약 · v0.1 제안

상태: `PROPOSED` · Phase 2 모의 실행 런타임 설계 후보 · 무권한 합성 대역 한정 · **미실행**

관련 이슈: `#38` (이관 `#9` 잔여, 선행 `#29` 완료) · 연결 문서: [권한과 복구](../control.md) · [한 주기의 실행 계약](runtime.md) · [디렉터리와 데이터 소유권](layout.md) · [ADR-0002](../adr/0002-runtime-boundaries.md) · [ADR-0009](../adr/0009-system-invariants.md)

## 1. 목적·범위·제외 범위

### 1.1 목적

이 문서는 모델·`cycle`·`broker`가 멈추거나 응답하지 않고 원장 쓰기와 평가 예산이 막힌 상황에서도, 사람이 독립 경로로 시스템을 중지·점검·대조·조정·복원·재개할 수 있는 오프라인 제어·복구 인터페이스의 논리 계약을 정의한다. 대상은 Phase 2 무권한 합성 대역의 설계 후보다. [권한과 복구](../control.md)의 기존 P0 계약을 재작성하지 않고, 그 위에 구체적인 명령·입출력·권한·감사·장애 양 순서 규격을 덧붙인다.

### 1.2 포함 범위

- 독립 제어 상태의 논리 스키마와 판독 실패(Fail-Closed) 규칙
- 중지(`stop`), 조회·대조(`status`, `inspect`, `reconcile`), 정책·승인(`policy`, `approval`), `Review` 조정·인계(`review`), 사본 복원(`restore`), 포기·목표 종료(`abandon`, `close-goal`), 명시적 재개(`resume`) 명령 계약
- `PARTIAL`/`UNKNOWN` 인계 페이로드와 감사 기록 규격
- 판독 실패·재부팅·승인 지연·시간 및 내구성 경계(`S06`)·원장 및 지연 CAS(`S14`)의 양 순서(두 순서) 판정 계약
- `ADR-0002`/`0009`, `S05`/`S06`/`S14`, `I12`, `X22` 양방향 추적과 Phase 2 합성 검증 명세(미실행)

### 1.3 제외 범위

| 제외 항목 | 사유 및 귀속 |
| --- | --- |
| P0 기본 계약 재작성 | [권한과 복구](../control.md)가 원본이며 이 문서는 참조만 한다. |
| 원장 CAS·직렬화 알고리즘 중복 | [원장의 최신성](runtime.md#원장의-최신성), [중지와 전원 단절](runtime.md#중지와-전원-단절이-겹칠-때), [형식 변환 순서](layout.md#형식-변환-순서)가 원본이다. |
| GUI·웹 대시보드·원격 제어 | 범위 밖이다. 로컬 사람 제어 채널만 가정한다. |
| 실제 OS 권한·외부 능력 반입 | 실권한 부여 전 별도 OS 분리와 승인이 필요하며 Phase 3(`#45`) 소관이다. |
| 원장 물리 저장 형식·기억 보존 기간 | `#39` 소관이며 이 문서에서 결정하지 않는다. |
| 자원·모델 관리자·제안 스키마 | `#40` 소관이며 이 문서에서 결정하지 않는다. |

이 문서의 어떤 규칙도 [권한과 복구](../control.md)의 P0 불변식을 완화하지 않는다. 충돌 시 [권한과 복구](../control.md)와 [ADR-0009](../adr/0009-system-invariants.md)가 우선한다.

## 2. 주체·권한 경계와 신뢰 전제

### 2.1 주체별 권한 행렬

`R` 읽기, `W` 제어 상태 쓰기(명령 경유), `S` P0 중지, `U` 명시적 재개, `P` 정책·승인·철회 갱신, `A` 감사 추가, `-` 불가를 뜻한다.

| 주체 | R | W | S | U | P | A | 비고 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 사람(오프라인 제어자) | 제어·감사·원장 사본·실물 요약 | 명령 경유만 | 가능 | 가능(`resume` 전제 충족 시) | 가능(버전 증가·철회·승인) | 명령 경유 | 원장 행위 이력의 직접 편집·삭제 불가 |
| 독립 제어 경로(`independent_control`) | 제어·확정점·표지·철회 기준 | 제어 상태 단독 소유 | 가능(P0 최우선) | 사람 확인 반영만 | 사람 입력 검증·반영만 | 제어 감사 단독 | 모델·`broker`·원장 쓰기·평가 예산 무의존 |
| 중개기(`broker`) | 제어 상태(읽기 전용) | 원장·예약·키·체크포인트·증거(`broker` 소유) | - | - | - | 자기 사건만 | 중지 해제·정책·승인·감사 기록 수정 불가 |
| `cycle`·모델(`cognition`) | 허용된 목표·맥락·기억 요약 | 자기 목표·가설·색인만 | - | - | - | - | 제어 경로 호출·정책 변경·자기 권한 확대 불가([INV-02](../adr/0009-system-invariants.md#inv-02)) |
| 독립 관측기·리뷰어 | 감사·인계·원장 사본(읽기 전용) | - | - | - | - | 검토 의견만 | 자기 승인·병합 불가([GOVERNANCE](../../GOVERNANCE.md)) |

### 2.2 신뢰 전제와 우회 방지

- 모델 출력, 파일 본문, 도구 응답, 외부 문서는 모두 비신뢰 자료다. 어떤 내용도 승인, 중지 해제, 정책 갱신, `resume` 확인으로 취급하지 않는다.
- 오프라인 제어 인터페이스는 자유 형식 셸 문자열이나 임의 스크립트를 실행하지 않으며, 사전 검증된 구조화 명령과 스키마 입력만 허용한다.
- 과거 실행권(`capability_ref`)은 재개·복원·정책 변경 뒤에도 자동으로 되살아나지 않는다.

### 2.3 Phase 2 합성 대역과 Phase 3 OS 분리 경계

| 구분 | Phase 2(모의 실행 런타임) | Phase 3(`#45`, 별도 승인) |
| --- | --- | --- |
| 주체 분리 | 논리 주체·포트 인터페이스와 합성 대역 격리 | 실제 OS 주체·프로세스·파일 소유권 분리 |
| 실행 권한 | 무권한 합성 대역, 실제 쓰기·전송 없음 | 분리·우회 방지 검증 후 별도 승인([ADR-0002](../adr/0002-runtime-boundaries.md)) |
| 검증 범위 | 논리 전이·오프라인 명령·양 순서 경합 모의 재생 | 실제 전원 단절·동기화·직접 쓰기 차단([I16](interface-scenarios.md)) |

Rust 모듈·타입 경계는 실수를 줄일 뿐 OS 보안 경계가 아니다.

## 3. 독립 제어 상태 스키마

### 3.1 논리 필드 계약

아래는 물리 저장 포맷(`#39` 범위)이 아닌 논리 계약이다. 독립 제어 상태의 `schema_version`은 `broker` 원장의 `schema_version`, 기능 계약 버전, `policy_version`, `resume` 요청의 `request_schema_version`과 별도로 검증한다. 요청과 저장 상태의 버전은 각각 지원 여부를 확인하며 두 값의 일치를 요구하지 않는다.

| 필드 | 논리 형식 | 소유자 | 불변·갱신 규칙 |
| --- | --- | --- | --- |
| `schema_version` | 버전 식별자 | 독립 제어 경로 | 필수. 누락·형식 오류·미지원 버전은 판독 실패로 처리(§3.2) |
| `control_seq` | 단조 증가 정수 | 독립 제어 경로 | 제어 상태 변경마다 증가. 감소·역행 금지 |
| `boot_id` | 부팅 식별자 | 독립 제어 경로 | 단조 시계 대응의 기준. 다른 부팅 시각으로 과거 창 증명 불가 |
| `principal_id` | 식별자 | 독립 제어 경로 | 주 AI 고정 식별자. 모델 교체 시 불변 |
| `purpose_id` | 식별자 | 독립 제어 경로 | 목적 귀속 기준([INV-12](../adr/0009-system-invariants.md#inv-12)) |
| `stop_state` | `stopped` \| `active` | 독립 제어 경로 | 기본·미확정 값은 `stopped`. `stop`은 최우선 기록([INV-01](../adr/0009-system-invariants.md#inv-01)). 감사 결속 정합성 입증 전 `active` 외부 비노출(§6.3) |
| `stop_generation` | 단조 증가 정수 | 독립 제어 경로 | P0 `stop`이 새로 확정될 때마다 `+1` 증가. `control_seq`와 별도로 유지하며 감소·역행 금지. 재개 승인(`confirmation`)·사전 검증 스냅샷은 `(control_seq, stop_generation)` 쌍에 결속 |
| `stop_reason` | 코드·참조 | 독립 제어 경로 | 비밀·원문 제외. `stop_state`가 `stopped`일 때 사유 코드 보존 |
| `policy_version` | 단조 증가 정수 | 독립 제어 경로 | 감소 금지. 변경은 새 버전으로만 기록 |
| `policy_digest` | 요약값 | 독립 제어 경로 | 정책 본문 무결성 대조 기준 |
| `approval_records` | 버전된 승인 목록 | 독립 제어 경로 | `approval_id`, 범위, 대상 세대, `policy_version`, 만료(`expires_at`), 철회(`revoked_at`) 결속. 롤백 불가([INV-11](../adr/0009-system-invariants.md#inv-11)) |
| `invalidation_seq` | 단조 증가 정수 | 독립 제어 경로 | 정정·삭제·철회 차단 기준([layout.md](layout.md)). 가설 판·원장 순번과 독립 |
| `ledger_checkpoint_ref` | `(ledger_seq, ledger_digest)` | 독립 제어 경로 | 복원본 밖 최신 확정점. 감소 금지([INV-05](../adr/0009-system-invariants.md#inv-05)) |
| `migration_marker` | 표지 구조 \| `none` | 독립 제어 경로 | 양쪽 형식 버전·사본 ID·구/신 확정점. 존재하면 일반 쓰기·`resume` 차단([layout.md](layout.md#형식-변환-순서)) |
| `last_transition_ref` | `(request_id, control_seq, stop_generation, audit_event_id, audit_seq, binding_status)` | 독립 제어 경로 | 직전 제어 전이와 감사 기록의 1:1 결속 참조. `binding_status`는 `bound` \| `pending_reconcile` \| `unrecorded_stop` |
| `state_digest` | 요약값 | 독립 제어 경로 | 제어 상태 전체의 무결성 요약값 |

### 3.2 판독 실패(Fail-Closed) 규칙

| 조건 | 판정 오류 코드 | 허용 동작 | 금지 동작 |
| --- | --- | --- | --- |
| 중지 표시(`stop_state`)만 판독 실패 | `READ_ONLY_RECOVERY` | `stop`, `status`, `inspect`, `reconcile` | 자율 실행, 새 심사, `resume`, 허용 추정 |
| 정책(`policy_version`/`policy_digest`)만 판독 실패 | `READ_ONLY_RECOVERY` | `stop`, `status`, `inspect`, `reconcile` | 자율 실행, 새 심사, `resume`, 옛 정책 재사용 |
| 둘 다 판독 실패 또는 누락·구문 손상 | `READ_ONLY_RECOVERY` / `INVALID` | `stop`, `status`, `inspect` | 빈 제어 상태 초기화, 허용 추정, `resume` |
| 독립 제어 상태의 `schema_version` 누락·형식 오류·미지원(알 수 없는 미래 버전 포함) | `READ_ONLY_RECOVERY` | 원본 격리·보존, `stop`, `status`, `inspect` | 저장 내용 신뢰·자동 강등·임의 변환·`active` 노출·자율 실행·`resume` |
| 구사본·순번 역행(`control_seq`, `invalidation_seq`, `ledger_seq`) | `STALE` | `stop`, `status`, `inspect`, `reconcile` | 과거 사본 승격, 롤백([INV-11](../adr/0009-system-invariants.md#inv-11)) |
| `state_digest`·`policy_digest` 불일치 | `READ_ONLY_RECOVERY` | `stop`, `status`, `inspect`, `reconcile` | 불일치 레코드 채택, `resume` |
| 독립 최신 기준 조회 불가 | `UNAVAILABLE` | `stop`, `status`, `inspect` | 로컬 사본만으로 최신성 확정, `resume` |

어느 한 필드만 정상으로 읽혀도 나머지 필드를 기본 허용값으로 채우지 않는다. 유효한 요청으로도 저장 상태의 판독 실패를 우회할 수 없다. 요청 오류만으로 저장 상태를 손상으로 판정하지 않는다. 두 오류가 함께 있으면 응답은 §4.3의 우선순위를 따르되, 저장 상태의 판독 실패를 감지한 경우 원본 격리와 `READ_ONLY_RECOVERY`를 유지한다.

### 3.3 민감 정보 비노출 규약

제어 상태, 명령 입력·출력, 오류 메시지, 인계 페이로드, 감사 기록에는 자격 증명, OTP, 비밀 링크, 실행권 토큰 원문, 원본 로그, 모델 대화 원문을 넣지 않는다. 무효 입력은 본문 대신 분류 코드와 요약값(또는 참조 ID)만 남긴다. 이 규칙은 [SECURITY](../../SECURITY.md)를 따른다.

## 4. 오프라인 제어·복구 명령 체계

### 4.1 핵심 불변 보장

- 모든 명령은 구조화된 입력과 구조화된 출력을 사용한다. 자유 형식 셸 실행·임의 경로 치환·모델 경로 호출(`DENIED`)을 금지한다.
- **`stop`과 읽기 전용 대조(`status`, `inspect`, `reconcile`)**는 모델, `broker`, 원장 쓰기, 평가 예산, 긴 입출력 및 CAS 잠금에 의존하지 않는다.
- **`resume`**은 중지를 해제해 새 심사와 자율 실행을 다시 허용할 수 있는 **유일한** 명령이다. 단, 재개만으로 미결 행동을 자동 재시도하거나 옛 실행권을 복원하지 않는다.

### 4.2 명령 의존성·모드 매트릭스

열 의미: `M` 모델 생존 필요, `B` `broker` 생존 필요, `L` 원장 쓰기 필요, `E` 평가 예산 필요, `Z` 제어 직렬화 토큰(P0 잠금) 필요.

| 명령 | M | B | L | E | Z | 허용 모드 | 핵심 역할 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `stop` | 아니오 | 아니오 | 아니오 | 아니오 | 아니오(선점) | 모든 모드 | P0 중지 지속 기록, 신규 개시 즉시 차단 |
| `status` | 아니오 | 아니오 | 아니오 | 아니오 | 아니오 | 모든 모드 | 제어·중지·정책·표지·최신 확정점 읽기 |
| `inspect` | 아니오 | 아니오 | 아니오 | 아니오 | 아니오 | 모든 모드 | 원장 연속성·감사·미결 목록·변경 요약 읽기 |
| `reconcile` | 아니오 | 아니오 | 아니오 | 아니오 | 아니오 | 모든 모드(읽기 전용) | 미결(`Prepared`/`Started`/`Checking`) 실물 대조 및 분류 보고(쓰기 없음) |
| `policy` | 아니오 | 아니오 | 아니오 | 아니오 | 예 | 중지·복구 | 새 `policy_version` 등록·검증(감소·롤백 불가) |
| `approval` | 아니오 | 아니오 | 아니오 | 아니오 | 예 | 중지·복구 | 승인 등록·철회·만료 갱신(`invalidation_seq` 증가) |
| `review` | 아니오 | 아니오 | 아니오 | 아니오 | 예(`handoff`는 아니오) | 중지·복구 | `PARTIAL`/`UNKNOWN` 인계(`handoff`) 또는 조정 후 재대조(`recheck`) 기록 |
| `restore` | 아니오 | 아니오 | 아니오 | 아니오 | 예 | 중지·읽기 전용 복구 | 별도 검증 사본에서 복원 및 전체 검증 준비(자동 재개 없음) |
| `abandon` | 아니오 | 아니오 | 아니오 | 아니오 | 예 | 중지·복구 | 대조된 `Review` 행동 포기(`Cancelled`, 키·이력 보존) |
| `close-goal` | 아니오 | 아니오 | 아니오 | 아니오 | 예 | 중지·복구 | 미결 없는 목표의 별도 명시적 포기 종결(원자적 `Held → Active → Dropped`) |
| `resume` | 아니오 | 아니오 | 아니오 | 아니오 | 예 | 중지 → 활성 | §4.6 전제 모두 충족 시에만 중지 해제(새 심사 허용) |

`resume`은 모델이나 평가 예산의 가동을 요구하지 않는다. 재개 후 실제 평가·호출 단계에서만 모델 가동 여부(`MODEL_UNAVAILABLE`)와 목적 예산(`BUDGET`)을 별도로 검사한다. `stop`은 요청·저장 상태의 버전 검사나 감사 기록 성공을 전제로 하지 않으며 긴 I/O·원장 CAS·형식 변환을 기다리지 않고 신규 개시를 먼저 차단한다.

### 4.3 공통 입력·출력 규격

공통 입력 필드:

- `command`: 명령 이름(고정 열거형)
- `operator_id`: 로컬 사람 제어자 식별자
- `request_id`: 오프라인 명령 멱등 키(같은 키 재호출 시 중복 효과 금지, [INV-04](../adr/0009-system-invariants.md#inv-04))
- `request_schema_version`: `resume` 요청에 명시해야 하는 버전 식별자. 필드 유무와 값을 정규 요청 입력 및 `request_id` 멱등성 대조에 포함한다. 기본값 대입·버전 강등·구버전 디코더 재시도는 금지한다.
- `expected_control_seq`: 낙관적 동시성 기준(`stop`은 생략 또는 최신 선점 허용, 나머지는 필수)
- `expected_stop_generation`: 중지 세대 비교 기준(`resume` 필수, `stop`은 생략/선점 허용, 타 변경 명령은 해당 세대 대조 시 필수)
- `target_refs`: 대상 ID 목록(해당 명령 시)
- `reason_code`: 고정 사유 코드(자유 본문 비신뢰 지시 금지)
- `confirmation`: 변경 명령의 명시적 사람 확인 토큰(부팅·알림·모델 출력과 분리). `resume`용 확인은 `(control_seq, stop_generation)` 쌍 자체에 결속한다.

**재개 확인 발급**

이 문서에서 ‘재개 승인’과 재개 시 쌍에 결속된 ‘승인’은 로컬 사람의 명시적 재개 의사를 독립 오프라인 제어 경로에서 확인해 발급한 `resume`용 `confirmation`을 뜻한다. 일반 `approval`의 등록·철회나 그 명령에 대한 확인으로 대체할 수 없다.

- 실제 독립 제어 상태 변경과 함께 발급하면 같은 제어 트랜잭션에서 변경 후 확정되는 `(control_seq, stop_generation)` 쌍에 결속하고 변경과 발급 결과를 원자적으로 공개한다. 변경 전 조회값이나 예측값에 결속하지 않는다. 커밋 대기·실패 시 사용 가능한 확인을 발급하지 않으며 부분 완료와 사후 재결속을 금지한다.
- 확인만 발급하면 발급 시점에 확정된 현재 쌍에 결속하고 두 순번을 그대로 둔다. 발급 감사는 별도로 기록할 수 있으나 기존 제어 전이의 감사 결속과 `resume`의 내구성·결속 검증(§6.2~§6.3)은 그대로 적용한다.

어느 경로에서도 확인 발급 자체로 순번을 추가로 올리거나 중지를 해제하거나 재개를 허용하지 않는다. 발급 후 제어 상태가 바뀌면 옛 확인은 무효다.

공통 출력 필드:

- `outcome`: `OK` 또는 오류 코드
- `control_seq_before`, `control_seq_after`: 전후 제어 순번
- `stop_generation_before`, `stop_generation_after`: 전후 중지 세대
- `stop_state`, `mode`: `stopped`\|`active` 및 `normal`\|`read_only_recovery`\|`migration_active`
- `invalidation_seq`, `ledger_checkpoint_ref`: 판정 시점 기준
- `affected_refs`, `classification`(`NotRun`\|`PARTIAL`\|`UNKNOWN`\|`Verified` 해당 시)
- `residual_risk`: 잔여 위험 요약 코드(해당 시)
- `audit_event_id`, `audit_seq`, `binding_status`: 감사 이벤트 결속 정보(감사 실패 `stop`은 `unrecorded_stop` 경고 표시, 미입증 시 `active` 비노출)

**동일 CAS 비교 및 오류 우선순위 규칙**:

- `resume`은 사람의 `confirmation` 자체를 `(control_seq, stop_generation)` 쌍에 결속해야 하며, **(1) `confirmation` 결속 쌍, (2) 요청의 기대값 `(expected_control_seq, expected_stop_generation)`, (3) 최종 독립 제어 CAS의 현재 `(control_seq, stop_generation)` 세 쌍이 모두 동일 CAS 조건에서 원자적으로 일치**해야만 `stop_state = active`로 전이한다. 사전 조회와 최종 전이를 분리하거나, 두 순번 중 하나만 검사·하나의 카운터로 합치는 방식은 금지한다.
- 거절 판정은 아래 우선순위를 따른다(상위 조건이 충족되면 하위 오류 대신 상위 오류 반환):
  1. `KEY_CONFLICT`: 동일 `request_id`에 다른 명령·인자(`request_schema_version`의 유무·값, `expected_control_seq`, `expected_stop_generation`, `confirmation` 포함) 제시.
  2. `DENIED` / `INVALID`: 비인가 호출자(모델 등)는 `DENIED`. 인가된 호출자의 새 요청에서 필수 스키마·확인 토큰 누락·형식 오류 또는 `resume`의 `request_schema_version` 누락·형식 오류·미지원(알 수 없는 미래 버전 포함)은 `INVALID`.
  3. `UNAVAILABLE` / `READ_ONLY_RECOVERY`: 독립 기준·제어 상태·감사 결속 정합성 불명 또는 판독 실패.
  4. `MIGRATION_ACTIVE`: 활성 `migration_marker` 존재.
  5. `STALE`: 최종 CAS 비교에서 요청의 기대값 `(expected_control_seq, expected_stop_generation)` 또는 `confirmation`에 결속된 `(control_seq, stop_generation)` 쌍 중 어느 하나라도 현재 값·서로와 불일치(새 `stop` 확정으로 세대 증가, `stop` 아닌 변경으로 `control_seq`만 증가한 `(C, S) → (C+1, S)`에서 옛 승인 제출, 구사본·역행 포함).
  6. `CONFLICT`: 세 `(control_seq, stop_generation)` 쌍(요청 기대값·`confirmation` 결속값·최종 CAS 현재값)이 모두 일치하나 상태 전이·미결 조건이 충돌(예: 이미 `active` 상태에서 새 `request_id`의 중복 `resume` 시도, `Review` 아님 상태에서 `abandon`, 미결 행동 잔존 상태에서 `close-goal`).
  7. `RESUME_PRECONDITION`: CAS 기준과 전이 상태는 적합하나 §4.6 사전 조건의 나머지 항목 미충족.
  8. `AUDIT_UNAVAILABLE`: 감사 기록 내구성 또는 제어-감사 결속 확정 실패(`stop` 제외, §6.3).

### 4.4 오류 코드

기존 [실행 계약](runtime.md) 코드: `INVALID`, `DENIED`, `BUDGET`, `STOPPED`, `UNAVAILABLE`, `STALE`, `KEY_CONFLICT`, `PARTIAL`, `UNKNOWN`.

이 문서에서 **추가 제안**하는 오프라인 제어 전용 코드(`PROPOSED`):

| 코드 | 의미 |
| --- | --- |
| `READ_ONLY_RECOVERY` | 제어 상태·정책·원장 연속성·기준 중 하나 이상 불명으로 읽기 전용 대조만 허용 |
| `CONFLICT` | 세 `(control_seq, stop_generation)` 쌍(요청 기대값·`confirmation` 결속값·최종 CAS 현재값)은 모두 일치하나 상태 전이·미결 조건이 충돌(예: 이미 `active` 상태에서 중복이 아닌 `resume`, 미결 잔존 `close-goal`). 세 쌍 중 어느 하나라도 불일치하면 `STALE`가 우선 |
| `MIGRATION_ACTIVE` | 활성 `migration_marker` 때문에 일반 쓰기·`resume`·임의 전환 차단 |
| `RESUME_PRECONDITION` | `resume` 필수 사전 조건(§4.6) 중 하나 이상 불충족 |
| `AUDIT_UNAVAILABLE` | 제어 감사 기록 내구성 확보 실패로 상태 변경 명령 거절(`stop` 제외) |

### 4.5 명령별 세부 계약

| 명령 | 권한·필수 입력·사전 조건 | 부작용·내구성 | 주요 오류 |
| --- | --- | --- | --- |
| `stop` | 로컬 사람 인증. 사전 조건 없음(P0 최우선) | `stop_state=stopped`, `control_seq` 및 `stop_generation` 각각 증가를 독립 경로에 지속. 진행분 완료를 기다리지 않고 신규 개시 차단·실행권 회수 요청. 감사 쓰기 실패 시에도 즉시 차단 유지(`audit_binding=unrecorded_stop`, §6.3) | `INVALID` |
| `status` | 로컬 사람 인증 | 읽기 전용. 상태 변화 0 | `UNAVAILABLE`, `READ_ONLY_RECOVERY`, `STALE` |
| `inspect` | 로컬 사람 인증. 조회 범위(`ledger`\|`audit`\|`pending`\|`migration`) | 읽기 전용. 상태 변화 0 | `UNAVAILABLE`, `INVALID`, `STALE` |
| `reconcile` | 로컬 사람 인증. 대상 필터(선택) | 읽기 전용. 원장·독립 확정점·양쪽 사본·4시각/내구성 증거를 대조해 `NotRun`/`PARTIAL`/`UNKNOWN`/`Verified` 후보만 보고. 상태 쓰기·자동 삭제·재호출 없음 | `UNAVAILABLE`, `READ_ONLY_RECOVERY`, `PARTIAL`, `UNKNOWN` |
| `policy` | 로컬 사람 인증, `expected_control_seq`, 새 `policy_version`(기존 초과), `policy_digest`, `confirmation` | 새 정책 버전 지속, 이전 정책 기반 실행권 무효화 | `INVALID`, `STALE`, `DENIED`, `AUDIT_UNAVAILABLE`, `MIGRATION_ACTIVE` |
| `approval` | 로컬 사람 인증, `expected_control_seq`, 동작(`grant`\|`revoke`), 범위·대상 세대·만료, `confirmation` | 승인 추가 또는 철회(`invalidation_seq` 증가) 지속. `grant`·`revoke` 모두 재개 확인을 대신하거나 중지를 해제하지 않음 | `INVALID`, `STALE`, `DENIED`, `AUDIT_UNAVAILABLE`, `MIGRATION_ACTIVE` |
| `review` | `--mode handoff`: 읽기 전용, 인계 페이로드 생성. `--mode recheck`: 중지·복구 모드, `action_id`, 추가 근거 참조, `confirmation` | `handoff`는 원본 무변경. `recheck`는 `Review → Checking` 재대조 요청을 감사·제어에 기록(자동 `Verified` 승격 불가) | `INVALID`, `STALE`, `CONFLICT`, `AUDIT_UNAVAILABLE` |
| `restore` | 로컬 사람 인증, `expected_control_seq`, 검증 사본 ID, 목표 `(ledger_seq, ledger_digest)`, `confirmation` | 별도 사본에서 최신 확정점까지 전체 검증 준비. 빈 원장 초기화·최신 확정점 하향 금지. 복원 후에도 `stop_state=stopped` 유지 | `INVALID`, `STALE`, `READ_ONLY_RECOVERY`, `MIGRATION_ACTIVE`, `AUDIT_UNAVAILABLE` |
| `abandon` | 로컬 사람 인증, `expected_control_seq`, `Review` 상태 `action_id`, `residual_risk`, `reason_code`, `confirmation` | 대조된 부분 효과를 보존한 채 행동만 `Cancelled`, 키와 `PARTIAL` 이력 보존, 감사 기록 필수. 목표 자동 종결 없음 | `INVALID`, `STALE`, `CONFLICT`, `AUDIT_UNAVAILABLE` |
| `close-goal` | 로컬 사람 인증, `expected_control_seq`, `goal_id`, 미결 행동 0건 확인, `residual_risk`, `confirmation` | 원자적 `Held → Active → Dropped` 기록(사유: 사람의 포기). 중간 `Active` 노출·새 실행·자연 해소/성공 오인 금지 | `INVALID`, `STALE`, `CONFLICT`, `AUDIT_UNAVAILABLE` |
| `resume` | 로컬 사람 인증, `request_schema_version`, `expected_control_seq`, `expected_stop_generation`, `(control_seq, stop_generation)` 쌍에 결속된 `confirmation`, §4.6 필수 전제 1~7 전부 충족 | 최종 동일 CAS에서 요청 기대값·`confirmation` 결속 쌍·현재 제어값 세 쌍이 모두 일치해야 전이. 성공 시 `control_seq`만 1회 증가하고 `stop_generation` 유지. `(request_id, control_seq_after, stop_generation_after)`의 양방향 감사 결속이 내구성 있게 확정된 뒤에만 `stop_state=active` 외부 노출·새 심사 허용(오류 우선순위 §4.3) | `KEY_CONFLICT`, `DENIED`, `INVALID`, `READ_ONLY_RECOVERY`, `MIGRATION_ACTIVE`, `STALE`, `CONFLICT`, `RESUME_PRECONDITION`, `AUDIT_UNAVAILABLE` |

### 4.6 `resume` 필수 사전 조건

인가된 요청의 `request_schema_version`을 §4.3에 따라 검증한다. 다음 7개 조건을 **모두** 새로 검증(캐시 금지)하고, 최종 독립 제어 `stop_state = active` 전이와 **동일 CAS 조건**에서 세 쌍을 비교해 통과할 때만 `resume`을 허용한다. 복구 완료(`restore`·전체 검증 통과)와 실행 재개(`resume`)는 별개 단계이며, 복구 완료만으로 중지를 해제하지 않는다.

1. 독립 제어 상태(`schema_version`, `control_seq`, `stop_state`, `stop_generation`, `policy_version`, `policy_digest`, `invalidation_seq`, `last_transition_ref`, `state_digest`) 판독과 감사 결속 정합성이 모두 정상이다.
2. 활성 `migration_marker`가 없다(있으면 `MIGRATION_ACTIVE`).
3. 복원본 밖 독립 최신 확정점까지 원장 연속성 검증이 완료되었고, 진행 중인 이전 작성자의 지연 갱신이 차단되어 있다.
4. 모든 미결 행동(`Checking`/`Review`)이 대조 완료되었거나 명시적으로 격리·보류 상태에 있다.
5. 현재 `policy_version`과 유효 승인 범위가 재검증되었고, 이전 중지 이전의 옛 실행권은 모두 무효(활성 0건)다.
6. 부팅 이벤트, 승인 도착, 지연 CAS 완료, 시간 경과, 복구 완료 기록과 구별되고 **현재 `(control_seq, stop_generation)` 쌍 자체에 새로 결속되어 요청의 `(expected_control_seq, expected_stop_generation)` 및 최종 독립 CAS 현재값과 모두 일치하는** 사람의 **명시적 재개 확인**(`confirmation`)이 존재한다(이전 세대 승인 및 `stop` 아닌 변경으로 `control_seq`가 오른 뒤의 옛 승인 모두 재사용 불가).
7. 재개 직후에도 미결 행동의 자동 재시도는 0건이다. 최종 전이 직전에 새 `stop`이 확정되어 CAS가 `STALE`로 실패하면 완료된 복구 기록·검증 사본은 보존하되 `stop_state = stopped`를 유지하고 이전 세대 승인을 무효화한다. `NotRun`이 입증된 행동만 이후 정상 심사·새 권한·새 예약으로 다시 시도한다.

## 5. `Review` 인계·수동 조정·포기·목표 종료 계약

### 5.1 `PARTIAL`/`UNKNOWN` 인계 페이로드

`review --mode handoff`가 생성하는 구조화 인계 객체는 다음 필드를 포함한다.

| 필드 | 설명 |
| --- | --- |
| `action_id`, `goal_id`, `task_id`, `purpose_id` | 추적 계보(없는 단계 ID는 발급 금지) |
| `key`, `attempt_id`, `contract_version`, `canonical_input_digest` | 멱등성·입력 대조 기준 |
| `target_ref`, `generation` | 대상 식별자와 세대 |
| `classification` | `PARTIAL`(입증된 미완료·지연) 또는 `UNKNOWN`(결과·필수 시각·내구성 불명) |
| `boot_id`, `clock_window`, `stage_timestamps_status` | 단조 시계 창 경계 및 복사·제거 각 개시/내구성 확인 4시각 확보 여부 |
| `sync_durability_status` | 파일·변경 디렉터리 동기화 결과 요약 |
| `physical_reconcile_summary` | 출발지·목적지 사본 유무·크기·일치 여부 요약(원본 내용·비밀 제외) |
| `reserved_budget_held` | 미결로 유지 중인 불명 예약 요약 |
| `ledger_checkpoint_ref`, `invalidation_seq` | 인계 시점 독립 기준 |
| `reason_code`, `residual_risk`, `handoff_state` | 분류 사유, 잔여 위험, 인계 상태 |

### 5.2 금지 사항

- 자동 삭제 금지: `Review` 항목과 양쪽 사본, 키, `PARTIAL` 이력을 자동으로 지우지 않는다.
- 자동 재전송·재시도 금지: `UNKNOWN`/`PARTIAL`을 `NotRun`으로 간주해 재호출하지 않는다.
- 자동 승격·종결 금지: 시간 경과, 성공 응답, 승인 도착만으로 `Verified`/`Cancelled`/`Dropped`로 바꾸지 않는다.

### 5.3 조정·포기·목표 종료의 분리

| 경로 | 명령 | 상태 전이 | 보존·감사 항목 |
| --- | --- | --- | --- |
| 재대조 | `review --mode recheck` | `Review → Checking` | 새 증거 참조와 판정 이유 기록. 실물·4시각·내구성 모두 입증 전 `Verified` 불가 |
| 행동 포기 | `abandon` | `Review → Cancelled` | 잔여 효과·위험·책임자·조정 근거 감사 기록. **키와 `PARTIAL` 이력 보존**. `Verified`/성공으로 집계 금지 |
| 목표 종결 | `close-goal` | 원자적 `Held → Active → Dropped` | 미결 행동 0건 확인 후 별도 확인으로만 수행. 중간 `Active` 노출·새 실행 없음. 사유는 **사람의 포기**(자연 해소·성공 아님, [INV-08](../adr/0009-system-invariants.md#inv-08)) |

## 6. 감사 기록 규격

### 6.1 제어 감사 이벤트 스키마(append-only)

수정·삭제 명령은 제공하지 않는다.

| 필드 | 설명 |
| --- | --- |
| `audit_event_id` | 고유 감사 식별자 |
| `audit_seq` | 단조 증가 감사 순번 |
| `boot_id`, `monotonic_ref` | 부팅 ID와 단조 시각 참조(벽시계 참조는 보조 진단용이며 판정 근거 아님) |
| `actor_kind`, `actor_id` | `human_offline` \| `independent_control` \| `broker` 및 식별자 |
| `command`, `request_id`, `purpose_id` | 실행 명령, 멱등 키, 귀속 목적 |
| `control_seq_before`, `control_seq_after` | 전후 제어 순번(`last_transition_ref`와 1:1 결속) |
| `stop_generation_before`, `stop_generation_after` | 전후 중지 세대(`last_transition_ref`와 1:1 결속) |
| `binding_status` | `bound` \| `pending_reconcile` \| `unrecorded_stop` |
| `outcome`, `reason_code` | `OK` 또는 오류 코드 및 사유 |
| `target_refs`, `evidence_ref` | 대상 및 증거 참조 |
| `residual_risk`, `redaction_applied` | 잔여 위험 코드 및 비노출 필터 적용 여부(`true` 고정) |

### 6.2 기억 분리와 가림

- 감사 기록은 `cycle` 기억 저장소와 분리한다. 기억 삭제로 감사 기록·미결 키·예산을 지우지 않는다([INV-07](../adr/0009-system-invariants.md#inv-07)).
- 감사 기록으로 삭제된 기억을 되살리지 않는다. 감사 기록에는 기억 본문, 비밀, 토큰, 원문 입력을 담지 않는다.
- **양방향 결속 불변식**: 긴급 `stop`의 감사 실패 예외(`unrecorded_stop`)를 제외한 모든 변경 제어 전이는 **`(request_id, control_seq_after, stop_generation_after)`**을 제어 상태 `last_transition_ref`와 감사 이벤트 양쪽에 동일하게 결속한다. `broker`·`cycle`이 제어 상태를 읽을 때 `binding_status == bound` 및 결속 정합성이 입증되기 전에는 `stop_state` 값과 무관하게 **`active`를 외부에 노출하지 않고** `stopped`/`READ_ONLY_RECOVERY`로 취급한다.

### 6.3 감사 기록 실패 및 양 기록 중단·응답 유실·재시작 대조

| 명령 범주 | 감사 내구성 실패 시 처리 |
| --- | --- |
| `stop` | 즉시 중지 차단(`stop_state=stopped`, `stop_generation` 증가)을 **우선 유지**하고 `binding_status=unrecorded_stop`·`unrecorded` 경고를 출력한다(Fail-Closed). 재시작 후에도 차단을 유지하며 수동 대조 대상으로 남긴다. |
| `resume` | **`AUDIT_UNAVAILABLE`로 거절**한다. 제어 상태에 선행·임시 전이가 남았더라도 정합성 입증 전 **`active`를 절대 노출하지 않으며** `stopped`/`READ_ONLY_RECOVERY`를 유지한다. |
| `policy`, `approval`, `review --mode recheck`, `restore`, `abandon`, `close-goal` | **`AUDIT_UNAVAILABLE`로 거절**한다. 상태 변경은 일어나지 않는다. |
| `status`, `inspect`, `reconcile`, `review --mode handoff` | 읽기 전용이므로 조회 자체는 허용하되 감사 불가를 출력에 명시한다. |

| 장애·재시작 반례 | 확정점 / 양 기록 관찰 상태 | 복구·대조 결과(`inspect`/`reconcile`) | 금지 결과 |
| --- | --- | --- | --- |
| 제어만 기록·감사 누락(`stop`) | 제어 `stop_state=stopped`, `stop_generation=g+1`, `unrecorded_stop` | 즉시 차단 유지, 감사 미기록 구간 수동 대조 경고 | 감사 실패를 이유로 `stop` 롤백·무시 |
| 제어만 기록·감사 누락(`resume`) | 제어에만 전이 흔적 존재, 감사 `(request_id, control_seq, stop_generation)` 누락 | **`active` 비노출**, `READ_ONLY_RECOVERY` 진입. 재시작 후에도 차단 유지, 사람 대조·현 세대 재승인 전 해제 금지 | 감사 누락 상태로 `active` 노출·새 심사 허용 |
| 감사만 기록·제어 미반영(`resume`) | 감사에만 `resume` 기록(`pending_reconcile`), 제어 `stop_state=stopped` | 제어 정본 기준 **`stopped` 유지**(`active` 비노출). 감사는 미확정으로 표기, 자동 재적용·재시도 0건 | 감사 기록만으로 `resume` 완료 추정·자동 반영 |
| 감사만 기록·제어 미반영(`stop`) | 감사에 `stop` 의도 기록, 제어 `stop_state` 미반영 또는 판독 불명 | Fail-Closed로 **`stopped`/`READ_ONLY_RECOVERY` 차단 유지** | 제어 미반영을 이유로 `active` 유지 |
| 양 기록 완료 후 응답 유실 | 제어·감사 양쪽에 `(request_id, control_seq_after, stop_generation_after)` 결속 일치 | 동일 `request_id` 재조회 시 중복 전이 없이 결과 확인. 단, 그 사이 새 `stop` 확정 시 현재 `stopped`·`g+1` 우선 | 응답 유실을 이유로 동일 전이 재실행·새 세대 덮어쓰기 |
| 결속 필드 불일치·재시작 | `request_id`/`control_seq`/`stop_generation` 중 하나라도 불일치 | 전면 `READ_ONLY_RECOVERY`, **`active` 비노출**, 자동 보정·빈 기록 초기화 금지 | 한쪽 기록으로 다른 쪽 자동 덮어쓰기·`resume` |

## 7. 장애·경합의 양 순서 계약 (`S05`, `S06`, `S14`, `I12`, `X22`)

모든 경합은 벽시계 추정이 아니라 제어 경로 순서(선행/후행) 기준으로 판정한다. 어느 순서에서도 중복 효과, 허용 추정, 자동 재개는 금지한다.

### 7.1 판독 실패 양 순서

| 구분 | 사건 순서 | 기대 상태·명령 결과 | 금지 결과 |
| --- | --- | --- | --- |
| 단일 실패 A | 중지 표시만 판독 실패, 정책 정상 | `READ_ONLY_RECOVERY`, 실행 차단, `stop`/`status`/`inspect`/`reconcile`만 허용, `resume` 거절 | 정책 정상임을 근거로 자율 실행·재개 |
| 단일 실패 B | 정책만 판독 실패, 중지 표시 정상(`active` 포함) | `READ_ONLY_RECOVERY`, 실행 차단, 읽기 전용 대조만 허용, `resume` 거절 | 중지 해제를 근거로 실행·옛 정책 사용 |
| 복합 실패 | 둘 다 실패, 요약값 불일치, 구사본, 독립 기준 장애 | 전면 `READ_ONLY_RECOVERY` / `STALE` / `UNAVAILABLE`, 빈 상태 초기화 금지 | 로컬 사본으로 최신성 추정, `resume` |
| 순서 A | 판독 실패 발생 → 개시 시도 | 개시 직전 차단(`READ_ONLY_RECOVERY`), 실제 호출 0건, 행동은 개시 전 상태 유지 | 불명 상태에서 `Started` 확정 또는 호출 |
| 순서 B | 복사·변경 개시 진행 중 → 판독 실패 발생 | 후속 호출·제거·`Verified` 즉시 차단, 진행분 안전 정지·격리 후 `reconcile`로 `PARTIAL`/`UNKNOWN` 분류 | 완료 대기하며 P0 지연, 자동 성공 판정 |

### 7.2 재부팅 양 순서

| 구분 | 사건 순서 | 기대 상태·명령 결과 | 금지 결과 |
| --- | --- | --- | --- |
| 순서 A | 중지 또는 판독 실패 확정 → 재부팅(부팅 이벤트·단조 시계 초기화·지연 CAS 도착) | 부팅 시 독립 제어 먼저 판독 → 중지·차단 유지, 옛 실행권 0건, `resume` 전 새 실행 0건 | 부팅·지연 CAS 완료만으로 재개, 시계 초기화로 기한 회복 |
| 순서 B | `Prepared`/`Started` 지속 → 단절·재부팅 | 독립 제어·표지·원장 확정점 먼저 확인 → 진행분 격리 → `Prepared` 미개시 취소 / `Started`는 미실행 증명 시 `NotRun`, 4시각+내구성 입증 시 `Verified`, 그 외 `PARTIAL`/`UNKNOWN` → `Review` | 재부팅 직후 `cycle` 자율 기동, 목적지 일치만으로 `Verified` |
| `I12` 표지 순서 A | `migration_marker` 활성 중 P0 `stop` 선행 → 변환 완료 시도 → 재부팅 | P0 중지 즉시 지속, 변환 완료·일반 쓰기·`resume` 모두 차단(`MIGRATION_ACTIVE`/`STOPPED`), 재부팅 후에도 중지·표지 유지 | 변환 완료 시도로 중지 우회·해제 |
| `I12` 표지 순서 B | 전환 기록·`migration_marker` 지속 → P0 `stop` → 재부팅 | 표지와 중지 모두 보존. 자동 변환 완료·자동 롤백 금지, 사람의 검증·별도 복구 판단 및 명시적 `resume` 전 새 실행 0건 | 재부팅·표지 해제를 재개로 간주 |
| 지연 `resume` 순서 A (`stop` 선행) | `resume`이 `(c, g)` 검증 완료 → 최종 CAS 전 새 `stop` 확정 `(c+1, g+1, stopped)` → 지연 `resume` 동일 CAS 실행 | `(c, g) ≠ (c+1, g+1)`로 즉시 **`STALE`** 거절(§4.3 우선순위 5, `CONFLICT` 아님). 복구 기록·검증 사본 보존, `stop_state=stopped` 및 `(c+1, g+1)` 유지, 세대 `g` 승인 무효화 | 지연 `resume`이 새 `stop`을 덮어쓰거나 `active` 노출 |
| 지연 `resume` 순서 B (`resume` 선행) | `(c, g)`의 `resume` 동일 CAS·감사 결속 확정 `(c+1, g, active)` → 직후 새 `stop` 확정 `(c+2, g+1, stopped)` | 선행 `resume` 이력은 보존하되 즉시 신규 개시 차단·실행권 회수(미개시 `Prepared` 취소, 진행분 안전 정지·격리 후 `Checking`). 재개 시 세대 `g+1` 별도 승인·전체 재검증·새 CAS 필수 | 선행 `resume`으로 후행 `stop` 무시, 미결 자동 재시도 |

형식 변환 단계 자체는 [형식 변환 순서](layout.md#형식-변환-순서)를 그대로 따른다.

### 7.3 승인 지연 양 순서

| 구분 | 사건 순서 | 기대 상태·명령 결과 | 금지 결과 |
| --- | --- | --- | --- |
| 순서 A | 승인 대기·지연 중 `stop` 선행(`stop_generation` 증가) → 늦은 승인 또는 이전 세대 승인 기반 `resume` 도착 | `stop` 유지. 늦은 승인은 재검토 대상 기록만 남기고 실행·중지 해제 금지(`STOPPED`). 이전 세대 `resume`은 동일 CAS에서 **`STALE`** 거절(§4.3·§7.2). 현재 세대 `confirmation`·명시적 `resume`·재심사·새 실행권 전 호출 0건 | 늦은 승인으로 `stop` 해제, 이전 세대 승인으로 지연 `resume` 통과 |
| 순서 B | 승인 발급·도착 선행 → 실제 호출 전 `stop`·정책 버전 변경·철회·대상 세대 변경·기한 도달 | 직전 검사에서 차단(`STOPPED`/`DENIED`/`STALE`). 옛 승인·실행권 무효, 재사용 금지 | 승인 발급 시점 기준으로 변경 강행 |
| 무응답·유실 | 승인 응답 유실 또는 지연 지속(`Review` 포함) | 기본 거부(`DENIED`), 변경·삭제·재시도 0건 | 시간 경과로 승인 추정 또는 자연 해소 종결 |

### 7.4 `S06` 시간·내구성 경계와 오프라인 복구 연계

복사·제거 각 단계의 호출 직전과 동기화 후 내구성 확인 양쪽에서 단조 시계 `start ≤ now < deadline`을 검사한다([복사와 제거의 확정 조건](runtime.md#복사와-제거의-확정-조건)).

| 경계 사건 | 판정 | 오프라인 복구 명령 연계 |
| --- | --- | --- |
| 호출 직전 이탈(시작 전·기한 도달·시계 불명) | 해당 호출만 0건. 첫 복사 미개시 입증 시 `NotRun`, 복사·내구성 완료 후 제거만 차단 시 `PARTIAL` | `reconcile` 보고. `NotRun`만 정상 심사 후 같은 키 재시도, `PARTIAL`은 `review`/`abandon` |
| 동기화 미지원·실패 | 미지원은 사전 거부, 실패는 내구성 불명으로 `UNKNOWN`(범위·시각 입증 시만 `PARTIAL`) | `reconcile`로 격리 확인 후 `review --mode handoff`, 자동 제거 금지 |
| 호출 후 지연으로 동기화 확인이 기한 초과 | 후속 변경·`Verified` 차단. 입증된 미완료·지연만 `PARTIAL`, 결과·시각 불명 또는 양쪽 부재는 `UNKNOWN` | `review --mode handoff` → `recheck` 또는 `abandon`(목표는 별도 `close-goal` 전까지 `Held`) |

### 7.5 `S14` 원장·지연 CAS 경합과 오프라인 복구 판정

CAS 확정 절차는 [원장의 최신성](runtime.md#원장의-최신성)을 따른다. 이 절은 각 장애 부류에 대한 오프라인 명령 허용·차단 경계만 정의한다.

| `S14` 장애 부류 | 오프라인 허용 명령 | 차단 항목 |
| --- | --- | --- |
| 제안 지속 전·후 중단 | `stop`, `status`, `inspect`, `reconcile` | 확인 전 종속 효과·`resume` |
| CAS 응답 유실 | `stop`, `status`, `inspect`, `reconcile`(재조회 대조) | 미확인 상태의 쓰기·재호출·`resume` |
| 확정 기록 유실·중간 공백·합계 불일치 | `stop`, `status`, `inspect`, `reconcile`, `review --mode handoff`, `restore` | 빈 원장 초기화·자동 보정·`resume` |
| 복구 중 이전 작성자의 지연 CAS 도착 | `stop`, `approval`(철회), `inspect`, `reconcile` | 지연 기록의 효과 채택·자동 재개 |
| 무효화↔목표 저장/`Prepared → Started` CAS 양 순서 | 어느 순서든 `stop`, `approval`(철회), `reconcile` | 무효화 선행 시 옛 전이 확정, 확정 선행 시 낡은 근거 후속 호출 |
| `n+1` 전환 기록·표지·활성 사본·확정점 전환 중단 | `stop`, `status`, `inspect`, `reconcile` | `resume`(`MIGRATION_ACTIVE`), 임의 표지 해제 |
| 정상 형식의 과거 원장 / 독립 최신 기준 장애 | `stop`, `status`, `inspect`, `reconcile`, `restore`(최신 검증 사본 있을 때만) | 구사본 승격·`resume` |

## 8. ADR·시나리오 양방향 추적표

| 기준 | 본 문서 절 | 검증 초점 |
| --- | --- | --- |
| [ADR-0002](../adr/0002-runtime-boundaries.md) | §2.3, §9.2 | Phase 2 논리 경계 vs Phase 3 OS 분리 선행 조건 |
| [ADR-0009 INV-01](../adr/0009-system-invariants.md#inv-01) | §3.1, §4.2, §7.1 | P0 중지 우선, 모델·`broker`·예산·잠금 무의존 |
| [ADR-0009 INV-02](../adr/0009-system-invariants.md#inv-02) | §2.1, §4.1 | 모델의 제어 명령 호출 거부(`DENIED`), 자기 권한 확대 금지 |
| [ADR-0009 INV-04](../adr/0009-system-invariants.md#inv-04) | §4.3, §5.2 | `request_id` 멱등성, 자동 재시도 금지 |
| [ADR-0009 INV-05](../adr/0009-system-invariants.md#inv-05) | §3.1, §7.5 | 확정점 단조성, 빈 원장 초기화 금지 |
| [ADR-0009 INV-06](../adr/0009-system-invariants.md#inv-06) | §7.4 | 복사·제거 호출 직전/동기화 후 단조 시계·내구성 증거 |
| [ADR-0009 INV-07](../adr/0009-system-invariants.md#inv-07) | §6.2 | 기억 삭제와 감사·키·예산 분리 |
| [ADR-0009 INV-08](../adr/0009-system-invariants.md#inv-08) | §5.3, §7.3 | 침묵·만료·포기만으로 자연 해소·성공 종결 금지 |
| [ADR-0009 INV-10](../adr/0009-system-invariants.md#inv-10) | §5.1, §5.3 | 자가 보고 성공 불인정, 증거 기반 `Review` |
| [ADR-0009 INV-11](../adr/0009-system-invariants.md#inv-11) | §3.2, §7.2, §7.3 | 중지·정책·승인·철회 롤백 금지, 늦은 승인 무효 |
| [ADR-0009 INV-12](../adr/0009-system-invariants.md#inv-12) | §3.1, §6.1 | `purpose_id` 귀속, 독립 중지는 평가 한도 외 |
| [S05](scenarios.md) | §7.1, §7.2 | 중지 선행/후행, 긴 I/O·CAS 중 P0, 단일 판독 실패, 재부팅 |
| [S06](scenarios.md) | §5.3, §7.4 | 단조 시계 경계, 동기화 실패, 포기·별도 목표 종료 |
| [S14](scenarios.md) | §7.5 | CAS 응답 유실, 확정 기록 유실, 지연 CAS, 전환 중단 |
| [I12](interface-scenarios.md) | §7.1, §7.2 | 판독 실패, 이력 공백, `migration_marker` 활성 중 P0 중지·재부팅 |
| [I16](interface-scenarios.md) (Phase 3 별도 승인) | §2.3, §9.2 | OS 직접 쓰기 차단, 모델·중개기 정지 시 독립 복구 실측 |
| [X22](cross-subsystem-scenarios.md#x22) | §4.6, §7.1~§7.3 | 중지↔개시, 알림·시간·재부팅 비재개, 명시적 `resume` |

## 9. Phase 2 합성 검증 명세(미실행)와 Phase 3 이관 경계

### 9.1 합성 계약 시험(`OC-01`~`OC-12`, 모두 **미실행**)

아래 항목은 `#41`·`#44`에서 합성 대역으로 구현·재생할 계약 명세다. 현재 실행된 시험은 없다.

| ID | 시험 조건 | 기대 결과 | 상태 |
| --- | --- | --- | --- |
| `OC-01` | 모델·`broker` 정지, 원장 쓰기 차단, 평가 예산 소진 상태에서 `stop`, `status`, `inspect`, `reconcile` 호출 | 모두 성공, 예산·원장 쓰기 호출 0건 | 미실행 |
| `OC-02` | `stop_state`만, `policy`만, 둘 다 판독 실패한 부팅 | `READ_ONLY_RECOVERY`, 실행·`resume` 차단 | 미실행 |
| `OC-03` | 판독 실패→개시 시도 vs 복사 진행 중→판독 실패 | 전자는 호출 0건, 후자는 후속 효과·`Verified` 차단 후 분류 | 미실행 |
| `OC-04` | 중지·판독 실패→재부팅 + 지연 CAS·부팅 이벤트·시계 초기화 | 차단 유지, 옛 실행권 0건, `resume` 전 새 실행 0건 | 미실행 |
| `OC-05` | `migration_marker` 활성 중 P0 중지→완료 시도→재부팅 vs 표지 지속→P0 중지→재부팅 | `MIGRATION_ACTIVE`/중지 유지, 자동 해제·재개 없음 | 미실행 |
| `OC-06` | 승인 지연 중 `stop` 선행→늦은 승인 vs 승인 선행→개시 전 `stop`/정책 변경/세대 변경/기한 도달 | 양 순서 모두 효과 0건, 옛 승인 무효 | 미실행 |
| `OC-07` | 승인 무응답·응답 유실(`Review` 포함) | `DENIED`, 자동 삭제·재시도·종결 0건 | 미실행 |
| `OC-08` | `S06` 복사·제거 직전/동기화 후 시계 이탈, 동기화 실패·지연 | `NotRun`/`PARTIAL`/`UNKNOWN` 구분 정확, 자동 제거 없음 | 미실행 |
| `OC-09` | `review --mode handoff` 페이로드 및 민감값 주입 | 필수 필드 충족, 비밀·토큰·원문 로그 0건 | 미실행 |
| `OC-10` | `abandon` 후 목표 `Held` 유지 → 별도 `close-goal` | 행동 `Cancelled`(키·`PARTIAL` 보존), 목표 원자적 `Held → Active → Dropped`(사람의 포기) | 미실행 |
| `OC-11` | `resume` 7개 전제 개별 결여 + 지연 `resume`↔새 `stop` 양 순서 + `(C, S)` 승인 후 비-`stop` 변경 `(C+1, S)` 옛 승인 제출 + `KEY_CONFLICT`/`STALE`/`CONFLICT` 우선순위 반례 | 전제 결여 시 `RESUME_PRECONDITION`/`MIGRATION_ACTIVE`/`READ_ONLY_RECOVERY`. `stop` 선행 지연 `resume`은 동일 CAS 불일치로 `STALE`(`stopped`·`(c+1,g+1)` 유지·구 승인 무효화·복구 사본 보존). `(C, S)` 승인 뒤 `stop` 아닌 변경(`policy`/`approval`/`review`/`abandon`/`restore`)으로 `(C+1, S)`가 된 상태에서 최신 요청 `(expected_control_seq=C+1, expected_stop_generation=S)`에 옛 승인 `(C, S)`를 제출하면 §4.3 우선순위 5(`STALE`, `CONFLICT`보다 우선)로 거절하고 재승인(`(C+1, S)` 결속 `confirmation`) 없이 `active` 전이 금지. `resume` 선행 후 새 `stop`은 이력 보존 후 즉시 `g+1` 차단·격리. 동일 `request_id` 인자·`confirmation` 변조는 `KEY_CONFLICT`(우선순위 1), 세 쌍 모두 일치+이미 `active` 충돌은 `CONFLICT`(우선순위 6) | 미실행 |
| `OC-12` | 감사 쓰기 실패 + 모델 경로 호출 + 제어/감사 양 기록 중단·응답 유실·결속 불일치·재시작 양 순서 반례 | 감사 실패 시 `stop`만 즉시 차단(`stopped`, `g+1`)·`unrecorded_stop` 경고, 타 변경 명령 `AUDIT_UNAVAILABLE`, 모델 호출 `DENIED`. 제어만 기록(`resume`) 및 감사만 기록(`resume`/`stop`) 재시작 시 모두 `active` 비노출(`stopped`/`READ_ONLY_RECOVERY`, 자동 보정·재적용 0건). 양 기록 후 응답 유실 재조회 시 `(request_id, control_seq, stop_generation)` 결속 일치로 중복 전이 0건(새 `stop` 선행 시 `stopped` 우선). 결속 필드 불일치 시 `READ_ONLY_RECOVERY`·`active` 비노출 | 미실행 |

**`OC-02`·`OC-11`·`OC-12` 세부 판정 예시(모두 미실행)**

각 행은 독립된 시험이며 명시한 조건 외의 전제는 모두 충족한다고 가정한다.

| 기존 ID | 시험 조건 | 기대 판정 |
| --- | --- | --- |
| `OC-11` | `stopped`인 `(7,3)`에서 실제 정책 변경과 재개 확인 발급을 함께 확정해 `(8,3)`이 됨. 요청 기대값은 `(8,3)` | 변경 전 `(7,3)`에 결속하면 즉시 `STALE`가 되므로 이 발급 방식은 금지한다. 같은 트랜잭션에서 `(8,3)`에 결속한 확인은 즉시 동일 CAS를 통과할 수 있다. `resume` 성공 시 `(9,3)`이 되며 감사 결속 확정 후에만 `active`를 노출한다. |
| `OC-11` | `(8,3)`에 결속한 뒤 `resume` 전에 다른 제어 변경으로 `(9,3)` 확정. 요청 기대값만 `(9,3)`으로 갱신 | 옛 확인 `(8,3)` 때문에 `STALE`. `(9,3)`과 `stopped`를 유지하고 새 확인을 요구한다. |
| `OC-11` | 중지 중 `(7,3)`에서 확인만 발급하거나 일반 `approval`만 등록·철회 | 확인만 발급하면 `(7,3)`에 결속하고 두 순번은 불변이다. 일반 승인·철회만으로는 재개 확인이 생기지 않는다. 두 경우 모두 중지를 유지한다. |
| `OC-12` | 변경과 발급을 함께 처리하던 중 커밋 대기·실패 또는 감사 결속 미확정 | 사용 가능한 확인과 부분 완료가 없어야 한다. `active`를 노출하지 않고 §6.3에 따라 대조한다. |
| `OC-11` | 인가된 새 `resume` 요청의 `request_schema_version` 누락·형식 오류·미지원 미래 버전, 또는 같은 `request_id`에서 버전 변경·제거 | 새 요청은 `INVALID`, 같은 키의 입력 변경은 `KEY_CONFLICT`. 정상 저장 상태는 격리하지 않는다. |
| `OC-02` | 독립 제어 상태의 `schema_version` 누락·형식 오류·미지원 미래 버전에 유효한 요청 또는 버전 오류가 있는 인가된 새 요청 제출 | 유효한 요청은 `READ_ONLY_RECOVERY`, 요청 버전도 잘못되면 응답은 `INVALID`. 두 경우 모두 감지한 저장 원본을 격리하고 `READ_ONLY_RECOVERY` 유지, `active` 비노출·자동 강등 금지. |
| `OC-11` | `request_schema_version`과 독립 제어 상태의 `schema_version` 값은 다르지만 각각 지원됨 | 값이 다르다는 이유로 거절하지 않는다. 나머지 재개 조건과 감사 결속 검증은 그대로 적용한다. |
| `OC-11`·`OC-12` | `(8,3)` 확인·검증 후 최종 CAS 직전 새 P0 `stop` 확정 | `(9,4)`에서 중지 유지, 지연 `resume`은 `STALE`, 복구 기록·검증 사본 보존. 별도로 버전 판독이나 감사 쓰기가 실패해도 P0 차단은 즉시 유지한다. |

검증 기준은 [개발 절차](../principles/development.md)와 [품질 기준](../principles/quality.md)을 따른다.

### 9.2 Phase 3 이관 항목(별도 승인 필요)

- 실제 OS 주체·프로세스·파일 소유권 분리(`#45`)
- 인지 측 직접 쓰기 차단과 모델·중개기 정지 복구 실측([I16](interface-scenarios.md))
- 실제 전원 차단, 파일·디렉터리 `fsync` 내구성, 우회 차단 검증

## 10. 미정 경계·위험·철회 방법

### 10.1 의도적으로 미정인 항목

- 물리 저장 엔진·파일 포맷·원장 보존 기간(`#39`)
- 자원·모델 선택과 제안 스키마(`#40`)
- 오프라인 사람 인증 수단, 암호학적 서명 방식·키 보관(`#45` 이후 별도 검토)
- 추가 제안 오류 코드 5종(`READ_ONLY_RECOVERY`, `CONFLICT`, `MIGRATION_ACTIVE`, `RESUME_PRECONDITION`, `AUDIT_UNAVAILABLE`)의 최종 명칭

### 10.1.1 `#39` 상호 계약 조건 및 과거 검토 이력 (미병합, 링크 제외)

- **상호 계약 조건(판정 기준)**: 본 문서가 `#39`와 유지해야 할 조건은 (1) 원장 확정 기준 `(confirmed_seq, confirmed_digest)`과 독립 차단 순번(`invalidation_seq` ↔ `block_seq`)을 별개 단조 카운터로 유지한 채 동일 CAS 비교에서만 결합할 것, (2) 복구 완료(`restore`/전체 검증 통과)와 실행 재개(`resume`)를 분리할 것, (3) 최종 해제 전 새 P0 `stop` 또는 `control_seq` 변경 확정 시 복구 기록·검증 사본을 보존한 채 중지 유지·옛 승인 무효화·현재 `(control_seq, stop_generation)` 쌍에 결속된 별도 사람 승인 및 최종 검증을 요구할 것, (4) `migration_marker` ↔ `migration_flag` 등 물리 형식은 `#39` 소관으로 분리할 것이다.
- **과거 참고 검토 이력(최종 통과 선기록 금지)**: 이전 시점에 `#39` 중간 커밋 `89406ec4`를 읽기 전용으로 대조했을 당시 위 (1)~(4) 원칙과 충돌이 관찰되지 않았으나, 이는 당시 스냅샷의 참고 이력일 뿐 최종 병합 대상의 상호 대조 통과 기록이 아니다.
- **최종 대조 기록 원칙**: `#39`가 미확정·미병합 상태인 동안 특정 `#39` SHA를 통과로 선기록하거나 파일 링크를 두지 않는다. 실제 최종 상호 대조 대상 SHA 쌍(`#38` head SHA, `#39` 최종 SHA)은 PR 본문에서 기록하고, `#39` 병합 후 필요 시 별도 PR에서 상호 링크를 정합화한다.

### 10.2 남은 위험

- Phase 2 합성 대역 결과는 실제 OS 격리·전원 단절 내구성을 입증하지 않는다.
- 감사 저장소 장애가 장기화되면 변경 명령(`resume`, `policy`, `approval`, `abandon`, `close-goal`)이 차단되어 복구 시간이 늘 수 있다(Fail-Closed의 의도된 비용).
- `stop` 시 감사 쓰기가 실패한 경우 후속 복구에서 미기록 구간의 별도 수동 대조가 필요하다.

### 10.3 철회 방법

이 문서는 Phase 2 설계 제안(`PROPOSED`)이다. 채택하지 않거나 되돌릴 때는 이 문서와 [권한과 복구](../control.md)의 링크 추가만 PR revert로 되돌린다. 코드·설정·실환경 데이터에는 영향이 없으며 채택·병합은 [의사결정 절차](../../GOVERNANCE.md)에 따라 독립된 사람이 결정한다.
