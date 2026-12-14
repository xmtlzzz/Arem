# A-04 Gate A 内置图标跳过对比实验报告

- Run ID: `a04-gate-a-cedb8a7-v2`
- Captured (UTC): `2026-12-14T05:09:49.4755483Z`
- Target: 隔离目录本地 TXT (`minimal-equivalent.toml` + `compact_quick_actions = true`)，每档 `30` 次热态交替样本
- **图标耗时 P50 降幅**: `14.53%`（门槛 ≥ 20%）
- **整体像素变化 P95 回退**: `7.73%`（门槛 ≤ 5%）
- **Gate A 结论**: **NO-GO (保持默认关闭 icon_skip_mode = off，仅留实验开关)**

| Mode | Valid/Total | Icons P50 / P95 (ms) | Capture P50 (ms) | Internal P50 / P95 (ms) | Pixel P50 / P95 (ms) | Converted / Cand | Skipped / WouldSkip | Image KiB |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `off` | 30/30 | 11.22 / 12.5 | 11.49 | 13.82 / 15.34 | 159.94 / 161.78 | 17/31 | 0/0 | 34.5 |
| `observe_only` | 30/30 | 11.53 / 12.95 | 11.89 | 14.36 / 15.66 | 159.46 / 162.09 | 17/31 | 0/5 | 34.5 |
| `enabled` | 30/30 | 9.59 / 10.54 | 10.01 | 12.42 / 13.65 | 158.21 / 174.28 | 17/31 | 5/0 | 34.5 |
