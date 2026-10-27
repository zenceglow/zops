import { get, post } from './api';

/** 后端 `InstallJobView` 的镜像。字段名保持 snake_case，省掉一层映射。 */
export type InstallJob = {
  id: number;
  /** `caddy` | `docker` | `compose` */
  kind: string;
  title: string;
  /** `running` | `success` | `failed` */
  status: 'running' | 'success' | 'failed';
  started_at: string;
  ended_at: string | null;
  elapsed_ms: number;
  result: string;
  /** 列表接口返回空串，详情才带日志。 */
  log: string;
  /** 超过上限被丢掉的行数（>0 时界面提示"更早的日志已省略"）。 */
  log_dropped: number;
};

/** `caddy` | `docker` | `compose`（引擎已在跑、只缺插件）。 */
export type InstallKind = 'caddy' | 'docker' | 'compose';

/** 开一个后台安装任务。同一类型已经在跑时，后端会直接返回那个任务。 */
export async function startInstall(kind: InstallKind): Promise<InstallJob> {
  const res = await post<InstallJob>('/system/install/start', { kind });
  if (!res.success || !res.data) throw new Error(res.message || '安装任务没能启动');
  return res.data;
}

export async function getInstallJob(id: number): Promise<InstallJob | null> {
  const res = await get<InstallJob>(`/system/install/jobs/${id}`);
  return res.success && res.data ? res.data : null;
}

export async function listInstallJobs(limit = 20): Promise<InstallJob[]> {
  const res = await get<InstallJob[]>('/system/install/jobs', { limit });
  return res.success && res.data ? res.data : [];
}
