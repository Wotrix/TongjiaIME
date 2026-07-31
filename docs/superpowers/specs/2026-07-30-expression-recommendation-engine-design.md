# Expression Recommendation Engine（第一阶段）设计规格

**日期：** 2026-07-30

**状态：** 已确认设计，待用户审阅本规格后进入实施计划
**范围：** 完整文本的宿主显式表达推荐；不接入实时拼音候选管线

## 1. 背景与目标

现有 Expression System 能由 `EmotionDetector` 识别关键词情绪，再由 `ExpressionProvider` 从静态表达条目生成候选，并由 `ExpressionRanker` 排序。它适合“关键词 → 表达”的已有功能，但不足以根据用户完成的一整句文本理解成功、抱怨、感谢等场景。

第一阶段新增一个独立的 **Expression Recommendation Engine**。宿主在取得完整用户文本后显式调用该引擎；引擎识别情绪、场景与强度，从少量受审核的知识映射中生成 emoji / kaomoji 候选，最后复用现有 `ExpressionRanker`、`FeatureExtractor` 与 `UnifiedRanker` 得到最终排序。

本阶段的目标是建立可扩展、可解释、零生产词库迁移的最小闭环。它不追求一次性导入全部颜文字，不使用大模型，也不改变实时输入体验。

## 2. 不变边界

本阶段不得修改或重构：

- Analyzer 主流程、`CandidatePipeline`、CandidatePool；
- Decoder、DAG、Viterbi；
- `UnifiedRanker` 的核心加权公式；
- `ExpressionProvider` 的公开 API；
- `ExpressionRanker` 的公开 `SetHistory()` / `Rank()` API；
- UserDictionary Storage；
- `.ndict`、词库加载流程、`nian.nrgm` 格式；
- `data/expression/emoji.dict` 与 `data/expression/kaomoji.dict` 的生产内容。

`ExpressionProvider` 保留现有关键词表达能力。新引擎不是其替代品，且不会让普通 CandidateRanker 或实时拼音排序读取新场景规则。

## 3. 选型

采用 **独立引擎 + 现有排序兼容适配**：

```text
Host（完整文本）
  -> ExpressionRecommendationEngine
  -> ExpressionContextAnalyzer
     -> EmotionDetector（复用，不改 API）
     -> ScenarioDetector（新增）
  -> ExpressionKnowledgeBase
  -> ExpressionCandidateGenerator
  -> ExpressionRanker::Rank（现有 API）
  -> FeatureExtractor::extract_expression（现有接口）
  -> UnifiedRanker::score（唯一最终公式）
  -> std::vector<RankedExpression>
```

未采用以下方案：

1. **在 ExpressionProvider 内添加场景分析。** 虽然 API 表面不变，但 Provider 会同时承担语义分析、知识加载和候选生成，职责耦合过高。
2. **把推荐接入 CandidatePipeline 的实时路径。** 这会改变实时输入性能和候选行为，且违反本阶段边界。

## 4. 公开与内部接口

### 4.1 ExpressionContext

新增 `src/input/expression/expression_context.h`：

```cpp
struct ExpressionContext {
    std::string emotion;
    std::string scenario;
    double intensity = 0.0;
    std::vector<std::string> keywords;
};
```

约定：

- `emotion` 为规范化字符串，如 `joy`、`sadness`、`anger`、`surprise`、`love`、`tired`、`gratitude`、`helpless`、`embarrassed`；
- `scenario` 为规范化字符串，如 `success`、`celebration`、`complaint`、`failure`、`thanks`、`greeting`、`work`、`study`、`coding`、`waiting`；
- `intensity` 有效范围为 `[1.0, 3.0]`，无有效推荐上下文为 `0.0`；
- `keywords` 保存实际匹配的解释性证据，不保存分词器状态。

### 4.2 ScenarioDetector

新增 `scenario_detector.h/.cpp`。它从规则数据识别场景，并返回内部 `ScenarioResult`：

