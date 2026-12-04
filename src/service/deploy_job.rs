//! 部署任务通道。
//!
//! 手动（面板上三步走：传产物 → 写脚本 → 执行）和 agent 自动部署走的是同一套：
//! 一个任务 = 一个部署目录（`/opt/docker-apps/<name>/`）+ 若干上传的产物 + 一段
//! 部署脚本；每次执行写一条 `deploy_runs`，谁在什么时候部署了什么、结果如何，
//! 事后都能查。
//!
//! 为什么不省掉这一层让 agent 直接 `docker compose up`：那样没有记录，脚本和
//! compose 的写法也固定不下来 —— 这台机器上跑了二十来个服务，端口、网络、日志
//! 轮转、反代的习惯全靠这条通道统一。

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncSeekExt, BufReader};
use tokio::process::Command;
use tokio::sync::Mutex;

use crate::domain::deploy_job::{
    DeployFile, DeployFileContent, DeployFileEntry, DeployJob, DeployRun, RunLog,
};
use crate::domain::product::JobKind;
use crate::infrastructure::db::sqlite::{Database, DeployJobRow, DeployRunRow};
use crate::service::notify::{hostname, NotifyService};
use crate::shared::AppError;

/// 部署脚本本身的大小上限。脚本是文本，64KB 已经离谱地长了。
const MAX_SCRIPT: usize = 64 * 1024;
/// 单个产物上限。DMG / tgz 常见十几 MB，"256MB 还传不上来"基本是传错东西了。
const MAX_FILE: usize = 256 * 1024 * 1024;
/// 一次构建可能很久（拉依赖、编译），但不能无限挂着。
const RUN_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// 记录里留的末尾输出。
const OUTPUT_TAIL: usize = 8 * 1024;
/// 单次增量读日志的上限，别让前端一次拉走几百 MB。
const MAX_LOG_CHUNK: u64 = 512 * 1024;

const STATUS_RUNNING: &str = "running";
const STATUS_SUCCESS: &str = "success";
const STATUS_FAILED: &str = "failed";

pub struct DeployJobService {
    db: Arc<Database>,
    root: PathBuf,
    /// 正在跑的任务名。同一个任务不允许两路同时部署 —— 两次 compose 撞在一起
    /// 是那种"排查一晚上发现是并发"的问题。
    ///
    /// 必须是 `Arc`：`run()` 里插入名字的是**服务实例本身**，真正跑完脚本的是
    /// `tokio::spawn` 出去的克隆体。以前 `Clone` 给 busy 新建了一个空集合，于是
    /// 克隆体 `remove` 清的是另一份，原实例里的名字永远留着 —— 表现就是"部署任务
    /// 跑过一次之后，再点就永远提示正在部署"，只有重启面板才能恢复。
    busy: Arc<Mutex<HashSet<String>>>,
    /// 部署结束后往订阅了 `deploy` 事件的渠道推一条通知。
    ///
    /// 是 `Option` 只为了让单元测试不被迫造一个通知服务：生产里 `main.rs` 一定传
    /// `Some`。这个字段是后加的 —— 在此之前部署跑完什么都不发，用户只能自己刷面板
    /// 看结果，正是这次要修的 bug。
    notify: Option<Arc<NotifyService>>,
}

impl Clone for DeployJobService {
    fn clone(&self) -> Self {
        Self {
            db: self.db.clone(),
            root: self.root.clone(),
            busy: Arc::clone(&self.busy),
            notify: self.notify.clone(),
        }
    }
}

impl DeployJobService {
    pub fn new(db: Arc<Database>, root: PathBuf, notify: Option<Arc<NotifyService>>) -> Self {
        Self {
            db,
            root,
            busy: Arc::new(Mutex::new(HashSet::new())),
            notify,
        }
    }

    pub fn dir_of(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    // ── 任务 ──

    pub fn list(&self) -> Result<Vec<DeployJob>, AppError> {
        let rows = self.db.list_deploy_jobs().map_err(AppError::from)?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(self.hydrate(row)?);
        }
        Ok(out)
    }

    /// 只列正式任务（backend/frontend），把 oneshot/probe 探针挡在默认视图外。
    /// release contract：`job_list` 默认仅 prod，`include_probes=true` 才列探针。
    pub fn list_prod(&self) -> Result<Vec<DeployJob>, AppError> {
        Ok(self
            .list()?
            .into_iter()
            .filter(|j| !JobKind::parse(&j.kind).map(|k| k.is_probe_like()).unwrap_or(false))
            .collect())
    }

    /// 探针 GC：清理过期的 oneshot/probe（按 ttl_h）。返回命中的任务名。
    /// dry_run=true 只列不删。目录删除要过 purge 语义与路径校验，交给 delete_with。
    pub fn probe_gc(&self, older_than_h: i64, dry_run: bool) -> Result<Vec<String>, AppError> {
        let rows = self.db.gc_probe_jobs(older_than_h).map_err(AppError::from)?;
        let mut matched = Vec::with_capacity(rows.len());
        for row in rows {
            if row.status == STATUS_RUNNING {
                continue;
            }
            if !dry_run {
                self.db
                    .delete_deploy_job(&row.id)
                    .map_err(AppError::from)?;
            }
            matched.push(row.name);
        }
        Ok(matched)
    }

    pub fn get(&self, id: &str) -> Result<DeployJob, AppError> {
        let row = self
            .db
            .get_deploy_job(id)
            .map_err(AppError::from)?
            .ok_or_else(|| AppError::not_found("部署任务不存在"))?;
        self.hydrate(row)
    }

    /// agent 习惯用服务名说话（`zenceglow-shop-server`），面板用 id。两个都收。
    pub fn get_by_ref(&self, key: &str) -> Result<DeployJob, AppError> {
        let row = self
            .db
            .get_deploy_job(key)
            .map_err(AppError::from)?
            .or(self
                .db
                .find_deploy_job_by_name(key)
                .map_err(AppError::from)?)
            .ok_or_else(|| AppError::not_found(format!("部署任务不存在：{key}")))?;
        self.hydrate(row)
    }

    fn hydrate(&self, row: DeployJobRow) -> Result<DeployJob, AppError> {
        let files = self
            .db
            .list_deploy_files(&row.id)
            .map_err(AppError::from)?
            .into_iter()
            .map(|f| DeployFile {
                path: f.path,
                size: f.size,
                uploaded_at: f.uploaded_at,
                uploaded_by: f.uploaded_by,
            })
            .collect();
        Ok(DeployJob {
            dir: self.dir_of(&row.name).display().to_string(),
            id: row.id,
            name: row.name,
            note: row.note,
            script: row.script,
            source: row.source,
            status: row.status,
            actor: row.actor,
            actor_kind: row.actor_kind,
            actor_ip: row.actor_ip,
            kind: row.kind,
            ttl_h: row.ttl_h,
            container_name: row.container_name,
            container_id: row.container_id,
            last_run_at: row.last_run_at,
            last_exit_code: row.last_exit_code,
            last_duration_ms: row.last_duration_ms,
            created_at: row.created_at,
            updated_at: row.updated_at,
            files,
        })
    }

