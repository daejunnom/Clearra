# GUI 검색 옵션에 따른 의존성 계산과 결과 검증

2026-12-25 · [GUI 입력별 옵션 지도](gui-option-map.md) · [회전별 의존성의 기초](buildup-pose-evidence-2026-12-25.md)

[앱 실행 서비스](../../crates/clearra-app/src/app_services.rs)의 기본 Rust CPU 경로를 추적했다. 한 요청에서 **가능한 큐를 찾는 단계**와 **그 큐로 얻는 점수나 입력 비용을 계산하는 단계**를 나눠 읽어야 한다. 같은 칸을 채우는 두 회전도 마지막 킥과 스핀 판정이 달라질 수 있다.

## 1. PC와 Build가 후보 하나를 검증하는 방법

[PC](../../crates/clearra-app/src/commands/pc_app_command.rs)는 줄 삭제 뒤 빈 보드를, [구축 확률](../../crates/clearra-app/src/commands/build_probability_app_command.rs)은 줄 삭제 뒤 지정 보드를 요구한다. [Build 도구](../../crates/clearra-app/src/build_solution_probability_result/build_v2_facade.rs)의 마스크·도면·제공된 해법은 입력별 후보와 집계 조건을 정한 뒤 공통 구축 확률 실행기를 호출한다. 제공된 해법의 식별값과 필수 선택은 해당 원본 집합에서만 유효하다.

```mermaid
flowchart TD
  A["PC 또는 Build 후보"] --> B{"타일링만 요청"}
  B -->|켬| C["기하 배치만 집계"]
  B -->|끔| D{"확장 필드"}
  D -->|예| E["여러 워드로 배치와 삭제 행 추적"]
  D -->|아니요| F{"순서 집합을 공유할 수 있음"}
  F -->|예| G["배치 의존성과 합법 순서 계산"]
  F -->|아니요| H{"첫 경로 단축 조건 충족"}
  H -->|예| I["공급 순서에 맞춰 첫 경로 탐색"]
  H -->|아니요| J["부분집합별 합법 회전 계산"]
  E --> K["종료 보드와 요청 조건 검증"]
  J --> K
  K --> L["큐와 홀드 결합"]
  G --> L
  L --> M{"앞 7개만 관측"}
  M -->|켬| N["같은 관측에서 가능한 행동 결정"]
  M -->|끔| O["원본 큐별 성공과 횟수 집계"]
  N --> O
```

[후보 분기](../../crates/clearra-core-executor/src/backend/wasm_cpu/buildup.rs)의 `verify_candidate_for_completion_mode`와 [배치 의존성 검사](../../crates/clearra-core-executor/src/backend/wasm_cpu/buildup/placement_dependency.rs)는 다음 순서로 판정한다.

1. 폭 10, 계산 높이 1~6, 1~15수이고 피네스를 요구하지 않을 때 순서 공유 가능성을 검사한다. [PC 전용 조건](../../crates/clearra-problem/src/search_problem.rs)의 `pc_placement_dependency_eligible`은 전체 큐 관측, 고유 해, 점수·실행 제약 없음, 자원 한도와 공급 형식 등도 확인한다. 이전의 의존성 사전 계산 플래그를 꺼도 이 조건은 적용된다. 공급을 일찍 대조하거나 성공 판정만으로 종료하려면 별도 증명이 필요하다.
2. 더 넓은 PC·Build 요청에서도 고유 해, 원본 큐 집합 확보, 명시적 메모리 상한 없음, 내부 PC 확률 계산의 실행 제약 필터 제외 등의 조건을 만족하면 **목표 보드로 끝나는 전체 순서**를 공유한다. 피네스가 꺼진 고유 해 요청에서 첫 성공만 필요하고 큐 색인이 있으면 이 전체 순서 생성을 건너뛸 수 있다. 첫 경로는 최소 커버의 전체 성공 집합을 증명하지 않는다.
3. 나머지 소형 후보는 [회전별 의존성](../../crates/clearra-core-executor/src/backend/wasm_cpu/buildup/pose_dependencies.rs)을 사용한다. 첫 경로 탐색도 같은 충돌·접지·직하강 판정을 사용하고 직하강이 막히면 실제 이동을 검사한다. [확장 필드](../../crates/clearra-core-executor/src/backend/wasm_cpu/extended_buildup.rs)는 7~24행, 최대 60수의 희소 상태와 구체적인 간선을 유지한다. 아래 6행에만 점유가 있는 일반 Build는 [빈 상단 행을 줄인 높이](../../crates/clearra-problem/src/query/build_probability_query.rs)를 기준으로 판단한다. 스폰 높이를 보존하는 입력 비용 평가에는 이 축소를 적용하지 않는다.

