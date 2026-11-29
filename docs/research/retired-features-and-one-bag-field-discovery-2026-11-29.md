# 지원 종료 기능 정리와 한 가방 100% 최종 필드 탐색 시제품 기획

작성일: 2026-11-29 (Asia/Seoul).

검토 소스: `daejunnom/Clearra`, `codex/unified-pc-engine-20261128`,
`5f61c6199540987af70a1fb99d84957f3c94f3db`, tree
`e387e11e5842041dcb1c2154e5d20bc6b20b195f`.

이 문서의 산출물은 현재 소스의 제품 연결 점검과 시제품 구현 기획이다.
새 빌드·벤치마크·기능 삭제·시제품 구현 결과를 보고하는 문서가 아니다.
이전 통합의 실제 크기·시간 측정은 [2026-11-28 보고서](unified-pc-engine-2026-11-28.md)에 있다.
검토 시점의 원격 브랜치 HEAD가 위 exact SHA인 것을 확인했고, 추적된 tree에는
`project_bundle.txt` 또는 `package-bundle.txt`가 없어 현재 저장소 소스를 기준으로 했다.

## 1. 결정 요약

엔진 축소는 실제 배포 구성에 남아 있는 WebGPU 의존성부터 정리한다.
GUI/Discord의 CPU 실행 정책과 배포 빌드의 GPU feature 포함이 서로 어긋나 있다.
기본 CLI의 크기를 실제 release CLI·Desktop·Discord 산출물의 크기로 대체해
해석하지 않는다. CPU 웹 시작 과정의 불필요한 GPU adapter 대기도 함께 정리한다.

새 기능은 기존 forward의 정확한 잠금 위치·Hold·행 삭제 계산과 coverage
합집합을 재사용하는 field-only 탐색으로 설계한다. 기준 큐 하나의 모든 종착
필드를 후보로 만들고, 다른 큐의 불가능 반례를 찾아 후보를 탈락시키는 방식으로
100% 조건을 후보 생성과 검산 양쪽에 활용한다.

첫 시제품의 도달성은 현재 forward의 상단 진입(sky-entry) 및 필드 내부 잠금
분석 계약을 명시적으로 사용한다. 현재 코드에 없는 고정 spawn block-out까지
이미 보장한 100%로 표현하지 않는다. 실제 게임의 해당 보장은 별도 채택 조건이다.

초기 필드가 대칭이면 기존 Build의 `original-or-horizontal-mirror` 의미를
기본으로 한다. 같은 큐에서 원래 필드 또는 반전 필드 중 하나를 구축할 수 있으면
성공이며, 중복 큐는 한 번만 센다. 각 방향의 개별 확률은 family 확률과 별도다.

## 2. 지원 종료 기능: 실제 제품에 남아 있는 비용

### 2.1 실행 정책과 빌드 구성을 함께 확인한 결과

| 제품/구성 | 소스에서 확인한 사실 | 크기 정리의 의미 |
| --- | --- | --- |
| GUI PC/Build | `solverWorkspaceModel.ts`, `buildProbabilityModel.ts`가 CPU와 GPU warmup off로 요청 | 현재 사용자 흐름이 GPU search를 필요로 하지 않음 |
| Desktop | `apps/clearra-desktop/src-tauri/Cargo.toml`이 GUI host의 `webgpu-search`를 명시적으로 활성화 | CPU GUI 배포에도 GPU dependency chain이 들어가는 구성 |
| Linux release CLI | `scripts/tools/package-release-cli.sh`가 `wasm-cpu-runtime,webgpu-search`로 빌드 | 기본 feature CLI와 실제 release feature가 다름 |
| Windows release CLI | `.github/workflows/release-cli.yml`이 `online-pc4-tablebase,wasm-cpu-runtime,webgpu-search`를 명시 | 동일하게 실제 release 기준 재측정 필요 |
| Discord Build v2 | `command.mjs`가 CPU를 강제하고 다른 backend와 fallback을 거절 | 해당 제품 요청의 실행 정책은 CPU |
| Discord current-source image | `Dockerfile.current-job-service`가 GPU feature를 포함한 CLI를 빌드 | 실행 정책과 별도로 GPU dependency가 남음 |
| Discord accepted image | `Dockerfile.accepted-job-service`가 승인된 release CLI를 복사·검증 | 자신만의 CPU CLI를 새로 만드는 것이 아니라 기존 release 내용을 상속 |
| 새 기본 CPU WASM | `clearra-wasm-abi`의 GPU feature는 이미 기본 제외 | 이미 제외된 코드를 삭제해 같은 WASM이 크게 줄어든다고 예측할 수 없음 |

확인한 dependency 경로는 CLI/GUI host → App의 `webgpu-search` →
core-executor의 `webgpu-search` → `clearra-webgpu`·`pollster` → `wgpu`와
플랫폼 backend다. `clearra-webgpu`는 Linux Vulkan, Windows DX12,
macOS Metal, 브라우저 WebGPU 구성을 갖는다.

따라서 이전의 default-feature Linux CLI 비교는 유효한 그 구성의 측정값이지만,
GPU-enabled release CLI와 Desktop/Discord 묶음의 크기 측정은 아니다.
이번 정리의 감소 바이트는 아직 측정하지 않았다.

근거: [Desktop manifest](../../apps/clearra-desktop/src-tauri/Cargo.toml),
[Linux release](../../scripts/tools/package-release-cli.sh),
[Windows release](../../.github/workflows/release-cli.yml),
[Discord current image](../../apps/clearra-discord-bot/Dockerfile.current-job-service),
[Discord accepted image](../../apps/clearra-discord-bot/Dockerfile.accepted-job-service),
[Discord command](../../apps/clearra-discord-bot/src/clearra/command.mjs),
[GUI policy](../../packages/clearra-ui/src/lib/workspace/solverWorkspaceModel.ts),
[WASM manifest](../../crates/clearra-wasm-abi/Cargo.toml).

### 2.2 CPU 웹 시작도 GPU 검사를 기다림

`clearraWasmRuntime.ts`의 module load는 WASM import와
`browserGpuAvailability.qualify(...)`를 `Promise.all`로 기다린다.
`BrowserGpuAvailability`는 host가 WebGPU를 보고하고
`navigator.gpu.requestAdapter`가 존재하면 adapter probe를 수행한다.
해당 시도는 인스턴스에서 memoize되며 기본 3,000ms deadline을 갖는다.

CPU 요청과 CPU-only WASM에서도 이 기다림이 존재한다. 실제 추가 지연은
WASM 준비 시간과 adapter 응답 시간의 관계에 달려 있으므로, 매번 3초가
느리다고 해석하지 않는다. GPU warmup off는 이 별도의 adapter probe를
제거하지 않는다. CPU 제품의 module load에서 해당 probe를 제거하는 것이
명확한 정리 대상이다.

근거: [WASM runtime](../../apps/clearra-web/src/workers/clearraWasmRuntime.ts),
[adapter probe](../../apps/clearra-web/src/workers/BrowserGpuAvailability.ts).

### 2.3 제거 대상과 오판하기 쉬운 대상