    /// 建任务 = 建目录 + 落一条记录。目录先建出来，用户下一步就能往里传东西。
    ///
    /// **规范落在这一步**：不管发起者是人（面板）还是 agent（MCP），创建时都会把
    /// compose / Dockerfile / 部署脚本按这台机器的既有习惯写好 —— 网络 `local`、
    /// `restart: always`、`TZ`、日志轮转、前端不发布端口 / 后端发布一个。
    /// 规范写在文档里只能靠自觉，写进创建动作里才是"一个规范"。
    ///
    /// **探针规则**（release contract 第 5 节）：`kind` 为 oneshot/probe 时默认只跑
    /// shell，**不写 compose 骨架、不起容器、不占端口**；名字强制 `tmp-`/`probe-`
    /// 前缀，带 TTL。
    pub fn create(
        &self,
        name: &str,
        note: &str,
        source: &str,
        actor: &str,
        actor_kind: &str,
        actor_ip: &str,
        kind: &str,
        port: Option<u16>,
        ttl_h: Option<i64>,
    ) -> Result<DeployJob, AppError> {
        let kind = JobKind::parse(kind).unwrap_or(JobKind::Backend);
        let name = self.check_name(name)?;

        // 探针/一次性：只跑 shell，不落 compose 骨架。
        if kind.is_probe_like() {
            let prefix_ok = match kind {
                JobKind::Oneshot => name.starts_with("tmp-"),
                JobKind::Probe => name.starts_with("probe-"),
                _ => true,
            };
            if !prefix_ok {
                return Err(AppError::bad_request(format!(
                    "{kind} 类型的任务名必须以 {prefix} 开头（用 tmp- 或 probe- 前缀）",
                    kind = kind.as_str(),
                    prefix = match kind {
                        JobKind::Oneshot => "tmp-",
                        JobKind::Probe => "probe-",
                        _ => "",
                    }
                )));
            }
            let ttl = ttl_h.or_else(|| kind.default_ttl_h().map(|v| v as i64));
            let dir = self.dir_of(name);
            std::fs::create_dir_all(&dir)
                .map_err(|e| AppError::internal(format!("创建 {} 失败：{e}", dir.display())))?;
            let id = uuid::Uuid::new_v4().to_string();
            self.db
                .create_deploy_job(
                    &id, name, note.trim(), source, actor, actor_kind, actor_ip,
                    kind.as_str(), ttl,
                )
                .map_err(AppError::from)?;
            return self.get(&id);
        }

        // 骨架。前端只在网关后面（不发布宿主端口），后端发布一个宿主端口。
        let frontend = kind == JobKind::Frontend;
        let port = if frontend {
            0
        } else {
            port.unwrap_or_else(pick_free_port)
        };
        let script = deploy_script(name, frontend, port);
        let files: Vec<(&str, String)> = vec![
            ("docker-compose.yml", compose_file(name, frontend, port)),
            ("Dockerfile", dockerfile(name, frontend, port)),
            ("deploy.sh", script.clone()),
        ];
        self.persist(
            name, note, source, actor, actor_kind, actor_ip, &files, &script,
            kind.as_str(), ttl_h,
        )
    }

    /// 按**给定的** compose 与脚本建任务，跳过骨架。
    ///
    /// 应用市场走这条路。基础设施应用（MySQL / Redis / MinIO…）用的是官方镜像，
    /// **没有构建步骤** —— 走 `create()` 的骨架会多写一个 Dockerfile、脚本里多一句
    /// `docker build`，而那个 Dockerfile 是 `COPY <name> .`（等着用户传二进制），
    /// 必然失败。所以这里只落应用自己的 compose 与脚本。
    ///
    /// 其余行为与 `create()` 完全一致（目录已存在就不覆盖、脚本落库、产物登记），
    /// 因为它们共用 `persist()` —— 两套创建路径不该在"覆盖还是补缺"这种细节上分叉。
    pub fn create_rendered(
        &self,
        name: &str,
        note: &str,
        source: &str,
        actor: &str,
        actor_kind: &str,
        actor_ip: &str,
        files: &[(&str, String)],
        script: &str,
    ) -> Result<DeployJob, AppError> {
        let name = self.check_name(name)?;
        self.persist(
            name, note, source, actor, actor_kind, actor_ip, files, script,
            "backend", None,
        )
    }

