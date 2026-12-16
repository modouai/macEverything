# 访达 ⌘X 剪切设计

- 日期：2026-12-13
- 状态：已确认，进入实现计划（含 2026-12-13 同类实现调研修订，见 §11）
- 范围：app 新增 Finder 按键改写（平台层 + 设置行 + HUD）；engine / protocol / client / cli 零改动
- 功能代号：finder-cut

## 1. 背景

Finder 没有 Windows 意义上的「剪切」：把文件移动到目标位置要先 ⌘C，再在目标文件夹按 ⌥⌘V。从 Windows 转来的用户习惯直接按 ⌘X。期望：在访达（含桌面）里按 ⌘X 剪切选中文件，之后在目标位置按 ⌘V 即移动。

技术边界：Finder 无对外接口添加「剪切」菜单项或剪切态；私有 API 在 Developer ID 公证分发下不可用；本 App 不自行移动文件（见 §3.1 替代方案对比）。

可行链路：会话级 CGEvent tap 在 Finder 前台时启用，改写 keyDown——⌘X 吞掉并合成 ⌘C、记剪切态；⌘V 吞掉并合成 ⌥⌘V，Finder 执行原生「移动」。同类实现：Sindre Sorhus 的 Command X（闭源，官方 FAQ 同口径）、BetterTouchTool、Karabiner-Elements，以及源码公开的 ahmadawais/cut、cmdX、Shear、CutX、FinderClip（调研结论见 §11）。

前置判断：需要辅助功能权限，与保存面板目录助手（`save-panel-assist`）是同一项；项目已有该权限的确认弹窗、授权链接、托盘待授权项与授权等待器。系统设置中的入口名称随 macOS 版本变化（§5）。

## 2. 目标与非目标

### 目标

1. 在访达（含桌面）按 ⌘X 剪切选中文件；之后按 ⌘V 时移动而不是拷贝。
2. 剪切成功以 HUD 确认（Finder 图标不会变淡）；Esc 取消剪切。
3. 文本框里的 ⌘X / ⌘V / Esc 保持原生行为（剪切文字、粘贴、取消重命名等）。
4. 开关默认关闭，放在设置「实验」页；开启需应用内确认 + 授权引导；未授权时不监听键盘。
5. 所有误判落在「退化为拷贝或无动作」一侧，不产生用户未要求的移动。

### 非目标

- 图标变淡（Finder 无对外接口；Command X 官方 FAQ 同样确认不可行）。
- 打开/存储面板、第三方文件管理器（Path Finder、ForkLift 等）、本 App 结果窗口里的 ⌘X。
- 改写 Finder 菜单里的「粘贴」条目（只能作用于键盘，Command X 官方 FAQ 同样确认）。
- 剪切态常驻指示（托盘/菜单栏标记）。
- 由本 App 执行文件移动（§3.1 方案 B，已否决）。
- Esc 以外的取消方式（如托盘菜单项）。

## 3. 总体方案

```
Finder keyDown ⌘X（焦点非文本）
  → tap 线程：吞掉事件（含重复与 keyUp），通知主线程
  → 主线程：记剪贴板代数 → 合成 ⌘C → 等剪贴板出现文件 URL（≤2s）→ Armed + HUD

Finder keyDown ⌘V（Armed，焦点非文本）
  → tap 线程：代数比对，相符则吞掉并合成 ⌥⌘V → Finder 原生移动 → Idle

Finder keyDown Esc（Armed，焦点非文本）
  → tap 线程：通知主线程，事件放行
  → 主线程：代数相符则清空剪贴板 + HUD「已取消剪切」；否则不动
```

### 3.1 按键改写，移动由 Finder 完成（方案 A）

替代方案对比：

