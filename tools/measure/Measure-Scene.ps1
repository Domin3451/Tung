<#
.SYNOPSIS
  One measured run of larp: start the title, wait for the world, drive it with keys, capture its presents with
  PresentMon, sample the picture and the machine, close it, and write a summary.

.DESCRIPTION
  Writes into -OutDir, named by -Tag:
    <tag>.log               larp's own output (stderr and stdout)
    <tag>.presentmon.csv    PresentMon's capture of the measured window
    <tag>.samples.csv       one row per -SampleSec: picture luma (mean, sd), draws/frame, VRAM, RAM, CPU
    <tag>.summary.json      frame-time statistics and whether the run counts (see -MinLumaSd, -SceneDraws)

  A run counts ("valid") when most samples show a picture (luma standard deviation >= -MinLumaSd, so not a
  black or flat screen) and the title draws at least -SceneDraws per frame (so not a menu or a loading
  screen). The luma is read from a screen capture of the window; no image is kept.

  Run it from Windows PowerShell 5.1 (`powershell -File ...`), which has System.Drawing. The title must not run
  as administrator: from an elevated shell pass -Restricted, which starts larp with the Administrators group
  deny-only, no privileges and medium integrity (RestrictedToken.cs), and checks that before measuring.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File tools\measure\Measure-Scene.ps1 -Tag main-1 `
    -Larp target\release\larp.exe -Game D:\game\<title>.exe -DataDir D:\larp-data -CacheDir D:\larp-cache `
    -Env @{ LARP_UPSCALER = 'dlss'; LARP_DLSS_PATH = 'D:\dlss' } -HoldKey A -MeasureSec 300
#>
param(
    [Parameter(Mandatory)] [string]$Tag,
    [Parameter(Mandatory)] [string]$Larp,
    [Parameter(Mandatory)] [string]$Game,
    [string]$Console = 'series-s',
    [string]$DataDir = '',
    [string]$CacheDir = '',
    # Extra LARP_* variables for this run (an empty value unsets the variable).
    [hashtable]$Env = @{},
    # Extra arguments after `run "<game>" --execute --console <console>`.
    [string]$ExtraArgs = '',
    [string]$OutDir = (Join-Path (Get-Location) 'measure-out'),
    # Key pressed every 5 s once the title takes input, until the world is reached (continue from the save).
    [string]$MenuKey = 'Enter',
    # Keys before the measurement, separated by ';': "tap Esc", "hold W", "release W", "wait 3".
    [string]$Steps = '',
    # A key held through the settle and the measurement (e.g. A: walk sideways), re-pressed every minute.
    [string]$HoldKey = '',
    [int]$SceneDraws = 1000,
    [int]$SettleSec = 20,
    [int]$MeasureSec = 300,
    [int]$SampleSec = 15,
    [int]$LoadTimeoutSec = 1800,
    [double]$MinLumaSd = 8,
    [string]$PresentMon = '',
    [switch]$Restricted
)
$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$log = Join-Path $OutDir "$Tag.log"
$csv = Join-Path $OutDir "$Tag.presentmon.csv"
$samplesFile = Join-Path $OutDir "$Tag.samples.csv"
$summaryFile = Join-Path $OutDir "$Tag.summary.json"
Remove-Item $log, $csv, $samplesFile, $summaryFile -ErrorAction SilentlyContinue
$Larp = (Resolve-Path $Larp).Path
$Game = (Resolve-Path $Game).Path

if (-not $PresentMon) {
    $found = Get-Command presentmon, PresentMon-*-x64 -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($found) { $PresentMon = $found.Source }
}
if (-not $PresentMon -or -not (Test-Path $PresentMon)) { throw 'PresentMon not found: pass -PresentMon <path to PresentMon.exe>' }

