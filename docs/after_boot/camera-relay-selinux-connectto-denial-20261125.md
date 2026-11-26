# Camera relay SELinux `connectto` 거부 보고서

- 작성일: 2026-11-25
- 상태: 원인 확인, 수정 미적용
- 범위: Aperture에서 카메라를 열 때 Guest virtual-camera HAL이 relay socket에 연결하지 못하는 문제

## 요약

카메라 앱은 metadata 조회를 지나 `ICameraDevice.open()` 단계까지 도달한다. 그러나 `ssal-virtual-camera`가 `/run/ssal/camera.sock`에 연결할 때 SELinux가 `connectto` 권한을 거부한다. `connect()`의 `EACCES`가 Camera HAL에서 camera-disconnected 오류로 변환되고, cameraserver에는 세션 오픈 실패(`Broken pipe`, `-32`)로 나타난다.

거부의 source domain은 Guest 전용 `ssal_p0002_ssal_camera`, target domain은 범용 `ksu`다. 현재 정책 테스트는 camera domain이 자기 domain의 Unix stream socket에 연결하는 경우만 확인한다. 실제 relay listener는 launcher가 생성하므로, AVC에서 드러난 실제 target domain과 테스트가 가정한 target domain이 다르다.

## 증거

### strace

`camera-open.26201`에서 반복적으로 다음 syscall이 관찰됐다.

```text
connect(4<UNIX:[...]>, {sa_family=AF_UNIX, sun_path="/run/ssal/camera.sock"}, 24)
    = -1 EACCES (Permission denied)
```

따라서 `MSG_OPEN` packet 전송 및 Host FGS의 Android CAMERA permission 확인보다 앞선 연결 단계에서 실패한다.

### AVC

사용자가 첨부한 AVC 묶음의 audit event `318476`, `318479`, `318485` 등에서 같은 거부가 반복된다.

```text
avc: denied { connectto }
path="/run/ssal/camera.sock"
scontext=u:r:ssal_p0002_ssal_camera:s0
tcontext=u:r:ksu:s0
tclass=unix_stream_socket
permissive=0
```

`permissive=0`이므로 이 거부는 실제 접근 차단이다. 이는 strace의 `EACCES`와 일치한다.

### 프로세스 및 namespace 확인

사용자 확인 결과 프로세스는 UID `cameraserver`, PID `26199`, SELinux domain `u:r:ssal_p0002_ssal_camera:s0`였다. 일반 adb shell의 `/run` 및 `/run/ssal` 부재는 이 프로세스의 mount namespace를 반영하지 않으므로, AVC가 기록한 소켓 경로와 모순되지 않는다.

## 코드 경로와 정책 불일치

1. `src/guest/launcher/mod.rs`에서 launcher가 `camera::Relay::start()`를 호출한다.
2. `src/guest/launcher/camera.rs`의 `Relay::start()`가 `/run/ssal/camera.sock`에 `UnixListener`를 bind한다. 이 listener의 peer domain은 AVC에서 `ksu`로 확인된다.
3. `services/virtual-camera/src/main.rs`의 `ICameraDevice::open()`은 `HostClient::open()`을 호출한다. 연결 오류는 camera-disconnected 상태로 반환된다.
4. `src/guest/selinux/mod.rs`의 `guest_camera_can_create_and_connect_its_relay_socket` 정책 테스트는 `ssal_camera -> ssal_camera` Unix stream socket 권한을 검사한다. 실제 거부는 `ssal_camera -> ksu` 연결이어서 이 규칙으로 허용되지 않는다.

## 영향

- 카메라 ID 및 metadata가 보이더라도 preview/session은 열리지 않는다.
- Aperture는 재시도 후 `ERROR_CAMERA_DEVICE`를 보고한다.
- SELinux가 요청을 차단하므로, 현재 로그의 직접 원인은 Host FGS 카메라 permission이나 카메라 센서/HAL 오픈 실패가 아니다.

## 수정 시 고려사항

- 정책과 실제 listener 소유 domain을 일치시켜야 한다.
- `ssal_camera -> ksu:unix_stream_socket connectto`를 단순 추가하면 SELinux 규칙이 특정 pathname에 한정되지 않는다. 해당 Guest domain이 DAC 및 namespace 경로상 접근 가능한 다른 KSU 소유 Unix stream socket에도 연결할 수 있는 범위를 넓힐 수 있다.
- 따라서 일반 KSU domain을 대상으로 한 허용을 바로 추가하지 말고, relay listener를 전용 Guest domain에서 소유하도록 구조를 바꾸거나, 접근 범위와 KSU endpoint 검증을 함께 검토해야 한다.
- Guest SELinux 정책 생성 코드를 수정하는 경우 프로젝트 규칙에 따라 `src/guest/selinux/mod.rs`의 `VERSION`을 올려 기존 `plan.json` 캐시를 재생성해야 한다.

## 관련 파일

- `src/guest/launcher/camera.rs`
- `src/guest/launcher/mod.rs`
- `services/virtual-camera/src/main.rs`
- `services/virtual-camera/src/host_client.rs`
- `src/guest/selinux/mod.rs`

## 아직 확인하지 않은 항목

- `/proc/26199/root/run/ssal/camera.sock`의 실제 파일 mode, UID/GID 및 SELinux file context는 확인하지 않았다. 다만 AVC가 명시적으로 `connectto`를 거부하므로 현재 실패의 직접 원인은 확인됐다.
- AVC 묶음의 `logd.auditd` `/proc/26199` 검색 거부와 `ssal_p0002_cameraserver`의 `vendor_default_prop` 읽기 거부는 이 보고서에서 원인 분석하지 않았다.
