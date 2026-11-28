# PC 후보 탐색 통합과 실제 엔진 크기 검증

작성일: 2026-11-28 (Asia/Seoul).

## 1. 변경 범위와 기준 소스

브랜치는 `codex/unified-pc-engine-20261128`이다. 구현 커밋은
`b3324566cfa5500b6fc89fd21c8598b449dbdc0a`, 해당 소스 tree는
`1691546db43b3a9f0e871bb282398b8a2d281e96`이다.
GitHub에 게시한 대응 구현 커밋은
`984a32b079bdcf81414c5c111548920cdca53edf`이며 위 tree와 정확히 일치한다.

진단 빌드는 `45459c6af496ce8e84058371d89e404eb94e34c1` / tree
`b17ef65f77a705f522e0243eac7e9a74dca72fd8`를 사용한다. 구현 커밋 뒤의
두 수정은 `local-search-ab`에 필요한 kick helper import를 복구하고,
고정 필드 진단의 폐기된 15미노 dense-index 메타데이터를 실제 paged index로
고친 것이다. 기본 제품 코드와 크기·제품 시간 비교의 실행 경로는 바뀌지 않는다.
최종 문서 정리에는 rustfmt가 요구하는 `mod` 선언 순서 정렬도 포함한다.
아래 바이트 수와 해시는 표에 명시한 커밋에서 보존한 실제 산출물의 값이며,
이후 진단·문서·선언 순서 정리를 포함한 최종 HEAD의 재빌드 해시로 바꾸어
표기하지 않는다.

직접 비교 기준은 로컬 `b1c6b3288762e8c89e04ff5f7877f64497c0bf00`이다.
이 기준과 기존 GitHub 분석 브랜치의
`8ec76fff870a7c311ab3e95bb17ce13dedff57fd`는 같은 tree
`66c63c8890d154b61b3df284e1c98bf544733b06`를 가진다.

이번 변경은 compact와 full-height의 **후보별 물리 순서 그래프 생성**을
공통 알고리즘으로 합친다. 기존 geometry family 생성기를 교체하는 작업은
아니다. 사용자 결정에 따라 폐기된 row-stack 생성기와 직접 DAG 풀이 실험을
사용하거나 되살리지 않았다.

최우선 기준은 정확한 출력 계약과 실제 실행 속도다. 코드 크기는 같은
최적화 설정의 실제 산출물로 비교하고, 기능 선택 변경의 효과를 별도로
분리한다. 소스 줄 수나 debug 파일 크기를 분석 엔진 크기로 사용하지 않는다.

## 2. 실제로 공통화한 계산

### 후보 그래프 순회

[candidate_relation.rs](../../crates/clearra-core-executor/src/backend/wasm_cpu/candidate_relation.rs)의
`traverse_candidate_relation` 하나가 subset → operation → realization 순서,
충돌·접지 확인, 행 삭제, 자식 상태 확인, 정확한 movement/scoring evidence,
edge 출력을 담당한다. 필드 높이나 미노 수가 다른 BFS를 선택하지 않는다.

compact와 full-height adapter는 기존 캐시와 벡터를 빌려 사용한다. 별도의
공통 그래프를 만든 후 원래 형식으로 복사하지 않는다. 정적 enum 분기로
cell/storage 표현을 선택하며 pose마다 vtable을 호출하지 않는다.

Boolean 요청은 기존 대표 pose를 유지하고, 모든 구축·기하/finesse·scoring
요청은 필요한 pose와 증거를 유지한다. 고정된 skeleton 및 삭제 행 frame에서
허용되는 realization은 같은 실제 cell mask와 anchor를 갖는다. 따라서
기존 harddrop 우선 선택과 공통 순회의 첫 도달 pose 선택은 일반 Boolean
요청에서 일치한다. 혼합 I/O/T와 5개 kick profile로 기존 참조 순회와 정확한
node/edge/pose 및 이동 방문 수를 대조했다.

