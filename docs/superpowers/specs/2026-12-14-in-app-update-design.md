# 应用内更新（in-app-update）设计

- 日期：2026-12-14
- 状态：已确认（2026-12-13～14 分四批经用户确认；实现方式选定自研更新器，更新窗口体验对标 Sparkle 标准窗口）
- 范围：`crates/app`（update 模块、平台层、UI、托盘、设置、i18n）、`scripts/release.sh`、站点仓 `macEverything-site`（`version.json`、`downloads` Function、`check_seo.py`、文档）、两仓隐私与使用文档
- 前置规格：站点仓 `docs/update-check-design.md`（v2.4 发现新版本，本设计取代其中的四条非目标）
- 原型：`~/Downloads/prototypes/in-app-update/index.html`（悬浮条 / 完整窗口 / 更新窗口四态 / 托盘与关于页，支持深浅色切换）

## 1. 背景

现状：App 启动静默检查一次、常驻后每 24h 检查一次官网 `version.json`，发现新版本只改托盘与设置页文案，动作是用浏览器打开下载页。升级完全靠用户手动下载 DMG、拖入「应用程序」。

从升级数据看这条路径的扩散很慢：2026-12-09 的近 7 日检查中，2.8.1 仍占 58%，发版 1.5 天后的 2.8.3 只有 10 次。

目标是把「发现 → 阅读更新说明 → 下载 → 替换 → 重启」收进应用内完成。

## 2. 目标与非目标

### 目标

1. 发现新版本后在悬浮条与完整窗口显示提示条；点击打开更新窗口，展示更新说明、版本、大小，可一键下载并安装。
2. 下载完成后自动停 daemon、换包、重启，全程无需用户操作文件系统。
3. 换包只接受与当前 App 同一代码签名身份的安装包；任何失败路径结束后机器上都留着一个能启动的 macEverything。
4. 支持「稍后提醒」与「跳过此版本」。
5. 站点清单、发布脚本、发布校验一并更新，发布流程仍可人工校验。

### 非目标

- 自动弹出更新窗口（用户选定：只提示，不弹窗）。
- 后台静默下载、断点续传、增量/差分包。
- 强制更新、回滚到旧版本、灰度发布、多更新通道。
- 接入 Sparkle 或其他更新框架（2026-12-13 对比后选定自研，理由见 §3）。
- 更新安装包走阿里云镜像（镜像不接入更新链路）。
- 系统通知。

## 3. 已确认决策

| 决策 | 结论 |
|---|---|
| 提示方式 | 悬浮条提示条 + 完整窗口提示条 + 托盘 + 设置页，不自动弹窗 |
| 更新窗口形态 | egui 自绘，交互对标 Sparkle 标准窗口：更新说明、安装按钮、下载进度、中英本地化 |
| 实现方式 | 自研：NSURLSession 下载、Security framework 校验、原子换包、`/bin/sh` helper 重启 |
| 更新说明范围 | 列出所有比当前版本新的版本（新→旧），站点清单保留最近 5 个版本 |
| 跳过语义 | 提示条「×」与窗口「跳过此版本」写入设置，该版本不再提示；托盘与设置页入口保留 |
| 安装时机 | 下载校验通过后立即安装并重启，期间约 3–5 秒不可用 |
| 下载中关窗 | 取消下载，回到可重试状态；校验与安装阶段不可取消 |
| 下载托管 | 继续放 Cloudflare Pages `downloads/`；`release.sh` 超过 25 MiB 直接失败；迁移路径写进文档（见 §14） |
| 随版发布 | 随 2.9.0 发布；2.8.3 及更早版本的用户需最后一次手动下载 |

### 3.1 自研而非 Sparkle 的理由

- 更新窗口必须与现有 egui 视觉一致；Sparkle 标准窗口不可定制，自定义 `SPUUserDriver` 要从 Rust 实现约 20 个 protocol 方法，工作量和出错面都高于自研。
- 不引入二进制框架（Sparkle 2.10.1 框架 2.9 MB）、嵌套签名流程与 EdDSA 密钥管理。
- 安装边界有回退兜底：非管理员、只读位置、从 DMG 运行、开发构建一律退回官网下载，不会卡死。

