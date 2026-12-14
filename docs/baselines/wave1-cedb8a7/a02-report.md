# A-02 真实三态基线采数报告（基线 `cedb8a7` + A-03 埋点）

- Run ID: `a02-wave1-cedb8a7`
- Captured (UTC): `2026-12-14T04:22:21.3651825Z`
- Aligned `arem_hook.dll` SHA-256: `8dc38bbc74753fe8508d4abd2b2f497e56e6fb195428818772a76c70628bb0ab`
- Nilesoft 1.9.18 Isolation Status: `isolated_hkcu_ok (class=#32768, sha256=6df6d0b9ee39)`
- Raw CSV: [`a02-samples.csv`](./a02-samples.csv)

## 1. 外部观测与内部耗时汇总（P50 / P95，单位 ms）

> 说明：不将可能重叠的采集段与图形启动段分位数直接相加；`internal_total` 仅取进程内部端到端单次记录的分位数。

| Product | Profile | State | Valid/Total | Failed Reasons | Window Hit P50 / P95 | Pixel Change P50 / P95 | Internal Total P50 / P95 | Capture P50 | Icons P50 (conv/cand) |
| :--- | :--- | :--- | :---: | :--- | :---: | :---: | :---: | :---: | :---: |
| arem | daily | cold_explorer_cold_tray | 15/15 | — | 700.7 / 729.57 | 706.65 / 731.25 | 195.38 / 214.78 | 10.71 | 9.81 (17/31) |
| arem | daily | warm_explorer_recycled_tray | 15/15 | — | 311.76 / 329.54 | 319.63 / 334.07 | 200.41 / 211.03 | 12.8 | 11.81 (17/31) |
| arem | daily | warm_reuse | 30/30 | — | 139.65 / 155.47 | 145.66 / 160.9 | 12.2 / 13.48 | 10.11 | 9.86 (17/31) |
| arem | minimal | cold_explorer_cold_tray | 15/15 | — | 713.93 / 750.2 | 723.7 / 770.03 | 206.73 / 251.15 | 11.25 | 10.89 (17/31) |
| arem | minimal | warm_explorer_recycled_tray | 15/15 | — | 312.02 / 342.74 | 332 / 363.02 | 194.44 / 222.25 | 12.64 | 12.24 (17/31) |
| arem | minimal | warm_reuse | 30/30 | — | 140 / 154.21 | 145.58 / 157.54 | 12.04 / 13.55 | 9.86 | 9.61 (17/31) |
| nilesoft | default | cold_explorer_cold_tray | 15/15 | — | 715.84 / 730.47 | 725.31 / 740.61 | — | — | — |
| nilesoft | default | warm_reuse | 30/30 | — | 186.51 / 200.46 | 194.15 / 206.43 | — | — | — |
| windows_native | native | cold_explorer_cold_tray | 15/15 | — | 528.08 / 531.17 | 536.86 / 549.33 | — | — | — |
| windows_native | native | warm_reuse | 30/30 | — | 139.71 / 142.52 | 145.89 / 161.13 | — | — | — |

## 2. 四时间点内存与句柄记录（Private KiB / Handles）

| Target | Checkpoint | Tray Private (KiB) | Tray Handles | Explorer Private (KiB) | Explorer Delta (KiB) | Explorer Handles |
| :--- | :--- | ---: | ---: | ---: | ---: | ---: |
| windows_native_native | startup | — | — | 151492 | 0 | 2503 |
| windows_native_native | first_open | — | — | 159536 | 8120 | 2569 |
| windows_native_native | burst_open | — | — | 164484 | 13068 | 2839 |
| arem_daily | startup | 3332 | 227 | 150768 | 0 | 2485 |
| arem_daily | first_open | 96576 | 599 | 159024 | 8256 | 2573 |
| arem_daily | burst_open | 76576 | 601 | 165220 | 14452 | 2837 |
| arem_daily | after_recycle (pid 34812 -> 34036 in 82.5s) | 3340 | 228 | 164100 | 13332 | 2735 |
| arem_minimal | startup | 2892 | 186 | 149524 | 0 | 2492 |
| arem_minimal | first_open | 95940 | 598 | 156688 | 7164 | 2555 |
| arem_minimal | burst_open | 75936 | 602 | 160944 | 11420 | 2836 |
| nilesoft_default | startup | — | — | 149312 | 0 | 2488 |
| nilesoft_default | first_open | — | — | 161232 | 11936 | 2593 |
| nilesoft_default | burst_open | — | — | 172192 | 22896 | 2867 |

