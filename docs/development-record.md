# NianIME Core 开发进度

## 里程碑

### 2026-07-23：真实多源词库构建管线

**完成：**

- 建立 `tools/nlf_builder` 离线词库构建系统，支持 NLF v1 中间格式和
  runtime `.dict` 导出。
- 接入固定版本的 THUOCL、Rime 和 Jieba 真实上游词库，原始数据统一保存在
  `third_party/`，与 `data/generated/` 生成物分离。
- 完成 Rime、Jieba、THUOCL source adapter、同源去重、跨源词频合并、
  中文过滤、拼音生成和确定性排序。
- 正式生成 `core.nlf`、`tech.nlf`、`core.dict`、`tech.dict` 和
  `skipped.tsv`。
- `core` 词库达到 2,084,549 条，`tech` 词库达到 12,854 条。
- Python 测试 37 项通过，CTest 1/1 通过；现有 C++ loader 对正式生成词库
  实现零跳过、零错误加载，`LexTrie` 插入和精确查询验证通过。

**技术决策：**

- 词库构建保持纯离线，不修改 C++ runtime、loader、decoder、DAG、
  Viterbi、拼音切分器或词库运行时架构。
- 同一来源的重复词保留最高词频，不同来源的同词词频相加；source 信息仅用于
  构建统计和调试，不增加 NLF 第五列。
- Rime 和 Jieba 进入 `core/common`，THUOCL IT 独立进入 `tech`。
- 上游版本通过 commit 固定，Jieba 官方 `dict.txt` 额外使用 Git blob
  校验，保证生成过程可复现。

**正式产物：**

```text
data/generated/
├── core.nlf       2,084,549 entries
├── core.dict      2,084,549 entries
├── tech.nlf          12,854 entries
├── tech.dict         12,854 entries
└── skipped.tsv        3,599 skipped rows
```

---

### 2026-07-22：词库模块 nian_lexicon

**完成：**
- `src/input/lexicon/` 目录，7 个文件
- `WordEntry` 词条结构：中文词 + 拼音列表 + 词频 + 预留扩展字段
- `LexTrie`：拼音→候选词 Trie 索引，支持 exact/prefix 查询
- `LexiconDict`：实现 `engine::IDict` 接口，通过 trie 提供候选词
- `Loader`：文本词库加载器，解析 `data/core.dict` 格式
- 测试词库 `data/core.dict`：107 个词条，覆盖单字/双字/三字
- 18 个新单元测试：WordEntry / Trie / Loader / Dictionary / Decoder集成
- 未修改 pinyin 和 decoder 已有架构

**技术决策：**
- Trie 按全拼字符串（字符级）索引，而非按音节分割索引
- 词条按 frequency 降序排序
- Loader 错误行跳过并记录，不中断整体加载
- `LexiconDict` 通过 `engine::IDict` 虚接口与 decoder 解耦

**新增文件：**
```
src/input/lexicon/
├── word_entry.h         ← 词条数据结构（中文+拼音列表+词频+flags）
├── trie.h/cpp           ← Trie 索引（O(L) 精确搜索）
├── dictionary.h/cpp     ← IDict 实现
└── loader.h/cpp         ← 文本词库加载

data/
└── core.dict            ← 测试词库（107条）

tests/unit/
└── test_lexicon.cpp     ← 18 个单元测试
```

---

### 2026-07-21：核心框架与拼音引擎

**完成：**
- 项目初始化，CMake 构建系统搭建
- 四层架构设计与核心铁则制定
- 拼音切分器 `nian_split`（从水杉提取）
- 内嵌拼音模式 `nian_direct`（参考水杉设计）
- 动作系统 `nian_action`、组合状态 `nian_composition`
- 词典接口 `nian_dict` + 内存词典 `nian_dict_memory`
- C ABI 接口定义
- 36 个单元测试全部通过

