# PC의 공급 조합별 완료 판정과 최소 해법·점수 계산

2026-12-31 · Clearra · `codex/chromium-tools-20261231`

## 측정 범위

이전판은 `88b8a48`, 변경판의 소스는 `80e0b80`이다. 같은 연결 서버에서 Chromium 147.0.7727.15와 빌드한 웹 제품 워커를 사용했다. 각 시간은 초 단위로 새 Chromium 세션에서 실행 요청부터 최종 응답까지 측정했다. 소스 커밋을 보증하는 정식 배포물을 만들지 않았으며, GUI의 실제 첫 화면과 다음 페이지 측정은 별도 표에 기록했다. 네이티브 CLI의 실행 시간으로 해석할 수 없다.

- 이전 WASM은 17,195,438바이트, SHA-256 `24974427c2fb78039a8cde1057e5d749a809879b12fff5d4156079660261baaa`다.
- 변경 WASM은 17,272,675바이트, SHA-256 `0c88365ac3ce0929af48fcb26f7f6873c5c771270f582df92b8edca716aafc5b`다. 압축 전 크기가 77,237바이트 증가했다.

## 제품 워커 전체 시간

모두 한 서버에서 차례로 실행했다. 각 열의 값은 해당 버전에서 측정한 순서다. 음수는 단축, 양수는 증가를 나타낸다. 새 브라우저와 워커를 사용하는 실행은 시작 및 후처리 지연을 포함한다. 1∼4회 표본이므로 작은 차이는 해석에 주의해야 한다. 첫 비교 외에도 P7P3·P7P4와 최소 해법의 실행 순서를 바꿔 측정했다.

| 전체 시간 | 이전 각 회 | 변경 각 회 | 이전 중앙값 | 변경 중앙값 | 시간 변화 |
|---|---|---|---:|---:|---:|
| 4L PC P7P3 | 11.534, 11.443, 15.993 | 5.346, 5.406, 6.829 | 11.534 | 5.406 | -53.1% |
| 4L PC P7P4 | 9.342, 10.398, 13.555, 12.047 | 13.369, 12.632, 15.005, 12.690 | 11.223 | 13.030 | +16.1% |
| 4L 부분 필드 P7P2 홀드 | 2.470 | 2.854 | 2.470 | 2.854 | +15.5% |
| 4L 부분 필드 P7P2 홀드 끔 | 0.895 | 3.336 | 0.895 | 3.336 | +272.7% |
| 4L 부분 필드 P7 | 0.755 | 1.788 | 0.755 | 1.788 | +136.7% |
| PC 최소 해법 | 41.916, 38.630 | 33.694, 30.996 | 40.273 | 32.345 | -19.7% |
| 빌드 최소 해법 | 35.634, 42.108, 34.326 | 55.425, 31.597, 32.861 | 35.634 | 32.861 | -7.8% |
| PC 점수 | 67.238 | 65.743 | 67.238 | 65.743 | -2.2% |
| 셋업 | 4.280, 5.216 | 5.919, 4.749 | 4.748 | 5.334 | +12.3% |
| 셋업 visible-7 | 4.376, 9.934 | 6.571, 4.412 | 7.155 | 5.492 | -23.2% |
| 5L 빌드 확률 | 20.645, 21.414 | 24.702, 19.738 | 21.029 | 22.220 | +5.7% |
| 스핀 탐색 | 3.771, 5.397 | 4.201, 3.829 | 4.584 | 4.015 | -12.4% |
| 구축 100% | 16.264 | 16.886 | 16.264 | 16.886 | +3.8% |
| REN P7 | 7.209, 5.633 | 8.044, 8.719 | 6.421 | 8.382 | +30.5% |
| 빌드 최고점 최소 집합 | 3.015, 4.285 | 5.005, 3.411 | 3.650 | 4.208 | +15.3% |
| 데미지 120큐 | 8.420 | 8.489 | 8.420 | 8.489 | +0.8% |

P7P3은 전체 중앙값이 11.534초에서 5.406초로 줄었다. 공급 곱 그래프의 간선 확인 횟수는 이전 3회에서 109,843,661∼110,345,355회였고, 변경 후 3회 모두 4,311,806회였다. 물리적으로 검토할 후보 수를 줄이거나 결과 표시만 빠르게 한 효과로는 이 차이를 설명할 수 없다. 워커가 탐색 중임을 처음 보고한 시점부터 후처리에 진입한 시점까지를 따로 측정하면 다음과 같다.