    /// 名字既是目录名又是容器名，所以字符集就是一道安全边界。
    fn check_name<'a>(&self, name: &'a str) -> Result<&'a str, AppError> {
        let name = name.trim();
        if !valid_name(name) {
            return Err(AppError::bad_request(
                "服务名只能用 a-z 0-9 - _，且以字母数字开头（它同时是目录名和容器名）",
            ));
        }
        if self
            .db
            .find_deploy_job_by_name(name)
            .map_err(AppError::from)?
            .is_some()
        {
            return Err(AppError::bad_request(format!("已经有一个叫 {name} 的部署任务了")));
        }
        Ok(name)
    }

    /// 落盘 + 落库。`create()` 与 `create_rendered()` 的共同尾巴。
    fn persist(
        &self,
        name: &str,
        note: &str,
        source: &str,
        actor: &str,
        actor_kind: &str,
        actor_ip: &str,
        files: &[(&str, String)],
        script: &str,
        kind: &str,
        ttl_h: Option<i64>,
    ) -> Result<DeployJob, AppError> {
        let source = if source == "agent" { "agent" } else { "manual" };
        let dir = self.dir_of(name);
        std::fs::create_dir_all(&dir)
            .map_err(|e| AppError::internal(format!("创建 {} 失败：{e}", dir.display())))?;

        // **只补缺的，不覆盖已有的**：纳管一个本来就存在、手写过配置的服务时，
        // 把它目录里的 compose/Dockerfile 冲掉是最不能犯的错。应用市场重装同一个
        // 应用时这条同样管用 —— 已经改过的 compose 不会被悄悄盖回去。
        for (file, body) in files {
            let path = dir.join(file);
            if path.exists() {
                continue;
            }
            std::fs::write(&path, body)
                .map_err(|e| AppError::internal(format!("写入 {file} 失败：{e}")))?;
        }
        // 脚本以目录里那份为准（老目录里可能已经有一份），没有才用传进来的。
        let script = std::fs::read_to_string(dir.join("deploy.sh"))
            .unwrap_or_else(|_| script.to_string());

        let id = uuid::Uuid::new_v4().to_string();
        self.db
            .create_deploy_job(
                &id, name, note.trim(), source, actor, actor_kind, actor_ip, kind, ttl_h,
            )
            .map_err(AppError::from)?;
        // 脚本直接落库：面板第 2 步、agent 的 put_script 都从这儿起步。
        self.db.save_deploy_script(&id, &script).map_err(AppError::from)?;
        for (file, body) in files {
            self.db
                .upsert_deploy_file(
                    &uuid::Uuid::new_v4().to_string(),
                    &id,
                    file,
                    body.len() as i64,
                    actor,
                )
                .map_err(AppError::from)?;
        }
        // 从库里重读一次：脚本和产物是刚写进去的，别把创建前的快照返回给调用方。
        self.get(&id)
    }

    /// 重装用：按最新参数把面板渲染的文件覆盖一遍，脚本也换成新的。
    ///
    /// 和 `persist()` 的"不覆盖已有文件"是**故意相反**的。那条规则防的是冲掉用户
    /// 手写的 compose；走这里的只有应用市场重装同一个应用 —— 那些文件本来就是
    /// 面板渲染的，用旧参数留着它们才是错（换了端口，compose 还是旧的，装完连不上）。
    /// 数据目录一律不碰。
    pub fn rewrite(
        &self,
        id: &str,
        files: &[(&str, String)],
        script: &str,
        actor: &str,
    ) -> Result<DeployJob, AppError> {
        let job = self.get(id)?;
        if job.status == STATUS_RUNNING {
            return Err(AppError::bad_request("上一次部署还在跑，等它结束再重装"));
        }
        let dir = self.dir_of(&job.name);
        std::fs::create_dir_all(&dir)
            .map_err(|e| AppError::internal(format!("创建 {} 失败：{e}", dir.display())))?;
        for (file, body) in files {
            std::fs::write(dir.join(file), body)
                .map_err(|e| AppError::internal(format!("写入 {file} 失败：{e}")))?;
        }
        self.db
            .save_deploy_script(id, script)
            .map_err(AppError::from)?;
        for (file, body) in files {
            self.db
                .upsert_deploy_file(
                    &uuid::Uuid::new_v4().to_string(),
                    id,
                    file,
                    body.len() as i64,
                    actor,
                )
                .map_err(AppError::from)?;
        }
        self.get(id)
    }

    pub fn save_script(&self, id: &str, script: &str) -> Result<DeployJob, AppError> {
        if script.len() > MAX_SCRIPT {
            return Err(AppError::bad_request("部署脚本太长了"));
        }
        let job = self.get(id)?;
        if job.status == STATUS_RUNNING {
            return Err(AppError::bad_request("正在部署，等这一次跑完再改脚本"));
        }
        self.db
            .save_deploy_script(id, script)
            .map_err(AppError::from)?;
        self.get(id)
    }

    pub fn delete(&self, id: &str) -> Result<(), AppError> {
        let job = self.get(id)?;
        if job.status == STATUS_RUNNING {
            return Err(AppError::bad_request("正在部署，不能删"));
        }
        self.db.delete_deploy_job(id).map_err(AppError::from)?;
        // 目录留着：里面是用户传上去的产物，删记录不该顺手删文件。
        Ok(())
    }

    /// 删任务，`purge=true` 时连部署目录一起删。
    ///
    /// 面板上的「删除」故意只删记录：目录里可能有用户下回还要用的产物。
    /// 但 agent 建的一次性任务（`tmp-*`、`zops-*-verify`）反过来了 ——
    /// 记录和目录都是垃圾，只删记录会在 `/opt/docker-apps/` 里留下一个
    /// 没有归属的目录。这个入口就是给那种收尾用的，删目录前会核对它确实
    /// 在部署根目录下面，且不是根目录本身。
    pub fn delete_with(&self, id: &str, purge: bool) -> Result<(String, bool), AppError> {
        let job = self.get(id)?;
        if job.status == STATUS_RUNNING {
            return Err(AppError::bad_request("正在部署，不能删"));
        }

        let mut removed_dir = false;
        if purge {
            let dir = self.dir_of(&job.name);
            if dir.exists() {
                let root = std::fs::canonicalize(&self.root).unwrap_or_else(|_| self.root.clone());
                let canon = std::fs::canonicalize(&dir)
                    .map_err(|e| AppError::internal(format!("解析 {} 失败：{e}", dir.display())))?;
                if canon == root || !canon.starts_with(&root) {
                    return Err(AppError::bad_request(format!(
                        "拒绝删除部署目录之外的路径：{}",
                        canon.display()
                    )));
                }
                std::fs::remove_dir_all(&canon)
                    .map_err(|e| AppError::internal(format!("删除 {} 失败：{e}", canon.display())))?;
                removed_dir = true;
            }
        }

        self.db.delete_deploy_job(id).map_err(AppError::from)?;
        Ok((job.name, removed_dir))
    }

    /// 列部署目录里的文件。侦查用，不落任何记录。
    pub fn list_files(&self, job: &DeployJob) -> Result<Vec<DeployFileEntry>, AppError> {
        const MAX_ENTRIES: usize = 200;
        const MAX_DEPTH: usize = 3;

        let dir = self.dir_of(&job.name);
        if !dir.is_dir() {
            return Ok(Vec::new());
        }

        let mut out = Vec::new();
        let mut stack = vec![(dir.clone(), 0usize)];
        while let Some((current, depth)) = stack.pop() {
            if out.len() >= MAX_ENTRIES {
                break;
            }
            let Ok(read) = std::fs::read_dir(&current) else {
                continue;
            };
            for entry in read.filter_map(|e| e.ok()) {
                if out.len() >= MAX_ENTRIES {
                    break;
                }
                let name = entry.file_name().to_string_lossy().to_string();
                // `.git` 只会在有人违规把源码 clone 上来时出现，不列出来添乱。
                if name == ".git" {
                    continue;
                }
                let path = entry.path();
                let Ok(meta) = std::fs::symlink_metadata(&path) else {
                    continue;
                };
                let rel = path
                    .strip_prefix(&dir)
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_else(|_| name.clone());
                let is_dir = meta.is_dir();
                out.push(DeployFileEntry {
                    path: rel,
                    size: if is_dir { 0 } else { meta.len() },
                    is_dir,
                    modified: meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_secs()),
                });
                if is_dir && depth < MAX_DEPTH && !meta.file_type().is_symlink() {
                    stack.push((path, depth + 1));
                }
            }
        }

        out.sort_by(|a, b| {
            let kind = |e: &DeployFileEntry| if e.is_dir { 0 } else { 1 };
            kind(a).cmp(&kind(b)).then_with(|| a.path.cmp(&b.path))
        });
        Ok(out)
    }

    /// 读部署目录里的一个文本文件。
    ///
    /// 三条约束，都是为了让「读一眼」不再需要起一个容器或建一个任务：
    /// - 路径必须是部署目录内的相对路径，且解析后仍在目录里（符号链接也绕不出去）；
    /// - 只读前 `max_bytes`，二进制直接拒绝 —— 二进制塞进 JSON 没有意义；
    /// - `keys_only=true` 时按 dotenv 处理：只留键名，值打码。`.env` 里的值
    ///   是凭据，agent 要的是「有哪些键」，不是「值是多少」。
    pub fn read_file(
        &self,
        job: &DeployJob,
        rel_path: &str,
        max_bytes: usize,
        keys_only: bool,
    ) -> Result<DeployFileContent, AppError> {
        use std::io::Read;

        let rel = safe_rel_path(rel_path)?;
        let dir = self.dir_of(&job.name);
        let target = dir.join(&rel);

        let canon_dir = std::fs::canonicalize(&dir)
            .map_err(|e| AppError::bad_request(format!("部署目录不存在：{e}")))?;
        let canon = std::fs::canonicalize(&target)
            .map_err(|e| AppError::bad_request(format!("读取 {rel} 失败：{e}")))?;
        if !canon.starts_with(&canon_dir) {
            return Err(AppError::bad_request(format!(
                "路径必须是部署目录内的相对路径：{rel}"
            )));
        }

        let meta = std::fs::metadata(&canon)
            .map_err(|e| AppError::bad_request(format!("读取 {rel} 失败：{e}")))?;
        if meta.is_dir() {
            return Err(AppError::bad_request(format!("{rel} 是一个目录，先用 list_files 看里面")));
        }

        let limit = max_bytes.clamp(1024, 256 * 1024);
        let mut buf = Vec::new();
        std::fs::File::open(&canon)
            .map_err(|e| AppError::bad_request(format!("打开 {rel} 失败：{e}")))?
            .take((limit + 1) as u64)
            .read_to_end(&mut buf)
            .map_err(|e| AppError::internal(format!("读取 {rel} 失败：{e}")))?;

        let binary = buf.iter().take(8192).any(|b| *b == 0);
        let truncated = buf.len() > limit || meta.len() > limit as u64;
        buf.truncate(limit);

        let mut content = if binary {
            String::new()
        } else {
            String::from_utf8_lossy(&buf).to_string()
        };
        let mut redacted = false;
        if keys_only && !binary {
            content = redact_values(&content);
            redacted = true;
        }

        Ok(DeployFileContent {
            path: rel,
            size: meta.len(),
            content,
            truncated,
            binary,
            redacted,
        })
    }

    // ── 产物 ──

    /// 把一坨字节写到部署目录里的某个相对路径。
    pub fn upload(
        &self,
        id: &str,
        rel_path: &str,
        bytes: &[u8],
        actor: &str,
    ) -> Result<DeployJob, AppError> {
        if bytes.len() > MAX_FILE {
            return Err(AppError::bad_request(format!(
                "单个文件上限 {} MB",
                MAX_FILE / 1024 / 1024
            )));
        }
        let job = self.get(id)?;
        let rel = safe_rel_path(rel_path)?;
        let dir = self.dir_of(&job.name);
        let target = dir.join(&rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| AppError::internal(format!("创建目录失败：{e}")))?;
        }
        std::fs::write(&target, bytes).map_err(|e| AppError::internal(format!("写入失败：{e}")))?;

        self.db
            .upsert_deploy_file(
                &uuid::Uuid::new_v4().to_string(),
                id,
                &rel,
                bytes.len() as i64,
                actor,
            )
            .map_err(AppError::from)?;
        self.get(id)
    }

    pub fn delete_file(&self, id: &str, rel_path: &str) -> Result<DeployJob, AppError> {
        let job = self.get(id)?;
        let rel = safe_rel_path(rel_path)?;
        let target = self.dir_of(&job.name).join(&rel);
        let _ = std::fs::remove_file(&target);
        self.db
            .delete_deploy_file(id, &rel)
            .map_err(AppError::from)?;
        self.get(id)
    }

    // ── 执行 ──

    pub fn runs(&self, id: &str, limit: i64) -> Result<Vec<DeployRun>, AppError> {
        let limit = limit.clamp(1, 200);
        let rows = self
            .db
            .list_deploy_runs(id, limit)
            .map_err(AppError::from)?;
        Ok(rows.into_iter().map(to_run).collect())
    }

    /// 执行部署。脚本在部署目录里跑，输出边跑边追加进日志文件，前端按 offset 拉。
    pub async fn run(
        &self,
        id: &str,
        actor: &str,
        actor_kind: &str,
    ) -> Result<DeployRun, AppError> {
        let job = self.get(id)?;
        if job.script.trim().is_empty() {
            return Err(AppError::bad_request("还没写部署脚本"));
        }
        {
            let mut busy = self.busy.lock().await;
            if !busy.insert(job.name.clone()) {
                return Err(AppError::bad_request("这个任务正在部署，等它跑完"));
            }
        }

        let run_id = uuid::Uuid::new_v4().to_string();
        let log_dir = self.dir_of(&job.name).join(".zops-deploy");
        std::fs::create_dir_all(&log_dir)
            .map_err(|e| AppError::internal(format!("创建日志目录失败：{e}")))?;
        let log_path = log_dir.join(format!("{run_id}.log"));

        let row = self
            .db
            .create_deploy_run(
                &run_id,
                id,
                actor,
                actor_kind,
                &log_path.display().to_string(),
            )
            .map_err(AppError::from)?;

        let this = self.clone();
        let job_name = job.name.clone();
        let job_id = job.id.clone();
        let script = job.script.clone();
        let dir = self.dir_of(&job.name);
        let log_for_task = log_path.clone();
        let run_id_task = run_id.clone();
        // 通知要用的东西先搬进任务：spawn 之后 job / actor 都在外层作用域。
        let job_for_notify = job.clone();
        let actor_owned = actor.to_string();
        let actor_kind_owned = actor_kind.to_string();
        let notify = self.notify.clone();

        tokio::spawn(async move {
            let started = Instant::now();
            let exit = run_script(&script, &dir, &log_for_task).await;
            let duration = started.elapsed().as_millis() as i64;
            let (status, code) = match &exit {
                Ok(code) => (
                    if *code == 0 { STATUS_SUCCESS } else { STATUS_FAILED },
                    *code,
                ),
                Err(_) => (STATUS_FAILED, -1),
            };
            let output = read_tail(&log_for_task).await;

            if let Err(e) = this
                .db
                .finish_deploy_run(&run_id_task, status, code, &output, duration)
            {
                eprintln!("[deploy] 回写执行记录失败：{e}");
            }

            // 成败都去看容器。失败时容器可能好好的（典型：脚本冒烟太早，容器
            // health: starting 就被 curl 了一下）—— 把实际状态写进通知，别让人
            // 对着"部署失败"三个字去回滚一个健康的服务。注意成败判定不变。
            let container = bind_container(&job_name);
            let bound = container
                .as_ref()
                .map(|(name, cid)| (name.as_str(), cid.as_str()));
            if let Err(e) = this
                .db
                .update_deploy_job_after_run(&job_id, status, code, duration, bound)
            {
                eprintln!("[deploy] 回写任务状态失败：{e}");
            }
            this.busy.lock().await.remove(&job_name);

            // 部署结果必须主动推出去。之前这里什么都没有，用户只能自己回面板刷 ——
            // Agent 部署完不说话，人对线上到底成没成功是两眼一抹黑的。
            if let Some(notify) = notify {
                let (title, text) = build_deploy_notice(
                    &job_for_notify,
                    status,
                    code,
                    duration,
                    &actor_owned,
                    &actor_kind_owned,
                    &dir,
                    container.as_ref(),
                );
                let (sent, ok) = notify.broadcast("deploy", &title, &text).await;
                if sent > 0 {
                    eprintln!("[deploy] 已推送部署通知：{sent} 个渠道，成功 {ok}");
                }
            }
        });

        Ok(to_run(row))
    }

    /// 增量读某次执行的日志。`offset` 是上一次返回的位置，重复调用就是实时进度。
    pub async fn run_log(&self, run_id: &str, offset: u64) -> Result<RunLog, AppError> {
        let row = self
            .db
            .get_deploy_run(run_id)
            .map_err(AppError::from)?
            .ok_or_else(|| AppError::not_found("找不到这次部署"))?;
        let finished = row.status != STATUS_RUNNING;

        let path = PathBuf::from(&row.log_path);
        let mut output = String::new();
        let mut next = offset;
        if let Ok(mut file) = tokio::fs::File::open(&path).await {
            let size = file.metadata().await.map(|m| m.len()).unwrap_or(0);
            if offset < size {
                let start = offset;
                let take = (size - start).min(MAX_LOG_CHUNK);
                if file.seek(std::io::SeekFrom::Start(start)).await.is_ok() {
                    let mut buf = vec![0u8; take as usize];
                    if let Ok(n) = file.read(&mut buf).await {
                        output = String::from_utf8_lossy(&buf[..n]).to_string();
                        next = start + n as u64;
                    }
                }
            }
        }

        Ok(RunLog {
            status: row.status,
            output,
            offset: next,
            finished,
            exit_code: row.exit_code,
        })
    }
}

