import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Download, Server } from 'lucide-react';
import { get } from '../lib/api';
import { Button } from './ui/button';
import { toast } from './ui/sonner';
import { InstallProgress } from './install-progress';
import { startInstall } from '../lib/install';

/**
 * 「这台机器还没有 Docker」的引导卡片。
 *
 * 挂在所有依赖 Docker 的页面顶部（首页 / Docker / 应用与服务 / 应用市场）：
 * Docker 在则什么都不渲染 —— 它只在缺 Docker 的机器上说话。
 *
 * 不只是给命令：面板自己就能装（后台任务 + 实时日志）。以前这里只有一行 curl，
 * 等于让用户去 SSH —— 那装这个面板干嘛。
 */
export function DockerMissingHint() {
  const { t } = useTranslation();
  const [missing, setMissing] = useState(false);
  const [jobId, setJobId] = useState<number | null>(null);
  const [starting, setStarting] = useState(false);

  useEffect(() => {
    let alive = true;
    get<{ available: boolean; version: string }>('/service/status')
      .then((res) => {
        if (alive && res.success && res.data && !res.data.available) setMissing(true);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);

  if (!missing) return null;

  const install = async () => {
    setStarting(true);
    try {
      const job = await startInstall('docker');
      setJobId(job.id);
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e));
    } finally {
      setStarting(false);
    }
  };

  return (
    <div className="rounded-2xl bg-card px-4 py-4 ring-1 ring-amber-500/40">
      <div className="flex items-start gap-3">
        <Server className="mt-0.5 size-5 shrink-0 text-amber-600" />
        <div className="min-w-0 flex-1">
          <p className="text-sm font-medium">{t('docker.missing_title')}</p>
          <p className="mt-1 text-xs text-muted-foreground">{t('docker.missing_desc')}</p>

          <div className="mt-3 flex flex-wrap items-center gap-2">
            <Button size="sm" onClick={() => void install()} disabled={starting || !!jobId}>
              <Download />
              {starting ? t('install.starting') : t('docker.missing_install')}
            </Button>
            <span className="text-[11px] text-muted-foreground/70">
              {t('docker.missing_install_hint')}
            </span>
          </div>

          <InstallProgress
            jobId={jobId}
            className="mt-3"
            onDone={(j) => {
              if (j.status === 'success') setTimeout(() => window.location.reload(), 1200);
            }}
          />

          {/* 自动安装失败、或者不想让面板动系统时的手动退路。 */}
          {!jobId && (
            <details className="mt-2 text-[11px] text-muted-foreground/70">
              <summary className="cursor-pointer select-none">{t('docker.missing_manual')}</summary>
              <code className="mt-1.5 block break-all rounded-lg bg-muted/50 px-2.5 py-1.5 font-mono text-[11px]">
                curl -fsSL https://get.docker.com -o get-docker.sh && sh get-docker.sh &&
                systemctl enable --now docker
              </code>
              <p className="mt-1">{t('docker.missing_note')}</p>
            </details>
          )}
        </div>
      </div>
    </div>
  );
}
