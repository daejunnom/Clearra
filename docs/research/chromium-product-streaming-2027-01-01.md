# Chromium의 역방향 후보 생성과 제품별 검증

2027-01-01

기준은 `6dac752`, 최종 구현은 `72bd504`다. 같은 계산 서버에서 Chromium 147.0.7727.15의 실제 웹 제품 워커에 명령을 입력했다. 워커 실행별로 새 브라우저를 열었다. 호스트가 보고한 논리 프로세서는 9개다. 서버에서 한 번에 한 입력만 계산했다. 브라우저 준비 이후 실행 요청부터 최종 응답까지를 잰 값이며 그 뒤의 검사용 SHA-256 계산과 DOM 그리기는 제외한다. CLI와 데스크톱 앱의 시간으로 환산하지 않는다.

## 결과

빈 4행의 혼합 순열 PC 점수는 3회 중앙값이 50.8142초에서 9.3985초로 81.5% 단축됐다. 다른 공급인 `P3[JLTO]!`도 65.2% 단축됐다. 가장 큰 변화는 분산 생산기가 같은 잔여 상태에 대해 앞서 계산한 결과를 재사용한 것이다. 후처리는 오히려 1.65초 더 걸렸다. 후처리를 포함한 총시간에서 개선을 확인했다.

데미지는 12.0%, 경계 리커버리는 9.9% 단축됐다. 반대로 스핀은 5.8%, 일반 100% 구축은 4.0%, B2B 보존 구축은 1.0% 늘었다. 정방향에서는 표본 구간이 서로 겹치고 일부 실행에서 워커 참여 수도 달랐다. 공통 잠금 처리의 연산 감소가 모든 제품의 시간 단축으로 이어졌다고 볼 근거는 부족하다.

| 입력 | 요청 워커 | 기준 3회(초) | 최종 3회(초) | 기준 중앙값 | 최종 중앙값 | 변화 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| PC 점수 순열 + IOT | 6 | 39.5866, 50.8142, 53.4168 | 8.9725, 9.8106, 9.3985 | 50.8142 | 9.3985 | -81.5% |
| PC 점수 P3 + 부분 순열 | 6 | 3.3831, 3.1191, 2.7890 | 1.0867, 0.9674, 1.9932 | 3.1191 | 1.0867 | -65.2% |
| 빌드 평균 점수(8행 요청, 4행 실행) | 6 | 0.8165, 0.6706, 0.6612 | 1.4973, 0.5838, 0.7372 | 0.6706 | 0.7372 | +9.9% |
| 데미지 120큐 | 6 | 7.5537, 7.6418, 8.3005 | 6.7269, 6.7120, 9.7315 | 7.6418 | 6.7269 | -12.0% |
| 스핀 | 6 | 5.4585, 3.7802, 5.6812 | 6.6923, 4.5974, 5.7734 | 5.4585 | 5.7734 | +5.8% |
| 100% 구축 | 6 | 17.9353, 16.5129, 16.2490 | 17.1773, 16.6327, 17.4589 | 16.5129 | 17.1773 | +4.0% |
| 100% 구축 B2B 보존 | 6 | 12.0879, 14.5626, 13.6644 | 13.1940, 13.7948, 16.5704 | 13.6644 | 13.7948 | +1.0% |
| REN P7 | 6 | 6.7782, 5.8794, 6.6542 | 5.4192, 6.5213, 7.6857 | 6.6542 | 6.5213 | -2.0% |
| 경계 리커버리 | 6 | 3.1946, 2.2914, 2.0092 | 2.0373, 2.0635, 2.9142 | 2.2914 | 2.0635 | -9.9% |
| 셋업 | 6 | 3.6991, 4.5542, 5.3594 | 4.8551, 3.7409, 4.1923 | 4.5542 | 4.1923 | -7.9% |
| 셋업 see-7 | 6 | 4.5988, 6.8754, 5.9958 | 5.8973, 4.6001, 5.9054 | 5.9958 | 5.8973 | -1.6% |
| PC P7P3 | 9 | 4.9255, 7.5566, 6.5369 | 6.3784, 6.2377, 5.6626 | 6.5369 | 6.2377 | -4.6% |
| PC P7P4 | 9 | 12.8786, 13.0694, 13.0816 | 12.3093, 13.5228, 12.8768 | 13.0694 | 12.8768 | -1.5% |
| PC 점수 최소 해법 | 6 | 9.0929, 12.2621, 10.1186 | 10.9729, 12.6706, 9.2212 | 10.1186 | 10.9729 | +8.4% |
| PC 점수 P7 | 6 | 0.7946, 1.3203, 2.1608 | 1.5119, 1.0309, 0.6474 | 1.3203 | 1.0309 | -21.9% |
| PC 점수 홀드 끔 | 6 | 0.8114, 0.9384, 0.8278 | 1.6205, 2.8608, 0.5954 | 0.8278 | 1.6205 | +95.8% |

