# SSAL Android 앱 UI 구현 명세

## 1. 목표

SSAL v0.0.3 이후 Android 관리 앱을 구현한다. SSAL은 독립 Guest Android 환경을 관리하는 도구이며, UI는 가상 머신 관리자의 리소스 관리 구조와 Android 워크스페이스의 사용자 경험을 결합한다. 삼성 보안 폴더와 유사한 접근성을 지향하되 보안 수준이 동일하다고 표현하지 않는다.

- Guest 실행, 종료, 화면 열기를 간편하게 제공한다.
- 프로필과 시스템 이미지를 별도로 관리한다.
- 스마트폰, 태블릿 및 멀티윈도우를 지원한다.
- 기존 Native/Rust 엔진을 재사용하며 Kotlin은 제어 및 표시 계층으로 유지한다.

## 2. 구현 전 확인 사항

에이전트는 먼저 현재 저장소의 Android 앱, Rust CLI/daemon, 프로필 스키마, 이미지 저장 구조, IPC 및 SurfaceView 구현을 확인한다. 아래 명칭과 데이터 모델은 목표 설계이며 실제 API가 존재한다고 가정하지 않는다. 기존 기능을 불필요하게 재작성하거나 기존 CLI 호환성을 깨지 않는다. 지원되지 않는 기능은 숨기거나 비활성화하고 이유를 표시한다. 가짜 성공 상태나 더미 데이터를 production 경로에 연결하지 않는다.

## 3. 디자인 및 Navigation

Jetpack Compose + Material 3를 기본 제안으로 한다. 기존 UI 기술 스택이 다르면 전환 비용을 검토하고 기존 구조를 우선한다. 시스템 테마, 다크 모드, 접근성, 문자열 리소스 및 시스템 인셋을 지원한다.

| 메뉴 | 역할 |
|---|---|
| 홈 | Engine 상태, Guest 실행/종료/열기, 워크스페이스 요약 |
| 프로필 | 프로필 생성, 수정, 삭제, 상세 구성 |
| 이미지 | GSI 및 시스템 이미지 가져오기, 상세 확인, 삭제 |
| 스토리지 | userdata 용량 및 관리 |
| 진단 및 로그 | Native 서비스, HAL, SELinux 및 부팅 오류 |
| 설정 | SSAL 전역 설정 |
| 정보 | 버전, 라이선스, GitHub |

- Compact: `ModalNavigationDrawer`와 상단 햄버거 버튼.
- Medium: `NavigationRail` 또는 가용 폭에 따른 Drawer.
- Expanded: `PermanentNavigationDrawer`, 콘텐츠 영역은 카드 그리드 또는 목록/상세 패널.
- 물리적 기기 종류나 고정 orientation이 아니라 현재 Window Size Class로 결정한다. Y702 및 분할 화면에서 동적으로 대응한다.
- 상세 화면은 Back으로 이전 화면에 복귀하며, 최상위 메뉴 선택 상태와 목록 스크롤 위치를 가능한 한 유지한다.

```text
SSAL
├─ 홈
├─ 프로필
│  ├─ 목록 / 생성
│  └─ 상세 구성
├─ 이미지
│  ├─ 목록 / 가져오기
│  └─ 상세 정보
├─ 스토리지
├─ 진단 및 로그
├─ 설정
└─ 정보

GuestDisplayActivity (별도 Recent Task)
```

## 4. 홈 화면

```text
┌──────────────────────────────────────┐
│ ☰ SSAL                               │
│ ┌──────────────────────────────────┐ │
│ │ SSAL Engine          준비됨       │ │
│ │ KernelSU · SELinux Enforcing     │ │
│ └──────────────────────────────────┘ │
│ 내 워크스페이스                      │
│ ┌──────────────────────────────────┐ │
│ │ LineageOS 23.2                ⋮  │ │
│ │ Android 16 · ARM64 · 8 GB        │ │
│ │ 실행 중지됨                      │ │
│ │ [구성]                  [시작]   │ │
│ └──────────────────────────────────┘ │
│           [+ 새 프로필]              │
└──────────────────────────────────────┘
```

위 값은 예시이며 실제 엔진에서 조회한다. Engine 연결 여부, Root 권한, SELinux 상태 및 Guest 상태를 표시한다. 실행 중이면 `열기`를 주 행동으로 제공하고 `종료`를 별도로 노출한다. 준비 중에는 중복 실행 명령을 방지한다. 오류 발생 시 원인 요약과 진단 화면으로 연결한다. 프로필이 없으면 생성 또는 이미지 가져오기 흐름을 안내한다.

