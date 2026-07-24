# NianIME Core 架构设计

## 一、项目目标

NianIME Core 是新一代跨平台中文输入法核心引擎，支持 Windows/macOS/Android/iOS 全平台。

**核心架构**：「纯C++跨平台核心引擎 + 各平台原生适配层」分层方案，业务逻辑100%在核心层复用。

## 二、架构分层

```
┌─────────────────────────────────────────────────────────┐
│  各平台适配层（TSF/Cocoa/Android/iOS）                    │  ← 平台API、UI渲染
│  候选窗UI │ 网络注入 │ 文件注入 │ 系统事件转发            │
├─────────────────────────────────────────────────────────┤
│  C ABI 对外接口层（extern "C" + 不透明句柄）              │  ← 边界隔离
├─────────────────────────────────────────────────────────┤
│  基础工具层 │ 输入核心层 │ 能力扩展层                     │  ← 纯C++17，零平台依赖
│  字符串      │ 拼音解码   │ AI扩展                       │
│  编码转换    │ 词库管理   │ 语音扩展                     │
│  容器算法    │ 候选排序   │                              │
│  日志        │ 状态机     │                              │
└─────────────────────────────────────────────────────────┘
```

## 三、核心铁则（不可违反）

1. **核心引擎层仅允许 C++17 + STL**，绝对禁止直接调用任何平台专属 API（Win32、AppKit、Android NDK、iOS Framework 等）
2. **核心层零UI、零系统IO依赖**：不创建窗口、不绘制界面、不直接读写文件、不主动创建系统线程、不发起网络请求。所有系统能力通过「接口注入 + 回调」由适配层提供
3. **对外接口必须遵循 C ABI 兼容**：使用 `extern "C"` 导出，以不透明句柄传递对象，字符串统一 UTF-8 编码并显式传递长度，内存严格遵循「谁申请谁释放」原则
4. **单向分层依赖**：基础工具层 → 输入核心层 → 能力扩展层 → 对外接口层，禁止反向依赖、跨层调用
5. **所有异步操作通过回调返回结果**，禁止阻塞调用；统一使用错误码返回状态，禁止抛出 C++ 异常

## 四、命名规范

| 类型 | 规则 | 示例 |
|-----|------|------|
| 核心模块 | `nian_` 前缀 | `nian_split`, `nian_direct`, `nian_dict` |
| 文件/类名 | 与模块一致 | `nian_split.h`, `NianDirect` |
| 专有名词/算法 | 保留原名 | `Viterbi`, `Beam Search`, `DictTrie` |

## 五、模块接口规范

### 5.1 词典接口（nian_dict）

```cpp
struct DictEntry {
    std::string word;       // 中文词/短语
    std::string pinyin;     // 完整拼音（如 "nihao"）
    uint32_t frequency;     // 词频（用于排序）
};

struct DictResult {
    std::vector<DictEntry> entries;
    bool exact_match = false;   // true=精确匹配, false=前缀匹配
};

class IDict {
public:
    virtual ~IDict() = default;
    virtual bool open(const std::string& path) = 0;
    virtual void close() = 0;
    virtual bool is_open() const = 0;
    virtual DictResult search_exact(const std::string& pinyin) const = 0;
    virtual DictResult search_prefix(const std::string& pinyin, uint32_t limit = 10) const = 0;
    virtual DictResult search_jianpin(const std::string& jianpin, uint32_t limit = 10) const = 0;
};

// 工厂函数
IDict* CreateMemoryDict();   // 内存词典（测试用）
IDict* CreateSqliteDict();   // SQLite词典（待实现）
void DestroyDict(IDict* dict);
```

### 5.2 内嵌拼音模式（nian_direct）

```cpp
struct Candidate {
    std::string text;
    uint32_t weight = 0;
};

class InlinePreedit {
public:
    InlinePreedit();
    explicit InlinePreedit(std::unique_ptr<IDict> dict);
    
    ActionList handle_key(uint32_t keycode, ActionList& actions);
    const Composition& composition() const;
    const std::vector<Candidate>& candidates() const;
    void reset();
    void set_dict(std::unique_ptr<IDict> dict);
};
```

### 5.3 动作系统（nian_action）

