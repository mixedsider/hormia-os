# 아키텍처 결정 기록(ADR)

되돌리기 어렵거나 여러 구성 요소에 영향을 주는 선택의 이유를 보존한다. 예를 들어 Debian 포크, 모델 의존성, 실행권 경계, 기억 보존 정책, 공개 계약 변경은 기록 대상이다. 오탈자나 국소 정리에 별도 기록을 만들지 않는다.

1. 기존 기록을 확인하고 `docs/adr/NNNN-short-title.md`에 다음 빈 일련번호와 영문 제목을 사용한다. 한국어로 아래 양식을 채운다.
2. 구현 전에 제안과 관련 설계 문서를 같은 PR에 올린다. 현상 유지와 더 단순한 대안을 포함해 비교하고 [의사결정 절차](../../GOVERNANCE.md)에 따라 검토받는다.
3. 승인 또는 기각 근거와 PR 링크를 남긴다. 승인된 결정은 구현 PR에서 연결하고 동작 문서와 시험을 함께 갱신한다. 결정의 승인은 [기능 상태](../principles/development.md)의 검증 완료가 아니다.
4. 결정을 바꾸면 이전 근거를 지우지 않는다. 새 ADR을 승인한 뒤 이전 문서를 대체됨으로 표시하고 양방향 링크를 남긴다.

## 결정 기록 색인

모든 항목은 제안 단계로 독립적인 사람의 검토를 기다린다. [기능 상태와 단계별 전환 근거](../development/feature-status.md)에서 Phase 0 전환과 구현·검증·출시 여부를 따로 확인한다.

아래 PR 9건은 각각 작성자와 병합자가 같고 리뷰·일반 댓글·인라인 댓글이 없다. #4 본문의 사용자 기술 방향 확정과 #21 본문의 사용자 방향 승인은 독립적인 사람의 ADR 채택 결정으로 볼 수 없다. 나머지는 설계 제안과 반례 검토 기록이다. #22에서 0009와 교차 시험을 추가했고 #23에서 계약 간 불일치와 단계 경계를 바로잡았다.

한정 채택 권고는 Phase 1 무권한 합성 대역에만 적용한다. 실연동 보류 항목의 모의 시험은 채택 판단과 분리한다.

| 번호 | 제목 | 상태 | 검토 권고 | 근거 PR |
| --- | --- | --- | --- | --- |
| 0001 | [Hormia OS 개발 기술 스택](0001-development-stack.md) | 제안 (`PROPOSED`) | Phase 1 무권한 합성 대역 한정 채택 | [#4](https://github.com/mixedsider/hormia-os/pull/4) |
| 0002 | [사용자 공간 런타임의 책임과 권한 경계](0002-runtime-boundaries.md) | 제안 (`PROPOSED`) | Phase 1 무권한 합성 대역 한정 채택 | [#5](https://github.com/mixedsider/hormia-os/pull/5) |
| 0003 | [인지 커널의 판단과 모델의 역할](0003-cognitive-kernel.md) | 제안 (`PROPOSED`) | Phase 1 무권한 합성 대역 한정 채택 | [#6](https://github.com/mixedsider/hormia-os/pull/6) |
| 0004 | [목표를 추천하고 거두는 근거](0004-motivation-drive-system.md) | 제안 (`PROPOSED`) | Phase 1 무권한 합성 대역 한정 채택 | [#7](https://github.com/mixedsider/hormia-os/pull/7) |
| 0005 | [경험의 정정과 삭제를 다음 판단에 반영하는 방법](0005-memory-architecture.md) | 제안 (`PROPOSED`) | Phase 1 무권한 합성 대역 한정 채택 | [#19](https://github.com/mixedsider/hormia-os/pull/19) |
| 0006 | [프로그램 기능의 발견과 실행권 분리](0006-ai-native-system-interface.md) | 제안 (`PROPOSED`) | 실연동 보류 | [#20](https://github.com/mixedsider/hormia-os/pull/20) |
| 0007 | [능력의 자율 개발과 안전한 취득](0007-secure-capability-acquisition.md) | 제안 (`PROPOSED`) | 실연동 보류 | [#21](https://github.com/mixedsider/hormia-os/pull/21) |
| 0008 | [능력의 격리와 신뢰 경계](0008-capability-isolation-and-trust.md) | 제안 (`PROPOSED`) | 실연동 보류 | [#21](https://github.com/mixedsider/hormia-os/pull/21) |
| 0009 | [시스템 불변 조건](0009-system-invariants.md) · [교차 시험표](../architecture/cross-subsystem-scenarios.md) | 제안 (`PROPOSED`) | Phase 1 무권한 합성 대역에 적용되는 검사만 채택 | [#22](https://github.com/mixedsider/hormia-os/pull/22) · [#23](https://github.com/mixedsider/hormia-os/pull/23) |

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