### 3.2 一次性引导事实

装着 2.8.3 及更早版本的用户没有本功能的代码，无法收到应用内更新，需要最后一次手动下载。从带本功能的第一个版本起生效。

## 4. 行为契约

### 4.1 发现新版本

检查时机不变：启动一次（`check_updates` 开启时）、常驻每 24h 一次、托盘与设置页手动检查。

| 入口 | 显示 | 点击行为 |
|---|---|---|
| 悬浮条提示条 | 面板下沿通栏「发现新版本 vX.Y.Z」（页脚下方，最底一条）；右侧「立即更新」与「×」 | 点击非「×」区域打开更新窗口并隐藏悬浮条；「×」= 跳过此版本 |
| 完整窗口提示条 | 标题栏右侧、设置齿轮左边的紧凑胶囊：「发现新版本 vX.Y.Z」+「立即更新」+「×」；高 24，不占表格区，窗口默认尺寸与表格区不变 | 点击非「×」区域打开更新窗口（完整窗口保持打开）；「×」= 跳过此版本 |
| 托盘 | 「有新版本 vX.Y.Z — 立即更新」；下载中「正在下载更新 N%」；校验/安装中「正在安装更新…」 | 打开更新窗口；安装中禁用 |
| 设置 → 关于 | 状态说明 + 按钮「立即更新」 | 打开更新窗口 |

- 两个提示条同一状态源、同一套文案与配色，仅左右内边距随所在容器（悬浮条 20、完整窗口 16）。
- 提示条仅在 `Available` 且版本不等于 `skipped_version` 时显示。
- 托盘与设置页入口不受跳过影响，跳过后仍可手动打开更新窗口。
- 更新窗口已打开时，托盘与提示条点击只把窗口置前。

### 4.2 更新窗口

固定尺寸、不可缩放，视觉 token 与设置窗同一套；打开走原生居中/置前（与 `open_settings` 同模式）。

```
● ● ●
 [图标]  发现新版本 v2.9.0
         2026-12-20 · 17.5 MiB
 ┌────────────────────────────────────┐
 │ v2.9.0                              │
 │ [新增] 应用内更新：发现新版本后…      │
 │ [改进] 优化磁盘读写性能。             │
 │ [修复] …                             │
 └────────────────────────────────────┘
 查看完整更新日志 ↗
        [跳过此版本] [稍后提醒] [下载并安装]
```

| 状态 | 内容 | 按钮 |
|---|---|---|
| 待下载（资格判定中） | 更新说明照常 | 三个按钮禁用 |
| 待下载 | 同上 | 「跳过此版本」「稍后提醒」「下载并安装」 |
| 下载中 | 底部换进度条 +「正在下载 8.2 / 17.5 MiB」 | 「取消」 |
| 校验 / 安装 | 「正在校验…」「正在安装…」 | 无（关窗无效） |
| 下载失败 | 原因一行 | 「重试」「稍后提醒」 |
| 无法应用内安装 | 原因一行，按钮换「前往下载」（官网下载页） | 「稍后提醒」 |

- 「稍后提醒」只关窗，提示条与托盘入口保留。
- 「跳过此版本」写入 `settings.toml`；同版本不再出现提示条。
- 更新说明按版本分组，每条带「新增 / 改进 / 修复」标签；「查看完整更新日志」按界面语言打开 `/changelog/`（中文）或 `/en/changelog/`（英文）。
- Esc 与关闭按钮：待下载 = 同「稍后提醒」；下载中 = 取消；校验/安装中无效。

### 4.3 安装

下载与校验通过后自动执行：停 daemon（索引落盘）→ 原子换包 → App 退出 → 重新启动。daemon 由新版本重新拉起，索引从落盘文件加载。

### 4.4 视觉（原型定稿）

原型：`~/Downloads/prototypes/in-app-update/index.html`（浅/深切换、1440/768/360 三档验证过）。新增配色深浅两套放 `ui/update_tokens.rs`，与现有 token 文件同一纪律（绘制层不写色值）。

