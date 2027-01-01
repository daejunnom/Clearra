# Clearra GUI 제품과 CLI·Chromium 실행 경로

[CLI·Chromium 측정과 결과 일치 검사](cli-web-execution-2027-01-01.md) · [Windows 배포 빌드](desktop-cli-link-2027-01-01.md)

2027년 1월 1일에 `c90dddc`의 제품 구성을 기준으로 입력 폼, 요청 생성 코드, Rust 파서와 실행 분기를 대조했다. [공통 라우터](../../packages/clearra-ui/src/lib/workspace/workspaceMode.ts)에 등록된 **20개 도구**를 [데스크톱 메뉴](../../packages/clearra-ui/src/lib/workspace/ProductModeTabs.svelte)에서 선택할 수 있다. [웹 메뉴](../../apps/clearra-web/src/routes/+page.svelte)는 이 중 **9개**를 노출한다. 표의 ‘링크’는 웹에서 `?tool=도구명`으로 직접 열 수 있는 화면이다. 편집기와 플레이어는 로컬 기능과 기존 탐색 명령을 조합한다.

## 입력과 결과

아래 명령은 실행 파일 이름 `clearra`를 생략했다. 검색 도구에서 회전 규칙과 모든 논리 프로세서 사용 여부를 선택할 수 있다. 일반 공급은 고정 큐·패턴과 홀드를 지원한다. 셋업 탐색은 가방 잔여, 스핀 구조는 재고를 받으며 두 도구에는 홀드 스위치가 없다. 수동 워커 수 입력은 Build, 셋업 점수, 스핀 구조에서 제공한다. 필드 편집기의 기본 높이는 PC 4줄, 나머지 8줄이다. [세부 옵션과 켜기·끄기별 전달 규칙](gui-option-map.md)에서 비활성 옵션이 빠지는 조건을 확인할 수 있다.

| 도구와 입력 코드 | 웹 | CLI 명령 | 선택 가능한 입력과 결과 |
| --- | --- | --- | --- |
| [pc](../../packages/clearra-ui/src/lib/workspace/solverWorkspaceModel.ts) | 메뉴 | `pc`, `pc tiling`, `pc path`, `pc minimals`, `pc pinned-minimals`, `pc failed-queue` | 1~24줄, 시작 필드, 기본 가방 또는 명시적 공급. 전체 해법은 전체 큐·앞 7개를 선택한다. 전체·최소는 B2B 유지와 해법별 확률을 지원한다. 최소는 필수 해법을 지정할 수 있다. 실패 큐는 7줄부터 B2B 유지가 가능하다. |
| [pc 점수](../../packages/clearra-ui/src/lib/workspace/solverWorkspaceModel.ts) | 같은 화면 | `pc score`, `pc score-finder`, `pc score-minimals` | 필드 평균과 최고점 최소 집합은 점수 3종, 스핀 6종과 초기 B2B를 쓴다. 고정 큐 최고점은 Jstris Ultra와 T-Spins, 초기 B2B 0·1을 쓴다. |
| [build-probability](../../packages/clearra-ui/src/lib/workspace/buildProbabilityModel.ts) | 메뉴 | `build-probability`, `build cover`, `build pinned-minimals` | 기존·목표 셀과 공급 수. 전체 해법은 타일링·구축 가능성·스핀으로 집계한다. 이동을 확인할 때는 B2B 유지, 확률, 입력 수와 관측 범위를 선택한다. 재생과 세 점수 모드는 점유 셀이 아래 6줄에 있어야 한다. 최소·필수 해법은 Build로 보낸다. 실패 큐 표시 수는 1~1000이다. |
| [build](../../packages/clearra-ui/src/lib/workspace/buildV2Model.ts) | 링크 | `build cover`, `build pinned-minimals`, `build evaluate`의 `cover`, `minimals`, `score`, `b2b-cover`, `cover-percent` | 명시적 공급, 초기 홀드 조각, 전체 큐·앞 7개. 마스크 입력은 최소 집합·최대 확률 최소 집합을 지원한다. CTK3·Fumen 해법은 전체·최소·점수·B2B·중복 제거를 평가한다. 최소는 필수 도면, 점수는 프로필과 초기 B2B를 받는다. |
| [setup](../../packages/clearra-ui/src/lib/workspace/setupFinderModel.ts) | 메뉴 | `setup joint`, `setup pc`, `setup build`, 상세 `setup-finder` | 가방 잔여, 관측 큐와 잔여 합계 최대 11개, 다음 주기 잔여, 7주기 이후 차용, 관측 범위, 후보 종류, 길이 선호, 최대 1~10개. 상세 경로는 결과와 조건 식별값을 쓴다. |
| [setup-score](../../packages/clearra-ui/src/lib/workspace/setupScoreModel.ts) | 링크 | `setup score` | CTK3·Fumen 셋업 도면, 셋업과 후속 공급 각각 고정·패턴, 1~6줄, 점수 프로필, 초기 B2B, 패턴 한도. 0은 무제한이다. |
| [recovery](../../packages/clearra-ui/src/lib/workspace/recoveryBuildModel.ts) | 메뉴 | `recovery build` | 시작 필드와 중간·결과 목표 및 공급 2~60단계, 조기 배치 자동·수동, 미노 교환, 스핀과 B2B 유지. 초기 B2B는 1이다. 전체·최소·필수 해법, 확률 표시, 결과만 복사, PNG 미리보기를 제공한다. |

