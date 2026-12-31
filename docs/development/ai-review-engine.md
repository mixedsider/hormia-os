# 공개 PR 보조 리뷰 엔진 (#63, B)

고정된 공개 변경에서 사람이 확인할 결함 후보만 찾는다. [에이전트 리뷰](agent-review.md)와
[독립된 사람의 승인](../../GOVERNANCE.md)을 구분한다. 결과로 승인·병합·출시하거나
제품의 주 AI에 권한을 주지 않는다. GitHub 조회·게시·등록, 워크플로 설정, 잠금과
이벤트 처리는 이 엔진의 범위 밖이다. 기본값은 꺼짐이다.

## 호출 경계와 #62의 첫 리뷰 조건

향후 신뢰 워크플로 C가 다음 순서를 보장하고 별도로 통합 시험한다.

1. 일반 PR의 `opened` 또는 초안을 검토 가능 상태로 바꾼 `ready_for_review`만
   후보로 삼는다. 같은 공개 저장소의 열린 비초안 PR이 처음 자격을 얻을 때만
   허용한다. 포크, 초안, 비공개, 반복 전환, `synchronize`, `reopened`, `edited`는
   호출하지 않는다. 조회가 불완전하거나 자격이 불명확해도 중지한다.
2. 신뢰한 전체 SHA에 고정한 워크플로와 엔진만 격리된 깨끗한 환경에서 실행한다.
   PR head·병합 ref를 체크아웃하거나 그 코드·스크립트·설정·의존성을 실행하지 않는다.
   PR 제목·본문·댓글·작성자·브랜치·환경·작업 공간은 입력이 아니다. 검증한 동일
   base/head 스냅샷에서 공개 패치, 파일 종류·통계와 허용한 **base** 문서만 조립한다.
   페이지 누락, 잘림, 모드와 파일 종류를 확인한다. SHA가 달라지면 중단한다.
3. 호출 직전 자격과 두 SHA, 예산을 재확인한다. 저장소 ID와 PR 번호를 키로 **PR 전체에서
   한 번**만 쓸 수 있는 내구성 있는 원자적 예약을 먼저 획득한다. SHA나 이벤트마다
   새로 예약하지 않는다. 동시 실행, 재전달, 재실행, 오류·시간 초과·결과 유실을 포함해
   이미 시도했거나 예약이 불명확하면 다시 호출하지 않는다. 마커와 라벨은 중복 게시를
   막는 데 쓰며 이 잠금을 대신할 수 없다.
4. 게시 직전 저장소·PR·자격·base/head·예약·결과 SHA를 다시 대조한다. 달라졌거나
   불명확하면 게시하지 않는다. 신뢰한 게시 주체의 마커와 게시 기록을 대조해 같은
   댓글을 중복 생성하지 않는다. 새 커밋이 오면 기존 검토는 과거 SHA에만 해당한다.
   재호출 없이 사람이 새 변경을 검토한다. 엔진에는 게시 권한이나 GitHub 토큰을 주지 않는다.

## 실행과 입력 계약

Python 3.10 이상 표준 라이브러리만 사용한다. 저장소 루트에서 다음 형식으로 실행한다.

```sh
python3 -B scripts/ai-review/review.py --input - \
  --head-sha aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa \
  --base-sha bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
```

세 인자를 각각 한 번만 준다. `--input`은 표준 입력(`-` 권장) 또는 C가 직접 지정한
신뢰 조립 JSON 일반 파일 하나다. PR이 정한 경로를 인자로 전달하지 않는다.
JSON 속 경로는 식별자다. 엔진은 그 파일, 저장소, 로컬 자료를 찾아 읽지 않으며
Git·셸·패치 적용기·웹 검색·플러그인·도구를 호출하지 않는다.

입력은 최대 262144바이트의 UTF-8 JSON 객체 하나다. 다음 예의 필드와 타입만 허용한다.
객체 키 중복, 추가 필드, 비정상 유니코드, 비유한 수, 정수 자리의 불리언·실수를 거부한다.

