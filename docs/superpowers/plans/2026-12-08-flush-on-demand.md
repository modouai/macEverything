# flush-on-demand 实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 取消 daemon 的定时落盘：异常退出靠会话标记识别并在下次启动全量重扫，SIGTERM/SIGINT 与 `stop` 走同一条收尾路径。

**Architecture:** 新增 `daemon/session.rs` 管理会话标记文件 `daemon.running`（启动写、最终落盘成功后删）；新增 `daemon/shutdown.rs` 提供收尾序列 `shutdown_persist` 与终止信号监视线程；`should_flush` 去掉时间条件；`cold_start` 在标记存在或落盘水位为 0 时后台全量重扫。落盘格式、协议、GUI 不变，不新增依赖。

**Tech Stack:** Rust（stdlib + 已有的 `libc`）、FSEvents、tempfile、进程级集成测试。

**设计文档:** `docs/superpowers/specs/2026-12-08-flush-on-demand-design.md`

**分支:** `feat/flush-on-demand`

---

## 通用约定

- cli 的包名与二进制名都是 `macEverything`（不是 `cli`）。
- 单元测试：`cargo test -p macEverything --bin macEverything <测试名>`
- 进程级测试（实机，默认 `#[ignore]`）：`cargo test -p macEverything --test daemon_lifecycle -- --ignored --nocapture`
- 每个任务结束跑三门禁：
  ```bash
  cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
  ```
- 提交（作者固定 `modouai`，不改 git config）：
  ```bash
  git -c user.name=modouai -c user.email=zhaoyh603@163.com commit \
    -m "<type>(cli): <标题>" -m "<正文>" \
    -m "Co-Authored-By: Claude Opus 5 <noreply@anthropic.com>"
  ```
- 改完 Rust 代码先 `cargo fmt`，再跑 `fmt --check`。
- 「突变验证」= 临时把实现改坏，确认对应用例变红，再还原。还原后重跑确认变绿。

---

### Task 1: `should_flush` 去掉时间条件

**Files:**
- Modify: `crates/cli/src/daemon.rs:182-195`（常量）
- Modify: `crates/cli/src/daemon.rs:1595-1624`（`flush_retry_backoff`、`should_flush`）
- Test: `crates/cli/src/daemon.rs`（tests 模块，替换 `flush_throttle_constants_match_spec`）

- [ ] **Step 1: 写失败的测试**

在 `crates/cli/src/daemon.rs` 的 tests 模块里，把 `flush_throttle_constants_match_spec` 整个测试（连同它上方以「/// 节流常量钉」开头的三行注释）替换为：

```rust
    // ---------- flush-on-demand:落盘不按时间触发 ----------

    /// flush-on-demand:运行期只有变更量或 Overlay 规模到阈值才落盘。单次合并
    /// 落盘重写整份索引(135 万条 ≈ 297MB,写两遍),按时间触发时实机两天写 94GB。
    /// 突变「恢复 `last.elapsed() >= 间隔` 条件」→ 本测红。
    #[test]
    fn elapsed_time_alone_never_triggers_flush() {
        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(EngineState::new());
        let mut idx = Index::new();
        idx.insert(dir.path().to_string_lossy().as_ref(), NO_PARENT, true);
        *state.holder.write_fail_fast("holder") = IndexHolder::Overlaid(Box::new(OverlaidState {
            base: BaseRef::Heap(idx),
            overlay: engine::overlay::Overlay::new(),
        }));
        state.dirty.store(1, Ordering::Relaxed);
        *state.last_flush.lock_recover() = Instant::now() - Duration::from_secs(24 * 3600);

        assert!(
            !should_flush(&state),
            "距上次落盘一天但只有 1 条变更:不得触发整份索引重写"
        );
    }

    /// 变更阈值钉(T4 放宽,memory-footprint tech.md §4.3):10k→30k。
    #[test]
    fn flush_triggers_at_dirty_limit() {
        assert_eq!(FLUSH_DIRTY_LIMIT, 30_000, "条数 10k→30k");
        let state = Arc::new(EngineState::new());
        state.dirty.store(FLUSH_DIRTY_LIMIT, Ordering::Relaxed);
        assert!(should_flush(&state), "dirty 达阈值应触发");
    }
```

- [ ] **Step 2: 运行，确认失败**

Run: `cargo test -p macEverything --bin macEverything elapsed_time_alone_never_triggers_flush`
Expected: FAIL，断言信息「距上次落盘一天但只有 1 条变更:不得触发整份索引重写」

- [ ] **Step 3: 改常量**

把 `crates/cli/src/daemon.rs` 中从 `/// 落盘节流:距上次落盘超过此间隔且有变更 → 触发快照。` 到 `const FLUSH_RETRY_MAX_SHIFT: u32 = 5;` 的整段替换为：

```rust
/// 落盘不按时间触发(flush-on-demand):运行期只有累计变更或 Overlay 规模到阈值
/// 才合并落盘;stop、终止信号、重扫收尾、卷挂载卸载、启动补放完成各自触发。
/// 单次合并落盘把整份索引写两遍(135 万条 ≈ 297MB),按 120s 定时触发时实机
/// 49.6 小时写 94GB。异常退出后盘面的滞后由会话标记识别并全量重扫(见
/// `session`),不靠定时落盘缩短重放窗口。
/// 累计变更超过此条数 → 立即触发快照。
const FLUSH_DIRTY_LIMIT: u64 = 30_000;
/// 落盘失败后的重试退避基值(I4):连续失败按 5s、10s、20s…… 指数退避,上限
/// `FLUSH_RETRY_BACKOFF_MAX`。没有它时 `dirty >= FLUSH_DIRTY_LIMIT` 会在 150ms
/// 消费循环里每轮都命中(写失败的 dirty 不清零)→ 全量遍历 + 写盘尝试打满
/// CPU/IO(数据目录 ENOSPC/只读的实测形态)。
const FLUSH_RETRY_BASE: Duration = Duration::from_secs(5);
/// 退避指数的封顶位移(5s << 5 = 160s,再被 `FLUSH_RETRY_BACKOFF_MAX` 截断)。
const FLUSH_RETRY_MAX_SHIFT: u32 = 5;
const FLUSH_RETRY_BACKOFF_MAX: Duration = Duration::from_secs(120);
```

- [ ] **Step 4: 改 `flush_retry_backoff` 与 `should_flush`**

`flush_retry_backoff` 的文档注释首行与函数体最后一行：

```rust
/// 连续失败的重试退避(I4):5s、10s、20s、40s、80s、120s(封顶)。
fn flush_retry_backoff(failures: u32) -> Duration {
    if failures == 0 {
        return Duration::ZERO;
    }
    let shift = failures.saturating_sub(1).min(FLUSH_RETRY_MAX_SHIFT);
    FLUSH_RETRY_BASE
        .saturating_mul(1u32 << shift)
        .min(FLUSH_RETRY_BACKOFF_MAX)
}
```

`should_flush` 末尾：

```rust
fn should_flush(state: &EngineState) -> bool {
    let dirty = state.dirty.load(Ordering::Relaxed);
    if dirty == 0 {
        return false;
    }
    let last = *state.last_flush.lock_recover();
    // I4:落盘连续失败时,阈值(dirty ≥ 30k)与 Overlay 规模闸都必须让位于
    // 退避窗口——否则写失败不清 dirty,消费循环每 150ms 重试一次全量遍历。
    let failures = state.flush_failures.load(Ordering::Relaxed);
    if failures > 0 && last.elapsed() < flush_retry_backoff(failures) {
        return false;
    }
    // 规模闸:变更计数或 Overlay 规模任一到阈值即合并,防单次增量无界增长。
    dirty >= FLUSH_DIRTY_LIMIT || overlay_over_limit(state)
}
```

- [ ] **Step 5: 运行，确认通过**

Run: `cargo test -p macEverything --bin macEverything flush`
Expected: PASS（含 `elapsed_time_alone_never_triggers_flush`、`flush_triggers_at_dirty_limit`、`failed_merged_flush_backs_off_instead_of_tight_loop`、`failed_mutable_flush_backs_off_instead_of_tight_loop`）

- [ ] **Step 6: 突变验证**

把 `should_flush` 最后一行临时改为 `dirty >= FLUSH_DIRTY_LIMIT || last.elapsed() >= FLUSH_RETRY_BACKOFF_MAX || overlay_over_limit(state)`。

Run: `cargo test -p macEverything --bin macEverything elapsed_time_alone_never_triggers_flush`
Expected: FAIL

还原后重跑，Expected: PASS。

- [ ] **Step 7: 写 Overlay 规模闸的失败测试**

时间条件删除后，Overlay 规模闸成为运行期两道触发之一，此前没有测试。在 `flush_triggers_at_dirty_limit` 之后加：

```rust
    /// Overlay 规模闸:条目数或 arena 字节任一到上限即触发。
    /// 突变「把 `>=` 改成 `>`」或「去掉任一条件」→ 本测红。
    #[test]
    fn overlay_size_gate_triggers_at_either_limit() {
        assert!(!overlay_exceeds_limit(
            OVERLAY_FLUSH_ENTRIES - 1,
            OVERLAY_FLUSH_BYTES - 1
        ));
        assert!(overlay_exceeds_limit(OVERLAY_FLUSH_ENTRIES, 0));
        assert!(overlay_exceeds_limit(0, OVERLAY_FLUSH_BYTES));
    }
```