[독립 PC 화면](../../packages/clearra-ui/src/lib/workspace/PcSolverStandalone.svelte)은 목표 높이를 자동으로 정하고 전체·재생·최소와 세 점수 결과를 제공한다. 규칙, 홀드, 모든 논리 프로세서와 필수 해법을 선택할 수 있다. 도구 수에는 한 번만 센다.

| 도구와 입력 코드 | 웹 | CLI 명령 | 선택 가능한 입력과 결과 |
| --- | --- | --- | --- |
| [damage](../../packages/clearra-ui/src/lib/workspace/forwardSearchModel.ts) | 메뉴 | `damage` | 최대 또는 하한 이상, 초기 콤보·B2B, 스핀, B2B 유지. |
| [spin-finder](../../packages/clearra-ui/src/lib/workspace/forwardSearchModel.ts) | 메뉴 | `spin-finder` | 스핀, B2B 유지, 삭제 줄 무제한·정확히 0~4·1~4 이상. 모든 미노를 판정하는 프로필에서는 전체·T·비T를 구분한다. |
| [ren](../../packages/clearra-ui/src/lib/workspace/forwardSearchModel.ts) | 링크 | `ren` | 연속 줄 삭제를 찾는다. 높이, 공급, 홀드, 회전 규칙을 사용한다. |
| [build-100](../../packages/clearra-ui/src/lib/workspace/forwardSearchModel.ts) | 메뉴 | `build-100` | 모든 순서에서 미노별 수량이 같은 공급만 끝까지 사용한다. `P7`, `[IOSZ]!`를 허용하고 `P6`, `P5`를 거부한다. 스핀, B2B 유지, 누적 삭제 줄 무제한·정확히 N·N 이상을 선택한다. 입력란 줄 수는 편집 영역만 바꾼다. |
| [spin-structure](../../packages/clearra-ui/src/lib/workspace/spinStructureModel.ts) | 링크 | `spin-structure search`, `cover`, `guaranteed` | 4~24줄, 순서 없는 재고, 채울 구간, 최대 배치 수, 규칙, 스핀과 삭제 줄, 부분집합 최소·미노 수 최소. 커버·보장에는 패턴 한도, 보장에는 마지막 미노와 의존성 보고서가 있다. |

