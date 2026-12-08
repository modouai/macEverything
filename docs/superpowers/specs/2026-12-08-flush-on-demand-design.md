# 取消定时落盘（flush-on-demand）设计

- 日期：2026-12-08
- 状态：已确认（用户 2026-12-08 选定：取消定时落盘 + 会话标记 + SIGTERM 走 stop 流程）
- 范围：`crates/cli/src/daemon.rs`（`serve` / `cold_start` / `should_flush` / `dispatch` 的 Stop 分支）、新增 `crates/cli/src/daemon/session.rs` 与 `crates/cli/src/daemon/shutdown.rs`、`crates/client`（`DaemonPaths` 新增标记路径）、进程级测试、v1-core 规格 / 架构 / 使用文档。引擎、协议、GUI 无改动
- 功能代号：flush-on-demand

## 1. 背景与依据

2026-12-08 实机取数（daemon pid 82335，运行 49.6 小时，索引 135 万条 / 148.8 MB）：

- 进程累计写入 94.4 GB：定时触发的合并落盘 300 次、89.3 GB；重扫收尾 2 次、0.6 GB；卷挂载/卸载 5 次、1.5 GB；启动 1 次、0.3 GB；重扫与卷索引产物、日志 2.7 GB。
- 合并落盘每 120 秒一次。`should_flush` 的条件是 `dirty != 0 && 距上次落盘 ≥ 120s`，相邻间隔 296 个中 201 个恰为 120 秒。
- 单次合并落盘 297.5 MB（`proc_pid_rusage` 100ms 采样，约 0.3 秒，磁盘读取 0）。`write_stream_atomic` 先写 5 个溢写文件，`assemble_streamed` 再读回拼接，同一份索引写两遍。调整顺序或去掉 `sync_all` 不减少物理写入：`/tmp` 复刻实验中现状 311 MB，先删溢写文件再 sync 312–313 MB，仅 fsync 310 MB，不 sync 312 MB。

定时落盘只服务一个目的：缩短异常退出后的重放窗口。daemon 没有注册 SIGTERM/SIGINT 处理，`kill`、注销、崩溃都不做最终落盘，恢复靠重放。异常退出的恢复改为全量重扫后（本机一次 8.7 秒，135 万条，重扫期间旧索引可查），定时落盘没有剩余职责：未合并增量的大小由 `OVERLAY_FLUSH_ENTRIES` / `OVERLAY_FLUSH_BYTES` 约束。

`tech.md`「落盘节流」一段写有「SIGTERM 走同路径兜底」，代码未实现（`crates/cli/src` 只重置了 SIGPIPE）。本设计一并补上。

## 2. 目标与非目标

### 目标

1. 运行期不按时间落盘。落盘只由累计变更、增量规模、stop、终止信号、重扫收尾、卷挂载卸载、启动补放完成触发。
2. 上次会话异常退出（崩溃、`kill -9`、断电）在下次启动时被识别，以后台全量重扫恢复。
3. SIGTERM / SIGINT 与 `stop` 请求走同一条收尾路径：最终落盘完成后退出。
4. 落盘索引水位为 0 时启动即重扫。

### 非目标

- 不改落盘格式，不处理单次落盘写两遍。
- 不做增量持久化。
- 不做连续崩溃时的重扫限速（见 §5）。
- GUI 不变：沿用 `degraded` 状态与「重扫中」显示。

## 3. 行为契约

