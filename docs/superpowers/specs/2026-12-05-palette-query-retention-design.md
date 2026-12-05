# 悬浮条查询词驻留（palette-query-retention）设计

- 日期：2026-12-05
- 状态：已确认（用户 2026-12-05 选定方案 C：所有隐藏方式 + 5 分钟窗口）
- 范围：`crates/app/src/ui/palette.rs`（状态/记录/回填/全选）+ `crates/app/src/ui/mod.rs`（唤起接线）+ 产品与使用文档；引擎、协议、完整窗口无改动
- 功能代号：palette-query-retention

## 1. 背景与依据

用户场景：搜索 → 点击结果行打开 → 悬浮条自动隐藏 → 再次 ⌥Space 时输入框空白，只能重打。诉求是保留上次查询一段时间：既能一键删掉重搜，也能接着改、继续看上次搜索的内容。

2026-12-05 调研（原生与主流启动器）：

- **Spotlight**（macOS 26/27）：关闭后重开输入框为空白，靠 **↑** 调出搜索历史（iDownloadBlog、TechRadar）。
- **Alfred**：Preferences → Advanced → History 的「Show latest query if within 5 minutes」。勾选后，**5 分钟内**再次唤起即回填上次查询，文本处于**全选/覆盖**状态；5 分钟硬编码不可调；**不区分关闭方式**（Esc、点击外部、执行结果后收起都算）；该功能默认关闭（隐私考虑）。
- **Raycast**：「Pop to Root Search」延迟（立即 / 最长 180 秒）在关闭后保留离开时的状态。

采用 Alfred 模型（本设计的方案 C），理由：

1. 用户诉求与 Alfred 行为逐条对应（限时、回填、全选覆盖）；
2. 判定只有一个时间条件，不需要区分隐藏原因，实现面小；
3. Alfred 回填会重跑工作流，有用户反馈副作用；本产品的回填只重新做本地索引查询，无副作用。

## 2. 目标与非目标

### 目标

1. 用户最后一次输入的非空查询被记住 5 分钟。
2. 任意方式隐藏后重开，若在窗口内：回填查询词、全选，并自动重新发起查询。
3. 超窗或用户主动清空输入：快照作废，回到空白唤起。
4. 不改变结果列表语义、键位、焦点请求、隐藏/尺寸/高度动画行为。

### 非目标

- 不做 ↑ 查询历史列表（Alfred 的最近 20 条）；本期只保留最近一条。
- 不缓存结果列表；回填后按正常防抖重新查询（索引是最新的）。
- 不覆盖完整结果窗口的搜索框（其 ⌘F 聚焦并全选已独立实现）。
- 不新增设置项或配置项；5 分钟为常量。

## 3. 行为契约

| 事件 | 行为 |
|---|---|
| 用户输入变为非空 | 记录快照：查询词 + 时刻。「用户输入」的可验证判据 = 本帧 TextEdit 文本被**实际编辑**（egui `changed()`，仅键盘/粘贴/IME 上屏/辅助功能写入置位；程序赋值与焦点变化不置位——egui 仅在 `text_changed` 时 `mark_changed`） |
| 用户清空输入 | 快照立即作废 |
| 打开结果（↵ / ⌘↵ / 双击）、Esc、失焦、再按 ⌥Space、视口关闭请求 | 隐藏并清展示态；**快照保留** |
| ⌥↵ 打开完整窗口 | 查询词转入完整窗口；悬浮条快照照常保留 |
| 再次唤起，距最后输入 ≤ 5 分钟 | 回填查询词并全选；`session.on_input` 触发一次重新查询 |
| 再次唤起，距最后输入 > 5 分钟 | 快照作废，空白唤起（现状） |

补充语义：

