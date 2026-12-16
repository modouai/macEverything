# 访达 ⌘X 剪切 M0 探针实机结论

- 日期：2026-12-16
- 环境：macOS 27.0 (26A428)，Apple Silicon，dev 构建 `target/debug/macEverything-app`，`MCE_FINDER_CUT_PROBE=1`
- 日志：`/tmp/mce-probe.log`（`MCE_APP_LOG`），探针同时打印到 stderr
- 结论：核心链路通过；过程中发现并修复两个实机 bug（均已提交为独立修复提交）

## 结论表

| # | 探针项 | 结果 | 证据（日志节选） |
|---|---|---|---|
| 1 | 会话级 tap 创建；⌘X 吞掉并合成 ⌘C，剪贴板出现文件 URL | ✅ | `finder-cut: 事件 tap 已创建(仅访达前台时启用)`；`keyDown code=7 … kind=Cut … focus=NonText` → `⌘X → ⌘C(代数 1664)` → `已剪切 1 项` |
| 2 | ⌘V 合成 ⌥⌘V，Finder 执行移动 | ✅ | `keyDown code=9 … kind=Paste … focus=NonText` → `⌘V → ⌥⌘V(移动)`（多次；用户确认文件移动成功） |
| 3 | 焦点 role 矩阵 | ✅（核心两类） | 文本框（重命名/搜索框/前往文件夹）：`focus role=Some("AXTextField") settable=true` → `focus=Text`，无 `⌘X → ⌘C` / `⌘V → ⌥⌘V`，原生剪切/粘贴正常；文件视图/桌面：`focus=NonText` → 接管。图标/列表/分栏、废纸篓未逐一记录，但均落在同一 `NonText` 路径 |
| 4 | 同步 AX 查询耗时 / `.cannotComplete` | ✅ | 常规 `ax=0.2~2ms`；Finder 忙时（按键自动重复爆发期间）出现 `focus read failed reason=copy_attr err=-25204 attr=AXFocusedUIElement pid=1057`，按文本放行，单次约 100ms 超时（0.1s messaging timeout 生效） |
| 5 | 键位翻译（ABC/拼音/Dvorak） | ✅（默认布局）；Dvorak 未实测 | 启动即输出 `keymap cut=7 paste=9`，前台切换/输入源变更时刷新；Dvorak 仅在单测 `keymap_from_translator_layout_and_fallback` 覆盖，未切换实机布局 |
| 6 | `changeCount` 在 tap 线程读取稳定 | ✅ | 全程在 tap 线程读 `pbgen=`（1671→1679 递增），无崩溃；macOS 27 上 NSPasteboard.changeCount 非主线程可读 |
| 7 | 全窗隐藏空闲 10 分钟后仍即时生效 | ⏳ 未测（记录时运行约 7 分钟） | 探针运行至 400s 无异常；10 分钟浸泡留到后续验收 |
| 8 | tap 被系统禁用后重开 | ✅（自身启停路径） | 离开访达时自身 disable 触发 `tapDisabledByUserInput` → `tap 被系统禁用,已重开`（apply_tap_state 重算后保持禁用）；系统超时禁用未单独触发 |
| 9 | 多选大量文件落地延迟 | ✅ | 84 项：`⌘X → ⌘C(代数 1679)` 到 `已剪切 84 项` 约 142ms；1000 项未测 |
| 10 | 前台切换 enable 边界 | ✅ | 切回访达后第一次按键即被接管（`keyDown code=7 … focus=NonText`） |
| 11 | 授权生效（运行中进程获授权后建 tap） | ⏳ 未测（本次启动前已授权） | 启动后首次切访达即 `事件 tap 已创建`；运行中再授权路径由重试逻辑保障，未实机演练 |
| 12 | 不选中文件 ⌘X 不 arm；⌘C 文字后普通粘贴 | ✅ | 无选中：`⌘X → ⌘C(代数 1677)` 后无 `已剪切`，随后的 ⌘V 无 `⌘V → ⌥⌘V`；文本框内 ⌘C/⌘V 走 `focus=Text` 原样放行 |

附加验证（源自实机操作）：Esc 取消 → `Esc 取消剪切` + `剪切已取消,剪贴板已清空`，随后 ⌘V 无移动；按住 ⌘X/⌘V 自动重复事件全部被吞（无重复 `⌘X → ⌘C` / `⌘V → ⌥⌘V`）；连续两次 ⌘X 第二次以新剪切为准；剪切后再 ⌘C（代数变化）退化为普通粘贴。

## 实机发现并修复的两个 bug

1. **TIS API 必须在主线程调用（macOS 27）**
   - 现象：切到访达首次按键，`finder-cut-tap` 线程 SIGTRAP；栈 `tap_callback → probe_log → translate_char → TISGetInputSourceProperty → islGetInputSourceListWithAdditions → dispatch_assert_queue`。
   - 修复（`db0b687`）：布局翻译移到主线程预解析 `KeyMap{cut,paste}`（`finder_cut::keymap_from_translator`）写入 `KEY_CUT`/`KEY_PASTE` 原子；tap 线程只做 `classify_keycode` 键码比较；`refresh_keymap()` 在启动、前台切换、`kTISNotifySelectedKeyboardInputSourceChanged` 分布式通知时刷新（`LMGetKbdType()` 提供键盘类型）。设计 §3.5「逐键 UCKeyTranslate」修订为「主线程预解析键码表」。

2. **焦点属性名错误**
   - 现象：所有按键 `focus=Text` 无 role 日志，全部放行。
   - 根因：`ax_ffi::attr::FOCUSED_ELEMENT = "AXFocusedElement"`；HIServices 应用元素上的正确属性是 `kAXFocusedUIElementAttribute = "AXFocusedUIElement"`，`copy_attr` 返回属性不支持，按设计回落文本。
   - 修复（`6070a4a`）：新增 `attr::FOCUSED_UI_ELEMENT = "AXFocusedUIElement"` 并在 `focus_kind` 使用；补探针诊断日志（pid/app_element/copy_attr 失败原因与错误码）。

## 观察与遗留

- 探针的 `probe_log` 在按键自动重复时也会做一次 AX 焦点查询（探针专属；产品路径 `PROBE=false` 不执行），曾放大为连续 ~100ms 的 `-25204` 超时；不影响产品路径。
- 切离访达时我们主动 `tap.enable(false)` 会收到 `tapDisabledByUserInput`，日志「tap 被系统禁用,已重开」措辞误导（实际按 want 保持禁用），后续清理日志文案。
- 实机未覆盖：Dvorak/Colemak 布局、App Nap 10 分钟浸泡、运行中首次授权、1000 项大选择集、跨磁盘/重名冲突弹窗。前两项列入 Task 12 验收矩阵。
- 设计/实现偏差：设计 §3.5 原写「逐键 UCKeyTranslate 翻译」；实机证明 TIS 查询只能在主线程，实现改为主线程预解析键码表，tap 回调只读原子。
