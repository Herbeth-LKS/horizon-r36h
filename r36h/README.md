# Horizon for R36H: developer guide

- `Horizon.sh`: the script the console runs. It explains every setting of the port.
- `release/`: the converter scripts for the PC, the default files for the card and `package.sh`.
- `toolchain/`: the Docker images and the build scripts.

## What the port changes
- KMS/GBM screen, with no X11 or Wayland: `third_party/winit`, `third_party/wgpu-hal/src/gles/gbm_kms*`.
- The Mali's OpenGL ES: `third_party/wgpu-hal/src/gles/gl_*.rs`.
- Terrain, HUD, mobs, frame pacing and a faster start: `crates/horizon-client*`.

Almost all of it sits behind environment variables, off by default and explained in `Horizon.sh`.

## Building the game
`build.sh` uses the folder above its own for the cache and the output. From a work folder with `toolchain/` (a copy of this one) and the code in `horizon/`:

    PROFILE=release LOCKED= toolchain/build.sh

The result is `target/aarch64-unknown-linux-gnu/release/horizon-official`. Strip it with `aarch64-linux-gnu-strip`.

## Making a release
1. Build `horizon-prepare` for `x86_64-unknown-linux-musl` and `x86_64-pc-windows-gnu` with the image from `toolchain/Dockerfile.converter`.
2. With Minecraft 26.3 already imported, run `horizon-prepare compile-exporters --root .`. It makes classes of Horizon's own, none of Mojang's.
3. Run `r36h/release/package.sh VERSION GAME CONVERTER_LINUX CONVERTER_EXE EXPORTERS OUTPUT`. It stops if it finds a Mojang file in the folder.
