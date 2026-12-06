<#
.SYNOPSIS
  Interleaved A/B (or A/B/C...) runs of Measure-Scene.ps1, then Compare-Runs.ps1 over them.

.DESCRIPTION
  -Config is a .psd1 file:

    @{
        Rounds = 3
        # Passed to every run (any Measure-Scene.ps1 parameter).
        Common = @{ Game = 'D:\game\<title>.exe'; DataDir = 'D:\larp-data'; CacheDir = 'D:\larp-cache'
                    Env = @{ LARP_UPSCALER = 'dlss'; LARP_DLSS_PATH = 'D:\dlss' }; HoldKey = 'A'; MeasureSec = 300 }
        # The arms' order; the first is the baseline Compare-Runs.ps1 measures the others against.
        Order = @('main', 'pr')
        # One entry per arm: its larp.exe and what it adds to Common (its Env is merged into Common's).
        Arms = @{
            main = @{ Larp = 'D:\builds\main\larp.exe' }
            pr   = @{ Larp = 'D:\builds\pr\larp.exe'; Env = @{ LARP_SOMETHING = '1' } }
        }
        # Put the caches back before each run (see below), so no arm runs on what an earlier run compiled.
        ResetCache = $true
    }

  Runs are named <arm>-<round>. The arms' order rotates from one round to the next (A B C, B C A, C A B, ...),
  so no arm is always first after a cold start or always last.

  ResetCache: at the start, the pipeline lists in <CacheDir>\pipelines (created-pipelines.bin,
  created-shaders.bin, quad-pipelines.txt) are copied aside, and before every run they are copied back and every
  file under <CacheDir>\pipelines and <CacheDir>\shaders written since the start is deleted. The driver's own
  shader cache is left as it is.
#>
param(
    [Parameter(Mandatory)] [string]$Config,
    [string]$OutDir = (Join-Path (Get-Location) 'measure-out'),
    [switch]$Restricted
)
$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$cfg = Import-PowerShellDataFile $Config
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$arms = if ($cfg.Order) { @($cfg.Order) } else { @($cfg.Arms.Keys | Sort-Object) }
$rounds = if ($cfg.Rounds) { [int]$cfg.Rounds } else { 3 }

$cache = $cfg.Common.CacheDir
$snapshot = Join-Path $OutDir 'cache-snapshot'
$lists = 'created-pipelines.bin', 'created-shaders.bin', 'quad-pipelines.txt'
if ($cfg.ResetCache) {
    if (-not $cache) { throw 'ResetCache needs Common.CacheDir' }
    New-Item -ItemType Directory -Force -Path $snapshot | Out-Null
    foreach ($f in $lists) { $p = Join-Path $cache "pipelines\$f"; if (Test-Path $p) { Copy-Item $p $snapshot -Force } }
    $since = Get-Date
}
function Reset-Cache {
    foreach ($f in $lists) { $p = Join-Path $snapshot $f; if (Test-Path $p) { Copy-Item $p (Join-Path $cache 'pipelines') -Force } }
    $newer = Get-ChildItem (Join-Path $cache 'pipelines'), (Join-Path $cache 'shaders') -Recurse -File -ErrorAction SilentlyContinue |
        Where-Object { $_.LastWriteTime -gt $since -and $lists -notcontains $_.Name }
    $newer | Remove-Item -Force
    Write-Output "cache: lists restored, $(@($newer).Count) newer files removed"
}

for ($round = 1; $round -le $rounds; $round++) {
    for ($i = 0; $i -lt $arms.Count; $i++) {
        $arm = $arms[($i + $round - 1) % $arms.Count]
        if ($cfg.ResetCache) { Reset-Cache }
        $run = @{} + $cfg.Common
        foreach ($k in $cfg.Arms[$arm].Keys) { if ($k -ne 'Env') { $run[$k] = $cfg.Arms[$arm][$k] } }
        $run.Env = @{} + $(if ($cfg.Common.Env) { $cfg.Common.Env } else { @{} })
        if ($cfg.Arms[$arm].Env) { foreach ($k in $cfg.Arms[$arm].Env.Keys) { $run.Env[$k] = $cfg.Arms[$arm].Env[$k] } }
        $run.Tag = "$arm-$round"
        $run.OutDir = $OutDir
        if ($Restricted) { $run.Restricted = $true }
        try { & (Join-Path $here 'Measure-Scene.ps1') @run } catch { Write-Output "$arm-$round`: $_" }
    }
}
if ($cfg.ResetCache) { Reset-Cache }
& (Join-Path $here 'Compare-Runs.ps1') -OutDir $OutDir -Arms $arms
