import { useCallback, useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { CheckCircle2, ChevronRight, Loader2, XCircle } from 'lucide-react';
import { PageHeader } from '../updates/_components/page-header';
import { getInstallJob, listInstallJobs, type InstallJob } from '../../../lib/install';
import { cn } from '../../../lib/utils';

/**
 * 后台任务。
 *
 * 装 Docker、装 Caddy 这类动作在后台线程里跑，页面上的按钮只是"发起"。这个页是
 * 它们的**管理入口**：谁在跑、跑完没有、失败为什么，以及完整日志 —— 关掉浏览器
 * 再回来也还在这儿（任务本身只在内存里，面板重启就没了，这是有意的：安装是分钟级
 * 的事，重启后重来一次比看一份断掉的日志清楚）。
 */
export default function TasksPage() {
  const { t } = useTranslation();
  const [jobs, setJobs] = useState<InstallJob[]>([]);
  const [openId, setOpenId] = useState<number | null>(null);
  const [detail, setDetail] = useState<InstallJob | null>(null);

  const load = useCallback(async () => {
    setJobs(await listInstallJobs(30));
  }, []);

  // 有任务在跑就每 2 秒刷一次列表；都跑完了就别再空转。
  useEffect(() => {
    void load();
    const timer = setInterval(() => {
      setJobs((cur) => {
        if (cur.some((j) => j.status === 'running')) void load();
        return cur;
      });
    }, 2000);
    return () => clearInterval(timer);
  }, [load]);

  // 展开的任务：跑着的时候也要跟着刷新，才能看到日志在长。
  useEffect(() => {
    if (openId == null) {
      setDetail(null);
      return;
    }
    let alive = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const tick = async () => {
      const j = await getInstallJob(openId).catch(() => null);
      if (!alive) return;
      setDetail(j);
      if (j?.status === 'running') timer = setTimeout(tick, 1500);
    };
    void tick();
    return () => {
      alive = false;
      if (timer) clearTimeout(timer);
    };
  }, [openId]);

  const statusIcon = (s: string) =>
    s === 'running' ? (
      <Loader2 className="size-4 animate-spin text-amber-600" />
    ) : s === 'success' ? (
      <CheckCircle2 className="size-4 text-emerald-600" />
    ) : (
      <XCircle className="size-4 text-destructive" />
    );

  const statusText = (s: string) =>
    s === 'running' ? t('install.running') : s === 'success' ? t('install.success') : t('install.failed');

  return (
    <div className="space-y-5">
      <PageHeader title={t('tasks.title')} subtitle={t('tasks.subtitle')} />

      {jobs.length === 0 ? (
        <div className="rounded-2xl border border-border/60 py-12 text-center text-sm text-muted-foreground">
          {t('tasks.empty')}
        </div>
      ) : (
        <div className="divide-y divide-border/60 rounded-2xl border border-border/60">
          {jobs.map((j) => (
            <div key={j.id}>
              <button
                type="button"
                onClick={() => setOpenId(openId === j.id ? null : j.id)}
                className="flex w-full items-center gap-3 px-4 py-3 text-left transition-colors hover:bg-muted/40"
              >
                <ChevronRight
                  className={cn(
                    'size-3.5 shrink-0 text-muted-foreground transition-transform',
                    openId === j.id && 'rotate-90',
                  )}
                />
                {statusIcon(j.status)}
                <div className="min-w-0 flex-1">
                  <p className="truncate text-sm font-medium">{j.title}</p>
                  <p className="mt-0.5 truncate text-xs text-muted-foreground">
                    {j.started_at} · {Math.round(j.elapsed_ms / 1000)}s
                    {j.result ? ` · ${j.result}` : ''}
                  </p>
                </div>
                <span
                  className={cn(
                    'shrink-0 text-xs',
                    j.status === 'running'
                      ? 'text-amber-600'
                      : j.status === 'success'
                        ? 'text-emerald-600'
                        : 'text-destructive',
                  )}
                >
                  {statusText(j.status)}
                </span>
              </button>

              {openId === j.id && (
                <pre className="max-h-96 overflow-auto whitespace-pre-wrap break-all border-t border-border/60 bg-muted/20 px-4 py-3 font-mono text-[11px] leading-5 text-muted-foreground">
                  {detail?.log_dropped
                    ? `… ${t('install.log_dropped', { n: detail.log_dropped })} …\n`
                    : ''}
                  {detail?.log || t('tasks.loading_log')}
                </pre>
              )}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
