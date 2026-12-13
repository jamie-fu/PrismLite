<div align="center">
  <img src="docs/screenshots/logo.png" alt="PrismLite Logo" width="96" height="96" />
  <h1>棱光 PrismLite</h1>
  <p><strong>把 6 个高频桌面效率工具装进 1 MB 单文件里 · 闲时仅占 2–5 MB 内存</strong></p>
  <p>纯 Windows 原生 Rust（Win32 + Direct2D + WinRT）· 零 Electron · 零 WebView2 · 零 FFmpeg</p>

  <p>
    <img src="https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20x64-0078D6?style=flat-square&logo=windows" alt="Windows 10/11 x64" />
    <img src="https://img.shields.io/badge/Built%20with-Rust-DEA584?style=flat-square&logo=rust" alt="Rust" />
    <img src="https://img.shields.io/badge/Single%20EXE-~1%20MB-2563EB?style=flat-square" alt="~1 MB Single EXE" />
    <img src="https://img.shields.io/badge/Idle%20RAM-2--5%20MB-07C160?style=flat-square" alt="2-5 MB Idle RAM" />
    <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-F59E0B?style=flat-square" alt="MIT License" /></a>
  </p>

  <p>
    <a href="https://github.com/jamie-fu/PrismLite/releases">📥 下载单文件便携版</a> ·
    <a href="#动态演示与界面预览">🎬 动态演示</a> ·
    <a href="#默认快捷键">⌨️ 快捷键</a> ·
    <a href="#致谢与灵感来源">🙏 致谢原作者</a>
  </p>

  <br />
  <img src="docs/screenshots/demo.gif" alt="PrismLite 动态演示" width="840" />
</div>

---

## 为什么做 PrismLite？

日常在 Windows 上办公或写代码，你一定遇到过这些小烦恼：

- **不想登微信，就没了顺手的截图工具？** → 按 `F1` 直接拥有微信风格选框、十字准星、全套矢量标注、橡皮擦、置顶贴图与滚动长截图。
- **想录一段 10 秒操作发给同事，却要装几十 MB 录屏软件？** → 按 `F2` 框选即录，原生 Media Foundation H.264 硬件编码输出 MP4，或直接导出 GIF。
- **连续 `Ctrl+C` 复制了几段内容，前面那条就被覆盖丢了？** → 不改肌肉记忆，按住 `Ctrl` 连按 `V` 原地切换最近 5 条；按 `Ctrl+Shift+V` 上下键挑选或按 `P` 一键贴屏。
- **碰到英文报错截图、外文文档或和海外同事聊天发怵？** → `Alt+C` 离线识别文字与二维码并原位覆盖译文；`Alt+T` 在任意输入框里打中文直接原位变英文。
- **找个文件或临时算个数字要翻半天文件夹？** → `Alt+Space` 呼出极速秒搜框，支持拼音首字母、模糊匹配、分类过滤与 `=算式` 实时计算。
- **一写代码就盯屏几小时，眼睛干涩酸胀？** → 硬件级 `SetDeviceGammaRamp` 防蓝光色温 + 日落式渐暖无打扰 20-20-20 远眺提醒。

**不需要为了这 6 件小事在后台养 6 个常驻进程、吃掉几百 MB 内存。**
**棱光 PrismLite** 用纯 Rust + Windows 原生 API 从零打造：平时仅常驻一个系统托盘图标与轻量消息循环（工作集约 **2–5 MB**），所有面板与遮罩均**按需创建、关闭即 `DestroyWindow` 彻底释放图形内存**。

---

## 核心特性一览

| 维度 | PrismLite 实现方式 | 实际收益 |
|---|---|---|
| **打包体积** | 纯原生 Rust，开启 `opt-level = "z"` + `lto = "fat"` + `strip` | **单文件 `PrismLite.exe` 约 1 MB**，拷进 U 盘双击即用 |
| **内存占用** | 无 Electron / WebView2 / Tauri / egui，关闭窗口即销毁 Direct2D 资源 | 闲时常驻约 **2–5 MB**，开机自启零负担 |
| **截图与贴图** | 微信风选框与十字准星、窗口自动吸附、11×7 放大镜按 `C` 取色、方向键/`WASD` 1px 像素级微调、全套标注（矩形/椭圆/箭头/画笔/马赛克/文字 `B`/`I`/字号/序号/橡皮擦）、长截图 | 响应快、工具栏显隐/尺寸/对齐/风格全可自定义；贴图支持滚轮缩放与右键复制/另存/OCR |
| **零 FFmpeg 录屏** | Windows 原生 Media Foundation H.264（优先 GPU 硬编，自动软编兜底）+ 轻量 GIF | 无需外挂 FFmpeg，支持系统音频采集与点击波纹 |
| **最近 5 条剪贴板** | 沿用 `Ctrl+C`/`Ctrl+V`，支持原地换条、FNV-1a 去重、置顶保护、**自动跳过密码管理器与 API 密钥**、图片缩略图与点击预览 | 隐私安全且防丢失，彻底告别反复切窗口复制 |
| **离线 OCR / 翻译** | 系统原生 `Windows.Media.Ocr` + 纯 Rust 多策略二维码解码 + 按行取背景色原位译文覆盖 | 零额外模型体积，不铺整块纯色遮挡原图版式 |
| **极速搜索** | 常用目录 + 全盘 NTFS MFT/USN 索引，支持拼音首字母、模糊匹配与 `=` 计算器 | `Alt+Space` 随呼随搜，支持 `Tab` / `←→` 快速切分类 |
| **屏幕护眼** | `SetDeviceGammaRamp` 硬件 LUT 调色温（2700K–6500K）+ 日落式渐暖预告卡 + 远眺遮罩 + **修图软件/全屏游戏自动恢复原色** | 0 额外常驻内存，修图与游戏不偏色、不突然弹窗打断思路 |

