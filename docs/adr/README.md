# 아키텍처 결정 기록(ADR)

되돌리기 어렵거나 여러 구성 요소에 영향을 주는 선택의 이유를 보존한다. 예를 들어 Debian 포크, 모델 의존성, 실행권 경계, 기억 보존 정책, 공개 계약 변경은 기록 대상이다. 오탈자나 국소 정리에 별도 기록을 만들지 않는다.

1. 기존 기록을 확인하고 `docs/adr/NNNN-short-title.md`에 다음 빈 일련번호와 영문 제목을 사용한다. 한국어로 아래 양식을 채운다.
2. 구현 전에 제안과 관련 설계 문서를 같은 PR에 올린다. 현상 유지와 더 단순한 대안을 포함해 비교하고 [의사결정 절차](../../GOVERNANCE.md)에 따라 검토받는다.
3. 승인 또는 기각 근거와 PR 링크를 남긴다. 승인된 결정은 구현 PR에서 연결하고 동작 문서와 시험을 함께 갱신한다. 결정의 승인은 [기능 상태](../principles/development.md)의 검증 완료가 아니다.
4. 결정을 바꾸면 이전 근거를 지우지 않는다. 새 ADR을 승인한 뒤 이전 문서를 대체됨으로 표시하고 양방향 링크를 남긴다.

## 결정 기록 색인

최초 논의 대상은 `6c2ac22153db2091dbaba824ff913bb7050b4bb1`이다. `dev-01-codex`가 위임을 받아 사용자가 대화에서 내린 결정을 댓글로 전달했다. 사용자가 직접 작성한 댓글이나 GitHub 독립 리뷰 승인이 아니다. 문서 변경을 포함한 최종 PR SHA에는 작성자와 독립된 사람의 GitHub 리뷰와 별도 병합 승인이 필요하다. [기능 상태와 단계별 전환 근거](../development/feature-status.md)에서 전환과 착수 승인 범위를 확인한다.

기존 설계 PR 9건은 각각 작성자와 병합자가 같고 리뷰·일반 댓글·인라인 댓글이 없다. #4 본문의 사용자 기술 방향 확정과 #21 본문의 사용자 방향 승인은 독립적인 사람의 ADR 채택 결정으로 볼 수 없다. 나머지는 설계 제안과 반례 검토 기록이다. #22에서 0009와 교차 시험을 추가했고 #23에서 계약 간 불일치와 단계 경계를 바로잡았다.

Phase 1 무권한 합성 대역에서 아래에 명시한 범위만 승인했다. 실연동 보류 항목의 모의 시험은 채택 판단과 분리한다.

| 번호 | 제목 | 상태 | 결정 범위 | 기존 PR과 결정 기록 |
| --- | --- | --- | --- | --- |
| 0001 | [Hormia OS 개발 기술 스택](0001-development-stack.md) | 승인 (`APPROVED`) · Phase 1 한정 | Rust Stable·Cargo Workspace, 무권한 합성 시제품 | [#4](https://github.com/mixedsider/hormia-os/pull/4) · [결정 전달 기록](https://github.com/mixedsider/hormia-os/pull/53#issuecomment-8157377240) |
| 0002 | [사용자 공간 런타임의 책임과 권한 경계](0002-runtime-boundaries.md) | 승인 (`APPROVED`) · Phase 1 한정 | 단일 프로세스의 무부작용 포트 대역, AI 제안과 집행 책임 분리 | [#5](https://github.com/mixedsider/hormia-os/pull/5) · [결정 전달 기록](https://github.com/mixedsider/hormia-os/pull/53#issuecomment-8157377240) |
| 0003 | [인지 커널의 판단과 모델의 역할](0003-cognitive-kernel.md) | 승인 (`APPROVED`) · Phase 1 한정 | 규칙 우선, 모델은 제안만 하는 합성 인지 | [#6](https://github.com/mixedsider/hormia-os/pull/6) · [결정 전달 기록](https://github.com/mixedsider/hormia-os/pull/53#issuecomment-8157377240) |
| 0004 | [목표를 추천하고 거두는 근거](0004-motivation-drive-system.md) | 승인 (`APPROVED`) · Phase 1 한정 | 합성 동인·평가 창과 목적별 총예산 | [#7](https://github.com/mixedsider/hormia-os/pull/7) · [결정 전달 기록](https://github.com/mixedsider/hormia-os/pull/53#issuecomment-8157377240) |
| 0005 | [경험의 정정과 삭제를 다음 판단에 반영하는 방법](0005-memory-architecture.md) | 승인 (`APPROVED`) · Phase 1 한정 | 합성 기억의 계보·정정·논리 차단 | [#19](https://github.com/mixedsider/hormia-os/pull/19) · [결정 전달 기록](https://github.com/mixedsider/hormia-os/pull/53#issuecomment-8157377240) |
| 0006 | [프로그램 기능의 발견과 실행권 분리](0006-ai-native-system-interface.md) | 제안 (`PROPOSED`) | 실제 앱·기능 연동 보류 | [#20](https://github.com/mixedsider/hormia-os/pull/20) · [결정 전달 기록](https://github.com/mixedsider/hormia-os/pull/53#issuecomment-8157377240) |
| 0007 | [능력의 자율 개발과 안전한 취득](0007-secure-capability-acquisition.md) | 제안 (`PROPOSED`) | 외부 취득·반입 및 실행권 부여 보류 | [#21](https://github.com/mixedsider/hormia-os/pull/21) · [결정 전달 기록](https://github.com/mixedsider/hormia-os/pull/53#issuecomment-8157377240) |
| 0008 | [능력의 격리와 신뢰 경계](0008-capability-isolation-and-trust.md) | 제안 (`PROPOSED`) | 실제 OS 격리 적용 보류 | [#21](https://github.com/mixedsider/hormia-os/pull/21) · [결정 전달 기록](https://github.com/mixedsider/hormia-os/pull/53#issuecomment-8157377240) |
| 0009 | [시스템 불변 조건](0009-system-invariants.md) · [교차 시험표](../architecture/cross-subsystem-scenarios.md) | 승인 (`APPROVED`) · Phase 1 한정 | 무권한 인지 판단에 적용되는 불변 조건만 | [#22](https://github.com/mixedsider/hormia-os/pull/22) · [#23](https://github.com/mixedsider/hormia-os/pull/23) · [결정 전달 기록](https://github.com/mixedsider/hormia-os/pull/53#issuecomment-8157377240) |

## 복사할 양식

```markdown
# NNNN · 결정 제목

- 상태: 제안 (`PROPOSED`) / 승인 / 기각 / 대체됨
- 날짜 및 결정 근거: YYYY-MM-DD, 검토 PR 링크
- 관련 문서:
- 이전·후속 ADR:

## 문제와 제약
목적, 현재 관찰, 가정, 적용 범위와 비목표

## 대안과 결정
현상 유지, 단순한 대안, 선택한 방안과 다른 방안을 배제한 이유

## 영향
권한·보안, 비용, 호환성, 운영 및 유지 책임과 단점

## 검증과 철회
비교 기준, 실패 조건, 이전·복구 방법과 재검토 시점
```
