# 멀티 에이전트 워크플로

여러 논리 에이전트가 하나의 저장소에서 충돌 없이 병렬 작업하기 위한 규칙이다. 원칙 문서(`docs/principles/`), `CONTRIBUTING.md`, `GOVERNANCE.md`, `SECURITY.md`를 대체하지 않으며 그 위에서 동작한다.

## 불변식

> 구현 이슈 1개 = 소유자(논리 에이전트 ID) 1명 = `gh issue develop` 연결 브랜치 1개 = 활성 쓰기 worktree 1개 = PR 1개.

- 모든 에이전트가 GitHub 계정 하나를 공유할 수 있다. 귀속은 `Agent: <논리ID>`로 기록한다.
- 작업 전에 이슈·PR을 open/closed 모두 검색해 중복을 확인한다.
- `Write-Scope`가 겹치는 작업은 동시에 진행하지 않는다.
- AI 리뷰는 보조 수단이다. 독립된 인간 승인과 병합을 대체하지 않는다.
- 공개 채널에 보안 민감 정보를 쓰지 않는다.

## 문서 구성

| 문서 | 내용 |
|------|------|
| [issue-management.md](issue-management.md) | 중복 검색, 라벨, 메타데이터, claim |
| [branch-and-worktree.md](branch-and-worktree.md) | 브랜치, worktree, PR·커밋 |
| [code-ownership.md](code-ownership.md) | `Write-Scope`, 보호 파일 |
| [agent-review.md](agent-review.md) | SHA 고정 교차 리뷰 |
| [handoff.md](handoff.md) | 중단·인수인계 |

## 상태 모델

두 체계는 서로 다르다. 혼용하지 않는다.

- `status:*`: GitHub 이슈 워크플로 라벨. 작업 진행 상황을 나타낸다.
- 증거 상태: `docs/principles/development.md`의 기능 상태(`PROPOSED`, `APPROVED`, `IMPLEMENTING`, `IMPLEMENTED`, `VERIFIED`, `RELEASED`, `DEPRECATED`). 기능이 갖춘 증거를 나타낸다.

| 이슈 라벨 | 다음 행동 |
| --- | --- |
| `status:backlog` | 중복 검색 후 등록하고 실제 번호로 본문을 정규화한다. 분류 담당자가 선택값을 라벨로 반영한다. |
| `status:ready` | 사람의 범위 승인과 선행 이슈의 완료를 확인하고 예약 충돌을 검사한다. |
| `status:in-progress` | 승인된 원격 연결 브랜치 생성과 CLAIM 기록을 확인한 단일 소유자가 새 worktree에서 작업한다. |
| `status:review` | 한 이슈를 닫는 PR을 제출하고 해당 SHA의 검토를 요청한다. |
| `status:changes-requested` | 소유자가 수정 후 새 SHA로 검토를 다시 요청한다. |
| `status:blocked` | 장애가 해소되고 재개가 승인될 때까지 작업을 멈춘다. |
| `status:handoff` | 쓰기를 멈추고 승인된 인수자에게 순서대로 넘긴다. |

## 병합 전 판정

파서와 자동 검사 기준의 정본은 `scripts/agent-policy/README.md`다. 기존 [CI](../../.github/workflows/ci.yml)는 `./scripts/test`를 실행한다. 읽기 전용 정책 검사는 조회 시점의 스냅샷이다. 예약을 잠그거나 이후 이슈·라벨 변경을 자동으로 반영한다고 가정하지 않는다.

활성 이슈 세 상태(in-progress, review, changes-requested)와 초안을 포함한 모든 열린 PR의 범위를 확인한다. 정지·인계 중에도 예약을 보존한다. 이때 열린 PR은 활성 상태로 재개하기 전까지 검사를 통과할 수 없다.

병합 직전에 사람이 이슈 본문·라벨·의존성, 모든 예약, 연결 브랜치·소유자, 최신 base와 head SHA, 변경 파일과 검증·승인 근거를 다시 조회한다. 불일치나 조회 실패가 있으면 병합을 보류한다. [독립된 사람의 리뷰와 승인](../../GOVERNANCE.md) 후 유지관리자가 병합을 결정한다. 병합 결과와 이슈 종료 사유를 재확인한다. 라벨이나 병합만으로 기능이 `VERIFIED` 또는 `RELEASED`가 되지 않는다.

제품 계약에 영향을 주면 [ADR-0009 시스템 불변 조건](../adr/0009-system-invariants.md)의 관련 항목과 교차 시험도 검토한다. 이 제안 자체로 작업 권한을 얻지 않는다.
