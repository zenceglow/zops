//! 发布校验（release contract 第 7/8 节）。
//!
//! `release_validate` 背后的逻辑：把契约里的 block/warn 项跑一遍。只读，不落文件。
//! 需要读部署目录里的文件（compose / Dockerfile / 二进制），所以挂 `DeployJobService`
//! 与数据库（产品登记表）。

use std::path::Path;
use std::sync::Arc;

use serde::Serialize;

use crate::domain::product::ProductRow;
use crate::infrastructure::db::sqlite::Database;
use crate::service::container::ContainerService;
use crate::service::deploy_job::DeployJobService;
use crate::shared::AppError;

/// 校验级别：ok 通过、warn 建议修、block 硬性拦截。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckLevel {
    Ok,
    Warn,
    Block,
}

#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub level: CheckLevel,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReleaseReport {
    pub ready: bool,
    pub checks: Vec<Check>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product: Option<ProductRow>,
}

pub struct ReleaseService {
    db: Arc<Database>,
    deploy_jobs: Arc<DeployJobService>,
    containers: Arc<ContainerService>,
}

impl ReleaseService {
    pub fn new(
        db: Arc<Database>,
        deploy_jobs: Arc<DeployJobService>,
        containers: Arc<ContainerService>,
    ) -> Self {
        Self { db, deploy_jobs, containers }
    }

    /// 校验一个发布请求。`compose` / `dockerfile` 传了就用传入的，缺省读目录内已有文件。
    pub fn validate(
        &self,
        product: &str,
        name: &str,
        compose: Option<&str>,
        dockerfile: Option<&str>,
    ) -> Result<ReleaseReport, AppError> {
        let mut checks = Vec::new();

        // 1. 登记表命中。
        let row = self.db.get_product(product).map_err(AppError::from)?;
        match &row {
            Some(r) => checks.push(Check {
                level: CheckLevel::Ok,
                code: "product_registered".into(),
                message: format!("产品已登记：{} → {}:{}", r.product, r.server, r.port),
            }),
            None => {
                checks.push(Check {
                    level: CheckLevel::Block,
                    code: "product_registered".into(),
                    message: format!("产品 {product} 未登记，先登记再部署"),
                });
                return Ok(ReleaseReport { ready: false, checks, product: row });
            }
        }

        // 2. 命名。
        let named_kind = crate::domain::product::name_kind(name);
        if named_kind.is_probe_like() {
            checks.push(Check {
                level: CheckLevel::Block,
                code: "name_valid".into(),
                message: "发布（backend/frontend）不能用探针命名；tmp-/probe- 只属于 oneshot/probe".into(),
            });
        } else {
            checks.push(Check {
                level: CheckLevel::Ok,
                code: "name_valid".into(),
                message: format!("命名合规：{name}"),
            });
        }

        // 3. 端口。
        if let Some(r) = &row {
            let listeners = crate::infrastructure::system::listeners();
            let owner = listeners.iter().find(|l| l.port == r.port);
            match owner {
                None => checks.push(Check {
                    level: CheckLevel::Ok,
                    code: "port_free".into(),
                    message: format!("端口 {} 空闲", r.port),
                }),
                Some(u) => checks.push(Check {
                    level: CheckLevel::Warn,
                    code: "port_free".into(),
                    message: format!(
                        "端口 {} 被 {} 占用（容器 {:?}）—— 若是替换发布，用 release_run(replace=旧名)",
                        r.port,
                        u.process,
                        u.container
                    ),
                }),
            }
        }

        // 4. 目录内容 + compose + Dockerfile（能读才查）。
        let dir = self.deploy_jobs.dir_of(name);
        let compose_text = match compose {
            Some(c) => Some(c.to_string()),
            None => read_opt(&dir.join("docker-compose.yml")),
        };
        let dockerfile_text = match dockerfile {
            Some(d) => Some(d.to_string()),
            None => read_opt(&dir.join("Dockerfile")),
        };

        if let Some(c) = &compose_text {
            self.check_compose(&mut checks, c, row.as_ref());
        } else {
            checks.push(Check {
                level: CheckLevel::Block,
                code: "compose_missing".into(),
                message: "没有 docker-compose.yml，无法校验（先 create 或传 compose）".into(),
            });
        }

        if let Some(d) = &dockerfile_text {
            self.check_dockerfile(&mut checks, d, name);
        } else {
            checks.push(Check {
                level: CheckLevel::Warn,
                code: "dockerfile_missing".into(),
                message: "没有 Dockerfile".into(),
            });
        }

        // 5. 目录无源码。
        self.check_no_source(&mut checks, &dir);

        // 6. 二进制 ELF。
        if let Some(r) = &row {
            let bin = dir.join(&r.server);
            if bin.is_file() {
                match elf_kind(&bin) {
                    Some((class, gnu)) => checks.push(Check {
                        level: if gnu { CheckLevel::Ok } else { CheckLevel::Block },
                        code: "binary_gnu_elf".into(),
                        message: format!(
                            "二进制 {} {}，{}",
                            r.server,
                            class,
                            if gnu { "GNU ABI" } else { "非 GNU（要求 Linux GNU ELF）" }
                        ),
                    }),
                    None => checks.push(Check {
                        level: CheckLevel::Warn,
                        code: "binary_gnu_elf".into(),
                        message: format!("{} 不是 ELF（或尚未上传产物）", r.server),
                    }),
                }
            }
        }

        let ready = !checks.iter().any(|c| c.level == CheckLevel::Block);
        Ok(ReleaseReport { ready, checks, product: row })
    }