데미지·스핀 탐색·REN은 여러 큐가 가능할 때 큐별 대표 해법을 기본으로 선택하며 해제할 수 있다. 구축 100%는 전체 공급을 대상으로 한 구축을 확인하므로 이 옵션을 보내지 않는다.

| 도구와 입력 코드 | 웹 | CLI 명령 | 선택 가능한 입력과 결과 |
| --- | --- | --- | --- |
| [sequence](../../packages/clearra-ui/src/lib/workspace/operationDocumentCommandModel.ts) | 링크 | `utility sequence` | CTK3·Fumen 순서 재생과 검증, 규칙과 킥 개별 선택, 1~900초 한도. |
| [sequence-dependencies](../../packages/clearra-ui/src/lib/workspace/operationDocumentCommandModel.ts) | 링크 | `utility sequence-dependencies` | 같은 입력으로 가능한 순서와 필수 선후관계를 확인한다. |
| [parity](../../packages/clearra-ui/src/lib/workspace/documentUtilityModel.ts) | 링크 | `utility parity` | CTK3·Fumen 패리티 분석. |
| [fumen](../../packages/clearra-ui/src/lib/workspace/documentUtilityModel.ts) | 링크 | `utility fumen` 하위 10종 | `roundtrip`, `combine`, `split`, `get-page`, `page-shift`, `clean-comments`, `preserve-comments`, `to-gray`, `mirror`, `text-to-fumen`. 기능별 도면 목록, 페이지, 이동량, 주석. |
| [render](../../packages/clearra-ui/src/lib/workspace/documentUtilityModel.ts) | 링크 | `utility render` | CTK3·Fumen 한 페이지 PNG 또는 전체 GIF. |
| [to-gray](../../packages/clearra-ui/src/lib/workspace/documentUtilityModel.ts) | 링크 | `utility to-gray` | CTK3·Fumen 회색화. |
| [mirror](../../packages/clearra-ui/src/lib/workspace/documentUtilityModel.ts) | 링크 | `utility mirror` | CTK3·Fumen 좌우 반전. |
| [ctk](../../packages/clearra-ui/src/lib/workspace/CtkDrawerWorkspace.svelte) | 메뉴 | 웹 그림 생성에 `utility render` 사용 | 페이지·색상·주석, lock·colorize·rise·quiz, CTK3·Fumen 복사와 저장. 데스크톱 그림 생성은 별도 도구로 연다. |
| [player](../../packages/clearra-ui/src/lib/workspace/player/playerFinderModel.ts) | 메뉴 | PC·셋업 명령 재사용 | 조작키, 중력·잠금, DAS·ARR·SDF, 가방·쓰레기 줄·점수 설정은 로컬 플레이에 적용한다. PC 찾기는 현재 필드·홀드와 가방 정보로 최대 6줄을 계산한다. 관측 큐가 있으면 앞 7개를 선택할 수 있다. 빈 필드와 빈 홀드이면 셋업을 열 수 있다. |

## CLI와 Chromium의 실행 차이

| 경계 | 네이티브 | Chromium |
| --- | --- | --- |
| 인자 | [배포 CLI](../../crates/clearra-cli/src/assemble/app_request_assembler.rs)와 [데스크톱](../../crates/clearra-gui-host/src/desktop_host/desktop_request_bridge.rs)은 `parse_gui_tokens`를 호출한다. | [같은 인자 배열](../../packages/clearra-ui/src/lib/workspace/cliCommandModel.ts)을 인용 처리한 문자열로 바꿔 [WASM](../../crates/clearra-wasm/src/wasm_command_runtime.rs)의 `parse_web_with_worker_limit`로 전달한다. |
| 정책 | CLI는 기본적으로 후보 집합 다이제스트를 만든다. `CLEARRA_SKIP_CANDIDATE_DIGEST=1`이면 생략한다. 데스크톱은 생략한다. | 후보 집합 다이제스트를 생략한다. 웹 워커 한도와 명령 문자열 검사를 적용한다. |
| 계산 | 같은 프로세스의 네이티브 스레드가 메모리를 공유할 수 있다. | [웹 작업 실행기](../../apps/clearra-web/src/workers/ClearraProductJobRunner.ts)가 준비된 워커와 작업 종류에 따라 분산 또는 직렬로 실행한다. 분리된 WASM 인스턴스 간에는 작업과 결과를 전달해야 한다. |
| 결과 | [CLI 문서 처리](../../crates/clearra-cli/src/typed_document_utility_cli.rs)는 파일 경로를 처리하고 렌더링에는 `--output`을 요구한다. | 페이지 조회와 파일 저장은 GUI가 맡는다. 워커에는 문서 내용이 전달된다. |

