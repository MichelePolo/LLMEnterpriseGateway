import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { CloudAlert, Info, ListRestart } from 'lucide-react'
import { useRef, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'

import { ApiError, adminApi, call, etagOf, idempotencyKey, type Schemas } from '@/api/client'
import { keys, providerTestQuery, type Deployment } from '@/api/queries'
import { Field } from '@/components/app/field'
import { ProblemAlert } from '@/components/app/problem-alert'
import { Alert, AlertDescription } from '@/components/ui/alert'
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
type UpstreamModel = Schemas['UpstreamModel']
type TestErrorCode = NonNullable<NonNullable<Schemas['ProviderTestResult']['error']>['code']>

type BoolCap = (typeof BOOLEAN_CAPABILITIES)[number]
type Tri = 'default' | 'yes' | 'no'

function toTri(v: boolean | undefined): Tri {
  return v === undefined ? 'default' : v ? 'yes' : 'no'
}

/** What the deployment form knows about its provider. */
export type ProviderContext = {
  family?: ProviderFamily
  /** Values of the family for capabilities left on "default". */
  defaults?: Capabilities
  /** How nodes reach it: the models come from the server itself or from Bifrost. */
  via?: Schemas['ProviderTraffic']['via']
  /** The server's default context, which deployments without their own value take. */
  defaultContextWindow?: number | null
}

export function DeploymentFormDialog({
  orgId,
  providerId,
  provider,
  deployment,
  open,
  onOpenChange,
}: {
  orgId: string
  providerId: string
  provider: ProviderContext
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
          <DeploymentForm orgId={orgId} providerId={providerId} provider={provider} deployment={deployment} onDone={() => onOpenChange(false)} />
        )}
      </DialogContent>
    </Dialog>
  )
}

