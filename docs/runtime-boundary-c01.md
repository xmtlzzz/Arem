# C-01 · 运行时与 Studio 边界抽离及模块依赖树报告

分支：`feat/wave1-roadmap` · 验收依据：`Arem-Roadmap-2026-12-14.md` C1 / C2 第 1 步

## 1. 五 Crate 职责与单所有权边界

| Crate | 职责 | 图形栈依赖 | 单所有权约束 |
| :--- | :--- | :---: | :--- |
| `arem-hook` | Explorer 进程内 `HMENU` 采集、分支按需加载、原生命令回传 | **无** | 仅响应当前右键线程，零配置编辑/零网络 |
| `arem-core` | 配置模型、条件/场景/规则解析、`MenuView` 共享视图、IPC 协议 | **无** | 唯一规则解析实现，GPUI 与 Win32 共享同一解析树 |
| `arem-win` | 命名管道、托盘、任务栏监听、Win32 自绘菜单与命令执行 | **无** | `PipeServer::try_bind` 独占命名管道，杜绝双监听 |
| `arem-runtime` *(C-01 新建)* | 运行时策略、配置与模块/历史读写、目录索引、Notepad++ 识别、任务栏菜单、诊断统计、弹窗票据与取消状态机、一次性检查器槽位、Win32 桥接 | **无** | 与 `arem-app` 共享单一实现（零复制），C-02 在此构建无 GPUI 常驻进程 |
| `arem-app` | GPUI 图形栈、Studio 可视化配置页、实时预览、兼容 GPUI 弹窗与检查器 UI | `gpui-kit` | 仅按需承担编辑/预览/兼容渲染，复用 `arem-runtime` 全部业务规则 |

## 2. `arem-runtime` 真实依赖树（`cargo tree --locked --offline -p arem-runtime -e normal`）

验证结果：零 `gpui-*`、零 `d3d11`/`dxgi`/`d2d1`/`dwrite`、零 `accesskit`、零 `resvg`/`usvg`/`tiny-skia`/`fontdb`/`harfrust`，且未引入任何新第三方依赖（`Cargo.lock` 仅新增本地 workspace 包条目）。

```text
arem-runtime v0.2.2
├── arem-core v0.2.2
│   ├── dirs v6.0.0
│   ├── regex v1.13.2
│   ├── serde v1.0.230
│   ├── serde_json v1.0.157
│   ├── thiserror v2.0.21
│   ├── toml v1.2.3+spec-1.1.0
│   └── windows-sys v0.61.2
├── arem-win v0.2.2
│   ├── arem-core v0.2.2 (*)
│   ├── serde v1.0.230 (*)
│   ├── serde_json v1.0.157 (*)
│   ├── thiserror v2.0.21 (*)
│   ├── tracing v0.1.44
│   ├── windows v0.62.2
│   └── windows-core v0.62.2
├── serde v1.0.230 (*)
├── serde_json v1.0.157 (*)
├── toml v1.2.3+spec-1.1.0 (*)
├── tracing v0.1.44 (*)
└── windows v0.62.2 (*)
```

## 3. C-01 自动化校验凭据

- **等价解析回归**：`crates/arem-app/src/runtime_parity.rs` 验证同一 `(Settings, MenuContext)` 在文件、文件夹、空白处、任务栏与 Shift 场景（中/英配置）下，GPUI `MenuModel::from_shell` 与 `arem_runtime::native_bridge::resolve_shell_menu` 产出 100% 一致的 `ResolvedMenu` 与 `MenuView`，且延迟分支合并与一次性检查器捕获语义一致。
- **单所有权与交接保护**：`crates/arem-runtime/tests/pipe_ownership.rs`、`ticket.rs`、`inspector.rs` 与 `lifecycle.rs` 覆盖独占管道绑定、弹窗单次完成、过期/取消立即丢弃快照，以及未保存草稿/运行中任务阻止交接。
- **全套后台回归**：`scripts/test-background.ps1 -Offline` 全绿（`arem-app` 95+4 隐式 GPUI 测试、`arem-core` 102、`arem-hook` 29、`arem-runtime` 45、`arem-win` 66、`menu_latency` 1、`native_popup` 2、`test-portable-update.ps1`）。
