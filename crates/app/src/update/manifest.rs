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

/// 更新说明条目标签。未知标签归 `Other`（按无标签纯文本显示）。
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
    #[allow(dead_code)] // 更新窗口（后续任务）消费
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

pub fn url_host(url: &str) -> Option<String> {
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

/// 解析 `min_macos`：允许 `major.minor`（清单写法）或 `major.minor.patch`。
fn parse_min_macos(raw: &str) -> Result<Version, String> {
    if raw.split('.').count() == 2 {
        let mut parts = raw.split('.');
        let major = parse_version_part(parts.next(), "major")?;
        let minor = parse_version_part(parts.next(), "minor")?;
        Ok(Version {
            major,
            minor,
            patch: 0,
        })
    } else {
        Version::parse(raw)
    }
}

/// 判定清单与当前版本。
///
/// - `expected_host`：清单地址的主机，下载 URL 必须同主机且为 HTTPS；
/// - `os_version`：运行中系统版本，目标版本 `min_macos` 高于它时不提示。
pub fn evaluate(
    bytes: &[u8],
    current: &str,
    os_version: &str,
    expected_host: &str,
) -> CheckOutcome {
    let current_v = match Version::parse(current) {
        Ok(v) => v,
        Err(err) => return CheckOutcome::Failed(format!("当前版本非法: {err}")),
    };
    let os_v = match Version::parse(os_version) {
        Ok(v) => v,
        Err(err) => {
            log::warn!("系统版本非法({os_version}): {err}");
            return CheckOutcome::Failed(format!("系统版本非法: {err}"));
        }
    };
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
    let mut target_min_macos: Option<Version> = None;
    for (idx, r) in raw_releases.into_iter().enumerate() {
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
        let min_v = match &r.min_macos {
            Some(min) => match parse_min_macos(min) {
                Ok(v) => Some(v),
                Err(_) => {
                    return CheckOutcome::Failed(format!(
                        "release {} min_macos 非法: {min}",
                        r.version
                    ));
                }
            },
            None => None,
        };
        if idx == 0 {
            target_min_macos = min_v;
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
    if let Some(min_v) = target_min_macos {
        if min_v > os_v {
            return CheckOutcome::UpToDate;
        }
    }
    let newer: Vec<Release> = releases
        .into_iter()
        .filter(|r| {
            Version::parse(&r.version)
                .map(|v| v > current_v)
                .unwrap_or(false)
        })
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

    fn manifest(version: &str, releases: &[String]) -> Vec<u8> {
        format!(
            r#"{{"version":"{version}","releases":[{}]}}"#,
            releases.join(",")
        )
        .into_bytes()
    }

    fn available(bytes: &[u8]) -> AvailableRelease {
        match evaluate(bytes, "2.8.3", "14.0.0", HOST) {
            CheckOutcome::Available {
                release: Some(r), ..
            } => r,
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
        for bad in [
            "",
            "2.4",
            "2.4.0.1",
            "2.4.x",
            "2.4.0-beta.1",
            "v",
            "1..2",
            "18446744073709551616.0.0",
        ] {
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
        let bytes = manifest(
            "2.9.0",
            &[release_json("2.9.0", ""), release_json("2.8.4", "")],
        );
        let r = available(&bytes);
        assert_eq!(r.target.version, "2.9.0");
        assert_eq!(r.newer.len(), 2);
        assert_eq!(r.newer[1].version, "2.8.4");
        assert_eq!(r.target.notes.zh[0].tag, NoteTag::New);
        assert_eq!(r.target.notes.en[0].text, "Fix");
    }

    #[test]
    fn v2_up_to_date_when_not_newer_and_ignores_older_entries() {
        let bytes = manifest(
            "2.8.3",
            &[release_json("2.8.3", ""), release_json("2.8.2", "")],
        );
        assert_eq!(
            evaluate(&bytes, "2.8.3", "14.0.0", HOST),
            CheckOutcome::UpToDate
        );
        let bytes = manifest(
            "2.9.1",
            &[
                release_json("2.9.1", ""),
                release_json("2.9.0", ""),
                release_json("2.8.2", ""),
            ],
        );
        let r = available(&bytes);
        assert_eq!(r.newer.len(), 2, "等于或低于当前版本的条目不计入说明");
    }

    #[test]
    fn v2_rejects_mismatched_top_version_and_bad_order() {
        let bytes = b"{\"version\":\"2.9.1\",\"releases\":[{\"version\":\"2.9.0\",\"size\":1,\"sha256\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"url\":\"https://maceverything.modouai.dev/downloads/a.zip\"}]}";
        assert!(matches!(
            evaluate(bytes, "2.8.3", "14.0.0", HOST),
            CheckOutcome::Failed(_)
        ));
        let bytes = manifest(
            "2.9.0",
            &[release_json("2.8.4", ""), release_json("2.9.0", "")],
        );
        assert!(matches!(
            evaluate(&bytes, "2.8.3", "14.0.0", HOST),
            CheckOutcome::Failed(_)
        ));
        let bytes = manifest(
            "2.9.0",
            &[release_json("2.9.0", ""), release_json("2.9.0", "")],
        );
        assert!(matches!(
            evaluate(&bytes, "2.8.3", "14.0.0", HOST),
            CheckOutcome::Failed(_)
        ));
    }

    #[test]
    fn v2_validates_url_host_sha_size_and_count() {
        let bad = release_json("2.9.0", "")
            .replace("https://maceverything.modouai.dev", "https://evil.example");
        assert!(matches!(
            evaluate(&manifest("2.9.0", &[bad]), "2.8.3", "14.0.0", HOST),
            CheckOutcome::Failed(_)
        ));
        let http = release_json("2.9.0", "").replace("https://", "http://");
        assert!(matches!(
            evaluate(&manifest("2.9.0", &[http]), "2.8.3", "14.0.0", HOST),
            CheckOutcome::Failed(_)
        ));
        let bad_sha = release_json("2.9.0", "").replace(&sha(), "abc");
        assert!(matches!(
            evaluate(&manifest("2.9.0", &[bad_sha]), "2.8.3", "14.0.0", HOST),
            CheckOutcome::Failed(_)
        ));
        let zero = release_json("2.9.0", "").replace("\"size\":1000", "\"size\":0");
        assert!(matches!(
            evaluate(&manifest("2.9.0", &[zero]), "2.8.3", "14.0.0", HOST),
            CheckOutcome::Failed(_)
        ));
        let huge = release_json("2.9.0", "").replace(
            "\"size\":1000",
            &format!("\"size\":{}", MAX_PACKAGE_BYTES + 1),
        );
        assert!(matches!(
            evaluate(&manifest("2.9.0", &[huge]), "2.8.3", "14.0.0", HOST),
            CheckOutcome::Failed(_)
        ));
        let six: Vec<String> = ["2.9.5", "2.9.4", "2.9.3", "2.9.2", "2.9.1", "2.9.0"]
            .iter()
            .map(|v| release_json(v, ""))
            .collect();
        assert!(matches!(
            evaluate(&manifest("2.9.5", &six), "2.8.3", "14.0.0", HOST),
            CheckOutcome::Failed(_)
        ));
    }

    #[test]
    fn invalid_os_version_fails() {
        let bytes = manifest("2.9.0", &[release_json("2.9.0", "")]);
        assert!(matches!(
            evaluate(&bytes, "2.8.3", "bogus", HOST),
            CheckOutcome::Failed(_)
        ));
    }

    #[test]
    fn evaluate_rejects_bad_current_json_and_non_semver() {
        let bytes = manifest("2.9.0", &[release_json("2.9.0", "")]);
        assert!(matches!(
            evaluate(&bytes, "bad-current", "14.0.0", HOST),
            CheckOutcome::Failed(_)
        ));
        assert!(matches!(
            evaluate(b"not json", "2.8.3", "14.0.0", HOST),
            CheckOutcome::Failed(_)
        ));
        assert!(matches!(
            evaluate(br#"{"version":2.4}"#, "2.8.3", "14.0.0", HOST),
            CheckOutcome::Failed(_)
        ));
        assert!(matches!(
            evaluate(br#"{"version":"2.4.0-beta.1"}"#, "2.8.3", "14.0.0", HOST),
            CheckOutcome::Failed(_)
        ));
        assert!(matches!(
            evaluate(
                br#"{"version":"2.9.0","releases":[{"version":"2.9.0","url":"https://maceverything.modouai.dev/downloads/a.zip"}]}"#,
                "2.8.3",
                "14.0.0",
                HOST
            ),
            CheckOutcome::Failed(_)
        ));
    }

    #[test]
    fn uppercase_sha_is_lowercased_and_five_releases_accepted() {
        let upper = release_json("2.9.4", "").replace(&sha(), &"A".repeat(64));
        let bytes = manifest("2.9.4", &[upper]);
        let r = available(&bytes);
        assert_eq!(r.target.sha256, sha());
        let five: Vec<String> = ["2.9.4", "2.9.3", "2.9.2", "2.9.1", "2.9.0"]
            .iter()
            .map(|v| release_json(v, ""))
            .collect();
        let r = available(&manifest("2.9.4", &five));
        assert_eq!(r.target.version, "2.9.4");
        assert_eq!(r.newer.len(), 5);
    }

    #[test]
    fn notes_blank_text_filtered_and_en_only_for_lang() {
        let notes = parse_notes(Some(RawNotes {
            zh: vec![RawNoteItem {
                tag: "new".into(),
                text: "  ".into(),
            }],
            en: vec![],
        }));
        assert!(notes.zh.is_empty(), "空白说明应被过滤");
        let notes = Notes {
            zh: vec![],
            en: vec![NoteItem {
                tag: NoteTag::Fix,
                text: "Fix".into(),
            }],
        };
        assert_eq!(notes.for_lang(true), &notes.en);
    }

    #[test]
    fn invalid_min_macos_is_rejected() {
        let bytes = manifest("2.9.0", &[release_json("2.9.0", r#","min_macos":"13""#)]);
        assert!(matches!(
            evaluate(&bytes, "2.8.3", "14.0.0", HOST),
            CheckOutcome::Failed(_)
        ));
    }

    #[test]
    fn min_macos_higher_than_running_os_suppresses_update() {
        let bytes = manifest("2.9.0", &[release_json("2.9.0", r#","min_macos":"15.0""#)]);
        assert_eq!(
            evaluate(&bytes, "2.8.3", "14.6.1", HOST),
            CheckOutcome::UpToDate
        );
        assert!(matches!(
            evaluate(&bytes, "2.8.3", "15.0.0", HOST),
            CheckOutcome::Available { .. }
        ));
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
        r.notes.zh = vec![NoteItem {
            tag: NoteTag::Other,
            text: "纯文本".into(),
        }];
        assert_eq!(r.notes.for_lang(true), &r.notes.zh, "英文缺失回退中文");
        assert_eq!(r.notes.for_lang(false), &r.notes.zh);
        let item = RawNoteItem {
            tag: "weird".into(),
            text: "x".into(),
        };
        let notes = parse_notes(Some(RawNotes {
            zh: vec![item],
            en: vec![],
        }));
        assert_eq!(notes.zh[0].tag, NoteTag::Other);
    }
}