| 탐색과 워커 회수 | 이전 각 회 | 변경 각 회 | 이전 중앙값 | 변경 중앙값 | 시간 변화 |
|---|---|---|---:|---:|---:|
| 4L PC P7P3 | 8.660, 8.856, 11.858 | 2.668, 2.729, 2.842 | 8.856 | 2.729 | -69.2% |
| 4L PC P7P4 | 5.256, 5.642, 6.187, 5.465 | 5.346, 6.192, 6.769, 6.308 | 5.553 | 6.250 | +12.6% |

P7P4는 개별 공급 조합만으로 완료를 추론하지 않는다. 이전판에서도 이미 전체 큐가 덮이면 상당한 수의 후보에 대해 전체 큐 연산을 생략했다. 이번 측정에서 P7P4의 전체 중앙값은 11.223초에서 13.030초로 16.1% 증가했다. 간선 검사 수는 이전 2,178만∼2,631만 회, 변경 2,104만∼2,517만 회로 겹친다. 탐색과 회수 이후의 시간도 중앙값 5.47초에서 6.54초로 늘었다. 원본과 변경판의 실행 조건을 맞춰도 서버 부하, 브라우저 컴파일과 워커 준비 편차까지 분리하지 못했다. P7P4의 회귀 원인을 특정 코드로 확정할 근거는 부족하며 이 입력에서 가속을 확인하지 못했다.

## Chromium GUI

실제 화면을 조작하는 저장소 측정 도구에 P7P3 기준값을 추가했다. 기존 스크립트는 사전에 등록한 입력만 받았기 때문에 최초 P7P3 시도는 탐색 전에 거절됐다. 허용한 SRS+ 조합에 대해 이전판의 개수, 집합 해시, 전체 성공 큐 수를 확인하도록 했다. 이 변경은 벤치마크 전용이다.

4L 빈 필드, SRS+, 홀드 허용, 전체 큐 가시성, 9워커로 각 버전에서 첫 100개를 확인한 뒤 다음 페이지를 클릭해 총 200개 키의 중복과 순서를 검사했다. 아래는 마지막 교차 실험의 초 단위 시간이다. 다음 페이지는 클릭 이후 추가 시간이다.

| 큐 | 버전 | 최종 응답 | 첫 페이지 | 다음 페이지 |
|---|---|---:|---:|---:|
| P7P3 | 이전 | 13.359 | 13.419 | 0.246 |
| P7P3 | 변경 | 6.746 | 6.830 | 0.201 |
| P7P4 | 이전 | 13.885 | 13.943 | 0.255 |
| P7P4 | 변경 | 14.416 | 14.475 | 0.224 |

P7P3 첫 페이지는 49.1% 단축됐다. P7P4 첫 페이지는 3.8% 길어졌고, 변경판으로 앞서 한 차례 더 측정한 P7P4의 첫 페이지는 13.740초였다. GUI 한 쌍만으로 브라우저별 차이나 모바일 성능을 추정하지 않았다.

## P7P3의 공급량과 성공 큐

4L 빈 필드는 40칸이므로 두 입력 모두 10개를 놓는다. P7P3은 큐를 다 쓰고 P7P4는 한 개를 남긴다. 첫 가방을 전부 소비하는 P7P3의 경우 두 번째 가방의 세 종류를 고르는 방법은 35개다. 한 조합이 대표하는 원본 큐 수는 7! × 3! = 30,240이다. 서로 다른 조합으로 같은 큐를 성공시킬 수 없다. 한 조합에서 성공 큐가 모두 찼더라도 전체 큐를 기준으로 한 완료 신호는 오지 않는다. P7P4에서는 남길 미노가 달라질 수 있어 서로 다른 배치 조합이 같은 원본 큐를 덮을 수 있다. 여러 워커가 합쳐서 전체 큐를 덮었다는 증명이 일찍 나온다.

그 차이를 다음처럼 이용했다.

