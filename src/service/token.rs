use std::sync::Arc;

use crate::domain::token::{
    generate_token, hash_token, is_valid_scope, permissions_for_scope, token_prefix,
    ApiTokenCreated, ApiTokenInfo, SCOPE_READ,
};
use crate::infrastructure::db::sqlite::{ApiTokenRow, Database};
use crate::shared::AppError;

pub struct TokenService {
    db: Arc<Database>,
}

impl TokenService {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }

    pub fn list(&self) -> Result<Vec<ApiTokenInfo>, AppError> {
        let rows = self.db.list_api_tokens().map_err(AppError::from)?;
        let whitelist = self.db.list_token_whitelist().map_err(AppError::from)?;
        Ok(rows.iter().map(|r| to_info_with(r, &whitelist)).collect())
    }

    /// Creates a token and returns the plaintext **once**. After this call the
    /// secret exists nowhere on the server — only its SHA-256 hash.
    ///
    /// `ip_lock` 开着时把创建者当前的出口 IP 绑进令牌：MCP 只能从这台电脑上用。
    /// IP 由服务端自己看（浏览器请求里带的），不信任客户端上报。
    pub fn create(
        &self,
        name: &str,
        scope: &str,
        ip_lock: bool,
        ip: &str,
    ) -> Result<ApiTokenCreated, AppError> {
        let scope = if scope.trim().is_empty() {
            SCOPE_READ
        } else {
            scope.trim()
        };
        if !is_valid_scope(scope) {
            return Err(AppError::bad_request("scope 只能是 read 或 write"));
        }
        let name = name.trim();
        let name = if name.is_empty() { "未命名令牌" } else { name };
        if name.chars().count() > 64 {
            return Err(AppError::bad_request("令牌名称不能超过 64 个字符"));
        }

        let plain = generate_token();
        let permissions_json = permissions_json(scope);
        let id = uuid::Uuid::new_v4().to_string();

        let row = self
            .db
            .create_api_token(
                &id,
                name,
                &token_prefix(&plain),
                &hash_token(&plain),
                scope,
                &permissions_json,
                ip_lock,
                // IP 限制开着却看不到调用方 IP（比如本机 curl 直连的罕见环境）时
                // 留空 = 未绑定，行为退回"不限制"，别把用户直接锁死。
                if ip_lock { ip } else { "" },
            )
            .map_err(AppError::from)?;

        Ok(ApiTokenCreated {
            token: plain,
            info: to_info(&row),
        })
    }

    pub fn revoke(&self, id: &str) -> Result<(), AppError> {
        let removed = self.db.revoke_api_token(id).map_err(AppError::from)?;
        if !removed {
            return Err(AppError::not_found("令牌不存在或已删除"));
        }
        Ok(())
    }

    /// Resolves a presented bearer token. Returns `None` when the token is
    /// unknown — callers turn that into a 401.
    pub fn verify(&self, plain: &str) -> Result<Option<ApiTokenRow>, AppError> {
        if plain.trim().is_empty() {
            return Ok(None);
        }
        let row = self
            .db
            .find_api_token_by_hash(&hash_token(plain))
            .map_err(AppError::from)?;
        Ok(row.map(refresh_permissions))
    }

    /// Fire-and-forget usage stamp; never fails the request.
    pub fn touch(&self, id: &str, ip: &str) {
        let _ = self.db.touch_api_token(id, ip);
    }

    /// 开/关 IP 限制。`enabled=true` 时以 `ip`（操作者当前的出口 IP）重新绑定。
    pub fn set_ip_lock(&self, id: &str, enabled: bool, ip: &str) -> Result<ApiTokenInfo, AppError> {
        let row = self
            .db
            .set_token_ip_lock(id, enabled, ip)
            .map_err(AppError::from)?;
        row.map(|r| to_info(&r))
            .ok_or_else(|| AppError::not_found("令牌不存在或已删除"))
    }

    // ── 访问申请 / IP 白名单 ──

    /// 陌生 IP 来调令牌：挂一条待审申请（fire-and-forget，别影响主流程）。
    pub fn record_ip_request(&self, token_id: &str, ip: &str) {
        if let Err(e) = self.db.upsert_token_ip_request(token_id, ip) {
            tracing::warn!("记访问申请失败: {e}");
        }
    }

    pub fn list_ip_requests(
        &self,
        limit: i64,
    ) -> Result<Vec<crate::infrastructure::db::TokenIpRequestRow>, AppError> {
        self.db
            .list_token_ip_requests(limit)
            .map_err(AppError::from)
    }

    /// 允许：IP 进白名单，申请出队。
    pub fn allow_ip_request(
        &self,
        id: i64,
    ) -> Result<crate::infrastructure::db::TokenIpRequestRow, AppError> {
        self.db
            .allow_token_ip_request(id)
            .map_err(AppError::from)?
            .ok_or_else(|| AppError::not_found("申请不存在或已处理"))
    }

    /// 拒绝：申请出队。客户端再发起请求时会重新出现。
    pub fn deny_ip_request(&self, id: i64) -> Result<(), AppError> {
        if !self.db.deny_token_ip_request(id).map_err(AppError::from)? {
            return Err(AppError::not_found("申请不存在或已处理"));
        }
        Ok(())
    }

    /// 批量审批。返回真正处理掉的条数 —— 列表刷新过、有申请已经被别处处理掉时，
    /// 数字会比传进来的 ids 少，那不是错误。
    pub fn decide_ip_requests(&self, ids: &[i64], allow: bool) -> Result<usize, AppError> {
        self.db
            .decide_token_ip_requests(ids, allow)
            .map_err(AppError::from)
    }

    /// 这个 (令牌, IP) 是否在白名单里。
    pub fn ip_whitelisted(&self, token_id: &str, ip: &str) -> bool {
        self.db.token_ip_whitelisted(token_id, ip).unwrap_or(false)
    }

    /// 从白名单移除一个 IP（撤销授权）。
    pub fn remove_whitelist_ip(&self, token_id: &str, ip: &str) -> Result<(), AppError> {
        self.db
            .remove_token_whitelist_ip(token_id, ip)
            .map_err(AppError::from)?;
        Ok(())
    }
}

