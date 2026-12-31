import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Plus, Trash2 } from 'lucide-react'
import { useRef, useState, type FormEvent, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import type { TFunction } from 'i18next'

import { ApiError, adminApi, call, etagOf, type Schemas } from '@/api/client'
import { Field } from '@/components/app/field'
import { ProblemAlert } from '@/components/app/problem-alert'
import { QueryState } from '@/components/app/query-state'
import { StatusBadge, type StatusTone } from '@/components/app/status-badge'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { NativeSelect } from '@/components/ui/native-select'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { Textarea } from '@/components/ui/textarea'
import { describedBy } from '@/lib/field'
import { useSaveFeedback } from '@/lib/save-feedback'
import type { LimitTarget } from '@/pages/limits/limits'

type Rule = Schemas['GuardrailRule']
type Check = Schemas['GuardrailCheck']
type Effective = Schemas['EffectiveGuardrail']
type Report = Schemas['GuardrailReport']
type Action = Rule['action']
type Detector = Extract<Check, { type: 'detectors' }>['detectors'][number]

const ACTIONS: Action[] = ['flag', 'local', 'block']
const DETECTORS: Detector[] = ['secret', 'email', 'iban', 'card', 'phone']
const KINDS = ['detectors', 'pattern', 'deny', 'allow'] as const
type Kind = (typeof KINDS)[number]
const MAX_RULES = 32
const ACTION_TONE: Record<Action, StatusTone> = { flag: 'info', local: 'warning', block: 'destructive' }

/** A rule being edited: every kind of check keeps its value while the user tries another. */
type Row = {
  id: number
  name: string
  kind: Kind
  detectors: Detector[]
  pattern: string
  tools: string
  request: boolean
  response: boolean
  action: Action
}

const EMPTY: Omit<Row, 'id'> = { name: '', kind: 'detectors', detectors: [], pattern: '', tools: '', request: true, response: false, action: 'flag' }

// oxlint-disable-next-line react/only-export-components
export function toRow(r: Rule, id: number): Row {
  const c = r.check
  const base = { ...EMPTY, id, name: r.name, action: r.action, request: r.on.includes('request'), response: r.on.includes('response') }
  if (c.type === 'detectors') return { ...base, kind: 'detectors', detectors: c.detectors }
  if (c.type === 'pattern') return { ...base, kind: 'pattern', pattern: c.pattern }
  if ('deny' in c) return { ...base, kind: 'deny', tools: c.deny.join('\n') }
  return { ...base, kind: 'allow', tools: c.allow.join('\n') }
}

// oxlint-disable-next-line react/only-export-components
export function toRule(r: Row): Rule {
  const tools = [...new Set(r.tools.split(/\s+/).filter(Boolean))]
  const check: Check =
    r.kind === 'detectors'
      ? { type: 'detectors', detectors: r.detectors }
      : r.kind === 'pattern'
        ? { type: 'pattern', pattern: r.pattern }
        : r.kind === 'deny'
          ? { type: 'tools', deny: tools }
          : { type: 'tools', allow: tools }
  const on: Rule['on'] = [...(r.request ? (['request'] as const) : []), ...(r.response ? (['response'] as const) : [])]
  return { name: r.name.trim(), check, on, action: r.action }
}

/** What a rule looks for: "Email, IBAN", the pattern, "Forbidden tools: Bash". */
// oxlint-disable-next-line react/only-export-components
export function checkSummary(t: TFunction, c: Check): string {
  if (c.type === 'detectors') return c.detectors.map((d) => t(`guardrails.detector.${d}`)).join(', ')
  if (c.type === 'pattern') return c.pattern
  return 'deny' in c ? t('guardrails.summary.deny', { tools: c.deny.join(', ') }) : t('guardrails.summary.allow', { tools: c.allow.join(', ') })
}

function targetId(t: LimitTarget): string {
  return t.level === 'organization' ? t.orgId : t.level === 'project' ? t.projectId : t.keyId
}

// oxlint-disable-next-line react/only-export-components
export const guardrailKeys = {
  rules: (t: LimitTarget) => ['org', t.orgId, 'guardrails', t.level, targetId(t)] as const,
}

async function getRules(t: LimitTarget) {
  switch (t.level) {
    case 'organization':
      return call(adminApi.GET('/organizations/{org_id}/guardrails', { params: { path: { org_id: t.orgId } } }))
    case 'project':
      return call(
        adminApi.GET('/organizations/{org_id}/projects/{project_id}/guardrails', {
          params: { path: { org_id: t.orgId, project_id: t.projectId } },
        }),
      )
    case 'key':
      return call(
        adminApi.GET('/organizations/{org_id}/projects/{project_id}/keys/{key_id}/guardrails', {
          params: { path: { org_id: t.orgId, project_id: t.projectId, key_id: t.keyId } },
        }),
      )
  }
}

async function putRules(t: LimitTarget, body: Schemas['GuardrailsInput'], ifMatch: string) {
  const header = { 'If-Match': ifMatch }
  switch (t.level) {
    case 'organization':
      return call(adminApi.PUT('/organizations/{org_id}/guardrails', { params: { path: { org_id: t.orgId }, header }, body }))
    case 'project':
      return call(
        adminApi.PUT('/organizations/{org_id}/projects/{project_id}/guardrails', {
          params: { path: { org_id: t.orgId, project_id: t.projectId }, header },
          body,
        }),
      )
    case 'key':
      return call(
        adminApi.PUT('/organizations/{org_id}/projects/{project_id}/keys/{key_id}/guardrails', {
          params: { path: { org_id: t.orgId, project_id: t.projectId, key_id: t.keyId }, header },
          body,
        }),
      )
  }
}

/** Rules set on a level, for summaries. */
// oxlint-disable-next-line react/only-export-components
export function useGuardrails(target: LimitTarget, enabled = true) {
  return useQuery({
    queryKey: guardrailKeys.rules(target),
    enabled,
    queryFn: async () => (await getRules(target)).data,
  })
}

/** Dialog to edit the content rules of one level. The rules of the levels above are shown, not edited. */
export function GuardrailsDialog({ target, open, onOpenChange }: { target: LimitTarget; open: boolean; onOpenChange: (o: boolean) => void }) {
  const { t } = useTranslation()
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-h-[90dvh] overflow-y-auto sm:max-w-3xl" closeLabel={t('common.close')}>
        <DialogHeader>
          <DialogTitle>{t('guardrails.dialog.title', { name: target.name })}</DialogTitle>
          <DialogDescription>{t(`guardrails.dialog.description.${target.level}`)}</DialogDescription>
        </DialogHeader>
        {open && <RulesLoader target={target} onDone={() => onOpenChange(false)} />}
      </DialogContent>
    </Dialog>
  )
}