셋업과 see-7은 기존 계산 경로의 대조군으로 포함했다. 첫 회는 기준을 먼저 측정했다. 추가 2회는 최종 → 기준 → 기준 → 최종 순서로 각 묶음을 실행했다. 최초 9개와 추가로 반복한 7개는 별도의 묶음이다. 시간 변화는 두 중앙값의 비율이며, 음수는 시간 단축이다. 3회 표본에는 서버와 브라우저 스케줄링 편차가 포함된다. 성능이 비슷하거나 방향이 뒤바뀐 항목의 우열은 유보한다.

### 제품별로 시간이 든 구간

각 칸은 기준 → 최종 순서다. 시간은 초 단위 중앙값이고 워커 수는 각 실행에서 보고된 최대 활동 수의 범위다. 워커 진행 메시지의 첫 `searching`, `postprocessing`, `merging`을 경계로 나눴다. 진행 메시지에 반영되는 시점은 실제 연산 경계와 차이가 있으며, 병합 이후의 시간은 제품별 최종 계산과 결과 구성 및 전송을 포함한다.

| 입력 | 최대 활동 워커 | 탐색 전 | 탐색과 회수 | 후처리 | 병합 시작부터 응답 |
| --- | ---: | ---: | ---: | ---: | ---: |
| PC 점수 순열 + IOT | 6 → 6 | 0.565 → 0.202 | 45.309 → 2.974 | 4.374 → 5.953 | 0.396 → 0.399 |
| PC 점수 P3 + 부분 순열 | 5–6 → 5–6 | 0.205 → 0.210 | 2.239 → 0.437 | 0.220 → 0.240 | 0.195 → 0.189 |
| 빌드 평균 점수(8행 요청, 4행 실행) | 6 → 6 | 0.205 → 0.232 | 0.289 → 0.348 | 0.078 → 0.063 | 0.088 → 0.086 |
| 데미지 120큐 | 6 → 6 | 0.157 → 0.152 | 3.926 → 3.866 | 0.036 → 0.029 | 3.572 → 3.167 |
| 스핀 | 2–3 → 2–3 | 0.174 → 0.196 | 4.363 → 3.987 | 0.021 → 0.031 | 0.783 → 0.695 |
| 100% 구축 | 6 → 6 | 0.170 → 0.181 | 8.234 → 8.654 | 0.036 → 0.037 | 8.082 → 8.576 |
| 100% 구축 B2B 보존 | 6 → 6 | 0.138 → 0.161 | 6.702 → 7.727 | 0.046 → 0.028 | 5.904 → 6.039 |
| REN P7 | 4–6 → 5–6 | 0.174 → 0.166 | 4.117 → 4.949 | 0.047 → 0.028 | 2.333 → 2.253 |
| 경계 리커버리 | 6 → 6 | 0.178 → 0.179 | 2.063 → 1.846 | 0.029 → 0.026 | 0.025 → 0.019 |
| 셋업 | 6 → 6 | 0.202 → 0.186 | 4.223 → 3.899 | 0.028 → 0.025 | 0.103 → 0.097 |
| 셋업 see-7 | 6 → 6 | 0.186 → 0.181 | 5.728 → 5.547 | 0.031 → 0.027 | 0.110 → 0.098 |
| PC P7P3 | 9 → 9 | 0.291 → 0.259 | 2.759 → 2.462 | 0.696 → 0.528 | 2.822 → 2.506 |
| PC P7P4 | 9 → 9 | 0.200 → 0.163 | 6.559 → 6.045 | 0.911 → 1.200 | 5.388 → 5.391 |
| PC 점수 최소 해법 | 6 → 5–6 | 0.198 → 0.263 | 0.544 → 0.356 | 0.190 → 0.996 | 9.186 → 9.358 |
| PC 점수 P7 | 6 → 5–6 | 0.177 → 0.179 | 0.892 → 0.278 | 0.120 → 0.106 | 0.074 → 0.112 |
| PC 점수 홀드 끔 | 5–6 → 5–6 | 0.243 → 0.201 | 0.414 → 0.404 | 0.129 → 0.094 | 0.047 → 0.045 |

