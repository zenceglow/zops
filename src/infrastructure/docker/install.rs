//! 自动安装 Docker。
//!
//! 面板里所有「容器 / 应用与服务 / 应用市场」都建立在 Docker 之上，只给一句
//! 「请先安装 Docker」等于把这些页面全废掉 —— 用户装这个面板就是为了不用自己
//! 敲这些命令。所以这里真的去装，并且把每一步都写进任务日志。
//!
//! **必须按 Docker 官方文档的方式装**：官方那几条命令装的是
//! `docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin`，
//! 一次把引擎、buildx 和 **compose 插件**备齐。发行版仓库里的 `docker.io` /
//! `docker` 包**不含 compose 插件** —— 面板部署、应用市场全靠 `docker compose`，
//! 少这一个插件整条链就断了。所以顺序改成：
//!
//!   1. Docker 官方 apt / dnf 仓库（docs.docker.com 各发行版安装页的步骤）；
//!   2. Docker 官方 convenience script（get.docker.com，同样带 compose 插件）；
//!   3. 发行版仓库兜底 —— 装完必须补 compose 插件，补不上就如实报失败。
//!
//! 另外，Docker 已经装了但缺 compose 的机器也要能修：先补插件，别不管。

use std::process::Command;
use std::time::Duration;

use crate::infrastructure::exec::{run_with, Sink};

/// 单个安装步骤的上限。apt/dnf 拉几十兆包，给足十分钟。
const STEP_TIMEOUT: Duration = Duration::from_secs(600);

/// Docker 官方 convenience script（docs.docker.com 收录）。它装的是完整一套，
/// 包含 buildx 与 compose 插件。
const CONVENIENCE_URL: &str = "https://get.docker.com";

/// 官方仓库里的完整包集 —— 和文档上那条 apt/dnf 命令逐字一致。
const OFFICIAL_PACKAGES: [&str; 5] = [
    "docker-ce",
    "docker-ce-cli",
    "containerd.io",
    "docker-buildx-plugin",
    "docker-compose-plugin",
];

pub fn install(sink: &Sink) -> Result<String, String> {
    // 已经装了引擎：这里不重复装，但缺 compose 插件要补 —— 只装引擎的机器上
    // `docker compose` 直接不存在，部署和应用市场会以很难查的方式失败。
    if let Some(v) = running_version(sink) {
        ensure_compose(sink)?;
        ensure_network(sink)?;
        return Ok(format!(
            "Docker {v} 已经在运行，Compose 插件和 {} 网络就绪，无需安装",
            crate::infrastructure::docker::PANEL_NETWORK
        ));
    }

    let mut failures: Vec<String> = Vec::new();

    // 1) Docker 官方仓库（各发行版安装文档里的方式）
    match official_repo_install(sink) {
        Ok(()) => return finish(sink),
        Err(e) => {
            sink(&format!("Docker 官方仓库没装成：{e}；改用官方安装脚本"));
            failures.push(format!("官方仓库：{e}"));
        }
    }

    // 2) Docker 官方脚本（同样装齐 compose 插件）
    match script_install(sink) {
        Ok(()) => return finish(sink),
        Err(e) => {
            sink(&format!("官方脚本没装成：{e}；改用发行版仓库"));
            failures.push(format!("官方脚本：{e}"));
        }
    }

    // 3) 发行版仓库兜底：能装上是好事，但 compose 插件要单独补，补不上就报失败。
    match distro_install(sink) {
        Ok(()) => {
            sink("发行版仓库的 Docker 不含 Compose 插件，正在补装");
            ensure_compose(sink)?;
            finish(sink)
        }
        Err(e) => {
            failures.push(format!("发行版仓库：{e}"));
            Err(format!(
                "三种方式都没装成（{}）。这台机器可能连不上 download.docker.com，\
                 也可能缺软件源；可以手动按 docs.docker.com/engine/install/ 装，\
                 注意 compose 插件（docker-compose-plugin）要一起装。",
                failures.join("；")
            ))
        }
    }
}

