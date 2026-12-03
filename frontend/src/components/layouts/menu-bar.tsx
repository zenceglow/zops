import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Link, useLocation } from 'react-router-dom';
import { BrandLogo } from '../brand-logo';
import { TaskIndicator } from '../task-indicator';
import { SIDEBAR_GROUPS } from '../../router/sider-menu';
import { isParent, pathMatches } from '../../lib/sidebar-config';
import useUserStore from '../../stores/user.store';
import { usePanelPrefs } from '../../stores/panel-prefs';

/**
 * 顶部细菜单栏（macOS 那种）。
 *
 * 只放"随时想瞄一眼"的东西：这是哪个面板、现在在哪一页、几点、谁登录着。
 * 刻意不承担导航 —— 导航在底部 Dock，那是"桌面"的语义；这一条是系统的状态栏。
 * 高度 28px，macOS 的菜单栏是 24px 上下，再厚就不像状态栏而像页头了。
 */

/** 分钟级的时间显示，30 秒对一次表就够，没必要每秒重渲染整条栏。 */
function useClock() {
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    const id = setInterval(() => setNow(new Date()), 30_000);
    return () => clearInterval(id);
  }, []);
  return now;
}

/** 当前路径对应的栏目名。配置直接复用导航那份，别两处各写一份中文。 */
function useSectionLabel() {
  const { pathname } = useLocation();
  const { t } = useTranslation();
  // 这几页不进 Dock，也就不在导航配置里，单独列一下。
  if (pathname === '/profile') return t('profile.title');
  if (pathname === '/about') return t('about.title');
  if (pathname === '/settings/system') return t('settings.system');
  if (pathname === '/settings/panel') return t('settings.panel');
  // 后台任务从顶栏图标进，不在 Dock 里，单独列一下。
  if (pathname.startsWith('/system/tasks')) return t('tasks.nav');
  for (const group of SIDEBAR_GROUPS) {
    for (const item of group.items) {
      if (isParent(item)) {
        const child = item.children.find((c) => pathMatches(pathname, c.path));
        if (child) return t(child.labelKey);
      } else if (pathMatches(pathname, item.path)) {
        return t(item.labelKey);
      }
    }
  }
  return '';
}

export function MenuBar() {
  const user = useUserStore((s) => s.user);
  const { t } = useTranslation();
  const now = useClock();
  const section = useSectionLabel();
  const title = usePanelPrefs((s) => s.title);
  const loadPrefs = usePanelPrefs((s) => s.load);
  const brand = title.trim() || 'ZOPS';

  useEffect(() => {
    void loadPrefs();
  }, [loadPrefs]);

  useEffect(() => {
    document.title = brand;
  }, [brand]);

  const pad = (n: number) => String(n).padStart(2, '0');
  const time = `${pad(now.getHours())}:${pad(now.getMinutes())}`;

  return (
    <div
      className={
        'fixed inset-x-0 top-0 z-30 flex h-7 items-center gap-2 border-b border-border/50 ' +
        'bg-background/70 px-3 text-[11px] backdrop-blur-xl'
      }
    >
      <Link
        to="/monitor"
        title={t('nav.monitor')}
        className="flex items-center gap-2 rounded-md px-1 py-0.5 transition-colors hover:bg-accent"
      >
        <BrandLogo className="text-[0.95rem]" />
      </Link>
      {section && (
        <>
          <span className="text-muted-foreground/40">|</span>
          <span className="truncate text-muted-foreground">{section}</span>
        </>
      )}

      <div className="ml-auto flex items-center gap-3 text-muted-foreground">
        <TaskIndicator />
        <span className="tabular-nums">{time}</span>
        {(user?.displayName || user?.username) && (
          <span className="max-w-32 truncate">{user.displayName || user.username}</span>
        )}
      </div>
    </div>
  );
}