```cpp
struct ScenarioResult {
    std::string scenario;
    std::vector<std::string> matched_keywords;
    double confidence = 0.0;
};
```

规则采用关键词、同句复合词组、排除词和最低阈值。单一泛词不应单独触发。例如“完成”本身不足以触发 `success`；“终于 + 完成”或“项目 + 搞定”才可构成强证据。技术中性文本必须返回空场景。

第一阶段只提供可验证的 `success`、`complaint`、`thanks` 规则；其他枚举值只作为数据模型与未来扩展入口，不以低质量规则填充。

### 4.3 ExpressionContextAnalyzer

新增 `expression_context_analyzer.h/.cpp`。它复用现有 `EmotionDetector`，调用 `ScenarioDetector`，并负责将旧情绪标签标准化为新的 Context 标签：

| 既有标签 | Context 标签 |
| --- | --- |
| `positive`、`success`、`encourage` | `joy` |
| `sad` | `sadness` |
| `angry` | `anger` |
| `shocked` | `surprise` |
| `love` | `love` |
| `sleep`、`tired` | `tired` |
| `gratitude` | `gratitude` |
| `helpless` | `helpless` |
| `shy` | `embarrassed` |

它不会修改 `EmotionDetector::Detect()` 返回的 `EmotionResult` 类型或行为。对“无足够情绪或无足够场景证据”的文本返回空上下文，从而阻止推荐。

### 4.4 ExpressionKnowledgeBase

新增 `expression_knowledge_base.h/.cpp`。该组件加载受限的表达知识 JSON，并根据 `scenario + emotion + intensity` 查询内部 `KnowledgeExpression`：

```cpp
struct KnowledgeExpression {
    std::string value;
    std::string type;  // emoji 或 kaomoji
    double base_score = 0.0;
    double min_intensity = 1.0;
    double max_intensity = 3.0;
};
```

查询优先精确匹配 `scenario + emotion`。没有精确映射时允许查询同场景的显式通用映射；不得退化为仅按全局 emotion 产生泛滥推荐。结果数量受固定上限限制。

工程目前没有可复用的通用 JSON 库。实现阶段只添加面向 `scenario.json` / `expression_map.json` 的严格、受限 schema 读取器；不引入大型第三方 JSON 依赖，也不把该读取器扩展为通用配置框架。无效 JSON、未知字段值、非有限分数或非法强度区间必须拒绝该条映射并保留可诊断错误。

### 4.5 ExpressionCandidateGenerator

新增 `expression_candidate_generator.h/.cpp`。它将知识候选映射为现有 `ExpressionCandidate`，并按已有 `ExpressionType` 组合显示文本。它不修改 `ExpressionCandidate` 的公开字段，也不调用或替换 `ExpressionProvider`。

候选阶段的正向语义证据为：

```text
base_expression_score（映射文件）
× emotion_match（标准化情绪精确匹配）
× scenario_match（场景精确匹配）
```

结果写入既有 `ExpressionCandidate::score`。强度不在生成器中重复相乘：引擎向 `ExpressionRanker::Rank()` 提供实际 `EmotionResult::intensity`，现有 `FeatureExtractor::extract_expression()` 继续以 `candidate.score × intensity` 形成 `expression_score`。

`ExpressionHistory` 也不重复写入候选基础分。现有 `ExpressionRanker` 已把它经 `FeatureExtractor` 映射为独立、正向的 `user_score`。因此最终统一排序的信号来源清晰且不重复计权：

```text
expression_score = base × emotion_match × scenario_match × intensity
user_score       = ExpressionHistory 偏好
final_score      = UnifiedRanker 的既有正向加权公式
```

### 4.6 ExpressionRecommendationEngine

新增 `expression_recommendation_engine.h/.cpp`。其核心公开接口为：

```cpp
class ExpressionRecommendationEngine {
public:
    std::vector<RankedExpression> Recommend(const std::string& text);
};
```

