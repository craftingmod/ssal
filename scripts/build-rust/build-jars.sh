#!/usr/bin/env bash
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$repo_root"
sdk="${ANDROID_HOME:-/opt/android-sdk}"
d8="$(ls -d "$sdk"/build-tools/*/lib/d8.jar | sort -V | tail -n1)"
android_jar="$(ls -d "$sdk"/platforms/*/android.jar | sort -V | tail -n1)"
mkdir -p out/bin
build_jar() { # name source class classpath-args...
    local name="$1" src="$2" cls="$3"; shift 3
    local classes="out/jar-classes/$name"
    rm -rf "$classes" && mkdir -p "$classes"
    javac --release 17 "$@" -d "$classes" "$src"
    java -cp "$d8" com.android.tools.r8.D8 --min-api 30 --output "out/bin/$name.jar" "$classes/$cls"
    unzip -l "out/bin/$name.jar" | grep -q classes.dex
}
build_jar fork-probe native/fork-probe/dev/ssal/probe/ForkProbe.java dev/ssal/probe/ForkProbe.class
build_jar input-injector native/input-injector/dev/ssal/input/InputInjector.java dev/ssal/input/InputInjector.class \
    -classpath "$android_jar"
build_jar surface-signers native/surface-signers/dev/ssal/surface/SurfaceSigners.java dev/ssal/surface/SurfaceSigners.class \
    -classpath "$android_jar"

wifi_stubs="out/jar-classes/wifi-agent-stubs"
wifi_classes="out/jar-classes/wifi-agent"
rm -rf "$wifi_stubs" "$wifi_classes" && mkdir -p "$wifi_stubs" "$wifi_classes"
javac --release 17 -classpath "$android_jar" -d "$wifi_stubs" native/wifi-agent/stubs/android/net/*.java
javac --release 17 -classpath "$android_jar:$wifi_stubs" -d "$wifi_classes" native/wifi-agent/dev/ssal/net/WifiAgent.java
java -cp "$d8" com.android.tools.r8.D8 --min-api 30 --output "out/bin/wifi-agent.jar" "$wifi_classes"/dev/ssal/net/*.class
unzip -l "out/bin/wifi-agent.jar" | grep -q classes.dex

notif_classes="out/jar-classes/notification-agent"
rm -rf "$notif_classes" && mkdir -p "$notif_classes"
javac --release 17 -classpath "$android_jar" -d "$notif_classes" native/notification-agent/dev/ssal/notification/NotificationAgent.java
java -cp "$d8" com.android.tools.r8.D8 --min-api 30 --output "out/bin/notification-agent.jar" "$notif_classes"/dev/ssal/notification/*.class
unzip -l "out/bin/notification-agent.jar" | grep -q classes.dex

app_classes="out/jar-classes/app-agent"
app_stubs="out/jar-classes/app-agent-stubs"
rm -rf "$app_classes" "$app_stubs" && mkdir -p "$app_classes" "$app_stubs"
javac --release 17 -classpath "$android_jar" -d "$app_stubs" native/app-agent/stubs/android/app/TaskStackListener.java
javac --release 17 -classpath "$android_jar:$app_stubs" -d "$app_classes" native/app-agent/dev/ssal/app/AppAgent.java
java -cp "$d8" com.android.tools.r8.D8 --min-api 30 --output "out/bin/app-agent.jar" "$app_classes"/dev/ssal/app/*.class
unzip -l "out/bin/app-agent.jar" | grep -q classes.dex
