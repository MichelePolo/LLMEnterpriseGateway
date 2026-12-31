import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { CircleCheck, CircleX, FlaskConical } from 'lucide-react'
import { useEffect, useRef, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'

import { ApiError, adminApi, call, etagOf, idempotencyKey, type Schemas } from '@/api/client'
import { useApiKeys, useModels, useProjects } from '@/api/queries'
import { CedarEditor, type CedarEditorHandle } from '@/components/app/cedar-editor'
import { Field } from '@/components/app/field'
import { ProblemAlert } from '@/components/app/problem-alert'
import { StatusBadge } from '@/components/app/status-badge'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { NativeSelect } from '@/components/ui/native-select'
import { Switch } from '@/components/ui/switch'
import { describedBy } from '@/lib/field'
import { MERGE_PATCH } from '@/lib/merge-patch'
import { useProblemMessage } from '@/lib/problems'
import { useSaveFeedback } from '@/lib/save-feedback'

export type AccessPolicy = Schemas['AccessPolicy']
type Diagnostic = Schemas['PolicyDiagnostic']
type Evaluation = Schemas['PolicyEvaluation']
type Dialect = NonNullable<Schemas['PolicyEvaluationInput']['dialect']>

const DIALECTS: Dialect[] = ['chat_completions', 'messages', 'responses', 'embeddings']
const VALIDATE_DELAY_MS = 400

// oxlint-disable-next-line react/only-export-components
export const policyKeys = {
  list: (org: string) => ['org', org, 'access-policies'] as const,
}

/** Ready-made rules; `{project}` becomes the project chosen in the test panel. */
const TEMPLATES = {
  onlyLocal:
    '// Il progetto usa solo modelli ospitati in casa\nforbid (principal in Lgw::Project::"{project}", action == Lgw::Action::"infer", resource)\n  unless { resource.local };',
  noProvider: '// Nessuna richiesta verso un provider\nforbid (principal, action, resource)\n  when { resource.provider == "xai" };',
  noStreaming: '// Niente streaming per il progetto\nforbid (principal in Lgw::Project::"{project}", action, resource)\n  when { context.stream };',
  officeHours:
    '// Modelli remoti solo dalle 7 alle 19 UTC, dal lunedì al venerdì\nforbid (principal, action, resource)\n  when { !resource.local && (context.hour < 7 || context.hour >= 19 || context.weekday > 5) };',
  maxTokens:
    '// Al massimo 8192 token in uscita per richiesta\nforbid (principal, action, resource)\n  when { context has max_output_tokens && context.max_output_tokens > 8192 };',
  localLogprobs:
    '// I logprobs solo verso i modelli ospitati in casa\nforbid (principal, action == Lgw::Action::"infer", resource)\n  when { context.extra_fields.contains("logprobs") && !resource.local };',
  mcpTool:
    '// Il progetto non può usare questo strumento\nforbid (principal in Lgw::Project::"{project}", action == Lgw::Action::"call_tool", resource)\n  when { resource.server == "github" && resource.name == "delete_repository" };',
  mcpRemote:
    '// Nessuno strumento dei server MCP fuori casa\nforbid (principal, action == Lgw::Action::"call_tool", resource)\n  unless { resource.local };',
} as const
type Template = keyof typeof TEMPLATES

/** Editor of an access policy: source with live validation, ready-made rules and a test panel. */
export function PolicyEditorDialog({
  orgId,
  policy,
  names,
  open,
  onOpenChange,
}: {
  orgId: string
  policy?: AccessPolicy
  /** Names of the saved policies, to tell which one forbids a target. */
  names: Map<string, string>
  open: boolean
  onOpenChange: (open: boolean) => void
}) {
  const { t } = useTranslation()
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-5xl" closeLabel={t('common.close')}>
        <DialogHeader>
          <DialogTitle>{policy ? t('policies.editor.editTitle', { name: policy.name }) : t('policies.editor.createTitle')}</DialogTitle>
          <DialogDescription>{t('policies.editor.description')}</DialogDescription>
        </DialogHeader>
        {open && <PolicyForm orgId={orgId} policy={policy} names={names} onDone={() => onOpenChange(false)} />}
      </DialogContent>
    </Dialog>
  )
}