- PC 점수 최소 해법의 기하 상태는 15,796개에서 4,134개, 구축 그래프 노드는 11,858개에서 4,777개로 줄었다. 큐와 배치의 곱 상태 162,024개와 그 간선 검사 224,995회는 동일하다. 최종판의 병합 시작부터 응답까지 9.358초가 걸려 기하 상태만 줄이는 방법으로는 전체 시간을 크게 줄이기 어렵다.
- 홀드를 끈 짧은 PC 점수의 중앙값은 0.8278초에서 1.6205초로 95.8% 늘었다. 최종판 1회차는 탐색과 회수가 1.327초 걸렸고 2회차에는 탐색 시작 전까지 2.242초 걸렸다. 3회차의 전체 시간은 0.5954초였다. 느린 구간이 서로 달라 이 변화를 한 원인으로 설명하기 어렵다.
- 일반 100% 구축의 최종판에서 병합 시작 이후 중앙값은 8.576초다. 앞의 탐색과 회수에 걸린 8.654초에 가깝다. 이 구간의 공통 필드 검증과 결과 정렬 및 구성 비용을 나눠 측정할 필요가 있다. 스핀은 요청한 6개 중 두 버전 모두 최대 2~3개의 활동 워커만 보고했다. 워커를 더 요청했을 때의 성능은 이 결과만으로 알 수 없다.
- PC P7P3의 기하 상태 1,941,110개와 곱 상태 812,583개, 셋업 see-7의 탐색 상태 21,328개는 양쪽에서 같았다. 이들 경로의 시간 차이를 이번 기하 상태 재사용의 효과로 해석하지 않는다.

### 빈 4행, SRS+, 홀드 사용, `[IOTJSZL]!IOT`, 6워커

| 지표 | 기준 | 최종 | 변화 |
| --- | ---: | ---: | ---: |
| 전체 응답(초) | 50.8142 | 9.3985 | -81.5% |
| 후처리 시작까지(초) | 45.4867 | 3.1763 | -93.0% |
| 후처리 시작부터 응답까지(초) | 4.7767 | 6.4233 | +34.5% |
| 완료 응답의 WASM 메모리(MiB) | 125.2500 | 84.1875 | -32.8% |
| 기하 전개 상태 | 2,548,351 | 24,493 | -99.0% |
| 원시 후보 | 203,168 | 203,168 | +0.0% |
| 완주 판정 상태 | 0 | 2,588,178 | 신규 |
| 완주 불가로 제외 | 0 | 198,258 | 신규 |
| 실제 구축 그래프 노드 | 4,773,123 | 330,302 | -93.1% |
| 이동 조회 | 3,942,410 | 938,700 | -76.2% |
| 이동 전개 상태 | 40,168,911 | 3,693,122 | -90.8% |
| 큐와 구축 그래프의 곱 상태 | 27,596,606 | 10,852,941 | -60.7% |
| 곱 그래프의 간선 검사 | 86,085,297 | 22,419,770 | -74.0% |

각 행은 독립적으로 계산한 중앙값이다. 각 실행의 전체 시간은 두 구간의 합이지만 중앙값끼리는 합이 다를 수 있다. 메모리 수치는 워커의 완료 응답에 기록한 `runtime_memory_bytes`다. 프로세스 최대 RSS나 워커 전체의 합은 측정하지 않았다.

### 병목을 확인한 과정

공급과 완주 판정, 경로 수 변경을 먼저 적용한 중간판에서는 이동 조회가 3,942,410회에서 938,700회로 줄었지만 일반 측정 1회의 전체 시간은 기준 39.5866초에서 48.0272초로 오히려 늘었다. 이 결과만으로 제품 개선을 주장할 수 없었다.

원인을 찾기 위해 별도 실행에서 브라우저의 전송 프로파일과 워커별 WASM 호출 시간을 기록했다. 완성판에 계측용 코드를 추가하지 않았다. 아래 값은 호스트가 측정한 경과 시간이다. 동시에 실행되는 워커들의 CPU 시간을 더한 수치와 다르다.

| 계측 1회 | 생산기 호출 | 생산기 호출 누적(초) | 워커 할당 대기 포함 enqueue(초) | 검증 워커 마무리(초) | 전체(초) |
| --- | ---: | ---: | ---: | ---: | ---: |
| 기준 | 37,986 | 31.644 | 3.534 | 4.787 | 41.707 |
| 검증 변경 | 38,015 | 40.399 | 1.472 | 4.955 | 49.031 |
| 생산기까지 변경 | 172 | 0.454 | 1.614 | 4.905 | 7.612 |

중간판에서 검증 워커가 첫 후보를 받은 시점은 실행 후 약 41초였다. 분산 생산기의 기하 계산에서 잔여 상태를 재사용하고 무효 행마다 반환하던 비용을 없앤 뒤 전체 실행이 단축됐다. 완성판에서는 검증 워커 마무리가 가장 길었다. 이 구간에는 점수 산출, 부분 결과 구성, 회수가 함께 들어간다. 항목별 기여도는 따로 확정할 수 없다.