| 方案 | 做法 | 结论 |
|---|---|---|
| A（采用） | tap 改写 ⌘X/⌘V，移动仍由 Finder 的 ⌥⌘V 完成 | 跨磁盘、重名、鉴权弹窗、⌘Z 撤销全部是 Finder 原生行为；逻辑是纯状态机可单测 |
| B（否决） | ⌘X 读选中项，⌘V 时 `NSFileManager` / AppleScript 自行 move | 多一项「自动化 → 访达」权限；跨卷降级、重名、鉴权、撤销都要自实现；TCC 提示记在本 App 名下 |
| C（否决） | 全局热键注册抢占 ⌘X/⌘V | 不分前台应用，其它应用里的 ⌘X 被吞后只能再合成回去，延迟与兼容问题多 |

### 3.2 事件 tap：会话级，只在访达前台时启用

> 2026-12-15 修订：本功能与「⌘L 锁屏」共用同一运行时，模块定名 `key_tap_mac`；锁屏开启时 tap 全局启用（本功能自身的启用条件不变）。见 `2026-12-15-cmd-l-lock-design.md` §3.2。

- 会话级事件 tap（`kCGSessionEventTap` + head insert）；监听掩码含 keyDown 与 keyUp（keyUp 只用于收尾吞掉被处理键的松开）。
- 前台应用切换（NSWorkspace 激活通知）时只改 tap 启用位：Finder 在前台 → `CGEventTapEnable(true)`，其余应用 → 禁用。禁用期间系统不向 tap 投递事件，其它应用按键零唤醒。五个开源实现全部使用会话级 tap，无一使用按 pid 的 tap。
- 回调再核对一次前台 pid（原子），防前台切换观察者竞态的瞬间。
- 回调内只做：读原子、比对键码与设备无关修饰位、必要时做一次 AX 焦点查询（§3.3）、吞掉或投递合成键、维护 held 集合。**不读剪贴板内容（⌘V 判定只读 `changeCount` 代数）、不取锁、不做文件访问**。
- 合成事件（⌘C、⌥⌘V）经 `CGEventPostToPid` 投给 Finder，创建时打 `kCGEventSourceUserData` 标记；回调看到标记即放行，避免自吞。
- Finder 重启不影响 tap：前台 pid 每次现取，无需重建。

### 3.3 焦点判定（tap 线程内同步查询）

- 只在「键码命中 ⌘X / ⌘V / Esc 且修饰键恰好匹配」时查询一次，其余按键不查。
- 读前台 Finder 的 `AXFocusedUIElement`，再读其 `AXRole` 与 `AXValue` 是否可写；文本 = role ∈ {`AXTextField`、`AXTextArea`、`AXComboBox`、`AXSearchField`} 且 `AXValue` 可写。
- AX messaging timeout 设 0.1 秒（app 元素与焦点元素都设）。`.cannotComplete`（Finder 忙）或任何读取失败一律按「文本」处理，原样放行。
- 依据：做过判定的三个开源实现都在 tap 回调里同步查询（超时 0.1–0.25 秒，`cannotComplete` 按文本放行），没有用 AXObserver 缓存；同步查询没有缓存过期这一类误判，也少一个常驻线程。
- 最坏情况：Finder 出错时单次查询阻塞 ≤0.1 秒；此时前台是 Finder，按键本来就发给 Finder，不影响其它应用。

### 3.4 剪切态：相位 + 剪贴板代数

状态放在一个原子字里（相位 + 剪贴板代数），tap 线程与主线程无锁读写。

| 相位 | 含义 | 进入 | 离开 |
|---|---|---|---|
| Idle | 无剪切 | 初始 / 关闭开关 | ⌘X（非文本焦点）→ Arming |
| Arming | 已发 ⌘C，等剪贴板出现变化（≤2 秒） | ⌘X | 变化且含文件 URL → Armed；变化但不含文件 URL → 继续等待至 2 秒超时（容忍 Finder 多步写入）；超时 → Idle；期间再按 ⌘X → 重新开始 |
| Armed | 已剪切，记录代数 g 与 settle 截止 | Arming 成功 | settle 窗内再变化 → 更新 g（同一次复制的多步写入）；窗外再变化 → 惰性失效；⌘V：g 相符 → 吞掉合成 ⌥⌘V 并回 Idle；不相符 → 回 Idle 放行；Esc → 通知主线程取消并回 Idle；关闭开关 → Idle |

