# 访达 ⌘X 剪切设计

- 日期：2026-12-13
- 状态：已确认，进入实现计划
- 范围：app 新增 Finder 按键改写（平台层 + 设置行 + HUD）；engine / protocol / client / cli 零改动
- 功能代号：finder-cut

## 1. 背景

Finder 没有 Windows 意义上的「剪切」：把文件移动到目标位置要先 ⌘C，再在目标文件夹按 ⌥⌘V。从 Windows 转来的用户习惯直接按 ⌘X。期望：在访达（含桌面）里按 ⌘X 剪切选中文件，之后在目标位置按 ⌘V 即移动。

技术边界：Finder 无对外接口添加「剪切」菜单项或剪切态；私有 API 在 Developer ID 公证分发下不可用；本 App 不自行移动文件（见 §3.1 替代方案对比）。

可行链路：CGEvent tap 改写发往 Finder 的 keyDown——⌘X 吞掉并合成 ⌘C、记剪切态；⌘V 就地加 ⌥ 修饰位，Finder 执行原生「移动」（⌥⌘V）。同类实现：BetterTouchTool、Karabiner-Elements 的 Finder 快捷键重映射。

前置判断：需要辅助功能权限，与保存面板目录助手（`save-panel-assist`）是同一项；项目已有该权限的确认弹窗、授权链接、托盘待授权项与授权等待器。系统设置中的入口文案按既有口径为「设备控制和数据访问」。

## 2. 目标与非目标

### 目标

1. 在访达（含桌面）按 ⌘X 剪切选中文件；之后按 ⌘V 时移动而不是拷贝。
2. 剪切成功以 HUD 确认（Finder 图标不会变淡）；Esc 取消剪切。
3. 文本框里的 ⌘X / ⌘V / Esc 保持原生行为（剪切文字、粘贴、取消重命名等）。
4. 开关默认关闭，放在设置「实验」页；开启需应用内确认 + 授权引导；未授权时不监听键盘。
5. 所有误判落在「退化为拷贝或无动作」一侧，不产生用户未要求的移动。

### 非目标

- 图标变淡（Finder 无对外接口）。
- 打开/存储面板、第三方文件管理器（Path Finder、ForkLift 等）、本 App 结果窗口里的 ⌘X。
- 剪切态常驻指示（托盘/菜单栏标记）。
- 由本 App 执行文件移动（§3.1 方案 B，已否决）。
- Esc 以外的取消方式（如托盘菜单项）。

## 3. 总体方案

```
Finder keyDown ⌘X（焦点非文本）
  → tap 线程：吞掉事件，通知主线程
  → 主线程：记剪贴板代数 → 合成 ⌘C → 等剪贴板落定 → Armed + HUD

Finder keyDown ⌘V（Armed，焦点非文本）
  → tap 线程：剪贴板代数比对，相符则加 ⌥ 修饰位放行 → Finder 原生移动 → Idle

Finder keyDown Esc（Armed，焦点非文本）
  → tap 线程：通知主线程
  → 主线程：代数相符则清空剪贴板 + HUD「已取消剪切」；否则不动
```

### 3.1 按键改写，移动由 Finder 完成（方案 A）

替代方案对比：

| 方案 | 做法 | 结论 |
|---|---|---|
| A（采用） | tap 改写 ⌘X/⌘V，移动仍由 Finder 的 ⌥⌘V 完成 | 跨磁盘、重名、鉴权弹窗、⌘Z 撤销全部是 Finder 原生行为；逻辑是纯状态机可单测 |
| B（否决） | ⌘X 读选中项，⌘V 时 `NSFileManager` / AppleScript 自行 move | 多一项「自动化 → 访达」权限；跨卷降级、重名、鉴权、撤销都要自实现；TCC 提示记在本 App 名下 |
| C（否决） | 全局热键注册抢占 ⌘X/⌘V | 不分前台应用，其它应用里的 ⌘X 被吞后只能再合成回去，延迟与兼容问题多 |

### 3.2 事件 tap：只收发往 Finder 的 keyDown