---

## 动态演示与界面预览

### 1. 外观主题 & 所见即所得截图工具栏自定义
支持浅色 / 深色 / 跟随系统 / 暖光护眼四套主题，左侧导航支持 `↑`/`↓` 切换，各页选项卡统一支持 `←`/`→` 切换；截图工具栏每个按钮均可一键开关显隐，即时生效。

![外观主题与截图工具栏自定义](docs/screenshots/ui-appearance.png)

### 2. 历史记录（迷你缩略图 + 点击预览 + 右键另存 / OCR）
图片历史自动生成轻量缩略图，点击任意截图或文本行即可弹出无边框置顶预览窗（滚轮缩放、右键一键另存 PNG 或补做 OCR 译文）。

![历史记录与缩略图预览](docs/screenshots/ui-history.png)

### 3. 硬件级屏幕护眼 & 日落式无打扰提醒
支持实时拖动硬件 Gamma LUT 色温滑块、夜间定时计划，以及休息前悄悄把屏幕调暖的日落式护眼体验。

![屏幕护眼助手](docs/screenshots/ui-eyecare.png)

### 4. `Alt+Space` 极速秒搜与内置算式计算器
支持文件秒搜、拼音首字母、后缀过滤（如 `ext:rs`）、`Tab`/`←→` 切换分类，输入 `=算式` 即可直接计算并回车复制结果。

![极速秒搜与计算器](docs/screenshots/ui-spotlight.png)

---

## 默认快捷键

| 功能 | 默认快捷键 | 常用操作 |
|---|---|---|
| **区域截图** | `F1` | 框选后支持标注/贴图/长截图/OCR；`↑↓←→`/`WASD` 1px 微调选区（`Shift`/`Ctrl` 调边缘），未框选时按 `C` 取色 |
| **屏幕录制** | `F2` | 框选录制区域（`Enter` 全屏），输出 MP4 / GIF |
| **5 条剪贴板面板** | `Ctrl+Shift+V` | `↑/↓` 选择，`Enter`/`1–5` 粘贴，`P` 一键贴屏；或按住 `Ctrl` 连按 `V` 原地换条 |
| **OCR / 快捷翻译** | `Alt+C` | 识别图片文字/二维码或翻译剪贴板内容 |
| **任意框打字即译** | `Alt+T` | 在聊天框/编辑器内直接将输入译为目标语言（也支持三连空格触发） |
| **极速找文件** | `Alt+Space` | `Enter` 打开，`Ctrl+Enter` 打开目录，`Ctrl+C` 复制路径，`Tab` 切分类 |

> 以上所有热键均可在「快捷键」页面点击按键框直接录制修改，自动检测冲突；并支持在程序目录放置 `config.json` 开启便携模式。

---

## 快速使用

### 方式一：直接下载便携版（推荐）
1. 前往 [Releases 页面](https://github.com/jamie-fu/PrismLite/releases) 下载最新的 `PrismLite.exe` 或 `PrismLite-v0.2.0-win64-portable.zip`。
2. 无需安装、不依赖运行库，**双击 `PrismLite.exe` 即可运行**。
3. 关闭主窗口后程序自动收缩至系统托盘（内存回落至约 2–5 MB）。

> **关于 Windows SmartScreen 安全提示说明**
> - 本项目为纯个人开源软件，尚未购买商业代码签名证书，且包含全局热键、剪贴板监听与屏幕截图功能；首次运行从网络下载的 `.exe` 时，Windows 可能会弹出 SmartScreen 蓝色提示「Windows 已保护你的电脑」。
> - 点击弹窗中的 **「更多信息」→「仍要运行」** 即可正常使用（或右键文件 → 属性 → 勾选「解除锁定」）。
> - 所有 Release 产物均由本仓库 [GitHub Actions](.github/workflows/release.yml) 透明编译生成并附带 `SHA256SUMS.txt` 校验值；如对二进制存疑，欢迎随时使用下方命令自行从源码编译。

### 方式二：从源码编译
环境要求：Windows 10 1809+ / Windows 11 x64，已安装 Rust (`stable`) 工具链。

```powershell
git clone https://github.com/jamie-fu/PrismLite.git
cd PrismLite
cargo build --release
```

编译产物位于 `target\release\snowair-lite.exe`（可重命名为 `PrismLite.exe`）。`build.rs` 会在编译期自动生成透明折纸棱镜多尺寸 `.ico` 图标与 PerMonitorV2 DPI 清单并嵌入可执行文件。

---

## 致谢与灵感来源

本项目在功能规划、截图/贴图/录屏/OCR 译文一体化交互思路上深受开源项目 **[SnowAir（轻雪）](https://github.com/CM-idea/SnowAir)**（作者：**[CM-idea](https://github.com/CM-idea)**）的启发与鼓舞，特此向原作者及轻雪社区致以诚挚感谢！

**PrismLite（棱光）** 是受其启发后，围绕「极低常驻内存、纯 Rust 原生 Win32、单文件 ~1 MB 瘦身」目标从零重写的独立实现，并在此基础上新增了「最近 5 条不丢失剪贴板」「硬件级防蓝光与 20-20-20 护眼助手」「仿 Listary 极速找文件」等模块。如果你喜欢更丰富的扩展与社区生态，也非常推荐体验原版 [CM-idea/SnowAir](https://github.com/CM-idea/SnowAir)。

---

## 开源协议

本项目基于 [MIT License](LICENSE) 开源，欢迎 Star、提 Issue 或提交 PR。