- `before`（发 ⌘C 前的代数）必须在发 ⌘C 之前读，因此「读代数 + 发 ⌘C + 轮询」全部在主线程（`NSPasteboard` 访问统一在主线程）。tap 回调只触发一次「开始剪切」通知。
- 轮询节拍 10ms、上限 2 秒（ahmadawais/cut 的实测取值），仅在 ⌘X 之后进行；空闲期零唤醒。
- settle 窗 0.5 秒（同上实测取值）：Finder 可能分多次写剪贴板（大选择集），窗内变化更新代数而不是作废；窗外变化按「别的复制」处理。
- HUD 在进入 Armed 时显示（首次观察到含文件 URL 的变化），`{n}` 取当时剪贴板里的文件 URL 数。
- 剪切态只能由「合成 ⌘C 给 Finder」产生。CutX 实测：⌥⌘V 只消费 Finder 自己写在剪贴板上的 `com.apple.finder.noderef` 类型，自写文件 URL「看起来对，实际静默无效」——因此不得用本 App「拷贝文件」的实现来 arm。
- ⌘V 的有效性判定在 tap 回调内同步读一次 `changeCount`（单次查询）。该读取的跨线程安全性列 M0（§7）；若不可靠，改为「同步查询主线程 + 50ms 上限」，超时按未剪切放行。
- Esc 在 Arming 期间不处理、原样放行（HUD 出现之前用户尚无「已剪切」可取消）。

### 3.5 键位与重复键

> 2026-12-16 实机修订（见 `2026-12-13-finder-cut-probe-findings.md`）：macOS 27 的 `TISGetInputSourceProperty` 内部断言主队列，非主线程调用 SIGTRAP。改为**主线程预解析键码表**：用 `UCKeyTranslate`（键动作取 `cmdKey`）遍历 0..128 键码，找出 `'x'`/`'v'` 对应的虚拟键码写入原子 `KEY_CUT`/`KEY_PASTE`（布局不可用时回落 ANSI X=0x07/V=0x09；由 `LMGetKbdType` 提供键盘类型），在启动、前台切换与 `kTISNotifySelectedKeyboardInputSourceChanged` 通知时刷新；tap 回调只读原子做键码比较，不调 TIS/UCKeyTranslate。Esc 恒为 0x35。

- 理由：重排布局（Dvorak/Colemak）下 X 不在 0x07；非拉丁布局（俄文、阿拉伯文）下字符不是 x，但 Finder 的快捷键按布局的 Command 层映射——`UCKeyTranslate` 的 cmdKey 动作同时覆盖这两种情形（ahmadawais/cut 已发布的做法）。CutX 的「读物理键」只覆盖非拉丁布局。
- 修饰位只认设备无关位；⌘X / ⌘V 要求恰好只有 ⌘，Esc 要求无修饰键；Caps Lock、fn、小键盘位忽略。带 ⇧/⌥/⌃ 的组合一律放行。
- 只处理首次按下（`kCGKeyboardEventAutorepeat == 0`）。被处理键的自动重复与 keyUp 一并吞掉（held 集合），以免按住 ⌘V 在移动后再粘一份拷贝、按住 ⌘X 反复合成 ⌘C；同一键码出现新的首次按下时重置 held（处理漏掉的 keyUp）。

### 3.6 取消（Esc）

- 仅在 Armed 且焦点非文本时生效。
- tap 回调：通知主线程「取消（期望代数 g）」，事件原样放行。
- 主线程：`changeCount == g` → 清空剪贴板 + HUD「已取消剪切」；否则不动剪贴板（剪切早已被别的复制作废）。
- 清空后 ⌘V 无动作：剪贴板为空，Finder「粘贴」不可用。
- 已知边界：已剪切期间若 Finder 弹着确认对话框，Esc 同时取消剪切并照常传给对话框。

### 3.7 HUD

