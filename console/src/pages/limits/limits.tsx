import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Eye, Plus, Trash2 } from 'lucide-react'
import { useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import type { TFunction } from 'i18next'

import { ApiError, adminApi, call, etagOf, type Schemas } from '@/api/client'
import { useOrganizationDetail } from '@/api/queries'
import { Field } from '@/components/app/field'
import { ProblemAlert } from '@/components/app/problem-alert'
import { QueryState } from '@/components/app/query-state'
import { StatusBadge } from '@/components/app/status-badge'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { NativeSelect } from '@/components/ui/native-select'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { describedBy } from '@/lib/field'
import { useFormat } from '@/lib/format'
import { useProblemMessage } from '@/lib/problems'
import { useSaveFeedback } from '@/lib/save-feedback'
import { EffectiveGuardrailsTable } from '@/pages/limits/guardrails'
import { EffectiveLoggingTable } from '@/pages/limits/logging'

export type Limits = Schemas['Limits']
type RateLimit = Schemas['RateLimit']
type Metric = RateLimit['metric']
type Period = Schemas['Budget']['period']
type Effective = Schemas['EffectiveSettings']

const METRICS: Metric[] = ['requests', 'input_tokens', 'output_tokens', 'total_tokens', 'concurrent_requests', 'mcp_calls']
const PERIODS: Period[] = ['day', 'week', 'month']
const WINDOWS = [1, 60, 3600, 86400]
const DECIMAL = '[0-9]+(\\.[0-9]{1,10})?'

/** The level whose limits a dialog edits. */
export type LimitTarget =
  | { level: 'organization'; orgId: string; name: string }
  | { level: 'project'; orgId: string; projectId: string; name: string }
  | { level: 'key'; orgId: string; projectId: string; keyId: string; name: string }

function targetId(t: LimitTarget): string {
  return t.level === 'organization' ? t.orgId : t.level === 'project' ? t.projectId : t.keyId
}

// oxlint-disable-next-line react/only-export-components
export const limitKeys = {
  limits: (t: LimitTarget) => ['org', t.orgId, 'limits', t.level, targetId(t)] as const,
  effective: (org: string, key: string) => ['org', org, 'limits', 'effective', key] as const,
}

/** "per minute", "every 90 seconds"... */
// oxlint-disable-next-line react/only-export-components
export function windowLabel(t: TFunction, seconds: number): string {
  if (seconds === 60) return t('limits.window.minute')
  if (seconds === 3600) return t('limits.window.hour')
  if (seconds === 86400) return t('limits.window.day')
  if (seconds === 1) return t('limits.window.second')
  return t('limits.window.seconds', { count: seconds })
}

/** One line per limit, for tables and cards: "500 USD per month", "60 requests per minute". */
// oxlint-disable-next-line react/only-export-components
export function limitsSummary(t: TFunction, l: Limits | undefined): string[] {
  const out: string[] = []
  if (l?.budget) {
    out.push(
      t('limits.summary.budget', {
        amount: l.budget.amount.amount,
        currency: l.budget.amount.currency,
        period: t(`limits.period.${l.budget.period}`),
      }) + (l.budget.on_exhausted === 'alert_only' ? ` (${t('limits.onExhausted.alert_only')})` : ''),
    )
  }
  for (const r of l?.rate_limits ?? []) {
    out.push(
      r.metric === 'concurrent_requests'
        ? t('limits.summary.concurrent', { limit: r.limit })
        : t('limits.summary.rate', { limit: r.limit, metric: t(`limits.metric.${r.metric}`), window: windowLabel(t, r.window_seconds) }),
    )
  }
  return out
}

/** Share of a budget spent, 0 to 100, from decimal strings. */
// oxlint-disable-next-line react/only-export-components
export function spentPercent(spent: string, amount: string): number {
  const a = Number(amount)
  if (!(a > 0)) return Number(spent) > 0 ? 100 : 0
  return Math.min(100, Math.max(0, (Number(spent) / a) * 100))
}

async function getLimits(t: LimitTarget) {
  switch (t.level) {
    case 'organization':
      return call(adminApi.GET('/organizations/{org_id}/limits', { params: { path: { org_id: t.orgId } } }))
    case 'project':
      return call(
        adminApi.GET('/organizations/{org_id}/projects/{project_id}/limits', {
          params: { path: { org_id: t.orgId, project_id: t.projectId } },
        }),
      )
    case 'key':
      return call(
        adminApi.GET('/organizations/{org_id}/projects/{project_id}/keys/{key_id}/limits', {
          params: { path: { org_id: t.orgId, project_id: t.projectId, key_id: t.keyId } },
        }),
      )
  }
}

async function putLimits(t: LimitTarget, body: Limits, ifMatch: string) {
  const header = { 'If-Match': ifMatch }
  switch (t.level) {
    case 'organization':
      return call(adminApi.PUT('/organizations/{org_id}/limits', { params: { path: { org_id: t.orgId }, header }, body }))
    case 'project':
      return call(
        adminApi.PUT('/organizations/{org_id}/projects/{project_id}/limits', {
          params: { path: { org_id: t.orgId, project_id: t.projectId }, header },
          body,
        }),
      )
    case 'key':
      return call(
        adminApi.PUT('/organizations/{org_id}/projects/{project_id}/keys/{key_id}/limits', {
          params: { path: { org_id: t.orgId, project_id: t.projectId, key_id: t.keyId }, header },
          body,
        }),
      )
  }
}

/** Limits set on a level, for summaries. */
// oxlint-disable-next-line react/only-export-components
export function useLimits(target: LimitTarget, enabled = true) {
  return useQuery({
    queryKey: limitKeys.limits(target),
    enabled,
    queryFn: async () => (await getLimits(target)).data,
  })
}

/** Dialog to edit the budget and rate limits of one level, with a preview before saving. */
export function LimitsDialog({ target, open, onOpenChange }: { target: LimitTarget; open: boolean; onOpenChange: (o: boolean) => void }) {
  const { t } = useTranslation()
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-3xl" closeLabel={t('common.close')}>
        <DialogHeader>
          <DialogTitle>{t('limits.dialog.title', { name: target.name })}</DialogTitle>
          <DialogDescription>{t(`limits.dialog.description.${target.level}`)}</DialogDescription>
        </DialogHeader>
        {open && <LimitsLoader target={target} onDone={() => onOpenChange(false)} />}
      </DialogContent>
    </Dialog>
  )
}

