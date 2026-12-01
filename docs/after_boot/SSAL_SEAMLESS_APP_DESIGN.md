# SSAL Seamless App Mode 설계

상태는 제안 단계이며, 현행 코드 기준으로 정리했다. 이 문서에서 **Workspace**는 Guest 기본 Display 전체를 표시하는 기존 화면을 뜻한다.

## 목표

실행 중인 LineageOS Guest에서 앱을 골라 SSAL의 별도 Host 창으로 연다. Workspace와 앱 창은 같은 Guest 인스턴스와 프로필의 독립 userdata를 사용한다. 앱 실행, Activity Stack, 권한 요청과 IME는 Guest Android가 처리한다. Host의 Task는 SSAL APK가 소유한다.

잠긴 부트로더의 순정 삼성 커널에서 재부팅 없이 Guest를 사용하고, 하드 재부팅하면 One UI로 정상 복귀하는 프로젝트의 전제를 유지한다.

## 현행 코드와 확장 지점

| 영역 | 현행 코드 | Seamless App에서 필요한 변경 |
| --- | --- | --- |
| 프로필과 Guest 수명주기 | [ProfileDetailScreen](../../android-app/app/src/main/java/alyac/android/ssalsurface/ui/profiles/ProfileDetailScreen.kt)과 [GuestSessionService](../../android-app/app/src/main/java/alyac/android/ssalsurface/GuestSessionService.kt)가 프로필 및 Guest 세션을 다룬다. | 실행 중인 프로필에서 앱 목록을 열고 Guest 세션 아래에 앱 창의 수명주기를 둔다. |
| 앱 목록 | WebUI의 [앱 선택기](../../frontend/main.ts)가 부르는 `relay list-installed`는 [Host 패키지 목록](../../src/relay/allowlist.rs)을 사용한다. | Guest Framework에서 실행 가능한 Launcher Activity를 조회한다. |
| 프레임 | Guest [Virtual Composer](../../services/virtual-composer/src/main.rs)가 기본 Display 하나를 처리한다. [PresenterBridge](../../services/virtual-composer/src/presenter.rs)에서 보낸 버퍼 핸들과 fence는 [ssald의 Presenter 릴레이](../../src/daemon/presenter_relay.rs)를 거쳐 [SurfaceActivity](../../android-app/app/src/main/java/alyac/android/ssalsurface/SurfaceActivity.kt)의 `NativePresenter`와 `SurfaceView`에 도달한다. 릴레이에는 활성 Host Presenter 연결 하나가 있다. | Guest 보조 Display의 출력 Surface에서 프레임을 받을 수 있는지 먼저 검증한다. 별도 프레임 스트림이 필요하며, 기존 경로와 호환되는 Presenter 코드를 재사용한다. |
| 입력 | Host 화면의 입력은 Presenter 릴레이와 Guest [InputInjector](../../native/input-injector/dev/ssal/input/InputInjector.java)를 거쳐 Guest InputManager로 전달된다. | 앱 창에서 들어온 좌표를 Guest 콘텐츠 영역에 맞추고 입력 대상 Display ID를 지정한다. |
| Host 제어 | [SsalCliBridge](../../android-app/app/src/main/java/alyac/android/ssalsurface/SsalCliBridge.kt)가 관리 명령을 중계한다. Presenter 릴레이는 등록된 Host 앱의 UID를 소켓 피어 자격 증명으로 확인한다. | 기존 신뢰 경계를 사용해 현재 Guest 앱 조회, 실행과 창 종료에 필요한 제어만 추가한다. |

`GuestSessionService`의 세션 ID는 Guest 실행을 식별한다. 새 앱 창에는 별도 ID를 사용한다. 기존 `GuestProxyPermissionActivity`는 네트워크 프록시 권한을 처리한다. 앱 창을 표시할 Activity는 별도로 추가한다.

## 첫 구현 경로

### 1. Guest 보조 Display 출력과 입력 확인

1. Guest Framework에 연결하는 최소 테스트 코드에서 출력 Surface를 가진 `VirtualDisplay`를 만들고, `ActivityOptions.setLaunchDisplayId()`로 테스트 앱을 실행한다. Guest의 실제 Display ID, Activity가 배치된 Display, 프레임 수신을 각각 확인한다.
2. 현재 Composer는 `getMaxVirtualDisplayCount()`에서 0을 반환하고 `createVirtualDisplay()`에는 `EX_NO_RESOURCES`를 반환한다. Guest SurfaceFlinger의 GPU 합성으로 출력 Surface에 프레임을 받을 수 있는지 실기기에서 확인한다. 실패하면 Display 생성·실행 권한 문제와 합성·버퍼 문제를 구분하고, 확인된 원인에 따라 변경 범위를 정한다.
3. 초기 검증에는 `ImageReader`에서 읽은 RGBA 프레임을 사용한다. 행과 픽셀 stride, 크기와 crop을 처리하고 소비한 이미지를 즉시 닫는다. 기존 버퍼 핸들 경로의 재사용 여부는 allocator/mapper, fence와 FD 소유권을 확인한 후 결정한다.
4. 보조 Display로 터치와 Back을 보내고 기본 Display에 같은 입력이 전달되지 않는지 확인한다. Display나 Host 연결이 닫히면 진행 중인 터치와 대기 프레임을 정리한다.

