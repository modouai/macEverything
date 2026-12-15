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
use objc2_core_foundation::{CFDictionary, CFRetained, CFString, CFURL};
use objc2_foundation::{
    NSBundle, NSError, NSHTTPURLResponse, NSMutableURLRequest, NSProcessInfo, NSString,
    NSURLRequestCachePolicy, NSURLResponse, NSURLSession, NSURL,
};
use objc2_security::{
    kSecCSCheckAllArchitectures, kSecCSRequirementInformation, kSecCSSigningInformation,
    kSecCSStrictValidate, kSecCodeInfoTeamIdentifier, SecCSFlags, SecCode, SecRequirement,
    SecStaticCode,
};

use super::{DownloadError, VerifyError};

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
    cancel: std::sync::Arc<AtomicBool>,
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

    // NSURLSession 自身超时严格大于自定义无进展超时，避免停滞时 NSError 抢先回调
    // 把可重试的 Timeout 误判为 Failed（两者时钟均从 resume 起算，见下方）。
    let request_timeout = (no_progress_timeout + Duration::from_secs(30)).as_secs_f64();
    let request = NSMutableURLRequest::requestWithURL_cachePolicy_timeoutInterval(
        &ns_url,
        NSURLRequestCachePolicy::ReloadIgnoringLocalCacheData,
        request_timeout,
    );
    let ua = NSString::from_str(concat!("macEverything/", env!("CARGO_PKG_VERSION")));
    request.setValue_forHTTPHeaderField(Some(&ua), &NSString::from_str("User-Agent"));
    let session = NSURLSession::sharedSession();
    let (tx, rx) = mpsc::channel::<Result<(), DownloadError>>();
    let dest_owned = dest.to_path_buf();
    let cancel_owned = std::sync::Arc::clone(&cancel);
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
                    cancel_owned.as_ref(),
                )
            };
            let _ = tx.send(result);
        },
    );
    // SAFETY: completionHandler 由 NSURLSession 复制并在其回调队列执行；捕获
    // String/PathBuf/u64/Sender 均为 Send。
    let task = unsafe { session.downloadTaskWithRequest_completionHandler(&request, &block) };
    // 无进展时钟与 NSURLSession 请求时钟同一时刻起算（resume 之前初始化）。
    let mut last_bytes: i64 = -1;
    let mut last_advance = Instant::now();
    task.resume();

    loop {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(result) => return result,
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
                    return Err(DownloadError::TooLarge);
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

/// 把 NSURLSession 的 NSError 归类：超时码按 `Timeout`（可重试），其余 `Failed`。
fn classify_url_error(code: i64, message: String) -> DownloadError {
    // NSURLErrorTimedOut（Foundation NSURLErrorDomain = -1001）。
    const NSURL_ERROR_TIMED_OUT: i64 = -1001;
    if code == NSURL_ERROR_TIMED_OUT {
        DownloadError::Timeout
    } else {
        DownloadError::Failed(message)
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
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<(), DownloadError> {
    if let Some(error) = error.as_ref() {
        let code = error.code() as i64;
        let message = format!("网络错误: {}", error.localizedDescription());
        return Err(classify_url_error(code, message));
    }
    let Some(location) = location.as_ref() else {
        return Err(DownloadError::Failed("下载缺少临时文件".to_owned()));
    };
    let Some(response) = response.as_ref() else {
        return Err(DownloadError::Failed("响应为空".to_owned()));
    };
    let final_url = response
        .URL()
        .ok_or_else(|| DownloadError::Failed("响应缺少 URL".to_owned()))?;
    let scheme = final_url
        .scheme()
        .map(|s| s.to_string())
        .unwrap_or_default();
    if !scheme.eq_ignore_ascii_case("https") {
        return Err(DownloadError::Failed(format!("最终地址非 HTTPS: {scheme}")));
    }
    let host = final_url
        .host()
        .map(|h| h.to_string().to_ascii_lowercase())
        .unwrap_or_default();
    if host != expected_host {
        return Err(DownloadError::Failed(format!("最终主机不符: {host:?}")));
    }
    let response_obj: &AnyObject = &*(response as *const NSURLResponse).cast::<AnyObject>();
    let Some(http) = response_obj.downcast_ref::<NSHTTPURLResponse>() else {
        return Err(DownloadError::Failed("非 HTTP 响应".to_owned()));
    };
    let status = http.statusCode();
    if status != 200 {
        return Err(DownloadError::Failed(format!("HTTP 状态 {status}")));
    }
    let content_len = response.expectedContentLength();
    if content_len > i64::try_from(max_bytes).unwrap_or(i64::MAX) {
        return Err(DownloadError::TooLarge);
    }
    if cancel.load(std::sync::atomic::Ordering::SeqCst) {
        return Err(DownloadError::Cancelled);
    }
    let src = location
        .path()
        .ok_or_else(|| DownloadError::Failed("临时文件缺少路径".to_owned()))?;
    let src = PathBuf::from(src.to_string());
    // std::fs::copy 在共享 session 回调队列执行（阻塞该队列直至拷贝完成）；dest 是
    // 临时 staging 路径，调用方在后续校验/安装失败时统一清理残余文件。
    let copied = std::fs::copy(&src, dest)
        .map_err(|err| DownloadError::Failed(format!("写入安装包失败: {err}")))?;
    if copied as u64 > max_bytes {
        let _ = std::fs::remove_file(dest);
        return Err(DownloadError::TooLarge);
    }
    Ok(())
}

/// CommonCrypto 上下文（不透明字节缓冲；当前 SDK 的 CC_SHA256_CTX 为 104 字节/对齐 4，
/// 取 128 字节/对齐 8 缓冲仍足够且对齐更严，只经 CC_SHA256_* 访问，不读字段）。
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
    let output = std::process::Command::new("/usr/bin/ditto")
        .arg("-x")
        .arg("-k")
        .arg(zip)
        .arg(dest)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|err| format!("启动 ditto 失败: {err}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "ditto 退出异常: {}: {}",
            output.status,
            stderr.trim()
        ));
    }
    Ok(())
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
    Ok((get("CFBundleShortVersionString"), get("CFBundleIdentifier")))
}

