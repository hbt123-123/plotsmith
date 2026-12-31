//! `ps-update`：自动更新。
//!
//! 更新源指向 Git 仓库的 Release 页面：每次自动构建都会在 Release 资产中附带一份
//! `update.json` 清单，程序按清单里的版本号判断是否需要更新，取当前平台对应的
//! 压缩包，校验 SHA-256 后替换同目录下的可执行文件，并可重启新版本。
//!
//! 默认清单地址：`https://github.com/<owner>/<repo>/releases/latest/download/update.json`
//! - 可用环境变量 `PLOTSMITH_UPDATE_REPO`（`owner/repo`）覆盖仓库；
//! - 可用环境变量 `PLOTSMITH_UPDATE_URL` 直接指定完整清单地址（镜像/自建源）。
#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// 默认更新仓库（`owner/repo`）。改名或迁移仓库后同步修改这里。
pub const DEFAULT_REPO: &str = "hbt123-123/plotsmith";

/// Release 资产中的更新清单文件名。
pub const MANIFEST_FILE: &str = "update.json";

/// 更新清单允许的最大字节数，避免异常响应拖垮内存。
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

const USER_AGENT: &str = concat!("PlotSmith/", env!("CARGO_PKG_VERSION"));

/// 更新相关错误。
#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("网络请求失败: {0}")]
    Http(String),
    #[error("I/O 错误: {0}")]
    Io(#[from] io::Error),
    #[error("更新清单无效: {0}")]
    Manifest(String),
    #[error("当前平台没有可用的更新包（{0}）")]
    UnsupportedPlatform(String),
    #[error("更新包校验失败: {0}")]
    Checksum(String),
    #[error("安装失败: {0}")]
    Install(String),
}

pub type Result<T, E = UpdateError> = std::result::Result<T, E>;

/// 把更新错误转成面向用户的中文提示（网络/代理问题不直接暴露原始 TLS 错误）。
pub fn friendly_error(err: &UpdateError, current_version: &str) -> String {
    match err {
        UpdateError::Http(_) => format!(
            "无法连接更新服务器（可能受网络或代理限制），当前版本 {current_version} 可继续使用"
        ),
        UpdateError::Io(e) => format!(
            "本地文件操作失败：{e}（请检查磁盘空间/写权限），当前版本 {current_version} 可继续使用"
        ),
        UpdateError::Manifest(msg) => format!("更新服务器返回的清单无效：{msg}"),
        other => other.to_string(),
    }
}

/// 某个平台对应的更新包。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateAsset {
    /// 下载地址（通常是 Release 资产直链）。
    pub url: String,
    /// 压缩包的 SHA-256（十六进制，可为空表示跳过校验）。
    #[serde(default)]
    pub sha256: String,
    /// 压缩包字节数（仅展示用）。
    #[serde(default)]
    pub size: u64,
}

/// 更新清单（Release 资产 `update.json`）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateManifest {
    /// 最新版本号，如 `0.1.42`（可带 `v` 前缀）。
    pub version: String,
    /// 发布时间（RFC 3339，可空）。
    #[serde(default)]
    pub pub_date: String,
    /// 更新说明（可空）。
    #[serde(default)]
    pub notes: String,
    /// 平台标识 → 更新包，如 `windows-x86_64`。
    #[serde(default)]
    pub assets: BTreeMap<String, UpdateAsset>,
}

impl UpdateManifest {
    /// 当前平台对应的更新包。
    pub fn asset_for_platform(&self) -> Option<&UpdateAsset> {
        self.assets.get(&platform_key())
    }
}

/// 安装结果。
#[derive(Debug, Clone)]
pub struct InstallOutcome {
    /// 已安装的版本号。
    pub version: String,
    /// 被替换的可执行文件。
    pub binaries: Vec<PathBuf>,
}