function RulesLoader({ target, onDone }: { target: LimitTarget; onDone: () => void }) {
  const current = useQuery({ queryKey: [...guardrailKeys.rules(target), 'edit'], queryFn: () => getRules(target), gcTime: 0 })
  return (
    <QueryState query={current} rows={4}>
      {({ data, response }) => <RulesForm target={target} initial={data} etag={etagOf(response)} onDone={onDone} />}
    </QueryState>
  )
}

function RulesForm({ target, initial, etag, onDone }: { target: LimitTarget; initial: Schemas['Guardrails']; etag: string; onDone: () => void }) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const saved = useSaveFeedback()
  const [rows, setRows] = useState<Row[]>(() => initial.rules.map(toRow))
  const nextId = useRef(initial.rules.length)

  const save = useMutation({
    mutationFn: () => putRules(target, { rules: rows.map(toRule) }, etag),
    onSuccess: ({ response }) => {
      void queryClient.invalidateQueries({ queryKey: ['org', target.orgId, 'guardrails'] })
      void queryClient.invalidateQueries({ queryKey: ['org', target.orgId, 'limits', 'effective'] })
      saved(target.orgId, response, t('guardrails.saved'))
      onDone()
    },
  })
  const err = save.error instanceof ApiError ? save.error : undefined
  // The errors point at rules by position: after any change they would point at others.
  const change = (f: (rows: Row[]) => Row[]) => {
    save.reset()
    setRows(f)
  }
  const add = () => change((rs) => [...rs, { ...EMPTY, id: nextId.current++ }])
  const submit = (e: FormEvent) => {
    e.preventDefault()
    save.mutate()
  }

  return (
    <form className="grid gap-5" onSubmit={submit}>
      {initial.inherited.length > 0 && <EffectiveGuardrailsTable title={t('guardrails.inherited')} rules={initial.inherited} />}
      {rows.length === 0 && <p className="text-muted-foreground text-sm">{t('guardrails.none')}</p>}
      {rows.map((r, i) => (
        <RuleFields
          key={r.id}
          row={r}
          number={i + 1}
          error={(field) => err?.field(`/rules/${i}/${field}`)}
          onChange={(patch) => change((rs) => rs.map((x) => (x.id === r.id ? { ...x, ...patch } : x)))}
          onRemove={() => change((rs) => rs.filter((x) => x.id !== r.id))}
        />
      ))}
      <div>
        <Button type="button" variant="outline" size="sm" disabled={rows.length >= MAX_RULES} onClick={add}>
          <Plus aria-hidden />
          {t('guardrails.add')}
        </Button>
      </div>
      <p className="text-muted-foreground text-xs">{t('guardrails.dialog.note')}</p>
      <ProblemAlert error={save.error} />
      <DialogFooter>
        <Button type="button" variant="outline" onClick={onDone}>
          {t('common.cancel')}
        </Button>
        <Button type="submit" disabled={save.isPending}>
          {t('common.save')}
        </Button>
      </DialogFooter>
    </form>
  )
}

