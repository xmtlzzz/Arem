# B-01 · 双渲染器共享菜单视图契约与能力差异清单

基线提交：`cedb8a7` · 契约实现：[`crates/arem-core/src/menu/view.rs`](../crates/arem-core/src/menu/view.rs)

## 1. 单一解析树契约（GPUI / Win32 共享）

GPUI（`crates/arem-app/src/menu_view.rs`）与 Win32 原生渲染路径（`crates/arem-win/examples/native_popup.rs` 及后续 `native_menu`）均不再各自解释规则配置，而是共同读取 `MenuEngine::resolve` → `MenuView::from_resolved` 产出的同一份菜单视图树：

- **快捷操作栏**：`MenuView.quick_actions: Vec<MenuQuickButton>`，保留 `id`、`title`、`icon: MenuIconRef`、`enabled`、`command` 与 `binding_index`。
- **层级菜单树**：`MenuView.items: Vec<MenuViewItem>`（`Action` / `SubMenu` / `Separator`），保留 `checked`、`enabled`、`deferred_index` 与 `children`。
- **统一图标引用**：`MenuIconRef { key, native, launch_program }`，优先级与 GPUI 保持一致：`icon_pack(key)` → `native`（Explorer RGBA 位图）→ `launch_program`（自动软件图标）→ 内置语义图标 `key`（子菜单默认 `"folder"`）。
- **按需子菜单**：`MenuSubMenuRow::is_expandable()` 为 `enabled && (!children.is_empty() || deferred_index.is_some())`，确保未展开的延迟子菜单在 Win32 与 GPUI 中均可交互并在展开时调用 `MenuView::project_branch` 追加映射。

## 2. 动作标识对照表

| 菜单元素类型 | `MenuView` 表示 | Win32 `HMENU` 映射 | GPUI `MenuActivation` 映射 | 执行与安全约束 |
| :--- | :--- | :--- | :--- | :--- |
| 取消 / 点击外部 | `MenuView::binding(0) == None` | `TrackPopupMenu` 返回 `0` | `MenuActivation::Dismissed` | 零执行 |
| 启用原生叶子项 | `MenuCommandRef::Native { command_id, verb }` | `wID = binding_index + 1`（密集 1-based，不与原生 ID 冲突） | `MenuActivation::Native { command_id, title }` | 仅回传原 `command_id` 给 Hook，由 `CaptureBudget::valid_command` 校验后单次执行 |
| 启用自定义叶子项 | `MenuCommandRef::Custom { rule_id }` | `wID = binding_index + 1` | `MenuActivation::Custom { rule_id, title, action }` | Win32 行数据不持有可执行命令串；激活后按 `rule_id` 交给现有 `dispatch_action` 单次执行 |
| 快捷栏按钮 | `MenuQuickButton { binding_index: Some(i), .. }`（`from_quick_bar = true`） | 预留工具栏控件 ID（B-02 接入） | 按 `origin` 派发 `Native` / `Custom` | 不可用原生动词对应按钮保持禁用，不可触发 |
| 禁用项 / 禁用父级子项 | `binding_index = None` | 标记 `MFS_DISABLED`，无激活绑定 | 跳过键盘焦点，点击无效 | 绝不进入 `MenuView.actions`，不可执行 |
| 分隔线 | `MenuViewItem::Separator` | `MF_SEPARATOR` | 分隔线元素 | 不可选中、不可执行 |
| 延迟子菜单 | `MenuSubMenuRow { deferred_index: Some(idx), .. }` | `is_expandable() == true`（B-03 接入按需拉取与代次取消） | `Branches` 异步请求 `IpcResponse::Expand` | 迟到响应按请求代次丢弃；关闭菜单后不再请求 |

## 3. Win32 原型与 GPUI 未支持能力差异清单（B-02 / B-03 输入）

| 能力域 | GPUI 当前状态 | Win32 `native_popup`（B-01 基线） | 目标阶段 |
| :--- | :--- | :--- | :--- |
| 共享规则解析与动作 ID 映射 | 已接入 `MenuEngine` | 已切换至 `MenuView::from_resolved`，与 GPUI 单测对齐 | **B-01 已完成** |
| 主题与明暗/高对比度配色 | 完整支持（含 Acrylic/Mica/圆角） | 仅浅色固定底色（`0xfcfcfc` / `0xfaeddd`） | **B-02** |
| 图标绘制（透明 RGBA / 内置 / 图标包 / 软件图标） | 完整支持 | 尚未绘制图标（仅文字与 `✓` 勾选） | **B-02** |
| 多屏与 Per-Monitor DPI 缩放（100%–200%） | 完整支持 | 仅系统 DPI（`GetDpiForSystem`）+ 固定行宽 | **B-02** |
| 快捷操作栏（剪切/复制/粘贴/重命名/删除/属性） | 完整支持 | 原型样例中临时关闭快捷栏，尚未绘制快捷栏 | **B-02** |
| 中英文键入搜索、超长菜单自动分栏与边缘滚动 | 完整支持 | 未接入（依赖系统默认单列 `HMENU`） | **B-02** |
| 延迟子菜单按需展开、请求代次与关闭取消 | 完整支持（`Branches`） | 契约已保留 `deferred_index` 与 `is_expandable()`，未接入管道展开 | **B-03** |
| 真实右键管道回传与单次执行 / 故障回退 GPUI | 完整支持 | 未接入 `arem-app` 实时路径（仅离线样例 `--smoke` / `--show`） | **B-03 / B-04** |
| 无障碍（UIA / 屏幕阅读器）与 IME 组合输入 | GPUI + AccessKit | 需在 B-02/B-03 对比系统 `HMENU` 与轻量自绘窗口后决定 | **B-02 / B-03** |
