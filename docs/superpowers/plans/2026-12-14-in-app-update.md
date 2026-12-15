# 应用内更新（in-app-update）Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 发现新版本后在悬浮条下沿与完整窗口标题栏提示，点击打开更新窗口（更新说明、安装按钮、下载进度），下载校验后原子换包并重启。

**Architecture:** 自研更新器，只用系统 API。`update/` 目录承载纯逻辑（清单 v2、状态机、安装资格与 helper 计划、工作线程编排）；`platform/mac_update.rs` 集中全部 unsafe（NSURLSession 下载、CommonCrypto SHA-256、Security framework 签名校验、`renameatx_np(RENAME_SWAP)` 原子交换、`/bin/sh` helper 派生）；UI 在 `ui/update_window.rs` 新增 deferred 视口，`ui/update_bar.rs` 提供悬浮条提示条与标题栏胶囊两个绘制件，配色在 `ui/update_tokens.rs`。站点仓同步 `version.json` v2、下载计数与一致性校验。

**Tech Stack:** Rust（objc2 0.6 / objc2-foundation 0.3 / objc2-security 0.3 / objc2-core-foundation 0.3 / libc / serde_json / eframe 0.37）、`/usr/bin/ditto`、`/bin/sh`、Python 3（站点校验脚本）。

**规格：** `docs/superpowers/specs/2026-12-14-in-app-update-design.md`（下称「设计」）。**原型：** `~/Downloads/prototypes/in-app-update/index.html`。

**执行前提：**

- 主工作区可能被其他会话占用；实现前按 superpowers:using-git-worktrees 建 worktree 并切到分支 `feat/in-app-update`（分支已存在，含设计文档 4 个提交）。
- 每个任务完成后至少跑该任务的测试；收尾跑三门禁：`cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`。
- 提交署名统一：`git -c user.name=modouai -c user.email="$(git config user.email)" commit -m "..."`。
- 新增测试要做突变验证（临时改坏实现确认变红，再还原）。
- 涉及站点仓（`/Users/zhaoyh/project/macEverything-site`）的任务在站点仓单独提交。

---

## 文件结构

**应用仓 `crates/app/src/`**

| 路径 | 动作 | 职责 |
|---|---|---|
| `update.rs` → `update/mod.rs` | 重命名 + 修改 | 常量、网址、文案、`fetch_and_evaluate`、模块重导出 |
| `update/manifest.rs` | 新建 | `Version`、清单 v2 解析与判定（纯逻辑） |
| `update/state.rs` | 新建 | `UpdatePhase` / `UpdateEvent` / `UpdateState` 状态机（纯逻辑） |
| `update/install.rs` | 新建 | 安装资格、路径/命名、helper 脚本与 argv（纯逻辑，文件系统经 trait 注入） |
| `update/worker.rs` | 新建 | 下载 → 校验 → 暂存 → 停 daemon → helper → 交换 的工作线程 |
| `platform/mac_update.rs` | 新建 | 下载、SHA-256、解包、签名校验、bundle 路径、系统版本、helper 派生、原子交换 |
| `platform/mod.rs` | 修改 | facade 与 `DownloadError` / `VerifyError`；`update_window_titles()` |
| `platform/mac.rs` | 修改 | `show_update_window` / `update_window_visible`（抽出按标题找窗的公共函数） |
| `settings.rs` | 修改 | `SettingsFile.skipped_version` |
| `ui/update_tokens.rs` | 新建 | 提示条与更新窗口配色（深浅两套 + 对账测试） |
| `ui/update_bar.rs` | 新建 | 悬浮条下沿提示条（高 36）绘制件 + 更新图标 |
| `ui/palette.rs` | 修改 | 下沿提示条、`Action::UpdateOpen` / `Action::UpdateSkip` |
| `ui/results.rs` | 修改 | 标题栏齿轮左侧紧凑胶囊、更新/跳过请求位 |
| `ui/update_window.rs` | 新建 | 更新窗口视口（四态 + 阻塞态）与动作落地 |
| `ui/mod.rs` | 修改 | `App::new` 接线、`open_update_window`、下载/资格/跳过、`logic` 退出请求、视口注册、托盘/设置动作 |
| `ui/settings.rs` / `ui/settings_view.rs` | 修改 | 关于页版本行按钮开更新窗口；移除「前往下载」旧路径 |
| `tray.rs` | 修改 | 托盘更新项文案/可点击性（随 `update::tray_text/tray_enabled` 自动生效，补测试） |
| `i18n/catalog.rs` / `i18n/format.rs` | 修改 | 新增文案与格式化函数 |
| `Cargo.toml`（app） | 修改 | 直接依赖 `objc2-security`、`objc2-core-foundation` |
| `main.rs` | 修改 | 启动清理更新缓存与遗留 incoming |

**应用仓其它**

| 路径 | 动作 | 职责 |
|---|---|---|
| `scripts/release.sh` | 修改 | staple 后重打 ZIP、`.zip.sha256`、25 MiB 检查、打印清单所需信息 |
| `docs/usage.md`、`PRIVACY.md`、`SECURITY.md`、`README.md`、`README.zh-CN.md`、`docs/development.md`、`docs/architecture.md`、`CLAUDE.md` | 修改 | 行为、隐私、发布流程文档 |

**站点仓 `macEverything-site/`**

| 路径 | 动作 |
|---|---|
| `version.json` | v2 格式（保留顶层 `version`） |
| `functions/downloads/[[path]].js` | App 内下载计数 `upd:*` |
| `scripts/check_seo.py` | v2 清单校验 |
| `README.md`、`PRIVACY.md`、`docs/update-check-design.md` | 文档同步 |

---

### Task 1: PoC-1 换包重启与权限保持（实机）

**Files:**
- 不改仓库代码；结论回填 `docs/superpowers/specs/2026-12-14-in-app-update-design.md` §13.2

> 在实现 worktree 内执行（`bundle.sh` 产物写入本 worktree 的 `release/`）；只读引用主仓库已有的正式产物时用主仓库绝对路径 `/Users/zhaoyh/project/macEverything/release/...`。测试会替换 `/Applications/macEverything.app`：先用 `ditto` 备份到 `/tmp/mce-backup.app`，结束（Step 5 之后）恢复。

- [ ] **Step 1: 准备两个 Developer ID 签名包（旧 2.8.3 / 新 2.9.0）**

```bash
cd <worktree 根目录>
SIGN="$(security find-identity -v -p codesigning | sed -n 's/.*"\(Developer ID Application: [^"]*\)".*/\1/p' | head -1)"
echo "签名身份: $SIGN"; test -n "$SIGN"

# 旧包：当前版本（2.8.3）
MACEEVERYTHING_SIGN_IDENTITY="$SIGN" bash scripts/bundle.sh
rm -rf /tmp/mce-poc-old.app && ditto release/macEverything.app /tmp/mce-poc-old.app

# 新包：临时升到 2.9.0，打完立刻还原 Cargo.toml
sed -i '' 's/^version = "2.8.3"/version = "2.9.0"/' Cargo.toml
MACEEVERYTHING_SIGN_IDENTITY="$SIGN" bash scripts/bundle.sh
rm -rf /tmp/mce-poc-new.app && ditto release/macEverything.app /tmp/mce-poc-new.app
git checkout -- Cargo.toml
```

期望：`codesign -dv --verbose=2 /tmp/mce-poc-new.app 2>&1 | grep TeamIdentifier` 有值；`plutil -p /tmp/mce-poc-new.app/Contents/Info.plist | grep ShortVersion` 为 2.9.0，旧包为 2.8.3；`git status --short` 仅剩本任务之后要提交的文档改动（Cargo.toml 已还原）。

- [ ] **Step 2: 备份现有安装、安装旧包并准备权限**

```bash
if [ -d /Applications/macEverything.app ] && [ ! -d /tmp/mce-backup.app ]; then
  ditto /Applications/macEverything.app /tmp/mce-backup.app
fi
# 先停掉可能正在运行的旧 App 与引擎
pkill -f '/Applications/macEverything.app/Contents/MacOS/macEverything-app' || true
/Applications/macEverything.app/Contents/MacOS/macEverything stop || true
rm -rf /Applications/macEverything.app
ditto /tmp/mce-poc-old.app /Applications/macEverything.app
open -g /Applications/macEverything.app
sleep 2
APP_PID=$(pgrep -f '/Applications/macEverything.app/Contents/MacOS/macEverything-app' | head -1); echo "APP_PID=$APP_PID"
```

记录基准状态（供 Step 4 对比）：在「系统设置 → 隐私与安全性 → 辅助功能」确认 macEverything 已勾选；无法自动勾选时停下来向控制者报告 NEEDS_CONTEXT（不要跳过或伪造）。登录项状态可先读取（`sfltool dumpbtm 2>/dev/null | grep -A3 -i maceverything`，无权限则记录为手工核对）。

- [ ] **Step 3: 用 Python 模拟 helper 与原子交换**

把以下脚本存为 `/tmp/mce-poc-swap.py`（不在仓库内）：

```python
#!/usr/bin/env python3
"""PoC-1: 等 App 退出 → renameatx_np(RENAME_SWAP) 交换 → open -g 新包。"""
import ctypes, os, subprocess, sys, time

pid = int(sys.argv[1])
incoming = sys.argv[2]   # /Applications/.macEverything-incoming-poc.app（新包）
target = sys.argv[3]     # /Applications/macEverything.app
libc = ctypes.CDLL("/usr/lib/libSystem.B.dylib", use_errno=True)
libc.renameatx_np.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_int, ctypes.c_char_p, ctypes.c_uint]
libc.renameatx_np.restype = ctypes.c_int
AT_FDCWD, RENAME_SWAP = -2, 0x00000002

for _ in range(600):
    try:
        os.kill(pid, 0)
        time.sleep(0.1)
    except ProcessLookupError:
        break
else:
    sys.exit("timeout: app still running")

rc = libc.renameatx_np(AT_FDCWD, incoming.encode(), AT_FDCWD, target.encode(), RENAME_SWAP)
print("renameatx_np rc =", rc, "errno =", ctypes.get_errno())
if rc == 0:
    subprocess.run(["rm", "-rf", incoming], check=False)
    subprocess.run(["open", "-g", target], check=False)
```

执行：

```bash
# 1) 停引擎（等价于更新安装步骤；用旧包的 CLI）
/Applications/macEverything.app/Contents/MacOS/macEverything stop || true
# 2) 新包暂存到安装目录的隐藏名
rm -rf /Applications/.macEverything-incoming-poc.app
ditto /tmp/mce-poc-new.app /Applications/.macEverything-incoming-poc.app
# 3) 旧 App pid 后派生 helper
APP_PID=$(pgrep -f '/Applications/macEverything.app/Contents/MacOS/macEverything-app' | head -1)
nohup python3 /tmp/mce-poc-swap.py "$APP_PID" /Applications/.macEverything-incoming-poc.app /Applications/macEverything.app > /tmp/mce-poc-swap.log 2>&1 &
# 4) 让旧 App 退出（优先 AppleScript 干净退出，失败再 TERM）
osascript -e 'tell application "System Events" to quit application "macEverything"' 2>/dev/null \
  || kill -TERM "$APP_PID"
sleep 4
cat /tmp/mce-poc-swap.log
plutil -p /Applications/macEverything.app/Contents/Info.plist | grep ShortVersion
pgrep -fl '/Applications/macEverything.app/Contents/MacOS/macEverything-app'
```

期望：日志 `renameatx_np rc = 0`；`ShortVersion` 为 2.9.0；App 自动重新启动（新 pid）；引擎由新 App 拉起（`/Applications/macEverything.app/Contents/MacOS/macEverything status` 正常，索引直接加载）。

- [ ] **Step 4: 记录验证结果**

逐项确认并记下通过/失败：

1. 新版本 App 已运行（`plutil` 为 2.9.0），`/Applications` 下无 `.macEverything-incoming-*` 残留。
2. 登录项仍注册（`sfltool dumpbtm` 可读则核对；否则记录「待人工确认」）。
3. 辅助功能授权仍在：无需重新在系统设置勾选，App 内「实验 → 保存面板助手」不显示「需授权」（或有方式核对 TCC 状态则直接核对；否则记录「待人工确认」）。
4. daemon 是新包的：`ps -o command -p $(pgrep -f 'macEverything start' | head -1)` 指向 `/Applications/macEverything.app/Contents/MacOS/macEverything`。
5. 若任一项失败：改用 `codesign --verify --strict` 等排查，并在设计 §9 写明替代方案（例如改由 helper 做两次 rename + 回滚），报告中说明。

- [ ] **Step 5: 恢复原安装、回填设计并提交**

```bash
/Applications/macEverything.app/Contents/MacOS/macEverything stop || true
pkill -f '/Applications/macEverything.app/Contents/MacOS/macEverything-app' || true
if [ -d /tmp/mce-backup.app ]; then
  rm -rf /Applications/macEverything.app
  ditto /tmp/mce-backup.app /Applications/macEverything.app
  open -g /Applications/macEverything.app
fi
```

在设计 §13.2 的第 1 条后追加一行 `- 结论（日期）：…`（记录实测结果、任何偏差与待人工确认项），然后：

```bash
git add docs/superpowers/specs/2026-12-14-in-app-update-design.md
git -c user.name=modouai -c user.email="$(git config user.email)" commit -m "docs: PoC-1 换包重启实测结论"
```

---

### Task 2: PoC-2 公证 ZIP 解包与签名校验（实机）

**Files:**
- 不改仓库代码；结论回填设计 §13.2

- [ ] **Step 1: 解包现有公证 ZIP 并校验证书与 staple**

```bash
W=$(mktemp -d /tmp/mce-poc-zip.XXXXXX)
# release/ 不入库：在实现 worktree 中读取主仓库已有的正式产物（只读）
ZIP=/Users/zhaoyh/project/macEverything/release/macEverything-2.8.3.zip
[ -f release/macEverything-2.8.3.zip ] && ZIP=release/macEverything-2.8.3.zip
ditto -x -k "$ZIP" "$W"
ls -la "$W"
codesign --verify --strict --verbose=2 "$W/macEverything.app"
codesign -dv --verbose=4 "$W/macEverything.app" 2>&1 | grep -E 'Identifier|TeamIdentifier|Authority'
xcrun stapler validate "$W/macEverything.app"
plutil -p "$W/macEverything.app/Contents/Info.plist" | grep -E 'ShortVersion|Identifier'
```

期望：`codesign --verify --strict` 通过；`TeamIdentifier=T6DVWYR4MC`；`stapler validate` 输出 `The validate action worked!`。

- [ ] **Step 2: 确认 `ditto -x -k` 的顶层结构**

```bash
ls -A "$W"
```

期望：只有一个条目 `macEverything.app`（Task 10 的解包校验依赖这一点）。

- [ ] **Step 3: 记录结果并提交**

在设计 §13.2 第 2 条后追加结论行（若 `stapler validate` 失败，记录原因并据此修改 Task 17 的 release.sh 顺序）。提交信息 `docs: PoC-2 ZIP 解包与签名校验实测结论`。

---

### Task 3: update 模块化 + 清单 v2（`update/manifest.rs`）

**Files:**
- Create: `crates/app/src/update/manifest.rs`
- Rename: `crates/app/src/update.rs` → `crates/app/src/update/mod.rs`
- Modify: `crates/app/src/update/mod.rs`（删除迁出的代码、新增子模块与重导出、`fetch_and_evaluate` 适配）

- [ ] **Step 1: 建目录并移动文件**

```bash
mkdir -p crates/app/src/update
git mv crates/app/src/update.rs crates/app/src/update/mod.rs
```

- [ ] **Step 2: 写 `update/manifest.rs`（含测试）**

```rust
//! 版本清单 v2：解析、校验与判定（纯逻辑）。
//!
//! v2 在旧 `{"version":"x.y.z"}` 基础上新增 `releases` 数组（新→旧，最多 5 条）。
//! 只有 `version` 没有 `releases` 的旧清单调用方得到 `release: None`，退回
//! 「前往下载」流程。

/// 归一化版本号：`major.minor.patch`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    major: u64,
    minor: u64,
    patch: u64,
}

impl Version {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let raw = raw.strip_prefix('v').unwrap_or(raw);
        let mut parts = raw.split('.');
        let major = parse_version_part(parts.next(), "major")?;
        let minor = parse_version_part(parts.next(), "minor")?;
        let patch = parse_version_part(parts.next(), "patch")?;
        if parts.next().is_some() {
            return Err(format!("版本号段数过多: {raw:?}"));
        }
        Ok(Self {
            major,
            minor,
            patch,
        })
    }

    pub fn display(&self) -> String {
        format!("{}.{}.{}", self.major, self.minor, self.patch)
    }
}

fn parse_version_part(part: Option<&str>, name: &str) -> Result<u64, String> {
    let part = part.ok_or_else(|| format!("版本号缺少 {name}"))?;
    if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("版本号 {name} 非法: {part:?}"));
    }
    part.parse::<u64>()
        .map_err(|_| format!("版本号 {name} 溢出: {part:?}"))
}

/// 清单最多保留的版本条数。
pub const MAX_RELEASES: usize = 5;
/// 安装包大小上限（100 MiB）。
pub const MAX_PACKAGE_BYTES: u64 = 100 * 1024 * 1024;

/// 更新说明条目类型。未知标签归 `Other`（按无标签纯文本显示）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteTag {
    New,
    Improve,
    Fix,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteItem {
    pub tag: NoteTag,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Notes {
    pub zh: Vec<NoteItem>,
    pub en: Vec<NoteItem>,
}

impl Notes {
    /// 按界面语言取条目；该语言为空时回退另一种语言。
    pub fn for_lang(&self, en: bool) -> &[NoteItem] {
        let (first, second) = if en {
            (&self.en, &self.zh)
        } else {
            (&self.zh, &self.en)
        };
        if first.is_empty() {
            second
        } else {
            first
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub date: String,
    pub size: u64,
    pub sha256: String,
    pub url: String,
    pub min_macos: Option<String>,
    pub notes: Notes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvailableRelease {
    /// 目标版本（`releases[0]`）。
    pub target: Release,
    /// 所有比当前新的版本（新→旧），含 target；更新窗口按此分组展示。
    pub newer: Vec<Release>,
}

/// 一次清单判定的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckOutcome {
    UpToDate,
    /// `release = None`：旧清单只有版本号（不提供应用内安装）。
    Available {
        version: String,
        release: Option<AvailableRelease>,
    },
    Failed(String),
}

#[derive(serde::Deserialize)]
struct RawManifest {
    version: String,
    #[serde(default)]
    releases: Option<Vec<RawRelease>>,
}

#[derive(serde::Deserialize)]
struct RawRelease {
    version: String,
    #[serde(default)]
    date: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    sha256: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    min_macos: Option<String>,
    #[serde(default)]
    notes: Option<RawNotes>,
}

#[derive(serde::Deserialize)]
struct RawNotes {
    #[serde(default)]
    zh: Vec<RawNoteItem>,
    #[serde(default)]
    en: Vec<RawNoteItem>,
}

#[derive(serde::Deserialize)]
struct RawNoteItem {
    #[serde(default)]
    tag: String,
    #[serde(default)]
    text: String,
}

fn parse_notes(raw: Option<RawNotes>) -> Notes {
    let convert = |items: Vec<RawNoteItem>| {
        items
            .into_iter()
            .filter(|it| !it.text.trim().is_empty())
            .map(|it| NoteItem {
                tag: match it.tag.as_str() {
                    "new" => NoteTag::New,
                    "improve" => NoteTag::Improve,
                    "fix" => NoteTag::Fix,
                    _ => NoteTag::Other,
                },
                text: it.text,
            })
            .collect()
    };
    match raw {
        Some(n) => Notes {
            zh: convert(n.zh),
            en: convert(n.en),
        },
        None => Notes::default(),
    }
}

fn url_host(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let host = rest.split('/').next()?.split(':').next()?;
    if host.is_empty() {
        None
    } else {
        Some(host.to_ascii_lowercase())
    }
}

fn valid_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// 判定清单与当前版本。
///
/// - `expected_host`：清单地址的主机，下载 URL 必须同主机且为 HTTPS；
/// - `os_version`：运行中系统版本，目标版本 `min_macos` 高于它时不提示。
pub fn evaluate(bytes: &[u8], current: &str, os_version: &str, expected_host: &str) -> CheckOutcome {
    let current_v = match Version::parse(current) {
        Ok(v) => v,
        Err(err) => return CheckOutcome::Failed(format!("当前版本非法: {err}")),
    };
    let os_v = Version::parse(os_version).unwrap_or(Version {
        major: 0,
        minor: 0,
        patch: 0,
    });
    let raw: RawManifest = match serde_json::from_slice(bytes) {
        Ok(m) => m,
        Err(err) => return CheckOutcome::Failed(format!("版本清单解析失败: {err}")),
    };
    let latest = match Version::parse(&raw.version) {
        Ok(v) => v,
        Err(err) => return CheckOutcome::Failed(format!("清单版本非法: {err}")),
    };
    let Some(raw_releases) = raw.releases else {
        return if latest > current_v {
            CheckOutcome::Available {
                version: latest.display(),
                release: None,
            }
        } else {
            CheckOutcome::UpToDate
        };
    };
    if raw_releases.is_empty() || raw_releases.len() > MAX_RELEASES {
        return CheckOutcome::Failed(format!("releases 条数非法: {}", raw_releases.len()));
    }
    let mut releases = Vec::with_capacity(raw_releases.len());
    let mut prev: Option<Version> = None;
    for r in raw_releases {
        let v = match Version::parse(&r.version) {
            Ok(v) => v,
            Err(err) => return CheckOutcome::Failed(format!("release 版本非法: {err}")),
        };
        if let Some(p) = prev {
            if v >= p {
                return CheckOutcome::Failed("releases 必须按版本严格降序".to_owned());
            }
        }
        prev = Some(v);
        if !valid_sha256(&r.sha256) {
            return CheckOutcome::Failed(format!("release {} sha256 非法", r.version));
        }
        if r.size == 0 || r.size > MAX_PACKAGE_BYTES {
            return CheckOutcome::Failed(format!("release {} size 非法: {}", r.version, r.size));
        }
        match url_host(&r.url) {
            Some(h) if h == expected_host.to_ascii_lowercase() => {}
            _ => return CheckOutcome::Failed(format!("release {} url 非法: {}", r.version, r.url)),
        }
        if let Some(min) = &r.min_macos {
            if Version::parse(min).is_err() {
                return CheckOutcome::Failed(format!("release {} min_macos 非法: {min}", r.version));
            }
        }
        releases.push(Release {
            version: v.display(),
            date: r.date,
            size: r.size,
            sha256: r.sha256.to_ascii_lowercase(),
            url: r.url,
            min_macos: r.min_macos,
            notes: parse_notes(r.notes),
        });
    }
    if releases[0].version != latest.display() {
        return CheckOutcome::Failed("顶层 version 与 releases[0] 不一致".to_owned());
    }
    if latest <= current_v {
        return CheckOutcome::UpToDate;
    }
    let target = releases[0].clone();
    if let Some(min) = &target.min_macos {
        if let Ok(min_v) = Version::parse(min) {
            if min_v > os_v {
                return CheckOutcome::UpToDate;
            }
        }
    }
    let newer: Vec<Release> = releases
        .into_iter()
        .filter(|r| Version::parse(&r.version).map(|v| v > current_v).unwrap_or(false))
        .collect();
    CheckOutcome::Available {
        version: target.version.clone(),
        release: Some(AvailableRelease { target, newer }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: &str = "maceverything.modouai.dev";

    fn sha() -> String {
        "a".repeat(64)
    }

    fn release_json(version: &str, extra: &str) -> String {
        format!(
            r#"{{"version":"{version}","date":"2026-12-20","size":1000,"sha256":"{}","url":"https://{HOST}/downloads/macEverything-{version}.zip","notes":{{"zh":[{{"tag":"new","text":"新功能"}}],"en":[{{"tag":"fix","text":"Fix"}}]}}{extra}}}"#,
            sha()
        )
    }

    fn manifest(releases: &[String]) -> Vec<u8> {
        format!(r#"{{"version":"{}","releases":[{}]}}"#, "2.9.0", releases.join(","))
            .into_bytes()
    }

    fn available(bytes: &[u8]) -> AvailableRelease {
        match evaluate(bytes, "2.8.3", "14.0.0", HOST) {
            CheckOutcome::Available { release: Some(r), .. } => r,
            other => panic!("期望 Available，得到 {other:?}"),
        }
    }

    #[test]
    fn parses_and_orders_versions() {
        assert_eq!(Version::parse("2.4.0").unwrap().display(), "2.4.0");
        assert_eq!(Version::parse("v2.4.0").unwrap().display(), "2.4.0");
        assert_eq!(Version::parse("02.004.0").unwrap().display(), "2.4.0");
        assert!(Version::parse("2.3.0").unwrap() < Version::parse("2.4.0").unwrap());
        assert!(Version::parse("9.9.9").unwrap() < Version::parse("10.0.0").unwrap());
        assert!(Version::parse("18446744073709551615.0.0").is_ok());
        for bad in ["", "2.4", "2.4.0.1", "2.4.x", "2.4.0-beta.1", "v", "1..2"] {
            assert!(Version::parse(bad).is_err(), "{bad:?} 应被拒绝");
        }
    }

    #[test]
    fn legacy_manifest_without_releases_still_works() {
        let out = evaluate(br#"{"version":"2.9.0"}"#, "2.8.3", "14.0.0", HOST);
        assert_eq!(
            out,
            CheckOutcome::Available {
                version: "2.9.0".into(),
                release: None
            }
        );
        assert_eq!(
            evaluate(br#"{"version":"2.8.3"}"#, "2.8.3", "14.0.0", HOST),
            CheckOutcome::UpToDate
        );
    }

    #[test]
    fn v2_newer_versions_are_collected_for_notes() {
        let bytes = manifest(&[release_json("2.9.0", ""), release_json("2.8.4", "")]);
        let r = available(&bytes);
        assert_eq!(r.target.version, "2.9.0");
        assert_eq!(r.newer.len(), 2);
        assert_eq!(r.newer[1].version, "2.8.4");
        assert_eq!(r.target.notes.zh[0].tag, NoteTag::New);
        assert_eq!(r.target.notes.en[0].text, "Fix");
    }

    #[test]
    fn v2_up_to_date_when_not_newer_and_ignores_older_entries() {
        let bytes = manifest(&[release_json("2.8.3", ""), release_json("2.8.2", "")]);
        assert_eq!(evaluate(&bytes, "2.8.3", "14.0.0", HOST), CheckOutcome::UpToDate);
        let bytes = manifest(&[release_json("2.9.1", ""), release_json("2.9.0", ""), release_json("2.8.2", "")]);
        let r = available(&bytes);
        assert_eq!(r.newer.len(), 2, "等于或低于当前版本的条目不计入说明");
    }

    #[test]
    fn v2_rejects_mismatched_top_version_and_bad_order() {
        let bytes = b"{\"version\":\"2.9.1\",\"releases\":[{\"version\":\"2.9.0\",\"size\":1,\"sha256\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"url\":\"https://maceverything.modouai.dev/downloads/a.zip\"}]}";
        assert!(matches!(evaluate(bytes, "2.8.3", "14.0.0", HOST), CheckOutcome::Failed(_)));
        let bytes = manifest(&[release_json("2.8.4", ""), release_json("2.9.0", "")]);
        assert!(matches!(evaluate(&bytes, "2.8.3", "14.0.0", HOST), CheckOutcome::Failed(_)));
        let bytes = manifest(&[release_json("2.9.0", ""), release_json("2.9.0", "")]);
        assert!(matches!(evaluate(&bytes, "2.8.3", "14.0.0", HOST), CheckOutcome::Failed(_)));
    }

    #[test]
    fn v2_validates_url_host_sha_size_and_count() {
        // 异主机 / http
        let bad = release_json("2.9.0", "").replace("https://maceverything.modouai.dev", "https://evil.example");
        assert!(matches!(evaluate(&manifest(&[bad]), "2.8.3", "14.0.0", HOST), CheckOutcome::Failed(_)));
        let http = release_json("2.9.0", "").replace("https://", "http://");
        assert!(matches!(evaluate(&manifest(&[http]), "2.8.3", "14.0.0", HOST), CheckOutcome::Failed(_)));
        // sha256 非 64 位
        let bad_sha = release_json("2.9.0", "").replace(&sha(), "abc");
        assert!(matches!(evaluate(&manifest(&[bad_sha]), "2.8.3", "14.0.0", HOST), CheckOutcome::Failed(_)));
        // size 0 与超上限
        let zero = release_json("2.9.0", "").replace("\"size\":1000", "\"size\":0");
        assert!(matches!(evaluate(&manifest(&[zero]), "2.8.3", "14.0.0", HOST), CheckOutcome::Failed(_)));
        let huge = release_json("2.9.0", "").replace("\"size\":1000", &format!("\"size\":{}", MAX_PACKAGE_BYTES + 1));
        assert!(matches!(evaluate(&manifest(&[huge]), "2.8.3", "14.0.0", HOST), CheckOutcome::Failed(_)));
        // 6 条超上限
        let six: Vec<String> = ["2.9.5", "2.9.4", "2.9.3", "2.9.2", "2.9.1", "2.9.0"]
            .iter()
            .map(|v| release_json(v, ""))
            .collect();
        assert!(matches!(evaluate(&manifest(&six), "2.8.3", "14.0.0", HOST), CheckOutcome::Failed(_)));
    }

    #[test]
    fn min_macos_higher_than_running_os_suppresses_update() {
        let bytes = manifest(&[release_json("2.9.0", r#","min_macos":"15.0""#)]);
        assert_eq!(evaluate(&bytes, "2.8.3", "14.6.1", HOST), CheckOutcome::UpToDate);
        assert!(matches!(evaluate(&bytes, "2.8.3", "15.0.0", HOST), CheckOutcome::Available { .. }));
    }

    #[test]
    fn notes_fallback_and_unknown_tag() {
        let mut r = Release {
            version: "2.9.0".into(),
            date: String::new(),
            size: 1,
            sha256: sha(),
            url: "https://maceverything.modouai.dev/x.zip".into(),
            min_macos: None,
            notes: Notes::default(),
        };
        r.notes.zh = vec![NoteItem { tag: NoteTag::Other, text: "纯文本".into() }];
        assert_eq!(r.notes.for_lang(true), &r.notes.zh, "英文缺失回退中文");
        assert_eq!(r.notes.for_lang(false), &r.notes.zh);
        let item = RawNoteItem { tag: "weird".into(), text: "x".into() };
        let notes = parse_notes(Some(RawNotes { zh: vec![item], en: vec![] }));
        assert_eq!(notes.zh[0].tag, NoteTag::Other);
    }
}
```

