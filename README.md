# SolarSwitch

![Version](https://img.shields.io/badge/version-1.0.1-blue)
![License](https://img.shields.io/badge/license-MIT-green)
![Platform](https://img.shields.io/badge/platform-Windows%2010%2F11%20x64-0078D4)
![Stack](https://img.shields.io/badge/built%20with-Rust%20%2B%20Win32-DEA584)
![Binary](https://img.shields.io/badge/binary-~600%20KB-brightgreen)

<p align="center">
  <img src="docs/poster.jpg" alt="SolarSwitch Poster" width="100%" />
</p>

轻量、原生、低占用的 Windows 10/11 深浅色模式自动切换工具（Rust + 纯 Win32）。

依据本地日出日落时间自动切换系统与应用主题，内置 GPU 负载避让、锁屏跳过、手动接管识别，以及绿色便携与安装版双形态支持。

> 当前界面、通知与安装向导语言：简体中文

---

## 核心卖点

### 1. 纯原生编译，极小体积与低驻留开销
- **无额外运行时**：仅依赖 `windows-sys`、`serde` 与 `serde_json`，无需 .NET、Electron 或 WebView2。
- **轻量交付**：`SolarSwitch.exe` 单文件与 `SolarSwitch-Setup.exe` 安装包均在数百 KB 级别，随拿随用。
- **低功耗驻留**：基于 Win32 消息循环与精确 `SetTimer` 调度，不做后台高频轮询；托盘图标与悬停提示做状态签名去重，空闲后调用 `SetProcessWorkingSetSize` 收缩工作集。
- **COM 隔离同步**：需要调用 `IThemeManager2` 同步主题文件时，通过独立短生命周期子进程（`--sync-theme-com`）执行并立即退出，避免 COM/WinRT DLL 与 RPC 线程池常驻托盘进程。

### 2. 不止改注册表的原生 Windows 同步
- 独立控制 **应用主题**（`AppsUseLightTheme`）与 **系统主题**（`SystemUsesLightTheme`）。
- 可选同步当前 `.theme` 文件中的 `[VisualStyles]` 与鼠标指针配置，并在延迟窗口（默认 `1200ms`）后二次广播 `ImmersiveColorSet` 与 `WM_THEMECHANGED`，改善任务栏与资源管理器偶发同步延迟。
- 支持日间/夜间自定义鼠标指针方案切换（可在托盘右键「光标切换」二级菜单直接读取系统已有方案并一键选用写回）。

### 3. 离线日出日落计算与零配置上手
- 内置天文算法计算当日精确日出（切浅色）与日落（切深色）时间，支持分钟级前后偏移（`SunriseOffsetMin` / `SunsetOffsetMin`），跨午夜周期状态保持稳定。
- 首次运行无配置时：自动尝试继承原版 AutoDarkMode 的 `%APPDATA%\AutoDarkMode\location_data.yaml` 坐标；若无旧配置，则按本地时区经线估算默认坐标，无网即可运行；开启 `RefreshLocationOnStartup` 后会在启动时通过 Windows 定位服务刷新经纬度。

### 4. 智能避让，不打断当前工作
- **多 GPU 负载避让**：通过 Windows PDH 性能计数器（`\GPU Engine(*)\Utilization Percentage`）按 `LUID + 引擎类型` 聚合峰值（避免多显卡数值误累加）。当 GPU 占用达到阈值（默认 `30%`）时自动顺延并在默认 `60` 秒后重试，全屏游戏、渲染或视频播放时不突然切色。
- **锁屏跳过与解锁补齐**：监听会话锁定与输入桌面状态，锁屏期间跳过切换并在解锁后立即补齐。
- **系统状态恢复**：响应休眠唤醒（`WM_POWERBROADCAST`）、系统时间变更（`WM_TIMECHANGE`）与资源管理器重启（`TaskbarCreated`）。
- **切换前交互提醒**：默认提前 `5` 分钟发送 Windows Toast 通知，可直接在通知上点 **立即切换**、**推迟 1 小时** 或 **跳过本次**。

### 5. 顺手的手动覆盖与自动恢复
- 在托盘切换或从 Windows 设置里手动改色时，只要切到与当前计划相反的主题，程序会自动暂停定时切换并提示，避免立刻被定时器抢回。
- 当你手动切回当前时段应有的主题时，默认自动恢复定时调度；也可在通知上点击 **保持纯手动**。

### 6. 绿色便携 / 安装版双形态，支持 CLI 与 URI 联动
- **便携优先**：exe 所在目录可写时，直接把 `config.json`、`state.json`、`solarswitch.log` 保存在同级目录；目录只读时自动回退至 `%APPDATA%\SolarSwitch`。
- **规范开机自启**：托盘菜单一键开关，同时写入并同步 `HKCU\...\Run` 与 `StartupApproved\Run`，与系统「启动应用」设置一致。
- **单实例控制**：支持命令行参数与 `solarswitch://` 协议（同时兼容旧版 `adm-lite://` 指令），方便接入 AutoHotkey、PowerToys 或启动器快捷键。

---

## 安装与使用

### 方式一：安装版（推荐）
1. 从 [Releases](https://github.com/Eureka-o/SolarSwitch/releases) 下载 `SolarSwitch-Setup.exe` 并运行。
2. 默认安装至 `%LOCALAPPDATA%\Programs\SolarSwitch`（无需管理员权限），可选开机自启与桌面快捷方式，自动注册 Toast `AppUserModelID` 与 `solarswitch://` 协议。
3. 若此前在旧版 `%APPDATA%\AutoDarkModeLite` 或 `%LOCALAPPDATA%\Programs\AutoDarkModeLite` 中有配置与状态文件，首次安装会自动迁移；卸载时可选择是否保留配置与日志。

### 方式二：绿色单文件版
1. 下载 `SolarSwitch.exe` 放到任意可写文件夹直接运行。
2. `config.json`、`state.json` 与 `solarswitch.log` 将生成在程序同目录内。

### 托盘交互
- **双击托盘图标**：立即手动切换浅色 / 深色模式。
- **右键托盘图标**：查看当前状态与当日日出/日落时间，快速切换模式，或开关「自动切换」「GPU ≥30% 自动顺延」「切换前 5 分钟提醒」「开机自启」「光标切换」（支持二级菜单自动读取并选择系统浅/深色指针方案），以及「更新地理位置」「打开配置目录」。

---

## 命令行与 URL 协议

程序以单实例方式运行，可通过命名管道向后台托盘实例发送指令（无参数再次运行 `SolarSwitch.exe` 会弹出托盘菜单）：

| 命令行参数 | 说明 |
| --- | --- |
| `--toggle` | 在浅色与深色之间切换 |
| `--light` | 切换为浅色模式 |
| `--dark` | 切换为深色模式 |
| `--auto` | 恢复自动切换 |
| `--skip` | 跳过当前或即将到来的切换周期 |
| `--postpone [分钟]` | 推迟自动切换（省略分钟数默认 `60`） |
| `--status` | 向控制台输出当前主题与下次切换时间 |
| `--update-location` | 通过 Windows 定位服务刷新经纬度并弹出结果提示 |
| `--autostart` | 开机自启静默标志（已有实例在运行时静默退出） |
| `--exit` | 安全退出运行中的托盘实例 |

支持的 `solarswitch://` 协议：
- `solarswitch://switch-now`
- `solarswitch://postpone?min=60`
- `solarswitch://skip`
- `solarswitch://restore-auto`
- `solarswitch://stay-manual`

---

## 配置说明（`config.json`）

首次运行自动生成，可在托盘菜单点击「打开配置目录」编辑：

| 字段 | 类型 | 默认值 | 说明 |
| --- | --- | --- | --- |
| `Latitude` / `Longitude` | `number` | 按时区估算 | 本地纬度与经度 |
| `SunriseOffsetMin` / `SunsetOffsetMin` | `int` | `0` | 日出 / 日落时间偏移（分钟，可为负） |
| `SwitchApps` | `bool` | `true` | 是否切换应用浅/深色模式 |
| `SwitchSystem` | `bool` | `true` | 是否切换系统任务栏/外壳浅/深色模式 |
| `SwitchCursors` | `bool` | `false` | 是否随主题切换鼠标指针方案 |
| `LightCursorScheme` / `DarkCursorScheme` | `string` | `""` | 注册表 `Cursors\Schemes` 中的浅/深色方案名（支持托盘菜单自动读取并选择） |
| `AutoSwitchEnabled` | `bool` | `true` | 是否启用自动切换 |
| `TaskbarSwitchDelayMs` | `int` | `1200` | 二次广播 `WM_THEMECHANGED` 前的等待毫秒数 |
| `SyncWindowsThemeFile` | `bool` | `true` | 是否同步 `.theme` 文件并调用隔离的 `IThemeManager2` |
| `GpuMonitoringEnabled` | `bool` | `true` | 是否启用 GPU 高负载避让 |
| `GpuThresholdPercent` | `int` | `30` | 触发顺延的 GPU 峰值占用阈值（%） |
| `GpuRetrySeconds` | `int` | `60` | 顺延重试间隔（秒，运行时下限 `15` 秒） |
| `PreSwitchNotifyEnabled` | `bool` | `true` | 是否启用切换前 Toast 提醒 |
| `NotifyMinutesBefore` | `int` | `5` | 切换前提前提醒的分钟数 |
| `NotifyOnManualPause` | `bool` | `true` | 手动切色暂停自动切换时是否弹出提示 |
| `ResumeAutoOnSwitchBack` | `bool` | `true` | 切回计划主题时是否自动恢复定时切换 |
| `SkipOnLockscreen` | `bool` | `true` | 锁屏期间跳过切换并在解锁后补齐 |
| `RefreshLocationOnStartup` | `bool` | `true` | 启动时尝试通过 Windows 定位服务更新坐标 |

> 说明：Windows Toast 通知与系统定位通过隐藏拉起系统自带 `powershell.exe` 调用 WinRT API 实现，不内置第三方运行时。

---

## 从源码构建

环境要求：Windows 10/11 x64、Rust 工具链；打包安装程序另需 [NSIS](https://nsis.sourceforge.io/)。

```powershell
# 运行单元测试
cargo test

# 编译 Release 单文件（CI 使用 x86_64-pc-windows-msvc）
cargo build --release --target x86_64-pc-windows-msvc

# 打包 NSIS 安装程序（需已安装 NSIS）
New-Item -ItemType Directory -Force dist | Out-Null
& "C:\Program Files (x86)\NSIS\makensis.exe" /V2 /DOUT_FILE="$PWD\dist\SolarSwitch-Setup.exe" "installer\SolarSwitch.nsi"
```

---

## 许可证与代码签名政策

- 本项目基于 [MIT License](LICENSE) 开源。
- 代码签名政策见 [SIGNING.md](SIGNING.md)（计划通过 [SignPath Foundation](https://signpath.org) 为 GitHub Actions 公开构建提供免费开源代码签名；未正式获批前，Release 产物暂为未签名版本）。
