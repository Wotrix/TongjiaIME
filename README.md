<div align="center">
  <img src="docs/assets/logo.png" width="88" height="88" alt="桐家输入法 Logo" />
  <h1>桐家输入法 · Tongjia IME</h1>
  <p><strong>Rust 打造的 Windows 11 原生中文与语音输入法</strong></p>
  <p>默认完全离线运行 · 零云端上报与遥测 · 14 套拼音 / 双拼 / 音形 / 形码方案 · 本地神经上下文重排 · 全系统离线语音输入</p>

  <p>
    <a href="LICENSE"><img src="https://img.shields.io/badge/License-GPL--3.0-blue.svg" alt="License: GPL-3.0" /></a>
    <img src="https://img.shields.io/badge/Platform-Windows%2011%20(TSF)-0078D6.svg" alt="Platform: Windows 11" />
    <img src="https://img.shields.io/badge/Language-Rust%20(19%20Crates)-orange.svg" alt="Language: Rust" />
    <img src="https://img.shields.io/badge/Privacy-100%25%20Offline%20First-2EA043.svg" alt="Offline First" />
  </p>

  <p>
    <a href="#界面与动效预览">界面预览</a> ·
    <a href="#核心特性">核心特性</a> ·
    <a href="#快捷键速查">快捷键速查</a> ·
    <a href="#快速安装与卸载">快速安装</a> ·
    <a href="#从源码构建与测试">构建与测试</a> ·
    <a href="#项目架构">项目架构</a> ·
    <a href="#开源协议版权与贡献">协议与贡献</a>
  </p>
</div>

---

## 界面与动效预览

### 动态演示

<table>
  <tr>
    <td align="center" width="50%">
      <img src="docs/assets/demo-typing.gif" alt="整句输入与候选演示" /><br />
      <sub><b>整句输入 · 毫秒响应</b></sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/assets/demo-themes.gif" alt="五色主题与符号面板演示" /><br />
      <sub><b>五色主题 · 浅深切换与符号面板</b></sub>
    </td>
  </tr>
</table>

### 桌面界面一览

> 以下界面截图已适配 GitHub **浅色 / 深色模式**自动切换。

<table>
  <tr>
    <td align="center" width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/assets/settings-input-dark.png" />
        <img src="docs/assets/settings-input-light.png" alt="键盘输入与 14 套方案设置" />
      </picture><br />
      <sub><b>键盘输入</b> · 14 套拼音 / 双拼 / 音形 / 形码与智能纠错</sub>
    </td>
    <td align="center" width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/assets/settings-voice-dark.png" />
        <img src="docs/assets/settings-voice-light.png" alt="离线语音输入设置" />
      </picture><br />
      <sub><b>语音输入</b> · X-ASR 离线识别、麦克风测试与跨输入法口述</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/assets/settings-appearance-dark.png" />
        <img src="docs/assets/settings-appearance-light.png" alt="外观与候选窗实时预览" />
      </picture><br />
      <sub><b>外观主题</b> · 五色主题、横竖排与候选窗实时预览</sub>
    </td>
    <td align="center" width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/assets/settings-stats-dark.png" />
        <img src="docs/assets/settings-stats-light.png" alt="个人中心与本地打字统计" />
      </picture><br />
      <sub><b>个人中心</b> · 本地打字统计、输入节律与个人词库管理</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/assets/input-panel-dark.png" />
        <img src="docs/assets/input-panel-light.png" alt="Emoji 与符号输入板" />
      </picture><br />
      <sub><b>输入板（Alt + V）</b> · Unicode 17.0 全量 Emoji / 颜文字 / 符号 / 常用语</sub>
    </td>
    <td align="center" width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/assets/clipboard-panel-dark.png" />
        <img src="docs/assets/clipboard-panel-light.png" alt="隐私剪贴板历史窗口" />
      </picture><br />
      <sub><b>隐私剪贴板（Alt + W）</b> · 分类检索、置顶与密码管理器自动跳过</sub>
    </td>
  </tr>
</table>

---

## 核心特性

### 1. 智能整句解码与本地神经重排

