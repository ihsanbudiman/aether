# Run on a clean Windows CI runner only. Never launch the desktop.
$ErrorActionPreference = "Stop"
$setup = Get-Item "target/dist/Aether-*-windows-x86_64-setup.exe"
$dest = Join-Path $env:RUNNER_TEMP "Aether install test"
$shortcut = Join-Path ([Environment]::GetFolderPath("Programs")) "Aether API Client.lnk"
if ((Test-Path $dest) -or (Test-Path $shortcut)) { throw "Expected a clean runner" }

function Run-Setup($file, $extra) {
    $process = Start-Process $file -ArgumentList "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART $extra" -Wait -PassThru
    if ($process.ExitCode -ne 0) { throw "$file failed: $($process.ExitCode)" }
}

Run-Setup $setup.FullName "/DIR=`"$dest`""
foreach ($pair in @(@("desktop.exe", "Aether API Client.exe"), @("rune-run.exe", "rune-run.exe"))) {
    $source = Get-FileHash (Join-Path "target/release" $pair[0])
    $installed = Get-FileHash (Join-Path $dest $pair[1])
    if ($source.Hash -ne $installed.Hash) { throw "Installer changed $($pair[1])" }
}
if (!(Test-Path $shortcut)) { throw "Missing Start menu shortcut" }
Run-Setup (Join-Path $dest "unins000.exe") ""
if ((Test-Path $shortcut) -or (Test-Path "$dest\Aether API Client.exe") -or (Test-Path "$dest\rune-run.exe")) {
    throw "Incomplete uninstall"
}
