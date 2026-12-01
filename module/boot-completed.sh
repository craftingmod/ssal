#!/system/bin/sh
MODDIR=${0%/*}
# KernelSU can inherit the bootstrap namespace, whose linker config lacks Host ART.
if ! pidof ssald >/dev/null; then
    /system/bin/nsenter -t 1 -m -- "$MODDIR/bin/ssald" >> /data/local/ssal/logs/daemon.log 2>&1 &
fi
if ! pidof ssal-relayd >/dev/null; then
    /system/bin/nsenter -t 1 -m -- /system/bin/runcon u:r:ssal_relayd:s0 "$MODDIR/bin/ssal-relayd" >> /data/local/ssal/logs/relayd.log 2>&1 &
fi