- 原生 borderless NSWindow（2026-12-16 修订：设计原写 NSPanel；项目实测 NSPanel 构造会丢失 vibrancy 材质，故沿用普通 NSWindow + HUDWindow 材质）：不可成为 key、忽略鼠标事件、不激活 App；HUD 显示期间按键全部照常进 Finder。collectionBehavior `CanJoinAllSpaces | FullScreenAuxiliary | Transient`；普通 NSWindow 无法进入他人全屏 Space，全屏访达下 HUD 可能不显示（已知限制）。
- 文案：
  - 剪切 `已剪切 {n} 个项目 · esc 取消`
  - 取消 `已取消剪切`
- 剪刀图标用 SF Symbols `scissors`。
- 位置：鼠标所在屏水平居中，顶边距可见区顶 110pt（与悬浮条同一锚线）。
- 时序：淡入 150ms，停留 1.2 秒，淡出 250ms。显示中再次剪切则更新文字并重置计时。
- 首次剪切才创建，淡出后释放，隐藏态零常驻。

### 3.8 生命周期

> 2026-12-15 修订：启停入口为 `platform::key_hooks_sync(KeyHookConfig)`（与 ⌘L 锁屏共用），运行期文件 `platform/key_tap_mac.rs`；本节其余语义不变。

- 生效条件 = 开关开启 ∧ 辅助功能已授权。
- 首次成立：解析前台 Finder → 创建会话级 tap（启用位按当前前台决定）→ 注册前台切换观察者 → 持有一个 `userInitiatedAllowingIdleSystemSleep` 的 process activity（cmdX 实测：无界面时 App Nap 会让 tap 回调超时、系统随后禁用 tap）。
- 前台切换：观察者只改 tap 启用位，不重建 tap。
- 关闭开关：禁用 tap（tap 与线程常驻不销毁，同 panel detector 先例——禁用期间系统不投递事件）、清剪切态、结束 process activity、HUD 立即隐藏。
- tap 被系统禁用（回调超时、权限变动）：收到 `tapDisabledBy*` 后立即 `CGEventTapEnable` 重开；失败留痕，功能静默失效，不改设置。
- 授权生效：用户刚在系统设置授权时，运行中的进程能否立即创建 tap 列 M0；不能则 1 秒一次重试（至多 30 秒），仍失败按「重启 App 生效」提示（ahmadawais/cut 的做法是授权后自动重启进程）。
- 授权跃迁监听：除既有 500ms 等待器外，可加 `com.apple.accessibility.api` 分布式通知加速（FinderClip、ahmadawais/cut 均用）。

## 4. 行为契约

前提：开关开启且已授权。只对访达前台时的按键生效（桌面属于 Finder）。

| 按键 | 焦点 | 当前状态 | 结果 |
|---|---|---|---|
| ⌘X（恰好纯 ⌘） | 非文本 | 非 Arming | 吞掉（含重复与 keyUp），合成 ⌘C，开始 Arming |
| ⌘X | 非文本 | Arming | 吞掉，重新开始 Arming |
| ⌘X | 文本 / 未知 | 任意 | 原样放行 |
| ⌘V（恰好纯 ⌘） | 非文本 | Armed 且代数相符 | 吞掉（含重复与 keyUp），合成 ⌥⌘V（移动），回 Idle |
| ⌘V | 非文本 | Armed 但代数不符 | 回 Idle，原样放行（普通粘贴） |
| ⌘V | 非文本 | 非 Armed | 原样放行 |
| ⌘V | 文本 / 未知 | 任意 | 原样放行，剪切态保留 |
| Esc（无修饰键） | 非文本 | Armed | 通知主线程取消，回 Idle；事件原样放行 |
| Esc | 文本 / 未知 | 任意 | 原样放行，剪切态保留 |
| 被处理键的自动重复 | — | — | 吞掉（按住不放不会触发第二次合成键） |
| 其它按键与组合 | | | 原样放行 |

失效规则：

