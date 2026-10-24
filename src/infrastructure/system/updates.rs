//! 系统补丁检查。
//!
//! 面板可能装在 Ubuntu、Debian、CentOS、Rocky…… 所以先认发行版、再挑包管理器，
//! 而不是写死一个 `apt`。认不出来的系统如实报"不支持"，不猜。

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UpdatePackage {
    pub name: String,
    pub current: String,
    pub candidate: String,
    /// 是不是安全更新。这个数直接参与首页的运行评分，所以尽量判准。
    pub security: bool,
    /// 更新类型：security（漏洞）/ bugfix（缺陷修复）/ enhancement（功能改进）/
    /// updates（常规更新）/ backports（向后移植）。空 = 没判出来。
    #[serde(default)]
    pub kind: String,
    /// 严重程度（安全公告给出）：critical / important / moderate / low。
    #[serde(default)]
    pub severity: String,
    /// 一句话说明这个包 / 这条公告是干嘛的。
    #[serde(default)]
    pub summary: String,
    /// 下载大小（字节）。0 = 没查到。
    #[serde(default)]
    pub download_size: i64,
    /// 安装后占用（字节）。0 = 没查到。
    #[serde(default)]
    pub installed_size: i64,
    /// 上游发布日期（YYYY-MM-DD）。空 = 包管理器元数据里没有。
    #[serde(default)]
    pub released: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UpdateReport {
    /// 认出来的发行版名，例如 "Ubuntu 22.04.3 LTS"。
    pub distro: String,
    /// 包管理器：apt / dnf / yum / 空字符串。
    pub manager: String,
    pub supported: bool,
    pub checked_at: String,
    pub total: i64,
    pub security: i64,
    pub packages: Vec<UpdatePackage>,
    /// 出错或说明（比如"未识别的发行版"）。
    pub message: String,
}

#[derive(Debug, Clone, Default)]
struct Distro {
    name: String,
    id: String,
    id_like: String,
}

/// 读 `/etc/os-release`。这是各发行版都提供的标准文件，比自己猜 `/etc/redhat-release` 可靠。
fn read_distro() -> Distro {
    let Ok(text) = std::fs::read_to_string("/etc/os-release") else {
        return Distro::default();
    };
    let field = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(&format!("{key}=")))
            .map(|v| v.trim().trim_matches('"').to_string())
            .unwrap_or_default()
    };
    let name = field("PRETTY_NAME");
    Distro {
        name: if name.is_empty() { field("NAME") } else { name },
        id: field("ID").to_lowercase(),
        id_like: field("ID_LIKE").to_lowercase(),
    }
}

fn has(cmd: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {cmd} >/dev/null 2>&1")])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// 单条命令的超时。`check-update` 要读包管理器元数据，慢的时候能到几十秒。
const CMD_TIMEOUT: Duration = Duration::from_secs(60);

/// 跑一条命令拿 stdout+stderr。
///
/// 超时用 Rust 自己轮询 try_wait 实现，**不调外部的 `timeout` 命令** —— 那是 GNU
/// coreutils 的东西，macOS 上没有（得装 gtimeout），而面板的开发环境恰恰是 macOS：
/// 少了它，整条 apt 分支会以"执行 timeout 失败"告终，看起来像不支持这个系统。
///
/// 顺带说明：这里不边跑边读管道，靠的是"命令输出不会撑满 64KB 管道缓冲"这个前提。
/// `apt-get -s upgrade` 的输出量在几 KB 量级，够用。
fn run(cmd: &str, args: &[&str]) -> Result<String, String> {
    let mut child = Command::new(cmd)
        .args(args)
        // 用 C locale：报错和字段名都是英文，解析才稳。
        .env("LANG", "C")
        .env("LC_ALL", "C")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("执行 {cmd} 失败: {e}"))?;

    let deadline = Instant::now() + CMD_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(150))
            }
            Ok(None) => {
                let _ = child.kill();
                return Err(format!("{cmd} 超时（{}s）", CMD_TIMEOUT.as_secs()));
            }
            Err(e) => return Err(format!("等待 {cmd} 失败: {e}")),
        }
    }

    let out = child
        .wait_with_output()
        .map_err(|e| format!("读取 {cmd} 输出失败: {e}"))?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    Ok(text)
}

