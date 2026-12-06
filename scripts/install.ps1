# Installs the NVIDIA runtime to $DataDir and gi_dlss.dll as the game's Astrolabe.dll; re-run after game updates.
param(
    [Parameter(Mandatory)][string]$GameDir,
    [string]$Source = (Join-Path (Split-Path $PSScriptRoot -Parent) 'dist'),
    [string]$DataDir = (Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'Genshin Impact\gidlss'),
    [string]$Config = (Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'Genshin Impact\gidlss\config.toml'),
    [switch]$NoProxy,
    [switch]$Uninstall
)
$ErrorActionPreference = 'Stop'
$exe = Get-ChildItem $GameDir -File | Where-Object Name -in 'GenshinImpact.exe', 'YuanShen.exe' | Select-Object -First 1
if (-not $exe) { throw "no GenshinImpact.exe or YuanShen.exe in $GameDir" }
if (Get-Process $exe.BaseName -ErrorAction SilentlyContinue) { throw "$($exe.Name) is running; close the game first" }
$target = Join-Path $GameDir 'gi-dlss'
$proxy = Join-Path $GameDir "$($exe.BaseName)_Data\Plugins\Astrolabe.dll"
# Same order gi_dlss.dll searches as the proxy; the first one present is the original in use.
$originals = "$proxy.orig", (Join-Path $GameDir 'AstrolabeOrig.dll'), (Join-Path $GameDir 'Astrolabe.dll.orig')
$current = $originals | Where-Object { Test-Path $_ } | Select-Object -First 1

# The module name a PE32+ DLL was built as and its export names.
function Get-Exports($path) {
    $bytes = [IO.File]::ReadAllBytes($path)
    $nt = [BitConverter]::ToInt32($bytes, 0x3C)
    $count = [BitConverter]::ToUInt16($bytes, $nt + 6)
    $sections = $nt + 24 + [BitConverter]::ToUInt16($bytes, $nt + 20)
    $offset = {
        param($rva)
        for ($i = 0; $i -lt $count; $i++) {
            $start = [BitConverter]::ToUInt32($bytes, $sections + 40 * $i + 12)
            if ($rva -ge $start -and $rva -lt $start + [BitConverter]::ToUInt32($bytes, $sections + 40 * $i + 16)) {
                return $rva - $start + [BitConverter]::ToUInt32($bytes, $sections + 40 * $i + 20)
            }
        }
        throw "${path}: RVA $rva is outside every section"
    }
    $string = {
        param($rva)
        $at = & $offset $rva
        [Text.Encoding]::ASCII.GetString($bytes, $at, [Array]::IndexOf($bytes, [byte]0, $at) - $at)
    }
    $directory = [BitConverter]::ToUInt32($bytes, $nt + 24 + 112)
    if ($directory -eq 0) { return [pscustomobject]@{ Module = ''; Names = @() } }
    $export = & $offset $directory
    $names = & $offset ([BitConverter]::ToUInt32($bytes, $export + 32))
    [pscustomobject]@{
        Module = & $string ([BitConverter]::ToUInt32($bytes, $export + 12))
        Names = @(for ($i = 0; $i -lt [BitConverter]::ToUInt32($bytes, $export + 24); $i++) {
            & $string ([BitConverter]::ToUInt32($bytes, $names + 4 * $i))
        })
    }
}

# gi_dlss_loader.dll with Astrolabe exports: earlier builds put the loader in as the proxy.
function Test-Ours($path) {
    if (-not (Test-Path $path)) { return $false }
    $exports = Get-Exports $path
    $exports.Module -eq 'gi_dlss.dll' -or ($exports.Module -eq 'gi_dlss_loader.dll' -and 'Astrolabe_Init' -in $exports.Names)
}

if ($Uninstall) {
    # A missing proxy means an install died between moving the original and copying gi_dlss.dll.
    if (-not (Test-Path $proxy) -or (Test-Ours $proxy)) {
        if (-not $current) { throw "no original Astrolabe.dll to restore; verify the game files in the launcher" }
        Move-Item $current $proxy -Force
        Write-Host "restored $proxy from $current"
    }
    $folder = Get-Item $target -Force -ErrorAction SilentlyContinue
    # Delete() on a junction removes the link and leaves its target alone.
    if ($folder.LinkType) {
        $folder.Delete()
    } elseif ((Test-Path "$target\gi_dlss.toml") -and -not (Test-Path $Config)) {
        # gi-dlss never started since the upgrade, so these settings were never migrated.
        Get-ChildItem $target -Force | Where-Object Name -ne 'gi_dlss.toml' | Remove-Item -Recurse -Force
        Write-Host "settings left in $target\gi_dlss.toml; delete that folder to remove them"
    } elseif ($folder) {
        Remove-Item $folder.FullName -Recurse -Force
    }
    if (Test-Path $DataDir) { Remove-Item $DataDir -Recurse -Force }
    Write-Host "uninstalled from $GameDir and $DataDir"
    if (Test-Path $Config) { Write-Host "settings left in $Config; delete that folder to remove them" }
    return
}

