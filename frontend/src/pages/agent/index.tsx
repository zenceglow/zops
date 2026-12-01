import { useCallback, useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
  AlertTriangle,
  Check,
  ChevronDown,
  Copy,
  Globe,
  KeyRound,
  Link2,
  Lock,
  LockOpen,
  MoreVertical,
  Plus,
  RefreshCw,
  Trash2,
} from 'lucide-react';
import { Button } from '../../components/ui/button';
import { Input } from '../../components/ui/input';
import { Label } from '../../components/ui/label';
import { Badge } from '../../components/ui/badge';
import { Card, CardContent } from '../../components/ui/card';
import { Skeleton } from '../../components/ui/skeleton';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '../../components/ui/dialog';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '../../components/ui/dropdown-menu';
import { cn } from '../../lib/utils';
import { copyText } from '../../lib/clipboard';
import { toast } from '../../components/ui/sonner';
import useMcpConnections from '../../stores/mcp-connections.store';
import { CapabilityGrid, type AgentTool } from './_components/capability-grid';
import {
  allowIpRequest,
  bulkDecideIpRequests,
  createToken,
  denyIpRequest,
  getAgentOps,
  getAgentTools,
  listIpRequests,
  listTokens,
  removeWhitelistIp,
  revokeToken,
  setTokenIpLock,
  whoamiIp,
  type AgentOp,
  type ApiTokenInfo,
  type IpRequest,
} from './_api';

type ClientKind = 'codex' | 'json';

function configFor(client: ClientKind, url: string, token: string): string {
  if (client === 'codex') {
    return `# ~/.codex/config.toml
[mcp_servers.zops]
url = "${url}"
http_headers = { Authorization = "Bearer ${token}" }`;
  }
  return `{
  "mcpServers": {
    "zops": {
      "url": "${url}",
      "headers": { "Authorization": "Bearer ${token}" }
    }
  }
}`;
}

/** 审计里是 UTC（SQLite `datetime('now')`），显示前换成本地时间。 */
function fmtTime(s: string): string {
  const d = new Date(`${s.replace(' ', 'T')}Z`);
  return Number.isNaN(d.getTime()) ? s : d.toLocaleString();
}

function isWithin24h(at: string): boolean {
  const d = new Date(`${at.replace(' ', 'T')}Z`).getTime();
  return Number.isFinite(d) && Date.now() - d < 86_400_000;
}

/**
 * 接入 Codex / MCP。
 *
 * 一页三段：**状态一览 → 连接（主角）→ 活动（佐证）**。
 *
 * 一个连接 = 一个令牌 = 一张卡。卡片只回答四件事：叫什么、能给 agent 什么权限、
 * 现在什么状态、怎么复制走。配置正文（那段 TOML）不进卡面 —— 那是"要看细节时"
 * 才展开的东西，铺在卡上只会把真正重要的状态挤没。
 *
 * 令牌明文只在这台浏览器留底（加密存储，见 mcp-connections.store）：服务端存的
 * 始终只有哈希，但卡片必须随时能复制，否则刷新一次就得重建连接。
 */