/// 解析 `apt-get -s upgrade` 的模拟输出。
///
/// 一行长这样：`Inst libssl3 [3.0.2-0ubuntu1.10] (3.0.2-0ubuntu1.12 Ubuntu:22.04/jammy-security [amd64])`
/// 括号里那段是"来源"，安全更新会带 `-security`，据此判断。
fn parse_apt(text: &str) -> Vec<UpdatePackage> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("Inst ") else {
            continue;
        };
        let mut parts = rest.splitn(2, ' ');
        let name = parts.next().unwrap_or_default().to_string();
        let tail = parts.next().unwrap_or_default();

        let current = tail
            .split_once('[')
            .and_then(|(_, r)| r.split_once(']'))
            .map(|(v, _)| v.trim().to_string())
            .unwrap_or_default();
        let inside = tail
            .split_once('(')
            .and_then(|(_, r)| r.rsplit_once(')'))
            .map(|(v, _)| v.to_string())
            .unwrap_or_default();

        out.push(UpdatePackage {
            name,
            current,
            candidate: inside.split_whitespace().next().unwrap_or_default().to_string(),
            security: inside.to_lowercase().contains("security"),
            kind: apt_kind(&inside),
            ..Default::default()
        });
    }
    out
}

/// 从 `-s upgrade` 的来源串里认更新通道：`Ubuntu:22.04/jammy-security [amd64]`
/// 取 `/` 后面那段。安全通道是漏洞，backports 是向后移植，其余算常规更新。
fn apt_kind(inside: &str) -> String {
    let suite = inside
        .split_whitespace()
        .find(|t| t.contains('/'))
        .and_then(|t| t.split('/').next_back())
        .unwrap_or_default()
        .to_lowercase();
    if suite.contains("security") {
        "security".into()
    } else if suite.contains("backports") {
        "backports".into()
    } else if !suite.is_empty() {
        "updates".into()
    } else {
        String::new()
    }
}

/// apt 元数据里能查到的单包信息（候选版本那一 stanza）。
#[derive(Default, Clone)]
struct AptMeta {
    version: String,
    summary: String,
    installed_size: i64,
    download_size: i64,
}

/// 解析 `apt-cache show --no-all-versions` 的输出（每包恰好一个 stanza）。
fn parse_apt_cache(text: &str) -> std::collections::HashMap<String, AptMeta> {
    use std::collections::HashMap;
    let mut map: HashMap<String, AptMeta> = HashMap::new();
    let mut cur: Option<(String, AptMeta)> = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Package:") {
            if let Some((k, v)) = cur.take() {
                map.insert(k, v);
            }
            cur = Some((rest.trim().to_string(), AptMeta::default()));
            continue;
        }
        let Some((name, meta)) = cur.as_mut() else { continue };
        if let Some(v) = line.strip_prefix("Version:") {
            meta.version = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("Installed-Size:") {
            // 单位是 KB，统一成字节。
            meta.installed_size = v.trim().parse::<i64>().unwrap_or(0) * 1024;
        } else if let Some(v) = line.strip_prefix("Size:") {
            meta.download_size = v.trim().parse().unwrap_or(0);
        } else if let Some(v) = line
            .strip_prefix("Description-en:")
            .or_else(|| line.strip_prefix("Description:"))
        {
            if meta.summary.is_empty() {
                meta.summary = clip_summary(v.trim());
            }
        } else if line.starts_with("N:") {
            continue;
        }
    }
    if let Some((k, v)) = cur.take() {
        map.insert(k, v);
    }
    map
}

/// 给 apt 的包补描述和大小。元数据里没有发布日期，那格留空。
fn enrich_apt(packages: &mut [UpdatePackage]) {
    for chunk in packages.chunks_mut(20) {
        let metas = {
            let mut args: Vec<&str> = vec!["show", "--no-all-versions"];
            args.extend(chunk.iter().map(|p| p.name.as_str()));
            match run("apt-cache", &args) {
                Ok(text) => parse_apt_cache(&text),
                Err(_) => continue,
            }
        };
        for p in chunk.iter_mut() {
            let Some(m) = metas.get(&p.name) else { continue };
            // 版本对得上才采信；多架构/多版本对不上时宁可留空，别张冠李戴。
            if m.version == p.candidate {
                p.summary = m.summary.clone();
                p.installed_size = m.installed_size;
                p.download_size = m.download_size;
            }
        }
    }
}

