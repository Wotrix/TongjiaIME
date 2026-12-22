# 开发指南

本仓库根目录是桐家输入法的 Rust 工作区。旧版 C++ 念输入法 v0.2.4 保存在分支 `archive/nianime-v0.2.4`，两者使用不同的构建与运行环境。

## 本地验证

使用 Windows x64、Rust MSVC 工具链、Visual Studio C++ 构建工具和 WebView2。源码不附带生成好的二进制词典、统计语言模型、大模型权重或个人数据。完整输入与打包测试需要在本地准备这些资源，文件清单见 [package.py](scripts/installer/package.py)。输入法测试包尚未发布。

```powershell
cargo test --locked --release -p tj-settings
python -X utf8 scripts/installer/test-audit.py
```

离线打包还需 Python 3.11 及以上、Inno Setup 6、Cargo 缓存及对应模型。运行 `.\scripts\build_beta.ps1 -Edition keyboard` 或 `.\scripts\build_beta.ps1 -Edition full`。脚本只在隔离目录测试安装，不切换系统输入法。

## 更新源

[来源配置](updates/sources.json) 编译进设置程序。GitHub 使用仓库数字 ID，读取 `main` 的 [Windows x64 更新清单](updates/windows-x64.json)。如需启用 CNB 镜像，先将同一清单同步到 CNB 的 main，确认匿名访问能返回 JSON，再向来源数组追加含 `provider` 为 `cnb`、`repository` 为组织和仓库路径的条目，重新构建设置程序。按配置顺序尝试，首个有效响应生效。GitHub 先按 ID 查询，匿名接口限流时使用仓库名读取原始文件。改名后需同步修改 sources.json 中的仓库名和对应测试。

发布新版本时，先统一工作区版本号，再校验签名和准备发布资产。下列命令在本地根据已生成的两个目录预览清单，校验文件名、字节数和 SHA-256。它不上传文件，也不会修改在线清单。

```powershell
python -X utf8 scripts/installer/preview_feed.py <键盘版目录> <完整版目录>
```

确认实际发布页已提供对应文件后，核对 `target/installer/preview/windows-x64.json`，将确认过的清单提交到 `updates/windows-x64.json`。切勿把仅供本地测试的安装包写入线上清单。用下列命令在显式联网时检查已发布的清单。

```powershell
cargo test --locked --release -p tj-settings -- live_update_source --ignored --nocapture
```

设置页仅引导到仓库发布页。尚未实现安装包签名验证、自动下载或自动执行更新。此前生成的测试包需要换用包含更新入口的新构建，才能使用检查更新功能。
