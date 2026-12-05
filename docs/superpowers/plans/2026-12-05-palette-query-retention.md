# 悬浮条查询词驻留实现计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 悬浮条在任意方式隐藏后 5 分钟内再次唤起时，回填上次查询词并全选，同时自动重新查询。

**Architecture:** 在 `PaletteState` 增加两个字段（快照与全选待决）和一个 5 分钟常量；输入变更时记录非空查询、清空输入时作废；唤起路径从 `reset()` 改为 `prepare_show(now)`，在窗口内把查询词写回 `input` 并重发查询；首帧聚焦后用 `TextEditState` 写入全选选区。所有隐藏路径无需改动——`reset()` 只清展示态，不清快照。

**Tech Stack:** Rust workspace，`macEverything-app` crate（eframe/egui 0.37），headless 单元测试（`PaletteState::draw` + `egui::Context::run_ui`）。

**规格：** `docs/superpowers/specs/2026-12-05-palette-query-retention-design.md`

**提交约束：** 当前会话未获得提交授权；每个任务以相关测试通过为完成标志，**不要执行 `git commit`**。全部任务完成后由用户决定是否提交。

---

## 文件结构

| 文件 | 职责 | 本计划中的改动 |
|---|---|---|
| `crates/app/src/ui/palette.rs` | 悬浮条状态、绘制、输入会话 | 新增常量/字段/`prepare_show`/`apply_select_all`；输入变更记录与清空；聚焦处写全选；测试 |
| `crates/app/src/ui/mod.rs` | 悬浮条显隐与唤起接线 | `palette_show` 改调 `prepare_show` |
| `docs/specs/v2-ui/product.md` | 产品行为契约 | 已在规格阶段更新（本计划只核对） |
| `docs/usage.md` | 用户文档 | 已在规格阶段更新（本计划只核对） |

---

## Task 1: 快照状态与记录/作废

**Files:**
- Modify: `crates/app/src/ui/palette.rs:1-60`（常量）
- Modify: `crates/app/src/ui/palette.rs:294-385`（`PaletteState` 字段）
- Modify: `crates/app/src/ui/palette.rs:438-484`（初始化）
- Modify: `crates/app/src/ui/palette.rs:522-556`（`reset`）
- Modify: `crates/app/src/ui/palette.rs:1176-1225`（输入变更/清空）
- Test: `crates/app/src/ui/palette.rs`（`mod tests` 内新增）

- [ ] **Step 1: 写失败测试**

在 `crates/app/src/ui/palette.rs` 的 `mod tests` 中，`mod tests {` 之后追加：

