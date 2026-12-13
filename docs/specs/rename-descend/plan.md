# 新增目录下降补扫（rename-descend）实现计划

- 日期：2026-12-10
- 状态：已实现（2026-12-10）
- 技术规格：`tech.md`

## 任务

1. **RED：engine 层测试**
   `crates/engine/src/overlay.rs`：扫描含 `d1/sub/leaf.txt` 的树，磁盘上 `d1 → d2`，
   对根目录 `apply_diff_collect`，断言 `new_dirs == [root/d2]`；再断言零漂移 diff 与
   未变化的既有子目录不出现在 `new_dirs`。先跑红。

2. **GREEN：`apply_diff_collect`**
   签名按 `tech.md` §2.1；`apply_diff` 委托到它（空 Vec）。判定用 `prior`，不用
   `existing`。

3. **RED：daemon 层测试**
   `crates/cli/src/daemon.rs`：
   - `rename_same_parent_descends_into_moved_dir`：`seeded_state(root, ["d1","d1/sub"])`
     → `d1/sub/leaf.txt` → 磁盘 `rename d1 → d2` → `diff_one(root)` → 合成视图里
     必须存在 `d2/sub/leaf.txt`，且不存在 `d1` 前缀的活条目。
   - `move_into_existing_dir_descends`：树 `a/x.txt`、`b/`，磁盘 `mv a b/a` →
     `diff_one(root)` → 视图存在 `b/a/x.txt`。先跑红。

4. **GREEN：工作队列**
   `apply_and_track` / `mask_deleted_via_parent` / `handle_diff_error` 增加
   `pending: &mut Vec<PathBuf>`；`diff_one` 拆成 `diff_one_apply` + 队列循环
   （`seen` 去重）。

5. **突变验证**（每条都临时改坏实现，确认对应测试变红后还原）
   - 去掉 overlay 的 `new_dirs.push(...)` → 第 1、3 步测试全红。
   - `prior.get(name) != Some(&true)` 改成 `existing.is_none()` → 首 diff 用例红
     （既有子目录被误判新增）。
   - 去掉 `diff_one` 的队列循环 → 第 3 步两条测试红。

6. **文档同步**
   `docs/architecture.md` §6 增量管线补「新增目录下降」一步；
   `docs/specs/v1-core/tech.md` 增量管线段补一句机制说明。

7. **三门禁**
   `cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`。

8. **实机冒烟**（隔离环境，按 `docs/development.md`）
   `HOME=/tmp/mce-dev` + 独立数据目录起 daemon → 建树 → 改名目录 → 查询新路径命中、
   旧路径不命中 → 移入既有目录再验一次 → 停 daemon。

## 完成判据

- 上述测试与突变验证逐条留痕；三门禁全绿；实机冒烟两项通过。

## 执行记录（2026-12-10）

- RED 留痕：engine 三条测试先报「新增清单为空」；daemon 两条测试先报「d2 存在、内容缺失」
  （与线上症状同形）。
- 突变验证：
  - 去掉 `new_dirs.push` → engine 2 红 + daemon 2 红。
  - 判定基准改为 overlay 子项（`old.get(name).is_none()`）→ `collect_new_dirs_reports_only_added_dirs` 红
    （既有目录 `keep` 被误报）。
  - 去掉 `diff_one` 队列循环 → daemon 2 红。
- 三门禁：`fmt --check` / `clippy -D warnings` / `test --workspace`（1051 项）全绿。
- 实机冒烟（`--data-dir /tmp/mce-rename/data`，`MCE_ROOTS=/tmp/mce-rename/tree`）：
  - 同父改目录名 → 1s 内新路径命中、旧路径 0 项；
  - 移入既有目录（深层 2 级）→ 1s 内新路径命中、旧路径 0 项；
  - 批量建 50×2 目录 + 50 文件 → 150 条全部收录，日志 `drops=0`。
- 实机语义钉：`live_dir_events_rename_reports_parent_only` 通过（rename 只报父目录）。
