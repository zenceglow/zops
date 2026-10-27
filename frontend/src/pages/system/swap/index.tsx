import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { AlertTriangle, MemoryStick, RefreshCw, Trash2 } from 'lucide-react';
import { toast } from 'sonner';
import { Badge } from '../../../components/ui/badge';
import { Button } from '../../../components/ui/button';
import { Card, CardContent } from '../../../components/ui/card';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '../../../components/ui/dialog';
import { Input } from '../../../components/ui/input';
import { Skeleton } from '../../../components/ui/skeleton';
import { cn } from '../../../lib/utils';
import { formatBytes } from '../../monitor/_hooks/use-monitor';
import { PageHeader } from './_components/page-header';
import { useSwap } from './_hooks';

const PRESETS = [1024, 2048, 4096];

function Big({ label, value, hint }: { label: string; value: string; hint?: string }) {
  return (
    <div>
      <div className="text-xs text-muted-foreground">{label}</div>
      <div className="mt-2 text-2xl font-semibold leading-none tabular-nums">{value}</div>
      {hint && <div className="mt-2 text-xs text-muted-foreground tabular-nums">{hint}</div>}
    </div>
  );
}

/**
 * 虚拟内存页。
 *
 * 以前这里只有一张占位图，所以「swap 在哪里设置」在界面上根本无从回答。现在
 * 三个数（总/已用/可用）说清现状，下面一处输入框直接改 —— 建好就写 fstab，
 * 重启后还在，不用再让人手敲 mkswap。
 *
 * 只碰 /swapfile。分区型 swap 要动分区表，不该由这个页面承担，检测到就只展示。
 */
