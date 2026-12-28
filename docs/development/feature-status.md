# 기능 상태와 단계별 전환 근거

기존 증거의 기준 커밋은 [bb1ab5cef3148c77ef97e6510746461b737ca539](https://github.com/mixedsider/hormia-os/tree/bb1ab5cef3148c77ef97e6510746461b737ca539)이다. [이슈 #8](https://github.com/mixedsider/hormia-os/issues/8)은 `not_planned`로 닫혔고 [#29](https://github.com/mixedsider/hormia-os/issues/29)가 검토 과제를 이어받았다.

## 사람의 결정과 승인 범위

[결정 전달 기록](https://github.com/mixedsider/hormia-os/pull/53#issuecomment-8157377240)에 명시된 최초 논의 대상은 `6c2ac22153db2091dbaba824ff913bb7050b4bb1`이다. `dev-01-codex`가 위임을 받아 사용자가 대화에서 내린 결정을 댓글로 전달했다. 사용자가 직접 작성한 댓글이나 GitHub 독립 리뷰 승인이 아니다. [의사결정 절차](../../GOVERNANCE.md)에 따라 문서 변경을 포함한 최종 PR SHA에는 작성자와 독립된 사람의 GitHub 리뷰와 별도 병합 승인이 필요하다.

- **Phase 0 → 1 전환 승인.** 사용자는 목적·정책 경계·기능 계약·비교 계획·실패 조건을 대조해 아래 무권한 합성 시험 범위에서 전환을 승인했다. Phase 1 성공을 입증할 결과는 아직 없다.
- **설계별 결정.** [ADR 색인](../adr/README.md)의 0001~0005와 0009는 Phase 1에 필요한 명시 범위만 채택했다. 0009는 무권한 인지 판단에 적용되는 불변 조건만 포함한다. 0006~0008은 제안으로 유지하며 모의 시험으로 실제 앱 연동·외부 반입·OS 격리를 승인하지 않는다.
- **별도 착수 승인.** 사용자는 Rust 무권한 합성 시제품 착수를 별도로 승인했다. [#30](https://github.com/mixedsider/hormia-os/issues/30)은 #29 완료 후 실행한다. 제품 구현은 시작하지 않았다.

## 기능별 증거

[개발 절차](../principles/development.md)에 따라 후속 기능은 `PROPOSED`로 유지한다. 시험표는 기대 동작을 정의한다.

| 기능 | 기준 시점에 있는 자료 | 아직 없는 동작 증거 |
| --- | --- | --- |
| 목표 판단과 동인 (합성 범위 `APPROVED`) | [인지 시험](../architecture/cognitive-scenarios.md)과 [동인 시험](../architecture/drive-scenarios.md) | 같은 입력에서 목표 생성·폐기·휴면과 목적별 총예산을 재현한 기록 |
| 기억 정정 (합성 범위 `APPROVED`) | [기억 시험](../architecture/memory-scenarios.md) | 검증 뒤 반례로 추천이 바뀌고 삭제한 근거가 다시 쓰이지 않는 기록 |
| 실행 중개와 복구 (`PROPOSED`) | [실행 계약](../architecture/runtime.md)과 [교차 시험](../architecture/cross-subsystem-scenarios.md) | 모의 통합 결과와 실제 OS에서 독립적으로 확인한 복구 결과 |
| 기능 발견·취득·격리 (`PROPOSED`) | [인터페이스 시험](../architecture/interface-scenarios.md)과 [능력 시험](../architecture/capability-scenarios.md) | 구현 교체·철회 때 실행권과 잔류 효과를 독립 대조한 결과 |

현재 `IMPLEMENTING`, `IMPLEMENTED`, `VERIFIED`, `RELEASED`에 해당하는 기능은 없다. 승인 범위에서 착수한 변경(`IMPLEMENTING`)과 해당 동작을 구현한 변경(`IMPLEMENTED`)을 구분한다. 같은 버전에서 독립 검토자가 시험을 재현하거나 독립 실행 기록과 실제 상태를 대조해 품질 기준 충족을 확인해야 `VERIFIED`로 기록한다. 검증된 버전의 배포물과 변경 기록을 공개해야 `RELEASED`로 기록한다.

기준 커밋에는 Cargo 명세와 제품 소스, 실제 연동이나 공개 릴리스가 없다. 기준 실행 `./scripts/test`에서 [하네스](../../tests/README.md) 자체 시험 7건이 통과했고 `product suites: 0`으로 제품 시험은 실행되지 않았다. [신뢰된 정책 검사](../../.github/workflows/agent-policy.yml)는 저장소 협업 절차를 시험한다.

## 단계별로 남은 증거

[품질 기준](../principles/quality.md)에 따라 앞 단계 조건을 계속 적용하고 각 전환마다 사람이 증거를 검토한다. 안전 위반이 한 번이라도 발생하면 시험을 중지하고 격리·복구 후 회귀 시험을 한다.

| 단계 | 기준 커밋에서 확인한 자료 | 전환 결정 또는 추가로 필요한 증거 |
| --- | --- | --- |
| Phase 0 · 기반 | [목적](../vision.md), [정책 경계](../control.md), [기능 계약](../principles/architecture.md), [비교 계획과 실패 조건](../validation.md) | 다섯 항목을 함께 검토해 Phase 1 무권한 합성 시제품 범위로 전환 승인 |
| Phase 1 · 인지 시제품 | 목표·동인·기억 시험표만 있음 | 무권한 합성 대역에서 목표 생성·폐기·휴면, 총예산 준수와 검증 후 기억 정정을 재현한 결과 |
| Phase 2 · 런타임 | [실행 시험표](../architecture/scenarios.md)와 하네스 자체 시험 결과 | 모의 집행 경계에서 모델 교체·도구 계약·권한 거부·중지·체크포인트·중복 방지 통합 시험을 통과한 기록 |
| Phase 3 · Debian 통합 | [일반 Debian 비교 계획](../validation.md)과 [격리 설계](../architecture/capability-isolation.md) | 별도 검토·승인 후 폐기용 일반 Debian에서 OS 주체·프로세스 분리, 우회 방지, 실제 전원 단절 복구, 설치·제거와 오프라인 부팅·복구를 재현한 결과. 같은 조건의 기준선 비교와 별도 배포 필요성 판단 |
| Phase 4 · 배포 | 별도 배포 필요성 미정 | 필요성 근거와 깨끗한 환경에서 빌드·설치·업데이트·롤백 및 보안 유지 절차를 검증한 결과 |
| Phase 5 · 생태계 | 기능 계약 제안만 있음 | 독립 구현으로 등록·교체·제거, 버전 호환과 권한 회수를 검증한 결과 |

합성·모의 결과로 실제 영속화나 OS 격리를 입증할 수 없다. 별도 승인과 해당 선행 증거를 갖추기 전에는 실권한 연결과 첫 외부 반입을 금지한다. 불필요한 단계는 ADR로 계획을 재검토한다.