- [ ] **Step 3: 改写 `update/mod.rs`：删除迁出内容，接入 `manifest`**

在 `update/mod.rs` 顶部：

```rust
//! 发现新版本：版本解析/比较、清单判定与检查状态机。
//!
//! 纯逻辑在 `manifest`（清单 v2）与 `state`（状态机）；网络与 UI 由上层注入
//! （`platform::fetch_url_bytes` / `ui::spawn_update_check`），可直接单测。

pub mod manifest;

pub use manifest::{
    evaluate, AvailableRelease, CheckOutcome, NoteItem, NoteTag, Notes, Release, Version,
};
```

删除 `update/mod.rs` 中的：`Version` 结构体与 impl、`parse_version_part`、`Manifest` 结构体、`evaluate` 函数、`CheckOutcome` 枚举、以及对应的旧测试（`parses_and_orders_versions`、`evaluate_compares_manifest_with_current` 已迁到 `manifest.rs`）。`UpdateState` 保留在本文件（Task 5 迁到 `state.rs`），其中 `tick_at` 的 `Available` 分支改成：

```rust
CheckOutcome::Available { version, .. } => UpdatePhase::Available { version },
```

`fetch_and_evaluate` 改为（新增 `host_of`）：

```rust
/// 执行一次真实检查（工作线程调用）：拉取清单并判定。
pub fn fetch_and_evaluate() -> CheckOutcome {
    let url = manifest_url();
    log::info!("检查更新: {url}");
    let expected_host = host_of(&url).unwrap_or_default();
    match crate::platform::fetch_url_bytes(&url, REQUEST_TIMEOUT, MAX_BODY) {
        Ok(bytes) => evaluate(
            &bytes,
            CURRENT_VERSION,
            &crate::platform::macos_version(),
            &expected_host,
        ),
        Err(err) => CheckOutcome::Failed(err),
    }
}

/// 取 URL 主机名（小写；非 https 或缺失 → None）。
fn host_of(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let host = rest.split('/').next()?.split(':').next()?;
    if host.is_empty() {
        None
    } else {
        Some(host.to_ascii_lowercase())
    }
}
```

注意：`crate::platform::macos_version()` 在 Task 8 才加入。为让本任务独立编译，本任务先写：

```rust
        Ok(bytes) => evaluate(&bytes, CURRENT_VERSION, "0.0.0", &expected_host),
```

Task 8 再替换为 `&crate::platform::macos_version()`。

新增常量（本文件，放在 `MAX_BODY` 后）：

```rust
/// 下载包字节上限（与清单校验一致）。
pub const MAX_PACKAGE_BYTES: u64 = manifest::MAX_PACKAGE_BYTES;
/// 下载无进度超时：连续这么久没有新字节即判超时。
pub const NO_PROGRESS_TIMEOUT: Duration = Duration::from_secs(60);
```

- [ ] **Step 4: 更新既有测试并补清单测试**

`update/mod.rs` 的 `update.rs` 旧测试保留的部分需要适配：`state_machine_accepts_one_result_and_rejects_concurrent_checks` 里 `tx.send(CheckOutcome::Available("2.4.0".into()))` 改成：

```rust
        tx.send(CheckOutcome::Available {
            version: "2.4.0".into(),
            release: None,
        })
        .unwrap();
```

`watchdog_fails_after_timeout_and_discards_queued_result` 里两处 `CheckOutcome::Available(...)` 用同一写法替换。其余（`auto_check_interval_is_daily`、`current_version_is_parseable`、`spawn_failure_and_timeout_allow_retry`、`disconnected_worker_fails_without_hanging`、`labels_cover_all_phases_in_both_languages`）保留。

- [ ] **Step 5: 跑测试**

```bash
cargo test -p macEverything-app update:: 2>&1 | tail -20
```

期望：全部通过（含 manifest 新测试）。

- [ ] **Step 6: 突变验证清单校验**

临时把 `manifest.rs` 里 `if releases[0].version != latest.display()` 那行删掉，跑 `cargo test -p macEverything-app manifest::tests::v2_rejects_mismatched_top_version_and_bad_order` 应失败；还原。

- [ ] **Step 7: 提交**

```bash
git add crates/app/src/update crates/app/src/update.rs
git -c user.name=modouai -c user.email="$(git config user.email)" commit -m "feat(update): 版本清单 v2 解析与判定"
```

---

### Task 4: 设置项 `skipped_version`

**Files:**
- Modify: `crates/app/src/settings.rs`

- [ ] **Step 1: 写失败测试**

在 `crates/app/src/settings.rs` 的 `#[cfg(test)] mod tests` 中（`check_updates_defaults_true_and_roundtrips` 之后）追加：

```rust
    #[test]
    fn skipped_version_defaults_none_and_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(SettingsFile::default().skipped_version, None);
        assert_eq!(load(dir.path()).skipped_version, None, "无文件 = 未跳过");
        let raw = "font_size = \"standard\"\n";
        let f = path(dir.path());
        std::fs::write(&f, raw).unwrap();
        assert_eq!(load(dir.path()).skipped_version, None, "缺字段必须为 None");

        let mut file = SettingsFile::default();
        file.skipped_version = Some("2.9.0".into());
        save(dir.path(), &file).unwrap();
        assert_eq!(load(dir.path()).skipped_version.as_deref(), Some("2.9.0"));

        std::fs::write(&f, "not toml = [").unwrap();
        assert_eq!(load(dir.path()).skipped_version, None, "损坏文件回落默认");
    }
```

（若现有测试里的默认值构造使用了结构体字面量，需同步补 `skipped_version: None`；用 `cargo test` 报错定位。）

- [ ] **Step 2: 跑测试确认失败**

```bash
cargo test -p macEverything-app settings::tests::skipped_version_defaults_none_and_roundtrips 2>&1 | tail -5
```

期望：编译失败（字段不存在）。

- [ ] **Step 3: 实现**

在 `SettingsFile` 的 `save_panel_assist` 之后追加字段：

```rust
    /// 用户跳过的版本（提示条对该版本不再出现；出更新版本重新提示）。
    #[serde(default)]
    pub skipped_version: Option<String>,
```

`impl Default for SettingsFile` 的字段列表加入 `skipped_version: None,`。

文件头注释（第 4 行附近）补一句：`skipped_version` 缺省为 `None`。

- [ ] **Step 4: 跑测试确认通过**

```bash
cargo test -p macEverything-app settings:: 2>&1 | tail -5
```

- [ ] **Step 5: 提交**

```bash
git add crates/app/src/settings.rs
git -c user.name=modouai -c user.email="$(git config user.email)" commit -m "feat(settings): 新增 skipped_version 设置项"
```

---

### Task 5: 状态机扩展 + 文案与托盘

**与设计的差异说明**：设计 §7 写的是 `DownloadFailed { version }`（原因放旁路字段）；这里把 `reason: ApplyError` 直接放进该阶段，省去旁路状态，托盘每帧比较仍然廉价（只在状态迁移时变化）。

**Files:**
- Create: `crates/app/src/update/state.rs`
- Modify: `crates/app/src/update/mod.rs`（迁出状态机；文案函数扩展）
- Modify: `crates/app/src/i18n/catalog.rs`、`crates/app/src/i18n/format.rs`
- Modify: `crates/app/src/ui/mod.rs`（`UpdateState::new` 传参）
- Modify: `crates/app/src/tray.rs`（测试断言）

- [ ] **Step 1: 写 `update/state.rs`（含测试）**

```rust
//! 更新检查 / 下载 / 安装的状态机（纯逻辑；时间经 `_at` 注入单测）。
//!
//! 状态迁移的全部判据都在本文件；网络、文件系统与进程操作由 `worker` 在
//! 工作线程执行，经 `mpsc` 回投 `UpdateEvent`。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::install::InstallBlock;
use super::manifest::{AvailableRelease, CheckOutcome};

/// 检查看门狗：超过此时间无结果按失败处理。
pub const WATCHDOG: Duration = Duration::from_secs(15);

/// 更新阶段（UI 唯一状态源）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdatePhase {
    Idle,
    Checking,
    UpToDate,
    Available { version: String },
    Downloading { received: u64, total: u64 },
    Verifying { version: String },
    Installing { version: String },
    DownloadFailed { version: String, reason: ApplyError },
    Failed,
}

/// 下载/校验/安装失败原因（文案由 `update::apply_error_text` 映射）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyError {
    Cancelled,
    Network,
    Timeout,
    SizeMismatch,
    HashMismatch,
    Extract,
    Signature,
    VersionMismatch,
    Stage,
    StopDaemon,
    Helper,
    Swap,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateEventKind {
    Progress { received: u64, total: u64 },
    Verifying,
    Installing,
    ExitRequested,
    Failed(ApplyError),
}

/// 工作线程 → 状态机的事件（带 job 代号，旧 job 的迟到事件被忽略）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateEvent {
    pub job: u64,
    pub kind: UpdateEventKind,
}

struct Job {
    id: u64,
    rx: Receiver<UpdateEvent>,
    cancel: Arc<AtomicBool>,
}

/// 关闭更新窗口的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseResult {
    /// 窗口隐藏。
    Hide,
    /// 下载被取消且窗口隐藏。
    Cancelled,
    /// 校验/安装中不可关闭（调用方发 CancelClose）。
    Refused,
}

/// 检查状态机：同一时刻至多一个在途检查或一个在途安装任务。
#[derive(Debug)]
pub struct UpdateState {
    phase: UpdatePhase,
    rx: Option<Receiver<CheckOutcome>>,
    started_at: Option<Instant>,
    release: Option<AvailableRelease>,
    skipped_version: Option<String>,
    window_open: bool,
    eligibility: Option<Result<(), InstallBlock>>,
    job: Option<Job>,
    next_job_id: u64,
    exit_requested: bool,
}

impl UpdateState {
    pub fn new(skipped_version: Option<String>) -> Self {
        Self {
            phase: UpdatePhase::Idle,
            rx: None,
            started_at: None,
            release: None,
            skipped_version,
            window_open: false,
            eligibility: None,
            job: None,
            next_job_id: 1,
            exit_requested: false,
        }
    }

    pub fn phase(&self) -> &UpdatePhase {
        &self.phase
    }

    pub fn release(&self) -> Option<&AvailableRelease> {
        self.release.as_ref()
    }

    pub fn window_open(&self) -> bool {
        self.window_open
    }

    pub fn skipped_version(&self) -> Option<&str> {
        self.skipped_version.as_deref()
    }

    pub fn eligibility(&self) -> Option<&Result<(), InstallBlock>> {
        self.eligibility.as_ref()
    }

    /// 提示条要显示的版本号：仅当 `Available` 且未被用户跳过。
    pub fn hint_version(&self) -> Option<&str> {
        match &self.phase {
            UpdatePhase::Available { version }
                if self.skipped_version.as_deref() != Some(version.as_str()) =>
            {
                Some(version)
            }
            _ => None,
        }
    }

    pub fn set_skipped_version(&mut self, version: Option<String>) {
        self.skipped_version = version;
    }

    pub fn set_eligibility(&mut self, result: Result<(), InstallBlock>) {
        self.eligibility = Some(result);
    }

    /// 当前版本已有安装包信息但还没做过资格判定。
    pub fn needs_eligibility(&self) -> bool {
        self.eligibility.is_none()
            && matches!(self.phase, UpdatePhase::Available { .. })
            && self.release.is_some()
    }

    pub fn begin(&mut self) -> Option<Sender<CheckOutcome>> {
        self.begin_at(Instant::now())
    }

    pub fn begin_at(&mut self, now: Instant) -> Option<Sender<CheckOutcome>> {
        if self.rx.is_some() || self.job.is_some() {
            return None;
        }
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.started_at = Some(now);
        self.phase = UpdatePhase::Checking;
        Some(tx)
    }

    pub fn tick(&mut self) -> bool {
        self.tick_at(Instant::now())
    }

    pub fn tick_at(&mut self, now: Instant) -> bool {
        let mut changed = false;
        // —— 检查结果 / 看门狗 ——
        if self.rx.is_some() {
            if self
                .started_at
                .is_some_and(|started| now.saturating_duration_since(started) >= WATCHDOG)
            {
                self.rx = None;
                self.started_at = None;
                self.phase = UpdatePhase::Failed;
                log::warn!("检查更新超时({} 秒无结果)", WATCHDOG.as_secs());
                changed = true;
            } else if let Some(rx) = self.rx.take() {
                match rx.try_recv() {
                    Ok(outcome) => {
                        self.started_at = None;
                        match outcome {
                            CheckOutcome::UpToDate => {
                                self.release = None;
                                self.eligibility = None;
                                self.phase = UpdatePhase::UpToDate;
                            }
                            CheckOutcome::Available { version, release } => {
                                let same = self.release.as_ref().map(|r| r.target.version.as_str())
                                    == Some(version.as_str());
                                if !same || release.is_none() {
                                    self.eligibility = None;
                                }
                                self.release = release;
                                self.phase = UpdatePhase::Available { version };
                            }
                            CheckOutcome::Failed(detail) => {
                                log::warn!("检查更新失败: {detail}");
                                self.phase = UpdatePhase::Failed;
                            }
                        }
                        changed = true;
                    }
                    Err(TryRecvError::Empty) => {
                        self.rx = Some(rx);
                    }
                    Err(TryRecvError::Disconnected) => {
                        self.started_at = None;
                        self.phase = UpdatePhase::Failed;
                        log::warn!("检查更新工作线程异常退出(无结果)");
                        changed = true;
                    }
                }
            }
        }
        // —— 下载 / 安装事件（只认当前 job）——
        if let Some(mut job) = self.job.take() {
            let mut done = false;
            loop {
                match job.rx.try_recv() {
                    Ok(ev) if ev.job == job.id => match ev.kind {
                        UpdateEventKind::Progress { received, total } => {
                            if let UpdatePhase::Downloading { .. } = self.phase {
                                let total = total.max(1);
                                let received = received.min(total);
                                let next = UpdatePhase::Downloading { received, total };
                                if next != self.phase {
                                    self.phase = next;
                                    changed = true;
                                }
                            }
                        }
                        UpdateEventKind::Verifying => {
                            if let Some(version) = self.current_version() {
                                let next = UpdatePhase::Verifying { version };
                                if next != self.phase {
                                    self.phase = next;
                                    changed = true;
                                }
                            }
                        }
                        UpdateEventKind::Installing => {
                            if let Some(version) = self.current_version() {
                                let next = UpdatePhase::Installing { version };
                                if next != self.phase {
                                    self.phase = next;
                                    changed = true;
                                }
                            }
                        }
                        UpdateEventKind::ExitRequested => {
                            if !self.exit_requested {
                                self.exit_requested = true;
                                changed = true;
                            }
                            done = true;
                        }
                        UpdateEventKind::Failed(err) => {
                            let busy = matches!(
                                self.phase,
                                UpdatePhase::Downloading { .. }
                                    | UpdatePhase::Verifying { .. }
                                    | UpdatePhase::Installing { .. }
                            );
                            if busy {
                                let version = self.current_version().unwrap_or_default();
                                let next = if err == ApplyError::Cancelled {
                                    UpdatePhase::Available { version }
                                } else {
                                    UpdatePhase::DownloadFailed { version, reason: err }
                                };
                                if next != self.phase {
                                    self.phase = next;
                                    changed = true;
                                }
                            }
                            done = true;
                        }
                    },
                    Ok(_) => {} // 旧 job 的迟到事件
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        done = true;
                    }
                }
            }
            if !done {
                self.job = Some(job);
            }
        }
        changed
    }

    fn current_version(&self) -> Option<String> {
        match &self.phase {
            UpdatePhase::Available { version }
            | UpdatePhase::Verifying { version }
            | UpdatePhase::Installing { version }
            | UpdatePhase::DownloadFailed { version, .. } => Some(version.clone()),
            _ => self.release.as_ref().map(|r| r.target.version.clone()),
        }
    }

    pub fn spawn_failed(&mut self, detail: String) {
        self.rx = None;
        self.started_at = None;
        self.phase = UpdatePhase::Failed;
        log::warn!("检查更新工作线程启动失败: {detail}");
    }

    // —— 更新窗口 ——

    pub fn open_window(&mut self) {
        self.window_open = true;
    }

    /// 隐藏窗口（「稍后提醒」/外部动作）。
    pub fn hide_window(&mut self) {
        self.window_open = false;
    }

    /// 关闭窗口：下载中 = 取消并隐藏；校验/安装中 = 拒绝；其余 = 隐藏。
    pub fn close_window(&mut self) -> CloseResult {
        match self.phase {
            UpdatePhase::Verifying { .. } | UpdatePhase::Installing { .. } => CloseResult::Refused,
            UpdatePhase::Downloading { .. } => {
                self.cancel_download();
                self.window_open = false;
                CloseResult::Cancelled
            }
            _ => {
                self.window_open = false;
                CloseResult::Hide
            }
        }
    }

    // —— 下载 / 安装 ——

    /// 开始下载并安装；只在 `Available`（带安装包）或 `DownloadFailed` 时可开始。
    pub fn begin_download(&mut self) -> Option<(u64, Sender<UpdateEvent>, Arc<AtomicBool>)> {
        let version = match &self.phase {
            UpdatePhase::Available { version } => version.clone(),
            UpdatePhase::DownloadFailed { version, .. } => version.clone(),
            _ => return None,
        };
        let target = self.release.as_ref()?.target.clone();
        if target.version != version {
            return None;
        }
        let id = self.next_job_id;
        self.next_job_id += 1;
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        self.job = Some(Job {
            id,
            rx,
            cancel: Arc::clone(&cancel),
        });
        self.phase = UpdatePhase::Downloading {
            received: 0,
            total: target.size.max(1),
        };
        Some((id, tx, cancel))
    }

    /// 取消下载：置取消位并回到 `Available`；worker 的迟到 `Failed(Cancelled)` 被忽略。
    pub fn cancel_download(&mut self) {
        if let Some(job) = &self.job {
            job.cancel.store(true, Ordering::SeqCst);
        }
        if let (UpdatePhase::Downloading { .. }, Some(release)) = (&self.phase, &self.release) {
            self.phase = UpdatePhase::Available {
                version: release.target.version.clone(),
            };
        }
    }

    /// 取走「退出以完成安装」请求（一次性）。
    pub fn take_exit_requested(&mut self) -> bool {
        std::mem::take(&mut self.exit_requested)
    }
}

impl Default for UpdateState {
    fn default() -> Self {
        Self::new(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::manifest::{Notes, Release};
    use std::time::Duration;

    fn release(version: &str) -> AvailableRelease {
        let r = Release {
            version: version.into(),
            date: "2026-12-20".into(),
            size: 1000,
            sha256: "a".repeat(64),
            url: format!("https://maceverything.modouai.dev/downloads/macEverything-{version}.zip"),
            min_macos: None,
            notes: Notes::default(),
        };
        AvailableRelease {
            target: r.clone(),
            newer: vec![r],
        }
    }

    fn tick_with(state: &mut UpdateState, ms: u64) -> bool {
        state.tick_at(Instant::now() + Duration::from_millis(ms))
    }

    #[test]
    fn state_machine_accepts_one_result_and_rejects_concurrent_checks() {
        let t0 = Instant::now();
        let mut state = UpdateState::new(None);
        assert_eq!(state.phase(), &UpdatePhase::Idle);

        let tx = state.begin_at(t0).expect("首次检查应开始");
        assert!(state.begin_at(t0).is_none(), "检查中不得并发");
        assert_eq!(state.phase(), &UpdatePhase::Checking);

        tx.send(CheckOutcome::Available {
            version: "2.4.0".into(),
            release: Some(release("2.4.0")),
        })
        .unwrap();
        assert!(state.tick_at(t0 + Duration::from_millis(1)));
        assert_eq!(
            state.phase(),
            &UpdatePhase::Available {
                version: "2.4.0".into()
            }
        );
        assert!(state.release().is_some());
        assert!(!state.tick_at(t0 + Duration::from_secs(1)), "无在途请求不变化");
    }

    #[test]
    fn watchdog_fails_after_timeout_and_discards_queued_result() {
        let t0 = Instant::now();
        let mut state = UpdateState::new(None);
        let tx = state.begin_at(t0).unwrap();

        assert!(!state.tick_at(t0 + Duration::from_secs(14)));
        tx.send(CheckOutcome::Available {
            version: "9.9.9".into(),
            release: None,
        })
        .unwrap();
        assert!(state.tick_at(t0 + WATCHDOG));
        assert_eq!(state.phase(), &UpdatePhase::Failed);

        let _ = tx.send(CheckOutcome::Available {
            version: "9.9.9".into(),
            release: None,
        });
        assert!(!state.tick_at(t0 + Duration::from_secs(16)), "超时后忽略迟到结果");
        assert_eq!(state.phase(), &UpdatePhase::Failed);
    }

    #[test]
    fn spawn_failure_and_timeout_allow_retry() {
        let t0 = Instant::now();
        let mut state = UpdateState::new(None);

        let _tx = state.begin_at(t0).unwrap();
        state.spawn_failed("boom".into());
        assert_eq!(state.phase(), &UpdatePhase::Failed);

        let tx = state.begin_at(t0 + Duration::from_secs(1)).expect("启动失败后应可重试");
        tx.send(CheckOutcome::UpToDate).unwrap();
        assert!(state.tick_at(t0 + Duration::from_secs(2)));
        assert_eq!(state.phase(), &UpdatePhase::UpToDate);

        let _tx = state.begin_at(t0 + Duration::from_secs(3)).unwrap();
        assert!(state.tick_at(t0 + Duration::from_secs(3) + WATCHDOG));
        assert_eq!(state.phase(), &UpdatePhase::Failed);
        assert!(state.begin_at(t0 + Duration::from_secs(20)).is_some(), "看门狗超时后应可重试");
    }

    #[test]
    fn disconnected_worker_fails_without_hanging() {
        let mut state = UpdateState::new(None);
        let tx = state.begin_at(Instant::now()).unwrap();
        drop(tx);
        assert!(state.tick_at(Instant::now()));
        assert_eq!(state.phase(), &UpdatePhase::Failed);
    }

    #[test]
    fn hint_bar_respects_skipped_version() {
        let mut state = UpdateState::new(None);
        state.release = Some(release("2.9.0"));
        state.phase = UpdatePhase::Available { version: "2.9.0".into() };
        assert_eq!(state.hint_version(), Some("2.9.0"));
        state.set_skipped_version(Some("2.9.0".into()));
        assert_eq!(state.hint_version(), None);
        state.set_skipped_version(Some("2.8.9".into()));
        assert_eq!(state.hint_version(), Some("2.9.0"), "跳过的是旧版本仍提示");
    }

    #[test]
    fn download_progress_and_success_flow() {
        let mut state = UpdateState::new(None);
        state.release = Some(release("2.9.0"));
        state.phase = UpdatePhase::Available { version: "2.9.0".into() };

        let (id, tx, _cancel) = state.begin_download().expect("Available 应可开始");
        assert_eq!(state.phase(), &UpdatePhase::Downloading { received: 0, total: 1000 });

        tx.send(UpdateEvent { job: id, kind: UpdateEventKind::Progress { received: 400, total: 1000 } }).unwrap();
        assert!(state.tick());
        assert_eq!(state.phase(), &UpdatePhase::Downloading { received: 400, total: 1000 });

        tx.send(UpdateEvent { job: id, kind: UpdateEventKind::Verifying }).unwrap();
        assert!(state.tick());
        assert_eq!(state.phase(), &UpdatePhase::Verifying { version: "2.9.0".into() });

        tx.send(UpdateEvent { job: id, kind: UpdateEventKind::Installing }).unwrap();
        tx.send(UpdateEvent { job: id, kind: UpdateEventKind::ExitRequested }).unwrap();
        assert!(state.tick());
        assert_eq!(state.phase(), &UpdatePhase::Installing { version: "2.9.0".into() });
        assert!(state.take_exit_requested());
        assert!(!state.take_exit_requested(), "一次性");
    }

    #[test]
    fn cancel_download_ignores_late_events_and_allows_retry() {
        let mut state = UpdateState::new(None);
        state.release = Some(release("2.9.0"));
        state.phase = UpdatePhase::Available { version: "2.9.0".into() };
        let (id, tx, cancel) = state.begin_download().unwrap();

        state.cancel_download();
        assert!(cancel.load(Ordering::SeqCst));
        assert_eq!(state.phase(), &UpdatePhase::Available { version: "2.9.0".into() });

        tx.send(UpdateEvent { job: id, kind: UpdateEventKind::Failed(ApplyError::Cancelled) }).unwrap();
        assert!(state.tick());
        assert_eq!(state.phase(), &UpdatePhase::Available { version: "2.9.0".into() });

        let (_id2, _tx2, _c2) = state.begin_download().expect("取消后可重试");
        assert!(matches!(state.phase(), UpdatePhase::Downloading { .. }));
    }

    #[test]
    fn failure_phase_and_close_window_semantics() {
        let mut state = UpdateState::new(None);
        state.release = Some(release("2.9.0"));
        state.phase = UpdatePhase::Available { version: "2.9.0".into() };
        state.open_window();

        let (id, tx, _) = state.begin_download().unwrap();
        // 下载中关窗：取消并隐藏
        assert_eq!(state.close_window(), CloseResult::Cancelled);
        assert!(!state.window_open());
        assert_eq!(state.phase(), &UpdatePhase::Available { version: "2.9.0".into() });

        let (id2, tx2, _) = state.begin_download().unwrap();
        let _ = id;
        tx.send(UpdateEvent { job: id, kind: UpdateEventKind::Progress { received: 1, total: 1000 } }).unwrap();
        tx2.send(UpdateEvent { job: id2, kind: UpdateEventKind::Failed(ApplyError::Network) }).unwrap();
        assert!(state.tick());
        assert_eq!(
            state.phase(),
            &UpdatePhase::DownloadFailed { version: "2.9.0".into(), reason: ApplyError::Network }
        );

        // DownloadFailed 可重试（新 job 代号递增）
        state.open_window();
        let (id3, tx3, _) = state.begin_download().expect("DownloadFailed 可重试");
        assert!(id3 > id2);
        tx3.send(UpdateEvent { job: id3, kind: UpdateEventKind::Verifying }).unwrap();
        assert!(state.tick());
        assert_eq!(state.close_window(), CloseResult::Refused, "校验中不可关");
        assert!(state.window_open());
        tx3.send(UpdateEvent { job: id3, kind: UpdateEventKind::Installing }).unwrap();
        assert!(state.tick());
        assert_eq!(state.close_window(), CloseResult::Refused, "安装中不可关");
    }
}
```

