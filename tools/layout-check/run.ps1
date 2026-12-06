# Builds layout.cpp against the SDK headers, runs the Rust print_layout tests, and diffs the two.
$ErrorActionPreference = 'Stop'

$root = (Resolve-Path "$PSScriptRoot\..\..").Path
$outDir = Join-Path $root 'target\layout-check'
New-Item -ItemType Directory -Force $outDir | Out-Null

$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vsPath = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (-not $vsPath) { throw 'No Visual Studio with the x64 C++ tools found' }
$vcvars = Join-Path $vsPath 'VC\Auxiliary\Build\vcvars64.bat'
# vcvars looks for vswhere on PATH and complains when it is missing.
$env:PATH = "$(Split-Path $vswhere);$env:PATH"

# The test harness prints "test name ... " on the same line as the first output line.
function Select-Layout { process { if ($_ -cmatch '(LAYOUT .*)$') { $Matches[1] } } }

$source = Join-Path $PSScriptRoot 'layout.cpp'
$exe = Join-Path $outDir 'layout.exe'
$includes = "/I`"$root\third_party\streamline\include`" /I`"$root\third_party\ngx\include`""
$compile = "`"$vcvars`" >nul && cl /nologo /std:c++17 /EHsc /W3 $includes `"$source`" /Fo`"$outDir\\`" /Fe`"$exe`""
cmd /c $compile
if ($LASTEXITCODE -ne 0) { throw 'cl.exe failed' }

$cpp = & $exe | Select-Layout | Sort-Object
if ($LASTEXITCODE -ne 0) { throw 'layout.exe failed' }

Push-Location $root
try {
    $rust = cargo test -p gi_dlss --lib print_layout -- --nocapture --test-threads=1 | Select-Layout | Sort-Object
    if ($LASTEXITCODE -ne 0) { throw 'cargo test failed' }
} finally {
    Pop-Location
}

$diff = Compare-Object -ReferenceObject $cpp -DifferenceObject $rust -CaseSensitive
Write-Host "C++ lines: $($cpp.Count), Rust lines: $($rust.Count)"
if ($diff) {
    $diff | ForEach-Object { '{0} {1}' -f $(if ($_.SideIndicator -eq '<=') { 'C++ ' } else { 'Rust' }), $_.InputObject }
    Write-Host "$(@($diff).Count) differences"
    exit 1
}
Write-Host 'Layouts match'
