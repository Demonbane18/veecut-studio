# A second process that opens a file VeeCut is making and lets nobody rename it (no delete sharing).
#   Part:   holds the unfinished clip until its record is written, then -Ms longer (-1: until -Stop exists)
#   Record: holds the temporary file of the record for -Ms
param([string]$Media, [string]$Kind, [int]$Ms, [string]$Log, [string]$Stop)
$ErrorActionPreference = 'Stop'
$pattern = if ($Kind -eq 'Part') { '.making-*.mov' } else { '*.made.json.*.tmp' }
'ready' | Set-Content $Log
$held = $null
while (-not $held -and -not [IO.File]::Exists($Stop)) {
  foreach ($path in [IO.Directory]::GetFiles($Media, $pattern)) {
    try { $held = [IO.File]::Open($path, 'Open', 'Read', 'ReadWrite'); break } catch { }
  }
}
if (-not $held) { 'never caught it' | Add-Content $Log; exit }
"held $([IO.Path]::GetFileName($path))" | Add-Content $Log
if ($Kind -eq 'Part') {
  while ([IO.Directory]::GetFiles($Media, '*.made.json').Count -eq 0 -and -not [IO.File]::Exists($Stop)) { }
}
if ($Ms -ge 0) { [Threading.Thread]::Sleep($Ms) } else { while (-not [IO.File]::Exists($Stop)) { [Threading.Thread]::Sleep(20) } }
$held.Dispose()
'released' | Add-Content $Log
