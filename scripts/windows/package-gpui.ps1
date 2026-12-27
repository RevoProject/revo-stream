# Packages the native GPUI application for Windows x64: portable ZIP, NSIS
# installer (.exe) and WiX MSI. The staged tree is built once and shared by all
# three artifacts, so what the ZIP contains is exactly what the installers ship.
#
# Inputs (release build, plus the runtime staged by prepare-runtime.ps1):
#   crates/revo-gpui/target/release/revo-gpui.exe
#   crates/revo-backend/target/release/revo-engine.exe
#   src-tauri/resources/revo-root
#
# Outputs (crates/revo-gpui/target/release/bundle):
#   revo-gpui-<version>-windows-x64.zip
#   revo-gpui-<version>-windows-x64.exe   (NSIS)
#   revo-gpui-<version>-windows-x64.msi   (WiX)
param(
    [string]$Root = (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)),
    [switch]$SkipMsi
)

$ErrorActionPreference = "Stop"
Set-Location $Root

$UiBin = "crates\revo-gpui\target\release\revo-gpui.exe"
$EngineBin = "crates\revo-backend\target\release\revo-engine.exe"
$RuntimeRoot = "src-tauri\resources\revo-root"
$BundleDir = "crates\revo-gpui\target\release\bundle"

if (-not (Test-Path $UiBin)) { throw "missing $UiBin" }
if (-not (Test-Path $EngineBin)) { throw "missing $EngineBin" }
if (-not (Test-Path "$RuntimeRoot\core\lib\obs-plugins")) { throw "missing staged runtime: $RuntimeRoot" }

$Version = (Get-Content "crates\revo-gpui\Cargo.toml" | Select-String -Pattern '^version = "([^"]+)"' |
    Select-Object -First 1).Matches.Groups[1].Value
if (-not $Version) { throw "could not read the version from crates/revo-gpui/Cargo.toml" }

# WiX requires exactly four numeric version components.
# Convert Cargo SemVer to a Windows Installer version.
if ($Version -match '^(\d+)\.(\d+)\.(\d+)(?:-pre(\d+))?(?:\+.*)?$') {
    $WixVersion = "$($Matches[1]).$($Matches[2]).$($Matches[3]).$(if ($Matches[4]) { $Matches[4] } else { 0 })"
} else {
    throw "Unsupported version for WiX: $Version"
}

$Stage = Join-Path $BundleDir "revo-gpui-$Version-windows-x64"
$Prefix = "revo-gpui-$Version-windows-x64"
New-Item -ItemType Directory -Force -Path $BundleDir | Out-Null
if (Test-Path $Stage) { Remove-Item -Recurse -Force $Stage }
New-Item -ItemType Directory -Force -Path $Stage | Out-Null
# makensis resolves script-relative paths against the .nsi file's own directory
# (the bundle), not the repository, so everything embedded below must be
# absolute before the NSIS/WiX sources are generated.
$BundleDir = (Resolve-Path $BundleDir).Path
$Stage = (Resolve-Path $Stage).Path

Write-Host "=== Staging application tree ($Version) ==="
Copy-Item $UiBin (Join-Path $Stage "revo-gpui.exe")
Copy-Item $EngineBin (Join-Path $Stage "revo-engine.exe")
Copy-Item $RuntimeRoot (Join-Path $Stage "revo-root") -Recurse
# OBS starts it from the directory of the engine, for replays and some
# recordings. The engine cannot put it there itself below Program Files.
Copy-Item "$RuntimeRoot\core\bin\obs-ffmpeg-mux.exe" $Stage
# The C++ runtime both programs and OBS need. Windows does not come with it, and
# libobs-d3d11.dll then fails to load like a file that is missing.
$VsWhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
if (-not (Test-Path $VsWhere)) { throw "vswhere.exe not found; the C++ runtime cannot be located" }
$VisualStudio = & $VsWhere -latest -products * -property installationPath
$Crt = Get-ChildItem "$VisualStudio\VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT" -Directory |
    Sort-Object { [version]$_.Parent.Parent.Name } | Select-Object -Last 1
if (-not $Crt) { throw "no redistributable C++ runtime in $VisualStudio" }
Copy-Item (Join-Path $Crt.FullName "*.dll") $Stage
Write-Host "    C++ runtime: $($Crt.FullName)"
if (Test-Path "crates\revo-gpui\assets\app-icon\icon.ico") {
    Copy-Item "crates\revo-gpui\assets\app-icon\icon.ico" (Join-Path $Stage "revo-gpui.ico")
}
@"
RevoStream (native GPUI build) $Version

