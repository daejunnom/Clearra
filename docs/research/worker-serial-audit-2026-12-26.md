# 9워커 실행과 남은 직렬 구간 점검 · 2026-12-26

CLI, 데스크톱, Discord 작업 서비스, 브라우저에서 사용하는 CPU 탐색의 진입점부터 결과 전달까지 소유권과 대기 순서를 추적했다. 아래 순서는 정적 검토에 따른 측정 우선순위다. 이번 문서에서 속도 향상률이나 P7 완주 여부를 추정하지 않는다. 오프라인 테이블 생성기, 관리 도구, 이전 버전의 보관 코드와 테스트 전용 실행기는 제외했다. `clearra-`로 시작하는 Rust 경로의 기준은 `crates/`다.

## 워커 예산과 실행 수

- 네이티브 CLI와 데스크톱 요청은 `clearra-app/src/app_context.rs`에서 `ExecutionControl`에 예산을 한 번 연결한다. 검증, 사전 준비와 결과 조립에도 계산 슬롯을 쓴다. `clearra-core-domain/src/parallel_work.rs`의 `try_for_each_chunk`는 조각 수와 가용 슬롯 수 중 작은 쪽까지 작업을 나눈다. 계산 워커에서 다시 호출할 때는 자신의 슬롯을 재사용한다. 별도 풀을 관리할 때는 `with_compute_coordinator`로 기존 슬롯을 잠시 돌려준다.
- 이 환경은 논리 CPU가 9개다. `clearra-pc-graph/src/request/pc_execution_policy.rs`의 기본 정책은 CPU 1개를 남기므로 이 정책을 쓰는 9워커 실험에서는 전체 CPU 사용 설정도 확인해야 한다. 아래의 9는 실제 승인된 계산 예산이다. 요청 수, 준비된 수, 동시에 유효한 일을 수행한 수는 따로 기록한다.
- 데스크톱의 `clearra-gui-host/src/desktop_host/desktop_request_bridge.rs`는 하드웨어 한도와 워커 정책을 전달한다. Discord의 `apps/clearra-discord-bot/src/job-service/config.mjs`는 공유 가능한 논리 CPU 수를 동시 작업 수로 나눈 몫을 작업별 상한으로 삼는다. `clearra/command.mjs`는 이를 Linux CLI에 전달한다. `runner.mjs`의 단일 워커 호출은 Finesse 기능 확인용이다. 배포 환경의 워커 수는 해당 호스트 기준으로 해석한다.

## 이번 변경과 남은 순서 의존성

| 구간 | 처리 방식 | 남은 제약 |
| --- | --- | --- |
| 네이티브 스핀·데미지·REN | `clearra-app/src/native_forward_execution.rs`에서 첫 워커의 초기 상태 준비와 나머지 워커 생성을 겹친다. 단일 첫 묶음은 바로 소비한다. 다른 워커는 실제로 일을 받을 때 개인 작업 공간을 만든다. | 짧은 입력에도 승인된 9개 슬롯 정책을 유지한다. 작업이 일찍 끝나면 남은 워커는 별도 계산 없이 종료한다. 응답은 모든 스레드의 종료와 오류를 확인한 뒤 반환한다. |
| 고정 큐와 작은 순열 집합 | `clearra-forward-search/src/parallel.rs`는 단계별 결과를 원래 순서로 반영한다. 마지막 생산자가 다른 워커에 종료를 알린 뒤 자기 슬롯에서 최종 결과를 만든다. 점수 하한을 낮춰 재시도하는 단계도 고정 큐와 같은 판정을 쓴다. | 단계 경계의 상태 병합과 다음 묶음 발급은 한 번에 한 워커가 맡는다. 같은 깊이의 미반영 상태 상한은 9워커에서 1,152개다. |
| 큰 순열 집합 | P7의 5,040개 원본 순열을 큐 단위로 동적 분배한다. 큐 안의 결과를 정렬하고 순서가 확정된 큐부터 이어 붙여 끝의 전체 재정렬을 없앴다. 대표값 모드만 워커 내에서 한 건으로 줄여 전송한다. | 미반영 큐는 최대 36개다. 앞쪽의 느린 한 큐가 처리 중이면 다음 결과 확정이 지연될 수 있다. 모든 동점 경로를 요청하면 최종 결과의 크기도 경로 수에 비례한다. |
| 구축·목표 100% | `clearra-forward-search/src/search/discovery.rs`에서 첫 분기를 나눠 각 워커가 후보 필드와 증거를 구한다. 동일 필드는 앞선 분기의 증거로 확정한다. 일반 순열 검색용 풀은 중첩 생성하지 않는다. | 초기 분기 생성 후 일을 나누며 필드 통합은 공용 잠금 아래 수행한다. 첫 분기 수가 작거나 특정 분기에 탐색량이 몰리면 남는 슬롯이 생긴다. |