- 优先 `CGEventTapCreateForPid`（按 pid 的事件 tap）：只接收发往 Finder 的事件，其它应用的按键不唤醒本线程。
- M0 探针不可行（创建失败、不投递、无法改写）则退会话级 tap（`kCGSessionEventTap` + head insert），回调内以原子前台 pid 判定。
- 监听掩码只含 keyDown；keyUp 与 flagsChanged 不订阅。
- 回调内只做：读原子、比对键码与设备无关修饰位、就地改写 flags 或返回 NULL、投递合成 ⌘C。**不做 AX 调用、不读剪贴板面板内容、不取锁**。
- 合成事件经 `CGEventPostToPid` 投给 Finder，创建时打 `kCGEventSourceUserData` 标记；回调看到标记即放行，避免自吞。
- Finder 重启（pid 变化）由 `NSWorkspaceDidLaunchApplicationNotification`（bundle id `com.apple.Finder`）驱动重建 tap 与观察者。

### 3.3 焦点判定（AX 线程）

- 独立 runloop 线程对 Finder app 元素挂 `AXFocusedUIElementChanged` / `AXFocusedWindowChanged` 观察者；通知到达时读焦点元素 role，归入三类写入原子：文本 / 非文本 / 未知。
- 文本角色：`AXTextField`（含搜索框 `AXSearchField`）、`AXTextArea`、`AXComboBox`。
- 未知（AX 读取失败、未收到过通知）一律按放行处理，只影响功能是否生效，不影响原生快捷键。
- AX messaging timeout 设 100ms，Finder 卡顿时不传导到 tap 回调。
- 观察者换绑失败沿用面板检测器的重试节奏（tick 倒数、0.25s~4s 五档）；回调按 refcon 携带的 pid 归因，旧绑定下的残留通知直接丢弃。

### 3.4 剪切态：相位 + 剪贴板代数

状态放在一个原子字里（相位 + 剪贴板代数），tap 线程与主线程无锁读写。

| 相位 | 含义 | 进入 | 离开 |
|---|---|---|---|
| Idle | 无剪切 | 初始 / 关闭开关 | ⌘X（非文本焦点）→ Arming |
| Arming | 已发 ⌘C，等剪贴板落定（≤1 秒） | ⌘X | 剪贴板变化且 60ms 内不再变、含文件 URL → Armed；超时或不含文件 URL → Idle；期间再按 ⌘X → 重新开始 |
| Armed | 已剪切，记录剪贴板代数 g | Arming 成功 | ⌘V：代数等于 g → 加 ⌥ 放行并回 Idle；不等于 → 回 Idle 按普通粘贴放行；Esc：通知主线程取消并回 Idle；关闭开关 → Idle |

- `before`（发 ⌘C 前的代数）必须在发 ⌘C 之前读，因此「读代数 + 发 ⌘C + 轮询」全部在主线程（`NSPasteboard` 访问统一在主线程）。tap 回调只触发一次「开始剪切」通知。
- 轮询节拍 10ms、上限 1 秒，仅在 ⌘X 之后进行；空闲期零唤醒。
- 60ms 落定窗处理连按两次 ⌘X：两次 ⌘C 都落地后才记代数，避免记到中间代数。
- ⌘V 的有效性判定在 tap 回调内同步读一次 `changeCount`（单次查询）。该读取的跨线程安全性列 M0（§7）；若不可靠，改为「同步查询主线程 + 50ms 上限」，超时按未剪切放行。
- Esc 在 Arming 期间不处理、原样放行（HUD 出现之前用户尚无「已剪切」可取消）。

### 3.5 键位来源

- X / V 的虚拟键码启动时经 AX 读 Finder「编辑」菜单中 Cut / Paste 两项的 `AXMenuItemCmdVirtualKey`（配合 `AXMenuItemCmdModifiers` 校验为纯 ⌘）；读取失败回落 ANSI 键码（X = 0x07，V = 0x09）。
- 原因：Dvorak/Colemak 等重排布局下 X 不在 0x07，写死会把 ⌘Q 等快捷键误判为 ⌘X。
- Esc 恒为 0x35（kVK_Escape，不随布局变化）。
- 修饰位只认设备无关位；⌘X / ⌘V 要求恰好只有 ⌘，Esc 要求无修饰键；Caps Lock、fn、小键盘位忽略。带 ⇧/⌥/⌃ 的组合一律放行。
- 只处理首次按下（`kCGKeyboardEventAutorepeat == 0`）；自动重复放行。

