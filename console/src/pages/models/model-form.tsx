import { useMutation, useQueryClient } from '@tanstack/react-query'
import { ArrowDown, ArrowUp, Plus, TriangleAlert, X } from 'lucide-react'
import { useRef, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'

import { ApiError, adminApi, call, etagOf, idempotencyKey, type Schemas } from '@/api/client'
import { keys, useAllDeployments, useProjects, type LogicalModel } from '@/api/queries'
import { Field } from '@/components/app/field'
import { ProblemAlert } from '@/components/app/problem-alert'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { NativeSelect } from '@/components/ui/native-select'
import { Switch } from '@/components/ui/switch'
import { Textarea } from '@/components/ui/textarea'
import { describedBy } from '@/lib/field'
import { MERGE_PATCH } from '@/lib/merge-patch'
import { useSaveFeedback } from '@/lib/save-feedback'

type FallbackOn = NonNullable<Schemas['Route']['fallback_on']>[number]
const FALLBACK_ON: FallbackOn[] = ['connect_error', 'timeout', 'rate_limited', 'overloaded', 'server_error']

export function ModelFormDialog({
  orgId,
  model,
  open,
  onOpenChange,
}: {
  orgId: string
  model?: LogicalModel
  open: boolean
  onOpenChange: (open: boolean) => void
}) {
  const { t } = useTranslation()
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-2xl" closeLabel={t('common.close')}>
        <DialogHeader>
          <DialogTitle>{model ? t('models.form.editTitle') : t('models.form.createTitle')}</DialogTitle>
          <DialogDescription>{t('models.form.description')}</DialogDescription>
        </DialogHeader>
        {open && <ModelForm orgId={orgId} model={model} onDone={() => onOpenChange(false)} />}
      </DialogContent>
    </Dialog>
  )
}