- [ ] **Step 2: `update/mod.rs` 迁出状态机并扩展文案**

1. 顶部加 `pub mod install;`（Task 6 创建；本任务先不加，Task 6 再加）与 `pub mod state;`，并重导出：

```rust
pub mod state;

pub use state::{ApplyError, UpdateEvent, UpdateEventKind, UpdatePhase, UpdateState, WATCHDOG};
```

2. 删除本文件中的 `UpdatePhase`、`CheckOutcome`（已由 manifest 提供）、`UpdateState`、`WATCHDOG` 与对应测试（这些测试已迁到 `state.rs`）。
3. `status_text` / `action_text` / `action_enabled` / `tray_text` / `tray_enabled` 改为：

```rust
/// 设置页版本行状态说明。
pub fn status_text(phase: &UpdatePhase) -> String {
    let s = crate::i18n::s();
    match phase {
        UpdatePhase::Idle => s.update_status_idle.to_owned(),
        UpdatePhase::Checking => s.update_status_checking.to_owned(),
        UpdatePhase::UpToDate => s.update_status_up_to_date.to_owned(),
        UpdatePhase::Available { version } => crate::i18n::format::update_available(version),
        UpdatePhase::Downloading { received, total } => {
            crate::i18n::format::update_status_downloading(*received, *total)
        }
        UpdatePhase::Verifying { .. } => s.update_status_verifying.to_owned(),
        UpdatePhase::Installing { .. } => s.update_status_installing.to_owned(),
        UpdatePhase::DownloadFailed { .. } => s.update_status_failed_apply.to_owned(),
        UpdatePhase::Failed => s.update_status_failed.to_owned(),
    }
}

/// 设置页版本行动作文案。
pub fn action_text(phase: &UpdatePhase) -> &'static str {
    let s = crate::i18n::s();
    match phase {
        UpdatePhase::Available { .. } | UpdatePhase::DownloadFailed { .. } => {
            s.update_action_update_now
        }
        UpdatePhase::Downloading { .. } => s.update_action_show_progress,
        UpdatePhase::Verifying { .. } | UpdatePhase::Installing { .. } => {
            s.update_action_installing
        }
        _ => s.update_action_check,
    }
}

/// 设置页版本行动作是否可点。
pub fn action_enabled(phase: &UpdatePhase) -> bool {
    !matches!(
        phase,
        UpdatePhase::Checking | UpdatePhase::Verifying { .. } | UpdatePhase::Installing { .. }
    )
}

/// 托盘更新项文案。
pub fn tray_text(phase: &UpdatePhase) -> String {
    let s = crate::i18n::s();
    match phase {
        UpdatePhase::Checking => s.tray_checking.to_owned(),
        UpdatePhase::Available { version } | UpdatePhase::DownloadFailed { version, .. } => {
            crate::i18n::format::tray_update_available(version)
        }
        UpdatePhase::Downloading { received, total } => {
            crate::i18n::format::update_status_downloading(*received, *total)
        }
        UpdatePhase::Verifying { .. } | UpdatePhase::Installing { .. } => {
            s.update_status_installing.to_owned()
        }
        _ => s.tray_check_update.to_owned(),
    }
}

/// 托盘更新项是否可点。
pub fn tray_enabled(phase: &UpdatePhase) -> bool {
    !matches!(
        phase,
        UpdatePhase::Checking | UpdatePhase::Verifying { .. } | UpdatePhase::Installing { .. }
    )
}

/// 下载/安装失败原因文案。
pub fn apply_error_text(err: ApplyError) -> &'static str {
    let s = crate::i18n::s();
    match err {
        ApplyError::Cancelled => s.update_status_failed_apply,
        ApplyError::Network => s.update_reason_network,
        ApplyError::Timeout => s.update_reason_timeout,
        ApplyError::SizeMismatch
        | ApplyError::HashMismatch
        | ApplyError::Extract
        | ApplyError::Other => s.update_reason_verify,
        ApplyError::Signature => s.update_reason_signature,
        ApplyError::VersionMismatch => s.update_reason_version,
        ApplyError::Stage | ApplyError::Helper | ApplyError::Swap => s.update_reason_install,
        ApplyError::StopDaemon => s.update_reason_stop_daemon,
    }
}

/// 无法应用内安装的原因文案。
pub fn install_block_text(block: crate::update::install::InstallBlock) -> &'static str {
    use crate::update::install::InstallBlock as B;
    let s = crate::i18n::s();
    match block {
        B::NoBundle => s.update_block_no_bundle,
        B::Translocated => s.update_block_translocated,
        B::RemovableVolume => s.update_block_removable,
        B::ReadOnlyVolume => s.update_block_readonly,
        B::NotWritable => s.update_block_not_writable,
        B::AdHocSigned => s.update_block_adhoc,
        B::NoAtomicSwap => s.update_block_no_swap,
        B::NotEnoughSpace => s.update_reason_space,
    }
}

/// 说明标签文案；`None` = 不画标签。
pub fn note_tag_text(tag: NoteTag) -> Option<&'static str> {
    let s = crate::i18n::s();
    match tag {
        NoteTag::New => Some(s.update_note_new),
        NoteTag::Improve => Some(s.update_note_improve),
        NoteTag::Fix => Some(s.update_note_fix),
        NoteTag::Other => None,
    }
}
```

注意：`install_block_text` 引用 `crate::update::install::InstallBlock`，因此本任务需先创建 Task 6 的 `install.rs`，或临时把该函数移至 Task 6。**本计划按「Task 6 的 install.rs 先建、本任务的 `install_block_text` 放 Task 6 一并加」处理**：本任务只写上面除 `install_block_text` 外的函数；`install_block_text` 在 Task 6 Step 4 加入。

4. `fetch_and_evaluate` 里的 `UpdatePhase` 等仍可用（重导出）。
5. 把 `UpdateState::new()` 调用点改为传参：`crates/app/src/ui/mod.rs` 的 `App::new` 中，在 `let auto_update = settings_file.check_updates;` 之后加：

```rust
        let skipped_version = settings_file.skipped_version.clone();
```

并把 `update: update::UpdateState::new(),` 改为 `update: update::UpdateState::new(skipped_version),`。

- [ ] **Step 3: i18n 文案与格式化**

`crates/app/src/i18n/catalog.rs` 在 `update_action_download` 之后追加：

```rust
    update_window_title: "软件更新" / "Software Update",
    update_action_update_now: "立即更新" / "Update Now",
    update_action_show_progress: "查看进度" / "Show Progress",
    update_action_installing: "安装中…" / "Installing…",
    update_status_verifying: "正在校验更新包…" / "Verifying update…",
    update_status_installing: "正在安装更新…" / "Installing update…",
    update_status_failed_apply: "更新失败，请稍后重试" / "Update failed. Try again later.",
    update_btn_skip: "跳过此版本" / "Skip This Version",
    update_btn_later: "稍后提醒" / "Remind Me Later",
    update_btn_install: "下载并安装" / "Install and Update",
    update_btn_cancel: "取消" / "Cancel",
    update_btn_retry: "重试" / "Retry",
    update_link_changelog: "查看完整更新日志" / "View full changelog",
    update_note_new: "新增" / "New",
    update_note_improve: "改进" / "Improved",
    update_note_fix: "修复" / "Fixed",
    update_reason_network: "下载失败，请检查网络后重试" / "Download failed. Check your network and try again.",
    update_reason_timeout: "下载超时，请检查网络后重试" / "Download timed out. Check your network and try again.",
    update_reason_verify: "安装包校验失败" / "Update package failed verification.",
    update_reason_signature: "安装包签名校验失败" / "Update package signature verification failed.",
    update_reason_version: "安装包版本不符" / "Update package version mismatch.",
    update_reason_space: "磁盘空间不足" / "Not enough disk space.",
    update_reason_stop_daemon: "无法停止引擎，请稍后重试" / "Couldn't stop the index engine. Try again later.",
    update_reason_install: "安装失败，请稍后重试" / "Couldn't install the update. Try again later.",
    update_block_no_bundle: "当前不是应用包形态，无法自动更新。请前往官网下载安装包。" / "Auto-update is unavailable in this build. Download the installer from the website.",
    update_block_translocated: "macEverything 正在从隔离位置运行，请前往官网下载安装包。" / "macEverything is running from an isolated location. Download the installer from the website.",
    update_block_removable: "macEverything 正在从磁盘映像或外置卷运行，请先移到「应用程序」文件夹。" / "macEverything is running from a disk image or external volume. Move it to Applications first.",
    update_block_readonly: "当前卷为只读，无法自动更新。请前往官网下载安装包。" / "The current volume is read-only. Download the installer from the website.",
    update_block_not_writable: "当前安装位置不可写，请前往官网下载安装包。" / "The current install location isn't writable. Download the installer from the website.",
    update_block_adhoc: "开发构建不支持应用内更新。" / "Development builds don't support in-app updates.",
    update_block_no_swap: "当前文件系统不支持自动更新，请前往官网下载安装包。" / "This file system doesn't support auto-update. Download the installer from the website.",
```

`crates/app/src/i18n/format.rs`：把 `tray_update_available` 改为：

```rust
/// "有新版本 v2.9.0 — 立即更新" / "Version 2.9.0 Available — Update Now"。
pub fn tray_update_available(version: &str) -> String {
    match lang() {
        Lang::ZhHans => format!("有新版本 v{version} — 立即更新"),
        Lang::En => format!("Version {version} Available — Update Now"),
    }
}

/// "正在下载更新 47%" / "Downloading update 47%"。
pub fn update_status_downloading(received: u64, total: u64) -> String {
    let pct = if total > 0 {
        (received.saturating_mul(100) / total).min(100)
    } else {
        0
    };
    match lang() {
        Lang::ZhHans => format!("正在下载更新 {pct}%"),
        Lang::En => format!("Downloading update {pct}%"),
    }
}

/// "正在下载 8.2 / 17.5 MiB" / "Downloading 8.2 / 17.5 MiB"。
pub fn download_progress_bytes(received: u64, total: u64) -> String {
    let fmt = |b: u64| format!("{:.1}", b as f64 / (1024.0 * 1024.0));
    match lang() {
        Lang::ZhHans => format!("正在下载 {} / {} MiB", fmt(received), fmt(total)),
        Lang::En => format!("Downloading {} / {} MiB", fmt(received), fmt(total)),
    }
}

/// "2026-12-20 · 17.5 MiB"；`date` 为空时只显示大小。
pub fn release_meta(date: &str, size: u64) -> String {
    let mib = format!("{:.1} MiB", size as f64 / (1024.0 * 1024.0));
    if date.is_empty() {
        mib
    } else {
        format!("{date} · {mib}")
    }
}
```

并更新 `format.rs` 的 `update_strings_format_in_both_languages` 测试：`tray_update_available("2.4.0")` 中文期望 `"有新版本 v2.4.0 — 立即更新"`，英文期望 `"Version 2.4.0 Available — Update Now"`；追加断言 `update_status_downloading(470, 1000)` 中英分别为 `"正在下载更新 47%"` / `"Downloading update 47%"`，`download_progress_bytes` 与 `release_meta` 各一条。

- [ ] **Step 4: 更新 `update/mod.rs` 与 `tray.rs` 的文案测试**

`update/mod.rs` 的 `labels_cover_all_phases_in_both_languages` 中所有与 `Available` 相关的断言改掉：
- 中文 `action_text(&available())` → `"立即更新"`；`tray_text(&available())` → `"有新版本 v2.4.0 — 立即更新"`；
- 英文 `action_text(&available())` → `"Update Now"`；`tray_text(&available())` → `"Version 2.4.0 Available — Update Now"`；
- 追加新阶段覆盖：

```rust
            let downloading = UpdatePhase::Downloading { received: 470, total: 1000 };
            assert_eq!(status_text(&downloading), "正在下载更新 47%");
            assert_eq!(action_text(&downloading), "查看进度");
            assert!(action_enabled(&downloading));
            assert_eq!(tray_text(&downloading), "正在下载更新 47%");
            assert!(tray_enabled(&downloading));

            let verifying = UpdatePhase::Verifying { version: "2.4.0".into() };
            assert_eq!(status_text(&verifying), "正在校验更新包…");
            assert_eq!(action_text(&verifying), "安装中…");
            assert!(!action_enabled(&verifying));
            assert!(!tray_enabled(&verifying));

            let installing = UpdatePhase::Installing { version: "2.4.0".into() };
            assert_eq!(status_text(&installing), "正在安装更新…");
            assert_eq!(tray_text(&installing), "正在安装更新…");
            assert!(!tray_enabled(&installing));

            let failed = UpdatePhase::DownloadFailed { version: "2.4.0".into(), reason: ApplyError::Network };
            assert_eq!(status_text(&failed), "更新失败，请稍后重试");
            assert_eq!(action_text(&failed), "立即更新");
            assert!(action_enabled(&failed));
            assert_eq!(tray_text(&failed), "有新版本 v2.4.0 — 立即更新");
            assert_eq!(apply_error_text(ApplyError::Network), "下载失败，请检查网络后重试");
            assert_eq!(note_tag_text(NoteTag::New), Some("新增"));
            assert_eq!(note_tag_text(NoteTag::Other), None);
```

英文块追加对应英文断言（`"Downloading update 47%"`、`"Verifying update…"`、`"Installing update…"`、`"Installing…"`、`"Show Progress"`、`"Update failed. Try again later."`、`"Update Now"`、`"Version 2.4.0 Available — Update Now"`、`"Download failed. Check your network and try again."`、`"Improved"`）。

`crates/app/src/tray.rs` 的 `update_labels_follow_phase`：`"有新版本 v2.4.0 — 前往下载"` → `"有新版本 v2.4.0 — 立即更新"`；英文 `"Version 2.4.0 Available — Download"` → `"Version 2.4.0 Available — Update Now"`。

- [ ] **Step 5: 跑测试**

```bash
cargo test -p macEverything-app update:: 2>&1 | tail -20
cargo test -p macEverything-app i18n:: 2>&1 | tail -5
cargo test -p macEverything-app tray:: 2>&1 | tail -5
```

若 `crate::update::install` 尚未存在导致编译错误，先按 Task 6 Step 1–2 建 `install.rs` 骨架再回来（两任务可合并提交）；按计划顺序应先完成 Task 6 再提交本任务。**执行顺序：Task 6 的 `install.rs` 先创建，再跑本任务测试。**

- [ ] **Step 6: 突变验证**

临时把 `hint_version` 的 `if self.skipped_version...` 条件改成 `true`（永远提示），`cargo test -p macEverything-app update::state::tests::hint_bar_respects_skipped_version` 应失败；还原。

- [ ] **Step 7: 提交**

```bash
git add crates/app/src/update crates/app/src/ui/mod.rs crates/app/src/i18n crates/app/src/tray.rs
git -c user.name=modouai -c user.email="$(git config user.email)" commit -m "feat(update): 状态机扩展为检查/下载/校验/安装全流程"
```
---

### Task 6: 安装资格与 helper 计划（`update/install.rs`）

> 依赖顺序说明：Task 5 的 `state.rs` 引用 `InstallBlock`，执行时先落本任务的 `install.rs` 再跑 Task 5 的测试；两者可以合并提交，也可先提交本任务再提交 Task 5。

**Files:**
- Create: `crates/app/src/update/install.rs`
- Modify: `crates/app/src/update/mod.rs`（`pub mod install;` + `install_block_text`）

- [ ] **Step 1: 写 `update/install.rs`（含测试）**

```rust
//! 安装资格判定、暂存路径与 helper 计划（纯逻辑；文件系统经 trait 注入可单测）。

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// 无法应用内安装的原因（文案由 `update::install_block_text` 映射）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallBlock {
    NoBundle,
    Translocated,
    RemovableVolume,
    ReadOnlyVolume,
    NotWritable,
    AdHocSigned,
    NoAtomicSwap,
    NotEnoughSpace,
}

/// 资格判定所需的文件系统查询（生产 = `SystemFs`，测试 = 内存假实现）。
pub trait InstallFs {
    /// 目录是否可写（`access(W_OK)`）。
    fn dir_writable(&self, dir: &Path) -> bool;
    /// 所在卷是否只读（`statvfs` 的 `MNT_RDONLY`）。
    fn volume_read_only(&self, path: &Path) -> bool;
    /// 所在卷是否支持 `RENAME_SWAP`（APFS / HFS）。
    fn volume_supports_swap(&self, path: &Path) -> bool;
    /// 所在卷可用字节数。
    fn free_bytes(&self, path: &Path) -> Option<u64>;
}

/// 从可执行文件路径推导 `.app` 包路径（`Foo.app/Contents/MacOS/<exe>` → `Foo.app`）。
pub fn bundle_from_exe(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    if macos.file_name()? != "MacOS" {
        return None;
    }
    let contents = macos.parent()?;
    if contents.file_name()? != "Contents" {
        return None;
    }
    let bundle = contents.parent()?;
    if bundle.extension()? != "app" {
        return None;
    }
    Some(bundle.to_path_buf())
}

/// 路径是否在 App Translocation 下（`/AppTranslocation/...`）。
pub fn path_is_translocated(bundle: &Path) -> bool {
    bundle
        .components()
        .any(|c| c.as_os_str() == "AppTranslocation")
}

/// 路径是否在 `/Volumes` 下（DMG / 外置卷）。
pub fn path_under_volumes(bundle: &Path) -> bool {
    bundle.starts_with("/Volumes")
}

/// 安装资格判定。`signed_ok` = 本进程是 Developer ID 签名（非 ad-hoc）。
pub fn evaluate<F: InstallFs>(
    fs: &F,
    bundle: &Path,
    signed_ok: bool,
    package_size: u64,
) -> Result<(), InstallBlock> {
    if path_is_translocated(bundle) {
        return Err(InstallBlock::Translocated);
    }
    if path_under_volumes(bundle) {
        return Err(InstallBlock::RemovableVolume);
    }
    let Some(dir) = bundle.parent() else {
        return Err(InstallBlock::NoBundle);
    };
    if fs.volume_read_only(dir) {
        return Err(InstallBlock::ReadOnlyVolume);
    }
    if !fs.dir_writable(dir) {
        return Err(InstallBlock::NotWritable);
    }
    if !signed_ok {
        return Err(InstallBlock::AdHocSigned);
    }
    if !fs.volume_supports_swap(dir) {
        return Err(InstallBlock::NoAtomicSwap);
    }
    match fs.free_bytes(dir) {
        Some(free) if free >= package_size.saturating_mul(3) => Ok(()),
        _ => Err(InstallBlock::NotEnoughSpace),
    }
}

/// 安装目录内的暂存新包名（同卷 rename，原子）。
pub fn incoming_path(target_bundle: &Path, pid: u32) -> Option<PathBuf> {
    let dir = target_bundle.parent()?;
    Some(dir.join(format!(".macEverything-incoming-{pid}.app")))
}

/// 安装目录里是否遗留了上次的 incoming。
pub fn is_incoming_leftover(name: &str) -> bool {
    name.starts_with(".macEverything-incoming-") && name.ends_with(".app")
}

/// 更新缓存根目录（`~/Library/Caches/macEverything/updates`）。
pub fn updates_dir(home: &Path) -> PathBuf {
    home.join("Library")
        .join("Caches")
        .join("macEverything")
        .join("updates")
}

/// 某版本的暂存目录与 zip 路径。
pub fn staging_paths(updates_dir: &Path, version: &str) -> (PathBuf, PathBuf) {
    let dir = updates_dir.join(version);
    let zip = dir.join(format!("macEverything-{version}.zip"));
    (dir, zip)
}

/// helper 脚本（常量，单测钉住）。`$1` pid / `$2` incoming / `$3` target / `$4` log。
pub const HELPER_SCRIPT: &str = "#!/bin/sh\nset -u\nlog=\"$4\"\ni=0\nwhile kill -0 \"$1\" 2>/dev/null; do\n  i=$((i + 1))\n  if [ \"$i\" -gt 600 ]; then echo \"timeout: app still running\" >>\"$log\"; exit 1; fi\n  sleep 0.1\ndone\nopen -g \"$3\" >>\"$log\" 2>&1 || echo \"open failed: $?\" >>\"$log\"\nrm -rf \"$2\" >>\"$log\" 2>&1\n";

/// `/bin/sh` 的完整 argv：`-c <脚本> mce-update-helper <pid> <incoming> <target> <log>`。
/// 路径只经位置参数传入，不拼进脚本文本。
pub fn helper_argv(
    pid: u32,
    incoming: &Path,
    target: &Path,
    log: &Path,
) -> Result<Vec<OsString>, String> {
    let to_arg = |p: &Path, what: &str| -> Result<OsString, String> {
        let s = p.to_str().ok_or_else(|| format!("{what} 路径非 UTF-8"))?;
        if s.contains('\0') {
            return Err(format!("{what} 路径含 NUL"));
        }
        Ok(OsString::from(s))
    };
    Ok(vec![
        OsString::from("-c"),
        OsString::from(HELPER_SCRIPT),
        OsString::from("mce-update-helper"),
        OsString::from(pid.to_string()),
        to_arg(incoming, "incoming")?,
        to_arg(target, "target")?,
        to_arg(log, "log")?,
    ])
}

/// 真实文件系统实现（std + libc）。
pub struct SystemFs;

impl InstallFs for SystemFs {
    fn dir_writable(&self, dir: &Path) -> bool {
        let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes()) else {
            return false;
        };
        // SAFETY: c 是 NUL 结尾有效路径；access(2) 只读。
        unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
    }

    fn volume_read_only(&self, path: &Path) -> bool {
        let Ok(c) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else {
            return true;
        };
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: statvfs(3) 只读传入路径并写结构体。
        if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
            return true;
        }
        // MNT_RDONLY 在 macOS 上位于 f_flag 低位。
        (s.f_flag as u64 & libc::MNT_RDONLY as u64) != 0
    }

    fn volume_supports_swap(&self, path: &Path) -> bool {
        let Ok(c) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else {
            return false;
        };
        let mut s: libc::statfs = unsafe { std::mem::zeroed() };
        // SAFETY: statfs(2) 只读传入路径并写结构体。
        if unsafe { libc::statfs(c.as_ptr(), &mut s) } != 0 {
            return false;
        }
        // SAFETY: f_fstypename 为 NUL 结尾的定长数组，由内核填充。
        let name = unsafe {
            std::ffi::CStr::from_ptr(s.f_fstypename.as_ptr())
                .to_str()
                .unwrap_or("")
        };
        matches!(name, "apfs" | "hfs")
    }

    fn free_bytes(&self, path: &Path) -> Option<u64> {
        let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: 同 volume_read_only。
        if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
            return None;
        }
        Some((s.f_bavail as u64).saturating_mul(s.f_frsize as u64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeFs {
        writable: bool,
        read_only: bool,
        swap: bool,
        free: Option<u64>,
    }

    impl Default for FakeFs {
        fn default() -> Self {
            Self {
                writable: true,
                read_only: false,
                swap: true,
                free: Some(1_000_000_000),
            }
        }
    }

    impl InstallFs for FakeFs {
        fn dir_writable(&self, _: &Path) -> bool {
            self.writable
        }
        fn volume_read_only(&self, _: &Path) -> bool {
            self.read_only
        }
        fn volume_supports_swap(&self, _: &Path) -> bool {
            self.swap
        }
        fn free_bytes(&self, _: &Path) -> Option<u64> {
            self.free
        }
    }

    fn evaluate_with(fs: &FakeFs, bundle: &str, signed: bool, size: u64) -> Result<(), InstallBlock> {
        evaluate(fs, Path::new(bundle), signed, size)
    }

    #[test]
    fn eligible_application_bundle_passes() {
        let fs = FakeFs::default();
        assert_eq!(evaluate_with(&fs, "/Applications/macEverything.app", true, 1000), Ok(()));
    }

    #[test]
    fn eligibility_matrix_reports_specific_blocks() {
        let fs = FakeFs::default();
        let good = "/Applications/macEverything.app";
        assert_eq!(
            evaluate_with(&fs, "/private/var/folders/x/AppTranslocation/ABC/macEverything.app", true, 1000),
            Err(InstallBlock::Translocated)
        );
        assert_eq!(
            evaluate_with(&fs, "/Volumes/macEverything/macEverything.app", true, 1000),
            Err(InstallBlock::RemovableVolume)
        );
        assert_eq!(
            evaluate_with(&FakeFs { read_only: true, ..FakeFs::default() }, good, true, 1000),
            Err(InstallBlock::ReadOnlyVolume)
        );
        assert_eq!(
            evaluate_with(&FakeFs { writable: false, ..FakeFs::default() }, good, true, 1000),
            Err(InstallBlock::NotWritable)
        );
        assert_eq!(evaluate_with(&fs, good, false, 1000), Err(InstallBlock::AdHocSigned));
        assert_eq!(
            evaluate_with(&FakeFs { swap: false, ..FakeFs::default() }, good, true, 1000),
            Err(InstallBlock::NoAtomicSwap)
        );
        assert_eq!(
            evaluate_with(&FakeFs { free: Some(2999), ..FakeFs::default() }, good, true, 1000),
            Err(InstallBlock::NotEnoughSpace)
        );
        assert_eq!(
            evaluate_with(&FakeFs { free: None, ..FakeFs::default() }, good, true, 1000),
            Err(InstallBlock::NotEnoughSpace)
        );
        assert_eq!(
            evaluate_with(&FakeFs { free: Some(3000), ..FakeFs::default() }, good, true, 1000),
            Ok(())
        );
        assert_eq!(evaluate_with(&fs, "relative/macEverything.app", true, 1000), Ok(()));
        assert_eq!(evaluate_with(&fs, "/", true, 1000), Err(InstallBlock::NoBundle));
    }

    #[test]
    fn bundle_from_exe_extracts_app_path() {
        assert_eq!(
            bundle_from_exe(Path::new("/Applications/macEverything.app/Contents/MacOS/macEverything-app")),
            Some(PathBuf::from("/Applications/macEverything.app"))
        );
        assert_eq!(bundle_from_exe(Path::new("/Users/x/target/debug/macEverything-app")), None);
        assert_eq!(bundle_from_exe(Path::new("/Applications/Foo.app/Contents/Resources/x")), None);
    }

    #[test]
    fn incoming_name_and_leftover_predicate() {
        let p = incoming_path(Path::new("/Applications/macEverything.app"), 4321).unwrap();
        assert_eq!(p, PathBuf::from("/Applications/.macEverything-incoming-4321.app"));
        assert!(is_incoming_leftover(".macEverything-incoming-4321.app"));
        assert!(!is_incoming_leftover("macEverything.app"));
        assert!(!is_incoming_leftover(".macEverything-incoming-4321.app.bak"));
    }

    #[test]
    fn staging_paths_live_under_updates_dir() {
        let root = updates_dir(Path::new("/Users/u"));
        assert_eq!(root, PathBuf::from("/Users/u/Library/Caches/macEverything/updates"));
        let (dir, zip) = staging_paths(&root, "2.9.0");
        assert_eq!(dir, root.join("2.9.0"));
        assert_eq!(zip, root.join("2.9.0").join("macEverything-2.9.0.zip"));
    }

    #[test]
    fn helper_argv_passes_paths_as_positional_args() {
        let argv = helper_argv(
            123,
            Path::new("/Applications/.macEverything-incoming-123.app"),
            Path::new("/Applications/macEverything.app"),
            Path::new("/Users/u/Library/Caches/macEverything/updates/install.log"),
        )
        .unwrap();
        let strs: Vec<String> = argv.iter().map(|s| s.to_string_lossy().into_owned()).collect();
        assert_eq!(strs[0], "-c");
        assert_eq!(strs[1], HELPER_SCRIPT);
        assert_eq!(strs[2], "mce-update-helper");
        assert_eq!(strs[3], "123");
        assert_eq!(strs[4], "/Applications/.macEverything-incoming-123.app");
        assert_eq!(strs[5], "/Applications/macEverything.app");
        assert!(strs[6].ends_with("install.log"));
        assert!(HELPER_SCRIPT.contains("kill -0 \"$1\""), "脚本按位置参数等 pid");
        assert!(HELPER_SCRIPT.contains("open -g \"$3\""), "launch target");
        assert!(HELPER_SCRIPT.contains("rm -rf \"$2\""), "remove old bundle");
        assert!(helper_argv(1, Path::new("a\0b"), Path::new("/x"), Path::new("/y")).is_err());
    }
}
```

