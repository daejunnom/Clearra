# 2026-12-30 제품에서 분리한 기능

보존 기준은 `65c78fbd38b6ae5c1143d32048c222ae47d6507f`다. 이 디렉터리는 Cargo 워크스페이스, 웹·데스크톱 번들, Discord 명령 등록, 자동 실행 워크플로에 포함되지 않는다. 하위 파일은 당시 경로와 바이트를 유지한다. 개별 파일을 현재 소스에 덮어쓰면 버전이 다른 ABI와 명령 계약이 섞인다. 당시 전체 구조는 기준 커밋에서 볼 수 있다.

| 자료 | 과거 동작 |
|---|---|
| `crates/clearra-pc4-tablebase`, `crates/clearra-{app,cli,wasm,wasm-abi}`, `apps/clearra-web` | PC 및 셋업에서 외부 테이블을 등록하고 조회하는 경로와 전용 시험 |
| `crates/clearra-app/src/build_solution_probability_result/build_v2_facade.rs`, `crates/clearra-host-contract`, `tests/fixtures/contracts` | 색상 목표를 받아 새로운 해법을 생성하는 setup, congruent 및 파생 4개 명령 |
| `crates/clearra-core-executor/src/backend/wasm_cpu` | 이전 단계별 도메인과 셋업 워커 직렬화 |
| `packages/clearra-ui/src/lib/workspace` | 복구 결과가 GIF 재생기를 호출하던 화면, 재생기와 인코더, 테이블 다운로드 UI |
| `scripts`, `.github/workflows` | 외부 테이블 전용 검증과 과거 통합 검사 구성 |

필드의 표시 색, 필수 해법 문서, 지정된 해법 집합 평가, 셋업 탐색, 독립적인 합법 보드 자산, 다른 화면의 경로 GIF는 현재 기능이다. 사용자 저장소에 있는 기존 데이터는 이 소스 보존 작업에서 변경하지 않았다.