```rust
    /// 非空查询被记录为快照;退格清空后立即作废(product:用户主动清空 = 放弃)。
    #[test]
    fn query_snapshot_records_non_empty_and_clears_on_empty() {
        let ctx = egui::Context::default();
        let mut st = PaletteState::new_for_test(
            ctx.clone(),
            DaemonPaths {
                data_dir: std::path::PathBuf::from("/tmp/mce-probe"),
            },
            egui::ViewportId::ROOT,
            None,
        );
        // 预热两帧:首帧 request_focus,次帧起输入框持焦(IME 事件才归它)。
        probe_frame(&ctx, &mut st, vec![]);
        probe_frame(&ctx, &mut st, vec![]);

        probe_frame(&ctx, &mut st, vec![probe_commit("湖")]);
        assert_eq!(st.input, "湖");
        assert_eq!(
            st.retained_query.as_ref().map(|(q, _)| q.as_str()),
            Some("湖"),
            "非空输入须记录快照"
        );

        probe_frame(
            &ctx,
            &mut st,
            vec![egui::Event::Key {
                key: egui::Key::Backspace,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(st.input.is_empty(), "退格清空");
        assert!(st.retained_query.is_none(), "清空输入须立即作废快照");
    }

    /// 隐藏路径共用的 `reset()` 只清展示态,不清驻留快照(所有关闭方式都保留)。
    #[test]
    fn reset_preserves_retained_query_but_clears_display() {
        let ctx = egui::Context::default();
        let mut st = PaletteState::new_for_test(
            ctx.clone(),
            DaemonPaths {
                data_dir: std::path::PathBuf::from("/tmp/mce-probe"),
            },
            egui::ViewportId::ROOT,
            None,
        );
        probe_frame(&ctx, &mut st, vec![]);
        probe_frame(&ctx, &mut st, vec![]);
        probe_frame(&ctx, &mut st, vec![probe_commit("湖")]);

        let at = st.retained_query.as_ref().expect("已记录").1;
        st.reset();
        assert!(st.input.is_empty(), "reset 清空展示态");
        assert_eq!(
            st.retained_query.as_ref().map(|(q, _)| q.as_str()),
            Some("湖"),
            "reset 不清快照"
        );
        assert_eq!(st.retained_query.as_ref().unwrap().1, at, "快照时刻不变");
    }
```

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test -p macEverything-app retained -- --nocapture`

Expected: 编译失败，错误包含 `no field 'retained_query' on type 'PaletteState'`（字段尚未实现）。

- [ ] **Step 3: 实现最小代码**

3a. 在 `DEBOUNCE` 常量（`palette.rs:20`）下方追加：

```rust
/// 查询词驻留窗口:距最后一次用户输入。(Alfred「Show latest query if within
/// 5 minutes」同款;硬编码,不做设置项。)
const QUERY_RETENTION: Duration = Duration::from_secs(300);
```

3b. 在 `PaletteState` 字段末尾（`pending_empty_clear: bool,` 之后，`palette.rs:384` 附近）追加：

```rust
    /// 上次非空查询及记录时刻(5 分钟窗口)。用户清空输入即作废。
    retained_query: Option<(String, Instant)>,
    /// 回填后待执行的全选(首帧聚焦时写 TextEditState)。
    select_all_pending: bool,
```

3c. 在 `with_icons` 初始化列表末尾（`pending_empty_clear: false,` 之后，`palette.rs:483` 附近）追加：

```rust
            retained_query: None,
            select_all_pending: false,
```

3d. 在 `reset()` 中（`palette.rs:555`，`self.pending_empty_clear = false;` 之后）追加：

```rust
        self.select_all_pending = false;
```

3e. 在输入变更处理块（`palette.rs:1191-1195`）改为：

```rust
            self.last_input_at = Some(now); // 空态滞后起算(见 EMPTY_HOLD)
            self.session.on_input(&self.input, now);
            if !self.input.is_empty() {
                // 驻留快照:只记用户真实上屏的非空查询(回填/程序赋值不经此块)。
                self.retained_query = Some((self.input.clone(), now));
                // 防抖到期帧(空闲不排帧:隐藏/无输入时 CPU 仍 0%)
                ctx.request_repaint_after(DEBOUNCE);
            }