- [ ] **Step 2: `update/mod.rs` 接入模块与 `install_block_text`**

顶部加 `pub mod install;`（放在 `pub mod manifest;` 之后），并追加：

```rust
/// 无法应用内安装的原因文案。
pub fn install_block_text(block: install::InstallBlock) -> &'static str {
    use crate::i18n::s;
    use install::InstallBlock as B;
    let s = s();
    match block {
        B::NoBundle => s.update_block_no_bundle,
        B::Translocated => s.update_block_translocated,
        B::RemovableVolume => s.update_block_removable,
        B::ReadOnlyVolume => s.update_block_readonly,
        B::NotWritable => s.update_block_not_writable,
        B::AdHocSigned => s.update_block_adhoc,
        B::NoAtomicSwap => s.update_block_no_swap,
        B::NotEnoughSpace => s.update_reason_space,
    }
}
```

- [ ] **Step 3: 跑测试 + 突变**

```bash
cargo test -p macEverything-app update::install:: 2>&1 | tail -10
```

突变：把 `evaluate` 里 `path_under_volumes` 判断删掉，`eligibility_matrix_reports_specific_blocks` 应失败；还原。

- [ ] **Step 4: 提交**

```bash
git add crates/app/src/update/install.rs crates/app/src/update/mod.rs
git -c user.name=modouai -c user.email="$(git config user.email)" commit -m "feat(update): 安装资格判定与 helper 计划"
```

---

### Task 7: 平台层 A — 下载 / SHA-256 / 解包

**Files:**
- Modify: `crates/app/Cargo.toml`
- Create: `crates/app/src/platform/mac_update.rs`
- Modify: `crates/app/src/platform/mod.rs`

- [ ] **Step 1: 加依赖（`crates/app/Cargo.toml`）**

在 `objc2-service-management` 之后加：

```toml
# 应用内更新：Security framework 签名校验（版本与 objc2 0.6 同代，已在 Cargo.lock）。
objc2-security = { version = "0.3", default-features = false, features = ["std", "CSCommon", "SecCode", "SecStaticCode", "SecRequirement"] }
# Security 校验与 Info.plist 读取直接用到的 CoreFoundation 类型（CFURL/CFString/CFDictionary/CFRetained）。
objc2-core-foundation = { version = "0.3", default-features = false, features = ["std", "CFString", "CFURL", "CFDictionary", "CFData", "bitflags"] }
```

确认不新增锁文件包：

```bash
cargo check -p macEverything-app 2>&1 | tail -3
git diff --stat Cargo.lock   # 期望无变化
```

- [ ] **Step 2: 写 `platform/mac_update.rs` 第一部分**

```rust
//! 应用内更新的 macOS 平台能力（ADR-8：unsafe 集中 platform 层）。
//!
//! 下载（NSURLSession download task，直接落文件）、SHA-256（CommonCrypto）、
//! 解包（ditto）、签名校验（Security framework）、helper 派生与原子交换。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::runtime::AnyObject;
use objc2_foundation::{
    NSHTTPURLResponse, NSMutableURLRequest, NSError, NSProcessInfo, NSString, NSURL,
    NSURLRequestCachePolicy, NSURLResponse, NSURLSession,
};

use super::DownloadError;

/// 运行中 macOS 版本（"14.6.1"）。
pub fn macos_version() -> String {
    let v = NSProcessInfo::processInfo().operatingSystemVersion();
    format!("{}.{}.{}", v.majorVersion, v.minorVersion, v.patchVersion)
}

/// 同步下载到 `dest`（文件直接落盘，不进内存）。
///
/// - 每 250ms 读已收/预期字节并通过 `on_progress(received, total)` 上报（`total`
///   未知时为 0）；
/// - `cancel` 置位、或连续 `no_progress_timeout` 没有新字节 → 取消任务；
/// - 最终 URL 必须 HTTPS 且主机等于 `expected_host`、状态 200、大小不超过 `max_bytes`。
///
/// 调用方须在非 UI 线程调用（阻塞至下载结束）。
pub fn download_file(
    url: &str,
    dest: &Path,
    expected_host: &str,
    max_bytes: u64,
    cancel: &AtomicBool,
    on_progress: &dyn Fn(u64, u64),
    no_progress_timeout: Duration,
) -> Result<(), DownloadError> {
    let ns_url = NSURL::URLWithString(&NSString::from_str(url))
        .ok_or_else(|| DownloadError::Failed(format!("URL 非法: {url}")))?;
    let scheme = ns_url.scheme().map(|s| s.to_string()).unwrap_or_default();
    if !scheme.eq_ignore_ascii_case("https") {
        return Err(DownloadError::Failed(format!("仅允许 HTTPS: {scheme}")));
    }
    let Some(url_host) = ns_url
        .host()
        .map(|h| h.to_string().to_ascii_lowercase())
        .filter(|h| !h.is_empty())
    else {
        return Err(DownloadError::Failed("URL 缺少主机".to_owned()));
    };
    if url_host != expected_host.to_ascii_lowercase() {
        return Err(DownloadError::Failed(format!("下载主机不符: {url_host:?}")));
    }
    let expected_host_owned = url_host;

    let request = NSMutableURLRequest::requestWithURL_cachePolicy_timeoutInterval(
        &ns_url,
        NSURLRequestCachePolicy::ReloadIgnoringLocalCacheData,
        60.0,
    );
    let ua = NSString::from_str(concat!("macEverything/", env!("CARGO_PKG_VERSION")));
    request.setValue_forHTTPHeaderField(Some(&ua), &NSString::from_str("User-Agent"));
    let session = NSURLSession::sharedSession();
    let (tx, rx) = mpsc::channel::<Result<(), String>>();
    let dest_owned = dest.to_path_buf();
    let block: RcBlock<dyn Fn(*mut NSURL, *mut NSURLResponse, *mut NSError)> = RcBlock::new(
        move |location: *mut NSURL, response: *mut NSURLResponse, error: *mut NSError| {
            // SAFETY: Foundation 只在回调期间借用这些对象；handle_download_result
            // 在返回前把临时文件拷到 dest（临时文件随后由系统删除）。
            let result = unsafe {
                handle_download_result(
                    location,
                    response,
                    error,
                    &expected_host_owned,
                    max_bytes,
                    &dest_owned,
                )
            };
            let _ = tx.send(result);
        },
    );
    // SAFETY: completionHandler 由 NSURLSession 复制并在其回调队列执行；捕获
    // String/PathBuf/u64/Sender 均为 Send。
    let task = unsafe { session.downloadTaskWithRequest_completionHandler(&request, &block) };
    task.resume();

    let mut last_bytes: i64 = -1;
    let mut last_advance = Instant::now();
    loop {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(result) => return result.map_err(DownloadError::Failed),
            Err(RecvTimeoutError::Timeout) => {
                if cancel.load(Ordering::SeqCst) {
                    task.cancel();
                    let _ = rx.recv_timeout(Duration::from_secs(2));
                    return Err(DownloadError::Cancelled);
                }
                let received = task.countOfBytesReceived();
                let expected = task.countOfBytesExpectedToReceive();
                if received != last_bytes {
                    last_bytes = received;
                    last_advance = Instant::now();
                }
                let received_u = received.max(0) as u64;
                if received_u > max_bytes {
                    task.cancel();
                    let _ = rx.recv_timeout(Duration::from_secs(2));
                    return Err(DownloadError::Failed(format!("下载大小超过上限: {received_u}")));
                }
                let total_u = if expected > 0 { expected as u64 } else { 0 };
                on_progress(received_u, total_u);
                if last_advance.elapsed() >= no_progress_timeout {
                    task.cancel();
                    let _ = rx.recv_timeout(Duration::from_secs(2));
                    return Err(DownloadError::Timeout);
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                task.cancel();
                return Err(DownloadError::Failed("下载回调通道已关闭".to_owned()));
            }
        }
    }
}

/// 校验并落盘 NSURLSession 下载回调结果。
///
/// # Safety
/// `location`/`response`/`error` 来自 Foundation 回调：要么为 null，要么在回调期间有效。
unsafe fn handle_download_result(
    location: *mut NSURL,
    response: *mut NSURLResponse,
    error: *mut NSError,
    expected_host: &str,
    max_bytes: u64,
    dest: &Path,
) -> Result<(), String> {
    if let Some(error) = error.as_ref() {
        return Err(format!("网络错误: {}", error.localizedDescription()));
    }
    let Some(location) = location.as_ref() else {
        return Err("下载缺少临时文件".to_owned());
    };
    let Some(response) = response.as_ref() else {
        return Err("响应为空".to_owned());
    };
    let final_url = response.URL().ok_or_else(|| "响应缺少 URL".to_owned())?;
    let scheme = final_url.scheme().map(|s| s.to_string()).unwrap_or_default();
    if !scheme.eq_ignore_ascii_case("https") {
        return Err(format!("最终地址非 HTTPS: {scheme}"));
    }
    let host = final_url
        .host()
        .map(|h| h.to_string().to_ascii_lowercase())
        .unwrap_or_default();
    if host != expected_host {
        return Err(format!("最终主机不符: {host:?}"));
    }
    let response_obj: &AnyObject = &*(response as *const NSURLResponse).cast::<AnyObject>();
    let Some(http) = response_obj.downcast_ref::<NSHTTPURLResponse>() else {
        return Err("非 HTTP 响应".to_owned());
    };
    let status = http.statusCode();
    if status != 200 {
        return Err(format!("HTTP 状态 {status}"));
    }
    let content_len = response.expectedContentLength();
    if content_len > max_bytes as i64 {
        return Err(format!("响应过大: {content_len} 字节"));
    }
    let src = location
        .path()
        .ok_or_else(|| "临时文件缺少路径".to_owned())?;
    let src = PathBuf::from(src.to_string());
    let copied = std::fs::copy(&src, dest).map_err(|err| format!("写入安装包失败: {err}"))?;
    if copied as u64 > max_bytes {
        let _ = std::fs::remove_file(dest);
        return Err(format!("下载文件过大: {copied} 字节"));
    }
    Ok(())
}

/// CommonCrypto 上下文（不透明字节缓冲；CC_SHA256_CTX 为 108 字节，取 128 字节对齐缓冲，
/// 只经 CC_SHA256_* 访问，不读字段）。
#[repr(C, align(8))]
struct CcSha256Ctx([u8; 128]);

extern "C" {
    fn CC_SHA256_Init(c: *mut CcSha256Ctx) -> i32;
    fn CC_SHA256_Update(c: *mut CcSha256Ctx, data: *const u8, len: u32) -> i32;
    fn CC_SHA256_Final(md: *mut u8, c: *mut CcSha256Ctx) -> i32;
}

/// 流式 SHA-256（十六进制小写）。
pub fn sha256_file(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).map_err(|err| format!("打开文件失败: {err}"))?;
    let mut ctx = CcSha256Ctx([0u8; 128]);
    // SAFETY: ctx 为足够大且对齐的缓冲，只经 CommonCrypto API 访问。
    if unsafe { CC_SHA256_Init(&mut ctx) } == 0 {
        return Err("CC_SHA256_Init 失败".to_owned());
    }
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|err| format!("读取文件失败: {err}"))?;
        if n == 0 {
            break;
        }
        // SAFETY: buf[..n] 有效且 n <= u32::MAX。
        if unsafe { CC_SHA256_Update(&mut ctx, buf.as_ptr(), n as u32) } == 0 {
            return Err("CC_SHA256_Update 失败".to_owned());
        }
    }
    let mut out = [0u8; 32];
    // SAFETY: out 为 32 字节摘要缓冲。
    if unsafe { CC_SHA256_Final(out.as_mut_ptr(), &mut ctx) } == 0 {
        return Err("CC_SHA256_Final 失败".to_owned());
    }
    use std::fmt::Write as _;
    let mut hex = String::with_capacity(64);
    for b in out {
        let _ = write!(hex, "{b:02x}");
    }
    Ok(hex)
}

/// 用 `ditto -x -k` 解包到 `dest`（保留签名/扩展属性/符号链接）。
pub fn extract_zip(zip: &Path, dest: &Path) -> Result<(), String> {
    let status = std::process::Command::new("/usr/bin/ditto")
        .arg("-x")
        .arg("-k")
        .arg(zip)
        .arg(dest)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|err| format!("启动 ditto 失败: {err}"))?;
    if !status.success() {
        return Err(format!("ditto 退出异常: {status}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_version_is_three_numeric_parts() {
        let v = macos_version();
        let parts: Vec<&str> = v.split('.').collect();
        assert_eq!(parts.len(), 3, "{v}");
        assert!(parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())));
    }

    /// 实机校验：现有 2.8.3 公证 ZIP 的 SHA-256 与 .sha256 文件一致。
    #[test]
    #[ignore = "实机：依赖仓库 release/ 产物"]
    fn sha256_matches_release_checksum() {
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let release = manifest_dir.join("../../release");
        let zip = release.join("macEverything-2.8.3.zip");
        if !zip.exists() {
            return;
        }
        let actual = sha256_file(&zip).unwrap();
        assert_eq!(
            actual, "08f3b5e59b518c6e11d50735a71250612059c9a9a5f10139f648dbc8e482cb52",
            "2.8.3 ZIP 的 SHA-256 应与发布校验值一致"
        );
    }

    /// 实机校验：ditto 打包再解包的最小往返。
    #[test]
    #[ignore = "实机：调用 /usr/bin/ditto"]
    fn extract_zip_round_trip_with_ditto() {
        let dir = std::env::temp_dir().join(format!("mce-extract-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let src = dir.join("src/macEverything.app/Contents");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("Info.plist"), b"<plist/>").unwrap();
        std::fs::create_dir_all(dir.join("src/macEverything.app/Contents/MacOS")).unwrap();
        let exe = dir.join("src/macEverything.app/Contents/MacOS/macEverything-app");
        std::fs::write(&exe, b"#!/bin/sh\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let zip = dir.join("test.zip");
        let status = std::process::Command::new("/usr/bin/ditto")
            .args(["-c", "-k", "--keepParent"])
            .arg(dir.join("src/macEverything.app"))
            .arg(&zip)
            .status()
            .unwrap();
        assert!(status.success());
        let out = dir.join("out");
        std::fs::create_dir_all(&out).unwrap();
        extract_zip(&zip, &out).unwrap();
        let entries: Vec<_> = std::fs::read_dir(&out).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(entries, vec![std::ffi::OsString::from("macEverything.app")]);
        let mode = std::fs::metadata(out.join("macEverything.app/Contents/MacOS/macEverything-app"))
            .unwrap()
            .permissions()
            .mode();
        assert!(mode & 0o111 != 0, "可执行位保留");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
```

- [ ] **Step 3: `platform/mod.rs` 加 `DownloadError` 与 facade**

1. 模块声明处（`pub mod mac_quicklook;` 之后）加：

```rust
#[cfg(target_os = "macos")]
pub mod mac_update;
```

2. 在文件末尾（`#[cfg(test)]` 之前）加：

```rust
/// 下载失败分类（`update::worker` 据此映射 `ApplyError`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadError {
    Cancelled,
    Timeout,
    Failed(String),
}

/// 运行中 macOS 版本（"14.6.1"；非 macOS 返回 "0.0.0"）。
pub fn macos_version() -> String {
    #[cfg(target_os = "macos")]
    {
        mac_update::macos_version()
    }
    #[cfg(not(target_os = "macos"))]
    {
        "0.0.0".to_owned()
    }
}

/// 下载文件到 `dest`；语义见 `mac_update::download_file`。
#[allow(clippy::too_many_arguments)]
pub fn download_file(
    url: &str,
    dest: &std::path::Path,
    expected_host: &str,
    max_bytes: u64,
    cancel: &std::sync::atomic::AtomicBool,
    on_progress: &dyn Fn(u64, u64),
    no_progress_timeout: std::time::Duration,
) -> Result<(), DownloadError> {
    #[cfg(target_os = "macos")]
    {
        mac_update::download_file(
            url,
            dest,
            expected_host,
            max_bytes,
            cancel,
            on_progress,
            no_progress_timeout,
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (url, dest, expected_host, max_bytes, cancel, on_progress, no_progress_timeout);
        Err(DownloadError::Failed("非 macOS:网络不可用".to_owned()))
    }
}

/// 文件流式 SHA-256（十六进制小写）。
pub fn sha256_file(path: &std::path::Path) -> Result<String, String> {
    #[cfg(target_os = "macos")]
    {
        mac_update::sha256_file(path)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        Err("非 macOS:SHA-256 不可用".to_owned())
    }
}

/// `ditto -x -k` 解包。
pub fn extract_zip(zip: &std::path::Path, dest: &std::path::Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        mac_update::extract_zip(zip, dest)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (zip, dest);
        Err("非 macOS:解包不可用".to_owned())
    }
}
```

- [ ] **Step 4: 跑测试**

```bash
cargo test -p macEverything-app platform::mac_update:: 2>&1 | tail -8
cargo test -p macEverything-app platform::mac_update:: -- --ignored 2>&1 | tail -8
```

- [ ] **Step 5: 提交**

```bash
git add crates/app/Cargo.toml crates/app/src/platform/mac_update.rs crates/app/src/platform/mod.rs
git -c user.name=modouai -c user.email="$(git config user.email)" commit -m "feat(platform): 更新下载、SHA-256 与解包"
```

---

### Task 8: 平台层 B — 签名校验 / 当前 bundle / 系统版本接线

**Files:**
- Modify: `crates/app/src/platform/mac_update.rs`
- Modify: `crates/app/src/platform/mod.rs`
- Modify: `crates/app/src/update/mod.rs`（`fetch_and_evaluate` 改用 `macos_version()`）

- [ ] **Step 1: `mac_update.rs` 追加签名校验与 bundle 查询**

顶部 `use` 追加：

```rust
use objc2_core_foundation::{CFDictionary, CFRetained, CFString, CFURL};
use objc2_foundation::NSBundle;
use objc2_security::{
    kSecCodeInfoTeamIdentifier, kSecCSCheckAllArchitectures, kSecCSStrictValidate, SecCSFlags,
    SecCode, SecRequirement, SecStaticCode,
};
```

文件尾部（`#[cfg(test)]` 之前）追加：

```rust
/// 新包校验失败分类。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyError {
    /// `Info.plist` 版本号与清单不符。
    Version,
    /// 代码签名或 designated requirement 校验失败（安全事件）。
    Signature(String),
    /// 读不到 `Info.plist` 等。
    Other(String),
}

/// 当前运行 App 的 `.app` 包路径（规范化；非 `.app` 形态返回 None）。
pub fn current_bundle_path() -> Option<PathBuf> {
    let path = PathBuf::from(NSBundle::mainBundle().bundlePath().to_string());
    if path.extension().and_then(|e| e.to_str()) != Some("app") {
        return None;
    }
    path.canonicalize().ok()
}

/// 读 `.app` 的 `CFBundleShortVersionString` 与 `CFBundleIdentifier`。
fn bundle_info(bundle: &Path) -> Result<(String, String), VerifyError> {
    let bundle_str = bundle
        .to_str()
        .ok_or_else(|| VerifyError::Other("bundle 路径非 UTF-8".to_owned()))?;
    let ns_bundle = NSBundle::bundleWithPath(&NSString::from_str(bundle_str))
        .ok_or_else(|| VerifyError::Other(format!("不是有效的 bundle: {bundle_str}")))?;
    let get = |key: &str| -> String {
        ns_bundle
            .objectForInfoDictionaryKey(&NSString::from_str(key))
            .and_then(|v| v.downcast::<NSString>().ok())
            .map(|s| s.to_string())
            .unwrap_or_default()
    };
    Ok((
        get("CFBundleShortVersionString"),
        get("CFBundleIdentifier"),
    ))
}

/// 取本进程的 designated requirement（Developer ID 签名 = identifier + Team ID）。
fn self_designated_requirement() -> Result<CFRetained<SecRequirement>, VerifyError> {
    let mut code_ptr: *mut SecCode = std::ptr::null_mut();
    // SAFETY: 输出指针有效；成功后 raw 为 +1 引用，交给 CFRetained 释放。
    let status = unsafe {
        SecCode::copy_self(
            SecCSFlags(0),
            std::ptr::NonNull::from(&mut code_ptr),
        )
    };
    if status != 0 || code_ptr.is_null() {
        return Err(VerifyError::Signature(format!("SecCodeCopySelf 失败: {status}")));
    }
    let self_code = unsafe { CFRetained::from_raw(std::ptr::NonNull::new_unchecked(code_ptr)) };

    let mut static_ptr: *const SecStaticCode = std::ptr::null();
    // SAFETY: 输出指针有效；成功后为 +1 引用。
    let status = unsafe {
        SecCode::copy_static_code(
            &self_code,
            SecCSFlags(0),
            std::ptr::NonNull::from(&mut static_ptr),
        )
    };
    if status != 0 || static_ptr.is_null() {
        return Err(VerifyError::Signature(format!(
            "SecCodeCopyStaticCode 失败: {status}"
        )));
    }
    let self_static = unsafe { CFRetained::from_raw(std::ptr::NonNull::new_unchecked(static_ptr.cast_mut())) };

    let mut req_ptr: *mut SecRequirement = std::ptr::null_mut();
    // SAFETY: 输出指针有效；成功后为 +1 引用。
    let status = unsafe {
        SecCode::copy_designated_requirement(
            &self_static,
            SecCSFlags(0),
            std::ptr::NonNull::from(&mut req_ptr),
        )
    };
    if status != 0 || req_ptr.is_null() {
        return Err(VerifyError::Signature(format!(
            "SecCodeCopyDesignatedRequirement 失败: {status}"
        )));
    }
    Ok(unsafe { CFRetained::from_raw(std::ptr::NonNull::new_unchecked(req_ptr)) })
}

/// 校验解包后的新 App：严格签名校验（含全部架构）+ 满足本进程的 designated
/// requirement（同一 bundle ID 与 Team ID）+ 版本号与清单一致。
pub fn verify_app_bundle(new_app: &Path, expected_version: &str) -> Result<(), VerifyError> {
    let (version, _bundle_id) = bundle_info(new_app)?;
    let expected = crate::update::Version::parse(expected_version)
        .map_err(|err| VerifyError::Other(err))?;
    let actual = crate::update::Version::parse(&version)
        .map_err(|err| VerifyError::Other(format!("新包版本号非法: {err}")))?;
    if actual != expected {
        return Err(VerifyError::Version);
    }
    let url = CFURL::from_file_path(new_app)
        .ok_or_else(|| VerifyError::Other("CFURL 创建失败".to_owned()))?;
    let mut static_ptr: *const SecStaticCode = std::ptr::null();
    // SAFETY: 输出指针有效；成功后为 +1 引用。
    let status = unsafe {
        SecStaticCode::create_with_path(
            &url,
            SecCSFlags(0),
            std::ptr::NonNull::from(&mut static_ptr),
        )
    };
    if status != 0 || static_ptr.is_null() {
        return Err(VerifyError::Signature(format!(
            "SecStaticCodeCreateWithPath 失败: {status}"
        )));
    }
    let new_static =
        unsafe { CFRetained::from_raw(std::ptr::NonNull::new_unchecked(static_ptr.cast_mut())) };

    let requirement = self_designated_requirement()?;
    let flags = SecCSFlags(
        (kSecCSCheckAllArchitectures as u32) | (kSecCSStrictValidate as u32),
    );
    // SAFETY: new_static 与 requirement 均为有效 +1 引用。
    let status = unsafe { new_static.check_validity(flags, Some(&requirement)) };
    if status != 0 {
        return Err(VerifyError::Signature(format!(
            "签名校验未通过(designated requirement): {status}"
        )));
    }
    Ok(())
}

/// 本进程是否 Developer ID 签名（取 Team ID 非空；ad-hoc / 未签名返回 false）。
pub fn is_developer_id_signed_self() -> bool {
    let mut code_ptr: *mut SecCode = std::ptr::null_mut();
    // SAFETY: 同 self_designated_requirement。
    let status = unsafe {
        SecCode::copy_self(SecCSFlags(0), std::ptr::NonNull::from(&mut code_ptr))
    };
    if status != 0 || code_ptr.is_null() {
        return false;
    }
    let self_code = unsafe { CFRetained::from_raw(std::ptr::NonNull::new_unchecked(code_ptr)) };
    let mut static_ptr: *const SecStaticCode = std::ptr::null();
    // SAFETY: 同 self_designated_requirement。
    let status = unsafe {
        SecCode::copy_static_code(
            &self_code,
            SecCSFlags(0),
            std::ptr::NonNull::from(&mut static_ptr),
        )
    };
    if status != 0 || static_ptr.is_null() {
        return false;
    }
    let info_flags = SecCSFlags(
        objc2_security::kSecCSSigningInformation
            | objc2_security::kSecCSRequirementInformation,
    );
    let mut info: *const CFDictionary = std::ptr::null();
    // SAFETY: 输出指针有效；成功后为 +1 引用。
    let status = unsafe {
        SecCode::copy_signing_information(
            &*static_ptr,
            info_flags,
            std::ptr::NonNull::from(&mut info),
        )
    };
    if status != 0 || info.is_null() {
        return false;
    }
    let dict_ptr = info.cast::<CFDictionary<CFString, CFString>>();
    // SAFETY: Security framework 返回的签名信息字典键为 CFString、值按 CFType 存储；
    // 这里只查询已知的字符串键 TeamIdentifier。
    let dict = unsafe { &*dict_ptr };
    let key: &CFString = unsafe { &*kSecCodeInfoTeamIdentifier };
    dict.get(key)
        .map(|team| !team.to_string().is_empty())
        .unwrap_or(false)
}

#[cfg(test)]
mod verify_tests {
    use super::*;

    /// 实机校验：对真实 Developer ID 包解包后的新 App 做严格校验应通过；
    /// 任一字节被改后应失败。（需要 Task 2 解出的目录，或先跑 `ditto -x -k`）
    #[test]
    #[ignore = "实机：依赖 Developer ID 签名的 .app"]
    fn verify_real_bundle_and_detect_tamper() {
        let app = std::env::var("MCE_VERIFY_APP").unwrap_or_else(|_| {
            "/tmp/mce-poc-zip-check/macEverything.app".to_owned()
        });
        let app = PathBuf::from(app);
        if !app.exists() {
            return;
        }
        let (version, _) = bundle_info(&app).unwrap();
        verify_app_bundle(&app, &version).unwrap();
        // 篡改一个不参与签名的文本文件：严格校验必须失败（资源封印）
        let probe = app.join("Contents/Resources/.tamper-probe");
        std::fs::write(&probe, b"x").unwrap();
        let err = verify_app_bundle(&app, &version).unwrap_err();
        assert!(matches!(err, VerifyError::Signature(_)), "{err:?}");
        let _ = std::fs::remove_file(&probe);
    }

    #[test]
    fn current_bundle_path_is_app_or_none() {
        // 单测二进制形态（非 .app）应为 None。
        assert_eq!(current_bundle_path(), None);
    }
}
```

注：`match` 中 `CFRetained::from_raw` 的 trait 约束（`SecCode: Type`）若与本地 objc2-core-foundation 版本不符，按编译错误改为手写 RAII（`struct CfOwned<T>(NonNull<T>)` + `Drop` 里调用 `extern "C" { fn CFRelease(cf: *const c_void); }`），语义不变。

