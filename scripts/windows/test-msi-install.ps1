# Installs the MSI, checks the Start Menu and desktop shortcuts it creates, and
# removes it again. Needs an elevated shell and a machine without RevoStream
# from an MSI, such as a CI runner.
param(
    [string]$Root = (Split-Path -Parent (Split-Path -Parent $PSScriptRoot))
)

$ErrorActionPreference = "Stop"
Set-Location $Root

$Version = (Get-Content "crates\revo-gpui\Cargo.toml" | Select-String -Pattern '^version = "([^"]+)"' |
    Select-Object -First 1).Matches.Groups[1].Value
if (-not $Version) { throw "could not read the version" }
$Msi = (Resolve-Path "crates\revo-gpui\target\release\bundle\revo-gpui-$Version-windows-x64.msi").Path

$InstallDir = Join-Path $env:ProgramFiles "RevoStream"
if (Test-Path $InstallDir) { throw "RevoStream is already installed in $InstallDir" }
$Shortcuts = @(
    (Join-Path ([Environment]::GetFolderPath("CommonPrograms")) "RevoStream.lnk"),
    (Join-Path ([Environment]::GetFolderPath("CommonDesktopDirectory")) "RevoStream.lnk")
)

function Invoke-Msi([string]$Action) {
    $log = Join-Path $env:TEMP "revo-msi-$PID.log"
    $process = Start-Process msiexec.exe -Wait -PassThru `
        -ArgumentList "$Action `"$Msi`" /qn /norestart /l*v `"$log`""
    if ($process.ExitCode -notin @(0, 3010)) {
        Get-Content $log -Tail 60 | Write-Host
        throw "msiexec $Action failed with $($process.ExitCode)"
    }
}

Write-Host "=== Installing the MSI ==="
Invoke-Msi "/i"
try {
    $shell = New-Object -ComObject WScript.Shell
    $launcher = Join-Path $InstallDir "launch.cmd"
    if (-not (Test-Path $launcher)) { throw "the MSI did not install $launcher" }
    foreach ($path in $Shortcuts) {
        if (-not (Test-Path $path)) { throw "missing shortcut: $path" }
        $shortcut = $shell.CreateShortcut($path)
        if ($shortcut.TargetPath -ne $launcher) { throw "$path starts '$($shortcut.TargetPath)', not $launcher" }
        $icon = [Environment]::ExpandEnvironmentVariables(($shortcut.IconLocation -replace ',-?\d+$', ''))
        if (-not $icon -or -not (Test-Path $icon)) { throw "$path has no icon: '$($shortcut.IconLocation)'" }
        Write-Host "  ok: $path"
    }
} finally {
    Write-Host "=== Removing the MSI ==="
    Invoke-Msi "/x"
}
foreach ($path in $Shortcuts) {
    if (Test-Path $path) { throw "uninstalling left $path behind" }
}

Write-Host "MSI install test passed"