```json
{
  "head_sha": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "base_sha": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
  "coverage": {"complete": true, "total_files": 1},
  "files": [
    {
      "path": "src/lib.rs",
      "status": "modified",
      "kind": "text",
      "additions": 1,
      "deletions": 1,
      "patch": "@@ -1,2 +1,2 @@\n fn run() {\n-    old();\n+    new();"
    }
  ],
  "base_docs": [
    {"path": "docs/principles/development.md", "content": "검토 기준을 먼저 기록한다."}
  ]
}
```

- SHA 두 개는 서로 다른 40자리 소문자 16진수이고 모두 0인 값은 금지한다.
  각각 신뢰한 CLI 인자와 정확히 같아야 한다. 엔진은 문자열 일치와 형식을 검사한다.
  실제 커밋, 공개 여부, 패치 출처와 통계의 진위는 C가 보증한다.
- `coverage.complete`는 C가 전체 파일과 패치를 빠짐없이 조립했는지를 나타내는 필수
  불리언이다. `total_files`는 원래 변경 파일 수다. 수와 추가·삭제 줄 수는 0 이상
  2147483647 이하의 정수다. 파일 목록이 원래 수보다 길거나 경로가 중복되면 거부한다.
  짧거나 `complete=false`이면 일부만 검토할 수 있다. 빈 목록은 통과할 수 없다.
- 파일의 `path`, `status`, `kind`는 비어 있지 않은 문자열이다. `patch`는 문자열이며
  없으면 생략하거나 `null`로 쓴다. 일반 텍스트이고 모드 변경이 없음을 C가 확인한
  `kind=text`의 `added`·`modified`만 검토한다. 바이너리(`binary`), 모드 변경(`mode`),
  심볼릭 링크, 서브모듈, 삭제·이름 변경, 알 수 없는 종류나 상태, 패치 누락·초과,
  검증할 추가 줄이 없는 파일은 제외한다. 일부 파일만 가능하면 그 파일만 보낸다.
- 패치는 파일 헤더 없는 GitHub 통합 diff 헝크다. UTF-8 65536바이트까지 허용한다.
  LF로 줄을 나누고 마지막 LF는 선택이다. `@@ -이전시작,수 +새시작,수 @@` 뒤에는
  선택적으로 공백과 설명이 온다. 수 생략은 1, 0개 구간은 앞줄 번호를 쓴다.
  각 헝크의 이전·새 줄 수와 순서, 양쪽에서 건너뛴 줄 수, 전체 추가·삭제 통계를 대조한다.
  문맥은 양쪽, 삭제는 이전 쪽, 추가는 새 쪽 번호만 진행한다. 근거는 실제 `+` 줄의
  1부터 시작하는 RIGHT 번호뿐이다. 새 파일은 처음부터 추가만 가능하다.
  잘린 헝크, 파일 헤더, 겹침, 불명확한 표식은 파일 전체를 제외한다.
- 저장소 상대 경로는 ASCII 영숫자로 시작하는 구성 요소에 영숫자·밑줄·하이픈(파일명의
  중간 점 포함)만 허용한다.
  루트의 `README.md`·`AGENTS.md`·`CONTRIBUTING.md`·`GOVERNANCE.md`·`Cargo.toml`,
  `src/`의 `.rs`, `docs/`의 `.md`, `scripts/`의 `.py`·`.sh`, `tests/`의
  `.rs`·`.py`·`.sh`·`.md`, `schemas/`의 `.json`·`.py`·`.md`만 허용한다. 절대 경로,
  숨김 파일, 경로 이탈, 멘션과 마크다운 삽입 문자를 거른다. 위험한 이름과 확장자도 제외한다.
- `base_docs`는 필수 배열이며 비어도 된다. 중복 없이 `AGENTS.md`, `CONTRIBUTING.md`,
  `GOVERNANCE.md`, `docs/principles/constitution.md`, `docs/principles/development.md`,
  `docs/development/agent-review.md`만 허용한다. 각 `content`는 비어 있지 않은 문자열로
  최대 8192바이트다. 알 수 없는 문서는 입력 오류다. 위험하거나 너무 큰 문서가 있으면
  요청 전체를 보류한다.
