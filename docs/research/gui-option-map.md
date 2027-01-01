# GUI에서 선택한 옵션이 계산 요청으로 전달되는 과정

[화면별 명령과 CLI·Chromium 실행 경로 대조](gui-cli-products-2027-01-01.md)

[웹 진입점](../../apps/clearra-web/src/routes/+page.svelte)은 메뉴에 PC, Setup, 구축 확률, 복구, 데미지, 스핀 탐색, 구축 100%, CTK, 플레이어를 표시한다. [데스크톱 메뉴](../../packages/clearra-ui/src/lib/workspace/ProductModeTabs.svelte)와 [공통 도구 라우터](../../packages/clearra-ui/src/lib/workspace/WorkspaceToolRouter.svelte)는 20개 도구를 다룬다. 웹의 직접 링크도 공통 도구 목록에서 검사한다. 한 화면의 결과 종류나 도면 변환을 바꾸면 같은 화면에서 여러 명령을 호출할 수 있다.

```mermaid
flowchart TD
  Menu["메뉴 또는 도구 링크"] --> View["선택한 도구의 입력 폼"]
  Embedded["독립 PC 화면과 플레이어 찾기"] --> View
  View --> Valid{"입력과 옵션 조합이 유효한가"}
  Valid -->|오류| Stop["실행 비활성화 또는 입력 오류 표시"]
  Valid -->|통과| Args["활성 옵션으로 공통 인자 배열 생성"]
  Args -->|웹| Web["값을 인용한 명령 문자열과 워커 정보"]
  Args -->|데스크톱| Local["인자 배열과 언어"]
  Web --> Wasm["브라우저 워커와 WASM"]
  Local --> Native["데스크톱 요청 검사"]
  Wasm --> Parser["공통 Rust 명령 파서"]
  Native --> Parser
  Parser --> Request["AppRequest"]
  Request --> Result["계산 후 결과 종류에 맞는 화면과 페이지"]
```

웹과 데스크톱은 [같은 인자 배열](../../packages/clearra-ui/src/lib/workspace/cliCommandModel.ts)을 사용한다. [Rust 파서](../../crates/clearra-cli-command/src/web_command_parser.rs)는 호스트별로 허용한 명령과 입력 범위를 확인한다. 아래 표의 꺼짐은 옵션이 가진 기본 의미 또는 해당 선택에서 생략되는 값을 가리킨다. 화면에서 다른 모드로 바꿀 때 유지하는 편집값과 현재 계산에 보내는 값을 구분한다.

## 공통 입력과 작업자

| 선택 | 켜거나 지정한 경우 | 끄거나 비운 경우 |
| --- | --- | --- |
| 공급 | 고정 순서는 `--queue`, 순열·대안은 `--patterns`로 전달한다. | PC와 구축 확률은 기본 7가방 공급을 사용한다. Build 도구는 명시적 공급이 필요하다. |
| 홀드 | 일반 PC와 구축 확률의 초기 홀드는 비어 있다. 플레이어의 PC 찾기는 현재 슬롯을 전달하고 Build 도구는 초기 조각을 직접 선택한다. | `--no-hold`로 고정한다. 비활성 슬롯의 조각을 전달하지 않는다. |
| 규칙 | 기본 선택지는 SRS+, SRS, SRS-X, Jstris 180이다. Setup, Setup 점수, 스핀 구조, 연산 문서에는 No kick도 있다. | 기하 타일링은 이동 규칙을 생략한다. |
| 스핀 | T-Spins, All-Spin, All-Mini 및 각 Plus 변형을 선택할 수 있다. | 필요 없는 모드에서는 생략한다. PC 고정 큐 최고점은 T-Spins로 고정한다. |
| 점수 | TETR.IO, Guideline, Jstris Ultra 중 해당 모드에서 허용하는 프로필과 초기 B2B를 보낸다. | 일반 해법의 B2B 유지는 별도 조건이다. 점수 프로필과 초기 B2B를 보내지 않는다. |
| 모든 논리 프로세서 | 호스트가 보고한 논리 코어 수를 사용한다. 실행 요청에 전체 사용 의사를 함께 보낸다. | 기본값은 논리 코어 하나를 예약하고 최소 한 작업자를 사용한다. |
| 수동 작업자 수 | Build, Setup 점수, 스핀 구조에서 직접 조정하면 준비 작업과 실행 요청을 같은 수로 갱신한다. | 전체 사용 중에는 수동 입력을 잠근다. 전체 사용을 해제하면 자동 기본값을 다시 적용한다. |

