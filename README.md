<div align="center">
  <img src="docs/assets/logo.png" width="72" alt="" />
  <h1>桐家输入法　Tongjia&nbsp;IME</h1>
  <p>适用于 Windows 10 / 11 x64 的开源中文输入法</p>
  <p><a href="#功能">功能</a> · <a href="#下载">下载</a> · <a href="#参与贡献">参与贡献</a> · <a href="CHANGELOG.md">更新日志</a> · <a href="DEVELOPMENT.md">开发指南</a></p>
</div>

<p align="center">
  <img src="docs/assets/demo-typing.gif" width="49%" alt="整句输入与候选词演示" />
  <img src="docs/assets/demo-themes.gif" width="49%" alt="主题切换与符号面板演示" />
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/settings-input-dark.png" />
    <img width="49%" src="docs/assets/settings-input-light.png" alt="键盘输入" />
  </picture>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/settings-voice-dark.png" />
    <img width="49%" src="docs/assets/settings-voice-light.png" alt="语音输入" />
  </picture>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/settings-appearance-dark.png" />
    <img width="49%" src="docs/assets/settings-appearance-light.png" alt="主题与候选窗" />
  </picture>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/settings-stats-dark.png" />
    <img width="49%" src="docs/assets/settings-stats-light.png" alt="个人词库与输入统计" />
  </picture>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/input-panel-dark.png" />
    <img width="49%" src="docs/assets/input-panel-light.png" alt="符号与常用语" />
  </picture>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/clipboard-panel-dark.png" />
    <img width="49%" src="docs/assets/clipboard-panel-light.png" alt="剪贴板历史" />
  </picture>
</p>

## 功能

- **中文输入**　全拼、六种双拼、小鹤音形、五笔和仓颉，共 14 套方案。支持简繁切换、拆字和拼音纠错。打 `wdyx` 选「我等一下」，打 `beijingtq` 选「北京天气」。
- **中英混输**　默认开启。打 `zhegewentiyouyigebug` 选「这个问题有一个bug」。新应用默认中文，自动记住每个应用的语言。
- **上下文联想**　同样打 `ys`，「要下雨了记得带」后推荐「雨伞」，「出门记得带」后推荐「钥匙」。候选数量按可信度调整，按 `Tab` 展开查看更多。
- **个人词库**　智能调频、自定义短语、候选置顶与屏蔽。[个性化重排](docs/architecture/local-learning.md)（Beta）在本机运行，默认关闭。
- **个人中心**　查看字数和打字趋势，导出 CSV 或 JSON 报表。可分项备份、恢复，或开启每日自动备份。
- **语音输入**　开启后按住右 `Alt` 说话，松开上屏。支持中英文离线识别，也可接入云端语音服务。
- **常用工具**　成对标点补全、离线翻译、计算与换算。`Alt + V` 打开符号和常用语，`Alt + W` 查看剪贴板历史。
- **外观**　浅色与深色主题、毛玻璃效果。候选窗动效默认开启，支持横排、竖排和字号调整。设置窗口在任务栏独立显示。

<details>
<summary>常用快捷键</summary>

| 按键 | 操作 |
| --- | --- |
| `Shift` 或 `Ctrl + 空格` | 切换中英文 |
| `Ctrl + Shift + F` | 切换简繁 |
| `-` / `=` | 候选翻页 |
| `Tab` | 组词时展开候选板，再按选下一项，`Shift + Tab` 选上一项，空格确认，`Esc` 收起 |
| `Ctrl + Shift + 空格` | 上屏后 10 秒内重新选词 |
| `Shift + 空格` | 开启免切换后，在英文模式下转换已输入的拼音 |
| `Alt + V` | 打开符号、表情和常用语面板 |
| `Alt + W` | 打开剪贴板历史 |
| 右 `Alt` | 短按免提口述，长按说话，松开上屏 |

</details>

## 下载

[Windows x64 在线安装器](https://cnb.cool/NTZ-333/TongjiaIME/-/releases/tag/v1.0.1-beta.2) · 1.0.1 Beta 2，测试包未做 Windows 代码签名。 源码见 [GitHub](https://github.com/3threes/TongjiaIME) 和 [CNB](https://cnb.cool/NTZ-333/TongjiaIME)。

在线安装器从 CNB 下载[词典和语言模型](https://cnb.cool/NTZ-333/TongjiaIME/-/releases/tag/online-data-1.0.1-beta.1-9f9bfed68823)。已发布的 Beta 2 默认勾选语音和长上下文，可在「自定义安装」中取消。

Beta 1 在「更新和反馈」手动检查，下载后运行一次。Beta 2 起打开设置可自动检查。Beta 5 点击「立即更新」后自动下载、校验并启动安装，按 Windows 提示确认。升级保留个人设置和词库。缺少 WebView2 时，安装程序会联网补装。无网络环境请用离线安装包。

本地测试版 Beta 5 在线安装默认只选长上下文。离线语音可在「自定义安装」中勾选，或之后从设置下载。键盘版无需这两个模型即可打字。首次安装默认勾选「设为默认输入法」和「桌面快捷方式」，升级保留原选择。语音输入和剪贴板历史默认关闭。

开发用模型可从 [CNB](https://cnb.cool/NTZ-333/TongjiaIME-Models/-/releases/tag/models-v1) 或 [GitHub](https://github.com/3threes/TongjiaIME-Models/releases/tag/models-v1) 分包下载。模型包不含主词库和运行库，所需资源见[开发指南](DEVELOPMENT.md#模型)。

## 参与贡献

[反馈候选排序](https://github.com/3threes/TongjiaIME/issues/new?template=ranking.yml) · [报告其他问题](https://github.com/3threes/TongjiaIME/issues/new?template=bug.yml) · [功能建议](https://github.com/3threes/TongjiaIME/issues/new?template=feature.yml)

欢迎补充输入样例、改进词库和提交代码。提交前请阅读[贡献指南](CONTRIBUTING.md)和[贡献协议](CLA.md)。请用虚构的例句复现问题，截图先遮住私人信息。

---

[GPL-3.0-only](LICENSE) · [第三方声明](NOTICE.md) · [隐私政策](PRIVACY.md) · [用户协议](TERMS.md)
