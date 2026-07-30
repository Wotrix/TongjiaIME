# 开发指南

## 开发流程

```text
feature branch → commit → test → merge main
```

## 工作流程
1. 从 main 创建 feature 分支
2. 编写代码和测试
3. 确保 75/99 项 Python 测试 + C++ ctest 通过
4. 合并到 main

## 构建（C++）
```powershell
cmake -B build -GNinja -DNIAN_BUILD_NGRAM_RUNTIME_EVAL=ON
ninja -C build nian_ngram_runtime_eval
ctest --test-dir build -R ngram-runtime-eval
```

## 测试
```powershell
# Python 全量测试
python -m pytest tools/ngram_builder/tests pyngram/tests -q

# C++ CTest（需要 cmake + ninja 配置）
ctest --test-dir build -R ngram-runtime-eval
```

测试状态：75 passed, 24 skipped（需 core.ngram 模型文件）
C++ ctest：1/1 passed

用户词典 Storage 定向测试：
```powershell
.\build\tests\nian_tests.exe memory_storage_save_load_snapshot
.\build\tests\nian_tests.exe file_storage_persistence_restore
.\build\tests\nian_tests.exe userdict_storage_constructor_api_and_ranker_restore
```

`UserDictionary` 可继续使用 `UserDictionary(path)` 完成 TSV 文件持久化，也可注入 `std::shared_ptr<IUserDictionaryStorage>`。默认 Session 行为不变，仍使用不带 Storage 的内存词典；Android/iOS 的 SQLite、JNI、Core Data 与 App Group 适配应在宿主层实现对应 Storage。

# Demo
.\build-debug\demo\nian_demo.exe
```

## 项目结构

```text
src/
├── base/         ← 基础工具（Unicode、Hash、Logger）
├── core/         ← 引擎内核（Engine、Session、Config）
├── engine/       ← 核心引擎（Split、Dict、Direct）
├── input/        ← 输入层
│   ├── analyzer/ ← 输入分析（音节、模糊、规范化）
│   ├── candidate/← 候选生成
│   ├── decoder/  ← DAG / Viterbi 解码
│   ├── lexicon/  ← 词库（Trie、Loader）
│   ├── pipeline/ ← 候选管线编排
│   ├── pinyin/   ← 拼音引擎（Trie、Splitter、Fuzzy）
│   ├── ranker/   ← 候选排序
│   └── userdict/ ← 用户词典（Storage 抽象、MemoryStorage、FileStorage）
├── ai/           ← AI 扩展层
├── voice/        ← 语音扩展层
└── c_api/        ← C ABI 对外接口

include/          ← 公共头文件

tests/unit/       ← 单元测试（自定义框架，无 gtest 依赖）

tools/
├── demo/             ← CLI Demo
├── nlf_builder/      ← NLF 离线词库构建器
├── ngram_builder/    ← N-gram 语言模型训练流水线
├── ngram_runtime_eval/ ← C++ 运行时评估器
└── ngram_benchmark/  ← Python 语言模型 benchmark

pyngram/              ← 独立语言模型包（.ngram 编译、校验、查询）

data/dictionary/generated/   ← 正式词库（2M+ 条，不提交到 Git）
third_party/      ← 第三方上游词库源数据
docs/             ← 项目文档
```

## 项目规则

开发规则见 `.codex/rules.md`（中文提交、文档同步更新、版本号管理）。

## 核心铁则

1. 核心层仅允许 C++17 + STL，禁止平台专属 API
2. 零 UI、零系统 IO：系统能力通过接口注入 + 回调提供
3. 对外接口遵循 C ABI：`extern "C"` + 不透明句柄
4. 单向分层依赖，异步回调，统一错误码
5. 语言模型使用 .ngram v1 格式，离线训练（pyngram），在线 mmap 加载
6. 大型模型资源不提交 Git 历史，使用 GitHub Releases / Git LFS 发布
