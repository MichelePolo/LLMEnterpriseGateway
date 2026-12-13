import { useMutation, useQueryClient } from '@tanstack/react-query'
import { Copy, Plus, ReceiptText } from 'lucide-react'
import { useRef, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'

import { ApiError, adminApi, call, idempotencyKey, type Schemas } from '@/api/client'
import { keys, useAllDeployments, useOrganizationDetail, usePriceLists, type PriceList } from '@/api/queries'
import { EmptyState } from '@/components/app/empty-state'
import { Field } from '@/components/app/field'
import { ProblemAlert } from '@/components/app/problem-alert'
import { QueryState } from '@/components/app/query-state'
import { StatusBadge } from '@/components/app/status-badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { describedBy } from '@/lib/field'
import { useFormat } from '@/lib/format'
import { useSaveFeedback } from '@/lib/save-feedback'

type PriceEntry = Schemas['PriceEntry']
const PRICE_FIELDS = ['input_per_mtok', 'cached_input_per_mtok', 'cache_write_per_mtok', 'output_per_mtok', 'per_request'] as const
type PriceField = (typeof PRICE_FIELDS)[number]
const DECIMAL = '[0-9]+(\\.[0-9]{1,10})?'

/**
 * State of each list: the newest list in force for a deployment wins, so a list is
 * `current` if it has at least one entry in force, `future` before its date, otherwise
 * `superseded` by newer lists.
 */
// oxlint-disable-next-line react/only-export-components
export function listStates(lists: PriceList[], now = Date.now()): Map<string, 'current' | 'future' | 'superseded'> {
  const byDate = [...lists].sort((a, b) => b.effective_from.localeCompare(a.effective_from) || b.id.localeCompare(a.id))
  const taken = new Set<string>()
  const out = new Map<string, 'current' | 'future' | 'superseded'>()
  for (const l of byDate) {
    if (new Date(l.effective_from).getTime() > now) {
      out.set(l.id, 'future')
      continue
    }
    const fresh = l.entries.filter((e) => !taken.has(e.deployment_id))
    fresh.forEach((e) => taken.add(e.deployment_id))
    out.set(l.id, fresh.length > 0 ? 'current' : 'superseded')
  }
  return out
}

const STATE_TONE = { current: 'success', future: 'info', superseded: 'neutral' } as const

/** Price lists of the organization, under the models (organization administrator). */
export function PriceListsSection({ orgId }: { orgId: string }) {
  const { t } = useTranslation()
  const fmt = useFormat()
  const lists = usePriceLists(orgId)
  const org = useOrganizationDetail(orgId)
  const [open, setOpen] = useState(false)
  const [base, setBase] = useState<PriceList | undefined>()
  const currency = org.data?.settings.currency ?? 'USD'
  const openNew = (from?: PriceList) => {
    setBase(from)
    setOpen(true)
  }

  return (
    <Card>
      <CardHeader className="flex flex-row items-start justify-between gap-4">
        <div className="grid gap-1.5">
          <CardTitle>{t('pricing.title')}</CardTitle>
          <CardDescription>{t('pricing.description', { currency })}</CardDescription>
        </div>
        <Button variant="outline" onClick={() => openNew(undefined)}>
          <Plus aria-hidden />
          {t('pricing.add')}
        </Button>
      </CardHeader>
      <CardContent>
        <QueryState query={lists}>
          {(data) => {
            if (data.length === 0)
              return <EmptyState icon={ReceiptText} title={t('pricing.empty.title')} description={t('pricing.empty.description')} />
            const states = listStates(data)
            return (
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead>{t('pricing.field.name')}</TableHead>
                    <TableHead>{t('pricing.field.effectiveFrom')}</TableHead>
                    <TableHead>{t('pricing.field.entries')}</TableHead>
                    <TableHead>{t('providers.field.status')}</TableHead>
                    <TableHead className="w-10">
                      <span className="sr-only">{t('common.actions')}</span>
                    </TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {data.map((l) => {
                    const state = states.get(l.id) ?? 'superseded'
                    return (
                      <TableRow key={l.id}>
                        <TableCell className="font-medium">{l.name}</TableCell>
                        <TableCell className="whitespace-nowrap">{fmt.dateTime(l.effective_from)}</TableCell>
                        <TableCell className="tabular-nums">{l.entries.length}</TableCell>
                        <TableCell>
                          <StatusBadge tone={STATE_TONE[state]}>{t(`pricing.state.${state}`)}</StatusBadge>
                        </TableCell>
                        <TableCell>
                          <Button variant="ghost" size="icon-sm" onClick={() => openNew(l)} aria-label={t('pricing.copyFrom', { name: l.name })}>
                            <Copy aria-hidden />
                          </Button>
                        </TableCell>
                      </TableRow>
                    )
                  })}
                </TableBody>
              </Table>
            )
          }}
        </QueryState>
      </CardContent>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent className="sm:max-w-4xl" closeLabel={t('common.close')}>
          <DialogHeader>
            <DialogTitle>{t('pricing.form.title')}</DialogTitle>
            <DialogDescription>{t('pricing.form.description', { currency })}</DialogDescription>
          </DialogHeader>
          {open && <PriceListForm orgId={orgId} currency={currency} base={base} onDone={() => setOpen(false)} />}
        </DialogContent>
      </Dialog>
    </Card>
  )
}

/** `YYYY-MM-DDTHH:mm` in local time, for `datetime-local`. */
function localInput(d: Date): string {
  const pad = (n: number) => String(n).padStart(2, '0')
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`
}

function PriceListForm({ orgId, currency, base, onDone }: { orgId: string; currency: string; base?: PriceList; onDone: () => void }) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const saved = useSaveFeedback()
  const idem = useRef(idempotencyKey())
  const deployments = useAllDeployments(orgId)
  const [name, setName] = useState(base ? t('pricing.form.copyName', { name: base.name }) : '')
  const [from, setFrom] = useState(() => localInput(new Date()))
  // Prices typed per deployment; an all-empty row is left out of the list.
  const [prices, setPrices] = useState<Record<string, Partial<Record<PriceField, string>>>>(() =>
    Object.fromEntries(
      (base?.entries ?? []).map((e) => [e.deployment_id, Object.fromEntries(PRICE_FIELDS.map((f) => [f, e[f] ?? '']))]),
    ),
  )
  const set = (dep: string, field: PriceField, value: string) =>
    setPrices((p) => ({ ...p, [dep]: { ...p[dep], [field]: value.replace(',', '.') } }))

  const mutation = useMutation({
    mutationFn: () => {
      const entries: PriceEntry[] = Object.entries(prices)
        .map(([deployment_id, row]) => {
          const e: PriceEntry = { deployment_id, currency }
          for (const f of PRICE_FIELDS) {
            const v = row[f]?.trim()
            if (v) e[f] = v
          }
          return e
        })
        .filter((e) => PRICE_FIELDS.some((f) => e[f] !== undefined))
      return call(
        adminApi.POST('/organizations/{org_id}/price-lists', {
          params: { path: { org_id: orgId }, header: { 'Idempotency-Key': idem.current } },
          body: { name: name.trim(), effective_from: new Date(from).toISOString(), entries },
        }),
      )
    },
    onSuccess: ({ response }) => {
      void queryClient.invalidateQueries({ queryKey: keys.priceLists(orgId) })
      void queryClient.invalidateQueries({ queryKey: keys.organization(orgId) })
      saved(orgId, response, t('pricing.created'))
      onDone()
    },
  })
  const err = mutation.error instanceof ApiError ? mutation.error : undefined
  const submit = (e: FormEvent) => {
    e.preventDefault()
    mutation.mutate()
  }

  return (
    <form className="grid gap-4" onSubmit={submit}>
      <div className="grid gap-4 sm:grid-cols-2">
        <Field id="pl-name" label={t('pricing.field.name')} error={err?.field('/name')}>
          <Input {...describedBy('pl-name', err?.field('/name'))} required maxLength={200} value={name} onChange={(e) => setName(e.target.value)} />
        </Field>
        <Field id="pl-from" label={t('pricing.field.effectiveFrom')} hint={t('pricing.form.effectiveHint')} error={err?.field('/effective_from')}>
          <Input {...describedBy('pl-from', err?.field('/effective_from'))} type="datetime-local" required value={from} onChange={(e) => setFrom(e.target.value)} />
        </Field>
      </div>
      <div className="max-h-[50vh] overflow-auto">
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>{t('pricing.field.deployment')}</TableHead>
              {PRICE_FIELDS.map((f) => (
                <TableHead key={f} className="min-w-24 text-xs">
                  {t(`pricing.price.${f}`)}
                </TableHead>
              ))}
            </TableRow>
          </TableHeader>
          <TableBody>
            {(deployments.data ?? []).map((d) => (
              <TableRow key={d.id}>
                <TableCell>
                  <div className="font-medium">{d.name}</div>
                  <div className="text-muted-foreground text-xs">
                    {d.provider.name} · <span className="font-mono">{d.upstream_model}</span>
                  </div>
                </TableCell>
                {PRICE_FIELDS.map((f) => {
                  return (
                    <TableCell key={f}>
                      <Input
                        aria-label={`${d.name}: ${t(`pricing.price.${f}`)}`}
                        inputMode="decimal"
                        pattern={DECIMAL}
                        className="h-8 font-mono tabular-nums"
                        placeholder="—"
                        value={prices[d.id]?.[f] ?? ''}
                        onChange={(e) => set(d.id, f, e.target.value)}
                      />
                    </TableCell>
                  )
                })}
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </div>
      <p className="text-muted-foreground text-xs">{t('pricing.form.hint', { currency })}</p>
      <ProblemAlert error={mutation.error} />
      <DialogFooter>
        <Button type="button" variant="outline" onClick={onDone}>
          {t('common.cancel')}
        </Button>
        <Button type="submit" disabled={mutation.isPending}>
          {t('pricing.form.submit')}
        </Button>
      </DialogFooter>
    </form>
  )
}