1. 초기 홀드가 비었고 원본 큐를 전부 소비하며 7종 가방 경계와 전체 순열 수가 확인되는 경우에만 조합별 크기를 계산한다. 일반식은 완전 가방 수를 b, 마지막 가방에서 쓴 개수를 r이라 할 때 (7!)ᵇ × r!이다. 이번 물리 경로는 기존 비트셋 표현 범위에서만 적용한다. 여섯 조각으로부터 다음 하나를 추론해 실제로 놓을 수 있는 공급은 제외한다.
2. 워커가 조합을 바꾸면 직전 결과를 합집합에 반영하고 지금까지 성공한 원본 큐 수를 기억한다. 같은 조합에서 추가된 성공 큐 수가 위의 크기와 같으면 그 조합은 완전히 덮였다. 재방문의 경우 이전 성공분이 증가량에서 빠지므로 판정이 늦어질 수 있다. 64개 단위로 검사해도 이 성질이 유지된다. 다른 워커의 결과를 임의로 더하지 않는다. 외부 행 목록은 로컬 생성기의 조합 증명을 상속하지 않는다.
3. 조합이 완성된 뒤에도 각각의 해법에 물리적으로 가능한 순서가 있는지 판정한다. 한 경로가 확인되면 순서 전체를 다시 열거하지 않아도 된다. 전체 성공 큐 결과와 대표 경로의 원본 증거는 유지한다. 개별 해법 확률이나 점수, 실패 큐, 커버 행을 요구하는 경우 이 생략을 쓰지 않는다.

### 공급 증명

홀드가 없으면 첫 일곱 위치의 종류가 다르고 남은 종류도 서로 다르므로 그 순서대로 공급하면 된다. 일곱 개 이하인 전량 소비 입력은 조합 자체에 중복이 없다.

홀드를 쓰는 긴 입력은 첫 여섯 위치에서 같은 종류를 두 번 놓을 수 없다. 여섯 번 놓는 동안 최대 일곱 개를 보기 때문이다. 반대로 이 조건을 통과한 물리 경로를 잡자. 앞 여섯 종류에 없는 G를 먼저 홀드하고 그 여섯 개를 순서대로 놓는다. 이후 순서에는 G가 적어도 하나 있으며 G 이외의 종류는 최대 한 번씩만 나온다. 마지막 G를 뺀 나머지 순서가 합법적인 두 번째 가방의 접두어다. 마지막 G 전까지는 현재 미노를 놓고 그 G부터는 홀드를 교환하며 마지막에 보유 미노를 소모한다. G가 맨 마지막이면 그대로 방출하면 된다. 이 구성은 10번째 배치 뒤의 추가 미노에 의존하지 않는다.

이 증명은 원본 큐 중 하나 이상이 존재함을 보인다. 어떤 큐가 성공하는지 전부 복원하지는 못하므로 이미 확인한 합집합을 유지할 수 있는 경우에 한정한다.

별도로 부분 필드 세 가지를 각각 같은 웹 워커에서 연속 3회 실행했다. 첫 실행도 포함한다. P7P2 홀드 허용은 간선 검사가 8,926,775회에서 941,676회로 줄었다. 연속 실행의 중앙값이 28.7% 줄었으나 새 브라우저 1회 비교에서는 늘어났다. 홀드를 끈 P7P2와 P7의 간선 검사는 각각 335,209회와 1,298,337회로 이전판과 같았다. 두 입력의 응답 시간은 악화됐다. 짧은 입력의 편차를 감안해도 이들에서 가속을 주장할 수 없다.

| 동일 워커 재사용 | 이전 각 회 | 변경 각 회 | 이전 중앙값 | 변경 중앙값 | 시간 변화 |
|---|---|---|---:|---:|---:|
| 4L 부분 필드 P7P2 홀드 | 2.517, 2.023, 1.823 | 1.988, 0.966, 1.443 | 2.023 | 1.443 | -28.7% |
| 4L 부분 필드 P7P2 홀드 끔 | 1.988, 0.543, 0.556 | 0.883, 1.174, 0.484 | 0.556 | 0.883 | +58.9% |
| 4L 부분 필드 P7 | 1.466, 0.284, 0.284 | 0.595, 0.593, 0.734 | 0.284 | 0.595 | +109.3% |

## PC와 빌드 최소 해법

### 첫 결과와 이후 페이지

두 제품 모두 의존성 탐색이 만든 해법별 성공 큐 비트셋을 입력으로 받는다. 앱의 `portfolio_alternative_store`는 한 집합만 요청하고 후속 탐색 상태를 보관한다. GUI는 다른 최소 집합을 자동으로 미리 읽지 않는다. 빌드에서 첫 구성원 페이지를 가져오는 요청은 한 번 더 있다. 한 페이지의 구성원 표시 한도와 서로 다른 최소 집합 수는 별개다. CLI에서 후속 계산은 명시적인 스냅숏 저장과 재개로 이어진다. 요청이 없어도 모든 동점 집합을 계산하는 백그라운드 작업은 추가하지 않았다.

