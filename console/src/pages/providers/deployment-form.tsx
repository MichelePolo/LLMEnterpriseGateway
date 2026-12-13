import { useMutation, useQueryClient } from '@tanstack/react-query'
import { useRef, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'

import { ApiError, adminApi, call, etagOf, idempotencyKey, type Schemas } from '@/api/client'
import { keys, type Deployment } from '@/api/queries'
import { Field } from '@/components/app/field'
import { ProblemAlert } from '@/components/app/problem-alert'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { NativeSelect } from '@/components/ui/native-select'
import { Switch } from '@/components/ui/switch'
import { describedBy } from '@/lib/field'
import { BOOLEAN_CAPABILITIES } from '@/lib/capabilities'
import { MERGE_PATCH } from '@/lib/merge-patch'
import { MODEL_PLACEHOLDER, type ProviderFamily } from '@/lib/providers'
import { useSaveFeedback } from '@/lib/save-feedback'

type Capabilities = Schemas['Capabilities']

type BoolCap = (typeof BOOLEAN_CAPABILITIES)[number]
type Tri = 'default' | 'yes' | 'no'

function toTri(v: boolean | undefined): Tri {
  return v === undefined ? 'default' : v ? 'yes' : 'no'
}

export function DeploymentFormDialog({
  orgId,
  providerId,
  family,
  deployment,
  open,
  onOpenChange,
}: {
  orgId: string
  providerId: string
  family?: ProviderFamily
  deployment?: Deployment
  open: boolean
  onOpenChange: (open: boolean) => void
}) {
  const { t } = useTranslation()
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-2xl" closeLabel={t('common.close')}>
        <DialogHeader>
          <DialogTitle>{deployment ? t('deployments.form.editTitle') : t('deployments.form.createTitle')}</DialogTitle>
          <DialogDescription>{t('deployments.form.description')}</DialogDescription>
        </DialogHeader>
        {open && (
          <DeploymentForm orgId={orgId} providerId={providerId} family={family} deployment={deployment} onDone={() => onOpenChange(false)} />
        )}
      </DialogContent>
    </Dialog>
  )
}