순열은 길이 6 이상이고 큐 수의 4배가 워커 예산 이하이면 한 큐 내부의 상태를 나눈다. 9워커에서는 1~2개 큐가 여기에 해당한다. 단, 길이 7의 대표값 모드는 큐별 계산을 유지한다. 독립적인 큐는 한 번에 하나씩 전달한다. 고정 큐의 상태 묶음은 네이티브 최대 64개, 브라우저 전송 최대 32개로 끝부분에서 더 작아진다. 이 수치는 작업 분할 기준이며 탐색 가능 길이를 제한하지 않는다.

## 다른 네이티브 경로

`wasm_cpu/`는 네이티브에서도 사용하는 `clearra-core-executor/src/backend/wasm_cpu/`다.

| 기능과 코드 | 직렬 처리 또는 동기화가 남은 곳 | 측정할 개선 후보 |
| --- | --- | --- |
| Build 확률·점수·Finesse의 등록된 호스트 · `clearra-app/src/native_durable_build_probability_execution.rs` | 초기 생산자를 한 슬롯에서 준비하고 워커 생성 루프가 끝나면 작업을 배분한다. 생산자는 9개 슬롯 사이를 이동하며 한 번에 하나만 존재한다. 각 워커의 묶음은 32, 64, 128, 256개로 커진다. 모든 복제본이 초기화되고 생산이 끝난 뒤 개별 워커가 마무리한다. | 첫 생산과 나머지 워커 생성을 겹치되 작업 위임 기록과 메모리 승인을 유지한다. `native_build_probability_execution.rs`의 최종 파티션 처리·병합 시간을 따로 잰다. 같은 파일의 직접 구동기는 테스트 전용이다. |
| 복구 구축 · `clearra-app/src/native_recovery_build_execution.rs` | 입력 집합을 준비한 뒤 전체 워커를 생성하고 첫 생산 요청을 보낸다. 생산은 한 건씩 진행하고 검증은 병행한다. 워커 종료 후 최종 병합한다. | 생산 시작 시점과 마지막 병합 일정을 앞당길 수 있는지 확인한다. 경계 복구의 `boundary_recovery_parallel.rs`는 이미 분할하며 공통 상태 수 한도와 확률 합산 순서를 보존한다. |
| PC 및 타일링 · `wasm_cpu/parallel_search.rs`, `geometry.rs`, `extended_pc_search.rs`, `tiling_parallel.rs` | 분할 가능한 후보 수에 맞춰 활성 수가 결정된다. 명시적 자원 한도의 통합 회계가 필요하거나 분할할 수 없는 기하 계열은 직렬 판정 사유를 갖는다. 확장 보드의 한 단위 인계는 기존 진행 상태를 이어 간다. | 후보별 소요 시간 편차와 마지막 분기 잔량을 잰다. 자원 한도나 원래 순서의 실패 큐 판정을 우회하지 않는다. |
| PC 점수·재생·최소해 · `clearra-app/src/pc_score_postprocess/tiles.rs`, `pc_replay_parallel_manifest.rs`, `portfolio_native_parallel.rs` | 점수 셀 계산은 분할해도 262,144셀 단위 타일 순회와 승자·평균 누적은 차례대로 진행한다. 재생은 개수 계산 묶음별로 동기화한다. 최소해는 분할 결과를 순서대로 확정한다. | 생산과 축약의 중첩 효과를 측정한다. 임시 타일 중복 보유량, 부동소수점 합산 순서, 대표 동점과 재생 해시가 함께 검증 대상이다. |
| Setup·Setup 점수 · `wasm_cpu/setup_parallel.rs`, `setup_finder.rs`, `clearra-app/src/commands/setup_score_app_command.rs` | 그래프가 완성된 뒤 커버리지 조각을 풀고 공용 잠금에서 원래 순서대로 반영한다. 관측 정책은 별도 목표 분할을 지원한다. 점수는 동일한 후속 쿼리를 재사용하며 후보별 커버리지를 차례로 처리한다. | 그래프 준비와 잠금 대기를 분리해 잰다. 후보를 동시 평가할 경우 공통 가중치와 우선순위, 중첩 예산을 유지해야 한다. |
| 스핀 구조·Finesse · `clearra-spin-structure-search/src/build.rs`, `order_coverage.rs`, `minimal.rs`, `clearra-finesse/src/language_parallel.rs` | 스핀 구조는 목표 분할 전 준비와 결과 순서 병합을 한 소유자가 맡는다. Finesse는 비용 벡터와 관측 집합을 나눠 계산한다. 관측 집합 수가 작으면 일부 슬롯만 쓴다. | 큰 목표나 관측 집합 하나의 잔여 시간부터 확인한다. 관측상 같은 상태들이 서로 다른 행동을 선택하도록 쪼개면 원래 문제의 의미가 바뀐다. |