revo-gpui.exe    UI process (GPUI renderer, no libobs in this process; mock backend by default)
revo-engine.exe  libobs runtime, spawned automatically by the UI
revo-root\       OBS runtime: core\lib, core\bin, core\share, data
launch.cmd       REQUIRED entry point. It puts revo-root\core\lib on PATH so the
                 engine's import of obs.dll resolves, exports REVO_ROOT and
                 REVO_ENGINE_BIN, and starts the UI with the --obs flag.

IMPORTANT
  revo-gpui.exe started on its own runs the built-in MOCK backend (demo scenes,
  no OBS, no revo-engine process). The real libobs engine is only used when the
  UI is started with --obs. launch.cmd already passes it.

  Environment variables (set by launch.cmd, can be overridden):
    REVO_ROOT        relocate the runtime (default: <app>\revo-root)
    REVO_ENGINE_BIN  path to revo-engine.exe
                     (default: <app>\revo-engine.exe)
    REVO_ENGINE_SOCK attach to an already running engine instead of spawning it
                     (endpoint string, e.g. tcp:127.0.0.1:5599)
    REVO_ENGINE_TOKEN shared secret (32+ characters) for that engine
    REVO_DATA_DIR    per-user settings and logs
                     (default: %LOCALAPPDATA%\com.revoproject.stream)

  Logs:      %REVO_DATA_DIR%\logs\<year>\*.log
             No logs directory means the engine never started.
  Diagnose:  press F10 in the main window to open the built-in Debug Console.
"@ | Set-Content -Encoding utf8 (Join-Path $Stage "README.txt")

# Windows has no LD_LIBRARY_PATH: an exe's DLL imports are resolved by the OS
# loader before main() runs, and revo-engine.exe imports obs.dll from the staged
# revo-root. The launcher is therefore part of the portable layout, mirroring
# scripts/linux/package-gpui.sh's launch.sh, and the UI's engine spawn inherits
# this PATH (std::process::Command passes the environment through).
@'
@echo off
setlocal
set "APPDIR=%~dp0"
set "REVO_ROOT=%APPDIR%revo-root"
if not defined REVO_ENGINE_BIN set "REVO_ENGINE_BIN=%APPDIR%revo-engine.exe"
if not defined REVO_DATA_DIR set "REVO_DATA_DIR=%LOCALAPPDATA%\com.revoproject.stream"
set "PATH=%APPDIR%revo-root\core\lib;%PATH%"
if not exist "%REVO_ENGINE_BIN%" echo [revo] WARNING: engine binary not found: "%REVO_ENGINE_BIN%" - OBS runtime will not start.
rem --obs is required: without it the UI runs the built-in mock backend and never spawns revo-engine.
start "" "%APPDIR%revo-gpui.exe" --obs %*
'@ | Set-Content -Encoding ascii (Join-Path $Stage "launch.cmd")

Write-Host "=== Portable ZIP ==="
$Zip = Join-Path $BundleDir "$Prefix.zip"
if (Test-Path $Zip) { Remove-Item -Force $Zip }
Compress-Archive -Path $Stage -DestinationPath $Zip -CompressionLevel Optimal
if (-not (Test-Path $Zip)) { throw "portable ZIP was not produced" }
Write-Host "    $Zip"

function Find-Tool([string[]]$names, [string]$hint) {
    foreach ($name in $names) {
        $command = Get-Command $name -ErrorAction SilentlyContinue
        if ($command) { return $command.Source }
    }
    foreach ($candidate in @(
        "$env:ProgramFiles\NSIS\makensis.exe",
        "$env:ProgramFiles (x86)\NSIS\makensis.exe",
        "$env:LOCALAPPDATA\chocolatey\lib\nsis\tools\makensis.exe",
        "$env:ProgramFiles\WiX Toolset v3.11\bin\candle.exe",
        "$env:ProgramFiles\WiX Toolset v3.14\bin\candle.exe",
        "${env:ProgramFiles(x86)}\WiX Toolset v3.14\bin\candle.exe",
        "${env:ProgramFiles(x86)}\WiX Toolset v3.11\bin\candle.exe"
    )) {
        if (Test-Path $candidate) { return $candidate }
    }
    Write-Warning "tool not found ($($names -join ', ')): $hint"
    return $null
}

