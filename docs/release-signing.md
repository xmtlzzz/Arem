# Arem Windows x64 发布签名

GitHub Actions 构建、测试并创建发布草稿。在构建前和创建草稿前，工作流都会检查同名标签是否已有发布记录。如果已有正式版或草稿，工作流会停止。维护者在本机核对构建来源、签名并上传，最后复核远端文件并手动发布。

## 密钥和签名格式

- 私钥保存在发布者当前 Windows 用户的 CNG 密钥库中，名称为 `Arem.Update.P256.v1`，不可导出。CI 无需访问私钥。
- 客户端内置[公钥](../assets/update-p256.pub)。它采用 72 字节的 CNG `EccPublicBlob` 格式。[测试向量及公钥指纹](../assets/update-key.md)可用于独立核验。
- 安装包和便携 ZIP 各有一份 `.sha256` 文件和一份 `.sha256.sig` 文件。签名原文依次为小写十六进制 SHA-256 摘要、两个空格、精确的带版本文件名。使用 ASCII 编码，无 BOM、前缀、换行或行尾空格。
- 对原文计算 SHA-256 并用 ECDSA P-256 签名。输出采用 IEEE P1363 编码，依次写入 32 字节的 `r` 和 32 字节的 `s`。签名只绑定摘要和文件名。若需要 Windows Authenticode 签名，请在生成校验文件之前完成。

## 维护者操作

在 PowerShell 中把版本、目录和运行 ID 替换为实际值。任意一步失败都应停止并检查原因。

```powershell
$repo='xmtlzzz/Arem'; $version='X.Y.Z'; $tag="v$version"
$zip="Arem-$version-windows-x64.zip"; $setup="Arem-$version-windows-x64-setup.exe"
```

**1) 确认可信来源。** 在 Actions 找到为该 tag 构建的成功 `Release` 运行；确认 Draft 仍为 Draft、非 prerelease，运行对应本次 tag/commit，四个资产（两包及各自 `.sha256`）来自该运行（上传者通常为 `github-actions[bot]`）。`workflow_dispatch` 的 `headSha` 可能指向默认分支，必须检查运行 checkout 和 `Validate tag and workspace version` 日志确认实际 tag。来源不明、运行失败、资产被替换或 Draft 已有 `.sig` 时停止。

```powershell
gh release view $tag --repo $repo --json isDraft,isPrerelease,assets
gh run list --repo $repo --workflow release.yml --limit 10
$runId='RUN_ID'
gh run view $runId --repo $repo --json event,headSha,status,conclusion,url
gh api "repos/$repo/commits/$tag" --jq .sha
```

**2) 下载四资产并核对 tag/commit 与摘要。** 只从上述可信 Draft 下载，使用全新目录；不要把 fork、PR、镜像或第三方同名文件当来源。若 `gh` 无法按 tag 定位 Draft，用已登录维护者会话从 Draft 页面仅下载这四个文件。

```powershell
$dir="D:\Arem-release\$tag"
if (Test-Path -LiteralPath $dir) { throw "目录已存在: $dir" }
New-Item -ItemType Directory -Path $dir | Out-Null
gh release download $tag --repo $repo --dir $dir --pattern "Arem-$version-windows-x64*"
$names=@($zip,"$zip.sha256",$setup,"$setup.sha256")
if (@(Get-ChildItem -LiteralPath $dir -File).Count -ne 4 -or @($names | Where-Object { !(Test-Path -LiteralPath (Join-Path $dir $_) -PathType Leaf) }).Count) { throw 'Draft 必须恰好有四个预期资产' }
foreach ($name in @($zip,$setup)) {
  $p=Join-Path $dir $name
  $raw=[IO.File]::ReadAllText("$p.sha256")
  if ($raw -cnotmatch '^([0-9A-Fa-f]{64})  ([^\r\n]+)\r?\n?$' -or $Matches[2] -cne $name) { throw "校验文件格式/名称错误: $name" }
  $expected=$Matches[1].ToLowerInvariant()
  if ((Get-FileHash -LiteralPath $p -Algorithm SHA256).Hash.ToLowerInvariant() -cne $expected) { throw "SHA-256 不匹配: $name" }
}
```

