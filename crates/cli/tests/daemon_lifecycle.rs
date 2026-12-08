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

    /// 轮询到状态 `ready` 且 `built_at` 不早于给定时刻(重扫完成的可判定信号)。
    fn wait_ready_since(&self, since: u64, timeout: Duration) -> Value {
        let deadline = Instant::now() + timeout;
        loop {
            let s = self.status();
            if s["state"] == "ready" && s["built_at"].as_u64().unwrap_or(0) >= since {
                return s;
            }
            assert!(
                Instant::now() < deadline,
                "等待就绪且 built_at ≥ {since} 超时,最后状态: {s}\n{}",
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
        assert!(
            Instant::now() < deadline,
            "daemon 未在 {:?} 内退出",
            timeout
        );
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

/// 经 SIGTERM 停止,返回 daemon 的退出状态。
fn stop_by_sigterm(child: &mut Child) -> std::process::ExitStatus {
    kill(child.id(), libc::SIGTERM);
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
    let ready = inst.wait_ready_since(restarted_at, Duration::from_secs(60));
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

    cross_second_boundary();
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

    let status = stop_by_sigterm(&mut child);

    assert!(
        status.success(),
        "SIGTERM 后应以退出码 0 退出,实际 {status}"
    );
    assert!(!inst.marker().exists(), "最终落盘成功后会话标记应删除");
    assert!(
        !inst.data.path().join("daemon.sock").exists(),
        "退出前应删除 socket"
    );
    let q = inst.cli(&["query", "--json", "信号探针"]);
    assert_eq!(
        q["total"].as_u64(),
        Some(1),
        "停止前的变更应已落盘,离线可查"
    );
}

/// 运行期不按时间落盘:有未落盘变更、等待超过原 120s 间隔,盘面索引不被重写。
/// 单元钉 `elapsed_time_alone_never_triggers_flush` 是同一突变的快速版本。
#[test]
#[ignore]
fn pending_change_does_not_flush_by_time() {
    let inst = Instance::new();
    let mut child = inst.start();
    inst.wait_ready(Duration::from_secs(30));
    // 启动补放完成后的落盘可能晚于就绪:等 index.bin 的 mtime 稳定再取基线。
    let mut last = std::fs::metadata(inst.index()).unwrap().modified().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        std::thread::sleep(Duration::from_millis(500));
        let now = std::fs::metadata(inst.index()).unwrap().modified().unwrap();
        if now == last {
            break;
        }
        assert!(Instant::now() < deadline, "index.bin 在 10s 内没有稳定");
        last = now;
    }
    let mtime_before = last;
    std::fs::write(inst.tree.path().join("docs").join("定时探针.txt"), b"").unwrap();
    inst.wait_found("定时探针", Duration::from_secs(10));

    std::thread::sleep(Duration::from_secs(130));

    let mtime_after = std::fs::metadata(inst.index()).unwrap().modified().unwrap();
    assert_eq!(
        mtime_before, mtime_after,
        "130s 内只有少量变更:不应重写 index.bin"
    );
    assert!(inst.marker().exists(), "运行期间会话标记应保留");
    let status = stop_by_sigterm(&mut child);
    assert!(
        status.success(),
        "SIGTERM 后应以退出码 0 退出,实际 {status}"
    );
}

/// 干净停止后再启动、停机窗口只有「无名称变化」的事件:启动补放不需要整包
/// 重写 index.bin(旧行为每次启动写一遍 ~300MB)。
/// 突变「HistoryDone 无条件 flush」→ 启动时 mtime 变化,本测红。
#[test]
#[ignore]
fn clean_start_without_content_changes_does_not_rewrite_index() {
    let inst = Instance::new();
    let mut child = inst.start();
    inst.wait_ready(Duration::from_secs(30));
    let status = stop_by_sigterm(&mut child);
    assert!(status.success(), "首轮停止应以 0 退出,实际 {status}");
    let persisted = std::fs::metadata(inst.index()).unwrap().modified().unwrap();

    // 停机窗口内产生一个事件但不改名称(改 mtime/内容):重放会 diff,但索引
    // 条目无变化。
    let probe = inst.tree.path().join("docs").join("基础探针.md");
    std::fs::write(&probe, b"y").unwrap();

    let mut child = inst.start();
    inst.wait_ready(Duration::from_secs(30));
    // 留出任何晚于就绪的异步落盘时间。
    std::thread::sleep(Duration::from_secs(2));
    let after_start = std::fs::metadata(inst.index()).unwrap().modified().unwrap();
    assert_eq!(persisted, after_start, "无内容变化的启动不应重写 index.bin");
    let status = stop_by_sigterm(&mut child);
    assert!(status.success(), "停止应以 0 退出,实际 {status}");
}
