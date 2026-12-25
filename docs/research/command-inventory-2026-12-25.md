# GUI 명령과 계산 경로 검수

2026-12-25 · [변경 전 소스](https://github.com/daejunnom/Clearra/tree/bb86427597cba118040331a68be20fa7b39dcfc7)

[화면별 옵션과 켜짐·꺼짐](gui-option-map.md)에서 입력값이 바뀔 때 전송하는 인자를 확인할 수 있다. [계산 분기와 검증 근거](gui-dependency-evaluation.md)는 후보 생성 후 어떤 상태를 공유하고 어떤 상태를 따로 계산하는지 설명한다.

## 입력에서 결과까지

```mermaid
flowchart TD
  Form["화면과 플레이어의 옵션"] --> Args["활성 옵션으로 인자 생성"]
  Args -->|웹| W["문자열 인용 후 Chromium Worker"]
  Args -->|데스크톱| T["Tauri 인자 배열"]
  W --> Gate["공통 GUI 명령 검사와 요청 파서"]
  T --> Gate
  Gate -->|거부| Err["잘못된 명령·조합 안내"]
  Gate -->|허용| Req["자료형이 정해진 계산 요청"]
  Req --> Product{"요청 종류"}
  Product -->|PC와 Build| Candidates["후보 생성과 의존성 검증"]
  Product -->|Setup과 복구| Setup["공급 상태와 후속 탐색"]
  Product -->|공격과 스핀| Forward["전방 또는 구조 탐색"]
  Product -->|문서| Utility["연산 검증·변환·렌더링"]
  Candidates --> Result["결과와 페이지 또는 파일"]
  Setup --> Result
  Forward --> Result
  Utility --> Result
```

[공통 명령 파서](../../crates/clearra-cli-command/src/web_command_parser.rs)와 [GUI 범위 검사](../../crates/clearra-cli-command/src/web_command_parser/gui_scope.rs)는 웹과 데스크톱 양쪽에 적용된다. 호스트별로 같은 조건을 따로 구현하면 한쪽에서만 열리는 기능이 생긴다. 구조 프로필을 분리한 뒤 정식 하위 명령을 다시 확인한다. 웹 워커의 재생 토큰 복원은 별도 입력이며 데스크톱 요청과 서비스 인자에는 허용하지 않는다.

## 화면별 명령

[GUI 생성 테스트](../../packages/clearra-ui/test/commandInventory.test.mjs)는 문서 변환 10종을 포함한 51개 명령 경로를 만든다. Fumen 변환 전체를 한 묶음으로 보면 42개다. 결과 모드와 옵션을 나눠 확장 보드 4건까지 추가한 432개 입력을 [Rust 호스트 대조](../../crates/clearra-gui-host/src/desktop_host/desktop_request_bridge.rs)에서 확인한다.

| 화면 | 실제 명령 경로 | 처리 |
| --- | --- | --- |
| PC | `pc`, `pc tiling`, `pc path`, `pc minimals`, `pc pinned-minimals`, `pc score`, `pc score-finder`, `pc score-minimals`, `pc failed-queue` | 일반 해법, 경로, 점수, 실패 큐가 각각 지정한 결과를 유지한다. |
| Build | `build cover`, `pinned-minimals`, `setup`, `congruent`, `congruent-cover`, `setup-cover`, `setup-cover-percent`, `setup-cover-score` | 첫 단어는 모두 `build`다. 필수 도면과 원래 대상 도면을 구별한다. |
| 주어진 해법 평가 | `build evaluate` 아래 `cover`, `minimals`, `score`, `b2b-cover`, `cover-percent` | 사용자가 제공한 해법 집합을 평가한다. |
| 구축 확률 | `build-probability` | 전체 해법, 전체 경로, 필드별 점수, 고정 큐 최고점, 최고점 최소 집합, 실패 큐를 구분한다. 최소 해법은 `build cover`를 사용한다. 결과 종류는 `--result-mode`로만 지정한다. |
| Setup | `setup joint`, `setup pc`, `setup build`, `setup score`, `setup-finder --paths-for … --condition …` | 상세 경로 조회에는 이전 검색의 해법과 조건 식별자가 필요하다. |
| 전방·구조 탐색 | `damage`, `ren`, `spin-finder`, `spin-structure search`, `spin-structure cover`, `spin-structure guaranteed` | 순서가 있는 공급과 순서 없는 조각 집합을 구분한다. |
| 복구 | `recovery build` | 복구 화면에서 지정한 목표까지의 구축을 다룬다. |
| 문서 | `utility` 아래 `sequence`, `sequence-dependencies`, `parity`, `render`, `to-gray`, `mirror`, `fumen` | Fumen은 roundtrip, combine, split, get-page, page-shift, clean-comments, preserve-comments, to-gray, mirror, text-to-fumen을 검사한다. |

## 중복과 실제 차이

| 종전 입력 또는 중복 지점 | 적용한 처리 |
| --- | --- |
| `pc --score`, 점수 프로필만 붙인 일반 PC | 거부한다. 필드 평균은 `pc score`만 사용한다. 일반 PC에 목표와 점수를 동시에 붙이는 방식도 제거했다. |
| 타일링 플래그, 일반 PC의 타일링·최소 집합 목표 | 각각 `pc tiling`, `pc minimals`로만 진입한다. |
| 구축 확률의 점수·경로 단축 플래그 | `--result-mode`의 필드 평균, 고정 큐 최고점, 최고점 최소 집합, 전체 경로 중 하나를 지정한다. |
| 점수와 점수 탐색 | 공통 점수 판정 코드를 쓴다. 필드 평균, 고정 큐 최고점, 패턴별 최고점을 덮는 최소 집합은 집계 조건이 달라 구분한다. 최소 집합은 실패 패턴이 남으면 완전한 결과로 인정할 수 없다. |
| 실패 큐 | 원본 후보별 성공 집합의 합집합에서 정확한 여집합을 만든다. 앞 7개 관측은 허용하지 않는다. 1~6줄 PC에서 B2B 유지는 해당 증거를 제공하지 않아 화면에서 제외하고 요청 단계에서도 거부한다. 7~24줄에서는 B2B 필터를 지원한다. |
| PC 및 Build 결과 페이지 | [공통 조회 및 내보내기](../../packages/clearra-ui/src/lib/workspace/solutionPageSource.ts)와 [확률·점수 주석](../../packages/clearra-ui/src/lib/workspace/solutionComments.ts)을 사용한다. 결과가 바뀌면 이전 결과에 속한 선택을 재사용하지 않는다. |
| 공급·작업자·구축 최소 해법 | [공통 실행 옵션](../../packages/clearra-ui/src/lib/workspace/searchExecutionModel.ts)과 Build 인자 생성을 공유한다. REN의 규칙 변경, 워커 예열 및 Setup의 다음 주기 차용처럼 화면에 보이지 않는 값이 남는 경우를 검사한다. |
| 문서 도구 | 문서의 입력 형식과 명령의 출력 형식을 분리한다. 변환 결과의 이름과 메타데이터가 다른 경우 동일한 변환 함수를 사용하면서 선택 이름은 보존한다. 입력을 편집하면 실행 가능 여부를 다시 판정한다. |
| 이전 BuildUp 순회 | 소형 보드 비교 구현은 테스트와 로컬 비교 빌드에만 포함한다. 확장 보드, 스핀·회전 증거, 순서별 집계에 필요한 자료구조는 유지한다. |

## 배포 경계

```mermaid
flowchart TD
  Input["Discord 슬래시·일반 메시지·모달"] --> Registry{"GUI 기능 등록부에 있는가"}
  Registry -->|아니요| Reject["검색 요청 거부"]
  Registry -->|예| Lower["정식 인자 생성"]
  Lower --> Service["작업 서비스에서 다시 검사"]
  Service --> Linux["Linux CLI의 GUI 전용 빌드"]
  Linux --> Scope["GUI 허용 범위와 공통 파서"]
  Scope --> Execution["네이티브 실행과 결과 출력"]
  Install["서비스 기동 시 서명 자료 준비"] --> Store["보드·도달성 저장소"]
  Store --> Execution
```

[봇 등록부](../../apps/clearra-discord-bot/src/discord/capability-registry.mjs)에 허용한 계산은 GUI 42개 분류 중 38개다. 빠진 네 가지는 PC와 Build의 필수 해법 고정, 복구 구축, Setup 해법 상세 조회다. 도움말과 채널·서버 설정, 파일 표시 같은 봇 자체 동작은 계산 명령에 포함하지 않는다. [봇 대조 테스트](../../apps/clearra-discord-bot/test/gui-command-inventory.test.mjs)가 등록부터 작업 서버까지의 경로를 확인한다.

기존 sfinder 호환 네임스페이스, 위치 인자, 별칭은 제품 진입점에서 제거했다. 별도 PC 확률, 저장·최적 저장, 두 All-Spin 전용 탐색, 독립 피네스 점수, 경계 복구의 일곱 명령도 배포 경로에서 제외했다. 일반 PC나 Build 안의 스핀·피네스 설정은 독립 명령과 구분한다. [이전 입력 모듈](../history/command-sources/)과 [봇 보존본](../history/discord/README.md)은 실행 패키지 밖에 있다.

[데스크톱](../../apps/clearra-desktop/src-tauri/Cargo.toml)과 [Linux 배포](../../scripts/tools/package-release-cli.sh)는 기본 기능 없이 `gui-only`를 선택한다. 개발자 CLI의 도구 모음은 별도 기능이다. 보드와 조건부 도달성 자료의 관리는 데스크톱과 서버 시작에 필요하며 봇 사용자는 직접 호출할 수 없다. 원격 실행 환경에서의 명령 재등록과 서비스 교체는 소스 검증과 구별한다.

## 재현 범위

[Chromium 워커 테스트](../../scripts/tools/run-real-chromium-cpu-worker-smoke.mjs)에 `CLEARRA_GUI_OPTION_MATRIX=1`을 설정하면 GUI가 만든 각 고유 명령을 새 워커에서 실행한다. 고정된 큐로 Setup 세 우선순위를 각각 끝까지 검사하고, 제한 없는 Setup 변형은 실제 탐색에 들어간 뒤 취소 요청과 자원 반환을 확인한다. 별도 검사는 SR3 재생과 중단, 순차·병렬 워커의 결과 동등성 및 확장 높이를 다룬다. 화면상의 클릭, 모든 입력의 조합, 실제 서명 자료 서버와 운영 배포는 이 검사의 범위 밖이다.

## 실제 실행에서 발견한 차이

| 검사 | 발견한 문제와 대응 |
| --- | --- |
| PC 입력 폼 | Chromium에서 공통 Svelte 컨트롤을 열고 8개 결과 모드를 모두 선택했다. 1줄과 7줄의 B2B 허용 범위, 해법별 확률과 전체 스레드의 켜짐·꺼짐, 앞 7개 관측에서 실패 큐로 전환할 때의 인자를 확인했다. |
| 연산 순서와 의존성 | 브라우저 WASM에서 네이티브 시계를 호출해 중단됐다. 두 경로에서 [호스트 시계](../../crates/clearra-core-executor/src/performance/host_clock.rs)를 사용하고 기존 시간 제한과 취소 검사를 유지한다. |
| 최고점 최소 집합 | 한 줄의 I자 빈칸에 T만 공급하는 패턴이 섞이면 전체 큐를 덮을 수 없다. 성공 사례는 초기 홀드에 I를 제공하고 실패 패턴이 남는 경우의 거부 검사를 유지한다. |
| 스핀 구조 | 빈 보드에서 두 조각으로 다섯 줄을 채우는 탐색 일부가 사례당 40초를 넘겼다. 기본 설정 검사를 유지하고 규칙과 줄 수 필터 조합 30건의 채움 허용 범위를 한 줄로 제한했다. |
| Build 결과 저장 | 좌우 반사 결과를 합칠 때 [해법 키와 해시 알고리즘 정보](../../crates/clearra-core-executor/src/backend/wasm_cpu/build_probability.rs)를 함께 붙인다. [파일 출력](../../crates/clearra-cli/src/output/solution_artifact_output.rs)은 확장 보드의 원본 해시를 유지하고 내보내는 키 전체에서 해시를 재계산한다. 소형과 다중 워드 보드의 CTK3 페이지, 변조된 해시의 거부를 확인했다. |
| Discord | 명령 등록, 슬래시·텍스트 인자와 계산 서버의 재해석을 함께 확인했다. 679개 선택값과 36개 스위치 위치, 최소 해법 높이 24개를 검사했다. 선택값 중 593개는 Linux CLI에서도 실행했다. Setup의 선택값 84개와 출력 파일이 필요한 렌더링 형식 2개는 이 593개에 포함하지 않았다. |

호환 경로를 검증하던 이전 [WASM 테스트](../history/wasm-tests/README.md)도 보존했다. 배포판에는 GUI에 필요한 명령만 넣고, 개발자 도구의 별칭과 보조 기능을 검사하는 테스트는 그 기능을 포함하는 빌드에서 실행한다.

## 브라우저 실행 결과

대표 보드에서 웹 명령과 데스크톱 인자를 함께 만든 뒤, 같은 웹 명령은 Chromium에서 한 번씩 실행했다. **432개 입력 중 410개가 고유한 명령**이었다. 398개는 성공 응답을 받았고 12개는 탐색 진입 뒤 취소 응답의 작업 번호, 미완료 상태, 호출자 취소 사유와 자원 반환을 확인했다. 이 12개는 계산 완주 건수에서 제외했다.

| 화면 | 생성 입력 | 고유 명령 | 계산 완료 | 탐색 후 취소 |
| --- | ---: | ---: | ---: | ---: |
| PC | 61 | 53 | 53 | 0 |
| Build | 105 | 102 | 102 | 0 |
| 구축 확률 | 80 | 75 | 75 | 0 |
| Setup과 경로 조회 | 40 | 40 | 28 | 12 |
| 데미지·REN·스핀 찾기 | 33 | 27 | 27 | 0 |
| 스핀 구조 | 33 | 33 | 33 | 0 |
| 복구 | 7 | 7 | 7 | 0 |
| 문서 | 73 | 73 | 73 | 0 |
| **합계** | **432** | **410** | **398** | **12** |

[PC 폼](../../scripts/tools/pc-controls-browser-acceptance.mjs)과 [복구 폼](../../scripts/tools/recovery-editor-browser-acceptance.mjs)은 [같은 Svelte 컴파일 도구](../../scripts/tools/svelte-controls-fixture.mjs)를 사용한다. PC 8개 모드와 복구의 데스크톱 1440px, 터치 320px·390px에서 실제 입력 이벤트를 확인했다. 그 외 항목은 명령 생성기와 실제 Worker를 연결해 검사했다. 모든 화면을 클릭하거나 가능한 입력 조합을 전부 곱해 실행한 결과는 아니다.

Chromium 141과 Playwright 1.56.1 환경에서 7줄 이어하기·취소와 별도 7개 사례를 확인했다. 다중 작업자 사례는 1개와 2~3개의 결과를 대조했다. 미러 Build, 24줄 PC 최소 집합과 재생, 7줄에서 B2B 조건을 만족한 해법이 없는 빈 결과를 포함한다. 검사 서버의 파일 목록에 관리 Worker가 누락된 문제를 수정했다.

## 빌드 및 명령 검증 범위

- Linux 배포용 CLI에서 폐기된 경로와 잘못된 입력 30건을 거부했다. 최종 바이너리로 봇의 38개 계산, Build 조합 13개, 런타임 검사 3개를 통과했다. Build 재생 시 원래 목표와 유효한 반사 목표를 모두 검사한다. 임의의 다른 최종 보드는 허용하지 않는다.
- Discord 테스트는 709건 통과했다. 별도 실행이 필요한 6건 중 4건은 실제 CLI로 확인했고, 서명된 계산 자료가 필요한 2건은 제외했다. [다른 봇과의 메시지 중복 방지](../../apps/clearra-discord-bot/src/ingress/message-arbitration.mjs)와 큐 패턴 해석은 검색 명령을 등록하거나 실행하지 않는다.
- 공통 UI 테스트 416건과 TypeScript 검사를 통과했다. 특정 소스 버전에서 Rust가 생성한 포트폴리오 파일이 필요한 1건은 제외했다. CLI·명령 파서·GUI 호스트 테스트 775건, 개발 도구를 뺀 일반 CLI 435건, 별도 GUI 전용 CLI 136건을 통과했다. 서명 자료와 빈 4줄 전체 Setup 검사는 별도의 선택 검사다. 집계 사이에 중복된 검사가 있어 합산하지 않는다.
- 브라우저용 WASM은 메모리 사용을 제한하기 위해 최적화 수준 1, 코드 생성 단위 32개, LTO 비활성으로 빌드했다. 작업 중인 소스의 로컬 빌드에 기준 커밋을 식별값으로 사용했다. 공식 릴리스나 운영 환경의 서명 자료 검증 결과로 사용하지 않는다.

브라우저 전체 검사 후 두 가지를 추가로 보완했다. WASM이 전송하지 않는 빈 고정 후보 목록은 Rust에서 빈 배열로 읽도록 했고, Setup 결과가 보유한 메모리에 후보 ID 문자열의 할당량도 포함했다. 다시 빌드한 WASM에서 Setup과 경로 조회 40개 전부, 필수 도면 유무에 따른 Build 두 경로, PC 점수와 구축 확률을 재실행했다. 이 44건 중 32건은 완료, 12건은 의도한 취소였고 실패는 없었다. PC 폼과 7줄 이어하기 및 병렬·결과 페이지 7개 사례도 다시 통과했다. 프로젝트 기본 최적화에서 WASM 라이브러리 201건과 ABI 42건이 모두 통과했다. 기본 제외 대상인 P7에서 B2B·해법별 확률을 바꾸는 검사와 2MiB 스택 제한도 포함했다.

제품의 GUI 빌드와 별개로 개발자용 기능을 끈 일반 CLI에서도 종전의 전용 검색 도움말이 노출되는 문제가 있었다. 전용 검색 일곱 가지의 도움말과 등록 분기에 같은 `native-tools` 조건을 적용했다. `--pattern`과 `--patterns`처럼 같은 옵션 처리부에서 읽는 철자 차이는 별도 탐색 경로를 만들지 않는다.

## Linux CLI 크기와 성능

기준 버전의 일반 CLI가 17,240,944바이트, GUI 전용 Linux CLI가 15,831,600바이트였다. **1,409,344바이트 감소(8.17%)**다. 기본 기능 구성과 코드가 함께 달라졌다. Windows 데스크톱 앱 크기를 측정한 값은 아니다.

[반복 비교 도구](../../scripts/tools/compare-gui-search.mjs)는 각 사례에서 먼저 두 바이너리를 한 번씩 예열하고, 두 작업자와 같은 명령으로 신·구·구·신 순서를 반복한다. 한 번에 프로세스 하나만 실행한다. 시간은 프로세스 시작과 JSON 출력을 포함한 경과 시간의 중앙값이다. 고정 큐와 점수는 IIOOOIIOOO, 앞 7개 관측은 P7, 구축 확률은 P7P1을 사용했다.

| 사례 | 기준 30회(ms) | 변경 30회(ms) | 시간 증감 | 확인한 결과 |
| --- | ---: | ---: | ---: | --- |
| PC 고정 큐 | 35.25 | 35.32 | +0.21% | 165개 해법, 1/1큐 |
| PC 필드 평균 | 259.02 | 226.27 | -12.65% | 165개 필드, 7,300점 |
| PC 앞 7개 관측 | 412.44 | 447.06 | +8.39% | 21개 해법, 5,016/5,040큐 |
| 구축 확률 | 349.80 | 346.47 | -0.95% | 44개 해법, 5,040/35,280큐 |

모든 반복에서 점수의 필드 수와 점수, 나머지 사례의 해법 수·전체 집합 해시·성공 큐 수와 확률이 기준과 일치했다. 표는 별도 빌드와 테스트가 끝나고 재측정한 값이다. 양수는 더 오래 걸렸다는 뜻이다. 같은 서버에서 앞서 얻은 두 측정도 함께 남긴다. 30회 예비 측정 중에는 다른 컴파일이 진행됐다.

| 사례 | 예비 10회 시간 증감 | 예비 30회 시간 증감 |
| --- | ---: | ---: |
| PC 고정 큐 | +4.77% | -6.35% |
| PC 필드 평균 | +7.60% | +4.36% |
| PC 앞 7개 관측 | -2.40% | +7.27% |
| 구축 확률 | +1.61% | +3.66% |

앞 7개 관측은 30회씩 두 번 측정했을 때 모두 느려졌다. 이 입력의 시간 회귀는 남아 있다. 점수 계산은 예비 측정과 최종 측정의 방향이 달라 일관된 가속으로 판단하기 어렵다. 공급 전이표 축소는 메모리에 필요한 항목 수를 줄인 결과이며, 그 비율만큼 전체 실행 시간이 단축된다는 뜻은 아니다.
