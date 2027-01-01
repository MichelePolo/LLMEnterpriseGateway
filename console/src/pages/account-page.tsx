import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Ban, Plus } from 'lucide-react'
import { useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { ApiError, adminApi, call, fetchAll, idempotencyKey } from '@/api/client'
import { keys, type AccessToken, type ConsoleSession } from '@/api/queries'
import { useMe, useSession } from '@/auth/session'
import { tokenStore } from '@/auth/token-store'
import { ConfirmDialog } from '@/components/app/confirm-dialog'
import { Field } from '@/components/app/field'
import { PageHeader } from '@/components/app/page-header'
import { ProblemAlert } from '@/components/app/problem-alert'
import { QueryState } from '@/components/app/query-state'
import { SecretOnce } from '@/components/app/secret-once'
import { SessionsTable } from '@/components/app/sessions-table'
import { StatusBadge } from '@/components/app/status-badge'
import { Button } from '@/components/ui/button'
import { Card, CardAction, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { describedBy } from '@/lib/field'
import { useFormat } from '@/lib/format'
import { useAction } from '@/lib/use-action'

/** The signed-in user: identity, roles and personal access tokens (ADR-0019). */
export function AccountPage() {
  const { t } = useTranslation()
  const fmt = useFormat()
  const me = useMe()
  const auth = me.authentication
  return (
    <>
      <PageHeader title={t('account.title')} description={t('account.description')} />
      <Card>
        <CardHeader>
          <CardTitle>{me.display_name}</CardTitle>
          <CardDescription>{me.email}</CardDescription>
        </CardHeader>
        <CardContent>
          <dl className="grid gap-x-6 gap-y-2 text-sm sm:grid-cols-[auto_1fr]">
            <dt className="text-muted-foreground">{t('account.signedInWith')}</dt>
            <dd>
              {t(auth.type === 'session' ? 'account.viaSession' : 'account.viaToken', { until: fmt.dateTime(auth.expires_at) })}
            </dd>
            {me.installation_admin && (
              <>
                <dt className="text-muted-foreground">{t('account.installation')}</dt>
                <dd>
                  <StatusBadge tone="info">{t('role.installation_admin')}</StatusBadge>
                </dd>
              </>
            )}
            {me.organizations.map((o) => (
              <div key={o.organization_id} className="contents">
                <dt className="text-muted-foreground">{o.name}</dt>
                <dd className="flex flex-wrap gap-1">
                  {o.roles.map((r) => (
                    <StatusBadge key={r} tone="neutral">
                      {t(`role.${r}`)}
                    </StatusBadge>
                  ))}
                  {o.roles.length === 0 &&
                    o.projects.map((p) => (
                      <StatusBadge key={p.project_id} tone="neutral">
                        {p.name}: {t(`role.${p.role}`)}
                      </StatusBadge>
                    ))}
                </dd>
              </div>
            ))}
          </dl>
        </CardContent>
      </Card>
      <SessionsCard />
      <TokensCard />
    </>
  )
}

/** Where the signed-in user has the console open (ADR-0068). */
function SessionsCard() {
  const { t } = useTranslation()
  const sessions = useQuery({
    queryKey: keys.ownSessions,
    queryFn: async () => (await call(adminApi.GET('/me/sessions'))).data.data,
  })
  const [closingAll, setClosingAll] = useState(false)
  const close = useAction({
    invalidate: [keys.ownSessions],
    success: t('sessions.closed'),
    run: (s: ConsoleSession) => call(adminApi.DELETE('/me/sessions/{session_id}', { params: { path: { session_id: s.id } } })),
  })
  const closeOthers = useAction({
    invalidate: [keys.ownSessions],
    success: t('sessions.closedOthers'),
    run: () => call(adminApi.DELETE('/me/sessions')),
  })
  return (
    <Card>
      <CardHeader>
        <CardTitle>{t('sessions.title')}</CardTitle>
        <CardDescription>{t('sessions.ownDescription')}</CardDescription>
        {sessions.data?.some((s) => !s.current) && (
          <CardAction>
            <Button size="sm" variant="outline" onClick={() => setClosingAll(true)}>
              {t('sessions.closeOthers')}
            </Button>
          </CardAction>
        )}
      </CardHeader>
      <CardContent>
        <QueryState query={sessions}>
          {(list) =>
            list.length === 0 ? (
              <p className="text-muted-foreground text-sm">{t('sessions.empty')}</p>
            ) : (
              <SessionsTable sessions={list} onClose={(s) => close.mutate(s)} />
            )
          }
        </QueryState>
      </CardContent>
      <ConfirmDialog
        open={closingAll}
        onOpenChange={setClosingAll}
        title={t('sessions.closeOthersTitle')}
        description={t('sessions.closeOthersDescription')}
        confirmLabel={t('sessions.closeOthers')}
        onConfirm={() => closeOthers.mutate(undefined)}
      />
    </Card>
  )
}

function TokensCard() {
  const { t } = useTranslation()
  const fmt = useFormat()
  const { logout } = useSession()
  const queryClient = useQueryClient()
  const tokens = useQuery({
    queryKey: keys.accessTokens,
    queryFn: () =>
      fetchAll<AccessToken>((cursor) => call(adminApi.GET('/me/access-tokens', { params: { query: { limit: 200, cursor } } }))),
  })
  const [creating, setCreating] = useState(false)
  const [revoking, setRevoking] = useState<AccessToken | null>(null)
  const [revokingAll, setRevokingAll] = useState(false)
  const current = tokenStore.get()

  const revoke = useAction({
    invalidate: [keys.accessTokens],
    success: t('account.tokens.revoked'),
    run: (tk: AccessToken) => call(adminApi.DELETE('/me/access-tokens/{token_id}', { params: { path: { token_id: tk.id } } })),
  })
  const revokeAll = useMutation({
    mutationFn: () => call(adminApi.DELETE('/me/access-tokens')),
    // Signed in with a token, that token is gone too; with a console session, stay.
    onSuccess: () => (current ? logout() : queryClient.invalidateQueries({ queryKey: keys.accessTokens })),
  })

  const isCurrent = (tk: AccessToken) => current !== null && current.startsWith(tk.prefix) && current.endsWith(tk.last_four)
  return (
    <Card>
      <CardHeader>
        <CardTitle>{t('account.tokens.title')}</CardTitle>
        <CardDescription>{t('account.tokens.description')}</CardDescription>
        <CardAction>
          <Button size="sm" onClick={() => setCreating(true)}>
            <Plus aria-hidden />
            {t('account.tokens.add')}
          </Button>
        </CardAction>
      </CardHeader>
      <CardContent className="grid gap-4">
        <QueryState query={tokens}>
          {(list) => (
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead>{t('account.tokens.name')}</TableHead>
                  <TableHead>{t('account.tokens.token')}</TableHead>
                  <TableHead>{t('account.tokens.expires')}</TableHead>
                  <TableHead>{t('account.tokens.lastUsed')}</TableHead>
                  <TableHead className="w-10">
                    <span className="sr-only">{t('common.actions')}</span>
                  </TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {list.map((tk) => {
                  const expired = new Date(tk.expires_at).getTime() < Date.now()
                  return (
                    <TableRow key={tk.id}>
                      <TableCell className="font-medium">
                        {tk.name}
                        {isCurrent(tk) && (
                          <StatusBadge tone="info" className="ml-2">
                            {t('account.tokens.current')}
                          </StatusBadge>
                        )}
                      </TableCell>
                      <TableCell className="font-mono text-xs">
                        {tk.prefix}…{tk.last_four}
                      </TableCell>
                      <TableCell>
                        {tk.revoked ? (
                          <StatusBadge tone="destructive">{t('keys.status.revoked')}</StatusBadge>
                        ) : expired ? (
                          <StatusBadge tone="neutral">{t('keys.status.expired')}</StatusBadge>
                        ) : (
                          <span title={fmt.dateTime(tk.expires_at)}>{fmt.date(tk.expires_at)}</span>
                        )}
                      </TableCell>
                      <TableCell title={fmt.dateTime(tk.last_used_at)}>{fmt.relative(tk.last_used_at)}</TableCell>
                      <TableCell>
                        {!tk.revoked && !expired && (
                          <Button
                            variant="ghost"
                            size="icon-sm"
                            aria-label={t('account.tokens.revokeFor', { name: tk.name })}
                            onClick={() => setRevoking(tk)}
                          >
                            <Ban aria-hidden />
                          </Button>
                        )}
                      </TableCell>
                    </TableRow>
                  )
                })}
              </TableBody>
            </Table>
          )}
        </QueryState>
        <ProblemAlert error={revokeAll.error} />
        <div>
          <Button variant="destructive" onClick={() => setRevokingAll(true)}>
            {t('account.tokens.revokeAll')}
          </Button>
        </div>
      </CardContent>
      <CreateTokenDialog open={creating} onOpenChange={setCreating} />
      <ConfirmDialog
        open={revoking !== null}
        onOpenChange={(o) => !o && setRevoking(null)}
        title={t('account.tokens.revokeTitle', { name: revoking?.name ?? '' })}
        description={revoking && isCurrent(revoking) ? t('account.tokens.revokeCurrent') : t('account.tokens.revokeDescription')}
        confirmLabel={t('keys.revoke')}
        onConfirm={() => revoking && revoke.mutate(revoking)}
      />
      <ConfirmDialog
        open={revokingAll}
        onOpenChange={setRevokingAll}
        title={t('account.tokens.revokeAllTitle')}
        description={t('account.tokens.revokeAllDescription')}
        confirmLabel={t('account.tokens.revokeAll')}
        onConfirm={() => revokeAll.mutate()}
      />
    </Card>
  )
}

function CreateTokenDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (o: boolean) => void }) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const idem = useRef(idempotencyKey())
  const [name, setName] = useState('')
  const [days, setDays] = useState(90)
  const [secret, setSecret] = useState<string | null>(null)
  const create = useMutation({
    mutationFn: () =>
      call(
        adminApi.POST('/me/access-tokens', {
          params: { header: { 'Idempotency-Key': idem.current } },
          body: { name: name.trim(), expires_in_days: days },
        }),
      ),
    onSuccess: ({ data }) => {
      void queryClient.invalidateQueries({ queryKey: keys.accessTokens })
      setSecret(data.secret)
    },
  })
  const close = () => {
    setSecret(null)
    setName('')
    create.reset()
    idem.current = idempotencyKey()
    onOpenChange(false)
  }
  const err = create.error instanceof ApiError ? create.error : undefined
  return (
    <Dialog open={open} onOpenChange={(o) => !o && !secret && close()}>
      <DialogContent showCloseButton={!secret} closeLabel={t('common.close')}>
        <DialogHeader>
          <DialogTitle>{t('account.tokens.add')}</DialogTitle>
          <DialogDescription>{secret ? t('keys.createdDescription') : t('account.tokens.addDescription')}</DialogDescription>
        </DialogHeader>
        {secret ? (
          <SecretOnce secret={secret} onDone={close} />
        ) : (
          <form
            className="grid gap-4"
            onSubmit={(e) => {
              e.preventDefault()
              create.mutate()
            }}
          >
            <Field id="t-name" label={t('account.tokens.name')} error={err?.field('/name')} hint={t('account.tokens.nameHint')}>
              <Input {...describedBy('t-name', err?.field('/name'))} required maxLength={200} value={name} onChange={(e) => setName(e.target.value)} />
            </Field>
            <Field id="t-days" label={t('account.tokens.days')} error={err?.field('/expires_in_days')} hint={t('account.tokens.daysHint')}>
              <Input
                {...describedBy('t-days', err?.field('/expires_in_days'))}
                type="number"
                min={1}
                max={365}
                value={days}
                onChange={(e) => setDays(Number(e.target.value))}
              />
            </Field>
            <ProblemAlert error={create.error} />
            <DialogFooter>
              <Button type="button" variant="outline" onClick={close}>
                {t('common.cancel')}
              </Button>
              <Button type="submit" disabled={create.isPending}>
                {t('common.create')}
              </Button>
            </DialogFooter>
          </form>
        )}
      </DialogContent>
    </Dialog>
  )
}
