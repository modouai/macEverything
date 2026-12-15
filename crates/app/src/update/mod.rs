//! 发现新版本：检查状态机、网络/UI 桥接与清单 v2 入口。
//!
//! 清单解析/校验/判定纯逻辑在 [`manifest`]；检查状态机与平台交互逻辑
//! （网络抓取由 `platform::fetch_url_bytes` 注入，UI 由 `ui::spawn_update_check` 驱动）
//! 暂驻本模块，因此可直接单测。

pub mod install;
pub mod manifest;
pub mod state;
pub mod worker;

#[allow(unused_imports)] // 下载/安装流程（后续任务）消费这些类型
pub use state::{ApplyError, UpdateEvent, UpdateEventKind, UpdatePhase, UpdateState, WATCHDOG};

#[allow(unused_imports)] // 更新窗口与下载流程（后续任务）消费这些类型
pub use manifest::{
    evaluate, AvailableRelease, CheckOutcome, NoteItem, NoteTag, Notes, Release, Version,
};

use std::time::Duration;

/// 官网版本清单（单一固定地址；开发可用环境变量覆盖）。
pub const MANIFEST_URL: &str = "https://maceverything.modouai.dev/version.json";
/// 当前编译版本（与 Cargo.toml / CFBundleShortVersionString 同一真源）。
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
/// 请求超时。
///
/// 不变量：平台侧抓取的总等待上限为 `REQUEST_TIMEOUT + 2s`（12 秒），必须小于
/// [`WATCHDOG`]；否则合法的慢请求会在结果返回前被看门狗判超时并丢弃。
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// 响应体上限。
pub const MAX_BODY: usize = 64 * 1024;
/// 下载包字节上限（与清单校验一致）。
#[allow(dead_code)] // 下载流程（后续任务）消费
pub const MAX_PACKAGE_BYTES: u64 = manifest::MAX_PACKAGE_BYTES;
/// 下载无进度超时：连续这么久没有新字节即判超时。
#[allow(dead_code)] // 下载流程（后续任务）消费
pub const NO_PROGRESS_TIMEOUT: Duration = Duration::from_secs(60);

/// 挂机期定时自动检查间隔。
///
/// 启动检查只覆盖一次；常驻形态此后靠本间隔重查。到点时重读
/// `settings.toml` 的 `check_updates`（运行中关闭即时生效），
/// Checking 期到点由 [`UpdateState::begin`] 的防重入闸吞掉。
pub const AUTO_CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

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
pub fn host_of(url: &str) -> Option<String> {
    manifest::url_host(url)
}

/// 清单地址（开发覆盖：`MACEEVERYTHING_UPDATE_URL`）。
pub fn manifest_url() -> String {
    std::env::var("MACEEVERYTHING_UPDATE_URL").unwrap_or_else(|_| MANIFEST_URL.to_owned())
}

/// 官网下载页（按指定界面语言）。
pub fn download_page(lang: crate::i18n::Lang) -> &'static str {
    match lang {
        crate::i18n::Lang::ZhHans => "https://maceverything.modouai.dev/#download",
        crate::i18n::Lang::En => "https://maceverything.modouai.dev/en/#download",
    }
}

/// 用默认浏览器打开官网下载页；失败返回可读错误（调用方决定是否显示）。
pub fn open_download_page() -> Result<(), String> {
    open_url(download_page(crate::i18n::lang()))
}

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

/// 官网首页（版本行「官网」链接指向这里）。
pub const WEBSITE_URL: &str = "https://maceverything.modouai.dev/";

/// 用默认浏览器打开官网首页；失败只记日志（链接点击属非关键路径）。
pub fn open_website() -> Result<(), String> {
    open_url(WEBSITE_URL)
}

/// GitHub 仓库（「关于」页标星引导的按钮目标）。
pub const STAR_URL: &str = "https://github.com/modouai/macEverything";

/// 用默认浏览器打开仓库页；失败返回可读错误（调用方只记日志，非关键路径）。
pub fn open_star_page() -> Result<(), String> {
    open_url(STAR_URL)
}