构造或初始化路径会注入 Context Analyzer、Knowledge Base 和非拥有的 `ExpressionRanker`。引擎本身不拥有用户历史、不修改 Ranker 权重、不修改 Provider 条目。运行步骤为：

1. 空文本直接返回空结果；
2. `ExpressionContextAnalyzer` 生成 Context；无有效 emotion 或 scenario 直接返回空结果；
3. `ExpressionKnowledgeBase` 查询映射；无映射返回空结果；
4. `ExpressionCandidateGenerator` 生成既有候选；
5. 调用现有 `ExpressionRanker::Rank()` 并返回其排序结果。

## 5. 数据格式

### 5.1 scenario.json

新增 `data/expression/scenario.json`，但一期仅包含少量审核过的规则：

```json
{
  "version": 1,
  "scenarios": [
    {
      "name": "success",
      "keywords": ["完成", "成功", "搞定", "做完", "拿下"],
      "compound_patterns": [["终于", "完成"], ["终于", "做完"], ["项目", "搞定"]],
      "negative_keywords": ["情况", "进度", "完成度"],
      "minimum_confidence": 1.2,
      "emotion_hints": ["joy"]
    }
  ]
}
```

- `keywords` 是弱证据；
- `compound_patterns` 中每个数组的全部词必须出现；
- `negative_keywords` 命中时抑制或降低评分；
- `minimum_confidence` 防止中性句子误触发；
- `emotion_hints` 用于情绪与场景交叉验证。

### 5.2 expression_map.json

新增 `data/expression/expression_map.json`：

```json
{
  "version": 1,
  "mappings": [
    {
      "scenario": "success",
      "emotion": "joy",
      "expressions": [
        {"value": "🎉", "type": "emoji", "score": 1.0, "min_intensity": 1.2, "max_intensity": 3.0},
        {"value": "🥳", "type": "emoji", "score": 0.9, "min_intensity": 1.5, "max_intensity": 3.0},
        {"value": "(≧▽≦)", "type": "kaomoji", "score": 0.8, "min_intensity": 1.0, "max_intensity": 2.6}
      ]
    }
  ]
}
```

`score` 是 `[0, 1]` 的正向基础分。强度字段可选，缺失时默认为 `[1.0, 3.0]`。`type` 只接受 `emoji` 或 `kaomoji`。一期只增加少量 `success + joy`、`complaint + anger/helpless`、`thanks + gratitude` 映射；不将外部 1,405 条颜文字直接写入此文件。

## 6. 导入审计工具

保留 `tools/expression_builder/kaomoji_source.py` 原功能，新增独立的 `tools/expression_builder/import_expression_sources.py`。它只读取来源与现有词库基线，不写生产词库。

建议调用：

```powershell
python tools/expression_builder/import_expression_sources.py \
  --input-dir C:\Users\Wotrix\Desktop\data \
  --existing-kaomoji data\expression\kaomoji.dict \
  --output-dir build\expression-import-review
```

它解析：

- `A_kaomoji_dict_data.txt`；
- `custom_phrase_dict_data.txt`；
- `lmeee_dict_data.txt`；
- `sougou_dict_data.txt`；
- `Temreg_dict_data.txt`。

输出 `expression_import_report.json`，按源和总计统计：原始记录、可解析数量、去重数量、新增数量、冲突数量、无触发词数量。输出 `expression_review.json`，每条审核项至少包含 `source`、`original`、`trigger`、`pinyin`、`category`、`need_review`、`reason`。

2026-07-31 的实际只读审计为：2,120 条原始/可解析记录、1,405 条去重颜文字、与现有 `kaomoji.dict` 重叠 21 条、新增 1,384 条、跨来源冲突 715 条、无 trigger 5 条。此前“重叠 25 / 理论新增 1,380”是实施前历史预估，不再作为当前统计基线。中文触发词、无触发词、冲突触发词和无法自动规范化为 ASCII 拼音的记录都必须进入审核文件，不得自动导入。