기존 compact 순회는 `test`/`local-search-ab`의 명시적 실험 및 대조용으로만
남는다. 보통 제품 빌드에는 포함되지 않는다. 관련 코드:
[buildup.rs](../../crates/clearra-core-executor/src/backend/wasm_cpu/buildup.rs),
[extended_buildup.rs](../../crates/clearra-core-executor/src/backend/wasm_cpu/extended_buildup.rs).

### 행 투영·이동·부정 증거

| 계산 | 공통 구현과 재사용 |
| --- | --- |
| 행 기여자와 삭제 행 | `CandidateRowProjection`이 같은 contributor mask를 한 그룹으로 묶는다. compact의 세대별 상태 캐시는 유지한다. |
| 실제 보드 투영·행 삭제 | 한 보드는 한 번의 행 순회로 처리한다. 같은 삭제 frame에서 여러 operation을 투영할 때는 미리 만든 run mask/shift를 재사용한다. |
| 이동 topology | 상태 인덱스, sky 범위, translation/rotation 전이와 ordered-kick 순서를 공통으로 계산한다. |
| 도달 lock 집합 | 공통 비트셋 membership을 사용한다. full-height Boolean 검산에서 lock 목록의 반복 heap 할당·정렬·이진 검색을 없앴다. scoring은 별도의 정확한 증거를 유지한다. |
| ILC 부정 closure | compact가 쓰던 필요한 선행조건의 closure를 full-height에도 적용한다. 실패하면 후보 검산을 생략할 수 있지만, 성공을 물리적 실행 가능성이나 coverage의 충분조건으로 사용하지 않는다. |

compact 그래프에서는 새 자식이 물리 전이로 확인되면 그 결과를 projection
cache에 저장한다. 이미 확인된 자식에서는 세대와 저장 값을 먼저 비교하므로
모든 부모/pose마다 row contributor를 다시 훑지 않는다. full-height는 한
operation의 child projection을 재사용하지만, compact와 같은 지속적인 세대별
child-board cache는 아니다. 기하 전용 요청에는 기존과 같이 상세
Chance/B2B 이동 필터를 먼저 적용하지 않아 finesse ordinal을 보존한다.

일반 Board64의 폭 32/64 경계와 폭이 좁고 높은 보드도 점검했다. harddrop
경로 마스크의 넘치는 shift와 8행 위 blocker 누락을 bounded shift doubling으로
수정했다. 단일-word carrier의 lock 집합은 32바이트를 유지한다.

소스:
[candidate_row_projection.rs](../../crates/clearra-core-executor/src/backend/wasm_cpu/candidate_row_projection.rs),
[movement_topology.rs](../../crates/clearra-core-executor/src/backend/wasm_cpu/movement_topology.rs),
[prefix_dependency.rs](../../crates/clearra-core-executor/src/backend/wasm_cpu/prefix_dependency.rs).

### 15→16 전환과 digest 예약

full-height subset 인덱스의 `≤15 Vec / >15 HashMap` 선택을 없애고
[SubsetNodeIndex](../../crates/clearra-core-executor/src/backend/wasm_cpu/subset_node_index.rs) 하나로
바꿨다. 도달한 subset의 페이지에만 슬롯을 만들며 전체 `2^k`를 선할당하지
않는다. 저주소 페이지의 직접 디렉터리와 고주소 페이지의 정확한 키 매핑은
같은 인덱스의 저장 방식이며 operation 수로 알고리즘을 전환하지 않는다.

I16에서 약 515GB를 요구한 직접 원인은 별도의 digest 선예약이었다.
`reserve_branch`가 앞으로 방문할 branch 전체 후보 수만큼 `u64` 배열을
예약하던 동작을 없앴다. 이제 실제 처리한 후보의 digest만 페이지에 남기며
후보의 원래 ordinal과 FNV fold 순서는 보존한다. 첫 페이지는 4개 값에서
시작해 1,024개까지 늘고, 이후 페이지는 1,024개 값 단위다. 한 후보짜리
native branch의 payload와 directory 보유량은 56바이트다.