pub fn to_info(row: &ApiTokenRow) -> ApiTokenInfo {
    to_info_with(row, &[])
}

/// `whitelist` 是 (token_id, ip) 的全量清单，这里按令牌分出来 —— 令牌就几张卡片，
/// 一次全读比每张卡查一遍省事。
fn to_info_with(row: &ApiTokenRow, whitelist: &[(String, String)]) -> ApiTokenInfo {
    ApiTokenInfo {
        id: row.id.clone(),
        name: row.name.clone(),
        prefix: row.prefix.clone(),
        scope: row.scope.clone(),
        permissions: permissions_for_scope(&row.scope),
        created_at: row.created_at.clone(),
        last_used_at: row.last_used_at.clone(),
        last_used_ip: row.last_used_ip.clone(),
        ip_lock_enabled: row.ip_lock_enabled,
        ip_bound: row.ip_bound.clone(),
        ip_whitelist: whitelist
            .iter()
            .filter(|(tid, _)| tid == &row.id)
            .map(|(_, ip)| ip.clone())
            .collect(),
    }
}

/// 权限按 scope 实时展开。
///
/// 库里 `permissions` 那一列是**创建当时的快照**：权限目录后来新增的项
/// （`ops.deploy`、`ops.notify.manage` …）不会自己进旧令牌 —— 表现就是"write 令牌
/// 在 `tools/list` 里看不到 `ops_deploy_apply`，调用别的写工具会报没有权限"。
/// scope 才是唯一的真相，每次读出来重新展开一遍，旧令牌自然拿到新权限。
fn permissions_json(scope: &str) -> String {
    serde_json::to_string(&permissions_for_scope(scope)).unwrap_or_else(|_| "[]".into())
}