/// 取本进程的 SecCode → SecStaticCode。
fn self_static_code() -> Result<CFRetained<SecStaticCode>, VerifyError> {
    let mut code_ptr: *mut SecCode = std::ptr::null_mut();
    // SAFETY: 输出指针有效；成功后 raw 为 +1 引用，交给 CFRetained 释放。
    let status =
        unsafe { SecCode::copy_self(SecCSFlags(0), std::ptr::NonNull::from(&mut code_ptr)) };
    if status != 0 || code_ptr.is_null() {
        log::warn!("SecCodeCopySelf 失败: status={status}");
        return Err(VerifyError::Signature(format!(
            "SecCodeCopySelf 失败: {status}"
        )));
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
        log::warn!("SecCodeCopyStaticCode 失败: status={status}");
        return Err(VerifyError::Signature(format!(
            "SecCodeCopyStaticCode 失败: {status}"
        )));
    }
    Ok(unsafe {
        CFRetained::from_raw(std::ptr::NonNull::new_unchecked(
            static_ptr.cast::<SecStaticCode>().cast_mut(),
        ))
    })
}

/// 取本进程的 designated requirement（Developer ID 签名 = identifier + Team ID）。
fn self_designated_requirement() -> Result<CFRetained<SecRequirement>, VerifyError> {
    let self_static = self_static_code()?;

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
        log::warn!("SecCodeCopyDesignatedRequirement 失败: status={status}");
        return Err(VerifyError::Signature(format!(
            "SecCodeCopyDesignatedRequirement 失败: {status}"
        )));
    }
    Ok(unsafe { CFRetained::from_raw(std::ptr::NonNull::new_unchecked(req_ptr)) })
}

/// 为 bundle 路径创建 SecStaticCode（不做任何签名/内容判定）。
fn static_code_for_app(new_app: &Path) -> Result<CFRetained<SecStaticCode>, VerifyError> {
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
        log::warn!("SecStaticCodeCreateWithPath 失败: status={status}");
        return Err(VerifyError::Signature(format!(
            "SecStaticCodeCreateWithPath 失败: {status}"
        )));
    }
    Ok(unsafe {
        CFRetained::from_raw(std::ptr::NonNull::new_unchecked(
            static_ptr.cast::<SecStaticCode>().cast_mut(),
        ))
    })
}