fn to_run(row: DeployRunRow) -> DeployRun {
    DeployRun {
        id: row.id,
        job_id: row.job_id,
        status: row.status,
        actor: row.actor,
        actor_kind: row.actor_kind,
        output: row.output,
        exit_code: row.exit_code,
        started_at: row.started_at,
        finished_at: row.finished_at,
        duration_ms: row.duration_ms,
    }
}

/// 后端要发布的宿主端口：从 8000-9999 里挑一个**真能绑上**的（和 `ops_port_list` 同一口径）。
fn pick_free_port() -> u16 {
    let used: HashSet<u16> = crate::infrastructure::system::listeners()
        .into_iter()
        .map(|l| l.port)
        .collect();
    crate::infrastructure::system::suggest_free(&used, 8000, 9999, 1)
        .first()
        .copied()
        .unwrap_or(8000)
}

/// 规范化的 compose。前端不发布宿主端口（网关按容器名反代），后端发布一个。
fn compose_file(name: &str, frontend: bool, port: u16) -> String {
    let ports = if frontend {
        String::new()
    } else {
        format!("    ports:\n      - \"{port}:{port}\"\n")
    };
    let log_mount = if frontend {
        "      - ./logs:/var/log/caddy\n"
    } else {
        "      - ./logs:/app/logs\n      - /etc/localtime:/etc/localtime:ro\n"
    };
    format!(
        "services:
  {name}:
    image: {name}
    build:
      context: .
      dockerfile: Dockerfile
    container_name: {name}
    hostname: {name}
    restart: always
    environment:
      - TZ=Asia/Shanghai
    volumes:
{log_mount}{ports}    logging:
      driver: json-file
      options: {{ max-size: \"50m\", max-file: \"10\", compress: \"true\" }}
    networks:
      - local
networks:
  local:
    name: local
    external: true
"
    )
}

fn dockerfile(name: &str, frontend: bool, port: u16) -> String {
    if frontend {
        // 前端是静态文件 + caddy:alpine，产物落在 ./dist。
        "# 静态前端：产物放 ./dist，Caddy 直接服务 /srv。\n\
         FROM caddy:alpine\n\
         COPY ./dist /srv\n"
            .to_string()
    } else {
        // 二进制名 = 应用名（这台机器上的既有习惯：zenceglow-server 就是这么 COPY 的）。
        format!(
            "# 后端：把构建好的二进制放到本目录，文件名与本应用同名。\n\
             FROM alpine:3.20\n\
             WORKDIR /app\n\
             RUN addgroup -g 1001 -S appgroup && adduser -u 1001 -S appuser -G appgroup \\\n    && mkdir -p /app/data /app/logs && chown -R appuser:appgroup /app\n\
             COPY {name} .\n\
             USER appuser\n\
             EXPOSE {port}\n\
             ENV PORT={port}\n\
             CMD [\"./{name}\"]\n"
        )
    }
}

/// 部署脚本骨架。面板第 2 步、agent 的 `put_script` 都从这一份起步。
fn deploy_script(name: &str, frontend: bool, port: u16) -> String {
    let head = format!(
        "# {name} 的部署脚本（zops 生成的骨架，按需改）。\n\
         # 工作目录就是 /opt/docker-apps/{name}/：产物、compose、Dockerfile 都在这儿。\n"
    );
    let unpack = if frontend {
        "# 有发布包就解开；前端产物应该落在 ./dist/\nif [ -f package.tgz ]; then tar zxvf package.tgz -C ./; fi\n"
    } else {
        "# 有发布包就解开；二进制名要和应用名一致（和 Dockerfile 的 COPY 对齐）\nif [ -f package.tgz ]; then tar zxvf package.tgz -C ./; fi\n"
    };
    let smoke = if frontend {
        "# 冒烟走网关域名。容器刚起还没就绪，必须轮询等待，别单发一次就下结论\n\
         ok=\"\"\n\
         for i in $(seq 1 30); do\n\
         \x20 if curl -fsS -m 3 https://<域名>/ >/dev/null 2>&1; then ok=1; break; fi\n\
         \x20 sleep 2\n\
         done\n\
         [ -n \"$ok\" ] || { echo \"冒烟失败：网关 60 秒内没探通\"; exit 1; }\n\
         echo \"冒烟通过\"\n"
        .to_string()
    } else {
        format!(
            "# 冒烟：有 /health 就探它。容器刚起时是 health: starting，服务往往还没监听，\n\
             # 单发一次 curl 会 Connection reset，把成功的部署误判成失败 —— 必须轮询等待。\n\
             ok=\"\"\n\
             for i in $(seq 1 30); do\n\
             \x20 if curl -fsS -m 3 http://127.0.0.1:{port}/health >/dev/null 2>&1; then ok=1; break; fi\n\
             \x20 sleep 2\n\
             done\n\
             [ -n \"$ok\" ] || {{ echo \"冒烟失败：{port} 60 秒内没探通\"; exit 1; }}\n\
             echo \"冒烟通过\"\n"
        )
    };
    format!(
        // 只 `compose up -d --build`：把目录里**已经传上来的产物**打进镜像层。
        // 这里刻意不写 `docker build`，更不许出现任何 `cargo build` / `go build` /
        // `npm run build` —— 编译必须在本地或 CI 做，生产机上编一次 Rust 能把负载
        // 顶到告警线（见 references/deploy.md 铁律 2）。
        "{head}{unpack}docker compose up -d --build\n{smoke}"
    )
}

/// 服务名/目录名。字符集卡死是安全边界：允许 `/` 或 `..` 就等于允许写到别处去。
/// 拼一条部署通知。四条信息是硬要求：**服务 / 环境 / 语言 / 操作者** ——
/// 收到消息的人不开面板也要知道"谁、在哪、把什么、弄成了没"。
fn build_deploy_notice(
    job: &DeployJob,
    status: &str,
    code: i64,
    duration_ms: i64,
    actor: &str,
    actor_kind: &str,
    dir: &Path,
    container: Option<&(String, String)>,
) -> (String, String) {
    let ok = status == STATUS_SUCCESS;
    // actor 是**服务端记的**令牌名/用户名，不是 agent 自报的称呼。但令牌名是人起的，
    // 起错了就会误导（令牌叫 Cursor，实际是别的客户端在用），所以把来源 IP 一起给出来：
    // 名字可以起错，IP 能复核。
    let who = match actor_kind {
        "agent" => format!("Agent · 令牌「{actor}」"),
        "user" => format!("人（{actor}）"),
        other => format!("{other}（{actor}）"),
    };
    let ip_line = if job.actor_ip.is_empty() {
        "来源 IP：—（老记录没存）".to_string()
    } else {
        format!("来源 IP：{}", job.actor_ip)
    };
    let title = format!(
        "{} 部署{} · {}",
        if ok { "✅" } else { "❌" },
        if ok { "成功" } else { "失败" },
        job.name
    );
    // 失败但容器还在跑：八成是脚本里的冒烟探早了（容器刚起还没监听）。
    // 点破这一层，人就不会去回滚一个其实健康的服务。
    let container_line = match container {
        Some((name, _)) if ok => format!("容器：{name} 在运行"),
        Some((name, _)) => format!(
            "容器：{name} 在运行 —— 服务本体可能是好的，先看是不是脚本后半段（冒烟/验证）误报"
        ),
        None => "容器：没有同名/同镜像的容器在运行".to_string(),
    };
    let text = format!(
        "服务：{}\n环境：{}\n语言：{}\n操作者：{}\n{}\n耗时：{:.1}s\n退出码：{}\n{}\n目录：{}",
        job.name,
        env_label(),
        detect_stack(dir),
        who,
        ip_line,
        duration_ms as f64 / 1000.0,
        code,
        container_line,
        job.dir
    );
    (title, text)
}

/// 面板没有"多环境"的概念，一台机器就是一套线上。所以环境写成
/// `OPS_ENV（主机名）`：设了变量就按变量叫，没设就是生产。
/// 带上主机名是为了「两台机器别混」—— 这个项目吃过认错主机的亏。
fn env_label() -> String {
    let named = std::env::var("OPS_ENV")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    match named {
        Some(e) => format!("{e}（{}）", hostname()),
        None => format!("生产（{}）", hostname()),
    }
}

/// 判断这次部署的是什么语言。
///
/// 部署目录里通常只有 compose / Dockerfile / 脚本和**产物**，没有源码，所以按
/// 「源码工程 → 产物后缀 → 二进制特征 → Dockerfile 基础镜像」的顺序找证据，
/// 都不像就老实写「未识别」，别猜一个看起来合理的答案去骗人。
fn detect_stack(dir: &Path) -> String {
    if dir.join("Cargo.toml").exists() {
        return "Rust".into();
    }
    if dir.join("go.mod").exists() {
        return "Go".into();
    }
    if dir.join("package.json").exists() {
        return "Node.js / TypeScript".into();
    }
    if dir.join("requirements.txt").exists() || dir.join("pyproject.toml").exists() {
        return "Python".into();
    }

    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            match p.extension().and_then(|s| s.to_str()).unwrap_or("") {
                "jar" | "war" => return "Java".into(),
                "dmg" | "app" => return "macOS 桌面端".into(),
                _ => {}
            }
            if name == "dist" && p.is_dir() {
                return "前端（静态构建产物）".into();
            }
            if p.is_file() {
                if let Some(lang) = sniff_binary(&p) {
                    return lang.into();
                }
            }
        }
    }

    if let Ok(df) = std::fs::read_to_string(dir.join("Dockerfile")) {
        let low = df.to_lowercase();
        if low.contains("from caddy") {
            return "前端（静态，Caddy 托管）".into();
        }
        if low.contains("from node") {
            return "Node.js".into();
        }
        if low.contains("from python") {
            return "Python".into();
        }
        if low.contains("from openjdk") || low.contains("from eclipse-temurin") {
            return "Java".into();
        }
        if low.contains("from golang") {
            return "Go".into();
        }
        if low.contains("from rust") {
            return "Rust".into();
        }
    }

    "未识别".into()
}