| 事件 | 行为 |
|---|---|
| 累计变更 ≥ 30 000 条 | 合并落盘（不变） |
| Overlay ≥ 150 000 条，或 arena ≥ 32 MiB | 合并落盘（不变） |
| 距上次落盘满任意时长 | 不落盘（删除原 120 秒条件） |
| `stop` 请求 / SIGTERM / SIGINT | 等在途重扫 → 最终落盘 → 落盘成功则删除 `daemon.running` → 删除 socket → 退出 |
| 收尾时启动装载或启动触发的重扫未完成 | 不落盘，保留 `daemon.running`；`stop` 应答 `ok=false`，CLI 仍按「已停止」写 `daemon.stop-intent`（GUI 不再拉起）并退出码 1，信号路径退出码 1；下次启动重扫 |
| 收尾时卷操作在途（`mount_volume` 前置段或全量扫入） | 同上。运行期挂载的卷不会在下次启动自动重扫，半卷落盘会永久缺失 |
| 最终落盘失败 | 保留 `daemon.running` 并记日志；`stop` 应答 `ok=false`，信号路径退出码 1 |
| daemon 单实例绑定成功 | 写 `daemon.running`（内容为 pid 与启动时间），早于任何索引变更 |
| 再次启动（已有实例在运行） | 不读写标记：绑定失败即退出 |
| 启动时 `daemon.running` 存在 | 记告警（含上次 pid 与启动时间），状态置 `degraded`，挂载落盘索引后后台全量重扫 |
| 启动时落盘索引水位为 0 | 同上，不依赖标记 |

补充语义：

- 标记在会话期间一直存在，运行期的落盘（闸门、重扫收尾、卷）不清除它。崩溃后盘面索引即使是新的，下次启动也重扫一次。
- 重扫复用 `degrade_and_rescan`：旧索引可查，`rescan_floor` 之后的变更照常 diff，扫描窗口内 diff 过的目录在替换后重放。
- 事件流仍从落盘水位建流。HistoryDone 时若重扫在途，就绪由重扫线程置（现有判定）。

## 4. 实现

### 4.1 `DaemonPaths::running_marker_file()`

```rust
/// 会话标记:daemon 运行期间存在,最终落盘成功后删除。启动时仍存在 = 上次
/// 未正常收尾(崩溃/强杀/断电),盘面索引可能滞后。
pub fn running_marker_file(&self) -> PathBuf {
    self.data_dir.join("daemon.running")
}
```

### 4.2 `daemon/session.rs`

```rust
pub struct PreviousSession {
    pub pid: Option<u32>,
    pub started_at: Option<u64>,
}

/// 覆盖写 "pid=<pid>\nstarted_at=<unix 秒>\n"。
pub fn begin(paths: &DaemonPaths) -> std::io::Result<()>;
/// 文件存在即 Some;内容解析失败时字段为 None。
pub fn previous(paths: &DaemonPaths) -> Option<PreviousSession>;
/// 删除;文件不存在视为成功。
pub fn end(paths: &DaemonPaths) -> std::io::Result<()>;
```

### 4.3 `daemon/shutdown.rs`

```rust
static TERMINATE_REQUESTED: AtomicBool = AtomicBool::new(false);
static TERMINATE_SIGNAL: AtomicI32 = AtomicI32::new(0);

extern "C" fn on_terminate(sig: libc::c_int) {
    // 先记信号号再置标志:监视线程读到的 sig 不会为 0。
    TERMINATE_SIGNAL.store(sig, Ordering::SeqCst);
    TERMINATE_REQUESTED.store(true, Ordering::SeqCst);
}

/// SIGTERM、SIGINT。
pub(super) fn install_terminate_handlers();

/// 每 200ms 查一次标志;WaitForStop 有界等待 60 秒,超时退出码 1(标记保留)。
pub(super) fn spawn_terminate_watcher(state: Arc<EngineState>, paths: DaemonPaths);

/// Stop 请求与终止信号共用。顺序:
/// 恢复未完成 / 卷操作在途 → 不落盘、保留标记、返回 ok=false;
/// 否则等在途重扫 → 最终落盘 → 成功则清标记 → 删 socket。
pub(super) fn shutdown_persist(state: &EngineState, paths: &DaemonPaths) -> (bool, u32);

enum TerminateAction {
    None,
    /// 已有 Stop 请求在途,由处理它的线程退出进程。
    WaitForStop,
    ShutDown,
}

fn terminate_action(terminate_flag: bool, stopping: bool) -> TerminateAction;
```

