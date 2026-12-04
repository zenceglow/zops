//! 部署任务：一个目录 + 一段脚本 + 若干产物，每次执行留一条记录。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize)]
pub struct DeployJob {
    pub id: String,
    /// 同时是 `/opt/docker-apps/<name>/` 目录名和容器/镜像名。
    pub name: String,
    pub note: String,
    pub script: String,
    /// manual | agent
    pub source: String,
    /// draft | running | success | failed
    pub status: String,
    /// 谁建的：面板用户名，或 agent 令牌名。
    pub actor: String,
    /// user | agent
    pub actor_kind: String,
    /// 发起请求的来源 IP。服务端自己看到的，不采信客户端自报 ——
    /// `actor` 是令牌名（可能起错），IP 才是能复核的那条信息。
    pub actor_ip: String,
    /// backend | frontend | oneshot | probe（release contract）。
    pub kind: String,
    /// oneshot/probe 的存活时长（小时）。
    pub ttl_h: Option<i64>,
    /// 部署目录（绝对路径），界面上要显示给用户。
    pub dir: String,
    pub container_name: Option<String>,
    pub container_id: Option<String>,
    pub last_run_at: Option<String>,
    pub last_exit_code: Option<i64>,
    pub last_duration_ms: Option<i64>,
    pub created_at: String,
    pub updated_at: String,
    pub files: Vec<DeployFile>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeployFile {
    pub path: String,
    pub size: i64,
    pub uploaded_at: String,
    pub uploaded_by: String,
}

/// 部署目录里的一项（只读侦查用）。
///
/// agent 以前为了看一眼目录里有什么，会新建一个临时部署任务；有了这个结构，
/// 「看目录」就是一次只读调用，不落任何记录。
#[derive(Debug, Clone, Serialize)]
pub struct DeployFileEntry {
    /// 相对部署目录的路径。
    pub path: String,
    pub size: u64,
    pub is_dir: bool,
    /// 最后修改时间（Unix 秒）。读不到就不给。
    pub modified: Option<u64>,
}

/// 读一个部署目录里的文本文件。
#[derive(Debug, Clone, Serialize)]
pub struct DeployFileContent {
    pub path: String,
    pub size: u64,
    pub content: String,
    pub truncated: bool,
    pub binary: bool,
    /// `.env` 这类只回键名、值打码的文件置 true。
    pub redacted: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeployRun {
    pub id: String,
    pub job_id: String,
    pub status: String,
    pub actor: String,
    pub actor_kind: String,
    /// 末尾输出，够在列表里看一眼；全部内容走 `run_log`。
    pub output: String,
    pub exit_code: Option<i64>,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub duration_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RunLog {
    pub status: String,
    pub output: String,
    /// 下一次从哪儿接着读。
    pub offset: u64,
    pub finished: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct CreateDeployJob {
    pub name: String,
    #[serde(default)]
    pub note: String,
    /// 面板传 manual，agent 走 MCP 时传 agent。
    #[serde(default)]
    pub source: String,
    /// frontend | backend。决定骨架里"发不发布宿主端口"。
    #[serde(default)]
    pub kind: Option<String>,
    /// 后端要发布的宿主端口。留空就从 8000-9999 里挑一个空着的。
    #[serde(default)]
    pub port: Option<u16>,
    /// oneshot/probe 的存活时长（小时）。留空用 kind 默认值。
    #[serde(default)]
    pub ttl_h: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct SaveDeployScript {
    pub id: String,
    pub script: String,
}
