# Clearra 명령 사용처와 이전 방법

2026-12-25 · 비교 기준 `1ecf7b008c4e`

## PC 검색에서 달라진 점

| 기존 입력 | 공통 처리 경로 | 결과와 주의점 |
| --- | --- | --- |
| `pc --score`, 점수 프로필만 지정한 PC | `pc score` | `pc-score-summary.v2`로 정규화된 필드별 평균과 전체 평균을 반환한다. 기본 높이는 4줄이고 `--queue`는 고정 순서다. 이전 네이티브 단축 경로의 2줄 기본값과 관측 큐 해석이 달라진다. |
| `pc --tiling-only`, `pc --objective tiling` | `pc tiling` | 공급 가능한 기하 배치 집합을 반환한다. 완전한 결과를 예전 일반 PC 출력에서 미완료로 표시하던 문제를 없앴다. |
| 점수 없이 `pc --objective min-cover` 또는 `minimum-cover` | `pc minimals` | 같은 필드를 중복 계산하지 않고 최소 해법 집합을 구한다. 동률 집합의 페이지 처리 기준도 동일하다. |
| `pc --objective all --score` 등 목표와 점수를 함께 지정 | 해당 목표의 일반 PC 점수 행렬 | 실행 분포, 원래 목적함수와 제약을 사용한다. 기존 일반 행렬이 필요한 호출자는 목표를 명시한다. |
| `pc score-finder`, `pc score-minimals` | 각각 고정 큐 최고점, 패턴별 최고점을 만족하는 최소 해법 집합 | 점수 동률에서 공격력은 표시용이다. 일반 점수 요약과 반환 형식이 다르다. |

단축 입력은 호환 명령을 번역하기 전에 한 번만 정규화한다. 따라서 Sfinder 변환기가 내부적으로 생성한 점수 옵션은 기존 계약을 지킨다. 단축형의 `-l`, `-q`, `--cpu-threads`도 변환한다. `--fixed`는 큐와 함께 사용한다. 예전 점수 요청은 `--count unique`를 줘도 모든 실행을 평가했으므로 그 선택과 `--count all`을 점수 단축형에서만 수용한다. 명시적 `pc score`의 닫힌 옵션 집합은 그대로다.

고정 큐 점수에 `--observed`를 섞거나 일반 목표 없이 `--preserve-b2b`, `--solution-probabilities`, 지원하지 않는 실행 제한을 추가하면 오류를 반환한다. 홀드 허용은 `--hold`, 비활성화는 `--no-hold`로 표현한다. 초기 홀드 조각은 보드·높이·사용 개수를 지정한 시나리오에서 입력한다. 한 요청에서 홀드 정책을 중복 지정할 수 없다. 스핀 프로필과 초기 B2B 값은 정규화 과정에서 유지된다.

## 웹과 데스크톱의 실제 호출

[화면별 명령 생성 테스트](../../packages/clearra-ui/test/commandInventory.test.mjs)에서 웹 문자열과 데스크톱 인자를 생성한다. Fumen 변환을 한 기능으로 묶으면 42개, 각각 구분하면 51개다. Build 결과 모드별 사례까지 57개 입력을 [Rust 요청 변환 테스트](../../crates/clearra-gui-host/src/desktop_host/desktop_request_bridge.rs)로 비교한다. 화면을 클릭하거나 전부 탐색한 횟수와 구분한다.