`dispatch` 的 Stop 分支改为调用 `shutdown_persist`；`ShutDown` 分支先置 `state.stopping` 再调用（`shutdown_persist` 的前置条件）。监视线程得到 `ShutDown` 后调用它并退出进程：落盘成功退出码 0，失败 1。

收尾的两个保守判据：

- `recovery_pending`：`serve` 创建 state 后置 true；`cold_start` 在「本次启动没有 spawn 任何恢复重扫」时清零；`degrade_and_rescan` 收尾清零。它为 true 时收尾不落盘、保留标记——待启动的重扫还没拿到 `rescan_lock`，此刻先到先得会把 `try_lock` 的重扫挤掉。
- 卷操作在途：`mount_volume` 全程的 RAII 深度计数（`volume_op_depth`），或扫描闸门 owner 非空（`scan_volume_into` 内部）。落盘前后各查一次；卷扫描只有最终 flush 才写盘，落盘后的抢占级残窗可接受。

信号处理器只做原子写。注册处理器是本设计唯一的 unsafe 调用。

### 4.4 `should_flush`

```rust
if dirty >= FLUSH_DIRTY_LIMIT || overlay_over_limit(state) {
    return true;
}
false
```

`FLUSH_INTERVAL` 改名 `FLUSH_RETRY_BACKOFF_MAX`（120 秒），只用于失败退避的封顶。

### 4.5 `serve` 与 `cold_start`

```
bind_single_instance 成功
  → session::previous()      标记存在 → 记告警
  → session::begin()         失败只告警,恢复方式退化为重放
  → state.recovery_pending = true
  → install_terminate_handlers()
  → cold_start(state, paths, unclean)
  → spawn_terminate_watcher()
```

`cold_start` 的落盘索引分支，在 `purge_unmounted` 之后、建流之前：

```rust
// rescan_spawned 同时计入判毒分支与 unclean/水位 0 的启动重扫。
if needs_startup_rescan(unclean, last_event_id) {
    state.set_state(state::DEGRADED);
    spawn_rescan(&state, &paths);
}
```

放在挂载视图之后：重扫产物替换 holder 时不会又被旧视图覆盖。`cold_start` 末尾只在「本次启动没有 spawn 恢复重扫」时清 `recovery_pending`；其余清零点在 `degrade_and_rescan` 收尾（重扫产物已落盘）。

### 4.6 落盘日志

`合并 flush 完成` 一行追加 `dirty=N overlay=<条数>条/<MB>`，取值在写盘前读取。改后的落盘频率由哪道闸决定，要靠这两个数确认。

## 5. 边界与风险

- **重扫期间的索引**：崩溃或断电后首次启动，旧索引缺少上次会话未落盘的变更，直到重扫完成（本机 8.7 秒）。状态为 `degraded`。
- **连续崩溃**：每次启动都重扫。跳过重扫会让索引滞后；延迟重扫要新增跨重启的状态。现状下连续崩溃每次重启也会重放并整包落盘，量级相当。本期不做。
- **离线查询**：崩溃后到 daemon 被重新拉起之前，离线查询读到的是最后一次落盘的索引。GUI 存活监控负责拉起。
- **注销时是否收到 SIGTERM** 由系统决定。收不到时下次启动重扫一次。
- **效果取决于闸门**：本机 120 秒内没有一次提前落盘，2 分钟内从未触闸；触闸周期在浸泡时用日志确认。
- **首扫期间 stop**（代码走读发现，未实机复现）：holder 是只含根的 `Mutable`，`persist_final` 写出水位 0 的索引；下次启动 `is_replay = false`，没有路径置 `ready`。§4.5 的水位 0 重扫同时修复已经存在的这类索引。
- **标记被外部删除**：恢复方式退化为重放。
- **SIGTERM 与 `stop` 并发**：两路各自执行一次 `shutdown_persist`（`flush_lock` 串行化，不损坏索引）；信号路径的退出可能截断 Stop 的应答，CLI 报连接错误，落盘已完成。
- **`cold_start` 早期失败**（例如 HOME 未设置时 `default_roots()` 报错）会让 `recovery_pending` 保持 true：此后每次收尾都保留标记、每次启动重扫。保守退化，生产路径 HOME 恒在。
- **卷操作在途的残窗**：落盘后检查与进程退出之间存在抢占级窗口；卷扫描只有最终 flush 才写盘，`flush_lock` 保证它排在落盘之后。
- **`stop` 落盘未完成时的语义**：`client::stop` 返回 `StopOutcome { persisted, final_entry_count }`，`ok=false` 不再当作错误——daemon 已停止是既成事实。CLI 照常写 `daemon.stop-intent`（GUI 存活监控不再拉起），提示「已停止,但最终落盘未完成:下次启动会自动全量重扫」，退出码 1。