$principal = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
$elevated = $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if ($elevated -and -not $Restricted) { throw 'this shell is elevated: pass -Restricted so the title does not run as administrator' }

Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @'
using System; using System.Drawing; using System.Runtime.InteropServices;
public static class LarpMeasure {
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
  [DllImport("user32.dll")] public static extern uint MapVirtualKey(uint code, uint mapType);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr window);
  [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr window, out Rect rect);
  [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr window, ref Pt point);
  struct Rect { public int L, T, R, B; } struct Pt { public int X, Y; }
  public static void Key(byte vk, bool up) { keybd_event(vk, (byte)MapVirtualKey(vk, 0), up ? 2u : 0u, UIntPtr.Zero); }
  // Mean and standard deviation of luma (0-255) over the middle 80 % of the window's client area, on a grid.
  public static double[] Luma(IntPtr window) {
    Rect r; GetClientRect(window, out r); Pt p = new Pt(); ClientToScreen(window, ref p);
    int w = r.R - r.L, h = r.B - r.T; if (w < 64 || h < 64) return new double[] { -1, -1 };
    using (var bmp = new Bitmap(w, h)) {
      using (var g = Graphics.FromImage(bmp)) g.CopyFromScreen(p.X, p.Y, 0, 0, new Size(w, h));
      double s = 0, s2 = 0; int n = 0;
      for (int y = h / 10; y < h * 9 / 10; y += 8) for (int x = w / 10; x < w * 9 / 10; x += 8) {
        var c = bmp.GetPixel(x, y); double l = 0.299 * c.R + 0.587 * c.G + 0.114 * c.B; s += l; s2 += l * l; n++; }
      double m = s / n; return new double[] { m, Math.Sqrt(Math.Max(0, s2 / n - m * m)) };
    }
  }
}
'@
if ($Restricted) { Add-Type -Path (Join-Path $here 'RestrictedToken.cs') }

$keys = @{ Enter = 0x0D; Esc = 0x1B; Space = 0x20; Tab = 0x09; Shift = 0x10; Ctrl = 0x11; Left = 0x25; Up = 0x26; Right = 0x27; Down = 0x28 }
function Get-Vk([string]$name) {
    if ($keys.ContainsKey($name)) { return [byte]$keys[$name] }
    if ($name -match '^[A-Za-z0-9]$') { return [byte][char]$name.ToUpper() }
    throw "unknown key '$name' (A-Z, 0-9, $($keys.Keys -join ', '))"
}
function Send-Tap([string]$name) { $vk = Get-Vk $name; [LarpMeasure]::Key($vk, $false); Start-Sleep -Milliseconds 120; [LarpMeasure]::Key($vk, $true) }
function Get-Draws {
    $line = Get-Content $log -Tail 400 -ErrorAction SilentlyContinue | Where-Object { $_ -match 'larp_gpu::host.* fps, .* ([0-9]+) draws/frame' } | Select-Object -Last 1
    if ($line -and $line -match ' ([0-9]+) draws/frame') { [int]$Matches[1] } else { -1 }
}
function Get-Window { if ($script:proc -and -not $script:proc.HasExited) { $script:proc.Refresh(); if ($script:proc.MainWindowHandle -ne 0) { return $script:proc } }; $null }
function Invoke-Steps([string]$text) {
    foreach ($step in ($text -split ';' | ForEach-Object { $_.Trim() } | Where-Object { $_ })) {
        $op, $arg = $step -split '\s+', 2
        switch ($op) {
            'tap' { Send-Tap $arg }
            'hold' { [LarpMeasure]::Key((Get-Vk $arg), $false) }
            'release' { [LarpMeasure]::Key((Get-Vk $arg), $true) }
            'wait' { Start-Sleep -Milliseconds ([int]([double]$arg * 1000)) }
            default { throw "unknown step '$step' (tap, hold, release, wait)" }
        }
    }
}
function Stop-Larp {
    Get-Process larp -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $Larp } | Stop-Process -Force
    for ($i = 0; $i -lt 60 -and (Get-Process larp -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $Larp }); $i++) { Start-Sleep 1 }
}

