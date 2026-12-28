# 이슈 관리

## 1. 중복 검색

이슈 생성 전과 작업 시작 전에 이슈와 PR을 open/closed 모두 검색한다.

```bash
gh issue list --state all --search "<키워드>"
gh pr list --state all --search "<키워드>"
```

- 동일 범위의 이슈나 PR이 있으면 새로 만들지 않는다. 기존 소유자와 조율할 때까지 작업을 멈춘다.
- 닫힌 항목도 확인해 중복 재작업을 막는다.

## 2. 라벨

기본 라벨 외에 다음 사용자 정의 라벨 26개가 등록되어 있다.

| 그룹 | 값 |
|------|-----|
| `status:` | `backlog`, `ready`, `in-progress`, `review`, `changes-requested`, `blocked`, `handoff` |
| `type:` | `feature`, `bug`, `refactor`, `design`, `test`, `infrastructure` |
| `area:` | `core`, `cognitive`, `memory`, `broker`, `capability`, `security`, `runtime`, `ci`, `docs` |
| `priority:` | `critical`, `high`, `normal`, `low` |

- 이슈에는 `status:`, `type:`, `priority:`를 각각 하나, `area:`를 하나 이상 붙인다.
- `status:*`는 GitHub 워크플로 라벨이며 기능 증거 상태(`PROPOSED` 등)와 다르다.

## 3. 메타데이터 줄

[정책 명세](../../scripts/agent-policy/README.md)에 따라 구현 이슈 본문에 다음 네 필드를 정확히 한 번씩 쓴다. 아래는 24번 이슈 형식의 예시다. 구분용 코드 펜스는 복사하지 않는다. 들여쓰기, 글머리표, 주석, 강조와 줄 끝 공백 없이 대소문자와 콜론 뒤 공백 한 칸을 지킨다.

```text
Branch: docs/24-agent-workflow
Write-Scope: docs/development/, .github/ISSUE_TEMPLATE/
Depends-On: none
Agent: unassigned
```

- [브랜치](branch-and-worktree.md)에는 실제 이슈 번호를 쓴다. [쓰기 범위](code-ownership.md)는 변경할 모든 경로를 포함한다.
- 의존성은 `none` 또는 같은 저장소의 다른 이슈 번호 목록(예시 `#3,#4`)이다. 중복과 자기 참조를 금한다.
- 논리 ID는 영문자나 숫자로 시작하고 영문자·숫자·점·밑줄·하이픈만 쓴다. 미배정 값 `unassigned`는 활성 상태가 아니고 PR이 없을 때만 쓴다.

## 4. Issue Form 등록 후 정규화

양식은 고정 라벨만 붙인다. 네 양식 모두 `status:backlog`를 지정하고 버그·설계·기능 양식은 각각 해당 유형도 지정한다. 분류 담당자가 선택한 area·priority와 개발 양식의 type을 확인해 라벨을 수동으로 붙인다.

등록 후 분류 담당자는 최신 본문을 읽고 입력란의 제목과 응답을 위 네 줄로 교체한다. 나머지 내용은 보존한다. 저장 직전 원본이 바뀌면 중단한다. 승인된 수정 후 `gh issue view 24 --json body,labels,state`처럼 실제 번호로 재조회해 본문과 라벨을 대조한다. 정규화 전에는 claim하지 않는다.

## 5. 부모·자식·의존성

- 큰 작업은 부모 이슈(추적용)와 자식 이슈(구현용)로 나눈다. 구현 이슈에만 불변식이 적용된다.
- 자식 이슈는 본문에 부모 이슈 번호를 참조한다. 구현 PR 본문에서 부모 이슈에는 `Closes`를 쓰지 않고 해당 자식 구현 이슈 번호 하나만 닫는다.
- 선행 작업은 `Depends-On: #번호`로 표현한다. 의존 대상이 모두 완료 사유(`completed`)로 닫히기 전에는 `status:ready`로 바꾸지 않는다.
- 미계획 종료(`not_planned`)는 완료로 인정하지 않는다. 순환 의존이 생기면 작업을 중단하고 이슈를 재분할한다.

## 6. Claim 프로토콜

1. 승인 범위, `status:ready`, `Agent: unassigned`, 의존 완료, 예약과 기존 CLAIM·브랜치·PR 부재를 확인한다.
2. [연결 브랜치 생성](branch-and-worktree.md)에 단독 성공한 후보만 진행한다. 다시 조회해 연결과 원격 SHA가 승인된 main 기준과 일치하고 이슈와 예약에 변동이 없는지 확인한다.
3. 허용된 경우 이슈에 아래 순서로 댓글을 남긴다. 실제 논리 ID, 브랜치, 전체 기준 SHA, 본문과 같은 범위와 의존성을 쓴다.

```text
CLAIM
Agent: dev-1
Branch: docs/24-agent-workflow
Base-SHA: fd3170e968003b6b143c515afe8905af8aa6ab82
Write-Scope: docs/development/, .github/ISSUE_TEMPLATE/
Depends-On: none
```

4. 댓글 ID와 내용을 재조회하고 경쟁 기록이 없는지 확인한다. 승인된 담당자가 본문의 소유자를 교체하고 이슈를 `status:in-progress`로 전환한다. 각 변경 전후 최신 원본과 변경 결과를 비교해 타인의 수정과 다른 라벨을 보존한다.
5. 이슈·댓글·연결 브랜치·원격 SHA·전체 예약과 PR을 다시 읽어 모두 일치한 뒤에만 새 worktree에서 시작한다. 댓글은 잠금이 아니다. 실패·응답 유실·부분 조회·경합 시 쓰기를 멈추고 재조회해 사람에게 알린다. 재게시, 덮어쓰기, 대체 브랜치 생성이나 임의 삭제를 하지 않는다.

## 7. 보안 비공개

취약점, 익스플로잇 입력, 원본 로그, 스크린샷, 비밀, PII는 공개 이슈·PR·댓글·커밋·인수인계 기록에 쓰지 않는다. 비공개 보고 절차는 `SECURITY.md`를 따른다.