Run: `cargo test -p macEverything --bin macEverything overlay_size_gate_triggers_at_either_limit`
Expected: 编译失败（`overlay_exceeds_limit` 未定义）

- [ ] **Step 8: 把阈值判定抽成纯函数**

把 `overlay_over_limit` 里的：

```rust
            entries >= OVERLAY_FLUSH_ENTRIES || arena_bytes >= OVERLAY_FLUSH_BYTES
```

替换为：

```rust
            overlay_exceeds_limit(entries, arena_bytes)
```

并在 `overlay_over_limit` 函数之后加：

```rust

/// 规模闸判定:Overlay 条目数或三段 arena 字节任一到上限。
fn overlay_exceeds_limit(entries: usize, arena_bytes: usize) -> bool {
    entries >= OVERLAY_FLUSH_ENTRIES || arena_bytes >= OVERLAY_FLUSH_BYTES
}
```

Run: `cargo test -p macEverything --bin macEverything flush`
Expected: PASS（上一轮的用例加 `overlay_size_gate_triggers_at_either_limit`）

- [ ] **Step 9: 突变验证**

把 `overlay_exceeds_limit` 里的 `entries >= OVERLAY_FLUSH_ENTRIES` 临时改成 `entries > OVERLAY_FLUSH_ENTRIES`。

Run: `cargo test -p macEverything --bin macEverything overlay_size_gate_triggers_at_either_limit`
Expected: FAIL

还原后重跑，Expected: PASS。

- [ ] **Step 10: 三门禁**

Run: `cargo fmt && cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: 全部通过，无 warning

- [ ] **Step 11: 提交**

```bash
git add crates/cli/src/daemon.rs
git -c user.name=modouai -c user.email=zhaoyh603@163.com commit \
  -m "feat(cli): 落盘不再按时间触发" \
  -m "should_flush 只看累计变更(3 万条)与 Overlay 规模闸。定时落盘的唯一作用是
缩短异常退出后的重放窗口;单次合并落盘把整份索引写两遍,按 120s 触发时实机
49.6 小时写 94GB。FLUSH_INTERVAL 改名 FLUSH_RETRY_BACKOFF_MAX,只用于失败退避封顶。
Overlay 阈值判定抽成 overlay_exceeds_limit 并补测试。" \
  -m "Co-Authored-By: Claude Opus 5 <noreply@anthropic.com>"
```

---

### Task 2: 会话标记、收尾序列与启动重扫

**Files:**
- Modify: `crates/client/src/lib.rs:45-49`（`DaemonPaths` 新增标记路径）
- Create: `crates/cli/src/daemon/session.rs`
- Create: `crates/cli/src/daemon/shutdown.rs`（本任务只含 `shutdown_persist`）
- Modify: `crates/cli/src/daemon.rs:16`（`mod session; mod shutdown;`）
- Modify: `crates/cli/src/daemon.rs:2445-2594`（`cold_start`）
- Modify: `crates/cli/src/daemon.rs:2774-2789`（`dispatch` 的 Stop 分支）
- Modify: `crates/cli/src/daemon.rs:3015-3045`（`serve`）
- Create: `crates/cli/tests/daemon_lifecycle.rs`（进程级，`#[ignore]`）

- [ ] **Step 1: `DaemonPaths::running_marker_file`**

在 `crates/client/src/lib.rs` 的 `stop_intent_file` 之后加：

```rust
    /// 会话标记:daemon 运行期间存在,最终落盘成功后删除。启动时仍存在 = 上次
    /// 未正常收尾(崩溃/强杀/断电),盘面索引可能滞后。
    pub fn running_marker_file(&self) -> PathBuf {
        self.data_dir.join("daemon.running")
    }
```

- [ ] **Step 2: `session.rs` —— 先写测试与桩**

创建 `crates/cli/src/daemon/session.rs`：

```rust
//! 会话标记(`daemon.running`):daemon 运行期间存在,最终落盘成功后删除。
//! 启动时标记仍在 = 上次会话未正常收尾(崩溃、`kill -9`、断电),盘面索引
//! 可能落后于中断前的内存态。落盘不按时间触发之后,这是识别「盘面不可信」
//! 的信号:FSEvents 重放只覆盖落盘水位之后的事件,补不回水位之前的缺口。
use client::DaemonPaths;
use std::io;

/// 上次会话留在标记里的信息。内容损坏或读不出时字段为 `None`,仍按未正常收尾处理。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PreviousSession {
    pub(crate) pid: Option<u32>,
    pub(crate) started_at: Option<u64>,
}

/// 写标记(已存在则覆盖):`pid=<pid>\nstarted_at=<unix 秒>\n`。
pub(crate) fn begin(paths: &DaemonPaths) -> io::Result<()> {
    let _ = paths;
    todo!("begin")
}

/// 标记存在则返回其内容。
pub(crate) fn previous(paths: &DaemonPaths) -> Option<PreviousSession> {
    let _ = paths;
    todo!("previous")
}

/// 删除标记;文件不存在视为成功。
pub(crate) fn end(paths: &DaemonPaths) -> io::Result<()> {
    let _ = paths;
    todo!("end")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn paths() -> (tempfile::TempDir, DaemonPaths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = DaemonPaths {
            data_dir: dir.path().to_path_buf(),
        };
        (dir, paths)
    }

    #[test]
    fn begin_then_previous_reports_this_process() {
        let (_dir, paths) = paths();
        assert!(previous(&paths).is_none(), "未写标记:无上次会话信息");

        begin(&paths).unwrap();

        let got = previous(&paths).expect("写后应能读到");
        assert_eq!(got.pid, Some(std::process::id()));
        let started_at = got.started_at.expect("应含启动时间");
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert!(
            started_at <= now && now - started_at < 5,
            "启动时间应在数秒内: {started_at} vs {now}"
        );
    }

    /// 突变「end 对 NotFound 返回 Err」→ 本测红。
    #[test]
    fn end_removes_marker_and_tolerates_absence() {
        let (_dir, paths) = paths();
        end(&paths).expect("标记不存在时 end 应成功");

        begin(&paths).unwrap();
        end(&paths).unwrap();
        assert!(previous(&paths).is_none(), "end 后不应再读到标记");
    }

    /// 标记在但内容不是预期格式、或路径读不出:仍按未正常收尾处理。
    /// 突变「这两种情况返回 None」→ 本测红。
    #[test]
    fn unreadable_marker_still_reports_a_previous_session() {
        let (_dir, paths) = paths();
        let empty = PreviousSession {
            pid: None,
            started_at: None,
        };

        std::fs::write(paths.running_marker_file(), b"\n").unwrap();
        assert_eq!(previous(&paths), Some(empty.clone()));

        std::fs::remove_file(paths.running_marker_file()).unwrap();
        std::fs::create_dir(paths.running_marker_file()).unwrap();
        assert_eq!(previous(&paths), Some(empty));
    }

    #[test]
    fn begin_overwrites_previous_content() {
        let (_dir, paths) = paths();
        std::fs::write(paths.running_marker_file(), b"pid=1\nstarted_at=1\n").unwrap();

        begin(&paths).unwrap();

        assert_eq!(previous(&paths).unwrap().pid, Some(std::process::id()));
    }
}
```

在 `crates/cli/src/daemon.rs` 的 `mod volumes;` 下加两行，并创建空文件 `crates/cli/src/daemon/shutdown.rs`（Step 7 填入内容）：

```rust
mod session;
mod shutdown;
```

- [ ] **Step 3: 运行，确认失败**

Run: `cargo test -p macEverything --bin macEverything daemon::session`
Expected: FAIL，4 个用例均 panic「not yet implemented」（此时 `begin` / `previous` / `end` 尚无调用方，出现 dead_code warning 属预期）

- [ ] **Step 4: 实现 `session.rs`**

把三个桩函数替换为：

```rust
/// 写标记(已存在则覆盖):`pid=<pid>\nstarted_at=<unix 秒>\n`。
pub(crate) fn begin(paths: &DaemonPaths) -> io::Result<()> {
    let started_at = unix_secs(std::time::SystemTime::now());
    std::fs::write(
        paths.running_marker_file(),
        format!("pid={}\nstarted_at={started_at}\n", std::process::id()),
    )
}

/// 标记存在则返回其内容。读不出(非 NotFound)时返回字段全空的结构:宁可多
/// 重扫一次,不把异常退出当成正常收尾。
pub(crate) fn previous(paths: &DaemonPaths) -> Option<PreviousSession> {
    match std::fs::read_to_string(paths.running_marker_file()) {
        Ok(text) => Some(parse(&text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(_) => Some(PreviousSession {
            pid: None,
            started_at: None,
        }),
    }
}

/// 删除标记;文件不存在视为成功。
pub(crate) fn end(paths: &DaemonPaths) -> io::Result<()> {
    match std::fs::remove_file(paths.running_marker_file()) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn parse(text: &str) -> PreviousSession {
    let mut session = PreviousSession {
        pid: None,
        started_at: None,
    };
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("pid=") {
            session.pid = v.trim().parse().ok();
        } else if let Some(v) = line.strip_prefix("started_at=") {
            session.started_at = v.trim().parse().ok();
        }
    }
    session
}

fn unix_secs(t: std::time::SystemTime) -> u64 {
    t.duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
```

