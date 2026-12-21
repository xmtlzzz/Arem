# B-02 · Win32 原生菜单渲染架构评估与技术决策

> 关联契约：[`docs/native-menu-contract.md`](./native-menu-contract.md) · 核心实现：[`crates/arem-win/src/native_menu/`](../crates/arem-win/src/native_menu/mod.rs)

## 1. 背景与约束

Arem 的架构边界要求 **Explorer 进程内的 `arem-hook` 仅承担菜单捕获与命令回传职责**，所有菜单规则解析、视图构建与绘制必须驻留在独立的 `arem-app` 进程中；同时，`crates/arem-win` 必须保持零 GPUI 依赖，使原生菜单渲染路径具备极低冷启动开销、极小依赖体积与稳定的常驻内存。

在 B-01 完成双渲染器共享视图契约 `arem_core::MenuView` 之后，B-02 需要确定 Win32 原生菜单的最终实现路线：继续扩展 B-01 原型的 **系统 `HMENU` 自绘（`MFT_OWNERDRAW` + `TrackPopupMenu`）**，还是采用 **轻量级自定义 Win32 弹出窗口（`WS_POPUP` + 离屏 32-bit BGRA `DIBSection` + GDI ClearType）**。

## 2. 方案对比：系统 `HMENU` 自绘 vs 轻量级自定义 Win32 弹出窗口

| 评估维度 | 系统 `HMENU` 自绘（`TrackPopupMenu` + `WM_DRAWITEM`） | 轻量级自定义 Win32 弹出窗口（`WS_POPUP` + `DIBSection`） | 结论 |
| :--- | :--- | :--- | :--- |
| **快捷操作栏（横向图标工具栏）** | `HMENU` 天生为纵向行列表，不支持顶部多列等宽快捷按钮栏；强行用多列 `MFT_MENUBARBREAK` 或单行自绘按钮会导致键盘焦点、禁用跳过与鼠标命中与系统菜单循环冲突。 | 顶栏区域直接由 `NativeMenuLayout` 独立布局（每行最多 6 枚按钮），`NativeMenuState` 统一管理 Tab/方向键焦点、悬浮高亮与禁用跳过。 | **自定义窗口胜出** |
| **中英文键入搜索与 IME 组合输入** | `TrackPopupMenu` 独占模态消息循环，按键被系统助记符逻辑截获，无法嵌入输入框，更无法接收 `WM_IME_COMPOSITION` 展示拼音/五笔预编辑下划线，也无法在不关闭菜单的前提下按 `Esc` 清除搜索并恢复原分支焦点。 | 窗口直接处理 `WM_CHAR`、`WM_KEYDOWN`、`WM_IME_STARTCOMPOSITION`、`WM_IME_COMPOSITION`（`GCS_COMPSTR`）与 `WM_IME_ENDCOMPOSITION`，实时多词过滤嵌套子菜单并保留面包屑，`Esc` 清空后精准恢复原焦点。 | **自定义窗口胜出** |
| **超长菜单分栏与无滚动条边缘滚动** | 系统 `HMENU` 仅提供上下箭头慢速翻页或硬切列，不支持"先紧凑压缩行高 → 分隔线感知平衡多列 → 极端列表无滚动条滚轮/14px 边缘悬浮滚动"三段式自适应策略。 | 完全复用与 GPUI 一致的 `menu_layout` 算法（自然单列 → 行高压缩 → 分隔线感知多列平衡 → 极端列表单列隐藏滚动条 + 滚轮与 14px 边缘滚动）。 | **自定义窗口胜出** |
| **延迟子菜单按需展开与代次取消（B-03）** | `TrackPopupMenu` 在 `WM_INITMENUPOPUP` 期间要求同步修改 `HMENU`；若向 Explorer 管道异步发 `IpcResponse::Expand`，易造成界面卡死、嵌套重入或无法在关闭菜单后通过请求代次安全丢弃迟到响应。 | 独立状态机显式维护 `DeferredExpandRequest { deferred_index, generation, submenu_path }`，展开、返回或关闭时递增 `generation` 立即作废迟到响应，并通过 `MenuView::project_branch` 增量注入子节点。 | **自定义窗口胜出** |
| **半透明 Alpha RGBA 图标合成** | `HMENU` 的 `HBMMENU_CALLBACK` / `MFT_OWNERDRAW` 受系统左侧勾选槽与 `FillRect` 干扰，若直接 GDI 拉伸非预乘位图极易在浅色/深色表面产生黑框或黑边光晕。 | 全帧绘制在 32-bit top-down BGRA `DIBSection` 上，图标经过预乘 Alpha 双线性缩放与精确 Porter-Duff `source-over` 合成，彻底消除黑框与半透明光晕，并原生支持禁用态降透明度与 DPI 无损缩放的语义矢量光栅图标。 | **自定义窗口胜出** |
| **Per-Monitor-V2 DPI（100%–200%）** | `TrackPopupMenu` 跨屏切换时 `WM_MEASUREITEM` 缓存尺寸不易动态重算，且系统主题边框与行高在 125%/150% 分数缩放下易出现累计像素偏移或裁切。 | 响应 `WM_DPICHANGED` 动态重建字体与离屏表面；行边界采用累计设备像素取整 `((y * scale).round())`，确保 96/120/144/192 DPI 下零累计误差、零裁切且严格约束在工作区内。 | **自定义窗口胜出** |
| **高对比度与无障碍（UIA / 屏幕阅读器）** | `HMENU` 自带经典 MSAA 菜单树，但开启 `MFT_OWNERDRAW` 后若未维护 `MIIM_STRING` 仍会退化；且无法为快捷栏和搜索框暴露标准语义。 | 通过 `SPI_GETHIGHCONTRAST` + `GetSysColor` 原生适配 Windows 高对比度配色；**在显示前检测 `SPI_GETSCREENREADER`**，检测到屏幕阅读器处于活动状态时由 `native_renderer_support` 返回 `FallbackToGpui(ScreenReaderActive)`，自动回退至具备完整 AccessKit/UIA 语义树的 GPUI 渲染器。 | **混合兜底达成最优** |
| **维护成本与体积/性能开销** | 代码表面短小，但一旦叠加快捷栏、搜索、分栏与异步子菜单，需要大量 undocumented 消息钩子与子类化，脆弱且难测。 | 纯 Rust + 现有 `windows 0.62` Win32/GDI/DWM API，零 GPUI、零新外部 crate、零 GPU/DirectX 管线初始化；布局/状态/合成均可 100% 离屏单测，整帧单次 `BitBlt` 无闪烁且 RAII 封装确保零 GDI 句柄泄漏。 | **自定义窗口胜出** |