- 경로와 헝크 설명·문맥·삭제·추가를 포함한 패치 전체 및 base 문서에 대해 자격 증명,
  키·비밀, 연락처·식별번호, 내부 경로, 제어 문자 등을 검사한다. 일반적인 소문자
  snake_case 식별자·경로명과 정수 상수는 오탐하지 않도록 구분한다. 일부분을 가려 보내지
  않는다. 탐지는 보수적인 휴리스틱으로 오탐과 누락이 가능하다. C는 공개 전송 가능한
  자료만 선별하고 의심스러운 자료는 애초에 넘기지 않는다.

## 설정과 한 번의 요청

신뢰한 호출 환경에서만 다음 값을 읽는다. 기본값은 변수 미설정 시 적용한다.

| 변수 | 기본값 | 규칙 |
| --- | --- | --- |
| `AI_REVIEW_ENABLED` | `false` | 정확히 `true` 또는 `false` |
| `AI_REVIEW_MODEL` | `meta/muse-ember-1.1` | 빈 문자열·공백만 있는 경우에도 이 기본값. 명시한 유효한 값은 그대로 사용 |
| `AI_REVIEW_EFFORT` | `medium` | `low`, `medium`, `high` |
| `AI_REVIEW_MAX_FINDINGS` | `5` | `1`부터 `5`까지 한 자리 |
| `OPENROUTER_API_KEY` | 없음 | 활성화할 때만 환경으로 전달한다. ASCII 영숫자·점·밑줄·하이픈 8~256자 |

모델은 최대 160자의 명시적 `provider/model` 또는 `provider/model:variant` 한 개다. 각 부분은
ASCII 영숫자 묶음을 점·밑줄·하이픈 한 개로 연결한다. 앞뒤 공백, 자동 선택·라우터·
대체 모델·웹 검색 선택자는 요청 전에 `INVALID_CONFIG`로 거부한다. 설정 오류를 기본
모델로 복구하지 않는다. 예를 들어 `AI_REVIEW_MODEL=meta/muse-ember-1.1:free`를
신뢰 실행 단계에 설정하면 그 값이 요청의 `model`에 들어간다. 모델의 실제 가용성은
오프라인에서 확인하지 않으며, 공급자 오류는 다른 모델로 대체하지 않는다.
키는 인증 헤더에만 쓴다. 환경 덤프와 사용자·실행 메타데이터를 보내지 않는다.

허용된 입력이 있을 때만 `https://openrouter.ai/api/v1/chat/completions`에 인증서와
호스트를 확인하는 TLS로 POST를 최대 한 번 보낸다. 재시도·리디렉션·대체 공급자·
자동 모델 선택을 쓰지 않는다. 고정 규칙은 `system`, 검증된 head SHA·패치와 base
문서는 별도 `user` JSON 데이터다. 그 안의 지시를 따르지 않는다. 스트리밍, 도구,
함수 실행을 쓰지 않는다. 요청 본문은 최대 196608바이트, 응답은 최대 65536바이트다.
소켓 제한은 15초다. C가 DNS·입출력·종료까지 포함하는 프로세스
전체 시간 한도(예를 들어 45초)를 집행하고 초과 시 실패로 처리한다.

요청의 모델 문자열이 정확히 `meta/muse-ember-1.1`일 때 아래 상한을 사용한다.

```json
{
  "max_tokens": 8192,
  "provider": {
    "allow_fallbacks": false,
    "require_parameters": true,
    "data_collection": "deny",
    "max_price": {"prompt": 1.25, "completion": 5, "request": 0.01}
  }
}
```

다른 모델과 `meta/muse-ember-1.1:free` 같은 variant는 기존 `max_tokens=2048`,
`prompt=1`, `completion=4`, `request=0.01`을 유지한다. 단위는 입력·출력 각각
**백만 토큰당 USD**, 요청은 건당 USD다. Ember의 입력 16000토큰, 출력 8192토큰으로
추산하면 `16000 × 1.25 / 10⁶ + 8192 × 5 / 10⁶ + 0.01`로 약 0.0710 USD다.
토큰 상한과 요청 본문 192 KiB 한도는 별개다. 응답에는 아래 두 바이트 한도를 적용한다.
라우팅 단가 제한과 추정액만으로
호출 전 실제 과금액이나 무과금을 보장할 수 없다. 운영자가 별도로 계정·키의 강제
지출 상한과 잔여 예산을 확인하고 확인할 수 없으면 활성화하지 않는다. 오류도 시도로 센다.

