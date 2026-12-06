# Assembles dist\ from the build, then syncs its NVIDIA runtime to the data folder and refreshes an installed proxy.
param(
    [string]$Profile = 'release',
    [string]$GameDir = 'B:\GameLibrary\Genshin Impact',
    [string]$DataDir = (Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'Genshin Impact\gidlss')
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$dist = Join-Path $root 'dist'
New-Item -ItemType Directory -Force $dist, "$dist\streamline", "$dist\ngx", "$dist\licenses" | Out-Null
Copy-Item "$root\target\$Profile\gi_dlss.dll", "$root\target\$Profile\gi_dlss_loader.dll" $dist -Force
if (Test-Path "$root\target\$Profile\gi_dlss.pdb") { Copy-Item "$root\target\$Profile\gi_dlss.pdb" $dist -Force }
# Release builds embed versions.toml; a debug build reads <data folder>\versions.toml first for quick edits.
if ($Profile -eq 'debug') {
    Copy-Item "$root\config\versions.toml" $dist -Force
} else {
    Remove-Item "$dist\versions.toml" -Force -ErrorAction SilentlyContinue
}
# Skips unchanged files: a running game or harness keeps these locked.
function Sync-Folder($from, $to) {
    if (-not (Test-Path $from)) { return }
    New-Item -ItemType Directory -Force $to | Out-Null
    foreach ($file in Get-ChildItem $from -File) {
        $current = Get-Item (Join-Path $to $file.Name) -ErrorAction SilentlyContinue
        if (-not $current -or $current.Length -ne $file.Length -or $current.LastWriteTime -ne $file.LastWriteTime) {
            Copy-Item $file.FullName $to -Force
        }
    }
}
Sync-Folder "$root\third_party\streamline\bin" "$dist\streamline"
Sync-Folder "$root\third_party\ngx\bin" "$dist\ngx"
Sync-Folder "$root\third_party\licenses" "$dist\licenses"
Write-Host "deployed to $dist"
try {
    foreach ($name in 'streamline', 'ngx', 'licenses') { Sync-Folder "$dist\$name" "$DataDir\$name" }
    if ($Profile -eq 'debug') {
        Copy-Item "$dist\versions.toml" $DataDir -Force
    } else {
        Remove-Item "$DataDir\versions.toml" -Force -ErrorAction SilentlyContinue
    }
    Write-Host "runtime synced to $DataDir"
} catch {
    Write-Warning "$DataDir not fully synced ($_); re-run deploy.ps1 with the game closed"
}
# The game runs the copy in Plugins\, not dist\gi_dlss.dll, so refresh an installed proxy too.
$proxy = Get-ChildItem $GameDir -Directory -Filter '*_Data' -ErrorAction SilentlyContinue | ForEach-Object { "$($_.FullName)\Plugins\Astrolabe.dll" } | Where-Object { (Test-Path "$_.orig") -or (Test-Path "$GameDir\AstrolabeOrig.dll") -or (Test-Path "$GameDir\Astrolabe.dll.orig") }
if ($proxy) {
    try { & "$PSScriptRoot\install.ps1" -GameDir $GameDir -DataDir $DataDir } catch { Write-Warning "$proxy not refreshed ($_); re-run deploy.ps1 with the game closed" }
}
