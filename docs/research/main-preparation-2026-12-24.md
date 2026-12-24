# v0.9.2 배포본과 다음 main 반영 후보

2026-12-24 · 준비 브랜치 `codex/prepare-main-pc-20261224` · 버전 미지정

## 기준과 비교 방법

[릴리스 v0.9.2](https://github.com/daejunnom/Clearra/releases/tag/v0.9.2)의 실행 파일은 [기존 배포 작업](https://github.com/daejunnom/Clearra/actions/runs/45660682029)의 보관 압축 파일에서 확인했다.
각 압축 파일의 크기와 SHA-256을 작업 기록과 대조한 뒤, 압축을 푼 실행 파일의 바이트 수와 SHA-256을 릴리스 자산 기록과 대조했다.
세 파일 모두 일치했고 실행 파일 안에 태그가 가리키는 커밋 `ffad39286ae3162dcf052ab624157bd6fa26d869`이 있었다. 실행 파일은 실행하지 않았다.

| 실행 파일 | 작업 산출물 ID | 바이트 | 실행 파일 SHA-256 |
| --- | ---: | ---: | --- |
| `Clearra-CLI-v0.9.2-linux-x86_64` | 15045787634 | 32,800,512 | `81f04c481f1014fef7f4dc9f467a245329924869fba1bec51d654d8beed41411` |
| `Clearra-CLI-v0.9.2-windows-x86_64.exe` | 15046483274 | 37,622,272 | `7b7164fa8bd8773bf7ddd3d7f1d8002005ecacbab4e2f004e1fc958d652da71f` |
| `Clearra-GUI-v0.9.2-windows-x86_64.exe` | 15045924024 | 43,530,240 | `5560ac99ed31fac2f61d5d6708b94ca7e433478c2061aabe3a766be96a2f7828` |

세 실행 파일에서 `wgpu-core-30.0.0`, `webgpu_trust_mismatch_invalid_result`, `compact_pc_failed_queue_memory_projection_unavailable` 문자열을 확인했다.
당시 [Linux 패키징](https://github.com/daejunnom/Clearra/blob/ffad39286ae3162dcf052ab624157bd6fa26d869/scripts/tools/package-release-cli.sh), [Windows 빌드](https://github.com/daejunnom/Clearra/blob/ffad39286ae3162dcf052ab624157bd6fa26d869/.github/workflows/release-cli.yml), [데스크톱 의존성](https://github.com/daejunnom/Clearra/blob/ffad39286ae3162dcf052ab624157bd6fa26d869/apps/clearra-desktop/src-tauri/Cargo.toml)의 WebGPU 기능 설정과 부합한다. 이 증거로 개별 요청의 GPU 실행 여부를 판정할 수는 없다.

## 반영 범위

- [v0.9.2에서 v0.9.3까지](https://github.com/daejunnom/Clearra/compare/v0.9.2...v0.9.3)는 16커밋, 86개 파일이다. 준비 시점의 main은 [v0.9.3](https://github.com/daejunnom/Clearra/releases/tag/v0.9.3)과 같은 `8ac5cc5`다. Build의 B2B와 비대칭 필드 미러 처리, 오류 전달, Discord의 PC 해 출력 등 기존 수정을 유지한다.
- [main 이후 연구 변경](https://github.com/daejunnom/Clearra/compare/8ac5cc548488a740edd82eb02268f8b4faf8d60f...af995806b774ef61ddebf0bb0dc52f8d0a2d27d0) 중 `af99580`까지의 36커밋을 바탕으로 정리했다. 연구 브랜치의 최신 실험과 제품에서 제외한 경로는 아래에 구분했다.
- Git 트리의 경로별 내용과 실행 권한을 비교했다. 두 구간이 같은 파일을 수정할 수 있으므로 파일 수는 합산하지 않는다. 이 차이로 새 바이너리의 용량이나 실행 시간을 추정하지 않는다.

| 기준에서 이 준비본까지 | 추가 | 수정 | 삭제 | 합계 |
| --- | ---: | ---: | ---: | ---: |
| v0.9.2 | 64 | 307 | 220 | 591 |
| main 및 v0.9.3 | 50 | 260 | 220 | 530 |

main 대비 삭제된 파일 중 117개는 저장소에 포함했던 외부 의존성 파일이다. 변경에는 연구 문서, 진단 도구, 기존 WebGPU 지원 제거에 맞춘 배포 설정과 검사 스크립트 수정도 포함한다.

| 영역 | 후보에 남긴 변경과 적용 조건 |
| --- | --- |
| 실행 환경 | [CPU 실행으로 통합](../gpu-pipeline.md)했다. WebGPU 검색, GPU 후처리, 브라우저 어댑터 조회, 데스크톱 예열, 관련 의존성과 패키징 설정을 제거했다. 예전 요청의 명시적 대체 허용·거부와 hybrid의 CPU 선택, C 참조 ABI와 호환용 진단은 유지한다. |
| PC와 Build | 크기별 PC 후보 열거를 통합하고 지정 필드 탐색에서 행 삭제 의존성과 준비 결과를 재사용한다. [타일링만 모드](cpu-retirement-and-tiling-dependencies-2026-12-23.md)는 1·3행과 2·4행의 삭제 순서가 서로 막히는 기하 해도 보존한다. 실제 구축 경로에서만 해당 실패를 적용한다. |
| 6행 탐색 | [동일한 잔여 구성](pc-geometry-suffixes-2026-12-24.md)을 공유하고 [나중에도 진입할 수 없는 배치](pc-future-entry-2026-12-24.md)를 기각한다. [후보 생성 전 첫 가방 검사](pc-leaf-screening-2026-12-24.md)는 OP7P7처럼 미노별 총수 구성이 하나인 경우로 제한했다. P1P7P7은 기존 검사 위치를 유지한다. |
| 결과 | 원시 후보 다이제스트는 요청한 경우에 남긴다. [성공 큐가 포화됐을 때의 종료](pc-coverage-retirement-2026-12-23.md)는 커버리지만 필요한 경우에 적용한다. 전체 해 요청은 열거를 계속한다. |
| 병렬 처리 | 제품에서 쓰지 않는 부분 컴파일과 생산자 큐를 제거했다. Geometry를 끝까지 컴파일한 뒤 정렬된 분기를 워커가 가져간다. 취소와 소진을 구분하며 병합 시 분기 번호와 수를 확인한다. O를 먼저 놓아야 T 킥이 열리는 회귀 사례는 전체 컴파일 경로에 남겼다. |
| 진단과 배포 | 폐기된 배치 순서와 하위 트리 비교 스위치를 제거했다. 고정 후보 재생과 완성된 하위 트리 표본 진단은 남겼다. Discord 작업 이미지가 같은 배포 작업의 Linux CLI와 CTK3 파일을 받도록 한 기존 절차에 문서를 맞췄다. |

## 제외한 변경과 남은 확인 사항

[연구 커밋 440bfe3](https://github.com/daejunnom/Clearra/blob/440bfe3c3642f617399a7a203d32fb3fda9af12b/docs/research/pc-split-entry-2026-12-24.md)의 낮은 배치 우선 처리와 진입 추적 결합은 포함하지 않았다. 아래 수치는 당시 동일한 하위 트리를 사용한 9워커 비교다.

| 입력 | 호출당 부분집합 방문 | 전체 경과 시간 |
| --- | ---: | ---: |
| OP7P7 | 57.59 → 38.60 | 16.096초 → 16.311초 |
| P1P7P7 | 45.14 → 31.87 | 7.340초 → 7.580초 |

표본에서 방문 감소가 전체 시간 단축으로 이어지지 않았다. 이 표는 이번 정리본의 새 실측값이나 전체 해 완주 기록이 아니다. OP7P7 전체 해 600초 목표는 미확인 상태다.

이번 준비 단계에서는 배포 버전을 올리지 않았다. 새 배포 바이너리 생성, 동작 테스트, 벤치마크와 게이트 실행은 보류했다. 이후에는 특히 타일링과 구축의 구분, 뒤늦게 열리는 킥, 병렬 취소·병합과 전체 해 결과 보존을 확인해야 한다.