/// 版本校验（必须在签名校验通过后调用，Info.plist 属未信任输入）。
fn check_bundle_version(new_app: &Path, expected_version: &str) -> Result<(), VerifyError> {
    let (version, _bundle_id) = bundle_info(new_app)?;
    let expected = crate::update::Version::parse(expected_version).map_err(VerifyError::Other)?;
    let actual = crate::update::Version::parse(&version)
        .map_err(|err| VerifyError::Other(format!("新包版本号非法: {err}")))?;
    if actual != expected {
        return Err(VerifyError::Version);
    }
    Ok(())
}

/// 严格校验（全部架构 + strict）并满足给定 requirement，验签通过后再核对版本。
fn verify_static_code_with_requirement(
    new_app: &Path,
    expected_version: &str,
    requirement: &SecRequirement,
) -> Result<(), VerifyError> {
    let new_static = static_code_for_app(new_app)?;
    // 刻意只取 CheckAllArchitectures + StrictValidate：离线校验（不加
    // ConsiderExpiration/EnforceRevocationChecks），不递归 CheckNestedCode；
    // 内嵌 CLI 由主 bundle 的资源封签覆盖。
    let flags = SecCSFlags(kSecCSCheckAllArchitectures | kSecCSStrictValidate);
    // SAFETY: new_static 与 requirement 均为有效引用。
    let status = unsafe { new_static.check_validity(flags, Some(requirement)) };
    if status != 0 {
        log::warn!("签名校验未通过: status={status}, app={}", new_app.display());
        return Err(VerifyError::Signature(format!(
            "签名校验未通过(designated requirement): {status}"
        )));
    }
    // 先验签后读 Info.plist：被篡改的版本号应报 Signature 而非 Version。
    check_bundle_version(new_app, expected_version)
}

/// 校验解包后的新 App：严格签名校验（含全部架构）+ 满足本进程的 designated
/// requirement（同一 bundle ID 与 Team ID）+ 版本号与清单一致。
pub fn verify_app_bundle(new_app: &Path, expected_version: &str) -> Result<(), VerifyError> {
    let requirement = self_designated_requirement()?;
    verify_static_code_with_requirement(new_app, expected_version, &requirement)?;
    let (_, new_bundle_id) = bundle_info(new_app)?;
    let self_bundle_id = NSBundle::mainBundle()
        .bundleIdentifier()
        .map(|id| id.to_string())
        .filter(|id| !id.is_empty());
    if let Some(self_bundle_id) = self_bundle_id {
        if self_bundle_id != new_bundle_id {
            log::warn!("新包 bundle id 不符: 期望 {self_bundle_id}, 实际 {new_bundle_id}");
            return Err(VerifyError::Signature(format!(
                "bundle id 不符: 期望 {self_bundle_id}, 实际 {new_bundle_id}"
            )));
        }
    }
    Ok(())
}

/// 本进程是否 Developer ID 签名（取 Team ID 非空；ad-hoc / 未签名返回 false）。
pub fn is_developer_id_signed_self() -> bool {
    let self_static = match self_static_code() {
        Ok(code) => code,
        Err(err) => {
            log::warn!("读取本进程静态代码失败: {err:?}");
            return false;
        }
    };
    let info_flags = SecCSFlags(kSecCSSigningInformation | kSecCSRequirementInformation);
    let mut info: *const CFDictionary = std::ptr::null();
    // SAFETY: output pointer valid; +1 reference on success.
    let status = unsafe {
        SecCode::copy_signing_information(
            &self_static,
            info_flags,
            std::ptr::NonNull::from(&mut info),
        )
    };
    if status != 0 || info.is_null() {
        log::warn!("SecCodeCopySigningInformation 失败: status={status}");
        return false;
    }
    // SAFETY: Security returns a dictionary keyed by CFString; only the known
    // TeamIdentifier key is queried, and the dictionary is released by CFRetained.
    let dict = unsafe {
        CFRetained::from_raw(std::ptr::NonNull::new_unchecked(
            info.cast::<CFDictionary<CFString, CFString>>().cast_mut(),
        ))
    };
    // SAFETY: `kSecCodeInfoTeamIdentifier` is a static CFString reference.
    let key: &CFString = unsafe { kSecCodeInfoTeamIdentifier };
    dict.get(key)
        .is_some_and(|team| !team.to_string().is_empty())
}