- [ ] **Step 2: `platform/mod.rs` facade 追加**

```rust
/// 新包校验失败分类（由 `mac_update::VerifyError` 转发）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyError {
    Version,
    Signature(String),
    Other(String),
}

/// 当前 App 的 `.app` 包路径（非 `.app` 形态返回 None）。
pub fn current_bundle_path() -> Option<std::path::PathBuf> {
    #[cfg(target_os = "macos")]
    {
        mac_update::current_bundle_path()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// 校验解包后的新 App（签名 + 版本）。
pub fn verify_app_bundle(
    new_app: &std::path::Path,
    expected_version: &str,
) -> Result<(), VerifyError> {
    #[cfg(target_os = "macos")]
    {
        mac_update::verify_app_bundle(new_app, expected_version).map_err(|err| match err {
            mac_update::VerifyError::Version => VerifyError::Version,
            mac_update::VerifyError::Signature(d) => VerifyError::Signature(d),
            mac_update::VerifyError::Other(d) => VerifyError::Other(d),
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (new_app, expected_version);
        Err(VerifyError::Other("非 macOS:签名校验不可用".to_owned()))
    }
}

/// 本进程是否 Developer ID 签名。
pub fn is_developer_id_signed_self() -> bool {
    #[cfg(target_os = "macos")]
    {
        mac_update::is_developer_id_signed_self()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}
```

- [ ] **Step 3: `update/mod.rs` 的 `fetch_and_evaluate` 改用 `platform::macos_version()`**

把 Task 3 临时写的 `"0.0.0"` 替换为 `&crate::platform::macos_version()`。

- [ ] **Step 4: 编译与实机测试**

```bash
cargo check -p macEverything-app 2>&1 | tail -15
W=$(mktemp -d /tmp/mce-poc-zip-check.XXXXXX) && ditto -x -k release/macEverything-2.8.3.zip "$W"
MCE_VERIFY_APP="$W/macEverything.app" cargo test -p macEverything-app platform::mac_update::verify_tests:: -- --ignored --nocapture 2>&1 | tail -10
```

期望：编译通过；实机校验通过（篡改探测文件后严格校验失败）。若 API 名称与本地 crate 不符，按编译器提示修正后重跑。

- [ ] **Step 5: 提交**

```bash
git add crates/app/src/platform crates/app/src/update/mod.rs
git -c user.name=modouai -c user.email="$(git config user.email)" commit -m "feat(platform): 新包签名校验与本进程身份查询"
```

---

### Task 9: 平台层 C — helper 派生 / 原子交换 / 启动清理

**Files:**
- Modify: `crates/app/src/platform/mac_update.rs`
- Modify: `crates/app/src/platform/mod.rs`
- Modify: `crates/app/src/update/install.rs`（`cleanup_leftovers` 纯逻辑 + 测试）

- [ ] **Step 1: 写 `cleanup_leftovers` 的失败测试（`update/install.rs` 测试末尾追加）**

```rust
    #[test]
    fn cleanup_leftovers_removes_updates_cache_and_incoming_dirs() {
        let root = std::env::temp_dir().join(format!("mce-cleanup-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let updates = root.join("updates");
        std::fs::create_dir_all(updates.join("2.9.0")).unwrap();
        std::fs::write(updates.join("2.9.0/install.log"), b"x").unwrap();
        let install_dir = root.join("Applications");
        std::fs::create_dir_all(install_dir.join(".macEverything-incoming-999.app/Contents")).unwrap();
        std::fs::create_dir_all(install_dir.join("macEverything.app")).unwrap();

        cleanup_leftovers(&updates, Some(&install_dir.join("macEverything.app")));

        assert!(!updates.join("2.9.0").exists(), "缓存目录内容被清理");
        assert!(updates.exists(), "缓存根目录保留");
        assert!(!install_dir.join(".macEverything-incoming-999.app").exists(), "遗留 incoming 被清理");
        assert!(install_dir.join("macEverything.app").exists(), "目标包不受影响");
        let _ = std::fs::remove_dir_all(&root);
    }
```

- [ ] **Step 2: 实现 `cleanup_leftovers`（`update/install.rs`，`helper_argv` 之后）**

```rust
/// 启动清理：清空更新缓存目录内容，并删除安装目录里遗留的 incoming 目录。
/// 失败只留痕（非关键路径）。
pub fn cleanup_leftovers(updates_dir: &Path, target_bundle: Option<&Path>) {
    if let Ok(entries) = std::fs::read_dir(updates_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let res = if path.is_dir() {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_file(&path)
            };
            if let Err(err) = res {
                log::warn!("清理更新缓存失败({}): {err}", path.display());
            }
        }
    }
    if let Some(bundle) = target_bundle {
        if let Some(dir) = bundle.parent() {
            if let Ok(entries) = std::fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let name = entry.file_name();
                    if let Some(name) = name.to_str() {
                        if is_incoming_leftover(name) {
                            let path = entry.path();
                            if let Err(err) = std::fs::remove_dir_all(&path) {
                                log::warn!("清理遗留 incoming 失败({}): {err}", path.display());
                            }
                        }
                    }
                }
            }
        }
    }
}
```

- [ ] **Step 3: `mac_update.rs` 追加 helper 派生与原子交换**

```rust
/// 派生 helper（`/bin/sh -c <脚本> ...`，独立进程组、脱离终端），输出重定向到 `log`。
fn spawn_install_helper(argv: &[std::ffi::OsString], log: &Path) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    if let Some(parent) = log.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let log_file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(log)
        .map_err(|err| format!("打开安装日志失败: {err}"))?;
    let log_err = log_file
        .try_clone()
        .map_err(|err| format!("复制安装日志句柄失败: {err}"))?;
    let mut cmd = std::process::Command::new("/bin/sh");
    cmd.args(argv)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::from(log_file))
        .stderr(std::process::Stdio::from(log_err))
        .process_group(0);
    let child = cmd.spawn().map_err(|err| format!("派生 helper 失败: {err}"))?;
    // 不等待：helper 在 App 退出后继续运行并由 init 收养。
    drop(child);
    Ok(())
}

/// 原子交换两个同卷路径（`renameatx_np(RENAME_SWAP)`）：任何时刻两者都存在。
fn atomic_swap(a: &Path, b: &Path) -> Result<(), String> {
    let astr = std::ffi::CString::new(a.as_os_str().as_encoded_bytes())
        .map_err(|_| "incoming 路径含 NUL".to_owned())?;
    let bstr = std::ffi::CString::new(b.as_os_str().as_encoded_bytes())
        .map_err(|_| "target 路径含 NUL".to_owned())?;
    // SAFETY: 两个 CString 均 NUL 结尾且生命周期覆盖调用；AT_FDCWD 表示相对当前目录。
    let rc = unsafe {
        libc::renameatx_np(
            libc::AT_FDCWD,
            astr.as_ptr(),
            libc::AT_FDCWD,
            bstr.as_ptr(),
            libc::RENAME_SWAP,
        )
    };
    if rc != 0 {
        return Err(format!(
            "renameatx_np 失败: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}
```

- [ ] **Step 4: `platform/mod.rs` facade 追加**

```rust
/// 派生安装 helper（位置参数见 `update::install::helper_argv`）。
pub fn spawn_install_helper(
    argv: &[std::ffi::OsString],
    log: &std::path::Path,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        mac_update::spawn_install_helper(argv, log)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (argv, log);
        Err("非 macOS:helper 不可用".to_owned())
    }
}

/// 原子交换两个同卷路径。
pub fn atomic_swap_paths(a: &std::path::Path, b: &std::path::Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        mac_update::atomic_swap(a, b)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (a, b);
        Err("非 macOS:原子交换不可用".to_owned())
    }
}
```

（`mac_update.rs` 中把 `spawn_install_helper` / `atomic_swap` 声明为 `pub`。）

- [ ] **Step 5: 测试 + 提交**

```bash
cargo test -p macEverything-app update::install:: 2>&1 | tail -5
cargo check -p macEverything-app 2>&1 | tail -3
git add crates/app/src/update/install.rs crates/app/src/platform
git -c user.name=modouai -c user.email="$(git config user.email)" commit -m "feat(platform): helper 派生、原子交换与启动清理"
```

---

### Task 10: 工作线程编排（`update/worker.rs`）

**Files:**
- Create: `crates/app/src/update/worker.rs`
- Modify: `crates/app/src/update/mod.rs`（`pub mod worker;`）

- [ ] **Step 1: 写 `update/worker.rs`**

```rust
//! 下载 → 校验 → 暂存 → 停 daemon → helper → 原子交换 的工作线程编排。
//!
//! 所有事件经 `mpsc` 回投（带 job 代号）；失败时保证：旧版本仍在原位、daemon
//! 已恢复期望运行、不留下未清理的 incoming。

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Sender;
use std::sync::Arc;

use super::install;
use super::manifest::Release;
use super::state::{ApplyError, UpdateEvent, UpdateEventKind};
use super::{MAX_PACKAGE_BYTES, NO_PROGRESS_TIMEOUT};
use crate::platform;

/// 一次安装任务所需的全部输入（由 UI 线程在开始下载时组装）。
#[derive(Debug, Clone)]
pub struct InstallJob {
    pub release: Release,
    /// 当前 App 的 `.app` 包路径（目标）。
    pub bundle: PathBuf,
    /// 安装目录内的暂存新包路径（`.macEverything-incoming-<pid>.app`）。
    pub incoming: PathBuf,
    /// 更新缓存根目录（`~/Library/Caches/macEverything/updates`）。
    pub updates_dir: PathBuf,
    /// helper 日志路径（`<updates_dir>/install.log`）。
    pub log_path: PathBuf,
    /// 清单地址的主机（下载 URL 必须同主机）。
    pub expected_host: String,
    pub paths: client::DaemonPaths,
}

/// 执行一次安装任务（在专用工作线程运行；不触碰 UI 与共享态）。
pub fn run(job: InstallJob, id: u64, tx: Sender<UpdateEvent>, cancel: Arc<AtomicBool>) {
    let send = |kind: UpdateEventKind| {
        let _ = tx.send(UpdateEvent { job: id, kind });
    };
    let fail = |err: ApplyError| {
        let _ = tx.send(UpdateEvent {
            job: id,
            kind: UpdateEventKind::Failed(err),
        });
    };

    // 1) 下载到缓存目录（直接落文件，不进内存）
    let (staging_dir, zip_path) = install::staging_paths(&job.updates_dir, &job.release.version);
    if let Err(err) = std::fs::create_dir_all(&staging_dir) {
        log::warn!("更新:创建暂存目录失败: {err}");
        return fail(ApplyError::Stage);
    }
    let _ = std::fs::remove_file(&zip_path);
    let progress = |received: u64, total: u64| {
        let total = if total > 0 { total } else { job.release.size };
        let _ = tx.send(UpdateEvent {
            job: id,
            kind: UpdateEventKind::Progress {
                received: received.min(total),
                total,
            },
        });
    };
    match platform::download_file(
        &job.release.url,
        &zip_path,
        &job.expected_host,
        MAX_PACKAGE_BYTES,
        &cancel,
        &progress,
        NO_PROGRESS_TIMEOUT,
    ) {
        Ok(()) => {}
        Err(platform::DownloadError::Cancelled) => {
            let _ = std::fs::remove_file(&zip_path);
            return fail(ApplyError::Cancelled);
        }
        Err(platform::DownloadError::Timeout) => {
            let _ = std::fs::remove_file(&zip_path);
            return fail(ApplyError::Timeout);
        }
        Err(platform::DownloadError::Failed(detail)) => {
            log::warn!("更新:下载失败: {detail}");
            let _ = std::fs::remove_file(&zip_path);
            return fail(ApplyError::Network);
        }
    }
    // 2) 大小 + SHA-256
    send(UpdateEventKind::Verifying);
    let actual_size = std::fs::metadata(&zip_path).map(|m| m.len()).unwrap_or(0);
    if actual_size != job.release.size {
        log::warn!("更新:下载大小不符: {actual_size} != {}", job.release.size);
        return fail(ApplyError::SizeMismatch);
    }
    match platform::sha256_file(&zip_path) {
        Ok(hash) if hash == job.release.sha256 => {}
        Ok(hash) => {
            log::warn!("更新:SHA-256 不符: {hash}");
            return fail(ApplyError::HashMismatch);
        }
        Err(err) => {
            log::warn!("更新:SHA-256 计算失败: {err}");
            return fail(ApplyError::HashMismatch);
        }
    }
    // 3) 解包并要求顶层恰好是 macEverything.app
    let extract_dir = staging_dir.join("extract");
    let _ = std::fs::remove_dir_all(&extract_dir);
    if let Err(err) = std::fs::create_dir_all(&extract_dir) {
        log::warn!("更新:创建解包目录失败: {err}");
        return fail(ApplyError::Stage);
    }
    if let Err(err) = platform::extract_zip(&zip_path, &extract_dir) {
        log::warn!("更新:解包失败: {err}");
        return fail(ApplyError::Extract);
    }
    let new_app = extract_dir.join("macEverything.app");
    let top_level: Vec<_> = std::fs::read_dir(&extract_dir)
        .map(|rd| rd.flatten().collect())
        .unwrap_or_default();
    if top_level.len() != 1 || !new_app.is_dir() {
        log::warn!("更新:解包顶层结构不符(期望仅 macEverything.app)");
        return fail(ApplyError::Extract);
    }
    // 4) 签名与版本校验（安全边界）
    match platform::verify_app_bundle(&new_app, &job.release.version) {
        Ok(()) => {}
        Err(platform::VerifyError::Version) => {
            log::warn!("更新:新包版本号与清单不一致");
            return fail(ApplyError::VersionMismatch);
        }
        Err(platform::VerifyError::Signature(detail)) => {
            log::error!("更新:新包签名校验失败(安全事件): {detail}");
            return fail(ApplyError::Signature);
        }
        Err(platform::VerifyError::Other(detail)) => {
            log::warn!("更新:新包信息读取失败: {detail}");
            return fail(ApplyError::Other);
        }
    }
    if cancel.load(std::sync::atomic::Ordering::SeqCst) {
        return fail(ApplyError::Cancelled);
    }
    // 5) 暂存到安装目录（同卷 rename，原子）
    let _ = remove_dir_all_if_exists(&job.incoming);
    if let Err(err) = std::fs::rename(&new_app, &job.incoming) {
        log::warn!("更新:暂存新包失败: {err}");
        return fail(ApplyError::Stage);
    }
    // 6) 停 daemon（落盘索引）
    let _pause = crate::engine_launcher::pause_health_monitor();
    crate::engine_launcher::set_expected_running(false);
    match client::stop(&job.paths) {
        Ok(outcome) => log::info!(
            "更新:已停 daemon(最终 {} 条,persisted={})",
            outcome.final_entry_count,
            outcome.persisted
        ),
        Err(err) if err.to_string().contains("未在运行") => log::info!("更新:daemon 未运行(无需停止)"),
        Err(err) => {
            log::warn!("更新:停止引擎失败: {err:#}");
            cleanup_and_restart_engine(&job.incoming, &job.paths);
            return fail(ApplyError::StopDaemon);
        }
    }
    // 7) 派生 helper（在交换前：交换成功时 helper 已在等本进程退出）
    let argv = match install::helper_argv(std::process::id(), &job.incoming, &job.bundle, &job.log_path) {
        Ok(argv) => argv,
        Err(err) => {
            log::warn!("更新:helper 参数非法: {err}");
            cleanup_and_restart_engine(&job.incoming, &job.paths);
            return fail(ApplyError::Helper);
        }
    };
    if let Err(err) = platform::spawn_install_helper(&argv, &job.log_path) {
        log::warn!("更新:helper 派生失败: {err}");
        cleanup_and_restart_engine(&job.incoming, &job.paths);
        return fail(ApplyError::Helper);
    }
    // 8) 原子交换：目标路径始终有完整 App
    if let Err(err) = platform::atomic_swap_paths(&job.incoming, &job.bundle) {
        log::warn!("更新:原子交换失败: {err}");
        cleanup_and_restart_engine(&job.incoming, &job.paths);
        return fail(ApplyError::Swap);
    }
    log::info!("更新:原子交换完成,请求退出以完成安装");
    send(UpdateEventKind::Installing);
    send(UpdateEventKind::ExitRequested);
}

/// 安装中止：清理 incoming 并在后台恢复引擎（与失败路径共用）。
fn cleanup_and_restart_engine(incoming: &std::path::Path, paths: &client::DaemonPaths) {
    let _ = remove_dir_all_if_exists(incoming);
    crate::engine_launcher::set_expected_running(true);
    let paths = paths.clone();
    std::thread::spawn(move || {
        if let Err(err) = crate::engine_launcher::ensure_engine(&paths) {
            log::warn!("更新中止后重启引擎失败: {err:#}");
        }
    });
}

/// 删除目录（不存在不算错）。
fn remove_dir_all_if_exists(path: &std::path::Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}
```

注意：`ApplyError::Other` 需在 `state.rs` 的枚举里补一个 `Other` 变体，并在 `update/mod.rs` 的 `apply_error_text` 里归入 `update_reason_verify`（Task 5 的枚举与映射处同步加）：

```rust
// state.rs
pub enum ApplyError { Cancelled, Network, Timeout, SizeMismatch, HashMismatch, Extract, Signature, VersionMismatch, Stage, StopDaemon, Helper, Swap, Other }
// mod.rs apply_error_text
ApplyError::SizeMismatch | ApplyError::HashMismatch | ApplyError::Extract | ApplyError::Other => s.update_reason_verify,
```

`update/mod.rs` 顶部加 `pub mod worker;`。

- [ ] **Step 2: 编译 + 提交**

```bash
cargo check -p macEverything-app 2>&1 | tail -5
git add crates/app/src/update/worker.rs crates/app/src/update/mod.rs crates/app/src/update/state.rs
git -c user.name=modouai -c user.email="$(git config user.email)" commit -m "feat(update): 下载校验安装工作线程"
```

---

### Task 11: Shared 接线 — 启动清理、下载/资格/跳过、退出请求

**Files:**
- Modify: `crates/app/src/main.rs`
- Modify: `crates/app/src/ui/mod.rs`

- [ ] **Step 1: `main.rs` 启动清理**

在 `let paths = client::DaemonPaths { data_dir: data_dir()? };` 之后加：

```rust
    // 启动清理：上次更新遗留的缓存与安装目录里的 incoming 目录。
    if let Some(home) = std::env::var_os("HOME") {
        let updates_dir = update::install::updates_dir(std::path::Path::new(&home));
        let bundle = platform::current_bundle_path();
        update::install::cleanup_leftovers(&updates_dir, bundle.as_deref());
    }
```

- [ ] **Step 2: `ui/mod.rs` 新增三个编排函数（放在 `spawn_update_check` 之后）**

```rust
/// 更新缓存根目录（`~/Library/Caches/macEverything/updates`）。
pub(crate) fn update_updates_dir() -> std::path::PathBuf {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    match home {
        Some(home) => update::install::updates_dir(&home),
        None => std::env::temp_dir().join("maceverything-updates"),
    }
}

/// 跳过某版本：写共享态 + 落盘 settings.toml（失败只记日志）。
pub(crate) fn apply_skip_version(shared: &Arc<Mutex<Shared>>, ctx: &egui::Context, version: &str) {
    log::info!("跳过版本 v{version}");
    let (data_dir, file, settings_open) = {
        let mut s = lock_shared(shared);
        s.update.set_skipped_version(Some(version.to_owned()));
        s.settings.file.skipped_version = Some(version.to_owned());
        (
            s.settings.data_dir.clone(),
            s.settings.file.clone(),
            s.settings.open,
        )
    };
    if let Err(err) = crate::settings::save(&data_dir, &file) {
        log::warn!("跳过版本写盘失败: {err}");
    }
    ctx.request_repaint_of(egui::ViewportId::ROOT);
    ctx.request_repaint_of(palette_viewport_id());
    if settings_open {
        ctx.request_repaint_of(settings::viewport_id());
    }
}

/// 资格判定工作线程：只对已发现且带安装包的版本执行一次。
pub(crate) fn spawn_update_eligibility(shared: &Arc<Mutex<Shared>>, ctx: &egui::Context) {
    let (needs, size) = {
        let s = lock_shared(shared);
        let needs = s.update.needs_eligibility();
        let size = s.update.release().map(|r| r.target.size).unwrap_or(0);
        (needs, size)
    };
    if !needs {
        return;
    }
    let shared = Arc::clone(shared);
    let ctx = ctx.clone();
    let spawned = std::thread::Builder::new()
        .name("update-eligibility".to_owned())
        .spawn(move || {
            let _repaint = RepaintOnDrop(ctx.clone());
            let result = match platform::current_bundle_path() {
                None => Err(update::install::InstallBlock::NoBundle),
                Some(bundle) => {
                    let signed = platform::is_developer_id_signed_self();
                    update::install::evaluate(&update::install::SystemFs, &bundle, signed, size)
                }
            };
            {
                let mut s = lock_shared(&shared);
                s.update.set_eligibility(result);
            }
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        });
    if let Err(err) = spawned {
        log::warn!("资格判定线程启动失败: {err}");
        lock_shared(shared).update.set_eligibility(Err(update::install::InstallBlock::NoBundle));
    }
}

/// 开始下载并安装（调用方须已确认可安装）：所有阻塞操作在 `update-install` 线程。
pub(crate) fn spawn_update_download(shared: &Arc<Mutex<Shared>>, ctx: &egui::Context) {
    let release = {
        let mut s = lock_shared(shared);
        let Some(release) = s.update.release().cloned() else {
            log::warn!("开始更新:缺少安装包信息,忽略");
            return;
        };
        let Some((id, tx, cancel)) = s.update.begin_download() else {
            return;
        };
        let data_dir = s.settings.data_dir.clone();
        drop(s);
        let Some(bundle) = platform::current_bundle_path() else {
            log::warn!("开始更新:取不到当前 bundle 路径");
            lock_shared(shared).update.cancel_download();
            return;
        };
        let Some(incoming) = update::install::incoming_path(&bundle, std::process::id()) else {
            log::warn!("开始更新:无法计算 incoming 路径");
            lock_shared(shared).update.cancel_download();
            return;
        };
        let updates_dir = update_updates_dir();
        let job = update::worker::InstallJob {
            release: release.target.clone(),
            bundle,
            incoming,
            log_path: updates_dir.join("install.log"),
            updates_dir,
            expected_host: update::host_of(&update::manifest_url()).unwrap_or_default(),
            paths: client::DaemonPaths { data_dir },
        };
        ctx.request_repaint_of(egui::ViewportId::ROOT);
        let ctx_worker = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("update-install".to_owned())
            .spawn(move || {
                let _repaint = RepaintOnDrop(ctx_worker.clone());
                update::worker::run(job, id, tx, cancel);
            });
        if let Err(err) = spawned {
            log::warn!("更新安装线程启动失败: {err}");
            lock_shared(shared).update.cancel_download();
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        return;
    };
    let _ = release;
}
```

说明：`update::host_of` 在 Task 3 写成私有 `fn host_of`，这里需要它 → 把它改为 `pub fn host_of`。

- [ ] **Step 3: 编译**

```bash
cargo check -p macEverything-app 2>&1 | tail -5
```

- [ ] **Step 4: 提交**

```bash
git add crates/app/src/main.rs crates/app/src/ui/mod.rs crates/app/src/update/mod.rs
git -c user.name=modouai -c user.email="$(git config user.email)" commit -m "feat(app): 更新下载/资格/跳过接线"
```

**执行顺序（修正）**：Task 1 → 2 → 3 → 4 → 6 → 5 → 7 → 8 → 9 → 10 → 11（本任务，不引用 `update_window`）→ 12 → 15 → 13 → 14 → 16 → 17 → 18 → 19 → 20 → 21。`App::logic` 的更新事件 tick 与退出请求、托盘与设置动作在 Task 16 落地（本任务只做启动清理、下载/资格/跳过）。
---

### Task 12: 更新配色与提示条绘制件（`ui/update_tokens.rs`、`ui/update_bar.rs`）

**Files:**
- Create: `crates/app/src/ui/update_tokens.rs`
- Create: `crates/app/src/ui/update_bar.rs`
- Modify: `crates/app/src/ui/mod.rs`（声明两个子模块）

- [ ] **Step 1: 写 `ui/update_tokens.rs`（含对账测试）**

```rust
//! 应用内更新界面 token（设计 §4.4；数值真源 = 原型）。
//!
//! 与 `tokens.rs` / `window_tokens.rs` / `settings_tokens.rs` 同一纪律：绘制层
//! 不写色值；深浅两套整表由 `palette(dark)` 取。

use eframe::egui;

fn c(hex: u32) -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(
        ((hex >> 24) & 0xFF) as u8,
        ((hex >> 16) & 0xFF) as u8,
        ((hex >> 8) & 0xFF) as u8,
        (hex & 0xFF) as u8,
    )
}

/// 更新提示条与更新窗口的全套颜色。
#[derive(Clone, Copy)]
pub struct UpdatePalette {
    pub banner_fill: egui::Color32,
    pub banner_icon: egui::Color32,
    pub accent: egui::Color32,
    pub accent_hover: egui::Color32,
    pub on_accent: egui::Color32,
    pub tag_new_fill: egui::Color32,
    pub tag_new_text: egui::Color32,
    pub tag_improve_fill: egui::Color32,
    pub tag_improve_text: egui::Color32,
    pub tag_fix_fill: egui::Color32,
    pub tag_fix_text: egui::Color32,
    pub progress_track: egui::Color32,
    pub error_text: egui::Color32,
    pub warn_text: egui::Color32,
    pub warn_fill: egui::Color32,
    pub ghost_text: egui::Color32,
}

pub fn dark() -> UpdatePalette {
    UpdatePalette {
        banner_fill: c(0x7C8EFF29),
        banner_icon: c(0xA9B6FFFF),
        accent: c(0x5B6FD9FF),
        accent_hover: c(0x6C7FF2FF),
        on_accent: c(0xFFFFFFFF),
        tag_new_fill: c(0x7C8EFF29),
        tag_new_text: c(0xA9B6FFFF),
        tag_improve_fill: c(0x34C75929),
        tag_improve_text: c(0x7ED99AFF),
        tag_fix_fill: c(0xFFFFFF14),
        tag_fix_text: c(0xA2AAB4FF),
        progress_track: c(0xFFFFFF1A),
        error_text: c(0xF87171FF),
        warn_text: c(0xF0B357FF),
        warn_fill: c(0xF59E0B29),
        ghost_text: c(0x8B929AFF),
    }
}

pub fn light() -> UpdatePalette {
    UpdatePalette {
        banner_fill: c(0x4A5CC414),
        banner_icon: c(0x4A5CC4FF),
        accent: c(0x4A5CC4FF),
        accent_hover: c(0x3F50AFFF),
        on_accent: c(0xFFFFFFFF),
        tag_new_fill: c(0xEEF0FBFF),
        tag_new_text: c(0x4A5CC4FF),
        tag_improve_fill: c(0xE9F5ECFF),
        tag_improve_text: c(0x1D6B3AFF),
        tag_fix_fill: c(0xECECF0FF),
        tag_fix_text: c(0x5F6774FF),
        progress_track: c(0x00000014),
        error_text: c(0xB91C1CFF),
        warn_text: c(0xB45309FF),
        warn_fill: c(0xF59E0B1F),
        ghost_text: c(0x6B7280FF),
    }
}

pub fn palette(is_dark: bool) -> UpdatePalette {
    if is_dark {
        dark()
    } else {
        light()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 钉住：深浅两套与设计 §4.4 表逐项相等。
    #[test]
    fn update_palette_matches_spec_table() {
        let rows = [
            (dark().banner_fill, light().banner_fill, 0x7C8EFF29, 0x4A5CC414, "提示条底"),
            (dark().banner_icon, light().banner_icon, 0xA9B6FFFF, 0x4A5CC4FF, "提示条图标"),
            (dark().accent, light().accent, 0x5B6FD9FF, 0x4A5CC4FF, "主按钮底"),
            (dark().accent_hover, light().accent_hover, 0x6C7FF2FF, 0x3F50AFFF, "主按钮悬停"),
            (dark().tag_new_fill, light().tag_new_fill, 0x7C8EFF29, 0xEEF0FBFF, "新增标签底"),
            (dark().tag_new_text, light().tag_new_text, 0xA9B6FFFF, 0x4A5CC4FF, "新增标签字"),
            (dark().tag_improve_fill, light().tag_improve_fill, 0x34C75929, 0xE9F5ECFF, "改进标签底"),
            (dark().tag_improve_text, light().tag_improve_text, 0x7ED99AFF, 0x1D6B3AFF, "改进标签字"),
            (dark().tag_fix_fill, light().tag_fix_fill, 0xFFFFFF14, 0xECECF0FF, "修复标签底"),
            (dark().tag_fix_text, light().tag_fix_text, 0xA2AAB4FF, 0x5F6774FF, "修复标签字"),
            (dark().progress_track, light().progress_track, 0xFFFFFF1A, 0x00000014, "进度条轨道"),
            (dark().error_text, light().error_text, 0xF87171FF, 0xB91C1CFF, "错误文本"),
            (dark().warn_text, light().warn_text, 0xF0B357FF, 0xB45309FF, "提示块文本"),
            (dark().warn_fill, light().warn_fill, 0xF59E0B29, 0xF59E0B1F, "提示块底"),
            (dark().ghost_text, light().ghost_text, 0x8B929AFF, 0x6B7280FF, "幽灵按钮文本"),
        ];
        for (d, l, de, le, name) in rows {
            assert_eq!(d, c(de), "{name} 深色");
            assert_eq!(l, c(le), "{name} 浅色");
        }
    }
}
```