[작업자 수 결정](../../packages/clearra-ui/src/lib/wasm/hostCapabilitySnapshot.ts)과 [실행 인자](../../packages/clearra-ui/src/lib/workspace/searchExecutionModel.ts)를 공유한다. PC와 Build 등은 CPU를 사용한다. 준비가 끝난 워커부터 사용하도록 명령에 동기식 예열을 추가하지 않는다. Setup 점수와 스핀 구조는 우선 루트 WASM을 준비한다. 수량이 작거나 단일 항목을 조회하는 요청은 워커 수와 실제 병렬 작업 수가 달라질 수 있다.

## PC

```mermaid
flowchart TD
  Input["보드, 목표 줄, 큐, 홀드"] --> Preset{"빈 보드와 빈 홀드이며 홀드 허용인가"}
  Preset -->|예| Opening["오프닝 기본값 또는 고정 큐 최고점 전용 시나리오"]
  Preset -->|아니요| Scenario["초기 완성 줄 정리 후 보드와 필요 조각 수 지정"]
  Opening --> Mode{"결과 종류"}
  Scenario --> Mode
  Mode -->|타일링| Tiles["pc tiling"]
  Mode -->|재생| Paths["pc path"]
  Mode -->|전체 또는 실패| Search["pc 또는 pc failed-queue"]
  Mode -->|최소| Pins{"필수 해법을 선택했는가"}
  Pins -->|예| Pinned["pc pinned-minimals"]
  Pins -->|아니요| Min["pc minimals"]
  Mode -->|점수| Score{"점수 집계 방식"}
  Score -->|필드별 평균| Avg["pc score"]
  Score -->|고정 큐 최고점| Best["pc score-finder"]
  Score -->|패턴별 최고점 최소 집합| Cover["pc score-minimals"]
```

[PC 입력 모델](../../packages/clearra-ui/src/lib/workspace/solverWorkspaceModel.ts)은 목표 높이 1~24줄을 지원한다. 초기 완성 줄을 지울 때도 목표 높이를 유지한다. 빈 보드라도 고정 큐 최고점은 명시적 시나리오를 사용한다.

| 선택한 결과 | 관측 범위 | B2B 유지와 스핀 | 해법별 확률 | 점수 입력 |
| --- | --- | --- | --- | --- |
| 전체 해법 | 전체 큐 또는 앞 7개 | 유지 시 스핀 프로필 적용 | 켜기·끄기 | 생략 |
| 타일링 | 전체 큐 | 생략 | 생략 | 생략 |
| 전체 경로 | 전체 큐 | 생략 | 생략 | 생략 |
| 최소 해법 | 전체 큐 | 유지 시 스핀 프로필 적용 | 켜기·끄기 | 생략 |
| 필드별 평균 | 전체 큐 | 스핀 프로필 적용 | 생략 | 세 점수 프로필, 초기 B2B 0~65535 |
| 고정 큐 최고점 | 고정 순서 필요 | T-Spins | 생략 | Jstris Ultra, 초기 B2B 0 또는 1 |
| 최고점 최소 집합 | 전체 큐 | 스핀 프로필 적용 | 생략 | 세 점수 프로필, 초기 B2B 0~65535 |
| 실패 큐 | 전체 큐 | 7~24줄은 B2B 유지 시 스핀 프로필 적용 | 생략 | 생략 |

실패 큐는 전체 패턴에서 성공한 큐를 제외하는 계산이다. 앞 7개 관측은 지원하지 않는다. 1~6줄은 B2B 유지·스핀 설정도 비활성화한다. 7~24줄은 확장 엔진이 B2B를 적용한 후보별 성공 목록을 제공한다. 다른 모드에서 설정한 값도 계산 요청에 반영하지 않는다. 최고점 최소 집합은 모든 대상 패턴에 해법이 있어야 한다. 검사 입력의 한 줄 빈칸을 I로만 채울 수 있을 때는 `[IT]` 패턴에 초기 홀드 I를 지정한다.

