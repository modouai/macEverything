//! 带参数文案（按当前语言渲染；中英共用同一组参数）。

use super::{lang, Lang};

/// "发现新版本 v2.4.0" / "Version 2.4.0 is available"。
pub fn update_available(version: &str) -> String {
    match lang() {
        Lang::ZhHans => format!("发现新版本 v{version}"),
        Lang::En => format!("Version {version} is available"),
    }
}

/// "有新版本 v2.9.0 — 立即更新" / "Version 2.9.0 Available — Update Now"。
pub fn tray_update_available(version: &str) -> String {
    match lang() {
        Lang::ZhHans => format!("有新版本 v{version} — 立即更新"),
        Lang::En => format!("Version {version} Available — Update Now"),
    }
}

/// "正在下载更新 47%" / "Downloading update 47%"。
pub fn update_status_downloading(received: u64, total: u64) -> String {
    let pct = received
        .saturating_mul(100)
        .checked_div(total)
        .unwrap_or(0)
        .min(100);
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

/// "{n} 项" / "{n} item(s)"。
pub fn items(n: u32) -> String {
    match lang() {
        Lang::ZhHans => format!("{n} 项"),
        Lang::En if n == 1 => "1 item".to_owned(),
        Lang::En => format!("{n} items"),
    }
}

/// ⌘X 剪切 HUD：“已剪切 3 个项目 · esc 取消” / “Cut 3 · esc to cancel”。
/// 英文不用 items 复数（避免 “Cut 1 items” 一类语法）；数字本身已足够。
pub fn cut_hud(n: usize) -> String {
    match lang() {
        Lang::ZhHans => format!("已剪切 {n} 个项目 · esc 取消"),
        Lang::En => format!("Cut {n} · esc to cancel"),
    }
}

/// 托盘待授权项通用计数（≥2 项）：“2 项功能待授权…” / “2 features need permission…”。
pub fn tray_auth_pending(n: usize) -> String {
    match lang() {
        Lang::ZhHans => format!("{n} 项功能待授权…"),
        Lang::En if n == 1 => "1 feature needs permission…".to_owned(),
        Lang::En => format!("{n} features need permission…"),
    }
}

/// "共 N 项" / "Total: N item(s)"。
pub fn total_items(n: u32) -> String {
    match lang() {
        Lang::ZhHans => format!("共 {n} 项"),
        Lang::En if n == 1 => "Total: 1 item".to_owned(),
        Lang::En => format!("Total: {n} items"),
    }
}

/// "N 个目录未收录" / "N folder(s) not indexed"。
pub fn gaps(n: u32) -> String {
    match lang() {
        Lang::ZhHans => format!("{n} 个目录未收录"),
        Lang::En if n == 1 => "1 folder not indexed".to_owned(),
        Lang::En => format!("{n} folders not indexed"),
    }
}

/// "展示前 N 条" / "Showing first N"。
pub fn showing_first(n: usize) -> String {
    match lang() {
        Lang::ZhHans => format!("展示前 {n} 条"),
        Lang::En => format!("Showing first {n}"),
    }
}

/// 状态栏计数段：`N 项 · 匹配 X ms · 读取 Y ms[ · 展示前 K 条]`。
pub fn counts(total: u32, shown: usize, match_ms: &str, read_ms: &str) -> String {
    let mut out = match lang() {
        Lang::ZhHans => format!("{} · 匹配 {match_ms} ms · 读取 {read_ms} ms", items(total)),
        Lang::En => format!("{} · Match {match_ms} ms · Read {read_ms} ms", items(total)),
    };
    if (shown as u32) < total {
        out.push_str(" · ");
        out.push_str(&showing_first(shown));
    }
    out
}

/// 缺口面板标题。
pub fn gaps_header(n: usize) -> String {
    match lang() {
        Lang::ZhHans => format!("权限缺口({n} 个目录,未收录):"),
        Lang::En if n == 1 => "Permission Gaps (1 folder not indexed):".to_owned(),
        Lang::En => format!("Permission Gaps ({n} folders not indexed):"),
    }
}

/// 索引构建条目数。
pub fn index_building_count(n: u64) -> String {
    match lang() {
        Lang::ZhHans => format!("索引构建中({n} 条)"),
        Lang::En if n == 1 => "Building index (1 entry)".to_owned(),
        Lang::En => format!("Building index ({n} entries)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::with_lang;

    #[test]
    fn items_pluralizes_in_both_languages() {
        with_lang(Lang::ZhHans, || {
            assert_eq!(items(1), "1 项");
            assert_eq!(items(2), "2 项");
        });
        with_lang(Lang::En, || {
            assert_eq!(items(1), "1 item");
            assert_eq!(items(2), "2 items");
        });
    }

    #[test]
    fn total_items_formats_in_both_languages() {
        with_lang(Lang::ZhHans, || {
            assert_eq!(total_items(0), "共 0 项");
            assert_eq!(total_items(1), "共 1 项");
            assert_eq!(total_items(2), "共 2 项");
        });
        with_lang(Lang::En, || {
            assert_eq!(total_items(0), "Total: 0 items");
            assert_eq!(total_items(1), "Total: 1 item");
            assert_eq!(total_items(2), "Total: 2 items");
        });
    }

    #[test]
    fn gaps_pluralizes_in_both_languages() {
        with_lang(Lang::ZhHans, || {
            assert_eq!(gaps(1), "1 个目录未收录");
            assert_eq!(gaps(2), "2 个目录未收录");
        });
        with_lang(Lang::En, || {
            assert_eq!(gaps(1), "1 folder not indexed");
            assert_eq!(gaps(2), "2 folders not indexed");
        });
    }

    #[test]
    fn showing_first_matches_language() {
        with_lang(Lang::ZhHans, || {
            assert_eq!(showing_first(1000), "展示前 1000 条");
        });
        with_lang(Lang::En, || {
            assert_eq!(showing_first(1000), "Showing first 1000");
        });
    }

    #[test]
    fn counts_composes_with_optional_truncation() {
        with_lang(Lang::ZhHans, || {
            assert_eq!(counts(2, 2, "2", "3"), "2 项 · 匹配 2 ms · 读取 3 ms");
            assert_eq!(
                counts(2, 1, "2.5", "3"),
                "2 项 · 匹配 2.5 ms · 读取 3 ms · 展示前 1 条"
            );
        });
        with_lang(Lang::En, || {
            assert_eq!(counts(1, 1, "2", "3"), "1 item · Match 2 ms · Read 3 ms");
            assert_eq!(
                counts(2, 1, "2", "3"),
                "2 items · Match 2 ms · Read 3 ms · Showing first 1"
            );
        });
    }

    #[test]
    fn gaps_header_pluralizes_in_both_languages() {
        with_lang(Lang::ZhHans, || {
            assert_eq!(gaps_header(1), "权限缺口(1 个目录,未收录):");
            assert_eq!(gaps_header(2), "权限缺口(2 个目录,未收录):");
        });
        with_lang(Lang::En, || {
            assert_eq!(gaps_header(1), "Permission Gaps (1 folder not indexed):");
            assert_eq!(gaps_header(2), "Permission Gaps (2 folders not indexed):");
        });
    }

    #[test]
    fn index_building_count_pluralizes_in_both_languages() {
        with_lang(Lang::ZhHans, || {
            assert_eq!(index_building_count(1), "索引构建中(1 条)");
            assert_eq!(index_building_count(2), "索引构建中(2 条)");
        });
        with_lang(Lang::En, || {
            assert_eq!(index_building_count(1), "Building index (1 entry)");
            assert_eq!(index_building_count(2), "Building index (2 entries)");
        });
    }

    #[test]
    fn update_strings_format_in_both_languages() {
        with_lang(Lang::ZhHans, || {
            assert_eq!(update_available("2.4.0"), "发现新版本 v2.4.0");
            assert_eq!(tray_update_available("2.4.0"), "有新版本 v2.4.0 — 立即更新");
            assert_eq!(update_status_downloading(470, 1000), "正在下载更新 47%");
            assert_eq!(download_progress_bytes(0, 0), "正在下载 0.0 / 0.0 MiB");
            assert_eq!(
                release_meta("2026-12-20", 18329896),
                "2026-12-20 · 17.5 MiB"
            );
            assert_eq!(release_meta("", 1024), "0.0 MiB");
        });
        with_lang(Lang::En, || {
            assert_eq!(update_available("2.4.0"), "Version 2.4.0 is available");
            assert_eq!(
                tray_update_available("2.4.0"),
                "Version 2.4.0 Available — Update Now"
            );
            assert_eq!(
                update_status_downloading(470, 1000),
                "Downloading update 47%"
            );
            assert_eq!(download_progress_bytes(0, 0), "Downloading 0.0 / 0.0 MiB");
            assert_eq!(
                release_meta("2026-12-20", 18329896),
                "2026-12-20 · 17.5 MiB"
            );
            assert_eq!(release_meta("", 1024), "0.0 MiB");
        });
    }

    #[test]
    fn cut_hud_formats_in_both_languages() {
        with_lang(Lang::ZhHans, || {
            assert_eq!(cut_hud(3), "已剪切 3 个项目 · esc 取消");
            assert_eq!(cut_hud(1), "已剪切 1 个项目 · esc 取消");
        });
        with_lang(Lang::En, || {
            assert_eq!(cut_hud(3), "Cut 3 · esc to cancel");
            assert_eq!(cut_hud(1), "Cut 1 · esc to cancel");
        });
    }

    #[test]
    fn tray_auth_pending_formats_in_both_languages() {
        with_lang(Lang::ZhHans, || {
            assert_eq!(tray_auth_pending(2), "2 项功能待授权…");
            assert_eq!(tray_auth_pending(3), "3 项功能待授权…");
        });
        with_lang(Lang::En, || {
            assert_eq!(tray_auth_pending(1), "1 feature needs permission…");
            assert_eq!(tray_auth_pending(2), "2 features need permission…");
            assert_eq!(tray_auth_pending(3), "3 features need permission…");
        });
    }
}
