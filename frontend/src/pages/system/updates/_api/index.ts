import { get, post } from '../../../../lib/api';

export interface UpdatePackage {
  name: string;
  current: string;
  candidate: string;
  security: boolean;
  /** security=漏洞 / bugfix=缺陷修复 / enhancement=功能改进 / updates=常规更新 / backports=向后移植。 */
  kind?: string;
  /** 严重程度：critical / important / moderate / low。 */
  severity?: string;
  /** 一句话说明。 */
  summary?: string;
  /** 下载大小（字节），0 = 未知。 */
  download_size?: number;
  /** 安装占用（字节），0 = 未知。 */
  installed_size?: number;
  /** 上游发布日期 YYYY-MM-DD。 */
  released?: string;
}

export interface UpdateReport {
  distro: string;
  manager: string;
  supported: boolean;
  checked_at: string;
  total: number;
  security: number;
  packages: UpdatePackage[];
  message: string;
}

/** 读服务端缓存的检查结果（后台每 6 小时刷一次）。 */
export async function fetchUpdates() {
  const res = await get<UpdateReport>('/system/updates');
  if (!res.success || !res.data) throw new Error(res.message || 'Failed');
  return res.data;
}

/** 立刻重新检查一次。 */
export async function checkUpdates() {
  const res = await post<UpdateReport>('/system/updates/check');
  if (!res.success || !res.data) throw new Error(res.message || 'Failed');
  return res.data;
}

/** 装补丁。返回命令的原始输出，成功失败都给人看。 */
export async function applyUpdates(packages: string[]) {
  const res = await post<{ output: string }>('/system/updates/apply', { packages });
  if (!res.success || !res.data) throw new Error(res.message || 'Failed');
  return res.data.output;
}
