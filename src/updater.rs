//! Shared-directory updates using Git-tagged manifests and verified Windows executables.
//! A checked manifest is immutable in UpdateInfo; installation rechecks the staged SHA-256.
use std::cmp::Ordering;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use semver::Version;
use serde::{Deserialize, Serialize};

pub const ASSET_NAME: &str = "OvOvOvertime-windows-x86_64.exe";
const MAX_MANIFEST: u64 = 64 * 1024;
const MAX_EXECUTABLE: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateSettings {
    pub auto_check: bool,
    pub directory: String,
}
impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            auto_check: true,
            directory: String::new(),
        }
    }
}
impl UpdateSettings {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.directory.trim().is_empty(),
            "请指定更新共享盘目录（可使用网络共享路径）"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateManifest {
    pub tag: String,
    pub asset: String,
    pub sha256: String,
    #[serde(default)]
    pub notes: String,
}
impl UpdateManifest {
    fn validate(&self) -> Result<Version> {
        let version = parse_tag(&self.tag)?;
        ensure!(
            self.asset == ASSET_NAME,
            "更新包不匹配 Windows x64：{}",
            self.asset
        );
        ensure!(
            self.sha256.len() == 64 && self.sha256.bytes().all(|c| c.is_ascii_hexdigit()),
            "更新清单的 SHA-256 无效"
        );
        Ok(version)
    }
}

#[derive(Debug, Clone)]
pub struct UpdateInfo {
    pub tag: String,
    pub notes: String,
    pub source_label: String,
    manifest: UpdateManifest,
    payload: PathBuf,
}

/// Accept only canonical Git tags, never lexical or floating point version comparisons.
pub fn parse_tag(tag: &str) -> Result<Version> {
    let number = tag
        .strip_prefix('v')
        .context("版本标签需采用 v1.2.3 格式")?;
    let version = Version::parse(number).context("版本标签不是有效的 SemVer")?;
    ensure!(
        format!("v{version}") == tag,
        "版本标签必须使用规范的 v1.2.3 格式"
    );
    Ok(version)
}
fn current_version() -> Result<Version> {
    let version = crate::version::VERSION;
    Version::parse(version.strip_prefix('v').unwrap_or(version)).context("当前构建版本无效")
}
fn newer_stable(tag: &str, current: &Version) -> Result<bool> {
    let candidate = parse_tag(tag)?;
    Ok(candidate.pre.is_empty() && candidate.cmp_precedence(current) == Ordering::Greater)
}
fn supported_platform() -> Result<()> {
    ensure!(
        cfg!(all(target_os = "windows", target_arch = "x86_64")),
        "自动更新目前支持 Windows x64"
    );
    Ok(())
}

pub fn check_for_update(settings: &UpdateSettings) -> Result<Option<UpdateInfo>> {
    supported_platform()?;
    settings.validate()?;
    let current = current_version()?;
    check_directory(Path::new(&settings.directory), &current)
}

/// Also exposed for offline diagnostics and tests without changing the compiled version.
pub fn check_directory(directory: &Path, current: &Version) -> Result<Option<UpdateInfo>> {
    ensure!(
        directory.is_dir(),
        "更新目录不存在或不可访问：{}",
        directory.display()
    );
    let mut paths = Vec::new();
    let root = directory.join("update.json");
    if root.is_file() {
        paths.push(root);
    }
    for (index, entry) in fs::read_dir(directory)
        .context("无法读取更新目录")?
        .enumerate()
    {
        ensure!(index < 2048, "更新目录条目过多，请使用独立的更新目录");
        let entry = entry?;
        // Do not follow directory symlinks while scanning a share.
        if entry.file_type()?.is_dir() {
            let manifest = entry.path().join("update.json");
            if manifest.is_file() {
                paths.push(manifest);
            }
        }
    }
    ensure!(
        !paths.is_empty(),
        "更新目录中没有 update.json（可放在根目录或版本子目录中）"
    );
    paths.sort();
    let mut best: Option<(Version, UpdateInfo)> = None;
    for path in paths {
        let manifest: UpdateManifest = read_json(&path, MAX_MANIFEST)
            .with_context(|| format!("更新清单无效：{}", path.display()))?;
        let version = manifest.validate()?;
        if !newer_stable(&manifest.tag, current)? {
            continue;
        }
        let payload = path
            .parent()
            .context("更新清单没有父目录")?
            .join(&manifest.asset);
        let metadata = fs::metadata(&payload)
            .with_context(|| format!("更新包不存在或不可读：{}", payload.display()))?;
        ensure!(
            metadata.is_file() && metadata.len() > 0 && metadata.len() <= MAX_EXECUTABLE,
            "更新包大小无效"
        );
        let info = UpdateInfo {
            tag: manifest.tag.clone(),
            notes: manifest.notes.clone(),
            source_label: format!("目录：{}", directory.display()),
            payload,
            manifest,
        };
        if let Some((best_version, best_info)) = &best {
            match version.cmp_precedence(best_version) {
                Ordering::Less => continue,
                Ordering::Equal => {
                    ensure!(
                        info.manifest
                            .sha256
                            .eq_ignore_ascii_case(&best_info.manifest.sha256),
                        "同一版本存在不同更新包，请检查更新目录"
                    );
                    continue;
                }
                Ordering::Greater => {}
            }
        }
        best = Some((version, info));
    }
    Ok(best.map(|(_, info)| info))
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path, limit: u64) -> Result<T> {
    let mut bytes = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "更新清单过大");
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
    Ok(serde_json::from_slice(bytes).context("无法解析更新 JSON")?)
}