    fn check_compose(&self, checks: &mut Vec<Check>, text: &str, row: Option<&ProductRow>) {
        let has = |needle: &str| text.contains(needle);
        let push = |checks: &mut Vec<Check>, level: CheckLevel, code: &str, msg: &str| {
            checks.push(Check { level, code: code.into(), message: msg.to_string() });
        };

        if has("networks:") && has("name: local") {
            push(checks, CheckLevel::Ok, "network_local", "网络 local 已接");
        } else if has("name: local") {
            push(checks, CheckLevel::Ok, "network_local", "网络 local 已接");
        } else {
            push(checks, CheckLevel::Block, "network_local", "compose 必须接外部网络 local");
        }

        push(
            checks,
            if has("restart: always") { CheckLevel::Ok } else { CheckLevel::Warn },
            "restart_always",
            if has("restart: always") { "restart: always 已设" } else { "缺 restart: always" },
        );

        push(
            checks,
            if has("json-file") && has("max-size") && has("max-file") {
                CheckLevel::Ok
            } else {
                CheckLevel::Warn
            },
            "log_rotation",
            if has("json-file") { "日志 json-file 已设" } else { "缺日志轮转（json-file 50m×10）" },
        );

        push(
            checks,
            if has("TZ=Asia/Shanghai") { CheckLevel::Ok } else { CheckLevel::Warn },
            "timezone",
            if has("TZ=Asia/Shanghai") { "时区 Asia/Shanghai" } else { "缺 TZ=Asia/Shanghai" },
        );

        push(
            checks,
            if has("APP_ENV=prod") { CheckLevel::Ok } else { CheckLevel::Block },
            "app_env_prod",
            if has("APP_ENV=prod") { "APP_ENV=prod" } else { "缺 APP_ENV=prod" },
        );

        if let Some(r) = row {
            let pfx = &r.env_prefix;
            let ok_msg = format!("变量前缀 {} 已用", pfx);
            let warn_msg = format!("未发现变量前缀 {}（应为 ZG_<PRODUCT>__*）", pfx);
            push(
                checks,
                if has(pfx.as_str()) { CheckLevel::Ok } else { CheckLevel::Warn },
                "env_prefix",
                if has(pfx.as_str()) { &ok_msg } else { &warn_msg },
            );
        }

        push(
            checks,
            if has("healthcheck") || has("wget") { CheckLevel::Ok } else { CheckLevel::Warn },
            "healthcheck",
            if has("healthcheck") { "healthcheck 已配" } else { "无 healthcheck（有 /health 应配）" },
        );
    }

