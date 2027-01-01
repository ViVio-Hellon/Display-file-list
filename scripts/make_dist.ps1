# Make the distribution folder (ASCII only: Windows PowerShell 5.1 reads this file as ANSI).
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts/make_dist.ps1 -Exe target/release/FileListTool.exe -Out dist
# Contents: the exe (FileListTool.exe, and a copy named in Japanese for people), the entry files
# (Start.vbs, start.bat, stop.bat, launcher_check.bat, launcher_stop.bat), README.md and docs.
# Not included: sources (core, src-tauri, web), tests, contract, vba. No Python.
param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [Parameter(Mandatory = $true)][string]$Out
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
if (Test-Path $Out) { Remove-Item -Recurse -Force $Out }
New-Item -ItemType Directory -Force $Out | Out-Null
Copy-Item $Exe (Join-Path $Out 'FileListTool.exe')
# The name people see. Built from code points so that this file stays ASCII.
$jp = -join ([char[]](0x30D5, 0x30A1, 0x30A4, 0x30EB, 0x540D, 0x4E00, 0x89A7, 0x53D6, 0x5F97)) + '.exe'
Copy-Item $Exe (Join-Path $Out $jp)
foreach ($name in @('Start.vbs', 'start.bat', 'stop.bat', 'launcher_check.bat', 'launcher_stop.bat', 'README.md')) {
    Copy-Item (Join-Path $root $name) $Out
}
Copy-Item -Recurse (Join-Path $root 'docs') (Join-Path $Out 'docs')
$py = @(Get-ChildItem -Recurse $Out -Include *.py, *.pyc, *.pyw)
if ($py.Count -gt 0) { Write-Host "Python files found: $($py -join ', ')"; exit 1 }
# The version is decided in Cargo.toml only. The exe must carry the same one.
$want = [regex]::Match((Get-Content (Join-Path $root 'Cargo.toml') -Raw), '(?m)^version = "([^"]+)"').Groups[1].Value
$got = (Get-Item (Join-Path $Out 'FileListTool.exe')).VersionInfo.ProductVersion
if (-not $want -or -not $got -or -not $got.StartsWith($want)) { Write-Host "Version mismatch: Cargo.toml $want / exe $got"; exit 1 }
Write-Host "version: $got"
Write-Host "dist: $Out"
Get-ChildItem -Recurse $Out | ForEach-Object { Write-Host ('  ' + $_.FullName.Substring((Resolve-Path $Out).Path.Length)) }
exit 0
