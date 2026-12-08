//! 收尾路径与终止信号。`shutdown_persist` 是 `stop` 请求与 SIGTERM/SIGINT 共用
//! 的收尾序列:等在途重扫 → 最终落盘 → 成功则清会话标记 → 删 socket。
use super::{acquire_rescan_blocking, persist_final, session, EngineState};
use client::DaemonPaths;

/// 收尾序列(`stop` 请求与 SIGTERM/SIGINT 共用),返回(落盘成功, 条目数)。
/// 落盘失败时标记保留:下次启动据此全量重扫。
/// 前置条件:调用方已置 `state.stopping`——消费线程退出时的排空落盘
/// (`if stopping { flush }`)依赖它。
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

    /// Overlaid 态,且合并写必然失败:落盘目标 `index.bin` 被目录占用,写临时
    /// 文件成功但 rename 到目录必 EISDIR。(临时文件名是
    /// `index.bin.<pid>.<seq>.tmp`,不是固定 `index.bin.tmp`,占位 tmp 名挡不住写。)
    fn unflushable_state(paths: &DaemonPaths) -> Arc<EngineState> {
        std::fs::create_dir(paths.index_file()).unwrap();
        let state = Arc::new(EngineState::new());
        let mut idx = engine::index::Index::new();
        idx.insert("/mce-shutdown-probe", engine::entry::NO_PARENT, true);
        *state.holder.write_fail_fast("holder") = IndexHolder::Overlaid(Box::new(OverlaidState {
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
        assert!(
            !paths.running_marker_file().exists(),
            "落盘成功后标记应删除"
        );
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
