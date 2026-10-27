import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Download, Puzzle, Server } from 'lucide-react';
import { get } from '../lib/api';
import { Button } from './ui/button';
import { toast } from './ui/sonner';
import { InstallProgress } from './install-progress';
import { startInstall, type InstallKind } from '../lib/install';

type Status = { available: boolean; version: string; compose_available?: boolean };

/**
 * 「Docker 还差东西」的引导卡片。
 *
 * 两种缺法，分开说 —— 混成一句"请安装 Docker"会让人以为引擎也坏了：
 *
 * - **没有 Docker**：装整套（引擎 + buildx + compose 插件）；
 * - **有 Docker 没 Compose**：发行版的 `docker.io` 只装引擎，容器列表看着一切
 *   正常，点部署/应用市场才报未知命令。这种机器只需要补插件。
 *
 * 挂在所有依赖 Docker 的页面顶部（首页 / Docker / 应用与服务 / 应用市场 / 部署）：
 * 都齐了则什么都不渲染。
 */
export function DockerMissingHint() {
  const { t } = useTranslation();
  const [missing, setMissing] = useState<'docker' | 'compose' | null>(null);
  const [jobId, setJobId] = useState<number | null>(null);
  const [starting, setStarting] = useState(false);

  useEffect(() => {
    let alive = true;
    get<Status>('/service/status')
      .then((res) => {
        if (!alive || !res.success || !res.data) return;
        const st = res.data;
        if (!st.available) setMissing('docker');
        else if (st.compose_available === false) setMissing('compose');
        else setMissing(null);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);

  if (!missing) return null;

  const needCompose = missing === 'compose';
  const install = async () => {
    setStarting(true);
    try {
      const kind: InstallKind = needCompose ? 'compose' : 'docker';
      const job = await startInstall(kind);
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
        {needCompose ? (
          <Puzzle className="mt-0.5 size-5 shrink-0 text-amber-600" />
        ) : (
          <Server className="mt-0.5 size-5 shrink-0 text-amber-600" />
        )}
        <div className="min-w-0 flex-1">
          <p className="text-sm font-medium">
            {needCompose ? t('docker.compose_missing_title') : t('docker.missing_title')}
          </p>
          <p className="mt-1 text-xs text-muted-foreground">
            {needCompose ? t('docker.compose_missing_desc') : t('docker.missing_desc')}
          </p>

          <div className="mt-3 flex flex-wrap items-center gap-2">
            <Button size="sm" onClick={() => void install()} disabled={starting || !!jobId}>
              <Download />
              {starting
                ? t('install.starting')
                : needCompose
                  ? t('docker.compose_missing_install')
                  : t('docker.missing_install')}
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
                {needCompose
                  ? 'sudo apt-get install -y docker-compose-plugin   # 或 docker-compose-v2'
                  : 'curl -fsSL https://get.docker.com -o get-docker.sh && sh get-docker.sh && systemctl enable --now docker'}
              </code>
              <p className="mt-1">
                {needCompose ? t('docker.compose_missing_note') : t('docker.missing_note')}
              </p>
            </details>
          )}
        </div>
      </div>
    </div>
  );
}
