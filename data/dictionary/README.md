# NianIME 正式词库

## 来源

词库通过离线构建工具 `tools/nlf_builder` 生成，来自三个上游数据源：

| 来源 | 版本 | 说明 |
|------|------|------|
| THUOCL | 固定 commit | 清华大学开放中文词库 |
| Rime | 固定 commit | rime-dict 24 个顶层词典 |
| Jieba | 固定 commit | 结巴分词官方词典 |

## 构建

```bash
# 需要先初始化上游源数据
python tools/nlf_builder/build_nlf.py \
    --sources thuocl rime jieba \
    --rime-source third_party/rime-dict/source/*.dict.yaml \
    --jieba-source third_party/jieba/source/jieba/dict.txt \
    --output data/dictionary/generated
```

## 统计

| 数据集 | 词条数 | 来源 |
|--------|--------|------|
| core | 2,084,549 | seed + THUOCL + Rime + Jieba |
| tech | 12,854 | THUOCL IT |
| 跳过 | 3,599 | 非法字符、频率异常等 |

## 格式

runtime `.dict` 格式（与 `data/core.dict` 相同）：

```
word pinyin1 pinyin2 ... frequency
```

NLF v1 中间格式：

```
word<TAB>pinyin syllables<TAB>frequency<TAB>tag
```

## 注意事项

- 上游数据位于 `third_party/*/source/`，不随仓库分发
- 生成物因体积较大不提交 GitHub