### 3.6 取消（Esc）

- 仅在 Armed 且焦点非文本时生效。
- tap 回调：通知主线程「取消（期望代数 g）」，事件原样放行。
- 主线程：`changeCount == g` → 清空剪贴板 + HUD「已取消剪切」；否则不动剪贴板（剪切早已被别的复制作废）。
- 清空后 ⌘V 无动作：剪贴板为空，Finder「粘贴」不可用。
- 已知边界：已剪切期间若 Finder 弹着确认对话框，Esc 同时取消剪切并照常传给对话框。

### 3.7 HUD

- 原生 NSPanel：不可成为 key（`canBecomeKeyWindow = false`）、忽略鼠标事件、不激活 App；HUD 显示期间按键全部照常进 Finder。
- 文案：
  - 剪切 `已剪切 {n} 个项目 · esc 取消`
  - 取消 `已取消剪切`
- 剪刀图标用 SF Symbols `scissors`。
- 位置：鼠标所在屏水平居中，顶边距可见区顶 110pt（与悬浮条同一锚线）。
- 时序：淡入 150ms，停留 1.2 秒，淡出 250ms。显示中再次剪切则更新文字并重置计时。
- 首次剪切才创建，淡出后释放，隐藏态零常驻。

### 3.8 生命周期

- 生效条件 = 开关开启 ∧ 辅助功能已授权。
- 首次成立：解析 Finder pid → 建 tap → 起 AX 线程挂观察者；解析菜单键码。
- 关闭开关：注销 tap 与观察者、清剪切态、HUD 立即隐藏。
- tap 被系统禁用（回调超时、权限变动）：收到 `tapDisabledBy*` 后立即 `CGEventTapEnable` 重开；失败留痕，功能静默失效，不改设置。
- App Nap：全窗隐藏空闲后 tap 回调是否被拖慢列 M0；需要时在生效期持有 `NSProcessInfo` 的 `userInitiatedAllowingIdleSystemSleep` activity，关闭时结束。

## 4. 行为契约

前提：开关开启且已授权。只对发往 Finder 的事件生效（桌面属于 Finder）。

| 按键 | 焦点 | 当前状态 | 结果 |
|---|---|---|---|
| ⌘X（恰好纯 ⌘） | 非文本 | 非 Arming | 吞掉，开始 Arming |
| ⌘X | 非文本 | Arming | 吞掉，重新开始 Arming |
| ⌘X | 文本 / 未知 | 任意 | 原样放行 |
| ⌘V（恰好纯 ⌘） | 非文本 | Armed 且代数相符 | 加 ⌥ 放行（移动），回 Idle |
| ⌘V | 非文本 | Armed 但代数不符 | 回 Idle，原样放行（普通粘贴） |
| ⌘V | 非文本 | 非 Armed | 原样放行 |
| ⌘V | 文本 / 未知 | 任意 | 原样放行，剪切态保留 |
| Esc（无修饰键） | 非文本 | Armed | 通知主线程取消，回 Idle；事件原样放行 |
| Esc | 文本 / 未知 | 任意 | 原样放行，剪切态保留 |
| 其它按键与组合 | | | 原样放行 |

失效规则：

- 已剪切后，剪贴板被任何来源改动（再 ⌘C、别的 App 复制、本 App「拷贝文件」、目录助手跳转时借用剪贴板），剪切态作废；判定是惰性的，在 ⌘V / Esc 时核对代数。
- 已剪切状态下再按 ⌘X，以新的一次为准（重新走 Arming）。
- 按下 ⌘X 后 1 秒内剪贴板没有变化、或变化后不含文件 URL（没选中任何文件），不进入已剪切；HUD 不出现。
- 焦点状态未知时 ⌘X / ⌘V / Esc 一律原样放行。
- 原生 ⌘C → ⌥⌘V 不受本功能影响。

