# 开发与架构

Arem 是一个 Rust 2024 工作区，目标平台为 **Windows 11 x64 MSVC**。它把常驻托盘、GPUI 编辑器、Explorer 扩展和 Win32 基础设施拆成五个 crate，并用一套共享的 `MenuView` 契约保证 GPUI 与 Win32 两条渲染路径的命令语义一致。

## 三二进制架构

![三二进制架构](images/architecture-split.svg)

发布包由三个二进制组成：

- `arem-runtime.exe`：零 GPUI / 零 Direct3D 的常驻服务，负责托盘、IPC、配置与模块、任务栏菜单和 Win32 原生菜单桥。
- `arem-app.exe`：按需启动的 GPUI 进程，承载 Studio、实时预览、菜单检查器；复杂场景由它以 `--compat-server` 接管兼容渲染。
- `arem_hook.dll`：Explorer 进程内的 Rust Shell 扩展，负责 IAT 菜单 Hook、`HMENU` 读取和懒加载子菜单捕获。

三者必须来自同一次构建。常驻进程不链接图形栈，只有打开 Studio 或遇到 Win32 渲染器不支持的场景时才拉起 `arem-app.exe`。

菜单采集默认先读根菜单，用户展开或搜索时才向 Explorer 请求原生子菜单；旧版组件或依赖非常规原生命令的快捷栏会触发完整采集。GPUI 在独立进程绘制窗口，原生命令仍由 Explorer 执行。

菜单窗口按需创建：主菜单首次打开只创建一个窗口，GPUI 每深入一级时才创建并缓存该级窗口，同级切换复用已有窗口。当前版本会按近期使用频率回收隐藏窗口（只预热、单次使用、连续使用的检查间隔分别为 4、12、30 秒），全部关闭后尝试释放图形设备；空闲约 20 秒（连续使用时约 45 秒）后交接给新的托盘实例，撤销历史与响应统计随之重置。存在未保存草稿、配置读取错误或执行中的文件任务时暂缓交接。

## 五 Crate 工作区

旧 README 只列了四个 crate；实际工作区是五个，**`arem-runtime`** 是三二进制拆分后的常驻核心。

| Crate | 职责 | 图形栈 |
| --- | --- | --- |
| [`arem-runtime`](../crates/arem-runtime) | GPUI-free 常驻托盘、Win32 原生菜单桥、IPC 服务、设置与模块、任务栏处理。 | 无 |
| [`arem-app`](../crates/arem-app) | GPUI Studio 可视化编辑器、实时预览、菜单检查器、按需 `--compat-server`。 | `gpui-kit` |
| [`arem-core`](../crates/arem-core) | TOML 配置、规则引擎、表达式与文件谓词、变量展开、共享 `MenuView` 契约与 Nilesoft `.nss` 迁移转换器。 | 无 |
| [`arem-hook`](../crates/arem-hook) | Explorer Rust Shell 扩展、IAT 菜单 Hook、`HMENU` 与懒加载子菜单捕获。 | 无 |
| [`arem-win`](../crates/arem-win) | Win32 原生弹出菜单渲染器与 `WarmPopupHost`、本地图标包解码、命名管道、注册表、图标、DWM Acrylic/Mica、托盘。 | 无 |

职责边界和依赖树见 [C-01 运行时边界报告](runtime-boundary-c01.md)；Win32 渲染方案见 [原生菜单架构](native-menu-architecture.md)；双渲染器能力差异见 [菜单视图契约](native-menu-contract.md)。

关键子模块：`crates/arem-core/src/nss.rs` 提供离线、纯计算的 Nilesoft Shell `.nss` → Arem TOML 尽力迁移与结构化警告；`crates/arem-win/src/native_menu/icon_pack.rs` 实现 Win32 原生菜单的本地图标包（SVG/PNG/ICO、明暗变体、资源预算与重解析点拒绝）；`crates/arem-win/src/native_menu/` 与 `crates/arem-runtime/src/native_bridge.rs` 负责原生弹出、主题/透明表面、DPI、图标与按需回退。发布与分发脚本包括 `scripts/generate_manifests.py`（Winget/Scoop 清单）、`scripts/sign-release.ps1` 与 `scripts/build_site.py`，流程见[打包与分发](packaging.md)。

## 本地构建

准备 Git、rustup 的 Rust MSVC 工具链，以及 Visual Studio Build Tools 的 **使用 C++ 的桌面开发** 工作负载和 Windows SDK。仓库通过 [`../rust-toolchain.toml`](../rust-toolchain.toml) 固定 **Rust 1.100.1**。