일반 PC 화면에서 앞 7개 선택은 전체 해법에서만 활성화한다. 최소 해법이나 최고점 최소 집합으로 전환하면 실행 요청의 관측 범위는 전체 큐로 돌아간다. [필수 해법 선택](../../packages/clearra-ui/src/lib/workspace/SolverWorkspace.svelte)은 전체 큐로 구한 전체 해법의 계산이 완료되고 결과가 잘리지 않았을 때 활성화된다. 도면과 원본 집합의 식별값을 함께 전달한다. [독립 PC 화면](../../packages/clearra-ui/src/lib/workspace/PcSolverStandalone.svelte)도 [공통 선택기](../../packages/clearra-ui/src/lib/workspace/mandatorySolutionSelection.ts)를 사용한다. 원본과 다른 집합의 해법이 섞이면 선택을 거부한다.

## 구축 확률과 Build 도구

```mermaid
flowchart TD
  Form["구축 확률 입력"] --> Mode{"결과 종류"}
  Mode -->|전체| Agg{"집계"}
  Agg -->|타일링| Tile["기하 배치"]
  Agg -->|구축 가능성 또는 스핀| Legal["이동 규칙, 스핀과 B2B 조건"]
  Legal --> Finesse{"입력 비용 계산"}
  Finesse -->|켬| Costs["전체 큐, 앞 7개 또는 둘 다"]
  Finesse -->|끔| NoCost["해법과 선택한 확률만 계산"]
  Mode -->|재생 또는 실패 큐| Paths["전체 재생 또는 실패 큐 표시 수"]
  Mode -->|세 점수 결과| Score["스핀 프로필, 점수 프로필, 초기 B2B"]
  Mode -->|최소 해법| Mask["마스크 기반 최소 집합 입력"]
  Direct["Build 도구의 마스크 입력"] --> Mask
  Mask --> Pins{"필수 도면이 있는가"}
  Pins -->|예| Pin["build pinned-minimals"]
  Pins -->|아니요| Cover["build cover"]
```

[구축 확률 모델](../../packages/clearra-ui/src/lib/workspace/buildProbabilityModel.ts)은 기존 셀과 새로 채울 셀을 분리한다. 명시적인 공급 수는 목표에 필요한 조각 수 이상이고 입력 큐 길이 이하여야 한다. 자동 공급을 쓰는 최소 해법은 목표 조각 수에 빈 홀드가 필요로 하는 추가 한 조각을 반영해 유한한 7가방 패턴을 만든다.

| 결과나 옵션 | 계산에 전달하는 내용 |
| --- | --- |
| 전체 해법 | `all-solutions`와 집계 하나를 전달한다. 타일링은 이동·스핀·B2B·해법별 확률·입력 비용을 생략한다. |
| 구축 가능성 또는 스핀 | B2B 유지와 해법별 확률은 각각 켜거나 끌 수 있다. 스핀 집계 또는 B2B 유지 시 스핀 프로필을 보낸다. |
| 입력 비용 | 켜면 입력 수와 관측 범위를 함께 보낸다. 끄면 두 인자를 생략한다. 이 관측 범위는 기본 구축 확률의 전체 큐 기준과 독립적이다. |
| 전체 재생 | `complete-replay-paths`로 모든 경로를 요청한다. |
| 점수 | `field-average-score`, `fixed-queue-maximum-score`, `highest-score-minimum-set`은 세 점수 프로필과 여섯 스핀 프로필을 공통으로 사용한다. 고정 큐 최고점은 순서가 확정된 입력이 필요하다. |
| 실패 큐 | `failed-queues`에 1~1000의 표시 한도를 전달한다. |
| 최소 해법 | [Build 공통 입력](../../packages/clearra-ui/src/lib/workspace/buildV2Model.ts)으로 전체 큐와 최소 집합 목적을 전달한다. 필수 도면을 선택하면 원본 해법 집합의 식별값도 확인한다. |
| 좌우 반사 | 최소 집합 이외에는 [기존 셀과 초기 홀드가 대칭이고 공급도 반전으로 닫혀 있을 때](../../crates/clearra-cli-command/src/web_build_probability_input.rs) 반사를 포함한다. 마스크 기반 Build 최소 집합은 반사를 포함하지 않는다. |

