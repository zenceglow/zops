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
        Ok(rows.iter().map(to_info).collect())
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
    pub fn touch(&self, id: &str) {
        let _ = self.db.touch_api_token(id);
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
}

pub fn to_info(row: &ApiTokenRow) -> ApiTokenInfo {
    ApiTokenInfo {
        id: row.id.clone(),
        name: row.name.clone(),
        prefix: row.prefix.clone(),
        scope: row.scope.clone(),
        permissions: permissions_for_scope(&row.scope),
        created_at: row.created_at.clone(),
        last_used_at: row.last_used_at.clone(),
        ip_lock_enabled: row.ip_lock_enabled,
        ip_bound: row.ip_bound.clone(),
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
}
