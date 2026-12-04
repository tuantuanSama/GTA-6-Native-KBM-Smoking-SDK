<div align="center">

# Smoking-SDK

**Native Keyboard & Mouse (KBM) Input Bridge, Context Detection & Keybinding Workbench**  
**原生键鼠输入桥接、场景识别与热改键工作台源码**

![Platform](https://img.shields.io/badge/Platform-Windows%20x64-0078D6?style=flat-square&logo=windows)
![Status](https://img.shields.io/badge/Status-Work%20in%20Progress-orange?style=flat-square)
![Rust](https://img.shields.io/badge/Runner-Rust%20MSVC-DEA584?style=flat-square&logo=rust)
![Python](https://img.shields.io/badge/Bindings-Python%203-3776AB?style=flat-square&logo=python)
![WPF](https://img.shields.io/badge/Launcher-C%23%20WPF-512BD4?style=flat-square&logo=dotnet)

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

**Smoking-SDK** is a modular source repository for **Native Keyboard & Mouse (KBM)** input bridging, context-aware scene detection, keycap atlas tooling, and an in-game keybinding workbench on Windows, built as a **Native KBM derivative on top of the [VIctory](runner/README.md) runtime**.

> **Status: Work in Progress** — This project is still under active development and not yet completely finished; some bindings, edge cases, and scenes are still being completed and verified.
>
> **Launcher Compatibility**: You can launch the included `victory.exe` runtime from `launcher.exe` or any other frontend/launcher (`.cmd` scripts, Playnite, Steam, etc.) as long as `victory.toml` (or `VICTORY_GAME_DIR`) points to your game directory. It does **not** apply to completely different emulators/compatibility layers outside `VIctory`.

### Repository Structure

| Directory | Description |
|---|---|
| `runner/` | Rust runtime, native input bridge, and keybinding plugins |
| `launcher/` | C# WPF desktop launcher (`Launcher.cs`, `Panel.xaml`, etc.) |
| `bindings/` | Context-specific binding overrides, keycap tools, and verification tests |
| `tools/` | Build, staging, and package verification scripts |

### Usage (Workbench)

- **Open / Close Workbench**: Press the **mouse side button** in-game.
- **Navigate & Remap**: Use **Arrow keys** + **Enter** to select an action, enter key capture, and press the new key to remap.

### Progress & Roadmap

- **Verified offline**: `103` native KBM action mappings in the latest candidate; the installed baseline contains `96`. Candidate additions still need live gameplay checks.
- **In Progress**: Completing the remaining `326` default mapping gaps (including analog axes, gestures, and conditional inputs). Wheel hotkey remapping (`U` / `V`) requires a matching resource build and remains off by default.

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

# 3. Build the WPF launcher
./launcher/build.ps1 -Output ./launcher.exe
```

### License & Asset Policy

- Upstream runner license: [`runner/LICENSE`](runner/LICENSE)
- BCPack constant table & asset policy: [`runner/docs/asset-policy.md`](runner/docs/asset-policy.md)
- **Disclaimer**: This repository contains source code and tooling only. Game binaries and game assets are **not** included and must be provided by the user.

---

<a name="简体中文"></a>

## 简体中文

### 项目简介

**Smoking-SDK** 是基于 **[VIctory](runner/README.md) 运行器** 开发的**原生键鼠（Native KBM）输入桥接、场景上下文识别、键帽图集工具与热改键工作台**衍生分支源码仓库。

> **当前状态：持续开发中（尚未彻底完善）** — 本项目仍在积极迭代完善中，部分场景键位映射、边界情况及实机验证仍在持续补全。
>
> **启动器兼容性**：除了自带的 `launcher.exe`，也可以用其他第三方启动器或脚本（如 `.cmd` 批处理、Playnite、Steam 等）来拉起本仓库编译出的 `victory.exe`（只需在 `victory.toml` 或环境变量 `VICTORY_GAME_DIR` 中指定游戏目录）；但**不能**直接套用到 `VIctory` 之外的完全不同的模拟器/兼容层上。

### 目录结构

| 目录 | 说明 |
|---|---|
| `runner/` | Rust 运行器、原生输入桥接与改键插件 |
| `launcher/` | C# WPF 桌面启动器（`Launcher.cs`、`Panel.xaml` 等） |
| `bindings/` | 分场景键位覆盖配置、键帽工具与校验测试 |
| `tools/` | 构建、打包与校验脚本 |

### 使用说明（工作台）

- **呼出 / 关闭工作台**：游戏内按 **鼠标侧键**。
- **选择与热改键**：使用 **方向键 + Enter** 选中动作并进入按键捕获，按下新按键即可完成改键。

### 当前进度与路线图

- **离线验证**：最新候选累计补入 **103 项** 原生键鼠动作映射；现装基线为 **96 项**。候选新增项仍待实际游戏操作验证。
- **进行中**：持续补齐剩余 **326 项** 默认映射缺口（含摇杆轴、手势及条件输入）。装备轮盘热改键（`U` / `V`）需要配套资源构建，默认保持关闭。

### 环境要求与构建步骤（Windows）

- **Rust MSVC 工具链** 与 **Visual Studio C++ Build Tools**
- **Python 3**（依赖见 `requirements.txt`）

在 **Visual Studio 开发者 PowerShell** 中运行：

```powershell
# 1. 安装 Python 依赖，并将 bindings 加入 PYTHONPATH
pip install -r requirements.txt
$env:PYTHONPATH = "$PWD\bindings;$env:PYTHONPATH"

# 2. 构建运行器与键位配置
./tools/build.ps1 -Mode build

# 3. 构建 WPF 启动器
./launcher/build.ps1 -Output ./launcher.exe
```

### 许可与资源声明

- 运行器原有许可见 [`runner/LICENSE`](runner/LICENSE)
- BCPack 常量表与资源规范见 [`runner/docs/asset-policy.md`](runner/docs/asset-policy.md)
- **免责声明**：本仓库仅包含源码与构建工具，**不包含任何游戏本体或游戏资产**，游戏资源需自行提供。
