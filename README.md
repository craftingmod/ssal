# SSAL: Stacked System Abstraction Layer
> The name came first. The acronym came later.

![SSAL icon](./docs/assets/ssal_back.svg)

SSAL is a Rust-based native Android OS virtualization layer powered by KernelSU.

----

![Showcase Ssal](./docs/assets/display.jpg)

It runs a guest Android system, such as LineageOS **in Host OS**.

## Architecture
- Core runtime: Provide Guest Init, Binder, Property, SELinux, Mount, Lifecycle to Guest Android OS
- Concurrent Mode: Keeping Host Framework and run Guest OS seperately.
- Exclusive Mode: Stop Host Framework and run Guest OS exclusively. (not implemented)
 - switch & return command isn't implemented.

## Requirements
 * KernelSU ROOT (Jailbreak mode supported)
 * Android 15+
 * Backup your data before trying


## CLI Usage

* Set PATH for easy access
```sh
PATH=/data/adb/modules/ssal/bin:$PATH
```

* See all commands:
```sh
ssal --help
ssal <COMMAND> --help
ssal help <COMMAND>
```

### Environment Setup
Setup only once (after install ssal).

```sh
adb install ssal-surface.apk
ssal allow alyac.android.ssal
```

In the SSAL module's KernelSU WebUI, choose **SSAL 관리자 앱** and save the app to enable its CLI, camera, and microphone relays. Only one app can be registered. If you previously configured relay access without registering a manager, select the app again.

### Prepare system image

```sh
ssal add lineage /sdcard/LineageOS-23.2-20260524-VANILLA-EXT4-GSI.img
ssal status
```

and see results like

```
HOST_ACTIVE
images:
lineage: 1795218001400-7681
profiles:
none
...
```

While a Guest session is active, its `GUEST_RUNNING` line includes `state=booting` or `state=running`.


### Prepare profile
Create profile from system image (seperate userdata)

```sh
ssal create lineage profile1
# stdout: created profile profile1 for lineage (1795218001400-7681); userdata: 8589934592 bytes ext4 image; device compatibility unverified
```

Check profile

```sh
ssal doctor profile1
```

results:

```
profile: profile1
image: 1795218001400-7681
image SELinux context: u:object_r:ssal_image_file:s0 (expected)
image size and SHA-256: OK
system ext4 magic: OK
userdata raw ext4 image: /data/local/ssal/guests/profile1/userdata.img
space: 218475212800 bytes available
mount namespace: available
loop control: available
...
```

------

### Start Guest OS

Prepare environment before start

```sh
ssal prepare profile1
# mount cleanup and session loop backing release checks: OK
# prepare complete; worker exited; session-path host mounts checked absent
```

and Boot Guest OS

```sh
ssal start profile1
```

### Check Boot

* Check setup log

```sh
tail -n 100 /data/local/ssal/logs/guest-profile1.log
```

* Check logcat (with lots of errors)

```sh
ssal logcat
```

* Display

Wait until `Boot Completed` alert and open `SsalSurface` app.

You can watch and interact Guest OS's screen in app.

### Stop Guest OS (Unstable)

```sh
ssal stop profile1
```

May have Guest profile1 stop failed, then just hard reboot host os.

### Capture SELinux AVC events

Run these commands on the Host as root with access to tracefs and the
`avc:selinux_audited` kernel tracepoint.

```sh
ssal avc on
# Run the action you want to investigate, such as starting the Guest.
ssal avc off
ssal avc log
```

`log` prints the current trace buffer and exits. It also works during capture.
The dedicated buffer contains audited events from both Host and Guest. `off`
stops capture and keeps the buffer available. Running `on` again reuses it.

## Profile configuration

`ssal config <profile>` prints all profile settings as a JSON object on stdout.
For example, a profile with the default settings prints the following.

```json
{"adguard_ca":false,"adguard_proxy":false,"microg":false}
```

Use `ssal config <profile> <key>` to read one setting and
`ssal config <profile> <key> <value>` to update it.

## GMS

MicroG is supported by

```sh
ssal config <Profile> microg true
ssal prepare <Profile>
```

## Debug mode
You can use `--debug` param to boot OS with 'userdebug' mode.

```sh
ssal start <profile> --debug
```

## Limitation
Only tested on `Lenovo Y702` with `ZYU 17.0.313`. No guaranteed to work for other devices.

**Current implementation is still very early so some of android features are working.**

Detailed information is on [FEAT.md](./FEAT.md).

## Milestone
* 0.0.1: Initial boot success
* 0.0.2: Audio & Navbar 
* ... SoonTM

## Build

`bun run build` uses the [ssal-builder image](https://github.com/craftingmod/ssal-builder). On Windows it sets up and starts the WSLc builder. On Linux it runs a Docker container.

```
bun run build
```

Inside a builder container, run `bun run build:raw` to start the build directly. Local builds default to Debug for both APKs and use the Android Gradle Plugin's debug key.

GitHub Actions signs both APKs with the repository signing key and uploads `ssal-release` for `main` and release tags, or `ssal-debug` for `dev` pushes. A release tag must point to a commit on `main` to publish a GitHub Release.

### AIDL sources

`aidl-lock.json` records the upstream repository, commit, package path, and Git blob IDs for the AIDL files. Frozen modules also record the API version, hash, and versioned imports. Paths under each target select the files used by that service.

- `bun run aidl:check` checks the working tree and Rust binding pins offline. It reports recorded local variants and known upstream differences.
- `bun run aidl:check --strict` also fails on those known differences. Use it to investigate an interface mismatch.
- `bun run aidl:sync` restores changed or missing upstream files from Gitiles. It verifies all downloads before writing and retains the recorded local variants. Run `aidl:check` first if you have local AIDL edits.

## Reference

* [OneLineage](https://github.com/WeWaffles/OneLineage)
* [OneOS](https://github.com/fahadalijaved/OneOS)
* [RSBinder](https://github.com/hiking90/rsbinder)
* [RSProperties](https://github.com/hiking90/rsproperties)
* [KernelSU](https://github.com/tiann/kernelSU)

### AI Discorse

I've used codex(gpt)/antigravity(gemini) to implement project.

May have wrong implementation, have bad code quality, AI Slop docs.