function ModelForm({ orgId, model, onDone }: { orgId: string; model?: LogicalModel; onDone: () => void }) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const saved = useSaveFeedback()
  const idem = useRef(idempotencyKey())
  const deployments = useAllDeployments(orgId)
  const projects = useProjects(orgId)

  const [name, setName] = useState(model?.name ?? '')
  const [displayName, setDisplayName] = useState(model?.display_name ?? '')
  const [description, setDescription] = useState(model?.description ?? '')
  // Targets in priority order: the first is tried first (strategy `priority`).
  const [targets, setTargets] = useState<string[]>(
    () => [...(model?.route.targets ?? [])].sort((a, b) => (a.priority ?? 0) - (b.priority ?? 0)).map((x) => x.deployment_id),
  )
  const [pick, setPick] = useState('')
  const [fallbackOn, setFallbackOn] = useState<FallbackOn[]>(model?.route.fallback_on ?? FALLBACK_ON)
  const [maxAttempts, setMaxAttempts] = useState(model?.route.max_attempts ?? 3)
  const [projectIds, setProjectIds] = useState<string[]>(model?.project_ids ?? [])
  const [multi, setMulti] = useState(model?.allow_multiple_choices ?? false)
  const [maxN, setMaxN] = useState(model?.max_n ?? 4)
  const [freeform, setFreeform] = useState<'translate' | 'reject'>(model?.freeform_fallback ?? 'translate')
  const [enabled, setEnabled] = useState(model?.enabled ?? true)

  const byId = new Map((deployments.data ?? []).map((d) => [d.id, d]))
  const available = (deployments.data ?? []).filter((d) => !targets.includes(d.id))
  const activeProjects = (projects.data ?? []).filter((p) => p.status === 'active')

  const move = (i: number, delta: number) =>
    setTargets((list) => {
      const next = [...list]
      const [item] = next.splice(i, 1)
      next.splice(i + delta, 0, item)
      return next
    })

  const mutation = useMutation({
    mutationFn: async () => {
      const route: Schemas['Route'] = {
        strategy: 'priority',
        targets: targets.map((deployment_id, priority) => ({ deployment_id, priority })),
        fallback_on: fallbackOn,
        max_attempts: maxAttempts,
      }
      const body = {
        name: name.trim(),
        display_name: displayName.trim(),
        description: description.trim(),
        route,
        allow_multiple_choices: multi,
        max_n: maxN,
        freeform_fallback: freeform,
        project_ids: projectIds,
        enabled,
      }
      if (!model) {
        return call(
          adminApi.POST('/organizations/{org_id}/models', {
            params: { path: { org_id: orgId }, header: { 'Idempotency-Key': idem.current } },
            body,
          }),
        )
      }
      const path = { org_id: orgId, model_id: model.id }
      const cur = await call(adminApi.GET('/organizations/{org_id}/models/{model_id}', { params: { path } }))
      return call(
        adminApi.PATCH('/organizations/{org_id}/models/{model_id}', {
          params: { path, header: { 'If-Match': etagOf(cur.response) } },
          headers: MERGE_PATCH,
          body,
        }),
      )
    },
    onSuccess: ({ response }) => {
      void queryClient.invalidateQueries({ queryKey: keys.models(orgId) })
      saved(orgId, response)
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
        <Field id="m-name" label={t('models.field.name')} error={err?.field('/name')} hint={t('models.form.nameHint')}>
          <Input
            {...describedBy('m-name', err?.field('/name'))}
            required
            maxLength={128}
            pattern="[A-Za-z0-9][A-Za-z0-9._:\/\-]*"
            className="font-mono"
            value={name}
            placeholder="claude-sonnet"
            onChange={(e) => setName(e.target.value)}
          />
        </Field>
        <Field id="m-display" label={t('models.field.displayName')} optional={t('common.optional')}>
          <Input {...describedBy('m-display')} value={displayName} onChange={(e) => setDisplayName(e.target.value)} />
        </Field>
      </div>
      <Field id="m-description" label={t('models.field.description')} optional={t('common.optional')}>
        <Textarea {...describedBy('m-description')} value={description} onChange={(e) => setDescription(e.target.value)} />
      </Field>

      <fieldset className="grid gap-2">
        <legend className="mb-1 text-sm font-medium">{t('models.form.targets')}</legend>
        <p className="text-muted-foreground -mt-1 text-xs">{t('models.form.targetsHint')}</p>
        {targets.length > 0 && (
          <ol className="grid gap-1.5">
            {targets.map((id, i) => {
              const d = byId.get(id)
              return (
                <li key={id} className="bg-muted/50 flex items-center gap-2 rounded-lg px-2.5 py-1.5">
                  <span className="text-muted-foreground w-5 text-xs tabular-nums">{i + 1}.</span>
                  <span className="flex-1 truncate text-sm">
                    {d ? (
                      <>
                        <span className="font-medium">{d.name}</span>{' '}
                        <span className="text-muted-foreground text-xs">
                          {d.provider.name} · <span className="font-mono">{d.upstream_model}</span>
                        </span>
                      </>
                    ) : (
                      <span className="font-mono text-xs">{id}</span>
                    )}
                  </span>
                  <Button type="button" variant="ghost" size="icon-xs" disabled={i === 0} onClick={() => move(i, -1)} aria-label={t('models.form.moveUp')}>
                    <ArrowUp aria-hidden />
                  </Button>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon-xs"
                    disabled={i === targets.length - 1}
                    onClick={() => move(i, 1)}
                    aria-label={t('models.form.moveDown')}
                  >
                    <ArrowDown aria-hidden />
                  </Button>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon-xs"
                    onClick={() => setTargets((l) => l.filter((x) => x !== id))}
                    aria-label={t('models.form.removeTarget')}
                  >
                    <X aria-hidden />
                  </Button>
                </li>
              )
            })}
          </ol>
        )}
        <div className="flex gap-2">
          <NativeSelect
            aria-label={t('models.form.addTarget')}
            value={pick}
            onChange={(e) => setPick(e.target.value)}
            disabled={deployments.isPending || available.length === 0}
          >
            <option value="">
              {deployments.isPending
                ? t('common.loading')
                : available.length === 0 && targets.length === 0
                  ? t('models.form.noDeployments')
                  : t('models.form.chooseDeployment')}
            </option>
            {available.map((d) => (
              <option key={d.id} value={d.id}>
                {d.provider.name} · {d.name} ({d.upstream_model})
              </option>
            ))}
          </NativeSelect>
          <Button
            type="button"
            variant="outline"
            disabled={!pick}
            onClick={() => {
              setTargets((l) => [...l, pick])
              setPick('')
            }}
          >
            <Plus aria-hidden />
            {t('models.form.addTarget')}
          </Button>
        </div>
        {err?.field('/route/targets') && <p className="text-destructive text-xs">{err.field('/route/targets')}</p>}
        {model?.warnings && model.warnings.length > 0 && (
          <Alert variant="warning">
            <TriangleAlert aria-hidden />
            <AlertTitle>{t('models.warnings')}</AlertTitle>
            <AlertDescription>
              <p>{t('models.form.warningsHint')}</p>
              <ul className="list-disc pl-4">
                {model.warnings.map((w) => (
                  <li key={w}>{w}</li>
                ))}
              </ul>
            </AlertDescription>
          </Alert>
        )}
        <p className="text-muted-foreground text-xs">
          {t('models.form.missingDeployment')}{' '}
          <Link className="text-primary underline-offset-4 hover:underline" to="/providers">
            {t('nav.providers')}
          </Link>
        </p>
      </fieldset>

      <fieldset className="grid gap-2">
        <legend className="mb-1 text-sm font-medium">{t('models.form.fallbackOn')}</legend>
        <div className="flex flex-wrap gap-x-4 gap-y-2">
          {FALLBACK_ON.map((f) => (
            <div key={f} className="flex items-center gap-2">
              <Checkbox
                id={`fb-${f}`}
                checked={fallbackOn.includes(f)}
                onCheckedChange={(v) => setFallbackOn((l) => (v === true ? [...l, f] : l.filter((x) => x !== f)))}
              />
              <Label htmlFor={`fb-${f}`} className="font-normal">
                {t(`fallback.${f}`)}
              </Label>
            </div>
          ))}
        </div>
      </fieldset>
      <div className="grid gap-4 sm:grid-cols-2">
        <Field id="m-attempts" label={t('models.field.maxAttempts')} error={err?.field('/route/max_attempts')}>
          <Input
            {...describedBy('m-attempts', err?.field('/route/max_attempts'))}
            type="number"
            min={1}
            value={maxAttempts}
            onChange={(e) => setMaxAttempts(Number(e.target.value))}
          />
        </Field>
        <Field id="m-freeform" label={t('models.field.freeform')} hint={t('models.form.freeformHint')}>
          <NativeSelect {...describedBy('m-freeform')} value={freeform} onChange={(e) => setFreeform(e.target.value as 'translate' | 'reject')}>
            <option value="translate">{t('models.freeform.translate')}</option>
            <option value="reject">{t('models.freeform.reject')}</option>
          </NativeSelect>
        </Field>
      </div>
      <div className="grid gap-4 sm:grid-cols-2">
        <div className="flex items-center gap-2">
          <Switch id="m-multi" checked={multi} onCheckedChange={setMulti} />
          <Label htmlFor="m-multi">{t('models.field.allowMultiple')}</Label>
        </div>
        {multi && (
          <Field id="m-maxn" label={t('models.field.maxN')} error={err?.field('/max_n')}>
            <Input {...describedBy('m-maxn', err?.field('/max_n'))} type="number" min={2} max={128} value={maxN} onChange={(e) => setMaxN(Number(e.target.value))} />
          </Field>
        )}
      </div>
      {activeProjects.length > 1 && (
        <fieldset className="grid gap-2">
          <legend className="mb-1 text-sm font-medium">{t('models.form.projects')}</legend>
          <p className="text-muted-foreground -mt-1 text-xs">{t('models.form.projectsHint')}</p>
          <div className="flex flex-wrap gap-x-4 gap-y-2">
            {activeProjects.map((p) => (
              <div key={p.id} className="flex items-center gap-2">
                <Checkbox
                  id={`mp-${p.id}`}
                  checked={projectIds.includes(p.id)}
                  onCheckedChange={(v) => setProjectIds((l) => (v === true ? [...l, p.id] : l.filter((x) => x !== p.id)))}
                />
                <Label htmlFor={`mp-${p.id}`} className="font-normal">
                  {p.name}
                </Label>
              </div>
            ))}
          </div>
        </fieldset>
      )}
      <div className="flex items-center gap-2">
        <Switch id="m-enabled" checked={enabled} onCheckedChange={setEnabled} />
        <Label htmlFor="m-enabled">{t('models.field.enabled')}</Label>
      </div>
      <ProblemAlert error={mutation.error} />
      <DialogFooter>
        <Button type="button" variant="outline" onClick={onDone}>
          {t('common.cancel')}
        </Button>
        <Button type="submit" disabled={mutation.isPending || targets.length === 0}>
          {model ? t('common.save') : t('common.create')}
        </Button>
      </DialogFooter>
    </form>
  )
}
