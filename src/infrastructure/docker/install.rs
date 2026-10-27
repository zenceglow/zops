//! 自动安装 Docker。
//!
//! 面板里所有「容器 / 应用与服务 / 应用市场」都建立在 Docker 之上，只给一句
//! 「请先安装 Docker」等于把这些页面全废掉 —— 用户装这个面板就是为了不用自己
//! 敲这些命令。所以这里真的去装，并且把每一步都写进任务日志。
//!
//! 顺序按「国内机器最容易成功」排：
//!   1. 发行版仓库（docker.io / docker）—— 走本地镜像源，通常几十秒；
//!   2. Docker 官方 convenience script（get.docker.com）—— 官方文档收录，但走
//!      外网，慢线路会久一些；
//!   3. 都失败就把两边的原因一起给出来，别让人猜。

use std::process::Command;
use std::time::Duration;

use crate::infrastructure::exec::{run_with, Sink};

/// 单个安装步骤的上限。yum/apt 拉几十兆包，给足十分钟。
const STEP_TIMEOUT: Duration = Duration::from_secs(600);

/// Docker 官方 convenience script。官方文档注明它面向开发/测试：
/// 装最新稳定版、不可定制。生产环境要走发行版仓库 —— 那正是这里的第一步。
const CONVENIENCE_URL: &str = "https://get.docker.com";

pub fn install(sink: &Sink) -> Result<String, String> {
    if let Some(v) = running_version(sink) {
        return Ok(format!("Docker {v} 已经在运行，无需安装"));
    }

    // 1) 发行版仓库
    match distro_install(sink) {
        Ok(()) => return finish(sink),
        Err(e) => sink(&format!("发行版仓库没装成：{e}；改用 Docker 官方脚本")),
    }

    // 2) 官方脚本
    script_install(sink)?;
    finish(sink)
}

/// 装完的收尾：起服务、等它真能响应、报版本。
fn finish(sink: &Sink) -> Result<String, String> {
    let _ = run_with(
        "启动 Docker 并设为开机自启",
        Command::new("systemctl").args(["enable", "--now", "docker"]),
        sink,
        Duration::from_secs(120),
    );
    // daemon 刚起来时 socket 可能还没就绪，给它几秒。
    for _ in 0..10 {
        if let Some(v) = running_version(sink) {
            return Ok(format!(
                "Docker {v} 已安装并在运行。刷新页面即可使用容器、应用与服务和应用市场。"
            ));
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    Err("Docker 装上了，但守护进程没有响应 —— 在服务器上跑 systemctl status docker 看看".into())
}

/// 发行版自带/镜像仓库里的 docker 包。名字各发行版不一样，按常见程度依次试。
fn distro_install(sink: &Sink) -> Result<(), String> {
    if has("apt-get") {
        let _ = run_with(
            "更新 apt 索引",
            Command::new("apt-get").arg("update"),
            sink,
            STEP_TIMEOUT,
        );
        for pkg in ["docker.io", "docker-ce"] {
            if run_with(
                &format!("用 apt 安装 {pkg}"),
                Command::new("apt-get").args(["install", "-y", pkg]),
                sink,
                STEP_TIMEOUT,
            )
            .is_ok()
            {
                return Ok(());
            }
        }
        return Err("apt 源里没有 docker.io / docker-ce".into());
    }

    if has("dnf") {
        for pkg in ["docker", "docker-ce", "moby-engine"] {
            if run_with(
                &format!("用 dnf 安装 {pkg}"),
                Command::new("dnf").args(["install", "-y", pkg]),
                sink,
                STEP_TIMEOUT,
            )
            .is_ok()
            {
                return Ok(());
            }
        }
        return Err("dnf 源里没有 docker / docker-ce".into());
    }

    if has("yum") {
        for pkg in ["docker", "docker-ce"] {
            if run_with(
                &format!("用 yum 安装 {pkg}"),
                Command::new("yum").args(["install", "-y", pkg]),
                sink,
                STEP_TIMEOUT,
            )
            .is_ok()
            {
                return Ok(());
            }
        }
        return Err("yum 源里没有 docker / docker-ce".into());
    }

    Err("这台机器没有 apt-get / dnf / yum".into())
}

/// Docker 官方脚本（docs.docker.com 的 convenience script）。
fn script_install(sink: &Sink) -> Result<(), String> {
    let script = "/tmp/zops-get-docker.sh";
    run_with(
        "下载 Docker 官方安装脚本（get.docker.com）",
        Command::new("curl").args([
            "-fsSL",
            "--connect-timeout",
            "10",
            "--retry",
            "2",
            "-m",
            "180",
            "-o",
            script,
            CONVENIENCE_URL,
        ]),
        sink,
        STEP_TIMEOUT,
    )?;
    run_with(
        "执行 Docker 官方安装脚本",
        Command::new("sh").arg(script),
        sink,
        STEP_TIMEOUT,
    )?;
    let _ = std::fs::remove_file(script);
    Ok(())
}

/// 守护进程能应答时返回版本号。
fn running_version(sink: &Sink) -> Option<String> {
    let out = Command::new("docker")
        .args(["version", "--format", "{{.Server.Version}}"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if v.is_empty() {
        return None;
    }
    sink(&format!("docker version → {v}"));
    Some(v)
}

fn has(name: &str) -> bool {
    Command::new("sh")
        .arg("-c")
        .arg(format!("command -v {name}"))
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 不会在没有包管理器的机器上瞎试() {
        // 这台机器（开发机）上不该真的装东西：只验证探测逻辑不 panic。
        let sink = crate::infrastructure::exec::silent();
        let _ = running_version(&sink);
        assert!(has("sh"));
    }
}
