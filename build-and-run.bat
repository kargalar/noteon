@echo off
setlocal EnableExtensions DisableDelayedExpansion
pushd "%~dp0" || exit /b 1

echo [1/4] Windows release derleniyor...
cargo build --release --locked --bin noteon --target-dir target
if errorlevel 1 goto failed

if not defined ANDROID_HOME if not defined ANDROID_SDK_ROOT if not exist "mobile\local.properties" (
    for /f "delims=" %%A in ('where adb.exe 2^>nul') do (
        if not defined ANDROID_HOME if exist "%%~dpA..\platforms\" (
            for %%S in ("%%~dpA..") do set "ANDROID_HOME=%%~fS"
        )
    )
)

echo [2/4] Android release derleniyor...
call ".\mobile\gradlew.bat" -p mobile :app:assembleRelease
if errorlevel 1 goto failed

set "apk=mobile\app\build\outputs\apk\release\app-release.apk"
if not exist "%apk%" (
    echo Imzali release APK bulunamadi. Android release imzalama ayarlarini kontrol edin. 1>&2
    goto failed
)

echo [3/4] Windows uygulamasi baslatiliyor...
if not exist "target\release\noteon.exe" (
    echo Windows EXE bulunamadi. 1>&2
    goto failed
)
start "" "%CD%\target\release\noteon.exe"
if errorlevel 1 goto failed

echo [4/4] Android uygulamasi yukleniyor ve baslatiliyor...
set "adb=adb.exe"
if defined ANDROID_SDK_ROOT if exist "%ANDROID_SDK_ROOT%\platform-tools\adb.exe" set "adb=%ANDROID_SDK_ROOT%\platform-tools\adb.exe"
if defined ANDROID_HOME if exist "%ANDROID_HOME%\platform-tools\adb.exe" set "adb=%ANDROID_HOME%\platform-tools\adb.exe"
"%adb%" install -r "%apk%"
if errorlevel 1 goto failed
"%adb%" shell am start -W -n com.kargalar.noteon/.NoteonActivity
if errorlevel 1 goto failed

popd
exit /b 0

:failed
echo Noteon build veya baslatma adimi basarisiz oldu. 1>&2
popd
exit /b 1