**技术决策：**
- 引擎输出「动作」而非直接操作 UI，保持跨平台性
- 词典抽象为 `IDict` 接口，支持内存/SQLite 多种实现
- 测试框架自定义轻量断言，避免 gtest 依赖

**来源说明：**
- `nian_split` 的 417 音节列表和 DP 算法直接提取自水杉 `quanpin_utils.cpp`
- 其他模块参考水杉设计思路后自己实现

---

## 当前状态

### ✅ 已实现模块

| 模块 | 文件 | 说明 |
|-----|------|------|
| 拼音切分器 | `src/engine/nian_split.h/cpp` | 417音节 + 贪心/DP双算法 |
| 内嵌拼音模式 | `src/engine/nian_direct.h/cpp` | 按键→动作序列 |
| 动作系统 | `src/engine/nian_action.h` | CommitText/DeleteBackward/MoveCursor |
| 组合状态 | `src/engine/nian_composition.h` | 拼音串 + 光标 |
| 词典接口 | `src/engine/nian_dict.h` | IDict 抽象接口 |
| 内存词典 | `src/engine/nian_dict_memory.cpp` | 8条测试数据 |
| UTF-8工具 | `src/base/unicode.h/cpp` | |
| FNV-1a哈希 | `src/base/hash.h/cpp` | |
| 解码器 | `src/input/decoder/` | DAG + Viterbi + Top-K |
| 拼音引擎 | `src/input/pinyin/` | syllable/normalize/fuzzy/splitter |
| **🆕 词库模块** | `src/input/lexicon/` | WordEntry + LexTrie + Loader + LexiconDict |

### ❌ 待实现模块

| 模块 | 优先级 | 说明 |
|-----|-------|------|
| 用户词库 | P0 | 持久化 + 词频学习 |
| AI模块 | P1 | 整句补全、智能预测 |
| 语音模块 | P1 | ASR 适配层 |
| Windows TSF | P2 | 基于水杉 ImeTsf 改造 |
| macOS/iOS/Android | P2 | 各平台适配层 |

---

## 踩坑记录

| 问题 | 解决方案 |
|-----|---------|
| `size_t` 重定义冲突 | 包含 `<stddef.h>` 并使用 `extern "C"` |
| `status::Status` 不合法 | 改用 `Status` + `using base::Status;` |
| C4819 编码警告 | 使用 `/utf-8` 编译选项 |
| CMake 不检测新文件 | 删除 `CMakeCache.txt` 后重新配置 |
| Python 写 C 文件换行 | 使用 `r'...'` 原始字符串 |
| 测试二进制不更新 | 删除 .obj 文件 + Rebuild |
| Loader CWD 路径错误 | `../data/core.dict` → `data/core.dict` 从项目根运行 |
| apply_patch 中文匹配失败 | 使用 PowerShell 字符串替换 |
| 两个 trie.cpp 文件名冲突 | CMake 自动分配唯一 .obj 路径 |

---

## 下一步计划

### P0：集成测试通过

- 修复测试超时问题（可能由 Viterbi 在大词库下的性能导致）
- 确认 `nihao` → `你好` 全链路通过

### P1：用户词库

- SQLite 持久化
- 词频自动学习

### P2：平台适配

- Windows TSF
- macOS / iOS / Android

---

## 后续开发记录

### 2026-07-22：测试/构建集成问题确认与修复

**最终结论：**
- 此前出现的测试卡住、超时现象不是 decoder 算法性能问题。
- `find_segments()`、DAG 构造、Viterbi 搜索和 Top-K 候选生成均不是本次问题根因。
- 问题来自 Windows 测试和构建集成：源码编码、测试资源路径以及测试注册不完整。

**确认的问题：**
- MSVC 未统一使用 UTF-8 编译，导致 C++ 源码中的中文字符串与 UTF-8 词库内容比较失败。
- 测试通过相对路径读取 `data/core.dict`，从构建目录、CTest 或 Visual Studio Test Explorer 启动时会受当前工作目录影响。
- 已实现的 lexicon-decoder 集成测试没有完整加入测试入口，因此此前并未实际执行。