/// 派生 helper（`/bin/sh -c <脚本> ...`，独立进程组），输出追加重定向到 `log`。
/// 已派生的安装 helper 句柄。
///
/// 成功路径调用 [`InstallHelper::disarm`]（App 随即退出，helper 由 launchd 收养）；
/// 失败/中止路径必须 [`InstallHelper::terminate`]（杀进程组并回收，避免 helper 在
/// App 退出后按旧参数复活旧包，或留下僵尸子进程）。
pub struct InstallHelper {
    child: std::process::Child,
    pid: u32,
}

impl InstallHelper {
    #[cfg(test)]
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// 终止整个 helper 进程组并回收子进程（失败路径调用）。
    pub fn terminate(mut self) {
        super::mac::kill_process_group(self.pid, libc::SIGKILL);
        let _ = self.child.wait();
    }

    /// 交换成功：不再管理该子进程（不杀、不等）。
    pub fn disarm(self) {
        drop(self);
    }
}

pub fn spawn_install_helper(
    argv: &[std::ffi::OsString],
    log: &Path,
) -> Result<InstallHelper, String> {
    use std::os::unix::process::CommandExt;
    if let Some(parent) = log.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let log_file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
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
    let child = cmd
        .spawn()
        .map_err(|err| format!("派生 helper 失败: {err}"))?;
    let pid = child.id();
    Ok(InstallHelper { child, pid })
}