## 5. 设置与权限

- 设置键：`SettingsFile.finder_cut: bool`，默认 false，缺字段按关闭。
- 位置：设置「实验」页第二行，结构同目录助手行（左标签 + 行尾「[当前未授权，点击授权。] [开关]」+ 行下说明）。
- 关→开先弹应用内确认模态（行为说明 + 权限说明，取消 / 启用），确认后才写设置；与目录助手同款，不使用原生 `NSAlert.runModal`。
- 未授权：确认后调用 `AXIsProcessTrustedWithOptions(kAXTrustedCheckOptionPrompt=true)` 注册并打开「设备控制和数据访问」设置页；行尾显示授权链接；授权等待器唤醒后自动生效，无需重启。
- 授权等待器与授权跃迁检测泛化为两个功能共用（`refresh_panel_assist_trust_shared` 扩为两个开关的生效条件重算）。
- 托盘待授权项条件扩为「任一依赖辅助功能的功能开启且未授权」；文案按组合：仅目录助手 / 仅 ⌘X 剪切 / 两者都有。
- 启动时不弹窗：开关已开但未授权时只挂托盘待授权项与授权监视器。

文案（中 / 英）：

| 用途 | 中文 | English |
|---|---|---|
| 行标签 | ⌘X 剪切 | ⌘X Cut |
| 行说明 | 在访达中用 ⌘X 剪切文件，⌘V 时移动而不是拷贝。 | Cut files in Finder with ⌘X; ⌘V then moves instead of copies. |
| 确认标题 | 开启访达 ⌘X 剪切？ | Enable ⌘X Cut in Finder? |
| 确认正文 | 开启后，在访达里按 ⌘X 剪切文件，之后按 ⌘V 时移动而不是拷贝；文本框里的 ⌘X 仍是剪切文字。需要「设备控制和数据访问」权限，可在系统设置 → 隐私与安全性 → 设备控制和数据访问中随时关闭。 | Once enabled, ⌘X in Finder cuts files and ⌘V moves instead of copies. ⌘X in a text field still cuts text. Requires "Device Control and Data Access" permission; you can turn it off in System Settings → Privacy & Security → Device Control and Data Access. |
| 未授权链接 | 当前未授权，点击授权。 | Not authorized — click to authorize. |
| HUD 剪切 | 已剪切 {n} 个项目 · esc 取消 | Cut {n} · esc to cancel |
| HUD 取消 | 已取消剪切 | Cut cancelled |
| 托盘待授权（仅本功能） | 访达剪切待授权… | Finder Cut Needs Permission… |
| 托盘待授权（两者） | 2 项功能待授权… | 2 Features Need Permission… |

## 6. 错误处理

| 情形 | 处理 |
|---|---|
| 未授权 | 不装 tap；设置页授权链接 + 托盘待授权项 |
| tap 创建失败 | 留痕；功能不生效；设置行不额外报错（下次开关切换重试） |
| tap 被系统禁用 | 立即重开；失败留痕，功能静默失效 |
| 焦点状态读不到 | ⌘X / ⌘V / Esc 原样放行 |
| 观察者换绑失败 | 按 0.25s~4s 五档 tick 重试；成功前焦点按「未知」处理 |
| 菜单键码读取失败 | 回落 ANSI 键码，留痕 |
| ⌘C 后 1 秒内剪贴板无变化或不含文件 URL | 不进入已剪切，无 HUD |
| 剪贴板被别的复制改动 | ⌘V / Esc 时代数不符 → 退化为普通粘贴 / 不清剪贴板 |
| Finder 重启 | 启动通知 → 重建 tap 与观察者 |
| 目录助手跳转借用剪贴板 | 代数变化 → 剪切态作废（安全方向） |
| 用户关闭开关 | 注销运行时；HUD 立即隐藏 |

## 7. 里程碑

### M0 探针（先行）