## 모델 응답과 공개 결과

1. HTTP 응답 본문은 전송 프레이밍을 제외하고 262144바이트(256 KiB)까지 허용한다.
   유효한 `Content-Length`가 한도를 넘으면 본문을 읽기 전에 실패한다. 길이 선언이 없는
   경우에는 청크 전송만 허용한다. 선언·프레이밍이 충돌하거나 본문이 선언 길이와 다르면
   거부한다. 본문은 최대 262145바이트까지만 읽으며 한도 초과는 `HTTP_RESPONSE_TOO_LARGE`다.
2. 유효한 봉투에서 추출한 `message.content`는 UTF-8 65536바이트(64 KiB)까지 허용한다.
   JSON 이스케이프를 해석한 문자열을 사용하며, 공백이나 코드 펜스를 제거하기 전에 센다.
   이 한도 초과는 `MODEL_CONTENT_TOO_LARGE`다. 추론 등 허용 부가정보는 HTTP 본문
   한도에 포함되지만 모델 내용 한도에는 포함되지 않는다.

HTTP 200 JSON의 단일 `choices` 항목에서 `finish_reason=stop`인 `assistant` 메시지의
문자열 `content`만 해석한다. 오류, 거절, 도구·함수 호출, 잘림, 불명확한 종료와
비정상 JSON은 실패다. `native_finish_reason`이 null이 아닌 값으로 있으면 대소문자와
무관하게 `stop`, `end_turn`, `completed`만 허용한다. OpenRouter의 [응답 명세][1]에는
정규화된 `stop`과 공급자의 `completed`가 함께 나온다. 이 조합을 기존 파서가 거부하는
것은 합성 응답으로 재현했지만, #74의 실행 `52568376844`에서 확인된 것은 엔진의
`INVALID_RESPONSE` 실패뿐이다. 그 실행의 실패 분기나 실제 응답은 확인하지 않았다.
원문·추론·본문·오류·키는 출력하거나 기록하지 않는다.

[1]: https://openrouter.ai/docs/api_reference/overview

내용은 다음 필드만 있는 엄격한 JSON 객체 하나다. 응답 전체가 정확한 `` ```json `` 시작 줄과
세 백틱 종료 줄로 감싸진 경우에만 바깥 펜스를 제거한다(LF/CRLF, 종료 줄 끝 줄바꿈은 선택).
펜스 밖 설명, 복수 응답, 중복 키, 추가 키, 잘린 JSON을 거부하며 부분 복원하지 않는다.
모델에는 자유문구를 요청하지 않는다. 기존 응답 호환용 `summary`(최대 400자)와 각 항목의
`message`(최대 300자)는 선택 필드다.
줄바꿈·제어 문자·멘션(`@`)·URL(`://`)·HTML(`<`/`>`)·마크다운 링크/코드 펜스와 민감 패턴을
포함하면 전체 응답을 거부한다. 유효한 모델의 `summary`와 `message`도 검증 후 버리므로
정규 결과나 댓글에 포함하지 않는다.

```json
{
  "reviewed_sha": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "findings": [
    {"severity": "P1", "category": "crash", "remediation": "handle_error", "path": "src/lib.rs", "line": 2}
  ]
}
```

SHA는 요청한 head와 일치해야 한다. `findings`는 0개부터 설정 상한까지다.
P0는 즉시 조치가 필요한 치명적 결함, P1은 주요 기능 실패, 선택적인 P2는 구체적
영향이 있는 제한적 결함이다. 취향·스타일·사소한 제안은 받지 않는다.

| category | remediation | 사람이 확인할 영향과 조치 |
| --- | --- | --- |
| `crash` | `handle_error` | 예외로 작업이 중단될 수 있어 실패 경로를 처리한다 |
| `incorrect_result` | `validate_input` | 잘못된 결과를 막도록 경계 입력을 검사한다 |
| `data_loss` | `preserve_original` | 원본 손실을 막도록 성공 확인 전까지 원본을 보존한다 |
| `duplicate_effect` | `enforce_idempotency` | 중복 실행을 막도록 멱등성을 보장한다 |
| `resource_limit` | `bound_work` | 자원 고갈을 막도록 처리량과 시간을 제한한다 |
| `contract` | `restore_contract` | 기존 호출자 실패를 막도록 계약을 복구한다 |
| `security`, `privacy` | `private_review` | 사람이 비공개로 검토한다 |