**最小修复：**
- 仅为 MSVC 增加 `/utf-8` 编译选项，并让测试目标继承该设置。
- 通过 CMake 提供稳定的测试资源路径，测试不再依赖启动时的当前工作目录。
- 将 `test_lexicon.cpp` 和 lexicon-decoder 集成测试加入现有测试目标及注册入口。
- 词库加载失败时输出预期路径、实际使用路径和失败原因。
- 未修改 decoder、DAG、Viterbi、Top-K、拼音切分器或词库运行时架构。

**历史记录说明：**
- 前文“可能由 Viterbi 在大词库下的性能导致”是调查阶段的初步猜测，现已由后续验证排除。
- 前文记录 `data/core.dict` 为 107 条；后续按当前 loader 规则重新核验，实际为 **71 条有效词条**。旧记录保留，用于反映当时的开发过程。

**验证结果：**
- C++ 测试程序实际执行 71 项测试并全部通过。
- CTest：1/1 通过（该 CTest 项内部运行完整的自定义测试集合）。
- lexicon 单元测试与 lexicon-decoder 集成测试均已实际执行。

---

### 2026-07-22：NLF v1 与 THUOCL 离线词库构建系统

**目标：**
- 建立独立的离线词库生成流程，将现有种子词库和固定版本 THUOCL 转换为 NianIME 可维护的中间格式，再导出为当前 C++ loader 可直接读取的 runtime `.dict`。
- 保持 C++ runtime 干净，不在运行时加入 Python、拼音生成或原始数据处理逻辑。

**新增目录：**

```text
third_party/THUOCL/
├── README.md
└── source/                         # THUOCL 原始仓库，不与生成物混放

tools/nlf_builder/
├── README.md
├── requirements.txt
├── cleaner.py                      # 中文、词频和拼音合法性检查
├── pinyin_converter.py             # 汉字转无声调小写拼音音节
├── build_nlf.py                    # 多源清洗、合并、标记、去重和排序
├── exporter.py                     # NLF v1 导出 runtime .dict
└── tests/                           # Python 构建器测试

data/generated/
├── core.nlf
├── tech.nlf
├── core.dict
├── tech.dict
└── skipped.tsv
```

**THUOCL 来源固定：**
- 上游仓库：`thunlp/THUOCL`
- 固定 Commit：`a30ce79d895d01ab5132a5c74c29703ff7efb4cc`
- 获取、校验和更新方式记录在 `third_party/THUOCL/README.md`。
- 原始文件保存在 `third_party/THUOCL/source/data/`，不手工复制到 runtime 数据目录。

**接入分类：**

| 输入文件 | 输出集合 | 标签 |
|---------|---------|------|
| 现有 `data/core.dict` | core | `common` |
| `THUOCL_diming.txt` | core | `place` |
| `THUOCL_lishimingren.txt` | core | `history` |
| `THUOCL_chengyu.txt` | core | `idiom` |
| `THUOCL_IT.txt` | tech | `tech` |

**NLF v1 格式：**

```text
word<TAB>pinyin syllables<TAB>frequency<TAB>tag
```

示例：

```text
人工智能\tren gong zhi neng\t90000\ttech
```

- UTF-8 编码，每行固定 4 列，以 Tab 分隔。
- 拼音为无声调、小写 ASCII，每个汉字对应一个音节，音节间使用空格。
- NLF 是可直接用文本编辑器查看的中间格式，不直接交给 C++ loader。
- `tag` 用于保留词条来源和类别，方便后续检查、重新分组和扩展。

**runtime `.dict` 格式保持不变：**

```text
word pinyin1 pinyin2 ... frequency
```

- `exporter.py` 校验 NLF 后移除 `tag` 列，生成兼容现有 loader 的文件。
- 没有修改 loader 格式或任何 C++ runtime 文件。