function LimitsLoader({ target, onDone }: { target: LimitTarget; onDone: () => void }) {
  const current = useQuery({ queryKey: [...limitKeys.limits(target), 'edit'], queryFn: () => getLimits(target), gcTime: 0 })
  const org = useOrganizationDetail(target.orgId)
  return (
    <QueryState query={current} rows={4}>
      {({ data, response }) => (
        <LimitsForm target={target} initial={data} etag={etagOf(response)} currency={org.data?.settings.currency ?? 'USD'} onDone={onDone} />
      )}
    </QueryState>
  )
}

type Row = { metric: Metric; limit: string; window: number }

function LimitsForm({
  target,
  initial,
  etag,
  currency,
  onDone,
}: {
  target: LimitTarget
  initial: Limits
  etag: string
  currency: string
  onDone: () => void
}) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const saved = useSaveFeedback()
  const [hasBudget, setHasBudget] = useState(Boolean(initial.budget))
  const [amount, setAmount] = useState(initial.budget?.amount.amount ?? '')
  const [period, setPeriod] = useState<Period>(initial.budget?.period ?? 'month')
  const [block, setBlock] = useState((initial.budget?.on_exhausted ?? 'block') === 'block')
  const [thresholds, setThresholds] = useState((initial.budget?.alert_thresholds ?? [80, 100]).join(', '))
  const [rows, setRows] = useState<Row[]>(
    (initial.rate_limits ?? []).map((r) => ({ metric: r.metric, limit: String(r.limit), window: r.window_seconds })),
  )

  const body = (): Limits => ({
    budget: hasBudget
      ? {
          amount: { amount: amount.trim().replace(',', '.'), currency },
          period,
          on_exhausted: block ? 'block' : 'alert_only',
          alert_thresholds: thresholds
            .split(/[,\s]+/)
            .filter(Boolean)
            .map(Number),
        }
      : null,
    rate_limits: rows.map((r) => ({
      metric: r.metric,
      limit: Number(r.limit),
      window_seconds: r.metric === 'concurrent_requests' ? 1 : r.window,
    })),
  })

  const preview = useMutation({
    mutationFn: async () =>
      (
        await call(
          adminApi.POST('/organizations/{org_id}/settings-previews', {
            params: { path: { org_id: target.orgId } },
            body: { level: target.level, id: targetId(target), limits: body() },
          }),
        )
      ).data,
  })
  const save = useMutation({
    mutationFn: () => putLimits(target, body(), etag),
    onSuccess: ({ response }) => {
      void queryClient.invalidateQueries({ queryKey: ['org', target.orgId, 'limits'] })
      saved(target.orgId, response, t('limits.saved'))
      onDone()
    },
  })
  const err = save.error instanceof ApiError ? save.error : undefined
  const submit = (e: FormEvent) => {
    e.preventDefault()
    save.mutate()
  }
  const setRow = (i: number, patch: Partial<Row>) => setRows((rs) => rs.map((r, j) => (j === i ? { ...r, ...patch } : r)))

  return (
    <form className="grid gap-5" onSubmit={submit} onChange={() => preview.reset()}>
      <fieldset className="grid gap-3">
        <div className="flex items-center gap-2">
          <Checkbox id="lim-budget" checked={hasBudget} onCheckedChange={(v) => setHasBudget(v === true)} />
          <Label htmlFor="lim-budget">{t('limits.budget.enable')}</Label>
        </div>
        {hasBudget && (
          <div className="grid gap-4 sm:grid-cols-3">
            <Field id="lim-amount" label={t('limits.budget.amount', { currency })} error={err?.field('/budget/amount/amount')}>
              <Input
                {...describedBy('lim-amount', err?.field('/budget/amount/amount'))}
                required
                inputMode="decimal"
                pattern={DECIMAL}
                className="font-mono tabular-nums"
                value={amount}
                onChange={(e) => setAmount(e.target.value)}
              />
            </Field>
            <Field id="lim-period" label={t('limits.budget.period')}>
              <NativeSelect id="lim-period" value={period} onChange={(e) => setPeriod(e.target.value as Period)}>
                {PERIODS.map((p) => (
                  <option key={p} value={p}>
                    {t(`limits.periodName.${p}`)}
                  </option>
                ))}
              </NativeSelect>
            </Field>
            <Field id="lim-thresholds" label={t('limits.budget.thresholds')} hint={t('limits.budget.thresholdsHint')} error={err?.field('/budget/alert_thresholds')}>
              <Input
                {...describedBy('lim-thresholds', err?.field('/budget/alert_thresholds'))}
                value={thresholds}
                onChange={(e) => setThresholds(e.target.value)}
              />
            </Field>
            <div className="flex items-center gap-2 sm:col-span-3">
              <Checkbox id="lim-block" checked={block} onCheckedChange={(v) => setBlock(v === true)} />
              <Label htmlFor="lim-block">{t('limits.budget.block')}</Label>
            </div>
          </div>
        )}
      </fieldset>

      <fieldset className="grid gap-2">
        <legend className="mb-2 text-sm font-medium">{t('limits.rate.title')}</legend>
        {rows.length === 0 && <p className="text-muted-foreground text-sm">{t('limits.rate.none')}</p>}
        {rows.map((r, i) => (
          <div key={i} className="grid grid-cols-[1fr_8rem_9rem_auto] items-end gap-2">
            <NativeSelect aria-label={t('limits.rate.metric')} value={r.metric} onChange={(e) => setRow(i, { metric: e.target.value as Metric })}>
              {METRICS.map((m) => (
                <option key={m} value={m}>
                  {t(`limits.metricName.${m}`)}
                </option>
              ))}
            </NativeSelect>
            <Input
              aria-label={t('limits.rate.limit')}
              aria-invalid={err?.field(`/rate_limits/${i}/limit`) ? true : undefined}
              type="number"
              min={0}
              required
              className="tabular-nums"
              value={r.limit}
              onChange={(e) => setRow(i, { limit: e.target.value })}
            />
            <NativeSelect
              aria-label={t('limits.rate.window')}
              disabled={r.metric === 'concurrent_requests'}
              value={r.window}
              onChange={(e) => setRow(i, { window: Number(e.target.value) })}
            >
              {[...new Set([...WINDOWS, r.window])].map((w) => (
                <option key={w} value={w}>
                  {windowLabel(t, w)}
                </option>
              ))}
            </NativeSelect>
            <Button type="button" variant="ghost" size="icon" aria-label={t('limits.rate.remove')} onClick={() => setRows((rs) => rs.filter((_, j) => j !== i))}>
              <Trash2 aria-hidden />
            </Button>
          </div>
        ))}
        <div>
          <Button type="button" variant="outline" size="sm" onClick={() => setRows((rs) => [...rs, { metric: 'requests', limit: '60', window: 60 }])}>
            <Plus aria-hidden />
            {t('limits.rate.add')}
          </Button>
        </div>
      </fieldset>

      <p className="text-muted-foreground text-xs">{t(`limits.dialog.cascade.${target.level}`)}</p>
      {preview.data && <PreviewResult preview={preview.data} />}
      <ProblemAlert error={save.error ?? preview.error} />
      <DialogFooter>
        <Button type="button" variant="outline" onClick={onDone}>
          {t('common.cancel')}
        </Button>
        <Button type="button" variant="secondary" disabled={preview.isPending} onClick={() => preview.mutate()}>
          <Eye aria-hidden />
          {t('limits.preview.button')}
        </Button>
        <Button type="submit" disabled={save.isPending}>
          {t('common.save')}
        </Button>
      </DialogFooter>
    </form>
  )
}

