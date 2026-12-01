#!/system/bin/sh
MODDIR=${0%/*}
ROOT=/data/local/ssal
# A WebUI command inherits the KernelSU app's cgroup, which Android can freeze.
# Use the shell PID explicitly because Android's printf can run in a child process.
if ! printf '%s\n' "$$" > /sys/fs/cgroup/cgroup.procs || ! grep -qx '0::/' "/proc/$$/cgroup"; then
    echo 'cannot move daemon restart out of the calling cgroup' >&2
    exit 1
fi
if ! command -v setsid >/dev/null 2>&1; then
    echo 'setsid is unavailable' >&2
    exit 1
fi
LOCK="$ROOT/run/restart.lock"
if ! mkdir "$LOCK" 2>/dev/null; then
    echo 'restart already running or daemon directories unavailable' >&2
    exit 1
fi
trap 'rmdir "$LOCK"' EXIT
pid=$(pidof ssald)
if timeout 3 "$MODDIR/bin/ssal" status >/dev/null 2>&1; then
    "$MODDIR/bin/ssal" stop-for-restart || exit 1
    i=0
    while [ "$i" -lt 50 ] && pidof ssald >/dev/null 2>&1; do
        sleep 0.1
        i=$((i + 1))
    done
    if pidof ssald >/dev/null 2>&1; then echo 'daemon did not stop' >&2; exit 1; fi
elif [ -n "$pid" ]; then
    echo 'daemon is running but not responding' >&2
    exit 1
fi
setsid "$MODDIR/bin/ssald" </dev/null >> "$ROOT/logs/daemon.log" 2>&1 &
if pidof ssal-relayd >/dev/null 2>&1; then
    "$MODDIR/bin/ssal" relay stop-for-restart >/dev/null 2>&1 || true
    i=0
    while [ "$i" -lt 30 ] && pidof ssal-relayd >/dev/null 2>&1; do
        sleep 0.1
        i=$((i + 1))
    done
    if pidof ssal-relayd >/dev/null 2>&1; then killall ssal-relayd 2>/dev/null || true; fi
fi
if [ "$(/system/bin/runcon u:r:ssal_relayd:s0 /system/bin/id -Z 2>/dev/null)" != u:r:ssal_relayd:s0 ] && [ -x /data/adb/ksud ]; then
    /data/adb/ksud sepolicy patch "type ssal_relayd domain
typeattribute ssal_relayd mlstrustedsubject
permissive ssal_relayd
allow ksu ssal_relayd process transition
allow ssal_relayd ksu_file file entrypoint
allow ssal_relayd system_file file entrypoint
allow kernel ssal_relayd fd use
allow ksu ssal_relayd unix_stream_socket connectto" >/dev/null 2>&1 || true
fi
if [ "$(/system/bin/runcon u:r:ssal_relayd:s0 /system/bin/id -Z 2>/dev/null)" = u:r:ssal_relayd:s0 ]; then
    if [ -x /data/adb/ksud ]; then
        /data/adb/ksud sepolicy patch "allow servicemanager ssal_relayd binder transfer" || exit 1
    fi
    setsid /system/bin/runcon u:r:ssal_relayd:s0 "$MODDIR/bin/ssal-relayd" </dev/null >> "$ROOT/logs/relayd.log" 2>&1 &
else
    echo 'ssal_relayd SELinux context is unavailable' >&2
    exit 1
fi
i=0
while [ "$i" -lt 50 ]; do
    if "$MODDIR/bin/ssal" status >/dev/null 2>&1; then exit 0; fi
    sleep 0.1
    i=$((i + 1))
done
echo 'daemon did not become ready; check daemon.log' >&2
exit 1
