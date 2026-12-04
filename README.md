<div align="center">

# VIctory · Smoking-SDK

**Native Keyboard & Mouse (KBM) & Workbench Source Add-on for [VIctory](https://github.com/tuantuanSama/GTA-6-Native-KBM-Smoking-SDK)**

![Platform](https://img.shields.io/badge/Platform-Windows%20x64-0078D6?style=flat-square&logo=windows)
![Status](https://img.shields.io/badge/Status-Work%20in%20Progress-orange?style=flat-square)
![Upstream](https://img.shields.io/badge/Add--on%20for-VIctory-6E40C9?style=flat-square)
![Rust](https://img.shields.io/badge/Core-Rust-DEA584?style=flat-square&logo=rust)
![Python](https://img.shields.io/badge/Bindings-Python%203-3776AB?style=flat-square&logo=python)

</div>

### Architecture

<div align="center">

![Smoking-SDK Runtime Architecture](docs/architecture.gif)

</div>

---

### Overview

**Smoking-SDK** is a lightweight, source-only add-on repository for **VIctory**-based runtimes, containing only our **Native Keyboard & Mouse (KBM)** input bridge, context-aware scene detection, keycap atlas tooling, and in-game keybinding workbench source code (without unrelated emulator/HDR/launcher bloat).

> **Status: Work in Progress** — This project is under active development and not yet complete; additional scene mappings, edge cases, and live-title verifications are still ongoing.
>
> **Compatibility**: Designed as a source add-on for `VIctory` and its derivatives (such as `coolfox` or other `VIctory`-based forks). Integrate `native-kbm/` into your `VIctory` source tree before building. It does **not** apply to unrelated emulators outside `VIctory`.

### Repository Structure

| Directory | Description |
|---|---|
| `native-kbm/` | Core Rust modules for native KBM input, context UI, wheel/drive/reviewed hotkeys, and workbench overlay (`victory-core`, `victory-loader`, `victory-game`, `victory-gpu`, `victory-app`) |
| `bindings/` | Context-specific binding overrides, keycap tools, and verification tests |
| `tools/` | Binding staging, catalog generation, and package verification scripts |
| `bindings.ini` | Default keybinding configuration template |

### Integration into VIctory

Map the files from `native-kbm/` into your `VIctory` workspace crates:

| Source in `native-kbm/` | Target in `VIctory` |
|---|---|
| `native-kbm/victory-core/*` | `crates/victory-core/src/` |
| `native-kbm/victory-loader/scarlett_mouse.rs` | `crates/victory-loader/src/scarlett_mouse.rs` |
| `native-kbm/victory-game/prompts/native.rs` | `crates/victory-game/src/prompts/native.rs` |
| `native-kbm/victory-gpu/host/*` | `crates/victory-gpu/src/host/` |
| `native-kbm/victory-app/run.rs` | `apps/victory/src/run.rs` |

### Usage (Workbench)

- **Open / Close Workbench**: Press the **mouse side button** in-game.
- **Navigate & Remap**: Use **Arrow keys** + **Enter** to select an action, enter key capture, and press the new key to remap.

### Progress & Roadmap

- **Overall Progress**: **96 / 429** native KBM actions completed (~22.4%).
- **Completed**: 96 native KBM action mappings imported across core on-foot, vehicle, wheel, menu, and minigame contexts.
- **In Progress**: 333 default mapping gaps remaining (including analog axes, gestures, and conditional inputs) and finalizing live wheel hotkey remapping (U / V).

### Python Tooling Setup

```powershell
pip install -r requirements.txt
$env:PYTHONPATH = "$PWD\bindings;$env:PYTHONPATH"
```

### License & Asset Policy

- License: [`LICENSE`](LICENSE)
- Asset policy: [`docs/asset-policy.md`](docs/asset-policy.md)
- **Disclaimer**: This repository contains Native KBM source code and tooling only. Game binaries and game assets are **not** included and must be provided by the user.