function PreviewResult({ preview }: { preview: Schemas['SettingsPreview'] }) {
  const { t } = useTranslation()
  const message = useProblemMessage()
  return (
    <div className="bg-muted/50 grid gap-2 rounded-md border p-3 text-sm" aria-live="polite">
      <div className="flex items-center gap-2">
        <StatusBadge tone={preview.valid ? 'success' : 'destructive'}>{preview.valid ? t('limits.preview.valid') : t('limits.preview.invalid')}</StatusBadge>
        {preview.problems?.map((p) => (
          <span key={p.code} className="text-destructive">
            {message(new ApiError(p.status, p))}
          </span>
        ))}
      </div>
      {preview.affected.length > 0 && (
        <ul className="grid gap-1">
          {preview.affected.map((a) => (
            <li key={`${a.level}:${a.id}`}>
              <span className="font-medium">{t(`limits.level.${a.level}`)}</span> <span className="text-muted-foreground font-mono text-xs">{a.id}</span>:{' '}
              {effectiveLines(t, a.after).join(' · ') || t('limits.none')}
            </li>
          ))}
        </ul>
      )}
    </div>
  )
}

function effectiveLines(t: TFunction, e: Effective): string[] {
  return [
    ...e.limits.budgets.map(
      (b) => `${limitsSummary(t, { budget: b })[0]} (${t(`limits.level.${b.source.level}`)})`,
    ),
    ...e.limits.rate_limits.map((r) => `${limitsSummary(t, { rate_limits: [r] })[0]} (${t(`limits.level.${r.source.level}`)})`),
  ]
}

