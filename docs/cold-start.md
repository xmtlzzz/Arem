# 首次右键的启动耗时

托盘服务在收到首次界面请求后才开始初始化图形环境。此前，Direct3D 启动后，主题初始化还要等 DirectWrite 查找等宽字体、缺失字体的回退结果和系统界面字体。现在这三次查询与图形设备启动并行，复用 GPUI 的后台执行器和本进程的字体缓存。字体选择仍由 GPUI 完成。升级 gpui-component 时需核对缺失字体探测用的名称，并重跑下方对照。

文件和空白处右键沿用 Explorer 的菜单探测。开启任务栏菜单后，已有监听器确认按下右键的位置是任务栏空白处、且修饰键符合配置时，才发送一次准备请求。拖动取消时不会显示菜单，未使用的隐藏窗口按现有策略回收。无需额外轮询、常驻窗口或图形设备。

## 本机实测

2026-12-13，Windows x64，常规依赖，`dist` 优化的测试程序，每种路径各启动 15 个新进程。每对样本中并行路径都更快，配对耗时差的中位数为 81.52 毫秒。

| 指标 | 串行 | 并行 |
| --- | ---: | ---: |
| 隐藏窗口就绪中位数 | 281.49 ms | 198.81 ms |
| 隐藏窗口就绪 P95 | 290.20 ms | 217.16 ms |
| 平台创建中位数 | 19.41 ms | 19.54 ms |
| 图形启动中位数 | 155.50 ms | 152.31 ms |
| 组件及主题初始化中位数 | 81.46 ms | 2.68 ms |
| 创建隐藏窗口中位数 | 23.66 ms | 23.99 ms |
| 就绪时进程私有内存中位数 | 87,724 KiB | 87,200 KiB |

总耗时中位数下降 29.4%。P95 用最近秩法，15 个样本中取最大值。各阶段分位数不能相加。图形启动本身的中位数仍超过 150 毫秒，未达到首次菜单显示目标。内存数据包含已创建的图形设备，空闲托盘占用需另测。

另用精简构建脚本打包，ZIP 从 6,849,955 增至 6,850,541 字节。EXE 和 DLL 共 18,349,568 字节，本机 Nilesoft Shell 1.9.18 的 EXE 和 DLL 共 2,190,336 字节。Arem 的 EXE 包含 Studio，体积差异不能用于估算响应时间。

## 复测方法

在 Windows x64 MSVC 环境中运行以下命令。未缓存依赖时去掉 `-Offline`。

```powershell
$samples = ./scripts/measure-cold-start.ps1 -Profile dist -Pairs 15 -Offline
$samples | Format-Table
```

脚本交替改变每组的执行顺序。每个样本使用同一测试程序启动新进程，使用默认配置，创建一个不可见的真实菜单窗口后退出。系统缓存不清空。串行对照只关闭并行字体查询。脚本不注册扩展、不打开托盘、不发送鼠标或键盘输入。

输出中的 `platform`、`launch`、`init`、`window` 和 `total` 使用微秒。计时从构造 GPUI 应用前开始，到观察到隐藏窗口可用为止。`private_kib` 是该时刻测试进程的私有内存。此测试不含 Explorer 枚举扩展、图标采集、菜单内容绘制和显示。

要查看真实菜单，请在第一次打开菜单后关闭它，尽快运行 `arem-app.exe --menu-timings`。新增的首次图形启动数据每个进程只记录一次。它可能与菜单采集重叠，也可能发生在打开 Studio 时，不能与已有的请求耗时相加。托盘进程空闲交接后会清空记录。

## 与 Nilesoft Shell 的差异

- Nilesoft 的 [Initializer.cpp](https://github.com/moudey/Shell/blob/81ec1a410d1277efa58aff52be912a254f66e5a3/src/dll/src/Initializer.cpp#L79-L133) 在创建缓存时加载配置、映射图像并初始化字体。Arem 让字体准备和图形启动重叠，保留按需启动及空闲回收。缓存生命周期仍限制在当前进程内。
- Nilesoft 在 [ContextMenu.cpp](https://github.com/moudey/Shell/blob/81ec1a410d1277efa58aff52be912a254f66e5a3/src/dll/src/ContextMenu.cpp#L6342-L6394) 处理系统菜单的弹出、测量和绘制消息。Arem 已能延迟加载子菜单，主菜单仍需创建独立 GPUI 窗口。后续可以用[原生原型](native-prototype.md)验证常用菜单的绘制成本，先补齐图标、快捷栏、深色主题与真实命令回传，再评估是否切换。
- Nilesoft 可以[按命令标识查找图像](https://github.com/moudey/Shell/blob/81ec1a410d1277efa58aff52be912a254f66e5a3/src/dll/src/ContextMenu.cpp#L839-L862)。Arem 的[现有缓存](../crates/arem-app/src/icon_cache.rs)以图像内容为键，命中时 Explorer 已完成采集。后续可先测量明确配置了替代图标的命令，评估在采集前省掉原图转换的收益。动态扩展、未知命令和检查器原始快照仍需保留原图。
- 这次对照使用 Nilesoft 公开源码和本机安装文件。未切换右键扩展，无法据此给出两款应用的实机延迟排名。