| 화면 | 실제 명령 경로 | 처리 |
| --- | --- | --- |
| PC | `pc`, `pc tiling`, `pc path`, `pc minimals`, `pc pinned-minimals`, `pc score`, `pc score-finder`, `pc score-minimals`, `pc failed-queue` | 일반 해법, 경로, 점수, 실패 큐가 각각 지정한 결과를 유지한다. |
| Build | `build cover`, `pinned-minimals`, `setup`, `congruent`, `congruent-cover`, `setup-cover`, `setup-cover-percent`, `setup-cover-score` | 첫 단어는 모두 `build`다. 필수 도면과 원래 대상 도면을 구별한다. |
| 주어진 해법 평가 | `build evaluate` 아래 `cover`, `minimals`, `score`, `b2b-cover`, `cover-percent` | 사용자가 제공한 해법 집합을 평가한다. |
| 구축 확률 | `build-probability` | 전체 해법, 전체 경로, 필드별 점수, 고정 큐 최고점, 최고점 최소 집합, 실패 큐를 구분한다. 최소 해법은 `build cover`를 사용한다. `--score`와 `--paths`는 각각 기존 결과 모드와 같은 코드로 처리된다. |
| Setup | `setup joint`, `setup pc`, `setup build`, `setup score`, `setup-finder --paths-for … --condition …` | 상세 경로 조회에는 이전 검색의 해법과 조건 식별자가 필요하다. |
| 전방·구조 탐색 | `damage`, `ren`, `spin-finder`, `spin-structure search`, `spin-structure cover`, `spin-structure guaranteed` | 순서가 있는 공급과 순서 없는 조각 집합을 구분한다. |
| 복구 | `recovery build` | 실제 화면 요청을 거절하던 데스크톱 허용 목록을 수정했다. |
| 문서 | `utility` 아래 `sequence`, `sequence-dependencies`, `parity`, `render`, `to-gray`, `mirror`, `fumen` | Fumen은 roundtrip, combine, split, get-page, page-shift, clean-comments, preserve-comments, to-gray, mirror, text-to-fumen을 검사한다. |

## 제거한 최상위 표기 33개

[네이티브 도움말과 실행](../../crates/clearra-cli/src/args/cli_command_parser.rs)이 같은 목록을 사용한다. 아래 최상위 표기는 웹 공통 파서에서도 거부한다. 위치 인수 방식의 입력을 유지하려면 지원되는 명령 앞에 `sfinder`를 붙인다. GUI 형식으로 바꿀 때는 해당 명령의 인자와 의미를 따른다.

| 제거한 표기 | 대체 경로 |
| --- | --- |
| `minimals`, `score-minimals`, `score_minimals`, `score-finder`, `score_finder`, `saves`, `best-save`, `best_save` | 정식 `pc` 하위 명령 또는 기존 `sfinder` 형식 |
| `special-cover`, `special_cover`, `setup-cover`, `setupcover`, `congruent`, `congruent-cover`, `congruent_cover`, `cover-percent`, `cover_percent` | 기존 도면 입력에는 `sfinder` 하위 명령을 사용한다. 새 입력은 목적에 맞는 Build 형식을 선택한다. |
| `pc-setup`, `pcsetup`, `best-setup`, `bestsetup`, `dpc-finder`, `dpcfinder` | 기존 `sfinder` 형식 또는 `setup joint`, `setup build`, `setup pc` |
| `special-minimals`, `special_minimals`, `spin-cover`, `spincover`, `parity`, `to-gray`, `togray`, `to-fumen`, `tofumen`, `render` | 도움말에는 있었지만 실행이 불가능했다. 지원되는 문서 기능은 `utility` 아래에 있다. 구조 탐색은 `spin-structure`의 입력 조건을 따른다. |

## GUI 밖의 소비자와 예외