export default function McpPage() {
  const { t } = useTranslation();
  const [tokens, setTokens] = useState<ApiTokenInfo[]>([]);
  const [tools, setTools] = useState<AgentTool[]>([]);
  const [ops, setOps] = useState<AgentOp[]>([]);
  /** 待审的 IP 访问申请：陌生 IP 每调一次 MCP 就会在这里挂一条。 */
  const [ipReqs, setIpReqs] = useState<IpRequest[]>([]);
  const [loading, setLoading] = useState(true);
  const [showOps, setShowOps] = useState(false);
  const [opsFilter, setOpsFilter] = useState<'all' | 'write'>('all');

  const [creating, setCreating] = useState(false);
  const [name, setName] = useState('');
  const [scope, setScope] = useState('write');
  const [client, setClient] = useState<ClientKind>('codex');
  const [busy, setBusy] = useState(false);
  /** 创建连接时的 IP 限制：默认开 —— 令牌只在这台电脑上有用。 */
  const [ipLock, setIpLock] = useState(true);
  const [myIp, setMyIp] = useState('');
  /** 刚拿到的那把钥匙：令牌只显示这一次，同一个弹窗内接着展示结果。 */
  const [fresh, setFresh] = useState<(ApiTokenInfo & { token: string }) | null>(null);
  const [viewing, setViewing] = useState<ApiTokenInfo | null>(null);
  const [viewClient, setViewClient] = useState<ClientKind>('codex');

  const remembered = useMcpConnections((s) => s.tokens);
  const remember = useMcpConnections((s) => s.remember);
  const forget = useMcpConnections((s) => s.forget);

  const origin = window.location.origin;
  const mcpUrl = `${origin}/api/ops/mcp`;
  const tokenOf = (c: ApiTokenInfo) => remembered[c.id] ?? '';

  const refresh = useCallback(async () => {
    const res = await listTokens();
    if (res.success && res.data) setTokens(res.data);
  }, []);

  const refreshReqs = useCallback(async () => {
    const res = await listIpRequests();
    if (res.success && res.data) setIpReqs(res.data);
  }, []);

  useEffect(() => {
    refresh()
      .catch(() => toast.error(t('mcp.load_failed')))
      .finally(() => setLoading(false));
    void getAgentTools()
      .then(setTools)
      .catch(() => setTools([]));
    void getAgentOps()
      .then(setOps)
      .catch(() => setOps([]));
    // 创建弹窗要展示「你当前的 IP」；失败就空着，创建时服务端自己会看。
    void whoamiIp()
      .then(setMyIp)
      .catch(() => setMyIp(''));
    // 申请是 agent 请求时挂上来的，页面定时看一眼 —— 不用用户手动刷。
    void refreshReqs().catch(() => {});
    const poll = setInterval(() => void refreshReqs().catch(() => {}), 10_000);
    return () => clearInterval(poll);
  }, [refresh, refreshReqs]);

  const openCreate = () => {
    setName('');
    setScope('write');
    setClient('codex');
    setIpLock(true);
    setFresh(null);
    setCreating(true);
  };

  const create = async () => {
    setBusy(true);
    try {
      const res = await createToken({ name: name.trim() || t('mcp.new'), scope, ip_lock: ipLock });
      if (!res.success || !res.data) throw new Error(res.message || t('deploy.create_failed'));
      remember(res.data.id, res.data.token);
      setFresh(res.data);
      await refresh();
    } catch (e) {
      toast.error(String((e as Error).message));
    } finally {
      setBusy(false);
    }
  };

  /**
   * 本机没留底的那把钥匙：换一把同名的。
   *
   * 令牌明文取不出来（服务端只有哈希），所以唯一干净的出口是重发 —— 而不是让用户
   * 自己去 ⋯ 里删掉、再从头建一个。换完直接把新令牌摆在弹窗里让他复制。
   */
  const rebuild = async (conn: ApiTokenInfo) => {
    if (!window.confirm(t('mcp.rebuild_confirm', { name: conn.name }))) return;
    try {
      const gone = await revokeToken(conn.id);
      if (!gone.success) throw new Error(gone.message || t('mcp.disconnect'));
      forget(conn.id);
      // 重建沿用原来的 IP 限制设置；绑的 IP 换成现在这台（重建多半就是换了台机器）。
      const res = await createToken({
        name: conn.name,
        scope: conn.scope,
        ip_lock: conn.ip_lock_enabled ?? true,
      });
      if (!res.success || !res.data) throw new Error(res.message || t('deploy.create_failed'));
      remember(res.data.id, res.data.token);
      setFresh(res.data);
      setViewing(null);
      // 重建是先删旧令牌再建新的，旧令牌的申请也跟着服务端删了。
      await Promise.all([refresh(), refreshReqs()]);
    } catch (e) {
      toast.error(String((e as Error).message));
    }
  };

  const remove = async (conn: ApiTokenInfo) => {
    if (!window.confirm(t('mcp.disconnect_confirm', { name: conn.name }))) return;
    try {
      const res = await revokeToken(conn.id);
      if (!res.success) throw new Error(res.message || t('mcp.disconnect'));
      forget(conn.id);
      setViewing(null);
      // 连接没了，它的待审申请也不该留在页面上 —— 服务端一并删了，这里跟着刷。
      await Promise.all([refresh(), refreshReqs()]);
      toast.success(t('mcp.disconnected'));
    } catch (e) {
      toast.error(String((e as Error).message));
    }
  };

  const copy = async (text: string) => {
    if (await copyText(text)) toast.success(t('mcp.copied'));
    else toast.error(t('mcp.copy_failed'));
  };

  /** 开/关 IP 限制。关之前问一句：关了以后令牌谁捡到都能用。 */
  const toggleIpLock = async (conn: ApiTokenInfo) => {
    const next = !(conn.ip_lock_enabled ?? true);
    if (!next && !window.confirm(t('mcp.ip_lock_confirm'))) return;
    try {
      const res = await setTokenIpLock(conn.id, next);
      if (!res.success) throw new Error(res.message || t('mcp.ip_lock_changed'));
      await refresh();
      toast.success(t('mcp.ip_lock_changed'));
    } catch (e) {
      toast.error(String((e as Error).message));
    }
  };

  /** 审批一条访问申请：允许 = 该 IP 进连接的白名单；拒绝 = 先挡掉。 */
  const decideRequest = async (r: IpRequest, allow: boolean) => {
    try {
      const res = allow ? await allowIpRequest(r.id) : await denyIpRequest(r.id);
      if (!res.success) throw new Error(res.message || t('mcp.ipreq_failed'));
      await Promise.all([refreshReqs(), refresh()]);
      toast.success(t(allow ? 'mcp.ipreq_allowed' : 'mcp.ipreq_denied', { ip: r.ip }));
    } catch (e) {
      toast.error(String((e as Error).message));
    }
  };

  /** 一键审批：陌生 IP 一次能挂十几条，逐条点太费劲。 */
  const decideAll = async (allow: boolean) => {
    const ids = ipReqs.map((r) => r.id);
    if (ids.length === 0) return;
    // 全部放行等于把这些 IP 一起写进白名单，问一句；拒绝是可恢复的（客户端再来
    // 会重新申请），不必拦。
    if (allow && !window.confirm(t('mcp.ipreq_allow_all_confirm', { n: ids.length }))) return;
    try {
      const res = await bulkDecideIpRequests(ids, allow);
      if (!res.success) throw new Error(res.message || t('mcp.ipreq_failed'));
      await Promise.all([refreshReqs(), refresh()]);
      toast.success(
        t(allow ? 'mcp.ipreq_all_allowed' : 'mcp.ipreq_all_denied', {
          n: res.data ?? ids.length,
        }),
      );
    } catch (e) {
      toast.error(String((e as Error).message));
    }
  };

  /** 撤销白名单里的一个 IP。 */
  const unlistIp = async (conn: ApiTokenInfo, ip: string) => {
    try {
      const res = await removeWhitelistIp(conn.id, ip);
      if (!res.success) throw new Error(res.message || t('mcp.ipreq_failed'));
      await refresh();
      toast.success(t('mcp.ip_unlisted', { ip }));
    } catch (e) {
      toast.error(String((e as Error).message));
    }
  };

  const activeCount = tokens.filter((c) => !!c.last_used_at).length;
  const calls24h = ops.filter((o) => isWithin24h(o.at)).length;
  const visibleOps = opsFilter === 'write' ? ops.filter((o) => o.level === 'write') : ops;
  const lastOp = ops[0];

  return (
    <div className="space-y-6">
      <div className="flex items-start justify-between gap-4">
        <div>
          <h1 className="text-2xl font-bold tracking-tight">{t('mcp.title')}</h1>
          <p className="mt-1 text-sm text-muted-foreground">{t('mcp.subtitle')}</p>
          {/* 这一页对用户只有一件事：把一张卡片发给 agent。工具清单、技能包
             这些东西是 agent 自己接上就能读的，不该堆在人眼前。 */}
          <p className="mt-1 text-xs text-muted-foreground/80">{t('mcp.howto')}</p>
        </div>
        <Button size="sm" onClick={openCreate}>
          <Plus />
          {t('mcp.new')}
        </Button>
      </div>

      {loading ? (
        <div className="grid gap-3 sm:grid-cols-2">
          <Skeleton className="h-36" />
          <Skeleton className="h-36" />
        </div>
      ) : tokens.length === 0 ? (
        <Card>
          <CardContent className="flex flex-col items-center gap-3 py-14 text-center">
            <Link2 className="size-6 text-muted-foreground" />
            <p className="text-sm text-muted-foreground">{t('mcp.empty')}</p>
            <Button size="sm" variant="outline" onClick={openCreate}>
              {t('mcp.new')}
            </Button>
          </CardContent>
        </Card>
      ) : (
        <>
          {/* ① 状态一览：不用点进去就知道这几把钥匙现在什么情况 */}
          <div className="flex flex-wrap items-center gap-x-2 gap-y-1 rounded-xl bg-muted/40 px-3.5 py-2 text-xs text-muted-foreground">
            <span className="size-1.5 rounded-full bg-emerald-500" />
            {t('mcp.summary', {
              conns: tokens.length,
              active: activeCount,
              calls: calls24h,
            })}
          </div>

          {/* ② 连接：这一页的主角 */}
          <div className="grid gap-3 sm:grid-cols-2">
            {tokens.map((conn) => {
              const plain = tokenOf(conn);
              const stale = !plain;
              const used = !!conn.last_used_at;
              return (
                <div
                  key={conn.id}
                  className={cn(
                    'flex flex-col rounded-2xl bg-card p-4 ring-1 transition-colors',
                    stale ? 'ring-amber-500/40' : 'ring-border/60 hover:ring-border',
                  )}
                >
                  <div className="flex items-start justify-between gap-2">
                    <div className="min-w-0">
                      <div className="flex items-center gap-2">
                        <span
                          className={cn(
                            'size-2 shrink-0 rounded-full',
                            stale ? 'bg-amber-500' : used ? 'bg-emerald-500' : 'bg-muted-foreground/40',
                          )}
                        />
                        <p className="truncate text-sm font-medium">{conn.name}</p>
                        <Badge
                          variant={conn.scope === 'write' ? 'default' : 'secondary'}
                          className="h-4 shrink-0 px-1 text-[10px]"
                        >
                          {conn.scope === 'write' ? t('mcp.scope_write') : t('mcp.scope_read')}
                        </Badge>
                      </div>
                      <p className="mt-1.5 flex items-center gap-1.5 text-[11px] text-muted-foreground">
                        <KeyRound className="size-3" />
                        <span className="font-mono">{conn.prefix}…</span>
                        <span>·</span>
                        {used
                          ? t('mcp.used', { t: fmtTime(conn.last_used_at!) })
                          : t('mcp.never_used')}
                      </p>
                      <p className="mt-1.5 flex items-center gap-1.5 text-[11px] text-muted-foreground">
                        <KeyRound className="size-3" />
                        <span className="font-mono">{conn.prefix}…</span>
                        <span>·</span>
                        {used
                          ? t('mcp.used', { t: fmtTime(conn.last_used_at!) })
                          : t('mcp.never_used')}
                      </p>
                      {/* 授权与使用一目了然：本机 + 白名单是谁、最后一次谁在调。 */}
                      {conn.ip_bound && (
                        <p className="mt-1 flex flex-wrap items-center gap-1.5 text-[11px] text-muted-foreground">
                          <Lock className={cn('size-3', conn.ip_lock_enabled ? 'text-emerald-600' : 'opacity-50')} />
                          <span className="font-mono" title={t('mcp.my_ip')}>
                            {conn.ip_bound}
                          </span>
                          {conn.ip_lock_enabled === false && (
                            <span className="text-amber-600">{t('mcp.ip_lock_off')}</span>
                          )}
                          {(conn.ip_whitelist ?? []).map((ip) => (
                            <span
                              key={ip}
                              className="inline-flex items-center gap-0.5 rounded-md bg-muted/60 px-1.5 py-px font-mono"
                              title={t('mcp.ip_whitelist_tip')}
                            >
                              {ip}
                              <button
                                type="button"
                                aria-label={t('mcp.ip_unlist')}
                                onClick={() => void unlistIp(conn, ip)}
                                className="text-muted-foreground/70 transition-colors hover:text-destructive"
                              >
                                ×
                              </button>
                            </span>
                          ))}
                        </p>
                      )}
                      {used && conn.last_used_ip && (
                        <p className="mt-1 flex items-center gap-1.5 text-[11px] text-muted-foreground">
                          <Globe className="size-3" />
                          <span className="font-mono">{conn.last_used_ip}</span>
                        </p>
                      )}
                    </div>
                    <DropdownMenu>
                      <DropdownMenuTrigger asChild>
                        <button
                          type="button"
                          aria-label={t('logs.more')}
                          className="rounded-lg p-1.5 text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
                        >
                          <MoreVertical className="size-4" />
                        </button>
                      </DropdownMenuTrigger>
                      <DropdownMenuContent align="end">
                        <DropdownMenuItem onClick={() => setViewing(conn)}>
                          {t('mcp.view')}
                        </DropdownMenuItem>
                        <DropdownMenuItem onClick={() => void toggleIpLock(conn)}>
                          {conn.ip_lock_enabled ? (
                            <>
                              <LockOpen className="size-3.5" />
                              {t('mcp.ip_unlock')}
                            </>
                          ) : (
                            <>
                              <Lock className="size-3.5" />
                              {t('mcp.ip_lock_again')}
                            </>
                          )}
                        </DropdownMenuItem>
                        <DropdownMenuSeparator />
                        <DropdownMenuItem
                          className="text-destructive focus:text-destructive"
                          onClick={() => void remove(conn)}
                        >
                          <Trash2 className="size-3.5" />
                          {t('mcp.disconnect')}
                        </DropdownMenuItem>
                      </DropdownMenuContent>
                    </DropdownMenu>
                  </div>

                  {stale && (
                    <p className="mt-3 flex items-start gap-1.5 text-[11px] text-amber-600">
                      <AlertTriangle className="mt-px size-3 shrink-0" />
                      {t('mcp.no_local')}
                    </p>
                  )}

                  <div className="mt-4 flex items-center gap-2">
                    {stale ? (
                      <Button size="sm" className="flex-1" onClick={() => void rebuild(conn)}>
                        <RefreshCw />
                        {t('mcp.rebuild')}
                      </Button>
                    ) : (
                      /* 主按钮一下就是最常见的用法（Codex）；要别的写法走右边那个箭头。 */
                      <div className="flex flex-1">
                        <Button
                          size="sm"
                          className="flex-1 rounded-r-none"
                          onClick={() => void copy(configFor('codex', mcpUrl, plain))}
                        >
                          <Copy />
                          {t('mcp.copy')}
                        </Button>
                        <DropdownMenu>
                          <DropdownMenuTrigger asChild>
                            <Button size="sm" className="rounded-l-none border-l border-primary-foreground/20 px-2">
                              <ChevronDown />
                            </Button>
                          </DropdownMenuTrigger>
                          <DropdownMenuContent align="end" className="w-56">
                            <DropdownMenuItem
                              onClick={() => void copy(configFor('codex', mcpUrl, plain))}
                            >
                              {t('mcp.codex_label')}
                            </DropdownMenuItem>
                            <DropdownMenuItem
                              onClick={() => void copy(configFor('json', mcpUrl, plain))}
                            >
                              {t('mcp.json_label')}
                            </DropdownMenuItem>
                          </DropdownMenuContent>
                        </DropdownMenu>
                      </div>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
        </>
      )}

      {/* ③ 访问申请：陌生 IP 来调 MCP，等一个允许 / 拒绝。没有就不占地方。 */}
      {ipReqs.length > 0 && (
        <div className="rounded-2xl bg-card px-4 py-3 ring-1 ring-amber-500/50">
          <div className="flex flex-wrap items-center gap-2">
            <Globe className="size-4 text-amber-600" />
            <p className="text-sm font-medium">{t('mcp.ipreq_title')}</p>
            <Badge variant="default" className="h-4 px-1 text-[10px]">
              {ipReqs.length}
            </Badge>
            {/* 一屏十几条时逐条点太折磨，给两个总开关。 */}
            <span className="ml-auto flex items-center gap-2">
              <Button size="sm" variant="outline" onClick={() => void decideAll(true)}>
                <Check />
                {t('mcp.ipreq_allow_all')}
              </Button>
              <Button
                size="sm"
                variant="outline"
                className="text-destructive"
                onClick={() => void decideAll(false)}
              >
                {t('mcp.ipreq_deny_all')}
              </Button>
            </span>
          </div>
          <p className="mt-1 text-[11px] text-muted-foreground">{t('mcp.ipreq_desc')}</p>
          <ul className="mt-3 divide-y divide-border/60 border-t border-border/60">
            {ipReqs.map((r) => (
              <li key={r.id} className="flex items-center gap-3 py-2 text-xs">
                <span className="w-36 shrink-0 text-muted-foreground">{r.last_seen}</span>
                <span className="w-24 shrink-0 truncate" title={r.token_name}>
                  {r.token_name}
                </span>
                <span className="shrink-0 font-mono">{r.ip}</span>
                <span className="hidden shrink-0 text-[11px] text-muted-foreground sm:block">
                  {t('mcp.ipreq_hits', { hits: r.hits })}
                </span>
                <span className="ml-auto flex items-center gap-2">
                  <Button size="sm" onClick={() => void decideRequest(r, true)}>
                    <Check />
                    {t('mcp.ipreq_allow')}
                  </Button>
                  <Button
                    size="sm"
                    variant="outline"
                    className="text-destructive"
                    onClick={() => void decideRequest(r, false)}
                  >
                    {t('mcp.ipreq_deny')}
                  </Button>
                </span>
              </li>
            ))}
          </ul>
        </div>
      )}

      {/* ④ 活动：默认一行，点开才是完整流水 */}
      <div className="rounded-2xl bg-card px-4 py-3 ring-1 ring-border/60">
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
          <button
            type="button"
            onClick={() => setShowOps((v) => !v)}
            className="flex items-center gap-2 text-sm font-medium"
          >
            <ChevronDown className={cn('size-4 transition-transform', showOps && 'rotate-180')} />
            {t('mcp.ops_title')}
          </button>
          <span className="min-w-0 flex-1 truncate text-[11px] text-muted-foreground">
            {lastOp
              ? t('mcp.ops_recent', { who: lastOp.actor, tool: lastOp.tool })
              : t('mcp.ops_empty')}
          </span>
          {showOps && (
            <div className="flex items-center gap-2">
              <Button
                size="sm"
                variant={opsFilter === 'all' ? 'default' : 'outline'}
                onClick={() => setOpsFilter('all')}
              >
                {t('mcp.ops_all')}
              </Button>
              <Button
                size="sm"
                variant={opsFilter === 'write' ? 'default' : 'outline'}
                onClick={() => setOpsFilter('write')}
              >
                {t('mcp.ops_writes')}
              </Button>
            </div>
          )}
        </div>

        {showOps && (
          <ul className="mt-3 divide-y divide-border/60 border-t border-border/60">
            {visibleOps.length === 0 ? (
              <li className="py-6 text-center text-xs text-muted-foreground">
                {t('mcp.ops_empty')}
              </li>
            ) : (
              visibleOps.map((op) => (
                <li key={op.id} className="flex items-center gap-3 py-2 text-xs">
                  <span className="w-36 shrink-0 text-muted-foreground">{fmtTime(op.at)}</span>
                  <span className="w-24 shrink-0 truncate" title={op.actor}>
                    {op.actor}
                  </span>
                  <span
                    className="hidden w-28 shrink-0 truncate font-mono text-[11px] text-muted-foreground md:block"
                    title={op.ip}
                  >
                    {op.ip || '—'}
                  </span>
                  <Badge
                    variant={op.level === 'write' ? 'default' : 'secondary'}
                    className="h-4 shrink-0 px-1 text-[10px]"
                  >
                    {op.level === 'write' ? t('mcp.ops_write') : t('mcp.ops_read')}
                  </Badge>
                  <span className="shrink-0 font-mono">{op.tool}</span>
                  {!op.ok && (
                    <span className="shrink-0 text-destructive">{t('mcp.ops_failed')}</span>
                  )}
                  <span className="ml-auto hidden min-w-0 truncate text-[11px] text-muted-foreground sm:block">
                    {op.detail}
                  </span>
                </li>
              ))
            )}
          </ul>
        )}
      </div>

      {/* ── 弹窗：新建 / 刚创建（同一个弹窗的两个阶段） ── */}
      <Dialog
        open={creating}
        onOpenChange={(v) => {
          setCreating(v);
          if (!v) setFresh(null);
        }}
      >
        <DialogContent className="sm:max-w-xl">
          {fresh ? (
            <>
              <DialogHeader>
                <DialogTitle>{t('mcp.created_title')}</DialogTitle>
                <DialogDescription>{t('mcp.created_desc')}</DialogDescription>
              </DialogHeader>
              <ConfigBlock
                client={client}
                url={mcpUrl}
                token={fresh.token}
                onCopy={copy}
                onClient={setClient}
              />
              <DialogFooter>
                <Button
                  onClick={() => {
                    setFresh(null);
                    setCreating(false);
                  }}
                >
                  <Check />
                  {t('mcp.done')}
                </Button>
              </DialogFooter>
            </>
          ) : (
            <>
              <DialogHeader>
                <DialogTitle>{t('mcp.create_title')}</DialogTitle>
                <DialogDescription>{t('mcp.create_desc')}</DialogDescription>
              </DialogHeader>
              <div className="space-y-4">
                <div className="space-y-1.5">
                  <Label htmlFor="conn-name">{t('mcp.name')}</Label>
                  <Input
                    id="conn-name"
                    value={name}
                    autoFocus
                    onChange={(e) => setName(e.target.value)}
                    placeholder={t('mcp.name_placeholder')}
                  />
                </div>
                <div className="space-y-1.5">
                  <Label>{t('mcp.permissions')}</Label>
                  <div className="flex gap-2">
                    {[
                      { id: 'read', label: t('mcp.scope_read'), desc: t('mcp.scope_read_desc') },
                      { id: 'write', label: t('mcp.scope_write'), desc: t('mcp.scope_write_desc') },
                    ].map((s) => (
                      <button
                        key={s.id}
                        type="button"
                        onClick={() => setScope(s.id)}
                        className={cn(
                          'flex-1 rounded-xl px-3 py-2 text-left ring-1 transition-colors',
                          scope === s.id ? 'bg-primary/5 ring-primary/50' : 'ring-border/60 hover:bg-muted/50',
                        )}
                      >
                        <span className="block text-sm">{s.label}</span>
                        <span className="mt-0.5 block text-[11px] text-muted-foreground">
                          {s.desc}
                        </span>
                      </button>
                    ))}
                  </div>
                </div>
                <div className="space-y-1.5">
                  <Label>{t('mcp.ip_lock')}</Label>
                  <div className="flex gap-2">
                    {[
                      { on: true, label: t('mcp.ip_lock') },
                      { on: false, label: t('mcp.ip_lock_off') },
                    ].map((o) => (
                      <button
                        key={String(o.on)}
                        type="button"
                        onClick={() => setIpLock(o.on)}
                        className={cn(
                          'flex-1 rounded-xl px-3 py-2 text-left ring-1 transition-colors',
                          ipLock === o.on
                            ? 'bg-primary/5 ring-primary/50'
                            : 'ring-border/60 hover:bg-muted/50',
                        )}
                      >
                        <span className="block text-sm">{o.label}</span>
                        <span className="mt-0.5 block text-[11px] text-muted-foreground">
                          {o.on ? t('mcp.ip_lock_desc', { ip: myIp || '…' }) : t('mcp.ip_unlock')}
                        </span>
                      </button>
                    ))}
                  </div>
                  {myIp && (
                    <p className="text-[11px] text-muted-foreground">
                      {t('mcp.my_ip')}：<span className="font-mono">{myIp}</span>
                    </p>
                  )}
                </div>
                <div className="space-y-1.5">
                  <Label>{t('mcp.client')}</Label>
                  <div className="flex gap-2">
                    {(
                      [
                        { id: 'codex', label: t('mcp.codex_label') },
                        { id: 'json', label: t('mcp.json_label') },
                      ] as { id: ClientKind; label: string }[]
                    ).map((c) => (
                      <button
                        key={c.id}
                        type="button"
                        onClick={() => setClient(c.id)}
                        className={cn(
                          'flex-1 rounded-xl px-3 py-2 text-left text-xs ring-1 transition-colors',
                          client === c.id ? 'bg-primary/5 ring-primary/50' : 'ring-border/60 hover:bg-muted/50',
                        )}
                      >
                        {c.label}
                      </button>
                    ))}
                  </div>
                </div>
              </div>
              <DialogFooter>
                <Button variant="ghost" onClick={() => setCreating(false)}>
                  {t('mcp.cancel')}
                </Button>
                <Button onClick={create} disabled={busy}>
                  {t('mcp.create_and_copy')}
                </Button>
              </DialogFooter>
            </>
          )}
        </DialogContent>
      </Dialog>

      {/* ── 弹窗：连接详情（配置正文 + 它能干什么） ── */}
      <Dialog open={!!viewing} onOpenChange={(v) => !v && setViewing(null)}>
        <DialogContent className="sm:max-w-2xl">
          <DialogHeader>
            <DialogTitle>{viewing?.name}</DialogTitle>
            <DialogDescription>
              {viewing && tokenOf(viewing) ? t('mcp.config_ready') : t('mcp.config_missing')}
            </DialogDescription>
          </DialogHeader>
          {viewing && tokenOf(viewing) ? (
            <ConfigBlock
              client={viewClient}
              url={mcpUrl}
              token={tokenOf(viewing)}
              onCopy={copy}
              onClient={setViewClient}
            />
          ) : (
            viewing && (
              <Button className="w-full" onClick={() => void rebuild(viewing)}>
                <RefreshCw />
                {t('mcp.rebuild')}
              </Button>
            )
          )}
          <div className="space-y-2">
            <p className="text-sm font-medium">{t('mcp.capabilities')}</p>
            <p className="text-[11px] text-muted-foreground">{t('mcp.resources_hint')}</p>
            <CapabilityGrid tools={tools} />
          </div>
          <DialogFooter>
            <Button onClick={() => setViewing(null)}>{t('mcp.close')}</Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}

/** 配置正文。两种客户端各一份，用上面的切换按钮换。 */
function ConfigBlock({
  client,
  url,
  token,
  onCopy,
  onClient,
}: {
  client: ClientKind;
  url: string;
  token: string;
  onCopy: (text: string) => void | Promise<void>;
  onClient: (c: ClientKind) => void;
}) {
  const { t } = useTranslation();
  const text = configFor(client, url, token);
  return (
    <div className="space-y-2">
      <div className="flex items-center gap-2">
        {(
          [
            { id: 'codex', label: t('mcp.codex_label') },
            { id: 'json', label: t('mcp.json_label') },
          ] as { id: ClientKind; label: string }[]
        ).map((c) => (
          <button
            key={c.id}
            type="button"
            onClick={() => onClient(c.id)}
            className={cn(
              'rounded-lg px-2 py-1 text-[11px] ring-1 transition-colors',
              client === c.id ? 'bg-primary/5 ring-primary/50' : 'ring-border/60 hover:bg-muted/50',
            )}
          >
            {c.label}
          </button>
        ))}
        <Button
          size="sm"
          variant="secondary"
          className="ml-auto"
          onClick={() => void onCopy(text)}
        >
          <Copy />
          {t('logs.copy')}
        </Button>
      </div>
      <pre className="max-w-full overflow-y-auto whitespace-pre-wrap break-all rounded-xl bg-muted/40 p-3 font-mono text-xs leading-relaxed">
        {text}
      </pre>
    </div>
  );
}