모든 교체 할당은 기존 buffer와 새 buffer가 잠시 함께 존재하는 최대량을
계산한다. full-height owner는 그 비용을 할당 전에 승인하고, 동기/협력 실행은
같은 ledger를 사용한다. 이 변경의 보유량은 **실제로 처리한 후보 수에 비례**한다.
완료된 prefix를 즉시 접어 버리는 고정 메모리 streaming 구현은 아니며,
수백억 후보를 현실적인 시간에 완주하게 만들었다는 주장은 하지 않는다.

소스:
[ordered_candidate_digest.rs](../../crates/clearra-core-executor/src/backend/wasm_cpu/ordered_candidate_digest.rs),
[extended_pc_family_parallel.rs](../../crates/clearra-core-executor/src/backend/wasm_cpu/extended_pc_family_parallel.rs).

## 3. 실제 빌드 크기

Rust 1.98.1, release opt-level 3, thin LTO, codegen-units 1,
symbol stripping을 동일하게 사용한다. wasm-bindgen은 0.2.126이다.
WASM 크기는 바인딩 처리 후 실제 로드하는 `clearra_wasm_bg.wasm`을 기준으로 한다.

브라우저 엔진은 **259,011바이트, 약 0.99%** 감소했다. 기본 기능의 native
CLI는 **4,544바이트, 약 0.016% 증가**했다. 따라서 모든 target에서 통합만으로
실행 파일이 작아졌다고 결론 내릴 수 없다.

| 산출물 | 기준 | 통합본 | 변화 |
| --- | ---: | ---: | ---: |
| 브라우저 WASM, WebGPU 기능 동일 | 26,117,795 B | 26,113,812 B | −3,983 B (−0.0153%) |
| 위 WASM code section | 25,455,114 B | 25,450,445 B | −4,669 B (−0.0183%) |
| 브라우저 WASM, 기존 기본(GPU 포함) → 새 기본(CPU) | 26,117,795 B | 25,858,784 B | −259,011 B (−0.9917%) |
| 위 CPU WASM code section | 25,455,114 B | 25,249,933 B | −205,181 B (−0.8061%) |
| Linux x86_64 기본 기능 CLI | 28,549,024 B | 28,553,568 B | +4,544 B (+0.0159%) |
| 위 CLI `.text` | 25,096,542 B | 25,100,030 B | +3,488 B (+0.0139%) |

동일 WebGPU 기능 비교에서 통합 자체의 크기 감소는 작다. 함수 정의 수는
13,764개에서 13,757개로 줄었고, JS 바인딩은 42,220바이트로 같다.
이 수치를 큰 엔진 축소 효과로 해석하지 않는다.

통합 GPU 빌드에서 기본 CPU 빌드로 바꾸면 엔진 파일이 추가로 255,028바이트
줄고 code section은 200,512바이트 줄었다. CPU 빌드의 함수 정의 수는
13,451개, imports는 1개이며 GPU 빌드의 imports는 150개다.
JS 바인딩은 42,220→3,398바이트(−91.95%)지만, 실제 엔진 감소율과 구별한다.
세 빌드 모두 같은 최적화 수준을 사용한다.

현재 PC/Build GUI는 `backend: 'cpu'`, `gpuWarmup: false`로 요청한다.
이에 맞춰 `clearra-wasm-abi`의 WebGPU 포함을 기본 강제 의존성에서 명시적인
`webgpu-search` feature로 바꿨다. GPU 빌드는 다음처럼 계속 만들 수 있다.

```sh
cargo build --locked --release --target wasm32-unknown-unknown \
  -p clearra-wasm-abi --features webgpu-search
```

