@echo off
rem Builds the GitHub release: dist\gidlss-<version>.zip, dist\gidlss-<version>-symbols.zip, dist\SHA256SUMS.txt.
setlocal EnableExtensions
for %%I in ("%~dp0..") do set "ROOT=%%~fI"
set "DIST=%ROOT%\dist"
set "STAGE=%DIST%\release"
set "TAR=%SystemRoot%\System32\tar.exe"
set "TRIPLE=x86_64-pc-windows-msvc"
rem Own target dir: the release RUSTFLAGS would otherwise force full rebuilds of dev builds.
set "TARGET_DIR=%ROOT%\target\dist"
set "BIN=%TARGET_DIR%\%TRIPLE%\release"
set "STREAMLINE=sl.interposer.dll sl.common.dll sl.dlss_g.dll sl.reflex.dll sl.pcl.dll nvngx_dlssg.dll nis.license.txt nvngx_dlss.license.txt reflex.license.txt"

rem Old outputs go first, so a failed run never leaves a stale zip to upload.
del /q "%DIST%\gidlss-*.zip" "%DIST%\gidlss-*.zip.tmp" "%DIST%\SHA256SUMS.txt" "%DIST%\SHA256SUMS.txt.tmp" "%DIST%\*.mtree" 2>nul

if not exist "%TAR%" (
    set "MSG=%TAR% not found, Windows 10 1803 or later ships it"
    goto die
)
for %%F in (third_party\ngx\lib\nvsdk_ngx_d.lib third_party\ngx\bin\nvngx_dlss.dll third_party\streamline\LICENSE-streamline.txt) do (
    if not exist "%ROOT%\%%F" (
        set "MSG=%%F is missing, run scripts\fetch_sdks.ps1 first"
        goto die
    )
)
for %%F in (%STREAMLINE%) do (
    if not exist "%ROOT%\third_party\streamline\bin\%%F" (
        set "MSG=third_party\streamline\bin\%%F is missing, run scripts\fetch_sdks.ps1 first"
        goto die
    )
)
if not exist "%ROOT%\scripts\linux\install.sh" (
    set "MSG=scripts\linux\install.sh is missing, the release zip ships it for Linux users"
    goto die
)
rem A CR anywhere breaks the script under bash with "$'\r': command not found".
powershell -NoProfile -Command "if ([IO.File]::ReadAllText($env:ROOT + '\scripts\linux\install.sh').Contains([char]13)) { exit 1 }"
if errorlevel 1 (
    set "MSG=scripts\linux\install.sh has CRLF line endings, convert it to LF"
    goto die
)

rem Unit separator for CARGO_ENCODED_RUSTFLAGS, which keeps paths with spaces whole.
for /f "delims=" %%S in ('powershell -NoProfile -Command "[char]31"') do set "US=%%S"
rem Later remaps win, so the narrower ones come last; keeps the builder's username out of panic strings.
set "FLAGS=--remap-path-prefix=%USERPROFILE%=~"
if defined CARGO_HOME set "FLAGS=%FLAGS%%US%--remap-path-prefix=%CARGO_HOME%=cargo"
if defined RUSTUP_HOME set "FLAGS=%FLAGS%%US%--remap-path-prefix=%RUSTUP_HOME%=rustup"
set "CARGO_ENCODED_RUSTFLAGS=%FLAGS%%US%--remap-path-prefix=%ROOT%=gi-dlss%US%-Clink-arg=/PDBALTPATH:%%_PDB%%"
set "CARGO_BUILD_TARGET="
set "CARGO_TARGET_DIR="

pushd "%ROOT%"
cargo build --release --locked --workspace --target %TRIPLE% --target-dir "%TARGET_DIR%"
if errorlevel 1 (
    popd
    set "MSG=cargo build failed"
    goto die
)
set "PKGID="
for /f "delims=" %%P in ('cargo pkgid -p gi_dlss') do set "PKGID=%%P"
popd
if not defined PKGID (
    set "MSG=cargo pkgid -p gi_dlss failed"
    goto die
)
rem pkgid ends in #<version> or #<name>@<version>.
set "VERSION=%PKGID:*#=%"
set "VERSION=%VERSION:*@=%"
if "%VERSION%"=="%PKGID%" (
    set "MSG=no version in cargo pkgid output %PKGID%"
    goto die
)
set "ZIP=gidlss-%VERSION%.zip"
set "SYMBOLS=gidlss-%VERSION%-symbols.zip"

powershell -NoProfile -Command "foreach ($f in 'gi_dlss.dll', 'gidlss-installer.exe') { $t = [IO.File]::ReadAllText($env:BIN + '\' + $f, [Text.Encoding]::GetEncoding(28591)); foreach ($p in $env:USERPROFILE, $env:USERPROFILE.Replace('\', '/')) { if ($t.IndexOf($p, [StringComparison]::OrdinalIgnoreCase) -ge 0) { Write-Host ($f + ' contains ' + $p); exit 1 } } }"
if errorlevel 1 (
    set "MSG=a release binary still holds the user profile path, check the --remap-path-prefix flags"
    goto die
)