### 결과 대조

37개 입력을 기준판과 최종판으로 총 138회 실행했다. 16개는 각각 3회, 21개는 각각 1회씩 실행했으며 모든 입력에서 비교한 제품 결과가 일치했다. 별도의 GUI와 계측 실행은 이 수에 포함하지 않았다.

- 성공 상태와 자원 잘림 여부, 제품별로 제공되는 해법 및 후보 수, 구축 경로 수, 성공 큐 수, 완결성, 대표 해법과 순번을 비교했다. 제품 응답의 중첩 배열과 객체는 해시로, 점수와 확률 등 제품 페이로드의 스칼라 값은 직접 비교했다. 시간, 활동 워커 수와 내부 탐색 작업량은 동등성 비교에서 제외했다.
- 빈 4행 혼합 순열은 5,040개 큐, 2,709개 해법, 5,593,772개 성공 쌍, 38,737,543,168개 구축 경로가 일치했다. 각 첫 미노로 분리한 기존 720큐 결과 7개를 합쳐 모든 해법의 성공 큐 수와 점수 합을 대조했다. 큐별 최고 점수의 합은 27,883,200이며 평균은 약 5,532.380952다. 해법별 점수 배열의 SHA-256은 `0e402b379807c2af989597e2f0ebc7c072e6389d70ed5e9a1c5016bbaead3c48`이다.
- `P3[JLTO]!`는 총 5,040큐 중 5,032큐가 성공하고 8큐가 실패한다. 양쪽 모두 4,479개 해법과 16,256,516개 구축 경로를 얻었다. 실패한 큐의 0점 기여와 전체 분모도 유지한다.

### 추가 입력

아래는 각 1회다. 기능 회귀 확인에 사용하며 한 번의 시간 차이로 채택 여부를 판단하지 않는다.

| 입력 | 요청 워커 | 기준(초) | 최종(초) | 변화 |
| --- | ---: | ---: | ---: | ---: |
| 빌드 확률 | 6 | 21.1886 | 21.2624 | +0.3% |
| 빌드 최소 해법 | 6 | 31.7873 | 32.0847 | +0.9% |
| 빌드 최고점 최소 집합 | 6 | 3.2275 | 3.3173 | +2.8% |
| 스핀 구조 | 6 | 0.9374 | 1.5403 | +64.3% |
| PC P7P2 부분 필드 | 6 | 2.0956 | 2.6556 | +26.7% |
| PC P7P2 홀드 끔 | 6 | 1.3164 | 1.1546 | -12.3% |
| 입력 해법 커버 | 6 | 0.6778 | 0.2267 | -66.6% |
| 입력 해법 B2B | 6 | 0.4074 | 0.2772 | -32.0% |
| 입력 해법 확률 | 6 | 0.3859 | 0.2496 | -35.3% |
| 입력 해법 최소 집합 | 6 | 0.3924 | 0.2459 | -37.3% |
| 입력 해법 점수 | 6 | 0.2828 | 0.2507 | -11.4% |
| 입력 셋업 점수 | 6 | 0.2354 | 0.2405 | +2.2% |
| PC 점수 P7 초기 B2B 2 | 6 | 0.7729 | 0.6151 | -20.4% |
| PC 점수 단일 워커 | 1 | 1.1392 | 0.5022 | -55.9% |
| PC 점수 고정 큐 | 2 | 0.3084 | 0.5274 | +71.0% |
| 8행 PC | 6 | 0.4776 | 0.3579 | -25.1% |
| 8행 빌드 피네스 | 6 | 0.3309 | 0.3335 | +0.8% |
| 4행 빌드 피네스 | 6 | 0.3583 | 0.4143 | +15.6% |
| 빌드 확률(8행 요청, 4행 실행) | 6 | 0.5580 | 0.5369 | -3.8% |
| 6행 빌드 평균 점수 | 6 | 1.6850 | 0.9275 | -45.0% |
| 8행 빌드 확률 | 6 | 1.9113 | 1.8946 | -0.9% |

### GUI와 시간 해석