- **时钟起算点**：最后一次用户输入，而非隐藏时刻；回填本身不延长窗口（Alfred 同款）。
- **全选后的操作**：直接打字 = 替换全部；Delete/Backspace = 清空；点击输入框 = 取消选中、在光标处继续编辑。
- **输入法**：只记录最终上屏文本；组合中关闭不记录预编辑串。
- **时间口径**：`std::time::Instant`（与现有 Session/焦点计时一致）。系统睡眠期间不计时；唤醒后仍可能命中窗口，视为可接受。

## 4. 实现

### 4.1 状态（`palette.rs`）

```rust
/// 5 分钟窗口：距最后一次用户输入。（Alfred「Show latest query if within
/// 5 minutes」同款；硬编码，不做设置项。）
const QUERY_RETENTION: Duration = Duration::from_secs(300);

pub struct PaletteState {
    // ...
    /// 上次非空查询及记录时刻；用户清空输入即作废。
    retained_query: Option<(String, Instant)>,
    /// 回填后待执行的全选（下一帧由 TextEditState 读取，与完整窗口 ⌘F 同款）。
    select_all_pending: bool,
}
```

`reset()` 维持现有「清展示态」职责，**不清** `retained_query`：所有隐藏路径无需逐个改造。`reset()` 需把 `select_all_pending` 复位为 false。

### 4.2 记录快照

在输入变更处理块（`palette.rs` 约 1176 行，`input_resp.changed() && !preedit`）内，非空输入立即记录：

```rust
self.session.on_input(&self.input, now);
if !self.input.is_empty() {
    // 驻留快照:只记用户真实上屏的非空查询(回填/程序赋值不经此块)。
    self.retained_query = Some((self.input.clone(), now));
    ctx.request_repaint_after(DEBOUNCE);
}
```

**清空**放在同一帧的 `if do_clear` 分支（约 1217 行），与「清空即清结果」同点：

```rust
if do_clear {
    self.retained_query = None;
    self.results.clear();
    ...
}
```

不放在输入变更块里直接判空：IME 过渡帧（`Preedit("")` 清组合）的瞬时空串会误清快照，`do_clear` 已经过 `empty_clear_step` 的过渡帧待决处理。回填走 `prepare_show`，不经此块；egui 只在 `text_changed` 时置 `changed()`，调用方预置文本与焦点变化都不置位——两条前提各有单测钉住（`prepare_show_does_not_refresh_snapshot_time`、`focus_loss_and_regain_does_not_refresh_snapshot`）。

### 4.3 唤起时回填（`PaletteState::prepare_show`）

```rust
pub fn prepare_show(&mut self, now: Instant) {
    self.reset();
    let Some((q, t)) = self.retained_query.clone() else { return };
    if now.saturating_duration_since(t) > QUERY_RETENTION {
        self.retained_query = None;
        return;
    }
    self.input = q;
    self.session.on_input(&self.input, now); // 正常防抖重新查询
    self.select_all_pending = true;
}
```

`ui/mod.rs::palette_show` 中 `s.palette.reset()` 改为 `s.palette.prepare_show(std::time::Instant::now())`；顺序保持在 `set_panel_width` 之后、`on_shown` 之前。

### 4.4 全选

全选**不依赖焦点变化**，每帧在待决期间写入并回读校验（与 `results.rs:961-976` 的完整窗口 ⌘F 同一机制，但多了确认与重试）：

```rust
/// 返回是否回读确认整段选区已写入;失败由调用方下一帧重试。
fn apply_select_all(ctx: &egui::Context, id: egui::Id, text: &str) -> bool {
    let Some(mut state) = egui::text_edit::TextEditState::load(ctx, id) else {
        return false;
    };
    state.cursor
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

调用点与 `needs_focus` 解耦（约 1300 行）：

```rust
if self.needs_focus {
    input_resp.request_focus();
    self.needs_focus = false;
}
if self.select_all_pending {
    if apply_select_all(&ctx, input_resp.id, &self.input) {
        self.select_all_pending = false;
    } else {
        ctx.request_repaint(); // 状态未就绪:下一帧重试
    }
}
```

`TextEdit::id_salt` 派生出的 id 与 `input_resp.id` 相同（egui 0.37 `builder.rs:527`）；状态在下一帧被 TextEdit 读取并显示为全选。测试用 `#[cfg(test)] input_id_probe` 记录本帧 `input_resp.id`，做端到端断言。