기본 CPU 빌드에도 GPU warmup ABI export는 남으며, 기존 unavailable 형식으로
응답한다. API 이름을 삭제해서 파일 크기를 줄이지 않는다. 같은 기능의
기준→통합 GPU 빌드와 통합 GPU→CPU 기본 빌드를 따로 비교하여 두 효과를
구분한다. Linux CLI는 CPU 기본 기능 산출물이며 Windows GPU release 전체를
측정한 값은 아니다.

GUI 근거:
[solverWorkspaceModel.ts](../../packages/clearra-ui/src/lib/workspace/solverWorkspaceModel.ts),
[buildProbabilityModel.ts](../../packages/clearra-ui/src/lib/workspace/buildProbabilityModel.ts).
빌드 선택:
[Cargo.toml](../../crates/clearra-wasm-abi/Cargo.toml),
[ABI 구현](../../crates/clearra-wasm-abi/src/lib.rs).

## 4. 실행 시간과 제품 경로 검증

### 첫 전체 제품 ABBA

| 고정 필드·정책 | 기준 중앙값(ms) | 통합 중앙값(ms) | 변화 |
| --- | ---: | ---: | ---: |
| 5행 I10 · Unique | 14.357 | 13.754 | −4.20% |
| 6행 I11 · Unique | 19.217 | 18.922 | −1.54% |
| 6행 I12 · Unique | 26.110 | 30.544 | +16.98% |
| 7행 I14 · Unique | 220.834 | 134.276 | −39.20% |
| 5행 I10 · All | 41.600 | 26.977 | −35.15% |
| 6행 I12 · All | 69.352 | 65.464 | −5.61% |
| 7행 I14 · All | 236.539 | 193.700 | −18.11% |

기준/통합 CLI를 각각 새 프로세스로 실행하는 ABBA 블록 2개로, 입력별 각
4회를 측정한다. process 시작부터 종료까지 App 계층 후처리와 JSON 생성까지
포함한다. 핵심 탐색 timer만으로 전체 제품 속도를 주장하지 않는다.
입력은 고정 필드 5행 I10, 6행 I11/I12, 7행 I14의 CountUnique와 세 CountAll
사례다. 논리 CPU 9개를 자동 전체 사용하며 fallback은 끈다.

이 CLI의 실제 출력 정책은 `Trace`다. `--retained-trace-limit 0`을 주어도
GUI의 Summary/Omit와 같다고 부르지 않는다. 각 변형은 같은 정책으로
실행하며 후보 digest, 정규화 solution hash, 구축 수, coverage, 완료 상태,
replay/trace 계약과 App audit identity를 비교한다. 보고된 CPU bytes는
엔진의 할당 추정치이며 RSS 측정값은 아니다.

7행 I14의 방문 movement 상태는 두 정책 모두 13,804,902개에서
8,347,368개로 약 39.5% 줄었다. 이 변화와 완료 결과의 동등성은 모든 표본에서
같다. 해당 Unique 시간 범위는 기준 202.871–243.104ms, 통합
130.117–142.307ms였다. All은 기준 225.735–331.539ms, 통합
172.957–217.784ms였다. 부정 ILC closure 등 이번 변경 묶음의 효과이며,
개별 변경의 독립 기여율을 측정한 것은 아니다.

### 6행 I12의 흔들리는 짧은 요청을 추가 확인

초기 Unique의 +17%가 재현되는지 확인하기 위해 Unique/All만 고정된
8개 ABBA 블록으로 추가 측정했다. 각 변형·정책마다 새 프로세스 16개이며
worker는 계속 9개다. Unique 중앙값은 **21.408→21.334ms**로 거의 같았다.
처음의 +17%를 안정적인 회귀로 판단할 수 없었다.

