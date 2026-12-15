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
    /// 所在卷是否只读（`statvfs` 的 `ST_RDONLY`）。
    fn volume_read_only(&self, path: &Path) -> bool;
    /// 所在卷是否支持 `RENAME_SWAP`（APFS / HFS）。
    fn volume_supports_swap(&self, path: &Path) -> bool;
    /// 所在卷可用字节数。
    fn free_bytes(&self, path: &Path) -> Option<u64>;
}

/// 从可执行文件路径推导 `.app` 包路径（`Foo.app/Contents/MacOS/<exe>` → `Foo.app`）。
#[allow(dead_code)] // 生产路径改走 NSBundle；保留纯逻辑推导供单测覆盖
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

/// 安装目录里是否遗留了上次的 incoming（`.macEverything-incoming-<pid>.app`）。
pub fn is_incoming_leftover(name: &str) -> bool {
    name.strip_prefix(".macEverything-incoming-")
        .and_then(|rest| rest.strip_suffix(".app"))
        .is_some_and(|pid| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()))
}

/// 更新缓存根目录（`~/Library/Caches/macEverything/updates`）。
pub fn updates_dir(home: &Path) -> PathBuf {
    home.join("Library")
        .join("Caches")
        .join("macEverything")
        .join("updates")
}

/// 某版本的暂存目录与 zip 路径。
/// `version` 须为规范化的 `Version::display()`（不含路径分隔符）。
pub fn staging_paths(updates_dir: &Path, version: &str) -> (PathBuf, PathBuf) {
    debug_assert!(!version.contains(['/', '\\']));
    let dir = updates_dir.join(version);
    let zip = dir.join(format!("macEverything-{version}.zip"));
    (dir, zip)
}

/// helper 脚本（常量，单测钉住）。`$1` pid / `$2` incoming / `$3` target / `$4` log。
pub const HELPER_SCRIPT: &str = "#!/bin/sh\nset -u\nlog=\"$4\"\ni=0\nwhile kill -0 \"$1\" 2>/dev/null; do\n  i=$((i + 1))\n  if [ \"$i\" -gt 600 ]; then echo \"timeout: app still running\" >>\"$log\"; exit 1; fi\n  sleep 0.1\ndone\nopen -g \"$3\" >>\"$log\" 2>&1 || echo \"open failed: $?\" >>\"$log\"\nrm -rf \"$2\" >>\"$log\" 2>&1\n";

/// `/bin/sh` 的参数（不含 `/bin/sh` 本体，由调用方给出）：
/// `-c <脚本> mce-update-helper <pid> <incoming> <target> <log>`。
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