## 5. 프로필과 이미지의 데이터 모델

개념적으로 시스템 이미지는 재사용 가능한 리소스이고 프로필은 실행 구성과 독립 userdata를 갖는 워크스페이스이다.

```text
SystemImage (system.img)
  ├─ Profile A ─ userdata A
  ├─ Profile B ─ userdata B
  └─ Profile C ─ userdata C
```

- 동일 이미지의 다중 프로필 참조는 목표 구조이며 기존 엔진이 지원하는지 먼저 확인한다.
- 프로필별 안정적인 ID, 이름, 이미지 참조, userdata 참조, 실행 구성 및 상태를 사용한다.
- 이미지별 ID, 경로 또는 엔진 참조, 해시, 크기, 확인 가능한 Android 메타데이터를 사용한다.
- 기존 system.img 해시 기반 SELinux 정책 인덱싱과 연동한다. 해시와 부팅 검증 및 정책 준비 상태는 서로 구별한다.
- 프로필 간 데이터 공유 또는 동시 Guest 실행을 암묵적으로 허용하지 않는다. 지원 범위는 엔진 제약을 따른다.

## 6. 프로필 관리

목록에는 이름, Android 버전, userdata 용량, 실행 상태, 구성/시작/열기/종료 행동 및 더보기 메뉴를 제공한다. 홈과 동일한 상태 소스를 사용한다.

생성 흐름: 이름 입력 → 기존 이미지 선택 또는 이미지 가져오기 → userdata 용량 및 지원되는 기본 설정 지정 → 생성 결과 확인.

상세 화면은 Android 설정 앱과 유사한 섹션형 UI로 구성한다.

| 섹션 | 항목 후보 |
|---|---|
| 일반 | 이름, 아이콘, 시스템 이미지 |
| 디스플레이 | 해상도, DPI, 주사율 |
| 스토리지 | userdata 크기, 초기화 |
| 네트워크 | 가상 Wi-Fi, 네트워크 공유 |
| 하드웨어 | 카메라, 마이크, 센서, 진동 |
| 통합 | 클립보드, 파일 및 알림 공유 |
| 고급 | 부팅 옵션, HAL 설정, 디버깅 |

실제 지원 항목만 편집 가능하게 한다. 실행 중 변경 불가능한 항목은 잠그고 안내한다. 삭제, 이미지 변경, userdata 초기화는 데이터 손실 가능성을 명시하고 확인을 요구한다. 프로필 삭제 시 공유 시스템 이미지는 자동 삭제하지 않는다.

## 7. 이미지 관리

이미지 라이브러리 형태의 목록을 제공한다. 전체 사용 공간, 이미지 수, 이미지별 이름, Android 버전/API, 아키텍처, 크기 및 참조 프로필을 확인할 수 있게 한다.

- 이미지 가져오기는 가능한 경우 Storage Access Framework (`ACTION_OPEN_DOCUMENT`)를 사용한다. URI/FD에서 엔진 저장소로 전달하는 방식은 기존 권한 및 IPC 구조에 맞춘다.
- 지원 형식만 표시한다. 압축 해제, 공간 검사, 해시 계산 및 검증은 가능한 한 Native 계층에서 처리한다.
- 가져오기 진행률, 오류, 취소 가능 여부를 실제 상태와 동기화한다.
- 상세 화면: 이미지 해시, 크기, 버전, 아키텍처, 정책 준비 상태, 부팅 검증 여부 및 참조 프로필 목록.
- 참조 중이거나 실행 중인 이미지는 삭제하지 못하도록 엔진에서도 검증한다.
- 부분 가져오기 실패 후 불완전한 이미지가 정상 이미지로 등록되지 않게 한다.

## 8. Guest Display와 관리 앱 분리

`MainActivity`는 관리 UI를 담당하며 `GuestDisplayActivity`는 기존 SurfaceView 출력 및 입력 전달을 담당한다. 동일 APK 안에서 Guest Display가 독립된 최근 앱 항목으로 나타나게 한다.

- 단일 Guest Display Task를 유지하고 `열기` 반복 호출 시 기존 Task를 재사용한다.
- 별도 taskAffinity 및 적절한 launch flags/launch mode를 검토하고 실제 Android 버전에서 검증한다. `documentLaunchMode=always`처럼 중복 Task 생성을 유도하는 설정은 피한다.
- 관리 앱 종료, Guest 화면 닫기, Guest OS 종료는 서로 다른 동작이다.
- Activity의 onDestroy를 Guest 종료의 근거로 사용하지 않는다.
- Surface 재생성, 화면 회전, 멀티윈도우 및 Activity 재진입 시 기존 Guest 세션에 재연결한다.
- 화면 출력과 입력의 기존 Native 경로를 유지한다. 프레임 데이터를 관리 UI 상태 갱신 경로로 우회하지 않는다.

