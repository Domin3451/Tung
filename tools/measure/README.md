# Measuring a change (`tools/measure`)

Scripts that run the title under larp the same way every time, measure it, and compare builds or settings
side by side. They are for answering "did this change make it faster, smoother or lighter, and by how much?"
with numbers from runs that can be repeated, instead of one look at the overlay.

Windows only. Nothing from the title is in this folder: you supply the game, a save, and the scene.

| Script | What it does |
|---|---|
| `Measure-Scene.ps1` | One run: starts larp, waits for the world, drives it with keys, captures presents with [PresentMon](https://github.com/GameTechDev/PresentMon), samples the picture, VRAM, RAM and CPU, closes the title, writes a summary. |
| `Invoke-AB.ps1` | Several builds or settings ("arms"), interleaved over rounds, each run from the same cache state; then `Compare-Runs.ps1`. |
| `Compare-Runs.ps1` | Per-run table, per-arm means, and each arm's difference from the first, with differences under 5 % marked as noise. |
| `RestrictedToken.cs` | Used by `-Restricted`: starts larp without administrator rights from an elevated shell. |

## What you need

- Windows PowerShell 5.1 (`powershell.exe`, part of Windows). The scripts read the window's pixels with
  `System.Drawing`, which PowerShell 7 does not load by default.
- [PresentMon](https://github.com/GameTechDev/PresentMon) (`winget install Intel.PresentMon.Console`, or pass
  `-PresentMon <path>`).
- `nvidia-smi` on the path for the whole card's VRAM (installed with the NVIDIA driver). Without it that column
  is empty; the title's own VRAM comes from Windows' `GPU Process Memory` counter on any GPU.
- A save that loads into the scene you want, in its own `LARP_DATA_DIR` (`<DataDir>\<title id>\saves` and
  `storage`, as in [docs/setup-and-quickstart.md](../../docs/setup-and-quickstart.md)), so the runs do not touch
  your own saves.
- Don't run the title as administrator. From an elevated shell pass `-Restricted`: larp then runs with the
  Administrators group deny-only, no privileges and medium integrity, and the run stops if it is not.

## One run

```powershell
powershell -ExecutionPolicy Bypass -File tools\measure\Measure-Scene.ps1 -Tag main-1 `
  -Larp target\release\larp.exe -Game D:\game\<title>.exe `
  -DataDir D:\larp-measure\data -CacheDir D:\larp-measure\cache `
  -Env @{ LARP_SHADER_REPLACE = "$PWD\target\shader-replace"; LARP_UPSCALER = 'dlss'; LARP_DLSS_PATH = 'D:\dlss' } `
  -HoldKey A -SettleSec 20 -MeasureSec 300
```

1. Starts `larp.exe run "<game>" --execute --console series-s` (`-Console`, `-ExtraArgs`) with `-Env` set.
2. Once the log says the title takes input, presses `-MenuKey` (Enter) every 5 s until the title draws
   `-SceneDraws` (1000) or more per frame: the world, not a menu.
3. Runs `-Steps` (`"tap Esc; wait 3; hold W"`: `tap`, `hold`, `release`, `wait`), holds `-HoldKey`, waits
   `-SettleSec`.
4. Captures `-MeasureSec` seconds with PresentMon and samples every `-SampleSec` (15) seconds.
5. Closes the title and writes `measure-out\<tag>.*`.

The summary (`<tag>.summary.json`) has average fps, median / p95 / p99 / longest frame time, frames over
250 / 500 / 1000 ms (hitches), and min / median / max of the card's VRAM, the title's own VRAM, its working set
and its busy threads (process CPU time over wall time). A run is `valid` only if most samples show a picture
(luma standard deviation of the window >= `-MinLumaSd`) while the title draws the world. A black screen, a menu
or a load does not count: that is the check that catches a run measuring the wrong thing.

## Comparing builds or settings

```powershell
powershell -ExecutionPolicy Bypass -File tools\measure\Invoke-AB.ps1 -Config my-ab.psd1 -Restricted
```

```powershell
# my-ab.psd1
@{
    Rounds = 3
    Common = @{ Game = 'D:\game\<title>.exe'; DataDir = 'D:\larp-measure\data'; CacheDir = 'D:\larp-measure\cache'
                Env = @{ LARP_UPSCALER = 'dlss'; LARP_DLSS_PATH = 'D:\dlss'; LARP_SHADER_REPLACE = 'D:\larp\target\shader-replace' }
                HoldKey = 'A'; SettleSec = 20; MeasureSec = 300 }
    Order = @('main', 'pr')
    Arms = @{
        main = @{ Larp = 'D:\builds\main\larp.exe' }
        pr   = @{ Larp = 'D:\builds\pr\larp.exe' }
    }
    ResetCache = $true
}
```

- **Interleaved:** round 1 runs `main, pr`, round 2 `pr, main`, and so on, so a slow first run, a warm-up or
  a thermal drift does not land on one arm.
- **Same cache for every run** (`ResetCache`): the pipeline lists are restored and every pipeline blob or
  shader translation written since the batch began is deleted before each run. Otherwise the first arm compiles
  the scene's new pipelines and the second gets them for free, which looks like the second arm has fewer
  hitches. The driver's own shader cache is not reset.
- An arm can be the same build with other settings: give it the same `Larp` and its own `Env`.

`Compare-Runs.ps1 -OutDir measure-out` can be run again at any time over the summaries.

## Reading the numbers

- One machine, one scene: say both when you post numbers, and the settings (`Env`, console, resolution).
- A difference under ~5 % in a mean over a few 5-minute runs is noise on one machine; the script marks it.
- Hitch counts (frames over 500 ms) are small numbers that vary from run to run: compare them run by run.
- A warm cache hides first-time costs and a cold one exaggerates them; `ResetCache` keeps every run at the
  same point.
- `LARP_STALL_S=1` in `Env` makes larp log what its threads wait for in any stall of a second or more, which
  tells a pipeline compile (`PipelineWait` / `PipelineMake`) from something else.
