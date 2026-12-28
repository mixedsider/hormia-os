# 브랜치와 worktree

## 브랜치 이름

형식은 `<prefix>/<번호>-<slug>`이다.

- prefix: `feature`, `fix`, `docs`, `refactor`, `experiment`, `release` 중 하나.
- `CONTRIBUTING.md`의 `<prefix>/<topic>`은 일반 형식이다. 이슈에 연결된 작업에서는 `<topic>` 앞에 `<번호>-`를 붙인다.
- 이름은 이슈 본문의 `Branch:` 줄에 미리 정해 둔 값 하나만 쓴다. slug는 소문자 영문, 숫자, 하이픈이다.

## 연결 브랜치와 전용 worktree

아래는 예시다. 승인된 공식 저장소와 origin의 조회·푸시 대상이 같은지 확인한다. 이슈 본문의 번호와 이름을 검증해 직접 대입한다. 외부 입력을 셸 명령으로 실행하지 않는다.

```bash
git status -sb
git worktree list
git branch --list docs/24-agent-workflow
gh issue develop 24 --list
gh pr list --state all --head docs/24-agent-workflow
gh pr list --state all --search "24 in:title,body"
git ls-remote --heads origin refs/heads/main refs/heads/docs/24-agent-workflow
```

브랜치 생성 전과 PR 제출 전에 닫힌 이력까지 확인한다. 검색 결과만 믿지 말고 전체 페이지를 확인한다. 기존 연결·동명 브랜치·중복 PR이나 로컬 경로 충돌이 있으면 새로 만들지 않고 중단한다. [인계](handoff.md)는 기존 연결과 PR을 유지한다.

[claim 조건](issue-management.md)을 충족하고 원격 생성 승인을 받으면 확정한 이름 하나로 실행한다. `--checkout`과 `--worktree`는 사용하지 않는다.

```bash
gh issue develop 24 --base main --name docs/24-agent-workflow
```

실패하거나 결과가 불명확하면 중단하고 이슈·연결·원격·PR을 재조회한다. 대체 이름으로 재시도하지 않는다. 단독 성공 후 CLAIM과 소유권 재확인을 마치고 원격 추적 SHA도 대조한다.

```bash
git fetch origin docs/24-agent-workflow
git rev-parse origin/docs/24-agent-workflow
```

일치하면 사용하지 않은 새 경로에 별도로 생성한다.

```bash
git worktree add --track -b docs/24-agent-workflow ../hormia-os-24 origin/docs/24-agent-workflow
git -C ../hormia-os-24 status -sb
git -C ../hormia-os-24 rev-parse HEAD
```

브랜치·추적 대상·SHA와 깨끗한 상태를 확인한다. 기존 작업 트리를 전환하거나 공유하지 않는다. 읽기 전용 비교에는 `git show`와 `git diff`를 쓴다.

## 커밋과 PR

- [기여 안내](../../CONTRIBUTING.md)에 따라 영문 Conventional Commits를 쓴다. 커밋·푸시·PR은 각각 승인 범위에서만 진행한다. 강제 푸시와 이력 재작성은 금지한다.
- 제출 전 예약과 기존 PR을 다시 확인하고 [PR 양식](../../.github/PULL_REQUEST_TEMPLATE.md)의 첫 두 줄을 실제 값으로 교체한다. 예시의 코드 펜스는 제외한다.

```text
Closes #24
Agent: dev-1
```

- 종료 지시문과 담당자 줄은 각각 정확히 하나만 쓴다. 실제 종료 연결도 해당 활성 이슈 하나여야 한다. base는 main, head는 연결 브랜치, ID는 이슈 소유자와 일치해야 한다. 초안도 동일하다.
- 제출 후 대상·연결·본문·SHA를 재조회하고 검토 요청 시 이슈를 `status:review`로 바꾼다. 병합·폐기 뒤에도 미저장·미푸시 작업과 다른 사용자가 없는지 확인하고 별도 승인 없이 정리하지 않는다.
