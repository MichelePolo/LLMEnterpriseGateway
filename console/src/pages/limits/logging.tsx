import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Eye } from 'lucide-react'
import { useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import type { TFunction } from 'i18next'

import { ApiError, adminApi, call, etagOf, type Schemas } from '@/api/client'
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
import { useProblemMessage } from '@/lib/problems'
import { useSaveFeedback } from '@/lib/save-feedback'
import type { LimitTarget } from '@/pages/limits/limits'

export type LoggingPolicy = Schemas['LoggingPolicy']
type EffectiveLogging = Schemas['EffectiveLoggingPolicy']
type Mode = Schemas['LoggingMode']
type Param = NonNullable<LoggingPolicy['locked']>[number]

const MODES: Mode[] = ['full', 'sampled', 'metadata_only']
const PARAMS: Param[] = ['mode', 'sample_percent', 'retention_days', 'redaction']

function targetId(t: LimitTarget): string {
  return t.level === 'organization' ? t.orgId : t.level === 'project' ? t.projectId : t.keyId
}

// oxlint-disable-next-line react/only-export-components
export const loggingKeys = {
  policy: (t: LimitTarget) => ['org', t.orgId, 'logging', t.level, targetId(t)] as const,
}

/** "Sampled 5% · 30 days · redaction on": what a resolved policy does. */
// oxlint-disable-next-line react/only-export-components
export function effectiveLoggingSummary(t: TFunction, p: Pick<EffectiveLogging, 'mode' | 'sample_percent' | 'retention_days' | 'redaction'>): string {
  if (p.mode === 'metadata_only') return t('logging.mode.metadata_only')
  const mode = p.mode === 'sampled' ? t('logging.summary.sampled', { percent: p.sample_percent }) : t('logging.mode.full')
  return [
    mode,
    t('logging.summary.days', { count: p.retention_days }),
    p.redaction ? t('logging.summary.redactionOn') : t('logging.summary.redactionOff'),
  ].join(' · ')
}

/** What one level sets, for cards and menus: only the values it sets itself. */
// oxlint-disable-next-line react/only-export-components
export function loggingPolicySummary(t: TFunction, p: LoggingPolicy | undefined): string {
  const out: string[] = []
  if (p?.mode)
    out.push(p.mode === 'sampled' && p.sample_percent !== undefined ? t('logging.summary.sampled', { percent: p.sample_percent }) : t(`logging.mode.${p.mode}`))
  else if (p?.sample_percent !== undefined) out.push(t('logging.summary.share', { percent: p.sample_percent }))
  if (p?.retention_days !== undefined) out.push(t('logging.summary.days', { count: p.retention_days }))
  if (p?.redaction !== undefined) out.push(p.redaction ? t('logging.summary.redactionOn') : t('logging.summary.redactionOff'))
  if (p?.locked?.length)
    out.push(
      t('logging.summary.locked', {
        params: p.locked.map((l) => t(`logging.param.${l}`)).join(', '),
      }),
    )
  return out.join(' · ')
}

async function getPolicy(t: LimitTarget) {
  switch (t.level) {
    case 'organization':
      return call(
        adminApi.GET('/organizations/{org_id}/logging-policy', {
          params: { path: { org_id: t.orgId } },
        }),
      )
    case 'project':
      return call(
        adminApi.GET('/organizations/{org_id}/projects/{project_id}/logging-policy', {
          params: { path: { org_id: t.orgId, project_id: t.projectId } },
        }),
      )
    case 'key':
      return call(
        adminApi.GET('/organizations/{org_id}/projects/{project_id}/keys/{key_id}/logging-policy', {
          params: {
            path: {
              org_id: t.orgId,
              project_id: t.projectId,
              key_id: t.keyId,
            },
          },
        }),
      )
  }
}

async function putPolicy(t: LimitTarget, body: LoggingPolicy, ifMatch: string) {
  const header = { 'If-Match': ifMatch }
  switch (t.level) {
    case 'organization':
      return call(
        adminApi.PUT('/organizations/{org_id}/logging-policy', {
          params: { path: { org_id: t.orgId }, header },
          body,
        }),
      )
    case 'project':
      return call(
        adminApi.PUT('/organizations/{org_id}/projects/{project_id}/logging-policy', {
          params: {
            path: { org_id: t.orgId, project_id: t.projectId },
            header,
          },
          body,
        }),
      )
    case 'key':
      return call(
        adminApi.PUT('/organizations/{org_id}/projects/{project_id}/keys/{key_id}/logging-policy', {
          params: {
            path: {
              org_id: t.orgId,
              project_id: t.projectId,
              key_id: t.keyId,
            },
            header,
          },
          body,
        }),
      )
  }
}

/** Logging policy set on a level, for summaries. */
// oxlint-disable-next-line react/only-export-components
export function useLoggingPolicy(target: LimitTarget, enabled = true) {
  return useQuery({
    queryKey: loggingKeys.policy(target),
    enabled,
    queryFn: async () => (await getPolicy(target)).data,
  })
}

/** Dialog to edit the payload logging policy of one level, with a preview before saving. */
export function LoggingPolicyDialog({ target, open, onOpenChange }: { target: LimitTarget; open: boolean; onOpenChange: (o: boolean) => void }) {
  const { t } = useTranslation()
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-2xl" closeLabel={t('common.close')}>
        <DialogHeader>
          <DialogTitle>{t('logging.dialog.title', { name: target.name })}</DialogTitle>
          <DialogDescription>{t(`logging.dialog.description.${target.level}`)}</DialogDescription>
        </DialogHeader>
        {open && <PolicyLoader target={target} onDone={() => onOpenChange(false)} />}
      </DialogContent>
    </Dialog>
  )
}

