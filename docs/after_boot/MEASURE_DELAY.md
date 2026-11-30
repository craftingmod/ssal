
### Measure touch latency

Build with `bun run build`. Use the rebuilt module for the Guest session and install `android-app/app/build/outputs/apk/debug/app-debug.apk` on both Host and Guest. Set `$hostSerial` and `$guestSerial` to their respective ADB serials.

Enable capture and open the probe in Guest. The `-S` option restarts the Guest app so each run starts with an empty probe file.

```powershell
adb -s $hostSerial shell setprop log.tag.SsalTouchLatency DEBUG
adb -s $guestSerial shell setprop log.tag.SsalTouchLatency DEBUG
adb -s $guestSerial shell am start -W -S -n alyac.android.ssal/alyac.android.ssalsurface.TouchLatencyActivity
```

Start this capture, drag repeatedly across the probe using SsalSurface on Host, then stop logcat with Ctrl+C after lifting your finger.

```powershell
adb -s $hostSerial logcat -T 1 -v brief SsalTouchLatency:D '*:S' | Set-Content -Encoding utf8 host-touch.txt
```

Collect the two Guest records before stopping the Guest session. The app writes its callback records to a private file because Guest ADB logcat requires `logd`.

```powershell
adb -s $hostSerial shell 'su -c "/data/adb/modules/ssal/bin/ssal logcat -d | grep SsalTouchLatency"' | Set-Content -Encoding utf8 injector-touch.txt
$injectorPid = (adb -s $hostSerial shell 'su -c "pidof ssal-input-injector"').Trim()
$guestUser = (adb -s $guestSerial shell cmd activity get-current-user).Trim()
adb -s $hostSerial shell "su -c 'cat /proc/$injectorPid/root/data/user/$guestUser/alyac.android.ssal/files/touch-latency.txt'" | Set-Content -Encoding utf8 guest-touch.txt
bun scripts/touch-latency.ts host-touch.txt injector-touch.txt guest-touch.txt
adb -s $hostSerial shell 'setprop log.tag.SsalTouchLatency ""'
adb -s $guestSerial shell 'setprop log.tag.SsalTouchLatency ""'
```

The report shows p50 and p95 in milliseconds for Host touch handling to Binder call start, the async Binder call, and Host touch handling to the Guest app callback. `samples` gives the denominator for each result. The presenter can coalesce queued moves, and the analyzer skips ambiguous timestamp matches. Use the same drag and workload for comparisons. The measurement includes instrumentation overhead and ends at app delivery, before rendering.

### Measure tap-to-display latency

Build with `bun run build`. Install the debug APK on Host and Guest, and start Guest with the rebuilt module so it has the instrumented Virtual Composer. Then start the Host presenter and Guest color probe in measurement mode. Both keep their screens awake while the measurement window is visible.

```powershell
adb -s $hostSerial shell setprop log.tag.SsalFrameLatency DEBUG
adb -s $guestSerial shell setprop log.tag.SsalFrameLatency DEBUG
adb -s $hostSerial shell am start -W -S -n alyac.android.ssal/alyac.android.ssalsurface.MainActivity
adb -s $guestSerial shell am start -W -S -n alyac.android.ssal/alyac.android.ssalsurface.TouchLatencyActivity --ez present_latency true
bun scripts/present-latency.ts $hostSerial $guestSerial out/present-latency
```

The runner sends 24 isolated taps and checks the color after each one. It accepts trials with one matching Host frame and a valid EGL display timestamp. The output includes p50 and p95 by stage, the per-tap timestamps, and any excluded trials. `composerSamples` counts frames with a matched Guest Composer send timestamp. Those frames also get Guest callback → Composer send and Composer send → Host receive timings. The Composer timestamp is taken immediately before `sendmsg`; GPU work can still be in flight. Leave both displays and the touch input undisturbed while the runner is active. The first timestamp is the Host app's touch callback. The last is EGL's display timestamp, which depends on device support.

After capture, clear the properties and leave measurement mode to restore normal screen timeout behavior.

```powershell
adb -s $hostSerial shell 'setprop log.tag.SsalFrameLatency ""'
adb -s $guestSerial shell 'setprop log.tag.SsalFrameLatency ""'
adb -s $hostSerial shell am start -W -S -n alyac.android.ssal/alyac.android.ssalsurface.MainActivity
adb -s $guestSerial shell am start -W -S -n alyac.android.ssal/alyac.android.ssalsurface.TouchLatencyActivity
```

### 2026-11-23 Host VSYNC 정렬 계측

Lenovo TB320FC에서 Host와 LineageOS Guest의 주사율을 120Hz로 유지한 상태로 비교했다. Guest SurfaceFlinger의 작업 예산은 late·early·early GL 모두 app 15.67ms, SF 7.33ms였다. 정렬 후 Composer 로그에서 8,333,333ns 주기와 Host 기준 시각을 확인했다. [VSYNC 로그](../../out/present-latency-host-vsync-20261123/vsync.txt)

| 조건 | 유효 탭 | Guest 콜백 → Composer 송신 | Composer 송신 → Host 수신 | Host 터치 → EGL 표시 |
| --- | ---: | ---: | ---: | ---: |
| 정렬 전 1차 | 14/24 | 24.24 / 28.11 | 0.12 / 0.23 | 40.94 / 56.28 |
| 정렬 전 2차 | 16/24 | 24.72 / 33.93 | 0.18 / 0.49 | 39.46 / 59.14 |
| 정렬 후 1차 | 17/24 | 23.34 / 28.17 | 0.12 / 0.56 | 43.43 / 53.62 |
| 정렬 후 2차 | 15/24 | 24.80 / 27.34 | 0.13 / 0.69 | 37.22 / 49.75 |

지연 값은 **p50 / p95 (ms)** 순서다. 정렬 후 Host 터치 → 표시 p95는 49.75–53.62ms로, 기존 기록의 56.28–59.14ms보다 낮았다. Guest 콜백 → Composer 송신 p50은 두 조건 모두 약 23–25ms였다. [정렬 전 1차](../../out/present-latency-composer-20261123/results.json) · [정렬 전 2차](../../out/present-latency-composer-20261123-repeat/results.json) · [정렬 후 1차](../../out/present-latency-host-vsync-20261123/results.json) · [정렬 후 2차](../../out/present-latency-host-vsync-20261123-repeat/results.json)

비교에는 정렬 전의 기존 기록을 사용했다. 유효한 EGL 표시 시각이 있는 Host 프레임을 하나로 특정할 수 없었던 탭은 정렬 전 18/48개, 정렬 후 16/48개였으며, 이 탭들은 Composer 송신 통계에서도 제외됐다. 따라서 p95 차이만으로 위상 정렬의 개선 폭을 확정할 수 없다. 이 기록은 VSYNC 갱신 경합 수정 전의 결과이며, 수정 후 실기기 재계측은 하지 않았다.