```cpp
enum class ActionType : uint8_t {
    None = 0,
    CommitText,         // 在光标处插入文本
    DeleteBackward,     // 删除光标前 n 个字符
    DeleteForward,      // 删除光标后 n 个字符
    ReplaceRange,       // 替换 [pos, pos+len) 的文本
    MoveCursor,         // 移动光标
    ClearComposition,   // 清空组合串
};

struct Action {
    ActionType type = ActionType::None;
    int32_t count = 0;          // DeleteBackward/Forward 用
    int32_t position = 0;       // MoveCursor/ReplaceRange 用
    int32_t replace_len = 0;    // ReplaceRange 用
    std::string text;           // CommitText/ReplaceRange 用
    
    static Action commit(std::string text);
    static Action delete_backward(int32_t n = 1);
    static Action delete_forward(int32_t n = 1);
    static Action replace_range(int32_t pos, int32_t len, std::string text);
    static Action move_cursor(int32_t pos);
    static Action clear();
};

class ActionList {
    // 小缓冲区优化（inline capacity = 8）
public:
    void push(Action action);
    void clear();
    size_t size() const;
    bool empty() const;
    const Action& operator[](size_t i) const;
};
```

### 5.4 拼音切分器（nian_split）

```cpp
using Segments = std::vector<std::string>;

const std::vector<std::string>& intact_pinyin_list();        // 417个合法音节
const std::unordered_set<std::string>& intact_pinyin_set();  // 完整拼音集合
const std::unordered_set<std::string>& prefix_pinyin_set();  // 前缀拼音集合

std::vector<std::string> cut_greedy(const std::string& pinyin, bool intact_only);
std::vector<std::string> cut_min_segments(const std::string& pinyin, bool intact_only);
bool is_complete_pinyin(const std::string& pinyin);
std::vector<Segments> segment(const std::string& pinyin);  // 支持 ' 分隔
```

### 5.5 Candidate Ranking Layer

候选排序层位于 Viterbi decoder 之后：

```text
Input pinyin
    -> Pinyin engine
    -> Lexicon lookup
    -> DAG
    -> Viterbi decoder
    -> Decoder candidates
    -> CandidateRanker
    -> Final Top-K results
```

职责边界：

- **Decoder**：负责构建和搜索候选路径，不承担后置业务排序。
- **CandidateRanker**：接收 decoder 已生成的候选，只负责评分和稳定重排，不生成新候选。
- Decoder 为 ranker 保留大于最终请求数量的候选池；ranker 完成重排后再裁剪为调用方请求的 Top-K，避免优质完整词在排序前被淘汰。
- 排序完成后，`DecodeResult.paths`、`sentence` 和 `segmentation` 使用重排后的首选路径。

Candidate Ranking v0 的评分模型：

```text
score = frequency_score + normalized_path_score + length_bonus + user_frequency_bonus
```

- `frequency_score`：使用路径内词典 frequency 的平均值，并通过 `log1p` 缩放。
- `normalized_path_score`：保留 Viterbi path score，但按 lexical segment 数归一化，避免片段越多仅因累加而获得不合理优势。
- `length_bonus`：对较少 lexical segments 提供小权重奖励，偏好完整词；不按汉字字符数量简单奖励长文本。
- `user_frequency_bonus`：仅在注入 UserDictionary 时启用，按使用次数对数增长并受最大值限制。
- 使用稳定排序；最终分数相同时保持 decoder 原始顺序。
- `tag` 默认是 `common`；`tag` 和 `source` 在当前版本中不参与评分。

未来扩展：

- database-backed user dictionary
- automatic learning from candidate selection
- n-gram context model
- neural reranking

### 5.6 User Learning Layer

User Learning 使用独立 UserDictionary；v0 定义内存学习模型，Persistence v1 增加可选文本存储：

```text
Candidate selected
    -> application calls UserDictionary::learn(word, pinyin)
    -> usage_count and last_used_timestamp are updated

CandidateRanker
    -> queries the injected IUserDictionary
    -> applies bounded user_frequency_bonus
```

职责边界：