**清洗、去重与排序规则：**
- 仅保留指定 CJK 范围内的纯中文词条。
- 词频必须是十进制正整数。
- 拼音必须满足当前 loader 所需的纯小写音节格式；`ü` 和 `u:` 统一转换为 `v`。
- 同一输出集合内按中文词去重，保留最高词频；同频时使用固定标签优先级。
- core 与 tech 分开清洗和去重，跨集合的同名词允许各保留一份。
- 输出按词频降序，再按词、拼音和标签升序，确保相同输入生成完全一致的结果。
- 被过滤的记录写入 `data/generated/skipped.tsv`，包含数据集、来源、行号、原始内容和原因。

**生成统计：**
- 处理非空源记录：83,052 条。
- 有效源记录：79,905 条。
- 过滤记录：3,147 条。
- 集合内去重：109 条。
- `core.nlf` / `core.dict`：66,942 条。
- `tech.nlf` / `tech.dict`：12,854 条。
- runtime 生成词条合计：79,796 条。

**验证结果：**
- Python 构建器测试：22 项全部通过。
- NLF 格式、runtime dict 格式、确定性排序、去重和异常过滤均有测试覆盖。
- C++ loader 成功加载 core 66,942 条、tech 12,854 条，加载错误为 0。
- Trie 成功插入共 79,796 条 runtime 词条。
- exact lookup 和 decoder 查询冒烟验证通过。
- 现有 C++ 测试保持 71 项全部通过，CTest 1/1 通过。

**架构边界：**
- 本次仅实现离线数据生成工具。
- 未修改 `nian_decoder`、DAG、Viterbi、Top-K、pinyin splitter、lexicon runtime 架构或 loader 协议。
- 暂不创建 `ai.dict`、`english.dict`、`user.dict`；仅在构建器 README 中记录为未来扩展方向。

---

## 最新下一步计划

### P0：生成词库的工程化使用
- 在开发流程中明确区分：原始来源、NLF 中间文件和 runtime `.dict`。
- 需要更新外部词库时，从固定版本源重新运行构建器，不手工编辑 `data/generated/`。
- 在接入正式发布流程前，继续以当前 79,796 条生成词库进行稳定性和候选质量验证。

### P1：词库质量评估
- 检查多音字自动注音结果和高频异常词。
- 根据真实输入体验评估 core/tech 的词频尺度与候选排序。
- 建立可复现的人工修正规则，但不直接污染 THUOCL 原始数据。

### P2：后续模块
- 用户词库与词频学习。
- Windows TSF 及其他平台适配。
- AI、英文等扩展词库仅在需求明确后单独设计，不提前生成占位文件。

---

## 2026-07-23：Rime / Jieba 多源离线词库管线

在不修改任何 C++ runtime、loader、decoder、DAG、Viterbi 或拼音引擎的
前提下，继续扩展 `tools/nlf_builder`。本阶段只建立通用接入框架，不下载、
固定或随项目分发具体的 Rime/Jieba 上游数据。

**新增源适配架构：**

```text
tools/nlf_builder/sources/
├── __init__.py
├── common.py
├── rime_source.py
├── jieba_source.py
└── thuocl_source.py
```

- `SourceEntry` 只包含 `word`、`frequency`、`source` 和可选 `tag`。
- Rime 适配器跳过 YAML 头、注释和空行，读取词、可选编码和可选词频；
  不使用 Rime 编码直接生成 runtime 拼音。
- Jieba 适配器读取 `word frequency [tag]`，保留可选词性作为源阶段元数据。
- THUOCL 原有读取逻辑通过 `thuocl_source.py` 接入相同 `SourceEntry` 接口，
  默认生成结果保持兼容。

**独立合并策略：**

