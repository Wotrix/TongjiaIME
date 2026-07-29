# NianIME（念输入法）

跨平台 AI 输入法核心引擎 + N-gram 语言模型，基于 C++17 构建，零平台依赖。当前版本 v0.2。正式项目代号 `nian-ime`。

**项目目标**支持 Windows/macOS/Android/iOS 全平台。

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
| 拼音切分器 | `src/engine/` | 417音节 + 贪心/DP算法 |
| 词库运行时 | `.ndict` + DAT Trie | 200万级词库，mmap加载 |
| 解码器 | `src/input/decoder/` | DAG + Viterbi Top-K |
| 候选排序 | `src/input/ranker/` | CandidateRanker + LM |
| 语言模型 | `.ngram v1` | 二进制格式，mmap零拷贝 |
| NgramBuilder | `tools/ngram_builder/` | Wikipedia→.ngram流水线 |
| pyngram | `pyngram/` | 独立语言模型工具包 |
| C++评估器 | `tools/ngram_runtime_eval/` | NgramLoader验证 |

### 验证结果

- Python测试: 75 passed, 24 skipped
- C++ ctest: 1/1 passed
- 语言模型: core.ngram（76 MB, 194K词汇, PPL 363, OOV 0.93%）
- 排序验证: 5/6预期行为, 0错误翻转
- language_weight: 0.4（已验证）

### 文档

17份文档见 `docs/`，涵盖架构、评估、发布、训练指南。

## 构建

```powershell
cmake -B build -GNinja -DNIAN_BUILD_NGRAM_RUNTIME_EVAL=ON
ninja -C build nian_ngram_runtime_eval
ctest --test-dir build -R ngram-runtime-eval
```

Python测试：

```powershell
python -m pytest tools/ngram_builder/tests pyngram/tests -q
```
