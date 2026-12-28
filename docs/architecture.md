# Linux 위에 무엇을 둘 것인가

기반 OS는 Debian으로 정했다. Linux 커널과 드라이버, 프로세스 격리, 파일 시스템은 유지하고 일반 Debian의 패키지와 서비스 조합부터 시험한다. 포크나 별도 배포판은 미정이다. 기존 조합으로 해결할 수 없는 제약을 재현하면 [구조 원칙](principles/architecture.md)에 따라 별도로 검토한다.

## 내부 설계 v0.1 · 제안 (`PROPOSED`)

한 기계의 주 AI 하나가 목적별 총예산과 목표를 조정한다. 예컨대 다음 작업이 멈출 위험을 관찰하면 새 명령 없이 공간 확보 목표를 만들고, 실행 전에 실측과 예정 소비를 대조해 부족 위험이 해소됐을 때만 실행 없이 목표를 폐기한다. 모델은 수단을 제안할 뿐이다. 결정론적 중개기가 현재 권한으로 허용한 조작만 수행하고, 도구의 성공 응답과 별개로 여유 공간과 원본 보존을 실측한다.

- [ADR-0009 · 시스템 불변 조건](adr/0009-system-invariants.md) · [교차 시험표](architecture/cross-subsystem-scenarios.md) — 여러 구성 요소가 만나는 지점에서 누가 언제 실행을 막고 무엇으로 결과를 확인하는가?
- [ADR-0002](adr/0002-runtime-boundaries.md): 왜 한 패키지로 시작하며 언제 프로세스를 나눌 것인가?
- [디렉터리와 데이터 소유권](architecture/layout.md): 지금 있는 파일과 제안한 Cargo Workspace, 조립 지점과 금지된 참조
- [한 주기의 실행 계약](architecture/runtime.md): 목표와 행동의 전이, 멱등 키, 중지 경합과 장애 복구
- [공간 확보 시험표](architecture/scenarios.md): 각 전이를 어떤 관찰로 판정할 것인가?
- [ADR-0003](adr/0003-cognitive-kernel.md): 어떤 판단을 규칙으로 처리하고 언제 모델을 쓸 것인가?
- [인지 커널 v0.1](architecture/cognitive-kernel.md): 사람의 목적과 관찰에서 목표를 찾고 버리는 과정
- [인지 시험표](architecture/cognitive-scenarios.md): 새 지시 없는 판단이 실제로 사람에게 도움이 되는지 확인할 증거
- [ADR-0004](adr/0004-motivation-drive-system.md): 반복 경보와 필요가 지속되는 경우를 왜 구분하는가?
- [Motivation Engine과 Drive System v0.1](architecture/motivation-drive-system.md): 현재·예측 격차에서 추천과 철회까지의 규칙
- [동인 시험표](architecture/drive-scenarios.md): 중복·상충·만료와 반례를 재생하는 방법

[ADR 색인](adr/README.md)의 0001~0009는 모두 독립 검토 대기 중인 제안이다. 1단계(Phase 1)는 실제 권한이 없는 합성 대역으로 판단과 순서만 시험한다. 실제 전원 단절·내구성·OS 격리와 우회 방지는 별도 승인 후 폐기용 Debian에서 독립 검증할 항목이다. 이 설계는 구현·실행·출시를 승인하지 않는다.

아래 구성 요소는 책임을 설명한다. 각각을 서비스로 배포한다는 뜻이 아니다. 아직 제품 코드나 제품 시험 결과는 없다.

## 사용자 공간의 구현 경계

[ADR-0001](adr/0001-development-stack.md)은 사용자가 정한 개발 방향을 기록한 제안으로 독립 검토를 기다리고 있다. 제품 코드는 Rust Stable을 우선하고 Cargo Workspace에서 빌드하고 시험한다. 시스템 연동에 C가 필요하면 안전한 Rust 인터페이스 뒤에 외부 함수 호출을 격리한다. 예를 들어 상태 관찰기는 C 버퍼의 포인터가 아니라 길이와 형식을 확인한 이벤트를 전달한다.