/// 当前平台标识：`{os}-{arch}`，与更新清单的键一致。
///
/// 例：`windows-x86_64`、`linux-x86_64`、`macos-aarch64`。
pub fn platform_key() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// 默认更新清单地址。
pub fn default_endpoint() -> String {
    if let Ok(url) = std::env::var("PLOTSMITH_UPDATE_URL") {
        let url = url.trim();
        if !url.is_empty() {
            return url.to_string();
        }
    }
    let repo = std::env::var("PLOTSMITH_UPDATE_REPO")
        .ok()
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty())
        .unwrap_or_else(default_repo);
    manifest_url(&repo)
}

/// 编译期写入的仓库标识（CI 会注入），否则回退到 [`DEFAULT_REPO`]。
fn default_repo() -> String {
    option_env!("PLOTSMITH_BUILD_REPO")
        .map(|repo| repo.trim().to_string())
        .filter(|repo| !repo.is_empty())
        .unwrap_or_else(|| DEFAULT_REPO.to_string())
}

/// 由 `owner/repo` 拼出 Release 更新清单地址。
pub fn manifest_url(repo: &str) -> String {
    format!("https://github.com/{repo}/releases/latest/download/{MANIFEST_FILE}")
}

/// 比较版本号：`latest` 是否比 `current` 新。
///
/// 优先按语义化版本比较；无法解析时退化为“字符串不同即视为有新版本”。
pub fn is_newer(latest: &str, current: &str) -> bool {
    let latest = latest.trim().trim_start_matches('v');
    let current = current.trim().trim_start_matches('v');
    match (Version::parse(latest), Version::parse(current)) {
        (Ok(a), Ok(b)) => a > b,
        _ => latest != current,
    }
}

/// 更新器：绑定了更新清单地址。
#[derive(Debug, Clone)]
pub struct Updater {
    endpoint: String,
}

impl Default for Updater {
    fn default() -> Self {
        Self::new()
    }
}

impl Updater {
    /// 使用默认更新源（可用环境变量覆盖）。
    pub fn new() -> Self {
        Self {
            endpoint: default_endpoint(),
        }
    }

    /// 使用自定义清单地址。
    pub fn with_endpoint(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
        }
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// 拉取更新清单。
    pub fn fetch(&self) -> Result<UpdateManifest> {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(5))
            .timeout_read(Duration::from_secs(8))
            // 整体 10 秒超时：避免网络不可达时检查更新长时间阻塞
            .timeout(Duration::from_secs(10))
            .try_proxy_from_env(true)
            .user_agent(USER_AGENT)
            .build();
        let response = agent
            .get(&self.endpoint)
            .call()
            .map_err(|e| UpdateError::Http(e.to_string()))?;
        let mut body = String::new();
        response
            .into_reader()
            .take(MAX_MANIFEST_BYTES + 1)
            .read_to_string(&mut body)?;
        if body.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(UpdateError::Manifest("清单文件过大".to_string()));
        }
        serde_json::from_str(&body).map_err(|e| UpdateError::Manifest(e.to_string()))
    }

    /// 检查是否有新版本；有新版本时返回清单。
    pub fn check(&self) -> Result<Option<UpdateManifest>> {
        let manifest = self.fetch()?;
        Ok(if is_newer(&manifest.version, ps_core::version()) {
            Some(manifest)
        } else {
            None
        })
    }

    /// 下载并安装清单对应的更新包，返回被替换的可执行文件。
    pub fn install(&self, manifest: &UpdateManifest) -> Result<InstallOutcome> {
        let key = platform_key();
        let asset = manifest
            .assets
            .get(&key)
            .ok_or_else(|| UpdateError::UnsupportedPlatform(key.clone()))?;
        let current = std::env::current_exe()?;
        let work_dir =
            std::env::temp_dir().join(format!("plotsmith-update-{}", std::process::id()));
        let _ = fs::remove_dir_all(&work_dir);
        fs::create_dir_all(&work_dir)?;
        let result = (|| {
            let archive = work_dir.join(archive_name(&asset.url));
            download(&asset.url, &archive, &asset.sha256)?;
            let extract_dir = work_dir.join("extract");
            fs::create_dir_all(&extract_dir)?;
            extract_archive(&archive, &extract_dir)?;
            let binaries = replace_binaries(&extract_dir, &current)?;
            Ok(InstallOutcome {
                version: manifest.version.clone(),
                binaries,
            })
        })();
        let _ = fs::remove_dir_all(&work_dir);
        result
    }
}