fn refresh_permissions(mut row: ApiTokenRow) -> ApiTokenRow {
    row.permissions = permissions_json(&row.scope);
    row
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::token::{generate_token, hash_token, token_prefix};
    use std::path::Path;
    use std::sync::Arc;

    /// 旧令牌的权限是创建时快照的；之后新增的 `ops.deploy` 必须能按 scope 拿回来，
    /// 否则 write 令牌调不动 `ops_deploy_apply`。
    #[test]
    fn 旧令牌按_scope_拿到新增的权限() {
        let db = Arc::new(Database::open(Path::new(":memory:")).unwrap());
        let svc = TokenService::new(db.clone());
        let plain = generate_token();

        // 直接写一条"老"记录：scope=write，但权限停在很久以前的那几项。
        db.create_api_token(
            "tok-old",
            "老令牌",
            &token_prefix(&plain),
            &hash_token(&plain),
            "write",
            r#"["ops.system.read"]"#,
            true,
            "",
        )
        .unwrap();

        let row = svc.verify(&plain).unwrap().expect("令牌应该校验得出来");
        let perms: Vec<String> = serde_json::from_str(&row.permissions).unwrap();
        assert!(perms.iter().any(|p| p == "ops.deploy"), "write 令牌必须能部署");
        assert!(perms.iter().any(|p| p == "ops.notify.manage"));
    }

    /// IP 限制开着时，创建令牌要把当时的出口 IP 绑进去；关掉后换 IP 也能重绑。
    #[test]
    fn ip_限制的绑定与重绑() {
        let db = Arc::new(Database::open(Path::new(":memory:")).unwrap());
        let svc = TokenService::new(db);

        // 开着限制创建：绑定创建者 IP。
        let plain = svc.create("绑定机", "read", true, "1.2.3.4").unwrap();
        let created = plain.info.clone();
        assert!(created.ip_lock_enabled, "默认应带上 ip_lock_enabled");
        assert_eq!(created.ip_bound, "1.2.3.4");

        // 关掉：解除限制，但保留绑定记录（下次打开不用重新确认是哪台机器）。
        let off = svc.set_ip_lock(&created.id, false, "").unwrap();
        assert!(!off.ip_lock_enabled);
        assert_eq!(off.ip_bound, "1.2.3.4");

        // 重新打开：以「开开关的人」当前的 IP 重新绑定。
        let on = svc.set_ip_lock(&created.id, true, "5.6.7.8").unwrap();
        assert!(on.ip_lock_enabled);
        assert_eq!(on.ip_bound, "5.6.7.8");

        // 换个 IP 来的令牌本身不变，校验靠 verify 出来的行数据在 handler 里比对。
        let row = svc.verify(&plain.token).unwrap().expect("还验得出来");
        assert!(row.ip_lock_enabled && row.ip_bound == "5.6.7.8");
    }

    /// 不开 IP 限制的令牌不该留下绑定记录；老令牌（limit 开但未绑定）也不拦。
    #[test]
    fn 未绑定的令牌不构成限制() {
        let db = Arc::new(Database::open(Path::new(":memory:")).unwrap());
        let svc = TokenService::new(db.clone());

        let plain = generate_token();
        db.create_api_token(
            "tok-legacy",
            "老令牌",
            &token_prefix(&plain),
            &hash_token(&plain),
            "read",
            r#"["ops.system.read"]"#,
            true,
            "",
        )
        .unwrap();
        let row = svc.verify(&plain).unwrap().unwrap();
        assert!(row.ip_lock_enabled && row.ip_bound.is_empty());
    }

    /// 陌生 IP 请求 → 挂申请；允许 → 进白名单；拒绝 → 出队，再来会重新挂上。
    #[test]
    fn 访问申请的允许与拒绝() {
        let db = Arc::new(Database::open(Path::new(":memory:")).unwrap());
        let svc = TokenService::new(db);
        let created = svc.create("桌面", "read", true, "1.2.3.4").unwrap().info;

        // 本机自动放行，白名单也查得出。
        assert!(!svc.ip_whitelisted(&created.id, "1.2.3.4"), "本机不在白名单里，靠 ip_bound 放行");

        // 陌生 IP 连来两次 → 一条申请、计数 2。
        svc.record_ip_request(&created.id, "9.9.9.9");
        svc.record_ip_request(&created.id, "9.9.9.9");
        let reqs = svc.list_ip_requests(50).unwrap();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].ip, "9.9.9.9");
        assert_eq!(reqs[0].token_name, "桌面");
        assert_eq!(reqs[0].hits, 2);

        // 拒绝：出队。再来一次会重新挂上。
        svc.deny_ip_request(reqs[0].id).unwrap();
        assert!(svc.list_ip_requests(50).unwrap().is_empty());
        svc.record_ip_request(&created.id, "9.9.9.9");
        let reqs = svc.list_ip_requests(50).unwrap();
        assert_eq!(reqs.len(), 1);

        // 允许：进白名单，申请出队。
        let done = svc.allow_ip_request(reqs[0].id).unwrap();
        assert_eq!(done.ip, "9.9.9.9");
        assert!(svc.ip_whitelisted(&created.id, "9.9.9.9"));
        assert!(svc.list_ip_requests(50).unwrap().is_empty());
    }

    /// 一键审批把一屏申请一次处理干净；删掉令牌时它挂的申请与白名单不能留下来。
    #[test]
    fn 批量审批与删除令牌清场() {
        let db = Arc::new(Database::open(Path::new(":memory:")).unwrap());
        let svc = TokenService::new(db.clone());
        let a = svc.create("桌面", "read", true, "1.2.3.4").unwrap().info;
        let b = svc.create("笔记本", "read", true, "1.2.3.4").unwrap().info;

        svc.record_ip_request(&a.id, "9.9.9.9");
        svc.record_ip_request(&a.id, "8.8.8.8");
        svc.record_ip_request(&b.id, "7.7.7.7");
        let ids: Vec<i64> = svc
            .list_ip_requests(50)
            .unwrap()
            .iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(ids.len(), 3);

        // 一键允许：三条各进自己令牌的白名单，列表清空。
        assert_eq!(svc.decide_ip_requests(&ids, true).unwrap(), 3);
        assert!(svc.list_ip_requests(50).unwrap().is_empty());
        assert!(svc.ip_whitelisted(&a.id, "9.9.9.9"));
        assert!(svc.ip_whitelisted(&a.id, "8.8.8.8"));
        assert!(svc.ip_whitelisted(&b.id, "7.7.7.7"));

        // 还有一条没审的申请时删掉令牌：申请和白名单都要跟着走。
        svc.record_ip_request(&a.id, "6.6.6.6");
        svc.revoke(&a.id).unwrap();
        let left = svc.list_ip_requests(50).unwrap();
        assert!(
            left.iter().all(|r| r.token_id != a.id),
            "删掉的令牌不该还有待审申请"
        );
        assert!(
            db.list_token_whitelist()
                .unwrap()
                .iter()
                .all(|(tid, _)| tid != &a.id),
            "删掉的令牌不该还有白名单"
        );
        // 别的令牌不受影响。
        assert!(svc.ip_whitelisted(&b.id, "7.7.7.7"));
    }
}
