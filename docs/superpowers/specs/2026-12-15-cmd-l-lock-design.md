# ⌘L 锁屏设计

- 日期：2026-12-15
- 状态：已确认，进入实现计划
- 范围：app 新增全局 ⌘L 锁屏 + 可编辑排除应用名单；与访达 ⌘X 剪切共用事件 tap 运行时
- 功能代号：cmd-l-lock
- 前置设计：`docs/superpowers/specs/2026-12-13-finder-cut-design.md`

## 1. 背景

Windows 习惯 `Win+L` 锁屏，macOS 默认锁屏快捷键是 `⌃⌘Q`（系统设置可改）。期望：在任意应用按 `⌘L` 立即锁屏，且不影响常用它在原生里有含义的应用（浏览器 ⌘L 聚焦地址栏、访达 ⌘L 制作替身）——这些应用可加入**排除名单**。

技术边界（2026-12-15 在本机 macOS 27.0 探测）：

- `CGSession -suspend` 已不存在（`/System/Library/CoreServices/Menu Extras/User.menu/...` 无该文件）。
- 没有公开 API 能立即锁屏。
- 私有 API `SACLockScreenImmediate`（`/System/Library/PrivateFrameworks/login.framework/login`）在 macOS 27 的 dyld shared cache 中仍可经 `dlopen` + `dlsym` 加载（Python ctypes 已确认符号存在）；调用效果留 M0 实机验证。
- 回退路径：合成系统「锁定屏幕」快捷键 `⌃⌘Q`（CGEventPost HID，键码 Q=0x0C，flags ⌘⌃）。若用户改过系统锁屏快捷键则可能失效，仅作回退。
- 已与 `⌘X 剪切` 共用「辅助功能」权限（事件 tap）；本功能本身不新增权限。

## 2. 目标与非目标

### 目标

1. 任意应用（排除名单外）按 `⌘L`（恰好纯 ⌘、非自动重复）立即锁屏，按键被吞掉。
2. 排除名单按 bundle ID 精确匹配，默认空；设置页可添加 `.app`、移除。
3. 实验页新增第三行「⌘L 锁屏」独立开关（默认关闭），复用确认模态、授权引导、托盘待授权项。
4. 与 `⌘X 剪切` 共用同一个会话级事件 tap 运行时与 held 集合；两项都关闭时 tap 禁用、零唤醒。
5. 锁屏触发优先私有 API，不可用/失败回退合成 `⌃⌘Q`。

### 非目标

- 自定义锁屏组合键（固定 ⌘L）；改写系统锁屏快捷键。
- 区分文本焦点（全局锁屏一视同仁；与 ⌘X 剪切的焦点判定不同）。
- 睡眠/屏保设置、锁屏状态检测、锁屏后自动动作。
- 排除名单的云同步或自动识别浏览器（默认空，用户自行添加）。

## 3. 总体方案

### 3.1 触发锁屏

```
⌘L（command_only，排除名单外）→ tap 回调吞掉按键 → 主队列 lock_now()
  → dlopen login.framework + dlsym SACLockScreenImmediate() == 0 → 完成
  → 符号缺失 / 返回非 0 / MCE_LOCK_FORCE_SYNTH=1 → 合成 ⌃⌘Q（CGEventPost HID）
```

- 私有 API 只在主线程调用（不在 tap 回调内：避免未知阻塞拖慢键盘事件分发）。
- `SACLockScreenImmediate` 返回 `int`，按 `0 = 成功` 处理；M0 实机确认返回值语义（若与实测不符，改判定条件）。
- 诊断开关 `MCE_LOCK_FORCE_SYNTH=1` 强制走回退路径（M0 验证回退用）。
- 锁屏动作无需剪贴板/HUD/状态机；触发后 held 集合仍吞掉原按键的 keyUp 与自动重复。

### 3.2 共用事件 tap 运行时

`finder_cut_mac.rs` 改名 `key_tap_mac.rs`（`git mv`），承载两项功能共用的单一会话级 tap：

- 配置（主线程经 `platform::key_hooks_sync(KeyHookConfig)` 一次写入，幂等）：

  ```rust
  pub struct KeyHookConfig {
      pub finder_cut: bool,
      pub lock_screen: bool,
      pub lock_excluded: Vec<String>, // bundle IDs
  }
  ```