- 新增 `merge_policy.py`，把频率策略与 parser、NLF writer 分离。
- 同一来源内同词重复时，只保留最高 frequency。
- 不同来源包含同一词时，将各来源保留值相加。
- 来源名称仅保留在构建阶段对象和统计中，不增加 NLF 第五列。
- 合并频率超过 uint32 上限时明确报错，不静默截断或回绕。
- 现有 seed + THUOCL 基线仍先按原规则生成；只有显式选择 Rime/Jieba 时
  才应用新增跨来源求和策略，因此默认 THUOCL 结果不变。

**CLI 扩展：**

```text
--sources rime jieba thuocl
--rime-source FILE      # 可重复
--jieba-source FILE     # 可重复
--output DIRECTORY      # --output-dir 的别名
```

Rime/Jieba 词库路径必须由调用者显式提供。当前不新增第三方下载目录，也不
绑定某个 Rime 配方或 Jieba 仓库版本。Rime/Jieba 默认进入 `core/common`，
THUOCL IT 仍独立生成 `tech.nlf` 和 `tech.dict`。

**测试与兼容性验证：**

- 新增 Rime parser、Jieba parser、THUOCL adapter 测试。
- 新增同源最高频、跨源求和、确定性排序和 uint32 溢出测试。
- 新增 CLI 多来源参数、路径校验和完整多源构建测试。
- Python 测试由 22 项增加到 36 项，全部通过。
- 默认构建仍输出 core 66,942 条、tech 12,854 条。
- 修改前后 `core.nlf`、`tech.nlf`、`core.dict`、`tech.dict` 的 SHA-256
  分别保持一致，证明默认 THUOCL 生成物字节级未变化。

**最终回归补充：**

- `skipped.tsv` 的 THUOCL 诊断保留真实源文件行号；原始行内容中的 Tab 会按已有 TSV 序列化规则替换为空格，避免破坏诊断文件列结构。
- 完整 Python 回归：`36 passed, 2 warnings`，警告来自 `pypinyin` 依赖内部 `codecs.open()` 弃用提示。
- 默认构建统计保持不变：valid source entries 79,905；core 66,942；tech 12,854；duplicates removed 109；skipped 3,147。
- C++ 回归：CTest `nian_unit_tests` 1/1 passed。
- 默认生成文件 SHA-256：
  - `core.nlf`: `5CD61B9B006C61524A329E6E81AF6A5EDBC2898DB949251E320E29A761711A32`
  - `tech.nlf`: `6B818DB8CD89CA3755F7BB720A840BC0A1968244B354CC05C4A2B54C13CFA2FE`
  - `core.dict`: `2B6D62210CD586868A4B023E8CA816BC4CBE5821194DFDA7302D4FFABB457240`
  - `tech.dict`: `F0FC2898216C13399DF0BD0234938EDA50A115B1A35C6ED24C508EDDC9797A2A`
**代码评审后修正：**

- 修复可选多源路径在进入统一 merge policy 前预先合并 seed + THUOCL、导致跨来源频率丢失的问题。
- 多源构建现在把未折叠的 seed 与 THUOCL 有效词条交给 `merge_source_entries()`；同来源先取最高频，再与 Rime/Jieba 按来源求和。
- 端到端回归覆盖同一词同时存在于 seed、THUOCL、Rime、Jieba：`100 + 90 + 30 + 5 = 225`，并验证 NLF 仍只有四列且保留更具体的 `place` 标签。
- 默认只选 THUOCL 时仍走原兼容路径，四个默认生成文件哈希保持不变。
---

## 2026-07-23：真实 Rime 词库接入验证与 Jieba 下载阻塞

本次继续推进真实第三方词库接入，仍限定在离线 `tools/nlf_builder` 范围内，未修改任何 C++ runtime、`nian_lexicon`、decoder、DAG、Viterbi 或拼音引擎。

**Rime 上游：**

- 上游仓库：`https://github.com/Iorest/rime-dict`
- 固定版本：`a2057baecf53e5a45dfd5b72f1ec50773d8c9271`
- 本地目录：`third_party/rime-dict/source`
- 接入策略：使用固定版本 checkout 顶层全部 24 个 `*.dict.yaml` 文件，按路径排序后传给 `--rime-source`。
- 文档：`third_party/rime-dict/README.md`

