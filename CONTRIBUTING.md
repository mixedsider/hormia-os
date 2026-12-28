# 기여 안내

[개발 원칙과 규칙 색인](docs/principles/constitution.md)에서 변경에 해당하는 기준을 찾는다. 취약점은 공개 이슈 대신 [보안 안내](SECURITY.md)를 먼저 확인한다.

## 변경 준비

- 문제, 목적, 제외 범위와 성공·실패 사례를 먼저 제안한다. [개발 절차](docs/principles/development.md)에 따라 명세를 작성하고 중요한 결정은 [ADR](docs/adr/README.md)로 검토받는다.
- 최신 `main`에서 목적별로 `feature/<topic>`, `fix/<topic>`, `docs/<topic>`, `refactor/<topic>`, `experiment/<topic>`, `release/<version>` 중 하나를 만든다. 실험은 제품 구현이나 출시로 표시하지 않는다.
- 커밋은 영문 Conventional Commits 형식으로 작성한다. 예: `docs: clarify recovery criteria`, `fix(runtime): preserve stop state across restarts`. 호환성을 깨면 `!` 또는 `BREAKING CHANGE:`로 알린다.

## PR 제출 전

- [ ] 한 가지 목적만 담고 동작·계약·관련 문서와 필요한 번역을 같은 PR에 반영했다.
- [ ] 코드 변경은 실패 재현, 통과, 회귀·통합 시험 결과를 기록했다. 문서는 `git diff --check`와 스테이징 후 `git diff --cached --check`를 실행하고 상대 링크, 언어 전환과 표시 언어를 확인했다.
- [ ] 전체 파일 목록, 차이와 커밋 정보에 의도하지 않은 파일·비밀·개인정보가 없는지 검토했다.
- [ ] PR에 목적, 변경 범위, 관련 결정, 재현 절차와 실제 결과, 미실행 항목, 위험과 되돌리는 방법을 적었다.

`main`을 대상으로 PR을 열고 [리뷰 절차](GOVERNANCE.md)를 따른다. 직접 푸시와 강제 푸시는 금지한다. AI를 사용한 기여에는 [AI 작업 규칙](AGENTS.md)도 적용한다.