## 6. 测试与验收

单元测试（`session.rs`、`shutdown.rs`、`daemon.rs`）：

1. 时间流逝不触发落盘：`dirty = 1`、`last_flush` 设为一天前、无失败记录，`should_flush` 返回 false。
2. `dirty >= 30_000` 触发；Overlay 超限触发；失败退避行为不变。
3. 标记：`begin` 后 `previous` 读到 pid；`end` 后为 `None`；`end` 对不存在的文件返回成功；内容损坏时仍返回 `Some`。
4. `shutdown_persist`：落盘成功则标记与 socket 消失；落盘失败、`recovery_pending`、卷扫描在途、mount 前置段在途这四种情况均保留标记。
5. `terminate_action`：无标志返回 `None`；有标志且 `stopping` 返回 `WaitForStop`；有标志返回 `ShutDown`。

进程级（`crates/cli/tests/daemon_lifecycle.rs`，`#[ignore]`，隔离数据目录 + `MCE_ROOTS` 合成树，经 CLI 的 `status --json` / `query --json` 观察）：

6. SIGTERM/SIGINT：子进程用例对两种信号各跑一轮，sentinel 文件证明用例真的执行；进程以退出码 0 退出，标记与 socket 消失，离线查询能查到停止前新建的文件。
7. `kill -9` 后重启：`built_at` 前移（发生重扫），最终 `ready`；随后干净停止，标记消失。
8. 干净重启：`built_at` 不变。
9. 变更后等待 130 秒：`index.bin` 的 mtime 不变。
10. 把落盘索引的水位改为 0 后启动：`built_at` 前移。

突变验证：恢复时间条件，用例 1、9 变红；去掉 `session::end`，用例 4、6 变红；去掉 `recovery_pending` 或卷 busy 检查，用例 4 变红；去掉水位 0 条件，用例 10 变红。

实机：`docs/development.md` 冒烟脚本增加 SIGTERM 与 `kill -9` 两步。另以隔离数据目录、真实扫描根运行 30 分钟，记录落盘次数（日志）与内存（footprint）。

## 7. 文档同步

- `docs/specs/v1-core/product.md`：落盘时机、`degraded` 触发条件、全量重扫条件、stop 与异常退出、收尾保守语义。
- `docs/specs/v1-core/tech.md`：落盘节流一段、ADR-5 的异常退出恢复。
- `docs/specs/memory-footprint/tech.md`：`:75` 的变更量说明、`:166` 的节流参数段（仍引用已删除的 `FLUSH_INTERVAL`）。
- `docs/architecture.md`：增量管线的落盘节流、冷启动流程、stop。
- `docs/usage.md`：`stop` 一节（含 `kill` 与「落盘未完成」文案）、数据目录文件表、排障。
- `CLAUDE.md`：关键约定加一条。
- `docs/development.md`：冒烟脚本。

## 8. 实施顺序

1. `DaemonPaths::running_marker_file`、`session.rs` 与单测。
2. `should_flush` 去时间条件，改写单测。
3. `shutdown.rs`（`shutdown_persist`、信号、监视线程）与单测，`dispatch` 的 Stop 分支改调。
4. `serve` / `cold_start` 接线。
5. 进程级测试。
6. 落盘日志补数。
7. 文档同步。
8. 三门禁、实机冒烟、30 分钟浸泡。
