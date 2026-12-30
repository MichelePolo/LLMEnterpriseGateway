import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Ban, Plus, RadioTower, RotateCw, Trash2 } from 'lucide-react'
import { useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { ApiError, adminApi, call, etagOf, fetchAll, idempotencyKey, type Schemas } from '@/api/client'
import { keys, type Node } from '@/api/queries'
import { useMe } from '@/auth/session'
import { ConfirmDialog } from '@/components/app/confirm-dialog'
import { CopyButton } from '@/components/app/copy-button'
import { Field } from '@/components/app/field'
import { PageHeader } from '@/components/app/page-header'
import { ProblemAlert } from '@/components/app/problem-alert'
import { QueryState } from '@/components/app/query-state'
import { SecretOnce } from '@/components/app/secret-once'
import { StatusBadge } from '@/components/app/status-badge'
import { Button } from '@/components/ui/button'
import { Card, CardAction, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { NativeSelect } from '@/components/ui/native-select'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { Textarea } from '@/components/ui/textarea'
import { describedBy } from '@/lib/field'
import { useFormat } from '@/lib/format'
import { useAction } from '@/lib/use-action'
import { toast } from 'sonner'

import { NotFoundPage } from './not-found-page'
import { ReceiptKeysCard } from './receipt-keys'

type Settings = Schemas['InstallationSettings']
type EgressEntry = NonNullable<Settings['egress_allowlist']>[number]

/** Installation-wide settings (installation administrator only). */
export function SettingsPage() {
  const { t } = useTranslation()
  const me = useMe()
  if (!me.installation_admin) return <NotFoundPage />
  return (
    <>
      <PageHeader title={t('nav.settings')} description={t('settings.description')} />
      <GatewayUrlCard />
      <ProxiesCard />
      <EgressCard />
      <NodesCard />
      <ReceiptKeysCard />
      <NodeLimitCard />
      <RetentionCard />
      <SigningKeyCard />
    </>
  )
}

interface EgressRow {
  host: string
  ports: string
  note: string
  orgs: string[]
}

function toRows(list: EgressEntry[] | undefined): EgressRow[] {
  return (list ?? []).map((e) => ({
    host: e.cidr_or_host,
    ports: (e.ports ?? []).join(', '),
    note: e.note ?? '',
    orgs: e.organization_ids ?? [],
  }))
}

function useSettings() {
  return useQuery({
    queryKey: keys.installationSettings,
    queryFn: async () => {
      const { data, response } = await call(adminApi.GET('/installation/settings'))
      return { data, etag: etagOf(response) }
    },
  })
}

/**
 * Saves part of the installation settings. The PUT replaces the whole document,
 * so the fields of the other cards travel unchanged; If-Match turns a concurrent
 * change into a 412 instead of a silent overwrite.
 */
function useSaveSettings(hint: string, onSaved: () => void) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const settings = useSettings()
  return useMutation({
    mutationFn: (patch: Partial<Settings>) =>
      call(
        adminApi.PUT('/installation/settings', {
          params: { header: { 'If-Match': settings.data?.etag ?? '*' } },
          body: { ...settings.data?.data, ...patch },
        }),
      ),
    onSuccess: () => {
      onSaved()
      void queryClient.invalidateQueries({ queryKey: keys.installationSettings })
      void queryClient.invalidateQueries({ queryKey: keys.clientAccess })
      toast.success(t('save.saved'), { description: hint })
    },
  })
}

function EgressCard() {
  const { t } = useTranslation()
  const settings = useSettings()
  const [rows, setRows] = useState<EgressRow[] | null>(null)
  const current = rows ?? toRows(settings.data?.data.egress_allowlist)

  const save = useSaveSettings(t('settings.egress.savedHint'), () => setRows(null))
  const submit = () =>
    save.mutate({
      egress_allowlist: current
        .filter((r) => r.host.trim())
        .map((r) => ({
          cidr_or_host: r.host.trim(),
          ...(r.ports.trim() && {
            ports: r.ports
              .split(/[\s,]+/)
              .filter(Boolean)
              .map(Number),
          }),
          ...(r.note.trim() && { note: r.note.trim() }),
          ...(r.orgs.length > 0 && { organization_ids: r.orgs }),
        })),
    })
  const update = (i: number, patch: Partial<EgressRow>) => setRows(current.map((r, j) => (j === i ? { ...r, ...patch } : r)))

  return (
    <Card>
      <CardHeader>
        <CardTitle>{t('settings.egress.title')}</CardTitle>
        <CardDescription>{t('settings.egress.description')}</CardDescription>
      </CardHeader>
      <CardContent className="grid gap-3">
        <QueryState query={settings} rows={2}>
          {() => (
            <>
              {current.length === 0 && <p className="text-muted-foreground text-sm">{t('settings.egress.empty')}</p>}
              {current.map((r, i) => (
                <div key={i} className="grid items-end gap-2 sm:grid-cols-[2fr_1fr_2fr_auto]">
                  <Field id={`eg-host-${i}`} label={t('settings.egress.host')}>
                    <Input
                      {...describedBy(`eg-host-${i}`)}
                      className="font-mono"
                      placeholder="127.0.0.1/32"
                      value={r.host}
                      onChange={(e) => update(i, { host: e.target.value })}
                    />
                  </Field>
                  <Field id={`eg-ports-${i}`} label={t('settings.egress.ports')}>
                    <Input
                      {...describedBy(`eg-ports-${i}`)}
                      className="font-mono"
                      placeholder="11434"
                      value={r.ports}
                      onChange={(e) => update(i, { ports: e.target.value })}
                    />
                  </Field>
                  <Field id={`eg-note-${i}`} label={t('settings.egress.note')}>
                    <Input {...describedBy(`eg-note-${i}`)} value={r.note} onChange={(e) => update(i, { note: e.target.value })} />
                  </Field>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    aria-label={t('settings.egress.remove')}
                    onClick={() => setRows(current.filter((_, j) => j !== i))}
                  >
                    <Trash2 aria-hidden />
                  </Button>
                </div>
              ))}
              <ProblemAlert error={save.error} />
              <div className="flex flex-wrap justify-between gap-2">
                <Button type="button" variant="outline" onClick={() => setRows([...current, { host: '', ports: '', note: '', orgs: [] }])}>
                  <Plus aria-hidden />
                  {t('settings.egress.add')}
                </Button>
                <div className="flex gap-2">
                  {rows && (
                    <Button type="button" variant="ghost" onClick={() => setRows(null)}>
                      {t('common.cancel')}
                    </Button>
                  )}
                  <Button type="button" disabled={!rows || save.isPending} onClick={submit}>
                    {t('common.save')}
                  </Button>
                </div>
              </div>
            </>
          )}
        </QueryState>
      </CardContent>
    </Card>
  )
}

/** Optional limit after which a node without contact stops serving (ADR-0031). */
/**
 * The address clients call (ADR-0033): the Endpoint page, the documentation and the
 * key dialog show it. Saved in normal form (lower-case host, no trailing slash).
 */
function GatewayUrlCard() {
  const { t } = useTranslation()
  const settings = useSettings()
  const [url, setUrl] = useState<string | null>(null)
  const current = url ?? settings.data?.data.gateway_url ?? ''
  const save = useSaveSettings(t('settings.gatewayUrl.savedHint'), () => setUrl(null))
  const err = save.error instanceof ApiError ? save.error : undefined
  const fieldError = err?.field('/gateway_url')
  return (
    <Card>
      <CardHeader>
        <CardTitle>{t('settings.gatewayUrl.title')}</CardTitle>
        <CardDescription>{t('settings.gatewayUrl.description')}</CardDescription>
      </CardHeader>
      <CardContent>
        <QueryState query={settings} rows={1}>
          {() => (
            <form
              className="grid gap-3"
              onSubmit={(e) => {
                e.preventDefault()
                save.mutate({ gateway_url: current.trim() || null })
              }}
            >
              <Field id="gateway-url" label={t('settings.gatewayUrl.label')} hint={t('settings.gatewayUrl.hint')} error={fieldError}>
                <Input
                  {...describedBy('gateway-url', fieldError)}
                  type="url"
                  inputMode="url"
                  autoComplete="off"
                  spellCheck={false}
                  className="font-mono"
                  placeholder="https://llm.example.com"
                  value={current}
                  onChange={(e) => setUrl(e.target.value)}
                />
              </Field>
              <ProblemAlert error={save.error} />
              <div className="flex justify-end gap-2">
                {url !== null && (
                  <Button type="button" variant="ghost" onClick={() => setUrl(null)}>
                    {t('common.cancel')}
                  </Button>
                )}
                <Button type="submit" disabled={url === null || save.isPending}>
                  {t('common.save')}
                </Button>
              </div>
            </form>
          )}
        </QueryState>
      </CardContent>
    </Card>
  )
}

type AddressHeader = NonNullable<Settings['client_address_header']>

/**
 * The reverse proxies in front of the control plane (ADR-0040, ADR-0041): only from them
 * the client address is read, from the one header chosen here.
 */
function ProxiesCard() {
  const { t } = useTranslation()
  const settings = useSettings()
  const [text, setText] = useState<string | null>(null)
  const [header, setHeader] = useState<AddressHeader | null>(null)
  const currentText = text ?? (settings.data?.data.trusted_proxies ?? []).join('\n')
  const currentHeader = header ?? settings.data?.data.client_address_header ?? 'x-forwarded-for'
  const reset = () => {
    setText(null)
    setHeader(null)
  }
  const save = useSaveSettings(t('settings.proxies.savedHint'), reset)
  const err = save.error instanceof ApiError ? save.error : undefined
  const lines = currentText
    .split('\n')
    .map((l) => l.trim())
    .filter(Boolean)
  const fieldError = lines.map((_, i) => err?.field(`/trusted_proxies/${i}`)).find(Boolean)
  const dirty = text !== null || header !== null
  return (
    <Card>
      <CardHeader>
        <CardTitle>{t('settings.proxies.title')}</CardTitle>
        <CardDescription>{t('settings.proxies.description')}</CardDescription>
      </CardHeader>
      <CardContent>
        <QueryState query={settings} rows={2}>
          {() => (
            <form
              className="grid gap-3"
              onSubmit={(e) => {
                e.preventDefault()
                save.mutate({ trusted_proxies: lines, client_address_header: currentHeader })
              }}
            >
              <div className="grid gap-3 sm:grid-cols-2">
                <Field id="trusted-proxies" label={t('settings.proxies.networks')} hint={t('settings.proxies.networksHint')} error={fieldError}>
                  <Textarea
                    {...describedBy('trusted-proxies', fieldError)}
                    className="font-mono text-xs"
                    rows={3}
                    spellCheck={false}
                    placeholder={'10.0.0.0/8\n127.0.0.1/32'}
                    value={currentText}
                    onChange={(e) => setText(e.target.value)}
                  />
                </Field>
                <Field id="address-header" label={t('settings.proxies.header')} hint={t('settings.proxies.headerHint')}>
                  <NativeSelect
                    {...describedBy('address-header')}
                    value={currentHeader}
                    onChange={(e) => setHeader(e.target.value as AddressHeader)}
                  >
                    <option value="x-forwarded-for">X-Forwarded-For</option>
                    <option value="forwarded">{t('settings.proxies.forwarded')}</option>
                  </NativeSelect>
                </Field>
              </div>
              <ProblemAlert error={save.error} />
              <div className="flex justify-end gap-2">
                {dirty && (
                  <Button type="button" variant="ghost" onClick={reset}>
                    {t('common.cancel')}
                  </Button>
                )}
                <Button type="submit" disabled={!dirty || save.isPending}>
                  {t('common.save')}
                </Button>
              </div>
            </form>
          )}
        </QueryState>
      </CardContent>
    </Card>
  )
}

function NodeLimitCard() {
  const { t } = useTranslation()
  const settings = useSettings()
  const [minutes, setMinutes] = useState<string | null>(null)
  const saved = settings.data?.data.node_max_disconnected_seconds
  const current = minutes ?? (saved ? String(saved / 60) : '')
  const save = useSaveSettings(t('settings.nodeLimit.savedHint'), () => setMinutes(null))
  const err = save.error instanceof ApiError ? save.error : undefined
  const fieldError = err?.field('/node_max_disconnected_seconds')
  return (
    <Card>
      <CardHeader>
        <CardTitle>{t('settings.nodeLimit.title')}</CardTitle>
        <CardDescription>{t('settings.nodeLimit.description')}</CardDescription>
      </CardHeader>
      <CardContent>
        <QueryState query={settings} rows={1}>
          {() => (
            <form
              className="grid gap-3"
              onSubmit={(e) => {
                e.preventDefault()
                save.mutate({ node_max_disconnected_seconds: current.trim() ? Math.round(Number(current) * 60) : null })
              }}
            >
              <Field id="node-limit" label={t('settings.nodeLimit.minutes')} hint={t('settings.nodeLimit.hint')} error={fieldError}>
                <Input
                  {...describedBy('node-limit', fieldError)}
                  type="number"
                  inputMode="numeric"
                  min={5}
                  step="any"
                  className="max-w-48 font-mono"
                  placeholder={t('settings.nodeLimit.none')}
                  value={current}
                  onChange={(e) => setMinutes(e.target.value)}
                />
              </Field>
              <ProblemAlert error={save.error} />
              <div className="flex justify-end gap-2">
                {minutes !== null && (
                  <Button type="button" variant="ghost" onClick={() => setMinutes(null)}>
                    {t('common.cancel')}
                  </Button>
                )}
                <Button type="submit" disabled={minutes === null || save.isPending}>
                  {t('common.save')}
                </Button>
              </div>
            </form>
          )}
        </QueryState>
      </CardContent>
    </Card>
  )
}

/** Months of ledger kept when the installation does not choose (`ledger_retention_months`). */
const DEFAULT_RETENTION_MONTHS = 13

/**
 * How many months of usage the ledger keeps. A shorter retention drops the older
 * months within an hour, and they do not come back: the card asks first.
 */
function RetentionCard() {
  const { t } = useTranslation()
  const settings = useSettings()
  const [months, setMonths] = useState<string | null>(null)
  const [confirming, setConfirming] = useState(false)
  const saved = settings.data?.data.ledger_retention_months ?? DEFAULT_RETENTION_MONTHS
  const current = months ?? String(saved)
  const save = useSaveSettings(t('settings.retention.savedHint'), () => setMonths(null))
  const err = save.error instanceof ApiError ? save.error : undefined
  const fieldError = err?.field('/ledger_retention_months')
  const value = Number(current)
  const send = () => save.mutate({ ledger_retention_months: value })
  return (
    <Card>
      <CardHeader>
        <CardTitle>{t('settings.retention.title')}</CardTitle>
        <CardDescription>{t('settings.retention.description')}</CardDescription>
      </CardHeader>
      <CardContent>
        <QueryState query={settings} rows={1}>
          {() => (
            <form
              className="grid gap-3"
              onSubmit={(e) => {
                e.preventDefault()
                if (Number.isInteger(value) && value < saved) setConfirming(true)
                else send()
              }}
            >
              <Field id="ledger-retention" label={t('settings.retention.months')} hint={t('settings.retention.hint')} error={fieldError}>
                <Input
                  {...describedBy('ledger-retention', fieldError)}
                  type="number"
                  inputMode="numeric"
                  min={2}
                  max={120}
                  step={1}
                  className="max-w-48 font-mono"
                  value={current}
                  onChange={(e) => setMonths(e.target.value)}
                />
              </Field>
              <ProblemAlert error={save.error} />
              <div className="flex justify-end gap-2">
                {months !== null && (
                  <Button type="button" variant="ghost" onClick={() => setMonths(null)}>
                    {t('common.cancel')}
                  </Button>
                )}
                <Button type="submit" disabled={months === null || !current.trim() || save.isPending}>
                  {t('common.save')}
                </Button>
              </div>
            </form>
          )}
        </QueryState>
      </CardContent>
      <ConfirmDialog
        open={confirming}
        onOpenChange={setConfirming}
        title={t('settings.retention.confirmTitle')}
        description={t('settings.retention.confirmDescription', { months: value })}
        confirmLabel={t('settings.retention.confirm')}
        onConfirm={() => {
          setConfirming(false)
          send()
        }}
      />
    </Card>
  )
}

function NodesCard() {
  const { t } = useTranslation()
  const fmt = useFormat()
  const nodes = useQuery({
    queryKey: keys.nodes,
    queryFn: () => fetchAll<Node>((cursor) => call(adminApi.GET('/installation/nodes', { params: { query: { limit: 200, cursor } } }))),
    refetchInterval: 15_000,
  })
  const [creating, setCreating] = useState(false)
  const [revoking, setRevoking] = useState<Node | null>(null)
  const [rotating, setRotating] = useState<Node | null>(null)
  const rotate = useAction({
    invalidate: [keys.nodes],
    success: t('settings.nodes.rotationAsked'),
    run: (n: Node) => call(adminApi.POST('/installation/nodes/{node_id}/receipt-key/rotate', { params: { path: { node_id: n.id } } })),
  })
  const revoke = useAction({
    invalidate: [keys.nodes, keys.receiptKeys],
    success: t('settings.nodes.revoked'),
    run: (n: Node) => call(adminApi.DELETE('/installation/nodes/{node_id}', { params: { path: { node_id: n.id } } })),
  })
  return (
    <Card>
      <CardHeader>
        <CardTitle>{t('settings.nodes.title')}</CardTitle>
        <CardDescription>{t('settings.nodes.description')}</CardDescription>
        <CardAction>
          <Button size="sm" onClick={() => setCreating(true)}>
            <Plus aria-hidden />
            {t('settings.nodes.add')}
          </Button>
        </CardAction>
      </CardHeader>
      <CardContent>
        <QueryState query={nodes} rows={2}>
          {(list) =>
            list.length === 0 ? (
              <p className="text-muted-foreground text-sm">{t('settings.nodes.empty')}</p>
            ) : (
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead>{t('settings.nodes.name')}</TableHead>
                    <TableHead>{t('settings.nodes.token')}</TableHead>
                    <TableHead>{t('settings.nodes.lastSeen')}</TableHead>
                    <TableHead>{t('settings.nodes.snapshot')}</TableHead>
                    <TableHead>{t('settings.nodes.receipts')}</TableHead>
                    <TableHead className="w-20">
                      <span className="sr-only">{t('common.actions')}</span>
                    </TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {list.map((n) => (
                    <TableRow key={n.id}>
                      <TableCell className="font-medium">
                        {n.name}
                        {!n.revoked && n.reads_credentials === false && (
                          <StatusBadge tone="warning" className="ml-2" title={t('settings.nodes.noCredentialsHint')}>
                            {t('settings.nodes.noCredentials')}
                          </StatusBadge>
                        )}
                      </TableCell>
                      <TableCell className="font-mono text-xs">{n.prefix}…</TableCell>
                      <TableCell title={fmt.dateTime(n.last_seen_at)}>
                        {n.revoked ? <StatusBadge tone="destructive">{t('settings.nodes.revokedBadge')}</StatusBadge> : fmt.relative(n.last_seen_at)}
                      </TableCell>
                      <TableCell className="font-mono text-xs">{n.applied_snapshot_version ?? '—'}</TableCell>
                      <TableCell>
                        <NodeReceipts node={n} />
                      </TableCell>
                      <TableCell className="text-right whitespace-nowrap">
                        {!n.revoked && n.receipt_key !== undefined && !n.receipt_key_rotation_requested && (
                          <Button variant="ghost" size="icon-sm" aria-label={t('settings.nodes.rotateFor', { name: n.name })} onClick={() => setRotating(n)}>
                            <RotateCw aria-hidden />
                          </Button>
                        )}
                        {!n.revoked && (
                          <Button variant="ghost" size="icon-sm" aria-label={t('settings.nodes.revokeFor', { name: n.name })} onClick={() => setRevoking(n)}>
                            <Ban aria-hidden />
                          </Button>
                        )}
                      </TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            )
          }
        </QueryState>
      </CardContent>
      <CreateNodeDialog open={creating} onOpenChange={setCreating} />
      <ConfirmDialog
        open={revoking !== null}
        onOpenChange={(o) => !o && setRevoking(null)}
        title={t('settings.nodes.revokeTitle', { name: revoking?.name ?? '' })}
        description={t('settings.nodes.revokeDescription')}
        confirmLabel={t('keys.revoke')}
        onConfirm={() => revoking && revoke.mutate(revoking)}
      />
      <ConfirmDialog
        open={rotating !== null}
        onOpenChange={(o) => !o && setRotating(null)}
        title={t('settings.nodes.rotateTitle', { name: rotating?.name ?? '' })}
        description={t('settings.nodes.rotateDescription')}
        confirmLabel={t('settings.nodes.rotate')}
        destructive={false}
        onConfirm={() => rotating && rotate.mutate(rotating)}
      />
    </Card>
  )
}

/** Whether the node signs its receipts (ADR-0061); a revoked node has no key. */
function NodeReceipts({ node }: { node: Node }) {
  const { t } = useTranslation()
  if (node.revoked || node.receipt_key === undefined) return '—'
  const state = node.receipt_key_rotation_requested ? 'rotating' : node.receipt_key ? 'signed' : 'unsigned'
  const tone = { rotating: 'info', signed: 'success', unsigned: 'warning' } as const
  return (
    <StatusBadge tone={tone[state]} title={t(`settings.nodes.receiptHint.${state}`)}>
      {t(`settings.nodes.receiptState.${state}`)}
    </StatusBadge>
  )
}

function CreateNodeDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (o: boolean) => void }) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const idem = useRef(idempotencyKey())
  const [name, setName] = useState('')
  const [token, setToken] = useState<string | null>(null)
  const create = useMutation({
    mutationFn: () =>
      call(
        adminApi.POST('/installation/nodes', {
          params: { header: { 'Idempotency-Key': idem.current } },
          body: { name: name.trim() },
        }),
      ),
    onSuccess: ({ data }) => {
      void queryClient.invalidateQueries({ queryKey: keys.nodes })
      setToken(data.token)
    },
  })
  const close = () => {
    setToken(null)
    setName('')
    create.reset()
    idem.current = idempotencyKey()
    onOpenChange(false)
  }
  const err = create.error instanceof ApiError ? create.error : undefined
  return (
    <Dialog open={open} onOpenChange={(o) => !o && !token && close()}>
      <DialogContent showCloseButton={!token} closeLabel={t('common.close')}>
        <DialogHeader>
          <DialogTitle>{t('settings.nodes.add')}</DialogTitle>
          <DialogDescription>{token ? t('settings.nodes.tokenDescription') : t('settings.nodes.addDescription')}</DialogDescription>
        </DialogHeader>
        {token ? (
          <SecretOnce secret={token} onDone={close}>
            <p className="text-muted-foreground text-xs">{t('settings.nodes.envHint')}</p>
          </SecretOnce>
        ) : (
          <form
            className="grid gap-4"
            onSubmit={(e) => {
              e.preventDefault()
              create.mutate()
            }}
          >
            <Field id="n-name" label={t('settings.nodes.name')} error={err?.field('/name')}>
              <Input {...describedBy('n-name', err?.field('/name'))} required maxLength={200} value={name} onChange={(e) => setName(e.target.value)} />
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

function SigningKeyCard() {
  const { t } = useTranslation()
  const key = useQuery({
    queryKey: keys.signingKey,
    queryFn: async () => (await call(adminApi.GET('/installation/snapshot-signing-key'))).data,
  })
  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <RadioTower aria-hidden className="size-4" />
          {t('settings.signing.title')}
        </CardTitle>
        <CardDescription>{t('settings.signing.description')}</CardDescription>
      </CardHeader>
      <CardContent>
        <QueryState query={key} rows={1}>
          {(k) => (
            <div className="flex items-center gap-2">
              <code className="bg-muted flex-1 overflow-x-auto rounded-md px-2.5 py-2 font-mono text-xs break-all">{k.public_key}</code>
              <CopyButton value={k.public_key} />
            </div>
          )}
        </QueryState>
      </CardContent>
    </Card>
  )
}