- [ ] **Step 2: 写 `ui/update_bar.rs`（含布局测试）**

```rust
//! 更新提示条绘制件：悬浮条下沿提示条（高 36）与完整窗口标题栏紧凑胶囊。
//!
//! 只做绘制与命中返回动作；状态读取与动作落地由调用方负责。

use eframe::egui;

use crate::i18n;
use crate::ui::font as ui_font;
use crate::ui::update_tokens::UpdatePalette;

/// 悬浮条下沿提示条高度。
pub const BAR_H: f32 = 36.0;
/// 标题栏胶囊高度。
pub const CHIP_H: f32 = 24.0;

/// 提示条命中动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BannerAction {
    Open,
    Skip(String),
}

/// 悬浮条提示条内部矩形（纯计算，单测钉住）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BannerLayout {
    pub icon: egui::Rect,
    pub text_left: f32,
    pub text_right: f32,
    pub action: egui::Rect,
    pub dismiss: egui::Rect,
    /// 非 × 区域（点它 = 打开更新窗口）。
    pub open: egui::Rect,
}

pub fn palette_banner_layout(rect: egui::Rect, action_w: f32, pad_x: f32) -> BannerLayout {
    let cy = rect.center().y;
    let dismiss = egui::Rect::from_center_size(
        egui::pos2(rect.right() - pad_x - 10.0, cy),
        egui::vec2(20.0, 20.0),
    );
    let action = egui::Rect::from_center_size(
        egui::pos2(dismiss.left() - 10.0 - action_w / 2.0, cy),
        egui::vec2(action_w, 24.0),
    );
    let icon = egui::Rect::from_center_size(
        egui::pos2(rect.left() + pad_x + 8.0, cy),
        egui::vec2(16.0, 16.0),
    );
    BannerLayout {
        icon,
        text_left: icon.right() + 10.0,
        text_right: action.left() - 10.0,
        action,
        dismiss,
        open: egui::Rect::from_min_max(
            rect.min,
            egui::pos2(dismiss.left(), rect.bottom()),
        ),
    }
}

/// 标题栏胶囊内部矩形（纯计算，单测钉住）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChipLayout {
    pub chip: egui::Rect,
    pub icon: egui::Rect,
    pub text_left: f32,
    pub action: egui::Rect,
    pub dismiss: egui::Rect,
}

/// 胶囊位于 `bar` 垂直居中、`gear_left` 左侧 8pt 处。
pub fn title_chip_layout(
    bar: egui::Rect,
    gear_left: f32,
    text_w: f32,
    action_label_w: f32,
) -> ChipLayout {
    let action_w = action_label_w + 16.0; // 左右各 8
    let chip_w = 8.0 + 14.0 + 6.0 + text_w + 6.0 + action_w + 4.0 + 18.0;
    let chip = egui::Rect::from_min_size(
        egui::pos2(gear_left - 8.0 - chip_w, bar.center().y - CHIP_H / 2.0),
        egui::vec2(chip_w, CHIP_H),
    );
    let cy = chip.center().y;
    let dismiss = egui::Rect::from_center_size(
        egui::pos2(chip.right() - 4.0 - 9.0, cy),
        egui::vec2(18.0, 18.0),
    );
    let action = egui::Rect::from_center_size(
        egui::pos2(dismiss.left() - 4.0 - action_w / 2.0, cy),
        egui::vec2(action_w, 20.0),
    );
    let icon = egui::Rect::from_center_size(
        egui::pos2(chip.left() + 8.0 + 7.0, cy),
        egui::vec2(14.0, 14.0),
    );
    ChipLayout {
        chip,
        icon,
        text_left: icon.right() + 6.0,
        action,
        dismiss,
    }
}

/// 文本宽度（指定基准 pt，经全局字号倍率；提示条与标题栏胶囊共用）。
pub fn text_width_at(ui: &egui::Ui, text: &str, base: f32) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), ui_font::id(base), egui::Color32::PLACEHOLDER)
        .size()
        .x
}

/// 圆内上箭头（16×16 单位坐标）。
pub fn draw_update_icon(painter: &egui::Painter, rect: egui::Rect, color: egui::Color32) {
    let stroke = egui::Stroke::new(1.6, color);
    painter.circle_stroke(rect.center(), rect.width() * 0.44, stroke);
    let c = rect.center();
    let r = rect.width() * 0.22;
    painter.line_segment([egui::pos2(c.x, c.y + r), egui::pos2(c.x, c.y - r)], stroke);
    painter.line_segment([egui::pos2(c.x - r * 0.85, c.y - r * 0.1), egui::pos2(c.x, c.y - r)], stroke);
    painter.line_segment([egui::pos2(c.x + r * 0.85, c.y - r * 0.1), egui::pos2(c.x, c.y - r)], stroke);
}

/// × 图标（用于提示条与胶囊）。
pub fn draw_close_icon(painter: &egui::Painter, rect: egui::Rect, color: egui::Color32) {
    let stroke = egui::Stroke::new(1.6, color);
    let r = rect.width() * 0.26;
    let c = rect.center();
    painter.line_segment([egui::pos2(c.x - r, c.y - r), egui::pos2(c.x + r, c.y + r)], stroke);
    painter.line_segment([egui::pos2(c.x + r, c.y - r), egui::pos2(c.x - r, c.y + r)], stroke);
}

fn paint_action(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    label: &str,
    label_pt: f32,
    radius: u8,
    up: &UpdatePalette,
    id_salt: &str,
) -> bool {
    let resp = ui.interact(
        rect,
        ui.id().with(id_salt),
        egui::Sense::click(),
    );
    let fill = if resp.is_pointer_button_down_on() || resp.hovered() {
        up.accent_hover
    } else {
        up.accent
    };
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(radius), fill);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        ui_font::id(label_pt),
        up.on_accent,
    );
    let _ = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    resp.clicked()
}

/// 悬浮条下沿提示条：占满 `panel_w` × 36，返回命中动作。
pub fn draw_palette_banner(
    ui: &mut egui::Ui,
    panel_w: f32,
    version: &str,
    up: &UpdatePalette,
    text_color: egui::Color32,
    hover_fill: egui::Color32,
    secondary_color: egui::Color32,
) -> Option<BannerAction> {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(panel_w, BAR_H), egui::Sense::hover());
    ui.painter().rect_filled(rect, 0, up.banner_fill);
    let label = i18n::s().update_action_update_now;
    let action_w = text_width_at(ui, label, 12.0) + 20.0;
    let l = palette_banner_layout(rect, action_w, 20.0);
    draw_update_icon(ui.painter(), l.icon, up.banner_icon);
    let text = i18n::format::update_available(version);
    let text_rect = egui::Rect::from_min_max(
        egui::pos2(l.text_left, rect.top()),
        egui::pos2(l.text_right.max(l.text_left), rect.bottom()),
    );
    ui.painter().with_clip_rect(text_rect).text(
        egui::pos2(l.text_left, rect.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        ui_font::id(13.0),
        text_color,
    );
    let action_clicked = paint_action(ui, l.action, label, 12.0, 6, up, "update-bar-action");
    let dismiss = ui.interact(
        l.dismiss,
        ui.id().with("update-bar-dismiss"),
        egui::Sense::click(),
    );
    if dismiss.hovered() {
        ui.painter()
            .rect_filled(l.dismiss, egui::CornerRadius::same(4), hover_fill);
    }
    draw_close_icon(ui.painter(), l.dismiss.shrink(4.0), secondary_color);
    let _ = dismiss.on_hover_cursor(egui::CursorIcon::PointingHand);
    if dismiss.clicked() {
        return Some(BannerAction::Skip(version.to_owned()));
    }
    let open = ui.interact(l.open, ui.id().with("update-bar-open"), egui::Sense::click());
    let _ = open.on_hover_cursor(egui::CursorIcon::PointingHand);
    if action_clicked || open.clicked() {
        return Some(BannerAction::Open);
    }
    None
}

- [ ] **Step 3: 布局测试（`update_bar.rs` 末尾）**

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_banner_layout_places_action_and_dismiss_at_right_edge() {
        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 100.0), egui::vec2(700.0, 36.0));
        let l = palette_banner_layout(rect, 64.0, 20.0);
        assert_eq!(l.dismiss.right(), 680.0);
        assert!((l.dismiss.center().y - 118.0).abs() < 0.01);
        assert_eq!(l.action.right(), l.dismiss.left() - 10.0);
        assert_eq!(l.action.height(), 24.0);
        assert_eq!(l.icon.left(), 20.0);
        assert_eq!(l.text_left, l.icon.right() + 10.0);
        assert!(l.text_right < l.action.left());
        assert_eq!(l.open.left(), rect.left());
        assert_eq!(l.open.right(), l.dismiss.left());
    }

    #[test]
    fn title_chip_layout_sits_left_of_gear_and_centers_in_titlebar() {
        let bar = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1080.0, 32.0));
        let gear_left = 1080.0 - 20.0 - 28.0;
        let l = title_chip_layout(bar, gear_left, 120.0, 48.0);
        assert_eq!(l.chip.right(), gear_left - 8.0);
        assert_eq!(l.chip.height(), 24.0);
        assert!((l.chip.center().y - 16.0).abs() < 0.01);
        assert_eq!(l.dismiss.right(), l.chip.right() - 4.0);
        assert!(l.action.right() <= l.dismiss.left());
        assert!(l.text_left >= l.icon.right());
        assert_eq!(l.icon.left(), l.chip.left() + 8.0);
    }
}
```

- [ ] **Step 4: `ui/mod.rs` 声明模块**

文件顶部模块声明处（`mod settings;` 附近）加：

```rust
mod update_bar;
mod update_tokens;
```

- [ ] **Step 5: 跑测试 + 提交**

```bash
cargo test -p macEverything-app ui::update_tokens:: ui::update_bar:: 2>&1 | tail -8
git add crates/app/src/ui/update_tokens.rs crates/app/src/ui/update_bar.rs crates/app/src/ui/mod.rs
git -c user.name=modouai -c user.email="$(git config user.email)" commit -m "feat(ui): 更新配色与提示条绘制件"
```

---

### Task 15（提前执行）: 更新窗口视口与原生显示

> 执行顺序提前到本处：Task 13/14 会调用 `open_update_window` 与 `apply_skip_version`；本任务创建 `ui/update_window.rs`、`open_update_window` 与平台 `show_update_window`。`apply_skip_version` 在 Task 11 已存在。

**Files:**
- Modify: `crates/app/src/platform/mod.rs`（`update_window_titles`、facade）
- Modify: `crates/app/src/platform/mac.rs`（`show_update_window`、`update_window_visible`）
- Create: `crates/app/src/ui/update_window.rs`
- Modify: `crates/app/src/ui/mod.rs`（`mod update_window;`、`open_update_window`、视口注册）

- [ ] **Step 1: 平台层 — `platform/mod.rs`**

```rust
/// 更新窗口可接受的两种原生标题（中/英，查找时同时匹配）。
pub fn update_window_titles() -> [&'static str; 2] {
    [
        crate::i18n::strings(crate::i18n::Lang::ZhHans).update_window_title,
        crate::i18n::strings(crate::i18n::Lang::En).update_window_title,
    ]
}

/// 原生居中/置前更新窗口。
pub fn show_update_window(center: bool) -> anyhow::Result<()> {
    #[cfg(target_os = "macos")]
    {
        mac::show_update_window(center)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = center;
        Err(anyhow::anyhow!("非 macOS"))
    }
}

/// 更新窗口当前原生可见性（未创建/非主线程 → None）。
pub fn update_window_visible() -> Option<bool> {
    #[cfg(target_os = "macos")]
    {
        mac::update_window_visible()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}
```

- [ ] **Step 2: 平台层 — `platform/mac.rs`**

在 `settings_visible` 之后加：

```rust
/// 更新窗口当前原生可见性（按标题回读；未创建/非主线程 → None）。
pub fn update_window_visible() -> Option<bool> {
    let mtm = MainThreadMarker::new()?;
    let root = PALETTE.with(|cell| cell.borrow().root.clone());
    find_window_by_title(mtm, root.as_deref(), &super::update_window_titles())
        .map(|w| w.isVisible())
}

/// 更新窗口原生居中/置前（与 `show_settings_window` 同模式；更新窗口不参与缩窗，
/// 无需恢复 contentSize）。
pub fn show_update_window(center: bool) -> Result<()> {
    let Some(mtm) = MainThreadMarker::new() else {
        return Err(anyhow!("show_update_window 非主线程调用"));
    };
    let root = PALETTE.with(|cell| cell.borrow().root.clone());
    let win = find_window_by_title(mtm, root.as_deref(), &super::update_window_titles())
        .ok_or_else(|| anyhow!("更新窗口未就绪(视口尚未创建)"))?;
    cancel_surface_shrink();
    let app = NSApplication::sharedApplication(mtm);
    app.activate();
    if win.isMiniaturized() {
        win.deminiaturize(None);
        log::info!("更新窗口最小化中:deminiaturize 恢复");
    }
    if center {
        let visible = screen_with_point(mtm, NSEvent::mouseLocation())
            .map(|s| s.visibleFrame())
            .unwrap_or_else(|| {
                NSScreen::mainScreen(mtm)
                    .map(|s| s.visibleFrame())
                    .unwrap_or_else(|| {
                        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1920.0, 1080.0))
                    })
            });
        let frame = win.frame();
        let origin = settings_origin(visible, frame.size.width, frame.size.height);
        win.setFrameOrigin(origin);
    }
    win.orderFrontRegardless();
    win.makeKeyWindow();
    let f = win.frame();
    log::info!(
        "更新窗口唤起:center={center} isVisible={} isKey={} frame={:.0}x{:.0}@({:.0},{:.0})",
        win.isVisible(),
        win.isKeyWindow(),
        f.size.width,
        f.size.height,
        f.origin.x,
        f.origin.y
    );
    Ok(())
}
```

- [ ] **Step 3: 写 `ui/update_window.rs`**

```rust
//! 更新窗口（deferred 视口，常驻注册，隐藏走 Visible(false)）。
//!
//! 宽 520 固定；44px 标题栏（原生交通灯浮于其上，标题居中，与设置窗同款）。
//! 窗口底/文本/卡片/控件取 `settings_tokens`，更新专属配色取 `update_tokens`。

use std::cell::RefCell;
use std::sync::{Arc, Mutex};

use eframe::egui;

use crate::i18n;
use crate::platform;
use crate::ui::font as ui_font;
use crate::ui::settings_tokens::{self as st, SettingsPalette};
use crate::ui::update_tokens::{self, UpdatePalette};
use crate::update::install::InstallBlock;
use crate::update::state::CloseResult;
use crate::update::{self, ApplyError, UpdatePhase};

use super::{apply_skip_version, lock_shared, spawn_update_download, Shared};

pub const UPDATE_W: f32 = 520.0;
pub const UPDATE_H: f32 = 500.0;
const PAD_X: f32 = 24.0;
const NOTES_MAX_H: f32 = 260.0;
const TRAFFIC_RESERVE: f32 = 80.0;

pub fn viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("update-window")
}

/// 视口 builder（常量；每 pass 传同一份）。
pub fn builder() -> egui::ViewportBuilder {
    egui::ViewportBuilder::default()
        .with_title(crate::i18n::s().update_window_title)
        .with_inner_size([UPDATE_W, UPDATE_H])
        .with_min_inner_size([UPDATE_W, UPDATE_H])
        .with_max_inner_size([UPDATE_W, UPDATE_H])
        .with_resizable(false)
        .with_title_shown(false)
        .with_titlebar_shown(false)
        .with_fullsize_content_view(true)
        .with_has_shadow(true)
        .with_visible(false)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum WindowAction {
    Install,
    Retry,
    Cancel,
    Later,
    Skip(String),
    OpenDownloadPage,
    OpenChangelog,
}

thread_local! {
    static ICON_TEX: RefCell<Option<(String, egui::TextureHandle)>> = RefCell::new(None);
}

/// 取应用图标纹理（按 bundle 路径缓存；取不到返回 None，调用方画占位块）。
fn app_icon_texture(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let bundle = platform::current_bundle_path()?;
    let key = bundle.to_string_lossy().into_owned();
    if let Some((cached_key, tex)) = ICON_TEX.with(|c| c.borrow().clone()) {
        if cached_key == key {
            return Some(tex);
        }
    }
    let rgba = platform::app_icon_rgba(&key)?;
    if rgba.len() != 64 * 64 * 4 {
        return None;
    }
    let image = egui::ColorImage::from_rgba_premultiplied([64, 64], &rgba);
    let tex = ctx.load_texture("update-app-icon", image, egui::TextureOptions::LINEAR);
    ICON_TEX.with(|c| *c.borrow_mut() = Some((key, tex.clone())));
    Some(tex)
}

fn text_width(ui: &egui::Ui, text: &str, base: f32) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), ui_font::id(base), egui::Color32::PLACEHOLDER)
        .size()
        .x
}

#[derive(Clone, Copy, PartialEq)]
enum BtnStyle {
    Primary,
    Soft,
    Ghost,
}

fn button(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    label: &str,
    style: BtnStyle,
    pal: &SettingsPalette,
    up: &UpdatePalette,
    id_salt: &str,
) -> bool {
    let resp = ui.interact(rect, ui.id().with(id_salt), egui::Sense::click());
    let (base_fill, text_color) = match style {
        BtnStyle::Primary => (up.accent, up.on_accent),
        BtnStyle::Soft => (pal.control_fill, pal.control_text),
        BtnStyle::Ghost => (egui::Color32::TRANSPARENT, up.ghost_text),
    };
    let fill = if style == BtnStyle::Ghost {
        if resp.hovered() {
            pal.control_fill
        } else {
            base_fill
        }
    } else if resp.is_pointer_button_down_on() || resp.hovered() {
        match style {
            BtnStyle::Primary => up.accent_hover,
            _ => pal.control_fill.gamma_multiply(1.5),
        }
    } else {
        base_fill
    };
    ui.painter().rect_filled(rect, egui::CornerRadius::same(7), fill);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        ui_font::id(13.0),
        text_color,
    );
    let _ = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    resp.clicked()
}

/// 视口 pass：绘制窗口并在锁外落地动作。
pub fn draw(ui: &mut egui::Ui, shared: &Arc<Mutex<Shared>>) {
    let ctx = ui.ctx().clone();
    // 隐藏期不绘制（理由同设置/根视口：避免空 pass 重新长字形图集）。
    if platform::update_window_visible() == Some(false) {
        return;
    }

    // 关闭请求（红点 / ⌘W / Esc）：下载中=取消并隐藏；校验/安装中=拒绝；其余=隐藏。
    let cmd_w = ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::W));
    let esc = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    let close_requested = ctx.input(|i| i.viewport().close_requested());
    if close_requested || cmd_w || esc {
        let result = lock_shared(shared).update.close_window();
        match result {
            CloseResult::Refused => {
                ctx.send_viewport_cmd_to(viewport_id(), egui::ViewportCommand::CancelClose);
            }
            CloseResult::Hide | CloseResult::Cancelled => {
                ctx.send_viewport_cmd_to(viewport_id(), egui::ViewportCommand::Visible(false));
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
        }
    }

    let dark = ui.visuals().dark_mode;
    let pal = st::palette(dark);
    let up = update_tokens::palette(dark);
    ui.painter()
        .rect_filled(ui.max_rect(), egui::CornerRadius::ZERO, pal.window_fill);

    // 标题栏（44）：拖拽区 + 居中标题（与设置窗同款）。
    let bar = egui::Rect::from_min_size(
        ui.max_rect().min,
        egui::vec2(ui.max_rect().width(), st::TITLEBAR_H),
    );
    let drag_rect = egui::Rect::from_min_max(
        egui::pos2(bar.left() + TRAFFIC_RESERVE, bar.top()),
        bar.max,
    );
    let drag = ui.interact(
        drag_rect,
        ui.scope_id().with("update-titlebar-drag"),
        egui::Sense::click_and_drag(),
    );
    if drag.drag_started() {
        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    ui.painter().text(
        bar.center(),
        egui::Align2::CENTER_CENTER,
        i18n::s().update_window_title,
        ui_font::id(st::TITLE_FONT),
        pal.text_primary,
    );

    // 快照（锁内复制，绘制与动作落地都在锁外）。
    let (phase, release, eligibility, open) = {
        let s = lock_shared(shared);
        (
            s.update.phase().clone(),
            s.update.release().cloned(),
            s.update.eligibility().cloned(),
            s.update.window_open(),
        )
    };
    if !open {
        return;
    }

    let body = egui::Rect::from_min_max(
        egui::pos2(
            ui.max_rect().left() + PAD_X,
            bar.bottom() + 4.0,
        ),
        egui::pos2(
            ui.max_rect().right() - PAD_X,
            ui.max_rect().bottom() - 20.0,
        ),
    );
    let mut y = body.top();
    let version = match &phase {
        UpdatePhase::Available { version }
        | UpdatePhase::Verifying { version }
        | UpdatePhase::Installing { version }
        | UpdatePhase::DownloadFailed { version, .. } => version.clone(),
        _ => release
            .as_ref()
            .map(|r| r.target.version.clone())
            .unwrap_or_default(),
    };

    // 头部：应用图标 56×56 + 标题 + 副标题
    let icon_rect = egui::Rect::from_min_size(egui::pos2(body.left(), y), egui::vec2(56.0, 56.0));
    if let Some(tex) = app_icon_texture(&ctx) {
        ui.painter().image(
            tex.id(),
            icon_rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
    } else {
        ui.painter()
            .rect_filled(icon_rect, egui::CornerRadius::same(12), up.accent);
    }
    let title = i18n::format::update_available(&version);
    let meta = release
        .as_ref()
        .map(|r| i18n::format::release_meta(&r.target.date, r.target.size))
        .unwrap_or_default();
    ui.painter().text(
        egui::pos2(icon_rect.right() + 14.0, y + 18.0),
        egui::Align2::LEFT_CENTER,
        &title,
        ui_font::id(17.0),
        pal.text_primary,
    );
    ui.painter().text(
        egui::pos2(icon_rect.right() + 14.0, y + 38.0),
        egui::Align2::LEFT_CENTER,
        &meta,
        ui_font::id(12.0),
        pal.text_secondary,
    );
    y += 56.0 + 14.0;

    // 更新说明卡（高自适应，上限 260，超出滚动）
    let newer = release
        .as_ref()
        .map(|r| r.newer.as_slice())
        .unwrap_or(&[]);
    if !newer.is_empty() {
        let card_rect = egui::Rect::from_min_size(
            egui::pos2(body.left(), y),
            egui::vec2(body.width(), NOTES_MAX_H),
        );
        ui.painter()
            .rect_filled(card_rect, egui::CornerRadius::same(10), pal.card_fill);
        let mut child = ui.new_child(
            egui::UiBuilder::new().max_rect(card_rect.shrink2(egui::vec2(16.0, 14.0))),
        );
        egui::ScrollArea::vertical()
            .id_salt("update-notes")
            .max_height(NOTES_MAX_H - 28.0)
            .show(&mut child, |ui| {
                for (gi, rel) in newer.iter().enumerate() {
                    if gi > 0 {
                        ui.add_space(8.0);
                        let r = ui.available_rect_before_wrap();
                        ui.painter().rect_filled(
                            egui::Rect::from_min_size(r.min, egui::vec2(r.width(), 1.0)),
                            0,
                            pal.divider,
                        );
                        ui.add_space(9.0);
                    }
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!("v{}", rel.version))
                                .font(ui_font::id(13.0))
                                .color(pal.text_primary)
                                .strong(),
                        );
                        if !rel.date.is_empty() {
                            ui.label(
                                egui::RichText::new(&rel.date)
                                    .font(ui_font::id(11.5))
                                    .color(pal.text_secondary),
                            );
                        }
                    });
                    ui.add_space(4.0);
                    let items = rel.notes.for_lang(matches!(i18n::lang(), i18n::Lang::En));
                    for item in items {
                        ui.horizontal(|ui| {
                            if let Some(tag) = update::note_tag_text(item.tag) {
                                let (bg, fg) = match item.tag {
                                    update::NoteTag::New => (up.tag_new_fill, up.tag_new_text),
                                    update::NoteTag::Improve => {
                                        (up.tag_improve_fill, up.tag_improve_text)
                                    }
                                    update::NoteTag::Fix => (up.tag_fix_fill, up.tag_fix_text),
                                    update::NoteTag::Other => (up.tag_fix_fill, up.tag_fix_text),
                                };
                                egui::Frame::new()
                                    .fill(bg)
                                    .corner_radius(egui::CornerRadius::same(5))
                                    .inner_margin(egui::Margin::symmetric(6, 1))
                                    .show(ui, |ui| {
                                        ui.label(
                                            egui::RichText::new(tag)
                                                .font(ui_font::id(11.0))
                                                .color(fg),
                                        );
                                    });
                                ui.add_space(2.0);
                            }
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&item.text)
                                        .font(ui_font::id(13.0))
                                        .color(pal.text_primary),
                                )
                                .wrap(),
                            );
                        });
                        ui.add_space(4.0);
                    }
                }
            });
        y += NOTES_MAX_H + 12.0;
    }

    // 链接行
    let link_label = i18n::s().update_link_changelog;
    let link_w = text_width(ui, link_label, 12.0) + 14.0;
    let link_rect = egui::Rect::from_min_size(egui::pos2(body.left(), y), egui::vec2(link_w, 18.0));
    let link = ui.interact(link_rect, ui.id().with("update-changelog"), egui::Sense::click());
    let link_color = if link.hovered() {
        pal.text_primary
    } else {
        pal.text_secondary
    };
    ui.painter().text(
        link_rect.left_center(),
        egui::Align2::LEFT_CENTER,
        format!("{link_label} ↗"),
        ui_font::id(12.0),
        link_color,
    );
    let underline_y = link_rect.bottom() - 2.0;
    ui.painter().line_segment(
        [
            egui::pos2(link_rect.left(), underline_y),
            egui::pos2(link_rect.right(), underline_y),
        ],
        egui::Stroke::new(1.0, link_color.gamma_multiply(0.6)),
    );
    let mut actions: Vec<WindowAction> = Vec::new();
    if link.clicked() {
        actions.push(WindowAction::OpenChangelog);
    }
    y += 18.0 + 12.0;

    // 状态区 + 按钮区（底部对齐）
    let actions_y = body.bottom() - 28.0;
    let btn_h = 28.0;
    let mut draw_buttons = |ui: &mut egui::Ui,
                            y_buttons: f32,
                            defs: &[(&str, BtnStyle, bool, WindowAction)]| {
        let mut x_right = body.right();
        for (label, style, left, action) in defs {
            let w = text_width(ui, label, 13.0) + 24.0;
            let rect = if *left {
                let r = egui::Rect::from_min_size(
                    egui::pos2(body.left() - 6.0, y_buttons),
                    egui::vec2(w, btn_h),
                );
                r
            } else {
                let r = egui::Rect::from_min_size(
                    egui::pos2(x_right - w, y_buttons),
                    egui::vec2(w, btn_h),
                );
                x_right = r.left() - 8.0;
                r
            };
            if button(ui, rect, label, *style, &pal, &up, label) {
                actions.push(action.clone());
            }
            if *left {
                // 左侧按钮之后不再排右侧
            }
        }
        let _ = &mut x_right;
    };

    match &phase {
        UpdatePhase::Downloading { received, total } => {
            // 进度条（高 6）+ 文案行 + 取消
            let ratio = if *total > 0 {
                (*received as f32 / *total as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let track = egui::Rect::from_min_size(
                egui::pos2(body.left(), actions_y - 42.0),
                egui::vec2(body.width(), 6.0),
            );
            ui.painter()
                .rect_filled(track, egui::CornerRadius::same(3), up.progress_track);
            if ratio > 0.0 {
                let fill = egui::Rect::from_min_size(
                    track.min,
                    egui::vec2(track.width() * ratio, track.height()),
                );
                ui.painter()
                    .rect_filled(fill, egui::CornerRadius::same(3), up.accent);
            }
            let pct = (ratio * 100.0).round() as u32;
            ui.painter().text(
                egui::pos2(track.left(), track.bottom() + 12.0),
                egui::Align2::LEFT_CENTER,
                i18n::format::download_progress_bytes(*received, *total),
                ui_font::id(12.0),
                pal.text_secondary,
            );
            ui.painter().text(
                egui::pos2(track.right(), track.bottom() + 12.0),
                egui::Align2::RIGHT_CENTER,
                format!("{pct}%"),
                ui_font::id(12.0),
                pal.text_secondary,
            );
            draw_buttons(ui, actions_y, &[("", BtnStyle::Soft, false, WindowAction::Cancel)]);
            // 用「取消」文案覆盖：见下方说明
        }
        UpdatePhase::Verifying { .. } | UpdatePhase::Installing { .. } => {
            let text = if matches!(phase, UpdatePhase::Verifying { .. }) {
                i18n::s().update_status_verifying
            } else {
                i18n::s().update_status_installing
            };
            ui.painter().text(
                egui::pos2(body.center().x, actions_y + btn_h / 2.0),
                egui::Align2::CENTER_CENTER,
                text,
                ui_font::id(13.0),
                pal.text_secondary,
            );
        }
        UpdatePhase::DownloadFailed { reason, .. } => {
            ui.painter().text(
                egui::pos2(body.left(), actions_y - 18.0),
                egui::Align2::LEFT_CENTER,
                update::apply_error_text(*reason),
                ui_font::id(12.0),
                up.error_text,
            );
            let skip_label = i18n::s().update_btn_skip;
            let later_label = i18n::s().update_btn_later;
            let retry_label = i18n::s().update_btn_retry;
            draw_buttons(
                ui,
                actions_y,
                &[
                    (skip_label, BtnStyle::Ghost, true, WindowAction::Skip(version.clone())),
                    (retry_label, BtnStyle::Primary, false, WindowAction::Retry),
                    (later_label, BtnStyle::Soft, false, WindowAction::Later),
                ],
            );
        }
        _ => {
            // Available / 其他：按安装资格决定主动作
            let blocked = match &eligibility {
                Some(Err(block)) => Some(*block),
                Some(Ok(())) => None,
                None => None,
            };
            if let Some(block) = blocked {
                let notice = update::install_block_text(block);
                let note_rect = egui::Rect::from_min_max(
                    egui::pos2(body.left(), actions_y - 56.0),
                    egui::pos2(body.right(), actions_y - 8.0),
                );
                ui.painter()
                    .rect_filled(note_rect, egui::CornerRadius::same(7), up.warn_fill);
                let wrap_w = note_rect.width() - 20.0;
                let galley = ui.painter().layout(
                    notice.to_owned(),
                    ui_font::id(12.0),
                    up.warn_text,
                    wrap_w,
                );
                ui.painter().with_clip_rect(note_rect).galley(
                    galley,
                    egui::pos2(note_rect.left() + 10.0, note_rect.top() + 7.0),
                    up.warn_text,
                );
            }
            let skip_label = i18n::s().update_btn_skip;
            let later_label = i18n::s().update_btn_later;
            if release.is_none() {
                // 旧清单：无安装包信息，只保留前往下载与稍后提醒
                let download_label = i18n::s().update_action_download;
                draw_buttons(
                    ui,
                    actions_y,
                    &[
                        (download_label, BtnStyle::Primary, false, WindowAction::OpenDownloadPage),
                        (later_label, BtnStyle::Soft, false, WindowAction::Later),
                    ],
                );
            } else if blocked.is_some() {
                let download_label = i18n::s().update_action_download;
                draw_buttons(
                    ui,
                    actions_y,
                    &[
                        (skip_label, BtnStyle::Ghost, true, WindowAction::Skip(version.clone())),
                        (download_label, BtnStyle::Primary, false, WindowAction::OpenDownloadPage),
                        (later_label, BtnStyle::Soft, false, WindowAction::Later),
                    ],
                );
            } else {
                let install_label = i18n::s().update_btn_install;
                draw_buttons(
                    ui,
                    actions_y,
                    &[
                        (skip_label, BtnStyle::Ghost, true, WindowAction::Skip(version.clone())),
                        (install_label, BtnStyle::Primary, false, WindowAction::Install),
                        (later_label, BtnStyle::Soft, false, WindowAction::Later),
                    ],
                );
            }
        }
    }

    // 窗口内 1px 描边
    ui.painter().rect_stroke(
        ui.max_rect(),
        egui::CornerRadius::same(12),
        egui::Stroke::new(1.0, pal.window_stroke),
        egui::StrokeKind::Inside,
    );

    for action in actions {
        apply_action(shared, &ctx, action);
    }
}
```