- 실제 Chromium GUI에서 빈 4행 SRS+ P7P4를 9워커로 각 1회 실행했다. 요청부터 최종 응답까지 기준 14.2065초, 최종 13.8352초였다. 양쪽 모두 성공 큐 4,233,600개와 고유 해법 456,923개, 집합 해시 `cts1:98ebe8726537b29f`를 확인했다. 첫 페이지에 100개, 다음 페이지 요청 뒤 200개가 표시됐다.
- P7P3과 P7P4의 고유 해법 탐색은 기존 루트 분배를 사용한다. 이번 PC 점수의 분산 생산기 개선율을 이 경로에 대입할 수 없다. 셋업·see-7도 이번에 별도의 계산 알고리즘을 교체하지 않았다.
- 빌드 최소 해법의 기준 측정에서 병합 시작은 0.53초, 응답은 31.79초였다. 이후 구간은 첫 최적 해법 증명과 결과 구성 등을 포함한다. 최종판의 전체 시간은 32.08초였다. 첫 최소 집합의 순서와 반환 정책을 변경하지 않았다.
- 리커버리에서는 705,600개 입력 쌍 중 일반 성공 8,160개, 리커버리 성공 2,400개, 실패 695,040개가 일치했다. 100% 구축에서는 일반 153,640개와 B2B 보존 131,092개가 일치했다.
- 높이 8을 지정해도 실제 입력이 4행에만 있으면 빌드에서 4행으로 정규화할 수 있다. 실행 보고서의 `board_height`로 구분했다. 8행 PC와 피네스도 따로 확인했다.
- 8번째 행까지 실제로 점유한 입력의 빌드 확률은 두 구현 모두 5,040큐와 246개 해법이 일치했다. 같은 보드의 빌드 평균 점수는 두 구현 모두 기존의 하단 6행 제한으로 `E_WASM_COMMAND_INVALID_VALUE`를 반환했다. 이 오류 확인은 위의 정상 실행 138회에서 제외했다. 실제 6행을 점유한 빌드 평균 점수에서는 5,040큐, 246개 해법, 79,288개 점수 항목이 일치했다.

## 변경과 정당성

### 분산 후보 생성

브라우저의 역방향 엔진은 요청 단위의 자원 승인을 받는다. 기존 분산 생산기는 이 조건이 성립하면, 사용자가 탐색 중단 한도를 따로 지정하지 않아도 고정 크기 잔여 상태 캐시를 쓰지 않고 피벗 칸의 배치 목록에서 불가능한 행을 하나 만날 때마다 호출자에게 돌아갔다. 후보를 받는 워커가 준비되어도 생산기가 해법군을 만드는 동안 검증을 시작할 수 없었다.

- 같은 요청 안에서 아직 덮어야 할 칸과 이미 사용한 종류별 수가 같으면 남은 타일링 문제도 같다. 정확한 두 키가 모두 일치해야 저장한 결과를 사용한다. 한 슬롯을 다른 키로 덮어쓰면 나중에 재계산할 수 있지만 다른 문제의 해법을 읽을 수는 없다. 가능한 다음 종류를 나타내는 마스크와 직접 매핑 캐시가 초기 버킷 용량을 나눠 쓴다. 캐시는 컴파일 단계에서만 유지한다.
- 선택한 칸을 덮는 배치 목록과 현재 남은 칸, 공급 종류는 다음 하강까지 바뀌지 않는다. 따라서 불가능한 배치를 같은 호출 안에서 건너뛰어도 다음 진입하는 자식과 순서는 같다. 한 번에 피벗 하나까지만 처리하며 브라우저의 시간 제한과 취소 검사는 계속 적용한다.
- 이 변경은 분산 생산기의 일반 경로에서만 켠다. 노드·후보·프런티어·메모리 한도가 있으면 기존 중단 지점을 보존한다. 다른 워커가 공유할 후보의 원래 번호, 해법군의 크기, 검증용 배치 정보는 그대로 유지한다.

### 공급 상한과 역방향 완주 판정

배치 수를 $d$, 처음에 비어 있는 홀드의 사용 가능 여부를 $h\in\{0,1\}$로 두면, 첫 $d$개 배치에 기여하는 입력은 많아야 앞 $d+h$개다. 홀드에 넣을 때 한 번 더 뽑을 수 있고 이후 교환은 새 여분을 만들지 않는다. 유한 공급의 마지막 홀드 방출은 이미 뽑은 미노를 쓴다.

저장된 순열 단위마다 같은 종류는 한 번만 등장한다. 따라서 보이는 첫 $d+h$개와 한 자리라도 겹치는 각 순열에서 종류별 선택 가능 횟수를 더하면 상한이 된다. 고정 미노는 선택지가 하나인 단위다. 예를 들어 `[IOTJSZL]!IOT`에서 홀드를 켜면 첫 여섯 배치에는 중복이 불가능하다. 일곱 번째 배치부터는 I, O, T 순으로 두 번째 사용이 허용된다. 이 상한은 같은 가방에서 서로 다른 종류를 독립적으로 고를 수 있다고 완화하므로, 통과가 실제 성공을 뜻하지 않는다. 숨은 접미사에 따른 가중치와 순위는 기존 공급 곱이 유지한다.

