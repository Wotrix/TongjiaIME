# NOTICE — 第三方开源组件、模型与数据版权声明

## Microsoft Edge WebView2

Windows 安装包内含 Microsoft Corporation 提供的 WebView2 Evergreen 引导程序或 x64 独立安装程序。WebView2 运行时适用微软的软件许可条款，作为系统共享组件安装。详见 [Microsoft Edge WebView2](https://developer.microsoft.com/zh-cn/microsoft-edge/webview2/)。

## LightGBM

Windows x64 安装包包含 Microsoft Corporation 提供的 [LightGBM 4.6.0](https://github.com/microsoft/LightGBM/tree/v4.6.0) 原生动态库，采用 MIT 许可证。版权声明与完整许可随库放在 `data/reranker/LightGBM-LICENSE.txt`。

**桐家输入法（Tongjia IME）**\
Copyright © 2026 3threes & Tongjia IME Contributors.\
本项目源代码依据 **GNU General Public License v3.0（GPL-3.0-only）** 发布，许可证全文见同级目录 [`LICENSE`](LICENSE)。

本软件在编译、打包或运行过程中使用了下列第三方开源软件、预训练模型、词库及标准数据，谨按各上游许可证要求保留其版权声明与署名。

---

## 一、离线语音识别与神经网络推理

| 组件 / 模型 | 版权所有方 / 来源 | 许可证 | 用途说明 |
| :--- | :--- | :--- | :--- |
| **Sherpa-ONNX / Icefall Zipformer2（X-ASR 中英带标点模型）** | k2-fsa / Next-gen Kaldi 社区 | Apache-2.0 | 离线中英文语音识别模型（`data/asr/x-asr/`）与 fbank 特征对齐规范 |
| **Silero VAD** | Silero Team | MIT | 离线语音端点检测与静音裁剪（`data/asr/vad/silero_vad.onnx`） |
| **ONNX Runtime** | Microsoft Corporation | MIT | 本地离线神经重排与语音识别推理引擎（动态加载 `onnxruntime.dll`） |
| **`ort`** | pykeio & Contributors | MIT / Apache-2.0 | ONNX Runtime Rust 绑定 |
| **神经候选重排底座 `chinese-ime-lm`** | `metasequoiaime/chinese-ime-lm` | Apache-2.0 | 离线字符级 Transformer 上下文候选重排模型底座（`data/neural/lm_step_v2.ort` 及可选的 `data/neural/initials/lm_step.ort`） |
| **tons** | [UER GPT-2 Chinese](https://huggingface.co/uer/gpt2-chinese-cluecorpussmall) | Apache-2.0 | 使用桐家公开语料微调并量化的上下文语言模型 |

### 神经重排模型上游训练语料署名

模型包在 `data/model-licenses/` 下保留各自的许可证、来源和相应署名文件。X-ASR 原始项目见 [Gilgamesh-J/X-ASR](https://github.com/Gilgamesh-J/X-ASR)。

简拼小模型保留原始 `data/neural/initials/model.json` 的 Apache-2.0 标记和训练数据署名。常用名词附表由本地校准词频配合 [jieba](https://github.com/fxsjy/jieba) 的名词标注和 [pypinyin](https://github.com/mozillazg/python-pinyin) 的读音生成。

按 `data/neural/model.json` 约定保留上游底座与微调语料归属：

- **C4（中文部分）**：AllenAI / HuggingFace（`allenai/c4`），许可证 **ODC-BY**
- **FineWeb-2（`cmn_Hani`）**：HuggingFaceFW（`HuggingFaceFW/fineweb-2`），许可证 **ODC-BY**
- **LCCC（CDial-GPT）**：清华大学 CoAI 小组（`thu-coai/CDial-GPT`），许可证 **MIT**
- **COIG-CQIA**：M-A-P，许可证 **Apache-2.0**
- **BelleGroup（`train_0.5M_CN`）**：BelleGroup，许可证 **Apache-2.0**
- **DeepSeek 合成单边对话语料**：依据 DeepSeek Terms of Use 生成并归属用户用于模型训练

---

## 二、Unicode 标准数据与符号 / 颜文字

| 数据源 | 版权所有方 / 来源 | 许可证 | 用途说明 |
| :--- | :--- | :--- | :--- |
| **Unicode Emoji 17.0（`emoji-test`）与 Unicode CLDR Annotations（含 `annotationsDerived`）** | Unicode, Inc. | **Unicode License v3** | Emoji 17.0 全量表情集合、分组及中文名称/拼音检索关键词 |
| **`rime_kaomoji_dict`** | aoguai 及社区原始整理者 | MIT | 颜文字面板扩展数据源 |

### Unicode® 版权与许可声明（Unicode License v3）

> Copyright © 1991-2026 Unicode, Inc. All rights reserved.\
> Distributed under the Terms of Use in <https://www.unicode.org/copyright.html> and the Unicode License v3 (<https://www.unicode.org/license.txt>).
>
> Permission is hereby granted, free of charge, to any person obtaining a copy of the Unicode data files and any associated documentation (the "Data Files") or Unicode software and any associated documentation (the "Software") to deal in the Data Files or Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, and/or sell copies of the Data Files or Software, and to permit persons to whom the Data Files or Software are furnished to do so, provided that either (a) this copyright and permission notice appear with all copies of the Data Files or Software, or (b) this copyright and permission notice appear in associated Documentation.
>
> THE DATA FILES AND SOFTWARE ARE PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT OF THIRD PARTY RIGHTS.

---

## 三、词库、语言模型、形码表与转换工具

| 组件 / 数据 | 版权所有方 / 来源 | 许可证 | 用途说明 |
| :--- | :--- | :--- | :--- |
| **[万象词库](https://github.com/amzxyz/rime-wanxiang-data/blob/main/LICENSE-SCOPE.md)** | amzxyz | CC-BY-4.0（限上游声明范围） | 词库和拼音数据 |
| **[万象 LTS 统计语言模型](https://github.com/amzxyz/RIME-LMDG/releases/tag/LTS)** | amzxyz | 以模型上游声明为准 | `wanxiang-lts-zh-hans.gram` 原文件未修改。在线安装器通过 CNB 独立分包下载，源码构建需单独准备。参见[上游说明](https://github.com/amzxyz/rime-wanxiang-data/issues/78) |
| [雾凇拼音](https://github.com/iDvel/rime-ice/tree/a324536f15d62f0f46315c4ee93f58d01d294342) 的 `8105`、`41448`、`base`、`ext` 与 `en` 词表 | iDvel 及贡献者 | GPL-3.0 | 开发构建合并去重并校准词频。许可保存在开发目录的 `rime-ice-LICENSE.txt` |
| **雾凇拼音 `radical_pinyin`** | iDvel（Dvel） | GPL-3.0 | U 模式万字级拆字词表（`data/umode_radicals.tsv`） |
| **CyIME 分类词库（`cell_dictionaries`）** | Cyletix | GPL-3.0 | 6 大可选垂直分类词库（`data/cell_dicts/*.dict.yaml`） |
| **Rime 五笔 86（`rime-wubi`）** | Rime（lotem）；码表源自 `ibus-table` | LGPL-3.0 | 五笔 86 码表（`data/wubi/wubi86.dict.yaml`） |
| **Rime 五笔 98（`rime-wubi98`）** | `cz-archive/rime-wubi98`（源自 `lotem/rime-wubi98`） | GPL-3.0 | 五笔 98 码表（`data/wubi/wubi98.dict.yaml`） |
| **新世纪五笔 06（`rime-wubi06`）** | `g178253/rime-wubi06` | Apache-2.0 | 新世纪五笔 06 码表（`data/wubi/wubi06.dict.yaml`） |
| **小鹤音形开源词表** | 开源社区（参考 `nameoverflow/juxu` 整理） | 遵循原社区开源声明 | 小鹤音形码表（`data/wubi/flypy.*.dict.yaml`） |
| **Rime 仓颉三代（`rime-cangjie-integrated`）** | `cangjie-system` | LGPL-3.0 | 仓颉三代码表（`data/wubi/cangjie3.dict.yaml`） |
| **Rime 仓颉五代（`rime-cangjie`）** | Rime / 倉頡之友·馬來西亞（Jackchows） | LGPL-3.0 / MIT | 仓颉五代码表（`data/wubi/cangjie5.*.dict.yaml`） |
| **Rime 仓颉六代（`rime-cangjie6`）** | `rime-aca/rime-cangjie6` | GPL-3.0 | 仓颉六代码表（`data/wubi/cangjie6.dict.yaml`） |
| **OpenCC** | BYVoid（Carbo Kuo） | Apache-2.0 | 中文简繁词组级转换词表（`data/opencc/STCharacters.txt`、`STPhrases.txt`） |
| **ECDICT** | skywind3000（Linwei） | MIT | 离线英汉双语释义与快捷翻译词表（`data/en_gloss.tsv`） |

> 详细形码上游固定提交与来源清单另见 [`data/wubi/NOTICE.md`](data/wubi/NOTICE.md)。

---

## 四、Rust 依赖与桌面运行时

| 组件 | 版权所有方 / 来源 | 许可证 | 用途说明 |
| :--- | :--- | :--- | :--- |
| **`windows` / `windows-sys` / `windows-core`** | Microsoft Corporation | MIT OR Apache-2.0 | Windows TSF、Direct2D/DirectWrite、Win32/DPAPI/WASAPI 原生绑定 |
| **`webview2-com` & Microsoft Edge WebView2** | WebView2 社区 / Microsoft | MIT OR Apache-2.0 / Microsoft 许可 | 桌面设置中心宿主视图 |
| **`serde` / `serde_json`** | Erick Tryzelaar & David Tolnay | MIT OR Apache-2.0 | 配置、IPC 与个人词库序列化 |
| **`memmap2`** | Dan Burkert & Evgeniy Reizner | MIT OR Apache-2.0 | 词典与语言模型零拷贝内存映射 |
| **`anyhow` / `thiserror`** | David Tolnay | MIT OR Apache-2.0 | 错误处理 |
| **`rustc-hash`** | The Rust Project Developers | MIT OR Apache-2.0 | 高性能哈希表 |
| **`smallvec`** | The Servo Project Developers | MIT OR Apache-2.0 | 栈上小数组优化 |
| **`self_cell`** | Lukas Bergdoll | Apache-2.0 | 自引用安全封装 |

---

## 五、商标与品牌说明

- 「桐家输入法」「Tongjia IME」名称及项目专属图标标志的著作权与品牌权益归项目作者（3threes）所有。GPL-3.0 协议授予的是源代码与软件的使用、修改和再分发权利，**并不自动授予商标或官方背书许可**。
- 修改后重新分发的衍生版本，请按照 GPL-3.0 第 5 条明确标注修改记录，并避免使用易与官方发行版混淆的名称或图标。
- 本文档提及的其他所有产品名称、模型名称与商标均归其各自权利人所有。

如发现任何署名遗漏、许可证标注偏差或版权疑问，请联系 `wotrix@foxmail.com`，我们将在核实后第一时间修正或处理。
