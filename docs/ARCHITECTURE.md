# NianIME 架构

## 层次

```
各平台适配层（TSF / Cocoa / Android / iOS）
  |
C ABI 对外接口（extern "C" + 不透明句柄）
  |
+---------------------+
|  核心引擎            |
|  Analyzer / Decoder  |
|  Dictionary / Ranker |
|  Language Model      |
+---------------------+
  |
基础工具层（字符串、编码、日志）
```

## 输入处理流程

```
用户输入拼音
  -> Analyzer（音节切分、模糊匹配、归一化）
  -> CandidateGenerator（查 .ndict 词典，生成候选）
  -> Decoder（DAG 构建 + Viterbi Top-K 搜索）
  -> CandidateRanker（合并: freq + path + 0.4 * lm_score）
  -> 最终排序候选
```

## 语言模型（v0.2 新增）

.ngram v1 二进制格式，在线 mmap 加载，零拷贝查询。
训练通过离线 Python 流水线完成，不依赖运行时。

详见 `language_model.md`。

## 用户词典存储

`UserDictionary` 只依赖纯 C++ 的 `IUserDictionaryStorage`，并将词频与最近使用时间作为 `UserEntry` 集合交给 Storage 加载和保存：

```text
UserDictionary
  ├── MemoryStorage（进程内快照；测试或宿主管理的内存状态）
  └── FileStorage（桌面 TSV 文件；兼容既有 UserDictionary(path) API）
```

核心排序读取仍通过既有 `IUserDictionary`，因此 `CandidateRanker`、Decoder 与 Session 主流程不依赖存储实现。Session 的默认用户词典仍为纯内存，未在本次改造中引入平台路径或宿主配置。未来 Android 可实现 SQLite/JNI Storage；iOS 可实现 SQLite、Core Data 或 App Group Storage，且无需修改核心层或 TSV 词典格式。

## 约束

- 核心层仅 C++17 + STL，禁止平台 API
- 零 UI、零系统 IO（接口注入）
- C ABI 对外接口
- 单向分层依赖