struct Scratch {
    path: PathBuf,
    keep: bool,
}
impl Scratch {
    fn new() -> Result<Self> {
        let mut bases = vec![std::env::temp_dir()];
        if let Some(local) = dirs::data_local_dir() {
            bases.push(local.join("OvOvOvertime/updates"));
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(parent) = exe.parent() {
                bases.push(parent.join(".ovov-update-cache"));
            }
        }
        let mut last_error = None;
        for base in bases {
            if let Err(error) = fs::create_dir_all(&base) {
                last_error = Some(error);
                continue;
            }
            for _ in 0..8 {
                let path = base.join(format!(
                    "OvOvOvertime-update-{:032x}",
                    rand::random::<u128>()
                ));
                match fs::create_dir(&path) {
                    Ok(()) => return Ok(Self { path, keep: false }),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => {
                        last_error = Some(e);
                        break;
                    }
                }
            }
        }
        Err(last_error.unwrap_or_else(|| std::io::Error::other("temporary name collision")))
            .context("系统临时目录、用户缓存及程序目录均无法创建更新缓存")
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

#[cfg(windows)]
fn powershell() -> Result<Command> {
    use std::os::windows::process::CommandExt;
    let root = std::env::var_os("SystemRoot").context("找不到 Windows 系统目录")?;
    let mut command =
        Command::new(PathBuf::from(root).join("System32/WindowsPowerShell/v1.0/powershell.exe"));
    command.args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
    ]);
    command.creation_flags(0x08000000);
    command.stdin(Stdio::null());
    Ok(command)
}
#[cfg(not(windows))]
fn powershell() -> Result<Command> {
    bail!("自动更新需要 Windows PowerShell")
}

