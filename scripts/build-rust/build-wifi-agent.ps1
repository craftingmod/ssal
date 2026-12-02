$ErrorActionPreference = 'Stop'
$repo = Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
$sdk = if ($env:ANDROID_HOME) { $env:ANDROID_HOME } else { "$env:LOCALAPPDATA/Android/Sdk" }
$tools = Get-ChildItem "$sdk/build-tools" -Directory | Where-Object { Test-Path "$($_.FullName)/lib/d8.jar" } | Sort-Object Name -Descending | Select-Object -First 1
if (!$tools) { throw 'Android SDK build-tools/d8.jar missing' }
$platform = Get-ChildItem "$sdk/platforms" -Directory | Where-Object { Test-Path "$($_.FullName)/android.jar" } | Sort-Object Name -Descending | Select-Object -First 1
if (!$platform) { throw 'Android SDK platforms/android.jar missing' }
$androidJar = "$($platform.FullName)/android.jar"
$stubs = "$repo/out/jar-classes/wifi-agent-stubs"
$classes = "$repo/out/jar-classes/wifi-agent"
if (Test-Path $stubs) { Remove-Item -Recurse -Force $stubs }
if (Test-Path $classes) { Remove-Item -Recurse -Force $classes }
New-Item -ItemType Directory -Force $stubs, $classes, "$repo/out/bin" | Out-Null
$stubFiles = Get-ChildItem "$repo/native/wifi-agent/stubs/android/net/*.java" | ForEach-Object { $_.FullName }
& javac --release 17 -classpath $androidJar -d $stubs @stubFiles
if ($LASTEXITCODE) { throw 'javac stubs failed' }
& javac --release 17 -classpath "$androidJar;$stubs" -d $classes "$repo/native/wifi-agent/dev/ssal/net/WifiAgent.java"
if ($LASTEXITCODE) { throw 'javac WifiAgent failed' }
$classFiles = Get-ChildItem "$classes/dev/ssal/net/*.class" | ForEach-Object { $_.FullName }
& java -cp "$($tools.FullName)/lib/d8.jar" com.android.tools.r8.D8 --min-api 30 --output "$repo/out/bin/wifi-agent.jar" @classFiles
if ($LASTEXITCODE) { throw 'D8 failed' }
Add-Type -AssemblyName System.IO.Compression.FileSystem
$jar = [IO.Compression.ZipFile]::OpenRead("$repo/out/bin/wifi-agent.jar")
try { if (!$jar.GetEntry('classes.dex')) { throw 'classes.dex missing' } } finally { $jar.Dispose() }
Get-FileHash "$repo/out/bin/wifi-agent.jar" -Algorithm SHA256
