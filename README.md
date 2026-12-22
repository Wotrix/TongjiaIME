<div align="center">
  <img src="docs/assets/logo.png" width="80" alt="" />
  <h1>桐家输入法 · Tongjia IME</h1>
  <p>Windows 中文输入法，支持中英混输、上下文联想和离线语音。</p>
  <p><a href="#输入示例">输入示例</a> · <a href="#常用快捷键">快捷键</a> · <a href="#从源码构建">源码构建</a> · <a href="CHANGELOG.md">更新日志</a></p>
</div>

[GitHub](https://github.com/Wotrix/TongjiaIME) · [CNB](https://cnb.cool/NTZ-333/TongjiaIME) · [离线模型](#离线模型)　安装包暂未发布。

<p align="center">
  <img src="docs/assets/demo-typing.gif" width="49%" alt="整句输入与候选词演示" />
  <img src="docs/assets/demo-themes.gif" width="49%" alt="主题切换与符号面板演示" />
</p>

## 输入示例

| 上文 | 输入 | 候选 |
| --- | --- | --- |
| 要下雨了记得带 | `ys` | 雨伞 |
| 出门记得带 | `ys` | 钥匙 |
| — | `zhongguren` | 中国人 |
| — | `zhegwentiyouyigebug` | 这个问题有一个bug |
| 今天下午一起喝咖啡吧 | `Tab` | ，我请客 |

全拼、双拼、小鹤音形、五笔和仓颉共 14 套方案。新应用默认中文，之后记住每个应用上次手动选择的输入语言。

默认离线运行。个人词库和选词记录保存在本机，[个性化重排](docs/architecture/local-learning.md)默认关闭。云端语音和 AI 翻译需自行配置。

<details>
<summary>查看设置、输入板和剪贴板截图</summary>

<table>
  <tr>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/assets/settings-input-dark.png" />
        <img src="docs/assets/settings-input-light.png" alt="键盘输入" />
      </picture>
    </td>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/assets/settings-voice-dark.png" />
        <img src="docs/assets/settings-voice-light.png" alt="语音输入" />
      </picture>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/assets/settings-appearance-dark.png" />
        <img src="docs/assets/settings-appearance-light.png" alt="主题与候选窗" />
      </picture>
    </td>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/assets/settings-stats-dark.png" />
        <img src="docs/assets/settings-stats-light.png" alt="个人词库与输入统计" />
      </picture>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/assets/input-panel-dark.png" />
        <img src="docs/assets/input-panel-light.png" alt="符号与常用语" />
      </picture>
    </td>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/assets/clipboard-panel-dark.png" />
        <img src="docs/assets/clipboard-panel-light.png" alt="剪贴板历史" />
      </picture>
    </td>
  </tr>
</table>

</details>

## 常用快捷键

| 按键 | 操作 |
| --- | --- |
| `Shift` 或 `Ctrl + 空格` | 切换中英文 |
| `Ctrl + Shift + F` | 切换简繁 |
| `-` / `=` | 候选翻页 |
| `Tab` | 预览续词，再按切换，空格确认，`Esc` 取消 |
| `Ctrl + Shift + 空格` | 上屏后 10 秒内重新选词 |
| `Shift + 空格` | 免切换模式下转换已输入的拼音 |
| `Alt + V` | 打开符号、表情和常用语面板 |
| `Alt + W` | 打开剪贴板历史 |
| 右 `Alt` | 短按免提口述，长按说话，松开上屏 |

## 离线模型

[CNB](https://cnb.cool/NTZ-333/TongjiaIME/-/releases/tag/models-v1) · [GitHub](https://github.com/Wotrix/TongjiaIME/releases/tag/models-v1) · [校验值](updates/models.json)

用 Python 3.11+ 在仓库根目录运行。自动测速、换源并校验文件。

```powershell
python scripts/fetch_models.py keyboard   # 键盘重排和简拼，34 MB
python scripts/fetch_models.py full       # 加上长上下文和离线语音，共 319 MB
```

## 从源码构建

在 Windows 10/11 x64 上安装 Rust（MSVC）、Visual Studio C++ 构建工具和 WebView2 后，可在仓库根目录检查源码能否编译。

```powershell
cargo check --workspace --release --locked
```

模型包不含主词库、[万象统计模型](https://github.com/amzxyz/RIME-LMDG/releases/tag/LTS)和运行库。完整依赖与打包步骤见[开发指南](DEVELOPMENT.md)。

<details>
<summary>注册或卸载开发版</summary>

在管理员 PowerShell 中运行以下命令之一。

| 操作 | 命令 |
| --- | --- |
| 构建并注册 | `.\scripts\install_ime.ps1` |
| 卸载并保留个人数据 | `.\scripts\uninstall_ime.ps1` |

</details>

[架构](ARCHITECTURE.md) · [路线图](ROADMAP.md) · [旧版念输入法](https://github.com/Wotrix/TongjiaIME/tree/archive/nianime-v0.2.4) · [反馈](https://github.com/Wotrix/TongjiaIME/issues)

[GPL-3.0-only](LICENSE) · [第三方声明](NOTICE.md) · [隐私政策](PRIVACY.md) · [用户协议](TERMS.md) · [贡献协议](CLA.md)
