# Candidate Ranking v0 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 在 Viterbi 候选输出之后增加独立、稳定、可扩展的 Candidate Ranking v0，并保持现有拼音、词典、DAG 与 Viterbi 实现不变。

**Architecture:** 新增 `nian::input::ranker` 模块及其专用候选 DTO。`NianDecoder` 仅负责把现有 `decoder::Path` 投影为 ranker 候选，调用排序器，再按 `original_index` 重排原始路径；ranker 不生成候选，也不依赖词典实现。评分由对数词频、按路径片段数归一化的 Viterbi 路径分和轻量完整词奖励组成，使用 `std::stable_sort` 保持同分顺序。

**Tech Stack:** C++17、CMake 3.25、自定义 C++ 单元测试注册器、CTest、pytest。

## Global Constraints

- 不修改 pinyin splitter、fuzzy matching、lexicon loader、`WordEntry`、dictionary、DAG、Viterbi decoder。
- tag 默认值为 `common`，v0 不参与评分。
- source 与 user frequency 仅预留，不接入当前评分。
- 长度奖励依据 lexical segment 数，不依据 UTF-8 字符数量。
- 排序必须稳定；相同最终分数保持 decoder 原始顺序。

---

### Task 1: Ranker 单元行为（RED）

**Files:**
- Create: `tests/unit/test_ranker.cpp`
- Modify: `tests/unit/test_main.cpp`
- Modify: `tests/CMakeLists.txt`

**Interfaces:**
- Consumes: 期望存在 `nian::input::ranker::Candidate` 与 `CandidateRanker::rank(const std::vector<Candidate>&) const`。
- Produces: 词频排序、完整词偏好、稳定排序三个失败测试。

- [ ] **Step 1: 写词频排序失败测试**

```cpp
void test_ranker_frequency_ordering() {
    CandidateRanker ranker;
    const auto ranked = ranker.rank({
        Candidate{"B", "b", 10},
        Candidate{"A", "a", 100},
    });
    assert(ranked.front().word == "A");
}
```

- [ ] **Step 2: 写完整词偏好失败测试**

```cpp
void test_ranker_complete_word_preference() {
    const double one_step = std::log(101.0);
    const auto ranked = CandidateRanker{}.rank({
        Candidate{"人工智能", "ren'gong'zhi'neng", 100, one_step * 2.0, 2},
        Candidate{"人工智能", "rengongzhineng", 100, one_step, 1},
    });
    assert(ranked.front().segment_count == 1);
}
```

- [ ] **Step 3: 写稳定排序失败测试**

```cpp
void test_ranker_stable_sorting() {
    const auto ranked = CandidateRanker{}.rank({
        Candidate{"first", "same", 100},
        Candidate{"second", "same", 100},
    });
    assert(ranked[0].word == "first");
    assert(ranked[1].word == "second");
}
```

- [ ] **Step 4: 将测试注册进现有测试运行器并加入 CMake**

在 `test_main.cpp` 增加三个声明和三个 `register_test`，在 `tests/CMakeLists.txt` 增加 `unit/test_ranker.cpp`。

- [ ] **Step 5: 运行构建并确认 RED**

Run: `cmake --build build_vs --config Debug --target nian_tests`

Expected: 因 `input/ranker/ranker.h` 尚不存在而编译失败。

---

### Task 2: 实现独立 CandidateRanker（GREEN）

**Files:**
- Create: `src/input/ranker/candidate_score.h`
- Create: `src/input/ranker/ranker.h`
- Create: `src/input/ranker/ranker.cpp`
- Modify: `CMakeLists.txt`

**Interfaces:**
- Produces: `Candidate`、`CandidateScore`、`RankingWeights`、`CandidateRanker`。
- `Candidate` 包含 `word`、`pinyin`、`frequency`、`path_score`、`segment_count`、`score`、`tag`、`source`、`user_frequency`、`original_index`。

- [ ] **Step 1: 定义候选与评分明细**

```cpp
struct Candidate {
    std::string word;
    std::string pinyin;
    uint32_t frequency = 0;
    double path_score = 0.0;
    size_t segment_count = 1;
    double score = 0.0;
    std::string tag = "common";
    std::string source;
    uint32_t user_frequency = 0;
    size_t original_index = 0;
};

struct CandidateScore {
    double frequency_score = 0.0;
    double path_score = 0.0;
    double length_bonus = 0.0;
    double total() const { return frequency_score + path_score + length_bonus; }
};
```

- [ ] **Step 2: 定义可配置权重与排序接口**