`MCE_FINDER_CUT_PROBE=1` 启动 dev 构建，日志逐条记录：按键（键码/修饰位/重复位）、焦点 role、剪贴板代数变化时刻、tap 事件类型。只验证技术风险点，不接设置开关。结果写入 `docs/superpowers/specs/2026-12-13-finder-cut-probe-findings.md`，任一风险点不可行则回到设计修订。

1. 按 pid 的 tap 能创建；吞 ⌘X 并合成 ⌘C 后剪贴板出现文件 URL。
2. 就地加 ⌥ 的 ⌘V 被 Finder 当作「移动」（含跨磁盘退化为拷贝、重名冲突弹窗的场景）。
3. 焦点元素 role 矩阵：图标/列表/分栏视图（有无选中）、桌面、重命名框（图标与列表内联）、搜索框、「前往文件夹」、显示简介注释框、废纸篓。
4. 焦点变更通知的延迟与漏报率（决定是否需要在按键时额外刷新）。
5. Cut / Paste 菜单项的键码属性可读，在 ABC、拼音输入法、Dvorak 三种布局下一致。
6. `changeCount` 在 tap 线程读取的稳定性（若不可靠改 §3.4 的备选路径）。
7. 全窗隐藏空闲 10 分钟后 tap 回调是否变慢（决定是否必须持 process activity）。
8. tap 被禁用后 `CGEventTapEnable` 的恢复路径。
9. 多选大量文件（如 1000 项）时剪贴板落地延迟与落定窗取值。
10. HUD 不抢焦点、观感、多屏定位。

### M1 MVP

运行时（tap + AX + 剪切态 + HUD）+ 设置行与确认/授权流程 + 托盘待授权项 + i18n 中英成对 + 实机验证矩阵。

## 8. 测试

单元（按项目纪律做突变验证）：

- 状态机：`on_cut` / `on_tick` / `on_paste` / `on_escape` 全部转移——落定窗、超时、非文件剪贴板、代数不符、Arming 期间重按、Arming 期间 Esc 放行。
- 按键判定：纯 ⌘X 命中；⇧⌘X、⌥⌘X、⌃⌘X、自动重复、其它键码不命中；Caps Lock / fn 位不影响；Esc 无修饰才命中。
- 焦点分类：文本 / 非文本 / 未知 三态下的三个按键决策。
- HUD 时序（淡入/停留/淡出/显示中重置）与文案格式。
- 设置：`finder_cut` 默认关闭、往返、缺字段；实验页两行布局、说明与授权链接；关→开才弹确认；保存失败回滚。
- 托盘待授权项条件与文案组合。
- i18n 中英成对（既有测试自动覆盖）。

实机矩阵（M1 验收）：

- 视图：图标 / 列表 / 分栏 / 桌面 / 废纸篓。
- 文本框：重命名（图标、列表内联）、搜索框、「前往文件夹」、显示简介注释。
- 流程：剪切 → 同窗移动、跨窗移动、跨磁盘（原生拷贝语义）；剪切后再 ⌘C（退化为拷贝）；连续两次 ⌘X；剪切后无选中再 ⌘X；Esc 取消后 ⌘V 无动作；已剪切后 ⌘Z 撤销。
- 开关：运行期开/关即时生效；未授权不生效；授权后免重启生效；Finder 重启后恢复。
- 资源：空闲 CPU 0%（tap 线程不唤醒）；隐藏态常驻内存不增；HUD 不影响 Finder 键盘焦点。

三门禁全绿前置：`fmt --check && clippy -D warnings && test`。

## 9. 二期候选（不进本次）

- 打开/存储面板、第三方文件管理器（应用名单 + 各自「移动」快捷键）。
- 本 App 结果窗口里的 ⌘X 剪切。
- 剪切态常驻指示（托盘/菜单栏）。
- 多个剪贴板栈（连续剪切多项后逐个粘贴）。

## 10. 文档同步

- `docs/architecture.md`「v2.0 增补」段落后增补「访达 ⌘X 剪切」小节（实现态摘要）。
- `README.md` / `README.zh-CN.md` 特性列表加一条（发版时）。
- `docs/usage.md` 不涉及（纯 GUI 行为）。