[구축 확률의 필수 해법 선택](../../packages/clearra-ui/src/lib/workspace/BuildProbabilityWorkspace.svelte)은 전체 해법의 구축 가능성 집계가 완료되고 결과가 잘리지 않았으며 B2B 유지와 입력 비용 계산이 꺼져 있을 때 활성화된다. 재생과 점수는 기존 셀과 목표 셀이 모두 아래 6줄에 들어와야 한다. 그 위의 빈 표시 영역은 허용한다. Build 도구의 명시적 입력은 전체 큐 또는 앞 7개, 고정 큐 또는 패턴, 홀드 허용 여부와 초기 조각을 선택한다.

| 입력 | Build 하위 명령 | 선택 가능한 목적 |
| --- | --- | --- |
| 기존·목표 마스크 | `cover`, `pinned-minimals` | 최소 집합 또는 최대 확률 최소 집합 |
| 제공된 해법 | `evaluate cover`, `evaluate b2b-cover` | 전체, 후자는 B2B 유지 |
| 제공된 해법 | `evaluate minimals` | 최소 집합, 필수 도면 선택 가능 |
| 제공된 해법 | `evaluate score` | 최고점 커버, 점수 프로필과 초기 B2B |
| 제공된 해법 | `evaluate cover-percent` | 중복 제거 |

목표 마스크와 제공된 해법은 원본 집합이 다르므로 기능을 바꿀 때 기존 필수 도면을 해제한다. 작업자 수 변경은 선택을 유지한다.

## Setup과 복구

```mermaid
flowchart TD
  Setup["Setup"] --> Source{"입력"}
  Source -->|가방 잔여| Prefix{"관측 큐 지정"}
  Prefix -->|켬| QB["고정 접두사 또는 패턴"]
  Prefix -->|끔| Bag["남은 조각 집합"]
  QB --> Priority{"후보 우선순위"}
  Bag --> Priority
  Priority -->|통합| Joint["setup joint"]
  Priority -->|PC| Pc["setup pc"]
  Priority -->|구축| Build["setup build"]
  Source -->|제공 도면| Score["setup score"]
  Joint --> Detail{"결과에서 경로 열기"}
  Pc --> Detail
  Build --> Detail
  Detail -->|예| Replay["setup-finder와 결과 및 조건 식별값"]
  Detail -->|아니요| List["후보 목록 유지"]
```

| 화면 | 켜거나 지정한 경우 | 끄거나 비운 경우 |
| --- | --- | --- |
| [Setup](../../packages/clearra-ui/src/lib/workspace/setupFinderModel.ts) | 관측 큐를 추가하고 잔여와 합산해 최대 11조각으로 검증한다. 다음 주기 잔여를 지정하면 해당 주기의 길이와 중복을 검증한다. | 잔여와 기본 가방을 사용한다. |
| Setup 우선순위 | 통합·PC·구축, 길게·짧게, 최대 1~10조각, 전체 큐·앞 7개를 선택한다. | 길이 자동이면 선호 인자를 생략한다. 주기 이후 차용은 7주기에서만 가능하며 주기를 바꾸면 해제한다. |
| [Setup 점수](../../packages/clearra-ui/src/lib/workspace/setupScoreModel.ts) | CTK3·Fumen, 셋업 공급과 후속 공급 각각 고정 순서·패턴, 홀드, 규칙, 점수 프로필, 초기 B2B, 목표 1~6줄을 전달한다. | 패턴 수 한도 0은 무제한이다. |
| [복구](../../packages/clearra-ui/src/lib/workspace/recoveryBuildModel.ts) | 시작·중간·결과 마스크와 각 단계의 공급, 홀드, 조각 교환, B2B 유지, 규칙, 스핀 프로필을 보낸다. 중간 단계를 추가하면 단계별 목표·공급 쌍으로 바뀐다. | 중간 단계가 하나이면 결과 마스크를 중간 완성 줄 제거 후 좌표로 변환한다. 조기 배치 자동값은 엔진이 결정한다. |
| 복구 결과 | 최소 해법을 켜면 전체 해법과 함께 요청한다. 필수 해법은 원본 식별값과 선택 키를 보낸다. | 해법별 확률 표시와 결과만 복사는 계산 결과를 재사용한다. 미리보기는 PNG로 표시한다. |