All의 추가 측정은 56.386→76.621ms(+35.89%)였지만 범위가 각각
45.985–131.971ms와 45.415–115.203ms로 넓었다. 이 불확실성을 확인하기 위해
별도의 8개 ABBA 블록에서 Bash의 실제 child user/system CPU time도 기록했다.
이 측정의 전체 시간에는 두 변형에 동일한 작은 Bash wrapper가 포함된다.
All 중앙값은 **45.917→44.945ms**였고, 합산 CPU time의 평균은
151.750→144.000ms, 중앙값은 126.500→135.000ms였다. user CPU 평균은
61.500→67.000ms로 늘었으며, system time에는 큰 outlier가 있었다.

세 계측군을 모두 보존한다. **6행 I12 All의 일관된 wall-time 개선이나
악화를 이번 표본으로 확정하지 않는다.** 공통 row primitive의 한-word
carrier를 더 가볍게 만들 여지는 소스에서 확인했지만, 불안정한 짧은 표본을
근거로 별도의 크기별 탐색 알고리즘을 되살리거나 검증되지 않은 변경을
추가하지 않았다. 전체 입력에서 빨라졌다는 주장도 하지 않는다.

전체 제품 56회, I12 추가 64회, CPU audit 32회는 모두 완료했고 최종
정규화 해 개수·hash, raw 후보 digest, 구축 수, 정확한 coverage 결과,
완료 여부, replay 및 App audit identity가 비교에서 일치했다. 큰 정수는
JavaScript 부동소수점으로 반올림하지 않고 원래 JSON 숫자 표기를 비교했다.

`coverage_row_count`는 고유 covered-pattern 수와 구별한다. 기존 바이너리
자체에서도 I12 Unique의 이 값은 1 또는 2였다. 여러 worker가 공유 coverage의
완료를 보기 전에 각각 witness를 시작하면 동일한 pattern의 증거 행을 더
방출할 수 있다. 이 기존 scheduling 의존 counter는 분포로 기록하고,
coverage union/count/probability 및 정규화 결과는 엄격하게 비교했다.

### P7P4의 기존 정답과 빠른 경로 회귀 확인

P7P4는 이미 알려진 정답의 빠른 경로 성능 회귀 확인만 수행했다. 보존한
기준 executable은 `a8f65517fe92252957ce5ba6656918aeb8bb057e`에서 빌드되었고
SHA-256은 `31ce5c1e292b113f8fc612a432557a8771a9b687a83ce99384fa6cdd9ba1a2aa`다.
기준 b1c까지의 crate 차이는 사용하지 않는 새 진단 example과 extended
admission 실패 로그뿐이므로 compact P7P4 실행 소스는 같다. 이 비교는
정확히 b1c에서 다시 빌드한 파일의 비교로 표기하지 않는다.

빈 4행, Jstris180, 공급 P7P4 11개·배치 10개, empty Hold, full-future oracle,
CountUnique, Summary/Omit 조건으로 ABBA 4회를 실행했다. 두 변형 모두
자동 전체 9 worker를 사용하고 `CLEARRA_STANDARD_BAG_UNION_MEMO=compact`를
유지했다. legacy 실험과 stage profiler는 활성화하지 않았다.

네 번 모두 **456,459개 identity**, `cts1:2fcbc950acdffa31`, materialized
identity SHA-256과 기존 raw 후보 digest가 일치했다. 완료·비잘림 검사도
통과했다. 이미 알려진 결과를 회귀 검사한 것이며 새 100% coverage 증명을
요청하거나 추가 fixture를 만들지 않았다.

| 시간 범위 | 기준 두 표본 | 통합 두 표본 | 중앙값 변화 |
| --- | --- | --- | --- |
| backend search | 14.588s, 15.796s | 15.343s, 15.774s | 15.192→15.559s (+2.41%) |
| 프로세스 전체 | 14.969s, 16.151s | 15.728s, 16.140s | 15.560→15.934s (+2.40%) |