| 선택 | 켠 경우 | 끈 경우 |
| --- | --- | --- |
| 해법별 확률 | 해법마다 원본 큐 번호와 가중치를 유지한다. 최소 집합도 해법별 성공 행이 필요하다. | 결과에 필요한 합집합과 대표 정보만 유지할 수 있다. |
| 앞 7개 관측 | 같은 관측 이력에서 선택할 행동을 평가한다. 회전 수와 스폰 제약을 요구하지 않는 고유 해는 메모리 상한이 없을 때 동일한 순서 집합과 큐 색인의 성공 비트를 재사용할 수 있다. | 전체 큐를 아는 상태에서 판정한다. 표준 가방은 지원되는 경우 기호식으로, 일반 공급은 위치별 비트로 계산한다. |
| 모든 변형 집계 | `CountAll`은 합법 회전 수와 홀드 분기별 경우의 수를 곱해 더한다. | 고유 해의 같은 성공 큐는 한 번만 센다. 전체 재생을 요청하면 경로도 구체화한다. |
| 실패 큐 | 원본 큐에서 성공 집합을 뺀다. PC는 [소형](../../crates/clearra-core-executor/src/backend/wasm_cpu/compact_pc_failed_queue.rs)·[확장](../../crates/clearra-core-executor/src/backend/wasm_cpu/extended_pc_failed_queue.rs) 세션을 구분한다. | 실패 목록을 만들지 않는다. |
| 좌우 반사 | Build의 기존 셀이 좌우 대칭일 때만 반사된 목표를 함께 처리한다. | 원래 목표만 처리한다. |

**실패 큐와 관측 설정.** 소형 PC의 실패 큐는 전체 관측과 B2B 유지 해제를 요구한다. 앞 7개 관측에서는 같은 정보만 보는 플레이어의 행동을 먼저 정하므로 해법별 성공 집합의 단순 합집합과 달라질 수 있다. [최종 집계](../../crates/clearra-core-executor/src/backend/wasm_cpu/result.rs)는 이 경우 개별 성공 행의 완전성을 보증하지 않는다. [확장 PC](../../crates/clearra-core-executor/src/backend/wasm_cpu/extended_pc_search.rs)도 실패 큐에서 앞 7개 관측을 허용하지 않는다.

## 2. 점수·스핀·B2B·입력 비용

[제품 명령 파서](../../crates/clearra-cli-command/src/web_command_parser.rs)는 필드 평균에 `pc score`, 고정 큐 최고점에 `pc score-finder`, 최고점 최소 집합에 `pc score-minimals`를 사용한다. [네이티브 CLI](../../crates/clearra-cli/src/args/cli_command_parser.rs)에서 `pc --score`를 입력하면 표준 명령을 안내하고 계산 전에 거절한다.

```mermaid
flowchart TD
  A["회전별 배치와 삭제 전 보드"] --> B{"스핀 증거가 필요함"}
  B -->|예| C["선행 자세와 첫 성공 킥 및 코너 판정"]
  B -->|아니요| D["줄 삭제와 완전 소거 판정"]
  C --> D
  D --> E{"B2B 유지 조건"}
  E -->|켬| F["허용 간선과 성공 가능한 후속 경로 선별"]
  E -->|끔| G{"요청 결과"}
  F --> G
  G -->|점수| H{"점수식으로 요약 가능"}
  H -->|예| L["스핀별 후속 점수식과 공급 조건 교집합"]
  H -->|아니요| M["기존 64개 큐 단위 점수 순회"]
  G -->|입력 비용| I["스폰과 입력 경로 검증 후 다시 선별"]
  G -->|성공 여부| J["조건을 만족한 큐 집계"]
  L --> K["평균 또는 최고점과 최소 집합"]
  M --> K
```

