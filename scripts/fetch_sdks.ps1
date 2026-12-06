# Downloads the NVIDIA SDK pieces gi-dlss builds and ships with into third_party (gitignored).
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$tp = Join-Path $root 'third_party'
$dlssTag = 'v310.9.16'
$slTag = 'v2.14.16'
$tmp = Join-Path $env:TEMP "gi-dlss-sdk"
New-Item -ItemType Directory -Force $tmp, "$tp\ngx\include", "$tp\ngx\lib", "$tp\ngx\bin", "$tp\streamline\include", "$tp\streamline\bin" | Out-Null

if (-not (Test-Path "$tmp\dlss\.git")) {
    git clone --depth 1 --branch $dlssTag https://github.com/NVIDIA/DLSS.git "$tmp\dlss"
}
Copy-Item "$tmp\dlss\include\*.h" "$tp\ngx\include" -Force
Copy-Item "$tmp\dlss\lib\Windows_x86_64\x64\nvsdk_ngx_d.lib" "$tp\ngx\lib" -Force
Copy-Item "$tmp\dlss\lib\Windows_x86_64\rel\nvngx_dlss.dll" "$tp\ngx\bin" -Force

$slZip = "$tmp\streamline-sdk-$slTag.zip"
if (-not (Test-Path $slZip)) {
    Invoke-WebRequest "https://github.com/NVIDIA-RTX/Streamline/releases/download/$slTag/streamline-sdk-$slTag.zip" -OutFile $slZip
}
Expand-Archive $slZip "$tmp\sl" -Force
Copy-Item "$tmp\sl\include\*.h" "$tp\streamline\include" -Force
foreach ($f in 'sl.interposer.dll', 'sl.common.dll', 'sl.dlss_g.dll', 'sl.reflex.dll', 'sl.pcl.dll', 'nvngx_dlssg.dll') {
    Copy-Item "$tmp\sl\bin\x64\$f" "$tp\streamline\bin" -Force
}
Copy-Item "$tmp\sl\bin\x64\*.license.txt" "$tp\streamline\bin" -Force
Copy-Item "$tmp\sl\license.txt" "$tp\streamline\LICENSE-streamline.txt" -Force
Write-Host "SDKs ready in $tp"
