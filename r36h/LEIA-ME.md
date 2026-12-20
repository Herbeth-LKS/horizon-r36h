# Port do Horizon para o R36H (dArkOSen)

Cópia dos scripts do port, versionada junto do código. Os originais em uso ficam em
`~/r36h-horizon/pacote/ports` e `~/r36h-horizon/toolchain`.

## Estado deste commit (build 20, tag `r36h-build20`)
- Jogo a ~30 fps no modo enxuto e tela de carregamento, confirmados no console.
- Novo no build 20, medido no console: a travada ao renascer caiu de 1,77 s para 0,32 s
  (`HORIZON_PANORAMA_MAX`) e descrever os mobs aos jogadores de 1,4 para 0,9 ms por tick
  (`HORIZON_MOB_STATE_REUSE`). O fps médio ficou igual ao do build 19.
- `HORIZON_SPAWN_EVERY` (procura de mobs a cada N ticks) existe, mas fica desligado (1).
- `PROTEGER_GRAFICOS=1` no `Horizon.sh`: um preset do menu volta aos valores de
  `graficos-30fps/` na abertura seguinte. Testado só no PC, simulando a pasta do jogo.

## Configurações que dão os 30 fps (completas em `pacote/horizon/graficos-30fps`)
options.txt: `renderDistance:2`, `simulationDistance:3`, `maxFps:30`, `chunkSectionFadeInTime:0.0`,
`menuBackgroundBlurriness:0`, `vignette:false`, `particles:2`

horizon-graphics.txt: `animatedTextures:false`, `resolutionScale:50`,
`leafCulling:solid_aggressive`, `targetFps:30`, `chunkUpdates:4`, `uploadBudgetKiB:256`,
`batteryMode:true`, `workers:2`, `overlay:fps`

## Voltar a esta versão
- Só no cartão: copiar, de `~/r36h-horizon/versao-build20`, `horizon-official` e `graficos-30fps/`
  para `ports/horizon/` e `Horizon.sh` para `ports/`.
- Código: `git switch -c volta r36h-build20`.
- Versões anteriores: tag `r36h-build19` e `~/r36h-horizon/versao-build19`; `versao-estavel` é o
  build 17, sem o loading novo.
