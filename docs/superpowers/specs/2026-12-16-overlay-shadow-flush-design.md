# Overlay 影子工作集触发落盘风暴修复

- 日期：2026-12-16
- 范围：`crates/cli/src/daemon.rs`（`OVERLAY_FLUSH_ENTRIES` / `OVERLAY_FLUSH_BYTES` 与测试）、文档数值同步

## 背景与诊断

实机（macOS 27，daemon 自 2026-12-08 17:55 启动，索引 153MB）：

- 进程累计写入 95GB；`daemon.log` 记录合并落盘 299 次（单次满索引重写约 300MB，写两遍），其中 2026-12-16 一天 174 次（开发期 cargo 构建 ∥ 测试期间 12:00–13:30 占 61 次）。
- 每次日志均为 `dirty` 很小、`overlay≈238000条/32.9MB`，且 `dirty=2` 也会触发。
- 索引根 `/Users/zhaoyh` 包含 `project/macEverything/target/debug/deps`（239,870 个子项，未在默认排除项中）。

成因链：该大目录被 diff 时 `apply_diff_collect` 把整份 listing 复制进 Overlay（影子工作集 ~238k 条 / 32.9MB）；旧 Overlay 规模闸为 150,000 条 / 32 MiB，其中条目闸低于影子条目数（32.9MB 仍低于旧 32 MiB 字节闸，实际由条目闸触发）。cargo 每次构建改动目录任意文件 → 首次 diff 重建 ~33MB 影子 → 立刻越过规模闸 → `should_flush` 因 `dirty>0` 触发整份索引合并落盘 → Overlay 清空 → 下一次构建重复。影子工作集是单次 diff 的常态驻留成本，按它触发只会反复整包重写。

## 决策

- Overlay 规模闸定位为**硬内存上限**，阈值须高于单个大目录首次 diff 的影子工作集：
  - `OVERLAY_FLUSH_ENTRIES`：150,000 → **400,000**
  - `OVERLAY_FLUSH_BYTES`：32 MiB → **48 MiB**
- 变更积累仍由 `FLUSH_DIRTY_LIMIT`（30,000）主导；事件风暴/多个大目录影子仍会撞硬上限触发落盘。
- 不引入时间条件（保持 flush-on-demand 契约）。

## 验收

- 单测 `single_large_dir_shadow_overlay_does_not_trigger_gate`：`(238_445, 32_900_000)` 不越界、字节闸留出高于 40MB 的头寸；两个同规模影子越界（`>=` 边界仍由原测试钉住）。突变回旧条目闸或旧字节闸（150_000 / 32MiB）→ 测试红。
- 三门禁全绿；文档数值同步（`docs/specs/v1-core/product.md`、`docs/specs/v1-core/tech.md`）。

## 已知限制 / 后续

- 机制未变，仅把闸值移到单个大目录影子工作集之上：若用户被修改的目录影子工作集合计超过 400,000 条 / 48 MiB（例如超大 monorepo 或同时修改多个大目录），仍会退化为每次改动触发整包重写。根治方向为「不物化整份影子（delta/tombstone Overlay）」或「规模闸结合真实变更量（dirty-aware）」，需单独设计。
- 新阈值下单大目录影子常驻约 40MB（旧闸会落盘后清掉）；最坏 400,000 条 / 48 MiB 上限下 Overlay 常驻约 60MB，需在后续内存验收中按 `docs/specs/memory-footprint` 口径复核（daemon 稳态 ≤100MB 目标）。