fn sha256(path: &Path) -> Result<String> {
    let output = powershell()?.args(["-Command", "$ErrorActionPreference='Stop'; $hashStream=$null; $algorithm=$null; try { $hashStream=[IO.File]::OpenRead($env:OVOV_UPDATE_HASH_FILE); $algorithm=[Security.Cryptography.SHA256]::Create(); [Console]::Write([BitConverter]::ToString($algorithm.ComputeHash($hashStream)).Replace('-', '')) } catch { [Console]::Error.WriteLine($_.Exception.Message); exit 1 } finally { if ($hashStream) { $hashStream.Dispose() }; if ($algorithm) { $algorithm.Dispose() } }"])
        .env("OVOV_UPDATE_HASH_FILE", path).output().context("无法启动 SHA-256 校验")?;
    ensure!(
        output.status.success(),
        "无法计算更新包 SHA-256：{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let hash = String::from_utf8(output.stdout)?
        .trim()
        .to_ascii_lowercase();
    ensure!(
        hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit()),
        "SHA-256 计算结果无效"
    );
    Ok(hash)
}
fn verify_executable(path: &Path) -> Result<()> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    ensure!((64..=MAX_EXECUTABLE).contains(&length), "更新文件大小无效");
    let mut header = [0; 64];
    file.read_exact(&mut header)?;
    ensure!(&header[..2] == b"MZ", "更新文件不是 Windows 可执行程序");
    let offset = u32::from_le_bytes(header[60..64].try_into().unwrap()) as u64;
    ensure!(offset >= 64 && offset + 6 <= length, "更新文件的 PE 头无效");
    file.seek(SeekFrom::Start(offset))?;
    let mut pe = [0; 6];
    file.read_exact(&mut pe)?;
    ensure!(
        &pe[..4] == b"PE\0\0" && u16::from_le_bytes([pe[4], pe[5]]) == 0x8664,
        "更新包必须是 Windows x64 程序"
    );
    Ok(())
}
fn stage_update(info: &UpdateInfo, directory: &Path) -> Result<PathBuf> {
    info.manifest.validate()?;
    let staged = directory.join(ASSET_NAME);
    let mut input = File::open(&info.payload)
        .context("无法读取共享盘中的更新包")?
        .take(MAX_EXECUTABLE + 1);
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staged)?;
    let copied = std::io::copy(&mut input, &mut output)?;
    ensure!(copied <= MAX_EXECUTABLE, "更新包过大");
    output.flush()?;
    output.sync_all()?;
    drop(output);

    ensure!(
        sha256(&staged)?.eq_ignore_ascii_case(&info.manifest.sha256),
        "更新包校验失败，文件可能未复制完整或已损坏；请重新复制完整的版本包"
    );
    verify_executable(&staged)?;
    Ok(staged)
}

