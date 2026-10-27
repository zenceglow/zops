import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Link } from 'react-router-dom';
import { ListChecks } from 'lucide-react';
import { listInstallJobs } from '../lib/install';

/**
 * 顶栏上的「后台任务」入口：一个图标 + 正在跑的数量。
 *
 * 安装类任务（装 Docker / 装 Caddy）关掉页面也在跑，得有个随时看得见的地方。
 * 放在顶部状态栏而不是侧边栏：它是个**状态**，不是一张页面 —— 一眼看到"有没有
 * 东西在跑"，点进去才是任务列表。没任务在跑时不显示数字，只留图标。
 */
export function TaskIndicator() {
  const { t } = useTranslation();
  const [running, setRunning] = useState(0);

  useEffect(() => {
    let alive = true;
    const load = async () => {
      const jobs = await listInstallJobs(10).catch(() => []);
      if (alive) setRunning(jobs.filter((j) => j.status === 'running').length);
    };
    void load();
    // 5 秒一次足够：安装是分钟级的事，这里只负责"有没有在跑"这一个比特。
    const id = setInterval(load, 5000);
    return () => {
      alive = false;
      clearInterval(id);
    };
  }, []);

  return (
    <Link
      to="/system/tasks"
      title={t('tasks.nav')}
      className="flex items-center gap-1 rounded-md px-1 py-0.5 transition-colors hover:bg-accent hover:text-foreground"
    >
      <ListChecks className={running > 0 ? 'size-3.5 text-amber-600' : 'size-3.5'} />
      {running > 0 && (
        <span className="tabular-nums text-amber-600" title={t('install.running')}>
          {running}
        </span>
      )}
    </Link>
  );
}