Write-Host "=== NSIS installer ==="
$MakeNsis = Find-Tool @("makensis", "makensis.exe") "install NSIS (choco install nsis)"
if ($MakeNsis) {
    $Nsi = Join-Path $BundleDir "revo-gpui.nsi"
    $IconLine = if (Test-Path (Join-Path $Stage "revo-gpui.ico")) { "!define MUI_ICON `"$(Join-Path $Stage 'revo-gpui.ico')`"" } else { "" }
    @"
!include "MUI2.nsh"
!define PRODUCT_NAME "RevoStream"
!define PRODUCT_VERSION "$Version"
Name "`${PRODUCT_NAME} `${PRODUCT_VERSION}"
OutFile "`${OUTFILE}"
Unicode true
InstallDir "`$LOCALAPPDATA`\Programs\RevoStream"
RequestExecutionLevel user
$IconLine
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Section "RevoStream"
    SetShellVarContext current
    SetOutPath "`$INSTDIR"
    File /r "$Stage\*"
    CreateShortCut "`$SMPROGRAMS\RevoStream.lnk" "`$INSTDIR\launch.cmd" "" "`$INSTDIR\revo-gpui.exe" 0
    CreateShortCut "`$DESKTOP\RevoStream.lnk" "`$INSTDIR\launch.cmd" "" "`$INSTDIR\revo-gpui.exe" 0
    WriteUninstaller "`$INSTDIR\uninstall.exe"
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RevoStream" "DisplayName" "RevoStream"
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RevoStream" "DisplayVersion" "`${PRODUCT_VERSION}"
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RevoStream" "UninstallString" "`$INSTDIR\uninstall.exe"
    ; Templates and themes open in RevoStream.
    WriteRegStr HKCU "Software\Classes\.revotemplate" "" "RevoStream.Template"
    WriteRegStr HKCU "Software\Classes\RevoStream.Template" "" "RevoStream template"
    WriteRegStr HKCU "Software\Classes\RevoStream.Template\shell\open\command" "" '"`$INSTDIR\launch.cmd" "%1"'
    WriteRegStr HKCU "Software\Classes\.revotheme" "" "RevoStream.Theme"
    WriteRegStr HKCU "Software\Classes\RevoStream.Theme" "" "RevoStream theme"
    WriteRegStr HKCU "Software\Classes\RevoStream.Theme\shell\open\command" "" '"`$INSTDIR\launch.cmd" "%1"'
SectionEnd

Section "Uninstall"
    SetShellVarContext current
    RMDir /r "`$INSTDIR"
    Delete "`$SMPROGRAMS\RevoStream.lnk"
    Delete "`$DESKTOP\RevoStream.lnk"
    DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RevoStream"
    DeleteRegKey HKCU "Software\Classes\RevoStream.Template"
    DeleteRegKey HKCU "Software\Classes\RevoStream.Theme"
    DeleteRegKey HKCU "Software\Classes\.revotemplate"
    DeleteRegKey HKCU "Software\Classes\.revotheme"
SectionEnd
"@ | Set-Content -Encoding utf8 $Nsi
    $NsisOut = Join-Path $BundleDir "$Prefix.exe"
    if (Test-Path $NsisOut) { Remove-Item -Force $NsisOut }
    & $MakeNsis "-DOUTFILE=$NsisOut" $Nsi
    if ($LASTEXITCODE -ne 0) { throw "makensis failed with $LASTEXITCODE" }
    if (-not (Test-Path $NsisOut)) { throw "NSIS installer was not produced" }
    Write-Host "    $NsisOut"
}

Write-Host "=== WiX MSI ==="
$Candle = Find-Tool @("candle.exe") "install WiX Toolset v3 (choco install wixtoolset)"
if ($Candle -and -not $SkipMsi) {
    $WixBin = Split-Path -Parent $Candle
    $Light = Join-Path $WixBin "light.exe"
    $Heat = Join-Path $WixBin "heat.exe"
    if (-not (Test-Path $Light) -or -not (Test-Path $Heat)) { throw "WiX toolset is incomplete next to candle.exe: $WixBin" }

    $Fragment = Join-Path $BundleDir "payload.wxs"
    & $Heat dir $Stage -sfrag -srd -scom -sreg -gg -cg Payload -dr INSTALLFOLDER -var var.PayloadSource -out $Fragment
    if ($LASTEXITCODE -ne 0) { throw "heat harvest failed with $LASTEXITCODE" }

    # The MSI is per-machine (ProgramFiles64Folder): heat harvests the runtime
    # as hundreds of file-KeyPath components, and Windows Installer ICE38 rejects
    # file KeyPaths installed under the user profile (LocalAppDataFolder). A
    # per-machine target sidesteps that class of errors and is the normal scope
    # for an MSI; per-user NSIS stays as the no-elevation option.
    $Product = Join-Path $BundleDir "product.wxs"
    $AppIcon = (Resolve-Path "crates\revo-gpui\assets\app-icon\icon.ico").Path
    @"
<Wix xmlns="http://schemas.microsoft.com/wix/2006/wi">
  <Product Id="*" Name="RevoStream" Language="1033" Version="$WixVersion"
           Manufacturer="RevoProject" UpgradeCode="6f0b4a1c-9f4d-4b17-9d3e-7c1c5a90b1aa">
    <Package InstallerVersion="200" Compressed="yes" InstallScope="perMachine" Platform="x64"/>
    <!-- Builds of one version differ only in their build date, which Windows
         Installer does not see. Without AllowSameVersionUpgrades they install
         side by side, and removing one deletes the files of the other. -->
    <MajorUpgrade AllowSameVersionUpgrades="yes"
                  DowngradeErrorMessage="A newer version of RevoStream is already installed."/>
    <MediaTemplate EmbedCab="yes" CompressionLevel="high"/>
    <Icon Id="RevoStream.ico" SourceFile="$AppIcon"/>
    <Property Id="ARPPRODUCTICON" Value="RevoStream.ico"/>
    <Directory Id="TARGETDIR" Name="SourceDir">
      <Directory Id="ProgramFiles64Folder">
        <Directory Id="INSTALLFOLDER" Name="RevoStream"/>
      </Directory>
      <!-- A per-machine install puts these in the Start Menu and on the desktop
           of all users. ICE38 and ICE43 require a registry value under HKCU as
           the KeyPath, so the shortcuts are components of their own, apart from
           the files. They start launch.cmd: revo-gpui.exe alone runs mock data. -->
      <Directory Id="ProgramMenuFolder">
        <Component Id="StartMenuShortcut" Guid="c10fe6ec-df6a-4e13-9ca9-8a5a5d6f3b41">
          <Shortcut Id="StartMenuShortcut" Name="RevoStream" Target="[INSTALLFOLDER]launch.cmd"
                    WorkingDirectory="INSTALLFOLDER" Icon="RevoStream.ico" IconIndex="0"/>
          <RegistryValue Root="HKCU" Key="Software\RevoProject\RevoStream" Name="StartMenuShortcut"
                         Type="integer" Value="1" KeyPath="yes"/>
        </Component>
      </Directory>
      <Directory Id="DesktopFolder">
        <Component Id="DesktopShortcut" Guid="2f0d6c0e-5a0b-4c86-b0c7-64e5d1a7f9d2">
          <Shortcut Id="DesktopShortcut" Name="RevoStream" Target="[INSTALLFOLDER]launch.cmd"
                    WorkingDirectory="INSTALLFOLDER" Icon="RevoStream.ico" IconIndex="0"/>
          <RegistryValue Root="HKCU" Key="Software\RevoProject\RevoStream" Name="DesktopShortcut"
                         Type="integer" Value="1" KeyPath="yes"/>
        </Component>
      </Directory>
    </Directory>
    <Feature Id="MainFeature" Title="RevoStream" Level="1">
      <ComponentGroupRef Id="Payload"/>
      <ComponentRef Id="StartMenuShortcut"/>
      <ComponentRef Id="DesktopShortcut"/>
    </Feature>
  </Product>
</Wix>
"@ | Set-Content -Encoding utf8 $Product

    $ObjectDir = Join-Path $BundleDir "wix-objects"
    New-Item -ItemType Directory -Force -Path $ObjectDir | Out-Null
    $Msi = Join-Path $BundleDir "$Prefix.msi"
    if (Test-Path $Msi) { Remove-Item -Force $Msi }
    # Several source files (product + fragment) cannot share one -out file, and a
    # trailing-backslash directory for -out is unreliable through PowerShell's
    # native-argument quoting. Compile into the object directory instead (WiX's
    # documented fallback: no -out writes .wixobj files to the current directory).
    Push-Location $ObjectDir
    try {
        & $Candle -nologo -arch x64 "-dPayloadSource=$Stage" $Product $Fragment
    } finally {
        Pop-Location
    }
    if ($LASTEXITCODE -ne 0) { throw "candle failed with $LASTEXITCODE" }
    & $Light -nologo -ext WixUIExtension -out $Msi (Get-ChildItem $ObjectDir -Filter *.wixobj | ForEach-Object FullName)
    if ($LASTEXITCODE -ne 0) { throw "light failed with $LASTEXITCODE" }
    if (-not (Test-Path $Msi)) { throw "MSI was not produced" }
    Write-Host "    $Msi"
}

Write-Host "=== Done ==="
Get-ChildItem $BundleDir -File | Where-Object Name -like "revo-gpui-$Version-*" |
    ForEach-Object { Write-Host ("  {0,-46} {1,10:N0} bytes" -f $_.Name, $_.Length) }