- **候选筛选** 普通输入和免切换转换都会复核低可信的拼接。例如「今天下午去」后输入 `caangku` 可选「仓库」，「这个问题」后输入 `bingbueng` 可选「并不能」。偶尔选过的生僻同音词保留在候选里。重新加载常用语不会给已有个人记忆增加使用次数。完整术语优先保留边界，例如 `tijiaolepr` 可选「提交了PR」。混输长句支持先选「这个问题」，再处理后面的拼音。
- **零拷贝内存映射**：主词典（`tongjia.tjdict`）与统计语言模型（`wanxiang-lts-zh-hans.gram`）通过 `mmap` 加载，启动迅速、常驻内存克制；形码表和本地语音模型按需加载。神经重排主会话空闲约两分钟后自动释放，再次开始输入拼音时后台预热。
- **上下文同音消歧**：内置离线字符级 Transformer 神经重排模型（`data/neural/lm_step_v2.ort`，ONNX Runtime 推理），结合前文语境动态切换同音词首选（例如「大胆预言」与「编程语言」）。
- **整词与邻键纠错**：兼顾按键距离、词频与语言模型，自动找回邻键误按与漏字短语，也能结合前后拼音补回长句里漏打的一个字母，支持 7–14 字超长专名直出、最高 12 字简拼、中英混输（如 `zipwenjian` → `ZIP文件`、`shejiUI` → `设计UI`）及显式撇号分音。
- **中英连打**　输入 `zhegwentiyouyigebug` 可选「这个问题有一个bug」。支持 `getUserInfo`、`打开DevTools`、`训练LLM`、`上传CSV` 等写法。单打 `bug` 时保留「不过」和英文候选，回车可直接输入原串。
- **拼音和英文缩写**　输入 `bugaime` 时优先提供「不该么」「不改么」。需要英文缩写时，可直接输入大写字母，或在缩写前输入英文单引号，如 `shurufa'IME`。
- **单字排序**优先显示完整音节的常用字。输入 `du` 时，「嘟」「笃」「渎」排在补全字「多」「对」「段」之前。独立输入「常」后再打 `shi`，候选会参考「常识」的词频。
- 开启「智能调频」后，从第 9 位及以后选过的常用单字，在同类应用中无前文重复输入同一读音时可临时补到第 5 位，保留 30 分钟。
- **简拼补词**会参考中文上文。「要下雨了记得带」后输入 `ys` 可选「雨伞」，「出门记得带」后可选「钥匙」。启用神经重排且安装 `data/neural/initials` 时，小模型可为两三个字母的简拼补一个候选。上文明确且分差足够大时，匹配词可以排第一。输入 `sj` 时，「开会的」后可选「时间」，「监听鼠标的点击」后可选「事件」。延迟转换也会参考当前行的中文上文，保留 `PR`、`git status` 和网址。
- **连续选词**使用已经显示的候选。后台语言模型只比较首屏之后的近分相邻词，移动高亮或翻页会中止本轮后台调整。
- **快捷入口**与文字分开排序。输入 `sj` 时，空格提交首选文字，数字键 `2` 可以打开时间菜单。手动置顶和自定义短语可能改变入口位置。
- **上下文选字**会结合最近输入的文字和本地词组搭配。同样输入 `li`，「行李放在车」后首选「里」，「距离超市」后首选「离」。
- **个人词库学习**支持手动置顶、屏蔽和短时间内退格撤销。同一输入框里连选「小米」「手机」一次，再打全拼、简拼或混拼就能找到「小米手机」。切换输入框会中断合词。「今天」接「开会」这类组合要重复输入才会记住。

### 2. 14 套输入方案全家桶
全部方案共享统一解码与排序底座，设置中心一键切换、即时热生效：
- **全拼**（默认）
- **6 套双拼**：小鹤双拼、自然码、微软双拼、首道双拼、智能 ABC、拼音加加
- **音形**：小鹤音形
- **6 套形码**（支持形码拼音混输、z 键反查与满码唯一自动上屏）：五笔 86、五笔 98、新世纪五笔 06、仓颉三代、仓颉五代、仓颉六代
- **辅助能力**：11 项独立模糊音、OpenCC 词组级简繁一键切换（`Ctrl + Shift + F`）。

