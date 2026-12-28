# 테스트 실행 계약

저장소 루트에서 `./scripts/test`를 실행한다. 로컬과 GitHub Actions 모두 Bash와 GNU findutils·coreutils를 사용한다. 하네스는 언어에 독립적이며 문서 검사나 배포는 하지 않는다.

1. 하네스 자체 시험은 임시 디렉터리에서 제품 스위트 실행기만 호출한다. 빈 경우, 재귀 발견과 순서, 실패 코드 전달, 경로 누락과 탐색 오류를 검증하고 임시 파일을 삭제한다. 진입점을 재호출하지 않는다.
2. 자체 시험 통과 후 `tests/unit`, `tests/integration` 순으로 각 디렉터리 아래의 `*.test.sh` 일반 파일을 경로 바이트 순으로 실행한다. 출력의 `product suites`는 개별 테스트가 아닌 어댑터 수다. `0`은 제품을 시험하지 않았다는 뜻이며 하네스 성공과 구분한다.
3. 필수 디렉터리나 자체 시험 누락, 심볼릭 링크, 탐색·정렬 오류는 실패다. 첫 실패에서 중지하며 어댑터의 종료 코드를 그대로 반환한다. 누락된 파일이나 실행 환경을 복구하고 같은 명령으로 다시 확인한다.

## Cargo 실행 계약

[ADR-0001](../docs/adr/0001-development-stack.md)에 따라 Rust Stable과 Cargo를 사용한다. rustup이 있는 환경에서 다음 순서로 CI를 재현한다. 설치는 도구 체인을 갱신하며 Cargo는 캐시와 빌드 디렉터리에 쓴다. 잠금 파일 변경이 필요하면 실패한다.

```bash
rustup toolchain install stable --profile minimal --component rustfmt,clippy
export RUSTUP_TOOLCHAIN=stable
cargo build --locked --workspace
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
./scripts/test
```

- `bash tests/unit/cargo.test.sh`는 워크스페이스의 라이브러리와 바이너리 단위 시험을 실행한다.
- `bash tests/integration/cargo.test.sh`는 `--test '*'`로 Cargo가 발견한 모든 통합 대상을 실행한다. 새 `tests/*.rs`도 자동으로 포함된다. `cargo_smoke.rs`는 Cargo가 제공한 바이너리 경로에 빌드 결과가 있는지만 확인한다. 도메인 동작은 별도 시험으로 확인한다.
- 두 어댑터는 진입점을 재호출하지 않고 각 대상을 한 번씩 실행한다. `product suites: 2`는 어댑터 수다. 개별 시험 수는 대상별 libtest 요약에서 확인한다. 문서 시험까지 별도로 확인하려면 `cargo test --locked --workspace`를 실행한다.

Cargo 실패 코드는 그대로 전달한다. 성공 시 각 어댑터에서 색상 없는 libtest 표준 출력의 `test result: ok. N passed;` 요약 중 하나 이상이 양수여야 한다. 빈 대상과 실행된 대상이 함께 있어도 된다. 무시된 시험은 세지 않는다. 요약이 없거나 모두 0이면 각각 다른 오류로 실패한다. 이 판정은 기본 출력 형식에 의존한다. 형식 변경이나 사용자 정의 러너 사용 시 실제 출력과 판정식을 대조한다.

실패 경로는 임시 복사본에서 재현한다. 각 종류별로 모든 시험을 비우거나 무시하면 해당 어댑터가 실패해야 한다. 시험에 `panic!()` 또는 컴파일 오류를 넣으면 `./scripts/test`가 Cargo와 같은 실패 코드를 반환해야 한다. 새 통합 파일에 실패하는 시험을 추가해 자동 탐색을 확인한다. 매번 하네스 자체 시험은 한 번만 실행되어야 한다. 원인을 수정한 뒤 같은 명령을 다시 실행한다.

## 제품 테스트 추가

단위 또는 통합 디렉터리에 `<이름>.test.sh`를 추가한다. 실행기는 저장소 루트에서 각 파일을 별도 Bash 프로세스로 실행한다. 후처리가 없으면 실제 테스트 명령을 `exec`로 호출한다. 준비나 결과 검사가 있으면 `set -euo pipefail`로 오류를 전파한다. 러너가 테스트 미수집을 성공으로 처리한다면 어댑터에서 실패로 바꾼다. 필요한 도구와 설치 절차도 같은 변경에서 명시한다.

어댑터는 호출자 권한으로 코드를 실행한다. 신뢰하지 않는 변경은 개인 환경에서 실행하지 않는다. CI는 GitHub 호스팅 Ubuntu에서 저장소 읽기 권한만 사용하며 외부 비밀을 전달하지 않는다.
