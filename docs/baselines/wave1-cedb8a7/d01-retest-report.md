# Arem Wave 5 · D-01 双层 150 ms 性能复测报告

- Run ID: `d01-retest-20261214-085723` · Commit: `8bf761c` · UTC: `2026-12-14T09:03:47.1841722Z`
- 交付架构（方案 A，用户确认）：三二进制拆分（`arem-runtime.exe` + `arem-app.exe` + `arem_hook.dll`），常驻 `arem-runtime.exe` 零图形栈运行，Studio 关闭。
- 测试样本：隔离目录本地 `sample.txt`，独立 `explorer.exe /separate`（严禁关闭桌面 Shell），三款产品交替轮转采样，**保留全部样本（绝不剔除慢样本）**。

## 1. D-01 双层门槛验收总表

| 验收维度 | 路线图门槛 | 实测值（`arem-runtime` Win32） | 判定 |
| :--- | :--- | :--- | :---: |
| **层 1 · 冷态（新 Explorer + 新托盘）探测→可见** | P50 < 150 ms，P95 <= 220 ms | P50 **31.93 ms** / P95 **39.08 ms** | PASS |
| **层 1 · 冷态（热 Explorer + 回收托盘）探测→可见** | P50 < 150 ms，P95 <= 220 ms | P50 **32.28 ms** / P95 **37.32 ms** | PASS |
| **层 1 · 已有窗口/进程热复用（内部）** | P50 <= 20 ms，P95 <= 35 ms | P50 **17.42 ms** / P95 **19.27 ms** (display P50 4.16 ms) | PASS |
| **层 2 · 标准场景冷态松键→像素变化（用户体感）** | P50 < 150 ms 方可对外宣称 | P50 **536.39 ms** / P95 **581.72 ms**（原生 **518.32 ms**） | 未达外宣线（如实披露） |
| **层 2 · 无第三方 COM 扩展对照冷态松键→像素** | 隔离第三方 COM 扩展观察系统等待 | P50 **412.71 ms** / P95 **491.69 ms**（原生 **410.36 ms**） | 观察对照 |
| **常驻托盘内存 & 零图形栈** | 冷态私有内存 P50 <= 5 MiB，0 图形 DLL | 冷态 P50 **1.98 MiB**，30 次连开后 **5.027 MiB**，图形 DLL **0** | FAIL |
| **便携包体积（方案 A）** | 原目标 <= 7 MiB（用户确认接受方案 A） | 标准 **8.123 MiB** / 精简 **7.887 MiB**（常用路径压缩 **1.38 MiB**） | 方案 A 接受 |

## 2. 标准场景（含本机第三方扩展）三产品同机对照

### 2.1 冷态：新 Explorer + 新托盘（交替采样）
| 产品 | 有效/总数 | 层1内部 P50 (ms) | 层1内部 P95 (ms) | 采集 P50 | 显示 P50 | 层2命中 P50 | 层2像素 P50 (ms) | 层2像素 P95 (ms) |
| :--- | :---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| arem_runtime | 15/15 | 31.93 | 39.08 | 10.36 | 20.29 | 529.60 | 536.39 | 581.72 |
| windows_native | 15/15 | — | — | — | — | 512.77 | 518.32 | 551.49 |
| nilesoft | 15/15 | — | — | — | — | 716.22 | 725.64 | 770.92 |

### 2.2 已启动 Explorer + 托盘刚回收（Arem Runtime）
| 产品 | 有效/总数 | 层1内部 P50 (ms) | 层1内部 P95 (ms) | 采集 P50 | 显示 P50 | 层2命中 P50 | 层2像素 P50 (ms) | 层2像素 P95 (ms) |
| :--- | :---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| arem_runtime | 15/15 | 32.28 | 37.32 | 11.31 | 19.67 | 168.95 | 177.11 | 205.05 |

### 2.3 已有进程热复用（连续 30 次）
| 产品 | 有效/总数 | 层1内部 P50 (ms) | 层1内部 P95 (ms) | 采集 P50 | 显示 P50 | 层2命中 P50 | 层2像素 P50 (ms) | 层2像素 P95 (ms) |
| :--- | :---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| arem_runtime | 30/30 | 17.42 | 19.27 | 12.28 | 4.16 | 155.85 | 162.47 | 178.03 |
| windows_native | 30/30 | — | — | — | — | 156.30 | 163.29 | 179.44 |
| nilesoft | 30/30 | — | — | — | — | 202.30 | 210.67 | 225.94 |

