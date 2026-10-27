//! 虚拟内存（swap）。
//!
//! 面板以前只有一张占位图 —— 用户在 `/system/swap` 看不到任何可操作的东西。
//! 这里补上「看得见 + 改得动」：读 `/proc/swaps` 给出当前状态，用 `/swapfile`
//! 建/调 swap，并同步写 `/etc/fstab`，重启后还在。
//!
//! 只管理**文件型** swap（`/swapfile`）。分区型 swap 要动分区表，风险不是这个
//! 页面该承担的 —— 检测到分区 swap 时如实说明，让人去用 `parted`/`lvextend`。

use std::process::Command;
use std::time::Duration;

use serde::Serialize;

use crate::infrastructure::exec::run;

/// swap 文件固定放这里：和绝大多数发行版文档一致，也方便一眼找到。
const SWAPFILE: &str = "/swapfile";
const FSTAB: &str = "/etc/fstab";
const STEP_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, Serialize, Default)]
pub struct SwapEntry {
    pub path: String,
    /// `file` | `partition`
    pub kind: String,
    /// 字节。
    pub size: u64,
    pub used: u64,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct SwapStatus {
    /// 字节。0 表示这台机器没开 swap。
    pub total: u64,
    pub used: u64,
    pub free: u64,
    pub entries: Vec<SwapEntry>,
    /// 面板能管的那个 swap 文件当前是否存在。
    pub file_exists: bool,
    /// 有没有分区型 swap —— 有的话面板不接管，只展示。
    pub has_partition: bool,
}

/// 读 `/proc/swaps`。字段是 KiB。
pub fn status() -> SwapStatus {
    let mut out = SwapStatus::default();
    let Ok(raw) = std::fs::read_to_string("/proc/swaps") else {
        return out;
    };
    for line in raw.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 4 {
            continue;
        }
        let size_kb: u64 = cols[2].parse().unwrap_or(0);
        let used_kb: u64 = cols[3].parse().unwrap_or(0);
        let kind = cols[1].to_string();
        out.total += size_kb * 1024;
        out.used += used_kb * 1024;
        if kind == "partition" {
            out.has_partition = true;
        }
        out.entries.push(SwapEntry {
            path: cols[0].to_string(),
            kind,
            size: size_kb * 1024,
            used: used_kb * 1024,
        });
    }
    out.free = out.total.saturating_sub(out.used);
    out.file_exists = std::path::Path::new(SWAPFILE).exists();
    out
}

/// 建/调 swap 文件，大小单位 MB。改完立即生效并写进 fstab。
pub fn set_swapfile(size_mb: u64) -> Result<String, String> {
    if !is_root() {
        return Err("设置虚拟内存需要 root".into());
    }
    if !(128..=65536).contains(&size_mb) {
        return Err("大小给得不合理：128 MB 到 64 GB 之间".into());
    }
    if status().has_partition {
        return Err(
            "这台机器的 swap 是一个分区，面板只管理 /swapfile 文件型 swap。\
             要调整分区建议用 parted / lvextend，别在面板里动。"
                .into(),
        );
    }

    // 空间检查：swap 文件会真的占盘。留 512 MB 余量，别把根分区撑满 —— 那比
    // 没有 swap 严重得多（系统会直接有问题）。
    let free = root_free_bytes().unwrap_or(0);
    let need = size_mb * 1024 * 1024;
    if free > 0 && free < need + 512 * 1024 * 1024 {
        return Err(format!(
            "根分区剩余 {}，建 {} 的 swap 不够（至少还要留 512 MB）。先清点空间再来。",
            human(free),
            human(need)
        ));
    }

    // 已有的先撤下来，不然 mkswap 会报 "正在使用"。
    if status().entries.iter().any(|e| e.path == SWAPFILE) {
        let _ = run(
            "关闭现有 swapfile",
            Command::new("swapoff").arg(SWAPFILE),
            STEP_TIMEOUT,
        );
    }
    if std::path::Path::new(SWAPFILE).exists() {
        std::fs::remove_file(SWAPFILE).map_err(|e| format!("删除旧 {SWAPFILE} 失败：{e}"))?;
    }

    let size = format!("{size_mb}M");
    // fallocate 秒建；有的文件系统（zfs / 老 ext4 的某些情况）不支持，退回 dd。
    if run(
        "创建 swap 文件（fallocate）",
        Command::new("fallocate").args(["-l", &size, SWAPFILE]),
        STEP_TIMEOUT,
    )
    .is_err()
    {
        run(
            "创建 swap 文件（dd）",
            Command::new("dd").args([
                "if=/dev/zero",
                &format!("of={SWAPFILE}"),
                "bs=1M",
                &format!("count={size_mb}"),
                "status=none",
            ]),
            STEP_TIMEOUT,
        )?;
    }

    run(
        "设置权限 600",
        Command::new("chmod").args(["600", SWAPFILE]),
        STEP_TIMEOUT,
    )?;
    run("格式化 swap", Command::new("mkswap").arg(SWAPFILE), STEP_TIMEOUT)?;
    run("启用 swap", Command::new("swapon").arg(SWAPFILE), STEP_TIMEOUT)?;
    persist_fstab()?;

    let st = status();
    Ok(format!(
        "已设置 {SWAPFILE} 为 {}，swap 现在共 {}（可用 {}）。已写入 {FSTAB}，重启后仍然生效。",
        human(need),
        human(st.total),
        human(st.free)
    ))
}