/// 解析 `dnf/yum info` 的输出，只要 Available 段（Installed 那份是旧的，没用）。
/// 返回 包名 → (下载大小, 一句话说明)。
fn parse_rpm_info(text: &str) -> std::collections::HashMap<String, (i64, String)> {
    use std::collections::HashMap;
    let mut map: HashMap<String, (i64, String)> = HashMap::new();
    let mut available = false;
    let mut name = String::new();
    let mut cur: (i64, String) = (0, String::new());
    for raw in text.lines() {
        let t = raw.trim();
        match t {
            "Available Packages" => {
                available = true;
                continue;
            }
            "Installed Packages" => {
                available = false;
                continue;
            }
            _ => {}
        }
        if !available {
            continue;
        }
        if t.is_empty() {
            // 块结束，先攒下的这包收进结果。
            if !name.is_empty() {
                map.insert(std::mem::take(&mut name), std::mem::take(&mut cur));
            }
            continue;
        }
        let Some((k, v)) = t.split_once(':') else { continue };
        let (k, v) = (k.trim(), v.trim());
        match k {
            "Name" => {
                if !name.is_empty() {
                    map.insert(std::mem::take(&mut name), std::mem::take(&mut cur));
                }
                name = v.to_string();
            }
            "Size" => cur.0 = parse_dnf_size(v),
            "Summary" if cur.1.is_empty() => cur.1 = clip_summary(v),
            _ => {}
        }
    }
    if !name.is_empty() {
        map.insert(name, cur);
    }
    map
}

/// dnf 的人性化大小："1.2 M" / "543 k" / "2.3 G" → 字节。
fn parse_dnf_size(s: &str) -> i64 {
    let mut num = String::new();
    let mut unit = String::new();
    for c in s.trim().chars() {
        if c.is_ascii_digit() || c == '.' {
            if unit.is_empty() {
                num.push(c);
            } else {
                break;
            }
        } else if !c.is_whitespace() {
            unit.push(c.to_ascii_lowercase());
        }
    }
    let v: f64 = num.parse().unwrap_or(0.0);
    let mult = match unit.as_str() {
        "k" => 1024.0,
        "m" => 1024.0 * 1024.0,
        "g" => 1024.0 * 1024.0 * 1024.0,
        "t" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => 1.0,
    };
    (v * mult) as i64
}

/// 从 NVRA 里取包名：`openssl-libs-1:3.0.7-27.el9.x86_64` → `openssl-libs`。
/// 版本段的特征是「数字开头、带 `.` 或 `:`」（纯数字的段可能是包名的一部分，
/// 比如 java-21-openjdk），找到第一个这样的 `-` 切下去。
fn pkg_base_name(nvra: &str) -> String {
    const ARCHES: &[&str] = &[
        "noarch", "x86_64", "i686", "i386", "aarch64", "armv7hl", "ppc64le", "s390x", "riscv64",
        "src",
    ];
    let t = nvra.trim();
    // 去掉架构后缀（只认知名架构，别把 release 里的 .el9 当架构吞了）。
    let stem = match t.rsplit_once('.') {
        Some((s, arch)) if ARCHES.contains(&arch) => s,
        _ => t,
    };
    let bytes = stem.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'-' && bytes.get(i + 1).is_some_and(|c| c.is_ascii_digit()) {
            let rest = &stem[i + 1..];
            let seg = rest.split('-').next().unwrap_or(rest);
            let versionish = seg.starts_with(|c: char| c.is_ascii_digit())
                && (seg.contains('.') || seg.contains(':'));
            if versionish {
                return stem[..i].to_string();
            }
        }
    }
    stem.to_string()
}

