pub mod client;
pub mod install;

pub use client::{DockerClient, JunkSummary, PruneRequest, PruneResult};

/// 面板所有 compose 共用的那张 docker 网络。
///
/// 生成的 compose 里写的是 `external: true`（"去用已经存在的这张网"），所以机器
/// 上**必须**先有它 —— 没有时 docker 直接拒绝启动。装完 Docker 和面板启动时都会
/// 确保它存在，见 `install::ensure_network`。
pub const PANEL_NETWORK: &str = "local";

/// 正在运行的容器名。
///
/// 同步的一条 `docker ps`。部署那边要拿目录名去对"这个服务是不是在跑"，
/// 走异步客户端反而绕远了。
pub fn running_names() -> Vec<String> {
    let Ok(out) = std::process::Command::new("docker")
        .args(["ps", "--format", "{{.Names}}"])
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}
