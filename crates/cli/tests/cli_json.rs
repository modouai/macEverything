//! 进程级契约:退出码、`--json` 时 stdout 只能是单个 JSON 对象、用法错误只写 stderr。
use serde_json::Value;
use std::collections::BTreeSet;
use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_macEverything")
}

/// 隔离环境:HOME 与数据目录都在临时目录,绝不碰真实索引。
fn isolated() -> (tempfile::TempDir, Command) {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Command::new(bin());
    c.env("HOME", dir.path())
        .env("MCE_DATA_DIR", dir.path().join("data"));
    (dir, c)
}

#[test]
fn no_args_is_usage_error_with_empty_stdout() {
    let out = Command::new(bin()).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert!(!out.stderr.is_empty());
}

#[test]
fn status_json_no_index_is_one_object() {
    let (_d, mut c) = isolated();
    let out = c.args(["status", "--json"]).output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["state"], "no_index");
    assert_eq!(v["entry_count"], 0);
    assert_eq!(v["offline"], true);
}

/// 无索引状态字段集固定;`index_file` 指向目标数据目录下的预期路径。
#[test]
fn status_json_no_index_has_exact_key_set() {
    let (d, mut c) = isolated();
    let out = c.args(["status", "--json"]).output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    let keys: BTreeSet<String> = v.as_object().unwrap().keys().cloned().collect();
    let expected: BTreeSet<String> = [
        "schema_version",
        "state",
        "entry_count",
        "gaps",
        "io_error_count",
        "built_at",
        "index_file",
        "offline",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert_eq!(keys, expected);
    let index = d.path().join("data").join("index.bin");
    assert_eq!(v["index_file"], serde_json::json!(index.to_string_lossy()));
}

#[test]
fn query_json_without_index_is_coded_null_error() {
    let (_d, mut c) = isolated();
    let out = c.args(["query", "--json", "x"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["schema_version"], 1);
    assert!(v["error"]["code"].is_null());
    assert!(!v["error"]["message"].as_str().unwrap().is_empty());
}

#[test]
fn desc_without_sort_exits_2_with_empty_stdout() {
    let (_d, mut c) = isolated();
    let out = c.args(["query", "--json", "--desc", "x"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
}

/// 用法错误先于数据目录解析:即使带 `--json` 也不输出 JSON 对象。
#[test]
fn usage_error_with_json_leaves_stdout_empty() {
    let (_d, mut c) = isolated();
    let out = c.args(["status", "--json", "--bogus"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert!(!out.stderr.is_empty());
}

/// `--data-dir` 相对路径是用法错误(退出码 2),不得进入运行期。
#[test]
fn relative_data_dir_flag_exits_2_with_empty_stdout() {
    let (_d, mut c) = isolated();
    let out = c
        .args(["--data-dir", "rel", "status", "--json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert!(!out.stderr.is_empty());
}

/// `MCE_DATA_DIR` 相对路径是运行期错误:JSON 模式下仍输出错误对象到 stdout。
#[test]
fn relative_env_data_dir_is_runtime_error_json() {
    let dir = tempfile::tempdir().unwrap();
    let out = Command::new(bin())
        .env("HOME", dir.path())
        .env("MCE_DATA_DIR", "rel")
        .args(["status", "--json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["schema_version"], 1);
    assert!(v["error"]["code"].is_null());
    assert!(v["error"]["message"].as_str().unwrap().contains("绝对路径"));
}

/// 人类模式同一错误只写 stderr,stdout 保持空。
#[test]
fn relative_env_data_dir_human_error_goes_to_stderr() {
    let dir = tempfile::tempdir().unwrap();
    let out = Command::new(bin())
        .env("HOME", dir.path())
        .env("MCE_DATA_DIR", "rel")
        .arg("status")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert!(!out.stderr.is_empty());
}

/// 父进程预检(设计 §4.2 步骤 1):数据目录被普通文件占用 → `start` 在 spawn
/// 前失败,退出码 1,stderr 含路径与 errno;不进入 spawn 后台路径,无子 daemon。
/// 突变「删 start 的 ensure_data_dir 预检」:错误退化为 spawn 后的
/// 「引擎未启动(退出码 …)」泛化文案(不含路径),两个断言必红。
#[test]
fn start_with_data_dir_occupied_by_file_fails_before_spawn() {
    let dir = tempfile::tempdir().unwrap();
    let occupied = dir.path().join("occupied");
    std::fs::write(&occupied, b"x").unwrap();
    let out = Command::new(bin())
        .env("HOME", dir.path())
        .env("MCE_DATA_DIR", &occupied)
        .arg("start")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("数据目录不可用"), "{stderr}");
    assert!(
        stderr.contains(occupied.to_string_lossy().as_ref()),
        "stderr 应含数据目录路径:\n{stderr}"
    );
    // 预检挡在 spawn 前:数据目录(实为文件)旁不得出现 daemon.sock,
    // 也无从产生后台引擎进程
    assert!(!dir.path().join("daemon.sock").exists());
}

/// 单连接桩 daemon:读一次请求,回一条 `Response::Stop`。accept 带期限,
/// 路径没对上时测试失败而非永久阻塞。
fn stub_stop_daemon(data_dir: std::path::PathBuf, ok: bool) -> std::thread::JoinHandle<()> {
    use std::io::{Read, Write};
    std::fs::create_dir_all(&data_dir).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(data_dir.join("daemon.sock")).unwrap();
    listener.set_nonblocking(true).unwrap();
    std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let mut s = loop {
            match listener.accept() {
                Ok((s, _)) => break s,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "CLI 未在 30s 内连接桩 daemon"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(e) => panic!("accept 失败: {e}"),
            }
        };
        s.set_read_timeout(Some(std::time::Duration::from_secs(30)))
            .unwrap();
        let mut len = [0u8; 4];
        s.read_exact(&mut len).unwrap();
        let n = u32::from_le_bytes(len) as usize;
        let mut req = vec![0u8; n];
        s.read_exact(&mut req).unwrap();
        let out = protocol::encode(&protocol::Response::Stop {
            ok,
            final_entry_count: 7,
        })
        .unwrap();
        s.write_all(&out).unwrap();
        s.flush().unwrap();
    })
}

/// 用户主动 stop 时 daemon 已停止但最终落盘未完成:CLI 须如实报错(退出码 1),
/// 但仍写 `daemon.stop-intent`——否则 GUI 存活监控会把刚停掉的引擎重新拉起。
/// 突变「删 main.rs 的写 intent」→ intent 断言红。
#[test]
fn stop_unpersisted_still_writes_stop_intent() {
    let (dir, mut c) = isolated();
    let data = dir.path().join("data");
    let stub = stub_stop_daemon(data.clone(), false);
    let out = c.arg("stop").output().unwrap();
    stub.join().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("最终落盘未完成"), "{stderr}");
    assert!(
        data.join("daemon.stop-intent").exists(),
        "已停止即应写 stop 意图标记"
    );
}

/// 对照组:最终落盘完成 → 退出码 0、stdout 报条目数、intent 同样存在。
#[test]
fn stop_persisted_reports_count_and_writes_stop_intent() {
    let (dir, mut c) = isolated();
    let data = dir.path().join("data");
    let stub = stub_stop_daemon(data.clone(), true);
    let out = c.arg("stop").output().unwrap();
    stub.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("已停止,最终条目数 7"), "{stdout}");
    assert!(
        data.join("daemon.stop-intent").exists(),
        "正常停止也应写 stop 意图标记"
    );
}