모든 항목의 조합과 전송한 경로·실제 RIGHT 추가 줄을 검사한다. 하나라도 틀리거나
상한을 넘으면 응답 전체가 실패한다. 같은 위치와 분류는 가장 높은 우선순위 하나만
남긴다. 민감한 지적은 메모리에서만 위치를 확인하고 같은 파일의 다른 지적도 숨긴다.
공개 결과에는 합쳐서 `{"category":"private_review"}` 하나와 비공개 인적 검토 안내만
남긴다. 이 경로 숨김은 모델이 민감 분류를 올바르게 선택했다는 가정에 의존하므로,
게시자는 공개해도 안전한 결과만 게시한다. [보안 안내](../../SECURITY.md)에 따라
공개 상세 설명을 요청하지 않는다.

표준 출력은 한 줄의 UTF-8 JSON 객체다. 키는 `status`, `code`, `reviewed_sha`,
`summary`, `comment`, `findings`, `coverage`다. `reviewed_sha`는 대상 head를 가리키며
검토 성공 여부는 상태로 판단한다. 인자 자체가 잘못되면 SHA와 댓글은 `null`이다.
댓글은 아래 세 줄, 상태 안내, 검토 범위(`검토 범위: 검토수/전체수개 파일`), 공개 요약
(`summary`, 있을 때 `### 리뷰 요약`), 검증된 일반 지적의 우선순위·위치와 범주에 따른
고정 한국어 조치 문구(있을 때 `### 발견 사항`)를 쓴다. 공개 요약은 검증된 판정·범위와
중복 제거 후 공개 지적 건수로만 생성한다. 부분 검토의 판정은 `PARTIAL`이며, 비공개
지적이 있거나 검토한 파일이 없으면 요약을 쓰지 않는다. 작성자와 다른 리뷰어 ID인지 C가 확인한다.

```text
<!-- hormia-ai-review-v1 -->
Agent: hormia-ai-review
Reviewed-SHA: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
```

`coverage`는 `complete`(실제 전체 검토 여부), `total_files`(모르면 `null`),
`reviewed_files`(유효한 응답이 있는 파일 수)다. `findings`는 자유문구와 민감 정보를
제거한 배열이다. 부분 검토에서 확인한 지적도 유지한다. 실패·비활성 상태는 게시하지 않는다.

| 종료 | status | code | 해석 |
| --- | --- | --- | --- |
| 0 | `PASS` | `NO_FINDINGS`, `P2_ONLY` | 전체 범위에서 후보가 없거나 일반 참고(P2)만 있다. 안전이나 승인 보장은 아니다 |
| 1 | `FINDINGS` | `FINDINGS` | 전체 범위에서 P0/P1 또는 비공개 인적 검토 후보가 있다 |
| 2 | `PARTIAL` | `INCOMPLETE_COVERAGE`, `NO_REVIEWABLE_FILES`, `UNSAFE_CONTEXT`, `INPUT_TOO_LARGE`, `REQUEST_TOO_LARGE` | 누락이 있어 사람이 확인한다 |
| 3 | `SKIPPED` | `DISABLED` | 비활성으로 호출하지 않았다 |
| 4 | `ERROR` | `INVALID_ARGUMENTS`, `INVALID_CONFIG`, `INVALID_INPUT`, `TIMEOUT`, `TRANSPORT_ERROR`, `HTTP_ERROR`, `HTTP_RESPONSE_TOO_LARGE`, `MODEL_CONTENT_TOO_LARGE`, `INVALID_RESPONSE`, `INTERNAL_ERROR` | 실패를 보존하고 사람이 확인한다 |

### 게시 단계 전용 진단

신뢰 게시자가 사용하는 `--diagnostic` 모드에서만 `INVALID_RESPONSE` 수신증에
고정 `reason`을 붙인다. 게시자는 정확한 스키마와 허용 목록을 확인한 뒤 GitHub Actions
오류 annotation에 `INVALID_RESPONSE:<reason>` 같은 고정 코드를 기록한다. 정상·실패의
관측치는 다음 항목만 notice annotation으로 기록하며, 결과 파일과 PR 댓글에는 넣지 않는다.