| 사용처 | 유지한 명령과 이유 |
| --- | --- |
| [Discord 등록부](../../apps/clearra-discord-bot/src/discord/capability-registry.mjs) | 공개 검색 45개 중 38개가 GUI와 겹친다. 나머지는 `pc chance`, `pc saves`, `pc best-save`, `pc allspin-sol`, `pc allspin-pres-chance`, `finesse score`, `recovery boundary`다. 이 일곱 가지는 데스크톱 GUI에서 열지 않는다. |
| 이전 입력과 대화형 호출 | `sfinder`의 path, chance, percent, score, score-finder, verify는 Discord에서도 호출한다. 기존 Fumen·위치 인수용 변환기는 명시적인 이름 공간으로 유지한다. 최상위 `score`는 Jstris Ultra, `chance`는 종래의 확률 결과를 내는 공개 호환 계약이다. |
| 네이티브 자동화 | `pc-scenario`는 검증 자료를 읽는다. `pc-replay`와 `path`는 단일 재생, `percent`, `failed-queue`와 `failed_queue`는 기존 확률 출력, `build-coverage`와 `cover`는 템플릿 평가다. `setup`의 기존 옵션형과 `setup-finder`도 스크립트가 호출한다. `continue`는 재생 및 동률 페이지를 복구한다. |
| 관리·점검 | `rules`와 `scoring`의 목록·검사·가져오기·내보내기 및 규칙 검증, `convert`, 숨김 진단 `verify`, `tablebase`, `legal-board`, `reachability-pack`, `help`를 유지한다. 최상위 `inspect`는 종전처럼 지원 불가 오류만 반환한다. 사용되지 않던 성공 처리 코드를 제거했다. |
| 실행 환경 검사 | `finesse search`는 기존 Build 입력 비용 검색을 사용한다. 고정 배치 `finesse score`는 작업자 수를 지정하지 않으면 한 작업자로 실행한다. 네이티브에서 둘 이상의 고정 작업자를 명시하면 지원 불가 오류를 반환한다. |

Rust 직접 호출 어댑터 12개도 공통 요청 조립과 출력 경로를 사용한다. 외부에서 직접 호출하던 경우 시나리오 검증 실패는 JSON의 `summary.error`에 담기며, 규칙 가져오기 오류의 세부 정보는 상세 출력에서 확인한다. 미사용 `CliArgs`, `CliCommand`, `InspectArgs`, `InspectCommand` 및 중복 시나리오 검증 자료형을 제거했다. 이 변경은 기존 옵션 구조체로 작성된 일반 PC 요청의 목적을 재해석하지 않는다.

## 검증 결과

Rust의 CLI·명령 파서·GUI 호스트 단위 테스트와 관련 통합 테스트 853개, 별도 실행한 GUI 명령 대조 1개가 통과했다. 기본 제외 대상 중 대형 탐색 두 건과 외부 자료가 필요한 검증 한 건은 실행하지 않았다. 웹·계약 테스트 44개와 Discord 명령 테스트 35개가 통과했으며 `clearra-wasm`도 `wasm32-unknown-unknown` 대상으로 컴파일 검사를 통과했다.

동일한 Linux 릴리스 빌드 조건에서 빈 4줄 보드, 고정 큐 `IIOOOIIOOO`, 10조각, 테이블베이스 비활성화, 작업자 9개로 비교했다. 시간은 프로세스 시작부터 JSON 출력까지 포함한다.

| 빌드와 입력 | 반환 형식 | 측정 시간 |
| --- | --- | ---: |
| 변경 전 `pc --score --count unique` | 일반 PC 행렬 | 26.748초, 1회 |
| 변경 전 `pc score` | 필드별 요약 | 1.761초, 3회 중앙값 |
| 변경 후 `pc score` | 필드별 요약 | 1.716초, 3회 중앙값 |
| 변경 후 `pc --score --count unique` | 필드별 요약 | 1.764초, 3회 중앙값 |

요약을 반환한 9회 모두 JSON의 `summary` 전체가 일치했다. 이 입력에서는 필드 165개와 점수 7300을 확인했다. 기존 행렬의 최고점과 새 요약의 전체 점수는 의미와 JSON 자료형이 다르므로 같은 수치가 모든 입력에서 보장되지는 않는다. 행렬을 만들던 비용이 사라진 효과를 점수 알고리즘 자체의 속도 향상으로 해석할 수 없다.

고정 큐, All-Spin과 초기 B2B, 부분 보드, 타일링, 최소 집합, 구축 확률 점수, 고정 배치 입력 비용의 7개 입력 쌍에서도 결과 종류와 요약이 일치했다. CLI 실행 파일은 17,246,336바이트에서 17,240,944바이트로 5,392바이트 줄었다.
