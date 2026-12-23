# CPU 제품 정리와 4L 타일링 검증

2026년 12월 23일 · 기준 소스 [8289c4e0](https://github.com/daejunnom/Clearra/commit/8289c4e052b3a7a71ca0f96a526ca0e27e48f208)

## 타일링만 모드가 구축 불가능한 해를 돌려주는 이유

`pc tiling`은 주어진 칸을 채우는 미노 배치를 나열한다. GUI의 Build에서 쓰는 `build-probability --tiling-only`도 배치별로 홀드·큐 순서와 실제 이동을 검증하지 않는다. 따라서 두 모드에서 타일링이 하나 나왔다는 사실만으로 해당 필드를 구축할 수 있다고 판정할 수 없다.

아래는 바닥을 1행으로 본 폭 10, 높이 4의 테스트다. 큐는 `OO`, 홀드는 끈다. 각 O가 원래 필드의 어느 행을 차지하는지 표시했다. 각 초기 마스크의 0인 칸이 목표다.

| 초기 필드 | 왼쪽 O | 오른쪽 O | PC 타일링 | 실제 PC | Build 타일링 | Build 구축 |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| `0xfcffcfcffc` | 1·3행 | 2·4행 | 1 | 0 | 1 | 0 |
| `0xfcff3ff3fc` | 1·2행 | 3·4행 | 1 | 1 | 1 | 1 |

첫 필드에서 왼쪽 O를 놓으려면 2행이 먼저 사라져야 한다. 2행을 채울 오른쪽 O는 3행이 먼저 사라져야 놓을 수 있다. 3행은 왼쪽 O가 채운다. 어느 쪽도 먼저 놓을 수 없다. 대조군에서는 위쪽 O가 3·4행을 먼저 지울 수 있다.

[제품 경로 회귀 테스트](../../crates/clearra-core-executor/src/backend/wasm_cpu/physical_prefix_result_tests.rs)는 두 필드 모두 원래 마스크별 미노 배치와 타일링 수, 검증 여부, 실제 구축 수를 검사한다. 기존 [교차 행 회귀 테스트](../../crates/clearra-core-executor/src/backend/wasm_cpu/prefix_dependency.rs)도 보드 표현이 달라도 같은 의존성을 검출하는지 확인한다.

## 해가 달라지는 지점

| 단계 | 판정 기준 | 타일링만 모드에 미치는 영향 |
| --- | --- | --- |
| Build의 후보 생성 전 | 초기 필드와 목표 칸을 합쳐도 가득 찰 수 없는 행을 미리 지워야만 가능한 투영 제거 | 부분 목표에서는 배치 집합 자체가 달라진다. 완전한 4L PC의 모든 행은 가득 찰 수 있다. |
| Geometry 탐색 중 | 선택한 미노만 고려하고 나머지가 이상적으로 채워진다고 가정해도 선행 행 삭제를 진행할 수 없는지 판정 | 적용 가능한 PC 구축 탐색에서 불가능 표시를 남긴다. 타일링 전체를 달라는 요청에는 이 조건을 걸지 않는다. |
| Geometry 완료 후 | 완성 후보의 배치 순서에 순환 의존성이 있는지 검사 | `pc tiling`은 이 단계 전에 결과를 기록한다. 통과한 후보도 실제 이동과 공급 검증이 남는다. |

[부분 목표 필터의 변경](https://github.com/daejunnom/Clearra/commit/3c7ac12773481202287ad17fbc4faec9b58d65cb)을 확인했다. [8행 예제](../../crates/clearra-core-executor/src/backend/wasm_cpu/build_clear_row_pruning_tests.rs)에서 필터를 끈 참조 카탈로그의 배치 후보가 390개, 적용한 Build 카탈로그가 34개다. 그 후보들로 목표 전체를 덮는 조합은 각각 139,876개와 1개다. 같은 테스트 파일은 빈 4L PC에서 두 카탈로그의 식별 해시, 배치 후보와 세부 투영이 전부 같은지도 확인한다. 이 수치는 기존 필터의 효과이며 이번 정리로 사라진 해 수를 의미하지 않는다.

[과거 T·Z 순환 검사](https://github.com/daejunnom/Clearra/blob/bba41ef3b66d40abae3b6591368403ec530ca3ec/crates/clearra-core-executor/src/backend/wasm_cpu/realization_feasibility.rs#L571-L588), [탐색 중 의존성 검사](https://github.com/daejunnom/Clearra/commit/f900e19d12c88ddace26846684ec75cc4918e5f3), [보드 표현별 순회 통합](https://github.com/daejunnom/Clearra/commit/984a32b079bdcf81414c5c111548920cdca53edf)을 대조했다. 타일링만 모드에서 별도의 폐기된 생성기를 호출하는 경로는 발견하지 못했다.

## 재사용한 계산

[공통 의존성 검사](../../crates/clearra-core-executor/src/backend/wasm_cpu/prefix_dependency.rs)는 지울 수 있는 행을 계산한 뒤, 그 행이 사라지면 놓을 수 있는 미노를 반복해서 추가한다. 미노가 남았는데 더 추가할 수 없을 때만 불가능을 확정한다. 이 계산을 탐색 중인 부분 배치와 완성 후보가 공유한다. 작은 보드는 기존 16비트 행 기여자 표를 유지한다.

부분 배치에서는 아직 고르지 않은 미노의 기여까지 낙관적으로 허용한다. 완성 후보에서는 해당 배치가 차지하는 행만 고려하던 기존 기준을 유지한다. 두 기준을 무조건 같게 만들면 부분 목표에서 판정이 달라질 수 있다. [기존 완성 후보 계산](../../crates/clearra-core-executor/src/backend/wasm_cpu/realization_feasibility.rs)은 테스트에서만 컴파일하고 [대조 검사](../../crates/clearra-core-executor/src/backend/wasm_cpu/geometry_prefix_pruning_tests.rs)로 후보 순서, 원래 번호, 해시, 불가능 표시를 비교한다.

## 제품에서 제거한 지원

- CLI와 Discord 작업 이미지, 데스크톱 빌드, 배포·검증 스크립트에서 WebGPU 검색을 뺐다. 자동 선택은 입력 크기와 관계없이 CPU로 간다. CPU 병렬 탐색은 유지했다.
- 웹 워커의 GPU 어댑터 탐색과 초기화 대기, 데스크톱의 GPU 예열 명령, 장치 목록 조회, 실험용 네이티브 GPU와 GPU 후처리, 전용 드라이버 패치 및 폐기된 row-stack 실험 코드를 제거했다.
- 과거 CLI 요청의 명시적 GPU 대체 허용 여부와 hybrid의 CPU 선택 진단을 유지했다. WASM 구버전 예열 요청은 사용 불가를 돌려준다. C 참조 구현과 ABI 검사, 실제 사용하는 Legacy Cover는 유지했다. [호환성 계약](../gpu-pipeline.md)을 참고한다.
- 진단용 PC 내보내기는 `auto`와 `cpu`를 받는다. GPU 전용 필드를 제거해 네이티브 요약, 배치, 환경 비교 보고서 버전이 각각 3, 2, 2가 됐다. 패밀리 보고서 버전은 유지했다.

## 빌드와 검증

Linux x86-64에서 Rust 1.98.1과 각 소스의 잠금 파일을 사용했다. 일반 의존성은 Linux 릴리스 CLI에서 도달 가능한 패키지를 이름과 버전별로 중복 없이 세었다. CLI 자체를 포함하며 개발·빌드 전용 의존성은 제외했다.

| 항목 | 기존 | 변경 후 |
| --- | ---: | ---: |
| Linux CLI 일반 의존성 그래프 | 129 | 80 |
| 워크스페이스 잠금 파일의 패키지 | 226 | 144 |
| 데스크톱 잠금 파일의 패키지 | 521 | 473 |
| Linux 릴리스 CLI 파일 크기 | 45,713,136 B | 41,413,056 B |

### 실행 파일 크기와 재현 조건

Linux CLI 파일은 4,300,080바이트(약 4.10 MiB, 9.41%) 작아졌다. 실행 파일 전체의 차이이며 이 수치에는 GPU 정리 외의 코드 변경도 들어 있다. 분석 커널 단독 크기, 배포 압축 크기, 실행 시간 변화는 이 측정으로 알 수 없다.

두 빌드 모두 Rust 1.98.1, `x86_64-unknown-linux-gnu`, `--locked --release --package clearra-cli`, 기본 기능 포함, `CARGO_INCREMENTAL=0`, 최적화 단계 3, thin LTO, 심볼 제거, Cargo 빌드 작업 1개를 사용했다. 기존 CLI의 추가 기능은 `wasm-cpu-runtime,webgpu-search`, 변경 후에는 `wasm-cpu-runtime`이다. 기본 설정으로 시도한 기존 빌드에서 `clearra-app` 컴파일이 SIGKILL로 종료됐다. 그래서 비교용 두 빌드 모두 `--config profile.release.package.clearra-app.codegen-units=16`을 적용했다. 나머지 패키지는 저장소 기본값 1을 유지했다. 이 예외는 빌드 명령에만 적용했고 저장소 릴리스 프로파일은 유지했다.

| 대상 | SHA-256 |
| --- | --- |
| 기존 CLI | `6ef7307ef849685bfbc4dfdb2cfa6a3a5367d3c2715db08d06f9cdf9f0bd39d9` |
| 변경 후 CLI | `87fbd840ac38f123cefeac300fed44de331f24ab561a6f6697b0b8e54fc83111` |

두 실행 파일에 위 두 초기 마스크와 대응 목표 `0x300303003`, `0x300c00c03`을 사용했다. `pc tiling`, `pc --count unique`, `build-probability --tiling-only`, `build-probability`를 각각 CPU 워커 1개로 실행해 8쌍 모두 해 개수와 정규화된 해시, 검증 여부 및 제공되는 후보 지표가 일치했다. 교차 예제의 타일링 해시는 `cts1:d981d88b6d2b7960`, 구축 해시는 빈 집합인 `cts1:0000000000000000`이다. 대조군에서는 네 경로 모두 `cts1:e00d44f0860cf450`이었다.

새 실행 파일에서 2L 시작 필드와 4L 시나리오에 대해 CPU·GPU 대체·hybrid의 결과 및 진단을 실제 PowerShell 제품 검사 함수로 비교했다. GPU 장치 255를 지정해도 대체 허용 시 `gpu_kernel_unavailable`이 기록됐다. 대체 금지 시 CPU 결과 없이 `E_BACKEND_GPU_UNAVAILABLE`과 종료 코드 3을 확인했다.

### 확인한 범위

- Rust 엔진 회귀 테스트 33개, CLI 제품 테스트 8개, WASM 명령·ABI 테스트 12개, 의존성 계약 4개, PC 패밀리 내보내기 옵션 검사 2개가 통과했다. WASM 명령과 ABI 테스트는 CI와 같은 16 MiB 테스트 스택을 사용했다.
- 잠금 파일을 유지한 워크스페이스 전체 테스트·예제 컴파일, WASM 타깃 컴파일 검사, CPU 실험·프로파일링 예제 검사, C 참조와 Rust 패밀리 내보내기 타깃 검사, 데스크톱 Cargo 의존성 검사를 통과했다.
- 웹 시작·워커 관련 테스트 13개, UI 계약 테스트 75개, 웹·UI 타입 검사, 릴리스 및 사전 검사 Node 테스트 47개, 활성 아키텍처 검사 8개가 통과했다.
- 기존 WorkerE2E의 PCO 기대값 8개와 Tsar의 큐 출처 기대값 1개가 현재 소스 데이터와 다르다. 워커 전체 검증 성공으로 집계하지 않았다. GPU 성공을 가정하던 코드만 제거했다. 별도로 실행한 비활성 호스트 검사도 WASM 테스트에 있는 C 함수명 문자열을 탐지한다.
- 실제 Windows·데스크톱 설치 파일, 배포 웹 번들, Discord 배포, 전체 릴리스 검증, 대형 입력 성능은 측정하지 않았다. 이 결과만으로 탐색 속도 개선을 주장할 수 없다.