## 3. 进程模块加载核验

- [cold_explorer_cold_tray] `windows_native/native` (explorer PID 29896): `none`
- [cold_explorer_cold_tray] `arem/daily` (explorer PID 34756): `arem_hook.dll (sha256=8dc38bbc7475)`
- [cold_explorer_cold_tray] `arem/minimal` (explorer PID 3240): `arem_hook.dll (sha256=8dc38bbc7475)`
- [cold_explorer_cold_tray] `nilesoft/default` (explorer PID 14092): `shell.dll (sha256=6df6d0b9ee39)`
- [warm_reuse] `windows_native/native` (explorer PID 32640): `none`
- [warm_reuse] `arem/daily` (explorer PID 18012): `arem_hook.dll (sha256=8dc38bbc7475)`
- [warm_reuse] `arem/minimal` (explorer PID 17316): `arem_hook.dll (sha256=8dc38bbc7475)`
- [warm_reuse] `nilesoft/default` (explorer PID 34788): `shell.dll (sha256=6df6d0b9ee39)`

## 4. `warm_reuse` 内部 `--menu-timings` 全表导出

### `arem_daily`

```text
本进程首次图形启动（毫秒）· 平台 12.25 · 图形启动 153.16 · 组件 2.00
最近一次采集初始化了 0 个子菜单 · 未检测到 Nilesoft Shell
上次图标采集 · 候选 31 · 转换 17 · 失败 14 · 超预算 0 · 34.5 KiB · 耗时 10.43 ms
上次显示（毫秒）· 采集 10.69 · 排队 0.09 · 构建 0.34 · 显示 1.19 · 总计约 12.82
最近 31 次显示 · 中位数 / P95（毫秒）
服务探测    0.12 / 0.19   (n=31)
菜单采集（含图标）    10.19 / 11.01   (n=31)
其中图标耗时    9.86 / 10.74   (n=31)
请求传输（估算）    0.35 / 0.45   (n=31)
收到请求至窗口可见    1.73 / 2.03   (n=31)
采集中的系统与扩展初始化    0.14 / 0.38   (n=31)
请求排队与配置准备    0.09 / 0.23   (n=31)
规则解析与菜单构建    0.34 / 0.51   (n=31)
构建完成至窗口可见    1.25 / 1.59   (n=31)
探测至窗口可见（估算）    12.41 / 13.70   (n=31)
  新建窗口    197.99 / 197.99   (n=1)
  已有窗口    12.20 / 13.48   (n=30)
```

### `arem_minimal`

```text
本进程首次图形启动（毫秒）· 平台 14.26 · 图形启动 140.76 · 组件 2.09
最近一次采集初始化了 0 个子菜单 · 未检测到 Nilesoft Shell
上次图标采集 · 候选 31 · 转换 17 · 失败 14 · 超预算 0 · 34.5 KiB · 耗时 10.51 ms
上次显示（毫秒）· 采集 10.77 · 排队 0.06 · 构建 0.29 · 显示 1.98 · 总计约 13.55
最近 31 次显示 · 中位数 / P95（毫秒）
服务探测    0.12 / 0.16   (n=31)
菜单采集（含图标）    9.92 / 11.56   (n=31)
其中图标耗时    9.66 / 11.21   (n=31)
请求传输（估算）    0.35 / 0.51   (n=31)
收到请求至窗口可见    1.69 / 3.17   (n=31)
采集中的系统与扩展初始化    0.14 / 0.17   (n=31)
请求排队与配置准备    0.06 / 0.08   (n=31)
规则解析与菜单构建    0.30 / 0.45   (n=31)
构建完成至窗口可见    1.32 / 2.79   (n=31)
探测至窗口可见（估算）    12.10 / 13.82   (n=31)
  新建窗口    192.01 / 192.01   (n=1)
  已有窗口    12.04 / 13.55   (n=30)
```