function RuleFields({
  row,
  number,
  error,
  onChange,
  onRemove,
}: {
  row: Row
  number: number
  error: (field: string) => string | undefined
  onChange: (patch: Partial<Row>) => void
  onRemove: () => void
}) {
  const { t } = useTranslation()
  const id = `gr-${row.id}`
  const tools = row.kind === 'deny' || row.kind === 'allow'
  return (
    <fieldset className="grid gap-4 rounded-md border p-4">
      <legend className="sr-only">{t('guardrails.rule', { number })}</legend>
      <div className="grid items-start gap-4 sm:grid-cols-[1fr_1fr_1fr_auto]">
        <Field id={`${id}-name`} label={t('guardrails.field.name')} hint={t('guardrails.form.nameHint')} error={error('name')}>
          <Input
            {...describedBy(`${id}-name`, error('name'))}
            required
            maxLength={48}
            pattern="[a-z0-9][a-z0-9\-]*"
            className="font-mono"
            value={row.name}
            onChange={(e) => onChange({ name: e.target.value })}
          />
        </Field>
        <Field id={`${id}-kind`} label={t('guardrails.field.kind')}>
          <NativeSelect id={`${id}-kind`} value={row.kind} onChange={(e) => onChange({ kind: e.target.value as Kind })}>
            {KINDS.map((k) => (
              <option key={k} value={k}>
                {t(`guardrails.kind.${k}`)}
              </option>
            ))}
          </NativeSelect>
        </Field>
        <Field id={`${id}-action`} label={t('guardrails.field.action')} hint={t(`guardrails.actionHint.${row.action}`)}>
          <NativeSelect
            {...describedBy(`${id}-action`)}
            value={row.action}
            onChange={(e) => {
              const action = e.target.value as Action
              // Only a request can be kept on premises.
              onChange(action === 'local' ? { action, request: true, response: false } : { action })
            }}
          >
            {ACTIONS.map((a) => (
              <option key={a} value={a}>
                {t(`guardrails.action.${a}`)}
              </option>
            ))}
          </NativeSelect>
        </Field>
        <Button type="button" variant="ghost" size="icon" className="sm:mt-5" aria-label={t('guardrails.remove', { number })} onClick={onRemove}>
          <Trash2 aria-hidden />
        </Button>
      </div>
      {row.kind === 'detectors' && (
        <CheckGroup label={t('guardrails.form.detectors')} error={error('check/detectors')}>
          {DETECTORS.map((d) => (
            <CheckItem
              key={d}
              id={`${id}-${d}`}
              label={t(`guardrails.detector.${d}`)}
              checked={row.detectors.includes(d)}
              onChange={(on) => onChange({ detectors: DETECTORS.filter((x) => (x === d ? on : row.detectors.includes(x))) })}
            />
          ))}
        </CheckGroup>
      )}
      {row.kind === 'pattern' && (
        <Field id={`${id}-pattern`} label={t('guardrails.kind.pattern')} hint={t('guardrails.form.patternHint')} error={error('check/pattern')}>
          <Input
            {...describedBy(`${id}-pattern`, error('check/pattern'))}
            required
            maxLength={512}
            spellCheck={false}
            className="font-mono"
            value={row.pattern}
            onChange={(e) => onChange({ pattern: e.target.value })}
          />
        </Field>
      )}
      {tools && (
        <Field id={`${id}-tools`} label={t(`guardrails.kind.${row.kind}`)} hint={t('guardrails.form.toolsHint')} error={error('check')}>
          <Textarea
            {...describedBy(`${id}-tools`, error('check'))}
            required
            spellCheck={false}
            className="font-mono"
            value={row.tools}
            onChange={(e) => onChange({ tools: e.target.value })}
          />
        </Field>
      )}
      <CheckGroup label={t('guardrails.field.on')} error={error('on')}>
        <CheckItem id={`${id}-request`} label={t('guardrails.on.request')} disabled={row.action === 'local'} checked={row.request} onChange={(request) => onChange({ request })} />
        <CheckItem id={`${id}-response`} label={t('guardrails.on.response')} disabled={row.action === 'local'} checked={row.response} onChange={(response) => onChange({ response })} />
      </CheckGroup>
    </fieldset>
  )
}

