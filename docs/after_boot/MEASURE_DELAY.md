
### Measure touch latency

Build with `bun run build` and `bun run build:surface-app`. Use the rebuilt module for the Guest session and install `android-surface/app/build/outputs/apk/debug/app-debug.apk` on both Host and Guest. Set `$hostSerial` and `$guestSerial` to their respective ADB serials.

Enable capture and open the probe in Guest. The `-S` option restarts the Guest app so each run starts with an empty probe file.

```powershell
adb -s $hostSerial shell setprop log.tag.SsalTouchLatency DEBUG
adb -s $guestSerial shell setprop log.tag.SsalTouchLatency DEBUG
adb -s $guestSerial shell am start -W -S -n alyac.android.ssalsurface/.TouchLatencyActivity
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
adb -s $hostSerial shell "su -c 'cat /proc/$injectorPid/root/data/user/$guestUser/alyac.android.ssalsurface/files/touch-latency.txt'" | Set-Content -Encoding utf8 guest-touch.txt
bun scripts/touch-latency.ts host-touch.txt injector-touch.txt guest-touch.txt
adb -s $hostSerial shell 'setprop log.tag.SsalTouchLatency ""'
adb -s $guestSerial shell 'setprop log.tag.SsalTouchLatency ""'
```

The report shows p50 and p95 in milliseconds for Host touch handling to Binder call start, the async Binder call, and Host touch handling to the Guest app callback. `samples` gives the denominator for each result. The presenter can coalesce queued moves, and the analyzer skips ambiguous timestamp matches. Use the same drag and workload for comparisons. The measurement includes instrumentation overhead and ends at app delivery, before rendering.

### Measure tap-to-display latency

Build with `bun run build` and `bun run build:surface-app`. Install the debug APK on Host and Guest, and start Guest with the rebuilt module so it has the instrumented Virtual Composer. Then start the Host presenter and Guest color probe in measurement mode. Both keep their screens awake while the measurement window is visible.

```powershell
adb -s $hostSerial shell setprop log.tag.SsalFrameLatency DEBUG
adb -s $guestSerial shell setprop log.tag.SsalFrameLatency DEBUG
adb -s $hostSerial shell am start -W -S -n alyac.android.ssalsurface/.MainActivity
adb -s $guestSerial shell am start -W -S -n alyac.android.ssalsurface/.TouchLatencyActivity --ez present_latency true
bun scripts/present-latency.ts $hostSerial $guestSerial out/present-latency
```

The runner sends 24 isolated taps and checks the color after each one. It accepts trials with one matching Host frame and a valid EGL display timestamp. The output includes p50 and p95 by stage, the per-tap timestamps, and any excluded trials. `composerSamples` counts frames with a matched Guest Composer send timestamp. Those frames also get Guest callback → Composer send and Composer send → Host receive timings. The Composer timestamp is taken immediately before `sendmsg`; GPU work can still be in flight. Leave both displays and the touch input undisturbed while the runner is active. The first timestamp is the Host app's touch callback. The last is EGL's display timestamp, which depends on device support.

After capture, clear the properties and leave measurement mode to restore normal screen timeout behavior.

```powershell
adb -s $hostSerial shell 'setprop log.tag.SsalFrameLatency ""'
adb -s $guestSerial shell 'setprop log.tag.SsalFrameLatency ""'
adb -s $hostSerial shell am start -W -S -n alyac.android.ssalsurface/.MainActivity
adb -s $guestSerial shell am start -W -S -n alyac.android.ssalsurface/.TouchLatencyActivity
```