```cpp
struct RankingWeights {
    double frequency = 1.0;
    double path = 1.0;
    double length = 0.25;
};

class CandidateRanker {
public:
    explicit CandidateRanker(RankingWeights weights = {});
    std::vector<Candidate> rank(const std::vector<Candidate>& candidates) const;
    CandidateScore score(const Candidate& candidate) const;
private:
    RankingWeights weights_;
};
```

- [ ] **Step 3: 实现评分与稳定排序**

```cpp
const double segments = static_cast<double>(std::max<size_t>(1, candidate.segment_count));
result.frequency_score = weights_.frequency * std::log1p(candidate.frequency);
result.path_score = weights_.path * candidate.path_score / segments;
result.length_bonus = weights_.length / segments;

std::stable_sort(ranked.begin(), ranked.end(),
    [](const Candidate& a, const Candidate& b) { return a.score > b.score; });
```

- [ ] **Step 4: 加入 `nian_core` 源文件列表**

在顶层 `CMakeLists.txt` 的 input 区域加入 `src/input/ranker/ranker.cpp`。

- [ ] **Step 5: 构建并运行 ranker 单测确认 GREEN**

Run: `cmake --build build_vs --config Debug --target nian_tests`

Run: `build_vs/tests/Debug/nian_tests.exe`

Expected: 三个 ranker 单测通过，已有测试无回归。

---

### Task 3: Decoder 后置集成（RED → GREEN）

**Files:**
- Modify: `tests/unit/test_ranker.cpp`
- Modify: `tests/unit/test_main.cpp`
- Modify: `src/input/decoder/decoder.cpp`

**Interfaces:**
- Consumes: `DecodeResult.paths` 与 `CandidateRanker`。
- Produces: ranker 重排后的 `DecodeResult.paths`、`sentence`、`segmentation`。

- [ ] **Step 1: 写 `zhongguo` 集成测试**

使用 `LexiconDict` 插入 `WordEntry("中国", {"zhong", "guo"}, 90000)`，断言 `decoder.decode("zhongguo").sentence == "中国"`。

- [ ] **Step 2: 写 `rengongzhineng` 集成测试**

插入同频的 `人工智能`、`人工`、`智能`。Viterbi 原始加法路径分会偏向两段路径；集成后断言首个 `Path` 只有一个 step 且句子为 `人工智能`。

- [ ] **Step 3: 临时仅注册新集成测试并确认 RED**

Run: `cmake --build build_vs --config Debug --target nian_tests; build_vs/tests/Debug/nian_tests.exe`

Expected: `rengongzhineng` 的两段路径仍排第一，断言失败。

- [ ] **Step 4: 在 decoder 输出之后调用 ranker**

在 `decoder.cpp` 的匿名命名空间中实现：

```cpp
Candidate to_rank_candidate(const Path& path, size_t index) {
    uint64_t frequency_sum = 0;
    for (const auto& step : path.steps) frequency_sum += step.frequency;
    const size_t segments = std::max<size_t>(1, path.steps.size());
    Candidate candidate;
    candidate.word = path.sentence();
    candidate.pinyin = path.segmentation();
    candidate.frequency = static_cast<uint32_t>(frequency_sum / segments);
    candidate.path_score = path.total_score;
    candidate.segment_count = segments;
    candidate.original_index = index;
    return candidate;
}
```

把排序后的 `original_index` 用于移动重建 `result.paths`，随后从新首项更新 `sentence` 与 `segmentation`。

- [ ] **Step 5: 运行完整 C++ 测试确认 GREEN**

Run: `cmake --build build_vs --config Debug --target nian_tests`

Run: `ctest --test-dir build_vs -C Debug --output-on-failure`

Expected: CTest 0 failures。

---

### Task 4: 架构文档与完整验证

**Files:**
- Modify: `docs/ARCHITECTURE.md`

**Interfaces:**
- Produces: Candidate Ranking Layer 的职责边界与未来扩展说明。

- [ ] **Step 1: 增加 Candidate Ranking Layer 文档**

说明 decoder 只生成候选路径，ranker 只评分和稳定重排；记录 v0 三个分量以及 tag/source/user_frequency 暂不参与评分。

- [ ] **Step 2: 运行全量 CMake 构建**

Run: `cmake --build build_vs --config Debug`

Expected: exit code 0，无编译警告或错误。

- [ ] **Step 3: 运行 CTest**

Run: `ctest --test-dir build_vs -C Debug --output-on-failure`

Expected: 100% tests passed。

- [ ] **Step 4: 运行全部项目 Python 测试**

Run: `python -m pytest tools/nlf_builder/tests -q`

Expected: 全部通过。

- [ ] **Step 5: 审核最终变更范围**

确认未修改 splitter、fuzzy、loader、`WordEntry`、dictionary、DAG、Viterbi；汇总新增文件、修改文件、评分公式与验证结果。

