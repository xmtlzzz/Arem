# B-01 · 双渲染器共享菜单视图契约与能力差异清单

基线提交：`cedb8a7` · 契约实现：[`crates/arem-core/src/menu/view.rs`](../crates/arem-core/src/menu/view.rs)

## 1. 单一解析树契约（GPUI / Win32 共享）

GPUI（`crates/arem-app/src/menu_view.rs`）与 Win32 原生渲染路径（`crates/arem-win/examples/native_popup.rs` 及后续 `native_menu`）均不再各自解释规则配置，而是共同读取 `MenuEngine::resolve` → `MenuView::from_resolved` 产出的同一份菜单视图树：

- **快捷操作栏**：`MenuView.quick_actions: Vec<MenuQuickButton>`，保留 `id`、`title`、`icon: MenuIconRef`、`enabled`、`command` 与 `binding_index`。
- **层级菜单树**：`MenuView.items: Vec<MenuViewItem>`（`Action` / `SubMenu` / `Separator`），保留 `checked`、`enabled`、`deferred_index` 与 `children`。
- **统一图标引用**：`MenuIconRef { key, native, launch_program }`，优先级与 GPUI 保持一致：`icon_pack(key)` → `native`（Explorer RGBA 位图）→ `launch_program`（自动软件图标）→ 内置语义图标 `key`（子菜单默认 `"folder"`）。
- **按需子菜单**：`MenuSubMenuRow::is_expandable()` 为 `enabled && (!children.is_empty() || deferred_index.is_some())`，确保未展开的延迟子菜单在 Win32 与 GPUI 中均可交互并在展开时调用 `MenuView::project_branch` 追加映射。
- **Win32 与 GPUI 多级展开**　已有子项的菜单在悬停延时结束后直接侧向展开，无需 Explorer 会话。延迟加载的菜单在当前请求返回且指针仍停留时展开。子窗口与父菜单共享动作表，由父窗口统一处理命令。鼠标斜向移入子窗口时允许短暂经过邻行。空间不足时优先向左展开。每一级都支持悬停、点击或右方向键继续展开，左方向键或 Esc 逐层返回。Win32 在当前会话内最多保留两个隐藏子窗口，GPUI 按访问深度创建窗口并在空闲时一起回收。

## 2. 动作标识对照表

| 菜单元素类型 | `MenuView` 表示 | Win32 原生渲染映射（`native_menu`） | GPUI `MenuActivation` 映射 | 执行与安全约束 |
| :--- | :--- | :--- | :--- | :--- |
| 取消 / 点击外部 | `MenuView::binding(0) == None` | `StateOutcome::Dismissed` → `None` | `MenuActivation::Dismissed` | 零执行 |
| 启用原生叶子项 | `MenuCommandRef::Native { command_id, verb }` | `binding_index`（`MenuView::actions[i]`，兼容 1-based `binding(i + 1)`） | `MenuActivation::Native { command_id, title }` | 仅回传原 `command_id` 给 Hook，由 `CaptureBudget::valid_command` 校验后单次执行 |
| 启用自定义叶子项 | `MenuCommandRef::Custom { rule_id }` | `binding_index`（`MenuView::actions[i]`） | `MenuActivation::Custom { rule_id, title, action }` | Win32 行数据不持有可执行命令串；激活后按 `rule_id` 交给现有 `dispatch_action` 单次执行 |
| 快捷栏按钮 | `MenuQuickButton { binding_index: Some(i), .. }`（`from_quick_bar = true`） | 顶部快捷栏 `HitTarget::QuickAction(idx)` → `MenuView::actions[i]` | 按 `origin` 派发 `Native` / `Custom` | 不可用原生动词对应按钮保持禁用，跳过焦点、不可触发 |
| 禁用项 / 禁用父级子项 | `binding_index = None` | 灰显绘制，键盘跳过、点击恒返回 `None` | 跳过键盘焦点，点击无效 | 绝不进入 `MenuView.actions`，不可执行 |
| 分隔线 | `MenuViewItem::Separator` | 1px 分隔线，不可选中、不可执行 | 分隔线元素 | 不可选中、不可执行 |
| 延迟子菜单 | `MenuSubMenuRow { deferred_index: Some(idx), .. }` | `is_expandable() == true`，触发 `DeferredExpandRequest { deferred_index, generation, .. }` → `NativeBranchSession` 经 `PipeServer::serve_with_submenus` 异步拉取并通过 `WM_APP + 1` 回注 | `Branches` 异步请求 `IpcResponse::Expand` | 迟到响应按请求代次丢弃（`stale_dropped`）；同会话缓存防重复拉取；关闭菜单后立即置位取消令牌不再请求 |

