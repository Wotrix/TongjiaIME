# 开发指南

本仓库根目录是桐家输入法的 Rust 工作区。旧版 C++ 念输入法 v0.2.4 保存在[归档分支](https://github.com/Wotrix/TongjiaIME/tree/archive/nianime-v0.2.4)，两者使用不同的构建与运行环境。

[贡献指南](CONTRIBUTING.md) · [输入与排序架构](ARCHITECTURE.md) · [路线图](ROADMAP.md)

## 独立构建

在 Windows x64 安装 Rust MSVC、Visual Studio C++ 构建工具、WebView2 和 Python 3.11+，在仓库根目录运行以下命令。

```powershell
python -X utf8 scripts/build_dev.py
python -X utf8 scripts/check_dev.py
```

首条命令下载并校验雾凇拼音、万象 LTS、运行库和键盘模型，用 `tj-dict-compiler --public` 合并项目词表，输出到独立的 `target/dev-keyboard-*`。脚本不会注册输入法或修改 `dist`。用 `--edition full` 加入长上下文和语音，用 `--gram <文件路径>` 指定本机已有的 LTS 文件。手动指定的文件由开发者自行确认版本。缓存位于 `target/bootstrap-cache`，上游文件变化时先复核版本与摘要。

第二条命令用 `target/dev-path.txt` 指向的最近一次成功构建评测上下文。公开词库与发布版词库不同。[Windows CI](.github/workflows/windows-ci.yml) 要求神经重排正常加载，三组用例合计首选命中率至少 95%，每组 P95 不超过 100 毫秒。这个上限用于筛查共享机器上的严重退化。发布版仍单独检查逐键延迟和完整排序基线。

## 本地验证

```powershell
cargo check --workspace --release --locked
cargo test --locked --release -p tj-settings
python -X utf8 scripts/installer/test-audit.py
```

离线打包还需 Python 3.11 及以上、Inno Setup 6、Cargo 缓存及对应模型。默认运行 `.\scripts\build_beta.ps1` 生成键盘版，完整版加 `-Edition full`。脚本只在隔离目录测试安装，不切换系统输入法。

### 备份与报表

完成独立构建后，在 PowerShell 中运行以下回归测试。

```powershell
$folder = Get-Content -Raw -Encoding utf8 target/dev-path.txt
$env:TJ_DATA_DIR = Join-Path $folder data
$env:ORT_DYLIB_PATH = Join-Path $folder onnxruntime.dll
cargo test --release --locked -p tj-userdb -p tj-win-svc -- backup_
```

测试在临时目录构造个人数据，检查旧版兼容、分项往返、重复合并、覆盖前副本、版本保留和报表字段。手动验证使用测试账户，确认只恢复字数时不会改动应用语言。请勿把个人备份、报表或真实词库附在问题反馈中。

### 任务栏分组检查

`cargo test --release --locked -p tj-settings -- taskbar` 会创建隐藏窗口，检查分组标识、名称、图标、启动命令和安装快捷方式。手动验证时，从带 Windows 包身份的应用启动输入服务，再打开设置。任务栏应单独显示「桐家输入法设置」。重复打开应复用原窗口，Alt + V 和 Alt + W 不增加任务栏按钮。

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

发布版打包仍需单独准备 `data/tongjia.tjdict`、[万象 LTS](https://github.com/amzxyz/rime-wanxiang-data/releases/tag/LTS) 的 `data/wanxiang-lts-zh-hans.gram`、ONNX Runtime、LightGBM 等资源。完整清单见 [package.py](scripts/installer/package.py)。发布版词典使用旧工作区的校准数据。独立开发构建可直接从本仓库和公开数据生成自己的词典。

## 注册或卸载开发版

备齐上述资源后，在管理员 PowerShell 中按需运行。这些命令会更改本机输入法注册。

| 操作 | 命令 |
| --- | --- |
| 构建并注册 | `.\scripts\install_ime.ps1` |
| 卸载并保留个人数据 | `.\scripts\uninstall_ime.ps1` |

## 更新源

CNB 的 Beta 2 测试包沿用 `updates/windows-x64.json` 格式，新增独立的 `windows-x64.sig`。清单与签名必须同步发布，不能修改已签名文件的换行。Beta 2 可从设置中确认安装。以下说明针对仓库中较早的源码构建。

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