## 전방 탐색과 구조 탐색

| 명령 | 입력과 분기 |
| --- | --- |
| `damage` | 고정 큐·패턴, 홀드, 규칙, 스핀 프로필, B2B 유지, 초기 콤보·B2B를 사용한다. 최댓값이면 하한을 생략하고 이상 조건이면 최소 데미지를 추가한다. |
| `ren` | 고정 큐·패턴과 홀드 및 회전 규칙을 적용한다. 엔진이 사용하지 않는 스핀 선택을 화면에서 제거했다. |
| `spin-finder` | 큐·패턴, 홀드, 규칙, B2B 유지와 스핀 프로필을 사용한다. T 전용이면 전체 분류로 고정한다. 그 외에는 전체·T·비T를 선택한다. |
| `build-100` | 모든 순서에서 미노별 수량이 같은 공급을 끝까지 소모한다. 삭제 줄은 전체 배치의 누적값이다. 제한 없음은 옵션을 생략하고 정확히 0줄은 `--lines 0`, 2줄 이상은 `--lines 2+`로 보낸다. 삭제가 가능한 총 줄 수에 따라 4줄을 넘는 선택지도 표시한다. B2B 보존은 각 삭제 시점마다 독립적으로 검사한다. |
| `spin-structure search` | 4~24줄 보드, 순서 없는 조각 재고, 채우는 줄 구간, 최대 배치 수, 규칙과 스핀, 부분집합 최소 또는 최소 조각 수를 사용한다. |
| `spin-structure cover` | 구조 입력에 최소 집합 목적과 최대 패턴 수를 추가한다. |
| `spin-structure guaranteed` | 구조 입력에 재고에 있는 마지막 조각과 최대 패턴 수를 추가한다. 의존성 보고서 켜기·끄기를 명시한다. T 전용 프로필은 마지막 조각도 T여야 한다. |

[스핀 탐색](../../packages/clearra-ui/src/lib/workspace/forwardSearchModel.ts)과 [스핀 구조](../../packages/clearra-ui/src/lib/workspace/spinStructureModel.ts)의 줄 필터는 제한 없음, 정확히 0~4줄, 1~4줄 이상을 지원한다. 데미지, 스핀 탐색, REN의 복수 큐 입력에는 큐별 대표 해법 선택이 있고 기본값은 켬이다. 구축 100%는 이 선택을 제공하지 않는다.

## 연산 문서, 편집기와 플레이어