## 3. 无第三方 COM 扩展对照（仅 HKCU `Shell Extensions\Blocked` 临时屏蔽）

> 仅屏蔽本机第三方 COM `ContextMenuHandlers`（Bandizip / WPS / Qing / OneDrive / CloudMusic / 火绒 / 百度网盘 / 夸克），不修改 HKLM；静态 `*\shell` 动词（如 Notepad++、VS Code）保持原样。

### 3.1 对照冷态（新 Explorer + 新托盘，交替采样）
| 产品 | 有效/总数 | 层1内部 P50 (ms) | 层1内部 P95 (ms) | 采集 P50 | 显示 P50 | 层2命中 P50 | 层2像素 P50 (ms) | 层2像素 P95 (ms) |
| :--- | :---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| arem_runtime | 14/15 | 29.10 | 33.05 | 7.93 | 20.20 | 393.13 | 412.71 | 491.69 |
| windows_native | 15/15 | — | — | — | — | 393.74 | 410.36 | 443.08 |
| nilesoft | 15/15 | — | — | — | — | 588.61 | 593.19 | 632.73 |

### 3.2 对照热复用（连续 15 次）
| 产品 | 有效/总数 | 层1内部 P50 (ms) | 层1内部 P95 (ms) | 采集 P50 | 显示 P50 | 层2命中 P50 | 层2像素 P50 (ms) | 层2像素 P95 (ms) |
| :--- | :---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| arem_runtime | 15/15 | 12.25 | 13.76 | 7.50 | 3.96 | 123.73 | 129.88 | 143.54 |
| windows_native | 15/15 | — | — | — | — | 122.86 | 128.86 | 145.89 |
| nilesoft | 15/15 | — | — | — | — | 170.69 | 176.03 | 194.67 |

## 4. 模块隔离与资源占用审计

- `standard:arem_runtime` · Hooks: arem_hook.dll (D:\cargo-target\Arem-wave1\candidate-dist-unpacked\arem_hook.dll) · 3rd-party COM DLLs loaded: bdzshl.x64.dll, FileSyncShell64.dll, HRShell.dll, HrShredShell.dll, kwpsshellext64.dll, qingnse64.dll, qingshellext64.dll, YunShellCommand64.dll, YunShellExtV164.dll
- `standard:windows_native` · Hooks: none · 3rd-party COM DLLs loaded: bdzshl.x64.dll, FileSyncShell64.dll, HRShell.dll, HrShredShell.dll, kwpsshellext64.dll, qingnse64.dll, qingshellext64.dll, YunShellCommand64.dll, YunShellExtV164.dll
- `standard:nilesoft` · Hooks: shell.dll (C:\Program Files\Nilesoft Shell\shell.dll) · 3rd-party COM DLLs loaded: bdzshl.x64.dll, FileSyncShell64.dll, HRShell.dll, HrShredShell.dll, kwpsshellext64.dll, qingnse64.dll, qingshellext64.dll, YunShellCommand64.dll, YunShellExtV164.dll
- `no_third_party_com:arem_runtime` · Hooks: arem_hook.dll (D:\cargo-target\Arem-wave1\candidate-dist-unpacked\arem_hook.dll) · 3rd-party COM DLLs loaded: FileSyncShell64.dll, qingnse64.dll, YunShellCommand64.dll, YunShellExtV164.dll
- `no_third_party_com:windows_native` · Hooks: none · 3rd-party COM DLLs loaded: FileSyncShell64.dll, qingnse64.dll, YunShellCommand64.dll, YunShellExtV164.dll
- `no_third_party_com:nilesoft` · Hooks: shell.dll (C:\Program Files\Nilesoft Shell\shell.dll) · 3rd-party COM DLLs loaded: FileSyncShell64.dll, qingnse64.dll, YunShellCommand64.dll, YunShellExtV164.dll

## 5. 原始数据文件

- 原始逐次样本：`d01-retest-samples.csv`
- 结构化汇总：`d01-retest-report.json`