**悬浮条提示条**（面板下沿、最底一条，在页脚下方；底角随面板圆角裁切）

| 项 | 值 |
|---|---|
| 高 | 36，上方沿用容器现有 1px 分隔线 |
| 左右内边距 | 20 |
| 底 | `update_banner_fill`：浅 `rgba(74,92,196,0.08)`、深 `rgba(124,142,255,0.16)` |
| 图标 | 16×16 圆内上箭头，`update_icon`：浅 `#4A5CC4`、深 `#A9B6FF` |
| 文字 | 13pt 字重 500，现有 `text_primary`（`file_name` 同值） |
| 动作按钮 | 高 24、左右 10、圆角 6、12pt 500；底 `accent`（浅 `#4A5CC4`、深 `#5B6FD9`）、字白 |
| × | 20×20，`text_secondary`，悬停 `control_fill` |

**完整窗口提示条**（标题栏右侧、齿轮左边，紧凑胶囊）

| 项 | 值 |
|---|---|
| 位置 | 标题栏高 32 内垂直居中；与齿轮间距 8 |
| 胶囊 | 高 24、圆角 6、内边距 左 8 右 4、子间距 6，底同 `update_banner_fill` |
| 图标 | 14×14，`update_icon` |
| 文字 | 12pt 字重 500，`text_primary` |
| 动作按钮 | 高 20、左右 8、圆角 5、11.5pt 500，底 `accent`、字白 |
| × | 18×18，`text_secondary` |

窗口尺寸与表格区不因提示条变化（仍为 1080×627、表格区 480）。

**更新窗口**

| 项 | 值 |
|---|---|
| 尺寸 | 宽 520，高随内容；标题栏 44（与设置窗同）、正文左右内边距 24 |
| 头部 | 应用图标 56×56 圆角 12；标题 17pt 600「发现新版本 vX.Y.Z」；副标题 12pt `text_secondary`「日期 · 大小」 |
| 说明卡 | `card_fill` 圆角 10 内边距 14/16；高自适应，上限 260，超出滚动 |
| 版本组 | 标题 13pt 600 + 日期 11.5pt `text_secondary`；条目标题 13pt 行高 1.55 |
| 标签 | 11pt 500 圆角 5，沿用官网更新日志配色：新增 `#EEF0FB`/`#4A5CC4`（深 `rgba(124,142,255,0.16)`/`#A9B6FF`）、改进 `#E9F5EC`/`#1D6B3A`（深 `rgba(52,199,89,0.16)`/`#7ED99A`）、修复 `#ECECF0`/`#5F6774`（深 `rgba(255,255,255,0.08)`/`#A2AAB4`） |
| 链接行 | 「查看完整更新日志 ↗」12pt `text_secondary` 下划线 |
| 错误行 | 12pt `error_text` |
| 提示块 | 12pt `warn_text`，底 `warn_fill`，圆角 7，内边距 7/10 |
| 进度条 | 高 6 圆角 3，轨道 `progress_track`（浅 `rgba(0,0,0,0.08)`、深 `rgba(255,255,255,0.10)`），填充 `accent`；下方 12pt 次要「正在下载 8.2 / 17.5 MiB」与百分比 |
| 按钮 | 高 28 圆角 7 13pt 500：主 `accent`/白；次 `control_fill`/`control_text`；幽灵透明/`text_secondary`。布局：左「跳过此版本」，右「稍后提醒」+ 主动作 |

## 5. 版本清单 v2

`GET https://maceverything.modouai.dev/version.json`：

```json
{
  "version": "2.9.0",
  "releases": [
    {
      "version": "2.9.0",
      "date": "2026-12-20",
      "size": 18329896,
      "sha256": "…64 位十六进制…",
      "url": "https://maceverything.modouai.dev/downloads/macEverything-2.9.0.zip",
      "min_macos": "13.0",
      "notes": {
        "zh": [{ "tag": "new", "text": "应用内更新：发现新版本后在悬浮条提示，点击即可下载安装。" }],
        "en": [{ "tag": "new", "text": "In-app updates: get notified in the search bar, download and install in one click." }]
      }
    }
  ]
}
```