核对第 1 步中 tag 指向的 commit 与可信运行一致（tag push 比对 `headSha`；`workflow_dispatch` 以 checkout/日志为准）。摘要只证明字节与 `.sha256` 一致，必须结合来源判断；任一不符即停止，不要重新生成 `.sha256` 掩盖问题。

**3) 本机双包签名并只校验。** 执行前确认 `scripts/sign-release.ps1` 来自受评审提交；脚本只用 `-Directory`、`-Version`（不带 `v`）和可选 `-VerifyOnly`，通过当前用户 CNG 使用 `Arem.Update.P256.v1` 且不导出私钥。正常生成且只生成 `$zip.sha256.sig` 与 `$setup.sha256.sig` 两枚 64 字节文件；`-VerifyOnly` 不写入也不打开私钥。

```powershell
Set-Location '<受评审的仓库根目录>'
./scripts/sign-release.ps1 -Directory $dir -Version $version
./scripts/sign-release.ps1 -Directory $dir -Version $version -VerifyOnly
```

**4) 上传两枚签名，不覆盖。** 只在签名生成且 `-VerifyOnly` 通过后执行。严禁 `--clobber`；若提示同名文件已存在，停止，不要覆盖、删除重传或改名，先人工查清 Draft 来源。

```powershell
$zipSig=Join-Path $dir "$zip.sha256.sig"; $setupSig=Join-Path $dir "$setup.sha256.sig"
gh release upload $tag $zipSig $setupSig --repo $repo
```

**5) 重下载核验并人工发布。** 上传后重下载到另一个全新目录，核对远端只有六个预期资产、六个文件与签名时本地文件 SHA-256 逐字节一致，再对远端副本跑 `-VerifyOnly`。

```powershell
$verify="$dir-verify"
if (Test-Path -LiteralPath $verify) { throw "验证目录已存在: $verify" }
New-Item -ItemType Directory -Path $verify | Out-Null
$six=@($zip,"$zip.sha256",$setup,"$setup.sha256","$zip.sha256.sig","$setup.sha256.sig")
$remote=@(gh release view $tag --repo $repo --json assets --jq '.assets[].name')
if ($remote.Count -ne 6 -or @($six | Where-Object { $remote -cnotcontains $_ }).Count) { throw '远端资产集合不符' }
gh release download $tag --repo $repo --dir $verify --pattern "Arem-$version-windows-x64*"
foreach ($name in $six) {
  if ((Get-FileHash -LiteralPath (Join-Path $dir $name) -Algorithm SHA256).Hash -cne (Get-FileHash -LiteralPath (Join-Path $verify $name) -Algorithm SHA256).Hash) { throw "远端内容变化: $name" }
}
./scripts/sign-release.ps1 -Directory $verify -Version $version -VerifyOnly
```

复核发布说明、标签和资产，确认草稿仍未发布且不含内部路径或敏感信息，再到 GitHub 页面手动发布。Pages 的下载检查只验证包和校验文件，不能代替签名检查。

## 客户端验证范围和密钥轮换

- 新版 Studio 在线升级要求安装器签名。新版便携脚本使用 `-Latest` 下载更新时也要求 ZIP 签名。缺少签名、签名长度错误、摘要或文件名不符都会中止安装。
- 为兼容旧包，手动指定 `-Package` 时允许缺少签名，但已有签名必须通过验证。已发布的 v0.2.3 客户端只执行旧版完整性检查。
- 更换密钥前，先用原密钥签发包含新公钥的过渡版本。跳过该版本的用户需要手动迁移。若先丢失原私钥，无法靠同名新密钥恢复信任，用户需要从独立核验过的来源重新安装。
