#!/system/bin/sh
MODDIR=${0%/*}
"$MODDIR/bin/ssald" >> /data/local/ssal/logs/daemon.log 2>&1 &
/system/bin/runcon u:r:ssal_relayd:s0 "$MODDIR/bin/ssal-relayd" >> /data/local/ssal/logs/relayd.log 2>&1 &