# The launch: a .cmd that sets the environment and redirects larp's output, so the process (restricted or not)
# needs nothing from this shell.
if (Get-Process larp -ErrorAction SilentlyContinue) { throw 'a larp.exe is already running: close it first' }
$vars = @{}
if ($DataDir) { $vars.LARP_DATA_DIR = $DataDir }
if ($CacheDir) { $vars.LARP_CACHE_DIR = $CacheDir }
foreach ($k in $Env.Keys) { $vars[$k] = [string]$Env[$k] }
$lines = @('@echo off')
foreach ($k in $vars.Keys) {
    if ($vars[$k] -eq '') { $lines += "set $k=" } else { $lines += "set `"$k=$($vars[$k])`"" }
}
$lines += "`"$Larp`" run `"$Game`" --execute --console $Console $ExtraArgs > `"$log`" 2>&1"
$launcher = Join-Path $OutDir "$Tag.cmd"
Set-Content -Path $launcher -Value $lines -Encoding ascii

$t0 = Get-Date
if ($Restricted) { $cmdPid = [LarpRestricted]::Start("cmd /c `"$launcher`"") }
else { $cmdPid = (Start-Process cmd -ArgumentList '/c', "`"$launcher`"" -PassThru -WindowStyle Minimized).Id }
$script:proc = $null
for ($i = 0; $i -lt 60 -and -not $script:proc; $i++) {
    Start-Sleep -Milliseconds 500
    $child = Get-CimInstance Win32_Process -Filter "ParentProcessId=$cmdPid AND Name='larp.exe'" | Select-Object -First 1
    if ($child) { $script:proc = Get-Process -Id $child.ProcessId -ErrorAction SilentlyContinue }
}
$summary = [ordered]@{ tag = $Tag; larp = $Larp; console = $Console; env = $vars; extra_args = $ExtraArgs; valid = $false; reason = '' }
function Save-Summary { $summary | ConvertTo-Json -Depth 4 | Set-Content $summaryFile -Encoding utf8 }
if (-not $script:proc) { $summary.reason = 'larp.exe did not start'; Save-Summary; throw $summary.reason }
if ($Restricted) {
    $summary.integrity = '0x{0:x}' -f [LarpRestricted]::Integrity($script:proc.Handle)
    if ($summary.integrity -ne '0x2000') { Stop-Larp; $summary.reason = "larp.exe is not at medium integrity ($($summary.integrity))"; Save-Summary; throw $summary.reason }
}

# The load: wait for the world, pressing -MenuKey once the title takes input.
$inWorld = $false
while (((Get-Date) - $t0).TotalSeconds -lt $LoadTimeoutSec) {
    Start-Sleep 5
    if ($script:proc.HasExited) { break }
    $w = Get-Window; if ($w) { [void][LarpMeasure]::SetForegroundWindow($w.MainWindowHandle) }
    if ((Get-Draws) -ge $SceneDraws) { $inWorld = $true; break }
    if ($MenuKey -and $w -and (Select-String -Path $log -Pattern 'the title gets its input' -Quiet)) { Send-Tap $MenuKey }
}
$summary.load_s = [int]((Get-Date) - $t0).TotalSeconds
if (-not $inWorld) {
    $summary.reason = "no world within $LoadTimeoutSec s"
    if ($script:proc.HasExited) { $summary.reason = "larp.exe exited during the load (code $($script:proc.ExitCode))" }
    Stop-Larp; Save-Summary; Write-Output "$Tag`: $($summary.reason)"; exit 1
}

# The scene: steps, the held key, the settle, then the measurement.
$w = Get-Window; [void][LarpMeasure]::SetForegroundWindow($w.MainWindowHandle)
if ($Steps) { Invoke-Steps $Steps }
if ($HoldKey) { [LarpMeasure]::Key((Get-Vk $HoldKey), $false) }
Start-Sleep $SettleSec
$pm = Start-Process -FilePath $PresentMon -PassThru -WindowStyle Hidden -ArgumentList @(
    '--process_id', $script:proc.Id, '--output_file', $csv, '--timed', $MeasureSec, '--terminate_after_timed', '--no_console_stats')
$nvsmi = Get-Command nvidia-smi -ErrorAction SilentlyContinue
$samples = @()
$cpu0 = $script:proc.TotalProcessorTime.TotalSeconds; $c0 = Get-Date
$end = (Get-Date).AddSeconds($MeasureSec)
while ((Get-Date) -lt $end -and -not $script:proc.HasExited) {
    Start-Sleep $SampleSec
    $w = Get-Window; if (-not $w) { break }
    [void][LarpMeasure]::SetForegroundWindow($w.MainWindowHandle)
    $l = [LarpMeasure]::Luma($w.MainWindowHandle)
    $cpu1 = $w.TotalProcessorTime.TotalSeconds; $c1 = Get-Date
    $card = if ($nvsmi) { [int](& $nvsmi.Source --query-gpu=memory.used --format=csv,noheader,nounits | Select-Object -First 1) } else { $null }
    $dedicated = $null
    try { $dedicated = [int](((Get-Counter "\GPU Process Memory(pid_$($w.Id)_*)\Dedicated Usage" -ErrorAction Stop).CounterSamples | Measure-Object CookedValue -Sum).Sum / 1MB) } catch {}
    $samples += [pscustomobject]@{
        t_s = [int]((Get-Date) - ($end.AddSeconds(-$MeasureSec))).TotalSeconds
        luma_mean = [math]::Round($l[0], 1); luma_sd = [math]::Round($l[1], 1); draws = Get-Draws
        card_vram_mb = $card; process_vram_mb = $dedicated; working_set_mb = [int]($w.WorkingSet64 / 1MB)
        busy_threads = [math]::Round(($cpu1 - $cpu0) / ($c1 - $c0).TotalSeconds, 2)
    }
    $cpu0 = $cpu1; $c0 = $c1
    if ($HoldKey -and ($samples.Count % [math]::Max(1, [int](60 / $SampleSec)) -eq 0)) { $vk = Get-Vk $HoldKey; [LarpMeasure]::Key($vk, $true); [LarpMeasure]::Key($vk, $false) }
}
if ($HoldKey) { [LarpMeasure]::Key((Get-Vk $HoldKey), $true) }
$pm | Wait-Process -Timeout 60 -ErrorAction SilentlyContinue
$exitedEarly = $script:proc.HasExited
Stop-Larp
$samples | Export-Csv $samplesFile -NoTypeInformation

# The summary.
function Get-Percentile($sorted, $p) { $sorted[[math]::Min($sorted.Count - 1, [int][math]::Round($p / 100 * ($sorted.Count - 1)))] }
if (Test-Path $csv) {
    $rows = Import-Csv $csv
    $times = $rows | ForEach-Object { [double]$_.TimeInMs }
    $gaps = @($rows | Where-Object { $_.MsBetweenPresents -ne 'NA' } | ForEach-Object { [double]$_.MsBetweenPresents } | Sort-Object)
    $seconds = ($times[-1] - $times[0]) / 1000
    $summary.presents = $rows.Count
    $summary.seconds = [math]::Round($seconds, 1)
    $summary.fps = [math]::Round(($rows.Count - 1) / $seconds, 2)
    $summary.median_ms = [math]::Round((Get-Percentile $gaps 50), 1)
    $summary.p95_ms = [math]::Round((Get-Percentile $gaps 95), 1)
    $summary.p99_ms = [math]::Round((Get-Percentile $gaps 99), 1)
    $summary.max_ms = [math]::Round($gaps[-1], 1)
    $summary.frames_over_250ms = @($gaps | Where-Object { $_ -gt 250 }).Count
    $summary.frames_over_500ms = @($gaps | Where-Object { $_ -gt 500 }).Count
    $summary.frames_over_1000ms = @($gaps | Where-Object { $_ -gt 1000 }).Count
}
$withPicture = @($samples | Where-Object { $_.luma_sd -ge $MinLumaSd -and $_.draws -ge $SceneDraws }).Count
$summary.samples = $samples.Count
$summary.samples_with_picture = $withPicture
foreach ($k in 'card_vram_mb', 'process_vram_mb', 'working_set_mb', 'busy_threads') {
    $v = @($samples | Where-Object { $null -ne $_.$k } | ForEach-Object { [double]$_.$k } | Sort-Object)
    if ($v.Count) { $summary[$k] = [ordered]@{ min = $v[0]; median = (Get-Percentile $v 50); max = $v[-1] } }
}
$summary.reason = ''
if ($exitedEarly) { $summary.reason = 'larp.exe exited during the measurement' }
elseif (-not (Test-Path $csv)) { $summary.reason = 'no PresentMon capture' }
elseif ($samples.Count -eq 0 -or $withPicture * 2 -le $samples.Count) {
    $summary.reason = "a picture in $withPicture of $($samples.Count) samples (black, flat, menu or loading)"
}
$summary.valid = $summary.reason -eq ''
Save-Summary
Write-Output ("{0}: valid={1} fps={2} median={3} ms p99={4} ms >500ms={5} max={6} ms {7}" -f $Tag, $summary.valid, $summary.fps, $summary.median_ms, $summary.p99_ms, $summary.frames_over_500ms, $summary.max_ms, $summary.reason)