修正两处笔误（执行时按此写）：
1. 下载中的按钮应以「取消」文案调用：`let cancel_label = i18n::s().update_btn_cancel; draw_buttons(ui, actions_y, &[(cancel_label, BtnStyle::Soft, false, WindowAction::Cancel)]);`。
2. 闭包 `draw_buttons` 右对齐时 `x_right` 每项更新即可；左侧按钮（`left = true`）放在 `body.left() - 6.0`（幽灵按钮文字在 body 内缩进），右侧依调用顺序从右往左排（先传主动作、再传稍后提醒）。
3. 资格判定尚未返回（`eligibility.is_none()` 且 `release.is_some()`）时按钮不可点（设计 §4.2「待下载（资格判定中）三个按钮禁用」）：在 `_ =>` 分支的 `if let Some(block) = blocked` 判断之后加一个 `pending` 分支，用同样的 `draw_buttons` 画出三个按钮但把 `button()` 的命中禁用。实现：给 `draw_buttons` 增加 `enabled: bool` 参数，`enabled == false` 时只画按钮（按禁用色 `gamma_multiply(0.5)`）不注册 `ui.interact` 点击，即：

```rust
let pending = eligibility.is_none() && release.is_some();
if pending {
    let skip_label = i18n::s().update_btn_skip;
    let later_label = i18n::s().update_btn_later;
    let install_label = i18n::s().update_btn_install;
    draw_disabled_buttons(
        ui,
        actions_y,
        &[
            (skip_label, BtnStyle::Ghost, true),
            (install_label, BtnStyle::Primary, false),
            (later_label, BtnStyle::Soft, false),
        ],
    );
}
```

其中 `draw_disabled_buttons` 复用与 `draw_buttons` 相同的排版逻辑，仅把 `button()` 换成 `paint_button(ui, rect, label, style, pal, up, false)`（`enabled=false` 的 `paint_button`：填充与文字 `gamma_multiply(0.5)`，不注册点击）。这一步与 `if blocked.is_some() { ... } else { ... }` 互斥：先判断 `pending`，否则走 `blocked` / 可选安装的按钮组。

随后追加动作落地与窗口隐藏：

```rust
fn apply_action(shared: &Arc<Mutex<Shared>>, ctx: &egui::Context, action: WindowAction) {
    match action {
        WindowAction::Install | WindowAction::Retry => spawn_update_download(shared, ctx),
        WindowAction::Cancel => {
            lock_shared(shared).update.cancel_download();
            ctx.request_repaint_of(viewport_id());
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        WindowAction::Later => hide_window(shared, ctx),
        WindowAction::Skip(version) => {
            apply_skip_version(shared, ctx, &version);
            hide_window(shared, ctx);
        }
        WindowAction::OpenDownloadPage => {
            if let Err(err) = update::open_download_page() {
                log::warn!("打开下载页失败: {err}");
            }
        }
        WindowAction::OpenChangelog => {
            if let Err(err) = update::open_changelog() {
                log::warn!("打开更新日志失败: {err}");
            }
        }
    }
}

fn hide_window(shared: &Arc<Mutex<Shared>>, ctx: &egui::Context) {
    lock_shared(shared).update.hide_window();
    ctx.send_viewport_cmd_to(viewport_id(), egui::ViewportCommand::Visible(false));
    ctx.request_repaint_of(egui::ViewportId::ROOT);
}
```

注意：`update::open_changelog` 与 `update::changelog_page` 需在 `update/mod.rs` 加上（Task 3 一并写入）：

```rust
/// 官网更新日志页（按指定界面语言）。
pub fn changelog_page(lang: crate::i18n::Lang) -> &'static str {
    match lang {
        crate::i18n::Lang::ZhHans => "https://maceverything.modouai.dev/changelog/",
        crate::i18n::Lang::En => "https://maceverything.modouai.dev/en/changelog/",
    }
}

/// 用默认浏览器打开更新日志；失败返回可读错误（调用方只记日志）。
pub fn open_changelog() -> Result<(), String> {
    open_url(changelog_page(crate::i18n::lang()))
}
```

同时 `update/mod.rs` 的 `fetch_and_evaluate` 使用的 `host_of` 需要公开（Task 11 使用）：

```rust
pub fn host_of(url: &str) -> Option<String> { ... }
```

- [ ] **Step 4: `ui/mod.rs` — `open_update_window` 与视口注册**

1. 顶部模块声明加 `mod update_window;`（与 `mod update_bar; mod update_tokens;` 并列）。
2. 在 `open_settings` 之后加：

```rust
/// 打开更新窗口：置开窗态、触发资格判定（一次）、原生居中/置前。
fn open_update_window(shared: &Arc<Mutex<Shared>>, ctx: &egui::Context) {
    let (was_open, center) = {
        let mut s = lock_shared(shared);
        let was_open = s.update.window_open();
        s.update.open_window();
        (was_open, !was_open)
    };
    spawn_update_eligibility(shared, ctx);
    if let Err(err) = platform::show_update_window(center) {
        log::warn!("更新窗口原生定位/置前失败,退回 egui 命令:{err}");
        ctx.send_viewport_cmd_to(
            update_window::viewport_id(),
            egui::ViewportCommand::Visible(true),
        );
        ctx.send_viewport_cmd_to(update_window::viewport_id(), egui::ViewportCommand::Focus);
    }
    ctx.request_repaint_of(update_window::viewport_id());
    ctx.request_repaint_of(egui::ViewportId::ROOT);
    log::info!(
        "打开更新窗口(此前{};{})",
        if was_open { "已打开" } else { "隐藏" },
        if center { "首次居中" } else { "保持位置/置前" }
    );
}
```

3. `App::ui` 里设置视口注册（`ctx.show_viewport_deferred(settings::viewport_id(), ...)`）之后加：

```rust
        // 更新窗口第五视口:常驻注册(deferred;与设置同模式,隐藏走 Visible(false))。
        let shared = Arc::clone(&self.shared);
        ctx.show_viewport_deferred(
            update_window::viewport_id(),
            update_window::builder(),
            move |ui, _class| update_window::draw(ui, &shared),
        );
```

- [ ] **Step 5: 编译 + 提交**

```bash
cargo check -p macEverything-app 2>&1 | tail -15
git add crates/app/src/ui/update_window.rs crates/app/src/ui/mod.rs crates/app/src/platform/mod.rs crates/app/src/platform/mac.rs crates/app/src/update/mod.rs
git -c user.name=modouai -c user.email="$(git config user.email)" commit -m "feat(ui): 更新窗口视口与原生显示"
```

---

### Task 13: 悬浮条下沿提示条（`ui/palette.rs`）

**Files:**
- Modify: `crates/app/src/ui/palette.rs`
- Modify: `crates/app/src/ui/mod.rs`（`draw_palette` 设置 banner 状态并消费新动作）

- [ ] **Step 1: `palette.rs` 状态与动作**

1. `PaletteState` 结构体加字段（放在 `pub input: String,` 附近）：

```rust
    /// 下沿更新提示条显示的版本号（`None` = 不显示；每帧由 `draw_palette` 写入）。
    pub update_banner: Option<String>,
```

`PaletteState::new` 初始化加 `update_banner: None,`。
2. `pub enum Action` 加：

```rust
    /// 点击下沿更新提示条（非 × 区域）：打开更新窗口。
    UpdateOpen,
    /// 点击提示条 ×：跳过该版本。
    UpdateSkip(String),
```

- [ ] **Step 2: `palette.rs` 在页脚之后绘制提示条**

在 `draw()` 中，`let mut btn_full = ...` 等局部变量声明处加：

```rust
        let mut banner_action: Option<update_bar::BannerAction> = None;
```

把 `draw_footer(ui, has_query, total, &t);` 之后（仍在面板布局闭包内、`input_resp` 之前）追加：

```rust
                // —— 更新提示条（面板下沿、最底一条，高 36；页脚下方）——
                if let Some(version) = self.update_banner.clone() {
                    let sep = ui.available_rect_before_wrap();
                    ui.painter().rect_filled(
                        egui::Rect::from_min_size(
                            sep.min,
                            egui::vec2(panel_w - 2.0, tk::DIVIDER_H),
                        ),
                        0,
                        t.divider,
                    );
                    ui.add_space(tk::DIVIDER_H);
                    let up = update_tokens::palette(ui.visuals().dark_mode);
                    let pal = crate::ui::settings_tokens::palette(ui.visuals().dark_mode);
                    banner_action = update_bar::draw_palette_banner(
                        ui,
                        panel_w,
                        &version,
                        &up,
                        pal.text_primary,
                        pal.control_fill,
                        pal.text_secondary,
                    );
                }
```

在文件顶部 `use` 区补：

```rust
use crate::ui::update_bar;
use crate::ui::update_tokens;
```

3. 在键位动作块（`let mut action = None; ...` 计算完、`if self.pending_row_open { ... }` 之后）把提示条动作合入：

```rust
        // 提示条动作优先级低于键位动作（同帧两者都有时按用户最后一次意图取键位）。
        if action.is_none() {
            match banner_action {
                Some(update_bar::BannerAction::Open) => action = Some(Action::UpdateOpen),
                Some(update_bar::BannerAction::Skip(version)) => {
                    action = Some(Action::UpdateSkip(version))
                }
                None => {}
            }
        }
```

- [ ] **Step 3: `ui/mod.rs` 的 `draw_palette` 接线**

1. 在 `let action = s.palette.draw(ui);` 之前设置提示条状态：

```rust
    // 下沿更新提示条：仅 Available 且未被跳过时显示。
    let banner = s.update.hint_version().map(str::to_owned);
    s.palette.update_banner = banner;
```

2. `match action { ... }` 新增两个分支（放在 `Some(palette::Action::FullWindow)` 之前）：

```rust
        Some(palette::Action::UpdateOpen) => {
            log::info!("悬浮条:点击更新提示条,打开更新窗口");
            hide_palette_state(&mut s);
            send_palette_hide(&ctx, "打开更新窗口");
            drop(s);
            platform::sync_blur(
                false,
                palette::PANEL_RADIUS_F64,
                palette::MASCOT_STRIP as f64,
                0.0,
            );
            open_update_window(shared, &ctx);
            return;
        }
        Some(palette::Action::UpdateSkip(version)) => {
            drop(s);
            apply_skip_version(shared, &ctx, &version);
            return;
        }
```

（`send_palette_hide` 与 `hide_palette_state` 均为本文件既有函数，参数口径同 `Action::Hide` 分支。若 `send_palette_hide` 内部已调用 `hide_palette_state`，则按其实际签名调整，保留「隐藏状态 + 发 Visible(false)」的效果即可。）

- [ ] **Step 4: 测试（`palette.rs` 测试模块追加）**

```rust
    /// 下沿提示条：有 banner 时面板自然高恰好增加「分隔线 1 + 提示条 36」。
    #[test]
    fn update_banner_adds_bottom_strip_to_panel_height() {
        let ctx = egui::Context::default();
        let mut st = PaletteState::new_for_test(
            ctx.clone(),
            DaemonPaths {
                data_dir: std::path::PathBuf::from("/tmp/mce-probe"),
            },
            egui::ViewportId::ROOT,
            None,
        );
        for _ in 0..2 {
            probe_frame(&ctx, &mut st, vec![]);
        }
        let base = st.natural_h;
        assert_eq!(base, 176.0, "空态自然高 176");

        st.update_banner = Some("2.9.0".into());
        probe_frame(&ctx, &mut st, vec![]);
        assert!(
            (st.natural_h - (base + 1.0 + update_bar::BAR_H)).abs() < 0.5,
            "有提示条时自然高 +37：base={base} got={}",
            st.natural_h
        );

        st.update_banner = None;
        probe_frame(&ctx, &mut st, vec![]);
        assert!(
            (st.natural_h - base).abs() < 0.5,
            "无提示条回到原高：got={}",
            st.natural_h
        );
    }
```

- [ ] **Step 5: 编译 + 提交**

```bash
cargo test -p macEverything-app ui::palette:: 2>&1 | tail -8
git add crates/app/src/ui/palette.rs crates/app/src/ui/mod.rs
git -c user.name=modouai -c user.email="$(git config user.email)" commit -m "feat(ui): 悬浮条下沿更新提示条"
```

---

### Task 14: 完整窗口标题栏胶囊（`ui/results.rs`）

**Files:**
- Modify: `crates/app/src/ui/results.rs`
- Modify: `crates/app/src/ui/mod.rs`（`App::ui` 设置 banner 状态并消费请求位）

- [ ] **Step 1: `ResultsState` 请求位**

`ResultsState` 结构体（有 `pub settings_requested: bool,` 的位置）加：

```rust
    /// 标题栏更新胶囊点击：请求打开更新窗口（由 App::ui 统一消费）。
    pub update_requested: bool,
    /// 标题栏更新胶囊 ×：请求跳过该版本。
    pub update_skip_requested: Option<String>,
    /// 本帧标题栏胶囊显示的版本号（`None` = 不显示；App::ui 每帧写入）。
    pub update_banner: Option<String>,
```

`ResultsState::new` 初始化 `update_requested: false, update_skip_requested: None, update_banner: None,`。
在 `take_settings_request` 之后加：

```rust
    pub fn take_update_request(&mut self) -> bool {
        std::mem::take(&mut self.update_requested)
    }

    pub fn take_update_skip_request(&mut self) -> Option<String> {
        self.update_skip_requested.take()
    }
```

- [ ] **Step 2: 改 `draw_titlebar` 返回动作结构**

把 `fn draw_titlebar(ui, palette) -> bool` 改为：

```rust
/// 标题栏动作。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct TitlebarAction {
    settings: bool,
    update_open: bool,
    update_skip: Option<String>,
}

/// 标题栏(§3.1/§3.3):左侧 80px 留给原生交通灯(不绘制内容),右端齿轮按钮,
/// 齿轮左侧为更新提示胶囊(有新版时);其余区域为窗口拖拽区。
fn draw_titlebar(
    ui: &mut egui::Ui,
    palette: &FullWindowPalette,
    update_version: Option<&str>,
) -> TitlebarAction {
    let bar = ui.max_rect();
    let gear = egui::Rect::from_min_size(
        egui::pos2(
            bar.right() - window_tokens::TITLEBAR_PAD_X - window_tokens::GEAR_SIZE,
            bar.top() + (window_tokens::TITLEBAR_H - window_tokens::GEAR_SIZE) / 2.0,
        ),
        egui::Vec2::splat(window_tokens::GEAR_SIZE),
    );

    let mut action = TitlebarAction::default();

    // 更新提示胶囊（标题栏右侧、齿轮左侧）
    let mut drag_right = gear.left();
    if let Some(version) = update_version {
        let up = crate::ui::update_tokens::palette(ui.visuals().dark_mode);
        let label = crate::i18n::s().update_action_update_now;
        let text = crate::i18n::format::update_available(version);
        let text_w = crate::ui::update_bar::note_text_width(ui, &text);
        let action_w = crate::ui::update_bar::note_text_width(ui, label);
        let l = crate::ui::update_bar::title_chip_layout(bar, gear.left(), text_w, action_w);
        drag_right = l.chip.left();
        ui.painter().rect_filled(
            l.chip,
            egui::CornerRadius::same(6),
            up.banner_fill,
        );
        crate::ui::update_bar::draw_update_icon(ui.painter(), l.icon, up.banner_icon);
        let text_rect = egui::Rect::from_min_max(
            egui::pos2(l.text_left, l.chip.top()),
            egui::pos2(l.action.left() - 6.0, l.chip.bottom()),
        );
        ui.painter().with_clip_rect(text_rect).text(
            egui::pos2(l.text_left, l.chip.center().y),
            egui::Align2::LEFT_CENTER,
            &text,
            crate::ui::font::id(12.0),
            palette.file_name,
        );
        // 动作按钮（20 高）
        let btn = ui.interact(l.action, ui.scope_id().with("results-update-action"), egui::Sense::click());
        let btn_fill = if btn.is_pointer_button_down_on() || btn.hovered() {
            up.accent_hover
        } else {
            up.accent
        };
        ui.painter().rect_filled(l.action, egui::CornerRadius::same(5), btn_fill);
        ui.painter().text(
            l.action.center(),
            egui::Align2::CENTER_CENTER,
            label,
            crate::ui::font::id(11.5),
            up.on_accent,
        );
        let _ = btn.on_hover_cursor(egui::CursorIcon::PointingHand);
        // ×
        let dismiss = ui.interact(l.dismiss, ui.scope_id().with("results-update-dismiss"), egui::Sense::click());
        if dismiss.hovered() {
            ui.painter().rect_filled(
                l.dismiss,
                egui::CornerRadius::same(4),
                palette.title_hover_fill,
            );
        }
        crate::ui::update_bar::draw_close_icon(
            ui.painter(),
            l.dismiss.shrink(3.0),
            palette.total_text_secondary(),
        );
        let _ = dismiss.on_hover_cursor(egui::CursorIcon::PointingHand);
        if dismiss.clicked() {
            action.update_skip = Some(version.to_owned());
        }
        // 文本+按钮区（除 × 外）点击 = 打开更新窗口；用独立命中框避免与 × 冲突
        let open_rect = egui::Rect::from_min_max(
            l.chip.min,
            egui::pos2(l.dismiss.left(), l.chip.bottom()),
        );
        let open = ui.interact(open_rect, ui.scope_id().with("results-update-open"), egui::Sense::click());
        let _ = open.on_hover_cursor(egui::CursorIcon::PointingHand);
        if btn.clicked() || open.clicked() {
            action.update_open = true;
        }
    }

    // 拖拽区 = 交通灯预留区之后到（胶囊或齿轮）左缘。
    let drag_rect = egui::Rect::from_min_max(
        egui::pos2(
            bar.left() + window_tokens::TRAFFIC_LIGHTS_RESERVE,
            bar.top(),
        ),
        egui::pos2(drag_right, bar.bottom()),
    );
    ...
    // （其余原样：drag 交互、齿轮交互、悬停底、绘制图标、tooltip）
    action.settings = gear.on_hover_text(i18n::s().settings_tooltip).clicked();
    action
}
```

说明：
- `note_text_width` 需在 `ui/update_bar.rs` 导出（把 `text_width` 改名公开）：

```rust
/// 文本宽度（按全局字号倍率；标题栏胶囊与提示条共用）。
pub fn note_text_width(ui: &egui::Ui, text: &str) -> f32 {
    text_width(ui, text, 0.0).max(0.0) // 见下
}
```

不对——字体尺寸不同（12pt vs 11.5pt）。改为导出通用函数：

```rust
/// 文本宽度（指定基准 pt，经全局字号倍率）。
pub fn text_width_at(ui: &egui::Ui, text: &str, base: f32) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), ui_font::id(base), egui::Color32::PLACEHOLDER)
        .size()
        .x
}
```

`draw_titlebar` 中改用 `update_bar::text_width_at(ui, &text, 12.0)` 与 `update_bar::text_width_at(ui, label, 11.5)`。
- `palette.total_text_secondary()` 不存在 —— 直接用 `crate::ui::settings_tokens::palette(ui.visuals().dark_mode).text_secondary` 作为 × 颜色。
- 调用点（`results.rs` 约 620 行）改为：

```rust
        let update_banner = self.update_banner.clone();
        let titlebar = egui::Panel::top("results-titlebar")
            .exact_size(window_tokens::TITLEBAR_H)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(palette.window_fill))
            .show(ui, |ui| draw_titlebar(ui, &palette, update_banner.as_deref()));
        if titlebar.inner.settings {
            self.settings_requested = true;
            log::info!("标题栏齿轮点击:请求打开设置窗口");
        }
        if titlebar.inner.update_open {
            self.update_requested = true;
            log::info!("标题栏更新胶囊点击:请求打开更新窗口");
        }
        if let Some(version) = titlebar.inner.update_skip {
            self.update_skip_requested = Some(version);
            log::info!("标题栏更新胶囊 ×:请求跳过 v{version}");
        }
```

同时把 `results.rs` 中现有的标题栏测试 `gear_click_sets_and_take_consumes_settings_request` 适配新返回类型（只改 `draw_titlebar` 调用处断言或保持其走整窗绘制不动即可；若测试直接调用 `draw_titlebar`，按 `TitlebarAction` 字段读取）。

- [ ] **Step 3: `ui/mod.rs` 的 `App::ui` 接线**

`App::ui` 中：

```rust
        if platform::root_visible() != Some(false) {
            let mut s = self.shared();
            let Shared {
                palette,
                results,
                update,
                ..
            } = &mut *s;
            let banner = update.hint_version().map(str::to_owned);
            palette.update_banner = banner.clone();
            results.update_banner = banner;
            results.draw(ui, frame, palette.icons_mut());
        }

        // 齿轮点击只置请求位(results 绘制内不重入共享锁);锁释放后统一开窗。
        let settings_requested = self.shared().results.take_settings_request();
        if settings_requested {
            log::info!("齿轮:打开设置窗口");
            open_settings(&self.shared, &ctx);
        }
        let update_requested = self.shared().results.take_update_request();
        if update_requested {
            log::info!("标题栏更新胶囊:打开更新窗口");
            open_update_window(&self.shared, &ctx);
        }
        if let Some(version) = self.shared().results.take_update_skip_request() {
            apply_skip_version(&self.shared, &ctx, &version);
        }
```

注意：`draw_palette` 里也设置了 `s.palette.update_banner`（Task 13），两边都写同一值，无冲突。

- [ ] **Step 4: 跑测试 + 提交**

```bash
cargo test -p macEverything-app ui::results:: 2>&1 | tail -8
git add crates/app/src/ui/results.rs crates/app/src/ui/mod.rs crates/app/src/ui/update_bar.rs
git -c user.name=modouai -c user.email="$(git config user.email)" commit -m "feat(ui): 完整窗口标题栏更新胶囊"
```

---

### Task 16: 托盘动作、设置页关于行与退出请求接线

**Files:**
- Modify: `crates/app/src/ui/mod.rs`（`drain_tray` 的 `UpdateAction`、`App::logic` 更新段）
- Modify: `crates/app/src/ui/settings.rs`（`OpenUpdatePage` → 打开更新窗口；移除 `apply_update_page` 与 `UpdateError::OpenFailed`）
- Modify: `crates/app/src/ui/settings_view.rs`（关于行状态/按钮；`draw_about_group` 去掉 `version_error`）
- Modify: `crates/app/src/i18n/catalog.rs`（删 `update_open_failed`）

