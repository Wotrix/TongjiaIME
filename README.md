# NianIME（念输入法）

跨平台 AI 输入法核心引擎，基于 C++17 构建，零平台依赖。正式项目代号 `nian-ime`。

**项目目标**支持 Windows/macOS/Android/iOS 全平台。

## 架构

```
┌─────────────────────────────────────────────────────────┐
│  各平台适配层（TSF/Cocoa/Android/iOS）                    │
│  候选窗UI │ 网络注入 │ 文件注入 │ 系统事件转发            │
├─────────────────────────────────────────────────────────┤
│  C ABI 对外接口层（extern "C" + 不透明句柄）              │
├─────────────────────────────────────────────────────────┤
│  基础工具层 │ 输入核心层 │ 能力扩展层                     │
│  字符串      │ 拼音解码   │ AI扩展                       │
│  编码转换    │ 词库管理   │ 语音扩展                     │
│  容器算法    │ 候选排序   │                              │
│  日志        │ 状态机     │                              │
└─────────────────────────────────────────────────────────┘
```

## 核心铁则

1. 核心层仅允许 C++17 + STL，**禁止**平台专属 API
2. 零UI、零系统IO：系统能力通过「接口注入 + 回调」提供
3. 对外接口遵循 C ABI：`extern "C"` + 不透明句柄
4. 单向分层依赖，异步回调，统一错误码

## 当前状态

### ✅ 已实现

| 模块 | 路径 | 说明 |
|-----|------|------|
| 拼音切分器 | `src/engine/nian_split.h/cpp` | 417音节 + 贪心/DP算法 |
| 内嵌拼音模式 | `src/engine/nian_direct.h/cpp` | 按键→动作序列 |
| 动作系统 | `src/engine/nian_action.h` | CommitText/DeleteBackward/MoveCursor |
| 组合状态 | `src/engine/nian_composition.h` | 拼音串 + 光标 |
| 词典接口 | `src/engine/nian_dict.h` | IDict 抽象接口 |
| 嵌入词典 | `src/engine/nian_dict_embedded.cpp` | 编译期数据（217条测试数据） |
| 解码器 | `src/input/decoder/` | DAG + Viterbi + Top-K路径 |
| Trie音节表 | `src/input/pinyin/syllable/trie.h/cpp` | 高效前缀匹配 |
| 输入规范化 | `src/input/pinyin/normalize/` | 大小写、空格、非法字符 |
| 模糊音匹配 | `src/input/pinyin/fuzzy/` | zh/z, ch/c, sh/s, l/n, f/h |
| 多路径切分 | `src/input/pinyin/splitter/` | DP算法生成所有合法切分 |
| **🆕 词库模块** | `src/input/lexicon/` | Trie词库 + 文本Loader + IDict实现 |
| 　WordEntry | `src/input/lexicon/word_entry.h` | 词条结构（词+拼音列表+词频） |
| 　LexTrie | `src/input/lexicon/trie.h/cpp` | Trie 拼音→候选词索引 |
| 　LexiconDict | `src/input/lexicon/dictionary.h/cpp` | 实现 engine::IDict 接口 |
| 　Loader | `src/input/lexicon/loader.h/cpp` | 文本词库加载 `data/core.dict` |
| N-gram 语言模型 | `src/input/language/` | `.ngram v1` mmap 校验、trigram→bigram→unigram 回退 |
| 候选排序 | `src/input/ranker/` | 组合词频、路径、用户与平均 log probability |
| 离线模型构建 | `tools/ngram_builder/` | 可复现中文语料统计与 `.ngram v1` 编译流水线 |

### ❌ 未实现

- 用户词库（SQLite + 词频学习）

## 数据流

```
用户输入 "nihao"
    ↓
normalize() - 规范化
    ↓
split_candidates() - 生成多路径切分
    ↓
DagBuilder::build() - 构建 DAG（节点=位置，边=候选词）
    ↓
ViterbiDecoder::decode() - Viterbi 搜索最优路径
    ↓
CandidateRanker::rank() - 结合词典分数与 N-gram 上下文重排
    ↓
输出: "你好" + Top-K 候选路径
    ↓
平台执行 ActionList
```

## 构建

```powershell
cd "E:\Development projects\Nian\nian-ime"
cmake -S . -B build-debug -G "Visual Studio 17 2022" -A x64 -DNIAN_BUILD_TESTS=ON
cmake --build build-debug --config Debug
```

## 运行测试

```powershell
cd build-debug/tests
.\nian_tests.exe
```

## 构建语言模型资源

正式训练输入必须是 UTF-8、每行一句、以空白预分词的中文语料：

```powershell
python tools/ngram_builder/build_ngram.py `
  --input path/to/pretokenized-corpus `
  --output data/language/core.ngram `
  --order 3
```

构建器生成与现有 C++ Runtime 完全兼容的 `.ngram v1`，并同时输出包含
来源 SHA256、参数、条目数、CRC32、模型 SHA256 和大小的报告。生产语料与
`core.ngram` 尚未提交；发布前必须完成语料许可证、衍生模型再分发和
Release/Git LFS 策略审查。

## 项目结构

```
src/
├── engine/              ← 核心引擎
│   ├── nian_split.h/cpp
│   ├── nian_direct.h/cpp
│   ├── nian_action.h
│   ├── nian_composition.h
│   ├── nian_dict.h
│   └── nian_dict_embedded.cpp
├── input/
│   ├── decoder/         ← 解码器（DAG + Viterbi）
│   ├── lexicon/         ← 🆕 词库模块
│   │   ├── word_entry.h
│   │   ├── trie.h/cpp
│   │   ├── dictionary.h/cpp
│   │   └── loader.h/cpp
│   └── pinyin/          ← 拼音候选生成引擎
│       ├── syllable/    ← Trie 音节表
│       ├── normalize/   ← 输入规范化
│       ├── fuzzy/       ← 模糊音匹配
│       └── splitter/    ← 多路径切分器
├── base/                ← 基础工具层
├── platform/            ← 平台能力抽象（纯接口）
├── core/                ← 引擎内核
├── ai/                  ← AI 扩展层
├── voice/               ← 语音扩展层
└── c_api/               ← C ABI 薄层
```

## 下一步

1. 准备并审核可再分发的预分词中文语料，生成正式 `core.ngram`
2. 用户词库（SQLite + 词频学习）
3. 平台适配层开发

## 参考资源

- Windows TSF 文档：https://docs.microsoft.com/en-us/windows/win32/tsf/text-services-framework

## 详细文档

- [架构设计](docs/ARCHITECTURE.md)
- [开发进度](docs/development-record.md)
- [Language Intelligence 与资源流水线](docs/language-intelligence.md)
- [N-gram Builder 使用说明](tools/ngram_builder/README.md)
