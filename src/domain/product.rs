//! 产品登记表（release contract 第 6 节）。
//!
//! 项目共性固化在契约里，差异收敛到这张表：product、server、port、env_prefix、
//! health/ready、public_api、pages。新建产品**先登记再部署**，未登记一律 block。
//! 探针/oneshot 不得占用登记表内端口。

use serde::{Deserialize, Serialize};

/// 一行产品登记。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProductRow {
    /// 产品短名，决定命名与变量前缀。
    pub product: String,
    /// 后端容器/目录名。
    pub server: String,
    /// 前端名（无前端为空）。
    #[serde(default)]
    pub web: String,
    /// 宿主端口。
    pub port: u16,
    /// 环境变量前缀，例如 `ZG_MAIN__`。
    pub env_prefix: String,
    /// 健康检查路径。
    pub health: String,
    /// 就绪路径（可选）。
    #[serde(default)]
    pub ready: String,
    /// 对外 API 域名（可选）。
    #[serde(default)]
    pub public_api: String,
    /// 对外页面域名（可选）。
    #[serde(default)]
    pub pages: String,
}

/// 内置默认登记。用户后续可在面板/库里增改。
pub fn default_registry() -> Vec<ProductRow> {
    vec![
        ProductRow {
            product: "main".into(),
            server: "zenceglow-main-server".into(),
            web: String::new(),
            port: 8100,
            env_prefix: "ZG_MAIN__".into(),
            health: "/health".into(),
            ready: String::new(),
            public_api: "api.zenceglow.com".into(),
            pages: "www.zenceglow.com".into(),
        },
        ProductRow {
            product: "fms".into(),
            server: "zenceglow-fms-server".into(),
            web: String::new(),
            port: 8105,
            env_prefix: "ZG_FMS__".into(),
            health: "/health".into(),
            ready: "/ready".into(),
            public_api: String::new(),
            pages: String::new(),
        },
    ]
}

/// 部署任务类型（release contract 第 5 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobKind {
    Backend,
    Frontend,
    Oneshot,
    Probe,
}

impl JobKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            JobKind::Backend => "backend",
            JobKind::Frontend => "frontend",
            JobKind::Oneshot => "oneshot",
            JobKind::Probe => "probe",
        }
    }

    /// 是否能 `docker compose up -d --build`。契约：仅 backend/frontend 可以。
    pub fn can_compose(&self) -> bool {
        matches!(self, JobKind::Backend | JobKind::Frontend)
    }

    /// 是否是一次性/探针（默认只跑 shell，不起容器）。
    pub fn is_probe_like(&self) -> bool {
        matches!(self, JobKind::Oneshot | JobKind::Probe)
    }

    /// 默认 TTL（小时）：oneshot 24h，probe 1h，其余无。
    pub fn default_ttl_h(&self) -> Option<u64> {
        match self {
            JobKind::Oneshot => Some(24),
            JobKind::Probe => Some(1),
            _ => None,
        }
    }

    pub fn parse(s: &str) -> Option<JobKind> {
        match s {
            "backend" => Some(JobKind::Backend),
            "frontend" => Some(JobKind::Frontend),
            "oneshot" => Some(JobKind::Oneshot),
            "probe" => Some(JobKind::Probe),
            _ => None,
        }
    }
}

impl Default for JobKind {
    fn default() -> Self {
        JobKind::Backend
    }
}

/// 命名合规（release contract 第 4 节）。
/// 业务：`zenceglow-<product>-server` / `zenceglow-<product>-web`；
/// 探针/一次性：强制 `tmp-` 或 `probe-` 前缀。
pub fn name_kind(name: &str) -> JobKind {
    if name.starts_with("tmp-") {
        JobKind::Oneshot
    } else if name.starts_with("probe-") {
        JobKind::Probe
    } else if name.ends_with("-web") {
        JobKind::Frontend
    } else {
        JobKind::Backend
    }
}
