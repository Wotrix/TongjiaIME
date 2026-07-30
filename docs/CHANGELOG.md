# 变更日志

## Unreleased — 用户词典跨平台存储抽象

- **IUserDictionaryStorage** — 核心层的用户词典加载/保存抽象，保持 C++17 + STL 接口
- **MemoryStorage** — 深拷贝内存快照，支持测试与宿主管理的内存持久化
- **FileStorage** — 延续既有四列 TSV 格式、损坏行跳过与原子替换保存行为
- **UserDictionary Storage 注入** — 新增 `shared_ptr<IUserDictionaryStorage>` 构造入口；`UserDictionary(path)` API 保持兼容
- **测试** — 覆盖 MemoryStorage、FileStorage 恢复、旧路径 API 与 CandidateRanker 读取恢复后的用户词频
- **边界** — 未修改 CandidateRanker、Decoder、Session 默认内存行为、词典格式、语言模型或表达式系统；Android/iOS Storage 仅预留后续适配点
## v0.2 — 2026-07-29

### 语言模型基础设施与生产词典运行时

- **.ndict 生产词典** — 正式词库运行时可加载（core.ndict / tech.ndict）
- **.ngram v1 格式** — 二进制语言模型格式，mmap 加载，零拷贝查询
- **NgramBuilder** — 离线 N-gram 训练流水线（计数、MLE 概率、编译）
- **pyngram 独立包** — Python .ngram 编译器、校验器、运行时查询 API
- **C++ NgramLoader 验证** — cmake + ninja + ctest 通过
- **CandidateRanker 语言模型集成** — language_weight=0.4 通过验证
- **中文 Wikipedia 语料流水线** — 流式抽取、确定性分词、去重、分区
- **core.ngram** — 50K 页 Wikipedia 训练模型（76 MB, 194K 词汇, PPL 363）
- **75 项 Python 测试 + C++ ctest** — 全部通过

## v0.1.0 — 2026-07-24

### NianIME（念输入法）正式主线发布

- **NianIME 独立主线建立** — 从 Task1 迁移重构中正式命名为 `nian-ime`，独立 git 仓库，`main` 分支即主线
- **CandidatePipeline** — 完整候选生成管线：NianAnalyzer → CandidateGenerator → CandidatePool → DecoderAdapter → CandidateRanker
- **Decoder (DAG / Viterbi)** — 基于 DAG + Viterbi 的拼音解码器，支持 Top-K 路径搜索
- **Lexicon 词库模块** — Trie 索引 + 文本 Loader，支持 2M+ 词条
- **NianAnalyzer v1** — 输入分析层：音节切分、模糊展开、输入规范化
- **UserDictionary** — 用户词库，支持词频学习和文本持久化
- **Voice 模块迁移** — 移除旧 `ICandidateRanker` 依赖，适配新架构
- **CLI Demo** — `tools/demo/nian_demo`：全链路交互式演示
- **152 tests passed** — 完整单元测试覆盖，零失败

### 技术栈

- C++17 + STL，零平台依赖
- MSVC 构建，Ninja 生成器
- C ABI 对外接口 (`extern "C"`)

### 已知限制

- 当前嵌入词典仅包含 217 条测试数据
- 平台适配层（TSF / macOS / Android）尚未实现
- AI 和语音模块就绪但未激活