fn open_url(url: &'static str) -> Result<(), String> {
    log::info!("打开网页: {url}");
    match std::process::Command::new("open").arg(url).spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || match child.wait() {
                Ok(st) if !st.success() => log::warn!("open 退出异常({st}):{url}"),
                Ok(_) => {}
                Err(err) => log::warn!("等待 open 退出失败: {err}"),
            });
            Ok(())
        }
        Err(err) => Err(format!("启动 open 失败: {err}")),
    }
}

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
#[allow(dead_code)] // 更新窗口（后续任务）消费
pub fn apply_error_text(err: ApplyError) -> &'static str {
    let s = crate::i18n::s();
    match err {
        // 用户取消正常会回到 Available；此处仅作兜底文案。
        ApplyError::Cancelled => s.update_status_failed_apply,
        ApplyError::Interrupted => s.update_reason_interrupted,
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
#[allow(dead_code)] // 更新窗口（后续任务）消费
pub fn install_block_text(block: install::InstallBlock) -> &'static str {
    use install::InstallBlock as B;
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
#[allow(dead_code)] // 更新窗口（后续任务）消费
pub fn note_tag_text(tag: NoteTag) -> Option<&'static str> {
    let s = crate::i18n::s();
    match tag {
        NoteTag::New => Some(s.update_note_new),
        NoteTag::Improve => Some(s.update_note_improve),
        NoteTag::Fix => Some(s.update_note_fix),
        NoteTag::Other => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 钉住：定时自动检查间隔 = 24h（防手滑改成秒/分级对官网疯狂请求）。
    #[test]
    fn auto_check_interval_is_daily() {
        assert_eq!(AUTO_CHECK_INTERVAL, std::time::Duration::from_secs(86_400));
    }

    #[test]
    fn current_version_is_parseable() {
        assert!(Version::parse(CURRENT_VERSION).is_ok());
    }

    #[test]
    fn labels_cover_all_phases_in_both_languages() {
        use crate::i18n::{with_lang, Lang};

        fn available() -> UpdatePhase {
            UpdatePhase::Available {
                version: "2.4.0".into(),
            }
        }

        with_lang(Lang::ZhHans, || {
            // 状态说明：五个阶段全覆盖。
            assert_eq!(status_text(&UpdatePhase::Idle), "尚未检查");
            assert_eq!(status_text(&UpdatePhase::Checking), "正在检查…");
            assert_eq!(status_text(&UpdatePhase::UpToDate), "已是最新版本");
            assert_eq!(status_text(&available()), "发现新版本 v2.4.0");
            assert_eq!(status_text(&UpdatePhase::Failed), "检查失败，请稍后重试");

            // 行内动作：五个阶段全覆盖。
            assert_eq!(action_text(&UpdatePhase::Idle), "检查更新");
            assert_eq!(action_text(&UpdatePhase::Checking), "检查更新");
            assert_eq!(action_text(&UpdatePhase::UpToDate), "检查更新");
            assert_eq!(action_text(&available()), "立即更新");
            assert_eq!(action_text(&UpdatePhase::Failed), "检查更新");

            // 可点性：仅检查中禁用。
            assert!(action_enabled(&UpdatePhase::Idle));
            assert!(!action_enabled(&UpdatePhase::Checking));
            assert!(action_enabled(&UpdatePhase::UpToDate));
            assert!(action_enabled(&available()));
            assert!(action_enabled(&UpdatePhase::Failed));

            // 托盘文案：五个阶段全覆盖。
            assert_eq!(tray_text(&UpdatePhase::Idle), "检查更新…");
            assert_eq!(tray_text(&UpdatePhase::Checking), "检查中…");
            assert_eq!(tray_text(&UpdatePhase::UpToDate), "检查更新…");
            assert_eq!(tray_text(&available()), "有新版本 v2.4.0 — 立即更新");
            assert_eq!(tray_text(&UpdatePhase::Failed), "检查更新…");

            let downloading = UpdatePhase::Downloading {
                received: 470,
                total: 1000,
            };
            assert_eq!(status_text(&downloading), "正在下载更新 47%");
            assert_eq!(action_text(&downloading), "查看进度");
            assert!(action_enabled(&downloading));
            assert_eq!(tray_text(&downloading), "正在下载更新 47%");
            assert!(tray_enabled(&downloading));

            let verifying = UpdatePhase::Verifying {
                version: "2.4.0".into(),
            };
            assert_eq!(status_text(&verifying), "正在校验更新包…");
            assert_eq!(action_text(&verifying), "安装中…");
            assert!(!action_enabled(&verifying));
            assert!(!tray_enabled(&verifying));

            let installing = UpdatePhase::Installing {
                version: "2.4.0".into(),
            };
            assert_eq!(status_text(&installing), "正在安装更新…");
            assert_eq!(tray_text(&installing), "正在安装更新…");
            assert!(!tray_enabled(&installing));

            let failed = UpdatePhase::DownloadFailed {
                version: "2.4.0".into(),
                reason: ApplyError::Network,
            };
            assert_eq!(status_text(&failed), "更新失败，请稍后重试");
            assert_eq!(action_text(&failed), "立即更新");
            assert!(action_enabled(&failed));
            assert_eq!(tray_text(&failed), "有新版本 v2.4.0 — 立即更新");
            assert_eq!(
                apply_error_text(ApplyError::Network),
                "下载失败，请检查网络后重试"
            );
            assert_eq!(note_tag_text(NoteTag::New), Some("新增"));
            assert_eq!(note_tag_text(NoteTag::Other), None);

            assert!(tray_enabled(&UpdatePhase::Idle));
            assert!(!tray_enabled(&UpdatePhase::Checking));
            assert!(tray_enabled(&UpdatePhase::UpToDate));
            assert!(tray_enabled(&available()));
            assert!(tray_enabled(&UpdatePhase::Failed));
        });

        with_lang(Lang::En, || {
            assert_eq!(status_text(&UpdatePhase::Idle), "Not checked yet");
            assert_eq!(status_text(&UpdatePhase::Checking), "Checking…");
            assert_eq!(status_text(&UpdatePhase::UpToDate), "You're up to date");
            assert_eq!(status_text(&available()), "Version 2.4.0 is available");
            assert_eq!(
                status_text(&UpdatePhase::Failed),
                "Couldn't check for updates. Try again later."
            );

            assert_eq!(action_text(&UpdatePhase::Idle), "Check for Updates");
            assert_eq!(action_text(&UpdatePhase::Checking), "Check for Updates");
            assert_eq!(action_text(&UpdatePhase::UpToDate), "Check for Updates");
            assert_eq!(action_text(&available()), "Update Now");
            assert_eq!(action_text(&UpdatePhase::Failed), "Check for Updates");

            assert!(action_enabled(&UpdatePhase::Idle));
            assert!(!action_enabled(&UpdatePhase::Checking));
            assert!(action_enabled(&UpdatePhase::UpToDate));
            assert!(action_enabled(&available()));
            assert!(action_enabled(&UpdatePhase::Failed));

            assert_eq!(tray_text(&UpdatePhase::Idle), "Check for Updates…");
            assert_eq!(tray_text(&UpdatePhase::Checking), "Checking…");
            assert_eq!(tray_text(&UpdatePhase::UpToDate), "Check for Updates…");
            assert_eq!(
                tray_text(&available()),
                "Version 2.4.0 Available — Update Now"
            );
            assert_eq!(tray_text(&UpdatePhase::Failed), "Check for Updates…");

            let downloading = UpdatePhase::Downloading {
                received: 470,
                total: 1000,
            };
            assert_eq!(status_text(&downloading), "Downloading update 47%");
            assert_eq!(action_text(&downloading), "Show Progress");
            assert!(action_enabled(&downloading));
            assert_eq!(tray_text(&downloading), "Downloading update 47%");
            assert!(tray_enabled(&downloading));

            let verifying = UpdatePhase::Verifying {
                version: "2.4.0".into(),
            };
            assert_eq!(status_text(&verifying), "Verifying update…");
            assert_eq!(action_text(&verifying), "Installing…");
            assert!(!action_enabled(&verifying));
            assert!(!tray_enabled(&verifying));

            let installing = UpdatePhase::Installing {
                version: "2.4.0".into(),
            };
            assert_eq!(status_text(&installing), "Installing update…");
            assert_eq!(tray_text(&installing), "Installing update…");
            assert!(!tray_enabled(&installing));

            let failed = UpdatePhase::DownloadFailed {
                version: "2.4.0".into(),
                reason: ApplyError::Network,
            };
            assert_eq!(status_text(&failed), "Update failed. Try again later.");
            assert_eq!(action_text(&failed), "Update Now");
            assert!(action_enabled(&failed));
            assert_eq!(tray_text(&failed), "Version 2.4.0 Available — Update Now");
            assert_eq!(
                apply_error_text(ApplyError::Network),
                "Download failed. Check your network and try again."
            );
            assert_eq!(note_tag_text(NoteTag::Improve), Some("Improved"));
            assert_eq!(note_tag_text(NoteTag::Other), None);

            assert!(tray_enabled(&UpdatePhase::Idle));
            assert!(!tray_enabled(&UpdatePhase::Checking));
            assert!(tray_enabled(&UpdatePhase::UpToDate));
            assert!(tray_enabled(&available()));
            assert!(tray_enabled(&UpdatePhase::Failed));
        });

        // 下载页随显式语言参数切换，与当前界面语言无关。
        assert_eq!(
            download_page(crate::i18n::Lang::ZhHans),
            "https://maceverything.modouai.dev/#download"
        );
        assert_eq!(
            download_page(crate::i18n::Lang::En),
            "https://maceverything.modouai.dev/en/#download"
        );
        assert_eq!(
            changelog_page(crate::i18n::Lang::ZhHans),
            "https://maceverything.modouai.dev/changelog/"
        );
        assert_eq!(
            changelog_page(crate::i18n::Lang::En),
            "https://maceverything.modouai.dev/en/changelog/"
        );

        // 标星引导的仓库地址不得误改。
        assert_eq!(STAR_URL, "https://github.com/modouai/macEverything");
    }

    #[test]
    fn apply_and_install_block_text_cover_all_variants() {
        use crate::i18n::{with_lang, Lang};
        use crate::update::install::InstallBlock as B;

        with_lang(Lang::ZhHans, || {
            assert_eq!(
                apply_error_text(ApplyError::Cancelled),
                "更新失败，请稍后重试"
            );
            assert_eq!(
                apply_error_text(ApplyError::Interrupted),
                "更新中断，请重试"
            );
            assert_eq!(
                apply_error_text(ApplyError::Network),
                "下载失败，请检查网络后重试"
            );
            assert_eq!(
                apply_error_text(ApplyError::Timeout),
                "下载超时，请检查网络后重试"
            );
            assert_eq!(apply_error_text(ApplyError::SizeMismatch), "安装包校验失败");
            assert_eq!(apply_error_text(ApplyError::HashMismatch), "安装包校验失败");
            assert_eq!(apply_error_text(ApplyError::Extract), "安装包校验失败");
            assert_eq!(apply_error_text(ApplyError::Other), "安装包校验失败");
            assert_eq!(
                apply_error_text(ApplyError::Signature),
                "安装包签名校验失败"
            );
            assert_eq!(
                apply_error_text(ApplyError::VersionMismatch),
                "安装包版本不符"
            );
            assert_eq!(apply_error_text(ApplyError::Stage), "安装失败，请稍后重试");
            assert_eq!(apply_error_text(ApplyError::Helper), "安装失败，请稍后重试");
            assert_eq!(apply_error_text(ApplyError::Swap), "安装失败，请稍后重试");
            assert_eq!(
                apply_error_text(ApplyError::StopDaemon),
                "无法停止引擎，请稍后重试"
            );

            assert_eq!(
                install_block_text(B::NoBundle),
                "当前不是应用包形态，无法自动更新。请前往官网下载安装包。"
            );
            assert_eq!(
                install_block_text(B::Translocated),
                "macEverything 正在从隔离位置运行，请前往官网下载安装包。"
            );
            assert_eq!(
                install_block_text(B::RemovableVolume),
                "macEverything 正在从磁盘映像或外置卷运行，请先移到「应用程序」文件夹。"
            );
            assert_eq!(
                install_block_text(B::ReadOnlyVolume),
                "当前卷为只读，无法自动更新。请前往官网下载安装包。"
            );
            assert_eq!(
                install_block_text(B::NotWritable),
                "当前安装位置不可写，请前往官网下载安装包。"
            );
            assert_eq!(
                install_block_text(B::AdHocSigned),
                "开发构建不支持应用内更新。"
            );
            assert_eq!(
                install_block_text(B::NoAtomicSwap),
                "当前文件系统不支持自动更新，请前往官网下载安装包。"
            );
            assert_eq!(install_block_text(B::NotEnoughSpace), "磁盘空间不足");
        });
    }
}