- 运行时状态：
  - 原子：`FINDER_CUT_ENABLED`、`LOCK_ENABLED`、`FRONT_FINDER`、`FRONT_PID`、`FRONT_EXCLUDED`（当前前台是否在锁屏排除名单）、`PHASE`、`ARM_SEQ`、`STARTED`、`TAP_OK`。
  - 主线程 thread_local：`LOCK_EXCLUDED: RefCell<HashSet<String>>`、`FRONT_OBSERVER`、`ACTIVITY`、`CHAIN`、`HUD`、`HUD_SEQ`。
  - tap 线程 thread_local：`TAP`、`HELD`、`SOURCE`。
- **tap 启用条件**：`want = (FINDER_CUT_ENABLED && FRONT_FINDER) || (LOCK_ENABLED && !FRONT_EXCLUDED)`。任一功能开启时创建 tap（只创建一次，挂在 tap 线程 runloop）；`want=false` 时 `CGEventTapEnable(false)`，系统不投递事件 → 零唤醒。
- **前台变化**（NSWorkspace 激活通知）与**配置/排除名单变化**（`key_hooks_sync`）都走主线程 `note_frontmost()`：读 `frontmostApplication` 的 pid 与 bundle ID，计算 `is_finder` 与 `excluded`（`lock_screen::is_excluded`），写原子，再 `signal_tap_thread()` 让 tap 线程重算启用位。
- **tap 回调顺序**（便宜优先）：
  1. `tapDisabledBy*` → `apply_tap_state()` 重算（启用位仍需要则重开）。
  2. 两项功能都关 → 放行。
  3. 自产事件标记 → 放行。
  4. 探针日志（如开）。
  5. keyDown → `on_key_down`；keyUp → `on_key_up`；其它放行。
- **`on_key_down`**（相对 finder-cut 的改动）：
  1. held 集合处理自动重复 / 漏掉的 keyUp / 新首次按下（同前）。
  2. `mods` 判定：
     - `command_only`：布局翻译得 `kind`。若 `lock_screen::lock_trigger(kind, mods, LOCK_ENABLED, FRONT_EXCLUDED)` 为真 → 吞掉（held）+ 主队列 `lock_now()`；否则仅当 `FINDER_CUT_ENABLED && FRONT_FINDER` 且 `kind ∈ {Cut, Paste}` 时走 ⌘X 剪切路径；其余放行。
     - `bare`：仅 `Esc` 且 `FINDER_CUT_ENABLED && FRONT_FINDER` 时走 ⌘X 剪切 Esc 路径；其余放行。
     - 其它修饰组合：放行。
  3. 锁屏路径**不做 AX 焦点查询**（全局锁屏与焦点无关）。
- `PHASE` / arming / HUD / `cancel_if_current` 等 ⌘X 剪切逻辑保持不变；`key_hooks_sync` 在全部功能关闭时清 `PHASE`、`ARM_SEQ`、`CHAIN`、隐藏 HUD、结束 App Nap activity。
- 前台观察者与 process activity 由两项功能共用：任一功能开启时持 `userInitiatedAllowingIdleSystemSleep`；全部关闭时结束。

### 3.3 纯逻辑 `platform/lock_screen.rs`

- `lock_trigger(kind, mods, lock_enabled, front_excluded) -> bool`：`lock_enabled && !front_excluded && kind == KeyKind::Lock && mods.command_only()`。
- `is_excluded(list: &[ExcludedApp], bundle_id: Option<&str>) -> bool`：精确匹配；`None` 不排除。
- `add_excluded(list, app) -> bool`：空 bundle ID 或已存在（按 bundle_id）→ 不加入返回 false。
- `remove_excluded(list, bundle_id) -> bool`。
- `requires_confirm(current, requested) -> bool`：`requested && !current`。
- `finder_cut::classify_key` 增加 `KeyKind::Lock`：`Some('l')` 或 ANSI 回退键码 `KEY_L_ANSI = 0x25`（其他布局翻译优先级同 x/v）。
- `ExcludedApp { bundle_id: String, name: String }` 定义在 `settings.rs`（serde 序列化），`lock_screen.rs` 引用。

### 3.4 设置与 UI

- `SettingsFile` 新增：
  - `lock_screen: bool`，默认 `false`，缺字段按关闭；
  - `lock_screen_excluded: Vec<ExcludedApp>`，默认空；
  - TOML 形态：`lock_screen = true` + `[[lock_screen_excluded]]`（`bundle_id`、`name`）。