function CheckGroup({ label, error, children }: { label: string; error?: string; children: ReactNode }) {
  return (
    <fieldset className="grid gap-2">
      <legend className="mb-1 text-sm font-medium">{label}</legend>
      <div className="flex flex-wrap gap-4">{children}</div>
      {error && <p className="text-destructive text-xs">{error}</p>}
    </fieldset>
  )
}

function CheckItem({ id, label, checked, disabled, onChange }: { id: string; label: string; checked: boolean; disabled?: boolean; onChange: (on: boolean) => void }) {
  return (
    <div className="flex items-center gap-2">
      <Checkbox id={id} checked={checked} disabled={disabled} onCheckedChange={(v) => onChange(v === true)} />
      <Label htmlFor={id}>{label}</Label>
    </div>
  )
}

/** Rules with the level each comes from: those above a level, or all those of a key. */
export function EffectiveGuardrailsTable({ title, rules }: { title: string; rules: Effective[] }) {
  const { t } = useTranslation()
  return (
    <div className="grid gap-2">
      <h3 className="text-sm font-medium">{title}</h3>
      {rules.length === 0 ? (
        <p className="text-muted-foreground text-sm">{t('guardrails.none')}</p>
      ) : (
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>{t('guardrails.field.name')}</TableHead>
              <TableHead>{t('guardrails.field.check')}</TableHead>
              <TableHead>{t('guardrails.field.on')}</TableHead>
              <TableHead>{t('guardrails.field.action')}</TableHead>
              <TableHead>{t('limits.effective.source')}</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {rules.map(({ source, rule }) => (
              <TableRow key={`${source.level}/${rule.name}`}>
                <TableCell className="font-mono text-xs">{rule.name}</TableCell>
                <TableCell className="min-w-44 whitespace-normal wrap-anywhere">{checkSummary(t, rule.check)}</TableCell>
                <TableCell>{rule.on.map((s) => t(`guardrails.on.${s}`)).join(', ')}</TableCell>
                <TableCell>
                  <StatusBadge tone={ACTION_TONE[rule.action]}>{t(`guardrails.action.${rule.action}`)}</StatusBadge>
                </TableCell>
                <TableCell>{t(`limits.level.${source.level}`)}</TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      )}
    </div>
  )
}

/** What the rules found in one request, and what they could not read. Never the text. */
export function GuardrailReport({ report }: { report: Report }) {
  const { t } = useTranslation()
  return (
    <ul aria-label={t('guardrails.title')} className="flex flex-wrap gap-2 pt-1">
      {report.matches?.map((m) => (
        <li key={`${m.level}/${m.rule}/${m.on}`}>
          <StatusBadge tone={ACTION_TONE[m.action]}>
            {t('guardrails.report.match', {
              action: t(`guardrails.action.${m.action}`),
              rule: `${t(`limits.level.${m.level}`)}/${m.rule}`,
              side: t(`guardrails.on.${m.on}`),
              count: m.matches,
            })}
          </StatusBadge>
        </li>
      ))}
      {report.unread && report.unread.length > 0 && (
        <li>
          <StatusBadge>{t('guardrails.report.unread', { what: report.unread.map((u) => t(`guardrails.unread.${u}`)).join(', ') })}</StatusBadge>
        </li>
      )}
    </ul>
  )
}
