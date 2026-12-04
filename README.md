<div align="center">

# Smoking-SDK

**Native Keyboard & Mouse (KBM) Companion Add-on for [VIctory](runner/README.md)**

![Platform](https://img.shields.io/badge/Platform-Windows%20x64-0078D6?style=flat-square&logo=windows)
![Status](https://img.shields.io/badge/Status-Work%20in%20Progress-orange?style=flat-square)
![Upstream](https://img.shields.io/badge/Add--on%20for-VIctory-6E40C9?style=flat-square)
![Rust](https://img.shields.io/badge/Runner-Rust%20MSVC-DEA584?style=flat-square&logo=rust)
![Python](https://img.shields.io/badge/Bindings-Python%203-3776AB?style=flat-square&logo=python)

</div>

### Architecture

<div align="center">

![Smoking-SDK Runtime Architecture](docs/architecture.gif)

</div>

---

### Overview

**Smoking-SDK** is a companion repository built on top of the **[VIctory](runner/README.md)** runtime, providing **Native Keyboard & Mouse (KBM)** input bridging, context-aware scene detection, keycap atlas tooling, and an in-game keybinding workbench on Windows.

> **Status: Work in Progress** — This project is under active development and not yet complete; additional scene mappings, edge cases, and live-title verifications are still ongoing.
>
> **Launcher Compatibility**: This repository provides the core runtime and source tooling only. It works with any `VIctory`-based launcher, derivative, or script (such as `coolfox`, custom `.cmd` launchers, or other `VIctory` frontends) as long as it runs the compiled `victory.exe` with `victory.toml` (or `VICTORY_GAME_DIR`) pointing to your game directory. It does **not** apply to unrelated emulators outside `VIctory`.

### Repository Structure

| Directory | Description |
|---|---|
| `runner/` | VIctory Rust runtime, native input bridge, and keybinding plugins |
| `bindings/` | Context-specific binding overrides, keycap tools, and verification tests |
| `tools/` | Build, staging, and package verification scripts |

### Usage (Workbench)

- **Open / Close Workbench**: Press the **mouse side button** in-game.
- **Navigate & Remap**: Use **Arrow keys** + **Enter** to select an action, enter key capture, and press the new key to remap.

### Progress & Roadmap

- **Completed**: `96` native KBM action mappings imported across core on-foot, vehicle, wheel, menu, and minigame contexts.
- **In Progress**: Completing the remaining `333` default mapping gaps (including analog axes, gestures, and conditional inputs) and finalizing live wheel hotkey remapping (`U` / `V`).

### Prerequisites & Build (Windows)

- **Rust MSVC toolchain** & **Visual Studio C++ Build Tools**
- **Python 3** with dependencies from `requirements.txt`

Run in **Developer PowerShell for VS**:

```powershell
# 1. Install Python dependencies and add bindings to PYTHONPATH
pip install -r requirements.txt
$env:PYTHONPATH = "$PWD\bindings;$env:PYTHONPATH"

# 2. Build the runner & stage bindings
./tools/build.ps1 -Mode build
```

### License & Asset Policy

- Upstream VIctory runner license: [`runner/LICENSE`](runner/LICENSE)
- BCPack constant table & asset policy: [`runner/docs/asset-policy.md`](runner/docs/asset-policy.md)
- **Disclaimer**: This repository contains source code and tooling only. Game binaries and game assets are **not** included and must be provided by the user.
