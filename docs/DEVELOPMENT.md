# Development Guide

## 开发流程

```text
feature branch → commit → test → merge main
```

1. 从 `main` 创建 feature 分支
2. 按 TDD 编写代码和测试
3. 确保 152/152 tests passed
4. 提交 PR 并等待 review
5. 合并到 `main`

## 构建

```powershell
# 配置
cmake -S . -B build-debug -G "Ninja" -DCMAKE_BUILD_TYPE=Debug

# 编译
cmake --build build-debug --config Debug

# 测试
ctest --test-dir build-debug -C Debug --output-on-failure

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
│   └── ranker/   ← 候选排序
├── ai/           ← AI 扩展层
├── voice/        ← 语音扩展层
└── c_api/        ← C ABI 对外接口

include/          ← 公共头文件

tests/unit/       ← 单元测试（自定义框架，无 gtest 依赖）

tools/
├── demo/         ← CLI Demo
└── nlf_builder/  ← NLF 离线词库构建器

data/dictionary/generated/   ← 正式词库（2M+ 条，不提交到 Git）
third_party/      ← 第三方上游词库源数据
docs/             ← 项目文档
```

## 核心铁则

1. 核心层仅允许 C++17 + STL，禁止平台专属 API
2. 零 UI、零系统 IO：系统能力通过接口注入 + 回调提供
3. 对外接口遵循 C ABI：`extern "C"` + 不透明句柄
4. 单向分层依赖，异步回调，统一错误码