- 实验页第三行「⌘L 锁屏」：结构同前两行（左标签 + 覆盖链接 + 开关 + 常驻说明）；关→开先弹确认模态（复用泛化的 `draw_enable_modal`，独立 id `lock-screen-enable-prompt`）；未授权同款授权引导。
- 实验页新增「排除应用」卡片：
  - 首行：分组标题「排除应用」+ 右侧「＋ 添加应用…」按钮。
  - 列表行为应用名（左）与移除 ×（右）；空态「未排除任何应用」。
  - 列表常显（开关关闭也可编辑）。
  - 「＋ 添加应用…」→ 平台函数 `pick_application() -> Option<ExcludedApp>`：`NSOpenPanel` 单选 `.app`（`allowedContentTypes = [UTTypeApplication]`），读 `NSBundle.bundleIdentifier` 与文件名（去 `.app`）；取消 / 无 bundle ID → None，留痕。
  - 重复 bundle ID 不重复添加（纯逻辑去重）；添加/移除后写盘并触发运行时同步。
- 托盘待授权项条件扩为三项：`(save_panel_assist || finder_cut || lock_screen) && !trusted`；文案：仅一项待办用各自文案（目录助手/⌘X 剪切/⌘L 锁屏），≥2 项用 `i18n::format::tray_auth_pending(n)`（`{n} 项功能待授权…` / `{n} features need permission…`）。`relabel` 按已存的三项条件重算文案。
- 运行期同步：
  - `Shared` 新增 `lock_screen_enabled: bool`；把 finder-cut 的 `finder_cut_sync_pending` 泛化为 `key_hooks_sync_pending: bool`（`apply_finder_cut` / `refresh_panel_assist_trust_shared` / `logic` 全部改走它）。
  - `logic` 消费 pending → `platform::key_hooks_sync(KeyHookConfig { finder_cut, lock_screen, lock_excluded })`。
  - `App::new` 首次按设置与授权同步一次（任一开启才 spawn tap 线程）。
  - 授权跃迁重算三项 `*_enabled` 并置 pending。
- 授权、等待器 `spawn_panel_trust_watcher`、`panel_assist_trusted`（含 `MCE_FORCE_UNTRUSTED`）共用。

### 3.5 错误处理

| 情形 | 处理 |
|---|---|
| `SACLockScreenImmediate` 符号缺失 / 返回非 0 | 回退合成 `⌃⌘Q`，留痕；`MCE_LOCK_FORCE_SYNTH=1` 可强制回退 |
| 前台 bundle ID 读不到 | 按未排除处理（仍锁屏） |
| 添加应用取消 / 选到非 bundle / 无 bundle ID | 不添加，留痕 |
| 重复添加同一 bundle ID | 忽略（不改名） |
| 添加应用时排除名单写盘失败 | 内联错误 `SettingsError::SaveFailed`，列表不回滚（同其它设置） |
| 关闭开关 / 授权撤销 | `key_hooks_sync` 重算启用位；不再拦截 ⌘L |
| tap 被系统禁用 | 同 finder-cut：`tapDisabledBy*` → `apply_tap_state()` |

## 4. 行为契约

前提：`lock_screen` 开启 ∧ 辅助功能已授权。

| 按键 | 前台应用 | 结果 |
|---|---|---|
| ⌘L（恰好纯 ⌘） | 不在排除名单 | 吞掉（含重复与 keyUp），锁屏 |
| ⌘L | 在排除名单 | 原样放行，不锁屏 |
| ⇧⌘L / ⌥⌘L / ⌃⌘L / 无修饰 L | 任意 | 原样放行 |
| ⌘L 自动重复（按住） | — | 吞掉，不重复触发 |
| 其它按键 | 任意 | 按 finder-cut 契约或放行 |

- 与焦点是否文本无关。
- 非访达前台时，⌘X/⌘V/Esc 不被 ⌘L 锁屏运行时拦截（仍按 finder-cut：仅访达前台生效）。
- 关闭 `lock_screen` 后 ⌘L 立即恢复原生（浏览器地址栏、访达制作替身等）。
- 排除名单与 `finder_cut` 互相独立：排除 Finder 只影响锁屏，不影响 ⌘X 剪切。

## 5. 文案（中 / 英）

