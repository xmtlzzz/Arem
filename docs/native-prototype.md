# 第三十一阶段 · Win32 原生菜单原型

[独立示例](../crates/arem-win/examples/native_popup.rs) 用 Arem 自带的中文单文件样例和默认规则调用 `MenuEngine::resolve`。它关闭快捷栏，让剪切、复制等原生命令保留在菜单树中。构建只需 `arem-win` 的现有依赖，不引入 GPUI，也不改动正式程序的启动路径。

每一层菜单对应一个 `HMENU`。Windows 负责分隔线、子菜单展开和键鼠操作。隐藏的所有者窗口处理 `WM_MEASUREITEM` 与 `WM_DRAWITEM`，用 GDI 绘制文字、勾选标记、选中背景和禁用状态。命令编号从 1 开始，0 表示没有选择。只有可用的叶子项能映射回 Arem 动作 ID。

## 复测

在 Windows 仓库根目录运行以下命令。离线构建需要本地已有依赖缓存。

```powershell
cargo test --locked --offline -p arem-win --example native_popup
cargo build --locked --offline --profile dist -p arem-win --example native_popup
$target = (cargo metadata --offline --no-deps --format-version 1 | ConvertFrom-Json).target_directory
$exe = Join-Path $target 'dist\examples\native_popup.exe'
(Get-Item -LiteralPath $exe).Length
& $exe --smoke
```

省略参数也会运行离屏检查。它递归读取实际生成的菜单，检查叶子命令编号，在内存位图上逐行绘制普通、勾选、选中和禁用项收到选中标志四种状态，并核对绘制返回值和背景像素。整个检查不会显示窗口、抢占焦点、注入输入或截取桌面。

本机 0.2.2 的 `dist` 构建中，`native_popup.exe` 为 872,448 字节。这个数字只包含独立示例，不能据此推算带 Studio、托盘和 Hook 的完整安装包大小。

本机在 144 DPI 下得到以下输出。42 行包含 7 个子菜单入口，不计分隔线。`row_px` 是单行自绘区域的测量值。

```text
native_popup smoke ok rows=42 submenus=7 row_px=381x48 dpi=144
```

## 手动预览

仅在需要弹出菜单时运行 `& $exe --show`。菜单出现在光标处。用鼠标或 ↑、↓ 移动高亮，用 → 展开子菜单，← 返回，Enter 选择，Esc 取消。程序只向终端输出动作 ID 和标题，或报告没有选择。它不读取用户菜单配置，不连接 Explorer，也不执行任何菜单动作。

当前只覆盖系统 DPI 下的固定宽度浅色菜单。搜索、快捷栏、图标、跨屏 DPI 切换、延迟加载和真实命令回传尚未接入。离屏检查无法验证可见菜单的输入、文字外观、实际右键首帧或常驻内存。