### 3. 全系统离线语音输入与翻译
- **开箱即用离线识别**：内置单一本地语音模型 **X-ASR**（中英混排带标点与轻量中文数字 ITN）及 **Silero VAD** 语音端点检测，支持 ORT 只读内存映射加速；松键后的收音独立于转写队列。使用桐家时，原输入框失焦后才返回的转写保留在语音历史中，避免误写到新输入框。
- **顺手触发与跨输入法支持**：默认按右 `Alt` 触发（智能模式短按免提口述、长按松手上屏），支持常驻/晃鼠悬浮语音条手势（左滑取消、右滑锁定），开启跨输入法选项后也可在其他输入法中使用。
- **可选云端与 AI 增强**：支持自行配置兼容 OpenAI 协议的云端语音 API（断网回落本地）与 LLM 接口，按需开启 AI 语音润色、选区语音改写、语音翻译与划词翻译；API 密钥经 Windows DPAPI 绑定当前本机用户加密保存。

### 4. 效率工具与隐私剪贴板
- **U 模式拆字**：输入 `u` + 部件拼音即可查打难读生僻字与叠字（收录 3.7 万+ 扩展拆字条目）。
- **V 模式工具箱**：按 `v` 后直接输入算式，或用方向键和空格选择计算、剪贴板、常用语、简繁切换、符号面板与设置中心。
- **离线快捷辅助**：支持 `fy` 前缀中英离线互译、`rq` / `sj` / `xq` 日期时间直出、自定义短语动态变量宏（`$date` / `$time` / `$datetime` / `$weekday`），以及可选英文候选中文释义（ECDICT）和 6 大按需挂载专业分类词库。
- **全量符号与隐私剪贴板**：内置 Unicode 17.0 全量 Emoji、颜文字与符号面板；剪贴板支持文本/图片历史、置顶、检索，并自动跳过带有 Windows 隐私标记（如密码管理器）的敏感内容。

### 5. Windows 11 原生与游戏深度适配
- **免切换延迟转换** 开启后，先直接输入拼音和英文，再按 `Shift + 空格` 转换。再按一次切换候选，`Esc` 还原。也可选右 Alt。`Caps Lock` 只切换大小写。
- **离线翻译** 开启后，输入 `fyiloveyou` 可以选「我爱你」或「I love you」。免切换模式也支持 `fy I love you`。
- **TSF 原生框架**隔离各进程的输入会话，多窗口切换互不干扰。
- **成对标点**开启后，中文标点模式下按左符号会补全 `（）`、`《》`、`【】`。紧接着按一次对应的右符号，光标仍留在中间。再按一次，或填入内容后按右符号，就会跳出。候选栏和符号面板也支持整对插入。键盘或候选栏插入空对后，立即按 `Backspace` 可删除整对。
- **应用中英记忆**按程序文件名保存。新应用默认中文，包括编辑器和终端。同一程序的多个窗口共用最近一次手动选择。已有英文记忆的应用里，按一次 `Shift` 或 `Ctrl+Space` 切回中文即可更新。游戏防误触和系统临时切换不会改写记忆。
- **设置 → 键盘输入 → 应用中英记忆** 位于页面底部，默认开启。关闭后所有应用共用一个中英文状态，重新开启可恢复原有应用偏好。
- **全屏游戏优化**：支持宿主自绘候选列表（游戏内聊天框）与全屏游戏防误触保护（单按 `Shift` 不误切中文）。

---

## 快捷键速查