/// 启动当前可执行文件的新实例（替换完成后调用）。
pub fn restart_current() -> Result<()> {
    let exe = std::env::current_exe()?;
    std::process::Command::new(exe).spawn()?;
    Ok(())
}

fn archive_name(url: &str) -> String {
    let name = url
        .split(['?', '#'])
        .next()
        .unwrap_or(url)
        .rsplit('/')
        .next()
        .unwrap_or("");
    if name.is_empty() {
        "update.zip".to_string()
    } else {
        name.to_string()
    }
}

fn download(url: &str, dest: &Path, expected_sha256: &str) -> Result<()> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(120))
        .try_proxy_from_env(true)
        .user_agent(USER_AGENT)
        .build();
    let response = agent
        .get(url)
        .call()
        .map_err(|e| UpdateError::Http(e.to_string()))?;
    let mut reader = response.into_reader();
    let mut file = fs::File::create(dest)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n])?;
    }
    file.flush()?;
    if !expected_sha256.trim().is_empty() {
        let got = hex_lower(&hasher.finalize());
        if !got.eq_ignore_ascii_case(expected_sha256.trim()) {
            let _ = fs::remove_file(dest);
            return Err(UpdateError::Checksum(format!(
                "期望 {expected_sha256}，实际 {got}"
            )));
        }
    }
    Ok(())
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn is_binary_name(name: &str) -> bool {
    matches!(
        name,
        "plotsmith" | "plotsmith.exe" | "plotsmith-gui" | "plotsmith-gui.exe"
    )
}

fn extract_archive(archive: &Path, dest: &Path) -> Result<()> {
    let is_zip = archive
        .extension()
        .map(|ext| ext.eq_ignore_ascii_case("zip"))
        .unwrap_or(false);
    if is_zip {
        extract_zip(archive, dest)
    } else {
        extract_tar_gz(archive, dest)
    }
}

fn extract_zip(archive: &Path, dest: &Path) -> Result<()> {
    let file = fs::File::open(archive)?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|e| UpdateError::Install(format!("读取 zip 失败: {e}")))?;
    for i in 0..zip.len() {
        let mut entry = zip
            .by_index(i)
            .map_err(|e| UpdateError::Install(format!("读取 zip 条目失败: {e}")))?;
        if entry.is_dir() {
            continue;
        }
        let Some(name) = Path::new(entry.name())
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.to_string())
        else {
            continue;
        };
        if !is_binary_name(&name) {
            continue;
        }
        let out_path = dest.join(&name);
        let mut out = fs::File::create(&out_path)?;
        io::copy(&mut entry, &mut out)?;
    }
    Ok(())
}

fn extract_tar_gz(archive: &Path, dest: &Path) -> Result<()> {
    let file = fs::File::open(archive)?;
    let gz = flate2::read::GzDecoder::new(file);
    let mut tar = tar::Archive::new(gz);
    let entries = tar
        .entries()
        .map_err(|e| UpdateError::Install(format!("读取 tar 失败: {e}")))?;
    for entry in entries {
        let mut entry =
            entry.map_err(|e| UpdateError::Install(format!("读取 tar 条目失败: {e}")))?;
        let name = entry
            .path()
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_os_string()))
            .and_then(|n| n.into_string().ok());
        let Some(name) = name else {
            continue;
        };
        if !is_binary_name(&name) {
            continue;
        }
        let out_path = dest.join(&name);
        let mut out = fs::File::create(&out_path)?;
        io::copy(&mut entry, &mut out)?;
    }
    Ok(())
}

