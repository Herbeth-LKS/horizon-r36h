# Port do Horizon para o R36H (dArkOSen)

Cópia dos scripts do port, versionada junto do código. Os originais em uso ficam em
`~/r36h-horizon/pacote/ports` e `~/r36h-horizon/toolchain`.

## Estado deste commit (build 19, tag `r36h-build19`)
- Jogo a 30 fps no modo enxuto, confirmado no console com o build 17.
- Tela de carregamento desenhada pelo próprio jogo (`kms_splash.rs`): nova no build 19, testada só
  no PC. No console ainda falta confirmar.

## Configurações que dão os 30 fps (as do cartão; os arquivos em `pacote/horizon/game` são antigos)
options.txt: `renderDistance:2`, `simulationDistance:3`, `maxFps:30`, `chunkSectionFadeInTime:0.0`,
`menuBackgroundBlurriness:0`, `vignette:false`, `particles:2`

horizon-graphics.txt: `animatedTextures:false`, `resolutionScale:50`,
`leafCulling:solid_aggressive`, `targetFps:30`, `chunkUpdates:4`, `uploadBudgetKiB:256`,
`batteryMode:true`, `workers:2`, `overlay:fps`

## Voltar a esta versão
- Só no cartão: copiar `horizon-official` para `ports/horizon/` e `Horizon.sh` para `ports/`, de
  `~/r36h-horizon/versao-build19` (ou de `versao-estavel`, o build 17, sem o loading novo).
- Código: `git switch -c volta r36h-build19`.
