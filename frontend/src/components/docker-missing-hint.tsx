import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Server } from 'lucide-react';
import { get } from '../lib/api';

/**
 * 「这台机器还没有 Docker」的引导卡片。
 *
 * 挂在所有依赖 Docker 的页面顶部（首页 / Docker / 应用与服务 / 应用市场）：
 * Docker 在则什么都不渲染 —— 它只在缺 Docker 的机器上说话。自己拉一次
 * /service/status，调用方不用传任何东西。
 */
export function DockerMissingHint() {
  const { t } = useTranslation();
  const [missing, setMissing] = useState(false);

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

  return (
    <div className="rounded-2xl bg-card px-4 py-4 ring-1 ring-amber-500/40">
      <div className="flex items-start gap-3">
        <Server className="mt-0.5 size-5 shrink-0 text-amber-600" />
        <div className="min-w-0">
          <p className="text-sm font-medium">{t('docker.missing_title')}</p>
          <p className="mt-1 text-xs text-muted-foreground">{t('docker.missing_desc')}</p>
          <code className="mt-2 block break-all rounded-lg bg-muted/50 px-2.5 py-1.5 font-mono text-[11px]">
            curl -fsSL https://get.docker.com -o get-docker.sh && sh get-docker.sh && systemctl
            enable --now docker
          </code>
          <p className="mt-1.5 text-[11px] text-muted-foreground/70">
            {t('docker.missing_note')}
          </p>
        </div>
      </div>
    </div>
  );
}