최소 크기가 증명된 집합을 찾은 뒤 첫 결과로 외부에 제공하려면 기존 정렬 기준도 만족해야 한다. 임의의 증명용 집합을 먼저 노출하면 첫 키와 페이지 재개 순서가 바뀐다. 그래서 첫 집합을 찾는 연산에 집중했다.

### 증명 재사용

- 미충족 큐에 음이 아닌 정수 가중치를 부여한다. 그 합을 N, 현재 선택 가능한 각 해법이 덮는 가중치 합의 최댓값을 D라 두면 추가 해법이 최소 ⌈N/D⌉개 필요하다. 이전 분기에서 쓰던 가중치를 현재 남은 큐에 제한하되 다시 선택 가능해진 행까지 포함해 D를 계산한다. 한 큐의 가중치를 그 큐를 덮는 모든 행의 여유 중 최솟값만큼 증가시켜도 어느 행도 D를 넘지 않는다. 이 하한만으로 분기를 버릴 수 없을 때는 기존 정확 알고리즘을 계속한다.
- 이미 증명한 최소 집합에서 한 행을 뺄 때 새로 누락되는 큐는 그 행만 덮던 열에 한정된다. 이 열을 사전순 첫 후보가 모두 덮으면 기존 해법의 크기와 커버리지를 보존하면서 교환할 수 있다. 표준 비트 연산으로 최대 64개 교환 후보를 한 번에 거른다. 교환 실패를 불가능의 근거로 쓰지 않는다.

후보 246개가 덮는 큐 5,040개에서 최솟값은 25개였다. PC는 첫 집합을 받기까지 두 번 모두 단축됐다. 빌드는 3회 중 2회가 단축돼 중앙값이 35.634초에서 32.861초로 줄었다. 반면 55.425초가 걸린 실행을 포함한 산술평균은 37.356초에서 39.961초로 7.0% 늘었다. PC에서 확인한 효과와 교환 및 하한의 정확성에 근거해 공용 구현을 유지하되 빌드의 연산 시간이 안정적으로 줄었다고 판단하지 않았다. 두 변경을 함께 적용했으므로 각각의 기여도는 알 수 없다.

## PC 점수의 가중합

필드 f, 큐 p, 실행 경로 t의 점수를 s(f,p,t)로 두면 필드 평균은 기존과 같은 Σₚ wₚ maxₜ s(f,p,t)다. 실패 큐의 점수는 0이고 기존 분모를 유지한다. 큐별 최고점은 max_f maxₜ s(f,p,t)다. 이 두 계산은 각 필드와 큐의 최고점만 공유해도 된다.

검증된 분산 결과가 필드, 큐, 경로 순으로 정렬돼 있을 때 첫 순회에서 각 필드의 가중합과 큐별 최고점, 동점 필드 수를 계산한다. 동점 수의 누적합으로 각 큐의 출력 위치를 정한 다음 두 번째 순회에서 동점 필드별 대표 경로와 공격량을 원래 순서로 채운다. 원본 전체를 다시 복제해 정렬하지 않는다. 경로 문자열은 가능한 곳에서 검증 후 소유권을 넘긴다. 필드 내 부동소수점 누적 순서는 그대로다.

검증 이후 경로 수 C, 필드 수 F, 큐 수 P, 동점 필드·큐 쌍 수 W에 대해 이 축약 단계는 문자열 처리 외에 O(C + F log F + P + W)다. 기존 계산을 포함한 전체 탐색의 복잡도는 이 식으로 표현할 수 없다. 모든 필드가 동점이라면 W 자체가 크며 원본 증거와 워커 간 직렬화도 남는다. 불완전하거나 정렬·유일성 요건을 만족하지 않는 결과는 기존 검증 절차를 거친다.

점수는 한 번씩 실행했을 때 67.238초에서 65.743초로 줄었다. 후처리 진입 이후 응답까지 26.197초에서 24.757초로 줄었고, 응답의 `runtime_memory_bytes`는 3,232MiB에서 3,004.75MiB로 감소했다. 절약량은 227.25MiB다. 이 값에는 별도 워커를 포함한 브라우저 전체의 최대 RSS가 반영되지 않는다. 점수 탐색 시간은 약 40초로 비슷하고 반복 측정이 부족하므로, 계산 속도에 대해서는 확실한 개선을 주장하지 않는다.

## 다른 제품 점검