规则：

- 顶层 `version` 保留（2.8.3 及更早版本只读它），未知字段忽略。
- `releases` 按版本降序，站点保留最近 5 个；顶层 `version` 必须等于 `releases[0].version`，不一致按检查失败处理。
- 判定用 `releases[0]`：严格大于当前版本才算有新版本；`min_macos` 高于运行中系统版本时不提示（用户仍可手动下载）。
- 更新说明取所有比当前版本新的条目；当前语言缺失回退另一种语言；未知 `tag` 按无标签纯文本显示。
- `url` 必须 HTTPS 且与清单同主机（沿用现有判定）；`size` ≤ 100 MiB；`sha256` 为 64 位十六进制。
- 只有顶层 `version`、没有 `releases` 时退回现有行为（不提供应用内安装，按钮为「前往下载」）。
- 响应约束（HTTPS、状态码、64 KiB 上限、忽略缓存）沿用 `update-check-design.md` §4.2。

## 6. 模块划分

| 位置 | 职责 |
|---|---|
| `crates/app/src/update/manifest.rs` | v2 清单解析、判定、更新说明选取（纯逻辑） |
| `crates/app/src/update/state.rs` | `UpdateState` 状态机：检查、下载、校验、安装（现有实现迁入并扩展） |
| `crates/app/src/update/install.rs` | 安装资格判定、暂存路径、incoming 命名、helper 脚本生成（纯逻辑，文件系统经 trait 注入，同 `cli_install::InstallerFs`） |
| `crates/app/src/update/worker.rs` | 下载、校验、安装的工作线程编排 |
| `crates/app/src/update/mod.rs` | 版本号、常量、文案、网址（现有 `update.rs` 内容迁入） |
| `crates/app/src/platform/mac_update.rs` | 下载任务（NSURLSession）、SHA-256（CommonCrypto）、签名校验（Security framework）、bundle 查询、helper 派生；unsafe 集中于此 |
| `crates/app/src/ui/update_window.rs` | 更新窗口视口 |
| `crates/app/src/ui/update_tokens.rs` | 新增：提示条与更新窗口配色（深浅两套 + 调色板对账测试） |

另改：`ui/palette.rs`（悬浮条提示条）、`ui/results.rs`（完整窗口提示条）、`ui/mod.rs`（视口注册、action 分发、启动清理）、`ui/settings.rs` / `ui/settings_view.rs`（关于页按钮）、`tray.rs`、`i18n/{catalog,format}.rs`、`settings.rs`（`skipped_version`）。

## 7. 状态机

```rust
enum UpdatePhase {
    Idle,
    Checking,
    UpToDate,
    Available { version: String },
    Downloading { received: u64, total: u64 },
    Verifying { version: String },
    Installing { version: String },
    DownloadFailed { version: String },
    Failed,                    // 检查失败
}
```

```
Checking ──清单判定──→ Available | UpToDate | Failed
Available ──下载并安装──→ Downloading ──完成──→ Verifying ──通过──→ Installing ──→ 进程退出
    ↑                        │  ↑                    │
    └── 取消/关闭窗口 ────────┘  └── 重试 ←── DownloadFailed（原因）
```

- `Available` 只带版本号，更新说明、目标 release、资格判定结果放在 `UpdateState` 的附属字段；托盘每帧的状态比较保持廉价。
- 检查、下载同一时刻各至多一个在途；重复点击由状态机拒绝。
- 事件经 `mpsc` 回投（`Progress` / `Verified` / `InstallReady` / `Failed`），工作线程退出时唤醒窗口（沿用 `RepaintOnDrop`）。
- 只有下载进行中才产生周期重绘；其余状态零帧。

## 8. 下载与校验