```powershell
cargo build --locked --workspace
.\target\debug\arem-app.exe --preview-popup
```

去掉 `--preview-popup` 打开 Studio；`--runtime`（或兼容别名 `--daemon`）只启动托盘服务；`--edit` 单独启动编辑器。已有常驻实例时，Studio 和预览请求会交给该实例。`arem-app.exe --convert-nss <file.nss>` 与 `--check-config` 一样是离线 CLI（不启动 GUI、不执行命令、不改配置），把 `.nss` 尽力转换为 TOML 片段并输出警告。`arem-runtime.exe` 另外提供 `--stop-resident`、`--register-hook`、`--unregister-hook`、`--enable-classic-menu`、`--disable-classic-menu` 和 `--restart-explorer` 零图形栈维护命令，安装包与卸载器直接复用它们。完整命令表见[快速开始](getting-started.md)。

在沙箱或 Low Integrity Level 工作区中开发时，不要把 `target-dir` 写进 `.cargo/config.toml`（会破坏沙箱内的 workspace 构建）。可用外部目标目录脚本把三个二进制构建到仓库外并保持同步：

```powershell
./scripts/dev-studio.ps1                 # 构建并启动 Studio
./scripts/dev-studio.ps1 -PreviewPopup   # 构建并打开弹出预览
./scripts/dev-studio.ps1 -BuildOnly      # 只构建 arem-app / arem-runtime / arem-hook
```