function DeploymentForm({
  orgId,
  providerId,
  provider,
  deployment,
  onDone,
}: {
  orgId: string
  providerId: string
  provider: ProviderContext
  deployment?: Deployment
  onDone: () => void
}) {
  const { family, defaults, via, defaultContextWindow } = provider
  const { t, i18n } = useTranslation()
  const queryClient = useQueryClient()
  const saved = useSaveFeedback()
  const idem = useRef(idempotencyKey())
  const overrides = deployment?.capability_overrides ?? {}
  const [name, setName] = useState(deployment?.name ?? '')
  const [upstream, setUpstream] = useState(deployment?.upstream_model ?? '')
  const [enabled, setEnabled] = useState(deployment?.enabled ?? true)
  const [remoteExecution, setRemoteExecution] = useState(deployment?.remote_execution ?? false)
  const [caps, setCaps] = useState<Record<BoolCap, Tri>>(
    () => Object.fromEntries(BOOLEAN_CAPABILITIES.map((c) => [c, toTri(overrides[c])])) as Record<BoolCap, Tri>,
  )
  const [contextWindow, setContextWindow] = useState(overrides.context_window?.toString() ?? '')
  const [maxContext, setMaxContext] = useState(overrides.max_context_window?.toString() ?? '')
  const [maxOutput, setMaxOutput] = useState(overrides.max_output_tokens?.toString() ?? '')
  const [picked, setPicked] = useState<UpstreamModel | undefined>()

  /**
   * A model chosen from the list fills the form; the admin still confirms it. What the
   * server declares replaces the form; what it does not declare goes back to the saved
   * values (on edit) or to "default", so picking never wipes a choice made by hand.
   */
  const pick = (m: UpstreamModel) => {
    setUpstream(m.id)
    if (!name.trim() || name === picked?.id) setName(m.id)
    setCaps(
      Object.fromEntries(
        BOOLEAN_CAPABILITIES.map((c) => [c, toTri(m.capabilities[c] ?? overrides[c])]),
      ) as Record<BoolCap, Tri>,
    )
    setContextWindow((m.capabilities.context_window ?? overrides.context_window)?.toString() ?? '')
    setMaxContext((m.capabilities.max_context_window ?? overrides.max_context_window)?.toString() ?? '')
    setMaxOutput((m.capabilities.max_output_tokens ?? overrides.max_output_tokens)?.toString() ?? '')
    // A model that runs elsewhere (an Ollama cloud model) is not local (ADR-0039).
    setRemoteExecution(m.remote_host ? true : (deployment?.remote_execution ?? false))
    setPicked(m)
  }
  const defaultLabel = (c: BoolCap) => {
    const v = defaults?.[c]
    return v === undefined
      ? t('deployments.form.capDefault')
      : t('deployments.form.capDefaultValue', { value: v ? t('common.yes') : t('common.no') })
  }

  /** Overrides to send; on edit, removed ones become null so the merge patch drops them. */
  const capabilityBody = (forPatch: boolean): Capabilities => {
    const out: Record<string, boolean | number | null> = {}
    for (const c of BOOLEAN_CAPABILITIES) {
      if (caps[c] !== 'default') out[c] = caps[c] === 'yes'
      else if (forPatch && overrides[c] !== undefined) out[c] = null
    }
    for (const [k, v, prev] of [
      ['context_window', contextWindow, overrides.context_window],
      ['max_context_window', maxContext, overrides.max_context_window],
      ['max_output_tokens', maxOutput, overrides.max_output_tokens],
    ] as const) {
      if (v.trim()) out[k] = Number(v)
      else if (forPatch && prev !== undefined) out[k] = null
    }
    return out as Capabilities
  }

  // Self-hosted servers have a default context and can run a model elsewhere (an Ollama
  // cloud model); Bifrost lists the context of each model.
  const selfHosted = via === 'direct'
  const mutation = useMutation({
    mutationFn: async () => {
      if (!deployment) {
        return call(
          adminApi.POST('/organizations/{org_id}/providers/{provider_id}/deployments', {
            params: { path: { org_id: orgId, provider_id: providerId }, header: { 'Idempotency-Key': idem.current } },
            body: {
              name: name.trim(),
              upstream_model: upstream.trim(),
              enabled,
              capabilities: capabilityBody(false),
              ...(selfHosted && { remote_execution: remoteExecution }),
            },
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
          body: {
            name: name.trim(),
            upstream_model: upstream.trim(),
            enabled,
            capabilities: capabilityBody(true),
            ...(selfHosted && { remote_execution: remoteExecution }),
          },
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
  const contextHint = !selfHosted
    ? undefined
    : defaultContextWindow
      ? t('deployments.form.contextInherited', { value: new Intl.NumberFormat(i18n.language).format(defaultContextWindow) })
      : t('deployments.form.contextUnknown')

  const submit = (e: FormEvent) => {
    e.preventDefault()
    mutation.mutate()
  }
  return (
    <form className="grid gap-4" onSubmit={submit}>
      {via && (
        <DiscoverModels orgId={orgId} providerId={providerId} via={via} defaultContextWindow={defaultContextWindow} onPick={pick} />
      )}
      {picked?.remote_host && (
        <Alert variant="warning">
          <CloudAlert aria-hidden />
          <AlertDescription>{t('deployments.discover.remote', { host: picked.remote_host })}</AlertDescription>
        </Alert>
      )}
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
      {selfHosted && (
        <div className="grid gap-1">
          <div className="flex items-center gap-2">
            <Switch id="d-remote" checked={remoteExecution} onCheckedChange={setRemoteExecution} aria-describedby="d-remote-hint" />
            <Label htmlFor="d-remote">{t('deployments.field.remoteExecution')}</Label>
          </div>
          <p id="d-remote-hint" className="text-muted-foreground text-xs">
            {t('deployments.form.remoteExecutionHint')}
          </p>
        </div>
      )}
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
                <option value="default">{defaultLabel(c)}</option>
                <option value="yes">{t('common.yes')}</option>
                <option value="no">{t('common.no')}</option>
              </NativeSelect>
            </Field>
          ))}
        </div>
        <div className="grid gap-3 sm:grid-cols-2">
          <Field
            id="cap-context"
            label={t('capability.context_window')}
            optional={t('common.optional')}
            hint={contextHint}
            error={err?.field('/capabilities/context_window')}
          >
            <Input
              {...describedBy('cap-context', err?.field('/capabilities/context_window'))}
              type="number"
              min={1}
              value={contextWindow}
              onChange={(e) => setContextWindow(e.target.value)}
            />
          </Field>
          {selfHosted && (
            <Field
              id="cap-maxcontext"
              label={t('capability.max_context_window')}
              optional={t('common.optional')}
              hint={t('deployments.form.maxContextHint')}
            >
              <Input {...describedBy('cap-maxcontext')} type="number" min={1} value={maxContext} onChange={(e) => setMaxContext(e.target.value)} />
            </Field>
          )}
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

/**
 * The models the provider offers, read through the provider test as soon as the form
 * opens (from the server itself, or from Bifrost for the vendor families); the button
 * reads them again. Typing the name by hand always works.
 */
function DiscoverModels({
  orgId,
  providerId,
  via,
  defaultContextWindow,
  onPick,
}: {
  orgId: string
  providerId: string
  via: Schemas['ProviderTraffic']['via']
  defaultContextWindow?: number | null
  onPick: (m: UpstreamModel) => void
}) {
  const { t, i18n } = useTranslation()
  const [chosen, setChosen] = useState('')
  const test = useQuery(providerTestQuery(orgId, providerId))
  const result = test.data
  // A loaded model shows the server default: worth saying when the provider does not know it.
  const observed = result?.ok ? result.default_context_window : undefined
  const newDefault = observed && observed.value !== defaultContextWindow ? observed : undefined
  const catalog = result?.ok ? (result.catalog ?? []) : []
  const label = (m: UpstreamModel) =>
    [
      m.id,
      m.parameter_size,
      m.quantization,
      m.remote_host && t('deployments.discover.remoteTag'),
      m.deprecated && t('deployments.discover.deprecatedTag'),
    ]
      .filter(Boolean)
      .join(' · ')
  // Where the test ran (ADR-0035): a node, with its own network, or the control plane.
  const from = result?.tested_from
  const onNode = from?.kind === 'node'
  // The same code means something else when Bifrost is in between, or on a node.
  const errorKey = (code: TestErrorCode) => {
    if (code === 'unauthorized' && via === 'bifrost') return 'unauthorized_bifrost' as const
    if (code !== 'unreachable') return code
    if (via === 'bifrost') return onNode ? ('unreachable_bifrost_node' as const) : ('unreachable_bifrost' as const)
    return onNode ? ('unreachable_node' as const) : code
  }

  return (
    <div className="grid gap-2 rounded-lg border p-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <p className="text-muted-foreground text-xs">
          {test.isFetching
            ? t('deployments.discover.loading')
            : via === 'bifrost'
              ? t('deployments.discover.hintBifrost')
              : t('deployments.discover.hint')}
        </p>
        <Button type="button" variant="outline" size="sm" disabled={test.isFetching} onClick={() => void test.refetch()}>
          <ListRestart aria-hidden />
          {t('deployments.discover.reload')}
        </Button>
      </div>
      <ProblemAlert error={test.error} />
      {result && !result.ok && (
        <Alert variant="destructive">
          <AlertDescription>{t(`deployments.discover.error.${errorKey(result.error?.code ?? 'unexpected_response')}`)}</AlertDescription>
        </Alert>
      )}
      {result?.ok && catalog.length === 0 && <p className="text-sm">{t('deployments.discover.empty')}</p>}
      {from && !test.isFetching && (
        <p className="text-muted-foreground text-xs">
          {from.kind === 'control_plane'
            ? t('deployments.discover.from.control_plane')
            : from.node_name
              ? t('deployments.discover.from.nodeNamed', { name: from.node_name })
              : t('deployments.discover.from.node')}
        </p>
      )}
      {newDefault && (
        <Alert variant="info">
          <Info aria-hidden />
          <AlertDescription>
            {t('deployments.discover.serverDefault', {
              value: new Intl.NumberFormat(i18n.language).format(newDefault.value),
              model: newDefault.model,
            })}
          </AlertDescription>
        </Alert>
      )}
      {catalog.length > 0 && (
        <Field id="d-discovered" label={t('deployments.discover.choose', { count: catalog.length })}>
          <NativeSelect
            {...describedBy('d-discovered')}
            value={chosen}
            onChange={(e) => {
              setChosen(e.target.value)
              const m = catalog.find((c) => c.id === e.target.value)
              if (m) onPick(m)
            }}
          >
            <option value="" disabled>
              {t('deployments.discover.placeholder')}
            </option>
            {catalog.map((m) => (
              <option key={m.id} value={m.id}>
                {label(m)}
              </option>
            ))}
          </NativeSelect>
        </Field>
      )}
    </div>
  )
}
