# Real Windows proof: a stabilized clip is saved while another process holds the new file.
param([string]$Old, [string]$New, [int]$Repeats = 40)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$here = $PSScriptRoot
$root = Join-Path $env:RUNNER_TEMP 'lock-probe'
New-Item -ItemType Directory -Force $root | Out-Null
$env:VEECUT_HOME = "$root\home"
$ws = "$root\ws"
"old: $(& $Old --version)   new: $(& $New --version)"

& $New init $ws | Out-Null
$shake = "crop=1280:720:x='160+14*sin(2*PI*2.3*t)+6*sin(2*PI*5.1*t+1)':y='90+10*sin(2*PI*1.9*t+2)+6*sin(2*PI*6.3*t)'"
ffmpeg -v error -y -f lavfi -i 'mandelbrot=s=1600x900:r=30:start_scale=1.2:end_scale=1.1' -t 6 -vf $shake -c:v libx264 -crf 16 -pix_fmt yuv420p "$ws\inbox\shaky.mp4"
Set-Location $ws
& $New edit inbox/shaky.mp4 --kind vlog 2>&1 | Select-Object -Last 3
$slug = (Get-ChildItem projects -Directory)[0].Name
$json = "$ws\projects\$slug\project.json"
$media = "$ws\projects\$slug\media"
New-Item -ItemType Directory -Force $media | Out-Null
$start = (Get-FileHash $json).Hash
$source = (Get-FileHash "$ws\inbox\shaky.mp4").Hash
$bad = @()
$inUse = 'being used by another process'

# Without its file the clip is really made again, not taken from the last run.
function Clear-Made { Get-ChildItem $media -Force | Where-Object Name -Match 'steady|^\.making-' | Remove-Item -Force }

function Steady($bin) {
  $clock = [Diagnostics.Stopwatch]::StartNew()
  $said = (& $bin clip steady --at 1 -p $slug 2>&1 | Out-String).Trim()
  $code = $LASTEXITCODE
  $names = @(Get-ChildItem $media -Force | ForEach-Object Name)
  [pscustomobject]@{
    Code = $code; Seconds = [math]::Round($clock.Elapsed.TotalSeconds, 1); Said = $said
    Clip = @($names -match 'steady-.*\.mov$').Count; Unfinished = @($names -match '^\.making-').Count
    Unchanged = (Get-FileHash $json).Hash -eq $start
  }
}

function Undo { & $New undo -p $slug | Out-Null; if ((Get-FileHash $json).Hash -ne $start) { throw 'undo did not restore the project' } }

function Held($bin, $kind, $ms) {
  Clear-Made
  $id = [guid]::NewGuid(); $log = "$root\$id.log"; $stop = "$root\$id.stop"
  $holder = Start-Process pwsh -PassThru -WindowStyle Hidden -ArgumentList '-NoProfile', '-File', "$here\hold.ps1", '-Media', $media, '-Kind', $kind, '-Ms', $ms, '-Log', $log, '-Stop', $stop
  while (-not (Test-Path $log)) { Start-Sleep -Milliseconds 50 }
  $result = Steady $bin
  'stop' | Set-Content $stop
  $holder.WaitForExit()
  $result | Add-Member Holder ((Get-Content $log) -join ', ')
  $result
}

function Check($name, $result, [bool]$ok) {
  if (-not $ok) { $script:bad += $name }
  "`n=== $name : $(if ($ok) { 'AS EXPECTED' } else { 'NOT AS EXPECTED' })"
  ($result | Format-List | Out-String -Width 260).Trim()
}

$r = Held $Old 'Part' 800
Check '0.6.0, clip held 0.8 s: fails' $r ($r.Holder -match 'held' -and $r.Code -ne 0 -and $r.Said -match $inUse -and $r.Unchanged)

$r = Held $New 'Part' 800
Check 'fixed, clip held 0.8 s: saved' $r ($r.Holder -match 'released' -and $r.Code -eq 0 -and $r.Clip -eq 1 -and $r.Unfinished -eq 0 -and -not $r.Unchanged)
if ($r.Code -eq 0) {
  $clip = Get-ChildItem $media -Force | Where-Object Name -Match 'steady-.*\.mov$'
  ffmpeg -v error -xerror -i $clip.FullName -f null -
  "decodes: $($LASTEXITCODE -eq 0)"
  Undo; 'undo restores project.json exactly'
}

$r = Held $New 'Part' -1
Check 'fixed, clip held throughout: clean error' $r ($r.Holder -match 'held' -and $r.Code -ne 0 -and $r.Said -match $inUse -and $r.Clip -eq 0 -and $r.Unchanged)
Clear-Made
$r = Steady $New
Check 'fixed, right after that: saved' $r ($r.Code -eq 0 -and $r.Clip -eq 1)
if ($r.Code -eq 0) { Undo }

# The record beside the clip is saved in the same step, by other code.
"`n=== fixed, record of the clip held 0.3 s"
foreach ($i in 1..12) {
  $r = Held $New 'Record' 300
  "try $i : code $($r.Code), holder: $($r.Holder) $(if ($r.Code) { $r.Said })"
  if ($r.Code -ne 0) { $bad += "record held, try $i" } else { Undo }
}

"`n=== normal saves"
$real = Get-ChildItem 'C:\ProgramData\chocolatey\lib\ffmpeg\tools' -Recurse -Filter ffmpeg.exe | Select-Object -First 1
foreach ($run in @(@('0.6.0', $Old, $false), @('0.6.0', $Old, $true), @('fixed', $New, $false), @('fixed', $New, $true))) {
  $name, $bin, $direct = $run
  Remove-Item Env:VEECUT_FFMPEG, Env:VEECUT_FFPROBE -ErrorAction Ignore
  if ($direct) {
    $env:VEECUT_FFMPEG = $real.FullName
    $env:VEECUT_FFPROBE = "$($real.DirectoryName)\ffprobe.exe"
  }
  $failed = 0; $why = ''
  foreach ($i in 1..$Repeats) {
    Clear-Made
    $r = Steady $bin
    if ($r.Code -ne 0) { $failed++; $why = $r.Said } else { Undo }
  }
  "$name, ffmpeg $(if ($direct) { 'itself' } else { 'through the Chocolatey launcher' }): $($Repeats - $failed) of $Repeats saved. $why"
  if ($name -eq 'fixed' -and $failed) { $bad += "normal saves ($failed)" }
}
"source file unchanged: $((Get-FileHash "$ws\inbox\shaky.mp4").Hash -eq $source)"
if ($bad) { "NOT AS EXPECTED: $($bad -join '; ')"; exit 1 }
'ALL AS EXPECTED'