- [ ] **Step 5: 运行，确认通过**

Run: `cargo test -p macEverything --bin macEverything daemon::session`
Expected: PASS（4 个）

- [ ] **Step 6: 突变验证**

把 `previous` 中的 `Err(_) => Some(PreviousSession {` 分支临时改成 `Err(_) => None,`。

Run: `cargo test -p macEverything --bin macEverything unreadable_marker_still_reports_a_previous_session`
Expected: FAIL

还原后重跑，Expected: PASS。

- [ ] **Step 7: `shutdown.rs` —— 先写测试与桩**

把 `crates/cli/src/daemon/shutdown.rs` 的内容替换为：

```rust
//! 收尾路径与终止信号。`shutdown_persist` 是 `stop` 请求与 SIGTERM/SIGINT 共用
//! 的收尾序列:等在途重扫 → 最终落盘 → 成功则清会话标记 → 删 socket。
use super::{acquire_rescan_blocking, persist_final, session, EngineState};
use client::DaemonPaths;

/// 收尾序列,返回(落盘成功, 条目数)。
pub(super) fn shutdown_persist(_state: &EngineState, _paths: &DaemonPaths) -> (bool, u32) {
    todo!("shutdown_persist")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::{BaseRef, IndexHolder, OverlaidState, RwLockFailFast};
    use std::sync::Arc;

    fn paths() -> (tempfile::TempDir, DaemonPaths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = DaemonPaths {
            data_dir: dir.path().to_path_buf(),
        };
        (dir, paths)
    }

    /// Overlaid 态,且合并写必然失败:临时文件名 `index.bin.tmp` 被目录占用。
    fn unflushable_state(paths: &DaemonPaths) -> Arc<EngineState> {
        std::fs::create_dir(paths.data_dir.join("index.bin.tmp")).unwrap();
        let state = Arc::new(EngineState::new());
        let mut idx = engine::index::Index::new();
        idx.insert("/mce-shutdown-probe", engine::entry::NO_PARENT, true);
        *state.holder.write_fail_fast("holder") =
            IndexHolder::Overlaid(Box::new(OverlaidState {
                base: BaseRef::Heap(idx),
                overlay: engine::overlay::Overlay::new(),
            }));
        state
    }

    /// 突变「成功分支不调 session::end」→ 本测红。
    #[test]
    fn shutdown_persist_clears_marker_and_socket_on_success() {
        let (_dir, paths) = paths();
        session::begin(&paths).unwrap();
        std::fs::write(paths.socket(), b"").unwrap();

        let (ok, n) = shutdown_persist(&EngineState::new(), &paths);

        assert!(ok && n == 0, "Empty 态不写盘,视为成功");
        assert!(!paths.running_marker_file().exists(), "落盘成功后标记应删除");
        assert!(!paths.socket().exists(), "退出前 socket 应删除");
    }

    /// 突变「失败分支也清标记」→ 本测红。
    #[test]
    fn shutdown_persist_keeps_marker_when_persist_fails() {
        let (_dir, paths) = paths();
        session::begin(&paths).unwrap();
        let state = unflushable_state(&paths);

        let (ok, _) = shutdown_persist(&state, &paths);

        assert!(!ok, "合并写被目录阻挡,应失败");
        assert!(paths.running_marker_file().exists(), "落盘失败必须保留标记");
    }
}
```

Run: `cargo test -p macEverything --bin macEverything daemon::shutdown`
Expected: FAIL，2 个用例 panic「not yet implemented」

- [ ] **Step 8: 实现 `shutdown_persist`，并让 Stop 分支改调它**

把桩替换为：

```rust
/// 收尾序列(`stop` 请求与 SIGTERM/SIGINT 共用),返回(落盘成功, 条目数)。
/// 落盘失败时标记保留:下次启动据此全量重扫。
pub(super) fn shutdown_persist(state: &EngineState, paths: &DaemonPaths) -> (bool, u32) {
    // C3:Stop 落盘与重扫串行(rescan_lock → flush_lock,与 degrade_and_rescan
    // 同序)。重扫在途时,新 Base 已按 floor 落盘但窗口事件尚在 rescan_dirty
    // 待重放 / 待合并;此刻 persist_final 可能把「扫描产物 + 超前 applied
    // 水位」写进盘面(或反之),留下重启后无法自愈的缺口。等一整轮重扫(含
    // 重放与最终 flush)结束再落盘。
    let _rescan = acquire_rescan_blocking(&state.rescan_lock);
    let (ok, n) = persist_final(state, paths);
    if ok {
        if let Err(e) = session::end(paths) {
            log::warn!("删除会话标记失败({e}):下次启动会多一次全量重扫");
        }
    } else {
        log::error!("最终落盘失败,保留会话标记:下次启动全量重扫");
    }
    let _ = std::fs::remove_file(paths.socket());
    (ok, n)
}
```

把 `crates/cli/src/daemon.rs` 里 `dispatch` 的 Stop 分支：

```rust
        Request::Stop { .. } => {
            state.stopping.store(true, Ordering::SeqCst);
            // C3:Stop 落盘与重扫串行(rescan_lock → flush_lock,与
            // degrade_and_rescan 同序)。重扫在途时,新 Base 已按 floor 落盘但
            // 窗口事件尚在 rescan_dirty 待重放 / 待合并;此刻 persist_final 可能
            // 把「扫描产物 + 超前 applied 水位」写进盘面(或反之),留下重启后
            // 无法自愈的缺口。等一整轮重扫(含重放与最终 flush)结束再落盘。
            let _rescan = acquire_rescan_blocking(&state.rescan_lock);
            // 最终落盘完成后才响应(契约:响应即落盘已保证);落盘失败如实 ok=false
            let (ok, n) = persist_final(state, paths);
            let _ = std::fs::remove_file(paths.socket());
            Response::Stop {
                ok,
                final_entry_count: n,
            }
        }
```

替换为：

```rust
        Request::Stop { .. } => {
            state.stopping.store(true, Ordering::SeqCst);
            // 收尾序列与 SIGTERM/SIGINT 共用:等在途重扫 → 最终落盘 → 清会话
            // 标记 → 删 socket。最终落盘完成后才响应(契约:响应即落盘已保证);
            // 落盘失败如实 ok=false。
            let (ok, final_entry_count) = shutdown::shutdown_persist(state, paths);
            Response::Stop {
                ok,
                final_entry_count,
            }
        }
```

Run: `cargo test -p macEverything --bin macEverything`
Expected: PASS（含 `daemon::shutdown` 2 个、`stop_waits_for_inflight_rescan`、`only_stop_connection_requests_process_exit`）

- [ ] **Step 9: 突变验证**

把 `shutdown_persist` 里的 `if ok {` 临时改成 `if true {`。

Run: `cargo test -p macEverything --bin macEverything shutdown_persist_keeps_marker_when_persist_fails`
Expected: FAIL

还原后重跑，Expected: PASS。

- [ ] **Step 10: 写启动重扫判定的失败测试**

在 tests 模块 `flush_triggers_at_dirty_limit` 之后加：

```rust
    /// 启动重扫判定:异常退出(标记在)或水位 0 都要重扫;两者皆无只重放。
    /// 突变「去掉 `last_event_id == 0`」→ 第二条断言红。
    #[test]
    fn startup_rescan_on_unclean_session_or_zero_watermark() {
        assert!(needs_startup_rescan(true, 1_000));
        assert!(needs_startup_rescan(false, 0), "水位 0 = 首扫被打断的半成品");
        assert!(!needs_startup_rescan(false, 1_000), "干净收尾 + 有效水位:只重放");
    }
```

Run: `cargo test -p macEverything --bin macEverything startup_rescan_on_unclean_session_or_zero_watermark`
Expected: 编译失败（`needs_startup_rescan` 未定义）

- [ ] **Step 11: 写进程级测试（此时应为红）**

创建 `crates/cli/tests/daemon_lifecycle.rs`：

```rust
//! daemon 生命周期契约(进程级,实机):需要 FSEvents,默认 `#[ignore]`,手动跑:
//! `cargo test -p macEverything --test daemon_lifecycle -- --ignored --nocapture`。
//! 隔离:数据目录、扫描根与 HOME 都在临时目录,不碰真实索引。观察一律经 CLI
//! 的 `status --json` / `query --json`。
use serde_json::Value;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// 轮询间隔。
const POLL: Duration = Duration::from_millis(100);

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_macEverything")
}

/// 一个隔离实例:数据目录 + 合成扫描根。Drop 时停掉可能还在跑的 daemon。
struct Instance {
    data: tempfile::TempDir,
    tree: tempfile::TempDir,
}