$dll = Join-Path $Source 'gi_dlss.dll'
foreach ($file in 'gi_dlss.dll', 'gi_dlss_loader.dll') {
    if (-not (Test-Path (Join-Path $Source $file))) { throw "no $file in $Source; run scripts\deploy.ps1 first" }
}
# Every check runs before the first copy, so a refused install leaves the game as it was.
if ($NoProxy) {
    if (Test-Ours $proxy) { throw "the proxy at $proxy already loads gi-dlss; run -Uninstall first to switch to injection" }
} else {
    $fresh = (Test-Path $proxy) -and -not (Test-Ours $proxy)
    if ($fresh) {
        # A fresh install, or a game update put a new original back over the proxy.
        if ((Get-AuthenticodeSignature $proxy).Status -ne 'Valid') {
            throw "$proxy is neither gi-dlss nor a signed original; verify the game files in the launcher"
        }
        $original = $proxy
    } elseif ($current) {
        $original = $current
    } else {
        throw "no original Astrolabe.dll next to the proxy or the exe; verify the game files in the launcher and re-run"
    }
    $wanted = (Get-Exports $original).Names
    if ('Astrolabe_Init' -notin $wanted) { throw "$original does not look like Astrolabe.dll; verify the game files in the launcher" }
    $missing = $wanted | Where-Object { $_ -notin (Get-Exports $dll).Names }
    if ($missing) { throw "this gi-dlss build lacks Astrolabe exports the game has: $($missing -join ', '); see docs/UPDATING.md" }
}

New-Item -ItemType Directory -Force $DataDir, "$DataDir\logs" | Out-Null
foreach ($name in 'ngx', 'streamline', 'licenses') {
    if (Test-Path "$Source\$name") { Copy-Item "$Source\$name" $DataDir -Recurse -Force }
}
# Only a debug dist carries versions.toml; release builds have it built in.
if (Test-Path "$Source\versions.toml") {
    Copy-Item "$Source\versions.toml" $DataDir -Force
} else {
    Remove-Item "$DataDir\versions.toml" -Force -ErrorAction SilentlyContinue
}

$folder = Get-Item $target -Force -ErrorAction SilentlyContinue
if ($folder.LinkType) {
    Write-Host "$target is a link to $($folder.Target); files left as they are"
} elseif ($folder) {
    # Left by an older install: gi_dlss.toml stays for gi-dlss to migrate, loader.txt for injection.
    foreach ($name in 'gi_dlss.dll', 'gi_dlss.pdb', 'gi_dlss_loader.dll', 'ngx', 'streamline', 'licenses', 'logs', 'versions.toml', 'trace_focus.txt', '*.trigger') {
        Remove-Item "$target\$name" -Recurse -Force -ErrorAction SilentlyContinue
    }
    if (-not (Get-ChildItem $target -Force)) { Remove-Item $target -Force }
}
if ($NoProxy) {
    # gi_dlss_loader.dll looks for gi_dlss.dll and loader.txt in <exe dir>\gi-dlss.
    if (-not $folder.LinkType) {
        New-Item -ItemType Directory -Force $target | Out-Null
        Copy-Item "$Source\gi_dlss.dll", "$Source\gi_dlss_loader.dll" $target -Force
    }
    Write-Host "installed to $DataDir; point the injector at $target\gi_dlss_loader.dll"
    return
}
$listed = Get-Content "$target\loader.txt" -ErrorAction SilentlyContinue | Where-Object { $_.Trim() -and -not $_.Trim().StartsWith('#') }
if ($listed) { Write-Warning "the proxy does not read loader.txt; to load those DLLs, inject gi_dlss_loader.dll instead (-NoProxy)" }

# Staged so a failed copy never leaves the game without any Astrolabe.dll.
Copy-Item $dll "$proxy.new" -Force
if ($fresh) {
    # Kept in Plugins\: the original looks for crashreport.exe beside itself.
    Move-Item $proxy $originals[0] -Force
    Write-Host "original Astrolabe.dll moved to $($originals[0])"
}
Move-Item "$proxy.new" $proxy -Force
Write-Host "installed to $DataDir; proxy at $proxy"
