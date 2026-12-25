# 이전 리커버리 입력 화면

단일 큐와 역할 마스크를 편집하던 `recovery boundary` 입력 코드와 전용 검사를 원본 확장자 뒤에 `.txt`를 붙여 보존했다. `src`는 `packages/clearra-ui/src/lib/workspace`에서 가져왔다. `test`의 두 혼합 테스트 파일은 입력 검사의 발췌본이다. 응답 검증은 기존 테스트 파일에서 계속 수행한다.

현재 `BoundaryRecoveryWorkspace.svelte`는 `RecoveryBuildFields.svelte`와 `RecoveryBuildControls.svelte`를 사용한다. `scripts/tools/recovery-editor-browser-acceptance.mjs`도 두 컴포넌트에서 발생한 변경과 실제 `recovery build` 인수를 검사한다. 이 폴더의 파일은 빌드 및 검사 대상에서 제외한다.