/// 原子交换两个同卷路径（`renameatx_np(RENAME_SWAP)`）：任何时刻两者都存在。
pub fn atomic_swap(a: &Path, b: &Path) -> Result<(), String> {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试临时目录：Drop 时清理（断言失败也不遗留）。
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("mce-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn macos_version_is_three_numeric_parts() {
        let v = macos_version();
        let parts: Vec<&str> = v.split('.').collect();
        assert_eq!(parts.len(), 3, "{v}");
        assert!(parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())));
    }

    #[test]
    fn atomic_swap_exchanges_two_dirs() {
        let dir = TempDir::new("atomic-swap");
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("marker"), b"a").unwrap();
        std::fs::write(b.join("marker"), b"b").unwrap();

        atomic_swap(&a, &b).unwrap();

        assert_eq!(std::fs::read(a.join("marker")).unwrap(), b"b");
        assert_eq!(std::fs::read(b.join("marker")).unwrap(), b"a");

        let missing = dir.path().join("missing");
        assert!(atomic_swap(&a, &missing).is_err(), "对端路径不存在应报错");
    }

    #[test]
    fn spawn_install_helper_runs_and_logs() {
        use std::ffi::OsString;
        let dir = TempDir::new("spawn-helper");
        let marker = dir.path().join("marker");
        let log_path = dir.path().join("nested/install.log");
        let argv = vec![
            OsString::from("-c"),
            OsString::from("echo helper-ran > \"$1\""),
            OsString::from("sh"),
            marker.as_os_str().to_os_string(),
        ];

        spawn_install_helper(&argv, &log_path).unwrap().disarm();

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut content = String::new();
        while Instant::now() < deadline {
            if let Ok(text) = std::fs::read_to_string(&marker) {
                if text.contains("helper-ran") {
                    content = text;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            content.contains("helper-ran"),
            "helper 应写出标记文件，实得 {content:?}"
        );
        assert!(log_path.exists(), "日志文件应存在");
    }

    #[test]
    fn install_helper_terminate_kills_process_group() {
        use std::ffi::OsString;
        let dir = TempDir::new("kill-helper");
        let log_path = dir.path().join("install.log");
        let argv = vec![
            OsString::from("-c"),
            OsString::from("sleep 30"),
            OsString::from("sh"),
        ];
        let helper = spawn_install_helper(&argv, &log_path).unwrap();
        let pid = helper.pid() as i32;
        // 杀进程组前应存活。
        assert_eq!(unsafe { libc::kill(pid, 0) }, 0);
        helper.terminate();
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if unsafe { libc::kill(pid, 0) } != 0 {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("helper 进程组仍存活 pid={pid}");
    }

    #[test]
    fn classify_url_error_timeout_vs_other() {
        assert_eq!(
            classify_url_error(-1001, "timed out".to_owned()),
            DownloadError::Timeout
        );
        assert_eq!(
            classify_url_error(-1009, "offline".to_owned()),
            DownloadError::Failed("offline".to_owned())
        );
    }

    #[test]
    fn sha256_file_known_vectors() {
        let dir = TempDir::new("sha256-vectors");
        let empty = dir.path().join("empty");
        std::fs::write(&empty, b"").unwrap();
        assert_eq!(
            sha256_file(&empty).unwrap(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        let abc = dir.path().join("abc");
        std::fs::write(&abc, b"abc").unwrap();
        assert_eq!(
            sha256_file(&abc).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn sha256_file_multi_chunk_matches_shasum() {
        let dir = TempDir::new("sha256-large");
        let file = dir.path().join("large.bin");
        let payload: Vec<u8> = (0..1_500_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&file, &payload).unwrap();
        let output = std::process::Command::new("/usr/bin/shasum")
            .args(["-a", "256"])
            .arg(&file)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "shasum 失败: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let expected = String::from_utf8_lossy(&output.stdout)
            .split_whitespace()
            .next()
            .unwrap()
            .to_owned();
        assert_eq!(sha256_file(&file).unwrap(), expected);
    }

    /// 实机校验：现有 2.8.3 ZIP 的 SHA-256 与发布校验值一致。
    #[test]
    #[ignore = "实机：依赖 release/ 产物"]
    fn sha256_matches_release_checksum() {
        let release_dir = std::env::var_os("MCE_RELEASE_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../release"));
        let zip = release_dir.join("macEverything-2.8.3.zip");
        if !zip.exists() {
            eprintln!("跳过:未找到 {}", zip.display());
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
        let temp = TempDir::new("extract-test");
        let dir = temp.path().to_path_buf();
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
    }
}

#[cfg(test)]
mod verify_tests {
    use super::*;

    /// 测试临时目录：Drop 时清理（断言失败也不遗留）。
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("mce-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn current_bundle_path_none_in_test_binary() {
        assert!(
            current_bundle_path().is_none(),
            "cargo test 二进制不是 .app，应返回 None"
        );
    }

    #[test]
    fn is_developer_id_signed_self_false_for_test_binary() {
        assert!(
            !is_developer_id_signed_self(),
            "ad-hoc/linker 签名的测试二进制不应被判为 Developer ID 签名"
        );
    }

    /// 三个 Security 调用链（CopySelf → CopyStaticCode → CopyDesignatedRequirement）
    /// 在测试二进制上应返回 Ok（arm64 linker 签名的 cdhash DR），或返回
    /// Signature(-67062)（x86_64 未签名测试二进制的 errSecCSUnsigned）。
    #[test]
    fn self_designated_requirement_on_test_binary() {
        match self_designated_requirement() {
            Ok(_) => {}
            Err(VerifyError::Signature(msg)) if msg.contains("-67062") => {}
            Err(other) => panic!("测试二进制仅应返回 Ok 或 Signature(-67062)，实得 {other:?}"),
        }
    }

    /// 不存在的路径：不 panic，返回 Signature/Other 失败。
    #[test]
    fn verify_app_bundle_missing_path_is_error() {
        let missing = std::env::temp_dir().join("mce-definitely-missing-bundle.app");
        match verify_app_bundle(&missing, "2.8.3") {
            Err(VerifyError::Signature(_) | VerifyError::Other(_)) => {}
            other => panic!("不存在的路径应返回 Signature/Other，实得 {other:?}"),
        }
    }

    fn requirement_from_string(text: &str) -> CFRetained<SecRequirement> {
        let cf_text = CFString::from_str(text);
        let mut req_ptr: *mut SecRequirement = std::ptr::null_mut();
        // SAFETY: 输出指针有效；成功后为 +1 引用。
        let status = unsafe {
            SecRequirement::create_with_string(
                &cf_text,
                SecCSFlags(0),
                std::ptr::NonNull::from(&mut req_ptr),
            )
        };
        assert_eq!(status, 0, "SecRequirementCreateWithString 失败: {status}");
        unsafe { CFRetained::from_raw(std::ptr::NonNull::new_unchecked(req_ptr)) }
    }

    /// 实机校验：对 Developer ID 签名的真实 2.8.3 包做正向校验、篡改资源后
    /// strict 校验必须失败、版本不符须返回 `Version`。
    ///
    /// 注意：此处显式构造 Developer ID requirement（进程本身是 cargo test
    /// 二进制，其 designated requirement 为 cdhash，不适用于真实包）。
    #[test]
    #[ignore = "实机：依赖 release/ 产物与 Developer ID 签名"]
    fn verify_real_bundle_and_tamper() {
        let temp = TempDir::new("verify-real");
        let source_app = match std::env::var_os("MCE_VERIFY_APP") {
            Some(path) => PathBuf::from(path),
            None => {
                let zip = std::env::var_os("MCE_VERIFY_ZIP")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| {
                        Path::new(env!("CARGO_MANIFEST_DIR"))
                            .join("../../release/macEverything-2.8.3.zip")
                    });
                if !zip.exists() {
                    eprintln!("跳过: 未找到 {}", zip.display());
                    return;
                }
                let out = temp.path().join("unzipped");
                std::fs::create_dir_all(&out).unwrap();
                extract_zip(&zip, &out).unwrap();
                out.join("macEverything.app")
            }
        };
        if !source_app.is_dir() {
            eprintln!("跳过: 未找到 {}", source_app.display());
            return;
        }

        let expected_version =
            std::env::var("MCE_VERIFY_VERSION").unwrap_or_else(|_| "2.8.3".to_owned());
        let expected_bundle_id = std::env::var("MCE_VERIFY_BUNDLE_ID")
            .unwrap_or_else(|_| "com.gwork.maceverything".to_owned());
        let expected_team_id =
            std::env::var("MCE_VERIFY_TEAM_ID").unwrap_or_else(|_| "T6DVWYR4MC".to_owned());
        let (version, bundle_id) = bundle_info(&source_app).unwrap();
        assert_eq!(version, expected_version, "CFBundleShortVersionString");
        assert_eq!(bundle_id, expected_bundle_id, "CFBundleIdentifier");

        let requirement = requirement_from_string(&format!(
            "anchor apple generic and identifier \"{expected_bundle_id}\" and certificate leaf[subject.OU] = \"{expected_team_id}\""
        ));

        verify_static_code_with_requirement(&source_app, &expected_version, &requirement)
            .expect("Developer ID 签名的真实包应通过校验");
        eprintln!("正向校验通过: {bundle_id} {version}");

        // 合法签名但版本不符（期望值错）→ Version。
        match verify_static_code_with_requirement(&source_app, "0.0.1", &requirement) {
            Err(VerifyError::Version) => {}
            other => panic!("版本不符应返回 Version，实得 {other:?}"),
        }

        let copy_bundle = |name: &str| -> PathBuf {
            let root = temp.path().join(name);
            std::fs::create_dir_all(&root).unwrap();
            let dest = root.join("macEverything.app");
            let status = std::process::Command::new("/usr/bin/ditto")
                .arg(&source_app)
                .arg(&dest)
                .status()
                .unwrap();
            assert!(status.success(), "ditto 复制 bundle 失败");
            dest
        };

        // 正向对照：ditto 复制后的未篡改包仍应通过校验。
        let tampered_app = copy_bundle("tampered-resource");
        verify_static_code_with_requirement(&tampered_app, &expected_version, &requirement)
            .expect("ditto 复制后的未篡改包应通过校验");
        let resources = tampered_app.join("Contents/Resources");
        std::fs::create_dir_all(&resources).unwrap();
        std::fs::write(resources.join("mce-tamper.txt"), b"tamper").unwrap();
        match verify_static_code_with_requirement(&tampered_app, &expected_version, &requirement) {
            Err(VerifyError::Signature(msg)) => {
                eprintln!("篡改资源被拒: {msg}");
            }
            other => panic!("篡改资源后应返回 Signature，实得 {other:?}"),
        }

        // 篡改 Info.plist 版本：先验签后读版本 ⇒ 必须报 Signature（而非 Version）。
        let tampered_info_app = copy_bundle("tampered-info");
        let plist = tampered_info_app.join("Contents/Info.plist");
        let status = std::process::Command::new("/usr/bin/plutil")
            .args(["-replace", "CFBundleShortVersionString", "-string", "9.9.9"])
            .arg(&plist)
            .status()
            .unwrap();
        assert!(status.success(), "plutil 修改 Info.plist 失败");
        match verify_static_code_with_requirement(
            &tampered_info_app,
            &expected_version,
            &requirement,
        ) {
            Err(VerifyError::Signature(msg)) => {
                eprintln!("篡改 Info.plist 被拒: {msg}");
            }
            other => panic!("篡改 Info.plist 后应返回 Signature，实得 {other:?}"),
        }
    }
}