완료 조건은 순정 삼성 커널 위의 테스트 Guest에서 보조 Display에 테스트 앱의 프레임이 도착하고 해당 Display로 보낸 입력에 앱이 반응하는 것이다. 실패 시 이 단계에서 실패 위치를 기록한다.

### 2. 실행 중인 Guest에서 앱 하나 열기

- 실행 중인 프로필 화면에 앱 목록 진입점을 둔다. 목록을 열거나 다시 불러올 때 Guest의 `MAIN`/`LAUNCHER` Activity를 조회한다. Guest 사용자와 컴포넌트 이름으로 항목을 구분하고 실행 직전에 다시 확인한다. 첫 화면에는 앱 이름을 표시한다.
- Guest 쪽 제어 코드는 1단계에서 확인한 권한과 실행 환경을 사용한다. Host에서 보낸 앱 실행 요청은 현재 Guest 세션과 선택한 컴포넌트에 한정한다.
- 앱 창 ID를 현재 Guest 세션, Guest 사용자, 컴포넌트, Display와 프레임 스트림에 묶는다. Guest Task ID는 관측할 수 있을 때 기록한다. 같은 컴포넌트를 다시 열면 살아 있는 창으로 복귀한다.
- 별도 Host Activity의 `SurfaceView`에 출력한다. 화면 재생성 시 같은 앱 창에 다시 붙고, Host 포커스를 잃으면 입력을 중단한다. 명시적으로 닫으면 해당 창의 Guest Task를 정리하고, 표시 연결과 Display를 해제한다. Guest 종료·교체 또는 연결 유실 때 이전 창의 프레임과 입력이 새 Guest에 연결되지 않도록 한다.
- 앱 창을 열 수 없는 경우 기존 Workspace를 여는 동작을 제공한다.

완료 조건은 프로필 화면에서 선택한 Guest 앱이 별도 Host Activity에 표시되고 터치와 Back이 동작하는 것이다. 창을 닫은 뒤 같은 앱을 다시 열 수 있어야 한다.

### 3. 독립 Host Task 두 개 검증

- 앱 창별 출력과 입력 연결을 분리하고, 창 하나의 지연이나 연결 종료가 다른 창의 프레임을 막지 않도록 큐와 자원 사용량에 상한을 둔다.
- 앱 창별 document task를 만들어 One UI Recents에서 각각 전환·제거할 수 있는지 확인한다. 분할 화면과 Freeform은 대상 기기에서 지원 범위를 확인한다.
- 포커스, 창 크기와 회전, 화면 꺼짐·재연결에 맞춰 좌표와 출력 Surface를 갱신한다. Guest IME, 권한 창, 앱 간 Intent, 크기 조절이 불가능한 앱이 어느 Display에 표시되는지 확인한다.
- 앱 아이콘, 실행 중 목록의 자동 갱신, Guest 중지 상태의 캐시와 자동 시작, Host 런처 바로가기는 초기 구현 이후로 미룬다.

완료 조건은 앱 두 개가 별도 Host Task로 열리고 각 창의 출력과 입력이 서로 섞이지 않는 것이다. Workspace 동시 사용은 기본 Display와 보조 Display 사이의 포커스 및 IME 검증 후 활성화한다.

## 권한과 격리

- 특권 명령과 앱 창의 출력·입력 채널은 호출자와 현재 Guest 세션을 검증한다. 앱 실행 요청은 검증한 컴포넌트만 받고, 프레임 크기·형식과 전달받은 FD를 검증한다.
- Guest 프로세스의 Host Gatekeeper, Weaver, KeyMint/Keymaster HAL, TEE/Secure World 인터페이스, Host 자격 증명과 키 저장소 접근을 금지한다. 위반 시 즉시 중단하고 복구 불가 상태로 처리해 강제 재부팅한다.
- SELinux 변경이 필요하면 Guest 전용 정책을 추가하고 기존 Host 정책과 제약을 보존한다. Guest 정책 생성 변경 시 [SELinux 모듈](../../src/guest/selinux/mod.rs)의 `VERSION`을 올린다.
- Host 카메라·마이크 등 기존 권한을 유지한다. 실기기에서 Recents 썸네일과 화면 캡처에 Guest 화면이 어디까지 노출되는지 확인한다.

## 실기기 회귀 확인

- 앱 실행 실패, Host 프로세스 종료, Recents에서 창 제거, Guest 종료·재시작 후에 이전 창 ID와 연결이 회수되는지 확인한다.
- 앱 창을 반복해서 열고 닫을 때 Display, Surface, 버퍼와 FD 수가 누적되지 않는지 확인한다. 단일 창과 두 창에서 프레임 드롭과 입력-표시 지연을 비교한다.
- Workspace 및 기존 오디오·카메라 기능을 확인한다. 하드 재부팅 후 One UI 정상 복귀와 프로필 userdata 유지를 확인한다.
- 비인가 연결과 종료된 Guest 세션의 요청이 제어·출력·입력 경로 모두에서 거부되는지 확인한다.
