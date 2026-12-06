<#
.SYNOPSIS
  Compares the arms of an A/B batch from the <arm>-<round>.summary.json files Measure-Scene.ps1 wrote.

.DESCRIPTION
  Prints every run, then each arm's mean, and each arm's difference from the first arm. Runs that did not count
  (valid = false) are listed but left out of the means. A difference in a mean under 5 % is marked "noise":
  with a handful of 5-minute runs, run-to-run spread on one machine is about that size, so such a difference
  says nothing either way. Counts of long frames are small numbers; read them run by run, not only as means.
#>
param(
    [string]$OutDir = (Join-Path (Get-Location) 'measure-out'),
    # The arms in order (the first is the baseline); default: every prefix found, sorted.
    [string[]]$Arms = @()
)
$ErrorActionPreference = 'Stop'
$runs = Get-ChildItem $OutDir -Filter '*.summary.json' | ForEach-Object {
    $s = Get-Content $_.FullName -Raw | ConvertFrom-Json
    $arm, $round = $s.tag -split '-(?=[^-]+$)'
    [pscustomobject]@{ arm = $arm; round = $round; valid = $s.valid; reason = $s.reason; fps = $s.fps; median = $s.median_ms
        p99 = $s.p99_ms; over500 = $s.frames_over_500ms; over1000 = $s.frames_over_1000ms; max = $s.max_ms }
}
if (-not $Arms.Count) { $Arms = @($runs.arm | Sort-Object -Unique) }
$runs | Sort-Object arm, round | Format-Table arm, round, valid, fps, median, p99, over500, over1000, max, reason -AutoSize | Out-String -Width 200

$metrics = 'fps', 'median', 'p99', 'over500', 'over1000', 'max'
$means = [ordered]@{}
foreach ($arm in $Arms) {
    $valid = @($runs | Where-Object { $_.arm -eq $arm -and $_.valid })
    $m = [ordered]@{ arm = $arm; runs = $valid.Count }
    foreach ($k in $metrics) { $m[$k] = if ($valid.Count) { [math]::Round(($valid | Measure-Object $k -Average).Average, 2) } else { $null } }
    $means[$arm] = [pscustomobject]$m
}
'Means of the valid runs:'
$means.Values | Format-Table -AutoSize | Out-String -Width 200

$base = $means[$Arms[0]]
foreach ($arm in $Arms | Select-Object -Skip 1) {
    $parts = foreach ($k in $metrics) {
        $a = $base.$k; $b = $means[$arm].$k
        if ($null -eq $a -or $null -eq $b) { "$k n/a"; continue }
        if ($a -eq 0) { "$k $a -> $b"; continue }
        $d = ($b - $a) / [math]::Abs($a) * 100
        $note = if ([math]::Abs($d) -lt 5) { ' (noise)' } else { '' }
        '{0} {1} -> {2} ({3:+0.0;-0.0} %{4})' -f $k, $a, $b, $d, $note
    }
    "$arm vs $($Arms[0]): " + ($parts -join '; ')
}