function PolicyForm({ orgId, policy, names, onDone }: { orgId: string; policy?: AccessPolicy; names: Map<string, string>; onDone: () => void }) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const saved = useSaveFeedback()
  const idem = useRef(idempotencyKey())
  const editor = useRef<CedarEditorHandle>(null)
  const projects = useProjects(orgId)
  const [name, setName] = useState(policy?.name ?? '')
  const [description, setDescription] = useState(policy?.description ?? '')
  const [source, setSource] = useState(policy?.source ?? '')
  const [enabled, setEnabled] = useState(policy?.enabled ?? true)
  const [projectId, setProjectId] = useState('')
  const project = projectId || projects.data?.[0]?.id || ''

  // Validation while typing, a little after the last key.
  const [checked, setChecked] = useState(source)
  useEffect(() => {
    const id = setTimeout(() => setChecked(source), VALIDATE_DELAY_MS)
    return () => clearTimeout(id)
  }, [source])
  const validation = useQuery({
    queryKey: ['org', orgId, 'access-policies', 'validate', checked],
    enabled: checked.trim() !== '',
    staleTime: Infinity,
    queryFn: async () =>
      (
        await call(
          adminApi.POST('/organizations/{org_id}/policies/validate', {
            params: { path: { org_id: orgId } },
            body: { source: checked },
          }),
        )
      ).data,
  })

  const targets = validation.data?.applies_to ?? []
  const applies = targets.length > 1 ? 'both' : targets[0]

  const insert = (template: Template) => {
    const text = TEMPLATES[template].replaceAll('{project}', project)
    setSource((s) => (s.trim() === '' ? text : `${s.trimEnd()}\n\n${text}`))
  }
  const goTo = (d: Diagnostic) => {
    if (d.line) editor.current?.focusAt(d.line, d.column ?? 1)
  }

  const mutation = useMutation({
    mutationFn: async () => {
      const body = { name: name.trim(), description: description.trim() || undefined, source, enabled }
      if (!policy)
        return call(
          adminApi.POST('/organizations/{org_id}/policies', {
            params: { path: { org_id: orgId }, header: { 'Idempotency-Key': idem.current } },
            body: { ...body, language: 'cedar' },
          }),
        )
      const path = { org_id: orgId, policy_id: policy.id }
      const cur = await call(adminApi.GET('/organizations/{org_id}/policies/{policy_id}', { params: { path } }))
      return call(
        adminApi.PATCH('/organizations/{org_id}/policies/{policy_id}', {
          params: { path, header: { 'If-Match': etagOf(cur.response) } },
          body: { ...body, description: description.trim() },
          headers: MERGE_PATCH,
        }),
      )
    },
    onSuccess: ({ response }) => {
      void queryClient.invalidateQueries({ queryKey: policyKeys.list(orgId) })
      saved(orgId, response, policy ? t('policies.updated') : t('policies.created'))
      onDone()
    },
  })
  const err = mutation.error instanceof ApiError ? mutation.error : undefined
  const submit = (e: FormEvent) => {
    e.preventDefault()
    mutation.mutate()
  }
  const diagnostics: Diagnostic[] = err?.problem.diagnostics ?? (validation.data && !validation.data.valid ? validation.data.diagnostics : [])

  return (
    <form className="grid gap-4" onSubmit={submit}>
      <div className="grid gap-4 sm:grid-cols-[2fr_3fr]">
        <Field id="policy-name" label={t('policies.field.name')} error={err?.field('/name')}>
          <Input {...describedBy('policy-name', err?.field('/name'))} value={name} onChange={(e) => setName(e.target.value)} required maxLength={128} />
        </Field>
        <Field id="policy-description" label={t('policies.field.description')} optional={t('common.optional')}>
          <Input {...describedBy('policy-description')} value={description} onChange={(e) => setDescription(e.target.value)} maxLength={1000} />
        </Field>
      </div>
      <div className="grid gap-4 lg:grid-cols-[3fr_2fr]">
        <div className="grid content-start gap-2">
          <div className="flex flex-wrap items-end justify-between gap-2">
            <span id="policy-source-label" className="text-sm leading-none font-medium">
              {t('policies.field.source')}
            </span>
            <div className="w-full sm:w-64">
              <NativeSelect aria-label={t('policies.templates.label')} value="" onChange={(e) => e.target.value && insert(e.target.value as Template)}>
                <option value="">{t('policies.templates.label')}</option>
                {(Object.keys(TEMPLATES) as Template[]).map((k) => (
                  <option key={k} value={k}>
                    {t(`policies.templates.${k}`)}
                  </option>
                ))}
              </NativeSelect>
            </div>
          </div>
          <CedarEditor
            ref={editor}
            value={source}
            onChange={setSource}
            diagnostics={diagnostics}
            labelledBy="policy-source-label"
            describedBy="policy-source-status"
            placeholder={'forbid (principal, action, resource)\n  when { … };'}
          />
          <div id="policy-source-status" aria-live="polite" className="grid gap-1 text-xs">
            {source.trim() === '' ? (
              <p className="text-muted-foreground">{t('policies.editor.hint')}</p>
            ) : diagnostics.length > 0 ? (
              <ul className="grid gap-1">
                {diagnostics.map((d, i) => (
                  <li key={i} className="text-destructive flex gap-1.5">
                    <CircleX aria-hidden className="mt-0.5 size-3.5 shrink-0" />
                    {d.line ? (
                      <button type="button" className="text-left underline-offset-2 hover:underline" onClick={() => goTo(d)}>
                        {t('policies.editor.at', { line: d.line, column: d.column ?? 1 })} {d.message}
                      </button>
                    ) : (
                      <span>{d.message}</span>
                    )}
                  </li>
                ))}
              </ul>
            ) : validation.data?.valid && checked === source ? (
              <p className="text-success-subtle-foreground flex items-center gap-1.5">
                <CircleCheck aria-hidden className="size-3.5" />
                {t('policies.editor.valid', { count: validation.data.rules })}
                {applies && <span className="text-muted-foreground">{t(`policies.editor.appliesTo.${applies}`)}</span>}
              </p>
            ) : (
              <p className="text-muted-foreground">{t('policies.editor.checking')}</p>
            )}
          </div>
          <div className="flex items-center gap-2">
            <Switch id="policy-enabled" checked={enabled} onCheckedChange={setEnabled} />
            <Label htmlFor="policy-enabled" className="font-normal">
              {t('policies.field.enabled')}
            </Label>
          </div>
        </div>
        <TestPanel orgId={orgId} policy={policy} names={names} source={source} enabled={enabled} project={project} onProject={setProjectId} />
      </div>
      <ProblemAlert error={mutation.error} />
      <DialogFooter>
        <Button type="button" variant="outline" onClick={onDone}>
          {t('common.cancel')}
        </Button>
        <Button type="submit" disabled={mutation.isPending || source.trim() === ''}>
          {t('common.save')}
        </Button>
      </DialogFooter>
    </form>
  )
}

