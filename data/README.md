# NianIME 数据资源

## 目录结构

```
data/
├── core.dict                                  — 测试词库（71 条，Git 跟踪）
└── dictionary/
    ├── README.md                              — 正式词库来源说明
    ├── schema/ndict-v1.md                     — Runtime 二进制格式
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
- `.dict` 与 `.nlf` 是离线构建输入，不参与 Runtime 加载
- `.ndict` 是 v0.2 Runtime 只读格式，建议以独立 Release 资产发布

## 词库构建

参见 `tools/nlf_builder/README.md` 与 `tools/ndict_builder/README.md`。

## 使用方式

Demo 默认使用嵌入词典。传入一个或多个 `.ndict` 文件后，Demo 使用
`IResourceProvider` 提供的只读资源加载生产词典：

```powershell
build/demo/nian_demo.exe data/dictionary/generated/core.ndict data/dictionary/generated/tech.ndict
```

Windows Demo 使用文件映射；Core 不绑定文件系统或平台映射 API。
## 语言模型资源

`data/language/` 用于由 `tools/ngram_builder/build_ngram.py` 生成的
`.ngram v1` 模型及外部构建报告。正式语料必须预分词、可追溯且许可证允许
训练与模型发布；当前尚未提交生产 `core.ngram`。详情见
`data/language/README.md` 与 `tools/ngram_builder/README.md`。