두 입력은 [공통 Rust 파서](../../crates/clearra-cli-command/src/web_command_parser.rs)와 [허용 옵션 검사](../../crates/clearra-cli-command/src/web_command_parser/gui_scope.rs)를 거쳐 [AppRequest](../../crates/clearra-cli-command/src/web_command_request.rs)를 만든다. Tauri의 [네이티브 링크 설정](../../apps/clearra-desktop/src-tauri/build.rs)은 CLI 제품 라이브러리를 재사용할 수 있다. 웹 배포는 브라우저에서 실행할 수 있는 WASM 산출물이 필요하다.

[Chromium 분산 준비 코드](../../crates/clearra-wasm/src/distributed_runtime.rs)의 분기별 검토 결과는 다음과 같다.

- PC·재생·시나리오·실패 큐, 구축 확률, 마스크 기반 Build 커버는 워커 수와 비용 조건을 검사한다. 앞 7개 관측 정책은 확장 PC·타일링 생산자가 지원하지 않는 경우 직렬로 처리한다. 구축 확률의 입력 수 계산은 분산 후보를 사용할 수 있다. 지정 배치의 `finesse_score` 직접 평가는 직렬 경로를 쓴다.
- PC 점수 3종은 분산 세션의 워커 예산과 생산·검증 작업 하나의 워커 수를 구분한다. [세션 준비](../../crates/clearra-wasm/src/wasm_command_runtime.rs)에서 전체 예산을 보관하고 개별 워커에는 단일 스레드 요청을 전달한다.
- 셋업 탐색, 경계 리커버리, 스핀 구조와 정방향 탐색에는 전용 작업 분할이 있다. 구축 100%는 데미지 탐색의 보장 조건으로 전달된다.
- 셋업 점수, 제공된 해법을 평가하는 `build evaluate`, 문서 유틸리티는 위 분산 대상에 들어가지 않는다. 화면의 워커 설정만으로 병렬 실행 여부를 판정할 수 없다.

## 확인 범위

[명령 생성 검사](../../packages/clearra-ui/test/commandInventory.test.mjs)의 기본 입력은 52건이다. 조건부 옵션을 포함하면 **46개 명령 경로에 408건, 중복을 제외한 인자 배열 387개**다. 여러 화면이 같은 명령을 만들거나 비활성 옵션을 제거하면서 일부가 일치한다. 복수 큐의 대표 해법 전환, 구축 100%의 전체 프로세서 선택, 플레이어의 패턴 수 한도를 포함한다. PC와 리커버리의 필수 해법 원본 식별값 전달은 별도 고정 입력으로 검사한다.

[호스트 대조 검사](../../crates/clearra-gui-host/src/desktop_host/desktop_request_bridge/command_inventory_tests.rs)는 하드웨어 한도·언어·다이제스트를 맞춰 동일한 요청으로 변환되는지 확인한다. 명령 생성과 요청 일치만으로 실제 탐색 완주, 모든 조합의 결과 일치, 워커 가동률이나 실행 시간은 입증되지 않는다. 속도를 비교할 때는 동일 입력과 워커 예산에서 탐색, 결과 병합, 첫 표시와 전체 완료를 각각 구분한다.