    fn check_dockerfile(&self, checks: &mut Vec<Check>, text: &str, name: &str) {
        let low = text.to_lowercase();
        let push = |checks: &mut Vec<Check>, level: CheckLevel, code: &str, msg: &str| {
            checks.push(Check { level, code: code.into(), message: msg.to_string() });
        };

        if low.contains("debian:bookworm-slim") {
            push(checks, CheckLevel::Ok, "base_image", "基础镜像 debian:bookworm-slim");
        } else if low.contains("alpine") {
            push(
                checks,
                CheckLevel::Warn,
                "base_image",
                "基础镜像是 alpine，契约要求 debian:bookworm-slim（历史兼容暂放行）",
            );
        } else {
            push(checks, CheckLevel::Block, "base_image", "基础镜像必须是 debian:bookworm-slim");
        }

        let copy_lines: Vec<&str> = low
            .lines()
            .filter(|l| l.trim_start().starts_with("copy"))
            .collect();
        let copies_binary = copy_lines.iter().any(|l| l.contains(name));
        let copies_source = copy_lines
            .iter()
            .any(|l| l.contains("src") || l.contains(".cargo") || l.contains("package.json") || l.contains("cargo.toml"));
        if copies_binary && !copies_source {
            push(checks, CheckLevel::Ok, "copy_only_binary", "Dockerfile 仅 COPY 二进制");
        } else if copies_source {
            push(checks, CheckLevel::Block, "copy_only_binary", "Dockerfile 复制了源码，禁止");
        } else {
            push(checks, CheckLevel::Warn, "copy_only_binary", "未识别 COPY 二进制（检查 COPY 目标）");
        }

        if low.contains("cargo build")
            || low.contains("go build")
            || low.contains("npm run build")
            || low.contains("npm install")
            || low.contains("pnpm build")
            || low.contains("zig build")
            || low.contains("mvn ")
        {
            push(checks, CheckLevel::Block, "no_build_in_script", "Dockerfile 含构建命令，禁止");
        }
    }

    fn check_no_source(&self, checks: &mut Vec<Check>, dir: &Path) {
        if !dir.is_dir() {
            return;
        }
        for bad in [".git", "src", "Cargo.toml", "package.json", "node_modules"] {
            if dir.join(bad).exists() {
                checks.push(Check {
                    level: CheckLevel::Block,
                    code: "no_source_in_dir".into(),
                    message: format!("部署目录含源码标记 {bad}，禁止"),
                });
                return;
            }
        }
    }

    // ── P1：发布执行 / 冒烟 / 端口归属 / 环境变量键名 ──