1. **下载**：`NSURLSession` 下载任务直接落临时文件，工作线程每 250ms 读已收/预期字节数上报进度。60 秒无进度判失败。取消置位后 `cancel()` 任务。
2. **约束**：最终 URL 仍为 HTTPS 且主机与清单一致；状态 200；已收字节 ≤ `size` 且 ≤ 100 MiB；完成后文件大小必须等于 `size`。
3. **SHA-256**：流式哈希（CommonCrypto `CC_SHA256_*`，不新增 crate），必须等于 `sha256`。
4. **解包**：`/usr/bin/ditto -x -k <zip> <暂存目录>`，顶层必须恰好是 `macEverything.app`。
5. **签名校验**（Security framework，`objc2-security` 已在 `Cargo.lock`）：
   - 新包通过 `SecStaticCodeCheckValidity` 严格校验；
   - 且满足**本进程的 designated requirement**（`SecCodeCopySelf` → `SecCodeCopyDesignatedRequirement`），即同一 bundle ID、同一 Team ID；
   - 新包 `CFBundleShortVersionString` 等于清单版本。
   - 若 binding 不可用，退回调用 `/usr/bin/codesign --verify --strict` 与 `-dv` 解析（PoC-2 判定）。
6. 校验通过后进入安装；失败一律删除暂存并回到可重试状态。

## 9. 换包与重启

1. 把暂存的新包 rename 到包含 `.app` 的目录（如 `/Applications`）下的隐藏名 `.macEverything-incoming-<pid>.app`（同卷 rename，原子）。失败 → 中止。
2. 停 daemon：`engine_launcher::pause_health_monitor()` + `set_expected_running(false)` + `client::stop`。「daemon 未在运行」视为成功；其余失败 → 移除 incoming、恢复期望位、报错中止。
3. 派生 `/bin/sh` helper：`CommandExt::process_group(0)`，stdio 与输出重定向到 `~/Library/Caches/macEverything/updates/install.log`；参数走位置参数，不拼进脚本。派生失败 → 移除 incoming、恢复期望位并在后台重启引擎，报错中止。
4. **本进程**执行 `renameatx_np(RENAME_SWAP)` 原子交换 incoming 与目标路径。之后目标路径已是新包，旧包挂在 incoming 路径下，本进程仍从旧 inode 运行；任何时刻目标路径都有完整 App。交换失败 → 移除 incoming、恢复期望位并在后台重启引擎，报错中止（helper 最多空等到超时退出，不动作）。
5. 走现有托盘退出路径（`quitting = true` → `Close ROOT` → `on_exit` 还原窗口类）。
6. helper 等本进程 pid 消失（每 100ms 检查，上限 60 秒）后 `open -g` 目标路径，再 `rm -rf` incoming。超时不动作、写日志退出（磁盘上已是新包，下次启动自然生效）。

helper 脚本（生成函数的输出，单测钉住）：

```sh
#!/bin/sh
set -u
log="$4"
i=0
while kill -0 "$1" 2>/dev/null; do
  i=$((i + 1))
  if [ "$i" -gt 600 ]; then echo "timeout: app still running" >>"$log"; exit 1; fi
  sleep 0.1
done
open -g "$3" >>"$log" 2>&1 || echo "open failed: $?" >>"$log"
rm -rf "$2" >>"$log" 2>&1
```

调用：`/bin/sh -c <脚本> mce-update-helper <pid> <incoming> <target> <log>`。

**启动清理**：每次 App 启动时删除缓存目录下的更新暂存，以及安装目录里遗留的 `.macEverything-incoming-*`。

## 10. 安装资格

满足全部条件才提供「下载并安装」，否则按钮为「前往下载」并显示原因：

- bundle 路径不在 `/AppTranslocation/` 下、不在 `/Volumes/` 下，所在卷非只读。
- 包含 `.app` 的目录（如 `/Applications`）可写（`access W_OK`）。
- 本进程是 Developer ID 签名且有 bundle ID（ad-hoc 或 `cargo run` 形态不满足）。
- 文件系统支持 `RENAME_SWAP`（APFS/HFS+ 满足）。
- 安装卷剩余空间 ≥ 3 × `size`。

资格判定在工作线程执行，结果缓存，一个进程内只算一次。

## 11. 隐私