- [회전별 증거 처리](../../crates/clearra-core-executor/src/backend/wasm_cpu/buildup/evidence_product.rs)는 합법 회전과 실제 종료까지 이어지는 회전을 구분한다. [공통 T 코너 판정](../../crates/clearra-core-executor/src/backend/wasm_cpu/candidate_relation.rs)은 모서리 네 곳을 한 번씩 읽고 방향에 맞는 앞쪽 두 비트만 추린다. B2B 유지가 꺼져도 점수 계산에는 초기 B2B와 콤보가 반영된다.
- [소형 보드 점수 계산](score-spin-combinations-2026-12-25.md)은 배치별 스핀 판정과 콤보·B2B 점수식을 큐의 조각 공급 조건과 결합한다. 식의 크기나 그래프 조건이 한도를 넘으면 [기존 점수 순회](score-queue-product-2026-12-25.md)를 사용한다. 확장 높이는 모든 잠금을 확인하는 [물리 순회](../../crates/clearra-postprocess/src/score_batch/score_cell_traversal.rs)를 사용한다. 소형 PC의 [직렬](../../crates/clearra-core-executor/src/backend/wasm_cpu/result.rs)·[병렬](../../crates/clearra-core-executor/src/backend/wasm_cpu/scoring_graph_parallel.rs) 경로는 메모리 사전 검사에서 찾은 최대 15개 행 번호를 `ScoringRows::execute`에 그대로 넘긴다. 병렬 작업자는 개별 작업 공간을 재사용하고 총 메모리 한도를 공유한다.
- [PC 최고점 최소 집합](../../crates/clearra-app/src/pc_score_minimum_cover_result.rs)은 입력한 **모든 큐**에서 PC가 가능해야 한다. 예를 들어 한 줄에서 왼쪽 네 칸만 비운 `0x3f0`과 빈 홀드에 `[IT]`를 주면 I는 성공하고 T는 실패한다. 이때 `pc-score-portfolio-coverage-incomplete`로 거절하는 동작은 [완전성 검사](../../crates/clearra-app/src/pc_score_minimum_cover_contract_tests.rs)의 요구사항이다.
- PC는 [확장 높이의 점수 결과](../../crates/clearra-app/src/pc_score_summary_result.rs)도 별도로 검증한다. 구축 확률의 필드 평균·고정 큐 최고점·최고점 최소 집합과 전체 재생은 소형 보드만 허용한다. 고정 큐 최고점은 정확한 한 순서가 필요하다. 타일링 또는 피네스와 이 결과들을 결합하면 앱에서 거절한다. 피네스의 큐 관측 설정은 기본 구축 확률의 관측과 구분한다. [이미 정해진 배치의 피네스 평가](../../crates/clearra-core-executor/src/backend/wasm_cpu/finesse_score.rs)는 배치를 다시 열거하지 않고 주어진 순서의 각 배치가 가능한지 확인하며 입력 비용을 구한다.

## 3. Setup과 별도 탐색

```mermaid
flowchart TD
  A["Setup"] --> B{"제공 도면의 점수 요청"}
  B -->|켬| C["후보별 Build 성공 큐 검증"]
  C --> D["완성 보드에서 후속 PC 점수 계산"]
  D --> E["후속 기대 점수와 후보 번호로 정렬"]
  B -->|끔| F{"큐 조건 지정"}
  F -->|켬| G["접두사와 가방 잔여 조건으로 필터"]
  F -->|끔| H["기본 공급과 가방 잔여"]
  G --> I["부분 구축과 후속 PC 연결"]
  H --> I
  I --> J{"앞 7개만 관측"}
  J -->|켬| K["관측별 행동 정책 평가"]
  J -->|끔| L["공급을 전진시키고 성공 경로 역추적"]
  K --> M["통합·PC·구축 우선순위로 정렬"]
  L --> M
```

[일반 Setup](../../crates/clearra-core-executor/src/backend/wasm_cpu/setup_finder.rs)의 [부분 구축](../../crates/clearra-core-executor/src/backend/wasm_cpu/setup_partial_build.rs)은 서로 다른 시점에 완성되는 접두부를 구별한다. 일반 큐의 직렬 실행과 [분할 실행](../../crates/clearra-core-executor/src/backend/wasm_cpu/setup_parallel.rs)은 같은 홀드 전이표를 사용한다. [관측 정책](../../crates/clearra-core-executor/src/backend/wasm_cpu/setup_observation_language.rs)은 행동 선택에 필요한 순서를 보존한다. [Setup 점수](../../crates/clearra-app/src/commands/setup_score_app_command.rs)는 후속 PC 요청 전체가 일치할 때만 점수를 공유한다.

