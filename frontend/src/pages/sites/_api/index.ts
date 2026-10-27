import { del, get, post, put } from '../../../lib/api';
import type { GatewayConfig, GatewayLog, GatewayStatus } from './types';

export async function fetchGatewayStatus() {
  const res = await get<GatewayStatus>('/gateway/status');
  if (!res.success || !res.data) throw new Error(res.message || 'Failed');
  return res.data;
}

export async function fetchGatewayConfig() {
  const res = await get<GatewayConfig>('/gateway/file');
  if (!res.success || !res.data) throw new Error(res.message || 'Failed');
  return res.data;
}

export async function fetchGatewayLogs(tail = 300) {
  const res = await get<GatewayLog>('/gateway/logs', { tail });
  if (!res.success || !res.data) throw new Error(res.message || 'Failed');
  return res.data;
}

export async function serverAction(action: 'start' | 'stop' | 'reload') {
  const res = await post(`/gateway/${action}`);
  if (!res.success) throw new Error(res.message || 'Failed');
}

export async function installGateway() {
  const res = await post<import('../../../lib/install').InstallJob>('/gateway/install');
  if (!res.success || !res.data) throw new Error(res.message || 'Failed');
  return res.data;
}

export async function saveGatewayConfig(raw: string) {
  const res = await put('/gateway/file', { raw });
  if (!res.success) throw new Error(res.message || 'Failed');
}

/**
 * 加一个站点。
 *
 * 走后端而不是自己拼文本：查重、包标记（`# ZOPS:BEGIN/END`）、校验、落盘都在
 * 一个地方做，前端不用碰 Caddyfile 的文本边界。
 */
export async function addSite(addr: string, block: string) {
  const res = await post('/gateway/sites', { addr, block });
  if (!res.success) throw new Error(res.message || 'Failed');
}

/** 删一个站点。同样由后端按标记切那一段，不靠字符串匹配。 */
export async function deleteSite(addr: string) {
  const res = await del('/gateway/sites', { addr });
  if (!res.success) throw new Error(res.message || 'Failed');
}

export interface CaddyfileVersion {
  id: number;
  author: string;
  note: string;
  created_at: string;
  size: number;
}

export async function fetchCaddyfileVersions() {
  const res = await get<CaddyfileVersion[]>('/gateway/versions');
  if (!res.success || !res.data) throw new Error(res.message || 'Failed');
  return res.data;
}

export async function restoreCaddyfileVersion(id: number) {
  const res = await post(`/gateway/versions/${id}/restore`);
  if (!res.success) throw new Error(res.message || 'Failed');
}

export async function startContainer(id: string) {
  return post('/service/start', { id });
}

export async function stopContainer(id: string) {
  return post('/service/stop', { id });
}

export async function removeContainer(id: string) {
  return del('/service', { id });
}

export type { GatewayConfig, GatewayLog, GatewayStatus, Directive, SiteEntry } from './types';