## 브라우저와 출력

- `crates/clearra-wasm/src/distributed_runtime.rs`의 `root_task_parallel`이 참인 PC 루트, 타일링, 전체 높이 타일링, 스핀 구조는 원격 계산 워커에 9개를 배정할 수 있다. 소스가 계산하는 Forward, Setup, 복구 등은 분산 검증 시 소스 1개와 원격 8개로 나뉜다. 별도 관리자는 이 수에 계산 슬롯을 더하지 않는다.
- `apps/clearra-web/src/workers/clearraWorker.ts`의 9는 사전 준비 개수의 상한이다. `DistributedWasmJobRunner.ts`와 `ClearraVerifierPool.ts`는 준비된 워커부터 투입한다. 결과 확정은 `resultCommitTail`로 순서화하고 남은 검증을 비운 뒤 준비된 집합을 마무리한다. 결과 검증·기록과 다음 작업 준비를 얼마나 겹칠 수 있는지 측정할 가치가 있다.
- 브라우저의 Forward 분산 선택은 고정 길이 4 미만, 순열 수와 길이의 곱 6 미만, 100% 탐색을 협력 실행으로 보낸다. Setup 관측 정책도 분산 준비에서 빠진다. `clearra-app/src/commands/continue_app_command.rs`의 로컬 WASM 재개와 Setup 점수의 WASM 후속 계산은 각각 한 인스턴스가 맡는다.
- 대량 출력은 `crates/clearra-cli/src/output/app_response_renderer.rs`와 `crates/clearra-wasm/src/wasm_command_runtime.rs`의 결과별 변환 비용을 계산 시간과 분리해야 한다. 전송량을 줄이는 대표값 모드와 모든 동점 경로 표시를 같은 측정군으로 섞지 않는다.

## 입력 한도와 검증 기준

Forward의 스핀·데미지·REN에서 순열과 긴 큐를 받아들인다. 큐 위치와 원본 순열 번호는 `u32` 범위이며 높이는 1~24행이다. 워커 전송 형식 12에는 확장한 위치, 점수 하한과 대표값 선택이 들어간다. 이전 형식은 거부하므로 소스와 워커를 같은 빌드에서 배포해야 한다.

별도 명령의 표현 한도는 구분해야 한다. `boundary_recovery.rs`는 큐 길이 65,535개, `pc_result_projection.rs`는 PC 점수 원본 65,535개와 패턴 텍스트 1 MiB를 정의한다. `pc_continuation_fields.rs`와 `scenario_app_render_contract.rs`의 고정 개막·간략 재생 경로에는 각각 64개 표현이 남아 있다. PC의 15개와 60개는 보드 표현별 기하 배치 수다. Setup의 4,233,600은 `clearra-problem/src/query/setup_limits.rs`의 기본 패턴 수이며 생성 한도 0은 무제한이다.

실측에서는 같은 입력과 출력 모드로 1워커와 9워커를 번갈아 실행한다. 첫 작업 착수, 마지막 워커 준비, 최대 동시 활성 수, 마지막 작업 완료, 병합 완료, 출력 완료와 최대 메모리를 분리한다. 취소·오류 후에는 모든 워커와 계산 슬롯의 반환도 확인한다. 완료된 큐 수, 빈 결과, 점수, 동점 순서와 재생 증거까지 동일해야 속도 비교에 넣는다.