## 9. Kotlin 및 Native 책임 경계

```text
Compose UI → ViewModel → Repository / EngineClient → 기존 SSAL IPC → Rust Engine
       ↑                        상태 / 이벤트                         │
       └─────────────────────────────────────────────────────────────┘
GuestDisplayActivity ↔ 기존 Native presenter / input 경로
```

Rust/Native는 가능한 한 프로필 및 이미지의 영속적 관리, 검증, 마운트, SELinux 정책, Guest lifecycle의 권위 있는 상태를 담당한다. Kotlin은 화면 상태, 탐색, 입력 검증, 명령 요청, 오류 표시 및 Android 플랫폼 통합을 담당한다. 기존 supervisor/daemon 구조를 확인한 후 경계를 확정한다. 별도의 중복 데이터베이스나 CLI 문자열 파싱 계층을 무조건 추가하지 않는다.

Guest 상태는 개념적으로 `Stopped`, `Starting`, `Running`, `Stopping`, `Failed`, `Unknown`으로 구분한다. Engine 연결 상태와 Guest 상태는 별개로 처리한다. 기존 엔진 상태 모델에 맞춰 매핑하고, 연결 단절을 Guest 종료로 간주하지 않는다. 비동기 작업은 메인 스레드를 차단하지 않으며 Activity 재생성 후 상태를 복구한다.

### 권장 패키지 구성 (기존 구조 우선)

```text
ui/
  navigation/
  home/
  profiles/
  images/
  storage/
  diagnostics/
  settings/
  components/
data/
  model/
  repository/
engine/
  EngineClient.kt
  EngineState.kt
  EngineEvent.kt
display/
  GuestDisplayActivity.kt
MainActivity.kt
```

## 10. 구현 순서

- [ ] 기존 앱과 Native API, 빌드 및 상태 모델 조사
- [ ] Adaptive Navigation, 공통 테마 및 화면 골격
- [ ] Engine 연결 및 홈 화면의 실제 상태 연동
- [ ] 이미지 목록/가져오기/상세 및 참조 검증
- [ ] 프로필 목록/생성/수정/삭제 및 기본 구성
- [ ] Guest 시작/종료/열기 및 오류 처리
- [ ] 독립 Guest Display Task 및 기존 SurfaceView 재연결
- [ ] 스토리지, 진단 및 전역 설정
- [ ] 지원되는 Host 통합 및 고급 설정

초기 MVP는 홈, 프로필, 이미지, Guest lifecycle 및 독립 Display Task에 집중한다. 나머지는 실제 기능 지원에 따라 점진적으로 노출한다.

## 11. 완료 기준

- [ ] 기존 Native 빌드 및 Guest 부팅 경로가 유지된다.
- [ ] 실제 이미지 가져오기와 프로필 생성 후 앱 재실행 시 데이터가 유지된다.
- [ ] UI를 통해 Guest 시작, 화면 열기 및 종료가 가능하다.
- [ ] 관리 앱과 Guest Display가 최근 앱에 별도로 나타나며 반복 열기로 Display Task가 중복 생성되지 않는다.
- [ ] 관리 Activity 종료나 Surface 파괴만으로 Guest가 종료되지 않는다.
- [ ] 스마트폰, Y702 가로/세로, 멀티윈도우에서 탐색 및 화면 표시가 정상 동작한다.
- [ ] Root 거부, Engine 연결 단절, 부팅 실패, 저장 공간 부족, 이미지 가져오기 실패가 UI에서 처리된다.
- [ ] 참조 중인 이미지의 삭제 및 실행 중 위험한 설정 변경이 차단된다.
- [ ] 지원하지 않는 기능을 성공한 것처럼 표시하지 않는다.

## 12. 에이전트 작업 지침

저장소 조사 결과와 위 명세가 충돌하면 기존 엔진의 안전성 및 호환성을 우선하고 변경 사유를 기록한다. 큰 아키텍처 변경보다 단계적으로 동작하는 구현을 선호한다. 구현 후 변경 파일, 실제 연동된 API, 빌드/테스트 결과, 미구현 항목과 제약을 보고한다. 이 명세만으로 기존 API의 존재나 다중 Guest 실행 지원을 단정하지 않는다.
