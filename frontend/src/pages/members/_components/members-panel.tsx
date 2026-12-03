import { useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button } from '../../../components/ui/button';
import { Input } from '../../../components/ui/input';
import { Label } from '../../../components/ui/label';
import { Badge } from '../../../components/ui/badge';
import { Card, CardContent } from '../../../components/ui/card';
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from '../../../components/ui/table';
import { ROLE_SUPER_ADMIN } from '../../../lib/permissions';
import usePermissionCatalog from '../../../stores/permission.store';
import { useMembers } from '../_hooks/use-members';

function PermPicker({
  catalog,
  value,
  onChange,
  disabled,
}: {
  catalog: { id: string; group: string }[];
  value: string[];
  onChange: (next: string[]) => void;
  disabled?: boolean;
}) {
  const { t } = useTranslation();
  const nav = catalog.filter((p) => p.group === 'nav');
  const ops = catalog.filter((p) => p.group === 'ops');

  const toggle = (id: string) => {
    if (disabled) return;
    onChange(value.includes(id) ? value.filter((x) => x !== id) : [...value, id]);
  };

  const Section = ({ title, items }: { title: string; items: typeof catalog }) => (
    <div className="space-y-2">
      <p className="text-xs font-medium text-muted-foreground">{title}</p>
      <div className="flex flex-wrap gap-2">
        {items.map((p) => {
          const on = value.includes(p.id);
          return (
            <button
              key={p.id}
              type="button"
              disabled={disabled}
              onClick={() => toggle(p.id)}
              className={`rounded-md border px-2.5 py-1 text-xs transition-colors ${
                on
                  ? 'border-primary bg-primary/10 text-foreground'
                  : 'border-border text-muted-foreground hover:bg-muted/50'
              } disabled:opacity-50`}
            >
              {t(`perm.${p.id}`, { defaultValue: p.id })}
            </button>
          );
        })}
      </div>
    </div>
  );

  return (
    <div className="space-y-4">
      <Section title={t('members.perm_nav')} items={nav} />
      <Section title={t('members.perm_ops')} items={ops} />
    </div>
  );
}