같은 제품 빌드의 셋업, visible-7, 5L 빌드 확률, 스핀, 구축 100%, 데미지, REN, 빌드 최고점 최소 집합도 표에 포함했다. 이들은 전체 범위의 회귀 점검이며, 이번에 정방향 탐색 알고리즘이나 웹 워커 배분을 변경하지 않았다. REN은 양쪽 측정 모두 느려졌고 셋업과 빌드 확률은 순서에 따라 우열이 달라졌다. 원인이 확인되지 않은 차이는 개선으로 간주하지 않았다.

추가로 B2B 보존 구축 100%, 경계 리커버리, 스핀 구조, 제출 커버·B2B 커버·커버율·최소 해법·점수와 셋업 점수의 9개 경로에서 이전판의 기록과 결과를 대조했다. 이 비교는 결과 검증에만 사용했다. 총 25개 입력의 96개 워커 결과에서 입력 문자열과 성공 여부를 확인하고, 수집한 응답의 스칼라 값 및 중첩 배열·객체 해시를 기준값과 대조했다. 전체 조합의 모든 옵션을 전수 검사한 것은 아니다.

## 검증과 한계

- 성공 큐 계산과 개별 해법 판정은 별개의 요구 사항이다. 4L P7P3에서 두 버전 모두 29,856,840개 후보 가운데 물리 접두어 가지치기 후 534,334개를 내보냈다. 해법은 208,437개, 정규화 집합 해시는 `cts1:938c9254b965d33b`, 성공 큐는 1,058,400개다. P7P4는 해법 456,923개, 해시 `cts1:98ebe8726537b29f`, 성공 큐 4,233,600개다. 대표 경로와 정규화된 결과 배열도 이전판과 대조했다. 중복을 포함한 실제 검사량은 달라진다.
- PC 최소 해법과 빌드 최소 해법은 같은 246개 후보와 5,040큐를 사용했다. 각각 첫 집합 ID `947b578112f18dea914a3ebd277d347e4e82803a39cdc8b6a54c8174ef395983`, 빌드 페이지 원본 ID `c29ba44c0960d61216f07603b2f1b2603949c0cb8b033dc38c413e6d8478add1`을 확인했다. PC 첫 응답에서 알려진 집합 수는 1이고 전체 동점 집합 수는 미확정이다. 모든 동점 집합을 열거하는 데 드는 시간은 측정하지 않았다.
- PC 점수는 5,040큐를 독립적으로 계산한 720큐씩의 7개 묶음과 대조했다. 2,709개 필드의 평균에 원래 분모를 곱해 각 점수 합과 성공 수를 확인했다. 큐별 최고점 합은 27,883,200, 평균은 5,532.380952380952다. 전체 필드 배열 SHA-256은 `0e402b379807c2af989597e2f0ebc7c072e6389d70ed5e9a1c5016bbaead3c48`이다. 각 평균을 기존 행렬 기준과 비트 단위로 대조하는 비균등 가중치 단위 테스트도 수행했다.
- 커버 라이브러리 241개, 코어 선별 36개, 앱 선별 79개, WASM 선별 83개 테스트가 통과했다. 처음에 테스트 두 개가 동시에 실행되도록 설정했을 때 WASM 테스트 중 39개가 실패했다. 실행 자원을 공유하는 동일 바이너리를 테스트 하나씩 실행하자 위 83개가 모두 통과했다. 검색 워커 수는 각 테스트에 선언된 값 그대로다.

## 재현 입력

아래는 Chromium 워커가 받은 명령 문자열이다. 화면 측정은 저장소의 `scripts/benchmark/run-pc-gui-chromium.mjs`로 두 버전을 번갈아 열었다. 결과 비교에는 완료 상태, 주요 개수와 확률, 대표 경로, 해법 키 및 중첩 결과 배열의 해시를 사용했다. 시간과 작업량 카운터를 결과 동일성의 조건으로 쓰지 않았다.