- 联网请求只有两种：`GET /version.json`（现有）与用户点击后的 `GET /downloads/<文件>.zip`。
- UA 均为 `macEverything/<当前版本>`；不带设备/用户标识、无查询参数。
- 下载使用系统共享 `NSURLSession`（走系统 TLS 与代理）。

## 12. 错误处理

| 场景 | 行为 |
|---|---|
| 清单解析失败、顶层与 `releases[0]` 不一致 | 检查失败，只记日志 |
| 最新版本要求更高 macOS | 不提示 |
| 下载网络失败、60 秒无进度 | 「下载失败，请检查网络后重试」 |
| 大小或 SHA-256 不符、解包失败 | 「安装包校验失败」 |
| 签名校验失败 | 「安装包签名校验失败」，日志按安全事件记录 |
| 暂存改名失败、空间不足 | 显示原因，可重试 |
| 停 daemon 失败 | 「无法停止引擎，请稍后重试」，引擎与旧版本不受影响 |
| helper 派生失败 | 移除 incoming、恢复期望位并在后台重启引擎，旧版本继续运行，可重试 |
| 原子交换失败 | 移除 incoming、恢复期望位并在后台重启引擎，旧版本继续运行，可重试 |
| helper 超时或重启失败 | 只写 `install.log`；磁盘上已是新包，下次启动自然生效 |
| 下载中退出 App | 下载中止，暂存在下次启动清理 |
| 校验/安装中关窗 | 无效 |
| 连续点击 | 状态机拒绝，不并发 |

## 13. 测试

### 13.1 单测（全部做突变验证）

- `manifest`：v2 解析、旧格式兼容、顶层不一致、降序与条数、同主机、sha256 格式、size 上限、`min_macos`、说明语言回退、未知 tag。
- `state`：完整迁移表，含取消、重试、无进度超时、关窗语义、跳过版本。
- `install`：资格矩阵（translocation、`/Volumes`、只读、不可写、ad-hoc、无 `RENAME_SWAP`、空间不足）；helper 脚本内容与 argv；暂存路径与 incoming 命名。
- 文案：中英全状态覆盖（沿用现有 `update.rs` 测试风格）。
- `settings`：`skipped_version` 缺省、往返、损坏回落。

### 13.2 实机 PoC（计划中排在实现之前）

1. 换包重启：两版 Developer ID 签名包，完整走一遍；验证新版本运行、登录项保留、辅助功能授权保留、daemon 换新版、索引直接加载。
2. 公证 ZIP 经 `ditto` 解包后 `codesign --verify --strict` 与 `stapler validate` 通过；确认签名校验 API（或 `codesign` 回退路径）可用。
   - 结论（2026-12-15）：2.8.3 正式 ZIP 经 `ditto -x -k` 解包后顶层仅 `macEverything.app`；`codesign --verify --strict` 通过（`com.gwork.maceverything`，Team `T6DVWYR4MC`）；旧包 `stapler validate` 报「does not have a ticket stapled to it」——旧 `release.sh` 在 staple 之前打 ZIP，新流程已改为 staple 后重打 ZIP。解包无 quarantine，不影响运行。Security framework 严格校验与篡改检测见 `platform::mac_update::verify_tests`（含忽略测试）。
3. 下载任务进度与取消，含断网与慢网。
4. 回退场景：非管理员账户、从 DMG 运行、ad-hoc 构建。
5. 中断恢复：交换后强杀 helper、退出前强杀 App，确认旧版本可用、下次启动自愈。

> 1、3、4、5 与 §13.3 的实机冒烟需在装好的 Developer ID 签名包与 `/Applications` 上执行，尚未实机跑完。

### 13.3 验收标准

- 悬浮条提示条、完整窗口提示条、托盘、设置页四处状态一致，点击都打开同一窗口。
- 下载与安装全程不阻塞 UI；不下载时隐藏态零帧不变。
- 签名不符的包在任何路径下都无法安装。
- 任何失败路径结束后，机器上都留着一个能启动的 macEverything。
- 三门禁（`fmt --check`、`clippy -D warnings`、`cargo test --workspace`）全绿。

## 14. 发布流程与站点

