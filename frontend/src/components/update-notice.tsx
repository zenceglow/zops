import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Check, Copy, Download, Loader2, RotateCw } from 'lucide-react';
import { Button } from './ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from './ui/dialog';
import { toast } from './ui/sonner';
import { copyText } from '../lib/clipboard';
import { get, post } from '../lib/api';
import { useRelease } from '../hooks/use-release';

/**
 * "有新版本"的弹窗。
 *
 * 只在**确实拉到清单、而且清单里的版本比当前新**的时候弹 —— 拿不到清单就什么都
 * 不做。更新提示最忌讳两种：把"没查到"说成"已是最新"，和每次刷新都弹一遍。
 * 前者是骗人，后者是噪音，所以"稍后"只压一天。
 *
 * 主按钮是**就地升级**而不是复制命令：让用户复制一行 curl 再自己贴到 SSH 里，
 * 多出来的这几步没有价值，还容易贴错。命令只在自动升级不适用（比如本地跑着的
 * 开发实例）或者升级失败时才露出来当退路。
 */
export function UpdateNotice() {
  const { t } = useTranslation();
  const { status, show, skip, snooze } = useRelease();
  const [copied, setCopied] = useState(false);
  const [busy, setBusy] = useState<'idle' | 'applying' | 'restarting'>('idle');
  const [done, setDone] = useState(false);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState('');

  if (!show || !status?.latest) return null;

  const latest = status.latest;
  // 服务端说它正在升级，就按"正在升级"显示 —— 比如用户刷新了页面，前端的状态
  // 没了，但后台的升级还在跑。
  const working = busy !== 'idle' || status.applying;
  // 提交那一下不该被误关（请求还在路上）；真开始下载之后随便关 —— 升级跑在服务端，
  // 关掉这个窗口不影响它，没必要把人扣在这儿等几分钟。
  const dismissible = busy !== 'applying' && !done;

  const copyCommand = async () => {
    if (await copyText(status.install_command)) {
      setCopied(true);
      setTimeout(() => setCopied(false), 2000);
    } else {
      toast.error(t('about.copy_failed'));
    }
  };

  type WaitResult = 'done' | 'pending' | 'error' | 'slow';

  /**
   * 等新版本起来。每一拍都先问"新版本活了吗"，再问服务端"升级到哪一步了"：
   *
   *  - 还在下载（applying）→ 续命，绝不在下载中途宣判失败 —— 慢线路上下十几兆
   *    超过十分钟很正常，以前就是在这里误报"升级失败"的；
   *  - 新版本已就位只差重启（pending_restart）→ 交给界面上的重启按钮，不报错；
   *  - 后台停了且记了 last_error → 这才是真失败，把原因亮出来。
   */
  const waitNew = async (): Promise<WaitResult> => {
    let deadline = Date.now() + 600_000;
    while (Date.now() < deadline) {
      await new Promise((r) => setTimeout(r, 1500));
      const p = await get<{ version: string }>('/system/panel').catch(() => null);
      if (p?.success && p.data?.version === latest) return 'done';
      const s = await get<typeof status>('/system/release').catch(() => null);
      if (s?.success && s.data) {
        if (s.data.current === latest) return 'done';
        if (s.data.applying) {
          deadline = Date.now() + 600_000;
          continue;
        }
        if (s.data.pending_restart) return 'pending';
        if (s.data.last_error) return 'error';
      }
    }
    return 'slow';
  };

  const finish = () => {
    setDone(true);
    setBusy('idle');
    setTimeout(() => window.location.reload(), 1200);
  };

  /** 升级：换完二进制服务会重启，所以先等它下去、再等它上来。 */
  const applyNow = async () => {
    setError('');
    setPending(false);
    setBusy('applying');
    // 区分两种"没成"：
    //  - 服务端明确说不行（业务错误）→ 照原样给用户看，让他去处理；
    //  - 请求本身没回来（网络被重置/代理掐断）→ **不代表升级失败**，服务端还在下，
    //    下完会自己换掉并重启。这时候该继续等，而不是弹一句假的"升级没成功"吓人。
    const res = await post<{ started: boolean }>('/system/release/apply').catch(
      () => null as unknown as { success: boolean; message?: string },
    );
    if (res && !res.success) {
      // 服务器拒绝也先核实一遍：如果后台其实正在跑（比如"已经在升级了"），
      // 那这不是失败，是重叠点击 —— 照样进入等待。
      const s = await get<typeof status>('/system/release').catch(() => null);
      if (!(s?.success && s.data && (s.data.applying || s.data.pending_restart))) {
        setBusy('idle');
        setError(res?.message || t('update.apply_failed'));
        return;
      }
    }

    setBusy('restarting');
    // 面板重启会有一两秒连不上，这段时间的失败是**预期**的，不当错误处理。
    const result = await waitNew();
    if (result === 'done') return finish();
    if (result === 'pending') {
      setPending(true);
      setBusy('idle');
      return;
    }
    if (result === 'error') {
      const s = await get<typeof status>('/system/release').catch(() => null);
      setBusy('idle');
      setError(s?.data?.last_error || t('update.apply_failed'));
      return;
    }
    // 等超时了：多半是二进制已经换了、服务却没起来。让用户知道该去哪儿看。
    setBusy('idle');
    setError(t('update.restart_slow'));
  };

  /** 只重启、不升级：新版本在磁盘上了，差的就这一下。 */
  const restartNow = async () => {
    setError('');
    setBusy('restarting');
    await post('/system/release/restart').catch(() => null);
    // 不管接口怎么答（甚至连不上），重启指令多半已经送到了 —— 接着等它上来。
    const result = await waitNew();
    if (result === 'done') return finish();
    if (result === 'pending') {
      setBusy('idle');
      setError(t('update.restart_slow'));
      return;
    }
    setBusy('idle');
    setError(t('update.restart_slow'));
  };

  const commandRow = (
    <div className="flex items-center gap-2 rounded-xl border border-border/60 bg-muted/30 px-3 py-2">
      <code
        className="min-w-0 flex-1 truncate font-mono text-xs"
        title={status.install_command}
      >
        {status.install_command}
      </code>
      <Button variant="secondary" size="sm" className="shrink-0" onClick={() => void copyCommand()}>
        {copied ? <Check /> : <Copy />}
        {copied ? t('update.copied') : t('update.copy')}
      </Button>
    </div>
  );

  return (
    <Dialog
      open
      onOpenChange={(o) => {
        if (!o && dismissible) snooze();
      }}
    >
      {/* `[&>*]:min-w-0` 不能省：DialogContent 是个 grid，grid 子项默认
          `min-width: auto`，于是"一行命令不许换行"的 min-content 会把整块内容
          顶到弹窗外面去 —— 命令越长溢出越多，看着像弹窗没生效。放开子项的最小
          宽度，里面的 truncate 才有机会真的截断。 */}
      <DialogContent className="sm:max-w-md [&>*]:min-w-0" showCloseButton={dismissible}>
        <DialogHeader>
          <DialogTitle>{t('update.title', { version: latest })}</DialogTitle>
          {!done && (
            <DialogDescription>{t('update.desc', { current: status.current })}</DialogDescription>
          )}
        </DialogHeader>

        {done ? (
          <p className="flex items-center gap-2 text-sm">
            <Check className="size-4 text-emerald-500" />
            {t('update.done', { version: latest })}
          </p>
        ) : (
          <>
            {status.notes && (
              // 说明可能很长（那是提交标题），最多三行，别把弹窗撑开。
              <p className="line-clamp-3 text-sm leading-6 text-muted-foreground">
                {status.notes}
              </p>
            )}

            {working && (
              <p className="flex items-center gap-2 text-sm text-muted-foreground">
                <Loader2 className="size-4 animate-spin" />
                {busy === 'applying' ? t('update.downloading') : t('update.restarting')}
              </p>
            )}

            {error && (
              <div className="space-y-2">
                <p className="text-sm text-amber-600 dark:text-amber-400">{error}</p>
                {commandRow}
              </div>
            )}

            {/* 新版本已经换到磁盘上了，只差重启 —— 给的是重启按钮，不是 curl 命令。
                以前这种情况界面只会一直转圈，或者甩一行命令让用户去 SSH。 */}
            {!working && !error && (pending || status.pending_restart) && (
              <div className="space-y-2">
                <p className="text-sm text-amber-600 dark:text-amber-400">
                  {t('update.pending', { version: latest, current: status.current })}
                </p>
              </div>
            )}

            {/* 上一次升级失败的原因。以前它只写进 journald，界面上什么都看不到。 */}
            {!working && !error && !status.pending_restart && status.last_error && (
              <p className="text-xs text-destructive">
                {t('update.last_error', { msg: status.last_error })}
              </p>
            )}

            {!working && !error && !status.can_apply && (
              <div className="space-y-2">
                <p className="text-xs text-muted-foreground">{t('update.manual_hint')}</p>
                {commandRow}
              </div>
            )}
          </>
        )}

        <DialogFooter>
          {!done && (
            <Button variant="ghost" disabled={working} onClick={snooze}>
              {t('update.later')}
            </Button>
          )}
          {pending || status.pending_restart ? (
            <Button disabled={working} onClick={() => void restartNow()}>
              {working ? <Loader2 className="animate-spin" /> : <RotateCw />}
              {working ? t('update.restarting_short') : t('update.restart_now')}
            </Button>
          ) : status.can_apply ? (
            <Button disabled={working || done} onClick={() => void applyNow()}>
              {working ? <Loader2 className="animate-spin" /> : <Download />}
              {busy === 'applying'
                ? t('update.downloading_short')
                : busy === 'restarting'
                  ? t('update.restarting_short')
                  : t('update.now')}
            </Button>
          ) : (
            <Button
              disabled={working}
              onClick={() => {
                void copyCommand();
                skip();
              }}
            >
              {copied ? <Check /> : <Copy />}
              {copied ? t('update.copied') : t('update.copy_now')}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