서로 겹치지 않는 배치의 부분집합 $S$가 정해지면 원본 보드의 점유 칸과 종류별 사용량도 정해진다. 원래 행 중 열 칸이 모두 찬 행의 집합이 삭제된 행이다. 배치가 차지하는 행 사이의 틈은 모두 이미 삭제되어야 하고, 살아남은 행에서 바닥이나 아래 블록에 닿아야 한다. 삭제 행 아래의 지지 비트를 위로 전달해 원래 좌표에서 접촉 여부를 판정한다. 공급 상한도 함께 적용한다.

전체 집합은 도달 가능한 끝으로 가정한다. 각 부분집합에서 필요한 조건을 통과한 미배치 연산 중 자식이 끝까지 이어지는 것만 비트로 남긴다. 실제 완주 경로는 모든 단계에서 이 조건들을 만족하므로, 경로 끝부터 귀납하면 첫 간선까지 남는다. 회전, 킥, 스핀과 실제 큐 교환은 남은 간선에 대해 원래 검증기가 판정한다. 동일 종류인 두 배치와 여러 부모가 합쳐지는 경로도 서로 구별한다.

완주 판정은 방문한 부분집합만 계산하고 기존 검증 작업 공간의 세대 번호와 마스크를 재사용한다. 최대 15개 배치에서 최악의 비용은 $O(n2^n)$이다. 이동 검사를 줄이기 위해 접촉 검사와 합집합을 추가했으므로 전체 시간으로 평가한다. 이 판정은 폭 10, 최대 6행의 보드에서 공급 상한을 얻을 수 있는 큐별 점수 검증에 적용한다. 공유하는 물리 그래프, 피네스, 별도 관측 정책, 초기 홀드가 찬 공급, 다음 가방을 추론하는 공급에는 이 제한을 부과하지 않는다. 명시 목록만 남은 입력은 순열 구조를 추측하지 않는다.

### 경로 수 합산

최대 64개의 큐를 나타내는 한 워드 안에서 같은 배치 상태와 홀드 상태를 공유하는 활성 큐의 경로 수가 모두 $c$라면 회전 수 $r$인 한 간선을 지난 각 큐의 기여는 $cr$이다. 빈 목적지, 같은 마스크끼리의 합, 값이 같은 서로소 마스크의 합은 대표값 하나로 닫혀 있다. 부분 중첩이나 다른 값이 들어오면 기존 마스크의 활성 칸만 먼저 복원하고 큐마다 더한다. 마지막 합은 균일한 경우에만 $c\cdot\mathrm{popcount}(M)$을 쓴다. 모든 항은 음이 아닌 정수이므로 기존 포화 합과 오버플로 표시를 보존한다. 세대 번호의 상위 비트 하나로 균일 여부를 표시하고 나머지 31비트가 순환할 때 스탬프를 초기화한다. 기존 카운터 용량은 유지한다.

### 빌드와 확장 보드

메모리 검사를 할 때마다 축적된 결과의 내부 버퍼를 순회하면 결과가 하나씩 늘 때 누적 조회 비용이 이차로 증가한다. 피네스, 개별 성공 큐, 분산 키, 스핀 그래프의 소유권이 바뀔 때마다 증가분을 반영한다. 성공 큐 합집합은 희소 표현과 밀집 표현이 바뀔 수 있으므로 변환 전후의 실제 용량 차이를 사용한다. 바깥 벡터와 해시 테이블의 용량은 별도로 유지한다. 이 네 종류의 내부 합계 조회만 상수 시간이다. 테스트에서는 원래 방식으로 다시 합산해 일치 여부를 검사한다.

### 정방향 엔진과 경계 리커버리

- 10열 보드의 여섯 행씩 완성된 행 비트를 모으고, 가장 높은 행부터 삭제해 아직 처리하지 않은 행 번호를 유지한다. 경계를 넘는 행을 포함해 1~24행을 셀 단위 참조와 비교했다.
- 같은 공급 분기 안에서 스핀이 불가능하고 점유 모양이 같은 도착은 행 삭제 전에 한 번만 처리한다. 회전 없이 인정하는 단순 T를 포함해 스핀 가능성이 있는 도착은 기존 판정을 거친다. 일반 스핀과 미니를 분리한다.
- 리커버리의 축약 결정 그래프에서 다음 노드의 실제 레벨까지 건너뛴다. 공급 분할 경계를 넘으면 그 노드를 다음 공급으로 넘긴다. 건너뛴 위치의 선택은 해당 부분 함수의 값에 영향을 주지 않는다.