function PolicyLoader({ target, onDone }: { target: LimitTarget; onDone: () => void }) {
  const current = useQuery({
    queryKey: [...loggingKeys.policy(target), 'edit'],
    queryFn: () => getPolicy(target),
    gcTime: 0,
  })
  return (
    <QueryState query={current} rows={4}>
      {({ data, response }) => <PolicyForm target={target} initial={data} etag={etagOf(response)} onDone={onDone} />}
    </QueryState>
  )
}

function PolicyForm({ target, initial, etag, onDone }: { target: LimitTarget; initial: LoggingPolicy; etag: string; onDone: () => void }) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const saved = useSaveFeedback()
  const isOrg = target.level === 'organization'
  const [mode, setMode] = useState<Mode | ''>(initial.mode ?? '')
  const [sample, setSample] = useState(initial.sample_percent === undefined ? '' : String(initial.sample_percent))
  const [retention, setRetention] = useState(initial.retention_days === undefined ? '' : String(initial.retention_days))
  const [redaction, setRedaction] = useState<'' | 'on' | 'off'>(initial.redaction === undefined ? '' : initial.redaction ? 'on' : 'off')
  const [locked, setLocked] = useState<Param[]>(initial.locked ?? [])

  const body = (): LoggingPolicy => ({
    ...(mode && { mode }),
    ...(sample.trim() !== '' && {
      sample_percent: Number(sample.replace(',', '.')),
    }),
    ...(retention.trim() !== '' && { retention_days: Number(retention) }),
    ...(redaction && { redaction: redaction === 'on' }),
    ...(isOrg && locked.length > 0 && { locked }),
  })
  const inherit = isOrg ? t('logging.form.default') : t('logging.form.inherit')

  const preview = useMutation({
    mutationFn: async () =>
      (
        await call(
          adminApi.POST('/organizations/{org_id}/settings-previews', {
            params: { path: { org_id: target.orgId } },
            body: {
              level: target.level,
              id: targetId(target),
              logging_policy: body(),
            },
          }),
        )
      ).data,
  })
  const save = useMutation({
    mutationFn: () => putPolicy(target, body(), etag),
    onSuccess: ({ response }) => {
      void queryClient.invalidateQueries({
        queryKey: ['org', target.orgId, 'logging'],
      })
      void queryClient.invalidateQueries({
        queryKey: ['org', target.orgId, 'limits', 'effective'],
      })
      saved(target.orgId, response, t('logging.saved'))
      onDone()
    },
  })
  const err = save.error instanceof ApiError ? save.error : undefined
  const submit = (e: FormEvent) => {
    e.preventDefault()
    save.mutate()
  }

  return (
    <form className="grid gap-5" onSubmit={submit} onChange={() => preview.reset()}>
      <div className="grid gap-4 sm:grid-cols-2">
        <Field id="log-mode" label={t('logging.param.mode')} error={err?.field('/mode')}>
          <NativeSelect {...describedBy('log-mode', err?.field('/mode'))} value={mode} onChange={(e) => setMode(e.target.value as Mode | '')}>
            <option value="">{inherit}</option>
            {MODES.map((m) => (
              <option key={m} value={m}>
                {t(`logging.mode.${m}`)}
              </option>
            ))}
          </NativeSelect>
        </Field>
        <Field id="log-sample" label={t('logging.param.sample_percent')} hint={t('logging.form.sampleHint')} error={err?.field('/sample_percent')}>
          <Input
            {...describedBy('log-sample', err?.field('/sample_percent'))}
            type="number"
            min={0}
            max={100}
            step="any"
            placeholder={inherit}
            className="tabular-nums"
            value={sample}
            onChange={(e) => setSample(e.target.value)}
          />
        </Field>
        <Field id="log-retention" label={t('logging.param.retention_days')} error={err?.field('/retention_days')}>
          <Input
            {...describedBy('log-retention', err?.field('/retention_days'))}
            type="number"
            min={1}
            max={3650}
            placeholder={inherit}
            className="tabular-nums"
            value={retention}
            onChange={(e) => setRetention(e.target.value)}
          />
        </Field>
        <Field id="log-redaction" label={t('logging.param.redaction')} hint={t('logging.form.redactionHint')} error={err?.field('/redaction')}>
          <NativeSelect
            {...describedBy('log-redaction', err?.field('/redaction'))}
            value={redaction}
            onChange={(e) => setRedaction(e.target.value as '' | 'on' | 'off')}
          >
            <option value="">{inherit}</option>
            <option value="on">{t('logging.form.on')}</option>
            <option value="off">{t('logging.form.off')}</option>
          </NativeSelect>
        </Field>
      </div>
      {isOrg && (
        <fieldset className="grid gap-2">
          <legend className="mb-1 text-sm font-medium">{t('logging.form.locked')}</legend>
          <p className="text-muted-foreground text-xs">{t('logging.form.lockedHint')}</p>
          <div className="flex flex-wrap gap-4">
            {PARAMS.map((p) => (
              <div key={p} className="flex items-center gap-2">
                <Checkbox
                  id={`log-lock-${p}`}
                  checked={locked.includes(p)}
                  onCheckedChange={(v) => setLocked((ls) => (v === true ? [...ls, p] : ls.filter((l) => l !== p)))}
                />
                <Label htmlFor={`log-lock-${p}`}>{t(`logging.param.${p}`)}</Label>
              </div>
            ))}
          </div>
        </fieldset>
      )}
      <p className="text-muted-foreground text-xs">{t(`logging.dialog.cascade.${target.level}`)}</p>
      {preview.data && <LoggingPreview preview={preview.data} />}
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

function LoggingPreview({ preview }: { preview: Schemas['SettingsPreview'] }) {
  const { t } = useTranslation()
  const message = useProblemMessage()
  return (
    <div className="bg-muted/50 grid gap-2 rounded-md border p-3 text-sm" aria-live="polite">
      <div className="flex flex-wrap items-center gap-2">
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
              {effectiveLoggingSummary(t, a.after.logging)}
            </li>
          ))}
        </ul>
      )}
    </div>
  )
}

