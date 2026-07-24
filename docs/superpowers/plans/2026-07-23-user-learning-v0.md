# User Learning v0 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 新增内存用户词典，并允许 `CandidateRanker` 通过可选注入读取用户使用次数、施加有上限的用户词频奖励。

**Architecture:** `IUserDictionary` 定义学习与查询边界，`UserDictionary` 使用内存 map 实现并记录最后使用时间。上层在用户确认候选时显式调用 `learn(word, pinyin)`；ranker 只读取同一个实例，不负责候选选择、生成或生命周期管理。

**Tech Stack:** C++17、STL unordered_map/chrono/function、CMake、自定义 C++ 测试运行器、CTest、pytest。

## Global Constraints

- 不修改 InlinePreedit、Session::CommitCandidate、Decoder、Candidate 生成流程。
- 不修改 pinyin splitter、lexicon loader、static dictionary、DAG、Viterbi。
- v0 仅内存存储，不增加数据库或文件持久化。
- 一次误选择不能永久置顶；用户奖励必须递增但有上限。

---

### Task 1: UserDictionary 行为（RED → GREEN）

**Files:**
- Create: `src/input/userdict/user_entry.h`
- Create: `src/input/userdict/user_dictionary.h`
- Create: `src/input/userdict/user_dictionary.cpp`
- Create: `tests/unit/test_userdict.cpp`
- Modify: `CMakeLists.txt`
- Modify: `tests/CMakeLists.txt`
- Modify: `tests/unit/test_main.cpp`

**Interfaces:**
- `IUserDictionary::learn(std::string_view word, std::string_view pinyin)`
- `IUserDictionary::get_frequency(std::string_view word) const`
- `IUserDictionary::get_entry(std::string_view word) const`
- `UserDictionary` 为内存实现，可注入毫秒时钟供测试和未来持久化使用。

- [ ] 写失败测试：新词初始频率为 0，learn 后为 1。
- [ ] 写失败测试：连续 learn 10 次后频率为 10，pinyin 保持最新值，时间戳更新。
- [ ] 构建确认因 userdict 头文件缺失而失败。
- [ ] 实现 `UserEntry`、接口和内存 map；空 word 不记录，usage_count 溢出时饱和。
- [ ] 加入 CMake 并运行 CTest 确认通过。

---

### Task 2: CandidateRanker 用户奖励（RED → GREEN）

**Files:**
- Modify: `src/input/ranker/candidate_score.h`
- Modify: `src/input/ranker/ranker.h`
- Modify: `src/input/ranker/ranker.cpp`
- Modify: `tests/unit/test_userdict.cpp`

**Interfaces:**
- 保留现有 `CandidateRanker(RankingWeights)`。
- 新增 `CandidateRanker(const IUserDictionary&, RankingWeights = {})`。
- `CandidateScore` 新增 `user_frequency_bonus`。
- `RankingWeights` 新增 `user_frequency = 2.0` 与 `max_user_frequency_bonus = 6.0`。

- [ ] 写失败测试：静态频率 10 的候选学习 1 次仍不超过静态频率 100 的候选。
- [ ] 写失败测试：学习 10 次后低静态频率候选提升到第一位。
- [ ] 写失败测试：未注入或注入空 UserDictionary 时保持现有排序。
- [ ] 实现 `min(max_bonus, weight * log1p(usage_count))`。
- [ ] rank 时把查询结果写入候选的 `user_frequency` 诊断字段。
- [ ] 运行全部 C++ 测试确认兼容现有 ranker 行为。

---

### Task 3: 文档与完整验证

**Files:**
- Modify: `docs/ARCHITECTURE.md`

- [ ] 记录 User Learning Layer、显式 learn 调用边界、内存实现与有限用户奖励。
- [ ] 运行全目标 CMake Debug 构建。
- [ ] 运行 CTest 和 C++ 测试运行器。
- [ ] 运行 `tools/nlf_builder/tests` 全部 Python 测试。
- [ ] 复核禁止修改文件范围并汇总结果。