/// 把解压出的可执行文件替换到当前程序所在目录。
///
/// 先重命名旧文件为 `<name>.old` 再写入新文件：Windows 不允许覆盖正在运行的程序，
/// 但允许重命名；下次安装时会尝试清理遗留的 `.old`。
fn replace_binaries(extract_dir: &Path, current_exe: &Path) -> Result<Vec<PathBuf>> {
    let target_dir = current_exe.parent().ok_or_else(|| {
        UpdateError::Install(format!("无法确定程序目录: {}", current_exe.display()))
    })?;
    let mut replaced = Vec::new();
    let mut entries: Vec<PathBuf> = fs::read_dir(extract_dir)?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .map(is_binary_name)
                .unwrap_or(false)
        })
        .collect();
    entries.sort();
    for source in entries {
        let Some(name) = source.file_name().map(|n| n.to_os_string()) else {
            continue;
        };
        let target = target_dir.join(&name);
        let backup = target_dir.join(format!("{}.old", name.to_string_lossy()));
        let _ = fs::remove_file(&backup);
        if target.exists() {
            fs::rename(&target, &backup).map_err(|e| {
                UpdateError::Install(format!("重命名 {} 失败: {e}", target.display()))
            })?;
        }
        fs::copy(&source, &target).map_err(|e| {
            // 写入失败时尽量恢复旧文件，避免程序丢失。
            if backup.exists() {
                let _ = fs::rename(&backup, &target);
            }
            UpdateError::Install(format!("写入 {} 失败: {e}", target.display()))
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&target, fs::Permissions::from_mode(0o755));
        }
        replaced.push(target);
    }
    if replaced.is_empty() {
        return Err(UpdateError::Install(
            "更新包中没有 plotsmith / plotsmith-gui 可执行文件".to_string(),
        ));
    }
    Ok(replaced)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_version_comparison() {
        assert!(is_newer("0.1.2", "0.1.1"));
        assert!(is_newer("v0.2.0", "0.1.99"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
    }

    #[test]
    fn manifest_roundtrip() {
        let json = r#"{
            "version": "0.1.42",
            "pub_date": "2026-12-31T00:00:00Z",
            "notes": "fix",
            "assets": {
                "linux-x86_64": {
                    "url": "https://example.com/plotsmith-linux-x64.tar.gz",
                    "sha256": "abc",
                    "size": 1024
                }
            }
        }"#;
        let manifest: UpdateManifest = serde_json::from_str(json).unwrap();
        assert_eq!(manifest.version, "0.1.42");
        assert_eq!(manifest.assets["linux-x86_64"].size, 1024);
        assert_eq!(manifest.assets["linux-x86_64"].sha256, "abc");
    }

    #[test]
    fn platform_key_is_stable_format() {
        let key = platform_key();
        let (os, arch) = key.split_once('-').expect("平台标识应包含 '-'");
        assert!(matches!(os, "windows" | "linux" | "macos" | "freebsd"));
        assert!(!arch.is_empty());
    }

    #[test]
    fn http_errors_map_to_friendly_chinese_message() {
        let err = UpdateError::Http("tls timeout".into());
        let msg = friendly_error(&err, "0.1.8");
        assert!(msg.contains("无法连接更新服务器"), "{msg}");
        assert!(msg.contains("当前版本 0.1.8 可继续使用"), "{msg}");
        assert!(!msg.contains("tls"), "{msg}");
    }

    #[test]
    fn io_errors_are_reported_as_local_failures() {
        let err = UpdateError::Io(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "denied",
        ));
        let msg = friendly_error(&err, "0.1.8");
        assert!(msg.contains("本地文件操作失败"), "{msg}");
        assert!(!msg.contains("无法连接更新服务器"), "{msg}");
    }

    #[test]
    fn endpoint_prefers_repo() {
        assert_eq!(
            manifest_url("owner/repo"),
            "https://github.com/owner/repo/releases/latest/download/update.json"
        );
    }

    #[test]
    fn archive_name_strips_query() {
        assert_eq!(
            archive_name("https://x/y/plotsmith-linux-x64.tar.gz?token=1"),
            "plotsmith-linux-x64.tar.gz"
        );
    }
}
