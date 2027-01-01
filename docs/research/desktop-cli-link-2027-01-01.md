# Windows GUI가 배포용 CLI 라이브러리를 재사용하는 방법

## 빌드와 실행 경계

Windows 제품 빌드에서 `windows-cli`가 한 번의 Cargo 실행으로 CLI 실행 파일과 라이브러리, 정방향 및 역방향 탐색 라이브러리, 데스크톱 호스트를 만든다. `windows-gui`는 같은 실행에서 나온 Rust 라이브러리 파일(`.rlib`)을 검증하고 Tauri에 정적 링크한다. CLI와 GUI는 각각 독립 실행 파일로 배포된다. 데스크톱 사용자는 CLI를 따로 설치하지 않아도 된다.

- CLI는 한 번의 요청을 읽고 표준 출력에 결과를 쓴다. 데스크톱은 CLI의 명령 파서와 실행 엔진을 재사용하고 같은 프로세스에서 작업 상태, 취소 토큰, 페이지 저장소와 가속 자산을 관리한다. 운영체제의 프로세스 생성이나 표준 출력 JSON 재해석을 추가하지 않는다.
- 데스크톱은 한 요청의 인자를 한 번만 파싱한다. 실행 중인 작업이 없는지 확인하고 동일한 요청으로 가속 자산 준비와 작업 제출을 수행한다. 입력 검증 실패나 준비 실패 시 작업을 시작하지 않는다.
- 브라우저는 별도의 WebAssembly 대상과 워커를 사용한다. Windows 네이티브 오브젝트 재사용 범위는 Windows 데스크톱까지다.

## 검증과 실패 처리

[배포 워크플로](../../.github/workflows/release-cli.yml)는 실제 배포할 CLI의 SHA-256과 Cargo가 이 빌드에서 보고한 각 라이브러리의 SHA-256을 같은 목록에 기록한다. 컴파일러 버전과 대상, 소스 커밋, 실행 ID와 시도 번호도 포함한다. 이 목록의 해시는 전달용 아카이브와 별도로 생산 작업의 출력에 기록한다. Rust가 참조하는 절차 매크로도 빌드용으로만 포함한다. 일반 동적 라이브러리와 이 실행에서 선택되지 않은 캐시는 전송하지 않는다.

[배포 스크립트](../../scripts/tools/desktop-cli-product.mjs)는 수신 작업에서 배포용 CLI와 모든 라이브러리를 다시 검증한다. Rust 바이너리 호환성을 위해 같은 컴파일러를 요구한다. 수신 작업은 `prebuilt-cli`만 활성화하고, 라이브러리가 누락되었거나 불일치하면 실패한다. 개발 환경의 일반적인 Cargo 검사와 Tauri 개발 서버는 기본 `source-cli`를 사용한다. 두 경로를 동시에 선택할 수 없다.

## 확인 방법

아래 첫 명령은 잘못된 실행 번호, 목록 해시, 실행 파일, 추가 파일, 변조된 라이브러리의 거부 여부를 확인한다. 두 번째 명령에서 자체 제품 크레이트는 최상위 `clearra-desktop`만 출력되어야 한다.

```sh
node --test scripts/tools/desktop-cli-product.test.mjs scripts/release/managed-build-workflow.test.mjs
cargo tree --locked --target x86_64-pc-windows-msvc \
  --manifest-path apps/clearra-desktop/src-tauri/Cargo.toml \
  --no-default-features --features prebuilt-cli
```

Linux 계산 서버에서 네이티브 CLI와 두 엔진, GUI 호스트를 한 번에 빌드하고 실제 배포 스크립트로 라이브러리 목록을 생성·검증했다. 제품의 소스 의존성이 없는 작은 Rust 호스트를 그 파일에 연결해 PC 타일링 요청과 작업 완료 응답을 확인했다. 데스크톱 경계 테스트 5개도 같은 파일에 링크해 통과했다. Windows 대상으로는 Cargo 의존성 트리를 확인했다. Windows Tauri 실행 파일 빌드와 실제 창 동작은 이 검사에 포함하지 않았다.