    /// 发布执行（release contract `release_run`）。
    ///
    /// 顺序：停旧(replace) → 起新(run) → 等 healthy → 冒烟；任一步失败自动回切旧容器。
    /// 这是唯一合法的「停旧起新」路径。
    pub async fn run_release(
        &self,
        name: &str,
        replace: Option<&str>,
        wait_healthy_ms: u64,
        smoke_url: Option<&str>,
        actor: &str,
        actor_kind: &str,
    ) -> Result<ReleaseRunResult, AppError> {
        let job = self.deploy_jobs.get_by_ref(name)?;
        let old_stopped = if let Some(old) = replace {
            let stopped = self.stop_if_running(old).await?;
            stopped
        } else {
            false
        };

        // 起新：走部署任务通道，脚本跑 `docker compose up -d --build`。
        let run = self.deploy_jobs.run(&job.id, actor, actor_kind).await?;
        let run_id = run.id.clone();

        // 等脚本跑完。
        let mut offset = 0u64;
        let finished = loop {
            let log = self.deploy_jobs.run_log(&run_id, offset).await?;
            offset = log.offset;
            if log.finished {
                break log.exit_code.unwrap_or(-1) == 0;
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        };

        if !finished {
            self.rollback(replace, old_stopped).await;
            return Ok(ReleaseRunResult {
                ok: false,
                run_id,
                old_stopped,
                rolled_back: old_stopped,
                healthy: false,
                smoke: None,
                stage: "run".into(),
            });
        }

        // 等 healthy（容器 inspect 的 health 字段）。
        let healthy = self.wait_healthy(name, wait_healthy_ms).await;
        if !healthy {
            self.rollback(replace, old_stopped).await;
            return Ok(ReleaseRunResult {
                ok: false,
                run_id,
                old_stopped,
                rolled_back: old_stopped,
                healthy: false,
                smoke: None,
                stage: "healthy".into(),
            });
        }

        // 冒烟。
        let smoke = if let Some(url) = smoke_url {
            let r = self.smoke(url, 200, 15, 2000).await;
            if !r.ok {
                self.rollback(replace, old_stopped).await;
                return Ok(ReleaseRunResult {
                    ok: false,
                    run_id,
                    old_stopped,
                    rolled_back: old_stopped,
                    healthy,
                    smoke: Some(r),
                    stage: "smoke".into(),
                });
            }
            Some(r)
        } else {
            None
        };

        Ok(ReleaseRunResult {
            ok: true,
            run_id,
            old_stopped,
            rolled_back: false,
            healthy,
            smoke,
            stage: "done".into(),
        })
    }

    async fn stop_if_running(&self, name: &str) -> Result<bool, AppError> {
        let list = self.containers.list().await?;
        let Some(c) = list.containers.iter().find(|c| c.name == name) else {
            return Ok(false);
        };
        if c.state != "running" {
            return Ok(false);
        }
        self.containers.stop(name).await?;
        Ok(true)
    }

    async fn rollback(&self, replace: Option<&str>, was_stopped: bool) {
        if !was_stopped {
            return;
        }
        if let Some(old) = replace {
            let _ = self.containers.start(old).await;
        }
    }

    async fn wait_healthy(&self, name: &str, wait_ms: u64) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(wait_ms);
        while std::time::Instant::now() < deadline {
            if let Ok(info) = self.containers.inspect(name).await {
                if let Some(h) = info.get("health").and_then(|v| v.as_str()) {
                    if h == "healthy" {
                        return true;
                    }
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
        }
        false
    }

    /// 冒烟：轮询 GET 直到状态码命中或超时。
    pub async fn smoke(
        &self,
        url: &str,
        expect_status: u16,
        retries: u32,
        interval_ms: u64,
    ) -> SmokeResult {
        let mut last_status = 0u16;
        let mut attempts = 0u32;
        for _ in 0..retries {
            attempts += 1;
            match self.probe_once(url).await {
                Some(status) => {
                    last_status = status;
                    if status == expect_status {
                        return SmokeResult {
                            ok: true,
                            status,
                            attempts,
                        };
                    }
                }
                None => {}
            }
            tokio::time::sleep(std::time::Duration::from_millis(interval_ms)).await;
        }
        SmokeResult { ok: false, status: last_status, attempts }
    }

    async fn probe_once(&self, url: &str) -> Option<u16> {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .ok()?;
        client
            .get(url)
            .send()
            .await
            .ok()
            .map(|r| r.status().as_u16())
    }

    /// 端口归属：查登记表端口或任意端口被谁占。
    pub fn port_owner(&self, port: u16) -> PortOwner {
        let listeners = crate::infrastructure::system::listeners();
        let owner = listeners.iter().find(|l| l.port == port);
        // 是否登记表里的业务端口。
        let is_business = self
            .db
            .list_product_registry()
            .map(|rows| rows.iter().any(|r| r.port == port))
            .unwrap_or(false);
        match owner {
            None => PortOwner {
                port,
                owner: "free".into(),
                detail: String::new(),
                is_business_port: is_business,
            },
            Some(u) => {
                let owner = if u.container.is_some() {
                    "container"
                } else if u.pid.is_some() {
                    "process"
                } else {
                    "unknown"
                };
                PortOwner {
                    port,
                    owner: owner.into(),
                    detail: format!(
                        "{} (pid {:?}) 容器 {:?}",
                        u.process, u.pid, u.container
                    ),
                    is_business_port: is_business,
                }
            }
        }
    }

    /// 上传二进制产物。校验必须是 Linux GNU ELF，非 GNU 拒绝（挡住 macOS Mach-O、
    /// 裸二进制）。写到 /opt/docker-apps/<name>/<name>，与 Dockerfile 的 `COPY <name>`
    /// 对齐。
    pub fn upload_binary(&self, name: &str, bytes: &[u8]) -> Result<UploadResult, AppError> {
        // 先落到临时文件做 ELF 校验，再决定是否写进部署目录。
        let dir = self.deploy_jobs.dir_of(name);
        std::fs::create_dir_all(&dir)
            .map_err(|e| AppError::internal(format!("创建 {} 失败：{e}", dir.display())))?;

        let tmp = dir.join(format!(".upload-{}", uuid::Uuid::new_v4()));
        std::fs::write(&tmp, bytes).map_err(|e| AppError::internal(format!("写入临时文件失败：{e}")))?;

        let (class, gnu) = elf_kind(&tmp)
            .ok_or_else(|| {
                let _ = std::fs::remove_file(&tmp);
                AppError::bad_request("产物不是 ELF 文件")
            })?;
        if !gnu {
            let _ = std::fs::remove_file(&tmp);
            return Err(AppError::bad_request(format!(
                "产物是 {class} 但非 GNU ABI，契约要求 Linux GNU ELF（本地 zig build 生成）"
            )));
        }

        let target = dir.join(name);
        std::fs::rename(&tmp, &target)
            .map_err(|e| AppError::internal(format!("落位失败：{e}")))?;
        // 产物要可执行。
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755));
        }