| 用途 | 中文 | English |
|---|---|---|
| 行标签 | ⌘L 锁屏 | ⌘L Lock Screen |
| 行说明 | 全局：按 ⌘L 立即锁定屏幕。排除名单里的应用保留原生 ⌘L。 | System-wide: press ⌘L to lock the screen immediately. Apps in the exclusion list keep their native ⌘L. |
| 确认标题 | 开启 ⌘L 锁屏？ | Enable ⌘L Lock Screen? |
| 确认正文 | 开启后，在任意应用里按 ⌘L 都会锁定屏幕并拦截该按键；浏览器、访达等原生 ⌘L 也会被替换，如需保留请把它们加入排除名单。需要「设备控制和数据访问」权限，可在系统设置 → 隐私与安全性 → 设备控制和数据访问中随时关闭。 | Once enabled, ⌘L locks the screen in any app and is intercepted (native ⌘L in browsers and Finder is replaced too; add them to the exclusion list to keep it). Requires "Device Control and Data Access" permission; you can turn it off in System Settings → Privacy & Security → Device Control and Data Access. |
| 排除应用分组 | 排除应用 | Excluded Apps |
| 添加应用按钮 | ＋ 添加应用… | Add App… |
| 空态 | 未排除任何应用 | No excluded apps |
| 托盘待授权（仅本功能） | ⌘L 锁屏待授权… | Lock Screen Needs Permission… |
| 托盘待授权（≥2 项） | {n} 项功能待授权… | {n} features need permission… |

## 6. 测试

单元（突变验证）：

- `classify_key`：`Some('l')` → Lock；ANSI 回退 `KEY_L_ANSI` → Lock；Dvorak（物理键打别的字符）不命中；其它键不受影响。
- `lock_trigger` 矩阵：开关、排除、修饰键、键种。
- 排除名单：添加、重复去重、空 bundle ID 拒绝、精确匹配（`com.apple.Safari.helper` 不命中）、`None` 不排除、移除。
- `requires_confirm`：仅关→开。
- 设置：`lock_screen` 默认关闭、缺字段、`lock_screen_excluded` 往返；旧设置文件缺字段默认。
- 设置视图：实验页三行；排除应用分组空态/行渲染；授权链接隔离；确认模态渲染。
- 托盘 `auth_label` 三条件组合：单项文案 / 2 项 / 3 项 / 无。
- i18n 占位符成对（catalog 自动校验）+ `tray_auth_pending(n)` 中英格式。

M0 实机（在 finder-cut M0 探针基础上新增，`MCE_LOCK_SCREEN_PROBE=1`）：

1. `SACLockScreenImmediate` 在 macOS 27 实机确实锁屏；记录返回值。
2. `MCE_LOCK_FORCE_SYNTH=1` 时合成 `⌃⌘Q` 确实锁屏（系统锁屏快捷键为默认设置时）。
3. 排除名单生效：把 Safari 加入后 Safari 里 ⌘L 聚焦地址栏且不锁屏；其他应用（访达、TextEdit、Terminal）锁屏。
4. tap 全局启用空闲 CPU 0%（lock 开、不在访达前台）。
5. 切前台时 `FRONT_EXCLUDED` 同步（在排除与未排除应用间快速切换，⌘L 行为跟随）。

实机矩阵（验收）：

- 各应用（Finder、TextEdit、Notes、Terminal、一个 Electron 应用）⌘L 锁屏；按住不重复；⇧⌘L 等不改写。
- 排除应用原样（Safari 地址栏、访达制作替身）。
- 运行期关→开即时生效；关后 ⌘L 立即原生；未授权不生效且行尾链接；授权后免重启生效。
- 与 ⌘X 剪切同时开启互不干扰（访达里 ⌘X/⌘V/Esc 正常，⌘L 锁屏）。

## 7. 文档同步

- `docs/architecture.md`：「访达 ⌘X 剪切」小节后补「⌘L 锁屏」摘要（共享 `key_tap_mac` 运行时）。
- `README.md` / `README.zh-CN.md` 特性列表补一条。
- `docs/superpowers/specs/2026-12-13-finder-cut-design.md` §3.2/§3.8 补注：运行时已改名 `key_tap_mac` 且与 ⌘L 锁屏共用（见本文档）。

## 8. 已知限制 / 二期

- 依赖私有 API 优先（不可用时回退合成系统快捷键，用户改过系统锁屏快捷键会失效）。
- 排除名单按 bundle ID，无通配；同一个 bundle 的多个副本一起生效。
- 锁屏无确认/提示（锁屏本身就是反馈）。
- 无法为不同应用设置不同锁屏键。
- 前台切换依赖 `NSWorkspace` 激活通知更新原子缓存（`FRONT_PID`/`FRONT_FINDER`/`FRONT_EXCLUDED`）；通知到达前的极短窗口可能沿用上一次前台判定（未在每次按键事件上复核）。
