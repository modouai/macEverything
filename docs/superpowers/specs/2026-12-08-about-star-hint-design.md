# 关于页 GitHub 标星引导（about-star-hint）设计

- 日期：2026-12-08
- 状态：已确认（用户 2026-12-08 选定原型 A「独立强调卡」；同日改为常驻显示、不提供关闭）
- 范围：`crates/app/src/ui/settings_view.rs`（关于页绘制 + 一个 action）、`ui/settings.rs`（action 应用）、`ui/settings_tokens.rs`（三个 token）、`i18n/catalog.rs`、`update.rs`（仓库 URL）；`docs/specs/settings-v2.1/design.md`、`docs/usage.md`
- 原型：`~/Downloads/prototypes/about-star/index.html`（浅/深三布局对比，选定 A）
- 功能代号：about-star-hint

## 1. 背景

参考 CC Switch 的关于页，在「关于」页底部加一条 GitHub 标星引导。我们的设置窗口宽 620，参考图约 900，原句会截断——文案改为在 620 内完整显示的短句。三布局原型对比后选 A：关于卡片下方另起一张暖色强调卡，与现有「每组一张卡片」一致，不改卡片行模型与高度计算。引导常驻显示，不提供关闭。

## 2. 行为契约

| 事件 | 行为 |
|---|---|
| 打开关于页 | 在关于卡片下方显示强调卡：星标图标 + 文案 +「去点 Star」按钮（常驻，无关闭） |
| 点击「去点 Star」 | 用默认浏览器打开 `https://github.com/modouai/macEverything`；失败只记日志（与官网链接同口径，非关键路径） |
| 切换界面语言 | 文案与按钮随 `catalog!` 双语切换 |
| 深浅色 | 两套 token：暖色底、暖色描边、星标色 |

补充语义：

- 星标用 painter 绘制（五角星拆 5 个三角 + 中心五边形），不依赖字体里是否有对应字形。
- 文案（620 宽内可完整显示）：
  - 中文：「如果 macEverything 帮到了你，请点个 Star 支持我们」
  - English："If macEverything helps you, a Star goes a long way."
- 按钮：「去点 Star」/ "Star on GitHub"。

## 3. 实现

### 3.1 token（`ui/settings_tokens.rs`）

新增三枚，深浅两套：

| token | 浅色 | 深色 | 用途 |
|---|---|---|---|
| `star_banner_fill` | `0xFFF4E2FF` | `0xF5A6231F` | 强调卡底 |
| `star_border` | `0xF5A6234DFF` | `0xF5A62352FF` | 强调卡 1px 描边 |
| `star_icon` | `0xF5A623FF` | `0xF5A623FF` | 星标 |

调色板对账测试（`settings_palette_matches_spec_table`）同步加入这三行。

### 3.2 关于页绘制（`ui/settings_view.rs`）

- `SettingsAction` 增加 `OpenStarPage`。
- `draw_about_page` 在 `draw_about_group` 之后画强调卡（无条件）：

```
高度 56、宽 = full_w - 2*CONTENT_PAD.1、圆角 CARD_RADIUS、填充 star_banner_fill、
1px 描边 star_border(StrokeKind::Inside)
左: 星标 18×18(star_icon)+ 间距 12 + 文案(SUPPORT_FONT, text_primary, 超宽截断加 …)
右:「去点 Star」按钮(高 28、圆角 7、window_fill 底 + window_stroke 描边 + text_primary 文字)
```

- 点击按钮 push `OpenStarPage`。
- 高度、内边距与原型一致（左右 16、元素间距 12）。

### 3.3 action 应用（`ui/settings.rs`）

- `apply_open_star_page()`：`crate::update::open_star_page()`，失败 `log::warn`。
- action 分发接进 `apply_action`。

### 3.4 `update.rs`

```rust
/// GitHub 仓库（「关于」页标星引导的按钮目标）。
pub const STAR_URL: &str = "https://github.com/modouai/macEverything";
/// 用默认浏览器打开仓库页；失败返回可读错误（调用方只记日志，非关键路径）。
pub fn open_star_page() -> Result<(), String> {
    open_url(STAR_URL)
}
```

### 3.5 i18n（`i18n/catalog.rs`）

```
about_star_hint: "如果 macEverything 帮到了你，请点个 Star 支持我们"
    / "If macEverything helps you, a Star goes a long way.",
about_star_button: "去点 Star" / "Star on GitHub",
```

## 4. 测试

- `update.rs`：`STAR_URL` 常量钉（仓库地址不得误改）。
- `ui/settings_view.rs`（headless）：关于页文本包含引导文案与按钮文案。
- 突变：删掉绘制调用 → 用例红。
- 星标的绘制无单测（像素级，靠实机与原型核对）。

## 5. 文档同步

- `docs/specs/settings-v2.1/design.md` 的「关于」页列举加上「GitHub 标星引导」。
- `docs/usage.md` 关于分组的描述补一句（引导 +「去点 Star」打开仓库页）。
- `docs/specs/settings-v2.1/plan.md` 的色板行不逐项列举，不动；新 token 由本设计与调色板测试钉住。

## 6. 实施顺序

1. 设计/计划文档（本文件 + plan）。
2. token + 调色板测试。
3. i18n 文案；`update.rs` 的 `STAR_URL`/`open_star_page`。
4. action 与绘制；headless 测试与突变。
5. 文档同步。
6. 三门禁 + `bash scripts/bundle.sh` + 真机看一版。
