# Virtual Audio 출력 지연 기준값 · 2026-11-23

Lenovo TB320FC에서 LineageOS 게스트의 `/sdcard/audio.mp3`를 Twelve로 재생했다. 호스트 내장 스피커에 연결된 `ssal-audio-host` 트랙의 AudioFlinger 지연은 **중앙값 102.52 ms, P95 131.85 ms**였다. 표본 75개에서 호스트 트랙의 underrun 카운터는 **0프레임**이었다. 측정 당시 코드는 수정하지 않았다. [초반 표본](../../out/audio-latency-20261123/tracks.csv) · [후반 표본](../../out/audio-latency-20261123/socket-samples.txt)

## 지연 표본

| 수집 구간 (KST) | 표본 수 | 최솟값 | 중앙값 | P95 | 최댓값 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 14:32:11–14:32:49 | 45 | 100.64 ms | 102.31 ms | 102.72 ms | 102.98 ms |
| 14:32:56–14:33:12 | 30 | 125.97 ms | 131.26 ms | 131.97 ms | 132.11 ms |
| 합계 | 75 | 100.64 ms | 102.52 ms | 131.85 ms | 132.11 ms |

두 구간은 한 번의 연속 재생에서 수집했다. 호스트 `dumpsys media.audio_flinger`에서 `ssal-audio-host`(PID 21201)의 활성 트랙 77을 골랐다. `Latency` 열의 `t` 값은 트랙 타임스탬프 기반 추정치다. P95는 오름차순으로 정렬한 표본의 `ceil(0.95 × N)`번째 값이다. [AOSP AudioFlinger 트랙 덤프 구현](https://android.googlesource.com/platform/frameworks/av/+/9a375d710b/services/audioflinger/Tracks.cpp#1230)

## 버퍼와 출력 경로

| 위치 | 관측값 |
| --- | --- |
| 게스트 Twelve AudioTrack | 44.1 kHz, 대기 PCM 87,259–88,200프레임(1.98–2.00초) |
| 게스트 가상 HAL | 48 kHz, 1024프레임(21.33 ms 분량) |
| 호스트 AAudio | 48 kHz, 스테레오 16-bit PCM. burst 962프레임(20.04 ms), 버퍼 1924프레임(40.08 ms) |
| 호스트 AudioFlinger | `AudioOut_D` 일반 믹서 트랙, 내장 스피커 출력. HAL 버퍼 192프레임(4.00 ms 분량) |

호스트 브리지는 `LOW_LATENCY`를 요청했으며, 측정 중 `media.aaudio`에 `ssal-audio-host`의 MMAP 스트림은 없었다. 호스트 버퍼가 2 burst인 상태에서 일반 믹서 트랙이 선택됐으므로, 다음 비교에서는 동일한 음원과 출력 장치로 AAudio 콜백 경로의 트랙 지연과 underrun을 확인한다. [게스트 출력 상태](../../out/audio-latency-20261123/guest-path.txt) · [호스트 AAudio 상태](../../out/audio-latency-20261123/host-path.txt) · [호스트 출력 상태](../../out/audio-latency-20261123/host-output.txt) · [호스트 브리지 설정](../../native/virtual-audio/host_bridge.cpp#L54)

## 측정 범위

- 호스트 지연은 AudioFlinger 트랙 기준이다. 앱 동작부터 스피커에서 소리가 날 때까지의 음향 지연은 이번 측정 범위 밖이다.
- 게스트의 약 2초는 Twelve 트랙의 대기 PCM 분량이다. 게스트 HAL이 보고하는 고정 `20 ms`와 함께 실제 출력 지연 산정에서 제외했다. [게스트 HAL 지연 응답](../../native/virtual-audio/main.cpp#L294)
- 기기 커널에서 `CONFIG_UNIX_DIAG`가 꺼져 있었다. `ss`에 표시된 소켓 큐의 0은 적체량을 판단하는 데 사용하지 않았다.
- 원본은 측정 워크스페이스의 `out/audio-latency-20261123/`에 있다. 문서의 표는 원본 없이도 기준값으로 사용할 수 있다.