/// `updateinfo list` 的一行 → (公告 ID, 严重程度, 包名)。
/// 行长这样：`ALSA-2024:1234  important/Sec.  openssl-1:3.0.7-27.el9.x86_64`。
fn parse_updateinfo_list_line(line: &str) -> Option<(String, String, String)> {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    if tokens.len() < 3 {
        return None;
    }
    let id = tokens[0];
    // 公告 ID 长得像 ALSA-2024:1234 / FEDORA-2024-abc：带字母、带数字。
    let plausible = id.contains('-')
        && id.chars().any(|c| c.is_ascii_digit())
        && id.chars().next().is_some_and(|c| c.is_ascii_uppercase());
    if !plausible {
        return None;
    }
    let severity = tokens[1]
        .split('/')
        .next()
        .unwrap_or_default()
        .to_lowercase();
    Some((id.to_string(), severity, pkg_base_name(tokens[tokens.len() - 1])))
}

/// 公告详情（`updateinfo info`）：发布日期和描述。
#[derive(Default, Clone)]
struct AdvisoryMeta {
    updated: String,
    description: String,
}

fn parse_updateinfo_info(text: &str) -> std::collections::HashMap<String, AdvisoryMeta> {
    use std::collections::HashMap;
    // 公告里的结构化字段。注意顺序：「Updated packages:」必须排在「Updated:」前，
    // 否则会被当成日期读进来。
    const KEYS: &[&str] = &[
        "Update ID:",
        "Updated packages:",
        "Updated:",
        "Type:",
        "Severity:",
        "Issued:",
        "Created:",
        "URLs:",
        "URL:",
        "Files:",
        "Conflicts:",
        "Provides:",
        "Sizes:",
        "Vendor:",
        "Status:",
        "Release:",
        "References:",
        "Description:",
    ];
    let mut map: HashMap<String, AdvisoryMeta> = HashMap::new();
    let mut cur_id = String::new();
    let mut cur = AdvisoryMeta::default();
    let mut collecting_desc = false;
    for raw in text.lines() {
        let t = raw.trim();
        if let Some(v) = t.strip_prefix("Update ID:") {
            if !cur_id.is_empty() {
                map.insert(std::mem::take(&mut cur_id), std::mem::take(&mut cur));
            }
            cur_id = v.trim().to_string();
            collecting_desc = false;
            continue;
        }
        if t.is_empty() {
            continue;
        }
        let is_key = KEYS.iter().any(|k| t.starts_with(k));
        if is_key {
            if let Some(v) = t.strip_prefix("Updated:") {
                cur.updated = v.trim().get(..10).unwrap_or(v.trim()).to_string();
            }
            if t.starts_with("Description:") {
                cur.description.clear();
                collecting_desc = true;
            } else {
                collecting_desc = false;
            }
            continue;
        }
        // 描述正文：带缩进的续行。页面上只要一句话，封顶 200 字。
        if collecting_desc && raw.starts_with(char::is_whitespace) && cur.description.chars().count() < 200
        {
            if !cur.description.is_empty() {
                cur.description.push(' ');
            }
            cur.description.push_str(t);
            cur.description = clip_summary(&cur.description);
        }
    }
    if !cur_id.is_empty() {
        map.insert(cur_id, cur);
    }
    map
}