## 3. 架构决策：轻量级自定义 Win32 弹出窗口

基于以上评估，B-02 正式采用 **轻量级自定义 Win32 弹出窗口** 作为 Arem 的 Win32 原生菜单渲染器，并在以下原则下演进：

1. **严格维持进程职责边界**：Explorer 内的 `arem-hook` 仍只做 `HMENU` 捕获、延迟分支按需展开响应与目标 `command_id` 单次执行；所有主题解析、布局计算、图标合成、搜索过滤与绘制完全位于独立进程侧的 `crates/arem-win/src/native_menu/`。
2. **单一契约输入，绝不复制规则引擎**：`native_menu` 直接消费 `arem_core::MenuView` 与 `arem_core::ThemeConfig`，不接触也不重复求值 `MenuItemRule` 或 `NativeItemRule`。
3. **32-bit BGRA `DIBSection` + DWM 窗口外观**：使用 `WS_POPUP` + `WS_EX_TOOLWINDOW | WS_EX_TOPMOST`，复用 `arem_win::window::apply_popup_window_appearance`（启用 Windows 11 原生圆角 `DWMWCP_ROUND`、沉浸暗色标志与 `DWMWA_BORDER_COLOR` 边框色），客户端区始终由单次 `BitBlt` 提交 32-bit BGRA `DIBSection` 并以 `WM_ERASEBKGND => 1` 消除擦除闪烁。不透明纯色与高对比度保留 ClearType 快速路径；Acrylic/Mica/透明与 `opacity < 1.0` 使用预乘 Alpha 表面合成，文字经可复用黑色暂存 DIB 读取 `DrawTextW` 字形覆盖率后以 `source-over` 合成，避免 GDI 清零目标 Alpha 字节。
4. **显示前无障碍回退门禁**：调用方（B-04 渲染器调度层）在显示 Win32 原生弹出窗口前调用 `native_renderer_support(&theme)`；当系统开启屏幕阅读器（`SPI_GETSCREENREADER`）时直接回退至 GPUI 路径，避免半残 UIA 影响读屏用户。

## 4. 模块划分（`crates/arem-win/src/native_menu/`）

```text
crates/arem-win/src/native_menu/
├── mod.rs      # 公开导出与模块入口
├── theme.rs    # ThemeConfig -> NativeMenuPalette、高对比度检测与系统色映射
├── layout.rs   # 快捷栏/搜索栏/面包屑/紧凑压缩/平衡多列/单列滚动/累计 DPI 取整/键盘导航
├── icons.rs    # 预乘 Alpha 双线性 RGBA 合成、DPI 无关 SDF 语义图标光栅化、进程级有界图标缓存（纯 CPU、零 GDI/USER 句柄）
├── state.rs    # 纯逻辑交互状态机：快捷栏、CN/EN 搜索+IME、多级子菜单栈、B-03 延迟展开代次钩子、点击/键盘/滚轮/边缘滚动
├── render.rs   # RAII 离屏 32-bit BGRA DIBSection、ClearType GDI 文本绘制、零句柄泄漏渲染器
└── window.rs   # 轻量 WS_POPUP 窗口过程（窗口类每进程注册一次）、IME/DPI/鼠标/键盘/滚轮/边缘定时器、屏幕阅读器回退检测与离屏冒烟入口
```

## 5. 为 B-03 / B-04 预留的衔接接口

- **延迟子菜单展开与代次取消（B-03）**：
  - `NativeMenuState::on_key` / `on_click` 在进入未展开的延迟子菜单时产生 `StateOutcome::RequestExpand(DeferredExpandRequest)`，携带 `deferred_index`、`generation` 与 `submenu_path`。
  - B-03 通过管道发送 `IpcResponse::Expand` 后调用 `NativeMenuState::apply_deferred_branch(generation, deferred_index, &resolved_entries)`：若 `generation` 过期（用户已返回、切换分支或关闭菜单），状态机直接丢弃并忽略；否则通过 `MenuView::project_branch` 投影并立即刷新布局与焦点。
- **真实动作回传与单次执行（B-03）**：
  - 交互结束仅通过 `MenuView::actions` 产出 `Option<MenuActionBinding>`；禁用项、分隔线、点击外部与 `Esc` 取消恒返回 `None`，绝不泄露可执行命令字符串到 UI 层。
- **回退策略与设置开关（B-04）**：
  - `native_renderer_support(&ThemeConfig)` 提供确定性的显示前检查（含可注入测试变体 `native_renderer_support_with`），供 B-04 在屏幕阅读器开启或原生窗口创建失败时无感回退至 GPUI。