| 항목 | 현재 상태 | 권장 처리 | 기본 엔진 크기에 대한 판단 |
| --- | --- | --- | --- |
| WebGPU search | 실제 release에 포함되고 제한적인 CLI 실행 경로가 존재 | 제품 지원을 CPU로 정리한 뒤 옵션·dispatch·warmup·inventory·구현 dependency를 함께 제거 | 가장 우선할 실제 배포 크기 대상. 바이트 효과는 재빌드로 확인 |
| `experimental-native-gpu` | 제품 manifest에서 활성화하지 않고 C worker도 unavailable 구현 | 종료된 feature와 전용 GPU scaffolding을 정리 | 이미 빠진 부분의 삭제를 큰 바이너리 감소로 계산하지 않음 |
| `webgpu-postprocess` / `clearra-postprocess-gpu` | 선택 feature, 기본 off, 조사한 제품 부모에서 활성화하지 않음 | GPU 정리 때 사용처·workspace·전용 테스트와 함께 정리 | workspace member라는 사실만으로 제품 포함을 주장하지 않음 |
| 폐기된 row-stack 생성기 | `test` / `local-search-ab`에서만 컴파일 | 폐기한 생성기와 전용 스위치·시험만 제거 대상으로 한정 | 주로 소스와 유지보수 비용. 일반 제품에서 이미 제외 |
| 과거 native C search | 현재 Rust 제품 구성은 `native-c-core`를 사용하지 않음. 참조/진단 소비자는 남음 | runtime search와 FFI data/ABI 및 독립 oracle의 사용처를 분리해 판단 | `core-c` 전체 삭제로 일괄 계산하지 않음 |
| Rust Legacy Cover | 현재 `CoreExecutor`가 실제 호출하는 제품 경로 | 기능 계약이 다른 활성 기능으로 분류 | `legacy`라는 파일명은 삭제 근거가 아님 |
| Python management history | 의도적으로 보관한 과거 구현이며 현재 실행 entrypoint가 아님 | 실행 경로와 기록을 구별 | Rust 분석 엔진 축소 대상이 아님 |

WebGPU는 완전히 도달 불가능한 코드가 아니다. 현재 backend 선택에는 CPU,
GPU/Hybrid, 그리고 런타임이 가능하고 필요 미노 수가 7 이상이면 GPU를 검토하는
Auto 경로가 있다. 반면 extended PC는 CPU/Auto를 요구한다. 따라서 삭제는
제한적인 기존 CLI 기능의 의도적인 지원 종료이며, 요청 계약도 함께 정리해야 한다.