| 기능 | 별도 계산이 필요한 이유 |
| --- | --- |
| [데미지·REN·스핀 찾기](../../crates/clearra-app/src/commands/forward_search_app_command.rs) | 전방 탐색기를 공유한다. 다음 잠금 위치가 아직 정해지지 않아 고정 배치 집합의 순서만 검사할 수 없다. |
| [스핀 구조](../../crates/clearra-app/src/commands/spin_structure_app_command.rs) | 재고와 목표 줄로 구조를 찾고 커버 또는 마지막 미노 보장 조건을 적용한다. 보장 모드의 의존성 보고는 선택 사항이다. |
| [복구](../../crates/clearra-app/src/commands/recovery_build_app_command.rs) | 단계별 목표와 공급, 조기 배치·교환 상태를 이어서 검사한다. |
| [연산 순서](../../crates/clearra-core-executor/src/order_language/operation_sequence.rs)와 [의존성 분석](../../crates/clearra-core-executor/src/order_language/sequence_dependencies.rs) | 입력 순서의 재생 검증과 가능한 순서 전체에서 필수 선후관계를 추출하는 작업은 결과가 다르다. |

## 4. 줄인 상태가 정확한 이유

**배치와 회전.** 원본 칸의 소유가 겹치지 않는 후보에서 잠근 배치 집합을 $S$라 하자. 가득 찬 원본 행에는 미배치 칸이 없고, 삭제 뒤에도 남은 행의 상대 순서는 같다. 따라서 $S$가 보드와 삭제 행 집합 $D(S)$를 결정한다. 다음 배치 $i$가 지운 줄 수는 $|D(S\cup\{i\})\setminus D(S)|$이다. 유한한 네 칸을 같은 네 칸으로 옮기는 평행이동은 회전마다 최대 하나다. 소형 보드에서는 배치마다 네 비트로 합법 회전을 보존할 수 있다. 스핀의 마지막 이동은 이 비트에서 유추하지 않고 실제로 검증한다.

**홀드와 큐.** [공급 계산](../../crates/clearra-core-executor/src/backend/wasm_cpu/coverage_product.rs)에서 시작 커서 $c_0$, 잠근 수 $k$, 초기 홀드 $h_0$, 현재 홀드 $h$를 두면 다음 선택 직전 커서는 다음과 같다.

$$
c=c_0+k+\mathbf{1}[h_0=\varnothing \land h\ne\varnothing].
$$

현재 미노 사용과 교환은 한 칸 전진하고 홀드의 빈 상태를 바꾸지 않는다. 처음 빈 홀드에 저장할 때만 두 칸 전진한다. 큐 끝에서 보관 미노를 꺼내면 다음 선택이 없다. 귀납적으로 다음 선택에는 추가 드로우 축이 필요 없다. 현재 미노와 홀드가 같을 때 성공 여부는 한 번만 합쳐도 되지만 경우의 수에서는 두 선택을 더한다. [큐 끝 판정](../../crates/clearra-core-executor/src/backend/wasm_cpu/terminal_hold_projection.rs)은 각 원본의 직전 실제 미노와 현재 미노 유무를 함께 검사한다. 여섯 미노로 일곱 번째가 확정되는 설정에서는 그 위치가 끝으로 오인되지 않는다.

| 계산 단위 | 이전 | 홀드 켬 | 홀드 끔 |
| --- | ---: | ---: | ---: |
| 위치 색인으로 계산하는 그래프 노드당 공급 슬롯 | 16 | 8 | 1 |
| Setup의 두 워드용 전이표 항목 | 5,544 | 1,232 | 154 |

Setup은 깊이 11종 × 요구 미노 7종 × 공급 슬롯 × 실제 워드 수로 전이표를 만든다. 종료 시에만 허용하는 첫 전이 하나를 제외하면 나머지 항목을 공유한다. 종료된 홀드 상태를 포함하는 전·후방 결과 저장소는 별도로 유지한다. 이 표는 할당 단위의 수를 비교한다. 전체 메모리나 실행 시간의 개선율은 측정하지 않았다.

## 5. 직렬·병렬 계산의 결과가 같아야 하는 지점