프로세스 전체에는 benchmark의 evidence hashing 등이 포함되지만 전체 App/GUI
경로를 실행하는 것은 아니다. 기준도 약 8% 흔들렸고 표본 범위가 겹치므로,
이 네 번으로 안정적인 2.4% 회귀나 개선을 확정하지 않는다. 빠른 경로에서
속도가 개선됐다는 근거로도 사용하지 않는다. 원본과 검토 결과는
`p7p4-runs.json`, `p7p4-review.json`이고 supervisor run ID는
`1795879876186665721-5`다. 종료 후 descendant는 0이었다.

## 5. 정확성·자원 검증

| 검사 | 결과 |
| --- | --- |
| 서로 다른 집중 단위 테스트 | 64개 통과 |
| `extended_pc_family` | 26/26 통과 |
| `extended_pc_ilc` | 2/2 통과 |
| 마지막 digest/owner/취소 재검증 | 6/6 통과; 위 단위 집계에 포함 |
| 제품 `cargo check --locked -p clearra-core-executor --features parallel` | 통과, 경고 없음 |
| `git diff --check` | 통과 |
| 최종 `cargo fmt --all -- --check` | 통과 |
| 실제 WASM ABI 및 작은 PC 실행 | 3개 산출물 모두 통과; Clearra export 127개와 정확한 결과·페이지 소유권 동일 |
| 실제 WASM 7행 I14 실행 | 3개 산출물 모두 130개 정규화 키와 집합 해시 동일 |
| I16 유한 취소 진단 | 통합본은 거대한 digest 선예약 없이 검산에 진입; 1.5초 요청 후 정상 취소, 요청 스레드 계산 비참여·9 CPU 예산·종료 후 descendant 0 |
| P7P4 기존 정답 회귀 | 4/4 완료, 456,459개 identity와 해시 동일, 시간 결과는 위 불확실성 포함 |

검사는 15/16 subset 전수 확인, 60개 operation 비트, 행과 word 경계,
generic width 64, compact/full-height 투영 일치, 5개 kick profile,
Boolean 대표 및 전체 pose 그래프 동등성, B2B/Chance/finesse, scoring,
replay, node budget, 취소 및 메모리 소유권을 포함한다.

### I16의 실제 메모리 거절과 수정 후 실행

같은 8행 I16 입력을 각각 15초 supervisor 상한, 1,500ms 협력 취소 설정으로
실행했다. 기준 진단 바이너리의 소스는 `ff6fd359bb1791be5f5aa690412bbdcbb2881969`다.
이 소스와 기준 `b1c6b328`의 crates 및 Cargo 파일 차이는 없고 연구 문서만 다르다.

기준 엔진은 기하 family를 준비한 뒤 한 branch의 후보 64,353,280,429개에
대한 digest payload `8 × N = 514,826,243,432 B`를 선예약하려 했다.
최종 메모리 요구량은 **514,827,644,890 B**였고 admission에서 거절됐다.
이는 실제 할당한 메모리량이 아니다. 해당 branch의 첫 후보 검산과
`Vec::try_reserve_exact`에 도달하기 전에 거절되었으며, backend 경과 시간은
93.141ms였다. 이 현상을 subset HashMap 전환의 직접 결과로 해석하지 않는다.

통합본은 후보의 build-order/reachability와 coverage 검산 stage를 실제 실행한
뒤 **1,500.671ms에 정상 취소**됐다. 관측된 process RSS 최대치와 kernel HWM은
**19,378,176 B(약 19.4MB)**였다. 두 실행 모두 자동 9 CPU 예산과 요청 스레드
비참여를 유지했고 종료 후 descendant는 0이었다.

이 결과는 거대한 선예약 제거와 유한 취소 동작을 확인한다. 실패까지의 시간과
설정한 취소까지의 시간을 속도비로 비교하지 않는다. I16 전체 해의 완주·동등성,
완료까지의 메모리 상한도 증명하지 않는다. 처리한 digest는 계속 보유하므로
장기 실행 메모리는 증가할 수 있다. 이 경로의 logical-owner memory phase 표시는
`pre-dispatch`에 머무는 기존 계측 한계가 있어, 검산 진입은 phase 이름이 아니라
실제 stage span으로 확인했다.

