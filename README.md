# NianIME Core

跨平台 AI 输入法核心引擎，基于 C++17 构建，零平台依赖。

## 项目目标

打造类似微信输入法、微软拼音、豆包输入法的现代输入法引擎，支持 Windows/macOS/Android/iOS 全平台。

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

### ❌ 未实现

- 用户词库（SQLite + 词频学习）
- AI 扩展接口
- 平台适配层（TSF/Cocoa/Android/iOS）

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
输出: "你好" + Top-K 候选路径
    ↓
平台执行 ActionList
```

## 构建

```powershell
cd "E:\Development projects\Nian\nian-ime-core"
cmake -S . -B build_vs -G "Visual Studio 17 2022" -A x64 -DNIAN_BUILD_TESTS=ON
cmake --build build_vs --config Debug
```

## 运行测试

```powershell
cd build_vs/tests
.\Debug\nian_tests.exe
```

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
├── core/                ← 引擎内核（待实现）
├── ai/                  ← AI 扩展层（待实现）
├── voice/               ← 语音扩展层（待实现）
└── c_api/               ← C ABI 薄层
```

## 下一步

1. ~~获取真实词库数据~~ → ✅ nian_lexicon 支持加载文本词库
2. 集成测试通过（单词 → decoder 全链路）
3. 用户词库（SQLite + 词频学习）
4. 平台适配层开发

## 参考资源

- 水杉输入法 GitHub：https://github.com/metasequoiaime
- Windows TSF 文档：https://docs.microsoft.com/en-us/windows/win32/tsf/text-services-framework

## 详细文档

- [架构设计](docs/ARCHITECTURE.md)
- [开发进度](docs/development-record.md)