/** What the nodes apply to a key: every level with its spend so far. */
export function EffectiveSettingsDialog({
  orgId,
  projectId,
  keyId,
  name,
  open,
  onOpenChange,
}: {
  orgId: string
  projectId: string
  keyId: string
  name: string
  open: boolean
  onOpenChange: (o: boolean) => void
}) {
  const { t } = useTranslation()
  const fmt = useFormat()
  const effective = useQuery({
    queryKey: limitKeys.effective(orgId, keyId),
    enabled: open,
    queryFn: async () =>
      (
        await call(
          adminApi.GET('/organizations/{org_id}/projects/{project_id}/keys/{key_id}/effective-settings', {
            params: { path: { org_id: orgId, project_id: projectId, key_id: keyId } },
          }),
        )
      ).data,
  })
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-2xl" closeLabel={t('common.close')}>
        <DialogHeader>
          <DialogTitle>{t('limits.effective.title', { name })}</DialogTitle>
          <DialogDescription>{t('limits.effective.description')}</DialogDescription>
        </DialogHeader>
        <QueryState query={effective} rows={3}>
          {(e) => (
            <div className="grid gap-4">
              {e.limits.budgets.length === 0 && e.limits.rate_limits.length === 0 && (
                <p className="text-muted-foreground text-sm">{t('limits.effective.none')}</p>
              )}
                {e.limits.budgets.map((b) => {
                  const pct = spentPercent(b.spent.amount, b.amount.amount)
                  const tone = pct >= 100 ? 'bg-destructive' : pct >= 80 ? 'bg-warning' : 'bg-primary'
                  return (
                    <div key={`${b.source.level}:${b.period}`} className="grid gap-1.5">
                      <div className="flex items-baseline justify-between gap-2 text-sm">
                        <span className="font-medium">
                          {t('limits.effective.budget', { level: t(`limits.level.${b.source.level}`), period: t(`limits.periodName.${b.period}`) })}
                        </span>
                        <span className="tabular-nums">
                          {t('limits.effective.spent', { spent: b.spent.amount, amount: b.amount.amount, currency: b.amount.currency })}
                        </span>
                      </div>
                      <div
                        className="bg-muted h-2 overflow-hidden rounded-full"
                        role="progressbar"
                        aria-valuemin={0}
                        aria-valuemax={100}
                        aria-valuenow={Math.round(pct)}
                        aria-label={t('limits.effective.budget', { level: t(`limits.level.${b.source.level}`), period: t(`limits.periodName.${b.period}`) })}
                      >
                        <div className={`${tone} h-full`} style={{ width: `${pct}%` }} />
                      </div>
                      <p className="text-muted-foreground text-xs">
                        {t('limits.effective.since', { date: fmt.dateTime(b.period_start) })}
                        {b.on_exhausted === 'alert_only' && ` · ${t('limits.onExhausted.alert_only')}`}
                      </p>
                    </div>
                  )
                })}
                {e.limits.rate_limits.length > 0 && (
                  <Table>
                    <TableHeader>
                      <TableRow>
                        <TableHead>{t('limits.rate.title')}</TableHead>
                        <TableHead>{t('limits.effective.source')}</TableHead>
                      </TableRow>
                    </TableHeader>
                    <TableBody>
                      {e.limits.rate_limits.map((r) => (
                        <TableRow key={`${r.source.level}:${r.metric}:${r.window_seconds}`}>
                          <TableCell>{limitsSummary(t, { rate_limits: [r] })[0]}</TableCell>
                          <TableCell>{t(`limits.level.${r.source.level}`)}</TableCell>
                        </TableRow>
                      ))}
                    </TableBody>
                  </Table>
                )}
              <EffectiveLoggingTable logging={e.logging} />
              {e.guardrails && <EffectiveGuardrailsTable title={t('guardrails.title')} rules={e.guardrails} />}
              <p className="text-muted-foreground text-xs">{t('limits.effective.note')}</p>
            </div>
          )}
        </QueryState>
      </DialogContent>
    </Dialog>
  )
}
