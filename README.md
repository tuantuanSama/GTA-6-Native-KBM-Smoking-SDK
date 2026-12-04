# Smoking-SDK

原生键鼠、场景识别和改键工作台源码。

- `runner/`：Rust 运行器、输入桥和改键插件。
- `launcher/`：WPF 启动器。
- `bindings/`：绑定配置、键帽工具和测试。
- `tools/`：构建与打包脚本。

Windows 构建需要 Rust MSVC 工具链和 Visual Studio C++ Build Tools。在开发者 PowerShell 中运行 `./tools/build.ps1 -Mode build`；启动器运行 `./launcher/build.ps1 -Output ./launcher.exe`。Python 依赖见 `requirements.txt`，运行工具前将 `bindings` 加入 `PYTHONPATH`。

运行器原有许可见 `runner/LICENSE`；BCPack 常量表说明见 `runner/docs/asset-policy.md`。游戏资源需自行提供。