/// 从可执行文件里认编译器留下的指纹。只读前 256KB —— 够覆盖段头，
/// 也不会为了看一眼部署目录而把几百 MB 的二进制整个读进来。
fn sniff_binary(path: &Path) -> Option<&'static str> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut buf = vec![0u8; 256 * 1024];
    let n = f.read(&mut buf).ok()?;
    let s = &buf[..n];
    let has = |needle: &[u8]| s.windows(needle.len()).any(|w| w == needle);
    if has(b"Go build ID") || has(b"Go buildinf:") || has(b"go1.") {
        return Some("Go");
    }
    if has(b"rustc") || has(b"/cargo/") || has(b"core/src/fmt") {
        return Some("Rust");
    }
    None
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 41
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
}

/// 读 `.env` 时只留键名：`DB_PASSWORD=***`。
///
/// 注释、空行、没有 `=` 的行原样保留 —— agent 看的是结构，不是秘密。
fn redact_values(text: &str) -> String {
    text.lines()
        .map(|line| {
            let trimmed = line.trim_start();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                return line.to_string();
            }
            match line.split_once('=') {
                Some((key, _)) => format!("{key}=***"),
                None => line.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 上传路径：必须是部署目录内的相对路径。
fn safe_rel_path(raw: &str) -> Result<String, AppError> {
    let raw = raw.trim().trim_start_matches("./");
    if raw.is_empty() {
        return Err(AppError::bad_request("文件名不能为空"));
    }
    let p = Path::new(raw);
    let bad = p.is_absolute()
        || p.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
        || raw.contains('\0');
    if bad {
        return Err(AppError::bad_request(
            "路径必须是部署目录内的相对路径（不许 .. 或绝对路径）",
        ));
    }
    Ok(raw.to_string())
}

/// 跑脚本：`sh -c`，工作目录是部署目录，stdout/stderr 都追加进日志文件。
///
/// 以面板进程的身份跑（systemd 里是 root）—— 和 SSH 上去敲是同一档权限。
/// 这是这台机器的既有前提：能进面板的人本来就能改服务器。
async fn run_script(script: &str, dir: &Path, log_path: &Path) -> Result<i64, AppError> {
    let mut child = Command::new("sh")
        .arg("-c")
        // 部署脚本的默认期待：中间一步失败就停下来，别接着往下跑。
        .arg(format!("set -e\n{script}"))
        .current_dir(dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| AppError::internal(format!("起不了部署脚本：{e}")))?;

    let out = child.stdout.take();
    let err = child.stderr.take();
    let log_a = log_path.to_path_buf();
    let log_b = log_path.to_path_buf();
    let t_out = tokio::spawn(async move { pump(out, log_a).await });
    let t_err = tokio::spawn(async move { pump(err, log_b).await });

    let status = match tokio::time::timeout(RUN_TIMEOUT, child.wait()).await {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => return Err(AppError::internal(format!("等待部署脚本失败：{e}"))),
        Err(_) => {
            let _ = child.kill().await;
            append_log(log_path, "\n[zops] 超过 30 分钟没跑完，已终止\n").await;
            return Ok(-1);
        }
    };
    let _ = t_out.await;
    let _ = t_err.await;
    Ok(status.code().unwrap_or(-1) as i64)
}

async fn pump(
    stream: Option<impl tokio::io::AsyncRead + Unpin>,
    log_path: PathBuf,
) -> std::io::Result<()> {
    let Some(stream) = stream else { return Ok(()) };
    let mut lines = BufReader::new(stream).lines();
    while let Some(line) = lines.next_line().await? {
        append_log(&log_path, &format!("{line}\n")).await;
    }
    Ok(())
}

async fn append_log(path: &Path, text: &str) {
    if let Ok(mut f) = tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .await
    {
        let _ = tokio::io::AsyncWriteExt::write_all(&mut f, text.as_bytes()).await;
    }
}

async fn read_tail(path: &Path) -> String {
    let Ok(mut file) = tokio::fs::File::open(path).await else {
        return String::new();
    };
    let size = file.metadata().await.map(|m| m.len()).unwrap_or(0);
    let start = size.saturating_sub(OUTPUT_TAIL as u64);
    if start > 0 && file.seek(std::io::SeekFrom::Start(start)).await.is_err() {
        return String::new();
    }
    let mut buf = Vec::new();
    if file.read_to_end(&mut buf).await.is_err() {
        return String::new();
    }
    String::from_utf8_lossy(&buf).to_string()
}

/// 部署完了把容器对上：名字或镜像名等于服务名的那一个。
///
/// 这只是把记录和容器绑起来 —— 对不上不算失败（静态站可能另有容器在服务，
/// 或者这轮只是重新构建）。
fn bind_container(name: &str) -> Option<(String, String)> {
    let out = std::process::Command::new("docker")
        .args(["ps", "--format", "{{.ID}}\t{{.Names}}\t{{.Image}}"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let mut parts = line.split('\t');
        let id = parts.next().unwrap_or_default();
        let cname = parts.next().unwrap_or_default();
        let image = parts.next().unwrap_or_default();
        if cname == name || image == name {
            return Some((cname.to_string(), id.to_string()));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 服务名挡得住路径穿越() {
        for bad in ["../etc", "UPPER", "a b", "", "оплата", "-x"] {
            assert!(!valid_name(bad), "{bad} 不该通过");
        }
        for good in ["zenceglow-web", "shop_2", "a"] {
            assert!(valid_name(good), "{good} 应该通过");
        }
    }

    #[test]
    fn 上传路径必须是目录内的相对路径() {
        assert_eq!(safe_rel_path("package.tgz").unwrap(), "package.tgz");
        assert_eq!(safe_rel_path("./conf/app.yaml").unwrap(), "conf/app.yaml");
        for bad in ["/etc/passwd", "../x", "a/../../b"] {
            assert!(safe_rel_path(bad).is_err(), "{bad} 不该通过");
        }
    }

    /// 读 `.env` 只回键名：agent 要核对的是配置项叫什么，不是凭据是什么。
    #[test]
    fn 读_env_时值要打码() {
        let text = "# 数据库\nDB_HOST=127.0.0.1\nDB_PASSWORD=s3cret\n\nNO_EQUALS\n";
        let out = redact_values(text);
        assert!(out.contains("DB_HOST=***"));
        assert!(out.contains("DB_PASSWORD=***"));
        assert!(!out.contains("s3cret"), "值不能出现：{out}");
        assert!(out.contains("# 数据库"), "注释要留着");
        assert!(out.contains("NO_EQUALS"), "不是键值对的行原样保留");
    }

    /// oneshot/probe 默认只跑 shell：不写 compose 骨架、不占端口，带 TTL。
    #[test]
    fn 探针任务不写骨架且强制前缀() {
        let db = Arc::new(Database::open(Path::new(":memory:")).unwrap());
        let root = std::env::temp_dir().join(format!("zops-probe-{}", std::process::id()));
        let svc = DeployJobService::new(db, root.clone(), None);

        // 名字不带前缀 → 拒绝。
        assert!(
            svc.create("bad-name", "", "agent", "t", "agent", "127.0.0.1", "probe", None, None)
                .is_err(),
            "probe 任务名必须 probe- 前缀"
        );

        // 合规的 probe：不写 compose/Dockerfile，带默认 TTL。
        let job = svc
            .create("probe-netcheck", "", "agent", "t", "agent", "127.0.0.1", "probe", None, None)
            .unwrap();
        assert_eq!(job.kind, "probe");
        assert_eq!(job.ttl_h, Some(1), "probe 默认 TTL 1h");
        assert!(job.files.is_empty(), "探针不该落骨架产物");
        let dir = svc.dir_of("probe-netcheck");
        assert!(!dir.join("docker-compose.yml").exists(), "探针不写 compose");
        assert!(!dir.join("Dockerfile").exists(), "探针不写 Dockerfile");

        // oneshot：tmp- 前缀，默认 24h。
        let job2 = svc
            .create("tmp-verify-promo", "", "agent", "t", "agent", "127.0.0.1", "oneshot", None, None)
            .unwrap();
        assert_eq!(job2.ttl_h, Some(24), "oneshot 默认 TTL 24h");

        let _ = std::fs::remove_dir_all(&root);
    }

    /// 创建即落规范：不管发起者是人还是 agent，建出来的目录都是同一套骨架。
    #[test]
    fn 创建时写出规范骨架() {
        let db = Arc::new(Database::open(Path::new(":memory:")).unwrap());
        let root = std::env::temp_dir().join(format!("zops-spec-{}", std::process::id()));
        let svc = DeployJobService::new(db, root.clone(), None);

        let job = svc
            .create("zops-spec-app", "", "manual", "tester", "user", "127.0.0.1", "backend", Some(8123), None)
            .unwrap();
        let dir = svc.dir_of("zops-spec-app");
        for f in ["docker-compose.yml", "Dockerfile", "deploy.sh"] {
            assert!(dir.join(f).is_file(), "应该写出 {f}");
        }
        let compose = std::fs::read_to_string(dir.join("docker-compose.yml")).unwrap();
        assert!(compose.contains("name: local"), "要接既有网络 local");
        assert!(compose.contains("restart: always"), "要自启");
        assert!(compose.contains("TZ=Asia/Shanghai"), "要设时区");
        assert!(compose.contains("max-size"), "要日志轮转");
        assert!(compose.contains("\"8123:8123\""), "后端发布宿主端口");
        assert!(job.script.contains("docker compose up -d --build"), "脚本落库");
        // 骨架里不能带构建命令：服务器只收产物（deploy.md 铁律 2）。
        assert!(
            !job.script.contains("docker build"),
            "脚本不该自带 docker build：\n{}",
            job.script
        );
        assert!(
            !job.script.contains("cargo build") && !job.script.contains("npm run build"),
            "脚本不该自带编译命令：\n{}",
            job.script
        );
        // 私有源码不上服务器（开源轻量项目才允许 clone），骨架里不能带 clone。
        assert!(
            !job.script.contains("git clone"),
            "脚本不该自带 git clone：\n{}",
            job.script
        );

        // 前端不发布宿主端口，产物落 ./dist
        let fe = svc
            .create("zops-spec-fe", "", "manual", "tester", "user", "127.0.0.1", "frontend", None, None)
            .unwrap();
        let fe_compose =
            std::fs::read_to_string(svc.dir_of("zops-spec-fe").join("docker-compose.yml")).unwrap();
        assert!(!fe_compose.contains("ports:"), "前端不该发布宿主端口");
        assert!(fe.script.contains("./dist"));
        assert!(fe.files.iter().any(|f| f.path == "docker-compose.yml"));

        let _ = std::fs::remove_dir_all(&root);
    }

    /// 部署记录要能落库、能按 job 查回来 —— 这是"谁什么时候部署了什么"的底账。
    #[tokio::test]
    async fn 建任务传产物写脚本跑一次都留痕() {
        let db = Arc::new(Database::open(Path::new(":memory:")).unwrap());
        let root = std::env::temp_dir().join(format!("zops-deploy-{}", std::process::id()));
        let svc = DeployJobService::new(db, root.clone(), None);

        let job = svc
            .create(
                "zops-test-app",
                "测试",
                "manual",
                "tester",
                "user",
                "127.0.0.1",
                "backend",
                None,
                None,
            )
            .unwrap();
        assert!(svc.dir_of("zops-test-app").is_dir(), "目录应该建出来");

        // 创建时就写好了 3 个骨架文件（compose / Dockerfile / deploy.sh）
        let job = svc.get(&job.id).unwrap();
        assert_eq!(job.files.len(), 3, "骨架文件");
        svc.upload(&job.id, "hello.txt", b"hi", "tester").unwrap();
        let job = svc.get(&job.id).unwrap();
        assert_eq!(job.files.len(), 4);
        assert!(job.files.iter().any(|f| f.path == "hello.txt"));

        svc.save_script(&job.id, "echo deploying\ncat hello.txt")
            .unwrap();
        let run = svc.run(&job.id, "tester", "user").await.unwrap();
        assert_eq!(run.status, "running");

        // 脚本是异步跑的，等它落地。
        let mut done = None;
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let r = svc.runs(&job.id, 10).unwrap();
            if r[0].status != "running" {
                done = Some(r[0].clone());
                break;
            }
        }
        let done = done.expect("部署应该跑完");
        assert_eq!(done.status, "success", "输出：{}", done.output);
        assert!(done.output.contains("deploying"));

        let log = svc.run_log(&run.id, 0).await.unwrap();
        assert!(log.finished);
        assert!(log.output.contains("hi"));

        svc.delete(&job.id).unwrap();
        assert!(svc.list().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 部署跑完必须主动推通知，且四条信息齐全：服务 / 环境 / 语言 / 操作者。
    ///
    /// 这条测试对应的是这次修的 bug：部署结束时代码里什么都不发，用户只能自己
    /// 回面板刷。用真的 SQLite + 真的 HTTP 接收器跑一遍，而不是只断言拼字符串 ——
    /// 通知这条链路断在任何一环，用户都收不到。
    #[tokio::test]
    async fn 部署结束后推送含四要素的通知() {
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;

        // 极简 HTTP 接收器：收一次请求，把 body 送回测试线程。
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                loop {
                    let n = stream.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&raw).to_string();
                    if let Some(idx) = text.find("\r\n\r\n") {
                        let len = text[..idx]
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                            })
                            .unwrap_or(0);
                        if raw.len() >= idx + 4 + len {
                            break;
                        }
                    }
                }
                let text = String::from_utf8_lossy(&raw).to_string();
                let body = text.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
                let _ = tx.send(body);
            }
        });

        let db = Arc::new(Database::open(Path::new(":memory:")).unwrap());
        let notify = Arc::new(NotifyService::new(db.clone()));
        notify
            .save(crate::service::notify::ChannelInput {
                id: None,
                name: "测试 webhook".into(),
                kind: "generic".into(),
                url: format!("http://127.0.0.1:{port}/hook"),
                secret: String::new(),
                events: vec!["deploy".into()],
                enabled: true,
            })
            .unwrap();

        let root = std::env::temp_dir().join(format!("zops-notify-{}", std::process::id()));
        let svc = DeployJobService::new(db.clone(), root.clone(), Some(notify));

        let job = svc
            .create(
                "zops-notify-app",
                "通知测试",
                "agent",
                "claude-code",
                "agent",
                "203.0.113.9",
                "backend",
                None,
                None,
            )
            .unwrap();
        // 放一个 go.mod，让语言探测有确定的答案（骨架 Dockerfile 是 FROM alpine，
        // 光看基础镜像看不出语言）。
        std::fs::write(svc.dir_of("zops-notify-app").join("go.mod"), "module demo\n").unwrap();
        svc.save_script(&job.id, "echo deployed").unwrap();
        svc.run(&job.id, "claude-code", "agent").await.unwrap();

        // recv 是阻塞的，别在 async 测试的 runtime 线程上等。
        let body = tokio::task::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(15)))
            .await
            .unwrap()
            .expect("部署结束后应该收到通知");

        assert!(body.contains("zops-notify-app"), "缺服务名：{body}");
        assert!(body.contains("环境："), "缺环境：{body}");
        assert!(body.contains("语言：Go"), "语言探测不对：{body}");
        assert!(
            body.contains("操作者：Agent · 令牌「claude-code」"),
            "缺操作者：{body}"
        );
        // 名字可以起错，IP 才是能复核的那条信息。
        assert!(
            body.contains("来源 IP：203.0.113.9"),
            "缺来源 IP：{body}"
        );
        assert!(body.contains("✅"), "缺成功标记：{body}");

        let _ = std::fs::remove_dir_all(&root);
    }
}
