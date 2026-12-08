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
    use std::io::Write;
    let started_at = unix_secs(std::time::SystemTime::now());
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(paths.running_marker_file())?;
    f.write_all(format!("pid={}\nstarted_at={started_at}\n", std::process::id()).as_bytes())?;
    // 标记服务断电场景:持久化后再返回,否则极端断电下标记可能未落盘,恢复退化为重放。
    f.sync_all()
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
