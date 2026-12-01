# KernelSU Manager 연결 해제 원인 및 우회(Host `pkg_observer` 선소비) — 2026-12-01

## 1. 증상 및 실측 감사 로그 (Lenovo TB320FC)

Guest 부팅 직후 Guest의 `/data/system/packages.list`가 갱신되는 시점에 KernelSU가 `FS_MOVED_TO` 이벤트를 수신하고 약 4.7ms 뒤 Host KernelSU Manager를 무효화(`0xffffffff`)하는 현상이 관측되었다.

| 부팅 후 경과 | 관측 로그 / 상태 |
| --- | --- |
| `122.738s` | KernelSU가 `on_post_fs_data`를 실행하고 `watching /data/system` 기록 |
| `127.861s` | `packages.list detected: 128 (FS_MOVED_TO)` |
| `127.865s` | `manager is uninstalled, invalidate it!` |
| `136.911s` | Guest `packages.list` 재교체 시 동일한 `FS_MOVED_TO` 이벤트 재발생 |

- **Inode / 파일시스템 대조**:
  - Guest `packages.list` inode 변화: `100750:492038` → `100750:492046` → `100750:491841`
  - Host `packages.list` inode/mtime: `fe35:359665`, `15:57:04 KST` 유지, Host `/data/system` inotify 감시에서 `packages.list` 이동/생성 이벤트 없음
  - Host `packages.list`에는 Manager UID `10039` 존재, Guest `packages.list`에는 Manager 항목 부재

---

## 2. 근본 원인 (KernelSU v3.3.1)

`ssal`은 이미 Guest `/data`를 독립 raw ext4 loop 이미지로 마운트하고 `unshare(CLONE_NEWNS)` + `MS_REC | MS_PRIVATE` + `pivot_root`로 마운트/inode를 격리하고 있다. 문제는 마운트 공유가 아니라 **KernelSU의 1회성 감시 등록 훅이 Guest 문맥에서 최초 실행되는 것**이다.

1. **`boot_event.c` (`on_post_fs_data`)**:
   - `static bool done = false;` 1회성 가드로 보호되며, 최초 1회 실행 시 `ksu_load_allow_list()`와 `ksu_observer_init()`을 호출한다.
2. **`supercall/dispatch.c` (`EVENT_POST_FS_DATA`)**:
   - LKM late-load(`ksu_late_loaded`) 환경 등에서는 Host 부팅 시 `post-fs-data skipped (late load)`로 스킵되어 `done == false`, `first_zygote == true` 상태로 남을 수 있다.
3. **`kernel/runtime/ksud_integration.c:174` (`ksu_handle_execveat_ksud`)**:
   - `first_zygote == true`인 상태에서 `path`가 `"/system/bin/app_process"`로 시작하고 `argv[1]`이 `"-Xzygote"`인 `execve`가 호출되면:
     1. `on_post_fs_data()`를 호출하고
     2. `first_zygote = false;`로 설정한 뒤
     3. `ksu_stop_ksud_execve_hook()`으로 해당 execve 훅을 내린다.
4. **`kernel/manager/pkg_observer.c:94` (`watch_one_dir`)**:
   - `kern_path("/data/system", LOOKUP_FOLLOW, &wd->kpath)`를 **호출 태스크(`current`)의 mount namespace**에서 해석한다.
   - `ssal`은 Guest Zygote(`/system/bin/app_process64 -Xzygote`)를 실행하기 전에 `pivot_root`를 완료하므로(`src/guest/process/command.rs:82`), 이 시점에 `on_post_fs_data()`가 처음 돌면 `fsnotify` mark가 **Guest의 `/data/system` inode**에 붙는다.
   - 이후 Guest `system_server`가 Guest의 `packages.list`를 교체할 때마다 `track_throne(false)`가 Guest mount namespace 문맥에서 `/data/system/packages.list`를 읽어 Host Manager를 찾지 못하고 무효화한다(직후 `ksu_prune_allowlist()`까지 연쇄 실행될 위험 존재).

---

## 3. 우회 설계 및 구현 주의사항 (KernelSU 포크 불필요)

### 방법 A (채택·구현): Guest 진입 전 Host 문맥에서 단발성 훅 선(先)소비

Guest mount namespace 진입(`namespace::enter()`) **이전**, 즉 Host `/data/system`이 그대로 보이는 상태에서 단명 자식 프로세스를 `fork()`해 KernelSU의 1회성 초기화를 Host 문맥에서 먼저 완료시킨다.