- **上层应用**：在用户确认候选后显式调用 `learn(word, pinyin)`。
- **UserDictionary**：保存 `word`、`pinyin`、`usage_count`、`last_used_timestamp`，并提供用户频率查询。
- **CandidateRanker**：通过显式非拥有指针只读查询同一个 UserDictionary 实例；调用方必须保证词典生命周期长于 ranker。
- UserDictionary 不负责候选生成、候选选择、Session 生命周期或静态词典查询。
- 当前不接入 `InlinePreedit` 和 `Session::CommitCandidate`。

v0 用户奖励：

```text
if usage_count < confirmation_threshold:
    user_frequency_bonus = 0
else:
    user_frequency_bonus = min(max_bonus, weight * log1p(usage_count))
```

默认确认阈值为 2 次、`weight = 2.0`、`max_bonus = 6.0`。第一次选择只记录词条，不改变排序；重复确认后才产生奖励，并可逐渐超过接近的静态候选，但奖励不会无限增长。负数或非有限的用户权重、最大用户奖励均按 0 处理。空 word 或空 pinyin 不会创建或更新词条。`last_used_timestamp` 使用 Unix epoch 毫秒。`IUserDictionary` 接口允许未来替换为文件或数据库持久化实现。

### 5.7 User Dictionary Persistence v1

具体 `UserDictionary` 支持可选文本持久化，但 `IUserDictionary` 的学习和查询边界保持不变：

```cpp
UserDictionary dictionary(path, clock); // 构造时自动 load()
dictionary.learn(word, pinyin);         // 只修改内存
dictionary.save();                      // 上层显式持久化
```

文本格式为每行四个 TAB 分隔字段：

```text
word<TAB>pinyin<TAB>usage_count<TAB>last_used_timestamp
```

加载规则：

- 文件不存在或文件为空时视为成功，并使用空词典。
- 每行必须恰好包含四列，word、pinyin 非空，usage_count 为大于 0 的 `uint32_t`，timestamp 为 `uint64_t`。
- 损坏行独立跳过，其他有效行仍正常加载。
- 同一 word 出现多次时，最后一个有效记录生效。
- 先解析到临时内存表；只有文件读取成功后才替换当前内存状态。
- 构造自动加载结果可通过 `last_load_succeeded()` 查询；加载失败时保留已有内存，并阻止 save 覆盖目标，直到后续 load 成功。
- `learn()` 拒绝包含 TAB、CR 或 LF 的 word/pinyin，避免破坏行格式。

原子保存流程：

```text
serialize entries in deterministic word order
    -> write <path>.tmp
    -> flush
    -> close and verify stream state
    -> atomic replace target
```

- 临时文件与目标位于同一目录。
- Windows 使用 `MoveFileExW` 的 replace/write-through 标志；其他平台使用原子 rename。
- 写入或替换失败时返回 false，已有目标文件保持不变。
- `learn()` 不自动触发磁盘写入，避免频繁 I/O，并保持学习与持久化解耦。


### 5.8 候选生成管线（Candidate Pipeline）（Candidate Pipeline）

NianIME Core 内部核心候选生成路径：

`
输入 (拼音串)
 ↓
NianAnalyzer — 拼音分析、音节切分、模糊展开
 ↓
CandidateGenerator — 通过 engine::IDict 查询词典
 ↓
CandidatePool — 多 span 候选组合
 ↓
DecoderAdapter — DAG 构建 + Viterbi 搜索 + Top-K
 ↓
CandidateRanker — 词频排序 + UserDictionary 提升
 ↓
输出 (排序后候选列表)
`

此管线是 Session::HandleKey() 的唯一核心候选路径。
旧 IPinyinEngine 和 Context 保留为兼容层。
## 六、测试规范

- 框架：自定义轻量断言（无 gtest 依赖）
- 模式：`TEST(name) { ... }` 宏 + 静态注册
- 入口：`tests/unit/test_main.cpp`（注册表模式）
- 断言：`ASSERT_TRUE(expr)`, `ASSERT_EQ(a, b)`, `ASSERT_STRAREQ(a, b)`

## 七、参考项目

| 项目 | 位置 | 说明 |
|-----|------|------|
| googlepinyinime-rev | 第三方子模块 | Viterbi + Beam Search 搜索核心 |
