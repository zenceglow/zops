import { del, get, post } from '../../../lib/api';

export type ApiTokenInfo = {
  id: string;
  name: string;
  prefix: string;
  /** `read` = 只能看；`write` = 还能启停容器、重载网关。 */
  scope: string;
  permissions: string[];
  created_at: string;
  last_used_at?: string;
  /** 最后一次调用来自哪个 IP。 */
  last_used_ip?: string;
  /** IP 限制开着时，只有本机（ip_bound）和 `ip_whitelist` 能用这把令牌。 */
  ip_lock_enabled?: boolean;
  ip_bound?: string;
  ip_whitelist?: string[];
};

/** `token` 只在创建时返回一次。 */
export type ApiTokenCreated = ApiTokenInfo & { token: string };

export type SkillInfo = {
  name: string;
  filename: string;
  content: string;
};

export type AgentTool = { name: string; description: string; level: 'read' | 'write' };

export function listTokens() {
  return get<ApiTokenInfo[]>('/token/list');
}

export function createToken(body: { name: string; scope: string; ip_lock: boolean }) {
  return post<ApiTokenCreated>('/token/create', body);
}

/** 开/关 IP 限制。重新打开时服务端会绑定「开开关的人」当前的 IP。 */
export function setTokenIpLock(id: string, enabled: boolean) {
  return post<ApiTokenInfo>('/token/iplock', { id, enabled });
}

/** 面板这边看到的调用方 IP —— 创建连接的弹窗里要展示它。 */
export async function whoamiIp(): Promise<string> {
  const res = await get<{ ip: string }>('/token/whoami');
  if (!res.success || !res.data) throw new Error(res.message || 'Failed');
  return res.data.ip;
}

/** 一条待审的 IP 访问申请。 */
export type IpRequest = {
  id: number;
  token_id: string;
  token_name: string;
  ip: string;
  /** 这个 IP 来请求过几次。 */
  hits: number;
  first_seen: string;
  last_seen: string;
};

export function listIpRequests(limit = 50) {
  return get<IpRequest[]>('/token/iprequest/list', { limit });
}

export function allowIpRequest(id: number) {
  return post<void>('/token/iprequest/allow', { id });
}

export function denyIpRequest(id: number) {
  return post<void>('/token/iprequest/deny', { id });
}

/** 一键处理：把当前屏幕上的申请一次批完，返回真正处理掉的条数。 */
export function bulkDecideIpRequests(ids: number[], allow: boolean) {
  return post<number>('/token/iprequest/bulk', { ids, allow });
}

/** 撤销白名单里的一个 IP。 */
export function removeWhitelistIp(tokenId: string, ip: string) {
  return del<void>('/token/whitelist', { token_id: tokenId, ip });
}

export function revokeToken(id: string) {
  return del('/token', { id });
}

/** 工具目录。MCP 自己的 `tools/list` 要 agent 令牌，面板页面用不了。 */
export async function getAgentTools() {
  const res = await get<{ tools: AgentTool[] }>('/agent/tools');
  if (!res.success || !res.data) throw new Error(res.message || 'Failed');
  return res.data.tools;
}

/** agent 在这个面板上干过什么。数据来自审计日志（actor_kind = agent）。 */
export type AgentOp = {
  id: number;
  at: string;
  /** 令牌名 —— 哪个 agent 干的。 */
  actor: string;
  /** 调用方的出口 IP。 */
  ip: string;
  tool: string;
  level: 'read' | 'write';
  ok: boolean;
  summary: string;
  detail: string;
};

export async function getAgentOps(limit = 120): Promise<AgentOp[]> {
  const res = await get<AgentOp[]>('/agent/ops', { limit });
  if (!res.success || !res.data) throw new Error(res.message || 'Failed');
  return res.data;
}

/**
 * 技能原文。
 *
 * 注意这个接口**不套 `{success, data}` 那层壳**，直接把文档摊平返回。按壳取值会
 * 让 `success` 恒为 undefined，内容永远是空的。
 */
export async function getSkill(): Promise<SkillInfo> {
  const res = (await get<SkillInfo>('/skill')) as unknown as SkillInfo;
  return { name: res?.name ?? '', filename: res?.filename ?? '', content: res?.content ?? '' };
}
