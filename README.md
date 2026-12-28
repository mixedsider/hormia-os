[한국어](README.md) · [English](README.en.md) · [简体中文](README.zh-CN.md) · [Español](README.es.md) · [Français](README.fr.md) · [العربية](README.ar.md) · [Русский](README.ru.md)

# Hormia OS

**One Mind. One Machine. A Purpose.**

한 컴퓨터에 하나의 운영체제, 그리고 재부팅 뒤에도 하던 일을 기억하는 하나의 주 AI. Hormia OS는 이 AI가 컴퓨터를 온전히 사용해 사람이 정한 목적을 꾸준히 추구하는 운영체제 구상이다.

사람은 목적과 정책을 정하고 언제든 실행을 멈출 수 있다. 주 AI는 매번 지시를 기다리지 않고 유익한 목표를 찾아 우선순위를 정한다. 실행 결과를 확인하고, 실패에서 배우며, 더는 필요하지 않은 목표는 버린다.

**현재는 구상 단계다.** 이 저장소에는 한국어 설계 문서만 있다. 설치 이미지나 실행 가능한 구현, 성능 측정 결과는 없다.

Hormia는 행동을 일으키는 충동과 노력을 떠올리게 하는 [Horme](https://www.theoi.com/Daimon/Hormes.html)에서 영감을 받아 만든 이름이다.[1]

## 설계 문서 · 한국어

1. [운영 원칙 (한국어)](docs/vision.md) — 한 주체가 지속해서 맡는 일과 사람이 보유하는 권한
2. [시스템 구조 (한국어)](docs/architecture.md) — Linux 위의 사용자 공간, 정체성, 기억과 도구
3. [자율 판단 (한국어)](docs/autonomy.md) — 목표를 고르고 검증하거나 포기하는 기준
4. [권한과 복구 (한국어)](docs/control.md) — 작업별 승인, 중지, 재부팅과 중복 방지
5. [첫 검증 계획 (한국어)](docs/validation.md) — 일반 Linux와의 비교 방법과 미결정 사항
6. [참고 프로젝트 (한국어)](docs/references.md) — 다른 설계에서 살펴볼 질문과 각 문서의 범위

[개발 원칙 v0.1과 프로젝트 규칙 색인 (한국어)](docs/principles/constitution.md)

## 라이선스

Hormia OS 프로젝트가 직접 개발한 핵심 소프트웨어에는 [GNU GPL 제3판](LICENSE)만 적용됩니다(SPDX: `GPL-3.0-only`). 제3자 구성 요소는 기존 라이선스 조건을 따르며, 독립 앱에 GPL이 자동으로 적용되지는 않습니다. 문서와 SDK의 별도 라이선스는 아직 정하지 않았습니다.

## Sources

[1] https://www.theoi.com/Daimon/Hormes.html