원본 결과와 검토 요약은 `i16-baseline.json`, `i16-unified.json`,
`i16-review.json`이며 supervisor run ID는 각각
`1795879819006984574-5`, `1795879835786750270-5`다.

### 실제 WASM과 테스트 실행 조건

실제 WASM 파일은 Node 24.22.3에서 로드해 검사했다. 이는 브라우저 GUI
전체의 지연 시간 측정이 아니라 실제 wasm32 엔진과 ABI 실행 검증이다.
작은 입력은 한 줄의 I 하나를 채우는 typed PC minimals이며, 별도 7행 I14
입력은 CPU 1-worker 테스트 host에서 실행했다. 각 7행 probe에는 Rust 감독의
10초 상한을 적용했다. 세 산출물의 130개 키와 `cts1:4e578ab3a1b6c3b5`가
일치했다. 기본 CPU 빌드의 GPU warmup은 기존 unavailable 응답을 내고,
소비하지 않은 output lease를 변경하지 않는 것도 확인했다. GPU 포함
산출물에서도 이 검사는 CPU 요청을 실행한다.

여러 제품 테스트가 동시에 메모리 예산을 요청하면 공유 admission 경합이
발생했다. 해당 단위 테스트를 별도 프로세스로, 통합 테스트 케이스를 하나씩
실행하여 모두 통과했다. 각 solver 요청의 worker 수와 자원 정책은 바꾸지
않았다. 테스트 빌드의 debug 정보만 꺼서 유한 디스크 안에서 링크했고,
release 비교 설정은 바꾸지 않았다.

원본 산출물과 실행 자료는 `build/research/unified-pc-20261128/`에 보관한다.
무거운 신규 6L CI fixture나 CI 설정 변경은 추가하지 않았다.

## 6. 남아 있는 경계

- geometry catalog와 session의 compact/full-height cell 표현, identity 형식과
  저장 소유권은 남는다. 기하 후보 생성 자체도 완전히 통합한 것은 아니다.
  확장 catalog는 여전히 필요한 cell 영역이 64비트에 들어가는지에 따라
  `DenseExtendedFamilyCompiler`와 `ExtendedFamilyCompiler`를 선택한다.
- 상위 `pc_placement_dependency_eligible` / `supports_candidate`의 6행·11미노
  자격 조건은 남는다. 이번에 제거한 15→16 전환은 full-height 물리 subset
  인덱스의 저장 선택이며, 모든 크기별 실행 분기를 없앴다는 뜻은 아니다.
  compact compiler/storage의 `MAX_BOARD64_PIECES = 15` 한계도 유지한다.
- 빠른 symbolic-prefix certificate와 표준 가방 증거의 기존 최대 11개
  operation 등 가정은 유지한다. 충분조건 증명의 bit-plane 크기만 늘려
  60개 operation에 사용할 수 있다고 가정하지 않았다.
- compact의 단일 고정 큐 witness DFS도 상위 최적화로 유지한다. 이번
  통합의 단일 알고리즘은 일반 후보 그래프 순회에 해당하며, 모든 증명·witness
  shortcut까지 하나의 순회로 합친 상태는 아니다.
- 이동 전이의 topology와 lock 집합 조회는 공유하지만, 이동 탐색의 방향까지
  통합하지는 않았다. compact는 목표별 reverse reachability 캐시를, full-height는
  보드·piece별 forward lock-set 탐색을 유지한다.
- 후보 그래프를 전개하는 일반 경로의 최악 subset 상태 수는 여전히
  `2^k`다. 이번 결과는 이 최악 복잡도를 없앴다는 주장이 아니라 반복
  투영·이동 결과 관리·할당 비용을 줄이고 같은 계산을 재사용한 결과다.