업데이트 시점도 구분한다. 이 검토 SHA에서 GPU 기하 backend의 마지막 변경은
2026-09-06의 [87f2b2ac](https://github.com/daejunnom/Clearra/commit/87f2b2ac1c057984455b4f4d71ec0f6c1231e060)인 반면,
Rust WebGPU adapter는 2026-11-21의
[f1a5d19c](https://github.com/daejunnom/Clearra/commit/f1a5d19ca4bd74f9656eb22796a6b02bb5cb4671)
등에서 routing/custody 보수를 받았다. 날짜는 Asia/Seoul 기준이다.
제품 지원 범위와 실제 호출 관계가 정리의 주된 근거다.

근거: [backend selection](../../crates/clearra-core-executor/src/backend/wasm_cpu_search_backend.rs),
[CoreExecutor](../../crates/clearra-core-executor/src/core_executor.rs),
[live Legacy Cover](../../crates/clearra-core-executor/src/service/rust_legacy_cover.rs),
[C source manifest](../../core-c/cmake/source_manifest.cmake),
[unavailable C GPU worker](../../core-c/src/gpu/gpu_worker_unavailable.c),
[postprocess features](../../crates/clearra-postprocess/Cargo.toml).

### 2.4 정리 순서와 호환성

먼저 실제 배포 feature에서 GPU를 제거하고 CPU 웹 시작의 adapter 대기를 없앤다.
그 다음 명시적 GPU/Hybrid CLI 요청, warmup/inventory, GUI schema와 protocol
잔여 항목을 정리한다. 과거 요청에는 지원 종료를 명시하는 진단을 반환하고,
GPU 실행으로 표시하면서 CPU를 실행하는 동작은 만들지 않는다.

공개 ABI 호환이 필요한 entrypoint는 짧은 unavailable stub으로 유지하거나
계약 version을 올려 함께 제거한다. 이 호환 entrypoint가 GPU crate·shader·
device 초기화를 dependency로 다시 끌어오지 않도록 한다. 의미 있는 구현의
최종 사용처가 사라진 뒤 `clearra-webgpu`, `clearra-postprocess-gpu`, feature
전파와 GPU 전용 vendor patch·lockfile을 정리한다. 공유 vendor directory의
일괄 삭제는 범위에 포함하지 않는다.

실제 구현 후 비교 대상은 release CLI, Desktop Rust host, Discord가 실제로
가져가는 CLI, CPU WASM이다. GPU 지원 제거 여부만 달리하고 나머지
target·release 최적화·strip·feature·toolchain 조건을 고정하여 파일 bytes,
executable/code section, dependency 집합을 비교한다.
브라우저는 GPU adapter 호출 유무와 엔진 준비 시간도 확인한다. CPU 탐색 시간,
정확한 결과, import/export 계약, 실제 배포 provenance를 함께 확인한다.

## 3. 새 기능의 사용자 의미와 첫 시제품 범위

가칭은 **한 가방 공통 필드 찾기**다. 사용자가 초기 필드를 입력하면,
각 가방 순서에 맞춰 구축 방법을 선택하여 도달할 수 있는 최종 필드들을 찾는다.
배치된 미노의 색칠·경로가 달라도 실제 종착 점유 필드가 같으면 같은 결과다.

| 항목 | 첫 시제품의 제안 기준 |
| --- | --- |
| 초기 입력 | 기존 필드 편집기/CTK3/Fumen adapter에서 받은 10열 점유 필드. 현재 forward가 검증하는 높이 1..=24를 사용 |
| 공급 | 새 표준 7-bag 한 개, 모든 순서 5,040개, 균등 가중치 |
| 배치 길이 | 기본 `WithinBag`: 주어진 순서와 Hold를 따라 1..=7개 잠금 후 종료 가능. `ExactLocks(7)` 옵션도 같은 탐색의 종료 조건으로 지원 |
| Hold | 기존 선택을 반영. 처음에는 빈 Hold. 중간 종료에서는 Hold/남은 공급을 남길 수 있고, 7개 소진은 기존 finite-window held-tail 계약 사용. 8번째 조각 차용 없음 |
| 도달성 규칙 | 현재 forward의 선택된 kick profile, sky-entry 및 inside-field-lock 분석 계약. 고정 spawn/top-out 보장은 별도 검사·검증 필요 |
| 행 삭제 | 실제 잠금마다 적용. 초기 full-row 처리도 기존 forward의 정규화 계약을 사용 |
| 성공 단위 | 실제 행 삭제 후 anchored occupancy. 색상·구축 순서·tiling은 상세 증거 |
| 대칭 | 기본 Auto. 초기 필드가 대칭이면 원본/좌우 반전 목표 family의 큐 합집합 사용 |
| 정보 가정 | `FullQueueOracle`: 각 완전한 큐에 성공하는 구축이 하나 이상 있는지 확인 |
| 기본 출력 | 100%로 확정한 필드/family, 전체 열거 상태, 제한된 대표 구축 |
| 상세 출력 | 선택한 큐의 witness, 필요할 때 각 방향의 정확한 coverage |

초기 필드 모양만으로 현재 가방 잔량이나 초기 Hold를 추론하지 않는다.
‘한 가방’을 정확히 7 locks로만 해석하면 미노 종류가 달라지는 부분 구축을
놓칠 수 있으므로, 첫 시제품부터 종료 정책을 query에 명시한다. 기본 허용 잠금
수는 D={1,...,7}, 전체 소진 옵션은 D={7}이다. 0개 배치 상태를 자동 정답으로
내보내지는 않지만, 실제 배치·행 삭제 후 초기 필드와 같아진 결과는 적법한 결과다.
WithinBag에서는 큐마다 다른 허용 잠금 수로 같은 필드에 도달해도 합집합에 포함한다.
이는 필드만의 100%이며, 그때 남은 공급/Hold까지 같다는 뜻은 아니다. 후속 연계
검산에는 witness의 실제 공급 상태를 넘긴다. 종료 깊이만큼 공급 큐를 잘라
held-tail을 일찍 발동하지 않고, 원래 7개 공급을 유지한 채 종료 여부만 판단한다.

현재 가방의 일부 잔량에서 시작하는 입력, 초기 Hold가 채워진 입력, 여러 가방,
관측이 제한된 온라인 정책, 모든 구축 출력은 별도 공급/종료 계약을 정의한 뒤
확장할 수 있다. 시제품의 탐색 높이는 compact PC 한계에 맞춰 자르지 않는다.
1~7을 서로 다른 크기별 solver로 구현하지 않고 한 커널의 terminal predicate로 처리한다.

## 4. 확률: 구축 경로의 합집합과 가방 순서 전체 충족

초기 필드를 B, 한 가방 순서 집합을 Q, 허용 잠금 수 집합을 D라 한다.
큐 q에서 D에 속한 잠금 수 후 적법하게 종료할 수 있는 실제 필드 집합을
R_B^D(q)라 하고, 아래에서는 D가 고정됐음을 전제로 R_B(q)로 줄여 쓴다.
균등 fresh bag에서 |Q|=7!=5,040이다. 중간에 종료해도 확률의 분모는 원래
완전한 가방 순서 universe다. 길이가 다른 prefix를 동일 가중치로 다시 세지 않는다.

고정 방향의 필드 F에 대해

\[
C_F=\{q\in Q:F\in R_B(q)\},\qquad P(F)=|C_F|/5040.
\]

같은 F에 도달하는 구축 v들의 coverage를 C_v라 하면

\[
C_F=\bigcup_{\operatorname{terminal}(v)=F}C_v.
\]

따라서 각 큐에 대해서는 여러 경로의 OR, 큐 전체에 대해서는 AND다.
`∀q ∃구축`을 확인하며, 모든 큐가 같은 tiling/같은 미노 배치 분해를 사용해야
하는 조건으로 바꾸지 않는다.

설명용 4-큐 universe에서 A가 {q1,q2}, B가 {q2,q3}을 처리하면 각각 50%라도
같은 필드의 합집합은 75%다. 이는 실제 Tetris fixture의 측정값이 아니라
중복 집계 규칙을 설명하는 작은 집합 예다.

성공률은 경로 수를 분모로 삼지 않는다. 원래 같은 가방 순서에 속한 성공은
한 번만 세며, 실패/미검산 큐를 제외해 분모를 줄이지 않는다. 100% 판정은
반올림된 실수 표시가 아니라 정확한 universe 포함 여부로 한다.
5,039/5,040은 100%가 아니다.

coverage를 병합할 때는 동일한 pattern-universe ID, weight-model ID,
pattern count와 실행 계약을 확인한다. 기존
[PatternBitSet](../../crates/clearra-coverage/src/pattern/pattern_bitset.rs),
[aggregation](../../crates/clearra-coverage/src/reducer/pattern_coverage_aggregation.rs),
[universe guard](../../crates/clearra-coverage/src/universe/coverage_universe_guard.rs)를 재사용한다.

공급 universe는 기존 공개 API인 `PatternUniverseMaterializer::standard_7_bag`와
`MaterializedPatternUniverse::write_sequence_at`으로 얻는다. 내부 전용
`Standard7BagSequenceSpace`를 새로 공개하거나 순열 generator를 복제하지 않는다.
현재 `clearra-forward-search`의 coverage 의존성은 dev-dependency이므로 production
경로에서 직접 사용할 경우 일반 dependency로 옮기는 manifest 변경을 포함한다.

근거: [supply materializer](../../crates/clearra-supply/src/pattern_universe/pattern_universe_materializer.rs),
[ranked sequence API](../../crates/clearra-supply/src/pattern_universe/materialized_pattern_universe.rs),
[forward dependencies](../../crates/clearra-forward-search/Cargo.toml).

## 5. 자동 대칭의 의미와 계산 재사용 조건

초기 필드가 대칭이고 Auto가 활성화되면

\[
\Phi(F)=\{F,M(F)\},\qquad C_{\Phi(F)}=C_F\cup C_{M(F)}
\]

를 사용한다. 사용자에게는 ‘좌우 방향 중 선택하면 100%’인 결과로 표시한다.
고정 방향 옵션은 ‘이 방향으로 100%’를 요구한다. 자기 대칭인 F는 family
원소가 하나이므로 중복 결과를 만들지 않는다.

기존 Build는 base의 대칭 여부를 검사하고 원래 target과 반전 target을 같은
원래 큐 universe에서 각각 검산한 뒤 합친다. 새 기능도 이 의미를 유지한다.
필드 key를 `min(encode(F), encode(M(F)))`로 canonicalize하는 것은 출력 묶음의
정의이며, 물리적 이동 증거를 자동 복제한다는 뜻이 아니다.

표준 SRS의 I 킥에는 좌우 비대칭이 있다. 따라서 초기 필드 대칭만으로 한쪽
탐색 결과를 복사하거나 확률을 두 배로 만들 수 없다. 실제 forward 결과를
family로 묶거나 두 목표의 도달성을 독립 검산하면 이 문제가 없다.

계산 자체를 미러 재사용하려면 보드, J↔L/S↔Z, 회전 상태, CW↔CCW, Hold,
큐 rank, spawn/입장 조건, top-out과 ordered-kick의 순서까지 포함한 전이
동형을 검증해야 한다. 인증된 profile에 한해 queue 비트 순열을 사용한다.
이 경우에도 고정 방향 F의 성공과 미러 불변 family의 성공은 서로 다른 계약이다.

Family coverage가 100%가 되는 즉시 추가 경로 탐색을 멈추면, 원래 방향과
반대 방향 각각의 coverage는 미완료일 수 있다. 기본 빠른 모드는 family만
정확하게 확정하고 방향별 수치는 미완료 하한으로 표시하거나 생략한다.
방향별 정확한 확률과 교집합은 별도 상세 계산으로 완료한다.

근거: [Build field](../../crates/clearra-problem/src/query/build_probability_query.rs),
[기존 symmetry merge](../../crates/clearra-core-executor/src/backend/wasm_cpu/build_probability.rs),
[GUI mirror 선택 검증](../../packages/clearra-ui/test/buildProbabilityMirrorSelection.test.mjs),
[Hard Drop SRS](https://harddrop.com/wiki/SRS).
Hard Drop의 [Interchangeable Shapes](https://harddrop.com/wiki/Interchangeable_Shapes)의
Hearts 예는 서로 다른 미노 분해를 같은 형상으로 묶는 동기를 설명한다.
특정 페이지의 예시가 모든 초기 필드의 구축률을 대신 증명하지는 않는다.

## 6. 기존 구현 재사용: 계산과 제품 계약을 구별

| 기존 구현 | 공유할 계산 | 새 기능에 필요한 차이 |
| --- | --- | --- |
| Forward reachability | 실제 보드·미노에서 합법 잠금 위치 | `(retain_rotation_evidence, measure_immobility)=(false,false)`로 필요한 물리 계산만 수행 |
| Forward board | 잠금, 실제 행 삭제·압축, 전체 보드 표현 | 최종 `[u64;4]` occupancy를 결과 key로 수집 |
| Forward 공급 | 현재 미노/Hold 선택, finite-window held-tail | 점수 상태와 분리한 공급 전이를 같은 계산으로 공유 |
| Forward 병렬 실행 | coordinator/worker, task/result transport, 취소 | field-only 작업과 작은 결과 payload 연결 |
| 표준 7-bag 공급 | 순열 rank 및 sequence space | queue ID를 사용하고 각 상태에 7개 문자열을 반복 보관하지 않음 |
| Coverage | 동일 universe의 OR와 확률 집계 | 같은 종착 필드의 모든 구축 증거를 합친 뒤 100% 판정 |
| 고정 target Build | 알려진 논리 target template의 구축 검산 | 임의 종착 필드 검산기로 직접 사용하지 않음 |
| Setup Finder | 기존 PC 기반 setup 목록/표시 참고 | 초기 점유 필드와 새 field-union 계약은 전용 검색에 연결 |

### 6.1 Build target은 행 삭제 후 terminal과 다름

`BuildProbabilityField::target_board()`는 `base.union(target)`이고,
`target_piece_count()`는 target 셀 수/4다. `compact_final_board_mask()`는 그 뒤
행 삭제를 적용한다. compact Build는 추가 논리 셀에 대해 geometry를 생성한다.

따라서 최종 필드 F에서 초기 필드 B를 뺀 `F \ B`를 Build target으로 넣는
것만으로 새 기능이 되지 않는다. 초기 블록이나 새 블록이 지워질 수 있고,
여러 논리 template·삭제 이력이 같은 terminal F로 합쳐질 수 있다.
완전한 inverse-clear-history adapter 없이 특정 template 실패를 F 전체의
불가능 증거로 사용하면 안 된다. 시제품의 membership 검사도 실제 forward로 한다.

### 6.2 Setup Finder의 board dedup은 coverage union이 아님

현재 `SetupSearchQuery`에는 board size가 있지만 임의 초기 점유 board 입력은
없다. 기본 setup budget과 다음 가방 차용 정책도 fresh 7-bag와 다르다.
`SetupShape`는 board와 placement set, deleted rows를 보유하고, 결과 조립의
`retain_best_setup_state_per_board`는 정렬된 목록에서 같은 board의 첫 항목을
남긴다. 여러 state의 coverage를 합집합으로 만드는 함수가 아니다.

새 기능은 실제 terminal key에 대해 모든 성공 큐를 먼저 합친다. 기존 ranked
setup의 의미를 조용히 바꾸지 않고, 필요한 제품 표시와 물리 계산만 공유한다.

### 6.3 DamageAtLeast(0)로 우회하면 불필요한 비용이 들어옴

현재 forward의 모든 모드는 `preserves_all_paths()`이며, `expand_search_node`는
spin/scoring evidence, `TetrioDamageProfile`, combo/B2B/damage 상태와 trace를
처리한다. 새 기능의 기본 목적에는 최종 필드 존재성과 큐 coverage가 필요하다.

field-only 상태는 실제 board, active 미노, 공급 cursor/남은 공급, Hold, 배치 수와
실행상 필요한 Hold 상태를 사용한다. rule/height/terminal-supply 정책은 request
소유권에 묶는다. 추가 제약이 없는 시제품에서는 점수·combo·B2B·전체 경로 DAG를
생성하지 않는다. 같은 의미 상태의 대표 하나로 후속 도달성을 계산한다.

WithinBag의 유효한 중간 종료를 7개 전체 배치 가능성으로 제한하지 않는다.
기존 탐색의 남은 길이·완주 관련 가지치기를 그대로 가져오지 않고, 허용 종료
깊이 D에 맞춰 적용한다. 허용 종료 깊이는 도달성 검사가 승인한 잠금과 행 삭제
결과에만 적용한다. 새 종료 정책으로 실패한 잠금을 성공으로 바꾸지 않는다.

새로운 크기별 solver를 추가하지 않는다. 기존 reachability 내부의 1/2/4-word
특수화는 공통 물리 커널의 표현 최적화이며, 이를 삭제할지는 별도 속도·코드
크기 비교가 필요하다. 현재 기획은 같은 kernel을 공유하는 단일 field 탐색이다.

근거: [forward query](../../crates/clearra-forward-search/src/query.rs),
[forward search](../../crates/clearra-forward-search/src/search.rs),
[board](../../crates/clearra-forward-search/src/board.rs),
[reachability](../../crates/clearra-forward-search/src/reachability.rs),
[Setup query](../../crates/clearra-problem/src/query/setup_query.rs),
[Setup Finder](../../crates/clearra-core-executor/src/backend/wasm_cpu/setup_finder.rs).

### 6.4 경로 보유를 줄여도 제품 변환에서 비용이 다시 생길 수 있음

기존 forward 응답은 `wasm_command_runtime.rs`에서 outcome/path 전체를 WASM
DTO로 변환하고, `json_event_envelope.rs`에서 전체 배열을 JSON으로 작성한다.
`ForwardSearchResult.svelte`의 카드/리플레이 batch 준비는 전체 outcomes를
받은 뒤 이루어진다. UI가 나눠 그린다는 사실만으로 엔진 보유량, DTO 복사,
직렬화와 worker 전송 비용이 줄어들지는 않는다.

새 기능은 field-only typed payload를 별도로 두고 실제 결과 전달도 작은 page로
나눈다. 기본 payload에는 필드 key·점유 셀·100% 증명 상태·전체 열거 상태를
담고, 선택한 큐의 witness만 필요할 때 계산한다. 기존 forward의 전체 경로
배열로 다시 변환하지 않는다. 필드 R개의 명시 출력/보관 비용 자체는 남으므로,
page 표시와 전체 보관량을 따로 계측한다. 저장·예산 한계로 완료하지 못한
세션은 전체 열거 미완료로 표시한다.

근거: [WASM DTO 변환](../../crates/clearra-wasm/src/wasm_command_runtime.rs),
[JSON 변환](../../crates/clearra-wasm/src/json_event_envelope.rs),
[Forward 결과 UI](../../packages/clearra-ui/src/lib/workspace/ForwardSearchResult.svelte).

### 6.5 현재 forward의 진입 모델은 고정 spawn 모델이 아님

`ReachabilityTemplate::compile`은 `state.y >= height`인 valid state들을
`sky_seeds`로 만들고, 각 seed에서 도달성을 탐색한다. 결과 잠금은
`lock_inside_field && grounded`로 제한한다. `next_active`는 공급/Hold를 선택하며,
현재 `expand_search_node`는 이때 다음 미노의 고정 spawn collision을 검사하지 않는다.

따라서 첫 시제품은 기존 sky-entry/inside-field-lock 분석 계약의 필드 존재성을
검산한다. 허용 깊이에서 잠금·행 삭제 직후의 occupancy를 수락하고, 더 탐색할 때
다음 공급과 도달성으로 진행한다. UI와 응답에는 ‘Clearra 분석 규칙 기준 100%’를
표시하고 도달성 계약을 query/cache/증명 identity에 포함한다.

실제 게임의 고정 spawn까지 보장하려면 진입 위치·회전 상태, Hold 시 진입,
잠금과 행 삭제 및 block-out 판정 순서를 별도 실행 계약으로 연결하고 작은 경계
fixture로 검증해야 한다. 기존 이동·kick 그래프를 공유하되 진입 seed와 실패
판정이 그 계약을 따르게 한다. 7번째 이후의 미제공 조각을 차용하는 의미로
확장하지 않는다. 낮은 필드에서 두 모델이 같을 수 있어도 임의의 높은 초기
필드 전체에서 동등성이 검증됐다고 가정하지 않는다.

근거: [진입 seed와 잠금 조건](../../crates/clearra-forward-search/src/reachability.rs),
[공급 선택과 잠금 처리](../../crates/clearra-forward-search/src/search.rs).

## 7. 100%를 먼저 활용하는 탐색 알고리즘

### 7.1 기준 큐에서 모든 후보를 얻을 수 있는 이유

고정 방향의 정답 집합은

\[
U(B)=\bigcap_{q\in Q}R_B(q)
\]

이고, 임의의 기준 큐 q0에 대해 `U(B) ⊆ R_B(q0)`다. 따라서 기준 큐의 모든
종착 필드만 생성해도 100%인 필드를 하나도 놓치지 않는다.

대칭 family 모드에서도 모든 큐에서 family의 한 방향에 도달할 수 있다면
q0에서도 최소 한 방향이 생성된다. 기준 큐의 terminal들을 canonical pair로
묶으면 모든 100% family가 후보에 포함된다. 이 완전성 증명은 kick 대칭성을
가정하지 않는다.

### 7.2 실행 단계

기준 큐를 하나 선택하고 기존 물리 커널로 최대 7개까지 탐색하며, 허용 잠금 수
D에 도달할 때마다 그 board를 terminal 후보로 수집한다. 중간 깊이에서 후보를
수집해도 더 깊은 필드 후보를 얻기 위해 자식 탐색을 계속한다. 현재 board 후보가
어떤 큐에서 탈락해도 그 seed 부분트리의 다른 종착 필드까지 탈락시키지 않는다.
생성한 terminal은 작은 bounded batch로 검산에 바로 넘긴다.
전체 seed 집합이 메모리에 준비될 때까지 검산과 결과 표시를 미루지 않는다.
결과 key를 dedup한 뒤 다른 큐에 대해 해당 field/family의 도달성만 확인한다.
한 큐에서 한 적법 witness를 찾으면 그 큐의 membership은 확정된다.
같은 큐의 나머지 구축을 기본 모드에서 모두 열거할 필요는 없다.

어느 한 큐를 완전히 검산해 후보의 모든 허용 방향에 도달할 수 없음을 확인하면
후보를 즉시 제거한다. 자주 후보를 탈락시키는 큐를 다른 후보에서도 먼저 검사한다.
이 통계는 작업 순서만 바꾸고, 검산 없이 후보를 제거하는 근거로 쓰지 않는다.

같은 큐가 여러 후보에 필요할 때는 작은 candidate batch가 같은 이동 결과와
정확한 의미 상태 탐색을 공유할 수 있다. 큐별 전체 reachable set을 매번
물질화하는 대신 아직 필요한 목표에 대한 membership을 먼저 찾는 정책을 비교한다.
모든 batch 목표를 찾으면 그 큐의 탐색은 조기 종료할 수 있고, 빠진 목표를
실패로 확정하려면 남은 탐색의 완전 종료 또는 정확한 불가능 증거가 필요하다.

대기 batch가 차면 seed continuation을 계산 pool에 되돌려주는 협력 yield로
검산에 작업 기회를 준다. 모든 producer가 계산 permit을 쥐고 대기하는
구조는 피한다. 이 streaming은 첫 결과 지연과 대기 메모리를 줄이는 정책이며,
seed 전수 생성 자체의 최악 작업량을 없애는 증명은 아니다.

반례가 확정된 key는 exact cache로 기억한다. 메모리 압력 때문에 이 cache의
항목을 퇴거하고 재등장 시 다시 검산하는 것은 안전하며 중복 계산만 늘어난다.
Bloom filter의 positive만으로 후보를 버리거나, 예산 초과 때 미검산 terminal을
버린 뒤 전체 완료로 보고하는 방식은 사용하지 않는다. 전체 완료에는 seed
열거 종료와 모든 대기 후보의 판정 종료가 모두 필요하다.

```mermaid
flowchart TD
    A["기준 큐의 모든 종착 필드"] --> B["필드 또는 미러 family 묶기"]
    B --> C["미검산 큐의 목표 도달성 확인"]
    C -->|"성공 witness"| D{"모든 큐 확인?"}
    D -->|"아직"| C
    D -->|"완료"| E["100% 결과 확정"]
    C -->|"완전 검산 후 불가능"| F["후보 제거"]
    C -->|"취소·예산 종료"| G["미완료로 보존"]
```

### 7.3 물리적 부분 상태에서 허용되는 가지치기

이미 성공한 큐 집합을 L, 아직 탐색할 branch가 기여할 수 있는 큐의 안전한
상한을 U_i라 하면, `L ∪ ⋃U_i`가 전체 Q를 포함하지 못할 때 후보를 제거할 수
있다. 상한은 모든 실제 성공을 포함해야 하며 미생성 tiling·미검산 branch를
임의로 빼서는 안 된다.

부분 상태의 현재 성공 큐 비율이 100% 미만이라는 이유로 상태를 버리지 않는다.
다른 큐 prefix나 다른 tiling이 나중에 같은 terminal에서 coverage를 보완할 수 있다.
같은 이유로 각 tiling 하나하나에 100%를 요구하지 않는다.

목표 F, 현재 board S, 남은 배치 r, 보드 폭 W에서 cell 보존식

\[
|F|=|S|+4r-W\ell
\]

의 정수·비음수 삭제 행 수와 정확한 행 삭제 한계는 기본 필요조건으로 쓸 수 있다.
WithinBag에서는 허용 종료 깊이가 주는 여러 r 중 적어도 하나가 이 필요조건을
만족하는지 검사한다. 특정 r 하나의 실패를 나머지 종료 깊이까지 확대하지 않는다.
행 삭제가 허용될 때 `S ⊆ F`를 요구하면 지워질 블록 때문에 적법한 구축을
잃는다. APDP/기존 prefix 증거도 원래 논리 template과 삭제 frame에 대한 적용
조건을 만족할 때만 재사용하며, 임의 terminal target의 충분조건으로 확대하지 않는다.

## 8. 병렬화·메모리·결과 보유 정책

seed 탐색과 candidate/queue 검산은 서로 다른 단계지만 같은 논리 CPU 예산을
사용한다. 계산 worker 수는 환경의 논리 프로세서 수로 자동 설정하고, 생성된
worker는 바로 작업에 투입한다. 요청/UI 스레드는 실행·중단·표시를 담당하며
탐색 계산에 참여하지 않는다. seed의 초기 배치 branch도 작업 단위로 나눌 수 있다.

새 UI 요청은 `automaticWorkerAuthority(snapshot, true)`를 명시한다. 공통 helper의
기본 `useAllLogicalProcessors=false`에 맡기면 전체 CPU 사용 요구와 달라질 수
있다. native 요청도 같은 자동 전체 정책으로 구성하고, 다른 기능의 공통 기본값을
함께 바꾸는 작업과는 구별한다. worker 수를 줄여 메모리 초과를 감추지 않는다.

native에서는 기존 coordinator/worker 및 compute-owner 경계를 사용하고,
Web은 분산 준비와 worker runner까지 연결한다. 현재 App의 일반 WASM command
호출과 `prepare_distributed_forward_search`는 별도 경로다. 기존 분산 준비와
`clearra-wasm/src/distributed_runtime.rs`의 분류는 Damage/SpinFinder/Ren만
match하므로 새 command를 추가할 때 두 경계를 함께 확장한다. App 쪽만
추가하고 Web 분산 연결을 완료했다고 판단하지 않는다. 이는 현재 GUI가 항상
직렬이라는 뜻이 아니다.

큐 bitmap 하나의 순수 payload는 79 u64, 632바이트다. 마지막 word의 유효
비트는 48개다. 중간 상태 100만 개에 매번 붙이면 bitmap만 632MB가 되므로,
기본 설계는 고정 큐 상태 탐색과 terminal 후보 검증을 분리한다. queue ID와
candidate 상태를 사용하고 필요한 후보의 coverage만 보유한다. 실패한 후보는
반례 큐와 진단만 남길 수 있고, 모든 큐를 확인한 후보는 full-universe 증거로
표현할 수 있다.

보드별·미노별 movement 결과는 bounded cache로 공유하되 rule/height와 evidence
mode를 owner에 결속한다. 목표 도달성의 실패 memo는 목표 field/family 또는
정확한 batch 목표 집합, 공급 상태, 종료 정책 D와 rule 계약에 귀속시킨다. 같은 물리 상태가
F에는 실패해도 G에는 성공할 수 있으므로 목표 독립 movement cache와 실패
memo의 공유 범위를 구별한다. worker별 대형 목표 집합 복제, 상태별 전체 큐 문자열,
모든 경로의 부모 목록, 반복 전체 sort/hash를 기본 비용으로 만들지 않는다.
진행 결과는 작은 batch로 합치고, gallery에 필요한 key와 summary를 전달한다.
상세 witness는 선택한 큐에 대해 생성한다. 이미 출력한 결과의 중복 방지는
정확한 field/family key와 결과 저장소의 index로 유지한다.

취소나 자원 중단은 `unknown/incomplete`이며 실패 반례로 저장하지 않는다.
이미 100%를 확정한 결과와 전체 목록의 열거 완료 여부를 분리한다.
이 구분은 제품 결과에도 유지한다.

근거: [parallel coordinator](../../crates/clearra-forward-search/src/parallel.rs),
[native forward host](../../crates/clearra-app/src/native_forward_execution.rs),
[distributed forward host](../../crates/clearra-app/src/distributed_forward_execution.rs),
[WASM distributed dispatch](../../crates/clearra-wasm/src/distributed_runtime.rs),
[UI worker authority](../../packages/clearra-ui/src/lib/wasm/hostCapabilitySnapshot.ts).

## 9. 제품 화면과 응답 계약

기존 공통 `WorkspaceBoardEditor.svelte`의 forward mode로 초기 필드를 편집하고,
고정 목표 구축 확률과 공통 필드 찾기를 구별한다. 기존 Build 전용 편집기는
target layer를 기본 선택하므로 그대로 연결하지 않는다.
새 화면은 초기 필드, 분석 규칙, Hold, 대칭 Auto/고정 방향,
실행·중단과 결과 gallery를 제공한다. 입력 field가 대칭일 때 자동 대칭 포함이
활성화됐음을 결과 제목에 표시한다.

결과 card는 최종 점유 필드, 원본/미러 표시, ‘한 가방 전체 큐에서 가능’ 상태,
대표 구축 접근을 제공한다. 내부 candidate key나 ABI 세부 정보는 일반 화면에
노출할 필요가 없다. 사용자에게 중요한 완료 상태는 두 가지다.

| 표시 | 의미 |
| --- | --- |
| 이 필드/family 100% 확인 | 전체 5,040개 큐의 성공 증거가 완료됨 |
| 전체 필드 탐색 완료 | 기준 큐 후보 생성과 모든 후보의 판정이 완료됨 |

중간에 중단돼도 이미 확인한 100% card는 유효하다. 목록을 전부 찾았다고
표시하지는 않는다. 방향별 정확한 확률을 상세 요청하면 그 계산의 완료 여부도
따로 표시한다. 기본 필드 검색은 모든 구축 수/모든 입력 조작 문자열의 열거를
약속하지 않는다.

공통 AppRequest/AppResponse를 통해 CLI·GUI·Web이 같은 query/session을 사용한다.
가칭 CLI 문법은 `field-discovery`이며 기존 fixed-target `build-probability`의
target 의미를 바꾸지 않는다. 새 command type과 결과 완료성은 host contract에
등록하고, Discord 노출은 동일 CPU 요청을 구성하는 후속 adapter로 연결할 수 있다.

결과 페이지는 기존 `ProductPageSourceOwner`/`ProductPageStore`의 수명·조회·
release 경계를 확장한다. 현재 source variant는 CoveragePortfolio, ParityReport,
PcReplay이므로 FieldDiscovery source를 추가한다. Web은 WASM product-page ABI,
Desktop은 기존 product-page command를 사용하도록 연결한다. 새로운 독립 페이지
framework를 만들 필요는 없다.

이 store의 bounded page cache와 immutable source 보유량은 별개다. source 전체가
메모리에 남아 있다면 page cache가 작아도 총 RAM은 O(1)이 아니다. 시제품은
필드 요약 source와 페이지 cache, 임시 witness를 별도로 계측하고 자원 한계에서
완료성을 보존한다. 아주 큰 전체 출력의 외부 저장/재개는 해당 host의 결과 owner
정책으로 확장하되, 처음부터 미검산 결과를 누락한 채 완전 열거로 보고하지 않는다.

진행 중 결과는 확정 순번으로 추가하고, 페이지가 가리키는 완료된 prefix와
source revision을 명시한다. 매 진행 갱신마다 전체 field 배열을 복사하거나
재정렬하지 않는다. 기존 페이지의 의미와 취소 후 확정 결과의 조회 수명을 유지한다.
상세 witness 재계산에는 작은 query/rule/field 정보만 남기고 탐색 전체의 방문
상태를 결과 owner에 매달아 보관하지 않는다. 기존 coverage portfolio의 후보·
matrix 의미까지 복제하지 않고 source 수명·조회·release 경계만 공유한다.

R개 필드를 모두 인메모리 source에 보유하면 그 자료량에 비례하는 RAM이 든다.
이는 선택한 저장 구조의 비용이며 알고리즘 독립 메모리 하한은 아니다. 스트리밍,
외부 저장 또는 재계산을 허용하면 출력 전체를 동시에 RAM에 보관할 필요는 없다.

근거: [공통 페이지 owner](../../crates/clearra-app/src/portfolio_alternative_store.rs),
[WASM page ABI](../../crates/clearra-wasm-abi/src/lib.rs),
[Desktop page bridge](../../crates/clearra-gui-host/src/desktop_host/desktop_request_bridge.rs),
[Desktop commands](../../apps/clearra-desktop/src-tauri/src/commands.rs),
[공통 board editor](../../packages/clearra-ui/src/lib/workspace/WorkspaceBoardEditor.svelte).

## 10. 구현 작업 순서

다음 파일명 중 신규 파일은 계획상의 이름이다. 기존 계산의 소유권과 실행 비용에
맞춰 모듈 배치를 조정할 수 있으며, 파일 수를 늘리는 것 자체가 목표는 아니다.

### A. 제품에 포함된 지원 종료 기능 정리

- [ ] 수정 파일: `apps/clearra-desktop/src-tauri/Cargo.toml`, `scripts/tools/package-release-cli.sh`, `.github/workflows/release-cli.yml`, `apps/clearra-discord-bot/Dockerfile.current-job-service`, 구현 내용: 실제 배포 feature에서 WebGPU를 제거하고 accepted Discord가 가져가는 release artifact의 CPU provenance를 함께 갱신한다.
- [ ] 수정 파일: `apps/clearra-web/src/workers/clearraWasmRuntime.ts`, `apps/clearra-web/src/workers/BrowserGpuAvailability.ts`, 구현 내용: CPU 엔진 준비의 adapter-probe 대기를 제거하고 GPU 전용 startup/warmup 연결을 정리한다.
- [ ] 수정 파일: `crates/clearra-core-executor/src/backend/wasm_cpu_search_backend.rs`, `crates/clearra-core-executor/src/backend/wasm_cpu/webgpu_search.rs`, `crates/clearra-wasm-abi/src/lib.rs`, `crates/clearra-cli/src/args/execution_backend_aliases.rs`, `crates/clearra-host-contract/src/backend_policy.rs`, `crates/clearra-gui-host/src/desktop_host/backend_warmup.rs`, 구현 내용: GPU/Hybrid 실행·warmup/inventory 지원 종료를 명시하고 공개 ABI 호환 entrypoint의 유지/버전 전환 범위를 정한다.
- [ ] 수정 파일: `Cargo.toml`, `Cargo.lock`, `apps/clearra-desktop/src-tauri/Cargo.toml`, `tools/clearra-pc-artifact/Cargo.toml`, `crates/clearra-core-executor/Cargo.toml`, `crates/clearra-app/Cargo.toml`, `crates/clearra-gui-host/Cargo.toml`, `crates/clearra-cli/Cargo.toml`, `crates/clearra-wasm-abi/Cargo.toml`, `crates/clearra-postprocess/Cargo.toml`, `crates/clearra-webgpu/`, `crates/clearra-postprocess-gpu/`, 구현 내용: 사용처가 해제된 GPU 구현·feature 전파를 제거하고 실제 제품 feature graph를 확인한다. diagnostic tool의 `gpu-backend` 소비자와 루트·Desktop 양쪽 GPU 전용 vendor patch도 정리한다.
- [ ] 수정 파일: `crates/clearra-core-executor/src/backend/wasm_cpu/mod.rs`, `crates/clearra-core-ffi/Cargo.toml`, `core-c/cmake/source_manifest.cmake`, 구현 내용: 폐기된 row-stack 및 native GPU 실험의 전용 항목을 범위별로 정리하고 활성 일반 geometry/APDP·Rust Legacy Cover·필요한 FFI 계약과 구별한다.

### B. 최종 필드 탐색 커널과 정확한 100% 판정

- [ ] 수정 파일: `crates/clearra-forward-search/src/search.rs`, `crates/clearra-forward-search/src/board.rs`, `crates/clearra-forward-search/src/reachability.rs`, 구현 내용: 공급 선택·held-tail·합법 lock·행 삭제를 공통 계산으로 사용하고 field-only 요청에서 점수·spin 증거·전체 경로 보유를 생략한다.
- [ ] 수정 파일: `crates/clearra-forward-search/src/field_discovery.rs`(신규), `crates/clearra-forward-search/src/lib.rs`, 구현 내용: WithinBag/ExactLocks 종료 정책, 실제 terminal key, mirror-family key, seed 전수 생성, candidate membership과 반례 큐 재사용, 완료성을 한 알고리즘으로 구현한다.
- [ ] 수정 파일: `crates/clearra-forward-search/src/field_discovery.rs`(신규), `crates/clearra-forward-search/Cargo.toml`, 구현 내용: 기존 supply의 `PatternUniverseMaterializer`/`MaterializedPatternUniverse`와 coverage의 bitset/aggregation/universe guard를 재사용하여 같은 universe의 성공 큐를 OR한다. full-universe 검사·family/방향별 완료성·대표 witness 정책을 연결하고 production coverage dependency를 명시한다.
- [ ] 수정 파일: `crates/clearra-forward-search/src/parallel.rs`, `crates/clearra-app/src/native_forward_execution.rs`, `crates/clearra-app/src/distributed_forward_execution.rs`, `crates/clearra-wasm/src/distributed_runtime.rs`, 구현 내용: seed와 candidate 검산을 bounded streaming과 협력 yield로 연결하고 native/Web의 자동 전체 worker 실행, 취소, 작은 결과 payload와 계산 owner를 유지한다.

### C. 공통 제품 API와 화면

- [ ] 수정 파일: `crates/clearra-app/src/commands/field_discovery_app_command.rs`(신규), `crates/clearra-app/src/app_command.rs`, `crates/clearra-host-contract/src/app_command_kind.rs`, 구현 내용: 새 command를 공통 요청·응답과 resource budget에 연결하고 개별 100% 증명 및 전체 열거 완료 상태를 분리한다.
- [ ] 수정 파일: `crates/clearra-cli-command/src/web_command_request.rs`, `crates/clearra-cli-command/src/web_command_parser.rs`, `crates/clearra-cli/src/args/cli_command_parser.rs`, `crates/clearra-cli/src/args/cli_parser.rs`, 구현 내용: `field-discovery` 입력과 도움말을 같은 typed query로 lowering하고 초기 필드·Hold·대칭·rule 옵션을 일치시킨다.
- [ ] 수정 파일: `crates/clearra-host-contract/src/product_result_payload.rs`, `crates/clearra-app/src/field_discovery_page_store.rs`(신규), `crates/clearra-app/src/portfolio_alternative_store.rs`, `crates/clearra-app/src/product_capability_result.rs`, `crates/clearra-app/src/product_retention_budget.rs`, `crates/clearra-wasm/src/wasm_command_runtime.rs`, `crates/clearra-wasm/src/json_event_envelope.rs`, `crates/clearra-wasm-abi/src/lib.rs`, `crates/clearra-cli/src/output/app_response_renderer.rs`, 구현 내용: finite field-only payload와 FieldDiscovery page source를 추가하고 기존 결과 owner/조회/release 및 retained-memory 검사를 확장한다. 전체 forward 경로 배열 생성·직렬화로 되돌아가지 않으며 필요 시 witness를 계산한다.
- [ ] 수정 파일: `crates/clearra-gui-host/src/desktop_host/desktop_request_bridge.rs`, `apps/clearra-desktop/src-tauri/src/commands.rs`, `packages/clearra-ui/src/lib/host/clearraDesktopHost.ts`, `packages/clearra-ui/src/lib/wasm/WasmTerminalWorkerController.ts`, `packages/clearra-ui/src/lib/wasm/wasmCommandClient.ts`, `packages/clearra-ui/src/lib/workspace/productResultPager.ts`, 구현 내용: 실제 Web/Desktop 제품 경로에 페이지 조회와 상세 구축 요청을 연결하고 source identity·stale 응답·취소·release를 유지한다. 전체 source 보유량과 전송량을 구별한다.
- [ ] 수정 파일: `packages/clearra-ui/src/lib/workspace/fieldDiscoveryModel.ts`(신규), `packages/clearra-ui/src/lib/workspace/FieldDiscoveryWorkspace.svelte`(신규), `packages/clearra-ui/src/lib/workspace/FieldDiscoveryResult.svelte`(신규), `packages/clearra-ui/src/lib/workspace/workspaceMode.ts`, `packages/clearra-ui/src/lib/workspace/WorkspaceToolRouter.svelte`, `packages/clearra-ui/src/lib/workspace/index.ts`, 구현 내용: 공통 board editor를 재사용하고 초기 필드 입력, 100% field gallery, 대칭 family 표시, 중단/완료 상태, 선택 큐의 구축 상세를 제공한다. 요청에는 자동 전체 worker 정책을 명시한다.

### D. 작은 검증과 실제 비용 비교

- [ ] 수정 파일: `crates/clearra-forward-search/src/field_discovery_tests.rs`(신규), `crates/clearra-app/src/field_discovery_contract_tests.rs`(신규), `packages/clearra-ui/test/fieldDiscoveryModel.test.mjs`(신규), 구현 내용: 아래의 합집합·대칭·행 삭제·Hold·seed 완전성·미완료·worker·페이지 계약을 작은 fixture로 검증한다.
- [ ] 수정 파일: `docs/research/`의 후속 검증 보고서, `build/research/`의 Rust 계측 자료, 구현 내용: 실제 배포 feature의 제거 전후 엔진 크기와 새 기능의 seed/검산/병합/출력 비용을 같은 조건으로 측정해 결과를 기록한다.

## 11. 검증 항목과 채택 기준

| 검사 | 확인할 계약 |
| --- | --- |
| 겹치는 성공 큐 | 50%+50%가 겹침에 따라 75%가 되는 정확한 OR |
| 다른 tiling의 보완 | 개별 구축은 100% 미만이어도 같은 필드의 합집합은 100% 가능 |
| 대칭 family | 각 방향이 100% 미만인 경우의 family 100%, 중복 큐 한 번 집계 |
| 자기 대칭/비대칭 초기판 | 자기 대칭 결과 한 번 출력, 비대칭 초기판에서 Auto 미적용 |
| 비대칭 kick | 표준 SRS 같은 미인증 profile에서 독립 검산 유지 |
| 진입 계약 | 기존 sky-entry 분석 결과를 고정 spawn 보장으로 표시하지 않음. 추가 보장 채택 시 실제 spawn/잠금/행 삭제 경계 검사 |
| 행 삭제 | 다른 삭제 이력이 같은 terminal로 합쳐지고, 현재 occupancy 포함 검사가 적법 경로를 버리지 않음 |
| 종료 정책과 Hold | WithinBag에서 1..=7 locks와 서로 다른 종료 깊이의 합집합, ExactLocks에서 7 locks와 마지막 held piece 소진, 두 경우 모두 원래 7개 공급 유지·8번째 공급 차용 없음 |
| seed 완전성 | 작은 제한 공급·필드의 독립 전수 결과와 seed+반례 결과 집합 일치 |
| bitmap 경계 | 마지막 48비트와 padding, 5,039/5,040 판정 |
| 중단 | 미완료를 실패로 캐시하지 않고 개별 결과/전체 목록 완료성을 구분 |
| cache와 streaming | 반례 cache 퇴거 후 재검산의 정확성, 서로 다른 목표의 실패 memo 분리, bounded 대기열의 진행 가능성 |
| 제품 페이지 | 전체 경로 DTO 생략, page prefix/revision, 취소 후 확정 결과 조회와 release, 요청한 witness만 생성 |
| 실제 제품 연결 | native와 Web 모두 typed query, 자동 worker 예산, 요청 스레드 계산 비참여, 결과 페이지·재생 일치 |

무거운 신규 6L fixture나 이미 알려진 P7P4 100%의 재증명을 계획에 넣지 않는다.
시제품은 먼저 작은 입력에서 출력 계약을 검증하고, 유한 supervisor 안에서
실제 한 가방 입력의 후보 수·시간·메모리를 측정한다.

## 12. 비용과 하한을 해석하는 기준

후보 수 K, seed 생성 비용 T_seed, 후보 F와 큐 q의 membership 비용 T(F,q)에
대해 총 작업량 또는 순차 비용을 설명하는 모델은 대략

\[
T=T_{seed}+\sum_{F\in C_0}\sum_{q\in Q_{tested}(F)}T(F,q)
  +T_{merge}+T_{output}
\]

다. streaming·병렬화한 실제 wall time의 등식은 아니다. 반례를 빨리 찾은 후보는
검사하는 큐 수가 작다. 같은 board의 이동 계산,
큐 prefix 및 후보 batch 재사용이 이 합의 실제 비용을 줄이는 대상이다.
실제 시간에는 seed와 검산의 겹침, worker tail, cache 공유, backpressure 및
출력 병목이 함께 작용하므로 worker 수로 단순히 나누어 제품 시간을 예측하지 않는다.

한 가방 7개는 고정되어 있어 5,040은 상수다. 모든 생존 후보에 독립 탐색
5,040회가 반드시 필요하다는 알고리즘 독립 하한은 없다. 정확한 충분조건과
공통 계산으로 여러 큐를 함께 증명할 수 있다. 시제품의 큐별 membership은
구현 출발점이지 이론상 최적성 주장도 아니다.

최종 필드 R개를 각 b words로 명시 출력하면 최소 Ω(Rb)의 출력 비용이 있다.
모든 구축까지 출력하면 경로 수와 길이에 따른 별도 출력 비용이 추가된다.
여기서 유한한 ‘구축’은 최대 7-lock 배치열 등으로 정의해야 한다. 원시 입력 조작
문자열은 왕복 이동·회전 반복을 허용하면 무한히 많아질 수 있으므로, 모든
입력을 출력하는 기능에는 최단/정규화 경로 같은 별도 동치·종료 계약이 필요하다.
임의 입력의 전체 열거를 일정 초 안에 끝낸다고 약속할 근거는 아직 없다.

우선 측정할 값은 seed 방문 상태와 종착 필드 수, dedup 비율, 후보당 반례까지의
큐 수, movement cache 재사용, 생존 후보 수, 상태/후보/coverage/witness별 최대
보유량, worker tail, 제품 병합·정렬·직렬화 시간이다. GPU 제거 후 줄어든 크기와
새 기능이 더한 크기도 실제 산출물에서 각각 분리한다.

제품 경과 시간은 엔진/worker 준비, 입력·universe 준비, seed, 검산, worker 병합,
결과 source/page projection, 직렬화·전송·파싱, gallery/replay 준비, 취소·release를
구별해 기록한다. 작업 구간이 겹칠 때 단순 합계를 전체 wall time으로 취급하지
않으며 사용자 대기 시간과 worker 작업량을 따로 보고한다. 검색 상태, live result
source, page projection, 임시 JSON buffer와 UI cache의 최대 보유량도 분리한다.

## 13. 정보 범위

이 시제품의 100%는 완전한 큐마다 적법한 구축이 존재한다는 `∀q ∃구축`이다.
제한된 관측에서 같은 관측 이력에 같은 선택을 해야 하는 온라인 보장
`∃관측정책 ∀q`는 별도 계약이다. 기존 `FullQueueOracle` / `VisibleSeven`
표현을 재사용하되, 이 유한 한 가방에서 정보가 모두 드러나는 경우와 더 긴
공급의 제한 관측 문제를 구별한다.

소스 검토본은 exact SHA의 부분 snapshot이며 전체 빌드 checkout이 아니다.
이 문서의 source 사실, 제안한 새 동작, 이후 구현에서 측정할 값을 구분해
기록했다. 지원 종료 정리와 새 기능의 실제 채택은 위 계약과 검증 기준에 따라
후속 구현에서 판단한다.
