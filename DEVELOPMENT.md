# 开发指南

本仓库根目录是桐家输入法的 Rust 工作区。旧版 C++ 念输入法 v0.2.4 保存在[归档分支](https://github.com/Wotrix/TongjiaIME/tree/archive/nianime-v0.2.4)，两者使用不同的构建与运行环境。

[贡献指南](CONTRIBUTING.md) · [输入与排序架构](ARCHITECTURE.md) · [路线图](ROADMAP.md)

## 本地验证

使用 Windows 10 / 11 x64、Rust MSVC 工具链、Visual Studio C++ 构建工具和 WebView2。模型下载与打包工具需要 Python 3.11 或更高版本。

```powershell
cargo check --workspace --release --locked
cargo test --locked --release -p tj-settings
python -X utf8 scripts/installer/test-audit.py
```

离线打包还需 Python 3.11 及以上、Inno Setup 6、Cargo 缓存及对应模型。运行 `.\scripts\build_beta.ps1 -Edition keyboard` 或 `.\scripts\build_beta.ps1 -Edition full`。脚本只在隔离目录测试安装，不切换系统输入法。

## 模型

在仓库根目录运行下载脚本。它会自动测速、换源并校验文件。键盘模型约 34 MB，含长上下文和离线语音的全部模型约 319 MB。

```powershell
python scripts/fetch_models.py keyboard
python scripts/fetch_models.py full --probe
python scripts/fetch_models.py full
python scripts/fetch_models.py full --check
python scripts/test_fetch_models.py
```

可将 `full` 换成 `keyboard`、`tons` 或 `voice` 单独下载。默认写入仓库的 `data`，用 `--output target/model-check` 可隔离验证。已匹配文件自动跳过，替换改过的模型需显式传入 `--force`。`--check` 只读本地文件。

[模型清单](updates/models.json) 固定发布标签、各包的大小、完整 SHA-256、前 512 KiB 的 SHA-256 和解压文件摘要。每次发布新模型使用新标签与文件名，随包保留授权、语料署名和模型元数据。先将 ZIP 和校验值上传至 CNB，在 GitHub 建立同名模型发布页并附校验值。更新清单后可在 GitHub Actions 手动运行 [Mirror model packs from CNB](.github/workflows/mirror-models.yml)，仅补齐缺少的模型 ZIP，同名附件冲突时停止。

实际打包仍需单独准备 `data/tongjia.tjdict`、[万象 LTS](https://github.com/amzxyz/RIME-LMDG/releases/tag/LTS) 的 `data/wanxiang-lts-zh-hans.gram`、ONNX Runtime、LightGBM 等资源。完整清单见 [package.py](scripts/installer/package.py)。现有词典编译器依赖旧工作区的原始数据，单独克隆本仓库无法直接重建该词典。

## 注册或卸载开发版

备齐上述资源后，在管理员 PowerShell 中按需运行。这些命令会更改本机输入法注册。

| 操作 | 命令 |
| --- | --- |
| 构建并注册 | `.\scripts\install_ime.ps1` |
| 卸载并保留个人数据 | `.\scripts\uninstall_ime.ps1` |

## 更新源

[来源配置](updates/sources.json) 编译进设置程序。手动检查会并行读取 GitHub 与 CNB 的 [Windows x64 清单](updates/windows-x64.json)。GitHub 首选仓库 ID 接口，限流或返回无效时回退到同仓库的原始文件。只有版本、安装类型、文件名、大小和 SHA-256 一致的来源参与同一文件的测速。

发布新版本时，先统一工作区版本号，再校验签名和准备发布资产。下列命令在本地根据已生成的两个目录预览清单，校验文件名、字节数和 SHA-256。它不上传文件，也不会修改在线清单。

```powershell
python -X utf8 scripts/installer/preview_feed.py <键盘版目录> <完整版目录>
```

在两端以 `v<版本号>` 为标签上传相同的已签名安装包。核对匿名下载、大小和摘要后，再将 `target/installer/preview/windows-x64.json` 的内容同步至两个仓库 main 的 `updates/windows-x64.json`。未对外发布的安装包不写入清单。联网检查两个来源可运行以下命令。

```powershell
cargo test --locked --release -p tj-settings -- live_update_source --ignored --nocapture
```

下载需再次点击。校验成功后安装包保存到系统「下载」目录，不会自动运行。SHA-256 用于核对文件，当前客户端尚未验证发布清单的数字签名。旧构建需要重新编译设置程序才能使用双源下载。