- [ ] **Step 1: 托盘动作（`ui/mod.rs` 的 `drain_tray`）**

把 `TrayMsg::UpdateAction` 分支替换为：

```rust
                TrayMsg::UpdateAction => {
                    let phase = { self.shared().update.phase().clone() };
                    match phase {
                        UpdatePhase::Available { .. }
                        | UpdatePhase::DownloadFailed { .. }
                        | UpdatePhase::Downloading { .. } => {
                            log::info!("托盘:打开更新窗口");
                            open_update_window(&self.shared, ctx);
                        }
                        UpdatePhase::Checking
                        | UpdatePhase::Verifying { .. }
                        | UpdatePhase::Installing { .. } => {
                            log::debug!("托盘:更新检查或安装进行中,忽略点击");
                        }
                        _ => {
                            log::info!("托盘:检查更新");
                            spawn_update_check(&self.shared, ctx);
                            if self.shared().settings.open {
                                ctx.request_repaint_of(settings::viewport_id());
                            }
                        }
                    }
                }
```

- [ ] **Step 2: `App::logic` 更新段（`ui/mod.rs`）**

把现有：

```rust
        let (phase, changed, settings_open) = {
            let mut s = self.shared();
            let changed = s.update.tick();
            (s.update.phase().clone(), changed, s.settings.open)
        };
        if changed {
            log::info!("更新状态: {phase:?}");
            if settings_open {
                ctx.request_repaint_of(settings::viewport_id());
            }
        }
        if let Some(tray) = &mut self.tray {
            tray.sync_update(phase);
        }
```

替换为：

```rust
        let (phase, changed, settings_open, update_open) = {
            let mut s = self.shared();
            let changed = s.update.tick();
            (
                s.update.phase().clone(),
                changed,
                s.settings.open,
                s.update.window_open(),
            )
        };
        if changed {
            log::info!("更新状态: {phase:?}");
            if settings_open {
                ctx.request_repaint_of(settings::viewport_id());
            }
            if update_open {
                ctx.request_repaint_of(update_window::viewport_id());
            }
        }
        if let Some(tray) = &mut self.tray {
            tray.sync_update(phase);
        }
        // 安装完成：走托盘退出同一条干净退出路径（工作线程已完成原子交换）。
        let exit_for_update = self.shared().update.take_exit_requested();
        if exit_for_update {
            log::info!("更新:安装完成,退出 App 以重新启动");
            self.window_size.flush(&self.paths.data_dir);
            self.quitting = true;
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
```

- [ ] **Step 3: 设置页（`ui/settings.rs` / `ui/settings_view.rs` / catalog）**

1. `ui/settings.rs`：
   - `SettingsAction::OpenUpdatePage => super::open_update_window(shared, ctx),`
   - 删除 `fn apply_update_page(...)`。
   - `enum UpdateError` 去掉 `OpenFailed` 与对应 `text()` 分支（只留 `SaveFailed`）。
   - `clear_update_error(kind)` 保留（只有 `SaveFailed` 一个取值）；`set_update_error` 保留。
   - 测试更新：`grep -n 'OpenFailed' crates/app/src/ui/settings.rs` 逐个处理——把 `auto_check_result_updates_file_and_error` 里涉及 OpenFailed 的断言删掉（只保留 `set_check_updates_result(false, Some(UpdateError::SaveFailed))` 的断言），删除测试 `update_error_clears_only_its_own_kind`。
2. `ui/settings_view.rs`：
   - `draw_about_group` 去掉 `version_error` 变量，Version 行的 `error: None`、`with_extra(extra_for(false, extra_h))`。
   - `draw_version_row`：状态色 match 增加 `UpdatePhase::DownloadFailed { .. }` 归 `palette.error_text`（现有 `_ => text_secondary` 之上加分支）；按钮动作 match 改为：

```rust
        actions.push(match phase {
            UpdatePhase::Available { .. } | UpdatePhase::DownloadFailed { .. } => {
                SettingsAction::OpenUpdatePage
            }
            _ => SettingsAction::CheckUpdate,
        });
```

   - `draw_update_button`：`let primary = matches!(phase, UpdatePhase::Available { .. } | UpdatePhase::DownloadFailed { .. });`
   - 测试 `update_action_button_emits_phase_specific_action` 保持断言（`OpenUpdatePage` 名称未变），并可追加 `DownloadFailed` 情形断言同样产出 `OpenUpdatePage`。
3. `i18n/catalog.rs`：删除 `update_open_failed` 一行。

- [ ] **Step 4: 跑测试**

```bash
cargo test -p macEverything-app ui::settings:: 2>&1 | tail -8
cargo test -p macEverything-app ui::settings_view:: 2>&1 | tail -8
cargo test -p macEverything-app 2>&1 | tail -5
```

- [ ] **Step 5: 提交**

```bash
git add crates/app/src/ui/mod.rs crates/app/src/ui/settings.rs crates/app/src/ui/settings_view.rs crates/app/src/i18n/catalog.rs
git -c user.name=modouai -c user.email="$(git config user.email)" commit -m "feat(ui): 托盘与设置页入口打开更新窗口"
```

---

### Task 17: `scripts/release.sh`

**Files:**
- Modify: `scripts/release.sh`

- [ ] **Step 1: staple 后重打分发 ZIP**

在 `xcrun staple validate "$APP"` 与 `spctl` 之后（第 93 行 `spctl` 下一行）插入：

```bash
# 2b) 公证 staple 完成后重打分发 ZIP（带 stapled 票据），并出 .zip.sha256
rm -f "$ZIP" "$ZIP.sha256"
ditto -c -k --keepParent "$APP" "$ZIP"
shasum -a 256 "$ZIP" | tee "$ZIP.sha256"
```

- [ ] **Step 2: DMG 公证完成后做 25 MiB 检查 + 打印清单条目**

在 `# 5) 摘要` 之前插入：

```bash
# 4b) Cloudflare Pages 单文件上限 25 MiB（DMG 与 ZIP 任一超限即失败）。
# 超限时迁移到 R2（Pages Function + R2 binding，URL 不变），见 docs/development.md。
PAGES_LIMIT=$((25 * 1024 * 1024))
for artifact in "$DMG" "$ZIP"; do
  size="$(stat -f%z "$artifact")"
  if (( size > PAGES_LIMIT )); then
    echo "错误: $(basename "$artifact") ${size} 字节超过 Cloudflare Pages 单文件上限 25 MiB" >&2
    exit 1
  fi
done
```

在最终 `echo "== 完成 =="` 之前追加：

```bash
# 清单条目（站点仓 version.json releases[0] 所需字段；更新说明另行手工填写）
ZIP_SHA="$(awk '{print $1}' "$ZIP.sha256")"
ZIP_SIZE="$(stat -f%z "$ZIP")"
echo "== 清单条目（站点仓 version.json releases[0]） =="
cat <<EOF
{
  "version": "${VERSION}",
  "size": ${ZIP_SIZE},
  "sha256": "${ZIP_SHA}",
  "url": "https://maceverything.modouai.dev/downloads/macEverything-${VERSION}.zip"
}
EOF
```

- [ ] **Step 3: 验证脚本语法**

```bash
bash -n scripts/release.sh && echo OK
```

- [ ] **Step 4: 提交**

```bash
git add scripts/release.sh
git -c user.name=modouai -c user.email="$(git config user.email)" commit -m "build(release): 重打分发 ZIP、25 MiB 检查与清单信息输出"
```
---

> 以下 Task 18–20 在站点仓 `/Users/zhaoyh/project/macEverything-site` 操作（单独提交）。

### Task 18: 站点仓 — `version.json` v2 与下载计数

**Files（站点仓）:**
- Modify: `version.json`
- Modify: `functions/downloads/[[path]].js`
- Modify: `PRIVACY.md`

- [ ] **Step 1: `version.json` 改为 v2（先用 2.8.3 的现有 ZIP 数据占位，发 2.9.0 时替换）**

```json
{
  "version": "2.8.3",
  "releases": [
    {
      "version": "2.8.3",
      "date": "2026-12-08",
      "size": 18329896,
      "sha256": "08f3b5e59b518c6e11d50735a71250612059c9a9a5f10139f648dbc8e482cb52",
      "url": "https://maceverything.modouai.dev/downloads/macEverything-2.8.3.zip",
      "min_macos": "13.0",
      "notes": {
        "zh": [{ "tag": "improve", "text": "优化磁盘读写性能。" }],
        "en": [{ "tag": "improve", "text": "Improved disk I/O performance." }]
      }
    }
  ]
}
```

（2.8.3 的英文更新说明以站点 `en/changelog/` 对应条目为准，执行时抄写一致。）

- [ ] **Step 2: `functions/downloads/[[path]].js` — App 内下载单列 `upd:*`**

整个文件替换为：

```js
// 下载计数：浏览器下载记 dl:*（口径不变），App 内更新下载记 upd:*（UA 为
// macEverything/<版本>，不含 Macintosh），两类分开保持 dl 可比。
// Function 路由先于静态资源执行，每请求必经——边缘缓存不影响计数。
// 只计 GET 且 .dmg/.zip（HEAD 探测不计数）。Range 头在 Pages 管道中不可见、
// 分块响应由自定义域名的边缘缓存层在 Function 之后切片（Function 只看到 200），
// 故分块无法在本层过滤。计数走 waitUntil 异步落 D1（原子自增），不拖慢下载；
// 无 D1 绑定时静默降级。国家/地区键 cc 由边缘从请求 IP 解析
// (request.cf.country)，仅落聚合计数，原始 IP 不进任何存储；cf 缺失记 unknown。
export async function onRequest(context) {
  const { request, env, waitUntil, next } = context;
  const url = new URL(request.url);
  const name = url.pathname.split("/").pop() || "";
  const ua = request.headers.get("user-agent") || "";
  const isApp = /macEverything\/\d+\.\d+\.\d+/.test(ua);
  const isMacBrowser = !isApp && /Macintosh/i.test(ua);
  const countable =
    request.method === "GET" &&
    /\.(dmg|zip)$/i.test(name) &&
    !request.headers.has("range") &&
    (isMacBrowser || isApp) &&
    !!env.STATS_DB;
  if (countable) {
    const day = new Date().toISOString().slice(0, 10);
    const cc = request.cf?.country || "unknown";
    const stmt = env.STATS_DB.prepare(
      "INSERT INTO counters(key, n) VALUES(?1, 1) ON CONFLICT(key) DO UPDATE SET n = n + 1"
    );
    const prefix = isApp ? "upd" : "dl";
    waitUntil(
      Promise.allSettled([
        stmt.bind(`${prefix}:${name}`).run(),
        stmt.bind(`${prefix}:total:${day}`).run(),
        stmt.bind(`${prefix}:cc:${cc}:${day}`).run(),
      ])
    );
  }
  return next(); // 安装包本体由静态资源层返回
}
```

- [ ] **Step 3: 站点仓 `PRIVACY.md` 同步联网说明**

把「唯一的联网行为是检查新版本」相关句子改为「应用联网只有两件事：检查新版本（读取 version.json）与用户点击更新后下载安装包；都不含设备或用户标识符」。

- [ ] **Step 4: 本地校验脚本语法与清单**

```bash
cd /Users/zhaoyh/project/macEverything-site
node --check 'functions/downloads/[[path]].js' && echo JS-OK
python3 -c "import json;d=json.load(open('version.json'));assert d['releases'][0]['version']==d['version'];print('JSON-OK')"
mkdir -p downloads && cp /Users/zhaoyh/project/macEverything/release/macEverything-2.8.3.zip downloads/
```

- [ ] **Step 5: 提交（站点仓）**

```bash
git add version.json 'functions/downloads/[[path]].js' PRIVACY.md
git -c user.name=modouai -c user.email="$(git config user.email)" commit -m "feat(site): 版本清单 v2 与 App 内更新下载计数"
```

---

### Task 19: 站点仓 — `scripts/check_seo.py` 清单校验

**Files（站点仓）:**
- Modify: `scripts/check_seo.py`

- [ ] **Step 1: 加 helper 与新校验函数**

文件顶部 `import` 区加 `import hashlib`（若未导入）。在 `check_version_manifest` 之后插入：

```python
VALID_NOTE_TAGS = {"new", "improve", "fix"}
MAX_RELEASES = 5
RELEASE_URL_PREFIX = "https://maceverything.modouai.dev/downloads/"


def _version_key(v: str) -> tuple[int, int, int]:
    parts = v.split(".")
    return (int(parts[0]), int(parts[1]), int(parts[2]))


def _changelog_note_count(site_dir: Path, lang: str, version: str) -> int | None:
    """更新日志页该版本的 <li> 条数；页面或版本段不存在返回 None。"""
    page = site_dir / ("en/changelog/index.html" if lang == "en" else "changelog/index.html")
    if not page.exists():
        return None
    html = page.read_text(encoding="utf-8")
    anchor = version.replace(".", "-")
    m = re.search(
        r'<section[^>]*id="v' + re.escape(anchor) + r'"[\s\S]*?</section>', html
    )
    if not m:
        return None
    return len(re.findall(r"<li\b", m.group(0)))


def check_releases_manifest(
    site_dir: Path, version: str, errors: list[str], skip_download: bool
) -> None:
    """v2 清单校验：降序、条数、url/sha256/size、说明非空与更新日志页条目数一致。"""
    manifest = site_dir / "version.json"
    if not manifest.exists():
        return
    try:
        data = json.loads(manifest.read_text(encoding="utf-8"))
    except (OSError, UnicodeDecodeError, json.JSONDecodeError):
        return
    releases = data.get("releases")
    if releases is None:
        return  # 旧格式：兼容
    if not isinstance(releases, list) or not releases:
        errors.append(f"{manifest}: releases must be a non-empty array")
        return
    if len(releases) > MAX_RELEASES:
        errors.append(f"{manifest}: releases has {len(releases)} entries (max {MAX_RELEASES})")
    prev = None
    for rel in releases:
        if not isinstance(rel, dict):
            errors.append(f"{manifest}: release entry must be an object")
            continue
        rv = rel.get("version")
        if not isinstance(rv, str) or not re.fullmatch(r"\d+\.\d+\.\d+", rv):
            errors.append(f"{manifest}: release version {rv!r} invalid")
            continue
        if prev is not None and _version_key(rv) >= _version_key(prev):
            errors.append(f"{manifest}: releases not strictly descending at {rv}")
        prev = rv
        size = rel.get("size")
        if not isinstance(size, int) or isinstance(size, bool) or size <= 0:
            errors.append(f"{manifest}: release {rv} size invalid")
        sha = rel.get("sha256")
        if not isinstance(sha, str) or not re.fullmatch(r"[0-9a-fA-F]{64}", sha):
            errors.append(f"{manifest}: release {rv} sha256 invalid")
        url = rel.get("url")
        expected_url = f"{RELEASE_URL_PREFIX}macEverything-{rv}.zip"
        if url != expected_url:
            errors.append(f"{manifest}: release {rv} url {url!r} != {expected_url!r}")
        min_os = rel.get("min_macos")
        if min_os is not None and (
            not isinstance(min_os, str) or not re.fullmatch(r"\d+\.\d+(\.\d+)?", min_os)
        ):
            errors.append(f"{manifest}: release {rv} min_macos {min_os!r} invalid")
        notes = rel.get("notes")
        if not isinstance(notes, dict):
            errors.append(f"{manifest}: release {rv} notes missing")
            continue
        for lang in ("zh", "en"):
            items = notes.get(lang)
            if not isinstance(items, list) or not items:
                errors.append(f"{manifest}: release {rv} notes.{lang} must be a non-empty array")
                continue
            for item in items:
                if (
                    not isinstance(item, dict)
                    or not isinstance(item.get("text"), str)
                    or not item["text"].strip()
                ):
                    errors.append(f"{manifest}: release {rv} notes.{lang} has invalid item")
                elif item.get("tag") not in VALID_NOTE_TAGS:
                    errors.append(
                        f"{manifest}: release {rv} notes.{lang} tag {item.get('tag')!r} invalid"
                    )
    if releases and isinstance(releases[0], dict) and releases[0].get("version") != version:
        errors.append(f"{manifest}: releases[0].version != {version!r}")
    if not releases or not isinstance(releases[0], dict):
        return
    newest = releases[0]
    # 最新条目的说明条数与更新日志页该版本对齐
    for lang in ("zh", "en"):
        items = (newest.get("notes") or {}).get(lang)
        count = _changelog_note_count(site_dir, lang, version)
        if isinstance(items, list) and count is not None and count != len(items):
            errors.append(
                f"{manifest}: notes.{lang} has {len(items)} items but changelog page has {count} (v{version})"
            )
    # 最新条目的 ZIP 存在且 size / sha256 相符
    zip_path = site_dir / "downloads" / f"macEverything-{version}.zip"
    if skip_download:
        return
    if not zip_path.exists():
        errors.append(f"ZIP missing: {zip_path}")
        return
    actual_size = zip_path.stat().st_size
    if actual_size != newest.get("size"):
        errors.append(
            f"{manifest}: size {newest.get('size')} != {actual_size} ({zip_path.name})"
        )
    digest = hashlib.sha256(zip_path.read_bytes()).hexdigest()
    if digest != str(newest.get("sha256", "")).lower():
        errors.append(f"{manifest}: sha256 mismatch for {zip_path.name}")
```

- [ ] **Step 2: 接入 `check_version`**

在 `check_version` 中 `check_version_manifest(site_dir, version, errors)` 之后加：

```python
    check_releases_manifest(site_dir, version, errors, skip_download)
```

- [ ] **Step 3: 跑校验**

```bash
cd /Users/zhaoyh/project/macEverything-site
python3 scripts/check_seo.py
```

期望：`SEO check passed`。再做两次突变验证：
- 临时把 `version.json` 的 `sha256` 改一位 → 应报 `sha256 mismatch`；
- 临时把 `notes.zh` 删掉一条 → 应报条目数与 changelog 不一致；
验证后还原。

- [ ] **Step 4: 提交（站点仓）**

```bash
git add scripts/check_seo.py
git -c user.name=modouai -c user.email="$(git config user.email)" commit -m "feat(site): check_seo 校验版本清单 v2"
```

---

### Task 20: 文档同步

**Files（应用仓）:**
- Modify: `docs/usage.md`、`PRIVACY.md`、`SECURITY.md`、`README.md`、`README.zh-CN.md`、`docs/development.md`、`docs/architecture.md`、`CLAUDE.md`

- [ ] **Step 1: `docs/usage.md` 更新章节**

把现有三条（约 132–136 行）替换为：

```markdown
- App 启动时静默检查一次官网版本清单，常驻后每 24 小时复查；设置 → 关于 →「启动时自动检查更新」可关闭。
- 发现新版本时，悬浮条下沿与完整窗口标题栏（设置齿轮左侧）显示提示条；「×」= 跳过此版本（`settings.toml` 的 `skipped_version`），出了更新版本会重新提示。托盘「有新版本 vX.Y.Z — 立即更新」与设置页「立即更新」打开同一更新窗口。
- 更新窗口显示所有比当前版本新的版本说明（新增 / 改进 / 修复，中英文随界面语言）、版本日期与大小；点「下载并安装」后依次下载、校验 SHA-256 与代码签名（同一 Team ID）、停引擎、替换应用包并自动重启，期间约 3–5 秒不可用。
- 下载中关窗等同取消；「稍后提醒」只关窗，提示条仍在。引擎停不掉、安装包校验失败时旧版本不受影响，可重试。
- 应用不在可写位置（非管理员账户的「应用程序」、从磁盘映像或外置卷运行、开发构建）时，按钮变为「前往下载」打开官网下载页。
- 联网只有两种请求：检查版本的 `GET /version.json` 与点击更新后的 `GET /downloads/<文件>.zip`，UA 均为 `macEverything/<版本>`，不含设备或用户标识（服务端仅按版本号聚合计数）。检查失败静默降级、不影响搜索。
```

- [ ] **Step 2: 隐私与安全声明**

`PRIVACY.md` 第二条改为：

```markdown
- 应用联网只有两件事：检查新版本（读取 `version.json`）与用户点击更新后下载安装包；两者都不含设备或用户标识符
```

`SECURITY.md`「已知设计说明」最后一条改为：

```markdown
- 应用联网只有两件事：检查新版本（读取 `version.json`）与用户点击更新后下载安装包；下载的安装包在安装前校验 SHA-256 与代码签名（须与当前应用同一 Team ID）
```

- [ ] **Step 3: `docs/development.md`「发布」段追加**

在现有发布条目之后追加：

```markdown
- 分发 ZIP：`release.sh` 在 App staple 后用 stapled 的 App 重打 `release/macEverything-<version>.zip`（带 `.zip.sha256`），供应用内更新使用。
- 站点仓发版：把 DMG、ZIP 与 `.sha256` 复制到站点仓 `downloads/`；在 `version.json` 的 `releases` 顶部加条目（`version`、`date`、`size`、`sha256`、`url`、可选 `min_macos`、中英文 `notes`），保留最近 5 条；顶层 `version` 与 `releases[0].version` 一致。提高 `LSMinimumSystemVersion` 时同步填 `min_macos`。`python3 scripts/check_seo.py` 校验清单与文件一致。
- 25 MiB 上限：Cloudflare Pages 单文件上限 25 MiB（不随计划放宽），`release.sh` 超限即失败。超限时迁移到 R2：站点 `wrangler.toml` 加 `[[r2_buckets]]`，`functions/downloads/[[path]].js` 改为从 R2 流式读取（补 HEAD、Range/206、404）；下载 URL 不变，应用与清单无需改动。
- 更新验收：`MACEEVERYTHING_UPDATE_URL=https://<host>/version.json cargo run -p macEverything-app` 可指向测试清单；应用内安装只在 Developer ID 签名且位于可写位置的 `.app` 上可用。
```

- [ ] **Step 4: `docs/architecture.md` 与 `CLAUDE.md`**

- `docs/architecture.md`：在 `app` 模块说明中补一句「应用内更新：`update/`（清单 v2、状态机、安装资格、worker）+ `platform/mac_update.rs`（下载、SHA-256、签名校验、原子交换）+ `ui/update_window.rs`；发现新版本后在悬浮条下沿与完整窗口标题栏提示，下载校验后原子换包并重启」。
- `CLAUDE.md`「发版流程」第 3 步后补：「`release.sh` 同时产出带 `.zip.sha256` 的 ZIP 并检查 25 MiB 上限；把 DMG/ZIP 复制到站点仓 `downloads/`，在 `version.json` 的 `releases` 顶部加条目（含中英文 `notes`），跑 `python3 scripts/check_seo.py`」。

- [ ] **Step 5: README（中英）**

`README.zh-CN.md` / `README.md`：功能列表里「发现新版本」升级为「应用内更新」（发现新版本后在悬浮条与完整窗口提示，一键下载安装并重启）；`app` crate 说明中的「检查更新」改为「应用内更新」。

- [ ] **Step 6: 站点仓文档**

- `macEverything-site/docs/update-check-design.md` 顶部加一段：

```markdown
> **2026-12-14 修订（in-app-update）**：本设计的四条非目标——自动下载 DMG、自动替换/安装 App、展示更新说明、不弹窗之外的新窗口——已被应用内更新设计取代（应用仓 `docs/superpowers/specs/2026-12-14-in-app-update-design.md`）。`version.json` 升级为 v2（新增 `releases`），下载计数新增 `upd:*` 与 `dl:*` 分开。其余约束（版本号比较、同主机、失败静默降级、隐私承诺）不变。
```

- `macEverything-site/README.md`「版本来源」段补：`version.json` 为 v2，含 `releases`（最近 5 条）与中英文 `notes`，由 `check_seo.py` 对照更新日志页与 ZIP 校验。

- [ ] **Step 7: 提交**

```bash
git add docs/usage.md PRIVACY.md SECURITY.md README.md README.zh-CN.md docs/development.md docs/architecture.md CLAUDE.md
git -c user.name=modouai -c user.email="$(git config user.email)" commit -m "docs: 应用内更新行为、隐私与发布流程"
cd /Users/zhaoyh/project/macEverything-site && git add README.md docs/update-check-design.md && git -c user.name=modouai -c user.email="$(git config user.email)" commit -m "docs: 应用内更新修订说明与发版说明"
```

---

### Task 21: 三门禁与实机验收

**Files:** 无新文件；必要时修复前面任务遗留问题

- [ ] **Step 1: 三门禁**

```bash
cd <实现 worktree 根目录>
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

任一失败先修复再继续。

- [ ] **Step 2: 出 Developer ID 包**

```bash
bash scripts/bundle.sh   # 开发包（ad-hoc，应用内安装应显示「开发构建不支持应用内更新」）
SIGN="$(security find-identity -v -p codesigning | sed -n 's/.*"\(Developer ID Application: [^"]*\)".*/\1/p' | head -1)"
MACEEVERYTHING_SIGN_IDENTITY="$SIGN" bash scripts/bundle.sh
cp -R release/macEverything.app /tmp/mce-final.app
```

- [ ] **Step 3: 实机冒烟（隔离数据目录）**

按 `docs/development.md` 的实机冒烟约定，用签名包与测试清单验证（不碰真实站点线上 `version.json`；可用同一站点路径下的测试文件，验收后删除）：

1. 清单 v2 测试条目指向一个已签名的 2.9.1 测试 ZIP（版本号临时改为 2.9.1 打出的签名包，`ditto -c -k --keepParent` 压缩，写 sha256/size 到测试清单）。
2. `MACEEVERYTHING_UPDATE_URL=<测试清单 URL>` 启动签名 2.9.0 包（装入 `/Applications/macEverything.app`），确认：
   - 悬浮条下沿出现提示条「发现新版本 v2.9.1」+「立即更新」+ ×；完整窗口标题栏齿轮左侧出现紧凑胶囊；
   - 托盘项为「有新版本 v2.9.1 — 立即更新」，设置 → 关于版本行状态与按钮同步；
   - 点 × → 提示条消失，重启 App 后仍不出现（`settings.toml` 有 `skipped_version`）；
   - 手动删除 `skipped_version` 后重启，点提示条 → 更新窗口打开（居中），说明、日期、大小、标签、链接齐全；
   - 点「下载并安装」：窗口显示进度条与百分比；托盘显示「正在下载更新 N%」；
   - 下载完成后自动停引擎、换包、退出并重启；重启后为 2.9.1，`/Applications/macEverything.app` 为新包，无 `.macEverything-incoming-*` 残留，登录项、辅助功能授权保留，引擎自动拉起且索引直接可用（搜索有结果）。
   - 再测一次取消：重新放测试清单触发下载，下载进行中关窗 → 窗口消失、状态回「有新版本」，重新打开窗口可再次下载（无残留半截 zip 被复用）。
   - 中断恢复：在 helper 等待窗口 `pkill -f mce-update-helper`（App 仍运行）→ App 不受影响，磁盘仍是旧包；或在交换完成后、重启前强杀 App → 磁盘已是新包，下次手动/登录启动即是新版本。
   - 回退路径：把签名包复制到 `/Volumes`（挂载 DMG 从卷内运行）或跑 ad-hoc 开发包 → 更新窗口显示原因提示且主按钮为「前往下载」。
3. 回退与失败路径抽查：
   - 改掉清单 sha256 → 窗口显示「安装包校验失败」，可重试；
   - 断网点击 → 显示「下载失败，请检查网络后重试」；
   - 删除某个 `releases[0]` 字段或改坏版本号 → 检查失败静默，托盘不提示。
4. 隐藏态零帧：新版本可用但未下载时，全隐 30s 后 `ps`/CPU 无周期活动（无新增排帧）。

- [ ] **Step 4: 修复发现的问题**

把冒烟中发现的问题作为独立提交修复（附测试），重跑三门禁。

- [ ] **Step 5: 清理测试残留**

删除测试用的站点文件（如创建了测试清单/测试 ZIP）、`/tmp/mce-*` 临时目录与 `/Applications` 里的测试版本（或装回正式版）。

- [ ] **Step 6: 提交收尾**

```bash
git add -A
git -c user.name=modouai -c user.email="$(git config user.email)" commit -m "chore: 应用内更新验收收尾"
```