1. **실행 위치**: `src/guest/prepare.rs`의 `worker_admitted()`에서 `mode == "--guest-start-worker"`일 때 `crate::guest::mount::namespace::enter()?` 호출 직전에 실행 (`src/guest/compat/kernelsu.rs`의 `prearm_host_pkg_observer()`).
2. **동작 절차**:
   - 단명 자식 프로세스(`Command`)의 `pre_exec`에서:
     1. `unshare(CLONE_NEWNS)`
     2. `mount(NULL, "/", NULL, MS_REC | MS_PRIVATE, NULL)`
     3. `mount("/system/bin/true" [또는 "/system/bin/toybox"], "/system/bin/app_process64" [또는 app_process32/app_process], NULL, MS_BIND, NULL)`
   - 이후 `execve("/system/bin/app_process64", ["true", "-Xzygote", NULL], envp)`를 실행하고 부모가 동기 대기(`waitpid`)한다.
3. **구현 시 필수 보완 사항 3가지** (참조: `kernelsu_manager_unmount_research1.md`):
   - **함정 1 — `/system/bin/true`의 `toybox` 심볼릭 링크 문제**:
     - Android의 `/system/bin/true`는 `toybox` 심볼릭 링크이므로 `MS_BIND` 시 실제 `toybox` 바이너리가 마운트된다.
     - `argv[0]`이 `app_process64`이면 `toybox`가 `Unknown command app_process64` (exit 127)로 실패한다.
     - 따라서 `execve`의 `filename`은 `"/system/bin/app_process64"`로 주되 `CommandExt::arg0("true")`로 **`argv[0] = "true"`**를 전달한다. KernelSU는 `filename` prefix와 `argv[1] == "-Xzygote"`만 검사하고, `toybox`는 `argv[0]`을 보고 `true`로 즉시 exit 0 종료한다.
   - **함정 2 — SELinux 도메인 및 `/data/system` 접근 권한**:
     - `ksu_observer_init()`의 `kern_path("/data/system", ...)`은 호출 태스크의 권한/SELinux 문맥에서 실행되며, v3.3.1에서는 `watch_one_dir()`가 실패해도 에러를 삼키고 `done = true`가 될 수 있다.
     - `ssal`의 Host 루트 문맥(`uid=0`, `CAP_SYS_ADMIN`, `/data/system` 접근 가능)에서 실행되며, `toybox`를 bind-mount하므로 `zygote_exec` 도메인으로 잘못 전이되지 않고 안전하게 동작한다.
   - **함정 3 — 단명 자식 격리 및 32-bit fallback**:
     - 부모 프로세스(`ssal`)가 직접 마운트하지 않고 자식 프로세스의 `pre_exec`에서 private mount NS를 만들어 bind-mount하므로, 자식 종료와 함께 마운트 네임스페이스와 bind-mount가 흔적 없이 회수된다.
     - `app_process64` → `app_process32` → `app_process` 순, `true` → `toybox` 순으로 fallback한다.
   - 이미 Host 부팅 중 `on_post_fs_data()`가 완료된 기기에서는 `toybox true`만 한 번 실행되고 끝나는 완전한 no-op이며, 비-KernelSU 커널에서도 부팅을 막지 않도록 non-fatal로 처리한다.

### 방법 B (참고용): Guest Zygote `argv[1]` 회피

- KernelSU는 `check_argv(*argv, 1, "-Xzygote", ...)`로 **`argv[1]`만** 검사한다.
- 단, `--start-system-server`를 `argv[1]`로 앞당기면 Android `app_main.cpp`의 `runtime.addVmArguments(argc, argv)` 파싱이 깨져 Guest Zygote가 크래시한다.
- 방법 B를 쓸 경우에는 반드시 `-Dssal.ksu_skip=1` 같은 **무해한 유효 ART VM 옵션**을 `argv[1]`에 두고 `-Xzygote`를 `argv[2]`로 밀어야 한다.
- 그러나 방법 B만으로는 Host `/data/system` 감시가 미등록 상태로 남으므로, **Host 감시까지 정상 등록하고 훅을 해제하는 방법 A를 기본 구현으로 채택**했다.

---

## 4. 검증 방법

기기에서 Guest 부팅 후 `dmesg`로 다음을 확인한다:
1. `exec zygote, /data prepared` 및 `on_post_fs_data!`, `watching /data/system` 로그가 Guest Zygote 실행 **이전**(pre-arm 시점)에 1회 기록되는지 확인한다.
2. 이후 Guest `packages.list`가 갱신될 때 `packages.list detected: 128` 및 `manager is uninstalled, invalidate it!` 로그가 더 이상 발생하지 않는지 확인한다.
