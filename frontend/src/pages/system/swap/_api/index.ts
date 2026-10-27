import { del, get, post } from '../../../../lib/api';

export interface SwapEntry {
  path: string;
  /** file | partition */
  kind: string;
  /** 字节。 */
  size: number;
  used: number;
}

export interface SwapStatus {
  /** 字节。0 = 这台机器没开 swap。 */
  total: number;
  used: number;
  free: number;
  entries: SwapEntry[];
  /** 面板能管的 /swapfile 当前在不在。 */
  file_exists: boolean;
  /** 有分区型 swap 时面板不接管，只展示。 */
  has_partition: boolean;
}

/** 后端 `{ message, status }`：一句话结果 + 最新状态，省一次刷新请求。 */
export interface SwapResult {
  message: string;
  status: SwapStatus;
}

export async function fetchSwap(): Promise<SwapStatus> {
  const res = await get<SwapStatus>('/system/swap');
  if (!res.success || !res.data) throw new Error(res.message || '读取虚拟内存失败');
  return res.data;
}

/** 建/调 /swapfile，单位 MB。会真的写盘。 */
export async function setSwap(sizeMb: number): Promise<SwapResult> {
  const res = await post<SwapResult>('/system/swap', { size_mb: sizeMb });
  if (!res.success || !res.data) throw new Error(res.message || '设置失败');
  return res.data;
}

/** 关掉并删除 /swapfile（分区 swap 不碰）。 */
export async function clearSwap(): Promise<SwapResult> {
  const res = await del<SwapResult>('/system/swap');
  if (!res.success || !res.data) throw new Error(res.message || '关闭失败');
  return res.data;
}
