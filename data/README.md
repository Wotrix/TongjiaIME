# NianIME 数据资源

## 目录结构

```
data/
├── core.dict                                  — 测试词库（71 条，Git 跟踪）
└── dictionary/
    ├── README.md                              — 正式词库来源说明
    └── generated/
        ├── core.dict     (63MB,  2,084,549 条) — 正式核心词库（不提交 Git）
        ├── tech.dict     (431KB,    12,854 条) — 技术词汇词库
        ├── core.nlf      (77MB)                — NLF v1 中间格式
        ├── tech.nlf      (505KB)               — NLF v1 中间格式
        └── skipped.tsv   (298KB)               — 构建过滤记录
```

## 说明

- `data/core.dict` 是小型测试词库，由 Git 跟踪
- `data/dictionary/generated/` 包含真实词库数据（2M+ 条），体积较大，不提交 GitHub
- NLF 中间格式暂不用于 runtime，仅供后续 Dictionary Engine（v0.2）使用

## 词库构建

参见 `tools/nlf_builder/README.md`。

## 使用方式

Demo 默认使用嵌入词典（217 条）。如需加载真实词库：

```cpp
config.dict_path = "data/dictionary/generated/core.dict";
```

注意：当前 loader 为文本逐行加载，2M 条词库首次加载约需 10-20 秒。