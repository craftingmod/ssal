#!/system/bin/sh
MODDIR=${0%/*}
# Both daemons launch app_process64 for Host package signer checks.
if ! pidof ssald >/dev/null; then
    "$MODDIR/bin/ssald" >> /data/local/ssal/logs/daemon.log 2>&1 &
fi
if ! pidof ssal-relayd >/dev/null; then
    /system/bin/runcon u:r:ssal_relayd:s0 "$MODDIR/bin/ssal-relayd" >> /data/local/ssal/logs/relayd.log 2>&1 &
fi
