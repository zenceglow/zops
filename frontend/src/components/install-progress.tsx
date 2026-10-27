import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Link } from 'react-router-dom';
import { CheckCircle2, Loader2, XCircle } from 'lucide-react';
import { getInstallJob, type InstallJob } from '../lib/install';
import { cn } from '../lib/utils';

/**
 * 安装任务的实时进度。
 *
 * 安装是分钟级的：装 Docker 要拉几十兆包，装 Caddy 要连软件源。以前按钮转圈，
 * 用户既不知道装到哪一步，也不知道是不是卡死了。这里按 1.5 秒拉一次任务，
 * 把最后几行日志直接铺在页面上 —— 看得见的东西才叫进度。
 *
 * 只在 `jobId` 存在时渲染；跑完调一次 `onDone`，让调用方刷新状态。
 */
export function InstallProgress({
  jobId,
  onDone,
  className,
}: {
  jobId: number | null;
  onDone?: (job: InstallJob) => void;
  className?: string;
}) {
  const { t } = useTranslation();
  const [job, setJob] = useState<InstallJob | null>(null);
  const doneRef = useRef<number | null>(null);

  useEffect(() => {
    if (!jobId) {
      setJob(null);
      return;
    }
    let alive = true;
    let timer: ReturnType<typeof setTimeout> | undefined;

    const tick = async () => {
      const j = await getInstallJob(jobId).catch(() => null);
      if (!alive) return;
      if (j) {
        setJob(j);
        if (j.status !== 'running') {
          if (doneRef.current !== j.id) {
            doneRef.current = j.id;
            onDone?.(j);
          }
          return;
        }
      }
      timer = setTimeout(tick, 1500);
    };
    void tick();
    return () => {
      alive = false;
      if (timer) clearTimeout(timer);
    };
    // onDone 不进依赖：调用方每次渲染都传新函数的话，会把轮询重置掉。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [jobId]);

  if (!jobId || !job) return null;

  const running = job.status === 'running';
  const lines = job.log.split('\n').filter(Boolean);
  const tail = lines.slice(-14);
  const dropped = job.log_dropped + Math.max(0, lines.length - tail.length);

  return (
    <div
      className={cn(
        'rounded-xl border border-border/60 bg-muted/20 px-3 py-2.5 text-left',
        className,
      )}
    >
      <div className="flex items-center gap-2 text-xs">
        {running ? (
          <Loader2 className="size-3.5 animate-spin text-amber-600" />
        ) : job.status === 'success' ? (
          <CheckCircle2 className="size-3.5 text-emerald-600" />
        ) : (
          <XCircle className="size-3.5 text-destructive" />
        )}
        <span className="font-medium">
          {running
            ? t('install.running')
            : job.status === 'success'
              ? t('install.success')
              : t('install.failed')}
        </span>
        <span className="text-muted-foreground">
          {job.title} · {Math.round(job.elapsed_ms / 1000)}s
        </span>
        <Link
          to="/system/tasks"
          className="ml-auto text-[11px] text-muted-foreground underline-offset-2 hover:text-foreground hover:underline"
        >
          {t('install.open_tasks')}
        </Link>
      </div>

      {(tail.length > 0 || job.result) && (
        <pre className="mt-2 max-h-40 overflow-auto whitespace-pre-wrap break-all rounded-lg bg-background/60 px-2 py-1.5 font-mono text-[11px] leading-5 text-muted-foreground">
          {dropped > 0 ? `… ${t('install.log_dropped', { n: dropped })} …\n` : ''}
          {tail.join('\n')}
          {!running && job.result ? `\n${job.result}` : ''}
        </pre>
      )}
    </div>
  );
}