/** The resolved policy of a key, parameter by parameter with the level that decides it. */
export function EffectiveLoggingTable({ logging }: { logging: EffectiveLogging }) {
  const { t } = useTranslation()
  const value = (p: Param): string => {
    switch (p) {
      case 'mode':
        return t(`logging.mode.${logging.mode}`)
      case 'sample_percent':
        return logging.mode === 'sampled' ? `${logging.sample_percent}%` : t('logging.form.notApplicable')
      case 'retention_days':
        return logging.mode === 'metadata_only' ? t('logging.form.notApplicable') : t('logging.summary.days', { count: logging.retention_days })
      case 'redaction':
        return logging.redaction ? t('logging.form.on') : t('logging.form.off')
    }
  }
  return (
    <div className="grid gap-2">
      <h3 className="text-sm font-medium">{t('logging.title')}</h3>
      <Table>
        <TableHeader>
          <TableRow>
            <TableHead>{t('logging.effective.param')}</TableHead>
            <TableHead>{t('logging.effective.value')}</TableHead>
            <TableHead>{t('limits.effective.source')}</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {PARAMS.map((p) => {
            const src = logging.sources[p]
            return (
              <TableRow key={p}>
                <TableCell>
                  {t(`logging.param.${p}`)}
                  {logging.locked?.includes(p) && <span className="text-muted-foreground"> · {t('logging.effective.lockedTag')}</span>}
                </TableCell>
                <TableCell>{value(p)}</TableCell>
                <TableCell>{src ? t(`logging.source.${src.level}`) : t('logging.source.default')}</TableCell>
              </TableRow>
            )
          })}
        </TableBody>
      </Table>
    </div>
  )
}
