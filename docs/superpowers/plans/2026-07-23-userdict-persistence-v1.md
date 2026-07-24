# User Dictionary Persistence v1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 为现有内存 UserDictionary 增加显式、原子、容错的文本持久化能力。

**Architecture:** 保留 `IUserDictionary` 的学习/查询边界，仅扩展具体 `UserDictionary`。带路径构造函数自动加载，`learn()` 仅改内存，`save()` 写同目录临时文件并原子替换目标；加载先解析到临时 map，成功后再替换内存状态。

**Tech Stack:** C++17、fstream/filesystem/from_chars、Windows MoveFileEx/POSIX rename、CMake、自定义 C++ 测试运行器。

## Global Constraints

- 不修改 InlinePreedit、Session、Decoder、DAG、Viterbi、Static Lexicon。
- 文件格式固定为 `word<TAB>pinyin<TAB>usage_count<TAB>last_used_timestamp`。
- 缺失文件和空文件视为成功。
- 单行损坏只跳过该行，不导致整体加载失败。
- `learn()` 不自动保存。

---

### Task 1: 加载与构造自动恢复（RED → GREEN）

**Files:**
- Create: `tests/unit/test_userdict_persistence.cpp`
- Modify: `tests/unit/test_main.cpp`
- Modify: `tests/CMakeLists.txt`
- Modify: `src/input/userdict/user_dictionary.h`
- Modify: `src/input/userdict/user_dictionary.cpp`

- [ ] 写 constructor 自动 load、missing file、empty file、corrupted line skip 测试。
- [ ] 构建确认新 API 缺失。
- [ ] 新增 path 构造函数和 `bool load()`。
- [ ] 使用严格四列 TAB 解析；数值必须完整解析，usage_count 必须大于 0。
- [ ] 解析到临时 map 后 swap；I/O 失败保留原内存。
- [ ] 运行 CTest 确认通过。

---

### Task 2: 原子保存与一致性（RED → GREEN）

**Files:**
- Modify: `tests/unit/test_userdict_persistence.cpp`
- Modify: `src/input/userdict/user_dictionary.h`
- Modify: `src/input/userdict/user_dictionary.cpp`

- [ ] 写 save + reload 数据一致测试。
- [ ] 写临时路径被目录阻塞时 save 失败且旧目标文件保持不变的测试。
- [ ] 新增 `bool save() const`。
- [ ] 按 word 排序后写 `<target>.tmp`，flush、close 并检查流状态。
- [ ] Windows 使用 `MoveFileExW(REPLACE_EXISTING | WRITE_THROUGH)`，其他平台使用原子 rename。
- [ ] 成功后临时文件不存在；失败时不破坏旧目标。
- [ ] 运行全部 C++ 测试。

---

### Task 3: 文档、审查与全量验证

**Files:**
- Modify: `docs/ARCHITECTURE.md`

- [ ] 记录显式 save、自动 load、文本格式、损坏行策略和原子替换流程。
- [ ] 进行只读代码审查并修复 Critical/Important。
- [ ] 运行全目标 CMake Debug 构建。
- [ ] 运行 CTest、C++ 测试运行器和全部 Python 测试。

