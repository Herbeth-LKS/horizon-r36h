# Port do Horizon para o R36H: guia de desenvolvimento

- `pacote/`: os scripts do console. `Horizon.sh` é o que vai na release; `Horizon-Diagnostico.sh`, `Horizon-Benchmark.sh` e `Horizon-Teste-GPU.sh` são de medição.
- `release/`: o conversor para o PC, os arquivos padrão do cartão e o `empacotar.sh`.
- `toolchain/`: as imagens Docker e os scripts de compilação.

## O que o port muda
- Tela KMS/GBM, sem X11 nem Wayland: `third_party/winit`, `third_party/wgpu-hal/src/gles/gbm_kms*`.
- OpenGL ES da Mali: `third_party/wgpu-hal/src/gles/gl_*.rs`.
- Terreno, HUD, mobs, ritmo dos quadros e início mais rápido: `crates/horizon-client*`.

Quase tudo fica atrás de variáveis de ambiente, desligadas por padrão e explicadas em `pacote/Horizon.sh`.

## Compilar o jogo
O `build.sh` usa a pasta acima da dele para o cache e a saída. A partir de uma pasta de trabalho com `toolchain/` (cópia desta) e o código em `horizon/`:

    PROFILE=release LOCKED= toolchain/build.sh

Sai em `target/aarch64-unknown-linux-gnu/release/horizon-official`. Tire os símbolos com `aarch64-linux-gnu-strip`.

## Gerar a release
1. Compile `horizon-prepare` para `x86_64-unknown-linux-musl` e `x86_64-pc-windows-gnu` com a imagem de `toolchain/Dockerfile.conversor`.
2. Com o Minecraft 26.3 já importado, rode `horizon-prepare compile-exporters --root .`. Ele gera classes do próprio Horizon, nenhuma da Mojang.
3. Rode `r36h/release/empacotar.sh VERSAO JOGO CONVERSOR_LINUX CONVERSOR_EXE EXPORTADORES SAIDA`. Ele para se achar arquivo da Mojang na pasta.
