[한국어](README.md) · [English](README.en.md) · [简体中文](README.zh-CN.md) · [Español](README.es.md) · [Français](README.fr.md) · [العربية](README.ar.md) · [Русский](README.ru.md)

# Hormia OS

**One Mind. One Machine. A Purpose.**

One computer, one operating system, and one primary AI that remembers its work across reboots. Hormia OS explores what it would mean for that AI to use the whole computer in pursuit of a purpose set by a person.

People set the purpose and the rules and can stop execution at any time. Without waiting for a new request, the AI identifies worthwhile goals, ranks them, acts, and checks the results. It learns from failures and drops goals that no longer matter.

**Concept stage.** This repository contains design documents in Korean only. There is no installation image, runnable implementation, or benchmark data.

Hormia is a name coined from [Horme](https://www.theoi.com/Daimon/Hormes.html), evoking effort and the impulse to act.[1]

## Design documents

1. [Operating principles (Korean)](docs/vision.md) — ongoing responsibilities and human authority
2. [Architecture (Korean)](docs/architecture.md) — Linux user space, identity, memory, and tools
3. [Autonomous decisions (Korean)](docs/autonomy.md) — choosing, verifying, and retiring goals
4. [Control and recovery (Korean)](docs/control.md) — task permissions, stops, reboots, and duplicate prevention
5. [First validation plan (Korean)](docs/validation.md) — comparison with standard Linux and open questions
6. [Related projects (Korean)](docs/references.md) — questions to explore and what each source covers

[Development principles v0.1 and index of project rules (in Korean)](docs/principles/constitution.md)

## License

Core software developed by the Hormia OS project is licensed under [GNU GPL version 3](LICENSE) only (SPDX: `GPL-3.0-only`). Third-party components retain their original license terms. The GPL does not automatically apply to independent apps. Separate licenses for the documentation and SDK have not yet been chosen.

## Sources

[1] https://www.theoi.com/Daimon/Hormes.html