/// 给 dnf/yum 的包补类型、严重程度、日期、描述和大小。
///
/// 全部 best-effort：命令失败、输出认不出来都跳过，页面退回"只有名字和版本"。
fn enrich_rpm(manager: &str, packages: &mut [UpdatePackage]) {
    // ① 大小 + 描述：`dnf -q info`。分批，输出别撑爆管道缓冲。
    for chunk in packages.chunks_mut(30) {
        let metas = {
            let mut args: Vec<&str> = vec!["-q", "info"];
            args.extend(chunk.iter().map(|p| p.name.as_str()));
            match run(manager, &args) {
                Ok(text) => parse_rpm_info(&text),
                Err(_) => continue,
            }
        };
        for p in chunk.iter_mut() {
            let base = p.name.rsplit_once('.').map(|(b, _)| b).unwrap_or(&p.name);
            if let Some((size, summary)) = metas.get(base) {
                p.download_size = *size;
                p.summary = summary.clone();
            }
        }
    }

    // ② 安全公告：`updateinfo list` 给 包→公告ID+严重程度，`updateinfo info` 给 日期+描述。
    let Ok(list) = run(manager, &["-q", "updateinfo", "list", "available", "--security"]) else {
        return;
    };
    let mut by_pkg: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut severities: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for line in list.lines() {
        if let Some((id, sev, name)) = parse_updateinfo_list_line(line) {
            by_pkg.insert(name.clone(), id.clone());
            severities.insert(name, sev);
        }
    }
    if by_pkg.is_empty() {
        return;
    }

    let mut advisories: std::collections::HashMap<String, AdvisoryMeta> =
        std::collections::HashMap::new();
    let ids: Vec<String> = by_pkg.values().cloned().collect();
    let ids: std::collections::BTreeSet<String> = ids.into_iter().collect();
    for chunk in ids.iter().collect::<Vec<_>>().chunks(15) {
        let mut args: Vec<&str> = vec!["-q", "updateinfo", "info"];
        args.extend(chunk.iter().map(|s| s.as_str()));
        if let Ok(text) = run(manager, &args) {
            advisories.extend(parse_updateinfo_info(&text));
        }
    }

    for p in packages.iter_mut() {
        let base = p.name.rsplit_once('.').map(|(b, _)| b).unwrap_or(&p.name);
        p.kind = "security".into();
        if let Some(sev) = severities.get(base) {
            p.severity = sev.clone();
        }
        if let Some(id) = by_pkg.get(base) {
            if let Some(a) = advisories.get(id) {
                p.released = a.updated.clone();
                if p.summary.is_empty() {
                    p.summary = a.description.clone();
                }
            }
        }
    }
}

/// 摘要只留一句话，别把整个公告抄进列表。
fn clip_summary(s: &str) -> String {
    let s = s.trim();
    if s.chars().count() <= 200 {
        s.to_string()
    } else {
        let head: String = s.chars().take(200).collect();
        format!("{head}…")
    }
}

/// 解析 `dnf/yum check-update --security` 的输出。
///
/// 内容行是三列：`name.arch  version  repo`；标题、提示行都不是三列。
fn parse_rpm(text: &str) -> Vec<UpdatePackage> {
    let mut out = Vec::new();
    for line in text.lines() {
        if line.starts_with(' ') || line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() != 3 {
            continue;
        }
        // 过滤掉 "Obsoleting Packages" 之类的说明性行。
        if cols[1].starts_with('[') || cols[2].starts_with('[') {
            continue;
        }
        out.push(UpdatePackage {
            name: cols[0].to_string(),
            current: String::new(),
            candidate: cols[1].to_string(),
            // `--security` 已经过滤过了，列出来的都是安全更新。
            security: true,
            kind: if cols[2].to_lowercase().contains("security") {
                "security".into()
            } else {
                String::new()
            },
            ..Default::default()
        });
    }
    out
}

pub fn check() -> UpdateReport {
    let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let distro = read_distro();
    let mut report = UpdateReport {
        distro: if distro.name.is_empty() {
            "未知系统".into()
        } else {
            distro.name.clone()
        },
        checked_at: now,
        ..Default::default()
    };

    let debian_like = distro.id_like.contains("debian") || matches!(distro.id.as_str(), "ubuntu" | "debian" | "linuxmint" | "pop");
    let rhel_like = distro.id_like.contains("rhel") || distro.id_like.contains("fedora") || matches!(distro.id.as_str(), "centos" | "rhel" | "rocky" | "almalinux" | "fedora" | "ol" | "amzn");

    let (manager, packages) = if (debian_like || has("apt-get")) && has("apt-get") {
        (
            "apt",
            run("apt-get", &["-s", "-o", "Debug::NoLocking=1", "upgrade"]).map(|t| parse_apt(&t)),
        )
    } else if (rhel_like || has("dnf")) && has("dnf") {
        (
            "dnf",
            // 只关心安全更新：全量升级会带上内核、glibc 这类需要重启的东西，
            // 那属于"计划内维护"，不该在首页上催。
            run("dnf", &["-q", "check-update", "--security"]).map(|t| parse_rpm(&t)),
        )
    } else if (rhel_like || has("yum")) && has("yum") {
        (
            "yum",
            run("yum", &["-q", "check-update", "--security"]).map(|t| parse_rpm(&t)),
        )
    } else {
        report.supported = false;
        report.message = "未识别的发行版，暂不支持补丁检查".into();
        return report;
    };

    report.manager = manager.to_string();
    match packages {
        Ok(mut list) => {
            report.supported = true;
            // 富化：类型、描述、大小、发布日期。失败不影响主流程。
            match manager {
                "apt" => enrich_apt(&mut list),
                m => enrich_rpm(m, &mut list),
            }
            report.total = list.len() as i64;
            report.security = list.iter().filter(|p| p.security).count() as i64;
            // 安全更新排在前面，页面默认看到的就是该先处理的。
            list.sort_by_key(|p| (!p.security, p.name.clone()));
            report.packages = list;
        }
        Err(e) => {
            report.supported = false;
            report.message = e;
        }
    }
    report
}