真实 Rime 数据暴露出一个 parser 兼容点：`luna_pinyin.basis.dict.yaml` 等文件存在 `word<TAB>frequency` 两列数字频率行。已在 Python 离线 parser 中补充最小兼容规则：三列行继续使用第三列频率；两列且第二列为正整数时保留第二列为频率；两列非数字编码行仍使用默认频率 `1`。新增测试覆盖该行为。

**Jieba 上游：**

- 上游仓库：`https://github.com/fxsjy/jieba`
- 计划固定版本：`67fa2e36e72f69d9134b8a1037b83fbb070b9775`
- 预期文件：`third_party/jieba/source/jieba/dict.txt`
- 文档：`third_party/jieba/README.md`

当前环境下 GitHub 下载 Jieba 源码包被联网审批/中转限制阻塞；本机也未找到可确认来自 `fxsjy/jieba` 的官方 `dict.txt`。因此没有把未知来源或格式不符的本地词表冒充为 Jieba 上游数据，也没有覆盖正式 `data/generated` 三源产物。

**真实 Rime 验证统计：**

Rime-only 临时构建：

```text
valid source entries: 1797901
source counts: rime=1797830, seed=71
core entries: 1797882
tech entries: 0
duplicates removed: 19
skipped entries: 379
```

THUOCL + Rime 临时构建：

```text
valid source entries: 1877735
source counts: rime=1797830, seed=71, thuocl=79834
core entries: 1848325
tech entries: 12854
duplicates removed: 16556
skipped entries: 3526
```

现有 C++ `load_text_dict()` 对临时生成的 THUOCL+Rime runtime 文件验证通过：

```text
core.dict entries=1848325 lines_loaded=1848325 lines_skipped=0 errors=0
tech.dict entries=12854 lines_loaded=12854 lines_skipped=0 errors=0
```

**回归验证：**

- Python：`37 passed, 2 warnings`；警告仍来自 `pypinyin` 依赖内部弃用提示。
- CTest：`nian_unit_tests` 1/1 passed。

后续只需要把 `fxsjy/jieba` 固定版本 checkout 补到 `third_party/jieba/source`，即可用 README 中的 full build 命令生成 THUOCL + Rime + Jieba 的正式 `data/generated`。

---

## 2026-07-23：真实 Jieba 接入与三源正式构建

在前一阶段真实 Rime 验证之后，已补齐官方 Jieba 数据，并完成 THUOCL、
Rime、Jieba 三源正式构建。该阶段仍只修改离线词库来源、生成物和文档，
没有修改 C++ runtime、`nian_lexicon`、decoder、DAG、Viterbi 或拼音引擎。

**本日开发进度：**

- 下载并固定 `fxsjy/jieba` 官方版本，使用稀疏 checkout 接入真实
  `jieba/dict.txt`，完成 commit 与 Git blob 双重校验。
- 保留已经完成的 THUOCL 管线和 Rime 24 个顶层词典，执行
  THUOCL + Rime + Jieba 三源正式构建。
- 更新 `data/generated` 下的 NLF v1 中间文件、runtime `.dict` 和
  `skipped.tsv`，记录三源统计及生成文件 SHA-256。
- 完成 Python 单元测试、C++ CTest、现有 loader 直读和 `LexTrie`
  精确检索验证。
- 清理下载 ZIP、解压目录、临时 smoke 构建和临时 C++ 验证程序，仅保留
  固定版本的上游源文件与正式生成物。

**Jieba 上游固定：**