- 已剪切后，剪贴板被任何来源改动（再 ⌘C、别的 App 复制、本 App「拷贝文件」、目录助手跳转时借用剪贴板），剪切态作废；判定是惰性的，在 ⌘V / Esc 时核对代数。
- 已剪切状态下再按 ⌘X，以新的一次为准（重新走 Arming）。
- 按下 ⌘X 后 2 秒内剪贴板没有变化、或变化后不含文件 URL（没选中任何文件），不进入已剪切；HUD 不出现。
- 焦点状态未知时 ⌘X / ⌘V / Esc 一律原样放行。
- 原生 ⌘C → ⌥⌘V 不受本功能影响；Finder 菜单里的「粘贴」条目不受影响。
- Finder 自身缺陷：父目录中展开的子文件夹、标签父目录内粘贴移动失效（原生 ⌘C → ⌥⌘V 同样复现，Command X 官方 FAQ 亦有记载）。

## 5. 设置与权限

- 设置键：`SettingsFile.finder_cut: bool`，默认 false，缺字段按关闭。
- 位置：设置「实验」页第二行，结构同目录助手行（左标签 + 行尾「[当前未授权，点击授权。] [开关]」+ 行下说明）。
- 关→开先弹应用内确认模态（行为说明 + 权限说明，取消 / 启用），确认后才写设置；与目录助手同款，不使用原生 `NSAlert.runModal`。
- 未授权：确认后调用 `AXIsProcessTrustedWithOptions(kAXTrustedCheckOptionPrompt=true)` 注册并打开辅助功能设置页；行尾显示授权链接；授权后按 §3.8 生效。
- 授权等待器与授权跃迁检测泛化为两个功能共用（`refresh_panel_assist_trust_shared` 扩为两个开关的生效条件重算）。
- 托盘待授权项条件扩为「任一依赖辅助功能的功能开启且未授权」；文案按组合：仅目录助手 / 仅 ⌘X 剪切 / 两者都有。（2026-12-15 修订：加入 ⌘L 锁屏 后改为三项通用，见 lock 设计 §3.4。）
- 启动时不弹窗：开关已开但未授权时只挂托盘待授权项与授权监视器。
- 权限入口名称随 macOS 版本变化：26 及更早为「辅助功能」，27.0–27.2 为「设备控制和数据访问」，27.3+ 为「System & App Protection Override」且系统不再自动弹授权（Command X FAQ 记载）。文案沿用项目现有「设备控制和数据访问」；面板深链不变（`…?Privacy_Accessibility`）。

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
| tap 创建失败 | 留痕；自动重试（1 秒一次，至多 30 秒）；仍失败按「重启 App 生效」提示 |
| tap 被系统禁用 | 立即重开；失败留痕，功能静默失效 |
| AX 查询超时（`.cannotComplete`）或读取失败 | 按文本处理，⌘X / ⌘V / Esc 原样放行 |
| 布局读取失败 | 回落 ANSI 键码，留痕 |
| ⌘C 后 2 秒内剪贴板无变化或不含文件 URL | 不进入已剪切，无 HUD |
| 剪贴板被别的复制改动 | ⌘V / Esc 时代数不符 → 退化为普通粘贴 / 不清剪贴板 |
| Finder 重启 | 无需处理：会话级 tap 不受影响，前台 pid 每次现取 |
| 目录助手跳转借用剪贴板 | 代数变化 → 剪切态作废（安全方向） |
| 用户关闭开关 | 禁用 tap（常驻不销毁）、清剪切态、结束 activity；HUD 立即隐藏 |

## 7. 里程碑

### M0 探针（先行）

`MCE_FINDER_CUT_PROBE=1` 启动 dev 构建，日志逐条记录：按键（键码/修饰位/重复位/翻译字符）、焦点 role 与 AX 耗时、剪贴板代数变化时刻、tap 事件类型与启用状态。只验证技术风险点，不接设置开关。结果写入 `docs/superpowers/specs/2026-12-13-finder-cut-probe-findings.md`，任一风险点不可行则回到设计修订。

