# Memasang installer di target/installer, membuka aplikasinya, lalu mencopotnya lagi. Dipakai oleh CI.
$ErrorActionPreference = 'Stop'
$setup = Get-Item "$PSScriptRoot\..\target\installer\RefTune-*-setup.exe"
if (@($setup).Count -ne 1) { throw "Harus ada tepat satu installer, ada $(@($setup).Count)" }
$work = Join-Path ([IO.Path]::GetTempPath()) "reftune-uji-$PID"
$app = "$work\app"; $data = "$work\data"

$p = Start-Process $setup.FullName -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/DIR=`"$app`"" -PassThru -Wait
if ($p.ExitCode) { throw "Pemasangan gagal: $($p.ExitCode)" }
if (-not (Test-Path "$app\reftune-login.exe")) { throw 'Jendela login tidak ikut dipasang' }
"Loader Vulkan ikut dipasang: $(Test-Path "$app\vulkan-1.dll")"

$run = Start-Process "$app\reftune.exe" -ArgumentList "--data-dir `"$data`"" -PassThru
Start-Sleep 15
$run.Refresh()
$alive = -not $run.HasExited
if ($alive) { $run.Kill(); $run.WaitForExit() }
$log = Get-Content "$data\reftune.log" -ErrorAction SilentlyContinue
$log
# File ini baru ada setelah jendela utama terbuka.
$opened = Test-Path "$data\instance.window"

Start-Process "$app\unins000.exe" -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES' -Wait
Start-Sleep 3
if (-not $alive -or -not $opened -or ($log -match 'ERROR.*crash')) { throw "Aplikasi tidak berjalan (hidup: $alive, jendela: $opened)" }
if (Test-Path "$app\reftune.exe") { throw 'Uninstaller meninggalkan aplikasi' }
if (-not (Test-Path "$data\library.db")) { throw 'Library hilang' }
'Lulus'
