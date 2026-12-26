# 参与桐家输入法

可以直接[反馈候选排序](https://github.com/3threes/TongjiaIME/issues/new?template=ranking.yml)、[报告应用问题](https://github.com/3threes/TongjiaIME/issues/new?template=bug.yml)或[提出建议](https://github.com/3threes/TongjiaIME/issues/new?template=feature.yml)。反馈无需编译项目。

请用虚构的短句复现，截图和日志先遮住用户名、私人对话和本机路径。请勿上传个人词库、选词记录、剪贴板内容、录音或密钥。

## 候选排序

请保留影响结果的最短前文、实际按键和候选顺序。大小写、分隔符和输错的字母都请照原样写。若同一串拼音在两个场景下应该有不同首选，给一组对照最有用。

| 前文 | 按键 | 期望首选 |
| --- | --- | --- |
| 下周坐高铁去 | `chengdu` | 成都 |
| 损坏的严重 | `chengdu` | 程度 |

想直接补测试，可按文件头的列顺序添加用例，用 Tab 分隔各列。

| 问题 | 评测文件 | 验证参数 |
| --- | --- | --- |
| 同音词、简拼和前文 | [context_ranking.tsv](data/eval/context_ranking.tsv) | `--eval-context` |
| 漏键、重键、错拼 | [typo_and_abbrev_40.tsv](data/eval/typo_and_abbrev_40.tsv) | `--compare-baseline data/eval_baseline.json` |
| 中英混输和专名大小写 | [mixed_cn_en.tsv](data/eval/mixed_cn_en.tsv) | `--gate-mixed` |
| 生硬拼接、无关候选 | [cleanliness_redteam.tsv](data/eval/cleanliness_redteam.tsv) | `--gate-cleanliness` |

新克隆的仓库可按[独立构建](DEVELOPMENT.md#独立构建)运行上下文评测。备齐发布版[词库和模型](DEVELOPMENT.md#模型)后，在仓库根目录运行 `cargo run --release --locked -p tj-eval -- --eval-context`。测试其他项目时，将末尾的 `--eval-context` 换成表中对应参数。

## 提交改动

1. 从 `main` 新建分支。一次集中解决一个问题，中文提交信息采用 `类型: 描述`，例如 `修复: 保留中英混输中的 GitHub 大小写`。
2. 改排序时补一条能复现的用例和一条原本正确的对照。改界面时附上改动前后的截图。测试命令和本地资源见[开发指南](DEVELOPMENT.md)。
3. 向 `main` 提交 PR，说明改动前后有何变化、跑过哪些测试。缺少主词库等资源时，写明未验证的部分。

## 署名与授权

- 请阅读[贡献协议](CLA.md)。个人贡献可在 PR 中勾选同意声明，或按协议第七节用 `git commit -s` 署名。代表组织提交时请按该节说明联系维护者。
- 引入第三方代码、词库、码表、语料或图片时，在 PR 中写明原作者、上游链接、许可证和改动，补充[第三方声明](NOTICE.md)。请勿提交从商业输入法提取的词库、未获授权或来源不明的数据。
- 请勿把本地构建目录、安装包、编译词典或模型权重放进 PR。