### 4.5 文档同步

- `docs/specs/v2-ui/product.md` §2.1 行为描述 + 验收清单中「输入清空」条目改为 5 分钟回填语义。
- `docs/usage.md`「悬浮条」第 1 条同步用户可见说明。

## 5. 边界与风险

- **回填重查 0 命中**：显示「无匹配项」空态，不是空白输入态；属正确行为。
- **热路径全选**：隐藏走 `orderOut`、视口不销毁，egui 焦点按 id 保留，输入框常跨隐藏持续持焦；此时 `request_focus` 作用于已持焦控件，不产生焦点变化。因此全选写入与焦点解耦：每帧直接写 `TextEditState` 并回读确认，失败下一帧重试。单测 `hot_reopen_with_focused_input_still_selects_all` 显式构造「隐藏前持焦 → reset → 回填」并断言首帧/次帧选区均为整段。
- **隐藏态内存**：只多驻留一个查询词 String，可忽略；不驻留结果列表。
- **不区分隐藏方式**：Esc 也回填，与 Alfred 一致；输入已全选，误开时一次打字或删除即可覆盖，不改 Esc 的关闭语义。
- **IME 组合取消**：回填文本处于全选态，egui 在组合开始时删除选区并插入预编辑（`clear_preedit_text`）。只要组合尚未提交而输入变空，就恢复组合前文本并重新全选，且**不得**把这次空串当成用户清空去作废快照。判据绑定输入结果（`ime_base_text` 存在 + 输入变空），不依赖是否收到 `Preedit("")` 或空 `Commit`——输入法可能只发一次非空 `Preedit` 就结束。两条单测分别覆盖显式取消与「单 Preedit + 退格」。
- **完整窗口与悬浮条共用查询词**：本期不做联动；⌥↵ 传入完整窗口后，悬浮条快照仍是同一词。

## 6. 测试与验收

headless 单测（`palette.rs` tests，复用 `probe_frame`）：

1. 5 分钟内 `prepare_show`：输入回填、`select_all_pending = true`、`session.pending_at` 已排查询；
2. 超过 5 分钟：输入为空、`retained_query` 清空；
3. 用户清空输入：快照作废；
4. 隐藏等价路径 `reset()` 后快照仍在；
5. 回填不刷新时间戳：回填后 `retained_query` 时刻不变。
6. IME 组合取消：回填文本全选后开始拼音再取消，恢复组合前文本并保留快照（Preedit 链 headless 复现）。
7. IME 单 Preedit：只发一次 `Preedit` 后退格删掉预编辑，输入变空仍恢复组合前查询。
8. 热路径全选：输入框跨隐藏持续持焦时，首帧/次帧选区均为整段。
9. 焦点丢失/恢复：不刷新驻留时刻。

突变验证：把窗口比较改为反向、或删掉记录/清除逻辑，对应测试必须变红。

人工验证（`bash scripts/bundle.sh`）：

1. 搜索 → 单击选中 + 双击打开结果 → 悬浮条隐藏 → ⌥Space：查询词回填且全选；
2. 同上但用 Esc / 点击外部关闭 → ⌥Space：同样回填（5 分钟内）；
3. 全选状态下直接打字 = 替换、Delete = 清空、点击输入框后光标落在点击处；
4. 清空输入后关闭再开 → 空白；
5. 等待超过 5 分钟（或临时把常量调小做一次实机）→ 空白。

## 7. 实施顺序

1. `PaletteState` 字段 + 常量 + `reset` 复位；
2. 输入变更记录 + 清空作废；
3. `prepare_show` + `ui/mod.rs` 接线；
4. 全选写入；
5. 单测与突变验证；
6. 文档同步；
7. `fmt --check && clippy -D warnings && test` 三门禁 + 实机走查。