/** Simulated request against the saved policies, with the draft in place of this one. */
function TestPanel({
  orgId,
  policy,
  names,
  source,
  enabled,
  project,
  onProject,
}: {
  orgId: string
  policy?: AccessPolicy
  names: Map<string, string>
  source: string
  enabled: boolean
  project: string
  onProject: (id: string) => void
}) {
  const { t } = useTranslation()
  const message = useProblemMessage()
  const projects = useProjects(orgId)
  const apiKeys = useApiKeys(orgId, project || undefined)
  const models = useModels(orgId)
  const [keyId, setKeyId] = useState('')
  const [model, setModel] = useState('')
  const [dialect, setDialect] = useState<Dialect>('chat_completions')
  const [stream, setStream] = useState(false)
  const [tools, setTools] = useState(false)
  const [images, setImages] = useState(false)
  const [logprobs, setLogprobs] = useState(false)
  const [maxTokens, setMaxTokens] = useState('')
  const [at, setAt] = useState('')
  const key = keyId || apiKeys.data?.[0]?.id || ''
  const modelName = model || models.data?.[0]?.name || ''

  const run = useMutation({
    mutationFn: async (): Promise<Evaluation> =>
      (
        await call(
          adminApi.POST('/organizations/{org_id}/policies/evaluate', {
            params: { path: { org_id: orgId } },
            body: {
              api_key_id: key,
              model: modelName,
              dialect,
              stream,
              tools,
              images,
              // Forwarded fields exist only on Chat Completions (ADR-0058).
              ...(logprobs && dialect === 'chat_completions' && { extra_fields: ['logprobs' as const] }),
              ...(maxTokens.trim() !== '' && { max_output_tokens: Number(maxTokens) }),
              ...(at && { at: new Date(`${at}Z`).toISOString() }),
              ...(source.trim() !== '' && { draft: { policy_id: policy?.id, source, enabled } }),
            },
          }),
        )
      ).data,
  })
  const result = run.data
  const nameOf = (id: string) => (id === (policy?.id ?? 'draft') ? t('policies.test.thisPolicy') : (names.get(id) ?? id))

  return (
    <section aria-labelledby="policy-test-title" className="bg-muted/40 grid content-start gap-3 rounded-lg border p-3">
      <div>
        <h3 id="policy-test-title" className="flex items-center gap-1.5 text-sm font-medium">
          <FlaskConical aria-hidden className="size-4" />
          {t('policies.test.title')}
        </h3>
        <p className="text-muted-foreground text-xs">{t('policies.test.description')}</p>
      </div>
      <div className="grid gap-3 sm:grid-cols-2">
        <Field id="test-project" label={t('policies.test.project')}>
          <NativeSelect id="test-project" value={project} onChange={(e) => onProject(e.target.value)}>
            {(projects.data ?? []).map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
          </NativeSelect>
        </Field>
        <Field id="test-key" label={t('policies.test.key')}>
          <NativeSelect id="test-key" value={key} onChange={(e) => setKeyId(e.target.value)} disabled={!apiKeys.data?.length}>
            {!apiKeys.data?.length && <option value="">{t('policies.test.noKeys')}</option>}
            {(apiKeys.data ?? []).map((k) => (
              <option key={k.id} value={k.id}>
                {k.name}
              </option>
            ))}
          </NativeSelect>
        </Field>
        <Field id="test-model" label={t('policies.test.model')}>
          <NativeSelect id="test-model" value={modelName} onChange={(e) => setModel(e.target.value)}>
            {(models.data ?? []).map((m) => (
              <option key={m.id} value={m.name}>
                {m.name}
              </option>
            ))}
          </NativeSelect>
        </Field>
        <Field id="test-dialect" label={t('policies.test.dialect')}>
          <NativeSelect id="test-dialect" value={dialect} onChange={(e) => setDialect(e.target.value as Dialect)}>
            {DIALECTS.map((d) => (
              <option key={d} value={d}>
                {t(`policies.dialect.${d}`)}
              </option>
            ))}
          </NativeSelect>
        </Field>
        <Field id="test-max-tokens" label={t('policies.test.maxTokens')} optional={t('common.optional')}>
          <Input id="test-max-tokens" type="number" min={0} inputMode="numeric" value={maxTokens} onChange={(e) => setMaxTokens(e.target.value)} />
        </Field>
        <Field id="test-at" label={t('policies.test.at')} optional={t('common.optional')}>
          <Input id="test-at" type="datetime-local" value={at} onChange={(e) => setAt(e.target.value)} />
        </Field>
      </div>
      <div className="flex flex-wrap gap-x-4 gap-y-2">
        {(
          [
            ['stream', stream, setStream],
            ['tools', tools, setTools],
            ['images', images, setImages],
          ] as const
        ).map(([k, v, set]) => (
          <div key={k} className="flex items-center gap-2">
            <Checkbox id={`test-${k}`} checked={v} onCheckedChange={(c) => set(c === true)} />
            <Label htmlFor={`test-${k}`} className="font-normal">
              {t(`policies.test.${k}`)}
            </Label>
          </div>
        ))}
        <div className="flex items-center gap-2">
          <Checkbox
            id="test-logprobs"
            checked={logprobs && dialect === 'chat_completions'}
            disabled={dialect !== 'chat_completions'}
            onCheckedChange={(c) => setLogprobs(c === true)}
          />
          <Label htmlFor="test-logprobs" className="font-normal">
            {t('policies.test.logprobs')}
          </Label>
        </div>
      </div>
      <Button type="button" variant="outline" onClick={() => run.mutate()} disabled={run.isPending || !key || !modelName}>
        <FlaskConical aria-hidden />
        {t('policies.test.run')}
      </Button>
      {run.error && <p className="text-destructive text-xs">{message(run.error)}</p>}
      {result && (
        <div aria-live="polite" className="grid gap-2 text-sm">
          <div className="flex items-center gap-2">
            <StatusBadge tone={result.decision === 'allow' ? 'success' : 'destructive'}>
              {result.decision === 'allow' ? t('policies.test.allow') : t('policies.test.deny')}
            </StatusBadge>
            <span className="text-muted-foreground text-xs">
              {t('policies.test.context', {
                hour: result.context.hour,
                weekday: t(`policies.weekday.${String(result.context.weekday) as '1' | '2' | '3' | '4' | '5' | '6' | '7'}`),
              })}
            </span>
          </div>
          <ul className="grid gap-1">
            {result.targets.map((x) => (
              <li key={x.deployment_id} className="flex flex-wrap items-center gap-1.5 text-xs">
                {x.allowed ? (
                  <CircleCheck aria-label={t('policies.test.targetAllowed')} className="text-success-subtle-foreground size-3.5" />
                ) : (
                  <CircleX aria-label={t('policies.test.targetDenied')} className="text-destructive size-3.5" />
                )}
                <span className="font-mono">{x.upstream_model}</span>
                <span className="text-muted-foreground">{x.provider}</span>
                <StatusBadge tone={x.local ? 'info' : 'neutral'}>{x.local ? t('policies.test.local') : t('policies.test.remote')}</StatusBadge>
                {!x.allowed && <span className="text-muted-foreground">{t('policies.test.by', { names: x.policy_ids.map(nameOf).join(', ') })}</span>}
              </li>
            ))}
          </ul>
          {result.targets.length === 0 && <p className="text-muted-foreground text-xs">{t('policies.test.noTargets')}</p>}
        </div>
      )}
    </section>
  )
}