`-TargetDir` 指定目标目录（优先于 `CARGO_TARGET_DIR`，默认 `D:\build-cache\arem-target`，`D:\` 不存在时退回 `%LOCALAPPDATA%\Arem-build\target`）；`-Profile debug|release|dist` 切换构建配置；`-NoHook` 跳过 `arem-hook`；`-Offline` 使用缓存依赖。脚本会通过 `icacls` 检查产物是否仍带 `Low Mandatory Level` 并给出警告。

## 格式化、Clippy 与测试

提交前在仓库根目录运行：

```powershell
cargo fmt --all
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets --no-deps -- -D warnings
```

CI 使用 `cargo fmt --all --check`。图形相关测试需要可用的 Windows 图形设备；它们创建隐藏窗口，不向桌面发送鼠标键盘事件。D-02 基线（`b93f960`）记录了 **416 项自动化测试全部通过**，覆盖配置与规则、IPC 管道所有权、模块导入冲突、任务栏修饰键分组、1,000 次建毁零泄漏、`WarmPopupHost` 连续复用、3 主题 × 4 DPI 离屏渲染及双渲染器等价校验；终版实机兼容矩阵 **20/20** 单次 52 秒通过。

Python 脚本契约（站点渲染与发布校验、Winget/Scoop 清单生成等）由 CI 的 `python -m unittest discover -s scripts -p "test_*.py" -v` 统一发现并运行，无需额外安装第三方 Python 包。

### 多级菜单与弹窗对照

Studio 内嵌编辑预览使用 GPUI。「弹窗」默认跟随当前草稿与场景，也可单独指定 Win32 或 GPUI。指定预览方式不会修改实际右键菜单设置。启用读屏器或原生窗口初始化失败时，弹窗回退到 GPUI 并提示原因。

1. 在文件和文件夹样例中，依次测试悬停、点击和右方向键展开三级菜单，沿斜线越过相邻菜单项，再用左方向键和 Esc 逐层返回。
2. 在屏幕右下角及负坐标副屏复测。检查切换分支、滚轮、边缘滚动和搜索后没有旧窗口残留。Explorer 延迟加载的子项需用实际右键菜单另测。
3. 用下列命令单独运行 Win32 离屏测试。测试复用相同尺寸的窗口和绘图表面，并检查进程 GDI 与 USER 对象计数。

```powershell
cargo test --locked --release -p arem-win measure_flyout_reuse -- --ignored --nocapture --test-threads=1
```

2026-12-24 本地开发分支使用 144 DPI 和纯色主题，在两个各含 9 个模拟命令的目录间交替打开和隐藏 1,000 次。预热后从鼠标移动消息处理到窗口更新返回，P50 为 2.45 ms，P95 为 3.88 ms，最大值为 10.02 ms。GDI 和 USER 对象计数前后均为 9 和 6。测量不包含悬停等待、Explorer 采集、屏幕合成与显示延迟，不能和历史整次右键耗时直接比较。

### 三方实机测速

在可独占鼠标和键盘的 Windows 11 桌面退出 Arem 后运行。以下命令会临时切换当前用户的菜单注册，使用独立 Explorer 窗口并在结束时恢复。需要安装 Nilesoft Shell。将 `target/dist` 换成实际发布构建的输出目录。

```powershell
./scripts/run-d01-retest.ps1 -StandardOnly -DistDir target/dist -ColdCount 10 -WarmCount 10 -OutDir target/full
./scripts/run-d01-retest.ps1 -StandardOnly -FileMode CustomFirst -DistDir target/dist -ColdCount 10 -WarmCount 10 -OutDir target/custom
python scripts/summarize-d01.py target/full/d01-standard-only.json target/custom/d01-standard-only.json
```

第一组在点击前停留 35 ms。第二组对三款均停留 220 ms，仅 Arem 启用自定义优先。结合 `popup_height_px`、窗口类名和加载模块检查实际命中情况。完整菜单与自定义首屏单独统计。如测试中断，已经记录的样本仅用于排查，汇总脚本会拒绝标为未完成的文件。

### 菜单外侧阴影回归检查

两种弹窗共用直角、小圆角和标准圆角三档。旧配置的正半径小于 6 时对应小圆角，6 及以上对应标准圆角。关闭阴影时改用窗口区域裁剪圆角。切换回系统投影时检查旧裁剪区域已清除，切换透明度时检查 100% 且背景色完全不透明的主题使用纯色合成。

在 Windows 11 上分别使用 GPUI 和 Win32 原生菜单，选用午夜玻璃和纯色主题各测一次。让资源管理器保持前台，在浅色静止背景上打开菜单，确认 `SetForegroundWindow` 返回零的场景也有覆盖。隐藏窗口测试无法观察到系统绘制的阴影。

在没有子菜单的几行之间来回移动指针至少两秒，再停留两秒。高亮应跟随指针，边框外的阴影应保持稳定。若阴影约每半秒明暗交替，检查菜单请求前台失败后是否对该窗口调用了 `FlashWindowEx(FLASHW_STOP)`。另在正常获得焦点时检查方向键和 Esc。

## 便携包

标准包：

```powershell
./scripts/package-windows.ps1
```

脚本执行 `cargo build --workspace --profile dist`，使用 `[profile.dist]` 的体积优先设置（`opt-level = "z"`、fat LTO、`strip = "debuginfo"`），校验 PE 类型并确认 `arem-runtime.exe` 没有图形 DLL 静态导入，生成经过解压和校验的便携 ZIP、`SHA256SUMS.txt` 和 `.zip.sha256`，输出位于 `target/dist`。包体随版本与构建变化，v0.2.5 实测便携 ZIP 约 **8.49 MiB**，完整体积、内存与性能数据见[性能报告](performance.md)。

精简包：

```powershell
./scripts/package-lean.ps1 -Offline -Test
```

`package-lean.ps1` 在 Cargo 输出目录的临时副本中，仅修改 `gpui-pre` / `gpui-pre-windows 0.3.16` 的图像解码特性，保留 BMP、GIF、ICO、JPEG、PNG、WebP，去掉 EXR、TIFF；工作区与 Cargo 缓存不被改动。`-Test` 会先跑后台检查，`-Offline` 使用缓存依赖，默认输出 `target/dist-lean`。精简包略小于标准包，具体体积随版本变化，历史基线与实测口径见[性能报告](performance.md)。两者都含完整 Wave 1–6 能力；发布时不要混用不同构建的 EXE 与 DLL。

## 安装包

单文件 x64 安装包复用已经校验的便携 ZIP，不重复编译：

```powershell
./scripts/package-windows.ps1 -Offline
./scripts/package-installer.ps1 -Offline -DistDir target/dist
```

`package-installer.ps1` 校验 ZIP 的 `.sha256`、解压后的 `SHA256SUMS.txt`、`AREM-VERSION.txt` 与三二进制 PE 头，然后调用 Inno Setup 6 的 `ISCC.exe` 编译 `installer/arem.iss`，产出 `target/installer/Arem-<version>-windows-x64-setup.exe` 与同名 `.sha256`。可用 `-Lean` 改为先调用 `package-lean.ps1`，或用 `-OutputDir` / `-IsccPath` 覆盖默认路径。

安装脚本固定 `PrivilegesRequired=lowest`、`DefaultDirName={autopf}\Arem` 和 `x64compatible`，全程只写 HKCU；升级前调用 `--stop-resident`，卸载时调用 `--stop-resident` 与 `--unregister-hook`，并默认保留 `%APPDATA%\Arem`。中英双语向导依赖仓库自带的 `installer/ChineseSimplified.isl`（UTF-8 BOM），不依赖 GitHub Actions 上未安装的第三方语言包。

Studio 只有在当前目录与 HKCU 中 Arem 的 Inno 安装路径一致，且目录里有同号的 `uninsNNN.exe` 和 `.dat` 时才会静默升级。其余情况打开交互式向导，避免从复制出来的目录静默更新另一份安装。

升级时先把旧的 `arem_hook.dll` 在原目录改名，再安装新 DLL 和可执行文件。若宿主禁止改名，安装器会在写入程序文件之前停止。安装取消时尝试恢复旧 DLL。仍加载旧 DLL 的文件管理器会在下次启动时使用新文件。安装完成后仍被占用的旧 DLL 以 `.arem-retired-<SHA256>` 标记，后续安装成功或卸载时仅清理摘要匹配且可删除的旧文件。

无需安装 Inno Setup 也可运行契约检查：

```powershell
./scripts/test-installer.ps1
./scripts/test-installer.ps1 -CompileSmoke
```

前者检查 PowerShell AST、`.iss` 安全约束、任务/生命周期、双语自定义消息、ISL BOM 与版本号对齐；`-CompileSmoke` 在本机存在 `ISCC.exe` 时编译正式安装脚本和隔离测试包。后者在临时目录中覆盖三种情况，包括旧 DLL 已加载、文件禁止改名，以及安装中途失败后还原 DLL。测试包不注册菜单、创建快捷方式或写入卸载记录。

发布后的 Winget / Scoop 清单生成、提交流程以及 Windows Authenticode 签名在发布流程中的位置见[打包与分发](packaging.md)；现有 ECDSA 更新签名与维护者核对步骤见[发布签名](release-signing.md)。

## 冷启动测量

```powershell
./scripts/measure-cold-start.ps1 -Profile dist -Offline
```

脚本在全新进程中比较串行与并行字体查找，测到**隐藏弹窗**为止，不等同于 Explorer 右键首帧。真实可见菜单请在关闭菜单后、托盘进程回收前运行 `arem-app.exe --menu-timings`。两者口径不同，不能直接拼接或相加。

## 后台验证

日常回归可从 PowerShell 启动隐藏进程，原窗口立即返回：

```powershell
$run = ./scripts/test-background.ps1 -Detached
Get-Content -LiteralPath $run.Output -Tail 15
Get-Content -LiteralPath $run.Diagnostics -Tail 15
```

- `-Offline`：使用已缓存的依赖。
- `-Package`：额外构建并校验便携包。
- 省略 `-Detached`：在当前终端等待结果。

脚本检查 `cargo fmt --all --check`、严格 Clippy、工作区测试、`menu_latency` / `native_popup` 示例、四个隐藏 GPUI 生命周期/压测/滚动测试，以及三代便携包的升级、回滚、篡改/错误 PE/锁文件拒收和 PowerShell 5.1 校验。成功时输出 `Arem background checks passed.`。

它**不**重启服务、不安装扩展，也不向桌面发送鼠标键盘事件。窗口创建时间与 Explorer 右键首帧是不同指标；真实焦点切换、重命名和第三方菜单交互仍需单独验证。图形测试需要可用的 Windows 图形设备。

## 阶段评审与基线

| 阶段 | 记录 |
| --- | --- |
| 3 | [与 Nilesoft Shell 的对照](phase-3-review.md) |
| 4 | [计划与验收](phase-4-plan.md) |
| 5 | [交互与兼容性](phase-5-review.md) |
| 6 | [验收范围与已知限制](phase-6-review.md) |
| 7 | [菜单模块与批量复制](phase-7-modules.md) |
| 8–9 | [分组、通配符与扩展共存](phase-8-9-review.md) |
| 10 | [快速新建](phase-10-create.md) |
| 11–13 | [复制工具、常用位置、动态目录与 Nilesoft 对照](phase-11-13-review.md) |
| 14 | [长菜单布局实测](phase-14-review.md) |
| 15–17 | [检查、恢复与连续失败回退](phase-15-17-review.md) |
| 18 | [菜单耗时统计](phase-18-review.md) |
| 19–25 | [0.2.0 更新说明](phase-19-25-review.md) |
| 27–31 | [0.2.2 轻量化记录](phase-27-31-review.md) |

性能与兼容性基线归档在 [`baselines/wave1-cedb8a7/`](baselines/wave1-cedb8a7/README.md)，包含环境清单、A-02 三态原始样本、`minimal-equivalent.toml`、D-01 双层复测和 D-02 20 项兼容性报告。架构决策另见 [C-01 运行时边界](runtime-boundary-c01.md)、[B-02 原生菜单架构](native-menu-architecture.md) 和 [B-01 菜单视图契约](native-menu-contract.md)。