        Ok(UploadResult {
            name: name.to_string(),
            path: target.display().to_string(),
            size: bytes.len() as u64,
            class,
            gnu,
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ReleaseRunResult {
    pub ok: bool,
    pub run_id: String,
    pub old_stopped: bool,
    pub rolled_back: bool,
    pub healthy: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub smoke: Option<SmokeResult>,
    pub stage: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SmokeResult {
    pub ok: bool,
    pub status: u16,
    pub attempts: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct PortOwner {
    pub port: u16,
    pub owner: String,
    pub detail: String,
    pub is_business_port: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct UploadResult {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub class: String,
    pub gnu: bool,
}

fn read_opt(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

/// 判断是不是 ELF，返回 (位数, 是否 GNU ABI)。
/// GNU ELF 的 `EI_OSABI`（e_ident[7]）为 0（SysV/GNU）或 3（GNU）。musl 通常也是 0，
/// 但契约只要求"Linux GNU ELF"，这里主要挡住 macOS Mach-O 与裸二进制。
fn elf_kind(path: &Path) -> Option<(String, bool)> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut head = [0u8; 64];
    let n = f.read(&mut head).ok()?;
    if n < 20 || &head[0..4] != b"\x7fELF" {
        return None;
    }
    let class = if head[4] == 1 { "32-bit".to_string() } else { "64-bit".to_string() };
    let osabi = head[7];
    let gnu = osabi == 0 || osabi == 3;
    Some((class, gnu))
}

/// 从 Caddyfile 里找某个域名反代到哪（host:port + 容器名）。
/// 契约 `caddy_route_for`：切网关前先查，别写错 target。
pub fn route_for(raw: &str, domain: &str) -> Option<RouteTarget> {
    let parsed = crate::domain::caddy::parse_caddyfile(raw);
    let site = parsed
        .sites
        .iter()
        .find(|s| s.addr.eq_ignore_ascii_case(domain) || s.addr.eq_ignore_ascii_case(&format!("{domain}:443")) || s.addr.eq_ignore_ascii_case(&format!("https://{domain}")))?;

    // 找 reverse_proxy 指令，取第一个参数（上游地址，通常是 localhost:端口）。
    let mut target = String::new();
    let mut port: Option<u16> = None;
    for d in &site.directives {
        if d.key == "reverse_proxy" {
            if let Some(first) = d.args.first() {
                target = first.clone();
                // 从 localhost:8100 这类地址里剥出端口。
                port = first.rsplit_once(':').and_then(|(_, p)| p.parse::<u16>().ok());
            }
            break;
        }
    }

    Some(RouteTarget {
        domain: domain.to_string(),
        target,
        port,
        container: None,
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct RouteTarget {
    pub domain: String,
    pub target: String,
    pub port: Option<u16>,
    pub container: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 从_caddyfile_找反代目标() {
        let raw = "www.zenceglow.com {\n\treverse_proxy localhost:8100\n}\napi.zenceglow.com {\n\treverse_proxy 127.0.0.1:8105\n}\n";
        let r = route_for(raw, "www.zenceglow.com").unwrap();
        assert_eq!(r.target, "localhost:8100");
        assert_eq!(r.port, Some(8100));

        let r2 = route_for(raw, "api.zenceglow.com").unwrap();
        assert_eq!(r2.port, Some(8105));

        assert!(route_for(raw, "nope.com").is_none());
    }

    #[test]
    fn 上传拒绝非_gnu_产物() {
        let db = Arc::new(Database::open(Path::new(":memory:")).unwrap());
        let root = std::env::temp_dir().join(format!("zops-upload-{}", std::process::id()));
        let jobs = Arc::new(DeployJobService::new(db.clone(), root.clone(), None));
        let containers = Arc::new(ContainerService::new(Arc::new(
            crate::infrastructure::docker::DockerClient::connect(),
        )));
        let svc = ReleaseService::new(db, jobs, containers);

        // 不是 ELF（纯文本）→ 拒绝。
        assert!(svc.upload_binary("probe-x", b"not an elf").is_err());

        // 合法的 64-bit GNU ELF 头（补足 64 字节）。
        let mut elf = vec![0u8; 64];
        elf[..4].copy_from_slice(b"\x7fELF");
        elf[4] = 2; // 64-bit
        elf[7] = 0; // SysV/GNU
        let r = svc.upload_binary("zenceglow-main-server", &elf).unwrap();
        assert!(r.gnu);
        assert!(r.class.contains("64"));

        let _ = std::fs::remove_dir_all(&root);
    }
}
