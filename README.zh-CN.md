[한국어](README.md) · [English](README.en.md) · [简体中文](README.zh-CN.md) · [Español](README.es.md) · [Français](README.fr.md) · [العربية](README.ar.md) · [Русский](README.ru.md)

# Hormia OS

**One Mind. One Machine. A Purpose.**

一台计算机，一个操作系统，一个重启后仍记得手头工作的主 AI。Hormia OS 设想让这个 AI 充分使用整台计算机，持续服务于人设定的宗旨。

人决定方向、制定规则，并能随时叫停。主 AI 无需等待新的指令，就能发现值得追求的目标，排出优先顺序，采取行动并核实结果。它从失败中学习，也会放弃已经没有必要的目标。

**项目尚处于构想阶段。** 本仓库仅提供韩文设计文档，没有安装镜像、可运行的实现或性能测试结果。

Hormia 是一个自创的名字，灵感来自 [Horme](https://www.theoi.com/Daimon/Hormes.html)，寓意努力与行动的冲动。[1]

## 设计文档

1. [运行原则（韩文）](docs/vision.md) — 主 AI 的长期职责与人保留的决定权
2. [系统架构（韩文）](docs/architecture.md) — Linux 用户空间、身份、记忆与工具
3. [自主决策（韩文）](docs/autonomy.md) — 如何选择、验证或放弃目标
4. [权限与恢复（韩文）](docs/control.md) — 按任务授权、停止、重启与防止重复执行
5. [首次验证计划（韩文）](docs/validation.md) — 与常规 Linux 的比较方法及待定事项
6. [参考项目（韩文）](docs/references.md) — 值得探讨的问题与各份资料的范围

[开发原则 v0.1 与项目规则索引（韩文）](docs/principles/constitution.md)

## 许可证

Hormia OS 项目自主开发的核心软件仅采用 [GNU GPL 第 3 版](LICENSE)（SPDX：`GPL-3.0-only`）。第三方组件保留原有的许可条款。GPL 不会自动适用于独立应用。文档和 SDK 的单独许可方案尚未确定。

## Sources

[1] https://www.theoi.com/Daimon/Hormes.html