| 화면 | 사용자 선택과 동작 |
| --- | --- |
| [연산 순서·의존성](../../packages/clearra-ui/src/lib/workspace/operationDocumentCommandModel.ts) | `utility sequence`는 순서를 재생·검증하고 `utility sequence-dependencies`는 가능한 순서와 필수 선후관계를 분석한다. 회전 규칙과 킥은 독립 선택이고 시간 한도는 1~900초다. |
| [문서 도구](../../packages/clearra-ui/src/lib/workspace/documentUtilityModel.ts) | `parity`, `to-gray`, `mirror`, `render`는 CTK3와 Fumen을 구분한다. PNG는 1부터 시작하는 페이지 번호를 전달하고 GIF는 전체 문서를 사용한다. |
| Fumen 변환 | `roundtrip`, `combine`, `split`, `get-page`, `page-shift`, `clean-comments`, `preserve-comments`, `to-gray`, `mirror`, `text-to-fumen`을 지원한다. 병합은 여러 도면, 페이지 선택과 이동은 번호와 이동량, 텍스트 변환은 주석 목록을 사용한다. |
| [CTK 편집기](../../packages/clearra-ui/src/lib/workspace/CtkDrawerWorkspace.svelte) | 페이지 편집, 색상, lock·colorize·rise·quiz, 주석, CTK3·Fumen 복사와 저장은 문서 처리다. 웹에서는 그림 생성 시 같은 `utility render` 입력을 만든다. 데스크톱은 별도 그림 생성 화면을 쓴다. |
| [플레이어 찾기](../../packages/clearra-ui/src/lib/workspace/player/playerFinderModel.ts) | PC는 현재 필드, 홀드, 가방 경계를 사용한다. 큐 기반 모드에서 앞 7개만 보기와 전체 관측을 선택하고, 미상 큐 모드는 남은 가방 패턴을 만든다. 빈 필드와 빈 홀드에서 Setup을 열 수 있다. 플레이어 전용 PC 목표는 최대 6줄이다. 일반 조작·입력 설정은 로컬 플레이어에만 적용된다. |

네이티브 CLI의 [공통 옵션 파서](../../crates/clearra-cli/src/args/cli_parser.rs)는 문서 도구 이름 뒤의 `--format ctk3`와 `--format fumen`을 GUI와 같은 입력 형식으로 해석한다. [문서 입력 처리](../../crates/clearra-cli/src/typed_document_utility_cli.rs)는 도면이나 파일의 접두사와 지정 형식이 일치하는지 검사한다. 형식을 생략하면 접두사로 판별한다. 앞에 둔 `--format json`은 출력에만 적용한다. 네이티브에서 PNG·GIF 파일을 만들 때는 `--output`으로 저장 경로를 지정한다.

Fumen의 `preserve-comments`는 [공통 변환기](../../crates/clearra-fumen/src/transform/actual_fumen_document.rs)의 `roundtrip`을 호출한다. Fumen 메뉴와 일반 문서 메뉴의 회색화·좌우 반전도 같은 변환 함수를 쓴다. 각 메뉴의 결과 종류와 저장 파일 이름을 유지하려고 명령은 구분한다. Fumen 입력 검사는 변환 종류, 도면 목록, 주석, 페이지 번호와 이동량이 바뀔 때마다 다시 실행한다.

PC와 구축 확률은 [같은 해법 내보내기 코드](../../packages/clearra-ui/src/lib/workspace/solutionPageSource.ts)를 사용한다. 페이지 조회를 지원하면 해당 결과의 식별값에 고정한 조회 함수를 갤러리와 복사에 공유한다. 전체 결과가 이미 있으면 그 목록에서 읽고, 새 결과로 바뀌면 이전 결과의 페이지 읽기를 중단한다. [도면 주석](../../packages/clearra-ui/src/lib/workspace/solutionComments.ts)은 해법별 확률과 평균 점수, 입력 비용을 계산 결과에 있는 항목만 표시한다.

## 검증 범위

[명령 생성 테스트](../../packages/clearra-ui/test/commandInventory.test.mjs)는 `--emit-argv`로 기본 입력을, `--emit-options`로 조건부 옵션을 포함한 전체 검사용 입력을 생성한다. 기본 52건, 옵션 포함 408건이며 고유한 인자 배열 387개가 46개 명령 경로를 다룬다. 여러 화면의 선택이 같은 명령으로 정규화될 수 있다. [Rust 호스트 대조 테스트](../../crates/clearra-gui-host/src/desktop_host/desktop_request_bridge/command_inventory_tests.rs)는 같은 입력에서 두 호스트의 계산 요청이 일치하는지 검사한다.

점수 프로필 3종과 스핀 6종은 구축 확률의 세 점수 결과별로 모든 조합을 확인한다. 연산 순서와 의존성은 각각 규칙 5종과 킥 5종의 조합을 확인한다. 그 외의 선택지는 관련 모드에서 켜짐·꺼짐과 대표 조합을 검사한다. 모든 보드·입력 길이·옵션의 데카르트곱, 실제 화면 클릭 및 탐색 완주는 별도의 검증 범위다.
