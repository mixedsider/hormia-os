# 코드 소유권과 Write-Scope

## Write-Scope 문법

`Write-Scope: path1,path2`

- 쉼표로 구분한다. 쉼표 뒤에만 공백 한 칸을 선택적으로 허용한다.
- 항목은 저장소 루트 기준의 정확한 파일 경로이거나, `/`로 끝나는 디렉터리이다.
- glob과 와일드카드(`*`, `?`, `**`)는 쓰지 않는다.
- 빈 값은 허용하지 않는다. `Depends-On`과 달리 `none`은 빈 범위를 뜻하지 않는다. 쓰기가 없으면 구현 이슈가 아니다.
- 이슈가 실제로 수정하는 모든 경로를 포함해야 한다. 이름 변경 전후를 모두 포함한다. 절대 경로, 빈 구성 요소와 `.`·`..`는 금지한다.

## 충돌 판정 알고리즘

두 이슈 A, B의 항목 a, b에 대해 다음 중 하나면 겹친다.

1. a와 b가 같은 파일이다.
2. a가 디렉터리이고 b가 그 하위의 파일이나 디렉터리이다(부모-자식).
3. b가 디렉터리이고 a가 그 하위의 파일이나 디렉터리이다.
4. 둘 다 디렉터리이고 같다.

파일과 디렉터리가 같은 위치를 차지하거나 파일이 다른 경로의 부모가 되어도 충돌한다. 예를 들어 `docs/a`와 `docs/a/b`는 충돌하고 `docs/a/`와 `docs/ab/`는 겹치지 않는다.

1. 열린 이슈 중 `status:in-progress`, `status:review`, `status:changes-requested`와 모든 열린 PR(초안 포함)의 예약을 전부 조회한다. 정지·인계 중인 작업의 범위도 운영상 계속 보존한다.
2. 다른 작업과 이슈·브랜치·경로가 겹치거나 목록·선언이 불완전하면 중단한다. 선행 작업으로 조율한 경우 승인 후 `Depends-On`에 추가하고 완료를 기다린다.
3. 범위 확장은 먼저 멈추고 사람의 승인을 받는다. 변경 전후 충돌과 실제 본문을 재확인하고 다시 리뷰받는다.

## 신규 보고 대상 시험의 기본 쓰기 범위

[CI 시험 보고서](ci-report.md#신규-보고-대상-시험-등록)가 수집하는 새 시험을 추가하는 구현 이슈는 최초 등록 시 제품·시험 변경 경로에 더해 다음 네 파일을 `Write-Scope`에 각각 정확한 경로로 명시한다.

- `tests/catalog/ci-report.json`
- `tests/ci-report/check_local.py`
- `tests/ci-report/test_report.py`
- `tests/ci-report/test_publish.py`

이 파일들은 여러 시험이 공유하므로 쓰기 예약을 직렬화한다. 중복 예약이 있으면 작업을 시작하지 않는다. 선행 작업으로 조율한 경우에는 승인 후 `Depends-On`에 기록하고 선행 이슈가 `completed`로 닫힐 때까지 기다린다. 이 기본 범위는 기존 이슈의 예약을 자동으로 확대하지 않는다. 기존 승인 범위 밖의 변경이 필요하면 작업을 멈추고 사람의 승인과 충돌 재확인을 거친다.

## 영역(area) 매핑

아래 구현 후보는 [`docs/architecture/layout.md`](../architecture/layout.md)의 후보이며, 해당 경로가 생기기 전까지 확정이 아니다.

| `area:` | 현재 경로 | 후보 경로 (`layout.md` 기준) |
|---------|-----------|-------------------------------|
| `core` | 없음 | `Cargo.toml`, `src/lib.rs`, `src/domain.rs`, `src/ports.rs` |
| `cognitive` | 없음 | `src/cognition.rs`, `src/cycle.rs` |
| `memory` | 없음 | `docs/architecture/memory-architecture.md` 참조(별도 파일 미정) |
| `broker` | 없음 | `src/broker.rs` |
| `capability` | 없음 | `src/adapters.rs`, `docs/architecture/capability-acquisition.md` 참조 |
| `security` | `SECURITY.md`(보호) | `docs/architecture/capability-isolation.md`, `docs/control.md` 참조 |
| `runtime` | 없음 | `src/main.rs`, `tests/runtime.rs` |
| `ci` | `.github/workflows/ci.yml`, `scripts/test`, `tests/` | 동일 |
| `docs` | `docs/` | 동일 |

- 후보 경로가 실제로 생기면 이 표를 갱신한다. 갱신은 별도 이슈로 한다.
- 이슈의 `area:`는 `Write-Scope`와 일치해야 한다.

## 공유·보호 파일 직렬화

다음 파일은 한 번에 하나의 이슈만 수정한다. 대기 중인 이슈는 `Depends-On`으로 순서를 정한다.

- `AGENTS.md`
- `CONTRIBUTING.md`
- `GOVERNANCE.md`
- `SECURITY.md`
- `docs/principles/`
- `docs/adr/README.md`
- `README*.md`
- `.github/workflows/ci.yml`
- `scripts/test`
- `tests/harness.sh`
- 향후 `Cargo.toml`, `Cargo.lock`

규칙:

- 보호 파일(`AGENTS.md`, `CONTRIBUTING.md`, `GOVERNANCE.md`, `SECURITY.md`, `docs/principles/`)은 명시적 인간 승인 없이 수정하지 않는다. 승인이 없거나 범위를 벗어나면 작업을 멈추고 기존 변경을 보존한 채 사람에게 알린다.