export default function Page() {
  const { t } = useTranslation();
  const { status, loading, error, busy, refresh, apply, remove } = useSwap();
  const [sizeMb, setSizeMb] = useState('2048');
  const [confirming, setConfirming] = useState(false);
  // 用户手动改过输入框之后，就别再被「读回来的实际大小」覆盖。
  const touched = useRef(false);

  const fileEntry = status?.entries.find((e) => e.path === '/swapfile');
  const hasSwap = (status?.total ?? 0) > 0;
  const pct = hasSwap ? Math.min(100, ((status?.used ?? 0) / (status?.total || 1)) * 100) : 0;

  useEffect(() => {
    if (touched.current || !fileEntry) return;
    setSizeMb(String(Math.round(fileEntry.size / 1024 / 1024)));
  }, [fileEntry]);

  const onApply = async () => {
    const mb = Number(sizeMb);
    if (!Number.isFinite(mb) || mb < 128 || mb > 65536) {
      toast.error(t('system.swap_size_invalid'));
      return;
    }
    try {
      const message = await apply(Math.round(mb));
      toast.success(message);
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e));
    }
  };

  const onClear = async () => {
    try {
      const message = await remove();
      toast.success(message);
      setConfirming(false);
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e));
    }
  };

  return (
    <div className="space-y-6">
      <PageHeader
        title={`${t('system.title')} / ${t('system.swap')}`}
        subtitle={t('system.swap_desc')}
        actions={
          <Button variant="outline" size="sm" onClick={() => void refresh()} disabled={!!busy}>
            <RefreshCw className={cn(loading && 'animate-spin')} />
            {t('docker.refresh')}
          </Button>
        }
      />

      <Card>
        <CardContent className="p-6">
          <div className="flex items-center gap-2 text-xs text-muted-foreground">
            <MemoryStick className="size-4" />
            <span>{t('system.swap')}</span>
            <Badge variant={hasSwap ? 'secondary' : 'outline'} className="ml-auto">
              {hasSwap ? t('system.swap_on') : t('system.swap_off')}
            </Badge>
          </div>

          {loading && !status ? (
            <Skeleton className="mt-6 h-24 w-full rounded-xl" />
          ) : error ? (
            <p className="mt-6 text-sm text-destructive">{error}</p>
          ) : (
            <>
              <div className="mt-6 grid grid-cols-3 gap-6">
                <Big label={t('system.swap_total')} value={formatBytes(status?.total ?? 0)} />
                <Big label={t('system.swap_used')} value={formatBytes(status?.used ?? 0)} />
                <Big label={t('system.swap_free')} value={formatBytes(status?.free ?? 0)} />
              </div>

              <div className="mt-6 h-1.5 overflow-hidden rounded-full bg-muted">
                <div
                  className={cn(
                    'h-full rounded-full transition-all',
                    pct > 80 ? 'bg-amber-500' : 'bg-primary',
                  )}
                  style={{ width: `${pct}%` }}
                />
              </div>

              {status && status.entries.length > 0 ? (
                <div className="mt-6 border-t border-border/60">
                  {status.entries.map((e) => (
                    <div key={e.path} className="flex items-center gap-3 py-2.5 text-sm">
                      <span className="min-w-0 truncate font-mono">{e.path}</span>
                      <Badge variant="outline" className="shrink-0">
                        {e.kind === 'partition'
                          ? t('system.swap_kind_partition')
                          : t('system.swap_kind_file')}
                      </Badge>
                      <span className="ml-auto shrink-0 text-xs text-muted-foreground tabular-nums">
                        {formatBytes(e.used)} / {formatBytes(e.size)}
                      </span>
                    </div>
                  ))}
                </div>
              ) : (
                <p className="mt-6 text-xs text-muted-foreground">{t('system.swap_off_hint')}</p>
              )}
            </>
          )}
        </CardContent>
      </Card>

      <Card>
        <CardContent className="p-6">
          <h2 className="text-sm font-medium">{t('system.swap_set')}</h2>
          <p className="mt-1 text-xs text-muted-foreground">{t('system.swap_hint')}</p>

          {status?.has_partition ? (
            // 分区型 swap 只展示。动手改分区表的风险远大于"没有入口"的不便。
            <div className="mt-4 flex gap-2 rounded-xl border border-amber-500/40 bg-amber-500/10 px-3.5 py-3">
              <AlertTriangle className="mt-0.5 size-4 shrink-0 text-amber-600 dark:text-amber-400" />
              <p className="text-xs text-muted-foreground">{t('system.swap_partition_hint')}</p>
            </div>
          ) : (
            <>
              <div className="mt-4 flex flex-wrap items-center gap-2">
                <Input
                  value={sizeMb}
                  inputMode="numeric"
                  aria-label={t('system.swap_size')}
                  onChange={(e) => {
                    touched.current = true;
                    setSizeMb(e.target.value.replace(/[^\d]/g, ''));
                  }}
                  className="w-28 tabular-nums"
                />
                <span className="text-xs text-muted-foreground">MB</span>
                {PRESETS.map((mb) => (
                  <Button
                    key={mb}
                    size="xs"
                    variant="outline"
                    disabled={!!busy}
                    onClick={() => {
                      touched.current = true;
                      setSizeMb(String(mb));
                    }}
                  >
                    {mb / 1024} GB
                  </Button>
                ))}
                <Button className="w-full sm:ml-auto sm:w-auto" onClick={onApply} disabled={!!busy}>
                  {busy === 'set' ? t('system.swap_applying') : t('system.swap_apply')}
                </Button>
              </div>

              {hasSwap && (
                <div className="mt-4 flex items-center gap-3 border-t border-border/60 pt-4">
                  <span className="text-xs text-muted-foreground">{t('system.swap_disable_hint')}</span>
                  <Button
                    variant="destructive"
                    size="sm"
                    className="ml-auto"
                    disabled={!!busy}
                    onClick={() => setConfirming(true)}
                  >
                    <Trash2 />
                    {busy === 'clear' ? t('system.swap_disabling') : t('system.swap_disable')}
                  </Button>
                </div>
              )}
            </>
          )}
        </CardContent>
      </Card>

      <Dialog open={confirming} onOpenChange={setConfirming}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{t('system.swap_confirm_title')}</DialogTitle>
            <DialogDescription>{t('system.swap_confirm_desc')}</DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button variant="secondary" onClick={() => setConfirming(false)} disabled={!!busy}>
              {t('sites.cancel')}
            </Button>
            <Button variant="destructive" onClick={onClear} disabled={!!busy}>
              {busy === 'clear' ? t('system.swap_disabling') : t('system.swap_confirm_yes')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