/// 启动清理：清空更新缓存目录内容，并删除安装目录里遗留的 incoming 目录。
/// helper 上一次的 install.log 在清空前摘录进主日志（它是「更新后 App 未启动」
/// 的唯一现场）；目录读取失败留痕但不阻塞启动。
pub fn cleanup_leftovers(updates_dir: &Path, target_bundle: Option<&Path>) {
    let install_log = updates_dir.join("install.log");
    if let Ok(bytes) = std::fs::read(&install_log) {
        if !bytes.is_empty() {
            let text = String::from_utf8_lossy(&bytes[..bytes.len().min(16 * 1024)]);
            log::warn!(
                "上次更新安装日志({}):\n{}",
                install_log.display(),
                text.trim()
            );
        }
    }
    match std::fs::read_dir(updates_dir) {
        Ok(entries) => {
            for entry in entries {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(err) => {
                        log::warn!("清理更新缓存:读取目录项失败: {err}");
                        continue;
                    }
                };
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
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => log::warn!(
            "清理更新缓存:读取目录失败({}): {err}",
            updates_dir.display()
        ),
    }
    if let Some(bundle) = target_bundle {
        if let Some(dir) = bundle.parent() {
            match std::fs::read_dir(dir) {
                Ok(entries) => {
                    for entry in entries {
                        let entry = match entry {
                            Ok(entry) => entry,
                            Err(err) => {
                                log::warn!("清理遗留 incoming:读取目录项失败: {err}");
                                continue;
                            }
                        };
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
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    log::warn!("清理遗留 incoming:读取目录失败({}): {err}", dir.display())
                }
            }
        }
    }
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
        // SAFETY: libc::statvfs 是 POD（全零为合法位模式），随后由 statvfs(3) 填充。
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: statvfs(3) 只读传入路径并写结构体。
        if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
            return true;
        }
        (s.f_flag & libc::ST_RDONLY) != 0
    }

    fn volume_supports_swap(&self, path: &Path) -> bool {
        let Ok(c) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else {
            return false;
        };
        // SAFETY: libc::statfs 是 POD（全零为合法位模式），随后由 statfs(2) 填充。
        let mut s: libc::statfs = unsafe { std::mem::zeroed() };
        // SAFETY: statfs(2) 只读传入路径并写结构体。
        if unsafe { libc::statfs(c.as_ptr(), &mut s) } != 0 {
            return false;
        }
        // f_fstypename 为内核填充的定长 NUL 结尾 C 字符数组；按字节切片取前缀。
        let bytes: Vec<u8> = s.f_fstypename.iter().map(|c| *c as u8).collect();
        let name = &bytes[..bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len())];
        matches!(name, b"apfs" | b"hfs")
    }

    fn free_bytes(&self, path: &Path) -> Option<u64> {
        let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
        // SAFETY: libc::statvfs 是 POD（全零为合法位模式），随后由 statvfs(3) 填充。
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

    fn evaluate_with(
        fs: &FakeFs,
        bundle: &str,
        signed: bool,
        size: u64,
    ) -> Result<(), InstallBlock> {
        evaluate(fs, Path::new(bundle), signed, size)
    }

    #[test]
    fn eligible_application_bundle_passes() {
        let fs = FakeFs::default();
        assert_eq!(
            evaluate_with(&fs, "/Applications/macEverything.app", true, 1000),
            Ok(())
        );
    }

    #[test]
    fn eligibility_matrix_reports_specific_blocks() {
        let fs = FakeFs::default();
        let good = "/Applications/macEverything.app";
        assert_eq!(
            evaluate_with(
                &fs,
                "/private/var/folders/x/AppTranslocation/ABC/macEverything.app",
                true,
                1000
            ),
            Err(InstallBlock::Translocated)
        );
        assert_eq!(
            evaluate_with(&fs, "/Volumes/macEverything/macEverything.app", true, 1000),
            Err(InstallBlock::RemovableVolume)
        );
        assert_eq!(
            evaluate_with(
                &FakeFs {
                    read_only: true,
                    ..FakeFs::default()
                },
                good,
                true,
                1000
            ),
            Err(InstallBlock::ReadOnlyVolume)
        );
        assert_eq!(
            evaluate_with(
                &FakeFs {
                    writable: false,
                    ..FakeFs::default()
                },
                good,
                true,
                1000
            ),
            Err(InstallBlock::NotWritable)
        );
        assert_eq!(
            evaluate_with(&fs, good, false, 1000),
            Err(InstallBlock::AdHocSigned)
        );
        assert_eq!(
            evaluate_with(
                &FakeFs {
                    swap: false,
                    ..FakeFs::default()
                },
                good,
                true,
                1000
            ),
            Err(InstallBlock::NoAtomicSwap)
        );
        assert_eq!(
            evaluate_with(
                &FakeFs {
                    free: Some(2999),
                    ..FakeFs::default()
                },
                good,
                true,
                1000
            ),
            Err(InstallBlock::NotEnoughSpace)
        );
        assert_eq!(
            evaluate_with(
                &FakeFs {
                    free: None,
                    ..FakeFs::default()
                },
                good,
                true,
                1000
            ),
            Err(InstallBlock::NotEnoughSpace)
        );
        assert_eq!(
            evaluate_with(
                &FakeFs {
                    free: Some(3000),
                    ..FakeFs::default()
                },
                good,
                true,
                1000
            ),
            Ok(())
        );
        assert_eq!(
            evaluate_with(&fs, "relative/macEverything.app", true, 1000),
            Ok(())
        );
        assert_eq!(
            evaluate_with(&fs, "/", true, 1000),
            Err(InstallBlock::NoBundle)
        );
    }

    #[test]
    fn bundle_from_exe_extracts_app_path() {
        assert_eq!(
            bundle_from_exe(Path::new(
                "/Applications/macEverything.app/Contents/MacOS/macEverything-app"
            )),
            Some(PathBuf::from("/Applications/macEverything.app"))
        );
        assert_eq!(
            bundle_from_exe(Path::new("/Users/x/target/debug/macEverything-app")),
            None
        );
        assert_eq!(
            bundle_from_exe(Path::new("/Applications/Foo.app/Contents/Resources/x")),
            None
        );
        assert_eq!(
            bundle_from_exe(Path::new("/Applications/Foo.app/NotContents/MacOS/x")),
            None,
            "第三级目录必须是 Contents"
        );
        assert_eq!(
            bundle_from_exe(Path::new("/Applications/Foo.bar/Contents/MacOS/x")),
            None,
            "bundle 扩展名必须是 .app"
        );
    }

    #[test]
    fn incoming_name_and_leftover_predicate() {
        let p = incoming_path(Path::new("/Applications/macEverything.app"), 4321).unwrap();
        assert_eq!(
            p,
            PathBuf::from("/Applications/.macEverything-incoming-4321.app")
        );
        assert!(is_incoming_leftover(".macEverything-incoming-4321.app"));
        assert!(!is_incoming_leftover("macEverything.app"));
        assert!(!is_incoming_leftover(".macEverything-incoming-x"));
        assert!(!is_incoming_leftover(".macEverything-incoming-x.app"));
        assert!(!is_incoming_leftover(".macEverything-incoming-.app"));
        assert!(!is_incoming_leftover(
            ".macEverything-incoming-4321.app.bak"
        ));
    }

    #[test]
    fn staging_paths_live_under_updates_dir() {
        let root = updates_dir(Path::new("/Users/u"));
        assert_eq!(
            root,
            PathBuf::from("/Users/u/Library/Caches/macEverything/updates")
        );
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
        let strs: Vec<String> = argv
            .iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        assert_eq!(strs[0], "-c");
        assert_eq!(strs[1], HELPER_SCRIPT);
        assert_eq!(strs[2], "mce-update-helper");
        assert_eq!(strs[3], "123");
        assert_eq!(strs[4], "/Applications/.macEverything-incoming-123.app");
        assert_eq!(strs[5], "/Applications/macEverything.app");
        assert!(strs[6].ends_with("install.log"));
        assert!(
            HELPER_SCRIPT.contains("kill -0 \"$1\""),
            "脚本按位置参数等 pid"
        );
        assert!(HELPER_SCRIPT.contains("open -g \"$3\""), "launch target");
        assert!(HELPER_SCRIPT.contains("rm -rf \"$2\""), "remove old bundle");
        assert!(helper_argv(1, Path::new("a\0b"), Path::new("/x"), Path::new("/y")).is_err());
    }

    #[test]
    fn cleanup_leftovers_removes_updates_cache_and_incoming_dirs() {
        let root = std::env::temp_dir().join(format!("mce-cleanup-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let updates = root.join("updates");
        std::fs::create_dir_all(updates.join("2.9.0")).unwrap();
        std::fs::write(updates.join("2.9.0/install.log"), b"x").unwrap();
        let install_dir = root.join("Applications");
        std::fs::create_dir_all(install_dir.join(".macEverything-incoming-999.app/Contents"))
            .unwrap();
        std::fs::create_dir_all(install_dir.join("macEverything.app")).unwrap();

        cleanup_leftovers(&updates, Some(&install_dir.join("macEverything.app")));

        assert!(!updates.join("2.9.0").exists(), "缓存目录内容被清理");
        assert!(updates.exists(), "缓存根目录保留");
        assert!(
            !install_dir.join(".macEverything-incoming-999.app").exists(),
            "遗留 incoming 被清理"
        );
        assert!(
            install_dir.join("macEverything.app").exists(),
            "目标包不受影响"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
