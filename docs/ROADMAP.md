# Roadmap

## v0.1 — 核心引擎 ✅

| 模块 | 状态 |
|------|------|
| CandidatePipeline | ✅ 完成 |
| Decoder (DAG / Viterbi) | ✅ 完成 |
| NianAnalyzer v1 | ✅ 完成 |
| Lexicon | ✅ 完成 |
| UserDictionary（词频、时间戳、Storage 抽象） | ✅ 完成 |
| C ABI | ✅ 完成 |
| CLI Demo | ✅ 完成 |
| 152 tests passed | ✅ 完成 |

## v0.2 — 词典引擎 ✅

- 大规模真实词库接入（2M+ entries）
- NLF v1 离线构建管线
- mmap 词库加载
- DAT Trie（双数组 Trie）索引
- 词库热更新

## v0.3 — 语言模型 ✅

- Unigram / Bigram / Trigram 语言模型
- N-gram 概率计算
- 候选评分优化
- 上下文感知排序

## v0.4 — Platform

- Windows TSF 适配层
- macOS 适配层
- Android 适配层
- iOS 适配层
- Android SQLite/JNI 用户词典 Storage
- iOS SQLite / Core Data / App Group 用户词典 Storage

## v0.5 — AI & Voice

- AI 整句补全
- AI 智能预测
- 语音识别集成
- 多模态输入

## Future

- 云同步词库
- 个性化学习模型
- 跨设备输入体验
最新版本 v0.2 已发布，代码已合并到 main。