/// Download/copy and verify, then launch a separate helper. The UI closes only on Ok.
/// The helper waits for THIS process to exit, keeps a backup and rolls back on failure.
pub fn install_update(info: &UpdateInfo) -> Result<()> {
    supported_platform()?;
    ensure!(
        newer_stable(&info.tag, &current_version()?)?,
        "此版本不高于当前版本，已取消更新"
    );
    let mut scratch = Scratch::new()?;
    let staged = stage_update(info, &scratch.path)?;
    let target = std::env::current_exe()?.canonicalize()?;
    let parent = target.parent().context("找不到程序目录")?;
    let probe = parent.join(format!(".ovov-write-check-{:032x}", rand::random::<u128>()));
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .context("程序目录不可写，请把程序移至有写权限的目录后再更新")?;
    drop(file);
    fs::remove_file(&probe)?;
    let script = scratch.path.join("install.ps1");
    fs::write(&script, include_str!("update_installer.ps1"))?;
    let ready = scratch.path.join("ready");
    let mut helper = powershell()?
        .args(["-File"])
        .arg(&script)
        .env("OVOV_UPDATE_PARENT", std::process::id().to_string())
        .env("OVOV_UPDATE_TARGET", &target)
        .env("OVOV_UPDATE_CURRENT_VERSION", crate::version::VERSION)
        .env("OVOV_UPDATE_WORKING_DIRECTORY", std::env::current_dir()?)
        .env("OVOV_UPDATE_STAGED", &staged)
        .env("OVOV_UPDATE_SHA256", &info.manifest.sha256)
        .env("OVOV_UPDATE_READY", &ready)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("无法启动更新安装助手")?;
    let started = Instant::now();
    while !ready.is_file() {
        if let Some(status) = helper.try_wait()? {
            let log = fs::read_to_string(scratch.path.join("install.log")).unwrap_or_default();
            bail!("安装助手启动失败（{status}），程序未退出：{log}");
        }
        if started.elapsed() > Duration::from_secs(10) {
            let _ = helper.kill();
            let _ = helper.wait();
            bail!("更新安装助手启动超时，程序未退出");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    scratch.keep = true;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn manifest(tag: &str) -> UpdateManifest {
        UpdateManifest {
            tag: tag.into(),
            asset: ASSET_NAME.into(),
            sha256: "0".repeat(64),
            notes: String::new(),
        }
    }
    fn fixture(folder: &Path, tag: &str) {
        fs::create_dir_all(folder).unwrap();
        fs::write(
            folder.join("update.json"),
            serde_json::to_vec(&manifest(tag)).unwrap(),
        )
        .unwrap();
        fs::write(folder.join(ASSET_NAME), b"test executable").unwrap();
    }
    #[test]
    fn compiled_development_or_release_version_is_valid() {
        current_version().unwrap();
    }
    #[test]
    fn semver_ordering_rejects_downgrades_prereleases_and_metadata_only_updates() {
        let current = Version::parse("1.9.0").unwrap();
        assert!(newer_stable("v1.10.0", &current).unwrap());
        assert!(!newer_stable("v1.8.9", &current).unwrap());
        assert!(!newer_stable("v2.0.0-rc.1", &current).unwrap());
        assert!(!newer_stable("v1.9.0+build.2", &current).unwrap());
        assert!(newer_stable("v1.9.0", &Version::parse("1.9.0-dev.abc").unwrap()).unwrap());
        assert!(parse_tag("v01.2.3").is_err());
        assert!(parse_tag("latest").is_err());
        assert!(parse_tag("1.2.3").is_err());
    }
    #[test]
    fn directory_chooses_highest_semver_instead_of_latest_timestamp() {
        let temp = Scratch::new().unwrap();
        fixture(&temp.path, "v1.2.0");
        fixture(&temp.path.join("v1.9.0"), "v1.9.0");
        fixture(&temp.path.join("v1.10.0"), "v1.10.0");
        fixture(&temp.path.join("v2.0.0-rc.1"), "v2.0.0-rc.1");
        let found = check_directory(&temp.path, &Version::parse("1.0.0").unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(found.tag, "v1.10.0");
        assert!(
            check_directory(&temp.path, &Version::parse("1.10.0").unwrap())
                .unwrap()
                .is_none()
        );
    }
    #[test]
    fn malformed_manifest_missing_payload_and_ambiguous_version_are_errors() {
        let temp = Scratch::new().unwrap();
        fixture(&temp.path, "v1.2.0");
        fs::remove_file(temp.path.join(ASSET_NAME)).unwrap();
        assert!(check_directory(&temp.path, &Version::parse("1.0.0").unwrap()).is_err());
        fixture(&temp.path, "v1.2.0");
        fixture(&temp.path.join("other"), "v1.2.0");
        let mut other = manifest("v1.2.0");
        other.sha256 = "1".repeat(64);
        fs::write(
            temp.path.join("other/update.json"),
            serde_json::to_vec(&other).unwrap(),
        )
        .unwrap();
        assert!(check_directory(&temp.path, &Version::parse("1.0.0").unwrap()).is_err());
        other.asset = "../malicious.exe".into();
        assert!(other.validate().is_err());
        fs::write(temp.path.join("update.json"), b"not json").unwrap();
        assert!(check_directory(&temp.path, &Version::parse("1.0.0").unwrap()).is_err());
    }
    #[test]
    fn executable_validation_checks_pe_architecture() {
        let temp = Scratch::new().unwrap();
        let path = temp.path.join("test.exe");
        let mut bytes = vec![0; 128];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[60..64].copy_from_slice(&64u32.to_le_bytes());
        bytes[64..68].copy_from_slice(b"PE\0\0");
        bytes[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
        fs::write(&path, &bytes).unwrap();
        verify_executable(&path).unwrap();
        bytes[68..70].copy_from_slice(&0x014cu16.to_le_bytes());
        fs::write(&path, bytes).unwrap();
        assert!(verify_executable(&path).is_err());
    }
    #[test]
    #[cfg(windows)]
    fn staging_verifies_copied_bytes_and_rejects_tampering() {
        let source = Scratch::new().unwrap();
        let staging = Scratch::new().unwrap();
        let path = source.path.join(ASSET_NAME);
        let mut bytes = vec![0; 128];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[60..64].copy_from_slice(&64u32.to_le_bytes());
        bytes[64..68].copy_from_slice(b"PE\0\0");
        bytes[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
        fs::write(&path, &bytes).unwrap();
        let mut info = UpdateInfo {
            tag: "v1.2.0".into(),
            notes: String::new(),
            source_label: String::new(),
            manifest: manifest("v1.2.0"),
            payload: path.clone(),
        };
        info.manifest.sha256 = sha256(&path).unwrap();
        assert!(stage_update(&info, &staging.path).is_ok());
        let staging2 = Scratch::new().unwrap();
        bytes[100] = 42;
        fs::write(path, bytes).unwrap();
        assert!(stage_update(&info, &staging2.path)
            .unwrap_err()
            .to_string()
            .contains("校验失败"));
    }
}