/// 安装补丁。
///
/// 只升级已经列出来的那些包（`--only-upgrade`），不装新的、不删依赖 —— 面板不该
/// 替人做"顺带升级整个系统"这种决定。返回命令的原始输出，成功失败都给人看。
pub fn apply(packages: &[String]) -> Result<String, String> {
    if packages.is_empty() {
        return Ok("没有需要修复的补丁".into());
    }
    let distro = read_distro();
    let debian_like = distro.id_like.contains("debian") || matches!(distro.id.as_str(), "ubuntu" | "debian");

    if debian_like && has("apt-get") {
        let mut args = vec!["-y", "--only-upgrade", "install"];
        args.extend(packages.iter().map(|s| s.as_str()));
        run("apt-get", &args)
    } else if has("dnf") {
        run("dnf", &["-y", "update", "--security"])
    } else if has("yum") {
        run("yum", &["-y", "update", "--security"])
    } else {
        Err("未识别的发行版，无法自动修复".into())
    }
}

/// 后台定期检查的间隔。安全更新不是分钟级变化的东西，六小时足够新。
pub const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

#[cfg(test)]
mod tests {
    use super::*;

    /// 真实的 `apt-get -s upgrade` 片段（Ubuntu）。
    const APT_SAMPLE: &str = "\
NOTE: This is only a simulation!
Reading package lists...
Building dependency tree...
The following packages will be upgraded:
  libssl3 openssl tzdata
3 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.
Inst libssl3 [3.0.2-0ubuntu1.10] (3.0.2-0ubuntu1.12 Ubuntu:22.04/jammy-security [amd64])
Inst openssl [3.0.2-0ubuntu1.10] (3.0.2-0ubuntu1.12 Ubuntu:22.04/jammy-security [amd64])
Inst tzdata [2024a-0ubuntu0.22.04] (2024b-0ubuntu0.22.04 Ubuntu:22.04/jammy-updates [all])
Conf libssl3 (3.0.2-0ubuntu1.12 Ubuntu:22.04/jammy-security [amd64])
";

    #[test]
    fn apt_解析出版本并且区分安全更新() {
        let list = parse_apt(APT_SAMPLE);
        assert_eq!(list.len(), 3, "只认 Inst 行，Conf 行不算");
        assert_eq!(list[0].name, "libssl3");
        assert_eq!(list[0].current, "3.0.2-0ubuntu1.10");
        assert_eq!(list[0].candidate, "3.0.2-0ubuntu1.12");
        assert!(list[0].security, "来源里带 -security 就是安全更新");
        assert!(!list[2].security, "jammy-updates 不是安全通道");
    }

    /// 真实的 `dnf check-update --security` 片段。
    const DNF_SAMPLE: &str = "\

Last metadata expiration check: 0:12:31 ago on Mon 06 Oct 2026.

openssl.x86_64          1:3.0.7-27.el9      update-security
openssl-libs.x86_64     1:3.0.7-27.el9      update-security
";

