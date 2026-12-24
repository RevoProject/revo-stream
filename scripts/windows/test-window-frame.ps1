# Starts the packaged UI through launch.cmd and uses the window frame with the
# mouse: moves the window by its title bar, resizes it by its right edge,
# minimizes and maximizes it. Needs a desktop session, and moves the real mouse pointer.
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
    [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr window);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr window, int how);
    [DllImport("user32.dll")] public static extern int GetSystemMetrics(int which);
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
    [StructLayout(LayoutKind.Sequential)] struct Info { public int Size, Flags; public IntPtr Active, Focus, Capture, Menu, Move, Caret; public Rect CaretRect; }
    [DllImport("user32.dll")] static extern bool GetGUIThreadInfo(uint thread, ref Info info);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr window, uint message, IntPtr w, IntPtr l);
    // What the thread of the window is busy with: 2 moving or sizing, 4 in a menu.
    public static string State(IntPtr window) {
        uint owner; var info = new Info(); info.Size = Marshal.SizeOf(info);
        GetGUIThreadInfo(GetWindowThreadProcessId(window, out owner), ref info);
        return "flags " + info.Flags + ", active " + (info.Active == window) + ", captured " + (info.Capture == window) + ", iconic " + IsIconic(window);
    }
    // What Windows reports about windows: 3 in front, 8 and 9 mouse captured and
    // released, 16 and 17 menu, 22 and 23 minimized and restored.
    delegate void Report(IntPtr hook, uint what, IntPtr window, int item, int child, uint thread, uint time);
    [DllImport("user32.dll")] static extern IntPtr SetWinEventHook(uint first, uint last, IntPtr module, Report report, uint process, uint thread, uint flags);
    [StructLayout(LayoutKind.Sequential)] struct Message { public IntPtr Window; public uint Id; public IntPtr W, L; public uint Time; public int X, Y; public int Private; }
    [DllImport("user32.dll")] static extern int GetMessage(out Message message, IntPtr window, uint first, uint last);
    static readonly StringBuilder seen = new StringBuilder();
    static Report keep;
    public static void Watch() {
        var thread = new System.Threading.Thread(() => {
            keep = (hook, what, window, item, child, source, time) => {
                lock (seen) seen.Append(" " + what + "@" + time % 100000 + ":" + window.ToString("X"));
            };
            SetWinEventHook(3, 23, IntPtr.Zero, keep, 0, 0, 0);
            Message message; while (GetMessage(out message, IntPtr.Zero, 0, 0) > 0) { }
        });
        thread.IsBackground = true; thread.Start();
    }
    public static string Seen() { lock (seen) { var text = seen.ToString(); seen.Clear(); return text; } }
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

# Windows says itself where a button is: 8 is minimize, 9 is maximize.
function Test-Button([int]$Code, [string]$Name, [scriptblock]$Done) {
    $rect = Get-Rect
    $spots = @(for ($x = $rect.Right - 10; $x -gt $rect.Right - 260; $x -= 4) {
        if ([Frame]::HitTest($window, $x, $rect.Top + 16) -eq $Code) { $x }
    })
    if (-not $spots) { $script:failures += "the window has no $Name button"; return }
    $x = $spots[[int][Math]::Floor($spots.Count / 2)]
    $y = $rect.Top + 16
    Write-Host "$Name, before: window $($window.ToString('X')), $([Frame]::State($window)), in front $([Frame]::GetForegroundWindow() -eq $window)"
    [void][Frame]::Seen()
    [void][Frame]::SetCursorPos($x, $y); Start-Sleep -Milliseconds 300
    [Frame]::Button($true); Start-Sleep -Milliseconds 150
    Write-Host "$Name, pressed: $([Frame]::State($window)), hit test $([Frame]::HitTest($window, $x, $y))"
    [Frame]::Button($false)
    foreach ($wait in 20, 100, 300) {
        Start-Sleep -Milliseconds $wait
        Write-Host "$Name, released: $([Frame]::State($window))"
    }
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while (-not (& $Done) -and $clock.ElapsedMilliseconds -lt 5000) { Start-Sleep -Milliseconds 50 }
    $worked = [bool](& $Done)
    Write-Host "$Name button at $x of $($rect.Left)-$($rect.Right): worked $worked, $($clock.ElapsedMilliseconds) ms late"
    Write-Host "$Name, events:$([Frame]::Seen())"
    if (-not $worked) { $script:failures += "the $Name button does nothing" }
    [void][Frame]::ShowWindow($window, 9)
    Start-Sleep -Milliseconds 1000
}

# The window is at least 1080 wide; runners start with a smaller screen.
if (Get-Command Set-DisplayResolution -ErrorAction SilentlyContinue) {
    Set-DisplayResolution -Width 1920 -Height 1080 -Force
    Start-Sleep -Seconds 2
}
Write-Host "screen $([Frame]::GetSystemMetrics(0))x$([Frame]::GetSystemMetrics(1))"

$failures = @()
[Frame]::Watch()

# Another program first: what fails there says nothing about RevoStream.
$other = Start-Process notepad -PassThru
Start-Sleep -Seconds 3
$other.Refresh(); $window = $other.MainWindowHandle
[void][Frame]::SetForegroundWindow($window); Start-Sleep -Milliseconds 500
Test-Button 8 "minimize (Notepad)" { [Frame]::IsIconic($window) }
Test-Button 9 "maximize (Notepad)" { [Frame]::IsZoomed($window) }
Stop-Process -Id $other.Id
# Runners do not minimize any window with the mouse.
$minimizes = -not ($failures -match "minimize")
if ($failures) { Write-Host "without RevoStream: $($failures -join '; ')" }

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

    [void][Frame]::SetWindowPos($window, [IntPtr]::Zero, 100, 60, 0, 0, 5)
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

    if ($minimizes) { Test-Button 8 "minimize" { [Frame]::IsIconic($window) } }
    [void][Frame]::PostMessage($window, 0x112, [IntPtr]0xF020, [IntPtr]::Zero); Start-Sleep -Milliseconds 700
    Write-Host "minimize command: $([Frame]::State($window))"
    if (-not [Frame]::IsIconic($window)) { $failures += "the window cannot be minimized" }
    [void][Frame]::ShowWindow($window, 9); Start-Sleep -Milliseconds 1000

    Invoke-Drag $titleX $titleY 60 40
    $moved = Get-Rect
    Write-Host "after dragging the title bar: $(Format-Rect $moved)"
    if ($moved.Left -le $rect.Left -or $moved.Top -le $rect.Top) { $failures += "the title bar does not move the window" }

    Invoke-Drag ($moved.Right - 4) ($moved.Top + 300) 60 0
    $resized = Get-Rect
    Write-Host "after dragging the right edge: $(Format-Rect $resized)"
    if ($resized.Right -le $moved.Right) { $failures += "the right edge does not resize the window" }

    if ($minimizes) { Test-Button 8 "minimize" { [Frame]::IsIconic($window) } }
    if ($minimizes) { Test-Button 8 "minimize" { [Frame]::IsIconic($window) } }
    Test-Button 9 "maximize" { [Frame]::IsZoomed($window) }
} finally {
    Get-Process revo-gpui, revo-engine -ErrorAction SilentlyContinue | Stop-Process -Force
}
if ($failures) { throw ($failures -join "; ") }

Write-Host "Window frame test passed"
