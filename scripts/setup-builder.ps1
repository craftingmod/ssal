param([switch]$Start)

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$name = 'ssal-builder'
$image = 'ghcr.io/craftingmod/ssal-builder:v0.1.0'
$details = $null

$containers = & wslc container list --all --format json
if ($LASTEXITCODE -ne 0) {
    throw "wslc container list failed (exit $LASTEXITCODE)."
}

foreach ($line in $containers) {
    if ($line -and ($line | ConvertFrom-Json).Names -eq $name) {
        $container = & wslc container inspect --format json $name
        if ($LASTEXITCODE -ne 0) {
            throw "wslc container inspect failed (exit $LASTEXITCODE)."
        }
        $details = @($container | ConvertFrom-Json)[0]
        $mount = $details.Mounts | Where-Object { $_.Destination -eq '/src' -and $_.Type -eq 'bind' -and $_.ReadWrite }
        if ($details.Config.Image -ne $image -or $mount.Source -ine $root) {
            throw "$name must use $image and mount $root at /src with write access."
        }
        break
    }
}

if (-not $details) {
    & wslc create --pull missing --name $name --mount "type=bind,source=$root,target=/src" -w /src $image sleep infinity
    if ($LASTEXITCODE -ne 0) {
        throw "wslc create failed (exit $LASTEXITCODE)."
    }
}

if ($Start -and $details.State.Status -ne 'running') {
    & wslc container start $name
    if ($LASTEXITCODE -ne 0) {
        throw "wslc container start failed (exit $LASTEXITCODE)."
    }
}
