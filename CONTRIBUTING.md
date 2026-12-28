# 기여 안내

[개발 원칙과 규칙 색인](docs/principles/constitution.md)에서 변경에 해당하는 기준을 찾는다. 취약점은 공개 이슈 대신 [보안 안내](SECURITY.md)를 먼저 확인한다.

## 변경 준비

- 문제, 목적, 제외 범위와 성공·실패 사례를 먼저 제안한다. [개발 절차](docs/principles/development.md)에 따라 명세를 작성하고 중요한 결정은 [ADR](docs/adr/README.md)로 검토받는다.
- 최신 `main`에서 목적별로 `feature/<topic>`, `fix/<topic>`, `docs/<topic>`, `refactor/<topic>`, `experiment/<topic>`, `release/<version>` 중 하나를 만든다. 실험은 제품 구현이나 출시로 표시하지 않는다.
- 커밋은 영문 Conventional Commits 형식으로 작성한다. 예: `docs: clarify recovery criteria`, `fix(runtime): preserve stop state across restarts`. 호환성을 깨면 `!` 또는 `BREAKING CHANGE:`로 알린다.

## 문서 CI와 로컬 재현

`main` 대상 PR과 `main` 푸시마다 GitHub Actions의 `Documentation` 작업이 실행된다. 저장소 읽기 권한만 사용하며 외부 링크에 접속하거나 파일을 수정·배포하지 않는다.

- `git diff --check`로 PR은 공통 조상부터 PR 끝까지, 푸시는 이전 커밋부터 새 끝까지의 공백 오류와 충돌 표시를 찾는다. 브랜치 최초 생성 시에는 빈 트리와 비교한다.
- Git이 추적하는 모든 `.md`에서 한 줄짜리 인라인 링크와 이미지의 상대 경로를 문서 위치 기준으로 검사한다. 저장소 안의 추적 파일이어야 한다. 쿼리·앵커, 참조형 링크와 HTML은 검사하지 않는다.
- 루트 README 7개 각각의 첫 줄에는 자기 언어를 포함해 한국어·영어·중국어 간체·스페인어·프랑스어·아랍어·러시아어 README 링크가 모두 있어야 한다. 번역과 표시 언어는 사람이 확인한다.

저장소 루트에서 `origin/main`을 갱신하고 새 파일은 스테이징한 뒤 실행한다(Python 3.10 이상, 추가 패키지 없음).

```sh
git diff --check origin/main...HEAD
python3 -B -m unittest discover -s scripts -v
python3 -B scripts/check_docs.py
```

푸시 범위를 재현하려면 첫 명령 대신 `git diff --check "$BEFORE" "$AFTER"`에 푸시 전후 SHA를 지정한다. 정상일 때는 모두 0으로 종료한다. 대상 파일이나 언어 링크가 빠지면 검사기가 해당 문서와 누락 대상을 출력하고 실패한다. 경로를 고치거나 누락된 항목을 복구한 뒤 다시 실행한다.

## PR 제출 전

- [ ] 한 가지 목적만 담고 동작·계약·관련 문서와 필요한 번역을 같은 PR에 반영했다.
- [ ] 코드 변경은 실패 재현, 통과, 회귀·통합 시험 결과를 기록했다. 문서는 `git diff --check`와 스테이징 후 `git diff --cached --check`를 실행하고 상대 링크, 언어 전환과 표시 언어를 확인했다.
- [ ] 전체 파일 목록, 차이와 커밋 정보에 의도하지 않은 파일·비밀·개인정보가 없는지 검토했다.
- [ ] PR에 목적, 변경 범위, 관련 결정, 재현 절차와 실제 결과, 미실행 항목, 위험과 되돌리는 방법을 적었다.

`main`을 대상으로 PR을 열고 [리뷰 절차](GOVERNANCE.md)를 따른다. 직접 푸시와 강제 푸시는 금지한다. AI를 사용한 기여에는 [AI 작업 규칙](AGENTS.md)도 적용한다.