function DeploymentForm({
  orgId,
  providerId,
  family,
  deployment,
  onDone,
}: {
  orgId: string
  providerId: string
  family?: ProviderFamily
  deployment?: Deployment
  onDone: () => void
}) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const saved = useSaveFeedback()
  const idem = useRef(idempotencyKey())
  const overrides = deployment?.capability_overrides ?? {}
  const [name, setName] = useState(deployment?.name ?? '')
  const [upstream, setUpstream] = useState(deployment?.upstream_model ?? '')
  const [enabled, setEnabled] = useState(deployment?.enabled ?? true)
  const [caps, setCaps] = useState<Record<BoolCap, Tri>>(
    () => Object.fromEntries(BOOLEAN_CAPABILITIES.map((c) => [c, toTri(overrides[c])])) as Record<BoolCap, Tri>,
  )
  const [contextWindow, setContextWindow] = useState(overrides.context_window?.toString() ?? '')
  const [maxOutput, setMaxOutput] = useState(overrides.max_output_tokens?.toString() ?? '')

  /** Overrides to send; on edit, removed ones become null so the merge patch drops them. */
  const capabilityBody = (forPatch: boolean): Capabilities => {
    const out: Record<string, boolean | number | null> = {}
    for (const c of BOOLEAN_CAPABILITIES) {
      if (caps[c] !== 'default') out[c] = caps[c] === 'yes'
      else if (forPatch && overrides[c] !== undefined) out[c] = null
    }
    for (const [k, v, prev] of [
      ['context_window', contextWindow, overrides.context_window],
      ['max_output_tokens', maxOutput, overrides.max_output_tokens],
    ] as const) {
      if (v.trim()) out[k] = Number(v)
      else if (forPatch && prev !== undefined) out[k] = null
    }
    return out as Capabilities
  }

  const mutation = useMutation({
    mutationFn: async () => {
      if (!deployment) {
        return call(
          adminApi.POST('/organizations/{org_id}/providers/{provider_id}/deployments', {
            params: { path: { org_id: orgId, provider_id: providerId }, header: { 'Idempotency-Key': idem.current } },
            body: { name: name.trim(), upstream_model: upstream.trim(), enabled, capabilities: capabilityBody(false) },
          }),
        )
      }
      const path = { org_id: orgId, provider_id: providerId, deployment_id: deployment.id }
      const cur = await call(
        adminApi.GET('/organizations/{org_id}/providers/{provider_id}/deployments/{deployment_id}', { params: { path } }),
      )
      return call(
        adminApi.PATCH('/organizations/{org_id}/providers/{provider_id}/deployments/{deployment_id}', {
          params: { path, header: { 'If-Match': etagOf(cur.response) } },
          headers: MERGE_PATCH,
          body: { name: name.trim(), upstream_model: upstream.trim(), enabled, capabilities: capabilityBody(true) },
        }),
      )
    },
    onSuccess: ({ response }) => {
      void queryClient.invalidateQueries({ queryKey: keys.deployments(orgId, providerId) })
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
        <Field id="d-name" label={t('deployments.field.name')} error={err?.field('/name')}>
          <Input {...describedBy('d-name', err?.field('/name'))} required maxLength={200} value={name} onChange={(e) => setName(e.target.value)} />
        </Field>
        <Field
          id="d-upstream"
          label={t('deployments.field.upstreamModel')}
          error={err?.field('/upstream_model')}
          hint={t('deployments.form.upstreamHint')}
        >
          <Input
            {...describedBy('d-upstream', err?.field('/upstream_model'))}
            required
            maxLength={200}
            className="font-mono"
            value={upstream}
            placeholder={family ? MODEL_PLACEHOLDER[family] : undefined}
            onChange={(e) => setUpstream(e.target.value)}
          />
        </Field>
      </div>
      <div className="flex items-center gap-2">
        <Switch id="d-enabled" checked={enabled} onCheckedChange={setEnabled} />
        <Label htmlFor="d-enabled">{t('deployments.field.enabled')}</Label>
      </div>
      <fieldset className="grid gap-3">
        <legend className="mb-1 text-sm font-medium">{t('deployments.form.capabilities')}</legend>
        <p className="text-muted-foreground -mt-1 text-xs">{t('deployments.form.capabilitiesHint')}</p>
        <div className="grid gap-3 sm:grid-cols-3">
          {BOOLEAN_CAPABILITIES.map((c) => (
            <Field key={c} id={`cap-${c}`} label={t(`capability.${c}`)}>
              <NativeSelect
                {...describedBy(`cap-${c}`)}
                value={caps[c]}
                onChange={(e) => setCaps((v) => ({ ...v, [c]: e.target.value as Tri }))}
              >
                <option value="default">{t('deployments.form.capDefault')}</option>
                <option value="yes">{t('common.yes')}</option>
                <option value="no">{t('common.no')}</option>
              </NativeSelect>
            </Field>
          ))}
        </div>
        <div className="grid gap-3 sm:grid-cols-2">
          <Field id="cap-context" label={t('capability.context_window')} optional={t('common.optional')}>
            <Input {...describedBy('cap-context')} type="number" min={1} value={contextWindow} onChange={(e) => setContextWindow(e.target.value)} />
          </Field>
          <Field id="cap-maxout" label={t('capability.max_output_tokens')} optional={t('common.optional')}>
            <Input {...describedBy('cap-maxout')} type="number" min={1} value={maxOutput} onChange={(e) => setMaxOutput(e.target.value)} />
          </Field>
        </div>
      </fieldset>
      <ProblemAlert error={mutation.error} />
      <DialogFooter>
        <Button type="button" variant="outline" onClick={onDone}>
          {t('common.cancel')}
        </Button>
        <Button type="submit" disabled={mutation.isPending}>
          {deployment ? t('common.save') : t('common.create')}
        </Button>
      </DialogFooter>
    </form>
  )
}