Python은 연구와 실험에, Bash는 빌드와 배포 자동화에 사용한다. 두 도구에 제품의 권한 판정을 맡기지 않는다. 외부 라이브러리는 표준 기능으로 충족하지 못하는 요구와 유지 비용을 확인한 뒤 필요한 만큼만 추가한다.

## AI를 주 사용자로 보는 사용자 공간

[ADR-0006](adr/0006-ai-native-system-interface.md) · [AI Native System Interface v0.1](architecture/ai-native-system-interface.md) · [인터페이스 시험표](architecture/interface-scenarios.md) — 주 AI가 명령행 도움말을 읽지 않고 필요한 기능을 찾고 결과를 확인하는 방법

앱이 제공하는 기능을 화면 좌표가 아니라 **입력 형식, 출력 형식, 부작용, 필요한 권한, 검증 방법**으로 탐색하게 한다. 예컨대 캐시 목록 조회와 캐시 이동을 별개 기능으로 등록한다. 이동 기능을 발견해도 실행권이 생기지 않는다. 구조화된 API가 없는 도구에는 범위가 제한된 어댑터를 검토한다.

| 구성 요소 | 맡길 일 |
| --- | --- |
| 상태 관찰기 | 허용된 파일 변경, 장치 상태, 작업 종료, 자원 압력을 시각과 출처가 있는 이벤트로 전달한다. |
| 인지 커널 | 관찰을 목표와 연결하고 다음 작업이나 휴면을 선택하는 사용자 공간의 자율 루프다. Linux 커널을 교체하지 않는다. |
| 기능 목록과 실행 중개기 | 기능 설명을 조회하고 실행 직전에 정책과 작업별 권한을 검사한다. 결과와 부작용을 기록한다. |
| 자원·모델 관리자 | 남은 시간, 메모리, 가속기 점유, 전력과 비용에 맞춰 모델을 고르거나 추론을 미룬다. 외부 모델 사용은 별도 전송 정책을 따른다. |

## 필요한 기능이 없을 때 · 제안 (`PROPOSED`)

- [ADR-0007](adr/0007-secure-capability-acquisition.md) · [자율 개발과 외부 취득](architecture/capability-acquisition.md): 보고서 도구는 직접 만들어도 메일 전송은 왜 따로 묻는가?
- [ADR-0008](adr/0008-capability-isolation-and-trust.md) · [격리와 철회](architecture/capability-isolation.md): 검사에서 놓친 기능도 어디까지 접근할 수 있는가?
- [능력 확장 시험표](architecture/capability-scenarios.md): 건별 승인보다 개입이 줄면서 중지와 복구가 유지되는가?

## 모델을 바꿔도 이어져야 하는 것

[ADR-0005](adr/0005-memory-architecture.md) · [기억 아키텍처 v0.1](architecture/memory-architecture.md) · [기억 시험표](architecture/memory-scenarios.md) — 경험이 틀리거나 지워지면 다음 판단은 어떻게 달라지는가?

주 AI의 정체성은 특정 모델의 가중치나 실행 중인 프로세스가 아니다. 지속 식별자에 목적, 정책 버전, 미완료 목표, 결정 근거와 검증 이력을 연결한다. 모델과 실행 환경은 교체할 수 있어야 한다. 교체 후에는 도구 호환성과 현재 권한을 다시 확인한다.

- **작업 문맥(context)**: 지금 판단에 필요한 관찰, 제약, 최근 결과만 모은다. 오래된 관찰은 실행 전에 다시 확인한다.
- **장기 기억**: 무엇을 왜 선택했고 실제로 어떻게 됐는지 남긴다. 추론한 가설은 관찰된 사실과 구분하고 반례가 나오면 수정한다.
- **의미 기반 저장소(semantic storage)**: 파일, 목표, 작업, 결과의 관계를 색인한다. “지난번 공간을 확보한 뒤 다시 커진 캐시”를 원본과 연결해 찾도록 한다. 접근 제한과 삭제는 파생 색인에도 적용한다.

기억은 판단 자료이지 권한 증명이 아니다. 과거에 허용된 일이라도 [현재 정책](control.md)이 우선한다.