| 快捷键 | 功能 |
| :--- | :--- |
| `Shift` / `Ctrl + Space` | 中英文切换 |
| `Ctrl + Shift + F` | 简繁一键切换 |
| `Ctrl + Shift + Space` | 上屏后 10 秒内重选，用数字键或鼠标选词，`Esc` 保留原文 |
| `-` / `=`（可自定义） | 候选词翻页 |
| `↓` / `↑` | 展开多行候选词板 / 顶行收起 |
| `Tab` | 组词时或上屏后 10 秒内预览续词。再按一次换选，空格或数字确认，`Esc` 返回 |
| `Shift + Tab` | 组词时打开符号面板，Tab / Shift + Tab 切换分类 |
| `Alt + V` | 打开输入板（常用语 / 符号 / Emoji / 颜文字） |
| `Alt + W` | 打开隐私剪贴板历史窗口 |
| `右 Alt` | 语音输入（短按免提口述 / 长按松手上屏） |
| `右 Alt + Space` | 语音翻译 |
| `右 Alt + Enter` | 划词翻译 |
| `右 Alt + V` | 重贴上一次语音转写结果 |
| `v` + 数字 / 方向键 + 空格 | 直接计算 / 选择快捷工具 |
| `u` + 部件拼音 | U 模式拆字输入生僻字 |

免切换模式下，连续输入 `jintianxiawuyiqihekafeiba` 后按 `Tab`，可预览「今天下午一起喝咖啡吧」并选择「，我请客」。在代码编辑器里，直打拼音和上屏后的 `Tab` 留给编辑器。

---

## 本地个性化重排

在设置的「键盘输入」页打开「本地个性化重排」即可启用，默认关闭。桐家只记录通过隐私检查的首屏选词数值特征，优先保留原拼、手动置顶和已学词。开启后照常打字，无需安装 Python。没有 NNLM 时也可以使用。

累计 500 条有效记录后，当前 Windows 会话连续闲置 3 分钟才会尝试训练。模型需要通过历史回放和至少 100 条后续记录的验证，才会从下一次组词起生效。关闭可暂停采样并停用个人模型。「清空模型和记录」会删除该功能的本机数据，保留词库、置顶词和原有的智能调频设置。详情见[学习与验收说明](docs/architecture/local-learning.md)。

## 快速安装与卸载

> 环境要求：**Windows 10 / 11（64 位）**，请使用 **以管理员身份运行** 的 PowerShell 执行安装或卸载脚本。

### Windows x64 测试安装包

