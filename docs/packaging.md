# 打包与分发：Winget、Scoop 与签名

本页说明如何用 [`scripts/generate_manifests.py`](../scripts/generate_manifests.py) 从已验证的发布产物生成 Winget 与 Scoop 清单，以及 Windows Authenticode 签名应放在发布流程的哪一步。脚本只使用 Python 标准库，不依赖 PyYAML，CI 的 `python -m unittest discover -s scripts -p "test_*.py" -v` 会自动运行对应单元测试。

## 1. 生成清单

清单中的身份与元数据固定对应仓库：

- `PackageIdentifier` / Scoop 主页：`xmtlzzz.Arem`、`https://github.com/xmtlzzz/Arem`、`https://xmtlzzz.github.io/Arem/`。
- 安装器：Inno Setup `inno`、用户级安装（`Scope: user`）、x64、`UpgradeBehavior: install`，`AppsAndFeaturesEntries.ProductCode` 为 `{A7E4B910-5C3D-4E8A-9F12-6D8C2B4E10F9}_is1`（来自 `installer/arem.iss` 的 `AppId`）。
- 许可证：MIT；发布资产 URL 指向 `https://github.com/xmtlzzz/Arem/releases/download/v<version>/` 下的 `Arem-<version>-windows-x64-setup.exe` 与 `Arem-<version>-windows-x64.zip`。

在仓库根目录，先完成发布产物构建与校验（`package-windows.ps1` 与 `package-installer.ps1` 会写出 `.sha256` 伴随文件），再运行：

```powershell
python scripts/generate_manifests.py `
  --version X.Y.Z `
  --setup-sha256-file target/installer/Arem-X.Y.Z-windows-x64-setup.exe.sha256 `
  --zip-sha256-file target/dist/Arem-X.Y.Z-windows-x64.zip.sha256 `
  --release-date 2026-12-21
```

也可以省略 `--version`（默认读取 `[workspace.package].version`）、省略 `--release-date`（不写 `ReleaseDate`），或直接传 `--setup-sha256 <64-hex>` / `--zip-sha256 <64-hex>`。默认输出到 `target/manifests`，可用 `--out-dir` 覆盖。脚本会严格校验版本号（`X.Y.Z`）、64 位十六进制 SHA-256，以及 `.sha256` 伴随文件的 `<64-hex>  <精确文件名>` 格式；文件名不匹配或格式错误的校验文件会被拒绝。

输出结构：

```text
target/manifests/
├─ winget/manifests/x/xmtlzzz/Arem/<version>/
│  ├─ xmtlzzz.Arem.yaml                     # version，ManifestVersion 1.6.0
│  ├─ xmtlzzz.Arem.installer.yaml           # inno / user / x64 / 大写 SHA-256
│  ├─ xmtlzzz.Arem.locale.en-US.yaml        # 英文默认 locale
│  └─ xmtlzzz.Arem.locale.zh-CN.yaml        # 简体中文 locale
└─ scoop/arem.json                          # 便携 ZIP、小写 SHA-256、checkver/autoupdate
```

Winget 的 `InstallerSha256` 使用大写十六进制，Scoop 的 `architecture.64bit.hash` 使用小写十六进制；脚本已按各平台约定转换。清单只在最终资产确定后生成一次，任何重新签名、重新打包或替换资产后都必须重新生成，不能手改哈希。

## 2. Winget（`microsoft/winget-pkgs`）

