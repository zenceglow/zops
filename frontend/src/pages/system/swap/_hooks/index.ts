import { useCallback, useEffect, useState } from 'react';
import {
  clearSwap as apiClear,
  fetchSwap,
  setSwap as apiSet,
  type SwapStatus,
} from '../_api';

/**
 * 「设置虚拟内存」这件事的三种状态：读、改、改完。
 *
 * 建 swap 文件要写几百 MB 到几 GB 的盘，几秒钟起步，所以 busy 期间按钮全部禁用，
 * 不然点两下会同时跑两次 fallocate（第二下会把第一下的文件删掉再建，白干）。
 */
export function useSwap() {
  const [status, setStatus] = useState<SwapStatus | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<'set' | 'clear' | null>(null);

  const refresh = useCallback(async () => {
    try {
      const next = await fetchSwap();
      setStatus(next);
      setError(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  /** 返回后端那句话（成功文案和 fstab 之类的细节），失败时抛给页面弹 toast。 */
  const apply = useCallback(async (sizeMb: number) => {
    setBusy('set');
    try {
      const res = await apiSet(sizeMb);
      setStatus(res.status);
      setError(null);
      return res.message;
    } finally {
      setBusy(null);
    }
  }, []);

  const remove = useCallback(async () => {
    setBusy('clear');
    try {
      const res = await apiClear();
      setStatus(res.status);
      setError(null);
      return res.message;
    } finally {
      setBusy(null);
    }
  }, []);

  return { status, loading, error, busy, refresh, apply, remove };
}
