# about-star-hint 实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 关于页常驻显示 GitHub 标星引导（方案 A：关于卡片下方的独立强调卡，不提供关闭）。

**Architecture:** 关于页在 `draw_about_group` 之后画强调卡（三个新 token）；点击「去点 Star」打开仓库页。无持久化字段。设计与文案见 `docs/superpowers/specs/2026-12-08-about-star-hint-design.md`。

**Tech Stack:** Rust + eframe/egui（painter 自绘星标）；无新依赖。

---

### Task 1: token 与调色板对账

**Files:** `crates/app/src/ui/settings_tokens.rs`

- [ ] `SettingsPalette` 增 `star_banner_fill` / `star_border` / `star_icon`；`dark()` 与 `light()` 按设计取值（浅 `0xFFF4E2FF`/`0xF5A6234D`/`0xF5A623FF`，深 `0xF5A6231F`/`0xF5A62352`/`0xF5A623FF`）。
- [ ] 调色板对账测试数组由 21 行扩到 24 行（加三行，含中文说明）。
- [ ] Run: `cargo test -p macEverything-app settings_tokens::tests::settings_palette_matches_spec_table` → 绿。
- [ ] 突变验证：改浅色 `star_banner_fill` 一位 → 红；还原。
- [ ] 提交。

### Task 2: 文案与仓库 URL

**Files:** `crates/app/src/i18n/catalog.rs`、`crates/app/src/update.rs`

- [ ] catalog 加两条（位置放在关于相关键附近）：
  - `about_star_hint`: "如果 macEverything 帮到了你，请点个 Star 支持我们" / "If macEverything helps you, a Star goes a long way."
  - `about_star_button`: "去点 Star" / "Star on GitHub"
- [ ] `update.rs` 加 `pub const STAR_URL: &str = "https://github.com/modouai/macEverything";` 与 `pub fn open_star_page() -> Result<(), String> { open_url(STAR_URL) }`。
- [ ] `STAR_URL` 常量钉进既有 URL 测试。
- [ ] Run: `cargo test -p macEverything-app` → 绿。
- [ ] 提交。

### Task 3: action 与绘制

**Files:** `crates/app/src/ui/settings_view.rs`、`crates/app/src/ui/settings.rs`

- [ ] `SettingsAction` 增 `OpenStarPage`；`apply_action` 分发 `apply_open_star_page()`（`update::open_star_page()` 失败 `log::warn`）。
- [ ] `draw_about_page`：`draw_about_group(...)` 之后无条件 `draw_star_hint(ui, full_w, palette, actions)`。
- [ ] `draw_star_hint`：`ui.add_space(GROUP_GAP)` → 分配 `(full_w, 56)` → 卡片矩形（左 + CONTENT_PAD.1、宽减 2×CONTENT_PAD.1）→ `rect_filled`（CARD_RADIUS，star_banner_fill）+ `rect_stroke`（star_border，Inside）。
  - 星标：18×18，五角星 = 5 个三角 + 中心五边形，`Shape::convex_polygon`，`star_icon`。
  - 文案：`SUPPORT_FONT`、`text_primary`、左对齐；超宽按 `text_width` 截断并补 `…`。
  - 按钮：「去点 Star」贴右缘（右内边距 16）——`ui.interact` + `rect_filled`（window_fill）+ `rect_stroke`（window_stroke）+ 文本（ADD_BUTTON_FONT, text_primary）；点击 push `OpenStarPage`。
- [ ] headless 测试 `about_star_hint_shows_by_default`：文本含 `about_star_hint` 与 `about_star_button`，版本行/自动检查行仍在。
- [ ] 突变：删 `draw_star_hint` 调用 → 用例红；还原。
- [ ] 提交。

### Task 4: 文档同步

**Files:** `docs/specs/settings-v2.1/design.md`、`docs/usage.md`

- [ ] `design.md` 关于页列举（约 :196）加「GitHub 标星引导」。
- [ ] `usage.md` 关于分组段落补一句：「去点 Star」打开仓库页。
- [ ] 提交。

### Task 5: 验证

- [ ] `cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` 全绿。
- [ ] `bash scripts/bundle.sh` 构建 `.app`；启动后打开 设置 → 关于，确认强调卡常驻显示、深浅色正常、按钮能打开仓库页。