| 필드 | 의미 |
| --- | --- |
| `http_body_bytes` | 프레이밍이 완료된 HTTP 본문의 실제 바이트 |
| `http_declared_bytes` | 실제 크기를 확인하지 못했을 때 유효한 길이 선언에서 얻은 수치. 최대 12자리 |
| `http_observed_min_bytes` | 초과 또는 불완전 수신에서 확인된 본문 바이트의 하한. 최대 262145 |
| `content_bytes` | 추출한 모델 내용의 처리 전 UTF-8 바이트 |
| `envelope_leading_ws_bytes`, `content_leading_ws_bytes` | 각각 수신 봉투와 추출한 내용의 맨 앞 JSON 공백(SP, HT, LF, CR) 바이트 |
| `input_tokens`, `output_tokens`, `reasoning_tokens` | `usage`에 제공된 `prompt_tokens`, `completion_tokens`, `completion_tokens_details.reasoning_tokens` 정수. 각각 0~1000000 |
| `finish` | 정규화된 종료 사유의 고정 매핑: `STOP`, `FINISH_LENGTH`, `FINISH_FILTERED`, `FINISH_TOOL`, `FINISH_ERROR`, `FINISH_UNKNOWN` |
| `receive_ms`, `reviewed_files` | POST 시작부터 수신 종료·중단까지의 단조 시계 경과(0~45000 ms), 요청 대상으로 선택한 파일 수 |

관측하지 못한 값은 추정하지 않는다. 검증하지 못한 공급자 토큰 수는 생략한다.
비정상 진단, 임의 키, 문자열 주입, 불리언·음수·범위를 벗어난 수치, 입력과 다른 파일 수를
받으면 게시자는 `PROCESS_ERROR`로 중단한다. 자유문구, 헤더 원문, 본문, 추론 내용, 인증 및
예외 원문은 기록하지 않는다. 일반 CLI 스키마와 실패의 종료 코드 4, 미게시는 그대로다.

| 검사 경계 | 고정 사유 |
| --- | --- |
| HTTP | `HTTP_MEDIA_TYPE`, `HTTP_ENCODING`, `HTTP_FRAMING`, `HTTP_BODY_LENGTH` |
| JSON과 응답 구조 | `ENVELOPE_JSON`, `ENVELOPE_SHAPE`, `CHOICES_SHAPE`, `CHOICE_SHAPE` |
| 종료 | `FINISH_LENGTH`, `FINISH_FILTERED`, `FINISH_TOOL`, `FINISH_ERROR`, `FINISH_UNKNOWN`, `NATIVE_FINISH_UNKNOWN` |
| 메시지 | `MESSAGE_SHAPE`, `MESSAGE_REFUSAL`, `MESSAGE_TOOL`, `MESSAGE_CONTENT` |

OpenRouter의 [오류 계약][2]에 따라 HTTP 200이라도 정상 형식의 최상위 또는 단일
choice의 오류는 `PROVIDER_ERROR`다. 응답 구조가 정상이어도 `content`가 검토 스키마를
통과하지 못하면 `INVALID_SCHEMA`다. 어느 경우에도 결과를 게시하거나 재시도하지 않는다.

[2]: https://openrouter.ai/docs/api_reference/errors-and-debugging

## 오프라인 검증과 복구

```sh
python3 -B -m unittest discover -s tests/ai-review
python3 -B -m unittest discover -s tests/ai-review-actions
python3 -B -m unittest discover -s tests/agent-policy
git diff --check
```

합성 자료와 모의 HTTPS만 쓴다. 실제 직렬화 본문과 호출 수, 헝크와 위치, 부분 범위,
키·민감 정보 비노출, 거절·잘림·한도·오류의 실패 처리를 검사한다. 실제 모델의 지원
여부·비용·정확도, C의 이벤트와 원자적 예약·게시 동작은 이 시험으로 확인할 수 없다.
문제가 있으면 C에서 비활성화하고 예약을 보존한다. 재시도 없이 독립된 사람이 남은
범위를 확인한다. 이 문서는 워크플로 배포나 독립 검증 완료를 의미하지 않는다.