## 검증 환경

- 기준 WASM은 17,398,473바이트, 최종 WASM은 17,408,051바이트다. 9,578바이트 증가했다. 로컬 실험용 통합 모듈의 크기이며 개별 배포 라이브러리의 크기는 측정하지 않았다.
- 기준 SHA-256은 `d33039e8737186ab776ec636c070f365c69798617383790978838be821bb8c3a`, 최종 SHA-256은 `05fb9a2f5c64eac20e3189055af3902614e62b8f52ebb5d19db2fbf7d2bc37e9`다.
- 정방향 라이브러리 260개, 병렬 역방향 관련 98개, WASM 분산 실행 및 점수 관련 56개가 통과했다. 정방향에서 기본 제외된 30개는 실행하지 않았다. 병렬 기능이 없는 빌드에서는 자동 워커 요청으로 `WorkerPoolUnavailable`이 발생해 단일 CPU에 고정하고 점수 및 생산기 관련 3개를 다시 확인했다. 이 3개는 앞의 검증과 중복된다.

<details>
<summary>Chromium 워커에 전달한 제품 명령</summary>

아래 순서는 반복 측정 표와 추가 입력 표를 따른다. 빌드와 계측은 같은 서버에서 수행했고 외부 벤치마크 서비스를 사용하지 않았다.

