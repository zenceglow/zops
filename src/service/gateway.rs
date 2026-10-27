use std::sync::Arc;

use serde::Serialize;

use crate::infrastructure::caddy::{
    logs::GatewayLog, process::GatewayStatusSnapshot, CaddyProcess,
};
use crate::shared::AppError;

#[derive(Serialize)]
pub struct GatewayStatus {
    pub installed: bool,
    pub running: bool,
    /// `docker` | `binary` | `none` — how the panel is driving Caddy.
    pub runtime: String,
    pub container: Option<String>,
    pub version: String,
    pub pid: Option<i32>,
    pub bin_path: String,
    /// Unix 毫秒；配置文件不存在时为 null。
    pub config_modified: Option<u64>,
    pub caddyfile_path: String,
}

impl From<GatewayStatusSnapshot> for GatewayStatus {
    fn from(s: GatewayStatusSnapshot) -> Self {
        Self {
            installed: s.installed,
            running: s.running,
            runtime: s.runtime,
            container: s.container,
            version: s.version,
            pid: s.pid,
            bin_path: s.bin_path,
            config_modified: s.config_modified,
            caddyfile_path: s.caddyfile_path,
        }
    }
}

pub struct GatewayService {
    caddy: Arc<CaddyProcess>,
}

impl GatewayService {
    pub fn new(caddy: Arc<CaddyProcess>) -> Self {
        Self { caddy }
    }

    pub fn status(&self) -> GatewayStatus {
        self.caddy.status().into()
    }

    pub fn logs(&self, tail: usize) -> GatewayLog {
        self.caddy.logs(tail)
    }

    /// 装网关。`sink` 收安装过程的每一行输出 —— 安装跑在后台任务里，界面靠它
    /// 显示进度，而不是一个转圈的按钮。
    pub fn install(&self, sink: &crate::infrastructure::exec::Sink) -> Result<String, AppError> {
        self.caddy.install(sink)
    }

    pub fn start(&self) -> Result<(), AppError> {
        self.caddy.start()
    }

    pub fn stop(&self) -> Result<(), AppError> {
        self.caddy.stop()
    }

    pub fn reload(&self) -> Result<(), AppError> {
        self.caddy.reload()
    }
}