impl Instance {
    fn new() -> Self {
        let data = tempfile::tempdir().unwrap();
        let tree = tempfile::tempdir().unwrap();
        std::fs::create_dir(tree.path().join("docs")).unwrap();
        std::fs::write(tree.path().join("docs").join("基础探针.md"), b"x").unwrap();
        Self { data, tree }
    }

    fn marker(&self) -> std::path::PathBuf {
        self.data.path().join("daemon.running")
    }

    fn index(&self) -> std::path::PathBuf {
        self.data.path().join("index.bin")
    }

    /// 前台启动 daemon:`MCE_FOREGROUND=1` 让 `start` 不再后台化,子进程即 daemon。
    fn start(&self) -> Child {
        Command::new(bin())
            .env("MCE_FOREGROUND", "1")
            .env("HOME", self.tree.path())
            .env("MCE_DATA_DIR", self.data.path())
            .env("MCE_ROOTS", self.tree.path())
            .arg("start")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("启动 daemon")
    }

    /// 给 CLI 命令设置隔离环境(HOME 与数据目录),返回同一命令以便链式调用。
    fn cli_env<'a>(&self, cmd: &'a mut Command) -> &'a mut Command {
        cmd.env("HOME", self.tree.path())
            .env("MCE_DATA_DIR", self.data.path())
    }

    /// 跑一条输出 JSON 的 CLI 命令。
    fn cli(&self, args: &[&str]) -> Value {
        let out = self
            .cli_env(&mut Command::new(bin()))
            .args(args)
            .output()
            .expect("运行 CLI");
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        serde_json::from_str(&text).unwrap_or_else(|e| {
            panic!(
                "`{} ` 输出不是 JSON({e}):\n{text}\nstderr: {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr)
            )
        })
    }

    fn status(&self) -> Value {
        self.cli(&["status", "--json"])
    }

    /// 轮询到状态为 `ready`,返回该次 status。
    fn wait_ready(&self, timeout: Duration) -> Value {
        let deadline = Instant::now() + timeout;
        loop {
            let s = self.status();
            if s["state"] == "ready" {
                return s;
            }
            assert!(
                Instant::now() < deadline,
                "等待就绪超时,最后状态: {s}\n{}",
                self.log_tail()
            );
            std::thread::sleep(POLL);
        }
    }

    /// 轮询到查询命中。
    fn wait_found(&self, name: &str, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        loop {
            let q = self.cli(&["query", "--json", name]);
            if q["total"].as_u64().unwrap_or(0) >= 1 {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "等待 `{name}` 可查超时\n{}",
                self.log_tail()
            );
            std::thread::sleep(POLL);
        }
    }

    fn log_tail(&self) -> String {
        std::fs::read_to_string(self.data.path().join("daemon.log"))
            .unwrap_or_default()
            .lines()
            .rev()
            .take(25)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("\n")
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        let _ = self.cli_env(&mut Command::new(bin())).arg("stop").output();
    }
}

/// 向本测试启动的 daemon 发信号。
fn kill(pid: u32, sig: i32) {
    // SAFETY:pid 是本测试 spawn 出的子进程。
    unsafe {
        assert_eq!(libc::kill(pid as libc::pid_t, sig), 0, "发送信号失败");
    }
}

/// 等子进程退出,返回退出状态。
fn wait_exit(child: &mut Child, timeout: Duration) -> std::process::ExitStatus {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait().expect("查询子进程状态") {
            return status;
        }
        assert!(Instant::now() < deadline, "daemon 未在 {:?} 内退出", timeout);
        std::thread::sleep(POLL);
    }
}

