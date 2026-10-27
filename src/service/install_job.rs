//! 后台安装任务：装 Docker、装 Caddy 这类「要跑几分钟、必须看得见」的活。
//!
//! 为什么要有这一层：安装命令是外部进程，跑几十秒到几分钟。以前它挂在请求上，
//! 用户看到的是一个转圈的按钮 —— 装到哪一步、卡在哪个源、报了什么错，全不知道；
//! 连接一断（面板重启、代理超时）连"装没装上"都说不清。现在改成：
//!
//!   请求只负责**开一个任务**就立刻返回 → 任务在后台线程里跑 → 输出逐行写进任务
//!   日志 → 界面按 1.5 秒拉一次进度和日志。
//!
//! 任务只在内存里：安装是分钟级的事，面板重启后重来一次比持久化更清楚。同一类
//! 任务同时只允许一个在跑，重复点击直接返回正在跑的那个，不会开两个 dnf。

use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde::Serialize;

use crate::infrastructure::exec::Sink;
use crate::shared::AppError;

/// 日志最多留多少行。安装失败时的错误在前面，但没人会翻几万行 yum 输出 ——
/// 留最后一段 + 一句「更早的已省略」比无限增长更有用。
const MAX_LOG_LINES: usize = 800;

#[derive(Debug, Clone, Serialize)]
pub struct InstallJobView {
    pub id: u64,
    /// `caddy` | `docker`
    pub kind: String,
    pub title: String,
    /// `running` | `success` | `failed`
    pub status: String,
    /// 本地时间 `YYYY-MM-DD HH:MM:SS`。
    pub started_at: String,
    pub ended_at: Option<String>,
    pub elapsed_ms: u64,
    /// 成功时的一句话，失败时的原因。运行中是空串。
    pub result: String,
    /// 任务日志。列表接口不返回（空串），详情才带。
    pub log: String,
    pub log_dropped: usize,
}

struct Job {
    id: u64,
    kind: String,
    title: String,
    status: &'static str,
    started: Instant,
    started_at: String,
    ended_at: Option<String>,
    result: String,
    log: Vec<String>,
    dropped: usize,
}

impl Job {
    fn view(&self, with_log: bool) -> InstallJobView {
        InstallJobView {
            id: self.id,
            kind: self.kind.clone(),
            title: self.title.clone(),
            status: self.status.to_string(),
            started_at: self.started_at.clone(),
            ended_at: self.ended_at.clone(),
            elapsed_ms: self.started.elapsed().as_millis() as u64,
            result: self.result.clone(),
            log: if with_log {
                self.log.join("\n")
            } else {
                String::new()
            },
            log_dropped: self.dropped,
        }
    }
}

pub struct InstallJobService {
    jobs: Mutex<Vec<Job>>,
    seq: Mutex<u64>,
}

impl Default for InstallJobService {
    fn default() -> Self {
        Self::new()
    }
}

impl InstallJobService {
    pub fn new() -> Self {
        Self {
            jobs: Mutex::new(Vec::new()),
            seq: Mutex::new(0),
        }
    }

    /// 开一个后台任务。同一 `kind` 已经在跑就直接返回它 —— 连点两下不该开两个 dnf。
    pub fn start<F>(
        self: &Arc<Self>,
        kind: &str,
        title: &str,
        runner: F,
    ) -> Result<InstallJobView, AppError>
    where
        F: FnOnce(&Sink) -> Result<String, String> + Send + 'static,
    {
        {
            let jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(j) = jobs
                .iter()
                .rev()
                .find(|j| j.kind == kind && j.status == "running")
            {
                return Ok(j.view(false));
            }
        }

        let id = {
            let mut seq = self.seq.lock().unwrap_or_else(|e| e.into_inner());
            *seq += 1;
            *seq
        };
        let job = Job {
            id,
            kind: kind.to_string(),
            title: title.to_string(),
            status: "running",
            started: Instant::now(),
            started_at: now(),
            ended_at: None,
            result: String::new(),
            log: Vec::new(),
            dropped: 0,
        };
        let view = job.view(false);
        self.jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(job);

        let svc = self.clone();
        let sink: Sink = {
            let svc = self.clone();
            Arc::new(move |line: &str| svc.append(id, line))
        };
        std::thread::spawn(move || {
            let result = runner(&sink);
            svc.finish(id, result);
        });

        Ok(view)
    }

    /// 最近的在前。`limit` 是上限，避免任务攒了半年一次全拉出来。
    pub fn list(&self, limit: usize) -> Vec<InstallJobView> {
        let jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.iter()
            .rev()
            .take(limit)
            .map(|j| j.view(false))
            .collect()
    }

    pub fn get(&self, id: u64) -> Option<InstallJobView> {
        self.jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|j| j.id == id)
            .map(|j| j.view(true))
    }

    /// 有没有一条同类型的任务正在跑（界面据此决定要不要继续轮询）。
    pub fn running(&self, kind: &str) -> bool {
        self.jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|j| j.kind == kind && j.status == "running")
    }

    fn append(&self, id: u64, line: &str) {
        // 一行里有换行的（apt 偶尔这样）拆开写，界面按行渲染才不会错位。
        let mut jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        let Some(job) = jobs.iter_mut().find(|j| j.id == id) else {
            return;
        };
        for part in line.split('\n') {
            let part = part.trim_end();
            if part.is_empty() {
                continue;
            }
            if job.log.len() >= MAX_LOG_LINES {
                job.log.remove(0);
                job.dropped += 1;
            }
            job.log.push(part.to_string());
        }
    }

    fn finish(&self, id: u64, result: Result<String, String>) {
        let mut jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        let Some(job) = jobs.iter_mut().find(|j| j.id == id) else {
            return;
        };
        job.ended_at = Some(now());
        match result {
            Ok(msg) => {
                job.status = "success";
                job.result = msg.clone();
                job.log.push(format!("✔ {msg}"));
            }
            Err(e) => {
                job.status = "failed";
                job.result = e.clone();
                job.log.push(format!("✘ {e}"));
            }
        }
    }
}

fn now() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 同一个_kind_不会同时跑两个() {
        let svc = Arc::new(InstallJobService::new());
        let first = svc
            .start("docker", "安装 Docker", |sink| {
                sink("第一步");
                std::thread::sleep(std::time::Duration::from_millis(300));
                Ok("装好了".into())
            })
            .unwrap();
        let second = svc.start("docker", "安装 Docker", |_| Ok("不该跑".into())).unwrap();
        assert_eq!(first.id, second.id, "重复点击应返回正在跑的任务");

        // 等到第一次结束
        for _ in 0..50 {
            if let Some(j) = svc.get(first.id) {
                if j.status != "running" {
                    assert_eq!(j.status, "success");
                    assert!(j.log.contains("第一步"));
                    assert!(j.log.contains("装好了"));
                    return;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("任务没有在预期时间内结束");
    }

    #[test]
    fn 失败会写进结果与日志() {
        let svc = Arc::new(InstallJobService::new());
        let job = svc
            .start("caddy", "安装 Caddy", |_| Err("源不可达".into()))
            .unwrap();
        for _ in 0..50 {
            let j = svc.get(job.id).unwrap();
            if j.status == "failed" {
                assert!(j.result.contains("源不可达"));
                assert!(j.log.contains("✘ 源不可达"));
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!("任务没有在预期时间内失败");
    }
}