```text
clearra pc score --lines 4 --patterns [IOTJSZL]!IOT --score-profile tetrio --spin-profile t-spins --initial-b2b 0 --rule srs-plus --workers 6
clearra pc score --lines 4 --board-mask 0x3c0f03c0f --height 4 --pieces 6 --patterns P3[JLTO]! --score-profile guideline --spin-profile all-mini-plus --initial-b2b 2 --rule srs-plus --workers 6
clearra build-probability --base-mask 0x3c0f03c0f --target-mask 0xfc3f0fc3f0 --height 8 --hold empty --patterns P7 --aggregate buildability --result-mode field-average-score --score-profile guideline --initial-b2b 0 --rule srs-plus --workers 6
clearra damage --board-mask 0x300c0f03e1f8f --height 8 --patterns [OLJTS]! --no-hold --rule srs-plus --spin-profile t-spins --workers 6
clearra spin-finder --board-mask 0x280f8ffff8f --height 8 --queue IOTSZ --hold --rule srs-plus --spin-profile t-spins-plus --lines 1 --workers 6
clearra build-100 --board-mask 0x3c0ff --patterns [IOTJ]! --hold --rule srs-plus --spin-profile all-mini-plus --workers 6
clearra build-100 --board-mask 0x3c0ff --patterns [IOTJ]! --hold --rule srs-plus --spin-profile all-mini-plus --preserve-b2b --workers 6
clearra ren --board-mask 0xff3fcff3fcff3fc --height 8 --patterns P7 --hold --rule srs-plus --workers 6
clearra recovery build --start-mask 0 --middle-mask 0x41ddff --result-mask 0x8020080200 --height 8 --first-supply P4 --second-supply P4 --allow-piece-exchange --workers 6
clearra setup joint --remaining IOT --qb SZ --max-setup-pieces 2 --workers 6
clearra setup joint --remaining IOT --qb SZ --max-setup-pieces 2 --queue-knowledge visible-7 --workers 6
clearra pc --lines 4 --patterns P7P3 --count unique --rule srs-plus --queue-knowledge oracle --backend cpu --no-backend-fallback --workers 9
clearra pc --lines 4 --patterns P7P4 --count unique --rule srs-plus --queue-knowledge oracle --backend cpu --no-backend-fallback --workers 9
clearra pc score-minimals --lines 4 --board-mask 0x3c0f03c0f --height 4 --pieces 6 --patterns P7 --score-profile tetrio --spin-profile t-spins --initial-b2b 0 --rule srs-plus --workers 6
clearra pc score --lines 4 --board-mask 0x3c0f03c0f --height 4 --pieces 6 --patterns P7 --score-profile tetrio --spin-profile t-spins --initial-b2b 0 --rule srs-plus --workers 6
clearra pc score --lines 4 --board-mask 0x3c0f03c0f --height 4 --pieces 6 --patterns P7 --no-hold --score-profile jstris-ultra --spin-profile t-spins --initial-b2b 0 --rule srs-plus --workers 6
clearra build-probability --base-mask 0 --target-mask 0x318e3fdffffff --height 5 --hold empty --patterns P7[^T]4 --aggregate buildability --rule srs-plus --workers 6
clearra build cover --base-mask 0x3c0f03c0f --target-mask 0xfc3f0fc3f0 --height 4 --hold empty --patterns P7 --queue-knowledge oracle --objective min-cover --rule srs-plus --workers 6
clearra build-probability --base-mask 0x3c0f03c0f --target-mask 0xfc3f0fc3f0 --height 4 --hold empty --patterns P7 --aggregate buildability --result-mode highest-score-minimum-set --score-profile guideline --initial-b2b 0 --rule srs-plus --workers 6
clearra spin-structure search --board-mask 0x14000043ff --height 4 --pieces T --spin-profile t-spins --lines any --fill-top 4 --max-placements 1 --workers 6
clearra pc --lines 4 --height 4 --board-mask 0xf --pieces 9 --patterns P7P2 --count unique --rule srs-plus --queue-knowledge oracle --backend cpu --no-backend-fallback --workers 6
clearra pc --lines 4 --height 4 --board-mask 0xf --pieces 9 --patterns P7P2 --no-hold --count unique --rule srs-plus --queue-knowledge oracle --backend cpu --no-backend-fallback --workers 6
clearra build evaluate cover --solution-format ctk3 --solution-document ctk3_w0kEQAU__PDDvycAoMMVAgjBgh9--OHfW4rtRpjtH3Yf --patterns P7 --hold empty --rule srs-plus --objective all --workers 6
clearra build evaluate b2b-cover --solution-format ctk3 --solution-document ctk3_w0kEQAU__PDDvycAoMMVAgjBgh9--OHfW4rtRpjtH3Yf --patterns P7 --hold empty --rule srs-plus --objective all --workers 6
clearra build evaluate cover-percent --solution-format ctk3 --solution-document ctk3_w0kEQAU__PDDvycAoMMVAgjBgh9--OHfW4rtRpjtH3Yf --patterns P7 --hold empty --rule srs-plus --objective unique --workers 6
clearra build evaluate minimals --solution-format ctk3 --solution-document ctk3_w0kEQAU__PDDvycAoMMVAgjBgh9--OHfW4rtRpjtH3Yf --patterns P7 --hold empty --rule srs-plus --objective min-cover --workers 6
clearra build evaluate score --solution-format ctk3 --solution-document ctk3_w0kEQAU__PDDvycAoMMVAgjBgh9--OHfW4rtRpjtH3Yf --patterns P7 --hold empty --rule srs-plus --objective max-score-cover --score-profile jstris-ultra --initial-b2b 7 --workers 6
clearra setup score --document-format ctk3 --document ctk3_w0kEQAU__PDDvycAoMMVAgjBgh9--OHfW4rtRpjtH3Yf --setup-queue IOSZJL --solution-queue OOOO --clear 4 --no-hold --score-profile tetrio --initial-b2b 0 --rule srs-plus --workers 6
clearra pc score --lines 4 --board-mask 0x3c0f03c0f --height 4 --pieces 6 --patterns P7 --score-profile guideline --spin-profile all-mini-plus --initial-b2b 2 --rule srs-plus --workers 6
clearra pc score --lines 4 --board-mask 0x3c0f03c0f --height 4 --pieces 6 --patterns P7 --score-profile tetrio --spin-profile t-spins --initial-b2b 0 --rule srs-plus --workers 1
clearra pc score --lines 2 --queue IIOOO --score-profile tetrio --spin-profile t-spins --initial-b2b 0 --rule srs-plus --workers 2
clearra pc --lines 8 --height 8 --board-mask 0xff7fdff7fdffbfeffbfe --pieces 2 --queue II --no-hold --rule srs-plus --count unique --workers 6
clearra build-probability --base-mask 0x0 --target-mask 0xe0380e0380 --height 8 --hold empty --patterns [LOJ]! --finesse inputs --pattern-knowledge oracle --rule srs-plus --workers 6
clearra build-probability --base-mask 0x0 --target-mask 0xe0380e0380 --height 4 --hold empty --patterns [LOJ]! --finesse inputs --pattern-knowledge oracle --rule srs-plus --workers 6
clearra build-probability --base-mask 0x3c0f03c0f --target-mask 0xfc3f0fc3f0 --height 8 --hold empty --patterns P7 --aggregate buildability --rule srs-plus --workers 6
clearra build-probability --base-mask 0x3c0f03c0fffbfe --target-mask 0xfc3f0fc3f000000 --height 6 --hold empty --patterns P7 --aggregate buildability --result-mode field-average-score --score-profile guideline --initial-b2b 0 --rule srs-plus --workers 6
clearra build-probability --base-mask 0x3c0f03c0fffbfeffbfe --target-mask 0xfc3f0fc3f00000000000 --height 8 --hold empty --patterns P7 --aggregate buildability --rule srs-plus --workers 6
```

</details>