```

3f. 在空串清空分支（`palette.rs:1217-1225`）的 `if do_clear {` 内首行追加：

```rust
            self.retained_query = None;
```

- [ ] **Step 4: 运行测试确认通过**

Run: `cargo test -p macEverything-app retained -- --nocapture`

Expected: `2 passed`（`query_snapshot_records_non_empty_and_clears_on_empty`、`reset_preserves_retained_query_but_clears_display`）。

- [ ] **Step 5: 突变验证**

临时删除 3e 中的 `self.retained_query = Some(...)` 一行 → 运行同命令，第一条测试必须失败；恢复该行。再临时删除 3f 中的 `self.retained_query = None;` → 第一条测试必须失败；恢复。

---

## Task 2: 唤起回填与接线

**Files:**
- Modify: `crates/app/src/ui/palette.rs:498-556`（新增 `prepare_show`）
- Modify: `crates/app/src/ui/mod.rs:398-426`（`palette_show`）
- Test: `crates/app/src/ui/palette.rs`（`mod tests` 内新增）

- [ ] **Step 1: 写失败测试**

在 `mod tests` 中追加：

```rust
    /// 5 分钟内唤起:回填查询词、置全选待决、重新发起查询。
    #[test]
    fn prepare_show_restores_within_five_minutes_and_requeries() {
        let ctx = egui::Context::default();
        let mut st = PaletteState::new_for_test(
            ctx.clone(),
            DaemonPaths {
                data_dir: std::path::PathBuf::from("/tmp/mce-probe"),
            },
            egui::ViewportId::ROOT,
            None,
        );
        probe_frame(&ctx, &mut st, vec![]);
        probe_frame(&ctx, &mut st, vec![]);
        probe_frame(&ctx, &mut st, vec![probe_commit("湖")]);
        let at = st.retained_query.as_ref().expect("已记录").1;

        st.prepare_show(at + Duration::from_secs(60));
        assert_eq!(st.input, "湖", "5 分钟内须回填");
        assert!(st.select_all_pending, "回填须置全选待决");

        let fire = st
            .session
            .pending_at(at + Duration::from_secs(60) + DEBOUNCE)
            .expect("回填后须重新发起查询");
        assert_eq!(fire.query, "湖");
    }

    /// 超过 5 分钟:快照作废、空白唤起、不发查询。
    #[test]
    fn prepare_show_discards_after_five_minutes() {
        let ctx = egui::Context::default();
        let mut st = PaletteState::new_for_test(
            ctx.clone(),
            DaemonPaths {
                data_dir: std::path::PathBuf::from("/tmp/mce-probe"),
            },
            egui::ViewportId::ROOT,
            None,
        );
        probe_frame(&ctx, &mut st, vec![]);
        probe_frame(&ctx, &mut st, vec![]);
        probe_frame(&ctx, &mut st, vec![probe_commit("湖")]);
        let at = st.retained_query.as_ref().expect("已记录").1;

        st.prepare_show(at + QUERY_RETENTION + Duration::from_secs(1));
        assert!(st.input.is_empty(), "超窗须空白唤起");
        assert!(st.retained_query.is_none(), "超窗快照作废");
        assert!(
            st.session
                .pending_at(Instant::now() + DEBOUNCE)
                .is_none(),
            "超窗不得发查询"
        );
    }

    /// 回填本身不刷新快照时刻(窗口自最后一次用户输入起算,Alfred 同款)。
    #[test]
    fn prepare_show_does_not_refresh_snapshot_time() {
        let ctx = egui::Context::default();
        let mut st = PaletteState::new_for_test(
            ctx.clone(),
            DaemonPaths {
                data_dir: std::path::PathBuf::from("/tmp/mce-probe"),
            },
            egui::ViewportId::ROOT,
            None,
        );
        probe_frame(&ctx, &mut st, vec![]);
        probe_frame(&ctx, &mut st, vec![]);
        probe_frame(&ctx, &mut st, vec![probe_commit("湖")]);
        let at = st.retained_query.as_ref().expect("已记录").1;

        st.prepare_show(at + Duration::from_secs(120));
        assert_eq!(st.input, "湖");
        // 回填后的首帧:egui 对调用方预置文本不得产出 changed(),否则会当作
        // 新输入刷新时刻;此帧同时钉住该前提。
        probe_frame(&ctx, &mut st, vec![]);
        assert_eq!(
            st.retained_query.as_ref().unwrap().1,
            at,
            "回填不延长 5 分钟窗口"
        );
    }
```

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test -p macEverything-app prepare_show -- --nocapture`

Expected: 编译失败，错误包含 `no method named 'prepare_show'`。

- [ ] **Step 3: 实现最小代码**

3a. 在 `PaletteState` 的 `reset()` 方法之前（`palette.rs:522` 附近）追加：

```rust
    /// 唤起时的状态准备:清展示态,并在 5 分钟窗口内回填上次查询(全选)。
    /// 窗口自最后一次用户输入起算;回填本身不刷新时刻。
    pub fn prepare_show(&mut self, now: Instant) {
        self.reset();
        let Some((query, at)) = self.retained_query.clone() else {
            return;
        };
        if now.saturating_duration_since(at) > QUERY_RETENTION {
            self.retained_query = None;
            log::info!(
                "查询词驻留已超时(>{}s),按空白唤起",
                QUERY_RETENTION.as_secs()
            );
            return;
        }
        self.input = query;
        // 正常防抖重查:索引是最新的,结果按当前磁盘状态刷新。
        self.session.on_input(&self.input, now);
        self.select_all_pending = true;
        log::info!("回填上次查询(5 分钟内):{:?}", self.input);
    }
```

3b. 在 `crates/app/src/ui/mod.rs:408-413` 改为：

```rust
                // 先按屏幕回填宽(窄屏收窄),再 prepare_show——其内 reset 的
                // send_h 须带新宽;5 分钟内的上次查询在此回填并全选。
                s.palette.set_panel_width(w as f32);
                s.palette.prepare_show(std::time::Instant::now());
                s.palette.on_shown(std::time::Instant::now()); // 首帧计时起点(诊断)
```

- [ ] **Step 4: 运行测试确认通过**

Run: `cargo test -p macEverything-app prepare_show -- --nocapture`

Expected: `3 passed`。

- [ ] **Step 5: 突变验证**

把 `prepare_show` 中的 `>` 改成 `<` → `prepare_show_discards_after_five_minutes` 必须失败；恢复。删除 `self.session.on_input(&self.input, now);` → `prepare_show_restores_within_five_minutes_and_requeries` 必须失败；恢复。

---

## Task 3: 回填后的全选

**Files:**
- Modify: `crates/app/src/ui/palette.rs:294-385`（新增 `#[cfg(test)] input_id_probe` 字段）
- Modify: `crates/app/src/ui/palette.rs:438-484`（初始化）
- Modify: `crates/app/src/ui/palette.rs`（新增自由函数 `apply_select_all`）
- Modify: `crates/app/src/ui/palette.rs:1169-1260`（记录 id + 聚焦处调用）
- Test: `crates/app/src/ui/palette.rs`（`mod tests` 内新增）

- [ ] **Step 1: 写失败测试**

在 `mod tests` 中追加：

```rust
    /// 辅助函数把 TextEdit 选区设为全文(与完整窗口 ⌘F 同机制)。
    #[test]
    fn apply_select_all_sets_full_char_range() {
        let ctx = egui::Context::default();
        let id = egui::Id::new("select-all-probe");
        egui::text_edit::TextEditState::default().store(&ctx, id);

        apply_select_all(&ctx, id, "湖北报告");

        let state =
            egui::text_edit::TextEditState::load(&ctx, id).expect("TextEditState 已存储");
        let range = state.cursor.char_range().expect("应设置选区");
        let sorted = range.as_sorted_char_range();
        assert_eq!(
            (sorted.start.0, sorted.end.0),
            (0, 4),
            "选区须覆盖整个查询词"
        );
    }

    /// 端到端:回填后首帧把输入框文本全选(id 取自绘制帧)。
    #[test]
    fn restored_query_is_fully_selected_on_first_frame() {
        let ctx = egui::Context::default();
        let mut st = PaletteState::new_for_test(
            ctx.clone(),
            DaemonPaths {
                data_dir: std::path::PathBuf::from("/tmp/mce-probe"),
            },
            egui::ViewportId::ROOT,
            None,
        );
        probe_frame(&ctx, &mut st, vec![]);
        probe_frame(&ctx, &mut st, vec![]);
        probe_frame(&ctx, &mut st, vec![probe_commit("湖")]);

        st.prepare_show(Instant::now());
        assert_eq!(st.input, "湖");
        assert!(st.select_all_pending);

        probe_frame(&ctx, &mut st, vec![]);
        assert!(!st.select_all_pending, "首帧消费全选待决");
        let id = st.input_id_probe.expect("搜索框 id 已记录");
        let state =
            egui::text_edit::TextEditState::load(&ctx, id).expect("TextEditState 已存储");
        let range = state.cursor.char_range().expect("回填后应全选");
        let sorted = range.as_sorted_char_range();
        assert_eq!(
            (sorted.start.0, sorted.end.0),
            (0, 1),
            "全选覆盖整个查询词"
        );
    }
```

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test -p macEverything-app select_all -- --nocapture`

Expected: 编译失败，错误包含 `no field 'input_id_probe'` 或 `cannot find function 'apply_select_all'`。

- [ ] **Step 3: 实现最小代码**

3a. 在 `PaletteState` 的测试探针字段处（`search_probe: Option<SearchRowProbe>,` 之后，`palette.rs:349` 附近）追加：

```rust
    /// 测试探针:最近一帧搜索框的 egui id(回填全选的端到端断言用;生产不编译)。
    #[cfg(test)]
    input_id_probe: Option<egui::Id>,
```

3b. 在 `with_icons` 初始化列表的 `#[cfg(test)] search_probe: None,` 之后追加：

```rust
            #[cfg(test)]
            input_id_probe: None,
```

3c. 在 `empty_clear_step` 函数附近（`palette.rs:1486` 之后）添加自由函数：

```rust
/// 把输入框文本设为全选(下一帧由 TextEdit 读取)。与完整窗口 ⌘F 同款机制;
/// 供「5 分钟内回填上次查询」使用(直接打字即替换,Delete 即清空)。
/// 返回是否**回读确认**整段选区已写入;失败由调用方下一帧重试(不依赖焦点变化)。
fn apply_select_all(ctx: &egui::Context, id: egui::Id, text: &str) -> bool {
    let Some(mut state) = egui::text_edit::TextEditState::load(ctx, id) else {
        return false;
    };
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::select_all_str(text)));
    state.store(ctx, id);
    let chars = text.chars().count();
    egui::text_edit::TextEditState::load(ctx, id).is_some_and(|s| {
        s.cursor.char_range().is_some_and(|r| {
            let sorted = r.as_sorted_char_range();
            sorted.start.0 == 0 && sorted.end.0 == chars
        })
    })
}
```

3d. 在 `let input_resp = frame.inner;`（`palette.rs:1169`）之后追加：

```rust
        #[cfg(test)]
        {
            self.input_id_probe = Some(input_resp.id);
        }
```

3e. 把 `needs_focus` 块与全选解耦（`palette.rs:1257` 附近）改为：

```rust
        if self.needs_focus {
            input_resp.request_focus();
            self.needs_focus = false;
        }
        // 全选与焦点解耦:视口隐藏不销毁、输入框可能跨隐藏持续持焦,
        // request_focus 对已持焦控件不产生焦点变化;选区直接写 TextEditState,
        // 每帧重试直到回读确认成功。
        if self.select_all_pending {
            if apply_select_all(&ctx, input_resp.id, &self.input) {
                self.select_all_pending = false;
            } else {
                ctx.request_repaint();
            }
        }
```

- [ ] **Step 4: 运行测试确认通过**

Run: `cargo test -p macEverything-app select_all -- --nocapture`

Expected: `1 passed`（`apply_select_all_sets_full_char_range`）。

Run: `cargo test -p macEverything-app restored_query_is_fully_selected -- --nocapture`

Expected: `1 passed`。

- [ ] **Step 5: 突变验证**

删除 3e 中的 `apply_select_all(&ctx, input_resp.id, &self.input);` → `restored_query_is_fully_selected_on_first_frame` 与热路径测试必须失败（辅助函数单测仍绿）；恢复。把 `set_char_range(Some(...select_all_str(text)))` 改成 `set_char_range(None)` → 三条测试都必须失败；恢复。

---

## Task 4: 文档核对、三门禁与实机走查

**Files:**
- Verify: `docs/specs/v2-ui/product.md:75,232`
- Verify: `docs/usage.md:40`

- [ ] **Step 1: 核对文档**

Run: `rg -n "驻留|5 分钟" docs/specs/v2-ui/product.md docs/usage.md`

Expected: `product.md` §2.1 含「输入框内容驻留 **5 分钟**…回填并**全选**」，验收清单含「输入 5 分钟内回填并全选、超时/清空后空白」；`usage.md` 含「输入框内容驻留 5 分钟…回填并全选」。若缺失，按设计文档 §4.5 补齐。

- [ ] **Step 2: 跑三门禁**

Run:
```bash
cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```

Expected: 三条命令全部成功；测试汇总 `test result: ok`，无失败/忽略异常。

- [ ] **Step 3: 出包并实机走查**

Run: `bash scripts/bundle.sh`

启动 `release/macEverything.app`，逐项确认：

1. 搜索一个词（如 `report`）→ 双击结果打开 → 悬浮条隐藏 → ⌥Space：查询词回填且**全选**（直接打字替换、Delete 清空、点击输入框后光标落在点击处）；
2. **不重启 App**、直接 Esc / 点击外部隐藏再 ⌥Space（热路径）：同样回填并全选，直接打字必须替换整词；
3. 清空输入后关闭再开 → 空白；
4. 中文输入法：回填后开始拼音 → 按 Esc 取消组合 → 查询词恢复且仍全选；再关闭重开仍保留；
5. 超时路径：临时把 `QUERY_RETENTION` 改为 `Duration::from_secs(5)`，重新 `cargo build --release` + `bash scripts/bundle.sh`，等 6 秒后 ⌥Space → 空白；改回 `300` 并重新出包；
6. 回填后结果列表能正常刷新（输入后结果 2–4ms + 防抖内出现，无空白卡死）。

- [ ] **Step 4: 汇报**

汇总：测试数量与结果、三门禁输出、实机 6 项结果。**等待用户决定是否提交。**

---

## Task 5: 评审加固（热路径全选、IME 单 Preedit、焦点不刷新）

**Files:**
- Modify: `crates/app/src/ui/palette.rs`（`apply_select_all`、调用点、`track_ime`、空串复判）
- Test: `crates/app/src/ui/palette.rs`（`mod tests` 内新增）
- Modify: `docs/superpowers/specs/2026-12-05-palette-query-retention-design.md`（§3/§4.2/§4.4/§5/§6）

- [x] **Step 1: 热路径与焦点测试**

新增 `hot_reopen_with_focused_input_still_selects_all`（隐藏前断言输入框持焦 → `reset` 后焦点仍在 → `prepare_show` → 首帧/次帧选区均为整段）与 `focus_loss_and_regain_does_not_refresh_snapshot`（`surrender_focus`/`request_focus` 后快照时刻不变）。两者在旧实现上即通过，用于反驳「热路径全选失效」的评审主张。

- [x] **Step 2: 全选读回校验与重试**

`apply_select_all` 改为返回 `bool`：写入选区后重新 `load` 校验 `0..chars`；失败由调用方下一帧重试。调用点从 `needs_focus` 块中拆出，`select_all_pending` 每帧处理直到确认成功。

- [x] **Step 3: IME 单 Preedit 加固**

移除 `ime_cancel_pending`；`track_ime` 只在组合开始时保存 `ime_base_text`、提交时清除。空串复判的恢复条件改为「基线存在且输入变空」，不再依赖 `Preedit("")` / 空 `Commit` 事件。输入变更块中仅当 `!ime_composing` 才清除基线（组合中的退格不算新输入）。

- [x] **Step 4: 单 Preedit 回归测试**

新增 `ime_preedit_then_backspace_restores_query`：只发一次 `Preedit("hao")`，组合态下一次退格删除整个预编辑使输入变空，断言恢复「湖」且快照未作废。突变：恢复分支改 `None` → 测试红。

- [x] **Step 5: 文档对齐**

设计文档 §3 定义「用户输入」的可验证判据（egui `changed()` 仅 `text_changed` 置位）；§4.4 改为与焦点解耦的读回/重试；§5 补热路径与 IME 单 Preedit；§6 补 3 条测试；本计划同步 Task 3 与自检结论。

- [x] **Step 6: 三门禁**

`cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` 全绿（app 663 passed）。

---

## 自检结论

- 规格 §3 的每条行为都有对应任务：记录/作废（Task 1）、回填/超时/时钟（Task 2）、全选（Task 3）、文档与验收（Task 4）、评审加固（Task 5：热路径全选、IME 单 Preedit、焦点不刷新）。
- 无占位符；所有代码、命令、期望输出均已给出。
- 类型/命名前后一致：`retained_query`、`select_all_pending`、`prepare_show`、`apply_select_all`、`QUERY_RETENTION`、`input_id_probe`、`ime_base_text`。
