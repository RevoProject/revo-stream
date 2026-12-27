[CmdletBinding()]
param(
    [string]$ObsOut = "src-tauri/target/release",
    [string]$Root = "src-tauri/resources/revo-root"
)

$ErrorActionPreference = "Stop"
$ObsOut = (Resolve-Path $ObsOut).Path
if (Test-Path $Root) { Remove-Item $Root -Recurse -Force }

foreach ($relative in @(
    "data", "data\share\obs", "core\bin", "core\lib",
    "core\lib\obs-plugins", "core\share\obs"
)) {
    New-Item -ItemType Directory -Force (Join-Path $Root $relative) | Out-Null
}

# Not .\data of the checkout: that holds the scenes, profiles and plugins of
# whoever builds the package.

$dlls = @(Get-ChildItem $ObsOut -Filter "*.dll" -File)
if ($dlls.Count -eq 0) { throw "No OBS runtime DLLs found in $ObsOut" }
foreach ($dll in $dlls) {
    Copy-Item $dll.FullName (Join-Path $Root "core\lib\$($dll.Name)") -Force
}

$exes = @(Get-ChildItem $ObsOut -Filter "*.exe" -File | Where-Object { $_.Name -notlike "revo-ui*" })
foreach ($exe in $exes) {
    Copy-Item $exe.FullName (Join-Path $Root "core\bin\$($exe.Name)") -Force
}
if (-not (Test-Path (Join-Path $Root "core\bin\obs-ffmpeg-mux.exe"))) {
    throw "obs-ffmpeg-mux.exe is missing from the OBS output"
}

# OBS 33 keeps every plugin in a directory of its own, core\<name>, with its data
# below. The engine looks in the same place on every platform.
$pluginSource = Join-Path $ObsOut "core"
if (-not (Test-Path $pluginSource)) { throw "OBS plugin directory missing: $pluginSource" }
foreach ($plugin in Get-ChildItem $pluginSource -Directory) {
    $dll = Join-Path $plugin.FullName "$($plugin.Name).dll"
    if (-not (Test-Path $dll)) { continue }
    Copy-Item $dll (Join-Path $Root "core\lib\obs-plugins") -Force
    $pluginData = Join-Path $plugin.FullName "data"
    if (Test-Path $pluginData) {
        $target = Join-Path $Root "core\share\obs\obs-plugins\$($plugin.Name)"
        New-Item -ItemType Directory -Force $target | Out-Null
        Copy-Item (Join-Path $pluginData "*") $target -Recurse -Force
    }
}
# Chromium has to lie next to the browser plugin, which starts its helper there.
Get-ChildItem (Join-Path $pluginSource "obs-browser") -Exclude "data" |
    Copy-Item -Destination (Join-Path $Root "core\lib\obs-plugins") -Recurse -Force

$obsData = Join-Path $ObsOut "data"
if (-not (Test-Path $obsData)) { throw "OBS data directory missing: $obsData" }
Copy-Item (Join-Path $obsData "*") (Join-Path $Root "core\share\obs") -Recurse -Force

# core/share/obs is the full plugin-data copy used by bundled modules.
# data/share/obs only needs libobs effects for root validation and fallback
# effect lookup; copying all plugin data here duplicates roughly 10 MB.
$obsLibobs = Join-Path $obsData "libobs"
if (-not (Test-Path $obsLibobs)) { throw "OBS libobs shader directory missing: $obsLibobs" }
$dataLibobs = Join-Path $Root "data\share\obs\libobs"
New-Item -ItemType Directory -Force $dataLibobs | Out-Null
Copy-Item (Join-Path $obsLibobs "*") $dataLibobs -Recurse -Force

$required = @(
    (Join-Path $Root "core\lib\obs.dll"),
    (Join-Path $Root "core\lib\obs-frontend-api.dll"),
    (Join-Path $Root "core\bin\obs-ffmpeg-mux.exe"),
    (Join-Path $Root "core\lib\obs-plugins\obs-nvenc.dll"),
    (Join-Path $Root "core\lib\obs-plugins\obs-browser.dll"),
    (Join-Path $Root "core\lib\obs-plugins\obs-browser-page.exe"),
    (Join-Path $Root "core\lib\obs-plugins\libcef.dll"),
    (Join-Path $Root "core\lib\obs-plugins\locales\en-US.pak"),
    (Join-Path $Root "core\share\obs\obs-plugins\obs-browser\locale\en-US.ini"),
    (Join-Path $Root "core\share\obs\libobs\default.effect"),
    (Join-Path $Root "core\share\obs\obs-plugins\win-capture\graphics-hook64.dll"),
    (Join-Path $Root "data\share\obs\libobs\default.effect")
)
foreach ($path in $required) {
    if (-not (Test-Path $path)) { throw "Required Windows runtime path missing: $path" }
}
$pluginCount = @(Get-ChildItem (Join-Path $Root "core\lib\obs-plugins") -Filter "*.dll" -File).Count
if ($pluginCount -eq 0) { throw "No flat OBS plugin DLLs were staged" }
Write-Host "Staged Windows OBS runtime: $pluginCount plugins"