```text
clearra pc --lines 4 --patterns P7P3 --count unique --rule srs-plus --queue-knowledge oracle --backend cpu --no-backend-fallback --workers 9 --use-all-cpu-threads
clearra pc --lines 4 --patterns P7P4 --count unique --rule srs-plus --queue-knowledge oracle --backend cpu --no-backend-fallback --workers 9 --use-all-cpu-threads
clearra pc --lines 4 --height 4 --board-mask 0xf --pieces 9 --patterns P7P2 --count unique --rule srs-plus --queue-knowledge oracle --backend cpu --no-backend-fallback --workers 6
clearra pc --lines 4 --height 4 --board-mask 0xf --pieces 9 --patterns P7P2 --no-hold --count unique --rule srs-plus --queue-knowledge oracle --backend cpu --no-backend-fallback --workers 6
clearra pc --lines 4 --height 4 --board-mask 0x1c0701c07 --pieces 7 --patterns P7 --count unique --rule srs-plus --queue-knowledge oracle --backend cpu --no-backend-fallback --workers 6
clearra pc minimals --lines 4 --board-mask 0x3c0f03c0f --height 4 --pieces 6 --patterns P7 --rule srs-plus --backend cpu --no-backend-fallback --workers 6
clearra build cover --base-mask 0x3c0f03c0f --target-mask 0xfc3f0fc3f0 --height 4 --hold empty --patterns P7 --queue-knowledge oracle --objective min-cover --rule srs-plus --workers 6
clearra pc score --lines 4 --patterns [IOTJSZL]!IOT --score-profile tetrio --spin-profile t-spins --initial-b2b 0 --rule srs-plus --workers 6
clearra setup joint --remaining IOT --qb SZ --max-setup-pieces 2 --workers 6
clearra setup joint --remaining IOT --qb SZ --max-setup-pieces 2 --queue-knowledge visible-7 --workers 6
clearra build-probability --base-mask 0 --target-mask 0x318e3fdffffff --height 5 --hold empty --patterns P7[^T]4 --aggregate buildability --rule srs-plus --workers 6
clearra spin-finder --board-mask 0x280f8ffff8f --height 8 --queue IOTSZ --hold --rule srs-plus --spin-profile t-spins-plus --lines 1 --workers 6
clearra build-100 --board-mask 0x3c0ff --patterns [IOTJ]! --hold --rule srs-plus --spin-profile all-mini-plus --workers 6
clearra ren --board-mask 0xff3fcff3fcff3fc --height 8 --patterns P7 --hold --rule srs-plus --workers 6
clearra build-probability --base-mask 0x3c0f03c0f --target-mask 0xfc3f0fc3f0 --height 4 --hold empty --patterns P7 --aggregate buildability --result-mode highest-score-minimum-set --score-profile guideline --initial-b2b 0 --rule srs-plus --workers 6
clearra damage --board-mask 0x300c0f03e1f8f --height 8 --patterns [OLJTS]! --no-hold --rule srs-plus --spin-profile t-spins --workers 6
clearra build-100 --board-mask 0x3c0ff --patterns [IOTJ]! --hold --rule srs-plus --spin-profile all-mini-plus --preserve-b2b --workers 6
clearra recovery build --start-mask 0 --middle-mask 0x41ddff --result-mask 0x8020080200 --height 8 --first-supply P4 --second-supply P4 --allow-piece-exchange --workers 6
clearra spin-structure search --board-mask 0x14000043ff --height 4 --pieces T --spin-profile t-spins --lines any --fill-top 4 --max-placements 1 --workers 6
clearra build evaluate cover --solution-format ctk3 --solution-document ctk3_w0kEQAU__PDDvycAoMMVAgjBgh9--OHfW4rtRpjtH3Yf --patterns P7 --hold empty --rule srs-plus --objective all --workers 6
clearra build evaluate b2b-cover --solution-format ctk3 --solution-document ctk3_w0kEQAU__PDDvycAoMMVAgjBgh9--OHfW4rtRpjtH3Yf --patterns P7 --hold empty --rule srs-plus --objective all --workers 6
clearra build evaluate cover-percent --solution-format ctk3 --solution-document ctk3_w0kEQAU__PDDvycAoMMVAgjBgh9--OHfW4rtRpjtH3Yf --patterns P7 --hold empty --rule srs-plus --objective unique --workers 6
clearra build evaluate minimals --solution-format ctk3 --solution-document ctk3_w0kEQAU__PDDvycAoMMVAgjBgh9--OHfW4rtRpjtH3Yf --patterns P7 --hold empty --rule srs-plus --objective min-cover --workers 6
clearra build evaluate score --solution-format ctk3 --solution-document ctk3_w0kEQAU__PDDvycAoMMVAgjBgh9--OHfW4rtRpjtH3Yf --patterns P7 --hold empty --rule srs-plus --objective max-score-cover --score-profile jstris-ultra --initial-b2b 7 --workers 6
clearra setup score --document-format ctk3 --document ctk3_w0kEQAU__PDDvycAoMMVAgjBgh9--OHfW4rtRpjtH3Yf --setup-queue IOSZJL --solution-queue OOOO --clear 4 --no-hold --score-profile tetrio --initial-b2b 0 --rule srs-plus --workers 6
```
