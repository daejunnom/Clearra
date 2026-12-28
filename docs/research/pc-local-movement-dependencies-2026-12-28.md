# 연구 목표 A. Clearra 제품 PC 탐색의 범용 가속

2026-12-28 · [검토한 Clearra 소스](https://github.com/daejunnom/Clearra/commit/ca85fc30e3f8681897dd71311865c28d12566009) · [연구 목표 B · Hydra용 물리 그래프 생성](pc-graph-projection-2026-12-28.md)

**제품의 목표는 주어진 요청에서 같은 해와 증거를 더 적은 계산으로 얻는 것이다.** ILC·APDP가 후보를 줄인 뒤 남는 이동 검사, 행 좌표 변환, 여러 공급 조건에서 반복되는 검증을 줄인다. 현재 요청에 필요한 후보만 탐색하며 다른 높이의 필드 집합이나 전역 그래프를 미리 만들 필요가 없다.

| 구분 | A · 제품 탐색 가속 | B · Hydra용 오프라인 생성 |
|---|---|---|
| 작업 단위 | 요청, 타일링과 실행한 배치 번호 집합 | 물리판과 누적 삭제 수, 이번 미노 |
| 공급 | 요청의 큐·가방·홀드·관측 조건을 지킨다. 물리 판정은 공급과 분리한다. | 잠금마다 7종 모두 허용한다. 같은 종류의 연속 사용도 허용한다. |
| 공유할 정보 | 같은 타일링 안의 배치 조건, 다른 타일링에 다시 연결할 수 있는 이동 증명 | 여러 물리판의 공통 칸, 미노별 도착 집합, 같은 잔여 행 관계 |
| 완료 기준 | 요청한 타일링·큐별 성공·확률·경로 증거의 일치 | 모든 유효 정점과 미노별 목적지 집합의 일치 |
| 비용 비교 | 요청 전체의 처리 비용과 최대 메모리 | 생성·중복 제거·저장·다시 읽기 비용과 최대 작업 공간 |

두 연구는 독립적으로 진행할 수 있다. 행 삭제, 충돌·접지, 순서가 있는 킥, 증명되지 않은 이동을 정확하게 판정하는 규칙은 공유한다. 각 연구의 탐색 상태와 중단 조건은 따로 정한다. B의 그래프는 제품 배포나 실행의 선행 조건에 포함하지 않는다.

## 무엇을 같은 상태로 보는가

muse918의 비교 대상은 `pc6-generator`의 6행 유효 필드 집합이다. 목표 B는 여기에 미노별로 갈 수 있는 모든 다음 판을 요구한다. Clearra의 비교 예는 OP7P7의 고유 해 전체와 성공 큐 집계다.

| 비교 항목 | muse918 · 자유 공급 6행 | Clearra · OP7P7 |
|---|---|---|
| 기본 상태 | 같은 물리판과 누적 삭제 수 | 같은 타일링에서 놓은 배치 번호의 부분집합 |
| 표현 | 60비트. 완성 행을 아래쪽에 1로 유지 | 소형 64비트 보드, 원본 좌표의 배치와 삭제 마스크 |
| 공급과 홀드 | 매 수 7종 허용. 홀드·가방은 물리 관계 밖에서 처리 | 최초 O와 두 가방의 순열, 홀드, 큐 번호를 보존 |
| 탐색과 종료 | 시작 도달성과 PC 완주 가능성을 교차. 첫 2·4·6줄 PC에서 정지 | 기하 후보를 만든 뒤 합법 배치 순서와 공급을 결합. 요청한 수와 종점을 검사 |
| 중복 제거 | 같은 판에서 이후 가능한 이동, 일부 후반의 동치류 | 잔여 기하, 배치 부분집합, 동일한 후속 미노 순서 집합 |
| 최종 구별 | 필드의 소속. 물리 간선은 별도로 복원 | 원본 칸을 채운 미노별 배치, 해별 성공 큐와 요청한 증거 |

```mermaid
flowchart TD
    subgraph A["Clearra 제품 요청"]
        A1["목표와 공급"] --> A2["기하 후보와 ILC·APDP"]
        A2 --> A3["후보별 합법 배치 관계"]
        A1 --> A4["큐와 홀드 전이"]
        A3 --> A5["요청별 결합"]
        A4 --> A5
        A5 --> A6["고유 해와 성공 큐"]
    end
    subgraph B["muse918의 필드 판정"]
        B1["투영을 통과한 판"] --> B2["빈판에서 도달"]
        B1 --> B3["첫 PC까지 완주"]
        B2 --> B4["교집합"]
        B3 --> B4
        B4 --> B5["유효 필드의 압축 저장"]
    end
```

양쪽 모두 비트보드, 접지 선검사, 직하강 승인, 역방향 이동 판정, 비트 병렬 연산과 완주 불가능한 상태 제거를 활용한다. 줄 삭제는 제품에서 원본 행의 기여자와 투영으로 추적하고, 물리판에서 과거를 찾을 때는 새로 지운 행과 마지막 착지를 함께 복원한다. 지지 분할의 순환 부재와 ILC의 삭제 선후 관계는 검사하는 대상이 다르다.

고정 큐의 첫 성공과 지정 필드의 고유 해는 요청의 제약을 일찍 쓰는 편이 유리하다. 다수의 큐가 같은 물리판에서 출발하면 한 수의 도달성을 공유할 여지가 커진다. 자유 공급 전수 생성에서는 동일한 물리판의 합류가 핵심이다. 스핀·데미지·B2B와 실행 경로는 이력에 따라 보상이 달라지므로 미노별 목적지 목록만으로 재구성할 수 없다. 두 탐색 모두 일반화하면 지수적으로 많은 상태가 나타날 수 있다.

### 두 탐색의 계산량을 비교할 때

기하 탐색의 비용을 $W_G$, 후보 $t$에서 방문한 부분집합 수와 검사한 전이 수를 $V_t,E_t$라 하자. 투영을 통과한 물리판의 수와 그 사이에서 검사한 전이 수는 $F,E_F$로 둔다. 한 수의 이동 검사를 비용 $R$로 통일한 단순 모형은 다음과 같다.

$$
\begin{aligned}
W_A &\sim W_G+\sum_t(V_t+E_tR)+W_{\rm supply}+W_{\rm output},\\
W_{\rm fields} &\sim W_{\rm projection}+W_{\rm join}+F+E_FR+W_{\rm compression}.
\end{aligned}
$$

첫 식에서는 같은 판의 이동 검사가 여러 $t$에 반복될 수 있다. 둘째 식에서는 입력 큐 하나가 필요로 하는 범위를 넘어 필드 집합을 만드는 부담이 있다. 필드 소속을 넘어 목표 B의 전체 인접 목록이 필요하면 간선 복원과 출력 비용이 추가된다. 캐시와 비트 병렬화로 실제 $R$은 일정하지 않으므로 8절의 묶음별 비용으로 다시 비교한다.

| 요청 | 우선 줄일 계산 |
|---|---|
| 고정 큐에서 첫 PC가 가능한가 | 불가능한 공급을 미리 제외하고 첫 성공 후 중단 |
| 지정 필드 또는 OP7P7의 모든 고유 해 | 잔여 피복과 재고를 사용해 후보를 줄이고, 같은 물리 검사는 다른 원본 해에도 사용 |
| 자유 공급의 유효 필드 전수 | 같은 판으로 합류하는 경로와 공통 잔여 행을 합쳐 계산 |
| 많은 큐에 대한 반복 질의 | 같은 물리 전이만 재사용하고 각 큐의 공급 상태를 별도로 결합 |
| 스핀·데미지·B2B·실행 경로 | 점유에만 의존하는 계산을 공유한 뒤 출력이 구별하는 이력을 검증 |

## 제품에서 줄일 계산

**같은 착지의 성공과 실패를 결정하는 칸을 찾고, 그 칸을 채우는 배치의 선후 조건으로 이동 검사를 대체한다.** 예를 들어 L·I·J 뒤에 놓는 O는 옆으로 밀어야 한다. 그 경로에 필요한 여섯 칸의 상태를 두 배치의 실행 여부로 환원하면, 조건이 맞는 부모 전체에서 자세 탐색을 생략할 수 있다.

여기서 부모는 이번 미노를 잠그기 직전의 상태, 자식은 잠금과 줄 삭제를 마친 상태다. 하나의 타일링은 최종적으로 어떤 미노가 원본 좌표의 어느 칸을 채우는지를 정한다. 같은 타일링에 여러 배치 순서가 있을 수 있다.

이 문서는 현행 PC 탐색에 연결할 설계와 그 정확성 조건을 기록한다. 2절의 제품 경로와 기존 실험은 기준 커밋에서 확인했다. [문서 갱신 시점의 브랜치](https://github.com/daejunnom/Clearra/commit/3c0ece8ff9125d57440dc44ed9594ab6ddeb8f18)에서도 이 문서가 인용하는 PC 실행기 소스는 동일하다. 3절 이후에 제시한 O 묶음 판정, 경로 조건의 재사용, 행 좌표와 공급 처리의 일반화는 제안 단계다. 새 실행 시간이나 개선 배율을 측정하지 않았다. 보존용 legal board 자산과 이를 만들던 양방향 생성기는 현재 제품 분석과 향후 설계 범위에서 제외한다.

| 읽을 목적 | 확인할 절 |
|---|---|
| 해를 보존하며 자세 탐색을 생략하는 예 | 1절 LIJO, 3절 칸과 배치의 대응 |
| 기본 경로와 비교 빌드, 제거된 실험의 차이 | 2절 제품 경로와 채택 이력 |
| O 전용 판정과 일반 회전의 차이 | 3절 행 전파, 4절 경로와 차단 증명 |
| 삭제행과 공급 일반화, 전체 해 보존 | 5절 좌표와 공급, 6절 타일링 간 공유 |
| OP7P7의 조합 상한과 실효성 검증 | 7절 공급 증명과 마지막 네 수, 8절 비용과 검증 |

## 1. 같은 4×4에서 마지막 O의 결과가 바뀐다

폭 10, 높이 4인 빈판에서 왼쪽 아래를 $(0,0)$으로 둔다. 열 $2$부터 $5$까지가 분석할 4×4다. 비교를 위해 먼저 세로 I 하나를 박스 밖에 놓은 뒤, 박스 안에 L·I·J·O 순서로 놓는다. 여기서 미노열은 실제 잠금 순서다. 도중에 줄 삭제가 없고, 상공에서 조작할 수 있으며 O의 회전으로 점유 위치가 달라지지 않는 조건이다.

| 행 $y$ | 0열 | 1열 | 2열 | 3열 | 4열 | 5열 | 6~9열 |
|---|---|---|---|---|---|---|---|
| 3 | 통로 | 통로 | J | J | J | I | 바깥 |
| 2 | 통로 | 통로 | O 목표 | O 목표 | J | I | 바깥 |
| 1 | 통로 | 통로 | O 목표 | O 목표 | L | I | 바깥 |
| 0 | 자유 | 자유 | L | L | L | I | 바깥 |

표의 O 목표는 아직 비어 있다. 통로는 아래에서 증명할 여섯 칸을 가리킨다.

L은 맨 아래 세 칸과 오른쪽 위 한 칸을 차지한다. 세로 I는 5열을 채운다. J는 3행의 세 칸과 그 오른쪽 아래 한 칸을 차지한다. 셋 다 직하강해 고정할 수 있다. O의 목표 좌하단은 $(2,1)$이다.

- 위쪽에서 내려오려면 $(2,2)$를 지나야 하는데, 이곳에서 O는 3행의 J와 충돌한다. 오른쪽은 4열의 L·J가 막고 있다.
- 왼쪽 한 칸 옆인 $(1,1)$은 목표로 이어지지만 바로 위 $(1,2)$가 J와 충돌한다. 따라서 최초 진입 시 $(0,1)$에서 시작해 오른쪽으로 두 칸 이동해야 한다.
- 왼쪽 벽이 추가 우회를 막는다. $(0,1)$에 처음 도달하려면 $(0,2)$를 지나야 한다. 반대로 $(0,2)$까지 도달했고 0·1열의 1행이 비어 있으면 한 번 내려 두 번 오른쪽으로 이동할 수 있다. 바닥의 L이 목표를 지지한다.

따라서 이 4행 배치에서 외부에 남는 정확한 조건은 단 하나다. $B$는 O를 놓기 직전의 물리 점유 집합이다.

$$
C=\{0,1\}\times\{1,2,3\},\qquad
\mathrm{CanLock}(O,(2,1))\iff B\cap C=\varnothing.
$$

왼쪽 아래 두 칸은 자유다. 오른쪽 네 열의 상태도 이 판정에 영향을 주지 않는다. 박스 밖 24칸 중 여섯 칸만 확인하면 된다. 고정한 내부와 치수, 표준 O 규칙, 아직 한 줄도 지워지지 않았다는 전제가 필요하다. 4행보다 높은 판에서는 $(0,2)$에 실제로 진입할 수 있는지를 위쪽 영역에서 전달받는다. 왼쪽에 열이 더 있으면 그쪽에서 오는 진입도 추가한다.

### 이동 실패를 순서 조건으로 바꾸기

| 먼저 놓은 바깥 I | 박스 안 잠금 순서 | O의 판정 |
|---|---|---|
| 9열 | L → I → J → O | $(0,2)\to(0,1)\to(1,1)\to(2,1)$ 경로로 성공 |
| 0열 | L → I → J → O | 유일한 왼쪽 입구가 막혀 실패 |
| 0열 | L → I → O → J | 지붕이 생기기 전에 직하강해 성공 |

왼쪽 바깥 I를 먼저 놓아도 O를 J보다 앞서 두면 O가 L 위로 직하강한다. 이후 J가 위를 닫을 수 있다. 남은 1열과 6~9열을 세로 I로 채우면 첫 4줄 PC까지 이어진다. 반대로 바깥 I를 나중으로 미루면 J가 먼저 놓여도 O는 왼쪽으로 진입할 수 있다. 두 성공 수순은 동일한 최종 타일링을 만든다. 박스 안팎을 합쳐 I가 일곱 개다. 이 완성 예는 자유 공급을 전제한다. 표준 7-bag에서 가능한 10수의 예로 사용할 수 없다.

고정 타일링에서 0열과 1열을 채우는 세로 I를 $A_0,A_1$으로 구별하자. L과 박스의 I는 이미 놓여 있고 행 삭제가 없다는 조건 아래에서 $X\prec Y$는 $X$를 먼저 놓는다는 뜻이다. O의 진입 조건은 다음과 같다.

$$
(O\prec J)\quad\lor\quad
\left((O\prec A_0)\land(O\prec A_1)\right).
$$

| J 실행 여부 | 바깥 I 두 개 | 이 순간의 O 진입 |
|---|---|---|
| 미실행 | 어느 경우든 | 직하강 |
| 실행 | 모두 미실행 | 왼쪽에서 진입 |
| 실행 | 하나 이상 실행 | 모든 입구 차단 |

이는 단일 선행 관계보다 풍부하다. $O\prec J$를 항상 강제하면 왼쪽에서 미는 해가 사라진다. O를 항상 바깥 I보다 먼저 두도록 강제하면 J보다 O를 먼저 놓는 해 일부가 사라진다. 이 결과는 O를 놓는 순간의 이동 조건이며, 나머지 수순의 실행 가능성은 해당 전이에서 판정한다.

## 2. 현재 제품은 어디까지 계산하고 있는가

[앱 빌드](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-app/Cargo.toml#L27)는 `placement-dependency-pc` 기능을 켠다. 아래는 이 기능이 실제 후보를 검증하는 흐름이다. 활성 조건을 충족하는 검색과 별도의 증거가 필요한 검색을 구분해야 한다.

| 단계 | 현재 계산 | 국소화의 연결 위치 |
|---|---|---|
| [ILC 행 의존성](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/prefix_dependency.rs#L47) · [기하 후보 묶음](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/geometry_family.rs#L262) | 배치가 가로지르는 빈 행의 삭제 선후 조건으로 불가능한 후보를 제거한다. | 후보 묶음에서는 필요한 조건만 사용한다. 확정된 타일링에서는 칸의 주인까지 이용한다. |
| [APDP](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/geometry_apdp.rs#L43) · [부모 재검사](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/geometry_domain.rs#L9) | 부분 도형과 원래 4칸 배치를 연결한다. SameTile이 이미 보장하는 중복 부모 재검사는 기본으로 생략한다. [확장 경로](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/extended_geometry_domain.rs#L185)도 별도 재검사 플래그를 확인한다. | 정적 기하 후보 생성에 사용한다. 이 정보만으로 슬라이드·회전 성공을 판정할 수 없다. |
| [삭제와 지지](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/operation_dependencies.rs#L46) · [행 투영](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/candidate_row_projection.rs#L52) | 삭제해야 하는 행의 기여자 전부와 지지 후보 중 하나를 확인한다. 물리 접지는 삭제 후 재확인한다. | 이미 계산한 기여자와 칸별 배치 번호를 이동 조건으로 확장한다. |
| [11수 이하](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/symbolic_prefix_domain.rs#L1) · [묶음 검사](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/symbolic_prefix_orders.rs#L1410) | 부분집합을 비트로 묶고 미결 간선을 삭제 상태와 목표별로 모은다. | 여러 부분집합이 같은 이동 조건을 공유할 수 있다. |
| [12~15수 전체 관계](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/symbolic_prefix_sparse.rs#L443) | 접지 가능한 후보에서 시작해 완주 불가능한 간선을 제거한다. 남은 미결은 최대 64개 필드씩 검사하고 다시 정리한다. | 기존 미결 묶음에 먼저 국소 조건을 적용한다. |
| [12~15수의 단일 존재성](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/symbolic_prefix_sparse.rs#L238) · [O 전용 분기](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/symbolic_prefix_sparse.rs#L369) | 조건에 따라 자식 완주를 먼저 검사한다. O에는 검증된 행 판정이 있다. | 첫 성공으로 충분한 출력에서만 조기 종료한다. |
| [7~24행](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/extended_pc_search.rs#L108) · [확장 이동](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/extended_buildup.rs#L647) | 확장 보드와 배치 부분집합을 사용한다. 출력에 따라 실제 회전·점수 증거도 수집한다. | 공용 행 대응·이동 관계를 공유하고 출력별 증거를 보존한다. |

[O 판정](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/monotone_reachability.rs#L442)은 실제 회전 형태와 킥을 확인한 뒤 목표에서 위쪽으로 가로로 연결된 위치를 추적한다. 현재 [단일 O 호출](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/reachability.rs#L2116)은 그 결과 중 도달 여부를 사용한다. 반면 [전체 관계의 묶음 검사](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/reachability.rs#L2097)는 동일한 목표를 갖는 여러 필드에 일반 역방향 자세 탐색을 적용한다. [소닉 드롭과 선행 킥 검사](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/reachability_symbolic_target.rs#L775)도 해당 탐색의 일부다.

[특화 PC의 자격 검사](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-problem/src/search_problem.rs#L778)는 폭 10, 높이 1~6, 완전 소거, 전체 큐 관측, `CountUnique` 등을 요구한다. 11수를 넘으면 일반 고유 해 출력과 구체화된 표준 가방 순열 또는 15수의 고정 첫 드로우와 두 가방 등 추가 조건이 붙는다. 확률 증거, 점수, 실행 제약과 자원 상한도 따로 확인한다. [후보를 받을 수 있는 범위](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/buildup/placement_dependency.rs#L81)와 전체 요청의 자격을 구별해야 한다. 15수는 이 소형 표현의 상한이다.

### 제품에 들어간 범위와 남아 있는 실험

소스에 함수가 있어도 호출자가 같은 결과를 요구하고 활성 조건을 통과해야 효과가 있다. 특히 “후속 수순이 존재하는가”, “지금 이 배치가 가능한가”, “앞으로도 이 배치를 넣을 수 없는가”는 서로 다른 질문이다.

| 상태 | 기준 커밋에서 확인한 범위 | 이번 설계에 주는 제약 |
|---|---|---|
| 제품에서 사용 | [정적 접지와 직하강 통로](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/symbolic_prefix_orders.rs#L1011)는 배치별 지지자·차단자 마스크를 만든다. [희소 존재 판정](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/symbolic_prefix_sparse.rs#L238)은 후보 내부의 성공·실패 부분집합을 기억하며 막힌 배치는 기본적으로 자식의 완주 가능성을 먼저 본다. | 이미 생략한 직하강과 죽은 자식은 비용 절감 추정에서 뺀다. |
| 제품에서 조건부 사용 | [접지 사전 검사](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/grounded_cut.rs#L128)는 적격 공급에서 가방 경계까지 검사하고 재고 정보를 정확한 판정에 넘긴다. | 가방 경계까지의 접지는 한 타일링의 완주 증명과 구별한다. |
| 제품에서 조건부 사용 | [FutureEntry](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/reachability_future_entry.rs)는 초기 점유가 없는 10×6, 15수에서 미래의 모든 허용 삭제 상태를 고려한다. [희소 경로](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/symbolic_prefix_sparse.rs)는 존재 판정과 조건을 만족한 전체 관계의 탐색 전 검사에 사용한다. | 모든 미래 진입이 막혀야 후보 전체를 버린다. 현재 부모의 실패로 다른 부모나 자손까지 지우지 않는다. |
| 제품에서 조건부 사용 | [단일 O 경로](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/reachability.rs#L2116)는 접지와 공통 점유가 확인된 내장 프로필만 받는다. 사용자 정의 킥은 이 경로에서 빠진다. | 전체 관계의 O 묶음 처리와 확장 높이 적용은 별도로 연결하고 검증해야 한다. |
| 존재하지만 이 호출에서 비활성 | [기존 창의 정의](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/conditioned_local_relation.rs#L16)와 [창 내부 탐색](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/reachability_local_relation.rs#L61)은 폭 10, 높이 1~6에서 아래 경계가 $0,\lfloor H/2\rfloor,H$이고 위가 상공까지 이어지는 전폭 창을 쓴다. 내부 착지와 첫 이탈을 기록한다. [현재 조회](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/reachability.rs#L1590)는 상공 진입을 사용한다. [순서 계산](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/symbolic_prefix_orders.rs#L501)은 내장 프로필에 대해 `configure_kick_profile(profile, false)`를 사용한다. | 이 호출에서 기존 창 조회로 절약된다고 계산하지 않는다. 실제 규칙의 소유권은 [설정 함수](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/reachability.rs)에서 유지한다. |
| 비교 빌드 또는 테스트 | [정적 영향 범위](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/reachability_static_influence.rs), [진입 불가 구간](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/reachability_no_entry_components.rs#L59), [순서 있는 킥의 구간 검사](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/reachability_independence.rs), [충돌 관측](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/reachability_symbolic_target.rs#L141)과 [단일 판 조회](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/reachability.rs#L2154)가 있다. [컴파일 조건](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/reachability.rs#L36)을 함께 확인한다. | 영향 범위는 이미 얻은 답을 재사용할 수 있는 범위다. 비교 빌드의 기능을 기본값에 포함해 계산하지 않는다. |
| 비교 빌드 또는 테스트 | [엄격 병렬 접두 실험](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/mod.rs#L143)은 네이티브의 `local-search-ab`와 `parallel`을 함께 요구한다. [기하 간선 재사용 비교](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/buildup.rs#L144)도 테스트 또는 비교 빌드에서만 열린다. | 개별 실험의 활성 여부를 전체 제품의 병렬 처리나 기하 재사용 여부와 구별한다. |
| 테스트에서 검토 | [경계 차단 증명](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/reachability_frontier_certificate_tests.rs)은 서로 포함 관계가 없는 보드 사이의 재사용, 간선 누락, 조건 약화, 규칙 불일치를 검사한다. | 차단 증명의 아이디어는 이미 존재한다. 이번 확장의 대상은 이를 배치 조건으로 표현하고 미결 부모 묶음에 직접 적용하는 단계다. |

기존 연구에서 채택하지 않은 방법도 구별할 필요가 있다.

- [낮은 행 우선과 단일 보드 역탐색 메모](pc-op7p7-structural-cost-2026-12-24.md)는 비교 빌드용이다. [충돌 관측 칸 재사용](pc-movement-proof-sharing-2026-12-24.md)도 `local-search-ab`에서 `CLEARRA_AB_ENTRY_GUARD`를 켤 때만 사용한다. 단일 질의의 역탐색 감소와 기하·공급·출력까지 포함한 전체 비용을 따로 비교해야 한다.
- 직전 성공 경로의 공통 앞부분과 최대 8수의 접미를 이어 쓰는 실험은 복원과 재검사 부담이 남아 제거했다. [후보 간 잔여 집합 공유](pc-shared-membership-2026-12-24.md)도 고정된 완전 피복과 공급 가정에 의존했다. [같은 접두와 공급 상태에서도 남은 타일링에 따라 완주 여부가 달라진다](pc-packed-output-2026-12-24.md).
- [미래 진입 연구](pc-future-entry-2026-12-24.md)에서는 모든 후보의 진입 조건 선계산, 변경된 배치를 전부 소진한 뒤 직전 후보의 판정 재사용, 접지 단계의 하위 트리 행 순서 추가 검사 등을 기본 경로에 남기지 않았다. 공통 조건을 만들고 유지하는 비용도 절감 대상이다.

새 제안은 한 부모에서 얻은 증명으로 **서로 다른 잔여 배치가 있는 여러 부모의 같은 한 수**를 결정한다. 각 자식의 완주 여부와 공급 결과는 해당 자식에서 계속 계산한다. 증명 조건을 만족하는 부모에서는 실제 보드를 매번 구성하거나 탐색 순서를 재현할 필요도 줄어든다.

## 3. 행과 열을 동시에 줄이는 핵심

### O의 경우는 두 행씩 정확하게 계산할 수 있다

상공에서 진입하며 이동이 좌우·하강뿐인 O를 생각하자. 활성 행 $y$의 빈 칸을 $E_y$로 두고 각 행의 0번 비트를 왼쪽으로 정한다. $P_y=E_y\land(E_y\gg1)$는 같은 행에서 가로 두 칸이 비는 위치다. 이어서

$$
F_y=P_y\land P_{y+1}
$$

가 O를 놓을 수 있는 좌하단 위치 전체다. 폭 10에서 9비트면 충분하다. 위에서 내려올 수 있는 위치와 $F_y$를 교차하고 그 위치에 닿는 가로 연결 구간 전체로 확장한다.

$$
R_y=\operatorname{closure}_{F_y}(R_{y+1}\cap F_y),\qquad
L_y=R_y\setminus F_{y-1}.
$$

$R_y$는 도달 위치, $L_y$는 고정 가능 위치다. 바닥 아래의 $F_{-1}$은 공집합이고 상공의 진입은 허용된 모든 열이다. 한 높이에 처음 들어오는 동작은 하강이고 그 뒤의 좌우 이동은 같은 가로 구간 안에서만 일어난다. 이 귀납으로 식이 정확하다. [현재 구현](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/monotone_reachability.rs#L442)은 한 목표에서 상공으로 거꾸로 따라간다.

가로 구간이 잘린 경계에 닿으면 이웃 영역에서 경계를 넘어올 수 있는지를 전달받는다. 행의 일부를 좌우로 확장할 때는 O가 두 열을 점유하므로 조각이 경계를 가로지르는 경우까지 읽는다. 각 위치는 막힘·빈 위치·진입한 빈 위치의 세 값으로 표현할 수 있어, 가로 $b$개 위치의 내부 폐쇄 입력은 최대 $3^b$가지다. $b=4$면 81가지다. 경계 전달과 접지 비용은 따로 남는다.

**64개 필드를 함께 처리할 때** 각 위치의 비트를 필드 번호별 64비트 정수로 바꾸면 같은 원리가 그대로 적용된다. 위치 $i$에 대해 빈 필드 집합을 $F_i$, 그 높이의 진입 필드 집합을 $I_i$라 두면 다음 두 방향 계산으로 가로 폐쇄가 끝난다.

$$
L_i=F_i\cap(I_i\cup L_{i-1}),\qquad
R_i=F_i\cap(I_i\cup R_{i+1}).
$$

이 행의 위치 $i$에 도달 가능한 필드는 $L_i\cup R_i$다. 양쪽 끝은 보드 벽일 때만 빈 집합으로 시작하며, 내부 경계에는 이웃에서 넘어온 집합을 쓴다. 여러 필드가 다른 길을 사용해도 같은 비트 번호로 계산하므로 경로를 섞지 않는다. 이미 직하강과 접지가 확인된 필드는 다시 검사할 필요가 없다. 단일 보드 표현에서 쓰는 비트 이동은 열 번호에 작용한다. 묶음 표현에서는 각 단어의 비트가 서로 다른 필드이므로 옆 열의 단어를 읽어야 한다.

### 칸의 상태를 배치 순서 조건으로 옮긴다

하나의 완성 타일링 $T$에서 이미 놓은 배치 번호 집합을 $S$, 삭제된 원본 행 집합을 $D$라고 하자. 행 대응을 고정하면 물리 칸 집합 $C$를 점유할 수 있는 배치 번호는 미리 구할 수 있다. 이를 $M_D(C)$라고 쓰면

$$
\mathrm{Empty}_D(C,S)\iff
(C\cap B_{0,D}=\varnothing)\land(S\cap M_D(C)=\varnothing).
$$

$B_{0,D}$는 같은 행 대응으로 압축한 초기판이다. 처음부터 차 있던 칸과 이미 배치된 미노의 칸을 구분한다. 같은 종류의 I라도 위치가 다르면 다른 배치 번호다. 보드 경계 밖은 이동 규칙에 따라 별도로 판정한다. 움직이는 미노 자체는 점유판에 포함하지 않는다. 위 식은 [현재 직하강·지지 검사](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/symbolic_prefix_orders.rs#L1011)가 쓰는 원리의 확장이다.

LIJO의 통로 여섯 칸은 예시 타일링에서 바깥 I 두 개의 배치 여부로 줄어든다. J가 놓인 뒤에는 두 비트가 모두 꺼져 있어야 한다. 매번 O의 실제 경로를 탐색할 필요가 없다. 64개 필드에서 이 검사는 두 I의 점유 비트를 합쳐 제외하는 것으로 끝난다.

**다른 타일링에 재사용할 때** 칸 좌표와 경계 조건으로 된 원식을 공유한다. 배치 번호는 현재 타일링에서 다시 연결한다. 같은 배치 번호가 다른 타일링에서도 같은 칸을 뜻한다고 가정하지 않는다.

### 미결 부모 묶음에서 실제로 생략하는 연산

한 타일링, 삭제 집합, 목표 배치, 허용 자세와 규칙을 고정한다. [희소 경로](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/symbolic_prefix_sparse.rs#L443)는 이미 각 배치 $i$에 대해 이를 실행한 부모들의 64비트 집합 $X_i$를 만든다. 이 시점이 전체 점유 비트열을 만들기 전에 조건을 적용할 수 있는 위치다. 조밀한 경로의 부분집합 번호도 같은 의미로 읽을 수 있다.

1. 접지와 선행 관계를 통과한 낙관적 그래프에서 완주하지 못하는 간선을 먼저 지운다. 남은 미결 부모의 집합을 $U$로 둔다. 규칙, 보드 경계, 초기 점유, 허용된 시작 자세, 목표와 출력 종류를 증명의 전제로 함께 기록한다.
2. 초기 점유와 겹치지 않는 $C$에 대해 $U$ 중 해당 칸들이 모두 빈 부모는 $U\setminus\bigcup_{i\in M_D(C)}X_i$다. 초기 점유와 겹치면 공집합이다. LIJO에서 L과 내부 I를 전제하면 성공 부모는 $(U\setminus X_J)\cup(U\setminus(X_{A_0}\cup X_{A_1}))$다. 유효 비트 바깥을 보수 연산에 섞지 않는다.
3. 경로 증명으로 성공이 확정된 집합 $P$와 차단 증명으로 실패가 확정된 집합 $N$을 만든다. $P$의 간선을 유지하고 $N$의 간선을 지운다. $U\setminus(P\cup N)$에만 일반 이동 검사를 요청한다. 미결이 없으면 이 목표의 점유 비트열 구성과 일반 역탐색을 모두 건너뛸 수 있다. 일부만 남으면 재배열 비용과 기존 비트열 재사용 비용을 비교한다.
4. $P\cap N$에 원소가 생기면 증명의 전제나 구현이 잘못됐다. 해당 증명을 폐기하고 원래 미결 묶음을 독립적인 정확 경로로 재판정한다. 검증 빌드에서는 충돌한 조건을 오류로 보고한다.
5. 간선을 제거한 뒤 [`prune_dead`와 `retain_reachable`](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/symbolic_prefix_sparse.rs)로 종점까지 이어지는지와 시작점에서 오는지를 다시 확인한다. 한 목표가 실패해도 형제 배치의 간선은 그대로 둔다.

경로를 찾을 때 이미 확인한 조건에서 짧은 증명을 추출하거나 O처럼 직접 조건을 만들 수 있다. 필요한 항만 지연 생성한다. 배치 번호가 바뀌면 칸에 다시 연결하고, 가정이 맞지 않거나 예산을 넘기면 미결로 둔다. 캐시를 비워도 정확한 결과는 유지돼야 한다. 요청 자체가 취소되면 취소를 전파한다.

```mermaid
flowchart TD
    P["삭제행과 목표 자세 확정"] --> G["접지와 직하강"]
    G -->|접지 실패| N["해당 간선 제거"]
    G -->|직하강 가능| Y["해당 간선 유지"]
    G -->|미결| C["배치 조건과 국소 이동"]
    C -->|경로 증명| Y
    C -->|모든 입구 차단| N
    C -->|영역 이탈| R["이웃에 경계 자세 전달"]
    R -->|새로 도달한 자세| C
    C -->|미결 또는 예산 소진| X["정확한 이동 검사"]
    X -->|성공| Y
    X -->|실패 확정| N
```

이 흐름은 한 배치의 존재성을 묻는 경우다. 묶음의 각 비트는 해당 물리판 안에서만 전파한다. 경계에서 더 들어올 경로가 없음을 확인하기 전에는 차단을 확정하지 않는다.

## 4. 회전이 있는 미노도 국소화할 수 있는가

### 한 번의 이동은 작은 범위에서 결정된다

자세 $p$의 점유가 충돌하지 않는다는 조건을 $F(p)$라고 하자. 같은 회전 입력의 순서 있는 후보가 $q_1,\ldots,q_m$이면 $j$번째 후보가 선택될 정확한 조건은

$$
G_j=F(p)\land F(q_j)\land\bigwedge_{i<j}\neg F(q_i).
$$

벽을 벗어나는 자세도 불가능하다고 처리한다. 기하적으로 가능한 후보만 미리 남길 때도 원래 우선순위를 유지한다. 이 조건은 출발 자세와 먼저 시도하는 후보를 포함해 최대 $4(j+1)$개 칸의 점유를 읽는다. 중복 칸은 합칠 수 있다. 착지의 지지 조건은 별도로 확인한다. 직사각형 전체의 점유를 키로 저장할 필요가 없다.

| 실제로 선택된 킥 순번 | 1 | 2 | 3 | 4 | 5 |
|---|---:|---:|---:|---:|---:|
| 한 회전에서 읽는 칸 수 상한 | 8 | 12 | 16 | 20 | 24 |

각 칸을 3절의 배치 번호로 치환하면 이 한 동작도 배치 여부의 논리식이 된다. 여러 동작의 합집합이 읽는 칸 수는 더 커질 수 있다.

선행 킥을 막던 칸을 제거하면 먼저 성공하는 후보가 달라질 수 있다. 따라서 일반 회전에서는 점유가 줄어들수록 기존 경로가 유지된다는 가정을 사용할 수 없다. 역탐색에서는 [정방향 첫 성공 조건](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/reachability_symbolic_target.rs#L775)을 만족하는 간선만 뒤집는다.

### 경로 전체는 경계를 통해 연결한다

1. [공통 이동 위상](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/movement_topology.rs#L92)의 자세 $(x,y,r)$를 행·열 구간에 귀속한다. 입력 이력이 필요 없는 도달성에서는 같은 회전과 높이에서 좌우로 서로 이동할 수 있는 위치를 하나의 가로 구간으로 합칠 수 있다. 이때 회전·하강 간선은 구간 안의 모든 위치에서 수집한다.
2. 하나의 진입 자세에서 시작하여 내부 목표와 처음으로 구간을 벗어나는 자세를 구한다. 착지 직사각형 바깥으로 나온 미노의 칸과 앞선 킥 후보까지 실제 보드로 확인한다. 킥이 구간을 건너뛰면 실제 목적 구간으로 전달한다.
3. 새로 도달한 자세만 이웃의 입력에 추가한다. 나갔다가 되돌아오는 경로와 위로 올라가는 킥이 있으므로 새 진입이 없어질 때까지 반복한다. 목표에서 시작하는 역방향도 같은 원리다.
4. 한 목표의 이동 가능성은 경로 하나로 확정된다. 도달 불가능 판정은 진입이 완전히 소진됐거나, 도달을 막는 조건이 증명됐을 때 내린다. 처리 비용이 커지면 기존 정확 탐색이 남은 판정을 맡는다.

실제 경로를 구간을 벗어나는 지점에서 나누면 각각의 조각은 해당 구간이 보고한 내부 경로다. 반대로 보고된 경로를 같은 필드의 동일한 경계 자세에서 이어 붙이면 합법적인 전체 경로를 얻는다. 고정된 보드의 도달 관계 $T$는 진입 집합 $E$에 대해 다음을 만족한다.

$$
T(E)=\bigcup_{e\in E} T(\{e\}).
$$

따라서 경계 자세가 $b$개인 구간에서 진입 집합 $2^b$개를 미리 만들 필요가 없다. 필요한 진입 자세별로 최대 $b$개 관계 행을 구한다. 각 행의 출구 비트까지 저장하면 경계 간 관계에 $O(b^2)$비트가 들 수 있다. 이 비교는 물리 보드와 이동 규칙이 고정된 경우다.

### 같은 검사를 다시 하지 않기 위한 성공·실패 조건

| 결과 | 재사용 근거 | 주의점 |
|---|---|---|
| 성공 | 실제 경로 하나의 빈칸, 앞선 킥을 막는 장애물, 최종 접지를 보존한다. | 하나의 경로가 사라져도 다른 경로가 있을 수 있다. 조건 불일치는 미결로 돌린다. |
| 실패 | 시작점과 목표를 분리하는 모든 경계 간선이 비활성이라는 증거를 보존한다. | 단일 진입로 차단만으로는 부족하다. 회전으로 들어오는 경로까지 포함한다. |

실패 증명에는 가능한 자세 전체에 가상 시작점과 목표점을 붙인다. 정확 탐색에서 시작점이 도달한 집합을 $U$라 하자. 목표가 $U$ 밖에 있고 $U$에서 외부로 나가는 **모든 잠재 간선**이 막힌 조건을 유지하면 다른 필드에서도 목표에 도달할 수 없다. 역방향에서는 목표에 도달 가능한 집합으로 들어오는 모든 간선을 같은 방식으로 다룬다. 내부의 모든 탐색 순서를 재현할 필요가 없다. 장애물 하나로 여러 간선을 차단할 수 있다. 소닉 드롭을 원시 간선으로 취급한다면 경로 중간의 빈칸과 멈춤 조건도 확인한다. 하강을 여러 번 반복할 수 있는 도달성 문제에서는 단위 하강으로 풀어 증명해도 된다.

성공 경로의 조건은 각 동작 조건의 논리곱이다. 여러 경로를 발견하면 그 조건의 논리합을 사용할 수 있다. 차단은 바깥으로 나가는 모든 잠재 간선에 대해 각각 하나 이상의 비활성 사유가 유지돼야 한다. 예를 들어 회전의 목적지가 비어 있어도 앞선 킥이 성공하면 그 간선은 차단된다. 차단에 쓴 조건 하나가 깨지면 다른 증명이나 정확 검사를 요청한다.

이 두 증명은 존재성에 관한 것이다. 회전별 점수, 스핀, 입력 비용, 모든 착지 자세가 필요한 출력에서는 해당 증거의 종류별로 상태와 결과를 구분한다.

### 점유가 서로 다른 필드에 대한 보수적 상한과 하한

muse918의 묶음 판정에서 가져올 수 있는 또 하나의 원리다. 같은 좌표계에 있는 보드들의 교집합을 $A$, 합집합을 $B$로 두면 각 보드 $b$에 대해 $A\subseteq b\subseteq B$다. $F_X(q)$를 보드 $X$에서 자세 $q$가 충돌하지 않는 조건으로 둔다.

$$
G_j^- = F_B(p)\land F_B(q_j)\land\bigwedge_{i<j}\neg F_A(q_i),
\qquad
G_j^+ = F_A(p)\land F_A(q_j)\land\bigwedge_{i<j}\neg F_B(q_i).
$$

각 자세의 비충돌은 점유가 늘수록 성립하기 어려워진다. 이를 양의 항과 부정된 항에 반대 방향으로 적용하면 $G_j^-\Rightarrow G_j(b)\Rightarrow G_j^+$다. 같은 방식으로 시작과 평행 이동을 처리하면 하한 그래프의 경로는 모든 보드에서 유효하고, 상한 그래프에조차 없는 경로는 어떤 보드에서도 생기지 않는다. 접지는 개별 확인하거나 하한에는 $A$에서의 지지, 상한에는 $B$에서의 지지를 요구한다. 바닥은 항상 지지한다. 상한에 있는 경로는 각 단계가 서로 다른 보드에서만 가능할 수도 있어 미결로 남는다.

실제 [SRS90 T 테스트](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/reachability_frontier_certificate_tests.rs)는 폭 10, 높이 3의 목표 $(2,0,0)$에서 `0x4002`와 `0x5000`이 모두 실패해도 교집합 `0x4000`에서는 성공함을 보인다. `0x4002`에 11번 비트를 채워도 성공한다. 두 끝판의 실제 탐색 결과만 비교해 구간 전체에 확대하면 오류가 생긴다. 같은 배치가 여러 칸을 차지하는 상관관계는 $X_i$를 공통으로 쓸 때 보존된다.

## 5. 행 좌표와 공급을 어떻게 일반화할까

### 삭제행은 정확하게 유지하고 이동 키만 줄인다

원본 행 $r$이 살아 있을 때의 물리 좌표는 다음과 같다.

$$
\pi_D(r)=r-|\{d\in D:d<r\}|.
$$

원본의 두 행 사이 간격은 중간에서 몇 행이 사라졌는지가 결정한다. 국소 영역 아래에서 일어난 삭제는 그 안에서 같은 평행 이동으로 나타난다. 그래도 바닥까지 거리, 위쪽 진입 경계, 새로 이웃이 된 행의 점유는 다시 확인해야 한다. 삭제행 수가 같아도 원래 칸의 대응과 다음 수의 간격 조건은 다를 수 있다.

원본 각 행의 채워야 할 칸을 모두 덮는 배치 집합을 $K_r$로 둔다. 초기판의 완성 행은 기존 초기화 규칙을 따른다. 초기 점유와 목표 타일링을 합쳐 완전히 덮을 수 있는 행에서만 $r\in D(S)\iff K_r\subseteq S$다. 원본 배치끼리 겹치지 않으므로 행이 완성된 뒤에는 그 행에 새 칸이 들어오지 않는다. 삭제가 남은 순서를 보존하므로 귀납적으로 같은 $S$는 같은 $D$와 물리판을 결정한다. 초기판에 남기는 빈칸이 있는 Build에서는 채워지지 않는 행을 구별한다.

예를 들어 원본 1행과 3행을 잇는 배치는 2행이 사라져야 두 행이 붙는다. $D=\{2\}$일 때는 물리 1·2행이고 $D=\{0\}$일 때는 0·2행이다. 한 줄 삭제라는 정보로는 합칠 수 없다. $D=\{0,2\}$에서는 0·1행이 되어 바닥 접지도 달라질 수 있다.

[공용 행 투영](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/candidate_row_projection.rs#L52)은 행별 기여자를 64비트 집합으로 표현한다. 폭 10, 높이 24에서 완전 피복에 필요한 배치는 최대 60개다. [소형 행 변환](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/row_frame.rs#L7)은 6행까지이며 [희소 순서 검사](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/symbolic_prefix_sparse.rs#L108)는 내부 네 행에 맞춘 16칸 표를 쓴다. 논리 좌표의 대응과 기여자 판정을 공통화하고 한 단어 및 여러 단어 처리는 구현으로 분리하는 편이 자연스럽다.

[기하 후보의 삭제 순서 표](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/geometry_family.rs#L43)는 6행의 내부 네 행에 대한 $4!=24$개 순서를 사용한다. [활성 조건](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/geometry.rs#L2667)은 높이 6 이하에서 `SkipSubtrees`를 사용하고 후보 가족에 순서 정보를 붙일 수 있는 경우다. 큰 높이에서는 $(H-2)!$개의 순열로 늘리지 않고, 이미 있는 [행 의존성 순환 검사](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/prefix_dependency.rs#L47)를 바탕으로 필요한 선후 조건만 관리한다. 후보 묶음의 합집합에서는 각 선택지의 조건을 구분한다. 서로 다른 타일링의 양립할 수 없는 조건을 하나의 증인으로 합치면 안 된다.

### 높이에 독립적인 표현과 특화 경로

| 현재의 상수 | 유지할 의미 | 확장할 때의 계산 |
|---|---|---|
| 6행, 64개 삭제 상태 | 살아 있는 원본 행의 순서와 물리 좌표의 역대응 | 삭제 비트의 누적 개수로 정방향을 구하고 살아 있는 행의 순번으로 역변환한다. 실제 만난 상태만 기록한다. |
| 내부 4행, 16개 간격 마스크, 24개 전순서 | 특정 배치가 잠기기 전에 사라져야 하는 행과 남아야 하는 행 | 간격 행마다 기여자와 대기 배치를 역색인한다. 후보를 추가할 때 새 선후 관계로 생긴 순환을 검사한다. 순환이 없다는 결과는 필요조건이다. |
| 11·15수, `u16` 부분집합 | 이미 놓은 배치 번호 집합 | 작은 입력에서는 기존 비트셋을 유지한다. [희소 구현](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/symbolic_prefix_sparse.rs)도 현재 $2^n$ 크기 인덱스를 예약한다. 큰 입력에서는 방문 상태만 저장하고 자식에서 변한 행과 지지만 갱신한다. |
| 64개 부모 묶음 | 같은 목표를 검사하는 필드들의 병렬 처리 단위 | 행 수, 배치 수와 독립적으로 묶음을 나눈다. 확장 필드에서는 여러 단어에 걸친 칸을 읽어 같은 배치 조건으로 연결한다. |
| [FutureEntry의 6비트 삭제 집합 전수표](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/reachability_future_entry.rs) | 가능한 모든 미래 삭제 상태에서 진입이 사라짐을 증명 | 허용 삭제 집합을 제약으로 유지하거나 그 상위 집합을 검사한다. 일부만 본 경우와 예산 소진은 미결로 둔다. |

높이에 맞춰 전순서 표를 키우면 8행에서 $6!=720$, 12행에서 $10!=3{,}628{,}800$개가 된다. 행 선후 제약은 선택한 배치가 강제하는 관계만 추가한다. 선택지별 관계를 하나의 합집합으로 엮어 생긴 가짜 순환으로 가지를 자르면 해를 잃는다. 공통 필수 관계만 남겨 약하게 검사하거나 선택지와 관계를 함께 보존한다. 한 수에 여러 행이 지워지는 사건도 한 번의 갱신으로 취급한다.

| 높이 | 6 | 8 | 10 | 12 | 16 |
|---|---:|---:|---:|---:|---:|
| 내부 행 전순서 수 | 24 | 720 | 40,320 | 3,628,800 | 87,178,291,200 |

전순서 수는 표를 그대로 확대했을 때의 비교값이다. 같은 수에 함께 지워지는 행을 서로 다른 게임 상태로 세지 않는다.

### 물리 관계와 공급 관계를 별도로 계산한다

현재 [일반 전체 순서 경로](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/buildup.rs#L881)가 있고 [실제 분기](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/buildup.rs#L2632)에서 `ProductScope::Complete`를 선택하면 [공급 제약 없이](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/buildup/placement_dependency.rs#L120) 해당 후보의 물리 순서 관계를 만든다. 다만 이 경로의 바깥에 `CountUnique`, 구체화된 공급 집합 등 조건이 있으며 [후보 범위](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/buildup/placement_dependency.rs#L76)와 [특화 PC의 자격](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-problem/src/search_problem.rs#L778)도 다르다. 일반 경로는 명시적 메모리 상한과 해당 확률 필터가 없고 순수 타일링 출력이 아닌 경우에 열려 있다. 단일 증인과 피네스 요청도 [호출부](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/buildup.rs#L2632)에서 구분한다. 이 분기들을 제거하면 출력 요구와 메모리 계약이 달라질 수 있다.

| 목적 | 필요한 상태 |
|---|---|
| 후보별 물리 순서 관계 | 타일링이 허용하는 배치와 삭제 상태, 이동 규칙을 유지한다. 후보 안에서 공급과 독립적으로 가능한 순서를 구한다. |
| 고정 큐·초기 홀드·남은 가방 | 물리 상태와 공급 상태의 곱. 같은 물리 간선의 증명은 재사용한다. |
| 여러 큐의 성공률 | 원래 큐의 식별과 가중치를 유지한다. 수순 여러 개가 한 큐에서 성공할 때 중복을 제거한다. |
| 제한된 공개 정보의 정책 | 같은 관측을 공유하는 경우에 같은 행동을 선택하는 조건까지 넣는다. |
| 회전 증거와 점수 | [배치별 자세와 이동 증거](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/candidate_relation.rs#L226)를 보존한다. |

조건에 맞는 [가방 기반 필요조건](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/symbolic_prefix_source_pruning.rs#L7)은 공급 측에서 계속 활용할 수 있다. 새 표준 가방과 빈 홀드에서는 첫 여섯 번의 잠금에 최대 일곱 번의 드로우가 있으므로 미노 종류가 반복될 수 없다. 홀드를 끄면 첫 일곱 번에 적용된다. 가방 중간, 초기 홀드가 채워진 경우, 일반 큐에는 같은 결론을 자동 적용하지 않는다. 핵심 물리 관계에 특정 가방을 강제하지 않는다. 실제 요청에서 쓸 수 없는 미노의 공급 전이는 미리 걸러도 된다. 그 결과를 물리적으로 불가능하다는 공용 판정에 기록하지 않는다.

물리 간선을 $S\xrightarrow{i}S'$로, 공급 상태를 $q$로 쓴다. 공급 전이 $\delta(q,p_i)$는 다음으로 $p_i$를 잠글 수 있는 모든 큐 위치·홀드·남은 가방 상태를 돌려준다. 따라서 $(S,q)$의 자식은 각 $q'\in\delta(q,p_i)$에 대한 $(S',q')$다. 초기 홀드가 비었을 때의 추가 드로우, 큐의 끝과 홀드 사용 횟수도 공급 쪽에서 결정한다. 같은 종류의 배치가 여러 개라도 물리적 자식은 구별한다. 공급 표현을 바꾸어도 같은 한 수의 경로 증명을 쓸 수 있다.

공급을 먼저 제한해 빠르게 끝내는 경우에는 제거한 간선과 그 이유를 요청 안에 가둔다. 예를 들어 OP7P7의 첫 O는 공급의 첫 미노다. 홀드가 가능하면 첫 잠금은 다른 미노일 수 있다. 특정 공급에서 얻은 실패를 자유 물리 관계에 기록하면 다른 큐의 해가 사라진다.

### 후보별 배치 관계에서 보존할 것

제품 탐색에는 후보마다 정해진 배치 집합이 있다. 전체 관계를 요구하는 경우 타일링 내부의 순방향·역방향 검사로 요청에 관계없는 이동을 제거할 수 있다. 단일 증인만 필요하면 전체 관계를 만드는 비용을 생략한다.

1. 기존 [기하 후보 가족](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/geometry_family.rs#L262)에서 허용 미노 조성과 목표를 선택한다. [ILC](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/prefix_dependency.rs#L47)는 배치 내부의 간격 행이 먼저 지워져야 한다는 선후 조건을 전파한다. [APDP](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/geometry_apdp.rs#L43)는 부분 도형에서 가능한 원래 네 칸 배치를 좁히는 데 쓴다. [SameTile로 이미 보장된 부모 재검사](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/geometry_domain.rs#L9)는 생략한다. 정적 후보가 살아남아도 착지 판정은 남는다.
2. 타일링 $T$의 배치 번호 집합을 $I_T$라 하고, 이미 실행한 번호 집합 $S$에서 $i\in I_T\setminus S$를 놓는 간선을 고려한다. [행 기여자와 지지 조건](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/operation_dependencies.rs#L46), [삭제 후의 실제 위치](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/candidate_row_projection.rs#L52)를 검사한다. 고정된 $T$ 안에서는 같은 $S$가 같은 물리판 $B_T(S)$와 삭제 집합 $D_T(S)$를 준다.
3. 접지와 필요조건을 통과한 간선을 낙관적으로 남긴다. 종점에서 부모 쪽으로 완주 가능성을 전파한다. 자식이 낙관적으로도 완주할 수 없으면 비싼 진입 검사를 생략한다. [현재 희소 관계](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/symbolic_prefix_sparse.rs#L443)에는 이미 이 과정이 있다.
4. 살아 있는 미결 간선에 3·4절의 경로와 차단 조건을 적용한다. 나머지는 현재의 [순서 있는 정확 이동 검사](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/reachability_symbolic_target.rs#L775)로 결정한다. 한 간선의 실패를 확정할 때는 같은 점유를 만드는 모든 허용 목표 자세를 고려한다.
5. 확정 간선에서 순방향으로 도달 가능한 상태와 역방향으로 완주 가능한 상태를 구한다. 모든 간선이 배치 수를 하나 늘리므로 각 방향에서 한 번씩 층 순서대로 처리할 수 있다. 미결을 임시로 살려 둔 계산은 상한으로만 쓴다.

정확히 판정한 간선의 집합을 $E_T$, 시작에서 오는 술어를 $F_T$, 종점까지 가는 술어를 $R_T$라 하면 완주 경로에 남을 간선은 다음 조건을 만족한다. $S'=S\cup\{i\}$다.

$$
F_T(S)\land [(S,i,S')\in E_T]\land R_T(S').
$$

필요성은 완주 경로를 한 간선 앞뒤에서 나누면 따른다. 충분성은 동일한 타일링과 동일한 상태에서 앞뒤 증인을 붙여 얻는다. 공급 상태나 점수 이력이 미래를 바꾸면 그 정보까지 같아야 한다. 이 양방향 계산의 대상은 실제 후보의 배치 부분집합이다. 임의의 물리판에서 가능한 모든 과거를 복원할 필요가 없다.

[`live_operations_after`](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/symbolic_prefix_orders.rs#L941)처럼 번호 $i$와 종류 $p_i$가 동시에 남아 있는 지점에서 서로 다른 착지를 구분한다. 진단용으로 물리판을 비교할 때는 아래처럼 투영할 수 있다. 이 함수는 소형 표현의 연결 지점이다. 확장 높이에서는 [확장 검증 경로](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/extended_buildup.rs#L647)에서 같은 의미의 배치별 증거를 받아야 한다.

$$
(B_T(S),|D_T(S)|)\xrightarrow{p_i}
(B_T(S'),|D_T(S')|).
$$

이 식으로 얻은 간선은 선택한 후보와 요청 범위에 속한다. 미노 종류의 문자열로 합치면 같은 종류의 다른 착지를 잃을 수 있다. 공급을 제한한 결과의 합집합에서는 자유 공급의 모든 간선을 복원할 수 없다. 작은 입력에서 모든 조성·삭제 간격·종점과 수순을 포괄하는 경우에 한해 목표 B와 대조할 수 있다.

| 제품이 요구하는 결과 | 필요한 작업과 조기 종료 범위 |
|---|---|
| 지정한 큐의 경로 하나 | 공급을 따라 한 완주 증인을 찾으면 끝낼 수 있다. |
| 고유 타일링 전체 | 각 타일링마다 요청한 공급에서의 존재성을 증명한다. 한 타일링의 성공으로 다른 타일링까지 중단하지 않는다. |
| 해별 확률 또는 최소 커버 | 원래 큐 번호와 가중치, 해별 성공 큐 집합을 유지한다. 같은 큐의 여러 수순을 중복 집계하지 않는다. |
| 제한 NEXT, 모든 수순, 회전·점수·리플레이 | 관측에 따른 동일 행동 조건 또는 출력에 필요한 배치별 증거를 보존한다. 물리적으로 가능한 순서 하나로 끝내면 필요한 결과가 사라진다. |

타일링을 끝까지 하나씩 펼치는 비용도 남는다. 후보 가족의 공통 접두와 잔여 선택을 묶을 때에는 원본 누적 점유, 살아 있는 후보 집합 또는 동일한 잔여 관계, 종료 조건을 함께 비교한다. 먼저 이동 증명만 공유하고, 잔여 문제가 동치일 때 후속 계산까지 공유한다. 이 구분은 [동일한 접두에서 다른 완주 결과가 나온 기존 사례](pc-packed-output-2026-12-24.md)와 일치한다.

## 6. 서로 다른 타일링에서 공유할 계산

### 한 번의 이동과 타일링의 완주를 구분한다

규칙과 치수, 상공 진입, 충돌에 사용하는 실제 보드 $B$, 미노 종류 $p$를 고정한다. $\operatorname{Reach}(B,p)$는 합법적으로 잠글 수 있는 자세의 집합이다. 타일링 $T$의 목표 배치 $i$를 현재 물리 행에 투영해 얻은 허용 자세 집합을 $Q_T(S,i)$라고 하자. 기하와 삭제 조건을 통과한 경우 한 수의 가능성은 다음 교집합으로 결정된다.

$$
\operatorname{Reach}(B,p_i)\cap Q_T(S,i)\ne\varnothing.
$$

두 타일링에서 허용하는 목표가 달라도 왼쪽 집합은 공유할 수 있다. 오른쪽은 원본 행과 배치에 맞춰 다시 구한다. 해당 배치를 고정한 뒤의 남은 피복, 공급, 해 번호, 후속 경로는 각 후보가 유지한다. 시작 자세에 제약이 있거나 마지막 회전·비용을 묻는다면 해당 조건과 증거도 일치해야 한다.

기존 [도달성 캐시](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/reachability.rs#L381)는 요청 내부의 제한된 저장소다. [키와 값](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/reachability.rs#L343)에는 판·미노, 확인한 성공과 실패 자세, 전수 완료 여부가 있다. [일반 단일 판 조회](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/reachability.rs#L1414)와 [미결 부모 묶음](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/reachability.rs#L2100)은 호출부가 다르다. 묶음 검사는 자세 템플릿을 공유하고 점유 비트열로 직접 들어간다. [미노 순서 노드](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/piece_order_language.rs#L1286)의 공유도 별개다. 종료 여부·남은 깊이·후속 간선이 같은 노드를 합쳐도 앞에서 수행한 물리 검사가 자동으로 줄어들지는 않는다.

**제안하는 연결 순서**

1. 3·4절의 배치 조건으로 판정되는 부모를 먼저 처리한다. 조건만으로 끝나는 부모를 캐시 조회용 물리판으로 다시 만들면 생략했던 비용이 돌아온다.
2. 남은 목표의 판과 미노가 반복될 때만 기존 결과를 조회한다. 일부만 탐색한 기록에서 특정 자세의 성공이나 실패를 직접 확인했으면 그 사실만 쓴다. 기록에 없는 자세를 실패로 처리하려면 전수 완료가 필요하다.
3. 드문 목표는 기존 역탐색으로 검사한다. 같은 판·미노에 여러 목표가 쌓이면 [공용 이동 위상](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/movement_topology.rs#L1)과 작업 공간으로 [복수 목표 또는 모든 착지](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/reachability.rs#L2624)를 한 번 전개한다. 목표별 판정을 따로 하는 비용의 합이 전개·저장·조회·결과 배분 비용보다 클 때 유리하다. 같은 착지를 허용하는 모든 원본 후보에 결과를 돌려준다.
4. 치수·시작 조건·실제 순서가 있는 킥 표가 바뀌면 [기존 무효화 규칙](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/reachability.rs#L1959)에 맞춰 분리한다. 같은 프로필 이름을 쓰는 사용자 정의 표도 구분한다. 우선 한 요청의 워커 안에서 공유하고, 메모리를 회수해도 정확 탐색으로 같은 답을 구할 수 있게 한다.

### 같은 판과 잔여 공급을 만드는 두 접두

폭 10의 빈판 왼쪽 네 열에서 L은 왼쪽 세로 세 칸과 아래 오른쪽 한 칸, J는 오른쪽 세로 세 칸과 아래 왼쪽 한 칸을 채운다. 가운데에 O를 얹으면 4×3이 된다. 가로 I를 위 또는 아래에 붙인다. 표는 위에서 아래 순서다.

| 행 | A의 0열 | 1열 | 2열 | 3열 | B의 0열 | 1열 | 2열 | 3열 |
|---|---|---|---|---|---|---|---|---|
| 3 | I | I | I | I | L | O | O | J |
| 2 | L | O | O | J | L | O | O | J |
| 1 | L | O | O | J | L | L | J | J |
| 0 | L | L | J | J | I | I | I | I |

각각 `O·JLOISTZ·IJLOSTZ`와 `O·IJLOSTZ·IJLOSTZ`를 공급한다. 첫 O를 보관하고 첫 가방의 네 미노를 각각 `JLOI`와 `IJLO`로 직하강한다. 양쪽 모두 삭제 0줄, 5드로우, 홀드 O, 남은 큐 `STZ·IJLOSTZ`다. 네 수 뒤 같은 한 수의 이동과 자유로운 후속 질의를 공유할 수 있다. 고유 해를 조립할 때는 서로 다른 두 원본 배치를 유지한다. 이 예에서 증명한 범위는 접두의 합류까지다.

### 4,096개 타일링이 같은 12수 판에 도착하는 구성

10×6의 왼쪽 8×6을 4×2 직사각형 여섯 개로 나눈다. 각 직사각형에는 가로 I 두 개, O 두 개, J 두 개, L 두 개 중 하나를 독립적으로 고른다. JJ는 아래 0·1·2열과 위 0열을 먼저, 아래 3열과 위 1·2·3열을 다음으로 놓는다. LL은 좌우 반사다. 모두 아래 띠부터 직하강으로 쌓을 수 있다.

오른쪽 두 열이 비어 있어 12수까지 삭제가 없다. $4^6=4{,}096$개의 서로 다른 타일링이 같은 물리판이 된다. 그 뒤 O를 세 번 내리면 두 줄씩 사라져 15수에 처음 PC가 된다. 남은 목표가 같으면 이 후속 판정은 한 번이면 충분하다. 자유 공급의 구성 예이며, 서로 다른 고유 해의 개수와 원본 배치 정보는 그대로 남는다. 이 수를 OP7P7의 관측 중복률이나 제품 속도 배율로 사용할 수 없다.

### Geometry의 잔여 영역에 겹치는 투영을 결합하는 조건

[Geometry의 분기](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/geometry.rs#L1499)는 저비용 잔여 검사를 거친다. 빈 초기판에서는 최소 도메인 경로를 사용한다. 초기 점유가 있고 깊이와 자원 조건을 만족할 때 고급 도메인과 [추가 투영](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/geometry.rs#L1609)을 검토한다. [기존 열별 점유량과 체커보드 제약](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/geometry_projection.rs#L18)은 합계가 맞는지 본다. [기하 접두 검사](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/geometry_prefix_pruning.rs#L1)에서 살아남은 후보도 실제 이동 검증을 거친다.

| 구분 | APDP와 SameTile | 겹치는 공간 투영 제안 |
|---|---|---|
| 관찰 대상 | 같은 미노에 속해야 하는 칸과 원래 네 칸 배치 | 여러 열에 걸친 잔여 피복과 가능한 공동 배치 |
| 결합 방법 | 허용 부모 도메인의 교집합과 전파 | 공통 열에서 모순이 없는 좌우 후보의 결합 |
| 기대 효과 | 각 부분 도형의 불가능한 부모 제거 | 합계와 개별 부모 조건이 놓치는 공간 모순 제거 |

공급 재고와 기존 저비용 검사가 끝난 뒤 여전히 큰 잔여 문제에서만 두 투영을 시험한다. 폭 10이면 0번부터 6번까지와 3번부터 9번까지의 두 구간을 쓰는 방식이 한 후보이고, 겹치는 폭과 분할 위치는 입력에 따라 바꿀 수 있다. [목표 B의 7+7 방식](pc-graph-projection-2026-12-28.md)은 물리판을 대상으로 한다. 제품에서는 원본 배치와 삭제 조건이 남아 있으므로 투영의 타당성을 별도로 증명해야 한다.

전체 해 하나를 양쪽에 제한하면 반드시 양쪽 후보로 남고, 공통 칸의 소유 배치·삭제 이력·공급 제약이 서로 양립해야 한다. 경계를 넘는 미노의 바깥 부분, 외부 지지와 선행 킥의 방해, 외부 칸에 의한 삭제 지연을 허용한다. 두 투영에서 보이는 같은 미노의 재고를 두 번 차감하지 않는다. 이 대응을 증명한 조건에서만 좌우 결합이 공집합이면 기각한다. 판정이 불완전하면 기존 검사를 계속한다. 양쪽에서 따로 찾은 수순을 합법적인 하나의 수순으로 인정하지 않는다.

## 7. OP7P7에서 공급 조건이 줄이는 조합 수

### 드로우와 잠금 순서를 따로 센다

첫 공급은 O, 뒤에는 일곱 종류가 한 번씩 나오는 두 가방이 있다. 두 가방의 모든 순열을 허용하고 처음에는 홀드가 비어 있다. 15개를 모두 잠그며, 마지막에는 홀드의 미노를 추가 드로우 없이 내보낼 수 있다고 둔다. 아래 수는 물리 이동을 적용하기 전 **서로 다른 잠금 미노열**의 수다. 같은 잠금열을 만드는 큐와 조작은 한 번만 센다.

| 허용 조건 | 계산 | 잠금 미노열 수 | 자유 선택 수를 해당 수로 나눈 값 |
|---|---|---:|---:|
| 자유 선택 | $7^{15}$ | 4,747,561,509,943 | 1 |
| O 세 개와 나머지 각 두 개 | $15!/(3!(2!)^6)$ | 3,405,402,000 | 약 1,394 |
| OP7P7, 홀드 허용 | $(7!+6\cdot7!/2!)\cdot8!/2!$ | 406,425,600 | 약 11,681 |
| OP7P7, 홀드 금지 | $(7!)^2$ | 25,401,600 | 약 186,900 |

첫 7수에 사용할 수 있는 것은 최초 O와 첫 가방까지다. 한 종류씩 모두 쓰거나, O를 두 번 쓰고 다른 한 종류를 생략한다. 남겨진 종류를 $H$라 하자. 모두 한 번씩 썼으면 $H$는 O다. 뒤의 8수는 $H$ 두 개와 다른 여섯 종류 각 한 개다.

[재고 증명의 구성](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/grounded_cut.rs#L28)으로 역방향도 보일 수 있다. 처음 O를 보관하고 첫 가방을 원하는 잠금 순서대로 뽑는다. 두 번째 O가 필요할 때에는 빠진 $H$를 뽑아 보관한 O와 바꾼다. 뒤의 8수 중 마지막 종류가 $X=H$이면 앞 일곱 개를 그대로 뽑고 $H$를 방출한다. $X\ne H$이면 두 번째 $H$ 자리에 $X$를 뽑아 교환하고 마지막에 $X$를 방출한다. 각 가방이 정확히 일곱 종류를 한 번씩 담으므로 위 표의 모든 잠금열을 어떤 입력 큐에서는 실현할 수 있다.

[`certifies_every_word`](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/symbolic_prefix_source_pruning.rs#L193)는 이 공급 조건을 매 간선에 적용한 정확한 관계가 비어 있지 않을 때 원래 공급 집합 안의 존재성을 인증한다. 구체적인 큐 하나의 성공, 각 큐의 확률, 수순별 중복도는 별도의 판정이다. [실제 자격 검사](https://github.com/daejunnom/Clearra/blob/ca85fc30e3f8681897dd71311865c28d12566009/crates/clearra-core-executor/src/backend/wasm_cpu/symbolic_prefix_source_pruning.rs#L53)와 배치 번호별 재고 마스크를 함께 지켜야 한다.

### 7수에서 남는 배치 부분집합

고정 타일링에서 같은 종류라도 위치가 다른 배치는 구별한다. 제약을 풀면 $\binom{15}{7}=6{,}435$개다. 한 종류씩 쓰면 세 O 중 하나와 다른 여섯 쌍에서 하나씩 골라 $3\cdot2^6=192$개다. O를 두 번 쓰면 빠질 종류를 고르고 세 O 중 둘과 나머지 다섯 쌍에서 하나씩 골라 $6\binom32 2^5=576$개다.

$$
192+576=768,\qquad
1-\frac{768}{6435}\simeq 88.07\%,\qquad
\frac{6435}{768}\simeq 8.38.
$$

7수의 6,435개 부분집합 중 768개가 공급 조건을 통과한다. 이 비율은 7수 한 층의 조합 수에만 적용한다. 실제 탐색에서는 접지·ILC·이동·완주 여부로 더 줄어든다. 자유 공급의 필드 집합을 계산할 때는 이 기각 조건을 쓰지 않는다.

### 마지막 네 수를 위한 요청 내부의 완주 가능성 표

11수의 합법 접두가 주어졌을 때 남은 네 개는 위의 8개 중 일부다. 모두 다른 네 종류이거나, 한 종류가 두 번 나오고 다른 두 종류가 한 번씩 나온다. **여러 접두에서 가능한 조성의 합집합**은 다음과 같다.

$$
\binom74+7\binom62=35+105=140.
$$

7수 경계에서 남은 미노 종류 $H$를 고정하면 반복 가능한 종류가 하나라서 최대 $35+15=50$가지다. 한 타일링에서 이미 놓은 배치 번호까지 고정하면 잔여 조성은 하나다. 140개는 한 부모가 140번 분기한다는 뜻이 아니다.

| 물리판마다 저장할 불리언 정보 | 비트 | 64비트 워드 |
|---|---:|---:|
| 자유 공급의 길이 4인 각 잠금열 | 2,401 | 38 |
| 위 조성에 속하는 각 순열 | $35\cdot24+105\cdot12=2{,}100$ | 33 |
| 조성마다 완주 순서가 하나라도 있는지 | 140 | 3 |

$2{,}401/140=17.15$는 순서를 묻는 비트와 존재성을 묻는 비트의 개수 비다. 정렬한 저장 폭은 38워드와 3워드이며 키·미결 표시·증거는 추가된다. 순서별 결과를 되돌려야 한다면 그 정보도 따로 보존한다.

**계산 방법.** 같은 규칙과 종점 정책에서 실제로 여러 번 등장한 판만 대상으로 한다. $C_j(v)$를 판 $v$에서 정확히 $j$수 뒤 허용 종점에 도달하는 조성들의 집합이라 하자. $C_0(v)$는 성공 종점에서 영벡터 하나, 그 외에는 공집합이다. $e_p$는 미노 $p$의 개수를 하나 더하는 단위벡터다. 조기 PC에서 멈추는 요청이면 해당 종점에서 추가 전이를 만들지 않는다.

$$
C_j(v)=\bigcup_{p}\ \bigcup_{w\in\operatorname{Post}_p(v)}
\{e_p+m\mid m\in C_{j-1}(w)\}.
$$

한 수의 합법 착지 집합을 6절에서 재사용한다. 요청한 최종 조성에 포함될 수 있는 부분 조성만 남겨도 된다. 네 수가 남았을 때 140개 결과를 미리 계산하거나 필요한 비트부터 지연 계산한다. 성공은 경로 하나로, 실패는 가능한 모든 대안을 소진한 뒤에 표시한다. 계산하지 않은 비트와 실패를 구분한다.

- **존재성에 충분한 경우**에는 앞의 7수 조건을 지킨 잠금 접두에 대해 양쪽 가방의 순열 전체를 허용하고, 잔여 배치 위치는 자유로우며, 어떤 원래 큐에서든 완주하면 된다. 위 구성 증명에 따라 남은 조성의 어떤 순열을 골라도 그 접두와 함께 실현할 큐가 있다.
- **지정 타일링**에서는 자유 착지로도 불가능하면 안전하게 기각할 수 있다. 성공 비트가 가리키는 완주가 다른 타일링일 수 있다. 잔여 배치 위치와 원본 행을 대조하거나 잔여 배치까지 제한한 관계로 다시 판정한다.
- **고정 큐**의 예로 `O·IJLOSTZ·OSZIJLT`와 `O·IJLOSTZ·OSZTLIJ`를 보자. 홀드를 쓰지 않은 첫 11수와 잔여 조성 IJLT가 같다. 첫 큐는 12수에 I를 쓸 수 있다. 두 번째 큐의 다음 I는 14번째 드로우에 있으므로 12수까지 최대 13드로우인 조건에서 쓸 수 없다. 이 차이는 이동과 무관하게 공급에서 생긴다.

일반 큐나 다른 잔여 길이에서는 실제 공급 관계로 가능한 조성을 구한다. 140이라는 상수는 OP7P7의 이 경계에만 해당한다. 같은 물리판을 충분히 재사용하지 못하면 표 작성을 생략하고 기존 탐색을 쓴다.

## 8. 제품 탐색의 비용과 검증 기준

$n$개 배치의 부분집합은 최대 $2^n$개이고 가능한 한 수 추가 간선은 $n2^{n-1}$개다. 각 배치마다 나머지 $n-1$개의 실행 여부를 고를 수 있기 때문이다. 15수면 32,768개 상태와 245,760개 간선이다. 공급, 선후 조건과 지지, 조기 종료를 적용한 방문량은 이보다 작을 수 있다. 같은 종류의 미노가 있어도 이 상한은 배치 번호를 센다.

배치 번호를 모두 구별한 15수 전순서는 최대 $15!=1{,}307{,}674{,}368{,}000$개다. 순서가 달라도 같은 부분집합에서 물리적 미래가 같으면 상태를 합칠 수 있다. 공급 상태와 점수 이력이 다르면 별도 분기로 남는다.

실제로 방문한 기하 노드 비용을 $G$, 후보별 부분집합과 낙관적 간선 처리 비용을 $A_T$, 같은 목표의 미결 부모 묶음을 $U$, 국소 증명 후 남은 집합을 $R_U$로 둔다. 다음은 작업의 합을 나타낸다.

$$
C_A=G+\sum_T A_T+
\sum_U\big(C_{\rm proof}(U)+C_{\rm exact}(R_U)\big)
+C_{\rm supply}+C_{\rm output}.
$$

$C_{\rm supply}$에는 큐와 홀드의 전이, 관측 정책과 중복 제거가 들어간다. $C_{\rm output}$에는 요청한 결과의 조립과 증거 복원이 들어간다. 전체 물리판의 정점 수와 그래프 저장량은 제품 요청의 비용식에 넣지 않는다.

### 같은 목표의 이동을 여러 부모에서 줄이는 효과

한 타일링의 한 삭제 상태에서 목표를 고정하자. 미결 부모가 $m$개이고, 공통 결과에 필요한 배치 번호가 $d$개이면, 그 조건만으로 충분하다는 증명 아래 서로 다른 점유 경우는 최대 $\min(m,2^d)$개다. 증명에 경계 입력이 더 필요하면 그 입력도 구분한다.

| 사례 | 수학적으로 줄어드는 일 | 남는 비용 |
|---|---|---|
| 예시 LIJO의 마지막 O | J가 먼저 놓인 경우 바깥 I 두 개의 배치 여부만 확인 | 물리 행 대응과 전제 확인 |
| 15수에서 목표 하나를 고정 | 다른 14개 배치의 부분집합은 최대 16,384개다. 세 배치만 필요하다는 증명이 있으면 최대 8가지 조건이다. | 실제로 유효한 부분집합 구성, 해당 조건의 적용과 결과 전파 |
| O의 여러 필드 | 64개씩 묶어 높이별 좌우 전파. 처리한 높이를 $h$라 하면 폭 $W$에서 $O(Wh\lceil m/64\rceil)$ 단어 연산으로 판정 가능 | 점유 비트 구성, 원래 후보로 결과 복원 |
| 일반 회전 | 증명된 경로와 차단 조건을 만족하는 필드 전체에서 같은 검사를 생략 | 미결 경계 처리, 선행 킥 검사, 현재의 정확 이동 탐색 |

15수 예는 조합 상한을 비교한 것이다. 기존 제품도 접지, 완주 여부, 공급 및 64개 묶음 검사를 적용한다. 이미 줄어든 미결 수와 새 조건의 재사용률이 없으면 실제 배속을 산출할 수 없다. 높이가 커지거나 킥이 많은 경우 증명에 필요한 범위가 보드 전체까지 확장될 수 있다.

| 판정에 필요한 배치 수 $d$ | 14 | 10 | 8 | 6 | 5 | 4 | 3 | 2 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| 가능한 조합 상한 $2^d$ | 16,384 | 1,024 | 256 | 64 | 32 | 16 | 8 | 4 |
| $2^{14}$를 해당 상한으로 나눈 값 | 1 | 16 | 64 | 256 | 512 | 1,024 | 2,048 | 4,096 |

LIJO에서 J와 외부 두 I를 합치면 세 배치다. J가 먼저 놓인 부모만 모으면 두 배치다. 조건식 하나로 여러 조합을 한꺼번에 판정할 수도 있다. 7절의 공급 축소율과 이 표의 비율은 같은 부모를 중복해서 줄일 수 있으므로 곱하지 않는다.

### 적용 순서와 채택 기준

| 순서 | 연구 대상 | 다음 단계로 넘어가기 전에 확인할 내용 |
|---:|---|---|
| 1 | 이동의 배치 조건 변환 | 같은 배치가 점유하는 칸들의 상관관계와 미결 부모의 복원 |
| 2 | O의 행 전파를 전체 관계에 적용 | 단일 판과 64개 묶음에서 도달·접지 결과의 일치 |
| 3 | 성공 경로·실패 차단과 타일링 간 공유 | 서로 다른 후보에 조건을 연결한 뒤에도 합법 간선과 원본 해가 일치 |
| 4 | 행·열 경계의 관계 합성 | 구간을 건너뛰는 킥과 재진입을 포함한 완전성 |
| 5 | 공통 행 좌표 변환 | 소형과 확장 높이에서 동일한 삭제 대응 |
| 6 | 물리 관계와 공급의 결합 확대 | 임의 큐·홀드·가방별 결과 보존과 특화 증명의 적용 범위 |

겹치는 열 투영과 잔여 조성 표는 각각 후보 생성과 후반 판정에서 따로 평가한다. 6절의 타일링 간 공유는 3단계에서 같은 물리판이 반복되는지부터 확인한다. 전체 영역의 가능한 키를 사전 생성하지 않는다.

같은 후보·삭제 상태·목표에서 원래 미결 묶음의 정확 검사 비용을 $C(U)$로 두자. $R$은 증명 후 남은 미결이다. 새 경로의 손익분기점은 다음과 같다.

$$
C_{\rm build}+C_{\rm bind}+C_{\rm apply}+C_{\rm repack}+C_{\rm restore}
< C(U)-C(R).
$$

작성 비용은 실제 재사용 횟수에 따라 나누고, 칸을 현재 배치에 다시 연결하는 비용, 조건 적용, 남은 부모 재배열, 간선 복원까지 포함한다. 원래 한 번의 묶음 검사에 64개가 들어가므로 부모를 63개 줄여도 같은 묶음 호출이 남을 수 있다. 한 묶음 전체를 끝내거나 탐색해야 할 자세 수를 줄일 때 어떤 항이 사라지는지 따로 확인한다. 메모리에는 워커별 임시 비트열, 공유 조건과 경계 관계의 수명도 포함한다.

같은 입력에서 배치 번호별 합법 간선, 원본 행 대응, 큐별 성공 집합과 고유 타일링의 양방향 차집합을 각각 확인한다. 직하강이 막혀도 옆에서 들어오는 경우, 바깥 장애물 하나로 실패하는 경우, 실제 회전 우선순위가 뒤집히는 경우, 삭제 후 통로가 다시 열리는 경우, 여러 창을 건너뛰고 재진입하는 경우를 분리한다. 여기까지는 설계상 검산 기준이며 실행 결과가 아니다.

| 검증 축 | 대조할 결과 |
|---|---|
| 높이와 초기판 | 지원하는 2·4·6·8·24행에서 빈판·초기 점유·비어 있지 않은 Build 종점을 구분한다. 큰 높이는 작은 잔여 문제로도 행 경계와 여러 단어를 통과시킨다. |
| 배치와 이동 | 원래 정확 검사로 얻은 부모별 성공 집합 $E$에 대해 $P\subseteq E$, $N\cap E=\varnothing$, $P\cup(E\cap R)=E$를 확인한다. 같은 점유의 다른 자세와 선행 킥이 있는 경우도 포함한다. |
| 묶음과 경계 | 1·63·64·65개 부모, 서로 다른 경로를 쓰는 부모, 외부로 이탈한 뒤 재진입하는 경우, 지지자와 차단자가 같은 배치인 경우를 구분한다. |
| 공급과 출력 | 후보별 공급 독립 판정, 고정 큐, 초기 홀드 유무, 가방 경계, 제한 NEXT, 요청한 모든 배치 순서, 점수·리플레이를 각각 기존 정확 경로와 대조한다. |
| 자원과 중단 | 조건 저장소를 비우거나 증명 예산을 소진해도 동일한 해가 나와야 한다. 취소나 불완전한 순회는 실패 증명에 넣지 않는다. |

성능 검토는 같은 입력·규칙·예산·출력에서 진행한다. 방문한 후보·부분집합, 통째로 사라진 묶음 검사, 증명 작성과 재사용 비용, 공급 결합과 결과 복원, 최대 메모리를 함께 기록한다. 작은 입력의 단일 증인과 큰 입력의 전체 해 집계를 나눠 보아야 한쪽의 개선이 다른 쪽의 손실을 가리지 않는다.

비교의 기준은 [기존 배치 의존성 경로](buildup-dependencies-2026-12-25.md)와 [자세별 증거 보존 범위](buildup-pose-evidence-2026-12-25.md)다. 자유 공급에서 물리판의 인접 목록을 직접 만드는 별도 연구는 [목표 B](pc-graph-projection-2026-12-28.md)에 정리했다.