1. 会话级 tap 能创建；只在 Finder 前台启用后，吞 ⌘X 并合成 ⌘C，剪贴板出现文件 URL。
2. 吞 ⌘V 并合成 ⌥⌘V 被 Finder 当作「移动」（含跨磁盘退化为拷贝、重名冲突弹窗的场景）。
3. 焦点元素 role 矩阵：图标/列表/分栏视图（有无选中）、桌面、重命名框（图标与列表内联）、搜索框、「前往文件夹」、显示简介注释框、废纸篓；`AXValue` 可写判定的稳定性。
4. 同步 AX 查询的耗时分布，以及 Finder 忙碌（大文件复制中）时 `.cannotComplete` 的频率。
5. `UCKeyTranslate`（cmdKey）在 ABC、拼音输入法、Dvorak 三种布局下与 Finder 实际响应的键一致；菜单 AX 属性作为对照记录。
6. `changeCount` 在 tap 线程读取的稳定性（若不可靠改 §3.4 的备选路径）。
7. 全窗隐藏空闲 10 分钟后 tap 是否被禁用/回调变慢；持有与不持有 process activity 的对照。
8. tap 被禁用后 `CGEventTapEnable` 的恢复路径。
9. 多选大量文件（如 1000 项）时剪贴板落地延迟、写入是否分多步（settle 取值依据）。
10. 前台切换「enable/disable」的边界：切到 Finder 后第一次按键是否漏判。
11. 授权生效：运行中的进程获授权后能否直接创建 tap；需要时重试/自动重启的形态。
12. HUD 不抢焦点、观感、多屏定位。

### M1 MVP

运行时（tap + AX + 剪切态 + HUD）+ 设置行与确认/授权流程 + 托盘待授权项 + i18n 中英成对 + 实机验证矩阵。

## 8. 测试

单元（按项目纪律做突变验证）：

- 状态机：`on_cut` / `on_tick` / `on_paste` / `on_escape` 全部转移——2 秒超时、0.5 秒 settle 窗内更新代数与窗外失效、非文件剪贴板、代数不符、Arming 期间重按、Arming 期间 Esc 放行。
- 按键判定：纯 ⌘X 命中；⇧⌘X、⌥⌘X、⌃⌘X、其它键码不命中；Caps Lock / fn 位不影响；Esc 无修饰才命中；布局翻译为纯函数注入（ABC/Dvorak/非拉丁三组映射表）。
- held 集合：被处理键的自动重复与 keyUp 吞掉；新首次按下重置。
- 焦点分类：文本 / 非文本 / 未知（`.cannotComplete`）三态下的三个按键决策。
- HUD 时序（淡入/停留/淡出/显示中重置）与文案格式。
- 设置：`finder_cut` 默认关闭、往返、缺字段；实验页两行布局、说明与授权链接；关→开才弹确认；保存失败回滚。
- 托盘待授权项条件与文案组合。
- i18n 中英成对（既有测试自动覆盖）。

实机矩阵（M1 验收）：

- 视图：图标 / 列表 / 分栏 / 桌面 / 废纸篓。
- 文本框：重命名（图标、列表内联）、搜索框、「前往文件夹」、显示简介注释。
- 流程：剪切 → 同窗移动、跨窗移动、跨磁盘（原生拷贝语义）；剪切后再 ⌘C（退化为拷贝）；连续两次 ⌘X；按住 ⌘X / ⌘V 不产生重复动作；剪切后无选中再 ⌘X；Esc 取消后 ⌘V 无动作；已剪切后 ⌘Z 撤销。
- 开关：运行期开/关即时生效；未授权不生效；授权生效路径按 M0 结论验收；Finder 重启后照常工作。
- 资源：空闲 CPU 0%（非 Finder 前台时 tap 不唤醒）；隐藏态常驻内存不增；HUD 不影响 Finder 键盘焦点。

三门禁全绿前置：`fmt --check && clippy -D warnings && test`。

## 9. 二期候选（不进本次）