if exist "%STAGE%" rmdir /s /q "%STAGE%"
if exist "%STAGE%" (
    set "MSG=could not clear %STAGE%, close whatever holds files in it"
    goto die
)
mkdir "%STAGE%\ngx" "%STAGE%\streamline" "%STAGE%\licenses" || (
    set "MSG=could not create %STAGE%"
    goto die
)
set "MSG=could not copy the release files to %STAGE%"
copy /y "%BIN%\gidlss-installer.exe" "%STAGE%\" >nul || goto die
copy /y "%BIN%\gi_dlss.dll" "%STAGE%\Astrolabe.dll" >nul || goto die
copy /y "%ROOT%\scripts\linux\install.sh" "%STAGE%\" >nul || goto die
copy /y "%ROOT%\third_party\ngx\bin\nvngx_dlss.dll" "%STAGE%\ngx\" >nul || goto die
for %%F in (%STREAMLINE%) do (
    copy /y "%ROOT%\third_party\streamline\bin\%%F" "%STAGE%\streamline\" >nul || goto die
)
copy /y "%ROOT%\third_party\streamline\LICENSE-streamline.txt" "%STAGE%\licenses\" >nul || goto die
for /f "delims=" %%F in ('dir /b /a-d /on "%ROOT%\third_party\licenses"') do (
    copy /y "%ROOT%\third_party\licenses\%%F" "%STAGE%\licenses\" >nul || goto die
)

rem mtree sets Unix modes NTFS cannot carry; without it unzip leaves every file world-writable.
set "MTREE=%DIST%\release.mtree"
> "%MTREE%" echo #mtree
>> "%MTREE%" echo gidlss-installer.exe type=file mode=0755 contents=gidlss-installer.exe
>> "%MTREE%" echo Astrolabe.dll type=file mode=0644 contents=Astrolabe.dll
>> "%MTREE%" echo install.sh type=file mode=0755 contents=install.sh
for %%D in (ngx streamline licenses) do (
    >> "%MTREE%" echo %%D/ type=dir mode=0755
    for /f "delims=" %%F in ('dir /b /a-d /on "%STAGE%\%%D"') do >> "%MTREE%" echo %%D/%%F type=file mode=0644 contents=%%D/%%F
)
pushd "%STAGE%"
"%TAR%" --format zip -c -f "%DIST%\%ZIP%.tmp" "@%MTREE%"
set "TARERR=%ERRORLEVEL%"
popd
if not "%TARERR%"=="0" (
    set "MSG=tar could not write %ZIP%"
    goto die
)

> "%MTREE%" echo #mtree
>> "%MTREE%" echo gi_dlss.pdb type=file mode=0644 contents=gi_dlss.pdb
>> "%MTREE%" echo gidlss_installer.pdb type=file mode=0644 contents=gidlss_installer.pdb
pushd "%BIN%"
"%TAR%" --format zip -c -f "%DIST%\%SYMBOLS%.tmp" "@%MTREE%"
set "TARERR=%ERRORLEVEL%"
popd
if not "%TARERR%"=="0" (
    set "MSG=tar could not write %SYMBOLS%"
    goto die
)
del /q "%MTREE%"

rem LF endings and two spaces, the format sha256sum -c reads. Plain .NET: started from pwsh 7, cmdlets fail to load.
powershell -NoProfile -Command "$ErrorActionPreference = 'Stop'; $sha = [Security.Cryptography.SHA256]::Create(); $lines = foreach ($n in $env:ZIP, $env:SYMBOLS) { $f = [IO.File]::OpenRead($env:DIST + '\' + $n + '.tmp'); try { ([BitConverter]::ToString($sha.ComputeHash($f)) -replace '-', '').ToLower() + '  ' + $n } finally { $f.Dispose() } }; [IO.File]::WriteAllText($env:DIST + '\SHA256SUMS.txt.tmp', ($lines -join [char]10) + [char]10)"
if errorlevel 1 (
    set "MSG=could not hash the zips"
    goto die
)
set "MSG=could not rename the finished files in %DIST%"
move /y "%DIST%\%ZIP%.tmp" "%DIST%\%ZIP%" >nul || goto die
move /y "%DIST%\%SYMBOLS%.tmp" "%DIST%\%SYMBOLS%" >nul || goto die
move /y "%DIST%\SHA256SUMS.txt.tmp" "%DIST%\SHA256SUMS.txt" >nul || goto die

echo.
echo "%DIST%\%ZIP%":
"%TAR%" -t -f "%DIST%\%ZIP%"
echo.
type "%DIST%\SHA256SUMS.txt"
exit /b 0

:die
for /f "delims=" %%M in ("%MSG%") do >&2 echo error: %%M
del /q "%DIST%\gidlss-*.zip.tmp" "%DIST%\SHA256SUMS.txt.tmp" "%DIST%\*.mtree" 2>nul
exit /b 1
