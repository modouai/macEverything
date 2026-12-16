# ⌘L 锁屏 M0 探针实机结论

- 日期：2026-12-16
- 环境：macOS 27.0 (26A428)，Apple Silicon，dev 构建 `target/debug/macEverything-app`，`MCE_LOCK_SCREEN_PROBE=1`（排除名单项改用产品模式启动）
- 日志：`/tmp/mce-lock-probe.log`（`MCE_APP_LOG`）；排除名单项为产品模式隔离 HOME `/tmp/mce-lock-product-home` 的 `MCE_APP_LOG`
- 结论：核心链路通过；`SACLockScreenImmediate` 返回 0 = 成功与设计一致，设计文档无需修订；过程中发现并修复一个 tap 禁用事件风暴 bug（`7e849b8`）

## 结论表

| # | 探针项 | 结果 | 证据（日志节选） |
|---|---|---|---|
| 1 | `SACLockScreenImmediate` 在 macOS 27 实机锁屏 | ✅ | 启动命令 `HOME=/tmp/mce-lock-probe-home2 MCE_APP_LOG=/tmp/mce-lock-probe.log MCE_LOCK_SCREEN_PROBE=1 ./target/debug/macEverything-app`；`key-tap: sync cut=false lock=true excluded=0` → `key-tap: 事件 tap 已创建`；`finder-cut 探针: keymap cut=7 paste=9 lock=37`；`finder-cut 探针: keyDown code=37 flags=0x100108 auto=false kind=Lock keymap=(7,9,37) focus=- pbgen=1717 ax=87.625µs` → `key-tap: ⌘L → 锁屏` → `key-tap: 锁屏(SACLockScreenImmediate)`；用户确认屏幕锁定。返回值语义 0 = 成功已确认 |
| 2 | `MCE_LOCK_FORCE_SYNTH=1` 回退合成 `⌃⌘Q` | ✅ | 带 `MCE_LOCK_FORCE_SYNTH=1` 重启：`keyDown code=37 … kind=Lock` → `key-tap: ⌘L → 锁屏` → `key-tap: 锁屏(合成 ⌃⌘Q)`；默认系统锁屏快捷键下用户确认屏幕锁定 |
| 3 | 排除名单生效 | ✅ | 产品模式（未设探针环境变量）隔离 HOME：`settings.toml` 写 `lock_screen = true` 与 `[[lock_screen_excluded]] bundle_id = "com.apple.Safari" name = "Safari"`；启动日志 `key-tap: sync cut=false lock=true excluded=1` → `key-tap: 事件 tap 已创建`；TextEdit 内多次 `⌘L → 锁屏` → `锁屏(SACLockScreenImmediate)`；切到 Safari 时两次 `key-tap: tap 被系统禁用,保持停用`，Safari 内按 ⌘L 不锁屏、行为原生（用户确认）；切回 TextEdit 立即恢复启用并锁屏 |
| 4 | 前台切换 `FRONT_EXCLUDED` 双向同步（M0 项 5） | ✅ | 同 #3：未排除（TextEdit）→ 排除（Safari）→ 未排除（TextEdit）来回切换，⌘L 行为随前台即时跟随 |
| 5 | tap 全局启用空闲 CPU | ✅ | 锁屏开启（探针，全局 tap），数秒内多次采样 `ps -o %cpu -p <pid>`：0.0% |

## 实机发现并修复的 bug：tap 禁用事件风暴

- 现象：首次运行探针时先仅开锁屏，随后设置同步切到仅开剪切：`key-tap: sync cut=true lock=false excluded=0`，且前台不是访达。日志 `key-tap: tap 被系统禁用,已重算启用位` 在 40 分钟内重复约 8600 万行，stderr 达 5.3GB，形成无限事件风暴。
- 根因：`tap_callback` 收到 `tapDisabledBy*` 后调用 `apply_tap_state()`；当 `want=false` 时对已被系统禁用的 tap 再次调用 `CGEventTapEnable(false)`，持续重触发 `tapDisabledByUserInput`。
- 修复（`7e849b8`）：用 `TAP_ENABLED: Cell<bool>` 跟踪 tap 实际启用状态，仅在状态跃迁时调用 `tap.enable(...)`（`enable_transition` 纯辅助函数 + 单元测试）；禁用回调在 `want=false` 时不再重复 `enable(false)`，只记一次 `tap 被系统禁用,保持停用`，`want=true` 时立即重开并记 `tap 被系统禁用,已重开`。
- 复测：SAC、回退、排除名单三项重跑日志共约 136 行，无风暴。

## 观察与遗留

- 设计/探针偏差：探针模式（`MCE_LOCK_SCREEN_PROBE=1`）传空排除名单；排除名单验证改用产品模式启动 + `settings.toml`（未改实现）。
- 未实测：
  - 设置页运行期开关关→开即时生效
  - 未授权路径：`MCE_FORCE_UNTRUSTED=1` 行尾授权链接显示与运行中授权后免重启生效
  - 10 分钟 App Nap 浸泡（本次仅 0% CPU 数秒采样，部分覆盖）
  - Electron 应用与 Notes（走通用路径，未单独记录）
  - 访达加入排除名单后 ⌘L 制作替身
