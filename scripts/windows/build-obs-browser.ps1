# Builds the browser of OBS, patched to run without Qt, and puts it with its
# Chromium into the OBS output as core\obs-browser. cargo-obs-build leaves the
# original out, and that one would crash an engine without a Qt application.
#
# Chromium and the other dependencies are fetched by the build files of OBS,
# which check their hashes.
[CmdletBinding()]
param(
    [string]$ObsOut = "src-tauri/target/release",
    # Holds the finished plugin; a workflow may have restored it from its cache.
    [string]$Built = (Join-Path $env:RUNNER_TEMP "obs-browser")
)

$ErrorActionPreference = "Stop"
if (-not $env:OBS_VERSION -or -not $env:OBS_COMMIT) { throw "OBS_VERSION and OBS_COMMIT are required" }
$ObsOut = (Resolve-Path $ObsOut).Path
$Patch = (Resolve-Path "scripts/obs/patch-obs-browser.py").Path

function Invoke-Checked([string]$Program, [string[]]$Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Program failed with $LASTEXITCODE" }
}

if (Test-Path (Join-Path $Built "obs-browser.dll")) {
    Write-Host "Using the browser in $Built"
} else {
    $Source = Join-Path $env:RUNNER_TEMP "obs-src"
    $Build = Join-Path $Source "build_x64"
    Invoke-Checked git @("clone", "--quiet", "--depth", "1", "--branch", $env:OBS_VERSION,
        "--recurse-submodules", "--shallow-submodules",
        "https://github.com/obsproject/obs-studio.git", $Source)
    # The tag must still be the commit we reviewed: tags can be moved.
    $Head = (& git -C $Source rev-parse HEAD)
    if ($Head -ne $env:OBS_COMMIT) { throw "OBS $env:OBS_VERSION is $Head, expected $env:OBS_COMMIT" }
    Invoke-Checked python @($Patch, (Join-Path $Source "plugins/obs-browser"))

    Invoke-Checked cmake @("-S", $Source, "-B", $Build, "-G", "Visual Studio 17 2022", "-A", "x64",
        "-DCMAKE_COMPILE_WARNING_AS_ERROR=OFF",
        "-DENABLE_BROWSER=ON", "-DENABLE_BROWSER_PANELS=OFF",
        "-DENABLE_FRONTEND=OFF", "-DENABLE_SCRIPTING=OFF", "-DENABLE_WEBSOCKET=OFF",
        "-DENABLE_AJA=OFF", "-DENABLE_DECKLINK=OFF", "-DENABLE_VLC=OFF", "-DENABLE_VST=OFF",
        "-DENABLE_WEBRTC=OFF")
    Invoke-Checked cmake @("--build", $Build, "--config", "Release", "--parallel",
        "--target", "obs-browser", "obs-browser-helper")

    $Result = Join-Path $Build "rundir/Release/core/obs-browser"
    if (-not (Test-Path $Result)) { throw "The build left no $Result" }
    New-Item -ItemType Directory -Force $Built | Out-Null
    Copy-Item (Join-Path $Result "*") $Built -Recurse -Force
    Get-ChildItem $Built -Filter "*.pdb" -File | Remove-Item
    # The plugin is linked to it and does not load without it.
    Copy-Item (Join-Path $Build "frontend/api/Release/obs-frontend-api.dll") $Built
    $Cef = @(Get-ChildItem (Join-Path $Source ".deps") -Directory -Filter "cef_binary_*")[0].FullName
    Copy-Item (Join-Path $Cef "LICENSE.txt") (Join-Path $Built "CEF-LICENSE.txt")
    Copy-Item (Join-Path $Cef "CREDITS.html") (Join-Path $Built "CEF-CREDITS.html")
    # Several gigabytes that the rest of the job needs.
    Remove-Item $Source -Recurse -Force
}

foreach ($file in @("obs-browser.dll", "obs-frontend-api.dll", "obs-browser-page.exe", "libcef.dll", "chrome_elf.dll",
        "libEGL.dll", "libGLESv2.dll", "icudtl.dat", "resources.pak", "v8_context_snapshot.bin",
        "locales/en-US.pak", "data/locale/en-US.ini", "data/error.html")) {
    if (-not (Test-Path (Join-Path $Built $file))) { throw "The browser lacks $file" }
}
$Target = Join-Path $ObsOut "core/obs-browser"
if (Test-Path $Target) { Remove-Item $Target -Recurse -Force }
New-Item -ItemType Directory -Force $Target | Out-Null
Copy-Item (Join-Path $Built "*") $Target -Recurse -Force
# A library like obs.dll, not a plugin, so it belongs beside that one.
Move-Item (Join-Path $Target "obs-frontend-api.dll") $ObsOut -Force
Write-Host "Added the browser of OBS to $Target"
