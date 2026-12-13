# 新增目录下降补扫（rename-descend）技术规格

- 日期：2026-12-10
- 状态：已实现（2026-12-10）
- 产品契约：`product.md`

## 1. 根因

增量管线只对「事件路径所指目录」做 diff，前提是 FSEvents 会为每个变更目录产生事件。
目录级事件（`DIR_EVENTS`）不满足这个前提：rename 只产生父目录一条事件。

实机探针（2026-12-10，`engine` 的 `start_stream` 同参数，对同一目录 `mv d1 d2`）：

| 建流参数 | 收到的事件路径 |
|---|---|
| `FILE_EVENTS`（2.8.0 前） | `…/d1`、`…/d2`（`ItemRenamed`） |
| `DIR_EVENTS`（2.8.0 起） | `…/`（父目录，仅此一条） |

`FILE_EVENTS` 时代 `d2` 自身是一条事件路径，`diff_one` 的补链逻辑最后会对 `d2` 做
diff，内容自然入索引。切到 `DIR_EVENTS` 后这个下降信号消失，而补链逻辑只覆盖
「事件路径已指向未索引目录」的情形，不覆盖「新目录只是别处 diff 的副产物」。

## 2. 机制：diff 产物里带上新增目录，向上逐层下钻

```
事件(父目录 P) → diff_one(P)
  └ apply_and_track(P) → overlay.apply_diff_collect(P) → 返回 DiffStats + new_dirs
        └ new_dirs: 本次 listing 中「此前不存在、且为目录」的子项（P/name）
  └ 把 new_dirs 送入工作队列，逐个 diff_one(C)（C 的 diff 又会产出 C 的新增子目录）
  └ 队列耗尽 = 新增子树闭合
```

### 2.1 engine：`Overlay::apply_diff_collect`

```rust
pub fn apply_diff(&mut self, base, target, abs_dir, excludes) -> io::Result<DiffStats> {
    self.apply_diff_collect(base, target, abs_dir, excludes, &mut Vec::new())
}

pub fn apply_diff_collect(
    &mut self, base: &dyn IndexView, target: DiffTarget,
    abs_dir: &Path, excludes: &[PathBuf],
    new_dirs: &mut Vec<PathBuf>,
) -> io::Result<DiffStats>
```

- 在 listing 循环里判定新增目录：`*is_dir && prior.get(name) != Some(&true)`，
  即此前不存在，或此前是同名**文件**（类型翻转后其子树同样需要读）。
  push `abs_dir.join(name)`。
- `prior` 是「本次 diff 前的子项集」（首 diff 取 Base 子项，其后取 overlay 子项），
  不能用 `existing.is_none()`：首 diff 时 overlay anchor 没有子项，会把整份 listing
  误判为新增，退回「大目录首次 diff 全量下钻」的旧问题。
- `same` 短路分支（零漂移直接返回）不产生新增目录。

### 2.2 daemon：`diff_one` 改为工作队列

`apply_and_track` / `mask_deleted_via_parent` / `handle_diff_error` 各增加一个
`pending: &mut Vec<PathBuf>` 参数，透传到 `apply_diff_collect`。`diff_one` 由
「单目录」改为「单入口 + 工作队列」：

```rust
fn diff_one(state: &EngineState, abs_dir: &Path) -> u32 {
    let mut pending: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();      // 同一入口内去重
    let mut total = diff_one_apply(state, abs_dir, &mut pending);
    while let Some(d) = pending.pop() {
        if seen.insert(d.clone()) {
            total += diff_one_apply(state, &d, &mut pending);
        }
    }
    total
}
```

- 每次 `diff_one_apply` 内部照旧取 holder 写锁 + dir_map 锁并释放，队列处理在锁外，
  无重入死锁。
- 工作量上界 = 本次事件触及的新增目录数；每个目录在一次 `diff_one` 内最多 diff 一次。
  常规 mkdir/解压场景这些目录本来也会因自身事件被 diff（同批 `DirBatcher` 去重），
  不增加净成本；rename 场景是补上原本缺失的工作。
- 排除目录不进 listing（`read_dir_listing` 既有语义），不会被下降扫描拉回索引。

## 3. 与既有机制的交互

| 机制 | 交互 |
|---|---|
| 补链（目标未索引时逐级向下） | 保留。它覆盖「事件先于父目录到达」；本特性覆盖「新目录无事件」。两者可同时触发，结果幂等 |
| 重扫窗口记账（`rescanning` → `rescan_dirty`） | 不变；下降产生的 diff 同样登记 |
| 卷扫描闸门（`gate_volume_diff`） | 不变；闸门内的 diff 只登记不应用，重放时再产下降 |
| 抽样对拍（`sampling_finds_gap`） | 返回的变更计数口径不变（新增目录自身的 added 单独计） |
| 墓碑/删除方向 | 不涉及 |

## 4. 风险

- **大目录首次 diff**：若以 `existing.is_none()` 判定新增，`cargo build` 级别的目录
  会把整层子项当新增并逐个下钻。判定必须基于 `prior`（见 2.1）。
- **改名为风暴**：移动超大树（十万级目录）会产生大量 read_dir，占用消费线程。这是
  真实工作量，不设上限；但需实测确认不触发丢弃类标记（失败则退化为去抖重扫，
  最终一致仍在）。Overlay 规模闸（`apply_batch` 每目录检查）不变：单次 rename 的
  全部下钻落在同一次 `diff_one` 内，超限的合并落盘顺延到本次事件处理之后，
  峰值 Overlay ≈ 被移动子树规模。
- **重复入队**：同一目录可能被多个祖先 diff 同时收录，`seen` 集合去重。
