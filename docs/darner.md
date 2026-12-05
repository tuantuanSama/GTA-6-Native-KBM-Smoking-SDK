# Darner source integration / D 版源码接入

This is the D variant of the native keyboard/mouse source add-on. The existing V variant stays under `native-kbm/victory-*`. This directory does not contain a complete Darner checkout or a runnable game package.

本页对应 D 版原生键鼠源码。V 版继续保留在 `native-kbm/victory-*`，两个版本共用一个仓库。

## Source layout / 源码布局

| Directory | Purpose / 用途 |
|---|---|
| `native-kbm/darner-core/` | Binding state, context UI and plugin bridge / 绑定状态、场景界面与插件桥 |
| `native-kbm/darner-hle/gameinput/` | Native devices and bounded scene reads / 原生设备与有界场景读取 |
| `native-kbm/darner-game/prompts/` | Native prompt and keycap resolution / 原生提示和键帽解析 |
| `native-kbm/darner-loader/` | Verified native mouse hooks / 经过版本校验的原生鼠标挂钩 |
| `native-kbm/darner-gpu/host/` | Workbench rendering and Chinese labels / 工作台绘制与中文名称 |
| `native-kbm/darner-app/` | Adjacent input-package discovery / 相邻键鼠包发现 |
| `native-kbm/darner-plugin/` | Context hotkey plugin source / 场景改键插件源码 |
| `native-kbm/darner/` | Integration patch and source checksums / 接入补丁及源码校验清单 |

## Integrate / 合入源码

Use an external Darner source workspace. The integration tool checks every baseline file and module before writing anything. It rejects an unexpected upstream version or conflicting local changes. Existing source files are backed up in the target workspace. Running it again after a successful integration makes no further changes.

先准备独立的 Darner 源码工程。工具会先核对全部原始文件，版本不符或存在冲突时停止。默认命令只预览，加 `--apply` 才写入，并先备份原文件。重复执行不会重复打补丁。

Run the same preview and apply commands to upgrade an integrated workspace from a recognized overlay version. The manifest lists the accepted prior checksums and the tool backs up each file it replaces.

已接入旧版的工程也可用同样的预览和应用命令升级。工具依据清单核对旧版模块校验值，并备份将被替换的文件。

```powershell
# Replace this example with your own external Darner source directory.
$DarnerSource = 'C:\src\Darner'
python tools/integrate_darner.py $DarnerSource
python tools/integrate_darner.py $DarnerSource --apply

# Run from a Visual Studio developer PowerShell with the Rust MSVC toolchain.
.\tools\build.ps1 -Variant D -DarnerRoot $DarnerSource -Mode check
.\tools\build.ps1 -Variant D -DarnerRoot $DarnerSource -Mode build
.\tools\build.ps1 -Variant D -Mode plugin -OutputRoot 'C:\build\native-kbm-darner'
```

The original `-VictoryRoot` commands retain the V build. The Darner build produces `darner-context-hotkey.dll`; the versioned plugin ABI is shared with the V implementation.

原有 `-VictoryRoot` 构建方式保持可用。D 版插件输出名为 `darner-context-hotkey.dll`，版本化插件接口保留兼容性。

## Local runtime data / 本地运行数据

Builds and synthetic unit tests do not need game-derived tables. At runtime, native input requires a separately prepared local package next to `darner.exe`:

- `native-kbm/phone-ui/native-kbm.blake3` and the files it verifies;
- `native-kbm/plugins/darner-context-hotkey.dll`;
- locally generated context-action and script-prompt metadata.

The prompt binding index is read from the verified local package. It is required when installing native prompts and is never embedded in this source distribution. No game assets, extracted tables, saves, personal configuration, vendor DLLs or executable builds are published here. Existing binding tools remain shared under `bindings/` and `tools/`.

编译和合成测试不需要游戏派生表。实际运行仍需在本地准备原生资源包、插件和元数据；提示绑定索引由已校验的本地包提供，本仓库不内嵌该表，也不发布资源、存档、个人配置、第三方 DLL 或编译产物。资源要求见 [asset policy](asset-policy.md)。

Direct Darner startup discovers the adjacent input package without forcing display settings. Configure game and save locations through your own Darner configuration. Player bindings remain in the runtime's user settings directory.

直接启动 Darner 时自动发现相邻键鼠包，不强制画面设置。游戏、存档路径使用用户自己的配置，已有改键仍保存在运行器用户设置目录。

## Verification / 验证

```powershell
python -m unittest discover -s tools -p 'test_integrate_darner.py'
# Run these in the integrated external Darner workspace:
cargo test --locked -p darner-game --lib prompts::native::tests -- --test-threads=1
cargo test --locked -p darner-hle --lib modules::lifecycle:: -- --test-threads=1
cargo test --locked -p darner-hle --lib modules::gameinput::native_devices:: -- --test-threads=1
cargo test --locked -p darner-gpu --lib host::context_panel::tests -- --test-threads=1
```

The source includes title-window input forwarding and Chinese workbench labels. Automated tests do not certify every gameplay action. Current repair priorities are on-foot controls, item/environment interactions and scene identification; further map and minigame work is deferred. Do not infer complete gameplay support from a source integration or build.

本版包含游戏窗口输入转发和工作台中文标签修正。自动化测试不能替代每项动作的实机验收。当前优先处理徒步、物品环境互动与场景确认，地图和小游戏的新增修复暂缓。