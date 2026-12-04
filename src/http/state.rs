use std::sync::Arc;

use crate::service::{
    analytics::AnalyticsService,
    app_market::AppMarketService,
    audit::AuditService,
    auth::AuthService, automation::AutomationService, caddyfile::CaddyfileService,
    container::ContainerService,
    database::DatabaseService,
    deploy::DeployService,
    deploy_job::DeployJobService,
    files::FilesService,
    gateway::GatewayService, logs::LogService, member::MemberService,
    install_job::InstallJobService,
    notify::NotifyService,
    release::ReleaseService,
    security::SecurityService,
    selfupdate::SelfUpdateService, setup::SetupService,
    system::SystemService,
    token::TokenService,
};

pub struct AppState {
    pub analytics: Arc<AnalyticsService>,
    pub audit: Arc<AuditService>,
    pub auth: Arc<AuthService>,
    pub setup: Arc<SetupService>,
    pub system: Arc<SystemService>,
    pub containers: Arc<ContainerService>,
    pub deploy: Arc<DeployService>,
    /// 部署任务通道：目录 + 产物 + 脚本 + 记录。
    pub deploy_jobs: Arc<DeployJobService>,
    /// 发布校验（release contract）。
    pub release: Arc<ReleaseService>,
    /// 应用市场：内置应用的清单、参数校验与一键部署。装完落到部署任务通道上。
    pub app_market: Arc<AppMarketService>,
    pub files: Arc<FilesService>,
    pub gateway: Arc<GatewayService>,
    /// 后台安装任务：装 Docker / 装 Caddy。进度与日志都在这里，界面轮询它。
    pub install_jobs: Arc<InstallJobService>,
    pub caddyfile: Arc<CaddyfileService>,
    /// 存储体检：`ops.db` 的体积、表行数、保留期与压缩。
    pub database: Arc<DatabaseService>,
    pub logs: Arc<LogService>,
    pub members: Arc<MemberService>,
    pub notify: Arc<NotifyService>,
    /// 安全中心：预警、端口访问记录、暴露面。
    pub security: Arc<SecurityService>,
    pub selfupdate: Arc<SelfUpdateService>,
    pub automation: Arc<AutomationService>,
    /// Agent access tokens (MCP / skills). Verified by `handlers::mcp`.
    pub tokens: Arc<TokenService>,
}