export function MembersPanel({ embedded = false }: { embedded?: boolean }) {
  const { t } = useTranslation();
  const m = useMembers();
  const catalog = usePermissionCatalog((s) => s.catalog);
  const [displayName, setDisplayName] = useState('');
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [perms, setPerms] = useState<string[]>([]);
  const [editingId, setEditingId] = useState<number | null>(null);
  const [editName, setEditName] = useState('');
  const [editPerms, setEditPerms] = useState<string[]>([]);
  const [pwId, setPwId] = useState<number | null>(null);
  const [newPw, setNewPw] = useState('');

  const editing = useMemo(
    () => m.members.find((x) => x.id === editingId) ?? null,
    [m.members, editingId],
  );

  const onCreate = async () => {
    if (!username.trim() || password.length < 6) return;
    const ok = await m.add(username.trim(), displayName, password, perms);
    if (ok) {
      setDisplayName('');
      setUsername('');
      setPassword('');
      setPerms([]);
    }
  };

  return (
    <div className="space-y-8">
      {!embedded && (
        <div>
          <h1 className="text-2xl font-bold tracking-tight sm:text-3xl">{t('members.title')}</h1>
          <p className="mt-1 text-sm text-muted-foreground">{t('members.subtitle')}</p>
        </div>
      )}
      {embedded && (
        <div>
          <h1 className="text-2xl font-bold tracking-tight">{t('settings.section_members')}</h1>
          <p className="mt-1 text-sm text-muted-foreground">{t('members.subtitle')}</p>
        </div>
      )}

      <Card>
        <CardContent className="space-y-4 p-4 sm:p-5">
          <h2 className="text-sm font-semibold">{t('members.add')}</h2>
          <div className="grid gap-3 sm:grid-cols-3">
            <div className="space-y-1.5">
              <Label htmlFor="m-name">{t('members.display_name')}</Label>
              <Input
                id="m-name"
                value={displayName}
                onChange={(e) => setDisplayName(e.target.value)}
                placeholder={t('members.display_name_hint')}
                className="h-9"
              />
            </div>
            <div className="space-y-1.5">
              <Label htmlFor="m-user">{t('members.username')}</Label>
              <Input
                id="m-user"
                value={username}
                onChange={(e) => setUsername(e.target.value)}
                className="h-9"
              />
            </div>
            <div className="space-y-1.5">
              <Label htmlFor="m-pass">{t('members.password')}</Label>
              <Input
                id="m-pass"
                type="password"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                className="h-9"
              />
            </div>
          </div>
          <PermPicker catalog={catalog} value={perms} onChange={setPerms} />
          <Button
            className="h-9"
            disabled={!username.trim() || password.length < 6 || m.loading}
            onClick={() => void onCreate()}
          >
            {t('members.create')}
          </Button>
        </CardContent>
      </Card>

      <div className="space-y-3">
        <h2 className="text-sm font-semibold">{t('members.list')}</h2>
        {m.loading && (
          <p className="text-sm text-muted-foreground">{t('app.loading')}</p>
        )}
        <div className="overflow-x-auto rounded-xl border border-border">
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>{t('members.member')}</TableHead>
                <TableHead>{t('members.role_member')}</TableHead>
                <TableHead>{t('members.perm_nav')}</TableHead>
                <TableHead className="text-right">{t('members.list')}</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {m.members.map((row) => (
                <TableRow key={row.id}>
                  <TableCell>
                    {/* 有姓名就显示姓名，账号退到副行 —— 列表是给人看的，不是给登录框看的。 */}
                    <div className="font-medium">{row.display_name || row.username}</div>
                    {row.display_name && (
                      <div className="text-[11px] text-muted-foreground">{row.username}</div>
                    )}
                  </TableCell>
                  <TableCell>
                    <Badge variant="secondary">
                      {row.role === ROLE_SUPER_ADMIN ? t('members.role_super') : t('members.role_member')}
                    </Badge>
                  </TableCell>
                  <TableCell className="max-w-64 truncate text-xs text-muted-foreground">
                    {row.role === ROLE_SUPER_ADMIN
                      ? t('members.all_perms')
                      : row.permissions.length
                        ? row.permissions.join(', ')
                        : t('members.no_perms')}
                  </TableCell>
                  <TableCell>
                    <div className="flex flex-wrap justify-end gap-2">
                      {/* 超级管理员也要能改姓名（权限是固定的，卡片里就不给选了）。 */}
                      <Button
                        variant="outline"
                        size="sm"
                        className="h-8"
                        onClick={() => {
                          setEditingId(row.id);
                          setEditName(row.display_name);
                          setEditPerms([...row.permissions]);
                        }}
                      >
                        {t('members.edit')}
                      </Button>
                      <Button
                        variant="outline"
                        size="sm"
                        className="h-8"
                        onClick={() => {
                          setPwId(row.id);
                          setNewPw('');
                        }}
                      >
                        {t('members.reset_pw')}
                      </Button>
                      <Button
                        variant="outline"
                        size="sm"
                        className="h-8 text-destructive"
                        onClick={() => void m.remove(row.id)}
                      >
                        {t('members.delete')}
                      </Button>
                    </div>
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </div>
      </div>

      {editing && (
        <Card>
          <CardContent className="space-y-4 p-4 sm:p-5">
            <h2 className="text-sm font-semibold">
              {t('members.edit')} · {editing.display_name || editing.username}
            </h2>
            <div className="max-w-xs space-y-1.5">
              <Label htmlFor="edit-name">{t('members.display_name')}</Label>
              <Input
                id="edit-name"
                value={editName}
                onChange={(e) => setEditName(e.target.value)}
                placeholder={t('members.display_name_hint')}
                className="h-9"
              />
            </div>
            {editing.role !== ROLE_SUPER_ADMIN && (
              <PermPicker catalog={catalog} value={editPerms} onChange={setEditPerms} />
            )}
            <div className="flex gap-2">
              <Button
                className="h-9"
                onClick={async () => {
                  const ok = await m.saveMember(
                    editing.id,
                    editName,
                    editing.role === ROLE_SUPER_ADMIN ? undefined : editPerms,
                  );
                  if (ok) setEditingId(null);
                }}
              >
                {t('members.save')}
              </Button>
              <Button variant="outline" className="h-9" onClick={() => setEditingId(null)}>
                {t('members.cancel')}
              </Button>
            </div>
          </CardContent>
        </Card>
      )}

      {pwId != null && (
        <Card>
          <CardContent className="space-y-4 p-4 sm:p-5">
            <h2 className="text-sm font-semibold">{t('members.reset_pw')}</h2>
            <div className="max-w-xs space-y-1.5">
              <Label htmlFor="new-pw">{t('members.password')}</Label>
              <Input
                id="new-pw"
                type="password"
                value={newPw}
                onChange={(e) => setNewPw(e.target.value)}
                className="h-9"
              />
            </div>
            <div className="flex gap-2">
              <Button
                className="h-9"
                disabled={newPw.length < 6}
                onClick={async () => {
                  const ok = await m.resetPassword(pwId, newPw);
                  if (ok) setPwId(null);
                }}
              >
                {t('members.save')}
              </Button>
              <Button variant="outline" className="h-9" onClick={() => setPwId(null)}>
                {t('members.cancel')}
              </Button>
            </div>
          </CardContent>
        </Card>
      )}
    </div>
  );
}