1. 完成签名（如已启用，见下节）并核对发布资产与 `.sha256` 一致；清单中的 URL 必须指向已经公开可下载的 GitHub Release 资产。
2. Fork [`microsoft/winget-pkgs`](https://github.com/microsoft/winget-pkgs)，从最新 `master` 新建分支。
3. 把 `target/manifests/winget/manifests/x/xmtlzzz/Arem/<version>/` 整个目录复制到 fork 的同一路径 `manifests/x/xmtlzzz/Arem/<version>/`。每个版本使用独立目录，不覆盖已合并的旧版本。
4. 在本机用 Windows Package Manager 校验并试装：

   ```powershell
   winget validate --manifest target/manifests/winget/manifests/x/xmtlzzz/Arem/X.Y.Z
   winget install --manifest target/manifests/winget/manifests/x/xmtlzzz/Arem/X.Y.Z
   ```

5. 提交 PR 到 `microsoft/winget-pkgs`。新包与版本更新的标题按仓库模板填写（例如 `New package: xmtlzzz.Arem version X.Y.Z` 或对应更新说明），等待自动校验与审核。若校验提示 schema、URL 或哈希问题，回到第 1 步确认最终资产后重新生成，不要只改单字段掩盖源文件不一致。

## 3. Scoop 桶

`target/manifests/scoop/arem.json` 是完整的单文件 Scoop 清单：

- `architecture.64bit.url` 指向 GitHub Release 的 `Arem-<version>-windows-x64.zip`，`hash` 为小写 SHA-256。
- `bin` 暴露 `arem-app.exe` 与 `arem-runtime.exe`；`shortcuts` 创建 `Arem Studio` 快捷方式。
- `checkver` 为 `github`，会跟随 GitHub Releases；`autoupdate` 指向带 `$version` 占位符的 ZIP 与 `.zip.sha256`，并用正则从伴随文件提取新的 SHA-256。

发布到 Scoop 的方式：

1. 维护一个桶仓库（例如 `xmtlzzz/scoop-bucket`），把生成结果复制为桶内的 `bucket/arem.json`，提交并推送。
2. 用户通过 `scoop bucket add <桶名> https://github.com/xmtlzzz/scoop-bucket` 与 `scoop install arem` 安装；也可以把同一份 `arem.json` 提交到官方 `extras` 桶（遵循其审核约定）。
3. 新版本发布后，可运行 `scoop checkver arem` 或 `scoop update arem` 验证自动更新；若上游 `checkver`/`autoupdate` 行为变化，先更新清单并重跑 `scripts/generate_manifests.py` 对应的测试。

## 4. Windows Authenticode 签名应放在哪里

当前 `docs/release-signing.md` 只涵盖 ECDSA P-256 更新签名（`.sha256.sig`）与 SHA-256 校验；v0.2.5/v0.2.6 尚未配置 Windows Authenticode 证书，安装包仍为未签名状态。日后通过 SignPath.io、Azure Trusted Signing（或自购 EV/OV 证书）配置 Authenticode 时，签名必须嵌入到**计算任何校验文件之前**，因为签名会改变 PE 字节：

1. **内层二进制**：在 `scripts/package-windows.ps1` 把 `arem-app.exe`、`arem-runtime.exe`、`arem_hook.dll` 复制到 staging 之后、生成 `SHA256SUMS.txt` 与 ZIP 之前签名（可使用 RFC 3161 时间戳）。这样便携 ZIP、更新签名和 Inno Setup 输入的都是已签名二进制。
2. **安装器**：在 `scripts/package-installer.ps1` 调用 `ISCC.exe` 产出 `Arem-<version>-windows-x64-setup.exe` 之后、写同名 `.sha256` 之前对安装器签名。安装器内的 `AppId` / `ProductCode` 不因签名改变。
3. **校验文件与更新签名**：随后再生成 `.sha256`；`docs/release-signing.md` 的本地步骤继续按下载校验后的顺序生成 `.sha256.sig`。已生成 `.sha256` 或 `.sha256.sig` 后绝不再签名或替换资产。
4. **清单与发布**：最后运行 `scripts/generate_manifests.py`，确保 Winget `InstallerSha256` 与 Scoop `hash` 对应签名后的最终字节。在 Draft 中增加一步 `Get-AuthenticodeSignature` 校验：安装器与解压出的三个 PE 均应为 `Valid`，再把 Authenticode 验证写入 `docs/release-signing.md` 与版本说明。

在证书尚未就绪前，发布流程保持现状，不要在清单或文档中把安装包标为已做 Authenticode 签名；SHA-256 与 ECDSA 更新签名仍按 [发布签名](release-signing.md) 执行。
