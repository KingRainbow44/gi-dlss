# Dev loop (run elevated): deploy, install the runtime and the proxy, start the game.
param([string]$GameDir = 'B:\GameLibrary\Genshin Impact')
$ErrorActionPreference = 'Stop'
Get-Process GenshinImpact, YuanShen -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Seconds 2
& "$PSScriptRoot\deploy.ps1" -GameDir $GameDir
# Copies dist\gi_dlss.dll over Plugins\Astrolabe.dll; also covers a first install deploy.ps1 skips.
& "$PSScriptRoot\install.ps1" -GameDir $GameDir
$exe = Get-ChildItem $GameDir -File | Where-Object Name -in 'GenshinImpact.exe', 'YuanShen.exe' | Select-Object -First 1
Start-Process $exe.FullName -WorkingDirectory $GameDir -Verb RunAs