/// 经 `stop` 请求干净停止,返回 daemon 的退出状态。
fn stop_by_cli(inst: &Instance, child: &mut Child) -> std::process::ExitStatus {
    let out = inst
        .cli_env(&mut Command::new(bin()))
        .arg("stop")
        .output()
        .expect("运行 stop");
    assert!(
        out.status.success(),
        "stop 应成功: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    wait_exit(child, Duration::from_secs(5))
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// `built_at` 是秒级时间戳:跨过当前秒,之后启动若未重扫,`built_at` 才严格更早。
fn cross_second_boundary() {
    std::thread::sleep(Duration::from_millis(1100));
}

/// 异常退出(`kill -9`)后重启:标记仍在 → 全量重扫(`built_at` 前移到本次启动
/// 之后);随后干净停止 → 标记消失;再启动不重扫(`built_at` 不变)。
/// 突变「cold_start 忽略 unclean」→ `built_at` 不前移,断言红。
#[test]
#[ignore]
fn unclean_exit_rescans_on_next_start_and_clean_restart_does_not() {
    let inst = Instance::new();
    let mut child = inst.start();
    inst.wait_ready(Duration::from_secs(30));
    std::fs::write(inst.tree.path().join("docs").join("强杀探针.txt"), b"").unwrap();
    inst.wait_found("强杀探针", Duration::from_secs(10));
    kill(child.id(), libc::SIGKILL);
    assert!(
        !child.wait().unwrap().success(),
        "kill -9 后进程应以信号终止"
    );
    assert!(inst.marker().exists(), "强杀后会话标记应保留");

    cross_second_boundary();
    let restarted_at = unix_now();
    let mut child = inst.start();
    let ready = inst.wait_ready(Duration::from_secs(60));
    let built_at = ready["built_at"].as_u64().expect("status 应含 built_at");
    assert!(
        built_at >= restarted_at,
        "异常退出后应全量重扫,built_at 应不早于本次启动(重启时刻 {restarted_at},实际 {built_at})"
    );
    inst.wait_found("强杀探针", Duration::from_secs(10));

    let status = stop_by_cli(&inst, &mut child);
    assert!(status.success(), "stop 后应以退出码 0 退出,实际 {status}");
    assert!(!inst.marker().exists(), "干净停止后会话标记应删除");
    let built_clean = inst.status()["built_at"].as_u64().unwrap();

    let mut child = inst.start();
    let ready = inst.wait_ready(Duration::from_secs(30));
    assert_eq!(
        ready["built_at"].as_u64(),
        Some(built_clean),
        "干净重启不应重扫"
    );
    stop_by_cli(&inst, &mut child);
}

/// 盘面索引水位为 0(首扫被 stop 打断的半成品)→ 启动即全量重扫,不停留在「补齐中」。
/// 突变「needs_startup_rescan 去掉 `last_event_id == 0`」→ 等待就绪超时,断言红。
#[test]
#[ignore]
fn zero_watermark_index_rescans_on_start() {
    let inst = Instance::new();
    let mut child = inst.start();
    inst.wait_ready(Duration::from_secs(30));
    stop_by_cli(&inst, &mut child);
    // header: magic(4) version(4) n_entries(4) tombstones(4) n_offsets(4)
    //         built_at(8) last_event_id(8)
    let mut bytes = std::fs::read(inst.index()).unwrap();
    bytes[28..36].fill(0);
    std::fs::write(inst.index(), &bytes).unwrap();

    cross_second_boundary();
    let since = unix_now();
    let mut child = inst.start();
    let ready = inst.wait_ready(Duration::from_secs(60));
    let built_at = ready["built_at"].as_u64().unwrap();
    assert!(
        built_at >= since,
        "水位 0 的索引应触发全量重扫(built_at 应不早于 {since},实际 {built_at})"
    );
    stop_by_cli(&inst, &mut child);
}
```

Run: `cargo test -p macEverything --test daemon_lifecycle -- --ignored --nocapture`
Expected: 两个都 FAIL——第一个在「强杀后会话标记应保留」处失败；第二个在「等待就绪超时」处失败（状态停在 `reconciling`，约 60 秒后超时）。第二个的失败即 §5 所述现有问题的复现。

- [ ] **Step 12: 实现 `needs_startup_rescan`**

在 `crates/cli/src/daemon.rs` 的 `fn cold_start(` 之前加：

```rust
/// 启动即全量重扫的判定:上次会话未正常收尾,或落盘索引水位为 0。
///
/// 水位 0 只出现在首扫被 stop 打断的半成品上(正常索引的水位取自扫描前的全局
/// 事件 ID):这类索引不完整,`is_replay` 又为 false,没有路径把状态置为就绪。
fn needs_startup_rescan(unclean: bool, last_event_id: u64) -> bool {
    unclean || last_event_id == 0
}

```

Run: `cargo test -p macEverything --bin macEverything startup_rescan_on_unclean_session_or_zero_watermark`
Expected: PASS

- [ ] **Step 13: `cold_start` 接入重扫条件**

签名改为带 `unclean`：

```rust
fn cold_start(state: Arc<EngineState>, paths: DaemonPaths, unclean: bool) -> Result<()> {
```

在 `cold_start` 里，把：

```rust
            volumes::purge_unmounted(&state, &paths, &desired_set);
            (last_id, true)
```

替换为：

```rust
            volumes::purge_unmounted(&state, &paths, &desired_set);
            // 上次会话未正常收尾,或盘面水位为 0:后台全量重扫。放在挂载视图与
            // 启动清除之后——重扫产物替换 holder 时不会再被旧视图或清除结果
            // 覆盖。重扫期间旧索引可查,rescan_floor 之后的变更照常 diff;
            // HistoryDone 的就绪判定看到 rescanning 即交给重扫线程。
            if needs_startup_rescan(unclean, last_id) {
                log::info!("启动转全量重扫(unclean={unclean} since={last_id})");
                state.set_state(state::DEGRADED);
                spawn_rescan(&state, &paths);
            }
            (last_id, true)
```

把会话边界日志改为带 `unclean`：

```rust
    log::info!(
        "daemon 启动: pid={} version={} data_dir={} roots={:?} since={} replayed_from_disk={} unclean={}",
        std::process::id(),
        env!("CARGO_PKG_VERSION"),
        paths.data_dir.display(),
        roots_str,
        last_event_id,
        replayed_from_disk,
        unclean,
    );
```

- [ ] **Step 14: `serve` 写标记并传入 `unclean`**

把 `serve` 里的：

```rust
    let listener = bind_single_instance(&paths.socket())?;
    let state = Arc::new(EngineState::new());
```

替换为：

```rust
    let listener = bind_single_instance(&paths.socket())?;
    // 会话标记:单实例成立(绑定成功)后立即写,早于任何索引变更。标记在上次
    // 会话结束时仍在 = 上次未正常收尾(崩溃/强杀/断电),盘面索引可能滞后,
    // 冷启动后台全量重扫。写失败只告警:识别不了异常退出时恢复退化为重放。
    let unclean = match session::previous(&paths) {
        Some(prev) => {
            log::warn!(
                "上次会话未正常收尾(pid={:?} started_at={:?}):落盘索引可能滞后,转全量重扫",
                prev.pid, prev.started_at
            );
            true
        }
        None => false,
    };
    if let Err(e) = session::begin(&paths) {
        log::warn!("写入会话标记失败({e}):异常退出后将无法识别,恢复退化为重放");
    }
    let state = Arc::new(EngineState::new());
```

把 cold-start 线程的调用改为：

```rust
            if let Err(e) = cold_start(st, p, unclean) {
```

- [ ] **Step 15: 运行进程级测试，确认通过**

Run: `cargo test -p macEverything --test daemon_lifecycle -- --ignored --nocapture`
Expected: PASS（2 个，约 10 秒）

- [ ] **Step 16: 突变验证**

把 `needs_startup_rescan` 临时改为 `fn needs_startup_rescan(unclean: bool, _last_event_id: u64) -> bool { unclean }`。

Run: `cargo test -p macEverything --test daemon_lifecycle zero_watermark -- --ignored --nocapture`
Expected: FAIL（等待就绪超时）

还原后重跑，Expected: PASS。

- [ ] **Step 17: 三门禁**

Run: `cargo fmt && cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: 全部通过。`daemon_lifecycle` 的 2 个用例显示 `ignored`

- [ ] **Step 18: 提交**

```bash
git add crates/client/src/lib.rs crates/cli/src/daemon.rs crates/cli/src/daemon/session.rs crates/cli/src/daemon/shutdown.rs crates/cli/tests/daemon_lifecycle.rs
git -c user.name=modouai -c user.email=zhaoyh603@163.com commit \
  -m "feat(cli): 会话标记识别异常退出,启动时全量重扫" \
  -m "daemon.running 在单实例绑定后写入,最终落盘成功后删除;启动时标记仍在
说明上次未正常收尾,盘面索引可能滞后,后台全量重扫。stop 与收尾序列
shutdown_persist 合并。落盘水位为 0 的索引(首扫被 stop 打断的半成品)同样
启动即重扫——此前这类索引启动后停在补齐中,没有路径置为就绪。" \
  -m "Co-Authored-By: Claude Opus 5 <noreply@anthropic.com>"
```

---

### Task 3: SIGTERM/SIGINT 走 stop 收尾路径

**Files:**
- Modify: `crates/cli/src/daemon/shutdown.rs`
- Modify: `crates/cli/src/daemon.rs:3015-3060`（`serve`：注册处理器、启动监视线程）
- Modify: `crates/cli/tests/daemon_lifecycle.rs`

- [ ] **Step 1: 写失败的测试**

在 `shutdown.rs` 的 tests 模块末尾加：

```rust
    #[test]
    fn terminate_action_matrix() {
        assert!(matches!(
            terminate_action(false, false),
            TerminateAction::None
        ));
        assert!(
            matches!(terminate_action(false, true), TerminateAction::None),
            "stopping 是 Stop 请求的信号,不是终止信号"
        );
        assert!(matches!(
            terminate_action(true, true),
            TerminateAction::WaitForStop
        ));
        assert!(matches!(
            terminate_action(true, false),
            TerminateAction::ShutDown
        ));
    }

    /// 以当前测试二进制再跑单个用例(子进程),数据目录经环境变量传入。
    fn run_terminate_child(test_name: &str, env_key: &str, data: &std::path::Path) -> std::process::Output {
        let exe = std::env::current_exe().expect("测试二进制路径");
        std::process::Command::new(exe)
            .arg(test_name)
            .arg("--exact")
            .arg("--nocapture")
            .env(env_key, data)
            .output()
            .expect("启动测试子进程")
    }

    /// SIGTERM → 监视线程走收尾:落盘成功、标记删除、退出码 0。
    /// 突变「不注册 SIGTERM」→ 进程被信号终止(code 为 None),断言红。
    #[test]
    fn sigterm_runs_shutdown_and_exits_zero() {
        const ENV: &str = "MCE_TEST_SIGTERM_CHILD";
        if let Some(dir) = std::env::var_os(ENV) {
            let paths = DaemonPaths {
                data_dir: std::path::PathBuf::from(dir),
            };
            session::begin(&paths).unwrap();
            install_terminate_handlers();
            spawn_terminate_watcher(Arc::new(EngineState::new()), paths);
            // SAFETY:向自身发送 SIGTERM,验证监视线程。
            unsafe { libc::raise(libc::SIGTERM) };
            std::thread::sleep(Duration::from_secs(5));
            std::process::exit(99); // 监视线程未生效才会走到这里
        }
        let data = tempfile::tempdir().unwrap();
        let out = run_terminate_child(
            "daemon::shutdown::tests::sigterm_runs_shutdown_and_exits_zero",
            ENV,
            data.path(),
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "退出码应为 0;stderr: {stderr}");
        assert!(
            !data.path().join("daemon.running").exists(),
            "收尾落盘成功后标记应删除"
        );
    }

    /// 落盘失败的收尾:标记保留,退出码 1。
    #[test]
    fn sigterm_with_failed_persist_keeps_marker_and_exits_nonzero() {
        const ENV: &str = "MCE_TEST_SIGTERM_FAIL_CHILD";
        if let Some(dir) = std::env::var_os(ENV) {
            let paths = DaemonPaths {
                data_dir: std::path::PathBuf::from(dir),
            };
            session::begin(&paths).unwrap();
            let state = unflushable_state(&paths);
            install_terminate_handlers();
            spawn_terminate_watcher(state, paths);
            // SAFETY:向自身发送 SIGTERM,验证监视线程。
            unsafe { libc::raise(libc::SIGTERM) };
            std::thread::sleep(Duration::from_secs(5));
            std::process::exit(99); // 监视线程未生效才会走到这里
        }
        let data = tempfile::tempdir().unwrap();
        let out = run_terminate_child(
            "daemon::shutdown::tests::sigterm_with_failed_persist_keeps_marker_and_exits_nonzero",
            ENV,
            data.path(),
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "退出码应为 1;stderr: {stderr}");
        assert!(data.path().join("daemon.running").exists(), "落盘失败必须保留标记");
    }
```

Run: `cargo test -p macEverything --bin macEverything daemon::shutdown`
Expected: 编译失败（`terminate_action`、`install_terminate_handlers`、`spawn_terminate_watcher` 未定义）

- [ ] **Step 2: 实现信号处理与监视线程**

把 `shutdown.rs` 顶部的两行 `use` 替换为：

```rust
use super::{
    acquire_rescan_blocking, persist_final, session, spawn_guarded, EngineState,
};
use client::DaemonPaths;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
```

在 `use` 之后、`shutdown_persist` 的文档注释之前插入：

```rust
/// 终止标志:信号处理器置位,监视线程消费。
static TERMINATE_REQUESTED: AtomicBool = AtomicBool::new(false);

/// 监视线程的轮询间隔 = 信号到开始收尾的最长延迟。
const TERMINATE_POLL: Duration = Duration::from_millis(200);

extern "C" fn on_terminate(_sig: libc::c_int) {
    // 信号处理器内只做一次原子写(异步信号安全)。
    TERMINATE_REQUESTED.store(true, Ordering::SeqCst);
}

/// 注册 SIGTERM/SIGINT 处理器。
pub(super) fn install_terminate_handlers() {
    // SAFETY:处理器只做原子写;`signal` 的处理器参数按平台约定是整数类型的
    // 函数指针(与 main.rs 重置 SIGPIPE 同形)。
    unsafe {
        for sig in [libc::SIGTERM, libc::SIGINT] {
            if libc::signal(sig, on_terminate as libc::sighandler_t) == libc::SIG_ERR {
                log::warn!("注册终止信号处理器失败({sig} 号):该信号将按默认行为终止进程");
            }
        }
    }
}

/// 监视线程:发现终止标志后走收尾并退出进程。已有 `stop` 请求在途时不重复
/// 动作——落盘由处理 Stop 的线程完成,进程由它退出。
pub(super) fn spawn_terminate_watcher(state: Arc<EngineState>, paths: DaemonPaths) {
    spawn_guarded("terminate-watch", move || loop {
        match terminate_action(
            TERMINATE_REQUESTED.load(Ordering::SeqCst),
            state.stopping.load(Ordering::SeqCst),
        ) {
            TerminateAction::None => std::thread::sleep(TERMINATE_POLL),
            TerminateAction::WaitForStop => std::thread::park(),
            TerminateAction::ShutDown => {
                log::info!("收到终止信号,执行最终落盘后退出");
                let (ok, _) = shutdown_persist(&state, &paths);
                std::process::exit(if ok { 0 } else { 1 });
            }
        }
    });
}

enum TerminateAction {
    None,
    /// 已有 Stop 请求在途:由处理它的线程退出进程。
    WaitForStop,
    ShutDown,
}

fn terminate_action(terminate_flag: bool, stopping: bool) -> TerminateAction {
    if !terminate_flag {
        TerminateAction::None
    } else if stopping {
        TerminateAction::WaitForStop
    } else {
        TerminateAction::ShutDown
    }
}

```

Run: `cargo test -p macEverything --bin macEverything daemon::shutdown`
Expected: PASS（5 个）

- [ ] **Step 3: 突变验证**

把 `install_terminate_handlers` 里的循环临时改成 `for sig in [libc::SIGINT]`。

Run: `cargo test -p macEverything --bin macEverything sigterm_runs_shutdown_and_exits_zero`
Expected: FAIL（子进程被 SIGTERM 终止，`code()` 为 None）

还原后重跑，Expected: PASS。

- [ ] **Step 4: 写进程级测试（此时应为红）**

在 `crates/cli/tests/daemon_lifecycle.rs` 的 `stop_by_cli` 之后加：

```rust
/// 经 SIGTERM 停止,返回 daemon 的退出状态。
fn stop_by_sigterm(inst: &Instance, child: &mut Child) -> std::process::ExitStatus {
    kill(child.id(), libc::SIGTERM);
    wait_exit(child, Duration::from_secs(5))
}
```

文件末尾加：

```rust
/// SIGTERM = stop:最终落盘后退出,会话标记与 socket 消失,停止前的变更已落盘。
/// 突变「serve 不注册处理器」→ 进程被信号终止,首条断言红。
#[test]
#[ignore]
fn sigterm_persists_then_clears_marker() {
    let inst = Instance::new();
    let mut child = inst.start();
    inst.wait_ready(Duration::from_secs(30));
    std::fs::write(inst.tree.path().join("docs").join("信号探针.txt"), b"").unwrap();
    inst.wait_found("信号探针", Duration::from_secs(10));
    assert!(inst.marker().exists(), "运行期间会话标记应存在");

    let status = stop_by_sigterm(&inst, &mut child);

    assert!(status.success(), "SIGTERM 后应以退出码 0 退出,实际 {status}");
    assert!(!inst.marker().exists(), "最终落盘成功后会话标记应删除");
    assert!(
        !inst.data.path().join("daemon.sock").exists(),
        "退出前应删除 socket"
    );
    let q = inst.cli(&["query", "--json", "信号探针"]);
    assert_eq!(q["total"].as_u64(), Some(1), "停止前的变更应已落盘,离线可查");
}
```

Run: `cargo test -p macEverything --test daemon_lifecycle sigterm -- --ignored --nocapture`
Expected: FAIL，「SIGTERM 后应以退出码 0 退出,实际 signal: 15 (SIGTERM)」

- [ ] **Step 5: `serve` 接线**

在 `serve` 的 `session::begin` 的 `if let Err(e)` 块之后加：

```rust
    shutdown::install_terminate_handlers();
```

在 cold-start 线程 `spawn_guarded("cold-start", ...)` 的整段之后、`for stream in listener.incoming()` 之前加：

```rust
    // 终止信号监视线程:信号到达后走与 Stop 请求相同的收尾序列再退出。
    shutdown::spawn_terminate_watcher(state.clone(), paths.clone());
```

- [ ] **Step 6: 运行进程级测试，确认通过**

Run: `cargo test -p macEverything --test daemon_lifecycle -- --ignored --nocapture`
Expected: PASS（3 个）

- [ ] **Step 7: 三门禁**

Run: `cargo fmt && cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: 全部通过

- [ ] **Step 8: 提交**

```bash
git add crates/cli/src/daemon.rs crates/cli/src/daemon/shutdown.rs crates/cli/tests/daemon_lifecycle.rs
git -c user.name=modouai -c user.email=zhaoyh603@163.com commit \
  -m "feat(cli): SIGTERM/SIGINT 走 stop 收尾路径" \
  -m "此前未注册终止信号处理,kill 与注销不落盘(tech.md 已写明应走同路径)。
处理器只置原子标志,监视线程每 200ms 查一次,发现后调用 shutdown_persist:
落盘成功退出码 0,失败保留会话标记并退出码 1。Stop 请求在途时不重复动作。" \
  -m "Co-Authored-By: Claude Opus 5 <noreply@anthropic.com>"
```

---

### Task 4: 落盘日志补变更量与增量规模

**Files:**
- Modify: `crates/cli/src/daemon.rs:1387-1388`、`:1431`（`flush_merged`）

日志行不做单测（全局 logger，无可断言出口）；验证方式见 Task 7 的浸泡。

- [ ] **Step 1: 写盘前取数**

把 `flush_merged` 里的：

```rust
        let epoch = st.overlay.epoch();
        let meta = build_meta(state);
```

替换为：

```rust
        let epoch = st.overlay.epoch();
        // 落盘前的变更量与增量规模:落盘不按时间触发后,靠这两个数确认是哪道闸
        let dirty_before = state.dirty.load(Ordering::Relaxed);
        let (overlay_entries, overlay_bytes) = st.overlay.footprint();
        let meta = build_meta(state);
```

- [ ] **Step 2: 日志行带上两个数**

把：

```rust
                log::info!("合并 flush 完成,Base 已 remap 为 mmap,Overlay 清零");
```

替换为：

```rust
                log::info!(
                    "合并 flush 完成,Base 已 remap 为 mmap,Overlay 清零(dirty={dirty_before} overlay={overlay_entries}条/{:.1}MB)",
                    overlay_bytes as f64 / 1e6
                );
```

- [ ] **Step 3: 三门禁**

Run: `cargo fmt && cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: 全部通过

- [ ] **Step 4: 提交**

```bash
git add crates/cli/src/daemon.rs
git -c user.name=modouai -c user.email=zhaoyh603@163.com commit \
  -m "feat(cli): 合并落盘日志带出变更量与增量规模" \
  -m "落盘不再按时间触发后,实际频率由哪道闸决定要从日志确认。" \
  -m "Co-Authored-By: Claude Opus 5 <noreply@anthropic.com>"
```

---

### Task 5: 运行期不按时间落盘（进程级）

**Files:**
- Modify: `crates/cli/tests/daemon_lifecycle.rs`

- [ ] **Step 1: 写测试**

文件末尾加：

```rust
/// 运行期不按时间落盘:有未落盘变更、等待超过原 120s 间隔,盘面索引不被重写。
/// 单元钉 `elapsed_time_alone_never_triggers_flush` 是同一突变的快速版本。
#[test]
#[ignore]
fn pending_change_does_not_flush_by_time() {
    let inst = Instance::new();
    let mut child = inst.start();
    inst.wait_ready(Duration::from_secs(30));
    // 启动补放完成后有一次落盘,等它写完再取基线
    std::thread::sleep(Duration::from_secs(1));
    let mtime_before = std::fs::metadata(inst.index()).unwrap().modified().unwrap();
    std::fs::write(inst.tree.path().join("docs").join("定时探针.txt"), b"").unwrap();
    inst.wait_found("定时探针", Duration::from_secs(10));

    std::thread::sleep(Duration::from_secs(130));

    let mtime_after = std::fs::metadata(inst.index()).unwrap().modified().unwrap();
    assert_eq!(
        mtime_before, mtime_after,
        "130s 内只有少量变更:不应重写 index.bin"
    );
    assert!(inst.marker().exists(), "运行期间会话标记应保留");
    let status = stop_by_sigterm(&inst, &mut child);
    assert!(status.success(), "SIGTERM 后应以退出码 0 退出,实际 {status}");
}
```

- [ ] **Step 2: 运行，确认通过**

Run: `cargo test -p macEverything --test daemon_lifecycle pending_change -- --ignored --nocapture`
Expected: PASS（约 135 秒）

- [ ] **Step 3: 突变验证**

把 `should_flush` 最后一行临时改为：

```rust
    dirty >= FLUSH_DIRTY_LIMIT
        || last.elapsed() >= Duration::from_secs(60)
        || overlay_over_limit(state)
```

Run: `cargo test -p macEverything --test daemon_lifecycle pending_change -- --ignored --nocapture`
Expected: FAIL，「130s 内只有少量变更:不应重写 index.bin」

还原后重跑，Expected: PASS。

- [ ] **Step 4: 三门禁**

Run: `cargo fmt && cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: 全部通过

- [ ] **Step 5: 提交**

```bash
git add crates/cli/tests/daemon_lifecycle.rs
git -c user.name=modouai -c user.email=zhaoyh603@163.com commit \
  -m "test(cli): 覆盖运行期不按时间落盘" \
  -m "隔离实例有未落盘变更并等待 130s,index.bin 的 mtime 不变;SIGTERM 后正常退出。" \
  -m "Co-Authored-By: Claude Opus 5 <noreply@anthropic.com>"
```

---

### Task 6: 文档同步

**Files:**
- Modify: `docs/specs/v1-core/product.md`（6 处）
- Modify: `docs/specs/v1-core/tech.md`（3 处）
- Modify: `docs/specs/memory-footprint/tech.md`（2 处：:75 变更量说明、:166 节流参数段）
- Modify: `docs/architecture.md`（5 处）
- Modify: `docs/usage.md`（3 处）
- Modify: `docs/development.md`（冒烟脚本）
- Modify: `CLAUDE.md`（关键约定）

每处先 Read 确认原文，再 Edit。下面给出的是替换后的完整文本。

- [ ] **Step 1: `docs/specs/v1-core/product.md`**

① 状态表 `重扫中(degraded)` 一行，「进入条件」列加入「上次会话异常退出」：

```markdown
| 重扫中(degraded) | 兜底全量重扫进行中,成本 O(全盘) | 重放不可用(零事件且长停机、日志滚动、重放失败)、系统重扫标记、监听器失效、上次会话异常退出(崩溃、强杀、断电) | 全量重扫完成 → 就绪 |
```

② 以「- 全量重扫为唯一兜底:」开头的一行，整行替换为：

```markdown
- 全量重扫为唯一兜底:仅当重放不可用(零事件且长停机、系统事件日志已滚动丢弃历史、重放失败)、收到系统重扫标记、监听器失效,或上次会话异常退出时触发;触发后状态进「重扫中(degraded)」,状态命令可见。
```

③ 以「- 空闲时零后台活动:」开头的一行，整行替换为：

```markdown
- 空闲时无后台工作:只有事件到达才读磁盘;消费循环(150ms)与终止信号监视线程(200ms)定期醒来,只检查内存中的标志。
```

④ 以「- 落盘时机:」开头的一行，整行替换为：

```markdown
- 落盘时机:不按时间触发。累计变更 ≥ 3 万条,或未合并的增量达到规模上限(15 万条 / 32 MiB)时落盘;daemon 收到 `stop`、SIGTERM 或 SIGINT 时先最终落盘再退出。单次落盘重写整份索引(百万条目约 150MB),按时间触发会让写入量随运行时长线性增长。落盘在消费线程执行,写盘期间只持读锁,查询不受阻。
```

⑤ 命令表 `macEverything stop` 一行，替换为：

```markdown
| `macEverything stop` | 停止引擎,落盘后退出;`kill`(SIGTERM)与注销等同 | 停止确认 |
```

⑥ 在「- `stop` 时完成最终落盘再退出;异常退出(崩溃、断电)不损坏既有索引文件」这一行之后加一行：

```markdown
- 异常退出(崩溃、`kill -9`、断电)后,下次启动检测到会话标记 `daemon.running`:先以落盘索引应答查询,同时后台全量重扫,完成后回到就绪。
```

⑦ 以「- `stop` 时完成最终落盘再退出;」开头的整行（含异常退出半句）替换为：

```markdown
- `stop` 时完成最终落盘再退出,满足完整快照条件才清会话标记;`kill`(SIGTERM/SIGINT)与注销走同一路径。启动恢复未完成或卷操作在途时,收尾不落盘、保留标记(`stop` 应答 `ok=false`,提示「最终落盘未完成」),下次启动自动全量重扫。异常退出(崩溃、断电)不损坏既有索引文件(落盘原子替换:写临时文件成功后替换)。
```

- [ ] **Step 2: `docs/specs/v1-core/tech.md` 与 `docs/specs/memory-footprint/tech.md`**

① 以「**落盘节流**:变更计数器;」开头的整段（单行），整行替换为：

```markdown
**落盘节流**:不按时间触发。累计变更 ≥ 30 000 条,或 Overlay 达到规模上限(150 000 条 / 32 MiB)→ 合并落盘;stop、SIGTERM/SIGINT、重扫收尾、卷挂载卸载、启动补放完成各自触发。**落盘水位取「已应用水位」**(消费线程应用完一批目录 diff 后的最大事件 ID,与「接收水位」分离)——保证落盘水位 ≤ 索引内容对应的事件,「已收未应用」的变更重启后必被重放覆盖;退出/停止前强制排空 pending。快照走 `<file>.tmp` → fsync → rename。`stop` 经 socket 消息触发同一快照路径,响应在落盘完成后返回;SIGTERM/SIGINT 由监视线程转调同一条收尾路径(`shutdown::shutdown_persist`)。单次合并落盘经溢写文件拼接,整份索引写两遍(135 万条 ≈ 297MB);按 120s 定时触发时实机 49.6 小时写 94GB,故取消定时。异常退出后盘面索引的滞后由会话标记 `daemon.running` 识别:启动时标记仍在或落盘水位为 0 即后台全量重扫。收尾时若启动恢复未完成(`recovery_pending`)或卷操作在途(`volume_op_depth` / 卷扫描闸门),不落盘、保留标记,由下次启动重扫——运行期挂载的卷不会在下次启动自动重扫,半卷落盘会永久缺失。
```

② ADR-5 的「**Consequences**」条目之后加一条：

```markdown
- **补充(2026-12-08,flush-on-demand)**:重放只覆盖落盘水位之后的事件,水位之前的缺口(上次会话未落盘的变更)补不回来。daemon 运行期间保留会话标记 `daemon.running`,最终落盘成功后才删除;启动时标记仍在或落盘水位为 0 即全量重扫,不再依赖定时落盘缩短缺口;启动恢复未完成(`recovery_pending`)或卷操作在途时收尾不落盘、保留标记。
```

③ 「## 风险与应对」表末尾加一行：

```markdown
| 异常退出后盘面索引滞后(取消定时落盘) | 会话标记 `daemon.running`(启动写、最终落盘成功后删);启动时标记在或水位为 0 → 后台全量重扫;进程级测试覆盖 SIGTERM、`kill -9`、水位 0 三条路径 |
```

④ `docs/specs/memory-footprint/tech.md` 两处仍引用已删除的 `FLUSH_INTERVAL`,Task 1 的代码质量审查指出：

- 以「- 变更量计入 `dirty`」开头的一行，整行替换为：

```markdown
- 变更量计入 `dirty`，达到累计阈值（3 万条）或 Overlay 规模闸时合并落盘（2026-12-08 起无定时落盘，见 v1-core tech.md「落盘节流」）。
```

- 以「- **节流参数放宽**」开头的一行，整行替换为：

```markdown
- **节流参数**：`FLUSH_DIRTY_LIMIT` 10k→30k（减少 113MB 全量重写与 remap 频率）；停机 flush 时机不变。2026-12-08（flush-on-demand）起定时落盘取消，`FLUSH_INTERVAL` 不再存在，运行期只由累计变更与 Overlay 规模闸触发。
```

- [ ] **Step 3: `docs/architecture.md`**

① 增量管线示意图里的行 `├─ 变更计数 → 落盘节流(30s 或 1 万条 → 快照)`,替换为：

```
             ├─ 变更计数 / Overlay 规模 → 达阈值才合并落盘(无定时落盘)
```

② ADR-9 的「- **腐化自愈**:」条目之后加一条：

```markdown
- **落盘不按时间触发**(flush-on-demand):单次合并落盘把整份索引写两遍,定时触发的写入量与运行时长成正比。运行期只由变更量(3 万条)与 Overlay 规模闸触发;异常退出靠会话标记 `daemon.running` 识别,下次启动全量重扫。
```

③「### 冷启动(有落盘索引)」的代码块整体替换为（原文中的「后台物化」在 ADR-9 之后已不存在，一并更正）：

```
load_mmap 校验 → Shared 视图(立即可查)→ 建 dir_map → 清未挂载卷
  → [会话标记在 / 水位为 0 → 后台全量重扫(degraded)]
  → 建流(since = last_event_id)→ 重放(状态「补齐中」)
  → HistoryDone → 追平(状态「就绪」)+ 落盘一次
```

④「### 进程模型」里以「- `start` 后台化」开头的条目，整条替换为：

```markdown
- `start` 后台化(spawn 自身脱离终端);`stop` 经 socket 消息触发,**最终落盘完成后才响应**。SIGTERM/SIGINT 由监视线程转调同一条收尾路径(`shutdown::shutdown_persist`:等在途重扫 → 最终落盘 → 清会话标记 `daemon.running` → 删 socket);恢复未完成或卷操作在途时收尾不落盘、保留标记。
```

⑤ 同一列表里以「- 日志:」开头的条目,把结尾的「空闲 CPU 0%(纯事件驱动,无定时器)。」改为：

```markdown
空闲 CPU ≈0%(事件驱动;消费循环每 150ms、终止信号监视线程每 200ms 醒一次,只检查内存标志)。
```

- [ ] **Step 4: `docs/usage.md`**

①「### `macEverything stop`」一节，在「响应返回时最终落盘已保证。落盘失败会如实报错(详情见 daemon.log)。」之后加一段：

```markdown
`kill <pid>`(SIGTERM)与注销走同一条收尾路径,同样先落盘再退出。`kill -9`、崩溃、断电不落盘:下次启动自动全量重扫,期间状态显示「重扫中」,旧索引照常可查。
```

②「## 数据目录」表里 `autostart-off` 一行之后加一行：

```markdown
| `daemon.running` | 会话标记:引擎运行期间存在,落盘成功后退出时删除;启动时仍在 = 上次异常退出,自动全量重扫 |
```

③「## 排障」表里「想强制全量重建」一行之后加一行：

```markdown
| 启动后显示「重扫中」 | 上次是异常退出(`kill -9`/崩溃/断电)后的自动重扫,百万条目约 10 秒;持续不结束看 `daemon.log` |
```

④「### `macEverything stop`」在 ① 的段落之后再补一段：

```markdown
最终落盘未完成时(启动恢复未完成、卷扫描在途或落盘失败),`stop` 会如实报错并保留会话标记,下次启动自动全量重扫。手动 `kill` 后若图形界面仍在运行,存活监控会把引擎重新拉起——要彻底停用请用 `macEverything stop`。
```

- [ ] **Step 5: `docs/development.md` 冒烟脚本**

在「## 实机冒烟」代码块的最后一行 `HOME=/tmp/mce-dev ./target/release/macEverything stop` 之后、代码块结束之前追加（`macEverything start` 会打印「引擎已在后台启动(pid N)」,据此定位隔离实例的进程,不用 `pgrep` 以免误杀真实引擎）：

```bash

# SIGTERM = stop:先落盘再退出,会话标记删除(不靠 pgrep 定位,避免误杀真实引擎)
DATA="/tmp/mce-dev/Library/Application Support/macEverything"
PID=$(HOME=/tmp/mce-dev MCE_ROOTS=/tmp/mce-dev ./target/release/macEverything start | sed -n 's/.*pid \([0-9]*\).*/\1/p')
touch /tmp/mce-dev/信号探针.txt && sleep 1
kill -TERM "$PID" && sleep 1
test ! -e "$DATA/daemon.running" && echo "sigterm: 标记已删"
HOME=/tmp/mce-dev ./target/release/macEverything query "信号探针"   # 离线可查
# kill -9:不落盘,标记保留;重启后自动全量重扫
PID=$(HOME=/tmp/mce-dev MCE_ROOTS=/tmp/mce-dev ./target/release/macEverything start | sed -n 's/.*pid \([0-9]*\).*/\1/p')
sleep 2 && kill -9 "$PID"
test -e "$DATA/daemon.running" && echo "kill -9: 标记保留"
HOME=/tmp/mce-dev MCE_ROOTS=/tmp/mce-dev ./target/release/macEverything start
sleep 1 && HOME=/tmp/mce-dev ./target/release/macEverything status    # 重扫中 → 就绪
HOME=/tmp/mce-dev ./target/release/macEverything stop
```

脚本要在 Task 7 实跑一遍，输出不符再修正。

- [ ] **Step 6: `CLAUDE.md` 关键约定**

在「- 重放追平：HistoryDone 标记前强制 drain 全部 pending 事件再置「就绪」，否则就绪早于索引追上。」之后、下一行之前加一条：

```markdown
- 落盘无定时器：`should_flush` 只看累计变更与 Overlay 规模；异常退出靠会话标记 `daemon.running`（启动写、最终落盘成功后删）识别，下次启动全量重扫。新增落盘路径不得引入时间条件。
```

- [ ] **Step 7: 提交**

```bash
git add docs/specs/v1-core/product.md docs/specs/v1-core/tech.md docs/specs/memory-footprint/tech.md docs/architecture.md docs/usage.md docs/development.md CLAUDE.md
git -c user.name=modouai -c user.email=zhaoyh603@163.com commit \
  -m "docs: 同步取消定时落盘后的落盘时机与异常退出恢复" \
  -m "v1-core 产品与技术规格、架构总览、使用指南、冒烟脚本与 CLAUDE.md 关键约定。
architecture.md 冷启动流程里的「后台物化」自 ADR-9 起已不存在,一并更正。" \
  -m "Co-Authored-By: Claude Opus 5 <noreply@anthropic.com>"
```

---

### Task 7: 三门禁、实机冒烟、浸泡

**Files:** 无代码改动（冒烟脚本若与实际输出不符，修正 `docs/development.md` 后补一个提交）

- [ ] **Step 1: release 构建**

Run: `cargo build --release`
Expected: 编译成功，产物 `target/release/macEverything`

- [ ] **Step 2: 三门禁**

Run: `cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: 全部通过

- [ ] **Step 3: 进程级测试（全量，含 130 秒用例）**

Run: `cargo test -p macEverything --test daemon_lifecycle -- --ignored --nocapture`
Expected: PASS（4 个，约 3 分钟）

- [ ] **Step 4: 实机冒烟**

按 `docs/development.md`「实机冒烟」脚本在隔离环境实跑一遍（`HOME=/tmp/mce-dev` 的写法若被会话的命令守卫拒绝，改用 `--data-dir /tmp/mce-dev-data`,其余不变）。预期：

- `query "探针"` 命中；`stop` 后离线自答；重启后重放补齐「重放探针」
- SIGTERM 后输出 `sigterm: 标记已删`，离线查到「信号探针」
- `kill -9` 后输出 `kill -9: 标记保留`；再次启动后 `status` 先显示「重扫中(全量兜底)」再变「就绪」
- 最后一次 `stop` 正常

日志里 `合并 flush 完成` 行带 `dirty=… overlay=…条/…MB`。

- [ ] **Step 5: 浸泡（先向用户确认）**

这一步会在隔离数据目录起第二个 daemon,扫描真实的主目录与 `/Applications`,运行 30 分钟。**开始前告知用户并取得同意。**

把下面的脚本存到 `/tmp/mce-soak.sh`。它以后台方式运行约 30 分钟,结束后自行停止 daemon、输出统计并删除浸泡目录:

```bash
#!/bin/bash
# 浸泡:隔离数据目录 + 真实扫描根,30 分钟;结束后停 daemon 并输出统计。
set -u
BIN="$1"
SOAK=$(mktemp -d /tmp/mce-soak.XXXXXX)
echo "data dir: $SOAK"
MCE_DATA_DIR="$SOAK" MCE_ROOTS="$HOME:/Applications" "$BIN" start
sleep 10   # 等首扫完成
for i in 1 2 3 4 5 6; do
  PID=$(lsof -t "$SOAK/daemon.sock" 2>/dev/null | head -1)
  echo "rss_kb $(date +%H:%M:%S) $(ps -o rss= -p "$PID" 2>/dev/null | tr -d ' ')"
  [ "$i" -lt 6 ] && sleep 300
done
echo "flush_count $(grep -c '合并 flush 完成' "$SOAK/daemon.log")"
echo "rescan_count $(grep -c '重扫完成' "$SOAK/daemon.log")"
grep '合并 flush 完成' "$SOAK/daemon.log" | tail -5
MCE_DATA_DIR="$SOAK" "$BIN" status
MCE_DATA_DIR="$SOAK" "$BIN" stop
test ! -e "$SOAK/daemon.sock" && rm -rf "$SOAK"
echo "soak dir removed"
```

Run（后台）: `bash /tmp/mce-soak.sh "$PWD/target/release/macEverything"`
Expected: 约 30 分钟后退出,输出 6 行 `rss_kb`、`flush_count`、`rescan_count`、最后几次落盘的 `dirty` / `overlay`、一行 `soak dir removed`

预期：`flush_count` 远少于改动前同期的 150 次（30 分钟 ÷ 120 秒）;每次落盘的 `dirty` 接近 30000,或 `overlay` 接近 150000 条 / 32.0MB;`rss_kb` 不持续增长。把数字写进给用户的汇报。若 30 分钟内 `flush_count` 明显高于预期,把各次的 `dirty` / `overlay` 一并汇报,由用户决定是否调整阈值。

---

## 设计条目与任务的对应

| 设计文档条目 | 任务 |
|---|---|
| §3 落盘触发条件（去掉 120 秒） | Task 1、Task 5 |
| §3 `daemon.running` 写入与删除 | Task 2 |
| §3 启动时标记存在 → 重扫 | Task 2 |
| §3 落盘水位为 0 → 重扫 | Task 2 |
| §3 stop / SIGTERM / SIGINT 收尾路径 | Task 2（stop）、Task 3（信号） |
| §4.6 落盘日志 | Task 4 |
| §6 单元测试 1–5 | Task 1（1、2）、Task 2（3、4）、Task 3（5） |
| §6 进程级测试 6–10 | Task 3（6）、Task 2（7、10）、Task 5（9）；用例 8 并入用例 7 |
| §7 文档同步 | Task 6 |
| §6 实机冒烟与浸泡 | Task 7 |
