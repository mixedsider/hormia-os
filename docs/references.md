# 참고 프로젝트와 읽는 기준

아래 단계는 각 프로젝트가 문서에 밝힌 범위다. 실행 시험이나 독창성 비교 결과가 아니다.

## Resident

README는 에이전트의 부팅 참여, 정책, 시스템 변경 이유를 기록하는 방식을 설명하고 현재 단계를 초기 프로토타입으로 표시한다.[2]

검토할 질문: 재부팅 뒤 변경 이유를 복원하는 기록과 실제 상태를 어떻게 대조할 것인가?

## AMD GAIA

자율 모드 설계서는 관찰·판단·행동을 반복하는 범용 루프를 제안한다. 문서의 구현 현황은 `manual`과 `goal_driven`의 제공, 이메일 분류 사례의 구현, 핵심 UI에서 범용 `autonomous` 모드가 제한된 상태를 구분한다.[3]

검토할 질문: 특정 작업에서 검증한 판단을 다른 작업에 적용하기 전에 어떤 승인 조건을 다시 정의해야 하는가?

## Yantrik OS

README는 앱과 화면이 상태와 동작을 형식이 정해진 인터페이스로 노출하는 방식을 설명한다. 권한 확인에 관한 예외도 명시한다.[4]

검토할 질문: 앱의 구조화된 API를 통해 기능을 알아내는 단계와 실제 호출을 허가하는 단계를 어떻게 분리할 것인가?

## YggdrasilAI

Debian 위에서 사용자의 목표를 권한이 제한된 여러 에이전트에 나누는 구상이다. README의 상태 표시는 실행 가능한 제품이 아닌 기획·기반 설계 단계다.[5]

검토할 질문: 단기 작업을 나눠도 장기 목표와 예산에 대한 책임을 한 주체에 유지할 수 있는가?

## Sources

[2] https://github.com/siddharthshah87/resident

[3] https://github.com/amd/gaia/blob/main/docs/spec/autonomous-agent-mode.md

[4] https://github.com/yantrikos/yantrik-os

[5] https://github.com/Cyberdad247/YggdrasilAI