- 上游仓库：`https://github.com/fxsjy/jieba`
- 固定 commit：`67fa2e36e72f69d9134b8a1037b83fbb070b9775`
- 官方词典：`third_party/jieba/source/jieba/dict.txt`
- `dict.txt` Git blob：`fc6075f64943e1861c420db4da38063de9d8afc5`
- 使用稀疏 checkout，仅保留构建所需的官方 `jieba/dict.txt`；原始来源与
  `data/generated` 生成物继续分离。

**三源正式构建统计：**

```text
valid source entries: 2226709
source counts: jieba=348974, rime=1797830, seed=71, thuocl=79834
core entries: 2084549
tech entries: 12854
duplicates removed: 129306
skipped entries: 3599
```

正式生成文件：

```text
data/generated/core.nlf    2084549 entries
data/generated/core.dict   2084549 entries
data/generated/tech.nlf      12854 entries
data/generated/tech.dict     12854 entries
data/generated/skipped.tsv    3599 skipped rows
```

**生成文件 SHA-256：**

- `core.nlf`: `1690D45767F704C3352C3439C7A6488C3242354D758033D73A673502A4759998`
- `tech.nlf`: `6B818DB8CD89CA3755F7BB720A840BC0A1968244B354CC05C4A2B54C13CFA2FE`
- `core.dict`: `3D42CE8782B660B24240AFA98C13EE58D654228D73B69E6788540E9AA31428E7`
- `tech.dict`: `F0FC2898216C13399DF0BD0234938EDA50A115B1A35C6ED24C508EDDC9797A2A`
- `skipped.tsv`: `6B4CEFA28F253921AD5E9A4C3E8DBF139FF0964BE22EAF2DB8FF76D62B35ABF6`

**验证结果：**

- Python：`37 passed, 2 warnings`；警告来自 `pypinyin` 依赖内部的
  `codecs.open()` 弃用提示。
- CTest：`nian_unit_tests` 1/1 passed。
- 现有 C++ `load_text_dict()` 读取正式生成文件：

```text
core.dict entries=2084549 lines_loaded=2084549 lines_skipped=0 errors=0
tech.dict entries=12854 lines_loaded=12854 lines_skipped=0 errors=0
```

- 每个生成词库均抽取实际词条插入 `LexTrie`，随后通过精确拼音检索，证明
  runtime `.dict` 与现有 loader/trie 接口兼容。

---

## 2026-07-24：NianAnalyzer v1 Task 1 / Task 2 阶段检查点

本轮开始建立 NianIME v2 的 Input Understanding Layer，采用新增模块和
Legacy Adapter 的渐进迁移方式，没有替换现有生产解码链路。

### 已完成

- Analyzer 基础类型与配置：`types.h`、`config.h`。
- 不可变资源层：`AnalyzerResources`、417 音节 `SyllableInventory`。
- `LegacySplitAdapter`：只调用现有 `nian_split` API，没有复制切分逻辑。
- Normalization Layer：
  - ASCII 大小写规范化；
  - 完整 Unicode `White_Space` 删除；
  - 五种撇号统一为 ASCII `'` 并记录 hard boundary；
  - 非法字符与 malformed UTF-8 检测；
  - `normalized_to_raw` 和 `raw_to_normalized` 双向 UTF-8 字节边界映射；
  - 输出完全自持有，不保存 `InputSnapshot::raw_input` 的借用视图。

### 当前边界

NianAnalyzer 目前仍未接入 Decoder，旧生产链路保持不变。尚未实现：

- exact weighted segmentation lattice；
- lazy Top-N path materialization；
- fuzzy edge decoration；
- `NianAnalyzer` orchestration / `AnalyzerState`；
- Decoder 或 Session 接入。

下一窗口应只开始 **staged Task 3：exact weighted segmentation lattice**，
不在同一任务中实现 fuzzy、orchestration 或 Decoder integration。

### 验证与版本

```text
branch: feat/nian-analyzer-v1-task1
latest implementation commit: 608f120
Debug clean build: PASS
Release clean build: PASS
Debug CTest: PASS
Release CTest: PASS
registered unit tests: 107
failures: 0
```

