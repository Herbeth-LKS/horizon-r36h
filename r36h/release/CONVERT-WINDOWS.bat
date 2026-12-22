@echo off
rem Converts YOUR copy of Minecraft: Java Edition 26.3 to Horizon's format. Nothing is downloaded.
rem Usage: double-click, or drag the Minecraft/PrismLauncher folder onto this file.
setlocal
set "V=26.3"
set "HERE=%~dp0"
set "FOLDER=%~1"
set "KIND="
set "JAVA="

if defined FOLDER goto kind
if exist "%APPDATA%\.minecraft\versions\%V%\%V%.jar" set "FOLDER=%APPDATA%\.minecraft"
if defined FOLDER goto kind
if exist "%APPDATA%\PrismLauncher\libraries\com\mojang\minecraft\%V%" set "FOLDER=%APPDATA%\PrismLauncher"
if defined FOLDER goto kind
if exist "%APPDATA%\PolyMC\libraries\com\mojang\minecraft\%V%" set "FOLDER=%APPDATA%\PolyMC"
if defined FOLDER goto kind
echo Minecraft %V% was not found on this computer.
echo Open version %V% once in your launcher and try again,
echo or drag the .minecraft folder onto this file.
goto end

:kind
if exist "%FOLDER%\versions\%V%\%V%.jar" set "KIND=--minecraft-dir"
if defined KIND goto java
if exist "%FOLDER%\instances" set "KIND=--prism-dir"
if exist "%FOLDER%\mmc-pack.json" set "KIND=--prism-dir"
if defined KIND goto java
echo There is no Minecraft %V% in: "%FOLDER%"
goto end

:java
rem The Java the official launcher itself downloaded, in the folders it uses on Windows.
set "SUB=java-runtime-epsilon\windows-x64\java-runtime-epsilon"
for %%D in ("%LOCALAPPDATA%\Packages\Microsoft.4297127D64EC6_8wekyb3d8bbwe\LocalCache\Local\runtime" "%ProgramFiles(x86)%\Minecraft Launcher\runtime" "%APPDATA%\.minecraft\runtime") do if exist "%%~D\%SUB%\bin\java.exe" set "JAVA=%%~D\%SUB%"

echo Minecraft found in: "%FOLDER%"
echo Converting... this takes a few minutes and about 1.5 GB of disk.
if not exist "%HERE%sdcard\ports\horizon\resources" mkdir "%HERE%sdcard\ports\horizon\resources"
if defined JAVA goto withjava
"%HERE%converter\horizon-prepare.exe" --prepare --complete %KIND% "%FOLDER%" --root "%HERE%converter" --output "%HERE%sdcard\ports\horizon\resources"
goto result
:withjava
"%HERE%converter\horizon-prepare.exe" --prepare --complete %KIND% "%FOLDER%" --java-home "%JAVA%" --root "%HERE%converter" --output "%HERE%sdcard\ports\horizon\resources"
:result
if errorlevel 1 goto failed
rem Only the conversion's working copies.
if exist "%HERE%converter\.local" rmdir /s /q "%HERE%converter\.local"
echo.
echo Done! Now copy the "ports" folder, inside "sdcard", to the EASYROMS partition.
goto end
:failed
echo.
echo The conversion failed. The reason is in the lines above (see "Troubleshooting" in the README).
:end
if not defined NO_PAUSE pause
