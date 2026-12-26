# 开发指南

本仓库根目录是桐家输入法的 Rust 工作区。旧版 C++ 念输入法 v0.2.4 保存在[归档分支](https://github.com/3threes/TongjiaIME/tree/archive/nianime-v0.2.4)，两者使用不同的构建与运行环境。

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

打包需 Python 3.11 及以上、Inno Setup 6.7、Windows .NET Framework 4.x 的 64 位 C# 编译器和 WPF 组件、Cargo 缓存及对应模型。默认运行 `.\scripts\build_beta.ps1` 生成键盘版，完整版加 `-Edition full`。默认用 LZMA2 压缩，追加 `-FastExtract` 可用 Deflate 缩短安装时间。两种压缩的文件名相同，请分目录保存，每个版本和渠道只发布一种。脚本只在隔离目录测试安装，不切换系统输入法。

旧版键盘 ZIP 的完整哈希保持不变。[模型清单](updates/models.json) 中 `files` 列出当前安装的成员，`archive_only` 只用于校验旧包。在线安装器在临时目录展开旧包，按清单逐个校验并复制，升级复用也只检查当前成员。更新归档时使用新文件名、版本和哈希，重新核对 NOTICE 与数据分包的版本。

在线版使用 `.\scripts\build_beta.ps1 -Online`。首次准备数据时先运行 `python scripts/installer/package.py --edition full`，再以输出目录作为 `--compile <目录> --edition full --online` 的参数。按 `online.json` 核验 CNB 分包。词典和语言模型匹配 `scripts/installer/online-data.json` 时复用原包，无需 `publish/`。如数据变更，脚本会在 `publish/` 重建两个 ZIP，发布后同步更新分包清单。仅在隔离测试通过后发布新数据包，保持旧版本的文件及地址不变。`test-package.ps1 -Stage <目录>` 使用真实下载地址验证默认的上下文版，可用 `-Selection keyboard`、`voice` 或 `full` 检查其他组合。在线版与 `-OfflineWebView2` 互斥。

打包默认嵌入微软 WebView2 Evergreen 引导程序。加 `-OfflineWebView2` 则嵌入 x64 独立安装程序。两种包请分目录保存。首次构建从微软获取对应文件，缓存于 `target/installer/webview2/`。离线构建可预先放置已验证的 `MicrosoftEdgeWebview2Setup.exe` 或 `MicrosoftEdgeWebView2RuntimeInstallerX64.exe`。两种文件均验证 SHA-256 和 Microsoft Corporation 签名。微软更新文件后，需检查来源和签名，再更新 `package.py` 中对应的摘要。

### 安装选项

安装界面在 `scripts/installer/wizard/` 中维护。`Window.xaml` 定义布局，`Wizard.cs` 处理交互，`Reader.cs` 负责内嵌协议的排版和导航。`package.py` 从 `SCHEMES` 生成界面名称和安装方案键，调用系统的 `csc.exe` 编译窗口，再交给 Inno Setup 合成一个 EXE。`options.iss` 校验选择、同步进度并处理取消。静默安装跳过 WPF。

用 `python scripts/installer/preview/build.py` 在 `target/setup-design` 生成两份免安装预览。WPF 预览与正式安装共用控件和动画，使用 `PREVIEW` 编译选项跳过安装。Inno 原生预览用于样式对照。生成预览后，运行 `powershell.exe -STA -NoProfile -File .\scripts\installer\test-wizard.ps1` 验证阅读位置、内嵌链接、同意状态和退出确认。调试时不要在其他程序进程中直接加载正式安装界面，它会将状态写入宿主的应用目录。使用独立的测试目录和安装器的隔离参数。

打包前用 Windows PowerShell 5.1 执行 `scripts/installer/test-clean-user.ps1`，通过真实注册表只读验证缺少启动项及历史默认值的初装和恢复流程。执行 `scripts/installer/test-default.ps1`，通过模拟语言列表、注册表和服务验证默认输入法的设置、升级保留及卸载恢复。打包脚本也会运行这项测试。运行 `python scripts/installer/test-webview2.py` 可在非提权的 Inno 测试程序中检查运行时识别、补装和重试。测试以文本样本代替微软程序，最后只读查询本机环境。两个安装包共用安装互斥锁，安装测试需依次执行。

用 `scripts/installer/test-package.ps1 -Stage <构建目录>` 验证默认安装、清单和卸载。测试完整版的不同组合时加 `-Selection keyboard`、`-Selection voice`、`-Selection context` 或 `-Selection full`。新安装按 `release.json` 的 `default_profile` 检查。普通包默认 `context`，键盘包默认 `keyboard`，升级沿用原组合。检查四种组合的版本名和文件清单，安装模型不写入语音开关。交互式安装还需核对协议勾选、取消设置默认输入法、折叠保留选择和退出确认。用 `-UpgradeStage <另一构建目录>` 在同一隔离目录验证升级，`-Hosts` 另测原生文本框、Edge 和 Word。测试只把模拟的输入方案写入隔离目录，不注册输入法。正式安装固定在 `Program Files\TongjiaIME`，需要管理员权限。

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

## 候选质量模型

仓库已含 [静态权重](crates/tj-filter/src/quality_weights.rs)。常规打包不需要 Python 训练依赖。以下回放使用仓库根目录的 `data` 和空白个人词库。

```powershell
cargo build --release --locked -p tj-eval --example rank_probe
$probe = (Resolve-Path target/release/examples/rank_probe.exe).Path
python -X utf8 scripts/check_quality.py --probe $probe --check --contexts
python -X utf8 scripts/check_quality.py --probe $probe --plain --check
```

`compact_good` 和 `compact_flagged` 分别统计首屏可见的合理词和问题词，分母为同组输入前七项中的对应数量。`--check` 要求各组首屏无已标注误拼，且保留前七项中至少 90% 的已标注合理词，关闭快排时至少保留 75%。开启快排时，打包脚本加 `--contexts` 复核四种固定上文，已标注误拼回到首屏时列出上文、按键和候选并终止检查。用 `rank_probe` 的 `compact` 模式查看每条的 `visible` 和拆词步骤，用 `no-mixed` 对照关闭混输时的首选。

[第一组](data/eval/quality_review.tsv)、[第二组](data/eval/quality_blind.tsv)和[第三组](data/eval/quality_test.tsv)逐行列出拼音、合理候选与误拼。评测以原有排序为对照，逐组检查首选、前五中原有合理词的留存、新增误拼、误拼总数及含误拼的输入数。各组都用于修正过筛选规则，仅作回归。未标注的候选不能据此认定正确。

重新训练使用 Python、NumPy 和 LightGBM 4.6.0。把 `$publicRoot` 设为独立构建输出根目录，内含 `data/tongjia.tjdict` 与 `data/wanxiang-lts-zh-hans.gram`。快速模型从仓库的 `data/neural` 读取。数据和临时权重写入 `target/quality`。

```powershell
python -X utf8 scripts/prepare_quality.py --probe $probe --public-root $publicRoot
python -X utf8 scripts/train_quality.py
```

[合成词组](scripts/quality_phrases.tsv)按目标分组，并排除评测按键和目标。只有目标已进入前五时，才把未标注的非首选拼接项作为低权重负例。训练程序对照原生推理验证导出树，在两种模型配置下用验证集的合理备选选取较保守的阈值。更新时把生成的 `quality_weights.rs` 放进 `crates/tj-filter/src/`，重编探针后跑以上两组检查。

质量过滤器只决定弱拼接项能否展示。变更 25 项特征时同步更新提取器、训练脚本与导出权重，重跑有无神经模型的回归。个性化重排单独使用本地 LightGBM 动态库。

## 口语简拼与全拼接简拼回归

在 [chat_initials.tsv](data/dicts/chat_initials.tsv) 用制表符分开两栏，每一行的词头与词尾可以互相搭配。只添加自然的组合，给出逐字读音。独立短句留空首栏。运行 `cargo test --release --locked -p tj-filter chat_initials` 检查读音和键长。

在仓库根目录使用同一份词库运行。首条命令检查逐键输入、分段确认和个人选择，第二条检查首选和前五候选。

```powershell
cargo test --release --locked -p tj-session --test e2e_interaction mixed_initials_
cargo run --release --locked -p tj-eval --bin tj-eval -- --gate-cleanliness
```

用 [混拼样例](data/eval/mixed_initials.tsv) 对比模型开关。`hybrid` 保留原样，`compound` 检查词组召回，`compound_ctx` 检查带上文的术语排序。下列命令按行输出目标排名和前八候选。样例包含仍在改进的歧义输入，仅作定向对照。

```powershell
cargo run --release --locked -p tj-eval --example rank_probe -- data/eval/mixed_initials.tsv target/mixed-plain.jsonl - full
cargo run --release --locked -p tj-eval --example rank_probe -- data/eval/mixed_initials.tsv target/mixed-neural.jsonl data/neural full
```

## 快打回归

运行 `cargo test --release -p tj-ipc -p tj-win-tsf -p tj-win-svc -- --test-threads=1`。管道用例拆分长度和正文。TSF 用例让服务延迟 240 毫秒，检查按键顺序、空格、退格、连续上屏和焦点切换。服务测试使用 `TJ_DATA_DIR` 指定词库目录，确认 `yibanban`、`yi'banban`、`yi'ban'ban` 的首选和上屏结果一致。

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

成语全拼首选由 `--gate-cleanliness` 的 `idiom_full` 组检查。用 `cargo test -p tj-session --test accuracy_regression transposed_idiom` 验证错序、手动分隔、退格重打、置顶和屏蔽。

## 注册或卸载开发版

备齐上述资源后，在管理员 PowerShell 中按需运行。这些命令会更改本机输入法注册。

| 操作 | 命令 |
| --- | --- |
| 构建并注册 | `.\scripts\install_ime.ps1` |
| 卸载并保留个人数据 | `.\scripts\uninstall_ime.ps1` |

## 更新回归

- `node scripts/installer/test-update-ui.cjs` 检查提示、取消、重试和安装结果。
- `cargo test --locked --offline -p tj-settings` 检查版本比较、来源、签名与安装包缓存。
- `.\scripts\installer\test-update.ps1 -PreviousStage <旧版本目录> -Stage <新版本目录>` 在隔离目录安装旧版，再通过设置程序的启动逻辑验证升级、偏好保留和卸载。
- `.\scripts\installer\test-development-update.ps1 -Stage <新版本目录>` 用临时目录和模拟服务检查开发版替换与回退。已注册的开发版仅在普通用户权限下就地更新程序文件。

## 更新源

[来源配置](updates/sources.json) 编译进设置程序。打开设置时的自动检查和手动检查会并行读取 GitHub 与 CNB 的 [Windows x64 清单](updates/windows-x64.json)。GitHub 首选仓库 ID 接口，限流或返回无效时回退到同仓库的原始文件。只有版本、安装类型、文件名、大小和 SHA-256 一致的来源参与同一文件的测速。

发布新版本时，先统一工作区版本号，再校验签名和准备发布资产。下列命令在本地根据已生成的两个目录预览清单，校验文件名、字节数和 SHA-256。它不上传文件，也不会修改在线清单。

```powershell
python -X utf8 scripts/installer/preview_feed.py <键盘版目录> <完整版目录>
```

在线版的主输出目录为完整版，子目录 `keyboard` 为键盘版。两者兼容 Beta 1 的清单格式。确认资产无误后运行 `.\scripts\installer\sign_feed.ps1 -Feed target\installer\preview\windows-x64.json`，得到同目录的 `windows-x64.sig`。签名使用当前 Windows 用户的非导出 CNG 签名密钥，客户端只包含公钥。更换密钥前要先为旧客户端提供迁移版本。签名覆盖原始字节，发布时保留换行。

先按 `v<版本号>` 发布安装器并验证匿名下载，再一次性发布 `updates/windows-x64.json` 和 `updates/windows-x64.sig`。仅使用获准的来源。Beta 2 仅发布在 CNB。设置程序只会从验签通过的来源下载，启动前再次核对文件。清单签名和 Windows 代码签名独立。发布后指定空目录作为 `TJ_UPDATE_TEST_DIR`，再运行下列命令验证旧版可更新、当前版本不重复提示。

```powershell
cargo test --locked --release -p tj-settings -- live_signed_upgrade --ignored --nocapture
```
