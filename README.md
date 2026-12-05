<div align="center">

# VIctory / Darner · Smoking-SDK

**Native Keyboard & Mouse (KBM) & Workbench Source Add-on for VIctory and Darner**<br>
**VIctory / Darner 原生键鼠与热改键工作台源码附属仓库**

![Platform](https://img.shields.io/badge/Platform-Windows%20x64-0078D6?style=flat-square&logo=windows)
![Status](https://img.shields.io/badge/Status-Work%20in%20Progress-orange?style=flat-square)
![Upstream](https://img.shields.io/badge/Add--on%20for-VIctory%20%2B%20Darner-6E40C9?style=flat-square)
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

**Smoking-SDK** is a lightweight, source-only add-on repository for **VIctory (V)** and **Darner (D)** runtimes, providing our **Native Keyboard & Mouse (KBM)** input bridge, context-aware scene detection, keycap atlas tooling, and in-game keybinding workbench source code.

> **True Native Game-Level Input (Not Windows-Level Emulation)**: Unlike external Windows-level tools that merely simulate virtual Xbox controller sticks/buttons from keyboard and mouse, this project hooks directly into the game's native input actions, context states, and in-game keycap prompts.
>
> **Status: Work in Progress** — This project is under active development and not yet complete; additional scene mappings, edge cases, and live-title verifications are still ongoing.
>
> **Compatibility**: Works with any VIctory-based fork, launcher, or derivative (such as coolfox, Darner, or custom scripts) after integrating the matching V or D source modules into the runtime. V uses `victory.toml` (or `VICTORY_GAME_DIR`); D uses its own Darner configuration. See the version-specific integration instructions below. Does **not** apply to unrelated emulators.

### Runtime variants

| Variant | Source | Integration |
|---|---|---|
| V — VIctory | `native-kbm/victory-*` | Existing VIctory integration below |
| D — Darner | `native-kbm/darner-*` | [Darner source integration](docs/darner.md) |

Both variants live in this repository and share the existing binding tools. Darner has its own source modules, integrity-checked integration patch, and build entry. The D source includes game-window keyboard/mouse forwarding, context recognition, and Chinese workbench labels. The mapping figures below describe the V baseline; gameplay validation remains separate for each variant.

### Repository Structure

| Directory | Description |
|---|---|
| `native-kbm/victory-*` | Existing V runtime input, context, prompt, workbench, and plugin source modules |
| `native-kbm/darner-*` | D runtime input, context, prompt, workbench, startup, and plugin source modules |
| `native-kbm/darner/` | Darner integration patch and source checksum manifest |
| `docs/` | [Darner integration and verification](docs/darner.md) and asset policy |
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

- **Open / Close Workbench**: Press the **configured hotkey** when you are **near an in-game interaction prompt** (only activates while an interaction prompt is present).
- **Navigate & Remap**: Use **Arrow keys** + **Enter** to select an action, enter key capture, and press the new key to remap.

### Progress & Roadmap

- **V baseline**: **96 / 429** default mapping gaps filled (~22.4%); **333** remain, including analog axes, gestures, and conditional inputs. These are mapping counts, not a count of fully verified gameplay actions.
- **D source**: Separate native KBM modules, game-window input forwarding, Chinese workbench labels, checked integration, and V/D build selection are included. [Integration and test commands](docs/darner.md).
- **Current priorities**: On-foot movement and combat, item/environment interactions, scene identification, and prompt/remap synchronization. The drop/put-down prompt and actual item action still need gameplay confirmation.
- **Deferred**: Further map and minigame work. Remap save/restore, press/release behavior, wheel hotkeys (U / V), and uncommon scenes still require gameplay verification.

### Python Tooling Setup

```powershell
pip install -r requirements.txt
$env:PYTHONPATH = "$PWD\bindings;$env:PYTHONPATH"
```

### Required Runtime Resources (Not Included in Git)

Per [`docs/asset-policy.md`](docs/asset-policy.md), this repository is **source & config only**—it does **not** ship game-derived `.rpf` archives (~459 MB), compiled binaries, or third-party SDK DLLs. To run Native KBM in-game, you must prepare the following locally next to your runner (`darner.exe` or `VIctory`):

1. **Game Files (`game_dir`)**: Your own local game directory, configured in `darner.toml` (D) or `victory.toml` / `VICTORY_GAME_DIR` (V).
2. **Local Native KBM Resource Package (`native-kbm/`)**:
   - `native-kbm/phone-ui/`: Locally generated/patched `data-native-*.rpf`, keycap icon atlas (`input-icons-*.gfx`), `key-bindings-*.tsv`, and `native-kbm.blake3` manifest (built from your own `game_dir` assets, never stored in Git).
   - `native-kbm/plugins/`: Compiled context-hotkey plugin (`darner-context-hotkey.dll` for D) along with `context-actions.tsv` and `script-hud.tsv`.
3. **Runner & Runtime Dependencies**: Built runner executable (`darner.exe` / `VIctory`), `runtime/`, and `nvidia-sdk/` (when using NVIDIA features).

> - **One-Click Local Generation (Recommended)**: Instead of downloading a 459 MB `.rpf`, run [`tools/patch_native_kbm_rpf.py`](tools/patch_native_kbm_rpf.py) against your own `data.rpf` (automatically fetches the ~2.16 MB patch from [Release `v0.1.0-native-kbm-patch`](https://github.com/tuantuanSama/GTA-6-Native-KBM-Smoking-SDK/releases/tag/v0.1.0-native-kbm-patch)):
>   ```powershell
>   python tools/patch_native_kbm_rpf.py apply --game-dir "D:\path\to\game_dir" --output "."
>   ```
> - **Contributors / Builders**: Follow [`docs/darner.md`](docs/darner.md) (`tools/integrate_darner.py` and `tools/build.ps1`) to compile the plugin and stage your local package with `tools/stage-reviewed-bindings.py` and `tools/verify-reviewed-package.py`.
> - **End Users**: After generating `native-kbm/` and placing it next to your runner, update `game_dir` and `data_dir` in `darner.toml` (or `victory.toml`) to match your PC paths.

### License & Asset Policy

- License: [`LICENSE`](LICENSE)
- Asset policy: [`docs/asset-policy.md`](docs/asset-policy.md)
- **Disclaimer**: This repository contains Native KBM source code and tooling only. Game binaries and game assets are **not** included and must be provided by the user.

---

<a name="简体中文"></a>

## 简体中文

### 项目简介

**Smoking-SDK** 是面向 **VIctory（V 版）和 Darner（D 版）** 运行器的轻量级纯源码附属仓库，提供**原生键鼠（Native KBM）输入桥接、场景上下文识别、键帽图集工具与热改键工作台核心源码**。

> **游戏直接的原生级映射（非 Windows 层面模拟手柄）**：不同于在 Windows 系统外层把键鼠硬模拟成虚拟 Xbox 手柄或宏映射，本项目直接接入游戏底层的原生动作、场景状态与游戏内键帽提示。
>
> **当前状态：持续开发中（尚未彻底完善）** — 本项目仍在积极迭代完善中，部分场景键位映射、边界情况及实机验证仍在持续补全。
>
> **兼容性说明**：支持任意基于 VIctory 的衍生分支或启动器（如 coolfox、Darner 或自定义脚本），将 `native-kbm/` 合入对应运行器源码编译并在配置中指向游戏目录即可使用；**不适用于** VIctory 之外的不相关模拟器。

### V／D 两套源码

| 版本 | 源码位置 | 接入方式 |
|---|---|---|
| V — VIctory | `native-kbm/victory-*` | 沿用下方 VIctory 接入说明 |
| D — Darner | `native-kbm/darner-*` | [Darner 源码接入说明](docs/darner.md) |

V／D 两个版本放在同一个仓库，共用现有绑定工具。D 版提供独立源码模块、带校验的接入补丁和构建入口，包含游戏窗口键鼠消息转发、场景识别及工作台中文标签修正。下方映射数字保留 V 版基线，两版分别记录实机验证进度。

### 目录结构

| 目录 | 说明 |
|---|---|
| `native-kbm/victory-*` | 原有 V 版输入、场景、提示、工作台和插件源码 |
| `native-kbm/darner-*` | D 版输入、场景、提示、工作台、启动接入和插件源码 |
| `native-kbm/darner/` | Darner 接入补丁与源码校验清单 |
| `docs/` | [Darner 接入与验证说明](docs/darner.md)及资源规范 |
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

- **呼出 / 关闭工作台**：必须在**靠近有互动提示的时候**按下**呼出按键**才管用（仅在出现互动提示时触发）。
- **选择与热改键**：使用 **方向键 + Enter** 选中动作并进入按键捕获，按下新按键即可完成改键。

### 当前进度与路线图

- **V 版基线**：已补入 **96 / 429** 项默认映射（约 22.4%），剩余 **333** 项，包含摇杆轴、手势及条件输入。这是映射补入数量，不能等同于已完整实机验收的动作数量。
- **D 版源码**：已加入独立原生键鼠模块、游戏窗口输入转发、工作台中文标签、带校验的接入工具及 V／D 构建选择。[接入和测试命令](docs/darner.md)。
- **当前优先级**：徒步移动与战斗、物品和环境互动、场景识别，以及提示与改键同步。“放下”的键帽与实际持物动作仍需实机确认。
- **暂缓与待验证**：地图和小游戏的后续修复暂缓；改键保存和恢复、按下与松开、装备轮盘热改键（U / V）及低频场景继续进行实机验证。

### Python 工具环境配置

```powershell
pip install -r requirements.txt
$env:PYTHONPATH = "$PWD\bindings;$env:PYTHONPATH"
```

### 运行所需本地资源（仓库内不包含）

依据 [`docs/asset-policy.md`](docs/asset-policy.md)，本仓库仅存放**源码、键位配置与构建脚本**，**不包含**约 459 MB 的游戏派生 `.rpf` 资源包、编译好的可执行文件或第三方 DLL。若要在游戏内实际运行原生键鼠，还需在本地运行器（`darner.exe` 或 `VIctory`）同级目录准备以下资源：

1. **游戏本体目录（`game_dir`）**：用户自行提供的本地游戏目录，并在 `darner.toml`（D 版）或 `victory.toml` / `VICTORY_GAME_DIR`（V 版）中配置路径。
2. **本地原生键鼠资源包（`native-kbm/`）**：
   - `native-kbm/phone-ui/`：基于你本地游戏本体生成/打补丁得到的 `data-native-*.rpf`、键帽图标（`input-icons-*.gfx`）、`key-bindings-*.tsv` 与 `native-kbm.blake3` 校验文件（不直接上传至 Git）。
   - `native-kbm/plugins/`：编译产出的场景热改键插件（D 版为 `darner-context-hotkey.dll`），以及 `context-actions.tsv`、`script-hud.tsv`。
3. **运行器与依赖环境**：编译好的运行器主程序（`darner.exe` / `VIctory`）、`runtime/` 以及 `nvidia-sdk/`（启用 N 卡特性时）。

> - **一键本地生成键鼠资源包（推荐）**：无需下载 459 MB 整包，直接运行 [`tools/patch_native_kbm_rpf.py`](tools/patch_native_kbm_rpf.py)（会自动从 [Release `v0.1.0-native-kbm-patch`](https://github.com/tuantuanSama/GTA-6-Native-KBM-Smoking-SDK/releases/tag/v0.1.0-native-kbm-patch) 拉取约 **2.16 MB** 的差分补丁，并基于你本机游戏目录里的原版 `data.rpf` 在本地还原整套 `native-kbm/`）：
>   ```powershell
>   python tools/patch_native_kbm_rpf.py apply --game-dir "D:\你的游戏目录" --output "."
>   ```
> - **参与开发 / 自行构建**：按 [Darner 源码接入说明](docs/darner.md) 执行 `tools/integrate_darner.py` 和 `tools/build.ps1` 编译插件，并使用 `tools/stage-reviewed-bindings.py`、`tools/verify-reviewed-package.py` 在本地生成和校验资源包。
> - **普通玩家 / 协作者**：生成 `native-kbm/` 并放到运行器同级目录后，记得将 `darner.toml`（或 `victory.toml`）里的 `game_dir` 和 `data_dir` 改为你本机的实际路径。

### 许可与资源声明

- 开源许可：[`LICENSE`](LICENSE)
- 资源规范：[`docs/asset-policy.md`](docs/asset-policy.md)
- **免责声明**：本仓库仅包含原生键鼠源码与构建工具，**不包含任何游戏本体或游戏资产**，游戏资源需自行提供。
