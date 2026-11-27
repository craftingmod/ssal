# Camera 지원 이슈 및 수정 내역 (2026-11-26)

- 범위: Guest Virtual Camera (`ssal-virtual-camera`) ↔ `ssald` ↔ `ssal-relayd` ↔ Host Surface App (`CameraHostBridge`) 연결 및 세션 초기화 차단 이슈 정리

## 1. `ssal_admin` 전체 전환으로 인한 연쇄 차단 → `ssal-relayd` 단독 분리
- **문제**: `ssald` 전체를 `u:r:ssal_admin:s0`로 옮겼을 때 `permissive ssal_admin`이어도 `system_server`(enforcing)가 `ssal_admin`에 대한 `binder transfer` 등이 없어 `ssal-sensor-host`의 `ASensorManager_createEventQueue`가 `createEventQueue: connection is NULL`로 실패하고 부팅 단계까지 막힘.
- **수정**:
  - `ssald`는 기존 `u:r:ksu:s0`에 유지하고 `ssal-relayd`만 `u:r:ssal_relayd:s0`로 분리.
  - `module/sepolicy.rule`: `ssal_relayd` 도메인(`mlstrustedsubject`, `permissive`), `ksu -> ssal_relayd` `process transition` 및 `unix_stream_socket connectto`, `ksu_file`/`system_file` `entrypoint`, `kernel fd use` 추가.
  - `module/service.sh`, `module/restart.sh`: `ssal-relayd`만 `/system/bin/runcon u:r:ssal_relayd:s0`로 실행(재부팅 전에는 `/data/adb/ksud sepolicy apply`로 라이브 적용).

## 2. Host Surface App 소켓 미오픈 (`short MSG_HELLO header` / `Broken pipe`)
- **문제**: `ssal-relayd`가 `relay-camera.sock`을 accept해도 `alyac.android.ssalsurface` 캐시에 `ssal-presenter.sock`만 있고 `ssal-camera.sock`이 없어 `relayd.log`에 `ssal-relayd-cam: no allowed Host app listening` 기록 후 즉시 EOF 발생.
- **조치**: 최신 `android-surface` APK 빌드·재설치 후 `MicrophoneService` FGS 기동 시 `ssal-camera.sock`·`ssal-mic.sock` 생성 및 `ssal-relayd-cam: bridging pkg=alyac.android.ssalsurface uid=10059` 확인.

## 3. `ssal_camera_ring` 헬퍼 `memfd` 읽기 전용 재오픈 실패
- **문제**: `GUEST_CAMERA_RELAY hello_recv_from_host fd_present=true` 이후 `camera ring helper could not reopen ring read-only` 오류 발생. `s0` 도메인(`mlstrustedsubject`·`dac_override` 없음)인 `ssal_camera_ring`이 Host `untrusted_app`(`u0_a59`, `s0:c59,c256,c512,c768`)의 `memfd`를 `/proc/self/fd/0`으로 `O_RDONLY` 재오픈하지 못함.
- **수정**:
  - `src/guest/launcher/camera.rs` (`send_ring_hello`): `ssal_camera_ring` 자식 프로세스 `fork()`/`dyntransition`을 제거하고, `ssald`(`ksu`)가 직접 `/proc/self/fd/{ring_fd}`를 `O_RDONLY | O_CLOEXEC`로 재오픈해 `ssal_camera`에 전달하도록 단순화.
  - `src/guest/concurrent/selinux.rs`: `ssal_camera`에 `mlstrustedsubject` 속성 추가.

## 4. Guest HAL `MSG_HELLO` 수신 시 `memfd` 누락 (`MSG_CTRUNC`)
- **문제**: `ssal-virtual-camera`가 `MSG_HELLO`는 받았으나 `fd_present=false`, `control_truncated=true`, `control_len=0`, `msg_flags=0x8`로 실패. 기기 확인 결과 `memfd:ssal-camera-ring`의 실제 SELinux 라벨은 Host `u:object_r:appdomain_tmpfs:s0:c59,c256,c512,c768`인데, `plan.types.get("appdomain_tmpfs")`가 Guest 타입 `ssal_p0002_appdomain_tmpfs`로 치환되어 커널 `security_file_receive`가 FD를 폐기함.
- **수정**:
  - `services/virtual-camera/src/host_client.rs` (`recv_packet_with_fd`): `cmsg_buf`를 `[0u8; 64]`에서 `cmsghdr` 정렬에 맞게 `[0usize; 8]`로 변경.
  - `src/guest/concurrent/selinux.rs`: `ssal_camera`에 `plan.types` 치환 없는 raw Host 타입 `"appdomain_tmpfs"` 및 `"untrusted_app_tmpfs"` `file { read map getattr }` 추가.

## 5. 세션 결과 메타데이터 큐(`FMQ`) 전달 실패 (`Transaction error`, `Broken pipe -32`)
- **문제**: `MSG_OPEN status=0` 통과 후 `AidlCamera3-Device: Transaction error when getting result metadata queue from camera session` 발생. 기기 `/proc/<pid>/fd` 확인 결과 `rsbinder-fmq`의 `/memfd:rsbinder-fmq` 라벨이 `u:object_r:tmpfs:s0`였으나, `ssal_p0002_cameraserver`에 `tmpfs file` 권한이 없어 Binder `security_binder_transfer_file`에서 차단됨.
- **수정**:
  - `src/guest/concurrent/selinux.rs`: `cameraserver` 규칙에 `tmpfs file { read write map getattr }` 추가.
  - `src/guest/selinux/mod.rs`: `VERSION`을 `109`로 상향해 `plan.json` 재생성.

## 6. 그래픽 Allocator `GraphicBuffer` FD 전달 권한 누락
- **문제**: 활성 정책 조회 결과 `ssal_p0002_cameraserver` 및 `ssal_p0002_ssal_camera`가 `hal_graphics_allocator_default`가 연 FD에 대해 `fd { use }` 권한이 거부됨 (`requestBuffer` 응답 및 `processCaptureRequest` 버퍼 전달 단계에서 차단 가능).
- **수정**:
  - `src/guest/concurrent/graphics.rs`: 그래픽 allocator `clients` 목록에 `"cameraserver"`, `"ssal_camera"` 추가(빌드 및 런타임 검증 대기 중).