- 打开/存储面板、第三方文件管理器（应用名单 + 各自「移动」快捷键）。
- 本 App 结果窗口里的 ⌘X 剪切。
- 剪切态常驻指示（托盘/菜单栏；Cut、CutX、ahmadawais/cut 均有状态图标）。
- 多个剪贴板栈（连续剪切多项后逐个粘贴）。
- 菜单栏「取消剪切」入口（ahmadawais/cut 有；本版只有 Esc）。

## 10. 文档同步

- `docs/architecture.md`「v2.0 增补」段落后增补「访达 ⌘X 剪切」小节（实现态摘要）。
- `README.md` / `README.zh-CN.md` 特性列表加一条（发版时）。
- `docs/usage.md` 不涉及（纯 GUI 行为）。

## 11. 同类实现调研（2026-12-13）

Sindre Sorhus 的 Command X 闭源（`sindresorhus/Command-X` 不存在），但其 FAQ 公开了机制与限制；同一机制有五个开源实现，逐一读过源码：

| 项目 | 许可 | 截获 | 键位 | 文本焦点判定 | 剪切态校验 | 取消 | 反馈 |
|---|---|---|---|---|---|---|---|
| [ahmadawais/cut](https://github.com/ahmadawais/cut) | MIT | 会话级 tap，仅在 Finder/ForkLift 前台启用 | `UCKeyTranslate`（cmdKey）逐键翻译 | AX role + `AXValue` 可写，回调内同步查 | changeCount 代际：copying 2s 超时、armed 后 0.5s settle | 菜单「Cancel Cut」 | 音效 + 菜单栏图标 |
| [YONN2222/cmdX](https://github.com/YONN2222/cmdX) | MIT | 会话级 tap，常开 | 硬编码键码 | AX role + `AXValue` 可写，回调内同步查（0.1s） | `before + 1` 代数 | ⌘C 显式取消 | 音效 |
| [flewgg/Shear](https://github.com/flewgg/Shear) | GPL-3 | 会话级 tap，常开 | 硬编码键码 | 无（默认用 ⌃X 避开文本框） | 仅布尔状态，不校验剪贴板 | ⌘C | 无 |
| [helalrules7/cutx](https://github.com/helalrules7/cutx) | MIT | 会话级 tap，回调只判定，动作全部 dispatch 主队列 | 硬编码键码（非拉丁布局按物理键） | 读 AX 窗口/选中 | 文件 URL + `armedChangeCount`，粘贴前必须核对 | 菜单 Clear | HUD + 菜单栏徽标 |
| [Wcowin/Mac-Finder-Clipboard](https://github.com/Wcowin/Mac-Finder-Clipboard) | MIT | 会话级 tap，常开 | 硬编码键码 | AX `AXSelectedTextAttribute` 可用性 | 不校验，仅 1–30 分钟超时 | Esc（吞掉） | 系统通知 |

据此对设计做了的修订（均已并入上文）：

1. tap 从「按 pid 优先」改为会话级 + 前台启停（五个实现无一使用按 pid 的 tap）。
2. 去掉 AX 观察者线程，焦点在 tap 线程内同步查询（三个实现的做法；消除缓存过期类误判）。
3. 键位改为逐键 `UCKeyTranslate`（cmdKey）翻译，ANSI 回退；菜单 AX 降为 M0 对照。
4. 被处理键的自动重复与 keyUp 用 held 集合吞掉（防止按住 ⌘V 二次拷贝、按住 ⌘X 反复合成）。
5. 时序取实测值：copying 超时 2 秒、settle 窗 0.5 秒。
6. App Nap 对策从 M0 项变为默认实现（process activity）。
7. M0 增加「授权生效」与「前台切换 enable 边界」两项。
8. 写入约束：剪切态只能来自合成 ⌘C（`com.apple.finder.noderef` 只由 Finder 写）。
9. 已知限制补充：Finder 展开子文件夹/标签父目录粘贴失效；权限入口名称随 macOS 版本变化。