    #[test]
    fn dnf_只取三列的内容行() {
        let list = parse_rpm(DNF_SAMPLE);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "openssl.x86_64");
        assert_eq!(list[0].candidate, "1:3.0.7-27.el9");
        assert!(list[0].security, "--security 过滤过的，列出来就是安全更新");
    }

    #[test]
    fn 认不出的输出不会崩也不会瞎给数据() {
        assert!(parse_apt("").is_empty());
        assert!(parse_apt("E: Could not open lock file").is_empty());
        assert!(parse_rpm("Obsoleting Packages\nsomething odd").is_empty());
    }

    #[test]
    fn apt_能认出更新通道() {
        assert_eq!(apt_kind("3.0.2-0ubuntu1.12 Ubuntu:22.04/jammy-security [amd64]"), "security");
        assert_eq!(apt_kind("2024b-0ubuntu0.22.04 Ubuntu:22.04/jammy-updates [all]"), "updates");
        assert_eq!(apt_kind("1.0 Ubuntu:24.04/noble-backports [all]"), "backports");
    }

    #[test]
    fn apt_cache_解析出描述和大小() {
        let text = "\
Package: libssl3
Version: 3.0.2-0ubuntu1.12
Installed-Size: 5936
Size: 1998034
Description-en: Secure Sockets Layer toolkit - shared libraries
 This is a longer body that should be ignored.
N: There is 1 additional record.
";
        let metas = parse_apt_cache(text);
        let m = metas.get("libssl3").expect("应该有 libssl3");
        assert_eq!(m.version, "3.0.2-0ubuntu1.12");
        assert_eq!(m.summary, "Secure Sockets Layer toolkit - shared libraries");
        assert_eq!(m.installed_size, 5936 * 1024);
        assert_eq!(m.download_size, 1_998_034);
    }

    #[test]
    fn dnf_info_只取_available_段() {
        let text = "\
Installed Packages
Name       : openssl
Arch       : x86_64
Size       : 1.2 M
Summary    : 旧版描述

Available Packages
Name       : openssl
Arch       : x86_64
Size       : 1.5 M
Summary    : 工具集
";
        let metas = parse_rpm_info(text);
        let (size, summary) = metas.get("openssl").expect("应该有 openssl");
        assert_eq!(*size, 1_572_864, "1.5 M ≈ 1.5 MiB，且必须取 Available 那份");
        assert_eq!(summary, "工具集");
    }

    #[test]
    fn dnf_大小能解析人性化单位() {
        assert_eq!(parse_dnf_size("1.2 M"), (1.2 * 1024.0 * 1024.0) as i64);
        assert_eq!(parse_dnf_size("543 k"), 543 * 1024);
        assert_eq!(parse_dnf_size("2.3 G"), (2.3 * 1024.0 * 1024.0 * 1024.0) as i64);
        assert_eq!(parse_dnf_size("123456"), 123456);
        assert_eq!(parse_dnf_size(""), 0);
    }

    #[test]
    fn nvra_能剥出包名() {
        assert_eq!(pkg_base_name("openssl-1:3.0.7-27.el9.x86_64"), "openssl");
        assert_eq!(pkg_base_name("openssl-libs-1:3.0.7-27.el9.x86_64"), "openssl-libs");
        assert_eq!(pkg_base_name("kernel-5.14.0-123.el9.noarch"), "kernel");
    }

    #[test]
    fn updateinfo_list_能读出公告和严重程度() {
        let (id, sev, name) =
            parse_updateinfo_list_line("ALSA-2024:1234  important/Sec.  openssl-libs-1:3.0.7-27.el9.x86_64")
                .expect("能解析");
        assert_eq!(id, "ALSA-2024:1234");
        assert_eq!(sev, "important");
        assert_eq!(name, "openssl-libs");
        assert!(parse_updateinfo_list_line("Last metadata expiration check: 0:12:31 ago").is_none());
    }

    #[test]
    fn updateinfo_info_能读出日期和描述() {
        let text = "\
====================================================================
 ALSA-2024:1234: openssl security update — important
====================================================================
   Update ID: ALSA-2024:1234
      Type: security
   Updated: 2024-09-30 08:00:00
   Severity: Important
   Description:
       A flaw was found in OpenSSL. This is a long description.
       Second line of the description.
   Updated packages:
       openssl-1:3.0.7-27.el9.x86_64
";
        let map = parse_updateinfo_info(text);
        let a = map.get("ALSA-2024:1234").expect("应该有公告");
        assert_eq!(a.updated, "2024-09-30");
        assert!(a.description.contains("A flaw was found"), "描述应该抓到：{}", a.description);
    }
}
