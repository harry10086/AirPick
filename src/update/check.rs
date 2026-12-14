// SPDX-License-Identifier: GPL-3.0-only
//! 检查更新（SYS-7）：按镜像顺序取 `latest.json` → 验签 → 比版本。
//!
//! 在后台线程跑（网络 I/O 不能碰主消息循环），结果写入 `state`。

use super::Update;
use super::endpoints;
use super::http;
use super::manifest::Manifest;
use super::state::{self, Phase};
use super::version::{self, Version};

/// 检查结果。
pub enum Checked {
    /// 已是最新。
    UpToDate,
    /// 发现新版本（已验签）。
    Available(Update),
}

/// 同步检查：
/// 1) 优先依次尝试各镜像获取已签名的 `latest.json` 并验签；
/// 2) 若仓库未发布 `latest.json`（如未配置签名私钥的 Fork Release），自动回退查询 GitHub Releases API，
///    正确识别「已是最新」或「发现新版本」（不再把 404 误报为检查失败/重试）。
/// 用户点了「跳过此版本」时，该版本的清单视为「已是最新」。
pub fn check(skipped: Option<&str>) -> Result<Checked, String> {
    let mut errors = Vec::new();
    for url in endpoints::candidates(endpoints::LATEST_MANIFEST) {
        match fetch_manifest(&url) {
            Ok(manifest) => {
                // 验签在最前面：不验签就不该相信清单里的任何字段
                manifest.verify()?;
                return evaluate_manifest(manifest, skipped);
            }
            // 单个镜像失败继续试下一个；全部失败时把最后一个原因带出去
            Err(e) => errors.push(e),
        }
    }
    match fetch_github_release(endpoints::LATEST_RELEASE_API) {
        Ok(manifest) => evaluate_manifest(manifest, skipped),
        Err(api_err) => Err(errors.pop().unwrap_or(api_err)),
    }
}

fn evaluate_manifest(manifest: Manifest, skipped: Option<&str>) -> Result<Checked, String> {
    let remote =
        Version::parse(&manifest.version).ok_or_else(|| format!("清单版本号无法解析：{}", manifest.version))?;
    if let Some(skip) = skipped
        && skip == manifest.version
    {
        return Ok(Checked::UpToDate);
    }
    if !remote.is_newer_than(&version::current()) {
        return Ok(Checked::UpToDate);
    }
    Ok(Checked::Available(Update {
        manifest,
        version: remote,
    }))
}

#[derive(serde::Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    published_at: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(serde::Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    digest: Option<String>,
}

/// 从 GitHub Releases API 解析最新版本与 `.exe` 资产（支持 GitHub 自动提供的 `sha256:...` 摘要）。
fn fetch_github_release(url: &str) -> Result<Manifest, String> {
    let bytes = http::get_bytes(url)?;
    parse_github_release(&bytes)
}

fn parse_github_release(bytes: &[u8]) -> Result<Manifest, String> {
    let rel: GhRelease = serde_json::from_slice(bytes).map_err(|e| format!("Release 数据非法：{e}"))?;
    let version = rel.tag_name.trim().trim_start_matches(['v', 'V']).to_string();
    let exe = rel
        .assets
        .iter()
        .find(|a| a.name.to_ascii_lowercase().ends_with(".exe"));
    let url = exe.map(|a| a.browser_download_url.clone()).unwrap_or_default();
    let sha256 = exe
        .and_then(|a| a.digest.as_deref())
        .and_then(|d| d.strip_prefix("sha256:"))
        .unwrap_or("")
        .to_string();
    Ok(Manifest {
        version,
        pub_date: rel.published_at,
        notes: rel.body,
        url,
        sha256,
        signature: String::new(),
    })
}

/// 取并解析清单（不做验签，由调用方统一处理）。
fn fetch_manifest(url: &str) -> Result<Manifest, String> {
    let bytes = http::get_bytes(url)?;
    serde_json::from_slice(&bytes).map_err(|e| format!("清单格式非法：{e}"))
}

/// 后台检查并在结束后写回全局状态；发现新版本时回调 `on_found`（用于弹托盘提示）。
pub fn check_in_background(skipped: Option<String>) {
    if state::is_busy() {
        return;
    }
    state::set(Phase::Checking);
    std::thread::spawn(move || {
        let next = match check(skipped.as_deref()) {
            Ok(Checked::UpToDate) => Phase::UpToDate,
            Ok(Checked::Available(u)) => {
                let version = u.manifest.version.clone();
                super::set_pending(u);
                // 静默检查也要让用户知道有新版本（不弹模态框，走托盘气泡）
                super::notify::wake_main_on_update();
                Phase::Available { version }
            }
            Err(e) => Phase::Failed(e),
        };
        state::set(next);
        // 通知界面刷新（主窗口句柄由设置面板打开时登记）
        super::notify::wake_ui();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 端到端：走真实加速线路取线上 `latest.json` → 验签 → 比版本。
    /// 依赖已发布的 Release，手动跑：`cargo test update::check -- --ignored`
    #[test]
    #[ignore = "需要网络与已发布的 latest.json"]
    fn checks_real_release() {
        let checked = check(None).unwrap_or_else(|e| panic!("应能取到并验签线上清单：{e}"));
        match checked {
            // 本地版本已是最新（刚发版时的情况）
            Checked::UpToDate => {}
            // 线上已更新的版本：确认清单字段完整
            Checked::Available(u) => {
                assert!(!u.manifest.url.is_empty(), "清单 url 不应为空");
                assert_eq!(u.manifest.sha256.len(), 64, "摘要应为 64 位十六进制");
                assert!(u.version.is_newer_than(&version::current()));
            }
        }
    }

    /// 清单解析：缺少必填字段应报错，多余字段应忽略（向前兼容）。
    #[test]
    fn manifest_json_shape() {
        let ok = r#"{"version":"0.7.0","url":"https://github.com/x/y.exe","sha256":"ab","signature":"cd","extra":1}"#;
        let m: Manifest = serde_json::from_str(ok).expect("应能解析");
        assert_eq!(m.version, "0.7.0");
        assert_eq!(m.notes, "", "可选字段缺省为空串");

        let bad = r#"{"version":"0.7.0"}"#;
        assert!(
            serde_json::from_str::<Manifest>(bad).is_err(),
            "缺 url/sha256/signature 应报错"
        );
    }

    #[test]
    fn parses_github_release_fallback() {
        let json = br#"{
            "tag_name": "v1.1.4",
            "published_at": "2026-12-14T06:50:00Z",
            "body": "notes",
            "assets": [
                {"name": "AirPick-v1.1.4-win-x64.zip", "browser_download_url": "https://github.com/harry10086/AirPick/releases/download/v1.1.4/AirPick-v1.1.4-win-x64.zip"},
                {"name": "AirPick-v1.1.4-win-x64.exe", "browser_download_url": "https://github.com/harry10086/AirPick/releases/download/v1.1.4/AirPick-v1.1.4-win-x64.exe", "digest": "sha256:0123456789abcdef"}
            ]
        }"#;
        let m = parse_github_release(json).expect("应能解析 GitHub Release JSON");
        assert_eq!(m.version, "1.1.4");
        assert!(m.url.ends_with("AirPick-v1.1.4-win-x64.exe"));
        assert_eq!(m.sha256, "0123456789abcdef");
    }
}
