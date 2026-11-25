Android Camera HAL은 Audio HAL보다 구조(메타데이터, 다중 스트림, 그래픽 버퍼 등)가 훨씬 복잡하기 때문에, 실무에서는 절대 처음부터 작성하지 않고 **AOSP의 기존 구현체를 기반으로 IPC만 갈아끼우거나 커널 모듈을 활용**합니다.

Android-in-Android 컨테이너 환경에서 주로 사용하는 **2가지 연결 방식**과 데이터 전달 전략을 정리해 드립니다.

---

### 방식 1. 커스텀 Virtual Camera HAL + IPC (가장 정석 / 커널 수정 불필요)

앞서 설계하신 **Guest Virtual Audio HAL + Host FGS** 구조와 완벽하게 일관성을 맞출 수 있는 방식입니다.

#### 1) 기반 코드 선택 (AOSP 활용)
* **AOSP `ExternalCameraProvider`** (`hardware/interfaces/camera/provider/default` 또는 `device/default`) 또는 Cuttlefish의 **`EmulatedCamera`**를 포크(Fork)해서 시작하는 것이 정석입니다.
* 특히 `ExternalCamera`는 이미 `CameraMetadata` 생성, `libyuv` 포맷 변환, `libjpeg` 정지 화상(JPEG) 인코딩 로직이 다 구현되어 있어서, **V4L2(`/dev/video*`)에서 프레임을 읽는 부분만 IPC 수신 코드로 교체**하면 구현량을 80% 이상 줄일 수 있습니다.

#### 2) Control Plane (제어 채널 — Unix Domain Socket)
Audio HAL과 동일하게 Host FGS ↔ Root Daemon ↔ Guest Camera HAL 간 소켓으로 제어 명령을 주고받습니다.
* `open(cameraId)` / `close()`: Host FGS에 전면/후면 카메라 오픈 요청 (FGS 미실행·권한 없음·사용 중일 때 각각 `CAMERA_DISCONNECTED` / `CAMERA_DISABLED` / `CAMERA_IN_USE` 반환)
* `configureStreams(width, height, fps)`: Guest 앱이 요청한 프리뷰/녹화 해상도를 Host FGS에 전달 → Host FGS가 `Camera2`의 `CaptureSession`을 해당 해상도로 구성
* `processCaptureRequest()`: 플래시(Torch), 줌(Zoom), AF(초점) 등 주요 제어 파라미터 변경 시에만 Host로 전달

#### 3) Data Plane (프레임 전달 — 가장 중요한 선택지 2가지)

* **선택 A: `memfd` / `ashmem` Shared Memory Ring Buffer (가장 추천, 호환성 100%)**
  1. **Host FGS:** `Camera2` → `ImageReader (YUV_420_888)`로 프레임을 받아 Shared Memory Ring Buffer에 복사 후, 소켓으로 `"Frame Ready (slot_idx, timestamp)"` 신호 전송.
  2. **Guest Camera HAL:** Guest 앱이 넘겨준 출력 버퍼(`buffer_handle_t`)를 `GraphicBufferMapper::lockYCbCr()`로 잠근 뒤, Shared Memory의 YUV 데이터를 복사(`libyuv`로 회전/포맷 변환)하고 `processCaptureResult()` 콜백 호출.
  * **장점:** Host와 Guest의 GPU/Gralloc 구현체(예: Host는 Qualcomm Vendor Gralloc, Guest는 SwiftShader/Mesa/다른 버전의 Gralloc)가 달라도 **포맷/압축(UBWC 등) 충돌 없이 100% 동작**합니다. 최신 모바일 CPU에서 1080p 30fps YUV 복사는 부하가 몇 % 수준으로 매우 가볍습니다.

* **선택 B: `AHardwareBuffer` (DMA-BUF FD) Zero-Copy (`SCM_RIGHTS`)**
  * Host FGS에서 얻은 `HardwareBuffer`의 DMA-BUF FD를 Unix Socket의 `SCM_RIGHTS`로 Guest에 직접 넘기는 방식입니다.
  * **주의:** 복사 부하가 0이지만, **Host와 Guest가 완전히 동일한 Vendor Gralloc HAL과 커널 드라이버 포맷을 공유할 때만** 정상 동작하므로 범용 기기 타겟이라면 선택 A가 훨씬 안전합니다.

### 실무 구현 시 꼭 챙겨야 할 3가지 팁

1. **`LENS_FACING`은 반드시 `BACK` / `FRONT`로 노출:**
   * AOSP `ExternalCamera` 기본값은 `LENS_FACING_EXTERNAL`인데, 은행 신분증 촬영·QR 스캐너·영상통화 등 수많은 안드로이드 앱들이 `EXTERNAL` 카메라를 무시하거나 크래시납니다.
   * Guest HAL의 `CameraMetadata`에서 **Camera ID 0은 `BACK`, ID 1은 `FRONT`**로 명시해 주어야 모든 앱과 호환됩니다.
2. **사진 촬영(`BLOB` / JPEG)은 Guest HAL에서 자체 인코딩:**
   * Guest 앱이 사진 촬영을 누르면 `HAL_PIXEL_FORMAT_BLOB` 스트림을 요청합니다. Host FGS에서 JPEG 스트림을 따로 복잡하게 관리하지 말고, **Host는 항상 YUV 프리뷰 스트림 하나만 보내고 Guest HAL이 `BLOB` 요청 시에만 `libjpeg`로 YUV → JPEG 인코딩**해서 돌려주는 것이 구조가 훨씬 단순하고 안정적입니다.
3. **하드웨어 지원 레벨은 `LIMITED` (또는 `LEGACY`):**
   * `INFO_SUPPORTED_HARDWARE_LEVEL`을 `FULL`로 선언하면 프레임 단위 정밀 메타데이터 동기화 요구사항이 너무 까다롭습니다. `LIMITED` 레벨로 구성하면 Camera2/CameraX/대부분의 서드파티 앱을 문제없이 지원하면서도 구현 난이도를 크게 낮출 수 있습니다.

---

**정리하자면,** 이미 Audio 쪽을 **Guest Virtual HAL + Unix Socket/Shared Memory + Host FGS**로 설계하고 계시므로, 카메라 역시 **AOSP `ExternalCamera`의 V4L2 부분만 `memfd` 기반 IPC로 교체한 방식 1**로 통일하시는 것이 커널 의존성도 없고, `CAMERA_IN_USE`/`DISABLED` 같은 상태 제어도 완벽하게 할 수 있어 가장 깔끔합니다.