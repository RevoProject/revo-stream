# Starts the packaged UI through launch.cmd and uses the window frame with the
# mouse: moves the window by its title bar, resizes it by its right edge and
# minimizes it. Needs a desktop session, and moves the real mouse pointer.
param(
    [string]$Root = (Split-Path -Parent (Split-Path -Parent $PSScriptRoot))
)

$ErrorActionPreference = "Stop"
Set-Location $Root

$Version = (Get-Content "crates\revo-gpui\Cargo.toml" | Select-String -Pattern '^version = "([^"]+)"' |
    Select-Object -First 1).Matches.Groups[1].Value
if (-not $Version) { throw "could not read the version" }
$Stage = (Resolve-Path "crates\revo-gpui\target\release\bundle\revo-gpui-$Version-windows-x64").Path
if (Get-Process revo-gpui, revo-engine -ErrorAction SilentlyContinue) { throw "RevoStream is already running" }

Add-Type @"
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class Frame {
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom; }
    delegate bool Visit(IntPtr window, IntPtr data);
    [DllImport("user32.dll")] static extern bool EnumWindows(Visit visit, IntPtr data);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr window, StringBuilder text, int length);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] static extern IntPtr SendMessageTimeout(IntPtr window, uint message, IntPtr w, IntPtr l, uint flags, uint timeout, out IntPtr result);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr window, IntPtr after, int x, int y, int width, int height, uint flags);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr window);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(long point);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr window);
    [DllImport("user32.dll")] public static extern bool IsWindowEnabled(IntPtr window);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern int GetWindowLong(IntPtr window, int index);
    [DllImport("user32.dll")] static extern void mouse_event(uint flags, int x, int y, uint data, UIntPtr extra);

    public static IntPtr Find(uint process, string title) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((window, data) => {
            uint owner; GetWindowThreadProcessId(window, out owner);
            var text = new StringBuilder(200); GetWindowText(window, text, 200);
            if (owner == process && IsWindowVisible(window) && text.ToString() == title) { found = window; return false; }
            return true;
        }, IntPtr.Zero);
        return found;
    }
    // Code of the part of the window at this point, -100 when it does not answer.
    public static int HitTest(IntPtr window, int x, int y) {
        IntPtr result;
        IntPtr point = (IntPtr)((y << 16) | (x & 0xFFFF));
        return SendMessageTimeout(window, 0x84, IntPtr.Zero, point, 2, 5000, out result) == IntPtr.Zero ? -100 : (int)result;
    }
    public static void Button(bool down) { mouse_event(down ? 2u : 4u, 0, 0, 0, UIntPtr.Zero); }
}
"@
[void][Frame]::SetProcessDPIAware()

function Get-Rect { $rect = New-Object Frame+Rect; [void][Frame]::GetWindowRect($window, [ref]$rect); $rect }
function Format-Rect($r) { "$($r.Left),$($r.Top) $($r.Right - $r.Left)x$($r.Bottom - $r.Top)" }

# The pointer moves in steps, as a hand would do it.
function Invoke-Drag([int]$X, [int]$Y, [int]$DX, [int]$DY) {
    [void][Frame]::SetCursorPos($X, $Y); Start-Sleep -Milliseconds 300
    [Frame]::Button($true); Start-Sleep -Milliseconds 300
    foreach ($step in 1..10) {
        [void][Frame]::SetCursorPos($X + $DX * $step / 10, $Y + $DY * $step / 10)
        Start-Sleep -Milliseconds 40
    }
    [Frame]::Button($false); Start-Sleep -Milliseconds 700
}

$env:REVO_DATA_DIR = Join-Path $env:TEMP "revo-frame-$PID"
$failures = @()
try {
    & (Join-Path $Stage "launch.cmd")
    $window = [IntPtr]::Zero
    $deadline = (Get-Date).AddSeconds(30)
    while ($window -eq [IntPtr]::Zero -and (Get-Date) -lt $deadline) {
        Start-Sleep -Milliseconds 300
        foreach ($ui in @(Get-Process revo-gpui -ErrorAction SilentlyContinue)) {
            $window = [Frame]::Find($ui.Id, "RevoStream")
        }
    }
    if ($window -eq [IntPtr]::Zero) { throw "the RevoStream window did not open" }
    # The engine is up by then and sends previews.
    Start-Sleep -Seconds 8

    # The runner's screen can be narrower than the window: keep the right part,
    # with the buttons, on it.
    $rect = Get-Rect
    $width = $rect.Right - $rect.Left
    [void][Frame]::SetWindowPos($window, [IntPtr]::Zero, 850 - $width, 60, 0, 0, 5)
    [void][Frame]::SetForegroundWindow($window)
    Start-Sleep -Milliseconds 700
    $rect = Get-Rect
    $titleX = 500; $titleY = $rect.Top + 16
    $edgeX = $rect.Right - 4; $edgeY = $rect.Top + 300
    Write-Host "window $(Format-Rect $rect), style 0x$('{0:X8}' -f [Frame]::GetWindowLong($window, -16)), enabled $([Frame]::IsWindowEnabled($window)), in front $([Frame]::GetForegroundWindow() -eq $window)"
    foreach ($spot in @(@("title bar", $titleX, $titleY), @("right edge", $edgeX, $edgeY))) {
        $top = [Frame]::WindowFromPoint(([long]$spot[2] -shl 32) -bor $spot[1])
        Write-Host "$($spot[0]): hit test $([Frame]::HitTest($window, $spot[1], $spot[2])) (2 title, 11 right edge), topmost there $($top -eq $window)"
    }

    Invoke-Drag $titleX $titleY 60 40
    $moved = Get-Rect
    Write-Host "after dragging the title bar: $(Format-Rect $moved)"
    if ($moved.Left -le $rect.Left -or $moved.Top -le $rect.Top) { $failures += "the title bar does not move the window" }

    Invoke-Drag ($moved.Right - 4) ($moved.Top + 300) 60 0
    $resized = Get-Rect
    Write-Host "after dragging the right edge: $(Format-Rect $resized)"
    if ($resized.Right -le $moved.Right) { $failures += "the right edge does not resize the window" }

    # Windows says itself where the button is.
    $button = $null
    for ($x = $resized.Right - 10; $x -gt $resized.Right - 260 -and -not $button; $x -= 6) {
        if ([Frame]::HitTest($window, $x, $resized.Top + 16) -eq 8) { $button = $x - 12 }
    }
    if ($button) {
        Invoke-Drag $button ($resized.Top + 16) 0 0
        if (-not [Frame]::IsIconic($window)) { $failures += "the minimize button does nothing" }
    } else {
        $failures += "the window has no minimize button"
    }
} finally {
    Get-Process revo-gpui, revo-engine -ErrorAction SilentlyContinue | Stop-Process -Force
}
if ($failures) { throw ($failures -join "; ") }

Write-Host "Window frame test passed"
