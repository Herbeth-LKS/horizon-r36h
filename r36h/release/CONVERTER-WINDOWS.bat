@echo off
rem Converte a SUA copia do Minecraft: Java Edition 26.3 para o formato do Horizon. Nada e baixado.
rem Uso: dois cliques, ou arraste a pasta do Minecraft/PrismLauncher para cima deste arquivo.
setlocal
set "V=26.3"
set "AQUI=%~dp0"
set "PASTA=%~1"
set "TIPO="
set "JAVA="

if defined PASTA goto tipo
if exist "%APPDATA%\.minecraft\versions\%V%\%V%.jar" set "PASTA=%APPDATA%\.minecraft"
if defined PASTA goto tipo
if exist "%APPDATA%\PrismLauncher\libraries\com\mojang\minecraft\%V%" set "PASTA=%APPDATA%\PrismLauncher"
if defined PASTA goto tipo
if exist "%APPDATA%\PolyMC\libraries\com\mojang\minecraft\%V%" set "PASTA=%APPDATA%\PolyMC"
if defined PASTA goto tipo
echo Nao achei o Minecraft %V% neste computador.
echo Abra a versao %V% uma vez no seu launcher e tente de novo,
echo ou arraste a pasta .minecraft para cima deste arquivo.
goto fim

:tipo
if exist "%PASTA%\versions\%V%\%V%.jar" set "TIPO=--minecraft-dir"
if defined TIPO goto java
if exist "%PASTA%\instances" set "TIPO=--prism-dir"
if exist "%PASTA%\mmc-pack.json" set "TIPO=--prism-dir"
if defined TIPO goto java
echo Nao ha Minecraft %V% em: "%PASTA%"
goto fim

:java
rem O Java que o proprio launcher oficial baixou, nas pastas que ele usa no Windows.
set "SUB=java-runtime-epsilon\windows-x64\java-runtime-epsilon"
for %%D in ("%LOCALAPPDATA%\Packages\Microsoft.4297127D64EC6_8wekyb3d8bbwe\LocalCache\Local\runtime" "%ProgramFiles(x86)%\Minecraft Launcher\runtime" "%APPDATA%\.minecraft\runtime") do if exist "%%~D\%SUB%\bin\java.exe" set "JAVA=%%~D\%SUB%"

echo Minecraft encontrado em: "%PASTA%"
echo Convertendo... leva alguns minutos e usa cerca de 1,5 GB de disco.
if not exist "%AQUI%cartao\ports\horizon\resources" mkdir "%AQUI%cartao\ports\horizon\resources"
if defined JAVA goto comjava
"%AQUI%conversor\horizon-prepare.exe" --prepare --complete %TIPO% "%PASTA%" --root "%AQUI%conversor" --output "%AQUI%cartao\ports\horizon\resources"
goto resultado
:comjava
"%AQUI%conversor\horizon-prepare.exe" --prepare --complete %TIPO% "%PASTA%" --java-home "%JAVA%" --root "%AQUI%conversor" --output "%AQUI%cartao\ports\horizon\resources"
:resultado
if errorlevel 1 goto falhou
rem So copias de trabalho da conversao.
if exist "%AQUI%conversor\.local" rmdir /s /q "%AQUI%conversor\.local"
echo.
echo Pronto! Agora copie a pasta "ports", de dentro de "cartao", para a particao EASYROMS.
goto fim
:falhou
echo.
echo A conversao falhou. O motivo esta nas linhas acima (veja "Problemas comuns" no README).
:fim
if not defined SEM_PAUSA pause
