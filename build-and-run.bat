@echo off
setlocal EnableExtensions DisableDelayedExpansion
set "dist=%~dp0dist"
pushd "%~dp0" || exit /b 1

set "windows_exe=%dist%\Noteon\Noteon.exe"
set "android_apk=%dist%\Noteon-Android-release.apk"

powershell.exe -NoProfile -Command "$procs = @(Get-Process -Name noteon -ErrorAction SilentlyContinue); if ($procs.Count -gt 0) { Write-Output 'Acik Noteon uygulamasi kapatiliyor...'; $windowed = @($procs | Where-Object { $_.MainWindowHandle -ne 0 }); foreach ($p in $windowed) { $null = $p.CloseMainWindow() }; if ($windowed.Count -gt 0) { Wait-Process -Id ($windowed | ForEach-Object { $_.Id }) -Timeout 2 -ErrorAction SilentlyContinue }; $remaining = @(Get-Process -Name noteon -ErrorAction SilentlyContinue); if ($remaining.Count -gt 0) { $remaining | Stop-Process -Force -ErrorAction SilentlyContinue; Wait-Process -Id ($remaining | ForEach-Object { $_.Id }) -Timeout 5 -ErrorAction SilentlyContinue }; if (Get-Process -Name noteon -ErrorAction SilentlyContinue) { exit 1 } }; exit 0"
if errorlevel 1 (
    echo Acik Noteon uygulamasi kapatilamadi. 1>&2
    goto failed
)

echo Windows release derleniyor...
cargo build --release --locked --bin noteon --target-dir target
if errorlevel 1 goto failed

if not defined ANDROID_HOME if not defined ANDROID_SDK_ROOT if not exist "mobile\local.properties" (
    for /f "delims=" %%A in ('where adb.exe 2^>nul') do (
        if not defined ANDROID_HOME if exist "%%~dpA..\platforms\" (
            for %%S in ("%%~dpA..") do set "ANDROID_HOME=%%~fS"
        )
    )
)

echo Android release derleniyor...
call ".\mobile\gradlew.bat" -p mobile :app:assembleRelease
if errorlevel 1 goto failed

set "apk=mobile\app\build\outputs\apk\release\app-release.apk"
if not exist "%apk%" (
    echo Imzali release APK bulunamadi. Android release imzalama ayarlarini kontrol edin. 1>&2
    goto failed
)

if not exist "target\release\noteon.exe" (
    echo Windows EXE bulunamadi. 1>&2
    goto failed
)

echo Derlenen uygulamalar dist klasorune aliniyor...
if not exist "%dist%\Noteon\" mkdir "%dist%\Noteon"
if not exist "%dist%\Noteon\" goto failed
call :publish "target\release\noteon.exe" "%windows_exe%"
if errorlevel 1 (
    echo Noteon aciksa kapatip yeniden deneyin. 1>&2
    goto failed
)
call :publish "%apk%" "%android_apk%"
if errorlevel 1 goto failed

if /i "%~1"=="--build-only" goto succeeded

set "NOTEON_RUN_EXE=%windows_exe%"
powershell.exe -NoProfile -Command "if (Get-Process -Name Noteon -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $env:NOTEON_RUN_EXE -and $_.MainWindowHandle -ne 0 }) { exit 0 }; exit 1"
if errorlevel 1 (
    echo Windows uygulamasi baslatiliyor...
    start "" /d "%dist%\Noteon" "%windows_exe%" || goto failed
) else (
    echo Windows uygulamasi zaten acik.
)

set "adb=adb.exe"
if defined ANDROID_SDK_ROOT if exist "%ANDROID_SDK_ROOT%\platform-tools\adb.exe" set "adb=%ANDROID_SDK_ROOT%\platform-tools\adb.exe"
if defined ANDROID_HOME if exist "%ANDROID_HOME%\platform-tools\adb.exe" set "adb=%ANDROID_HOME%\platform-tools\adb.exe"
set "NOTEON_RUN_ADB=%adb%"
powershell.exe -NoProfile -Command "$ErrorActionPreference = 'Stop'; $devices = & $env:NOTEON_RUN_ADB devices; if ($LASTEXITCODE -ne 0) { exit 1 }; if (-not ($devices -match '^\S+\t')) { exit 2 }"
if "%errorlevel%"=="2" (
    echo Android cihazi veya emulator bagli degil. Kurulum atlandi.
    goto succeeded
)
if errorlevel 1 goto failed

echo Android uygulamasi yukleniyor ve baslatiliyor...
"%adb%" install -r "%android_apk%"
if errorlevel 1 goto failed
"%adb%" shell am start -W -n com.kargalar.noteon/.NoteonActivity
if errorlevel 1 goto failed

:succeeded
popd
exit /b 0

:failed
echo Noteon build veya baslatma adimi basarisiz oldu. 1>&2
popd
exit /b 1

:publish
setlocal
if exist "%~2" (
    set "NOTEON_RUN_SOURCE=%~f1"
    set "NOTEON_RUN_DESTINATION=%~f2"
    powershell.exe -NoProfile -Command "$ErrorActionPreference = 'Stop'; Import-Module (Join-Path $PSHOME 'Modules\Microsoft.PowerShell.Utility'); if ((Get-FileHash -LiteralPath $env:NOTEON_RUN_SOURCE).Hash -eq (Get-FileHash -LiteralPath $env:NOTEON_RUN_DESTINATION).Hash) { exit 0 }; exit 1"
    if not errorlevel 1 exit /b 0
)
set "staged=%~2.%RANDOM%%RANDOM%.tmp"
copy /b /y "%~1" "%staged%" >nul && move /y "%staged%" "%~2" >nul
if not errorlevel 1 exit /b 0
if exist "%staged%" del /q "%staged%"
echo Cikti guncellenemedi: "%~2" 1>&2
exit /b 1
