# NianIME 下一开发窗口交接记忆

**记录日期：2026-07-23（当前会话系统日期）**

> 现有 Analyzer 计划文件名为
> `docs/superpowers/plans/2026-07-24-nian-analyzer-v1.md`。该文件名是此前建立的，
> 为避免破坏引用暂不改名；本交接记录使用当前系统日期 2026-07-23。

## 1. 从哪里继续

```text
repository/worktree: E:\Development projects\Nian\nian-ime-core-task1
branch: feat/nian-analyzer-v1-task1
working tree at handoff: clean
```

最近提交：

```text
608f120 fix: harden analyzer input normalization
88f160c feat: add analyzer normalization metadata
b1bb250 fix: reject empty analyzer syllable prefixes
ff13842 feat: add analyzer core resources and legacy adapter
c589546 docs: plan NianAnalyzer v1 implementation
```

下一个窗口首先阅读：

1. `docs/NEXT_SESSION_HANDOFF.md`
2. `docs/superpowers/plans/2026-07-24-nian-analyzer-v1.md`
3. `src/input/analyzer/types.h`
4. `src/input/analyzer/config.h`
5. `src/input/analyzer/normalization/normalizer.h`
6. `src/input/analyzer/syllable/inventory.h`
7. `tests/unit/test_analyzer.cpp`

## 2. 当前已经完成

### Staged Task 1：基础架构和资源层

- Analyzer 核心类型与配置。
- 417 音节 immutable inventory。
- 默认共享资源构造。
- `LegacySplitAdapter`，直接委托给 `nian_split`。
- Task 1 已通过复审并提交。

### Staged Task 2：Normalization Layer

公开接口：

```cpp
NormalizedInput NormalizeInput(const InputSnapshot& input);
```

当前数据结构：

```cpp
struct NormalizedInput {
    std::string normalized_input;
    std::vector<size_t> normalized_to_raw;
    std::vector<size_t> raw_to_normalized;
    std::vector<size_t> hard_boundaries;
    uint32_t invalid_character_count = 0;
};
```

关键合同：

- 所有 offset 是 UTF-8 byte boundary，不是 Unicode codepoint index。
- `normalized_to_raw.size() == normalized_input.size() + 1`。
- `raw_to_normalized.size() == raw_input.size() + 1`。
- 被删除的 whitespace/invalid sequence 映射到当前 normalized offset。
- Unicode apostrophe 内部 raw byte boundary 映射到撇号输出前；字符末端映射到输出后。
- 输出拥有自己的 string/vector，不保留输入 `string_view`。
- malformed UTF-8 连续序列按一个 invalid sequence 处理，并保证前进。
- 当前没有 AnalyzerState/cache；每次调用执行确定性的完整 normalization。

已覆盖完整 Unicode `White_Space` 集合，以及 U+0027、U+2018、U+2019、
U+02BC、U+FF07 五种撇号。

## 3. 下一任务：Staged Task 3

下一任务对应总体计划中的：

```text
Task 4: Build the Exact Weighted Segmentation Lattice
```

只允许实现：

```text
src/input/analyzer/segmentation/segmenter.h
src/input/analyzer/segmentation/segmenter.cpp
```

以及必要的：

```text
CMakeLists.txt
tests/unit/test_analyzer.cpp
tests/unit/test_main.cpp
```

目标：

- 从 `NormalizedInput` 和 `SyllableInventory` 构造 exact weighted lattice。
- `xian` 同时保留 `xian` 与 `xi -> an` 路径。
- `xi'an` 的 hard boundary 不允许任何 edge 跨越。
- 支持 incomplete tail，但只作为有代价的受限边。
- 每个位置的 edge 数受 `AnalyzerConfig` 限制。
- 使用连续 vector/CSR 风格布局。
- 不提前生成所有分词组合。
- 如本任务包含 path materialization，必须有 max_paths、beam width 和 max cost 硬限制。

开始前先核对总体计划中的早期类型草图与当前真实 `types.h`、
`NormalizedInput`；当前实现合同优先，不能把 offset 类型退回 `uint32_t`，也不能删除
`raw_to_normalized`。

## 4. 下一任务禁止范围

不要修改或接入：

- `src/engine/nian_split.*`
- `src/input/pinyin/splitter/*`
- fuzzy matching
- Lexicon / static dictionary
- DAG / Viterbi / Decoder
- CandidateRanker
- UserDictionary
- InlinePreedit / Session

不要在 staged Task 3 提前实现：

- fuzzy expander
- `NianAnalyzer` orchestration
- AnalyzerState incremental cache
- Decoder adapter
- Session integration

## 5. 已知状态

- 当前生产链路仍使用旧 `nian_split` 与现有 Decoder；Analyzer 尚未接管生产输入。
- `src/input/pinyin/splitter` 的 apostrophe 测试仍为原有 `SKIP (TODO)`。
- 这个 SKIP 不属于 staged Task 3 的修复范围。
- 构建目录 `build_task1/` 已存在，但下一窗口在最终验证时仍应执行 clean build。

## 6. 验证命令

需要先初始化 Visual Studio 开发环境：

```bat
"E:\Software\DeveloperTools\IDE\Visual Studio\Community\Common7\Tools\VsDevCmd.bat" -arch=x64
```

CMake/CTest：

```text
E:\Software\DeveloperTools\IDE\Visual Studio\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe
E:\Software\DeveloperTools\IDE\Visual Studio\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe
```

最终必须验证：

```text
cmake --build build_task1 --config Debug --clean-first --parallel
ctest --test-dir build_task1 -C Debug --output-on-failure
cmake --build build_task1 --config Release --clean-first --parallel
ctest --test-dir build_task1 -C Release --output-on-failure
```

Task 2 交接时结果：

```text
Debug build: PASS
Release build: PASS
Debug CTest: PASS
Release CTest: PASS
Custom runner: 107 tests, 0 failures
```

## 7. 可直接用于下一窗口的启动提示

```text
继续 NianAnalyzer v1 staged Task 3。

先读取：
- docs/NEXT_SESSION_HANDOFF.md
- docs/superpowers/plans/2026-07-24-nian-analyzer-v1.md

本次只实现 exact weighted segmentation lattice。
不要实现 fuzzy、NianAnalyzer orchestration、Decoder/Session integration，
不要修改 nian_split、旧 pinyin splitter、Lexicon、DAG、Viterbi、Ranker、UserDictionary。

开始前检查当前 types.h、config.h、NormalizedInput 和 SyllableInventory 的真实接口，
按 TDD 分步实现；完成后运行 Debug/Release clean build 和完整 CTest，然后停止等待复审。
```