工具不得写入：

- `data/expression/kaomoji.dict`；
- `data/expression/emoji.dict`；
- `.ndict` 或运行时词库；
- 任意生产模型或语言模型资源。

## 7. 测试设计

新增 `tests/unit/test_expression_recommendation.cpp` 与独立测试夹具目录 `tests/unit/data/expression_recommendation/`。测试只使用小型受控 `scenario.json` 和 `expression_map.json`，不依赖生产词库。

必须覆盖：

1. `终于完成项目了` 识别为 `success`，并包含 `🎉` 或另一项庆祝类表达；
2. `真的太开心了！！！` 的 Context 强度高于 `开心`；
3. `这个bug又来了` 识别为 `complaint` 并返回对应表达；
4. `谢谢你的帮助` 识别为 `thanks` 并返回对应表达；
5. `人工智能发展`、`python开发`、`机器学习模型` 返回空候选；
6. 对同一推荐表达重复 `ExpressionHistory::RecordSelection()` 后，其排序提升；
7. 旧式 `ExpressionCandidate` 直接调用 `ExpressionRanker::Rank()` 的兼容排序保持不变；
8. 无效映射（非法 type、非有限分数、越界强度、重复映射）被安全拒绝或忽略。

实施时在 `tests/unit/test_main.cpp` 注册并在 `tests/CMakeLists.txt` 加入新源文件。已知的 `tests/unit/test_expression.cpp` 与 `tests/unit/test_composite_language_model.cpp` 缺失问题必须保持原样，仅如实报告；不得删除、隐藏或用 stub 绕过。

## 8. 实施顺序

1. 新增 Context、Scenario Detector 与 Context Analyzer，并用内存规则验证误触发边界；
2. 新增 Knowledge Base、受限 JSON schema 读取与 Candidate Generator；
3. 新增 Recommendation Engine，直接复用 ExpressionRanker；
4. 加入少量审核过的 `scenario.json` / `expression_map.json`，不改旧词库；
5. 新增导入审计工具，只生成报告和审核文件；
6. 注册单元测试、运行定向验证，并独立报告已知全量构建阻塞；
7. 每个逻辑阶段独立提交，并同步 README、CHANGELOG、ARCHITECTURE、DEVELOPMENT、ROADMAP。

## 9. 风险与控制

| 风险 | 控制 |
| --- | --- |
| 技术中性文本误触发 | 复合规则、最低置信度、排除词、无有效场景即空结果 |
| 新旧情绪标签不一致 | 仅在 Context Analyzer 映射；不迁移现有 EmotionDetector API 或 JSON |
| 强度重复加权 | 仅由现有 FeatureExtractor 在表达 Feature 阶段乘入一次 |
| 历史重复加权 | 仅沿用现有 ExpressionHistory → user_score 路径 |
| JSON 依赖扩大 | 使用受限 schema 读取器，不引入大型第三方库 |
| 颜文字来源质量不一 | 导入工具只审计与生成审核数据，不覆盖生产词库 |
| 已有测试目标缺文件 | 保留现状并将新增测试结果与既有阻塞分开报告 |

## 10. 验收标准

第一阶段实现完成时，应同时满足：

- 宿主可显式对整句文本调用 `ExpressionRecommendationEngine::Recommend()`；
- `success`、`complaint`、`thanks` 的受控规则可产生相应候选；
- 中性技术文本不产生候选；
- 最终分数只能由现有 `UnifiedRanker` 计算；
- 用户历史仍能正向提升表达排序；
- 不修改 CandidatePipeline、Decoder、DAG/Viterbi、ExpressionProvider API、ExpressionRanker API、UserDictionary Storage、`.ndict`、`nian.nrgm` 或现有生产 emoji / kaomoji 词库；
- 导入工具只产生报告和审核文件，不导入 1,405 条候选数据。