旧 `src/input/pinyin/splitter` 的 `splitter_apostrophe` 测试仍是原有
`SKIP (TODO)`；本轮没有修改旧 splitter。

---



---

## 2026-07-24：NianIME Core Task1 迁移重构（1-4/5）

本轮完成 NianIME Core 重构收尾，将核心路径迁移到 NianIME 原生架构。

### 已完成

**Task 1 — 词典接口收敛：**
- CandidateGenerator 改为依赖 const engine::IDict&
- LexiconDict::open(path) 加载文本词典，open("") 支持测试中手工构建 Trie
- StaticDictAdapter 包装 unique_ptr<engine::IDict>，无第二份存储
- 添加 CreateStaticDict() / DestroyStaticDict()

**Task 2 — CandidatePipeline 编排器：**
- 新增 src/input/pipeline/candidate_pipeline.h/cpp
- CandidatePipeline::Process() 真实执行 NianAnalyzer -> GenerateCandidates -> BuildPool -> Decode
- 新增 test_candidate_pipeline.cpp，TDD 实现

**Task 3 — Engine/Session 接入 Pipeline：**
- Engine 持有 dictionary_ 和 analyzer_resources_，支持嵌入式/文件词典
- Session 新增 explicit Session(Engine& engine) 构造函数
- HandleKey() 使用 CandidatePipeline 替代旧的 IPinyinEngine
- CommitCandidate() 提交文本并触发 UserDictionary::learn()
- nian_session_create() 验证 Engine 有效后才创建 Session

**Task 4 — 清理空壳 stub：**
- 移除 5 个空壳 .cpp 文件（仅 namespace + include，无实现）
- 从 CMakeLists.txt 移除对应条目

### 核心路径

重构后内部唯一核心候选生成路径：
输入 -> NianAnalyzer -> CandidateGenerator(engine::IDict) -> CandidatePool -> DecoderAdapter(DAG/Viterbi) -> CandidateRanker(UserDictionary) -> 输出

旧 IPinyinEngine、Context 等保留为兼容层。

### 验证

Debug clean build: PASS
Debug CTest (152 tests): ALL PASS
## 2026-07-24：NianAnalyzer v1 Task 3 开发草稿（待续）

本节用于下一开发窗口无缝继续，当前尚未开始 Task 3 源码实现。

### 计划任务

只实现 **Exact Weighted Segmentation Lattice**：

- 新增 `src/input/analyzer/segmentation/segmenter.h`；
- 新增 `src/input/analyzer/segmentation/segmenter.cpp`；
- 从现有 `NormalizedInput` 和 `SyllableInventory` 构造加权切分 lattice；
- 同时保留 `xian` 与 `xi -> an` 等合法多路径；
- 严格遵守 apostrophe hard boundary；
- 支持带惩罚的 incomplete tail；
- 使用连续 `vector` / CSR 风格布局；
- 限制每个位置的 edge 数，避免组合爆炸；
- 不提前物化所有切分路径。

### 开始前必读

1. `docs/NEXT_SESSION_HANDOFF.md`
2. `docs/superpowers/plans/2026-07-24-nian-analyzer-v1.md`
3. `src/input/analyzer/types.h`
4. `src/input/analyzer/config.h`
5. `src/input/analyzer/normalization/normalizer.h`
6. `src/input/analyzer/syllable/inventory.h`
7. `tests/unit/test_analyzer.cpp`

### 本阶段禁止范围

不修改 `nian_split`、旧 pinyin splitter、Lexicon、DAG、Viterbi、Decoder、
CandidateRanker、UserDictionary、InlinePreedit 或 Session；不提前实现 fuzzy、
Analyzer orchestration、增量 cache 或 Decoder integration。

### 完成标准

- 按 TDD 分步实现；
- Debug clean build 通过；
- Release clean build 通过；
- Debug/Release CTest 全部通过；
- 完成后停止，等待 Task 3 复审。