/// 关掉并删掉面板建的 swap 文件（分区 swap 不碰）。
pub fn disable_swapfile() -> Result<String, String> {
    if !is_root() {
        return Err("修改虚拟内存需要 root".into());
    }
    if status().entries.iter().any(|e| e.path == SWAPFILE) {
        run(
            "关闭 swapfile",
            Command::new("swapoff").arg(SWAPFILE),
            STEP_TIMEOUT,
        )?;
    }
    if std::path::Path::new(SWAPFILE).exists() {
        std::fs::remove_file(SWAPFILE).map_err(|e| format!("删除 {SWAPFILE} 失败：{e}"))?;
    }
    strip_fstab()?;
    Ok(format!("已关闭并删除 {SWAPFILE}，同时从 {FSTAB} 里去掉了对应行。"))
}

/// fstab 里补一行 `/swapfile none swap sw 0 0`（已有就不重复写）。
fn persist_fstab() -> Result<(), String> {
    let raw = std::fs::read_to_string(FSTAB).unwrap_or_default();
    if raw.lines().any(|l| is_swapfile_line(l)) {
        return Ok(());
    }
    // 先备份：fstab 写坏的后果是机器起不来，代价太大。
    let _ = std::fs::write(format!("{FSTAB}.zops-bak"), &raw);
    let mut next = raw.clone();
    if !next.ends_with('\n') && !next.is_empty() {
        next.push('\n');
    }
    next.push_str("/swapfile none swap sw 0 0\n");
    std::fs::write(FSTAB, next).map_err(|e| format!("写入 {FSTAB} 失败：{e}"))
}

/// 从 fstab 里删掉 /swapfile 那几行。
fn strip_fstab() -> Result<(), String> {
    let raw = match std::fs::read_to_string(FSTAB) {
        Ok(r) => r,
        Err(_) => return Ok(()),
    };
    if !raw.lines().any(is_swapfile_line) {
        return Ok(());
    }
    let _ = std::fs::write(format!("{FSTAB}.zops-bak"), &raw);
    let kept: Vec<&str> = raw.lines().filter(|l| !is_swapfile_line(l)).collect();
    let mut next = kept.join("\n");
    if !next.is_empty() {
        next.push('\n');
    }
    std::fs::write(FSTAB, next).map_err(|e| format!("写入 {FSTAB} 失败：{e}"))
}

/// 只认第一列就是 /swapfile 的行：注释里提到它不算。
fn is_swapfile_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        return false;
    }
    trimmed.split_whitespace().next() == Some(SWAPFILE)
}

fn root_free_bytes() -> Option<u64> {
    let out = Command::new("df").args(["-B1", "--output=avail", "/"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .nth(1)
        .and_then(|l| l.trim().parse::<u64>().ok())
}

fn is_root() -> bool {
    Command::new("id")
        .arg("-u")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "0")
        .unwrap_or(false)
}

fn human(bytes: u64) -> String {
    if bytes >= 1 << 30 {
        format!("{:.1} GB", bytes as f64 / (1u64 << 30) as f64)
    } else if bytes >= 1 << 20 {
        format!("{:.0} MB", bytes as f64 / (1u64 << 20) as f64)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 只认第一列是_swapfile_的行() {
        assert!(is_swapfile_line("/swapfile none swap sw 0 0"));
        assert!(is_swapfile_line("  /swapfile   none   swap   sw   0 0"));
        assert!(!is_swapfile_line("# /swapfile none swap sw 0 0"));
        assert!(!is_swapfile_line("/dev/mapper/swap none swap sw 0 0"));
    }

    #[test]
    fn 状态解析容忍空表() {
        // 不带参数的 status() 在本机（macOS）应当返回空状态而不是 panic。
        let st = status();
        assert!(st.total >= st.used);
    }
}
