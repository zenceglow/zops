//! Agent access tokens (used by MCP clients). Panel-authenticated management;
//! the agent-facing verification lives in `handlers::mcp`.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::{
    extract::{ConnectInfo, Extension, Query, State},
    http::HeaderMap,
    routing::{delete, get, post},
    Json, Router,
};
use serde::Deserialize;

use crate::domain::auth::AuthUser;
use crate::domain::permission::OPS_AGENT_MANAGE;
use crate::domain::token::{ApiTokenCreated, ApiTokenInfo};
use crate::http::middleware::auth::require_perm;
use crate::http::AppState;
use crate::infrastructure::db::TokenIpRequestRow;
use crate::shared::{ApiResponse, AppError};

fn default_ip_lock() -> bool {
    true
}

#[derive(Deserialize)]
pub struct CreateTokenRequest {
    #[serde(default)]
    name: String,
    #[serde(default)]
    scope: String,
    /// IP 限制，默认开：绑定创建者当前的出口 IP，MCP 只能从这台电脑上用。
    #[serde(default = "default_ip_lock")]
    ip_lock: bool,
}

#[derive(Deserialize)]
pub struct IdQuery {
    id: String,
}

#[derive(Deserialize)]
pub struct LimitQuery {
    #[serde(default = "default_limit")]
    limit: i64,
}

fn default_limit() -> i64 {
    50
}

#[derive(Deserialize)]
pub struct SetIpLockRequest {
    id: String,
    enabled: bool,
}

#[derive(Deserialize)]
pub struct Id64Body {
    id: i64,
}

/// 批量审批。前端把当前屏幕上的申请 id 一起传上来。
#[derive(Deserialize)]
pub struct BulkDecideBody {
    ids: Vec<i64>,
    allow: bool,
}

#[derive(Deserialize)]
pub struct RemoveWhitelistBody {
    token_id: String,
    ip: String,
}

/// 撤销白名单里的一个 IP（卡片上的 ×）。
async fn remove_whitelist(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<RemoveWhitelistBody>,
) -> Result<Json<ApiResponse<()>>, AppError> {
    require_perm(&user, OPS_AGENT_MANAGE)?;
    state.tokens.remove_whitelist_ip(&body.token_id, &body.ip)?;
    Ok(Json(ApiResponse::<()>::ok_empty()))
}

/// 待审的 IP 访问申请。
async fn list_ip_requests(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<AuthUser>,
    Query(q): Query<LimitQuery>,
) -> Result<Json<ApiResponse<Vec<TokenIpRequestRow>>>, AppError> {
    require_perm(&user, OPS_AGENT_MANAGE)?;
    Ok(Json(ApiResponse::ok(
        state.tokens.list_ip_requests(q.limit)?,
    )))
}

/// 允许：IP 进该连接的白名单。
async fn allow_ip_request(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<Id64Body>,
) -> Result<Json<ApiResponse<()>>, AppError> {
    require_perm(&user, OPS_AGENT_MANAGE)?;
    state.tokens.allow_ip_request(body.id)?;
    Ok(Json(ApiResponse::<()>::ok_empty()))
}

/// 拒绝：申请出队；客户端再发起请求时会重新出现。
async fn deny_ip_request(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<Id64Body>,
) -> Result<Json<ApiResponse<()>>, AppError> {
    require_perm(&user, OPS_AGENT_MANAGE)?;
    state.tokens.deny_ip_request(body.id)?;
    Ok(Json(ApiResponse::<()>::ok_empty()))
}

/// 一键允许 / 一键拒绝。陌生 IP 一次能挂十几条，逐条点太费劲。
async fn bulk_decide_ip_requests(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<BulkDecideBody>,
) -> Result<Json<ApiResponse<usize>>, AppError> {
    require_perm(&user, OPS_AGENT_MANAGE)?;
    if body.ids.is_empty() {
        return Err(AppError::bad_request("没有可处理的申请"));
    }
    Ok(Json(ApiResponse::ok(
        state.tokens.decide_ip_requests(&body.ids, body.allow)?,
    )))
}

async fn list(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<AuthUser>,
) -> Result<Json<ApiResponse<Vec<ApiTokenInfo>>>, AppError> {
    require_perm(&user, OPS_AGENT_MANAGE)?;
    Ok(Json(ApiResponse::ok(state.tokens.list()?)))
}

async fn create(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<CreateTokenRequest>,
) -> Result<Json<ApiResponse<ApiTokenCreated>>, AppError> {
    require_perm(&user, OPS_AGENT_MANAGE)?;
    // 绑 IP 用的是服务端自己看到的地址（转发头优先），不是客户端报的 ——
    // 客户端说自己是哪台机器不算数。
    let ip = crate::service::audit::client_ip(&headers, Some(addr));
    Ok(Json(ApiResponse::ok(
        state
            .tokens
            .create(&body.name, &body.scope, body.ip_lock, &ip)?,
    )))
}

async fn set_ip_lock(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Extension(user): Extension<AuthUser>,
    Json(body): Json<SetIpLockRequest>,
) -> Result<Json<ApiResponse<ApiTokenInfo>>, AppError> {
    require_perm(&user, OPS_AGENT_MANAGE)?;
    let ip = crate::service::audit::client_ip(&headers, Some(addr));
    let info = state.tokens.set_ip_lock(&body.id, body.enabled, &ip)?;
    Ok(Json(ApiResponse::ok(info)))
}

/// 面板这边看到的调用方 IP。创建令牌的弹窗里要展示它，让用户知道
/// "开了 IP 限制之后，agent 必须从哪里连"。
async fn whoami_ip(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Json<ApiResponse<serde_json::Value>> {
    let ip = crate::service::audit::client_ip(&headers, Some(addr));
    Json(ApiResponse::ok(serde_json::json!({ "ip": ip })))
}

async fn revoke(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<AuthUser>,
    Query(q): Query<IdQuery>,
) -> Result<Json<ApiResponse<()>>, AppError> {
    require_perm(&user, OPS_AGENT_MANAGE)?;
    state.tokens.revoke(&q.id)?;
    Ok(Json(ApiResponse::<()>::ok_empty()))
}

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/list", get(list))
        .route("/create", post(create))
        .route("/iplock", post(set_ip_lock))
        .route("/iprequest/list", get(list_ip_requests))
        .route("/iprequest/allow", post(allow_ip_request))
        .route("/iprequest/deny", post(deny_ip_request))
        .route("/iprequest/bulk", post(bulk_decide_ip_requests))
        .route("/whitelist", delete(remove_whitelist))
        .route("/whoami", get(whoami_ip))
        .route("/", delete(revoke))
}