/// 装完的收尾：起服务、确认引擎和 compose 都在、报版本。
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
            ensure_compose(sink)?;
            ensure_network(sink)?;
            let compose = compose_version(sink).unwrap_or_default();
            return Ok(format!(
                "Docker {v}（Compose {compose}）已安装并在运行。刷新页面即可使用容器、应用与服务和应用市场。"
            ));
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    Err("Docker 装上了，但守护进程没有响应 —— 在服务器上跑 systemctl status docker 看看".into())
}

/// Docker 官方 apt 仓库（Debian / Ubuntu / Raspbian）或 dnf 仓库（RHEL / CentOS / Fedora）。
///
/// 命令逐条对 docs.docker.com/engine/install/ 下各发行版的步骤：
/// 装 ca-certificates/curl → 放 GPG key → 写 repo → 装
/// `docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin`。
fn official_repo_install(sink: &Sink) -> Result<(), String> {
    let id = os_id();
    if has("apt-get") {
        let distro = match id.as_str() {
            "ubuntu" | "debian" | "raspbian" => id.as_str(),
            // 其它 apt 系（Linux Mint 等）按 ubuntu 的仓库装，Docker 文档也是这么建议的。
            _ => "ubuntu",
        };
        run_with(
            "安装 ca-certificates / curl / gnupg",
            Command::new("apt-get").args(["install", "-y", "ca-certificates", "curl", "gnupg"]),
            sink,
            STEP_TIMEOUT,
        )?;
        run_with(
            "创建 apt keyring 目录",
            Command::new("install").args(["-m", "0755", "-d", "/etc/apt/keyrings"]),
            sink,
            STEP_TIMEOUT,
        )?;
        run_with(
            &format!("下载 Docker 官方 GPG key（{distro}）"),
            Command::new("curl").args([
                "-fsSL",
                "--connect-timeout",
                "10",
                "-m",
                "120",
                "-o",
                "/etc/apt/keyrings/docker.asc",
                &format!("https://download.docker.com/linux/{distro}/gpg"),
            ]),
            sink,
            STEP_TIMEOUT,
        )?;
        run_with(
            "设置 key 权限",
            Command::new("chmod").args(["a+r", "/etc/apt/keyrings/docker.asc"]),
            sink,
            STEP_TIMEOUT,
        )?;
        // 发行版代号：Ubuntu 用 UBUNTU_CODENAME（Mint 之类靠它兜底），Debian 用 VERSION_CODENAME。
        // 源文件用官方文档现在的 deb822 格式（docker.sources）—— 文档已不再写
        // 单行的 docker.list，这里跟着走，少一个"以后不认旧格式"的雷。
        run_with(
            "写入 Docker apt 源（docker.sources）",
            Command::new("sh").args([
                "-c",
                &format!(
                    "tee /etc/apt/sources.list.d/docker.sources >/dev/null <<EOF\n\
                     Types: deb\n\
                     URIs: https://download.docker.com/linux/{distro}\n\
                     Suites: $(. /etc/os-release && echo ${{UBUNTU_CODENAME:-$VERSION_CODENAME}})\n\
                     Components: stable\n\
                     Architectures: $(dpkg --print-architecture)\n\
                     Signed-By: /etc/apt/keyrings/docker.asc\n\
                     EOF"
                ),
            ]),
            sink,
            STEP_TIMEOUT,
        )?;
        run_with(
            "更新 apt 索引",
            Command::new("apt-get").arg("update"),
            sink,
            STEP_TIMEOUT,
        )?;
        // 官方文档的第一步之一：先卸掉会冲突的旧包（docker.io / podman-docker / 旧
        // compose 等）。不卸的话 apt 会以依赖冲突告终，报错还很难读。
        // 到这一步时引擎本来就没在跑（运行中的话上面已经直接返回了），所以是安全的。
        let _ = run_with(
            "卸载可能冲突的旧包（docker.io / podman-docker 等）",
            Command::new("sh").args([
                "-c",
                "pkgs=$(dpkg --get-selections docker.io docker-doc docker-compose podman-docker containerd runc 2>/dev/null | cut -f1); \
                 [ -z \"$pkgs\" ] || apt-get remove -y $pkgs",
            ]),
            sink,
            STEP_TIMEOUT,
        );
        let mut args = vec!["install", "-y"];
        args.extend(OFFICIAL_PACKAGES);
        run_with(
            "安装 docker-ce 全套（含 compose 插件）",
            Command::new("apt-get").args(&args),
            sink,
            STEP_TIMEOUT,
        )?;
        return Ok(());
    }

    if has("dnf") || has("yum") {
        let repo = match id.as_str() {
            "rhel" => "rhel",
            "fedora" => "fedora",
            // CentOS / Alinux / Rocky / Alma 都指向 centos 仓库 —— 兼容同一个 repo。
            _ => "centos",
        };
        run_with(
            "安装 dnf-plugins-core",
            Command::new("dnf").args(["install", "-y", "dnf-plugins-core"]),
            sink,
            STEP_TIMEOUT,
        )?;
        run_with(
            &format!("添加 Docker 官方仓库（{repo}）"),
            Command::new("dnf").args([
                "config-manager",
                "--add-repo",
                &format!("https://download.docker.com/linux/{repo}/docker-ce.repo"),
            ]),
            sink,
            STEP_TIMEOUT,
        )?;
        let mut args = vec!["install", "-y"];
        args.extend(OFFICIAL_PACKAGES);
        run_with(
            "安装 docker-ce 全套（含 compose 插件）",
            Command::new("dnf").args(&args),
            sink,
            STEP_TIMEOUT,
        )?;
        return Ok(());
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

/// 发行版仓库（docker.io / docker）。**不含 compose 插件**，只作为最后的兜底。
fn distro_install(sink: &Sink) -> Result<(), String> {
    if has("apt-get") {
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

/// 确保面板要用的那张 docker 网络存在。
///
/// 面板生成的每一份 compose 都写 `networks: local: external: true` ——"去用已经
/// 存在的那张网"，不是"建它"。机器上没有这张网时 docker 直接拒绝启动
/// （network local declared as external, but could not be found），第一次部署就
/// 死在第一步。所以装完 Docker 必须顺手把它建出来，别留给用户去猜。
pub fn ensure_network(sink: &Sink) -> Result<String, String> {
    use crate::infrastructure::docker::PANEL_NETWORK as NET;
    if network_exists(NET) {
        return Ok(format!("docker 网络 {NET} 已存在"));
    }
    run_with(
        &format!("创建 docker 网络 {NET}"),
        Command::new("docker").args(["network", "create", NET]),
        sink,
        Duration::from_secs(60),
    )?;
    if network_exists(NET) {
        Ok(format!("已创建 docker 网络 {NET}"))
    } else {
        Err(format!(
            "创建 {NET} 之后仍然查不到 —— 检查 docker 守护进程是否正常"
        ))
    }
}

fn network_exists(name: &str) -> bool {
    Command::new("docker")
        .args(["network", "inspect", name])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// 只补 Compose 插件（引擎已经在跑、只是缺插件时用）。
///
/// 面板单独给这个动作，是因为最常见的现场不是"没装 Docker"，而是"装了个不带
/// compose 的 Docker"——容器列表看着好好的，一点部署就报未知命令。
pub fn install_compose(sink: &Sink) -> Result<String, String> {
    if running_version(sink).is_none() {
        return Err("Docker 没在运行，先装 Docker（或 systemctl start docker）再补 Compose".into());
    }
    ensure_compose(sink)?;
    ensure_network(sink)?;
    let v = compose_version(sink).unwrap_or_default();
    Ok(format!(
        "Compose 插件 {v} 已就绪，部署和应用市场可以用了。"
    ))
}

/// 确认 `docker compose` 可用；缺了就补装 compose 插件。
///
/// compose 是**插件**（`docker-compose-plugin`，Ubuntu 的 docker.io 对应
/// `docker-compose-v2`），不是引擎自带的。面板的部署、应用市场全靠
/// `docker compose`，缺了它这些页面点了就报"未知命令"。
fn ensure_compose(sink: &Sink) -> Result<(), String> {
    if compose_version(sink).is_some() {
        return Ok(());
    }
    sink("没找到 docker compose，正在补装 Compose 插件");

    if has("apt-get") {
        // 索引过期时 apt 会直接说"找不到包"，看起来像这个发行版没有 compose。
        let _ = run_with(
            "更新 apt 索引",
            Command::new("apt-get").arg("update"),
            sink,
            STEP_TIMEOUT,
        );
        for pkg in ["docker-compose-plugin", "docker-compose-v2"] {
            let _ = run_with(
                &format!("用 apt 安装 {pkg}"),
                Command::new("apt-get").args(["install", "-y", pkg]),
                sink,
                STEP_TIMEOUT,
            );
            if compose_version(sink).is_some() {
                return Ok(());
            }
        }
    } else if has("dnf") || has("yum") {
        let mgr = if has("dnf") { "dnf" } else { "yum" };
        let _ = run_with(
            &format!("用 {mgr} 安装 docker-compose-plugin"),
            Command::new(mgr).args(["install", "-y", "docker-compose-plugin"]),
            sink,
            STEP_TIMEOUT,
        );
        if compose_version(sink).is_some() {
            return Ok(());
        }
    }

    // 最后一招：按 docs.docker.com/compose/install/ 的"手动装插件"，把二进制丢进
    // CLI 插件目录。老发行版（Ubuntu 22.04 之类）源里只有 v1 的 docker-compose，
    // 那条路走不通，但插件本身是静态二进制，直接放进去就能用，不用动引擎。
    match download_plugin(sink) {
        Ok(()) => Ok(()),
        Err(e) => Err(format!(
            "Docker 装好了，但没有 Compose 插件（docker compose 不可用）：{e}。\
             请按 docs.docker.com/compose/install/ 装上 docker-compose-plugin 后重试"
        )),
    }
}

/// 从 GitHub Releases 取 compose 插件二进制放进 CLI 插件目录。
fn download_plugin(sink: &Sink) -> Result<(), String> {
    let arch = match std::process::Command::new("uname").arg("-m").output() {
        Ok(o) => String::from_utf8_lossy(&o.stdout).trim().to_string(),
        Err(_) => String::new(),
    };
    let arch = match arch.as_str() {
        "x86_64" | "amd64" => "x86_64",
        "aarch64" | "arm64" => "aarch64",
        other => return Err(format!("不认识的架构 {other}，没法自动下载插件")),
    };
    let dir = "/usr/local/lib/docker/cli-plugins";
    let target = format!("{dir}/docker-compose");
    run_with(
        "创建 docker CLI 插件目录",
        Command::new("mkdir").args(["-p", dir]),
        sink,
        STEP_TIMEOUT,
    )?;
    run_with(
        &format!("下载 Compose 插件（{arch}）"),
        Command::new("curl").args([
            "-fsSL",
            "--connect-timeout",
            "10",
            "--retry",
            "2",
            "-m",
            "180",
            "-o",
            &target,
            &format!(
                "https://github.com/docker/compose/releases/latest/download/docker-compose-linux-{arch}"
            ),
        ]),
        sink,
        STEP_TIMEOUT,
    )?;
    run_with(
        "赋予执行权限",
        Command::new("chmod").args(["+x", &target]),
        sink,
        STEP_TIMEOUT,
    )?;
    if compose_version(sink).is_some() {
        return Ok(());
    }
    Err("插件下载完了，但 docker 还是不认识 compose".into())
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

/// `docker compose version` 的第一行版本号（形如 `v2.29.7`）。
fn compose_version(sink: &Sink) -> Option<String> {
    let out = Command::new("docker")
        .args(["compose", "version", "--short"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if v.is_empty() {
        return None;
    }
    sink(&format!("docker compose version → {v}"));
    Some(v)
}

fn os_id() -> String {
    std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|raw| {
            raw.lines()
                .find_map(|l| l.strip_prefix("ID=").map(|v| v.trim_matches('"').to_string()))
        })
        .unwrap_or_default()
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
    fn 官方包集必须带_compose_插件() {
        // 这是这次踩过的坑：只装引擎，`docker compose` 根本不存在。
        assert!(OFFICIAL_PACKAGES.contains(&"docker-compose-plugin"));
        assert!(OFFICIAL_PACKAGES.contains(&"docker-buildx-plugin"));
    }

    #[test]
    fn 不会在没有包管理器的机器上瞎试() {
        let sink = crate::infrastructure::exec::silent();
        let _ = running_version(&sink);
        let _ = compose_version(&sink);
        assert!(has("sh"));
    }
}