```mermaid
flowchart TD
  Choice["전체 논리 프로세서 또는 수동·자동 작업자 수"] --> Budget["호스트가 확정한 작업자 수와 메모리 한도"]
  Budget --> Path{"병렬 실행이 가능한 요청인가"}
  Path -->|단일 작업자 또는 작은 작업| Serial["한 작업자가 전개와 검증 수행"]
  Path -->|브라우저 분산| Owner["관리 Worker가 후보 순번과 분할을 관리"]
  Path -->|네이티브 점수 그래프 병렬| Local["작업자별 임시 공간에서 후보 그래프 작성"]
  Owner --> Peer["검증 Worker가 부분 결과 생성"]
  Peer --> Merge["후보 번호에 맞춰 결과 병합"]
  Local --> Merge
  Serial --> View["해법 집합, 점수 또는 페이지"]
  Merge --> View
  View --> Release["결과 교체 또는 해제 시 기존 페이지 접근 차단"]
```

- [브라우저의 작업 소유자](../../apps/clearra-web/src/workers/clearraWorker.ts)는 관리 Worker를 만들기 전 기존 예열 풀을 정리한다. 검증 Worker 하나에서 다시 같은 수의 작업자를 만들지 않는다. 작은 작업은 병렬로 요청해도 실제 분할 수가 줄 수 있다.
- [네이티브 점수 그래프 생성](../../crates/clearra-core-executor/src/backend/wasm_cpu/scoring_graph_parallel.rs)은 결과 슬롯과 작업자 임시 공간의 메모리를 먼저 계산한다. 같은 보드에 도달해도 후보·회전·스핀·홀드 상태가 달라진 결과를 완료 순서만 보고 합치지 않는다.
- [CPU 분산 시험](../../crates/clearra-wasm/src/isolated_cpu_test.rs)은 생산자와 검증자의 계산 자원을 따로 확보한다. 처리 시간에 따른 묶음 경계의 변동을 허용하되, 묶음을 해제한 후 모든 후보의 순번과 내용을 대조한다. B2B를 유지하는 고정 큐는 직렬 실행의 해법 수와 해시까지 비교한다. 별도로 실제 Chromium에서 관리·검증 Worker를 구동해 직렬 실행과 결과를 대조한다.

## 검증 범위와 남은 코드

- [독립 큐 열거](../../crates/clearra-core-executor/src/backend/wasm_cpu/terminal_hold_projection_regression_tests.rs)로 I·O·T 길이 0~4의 큐 121개 × 세 수 목표 27개 × 초기 홀드 4종 × 정책 3종 × 커서 2종 × 집계 2종을 대조했다. 총 156,816개의 큐별 성공 여부와 각 경우의 합산 경로 수가 일치했다. 길이가 섞인 큐와 일곱 번째 미노의 추론 여부도 Setup 전이표에서 검사했다.
- [점수 그래프 차등 검사](../../crates/clearra-core-executor/src/backend/wasm_cpu/buildup/execution_pruning_tests.rs)는 킥 규칙 5종 × 스핀 조건 7종 × 보드 4개에서 총 140개 결과를 비교했다. 회전·첫 성공 킥·T 코너·완전 소거·도달 후 실패하는 노드의 순번까지 일치했다.
- `cargo test --locked -p clearra-core-executor --features parallel --lib -- --test-threads=1` 결과는 1,258건 통과, 실패 0건, 기존 선택 검사 14건 제외다. 최적화 해제 상태에서 527.24초가 걸렸다. `parallel,local-search-ab`와 `--no-default-features`의 라이브러리 검사도 통과했다. 기본 기능을 끈 구성에는 기존 미사용 코드 경고 13건이 남는다.
- [소형 보드의 이전 전체 그래프 순회](../../crates/clearra-core-executor/src/backend/wasm_cpu/buildup/compact_reference.rs)는 테스트 또는 `local-search-ab` 빌드에만 들어간다. 확장 보드용 그래프, 점수·재생 결과에 필요한 실행 간선과 [명시적인 C 참조 경로](../../crates/clearra-core-executor/src/core_executor.rs)는 유지했다. 이 검증은 코어 단위 결과다. 모든 GUI 옵션 조합의 브라우저 실행이나 대규모 처리량 비교는 포함하지 않는다.
