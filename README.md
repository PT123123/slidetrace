# slidetrace

> **以「讲话时间」为主轴**的演讲创作与演练工作台。
> 不是「带录音的 PPT」，而是把讲稿、视觉元素、手写、音频绑定到**同一条时间轴**上，
> 形成双向联动：我说到哪里 → 内容出现到哪里；我点击某个东西 → 听到当时说的话。

Rust 2021 + Slint 1.18 的 Windows 桌面应用。产品规格见 [`docs/SPEC-v1.md`](docs/SPEC-v1.md)。

---

## 1. 构建与运行

环境：`rustc 1.98` / `cargo 1.98`，`x86_64-pc-windows-msvc`，**纯 Rust 可构建**
（无 cmake / C++ / 外部二进制依赖）。

```bash
cargo build                     # 编译（默认特性）
cargo test                      # 97 个单元测试
cargo run                       # 启动窗口（首次会自动创建演示项目）
cargo run -- --reset            # 清空项目目录并重建演示项目
cargo run -- --help             # 命令行参数 + 快捷键帮助
```

### 用 `just` 构建与运行

仓库自带 [`justfile`](justfile)（[just](https://github.com/casey/just) 1.58 实测通过）：

```bash
just build            # 只构建：等价于 cargo build
just run              # 只运行「已构建」的产物，不触发构建
just run --selftest   # 参数透传给应用（写成 just run -- --selftest 也可以）
just run-release      # 运行 release 产物（先执行 just build-release）
just deploy-workshop  # bump patch + release 构建 + 部署到 C:\workshop\slidetrace-<版本>
just test / just check / just clean
```

`just deploy-workshop` 三步走：**先**把 `Cargo.toml` 的 patch 版本号 +1 并写回（
`tools/deploy_workshop.py --bump-only`）→ `cargo build --release` → 拷进
`C:\workshop\slidetrace-<版本>\`。

> bump 必须排在 `cargo build` **之前**：版本号是编译期常量，反过来做会得到
> 「目录叫 0.1.1、里面的 exe 还带着 0.1.0 的号」。
> 另外 release 是 `windows_subsystem = "windows"`（无 stdout），所以这里没法像
> aura 那样让 exe 自报版本来核对，改用「exe 比 Cargo.toml 新」证明这次真的重建过。
> 用户数据仍在 `%APPDATA%\slidetrace\`，替换构建不动数据。

> `just run` **不做任何构建**：它直接执行 `target/debug/slidetrace.exe`。
> 产物不存在时会立即报错并提示先执行 `just build`（退出码 1），而不是悄悄替你构建。

### 开发/自动化用的额外参数

| 参数 | 作用 |
| --- | --- |
| `--root <目录>` | 覆盖项目根目录（默认 `%APPDATA%\slidetrace`），便于隔离测试 |
| `--project <slug>` | 启动时打开指定项目 |
| `--reset` | 清空项目根目录后重建演示项目 |
| `--screenshot <文件.png>` | 渲染完成后用 `Window::take_snapshot()` 存 PNG 并退出 |
| `--screenshot-mode <模式>` | 截图时的模式：`create\|rehearse\|review\|present` |
| `--screenshot-delay <毫秒>` | 截图前等待时间（默认 1500，等待首帧与定时器刷新） |
| `--screenshot-crop x,y,w,h` | 只导出该矩形区域，方便核对某个面板 |
| `--screenshot-setup k=v,…` | 截图前的初始状态，可组合：`at=<秒>` 定位播放头 · `tick=<下标>` 选中事件刻度 · `inspector=1` 展开检查器 · `select=<元素id>` 选中元素 · `autoscroll=1` 开自动滚动 · `font=0\|1\|2` 字号 · `level=0\|1\|2` 讲稿档位 · `teleprompter=1` 开提词器 · `settings=1` 打开设置对话框 |
| `--selftest` | **端到端自检**：用真实状态机跑一遍核心闭环并逐条断言（111 项） |

> `--selftest` 假设根目录里只有演示项目（它会断言"自带 1 次演练"并真的录一次），
> 所以请配 `--reset` 或用一个全新的 `--root`（见 §8）。
>
> 说明：`release` 构建带 `windows_subsystem = "windows"`，不会弹控制台，
> 因此上面这些参数的输出只在 `debug`（`cargo run`）构建里可见。

---

## 2. 首次启动会发生什么

如果项目根目录下没有任何项目，程序会自动创建一个**演示项目**：

```
示例演讲：以讲话时间为主轴
├── 3 页，每页 2-3 个文字/图片元素（图片是程序生成的占位 PNG）
│   元素带不同的出现动效：淡入 / 上移 / 放大 / 硬切（见 §4.1）
├── 5 段讲稿，每段都有 Full / Prompt / Minimal 三档文本
└── 1 次演练「示例演练（合成音频）」
    ├── audio.wav       36.5s 的合成语音包络（16kHz 单声道）
    ├── rehearsal.json  14 个时间轴事件 + 4 条带逐点时间的笔迹
    └── 讲稿锚点        s1..s5 各自的讲话时间
```

**为什么要带一次合成音频的演练**：这样在没有麦克风的机器（CI、无声卡环境）上，
第一次打开就能立刻拖动时间轴、看到笔迹按时间"长出来"、点击元素跳回讲话位置——
完整闭环可验证，而不是只能看到一个空壳。

---

## 3. 快捷键

### 通用

| 快捷键 | 作用 |
| --- | --- |
| `Ctrl+R` | 开始 / 停止录制（等同于点 Record 按钮） |
| `Ctrl+P` | 播放 / 暂停（回放模式） |
| `Ctrl+N` / `Ctrl+O` / `Ctrl+S` | 新建项目 / 打开项目 / 保存 |
| `Ctrl+I` | 展开或收起右侧 Inspector |
| `Ctrl+Z` / `Ctrl+Shift+Z`（或 `Ctrl+Y`） | 撤销 / 重做时间轴编辑（回放模式） |
| `Delete` / `Backspace` | 删除选中的时间轴事件；没有选中事件时删除选中元素 |
| `Esc` | 录制中 → 停止录制；否则回到「制作」模式 |
| `Esc`（设置对话框打开时） | 关闭设置对话框。对话框打开期间是**模态**的：其余按键被吞掉，不会误改背后的画布/模式 |

### 制作（Create）

| 操作 | 作用 |
| --- | --- |
| 工具栏「选择 / 文字 / 图片」 | 切换工具 |
| 文字工具 + 点击画布 | 在该处新建文字元素并直接进入编辑 |
| 图片工具 + 点击画布 | 插入项目里的图片（没有则弹出文件选择） |
| 「＋ 插入图片文件…」 | 复制图片进 `assets/` 并插入 |
| 拖动元素 | 移动位置 |
| 拖元素右下角 | 改尺寸 |
| 双击文字元素 | 编辑文本（Enter 或「完成」提交，「取消」放弃） |
| 双击空白处 | 就地新建文字元素 |
| 「+ 页 / − 页」 | 添加 / 删除页面（至少保留一页） |
| `Ctrl+I` → 「出现动效」 | 为选中元素选 **硬切 / 淡入 / 上移 / 放大** 与时长（0.05s 步进，0–3s） |
| `Ctrl+I` → 「删除此元素」 | 删除当前选中元素 |

> 元素的 x/y/w/h 都在**页面坐标系**（默认 1280×720）里，画布负责等比缩放。
> 默认隐藏的元素用**四角括号**标出，表示"它会在录制时被快捷键触发"。
> 元素的动效只在"它真的出现/消失的那一次"生效——详见 §4.1。

### 演练（Rehearse）

| 快捷键 / 操作 | 作用 |
| --- | --- |
| **Record 按钮 / `Ctrl+R`** | 开始录音 + 计时，画布进入「触发」状态 |
| **`1` – `9`** | 让当前页面上**第 N 个元素**（按绘制顺序）出现，并把当前录音时间戳写成 `Reveal` 事件 |
| **`Space`** | 让"下一个还没出现的元素"出现 |
| **鼠标在画布上按下拖动** | 手写；每个点都带时间戳（`t` = 已采集帧数 / 采样率） |
| `M` | 打一个标记点（`Marker` 事件） |
| `H` | 隐藏最近出现的那个元素（`Hide` 事件） |
| 点击讲稿某一句 | 记录「从此刻开始讲这一段」（`ScriptMark` 事件） |
| `←` / `→` | 上一页 / 下一页（写入 `PageChange` 事件） |
| `Esc` / `Ctrl+R` | 停止录制 |

录制时会显示带数字的**占位框**（元素出现前只显示四角括号 + 数字），
所以"按 1/2/3 会让什么出现"是看得见的，但内容不会被提前剧透。
触发的一瞬间就会按该元素的动效淡入/上移/放大——录制时看到的就是正式播放时的效果。

**自动讲稿锚点**：如果某个讲稿段落标注了所属页面，而你在这页上第一次触发元素，
系统会自动把这一段记成"从这一刻开始讲"，不需要任何额外操作，
讲稿时间轴就能建立起来。

### 回放（Review）

| 操作 | 作用 |
| --- | --- |
| 播放 / 暂停按钮、`Space` | 播放与暂停音频（画面/笔迹/讲稿同步推进） |
| 拖动 / 点击时间轴空白处 | 定位；波形上叠加了事件刻度 |
| **按在事件刻度上左右拖动** | **改这个事件的时间**（0.01s 步进）：拖动时画面/笔迹/讲稿按新时间实时预览，松手才写盘并 seek，所以不会有音频抖动 |
| **点击事件刻度** | 选中它（时间轴上出现气泡与抓手，Inspector 显示它的名字与时间） |
| **`Delete`** | 删除选中的事件（删掉 `Reveal` 之后，该元素在回放里就不再出现） |
| **`Ctrl+Z` / `Ctrl+Shift+Z`** | 撤销 / 重做最近的事件编辑（每次编辑立刻写回 `rehearsal.json`） |
| **点击画布上的元素** | 跳到该元素**出现时**你说的那句话（`reveal_time` 反查） |
| **点击画布上的笔迹** | 跳到"当时正在写这一笔"的时间点（`nearest_stroke_time`，**线段插值**，不是取最近采样点） |
| 点击讲稿某一句 | 跳到该句的讲话时间 |
| 讲稿面板的「自动滚动」/「字号 小中大」 | 提词器式跟随（回放里**默认关闭**，避免和手动浏览打架） |
| 时间轴上的 ◀ / ▶ | 在多次演练之间切换 |

> 事件编辑只在回放模式可用（`--selftest` 会检查"拖动中画面立刻跟上、松手才 seek、撤销后与编辑前等价、存盘后重载一致"）。
> 编辑不会改变时间轴长度——长度由音频决定，移动事件不会让尾部内容掉出时间轴。

### 演讲（Present）

| 快捷键 / 操作 | 作用 |
| --- | --- |
| `←` / `→` | 翻页 |
| `1` – `9` / `Space` | 触发元素出现（**不录音**） |
| 「提词器」按钮 | 展开讲稿面板当提词器用（大字 + 自动滚动 + 提示档） |
| `Esc` | 退出演讲模式 |

界面上默认只保留画布与「提词器 / 退出演讲」两个按钮（SPEC §22），
需要看稿时再点「提词器」——它不是常驻面板，所以默认界面依然是极简的。

---

## 4. 动效与自动滚动（两条产品行为）

### 4.1 动效 = 时间轴上的状态变化（SPEC §17）

不是"播放器里的一段特效"，而是 `state_at(t)` 里多出来的一个量：

```text
state_at(t) →
    元素可见性   is_visible(id)   : bool   （事件层，和以前完全一样）
    出现进度     appearance(id)   : 0.0..1.0（动效层，新增）
    可命中       is_hittable(id)  : bool   （= is_visible && appearance >= 1）
```

四种动效（每个元素独立配置，默认值写在 `AnimationSpec`）：

| 类型 | 语义 | UI 表现（`ui/canvas.slint` 用 `appearance` 插值） |
| --- | --- | --- |
| `none` 硬切 | 事件瞬间就完成 | `appearance` 只有 0 / 1 两个值 |
| `fade` 淡入 | 线性淡入淡出 | `opacity = appearance` |
| `slide_up` 上移 | 自下 26 页面单位上移 + 淡入 | `y += 26px × (1 - appearance)` |
| `zoom_pop` 放大 | 0.94 → 1.00 轻微放大 + 淡入 | 以中心为原点缩放 `0.94 + 0.06 × appearance` |

**默认值 = 淡入 0.35s**，理由：旧项目文件没有 `animation` 字段，会被 `#[serde(default)]`
补成这个值。选「淡入」而不是「硬切」，是因为本产品的核心动作就是"讲到哪、内容出现在哪"，
硬切会让第一次回放显得像播放器卡顿；0.35s 又短到不会让人等。
确实需要绝对硬切的项目，在 Inspector 里选「硬切」即可（时长无所谓，`none` 一律瞬时完成）。

`appearance` 的语义边界（单测逐个钉住，`src/model/element.rs`）：

| 时刻 | 有动效（如 fade 0.4s） | 硬切（`none` 或时长为 0） |
| --- | --- | --- |
| Reveal 之前 (`dt < 0`) | 0.0 | 0.0 |
| Reveal 瞬间 (`dt = 0`) | **0.0**（刚开始淡入） | **1.0**（已经完成） |
| 动效中途 | `dt / duration` 线性 | — |
| 动效结束 (`dt >= duration`) | 1.0 | 1.0 |
| Hide 瞬间 (`dt = 0`) | **1.0**（此刻还完全看得见，然后开始退场） | **0.0** |
| Hide 之后 | `1 - dt / duration`，到 0 | 0.0 |

两条刻意的设计：

1. **事件是"过渡的起点"**：Reveal 在事件瞬间从 0 开始涨、Hide 在事件瞬间从 1 开始落。
   所以"刚按下快捷键的那一帧"元素是透明的（硬切则直接出现）。
2. **`t` 时刻取"最后一个生效的事件"**：同一元素有多次 Reveal/Hide 时，只有最近的那次算数；
   正在退场时又来了一个 Reveal，就以 Reveal 为准重新淡入（不会两个动效叠加）。
   `state_at` 的这个判断与事件数组的顺序无关（见 §6「关键不变量」）。

**命中测试与 appearance 的关系**（唯一的规则，写在 `PresentationState::is_hittable`）：

- 只有 **已经完全出现**（`appearance >= 1`）的元素才参与命中；
- 正在淡入的元素**不抢命中**——点击会穿透到它下面的元素，或者被当作空白；
- 正在退场（刚 Hide、还在淡出）的元素同样不抢命中；
- 元素在演练模式下"已经出现"的语义（进度提示、`Space` 选下一个、`--selftest` 断言）
  一律用 `is_visible`（事件层的布尔值），动效不参与其中——所以动效不会改变任何既有行为。

> 边界情况：如果某个元素的动效时长比**整段演练还长**（例如 0.5s 的动效录了 0.3s），
> 它在这段演练里永远处于"没出现完"的状态，也就一直点不中。真实录制不会这么短，
> 但这是该规则的一个已知后果，写在这里以免被当成 bug。

**为什么不用 Slint 的 `animate`**：`animate` 的语义是"从现在动到新值"，
它会让画面比时间轴**晚** 一段时间；拖动时间轴跳到任意位置时它还会补一段并不存在的过渡。
所以插值一律由 `state_at(t)` 算好（纯函数），画布只做 `appearance → opacity/位移/缩放` 的映射，
这样"播放到某一帧"和"截图停在某一帧"看到的是同一个状态。

### 4.2 讲稿自动滚动 / 提词器（SPEC §9-C）

| 模式 | 默认 | 说明 |
| --- | --- | --- |
| 演练 Rehearse | **开** | 边讲边看稿，跟着当前段落走 |
| 演讲 Present | **开**（点「提词器」展开后） | 大字 + 提示档 + 自动滚动 |
| 回放 Review | **关** | 手动浏览优先，需要时点一下「自动滚动」 |
| 制作 Create | 不参与 | 没有"当前时间"，不做任何滚动 |

- **对齐方式：靠上**。当前段落停在面板可视区顶部（下面全是"下一句"的预览区）。
  没有选居中，是因为提词器最怕的不是看不到上一句，而是看不到下一句。
- **平滑**：目标位置只在"当前段落 / 字号 / 面板高度"变化时改变，位置每帧向目标逼近 28%
  （`timeline::approach`，差值小于 0.5px 直接吸附）。所以拖动时间轴时是一条连续的小位移，
  不是每帧把滚动条硬拽到新位置；目标不变时会自然收敛并停住。
- **不抢滚动条**：一旦发现滚动位置被用户改动（差值 > 2px），就临时让位，
  等你讲到**下一段**时再接管。这样"自动滚动开着也能翻回去看一眼"。
- **字号三档**：小 / 中 / 大（0.85 / 1.0 / 1.35 倍）。行高与字号都由 Rust 的
  `timeline::script_row_height` / `script_font_px` 算好后传给 `ui/script_panel.slint`，
  **不存在两份几何量**，所以"滚到第几行"永远和实际行位置一致。
- 演讲模式的「提词器」按钮只是把讲稿面板展开（220px 高），默认界面仍然只有画布
  与两个按钮，符合 SPEC §22 的"默认极简、需要时展开"。

---

## 5. 目录结构

```
slidetrace/
├── Cargo.toml
├── build.rs                     # slint_build::compile("ui/main.slint")
├── docs/SPEC-v1.md              # 需求（权威来源）
├── ui/                          # 全部 UI 都是 .slint，无 WebView / HTML / CSS
│   ├── theme.slint              # 主题色、共享 struct/enum、ChipButton、BracketFrame
│   ├── theme_global.slint       # `export global Theme`（单独成文件，根模块再导出后 Rust 才能改强调色）
│   ├── main.slint               # 主窗口装配：顶栏 / 页面栏 / 画布 / 讲稿 / 时间轴 / 检查器
│   ├── canvas.slint             # 元素渲染（按 appearance 插值）+ 笔迹 Path + 鼠标交互
│   ├── timeline_bar.slint       # 波形 + 事件刻度（选中/拖动）+ 播放头 + 演练切换
│   ├── settings.slint           # 独立「设置」对话框（强调色 / 页面 / 动效 / 字号 / 录音 / 保存）
│   └── script_panel.slint       # 讲稿三档 + 字号档位 + 自动滚动（提词器）
├── src/
│   ├── main.rs                  # 入口、命令行参数、项目准备
│   ├── app.rs                   # 应用状态机 Create/Rehearse/Review/Present + 回调接线
│   ├── settings.rs              # 应用级设置（settings.json）+ 向后兼容的 serde 默认值
│   ├── timeline.rs              # ★ state_at(t) / appearance / 命中测试 / 空间↔时间映射
│   │                            #    + 讲稿自动滚动的几何量（全部纯函数 + 单测）
│   ├── edit.rs                  # 编辑历史栈（撤销 / 重做，快照式）
│   ├── storage.rs               # 项目目录读写（可注入根路径，便于单测）
│   ├── demo.rs                  # 演示项目 + 合成音频 + 占位图
│   ├── selftest.rs              # --selftest 端到端自检
│   ├── camera.rs                # nokhwa 采集 + 时间戳 JPEG 帧轨与状态清单
│   ├── model/                   # Project / Page / Element / Stroke / Script / Rehearsal + serde
│   │   ├── mod.rs  element.rs  page.rs  project.rs  stroke.rs  script.rs  rehearsal.rs  asset.rs
│   └── audio/
│       ├── mod.rs               # Recorder trait + WAV 读取/波形工具
│       ├── record.rs            # cpal 采集 → hound 写 WAV
│       └── play.rs              # rodio 播放 + seek + 自维护播放时钟
├── shots/                       # --screenshot 产出的截图（可删）
└── smoke_root/                  # --root ./smoke_root 的测试项目目录（可删）
```

### 数据落盘

```
%APPDATA%\slidetrace\
├── settings.json                      # 应用级设置（窗口几何/强调色/默认页面尺寸/
│                                      #   默认动效/字号/录音设备/自动保存），跨项目生效
└── projects\<slug>\
    ├── project.json                   # 项目（页面/元素/讲稿/assets/演练元信息）
    │                                  #   元素上带 animation: {kind, duration}
    ├── assets\figure-01.png           # 图片资源（插入时复制进来）
    └── rehearsals\<id>\
        ├── audio.wav                  # 该次演练的麦克风录音
        └── rehearsal.json             # 事件序列 + 带逐点时间的笔迹 + 音频引用
```

`project.json` 里**只存演练的元信息**（时长、事件数、是否有音频），
事件与笔迹在各自的 `rehearsal.json` 里——项目文件不会随录制次数膨胀。

时间轴编辑只改 `rehearsal.json` 里的 `events`：原子写入（写 `.tmp` 再改名）与
"可注入根路径"都沿用原有存储层，所以单测可以在 tempdir 里完整验证
「编辑 → 存盘 → 重载一致」。事件总数不会因为编辑而改变结构——
`events` 仍然是一维有序数组，没有引入嵌套或多轨。

`settings.json` 与项目无关、**跨项目生效**：窗口位置/尺寸/是否最大化、主题强调色、
新建项目的默认页面尺寸、新元素的默认出现动效、讲稿字号、录音输入设备、是否自动保存。
顶栏「⚙ 设置」打开独立对话框逐项修改，点选即时生效（强调色立刻刷遍整个界面，
字号立刻套用到当前会话）；关窗时窗口几何写回，下次启动原地恢复。
「自动保存」关掉后，制作模式的细碎改动（拖动 / 改字 / 增删页）只在 `Ctrl+S` 时落盘，
但**一次演练的录制结果始终落盘**——那是录出来的数据，不该被一个开关丢掉。

对话框底部有一条**常驻数据目录栏**：显示资源实际落在哪（默认 `%APPDATA%\slidetrace`），
右侧「打开文件夹」用资源管理器打开它。刻意**不提供迁移/改路径**——数据位置保持固定，
要临时换地方用命令行 `--root <目录>`（隔离测试用）。

---

## 6. V1 已实现能力对照 `docs/SPEC-v1.md`

| SPEC | 要求 | 状态 | 实现位置 |
| --- | --- | --- | --- |
| §0 | Rust + Slint，不用 Electron/WebView | ✅ | 全部 UI 在 `ui/*.slint`，无任何 HTML/CSS |
| §2 | `PresentationState(t)`：给定 t 返回完整演讲状态 | ✅ | `timeline.rs` → `PresentationState::state_at(t)`（纯函数，5 组单测） |
| §4 | 画布操作随时间记录（不是生成 MP4） | ✅ | `Rehearsal.events` + `Rehearsal.strokes` 落成 JSON，可继续编辑与再录 |
| §4-C | Audio / Visual / Camera 独立轨道 | ✅（Audio+Visual） | `Rehearsal.audio` 与 `events`/`strokes` 分离；Camera 见 §7 |
| §6 | 点击视觉内容 → Audio Seek | ✅ | 点击元素 → `reveal_time()` → `AudioPlayer::seek`；点击笔迹 → `nearest_stroke_time()` |
| §9-A | Waveform | ✅ | WAV 解码 → 降采样峰值 → 归一化 → 时间轴填充包络 |
| §4-B | 录制结果应是"可重新解释和编辑的操作"，不是不可修改的 MP4 | ✅ | **时间轴事件编辑**：拖动刻度改时间 / `Delete` 删除 / `Ctrl+Z` 撤销重做，全部写回 `rehearsal.json`（`app.rs` + `edit.rs`） |
| §9-B | Punch-in 局部重录 | ⚠️ 部分 | 音频层面的局部重录未做（见 §7）；但"改一次触发时机不必整段重录"已经由事件编辑解决 |
| §9-C | Teleprompter（讲稿自动滚动） | ✅ | 讲稿面板自动滚动 + 字号三档 + 演讲模式「提词器」开关（`app.rs::tick_script_scroll`，几何量来自 `timeline.rs` 纯函数） |
| §11 | Create / Rehearse / Review / Present 四态 | ✅ | `app.rs::Mode` + 顶栏切换 |
| §12/§13 | Project 与 Rehearsal 是一等对象 | ✅ | `model/project.rs`、`model/rehearsal.rs` |
| §14 | 录制时记录麦克风/当前页/时间/元素出现/手写/标记/讲稿位置 | ✅ | 除摄像头外全部记录（`TimelineEvent` 五种 + `Stroke`） |
| §16 | 讲到哪，内容出现在哪（快捷键 + 自动绑定时间戳） | ✅ | Rehearse 模式 `1-9` / `Space` → `Reveal{element_id, t}` |
| §17 | 动画 = 时间轴上的状态变化 | ✅ | ① 状态变化全部表达为 `TimelineEvent`；② **元素出现/消失有动效**：`state_at(t)` 额外给出 `appearance: 0..1`（硬切/淡入/上移/放大，元素级配置），画布按它插值（见 §4.1） |
| §18 | 手写是时间事件，笔迹逐点带时间 | ✅ | `Stroke.points: Vec<{x,y,t}>`；回放时按 t 截断前缀绘制 |
| §19 | 讲稿三档 Full / Prompt / Minimal | ✅ | `ScriptSection` 三字段 + 面板切换（空档自动回退，永不空白） |
| §20 | 点击讲稿某句 → Audio Seek；播放时自动高亮当前句 | ✅ | `ScriptMark` 事件；录制时支持手动打点 + 按页面**自动打点** |
| §21 | 可选摄像头用于演练复盘 | ✅ | 每场演练可选录制同步 JPEG 帧轨；与 PlaybackClock 共用时间轴 |
| §22/§23 | 默认界面简单，高级面板折叠 | ✅ | 默认只有顶栏/画布/讲稿/时间轴；Inspector 默认收起（`Ctrl+I`）；动效配置 / 事件编辑 / 讲稿自动滚动都在 Inspector 与讲稿面板的折叠区里 |
| —（SPEC 之外） | 应用级设置与窗口：独立设置对话框（强调色 / 默认页面尺寸 / 默认动效 / 字号 / 录音设备 / 自动保存 / **数据目录栏**）+ 最大化/还原按钮 + 窗口几何记忆 | ✅ | `settings.rs` + `ui/settings.slint`，落盘 `<root>/settings.json`（见 §5）；数据目录只读展示 + 「打开文件夹」 |
| §24 | 不做模板系统/协作/云同步/剪辑器/OCR/AI | ✅ | 未实现，也未引入相关依赖 |
| §25 | V1 核心闭环（录制 → 回放 → **修改** → 再次演练） | ✅ | 由 `--selftest` 的 111 项断言端到端覆盖；其中 9–11 组专门覆盖「编辑事件 → 回放同步 → 存盘 → 重载一致」 |

### 关键不变量（有单测保证）

- `state_at(t)` 是**纯函数**，不依赖 Slint / cpal / rodio / 文件系统；
  Create / Rehearse / Review / Present 四个模式共用它，不存在两套可见性逻辑。
- `state_at(t)` 的结果**与事件数组的顺序无关**：它按 `(t, 类型次序, 下标)` 的全序
  挑"该时刻生效的那个事件"。拖动刻度时会短暂地不排序（为了不做无谓的重排），
  画面/笔迹/讲稿仍然立刻跟上新时间——这条有单测（把事件数组整个倒过来，结果必须逐项相同）。
- `appearance`（出现进度）是**求值结果**，不参与可见性判断：`is_visible` 仍然是
  "已经 Reveal 且还没 Hide"的布尔值。唯一的交汇点是命中测试
  （`is_hittable = is_visible && appearance >= 1`，见 §4.1）。
- 事件按 `t` **稳定排序**，同一时刻再按类型定序（切页 → 讲稿 → 出现 → 消失 → 标记），
  因此乱序插入后排序、以及"同一毫秒发生多个事件"的结果都是可复现的。
- 事件编辑（`Rehearsal::move_event`）用"摘出来 → 按全序键插回去"而不是整表重排序，
  因此**知道被拖的事件落到哪一格**，UI 的选中态不会跟丢；编辑完成后 `is_sorted` 恒为真。
- 撤销栈存的是**快照**（编辑前/后的整条事件序列），所以"撤销后与编辑前等价"是结构性保证，
  不依赖某个反向操作写得对不对；每次编辑（含撤销/重做）都立刻写回磁盘。
- 录制时间戳来自**已采集帧数 / 采样率**，不是墙上时钟，
  所以快捷键时间与 WAV 内容严格对齐，不会因为驱动缓冲区而系统性漂移。
- 文字时间戳使用 16-bit PCM WAV；播放位置由自维护的 `PlaybackClock` 推进
  （见 §7「已知限制」）。

---

## 7. 未实现项与已知限制

### 明确未实现

| 项 | 说明 |
| --- | --- |
| Punch-in 局部重录 | SPEC §9-B 的**音频层**能力：选中 00:42 重录这一小段并替换，仍未实现。注意与"事件编辑"的区别：本轮已实现的时间轴事件编辑能改"什么时候出现/消失/切页/打点"，但改不了音频内容本身，也还不能新增事件（只能在已有事件上移动/删除）。 |
| 时间轴多轨嵌套编辑 | 事件仍然是一维有序数组：不支持多轨、不支持分组/嵌套、不支持框选多个事件一起改（一次只拖一个刻度）。 |
| 动效之外的视觉变化 | SPEC §17 还提到"对象移动 / 对象高亮"，本轮只做了**出现 / 消失**的动效；元素在时间轴上移动、高亮闪现仍未实现。 |
| 元素编辑的撤销 | 撤销栈目前只覆盖时间轴事件（移动/删除）。元素的新增/删除/改文字/改动效都还没进撤销栈——`EditRecord` 的形状已经为它留好位置（before/after 快照）。 |
| 形状元素（箭头/高亮） | `ElementKind::Shape` 有数据位与配色，但画布上只画一个占位方框（未扩张本轮范围） |
| 语音转录 / 自动对齐（ASR） | SPEC §20 明确 V1 不需要；数据模型（`ScriptMark`）已为将来对齐留好位置 |
| 视频导出 | SPEC §24 排除 |

### `todo!()` / `unimplemented!()`

代码中**没有** `todo!()` 或 `unimplemented!()`。摄像头由 `nokhwa` 原生后端枚举和采集；无摄像头、系统拒权或设备被占用时只关闭摄像头轨，音频与画布仍继续。

### 摄像头媒体与跨场复盘

设置检查器中的「摄像头轨」默认关闭。开启后，新演练会尝试录制到 `rehearsals/<id>/camera/`：`frames/` 保存 JPEG 帧，`frames.csv` 逐帧记录相对演练起点的毫秒时间戳，`manifest.json` 保存帧数、估算丢帧数和状态。`capturing` 表示尚未正常收尾，`stopped` 表示用户停止，`partial` 表示采集或写盘异常，`interrupted` 表示应用退出时未完成收尾。回放时按 PlaybackClock 选择不晚于播放头的最近一帧。

回放顶部的「演练对比」只读展示同一项目的两场演练，可分别切换场次。各列按 ScriptSection ID 对齐，显示段落耗时、起点、段内 Reveal/Hide 时点和整场时长；没有 ScriptMark 的段落显示「未标记」。比较只读取演练文件，不经过事件编辑和保存路径。

### 已知限制 / 设计取舍

1. **无音频设备时自动降级为静音回放。** `AudioPlayer` 打不开输出设备时不会报错，
   而是把 `PlaybackClock` 单独跑起来——时间轴、画面、笔迹、讲稿同步全部照常工作，
   只是不出声。同理，没有麦克风时录制会记录一次"无声演练"（事件与笔迹照常落盘）。
   这是刻意的：产品的核心是时间轴，不该被声卡绑架。
2. **播放位置不用 `rodio::Player::get_pos()`。** rodio 的位置依赖音频线程推进，
   暂停/空队列时语义不好把握，且无设备时整条管线无法初始化。
   因此自己维护 `PlaybackClock`（`Instant` 推进），rodio 只负责出声；
   拖动时间轴时同步调用 `try_seek`，并且做 20ms 节流避免爆音。
   若某个源不支持 seek，`try_seek` 的错误会被忽略，画面定位不受影响。
3. **cpal 固定 0.17（不是 0.18）。** rodio 0.22 内部依赖 cpal 0.17；
   统一版本可以避免同一进程加载两份 WASAPI 后端。rodio 只启用
   `playback` + `hound` 两个特性（不拉 symphonia），WAV 解码与写入复用同一份 hound。
4. **文本编辑用 `LineEdit`（单行）。** Slint 1.18 的 std-widgets 没有 `TextInput`
   （只有 `LineEdit` / `TextEdit`）。元素文本目前按单行编辑；
   模型层（`ElementKind::Text { text }`）本身支持多行，UI 换 `TextEdit` 即可。
5. **画布上的元素拖动/命中测试用页面坐标。** 屏幕→页面坐标的反变换只在
   `canvas.slint` 里做一次（`mouse-x / scale`），元素、笔迹、鼠标三者的坐标系
   永远一致；缩放/letterbox 由画布内部统一处理。
6. **笔迹点做了 1.5 页面单位的抖动过滤。** 30fps 采样下高频抖动会产生大量冗余点，
   过滤后 `rehearsal.json` 体积可控，seek 精度仍由线段插值保证。
7. **`ElementKind::Image` 只支持项目内 `assets/` 与绝对路径**，没有做网络上拉取。
8. **`serial` 与 id 的一致性**：`Project::next_id` 会真正检查 id 是否已被占用，
   而不是只依赖计数器——否则手工编辑过 `project.json` 的项目会撞 id，
   进而导致删除/命中测试误伤别的元素（这个 bug 就是被 `--selftest` 抓到的）。
9. **事件编辑不改动演练时长。** `Rehearsal.duration` 是"这次录了多久"（音频才是
   时间轴的基准），编辑事件只改 `events`。拖动被钳制在 `[0, duration]`，
   所以不会出现"事件跑到时间轴外面"或"删掉一个事件后时间轴缩水"的状态。
10. **事件编辑一次只动一个刻度。** 拖动期间不排序（见 §6「关键不变量」），
   松手后用"摘出 → 插回"归位；没有框选、没有多选、没有吸附到旁边的刻度。
11. **命中测试要求元素"已经完整出现"**（`is_hittable`）。这是为了不让半透明的元素
   抢命中；副作用是"动效时长 > 整段演练"的极端录制里该元素永远点不中（见 §4.1）。

12. **`cargo test` 里有 1 项既有失败**（`model::rehearsal::tests::shift_events_after_shifts_all_later_events`）。
    它来自一轮**未完成、未提交**的 Punch-in 改动：`shift_events_after` 用的是 `time >= after_t`，
    会把"正好落在 `after_t` 上"的事件也一起推后（b @8.0 → 11.0），而测试注释写的是
    "b @8.0 不动"、期望 `[2.0, 8.0, 23.0]`。即**语义在代码与注释之间二选一**，没有第三种正确答案。
    与本轮设置 / 窗口改动无关（把 `rehearsal.rs` 的改动 stash 掉后，该函数与测试**都不存在**），
    因此没有动它——留待那轮改动自己收口。

---

## 8. 验证记录

```bash
cargo build                     # 退出码 0，0 warning
cargo test                      # 99 passed / 1 failed（唯一失败项见 §7-12，与本轮无关）
just build / just test          # 同上（justfile 只是包一层）
just run -- --root target/verify-root --selftest               # 退出码 0，111 项断言全部通过
just run -- --root target/verify-root --reset --selftest       # 同上（干净根目录）
just run -- --root target/shot-root --reset --screenshot shots/review.png --screenshot-mode review --screenshot-setup "at=9.3,tick=3,inspector=1"
```

`--selftest` 覆盖的断言（真实状态机 + 真实 Slint 模型 + 真实磁盘读写 + 真实音频时钟）：

| 组 | 覆盖 |
| --- | --- |
| 1–4 | 演示项目结构、制作模式新建/编辑/删除元素、进入演练、录制中数字键与空格触发、鼠标手写（逐点时间戳单调递增、按页面归属）、翻页、停止录制后自动落盘并进入回放、`rehearsal.json` 往返一致 |
| 5–6 | 拖动时间轴定位、点击元素跳回 Reveal 时间、点击笔迹跳回几何最近点时间、播放/暂停/回到开头、讲稿三档切换与按时间跳转 |
| 7–8 | 演讲模式不录音的触发与翻页、`project.json` 保存与重新打开 |
| **9** | 出现动效：事件之前/瞬间/中途/结束四个边界的 `appearance`、硬切元素瞬时完成、动效不改变 `is_visible`、**命中测试穿透**（动效未完成时不抢命中）、渲染模型真的带着中间帧 |
| **10** | 事件编辑：按下刻度即选中、拖动中画面立刻跟上且**不 seek**、松手才 seek、0.01s 步进、`is_sorted` 保持、撤销/重做回到编辑前后等价、`Delete` 删除 Reveal 后元素不再出现、编辑后与 `rehearsal.json` 逐条一致、撤销即存盘、全部撤销后回到初始时间轴 |
| **11** | 元素动效配置写回 `project.json` 并可重载、讲稿字号档位、自动滚动（目标 > 0 / 平滑收敛 / 回到第一段归零 / 关闭后不动）、演讲模式提词器开合 |
| **12** | 应用级设置：强调色写进 Theme 全局（不重启即全局刷新）并落盘、设置对话框开合与录音设备列表、默认页面尺寸（新建项目套用 / 应用到当前项目）、新元素的默认动效与时长、讲稿字号档位、录音设备、自动保存（关掉后改动不落盘、`Ctrl+S` 仍可强存）、最大化/还原态与窗口尺寸落盘 |

`shots/` 下是从窗口真实抓取的截图（`Window::take_snapshot()`），用于人工确认布局与视觉：

| 文件 | 看什么 |
| --- | --- |
| `create.png` | 制作模式 +（展开的）检查器：**出现动效 4 个选项与时长步进** |
| `rehearse.png` | 演练模式：数字键占位框 + 检查器里的讲稿自动滚动开关 |
| `review.png` | 回放模式：**选中的事件刻度（气泡 + 抓手）** + 检查器的事件编辑区 + 动效中间帧 |
| `review-anim.png` | **动效进行中的画面**（`at=25.32`，元素上移淡入到一半） |
| `review-autoscroll.png` | 讲稿自动滚动到大字档的最后一段（提词器效果） |
| `present.png` / `present-teleprompter.png` | 演讲模式的极简默认界面 / 展开提词器之后 |
| `settings.png` | **设置对话框**：外观 / 页面画布 / 默认动效 / 讲稿 / 录音 / 保存 六个分区 |
| `settings-accent-green.png` | 重启后**从 `settings.json` 恢复**：强调色变绿、动效=放大 0.45s、字号=大、自动保存=关 |
| `settings-datadir.png` | 设置对话框底部的**常驻数据目录栏**（显示 `%APPDATA%\slidetrace` + 「打开文件夹」） |

> 截图里的 `--screenshot-setup "at=<秒>"` 就是为了"停在某一帧"核对动效——
> 因为 `appearance` 是 `state_at(t)` 算出来的，截图看到的中间帧和播放时完全一致。

---

## 9. 技术坑记录

| 坑 | 现象 | 处理 |
| --- | --- | --- |
| Slint `KeyEvent` 没有 `Key` 枚举 | 想用 `event.key == Key.LeftArrow` 编译不过 | 只有 `text` + `modifiers`；方向键是私有 Unicode 码位（`←`=`\u{F702}`、`→`=`\u{F703}`、`Esc`=`\u{1B}`、`Space`=`\u{20}`），在 `key-pressed` 里按 `text` 匹配 |
| Slint 元素 id 不能带连字符 | `label-text := Text {}` 被解析成 `label - text` | id 用驼峰；属性名（`root.canvas-pointer`）仍然可以带连字符 |
| `PointerEvent` 不带坐标 | `pointer-event(e)` 里没有 `e.position` | 坐标从 `TouchArea.mouse-x/mouse-y` 取（Slint 在分发事件**之前**就会更新它们）；按下位置另可用 `pressed-x/pressed-y` |
| 回调名与属性/枚举同名 | `callback script-level(int)` 与 `in-out property script-level` 冲突；`callback pointer(...)` 让 `mouse-cursor: pointer` 报"Callback must be called" | 回调改名（`script-level-set`、`canvas-pointer`）避开命名空间 |
| `Path.viewbox-*` 是 `float`，`length` 不能隐式转换 | `viewbox-width: root.page-w` 报错 | 显式除以 `1px` 转成纯数字 |
| `Path` 的描边在 viewbox 下会被各向异性拉伸 | 波形用描边折线画会粗细不均 | 波形改用**填充包络**（上沿 + 下沿 + `Z`），填充不受线宽缩放影响 |
| std-widgets 没有 `TextInput` | `import { TextInput }` 编译失败 | 1.18 是 `LineEdit` / `TextEdit`；`LineEdit` 不是 `FocusScope`，程序化聚焦要包一层 `FocusScope { forward-focus: editor; init => { scope.focus(); } }` |
| `ScrollView.viewport-*` 已废弃 | 编译告警 | 改用 `content-width/content-height`；同时把内层布局的宽度绑定到 ScrollView 的 id（而不是 `parent`），避免与 flickable 的内容宽度形成绑定环 |
| `ComboBox.selected` 的参数是 `string` | 与预期的 `int` 索引不符 | 干脆去掉下拉框，改用「新建 / 打开…」按钮（`rfd` 选 `project.json`），少一个组件也少一处风险 |
| rodio 0.22 API 大改 | 没有 `Sink`/`OutputStream` | 改为 `DeviceSinkBuilder::open_default_sink()` + `Player::connect_new(mixer)` + `try_seek()`；`MixerDeviceSink` 必须一直被持有，drop 即停止播放 |
| rodio 内置 WAV 解码器是 hound 后端 | `wav` 特性会拉 symphonia | 用 `features = ["playback", "hound"]`，与项目直接依赖的 hound 复用同一版本，且该后端原生支持 seek |
| cpal 0.17 的 `SampleRate` 不是 newtype | `supported.sample_rate().0` 编译失败；`device.name()` 被废弃 | 直接用 `sample_rate()`；设备名改从 `device.description().name()` 取 |
| cpal 输入流按采样格式单态化 | 想用 `build_input_stream_raw` 统一处理 | 用宏对 `f32/i16/u16/i32/i8/u8/f64` 逐个单态化，其余格式返回可读错误 |
| 无音频设备时整条播放链无法初始化 | 时间轴拖不动、画面不同步 | `AudioPlayer` 内部分离「出声」与「推进时钟」，无设备时降级为静音回放 |
| Create 模式复用 `state_at` 会带上录制痕迹 | 制作模式显示的是"最后一次演练的最后一页" | Create 模式传入空事件/空笔迹并 `show_all()`，只表达"当前页全部可见" |
| `hidden_by_default` 在 Create 模式被误判为隐藏 | 制作模式下元素整行不渲染 | `PresentationState::show_all()` 显式覆盖，隐藏语义只由画面上的四角括号提示 |
| Slint 里 `float` 与 `length`/`percent` 不能隐式互转 | `(1.0 - ap) * 26 * sc` 报 "Cannot convert float to length"；`scrub.mouse-x` 传给 `float` 形参报 "Cannot convert length to float" | 显式带单位（`26px * (1.0 - ap) * sc`）或显式除（`mouse-x / 1px`）。`transform-scale-*` 是 `percent`，`float → percent` **不允许**转换，所以「放大」动效改成直接算 `x/y/w/h`（以中心为原点），而不是用 `transform-scale` |
| 想让 Slint 自己播动效（`animate`）会和时间轴脱节 | 拖时间轴跳到任意位置时，`animate` 会补一段并不存在的过渡，画面比时间轴慢半拍 | 插值一律由 `state_at(t)` 算（纯函数、可单测），`.slint` 只做 `appearance → opacity/位移/缩放` 的映射 |
| 元素渲染有"签名缓存"，动效会被缓存成不动 | 播放时淡入只重画一帧 | `elem_sig` 里加入量化后的 `appearance`（1/64 步进），既不丢动画也不会每帧重建模型 |
| `TouchArea.moved` 只在按住时触发，而刻度拖动要的是"按下后每一帧" | 只写 `moved` 的话拖动起点要靠 `pointer-event`，两者混用容易漏事件 | 统一走 `pointer-event` 的 `down/move/up`，坐标原样上报，命中判定与时间换算全部放 Rust |
| 拖动中直接 `sort_events` 会让被拖的事件"跟着换位" | 选中态跟丢、下一帧拖到别的刻度上 | 拖动期间**原地改时间不排序**（`state_at` 已改成顺序无关）；松手用 `Rehearsal::move_event`（摘出→按全序键插回）一次性归位并拿到新下标 |
| 拖动刻度时如果同时 seek，会听到一串爆音 | 每帧 `try_seek` | 拖动中完全不碰音频，只在松手时 seek 一次；拖动开始时顺手暂停播放，避免播放头一边走一边改 |
| `ScrollView.content-y` 的方向与想当然相反，而且单向绑定会被用户拖动打断 | 想用 `content-y: -offset` 绑定滚动，结果用户一拖绑定就失效，自动滚动再也不生效 | `content-y` 是"内容相对视口的位置"，**向下滚动是负值**；Rust 侧统一用"向下为正"再取负。绑定必须用 `<=>`（Slint 的双向绑定会拦截赋值并转发，不会清除绑定），链成 `AppWindow ⇄ ScriptPanel ⇄ Flickable` |
| 窗口还没布局时 `visible-height` 是 0 | 自检（不显示窗口）里自动滚动的目标永远是 0 | 面板用"面板高度 − 标题栏"算可视高度（不用条件实例化的 ScrollView）；Rust 侧再对上报值取一个 122px 的下限兜底——宁可高估，Flickable 自己会钳制 |
| `for` 循环/`return` 不能用在 Slint 的 `pure function` 里挑元素 | 想在 `.slint` 里"找出被选中的那个刻度"来画气泡 | 气泡的位置与文案由 Rust 算好（`selection-x/label/time`）再传给时间轴，Slint 只负责画 |
| Slint `export global` 不会自动暴露给 Rust | `ui.global::<Theme>()` 报 `cannot find type Theme`；生成代码里搜不到任何 `Theme` | 全局**必须写在根模块 `ui/main.slint` 内、或被根模块用 `export * from "x.slint"` 再导出**，Slint 才会为它生成 Rust 结构体；仅在别的 `.slint` 里 import 使用（只对 `.slint` 端可见）不够。而把全局声明搬进根模块又会与其使用方形成循环依赖（`Recursive import`）——落地方式是独立的 `ui/theme_global.slint` + 根模块一行 `export *` |
| 浮动面板的尺寸一旦"算出来"，就可能整块塌掉 | ① `width: min(parent.width - 80px, 520px)`；② `height: parent.height - 80px`。两种写法都**编译通过、零告警**，却让整个设置对话框（连背景遮罩一起）塌成一条或干脆不渲染，看起来像"弹窗没打开" | ① `min/max/clamp` 的形参是 `float`，塞 `length` 会坏；② 面板自身尺寸**再参与居中定位**（`x/y: (parent.* - self.*) / 2`）时，`parent.height - N` 这种"看起来无害的 length 减法"同样会塌。结论：**居中的浮动面板老老实实写死尺寸**，溢出交给内部 `ScrollView`；需要"常驻"的信息（如数据目录）走**底部固定条**，别塞进滚动内容 |
| 对话框里"藏在最底部"的信息等于不存在 | 数据目录入口放在滚动内容最后，面板一屏放不下 → 用户滚不到就等于没有 | 常驻信息放面板**固定底栏**（`y: parent.height - 40px`，与 `ScrollView` 分开、各自写死高度），路径过长用 `overflow: elide` |
| 录制太短会让动效永远走不完 | `--selftest` 里元素"永远没出现完"，按 appearance 判定的命中测试就永远点不中，旧断言挂掉 | 这是规则的**真实后果**（动效比整段演练还长），不是 bug：自检里把录制延长到 1s 并改用 36.5s 的演示演练来做动效/编辑断言，时间点全部可控 |
