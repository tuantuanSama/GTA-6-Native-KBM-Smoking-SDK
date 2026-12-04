<div align="center">

# VIctory · Smoking-SDK

**Native Keyboard & Mouse (KBM) & Workbench Source Add-on for VIctory**  
**VIctory 原生键鼠与热改键工作台源码附属仓库**

![Platform](https://img.shields.io/badge/Platform-Windows%20x64-0078D6?style=flat-square&logo=windows)
![Status](https://img.shields.io/badge/Status-Work%20in%20Progress-orange?style=flat-square)
![Upstream](https://img.shields.io/badge/Add--on%20for-VIctory-6E40C9?style=flat-square)
![Rust](https://img.shields.io/badge/Core-Rust-DEA584?style=flat-square&logo=rust)
![Python](https://img.shields.io/badge/Bindings-Python%203-3776AB?style=flat-square&logo=python)

[English](#english) · [简体中文](#简体中文)

</div>

### Architecture / 运行流程

<div align="center">

![Smoking-SDK Runtime Architecture](docs/architecture.gif)

</div>

---

<a name="english"></a>

## English

### Overview

**Smoking-SDK** is a lightweight, source-only add-on repository for **VIctory**-based runtimes, containing only our **Native Keyboard & Mouse (KBM)** input bridge, context-aware scene detection, keycap atlas tooling, and in-game keybinding workbench source code (without unrelated emulator/HDR/launcher bloat).

> **True Native Game-Level Input (Not Windows-Level Emulation)**: Unlike external Windows-level tools that merely simulate virtual Xbox controller sticks/buttons from keyboard and mouse, this project hooks directly into the game's native input actions, context states, and in-game keycap prompts.
>
> **Status: Work in Progress** — This project is under active development and not yet complete; additional scene mappings, edge cases, and live-title verifications are still ongoing.
>
> **Compatibility**: This repository provides the core runtime and source tooling only. It works with any `VIctory`-based launcher, derivative, or script (such as `coolfox`, custom `.cmd` launchers, or other `VIctory` frontends) as long as it runs the compiled `victory.exe` with `victory.toml` (or `VICTORY_GAME_DIR`) pointing to your game directory. It does **not** apply to unrelated emulators outside `VIctory`.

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

- **Open / Close Workbench**: Press the **mouse side button** when you are **near an in-game interaction prompt** (only activates while an interaction prompt is present).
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

---

<a name="简体中文"></a>

## 简体中文

### 项目简介

**Smoking-SDK** 是面向 **VIctory** 运行器的轻量级纯源码附属仓库，仅保留我们编写的**原生键鼠（Native KBM）输入桥接、场景上下文识别、键帽图集工具与热改键工作台核心源码**（不包含无关的模拟器本体、HDR 或启动器杂项）。

> **游戏直接的原生级映射（非 Windows 层面模拟手柄）**：不同于在 Windows 系统外层把键鼠硬模拟成虚拟 Xbox 手柄或宏映射，本项目直接接入游戏底层的原生动作、场景状态与游戏内键帽提示。
>
> **当前状态：持续开发中（尚未彻底完善）** — 本项目仍在积极迭代完善中，部分场景键位映射、边界情况及实机验证仍在持续补全。
>
> **兼容性说明**：本仓库仅提供核心输入桥与工具源码。只要是基于 `VIctory` 的启动器、衍生分支或脚本（如 `coolfox`、自定义 `.cmd` 启动器等），将 `native-kbm/` 合入对应 `VIctory` 源码编译并在 `victory.toml`（或 `VICTORY_GAME_DIR`）中指向游戏目录即可使用；**不适用于** `VIctory` 之外的其他不相关模拟器。

### 目录结构

| 目录 | 说明 |
|---|---|
| `native-kbm/` | 原生键鼠输入、上下文界面、轮盘/驾驶/动作热改键与工作台 Rust 核心源码（`victory-core`、`victory-loader`、`victory-game`、`victory-gpu`、`victory-app`） |
| `bindings/` | 分场景键位覆盖配置、键帽工具与校验测试 |
| `tools/` | 键位打包、目录生成与校验脚本 |
| `bindings.ini` | 默认按键绑定配置模板 |

### 合入 VIctory 源码对照表

将 `native-kbm/` 下的文件按以下路径放入 `VIctory` 工程对应目录中编译：

| `native-kbm/` 中的源码 | `VIctory` 目标路径 |
|---|---|
| `native-kbm/victory-core/*` | `crates/victory-core/src/` |
| `native-kbm/victory-loader/scarlett_mouse.rs` | `crates/victory-loader/src/scarlett_mouse.rs` |
| `native-kbm/victory-game/prompts/native.rs` | `crates/victory-game/src/prompts/native.rs` |
| `native-kbm/victory-gpu/host/*` | `crates/victory-gpu/src/host/` |
| `native-kbm/victory-app/run.rs` | `apps/victory/src/run.rs` |

### 使用说明（工作台）

- **呼出 / 关闭工作台**：必须在**靠近有互动提示的时候**按下**鼠标侧键**才管用（仅在出现互动提示时触发）。
- **选择与热改键**：使用 **方向键 + Enter** 选中动作并进入按键捕获，按下新按键即可完成改键。

### 当前进度与路线图

- **总体进度**：已完成 **96 / 429** 项原生键鼠动作（约 22.4%）。
- **已完成**：已补入 96 项原生键鼠动作映射，覆盖步行、载具、轮盘、菜单与小游戏等核心场景。
- **进行中**：剩余 333 项默认映射缺口（含摇杆轴、手势及条件输入），并正在完善装备轮盘热改键（U / V）。

### Python 工具环境配置

```powershell
pip install -r requirements.txt
$env:PYTHONPATH = "$PWD\bindings;$env:PYTHONPATH"
```

### 许可与资源声明

- 开源许可：[`LICENSE`](LICENSE)
- 资源规范：[`docs/asset-policy.md`](docs/asset-policy.md)
- **免责声明**：本仓库仅包含原生键鼠源码与构建工具，**不包含任何游戏本体或游戏资产**，游戏资源需自行提供。