- 앞서 조사한 App audit의 중복 clone/sort/hash, retained-memory 비교 상한,
  coverage materialization 등 별도 제품 비용은 이번 구현에서 수정하지
  않았다. 전체 제품 시간 비교에는 그 비용도 그대로 들어간다.

이 브랜치에서 검증한 범위와 실제 측정값을 기준으로 후속 통합을 판단한다.

## 7. 재현 자료와 산출물 식별

모든 원본 경로의 기준은 `build/research/unified-pc-20261128/`다.

| 자료 | 파일 |
| --- | --- |
| 전체 제품 ABBA 및 정확한 계약 비교 | `product-abba-runs.json`, `product-abba-review.json`, `product-abba-output/` |
| I12 추가 표본 및 CPU audit | `i12-followup-review.json`, `i12-cpu-contract-review.json`, `i12-cpu-cost-review.json` |
| I16 유한 진단 | `i16-review.json`, 양쪽 원본 JSON·stderr·receipt |
| P7P4 회귀 | `p7p4-runs.json`, `p7p4-review.json`, `p7p4-output/`, `p7p4-receipt.json` |
| 실제 WASM 크기와 실행 | `wasm-size-comparison.tsv`, `wasm-{baseline-gpu,unified-gpu,unified-cpu}/`의 provenance·SHA-256·ABI·height7 자료 |
| native CLI 크기 | `native-{baseline,unified}.{bytes.txt,sections.txt,sha256}`, `native-unified-provenance.json` |
| 진단 빌드 출처 | `diagnostic-unified-provenance.json` |

제품 native 바이너리는 `baseline-clearra`, `unified-clearra`에 별도로 보존했고,
SHA-256은 각각 다음과 같다.

```text
baseline b1c6b328
b4dbd81a96df445bbf57515cdb060f7fb17fbad028265f7a1eb2dad0f55b8338

unified b3324566
aab7ad380a285259b04ce134663ac31f9e1093b95b2ac10c6ad55a687ebab99a
```

기본 CPU bound WASM SHA-256은
`ca124da7912cac06d42847ce94ccba4f252d25ffffbddc0eb87ff7a575818bfc`다.
실제 산출물은 release opt-level 3, thin LTO, codegen-units 1, strip symbols,
incremental off로 빌드했다. WASM runtime의 내장 identity는 세 산출물 모두
`unverified-local-build`이며, 실제 source tree는 별도 provenance에 기록한다.
native CLI와 진단 example에는 각 정확한 `CLEARRA_SOURCE_COMMIT`을 넣었다.

진단 example은 기본 feature와 `parallel,local-search-ab,wasm-stage-profiling`을
포함한다. 이 기능은 기본 제품 크기 비교에 포함하지 않았다. I16은 sampling
profiler가 활성화된 유한 진단이고, P7P4는 같은 feature로 빌드했지만 profiler를
활성화하지 않은 성능 회귀 실행이다.

진단 실행 예시는 다음과 같다. 두 바이너리에 같은 supervisor profile과
실행 인자를 사용하며, 기준 I16의 종료 코드 1은 재현하려는 admission 거절이다.

```sh
cargo build --locked --release -p clearra-core-executor \
  --features parallel,local-search-ab,wasm-stage-profiling \
  --example fixed_field_cost_bench --example placement_graph_bench

clearra-manage runtime run --producer benchmark --profile benchmark-search \
  --timeout 15 -- <fixed-field-binary> --case h8-i16 --cancel-after-ms 1500

CLEARRA_STANDARD_BAG_UNION_MEMO=compact \
clearra-manage runtime run --producer benchmark --profile benchmark-search \
  --timeout 120 -- <placement-graph-binary> --summary
```

P7P4에서는 strict-prefix·operation-mask override, legacy 실험, memory/stage
profile 및 diagnostic-cancel 환경 변수를 해제한다. 재현 runner
`p7p4-abba.mjs`가 이 설정을 적용하며, 각 실행의 관측 설정은 원본 JSON에 남긴다.
