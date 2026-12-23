# Horizon for R36H

Minecraft: Java Edition 26.3 running **natively on the R36H**, with no streaming and no Wi-Fi, at around 60 fps.

This is a port of [Horizon](https://github.com/horizon-rust/horizon), a community rewrite of Minecraft in Rust. It adapts Horizon to the console's screen, controls, Mali-G31 GPU and 1 GB of RAM.

> **The game is not included.** You need to own Minecraft: Java Edition. The release comes with a converter that reads **your** copy, on your computer, and prepares it for the console.

## What you need

- An **R36H running dArkOSen**, with PortMaster. This is the only tested combination. ArkOS and other older systems will probably not open the game (it needs glibc 2.39 or newer).
- A **Windows or Linux** computer (64-bit).
- **Minecraft: Java Edition 26.3** installed on it, through the official launcher, PrismLauncher or PolyMC. It must be exactly 26.3.
- About 1.5 GB free on the computer and 1 GB on the SD card.

## Installation

**1. Open Minecraft 26.3 once** on your computer, up to the menu, then close it. This makes sure the launcher has downloaded every file.

**2. Download the release.** On the [Releases](../../releases) page, download `Horizon-R36H-….zip` and extract it to any folder.

**3. Convert your Minecraft.** In the extracted folder:

- **Windows:** double-click `CONVERT-WINDOWS.bat`. If Windows warns that the file is unknown, choose *More info → Run anyway*.
- **Linux:** open a terminal in the folder and run `./convert-linux.sh`

It finds Minecraft by itself and finishes in a few minutes with the message **"Done!"**.

**4. Copy it to the card.** Turn the console off, put the SD card in your computer and copy the `ports` folder, found inside `sdcard`, to the **EASYROMS** partition. It merges with the `ports` folder already there. There are thousands of small files, so this takes a while. Eject the card safely.

**5. Play.** On the console, open **Ports → Horizon**.

Loading takes about 1 minute. To quit, press **SELECT + START**.

## Settings

The game comes tuned for the console: 3 chunks of render distance, 55% resolution and a 60 fps limit. To change these, use the game's own video settings menu.

- **4 chunks or more:** playable, but the fps drops in some places.
- **Picked a graphics preset (such as Ultra)?** The next time it opens, the port goes back to its own settings. To stop that, change `PROTECT_GRAPHICS=1` to `0` in `ports/Horizon.sh`.
- **Want less heat and more battery?** Change `FPS=60` to `FPS=30` in the same file.

Your worlds are in `ports/horizon/game`. Back up that folder from time to time.

## Crafting with the controller

Press **X** for a crafting screen made for controllers, like the old console editions. A crafting table opens it too.

| Button | What it does |
|---|---|
| D-pad | choose a recipe (left and right) and its variants (up and down) |
| A | craft one; hold it to keep crafting |
| L1 / R1 | change the category |
| L2 / R2 | special recipes, such as fireworks and dyes |
| B | go back |

A red border means you are missing materials. The classic inventory is still on **Y**. To turn the new screen off, use *Console Crafting* in the game's controller settings. The buttons follow the Xbox layout, so the letters printed on your console may differ.

This screen was made by [martipops](https://github.com/horizon-rust/horizon/pull/18627) for Horizon.

## Updating to a new version

From the new release, copy only `ports/Horizon.sh` and `ports/horizon/horizon-official`. Your worlds, settings and converted files keep working, unless the release notes say otherwise.

## Troubleshooting

| What you see | What to do |
|---|---|
| *Minecraft 26.3 was not found* | Open version 26.3 once in your launcher. If its folder is somewhere else, drag it onto the `.bat`, or on Linux run `./convert-linux.sh /path/to/folder`. |
| *Java 25 is needed* | With the official launcher, open the game once: it downloads the right Java. With another launcher, install [Java 25](https://adoptium.net/temurin/releases/?version=25). |
| *Missing … play 26.3 once* | Some game files are missing. Open 26.3 up to the menu and convert again. |
| The console says the game files are missing | The `ports/horizon/resources` folder on the card is empty. Repeat steps 3 and 4. |
| It froze while loading | Turn the console off and open the game again. The next start rebuilds what may have caused it. |
| Wrong textures or colours | Delete `ports/horizon/shader-cache.bin`. The game makes a new one. |

If that does not help, open an [issue](../../issues) with the file `ports/horizon/log.txt`, your console model and the system version.

## For developers

The code is Horizon's plus the changes for this port. [r36h/README.md](r36h/README.md) explains how to build it and make a release. The project's original README is in [README-HORIZON.md](README-HORIZON.md).

## Licence and notices

The code follows Horizon's licence, the [GNU LGPL 3.0 or later](LICENSE). The libraries used are listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). All credit for the game itself goes to the [Horizon team](https://github.com/horizon-rust/horizon/graphs/contributors), who are not affiliated with this port and do not support it.

**This is not an official Minecraft product. It is not approved by or associated with Mojang or Microsoft.** This repository and its releases contain no Minecraft files. Do not share the `resources` folder made by the converter: it contains game files.