### 14.1 应用仓 `scripts/release.sh`

- staple 之后用 stapled 的 App 重打 ZIP（现在 ZIP 生成在 staple 之前），输出 `.zip.sha256`，打印 size、sha256 与下载地址。
- DMG 或 ZIP 任一超过 25 MiB 直接失败（Cloudflare Pages 单文件上限）。
- 发版说明增加：把 ZIP 与 `.sha256` 复制到站点仓 `downloads/`，在 `version.json` 的 `releases` 加条目；提高 `LSMinimumSystemVersion` 时同步填 `min_macos`。

### 14.2 站点仓

- `version.json`：v2 格式，保留最近 5 个版本。
- `functions/downloads/[[path]].js`：App 内下载（UA `macEverything/<版本>`，不含 `Macintosh`）新增计数键 `upd:<文件名>`、`upd:total:<日>`、`upd:cc:<两字码>:<日>`；`dl:` 口径不变，保持可比。
- `scripts/check_seo.py`：校验 v2 清单——降序、≤ 5 条、顶层版本与 Cargo 版本一致、最新条目 ZIP 存在且 size 与 sha256 相符、中英文说明非空且条目数与更新日志页该版本一致。
- `PRIVACY.md`；`docs/update-check-design.md` 补修订说明（2.4 的非目标被本设计取代）。

### 14.3 下载托管现状与迁移路径

- 现状：DMG 18.2 MiB、ZIP 17.5 MiB，距 Pages 单文件上限 25 MiB 余量分别为 6.8 / 7.5 MiB；上限不随付费计划放宽（2026-01-23 changelog 只放宽文件数量）。
- 迁移路径（写进 `docs/development.md`）：开通 R2，站点 `wrangler.toml` 加 `[[r2_buckets]]`，`functions/downloads/[[path]].js` 改为从 R2 流式读取（补 HEAD、Range/206、404）。下载 URL 不变，App 与清单零改动。

## 15. 文档同步

- 应用仓：`usage.md`（更新章节、跳过、隐私说明）、`PRIVACY.md`、`SECURITY.md`、「唯一的联网行为」改为「检查新版本与下载安装包」、`README`（中英）、`development.md`（发版步骤、25 MiB 检查、R2 迁移路径、开发覆盖变量）、`architecture.md`（update 模块与更新流程）、`CLAUDE.md`（发版流程）。
- 站点仓：`README.md` 发版说明补 `version.json` v2 与 ZIP。

## 16. 风险

| 风险 | 缓解 |
|---|---|
| Pages 25 MiB 上限逼近 | `release.sh` 超限即失败；迁移路径已定，URL 不变 |
| 国内访问 Cloudflare 不稳定 | 与现在手动下载同一链路；失败可重试、可回退官网下载页；不接入镜像 |
| 旧版本用户收不到更新 | 已知限制：2.9.0 发布时做一次公告提醒手动升级 |
| 换包期间不可用 3–5 秒 | 用户显式点击后执行；daemon 已落盘，重启后索引直接加载 |
| 原子交换依赖 `RENAME_SWAP` | 资格判定检查文件系统能力，不满足退回「前往下载」 |
| 清单与更新日志不一致 | `check_seo.py` 门禁；App 侧顶层版本不一致按失败处理 |
| helper 脚本的路径参数处理出错 | 脚本内容为常量，路径只经位置参数传入，单测钉住 argv |
| 下载大文件占内存 | 下载任务直接落文件，不进内存 |

## 17. 实施顺序

1. 设计/计划文档（本文件 + plan）。
2. PoC-1～5（§13.2），结论回填本文件。
3. 清单 v2 解析与判定、站点改动、`release.sh`。
4. 纯逻辑模块（`manifest` / `state` / `install`）与单测、突变验证。
5. 平台层（下载、SHA-256、签名校验、helper 派生）。
6. UI（提示条、更新窗口、托盘、设置页、i18n）。
7. 文档同步。
8. 三门禁 + 实机冒烟；用相邻两个版本走一遍真实升级（旧版装 2.9.0，发布 2.9.1 后验证应用内更新）。