## 3. Win32 原生渲染器与 GPUI 能力对齐状态（B-04 更新）

> 架构决策详见 [`docs/native-menu-architecture.md`](./native-menu-architecture.md)（已从 B-01 的 `HMENU` 原型正式切至 `arem_win::native_menu` 轻量级自定义 Win32 弹出窗口）。

| 能力域 | GPUI 当前状态 | Win32 `native_menu` 当前状态 | 目标阶段 |
| :--- | :--- | :--- | :--- |
| 共享规则解析与动作 ID 映射 | 已接入 `MenuEngine` | 直接消费 `MenuView::from_resolved`，与 GPUI 契约完全一致 | **B-01 已完成** |
| 主题与明暗/高对比度配色 | 完整支持（含 Acrylic/Mica/透明/圆角） | 已支持 5 套预设及系统高对比度（`SPI_GETHIGHCONTRAST` + `GetSysColor`）与 DWM 圆角/边框；Acrylic/Mica/透明、`#RRGGBBAA` 半透明背景与 `opacity < 1.0` 通过预乘 Alpha BGRA 表面与离屏文本覆盖率合成原生绘制 | **B-02 / B-04 / v0.2.6 已完成** |
| 图标绘制（透明 RGBA / 内置 / 软件图标 / 图标包） | 完整支持（含本地图标包） | 已支持 32-bit 预乘 Alpha RGBA 合成（零黑框/光晕）、DPI 缩放语义矢量图标、`launch_program` 会话缓存及本地图标包（SVG/PNG/ICO、明暗变体与资源预算，优先于原生命令位图与内置图标） | **B-02 / B-04 / v0.2.6 已完成** |
| 多屏与 Per-Monitor DPI 缩放（100%–200%） | 完整支持 | 已支持 Per-Monitor-V2 DPI（96/120/144/192）、`WM_DPICHANGED` 动态重绘与累计设备像素边界取整（零漂移/零裁切） | **B-02 已完成** |
| 快捷操作栏（剪切/复制/粘贴/重命名/删除/属性） | 完整支持 | 已接入顶部快捷栏布局、绘制、悬浮/Tab 焦点、禁用跳过与 `MenuView::actions` 激活 | **B-02 已完成** |
| 中英文键入搜索、超长菜单自动分栏与边缘滚动 | 完整支持 | 已接入中英文多词过滤+面包屑、IME 组合预览下划线、`Esc` 恢复原焦点、分隔线感知多列平衡与隐藏滚动条滚轮/14px 边缘滚动 | **B-02 已完成** |
| 延迟子菜单按需展开、请求代次与关闭取消 | 完整支持（`Branches`） | 已实现 `NativeBranchSession` 请求代次与迟到丢弃、关闭/取消令牌（`Arc<AtomicBool>`）立即停发 `Expand`、会话缓存防重复拉取、`WM_APP + 1` 非阻塞窗口回注与悬停展开/移开取消 | **B-03 已完成** |
| 真实右键试用与 `enabled` 原生覆盖、故障回退与千次压测 | 完整支持 | 新安装自 v0.2.4 起默认 `behavior.native_renderer = "enabled"`（`off` / `trial_local_files` 保留为兼容档位）；`enabled` 原生覆盖本地文件（任意后缀）/常规文件夹/驱动器/空白处/桌面/多选、虚拟目录、词法校验的 UNC 路径、本地图标包（SVG/PNG/ICO，含明暗变体与资源预算）、透明/Acrylic/Mica 主题与不透明度 < 1（预乘 Alpha 合成）及高对比度；仅屏幕阅读器激活时在展示前回退 GPUI（`trial_local_files` 仍仅覆盖本地单 `.txt` / 本地单文件夹 / 任务栏，其余场景回退）；初始化失败在展示前回退并保留原 `first_deadline`，超时放行系统原生菜单，已展示/已执行禁止重放；1,000 次真实 Win32 开关周期 GDI/USER/内核句柄零持续增长压测通过 | **B-04 / v0.2.6 已完成** |
| 无障碍（UIA / 屏幕阅读器）与 IME 组合输入 | GPUI + AccessKit | 已完成 IME 组合输入（`WM_IME_COMPOSITION`）及显示前屏幕阅读器检测 `native_renderer_support`（读屏激活时展示前自动回退 GPUI 并记录 `screen_reader`） | **B-02 / B-04 已完成** |