**当前仅发布源码和更新配置。** 下表为本地测试包的实测大小，线上暂无可下载版本。设置页「更新和反馈」中的「检查更新」由用户手动触发。GitHub 接口不可用时会尝试同仓库的[原始清单](https://raw.githubusercontent.com/Wotrix/TongjiaIME/main/updates/windows-x64.json)。参见[开发指南](DEVELOPMENT.md)和[路线图](ROADMAP.md)。

原念输入法 C++ 版保存在 [archive/nianime-v0.2.4](https://github.com/Wotrix/TongjiaIME/tree/archive/nianime-v0.2.4) 分支。桐家使用独立的 Windows TSF 注册与数据目录。

| 版本 | 1.0.1-beta.1 测试包大小 | 包含功能 |
| --- | ---: | --- |
| 键盘版 | 408 MB | 全量词库、统计语言模型、首屏神经重排、纠错、简拼、形码和基础联想 |
| 完整版 | 689 MB | 键盘版全部功能，另含离线语音识别和增强翻页排序、续词的 tons 模型 |

键盘版文件名带有 `Keyboard`。两个版本均可离线安装。已安装键盘版时，运行完整版安装包即可补齐功能。安装器会保留上一构建以便恢复，因此升级后可能占用两个版本的磁盘空间。

`1.0.1-beta.1` 需要简体中文语言和 WebView2 运行时。先核对安装包的 SHA-256，再运行安装程序。新版安装包支持手动升级，按构建号并排保存版本，启动检查失败时尝试恢复上一版。卸载使用 Windows 的「已安装的应用」，保留个人数据。当前测试包尚未签名。

已有开发版注册时，请继续使用开发目录。安装包会拒绝接管其他路径的注册。开发版和安装包请分别使用各自的卸载方式。

### 开发目录安装（构建、打包并注册 TSF）

首次从源码打包前执行 `.\scripts\fetch_lightgbm.ps1`，或在 `data/reranker/` 预置已校验的原生库及其许可证。已打包的版本无需执行此步骤。

```powershell
# 完整编译并安装（首次安装推荐）
.\scripts\install_ime.ps1

# 如 dist/ 已是最新构建产物，可跳过编译直接注册并启动
.\scripts\install_ime.ps1 -SkipBuild
```

安装脚本会自动完成：
1. 打包自包含发行目录 `dist/`（二进制、词库、语言模型、X-ASR 语音模型及开源协议文档）；
2. 授予 `ALL APPLICATION PACKAGES` 读取执行权限（确保 Win11 记事本、Edge 等沙箱应用正常加载）；
3. 注册独立 CLSID 的 Windows TSF 组件并加入中文输入法列表（`Win + Space` 立即可选）；
4. 启动后台常驻服务 `tj-win-svc.exe` 并配置当前用户开机自启。

### 开发目录卸载

```powershell
.\scripts\uninstall_ime.ps1
```

卸载后个人数据目录 `%APPDATA%\Tongjia\` 和 `%LOCALAPPDATA%\Tongjia\reranker\` 默认保留，如需彻底清除可手动删除。

---

## 从源码构建与测试

Windows x64 打包或运行原生重排集成测试前，执行 `./scripts/fetch_lightgbm.ps1` 一次。该脚本从固定版本的官方分发包校验并提取 DLL 和许可文件。离线构建可预置相同文件到 `data/reranker/`。服务运行时不会下载模型或依赖。

### 前置依赖
- Rust Stable 工具链（MSVC 目标 `x86_64-pc-windows-msvc`）与 Visual Studio C++ 构建工具
- Microsoft Edge WebView2 Runtime（Windows 11 默认内置）
- 本地个性化重排需要 Microsoft Visual C++ x64 运行库（含 `VCOMP140.DLL`）。缺少依赖时保留现有输入排序。

### 构建和隔离测试安装包

准备 Python 3.11 及以上、Inno Setup 6（本地验证使用 6.7.4）、本地模型和 Cargo 依赖缓存后，在仓库根目录执行 `.\scripts\build_beta.ps1` 构建完整版，执行 `.\scripts\build_beta.ps1 -Edition keyboard` 构建键盘版。加 `-Hosts` 可复测 Edge、Word、EDIT 和 RichEdit 的文字插入，需要桌面版 Word 和 Python x64 的 pywin32。

输出位于 `target/installer/` 下独立目录。脚本会验证排序、性能、安装内容和版本切换，仅在临时目录安装与卸载，不写入系统输入法注册。应用测试使用内存会话的上屏结果，真实键盘与 TSF 交互仍需在干净系统中验证。

### 常用开发命令

> 提示：Release 配置开启了 ThinLTO，建议在本地编译时附加 `-j 1` 控制峰值内存。

```powershell
# 1. 编译核心服务、TSF 前端、设置中心、FFI 与评测工具
cargo build --release -j 1 -p tj-win-tsf -p tj-win-svc -p tj-settings -p tj-ffi -p tj-win-ui -p tj-eval

# 2. 可先运行 .\scripts\package_dist.ps1 -CheckOnly 验证模型、二进制和输入质量，检查不会改动 dist/
#    缺少本地语音模型时，先运行 .\scripts\fetch_asr_model.ps1
#    打包自包含发行目录到 dist/
.\scripts\package_dist.ps1

# 3. 运行工作区测试（独立进程与内存词库，不污染本机用户数据）
cargo test --release --locked -j 1 --workspace

# 4. 运行离线准确率与打字回归评测
.\target\release\tj-eval.exe --compare-baseline .\data\eval_baseline.json
.\target\release\tj-eval.exe --eval-context
.\target\release\tj-eval.exe --gate-typing

# 5. 修改 data/dicts/ 词表后重新编译主词典
cargo run --release -j 1 -p tj-dict-compiler

# 6. 可选：为已安装的 X-ASR 模型预生成只读 ORT 映射文件（加快冷启动）
cargo run --release --locked -p tj-asr --example prepare_mapped -- data
```

---

## 项目架构

核心引擎采用**一核多端**分层设计，`tj-core` 至 `tj-ffi` 保持零 Windows 强依赖，为跨平台扩展提供统一 C ABI；详细解码与排序流水线见 [`ARCHITECTURE.md`](ARCHITECTURE.md)。

| 分层 | Crate（共 19 个） | 职责 |
| :--- | :--- | :--- |
| **核心引擎** | `tj-core` | 基础数据结构、14 套方案配置、音节切分、双拼/形码与符号表 |
| | `tj-dict` / `tj-dict-compiler` | `tongjia.tjdict` 二进制词典零拷贝视图与词表净化编译工具 |
| | `tj-lm` | 内存映射统计语言模型与 ONNX Runtime 离线神经重排推理 |
| | `tj-reranker` | 本地特征快照、LightGBM 训练与回放、门禁和模型恢复 |
| | `tj-lattice` / `tj-decoder` / `tj-ranker` | 音节网格构建、整句搜索、多路候选融合打分与剪枝 |
| | `tj-filter` / `tj-userdb` / `tj-session` | 首屏编排、纠错、简繁转换、个人学习词库与完整会话状态机 |
| **离线语音** | `tj-asr` | 跨平台离线语音内核（X-ASR、Silero VAD、Kaldi fbank、轻量 ITN、WAV 工具） |
| **跨平台与评测** | `tj-ffi` / `tj-eval` | C ABI 动态/静态库导出；9 维度离线准确率与性能回归评测 |
| **Windows 桌面层** | `tj-ipc` | Windows Named Pipe 进程间通信协议 |
| | `tj-win-tsf` | Windows TSF 原生输入法 COM DLL（`tj_win_tsf.dll`） |
| | `tj-win-svc` | 常驻后台解码、语音控制、候选窗、符号/剪贴板与系统托盘服务 |
| | `tj-settings` / `tj-win-ui` | WebView2 现代设置中心与独立辅助界面组件 |

---

## 本地数据与隐私

桐家输入法默认**完全离线运行**，不含任何埋点、广告 SDK 或静默遥测。偏好与个人词库位于 `%APPDATA%\Tongjia\`，个性化重排另使用 `%LOCALAPPDATA%\Tongjia\reranker\`。

| 文件 | 说明 |
| :--- | :--- |
| `prefs.ini` | 持久化偏好设置（输入方案、外观、模糊音、快捷键与语音开关） |
| `userdb.json` | 个人词频学习、置顶词、屏蔽词与自造词记忆 |
| `custom_phrases.tsv` / `snippets.txt` | 自定义短语（支持动态变量宏）与常用语列表 |
| `voice_vocab.txt` / `voice_history.jsonl` | 语音术语词典与本机语音转写历史 |
| `voice_api_key.bin` / `voice_llm_api_key.bin` | 可选第三方 API 密钥密文（Windows DPAPI 本机用户加密） |

完整隐私保护说明请参阅 [`PRIVACY.md`](PRIVACY.md)。

---

## 开源协议、版权与贡献

- **开源许可证**：本项目依据 **GNU General Public License v3.0（GPL-3.0-only）** 开源发布，详见 [`LICENSE`](LICENSE)。
- **第三方组件与数据署名**：包含 Sherpa-ONNX / X-ASR、Silero VAD、ONNX Runtime、**Unicode Emoji 17.0 & CLDR（Unicode License v3）**、万象语言模型、五笔/仓颉/小鹤码表、雾凇 `radical_pinyin`、CyIME 分类词库、OpenCC、ECDICT 及神经重排训练语料完整版权声明，详见 [`NOTICE.md`](NOTICE.md) 与 [`data/wubi/NOTICE.md`](data/wubi/NOTICE.md)。
- **用户协议与隐私政策**：详见 [`TERMS.md`](TERMS.md) 与 [`PRIVACY.md`](PRIVACY.md)。
- **参与贡献（CLA）**：欢迎提交 Issue 与 Pull Request；提交代码、词库或文档贡献前，请先阅读并同意 [`CLA.md`](CLA.md)。
- [拼音排序回归](ARCHITECTURE.md#拼音排序回归)涵盖全拼、四类错拼和上下文选词。
- **详细更新日志**：完整版本迭代与评测记录见 [`CHANGELOG.md`](CHANGELOG.md)。
- **反馈与联系**：`wotrix@foxmail.com`
