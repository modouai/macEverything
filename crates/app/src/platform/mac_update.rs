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
    NSError, NSHTTPURLResponse, NSMutableURLRequest, NSProcessInfo, NSString,
    NSURLRequestCachePolicy, NSURLResponse, NSURLSession, NSURL,
};

use super::DownloadError;

/// 运行中 macOS 版本（"14.6.1"）。
#[allow(dead_code)]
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
#[allow(dead_code)]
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
                    return Err(DownloadError::Failed(format!(
                        "下载大小超过上限: {received_u}"
                    )));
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
#[allow(dead_code)]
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
    let scheme = final_url
        .scheme()
        .map(|s| s.to_string())
        .unwrap_or_default();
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
#[allow(dead_code)]
#[repr(C, align(8))]
struct CcSha256Ctx([u8; 128]);

#[allow(dead_code)]
extern "C" {
    fn CC_SHA256_Init(c: *mut CcSha256Ctx) -> i32;
    fn CC_SHA256_Update(c: *mut CcSha256Ctx, data: *const u8, len: u32) -> i32;
    fn CC_SHA256_Final(md: *mut u8, c: *mut CcSha256Ctx) -> i32;
}

/// 流式 SHA-256（十六进制小写）。
#[allow(dead_code)]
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
#[allow(dead_code)]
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
        assert!(parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())));
    }

    /// 实机校验：现有 2.8.3 ZIP 的 SHA-256 与发布校验值一致。
    #[test]
    #[ignore = "实机：依赖 release/ 产物"]
    fn sha256_matches_release_checksum() {
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let candidates = [
            manifest_dir.join("../../release/macEverything-2.8.3.zip"),
            PathBuf::from("/Users/zhaoyh/project/macEverything/release/macEverything-2.8.3.zip"),
        ];
        let Some(zip) = candidates.iter().find(|p| p.exists()) else {
            return;
        };
        let actual = sha256_file(zip).unwrap();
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
        let entries: Vec<_> = std::fs::read_dir(&out)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec![std::ffi::OsString::from("macEverything.app")]);
        let mode =
            std::fs::metadata(out.join("macEverything.app/Contents/MacOS/macEverything-app"))
                .unwrap()
                .permissions()
                .mode();
        assert!(mode & 0o111 != 0, "可执行位保留");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
