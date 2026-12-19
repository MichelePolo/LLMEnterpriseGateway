import { useMutation, useQueryClient } from '@tanstack/react-query'
import { ChevronRight, ScanSearch } from 'lucide-react'
import { useRef, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'

import { ApiError, adminApi, call, etagOf, idempotencyKey, type Schemas } from '@/api/client'
import { keys, providerTestQuery, type Provider } from '@/api/queries'
import { useMe } from '@/auth/session'
import { Field } from '@/components/app/field'
import { ProblemAlert } from '@/components/app/problem-alert'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { NativeSelect } from '@/components/ui/native-select'
import { Switch } from '@/components/ui/switch'
import { Textarea } from '@/components/ui/textarea'
import { describedBy } from '@/lib/field'
import { changedFields, formatHeaderLines, MERGE_PATCH, parseHeaderLines } from '@/lib/merge-patch'
import { FAMILIES, SELF_HOSTED, URL_PLACEHOLDER, type ProviderFamily } from '@/lib/providers'
import { useSaveFeedback } from '@/lib/save-feedback'

type Timeouts = Required<Schemas['Timeouts']>
const DEFAULT_TIMEOUTS: Timeouts = { connect_ms: 5000, first_byte_ms: 60000, stream_idle_ms: 300000, total_ms: 900000 }
const TIMEOUT_FIELDS = ['connect_ms', 'first_byte_ms', 'stream_idle_ms', 'total_ms'] as const

/**
 * Create or edit a provider. The credential is write-only: empty means "keep it".
 * `onCreated` receives a new provider, so the page can lead on to its deployments.
 */
export function ProviderFormDialog({
  orgId,
  provider,
  open,
  onOpenChange,
  onCreated,
}: {
  orgId: string
  provider?: Provider
  open: boolean
  onOpenChange: (open: boolean) => void
  onCreated?: (provider: Provider) => void
}) {
  const { t } = useTranslation()
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-xl" closeLabel={t('common.close')}>
        <DialogHeader>
          <DialogTitle>{provider ? t('providers.form.editTitle') : t('providers.form.createTitle')}</DialogTitle>
          <DialogDescription>{t('providers.form.description')}</DialogDescription>
        </DialogHeader>
        {open && (
          <ProviderForm
            orgId={orgId}
            provider={provider}
            onDone={(saved) => {
              onOpenChange(false)
              if (!provider && saved) onCreated?.(saved)
            }}
          />
        )}
      </DialogContent>
    </Dialog>
  )
}

function ProviderForm({
  orgId,
  provider,
  onDone,
}: {
  orgId: string
  provider?: Provider
  /** Called with the saved provider, or without one when the form is cancelled. */
  onDone: (saved?: Provider) => void
}) {
  const { t } = useTranslation()
  const me = useMe()
  const queryClient = useQueryClient()
  const saved = useSaveFeedback()
  const idem = useRef(idempotencyKey())
  const [name, setName] = useState(provider?.name ?? '')
  const [family, setFamily] = useState<ProviderFamily>(provider?.family ?? 'ollama')
  const [baseUrl, setBaseUrl] = useState(provider?.base_url ?? '')
  const [credential, setCredential] = useState('')
  const [enabled, setEnabled] = useState(provider?.enabled ?? true)
  const [headers, setHeaders] = useState(formatHeaderLines(provider?.extra_headers))
  const [timeouts, setTimeouts] = useState<Timeouts>({ ...DEFAULT_TIMEOUTS, ...provider?.timeouts })
  const [contextDefault, setContextDefault] = useState(provider?.default_context_window?.toString() ?? '')
  const [onPremisesChoice, setOnPremises] = useState<'' | 'yes' | 'no'>(
    provider ? (provider.on_premises ? 'yes' : 'no') : '',
  )
  const [advanced, setAdvanced] = useState(false)

  const selfHosted = SELF_HOSTED.includes(family)
  // ADR-0039: openai_compatible may be either, so the admin must choose; the other
  // self-hosted families start in house. Vendor families are never in house.
  const onPremisesValue = onPremisesChoice || (family === 'openai_compatible' ? '' : 'yes')
  const onPremises = selfHosted && onPremisesValue === 'yes'
  // Only self-hosted servers have a default context (Bifrost lists the context of each model).
  const contextValue = selfHosted && contextDefault.trim() ? Number(contextDefault) : null
  // An empty URL on a vendor family means "keep the vendor default".
  const urlChanged = provider !== undefined && baseUrl.trim() !== '' && baseUrl.trim() !== provider.base_url
  // Vendor keys live in Bifrost (ADR-0018), so no family needs one here at creation; a moved
  // destination still needs the credential again, which is never sent to another address.
  const needsCredential = provider !== undefined && urlChanged && provider.credential.configured

  const mutation = useMutation({
    mutationFn: async () => {
      const extra = parseHeaderLines(headers)
      if (!provider) {
        return call(
          adminApi.POST('/organizations/{org_id}/providers', {
            params: { path: { org_id: orgId }, header: { 'Idempotency-Key': idem.current } },
            body: {
              name: name.trim(),
              family,
              ...(baseUrl.trim() && { base_url: baseUrl.trim() }),
              ...(selfHosted && { on_premises: onPremises }),
              ...(credential && { credential }),
              ...(Object.keys(extra).length > 0 && { extra_headers: extra }),
              ...(contextValue !== null && { default_context_window: contextValue }),
              timeouts,
              enabled,
            },
          }),
        )
      }
      const path = { org_id: orgId, provider_id: provider.id }
      const current = await call(adminApi.GET('/organizations/{org_id}/providers/{provider_id}', { params: { path } }))
      const patch: Schemas['ProviderPatch'] = changedFields(
        {
          name: current.data.name,
          base_url: current.data.base_url,
          enabled: current.data.enabled,
          timeouts: { ...DEFAULT_TIMEOUTS, ...current.data.timeouts },
          extra_headers: current.data.extra_headers ?? {},
          default_context_window: current.data.default_context_window ?? null,
          on_premises: current.data.on_premises,
        },
        {
          name: name.trim(),
          base_url: urlChanged ? baseUrl.trim() : current.data.base_url,
          enabled,
          timeouts,
          extra_headers: extra,
          default_context_window: contextValue,
          on_premises: selfHosted ? onPremises : current.data.on_premises,
        },
      )
      // Removed headers must be sent as null to be deleted by the merge patch.
      if (patch.extra_headers) {
        const removed = Object.keys(current.data.extra_headers ?? {}).filter((k) => !(k in extra))
        patch.extra_headers = { ...extra, ...Object.fromEntries(removed.map((k) => [k, null])) } as Record<string, string>
      }
      if (credential) patch.credential = credential
      // A new destination always carries the credential decision (credential_destination_changed):
      // without a stored credential there is nothing to move, so say so explicitly.
      else if (patch.base_url !== undefined && !current.data.credential.configured) patch.credential = null
      return call(
        adminApi.PATCH('/organizations/{org_id}/providers/{provider_id}', {
          params: { path, header: { 'If-Match': etagOf(current.response) } },
          headers: MERGE_PATCH,
          body: patch,
        }),
      )
    },
    onSuccess: ({ data, response }) => {
      void queryClient.invalidateQueries({ queryKey: keys.providers(orgId) })
      saved(orgId, response)
      onDone(data)
    },
  })

  /**
   * Reads the server default from the provider test: Ollama shows it on a loaded model
   * without its own num_ctx. Only for a saved provider, whose address the test knows.
   */
  const [readNote, setReadNote] = useState('')
  const readDefault = useMutation({
    mutationFn: (id: string) => queryClient.fetchQuery({ ...providerTestQuery(orgId, id), staleTime: 0 }),
    onSuccess: (result) => {
      const seen = result.ok ? result.default_context_window : undefined
      if (seen) setContextDefault(seen.value.toString())
      setReadNote(
        seen
          ? t('providers.form.contextRead', { model: seen.model })
          : result.ok
            ? t('providers.form.contextNotShown')
            : t('providers.form.contextReadFailed'),
      )
    },
    onError: () => setReadNote(t('providers.form.contextReadFailed')),
  })

  const err = mutation.error instanceof ApiError ? mutation.error : undefined
  const submit = (e: FormEvent) => {
    e.preventDefault()
    mutation.mutate()
  }

  return (
    <form className="grid gap-4" onSubmit={submit}>
      <div className="grid gap-4 sm:grid-cols-2">
        <Field id="p-name" label={t('providers.field.name')} error={err?.field('/name')}>
          <Input {...describedBy('p-name', err?.field('/name'))} required maxLength={200} value={name} onChange={(e) => setName(e.target.value)} />
        </Field>
        <Field id="p-family" label={t('providers.field.family')} hint={provider ? t('providers.form.familyFixed') : undefined}>
          <NativeSelect
            {...describedBy('p-family')}
            value={family}
            disabled={provider !== undefined}
            onChange={(e) => setFamily(e.target.value as ProviderFamily)}
          >
            {FAMILIES.map((f) => (
              <option key={f} value={f}>
                {t(`family.${f}`)}
              </option>
            ))}
          </NativeSelect>
        </Field>
      </div>
      <Field
        id="p-url"
        label={t('providers.field.baseUrl')}
        optional={selfHosted ? undefined : t('common.optional')}
        error={err?.field('/base_url')}
        hint={selfHosted ? t('providers.form.urlSelfHosted') : t('providers.form.urlVendor')}
      >
        <Input
          {...describedBy('p-url', err?.field('/base_url'))}
          type="url"
          required={selfHosted}
          value={baseUrl}
          placeholder={URL_PLACEHOLDER[family] ?? ''}
          onChange={(e) => setBaseUrl(e.target.value)}
        />
      </Field>
      {selfHosted && (
        <Field
          id="p-onprem"
          label={t('providers.field.onPremises')}
          hint={family === 'openai_compatible' ? t('providers.form.onPremisesChoose') : t('providers.form.onPremisesHint')}
        >
          <NativeSelect
            {...describedBy('p-onprem')}
            required
            value={onPremisesValue}
            onChange={(e) => setOnPremises(e.target.value as 'yes' | 'no')}
          >
            {onPremisesValue === '' && (
              <option value="" disabled>
                {t('providers.form.onPremisesPlaceholder')}
              </option>
            )}
            <option value="yes">{t('providers.onPremises.yes')}</option>
            <option value="no">{t('providers.onPremises.no')}</option>
          </NativeSelect>
        </Field>
      )}
      <Field
        id="p-cred"
        label={t('providers.field.credential')}
        optional={needsCredential ? undefined : t('common.optional')}
        error={err?.field('/credential')}
        hint={
          provider?.credential.configured
            ? urlChanged
              ? t('providers.form.credentialRequiredOnUrl')
              : t('providers.form.credentialKeep', { last: provider.credential.last_four ?? '' })
            : selfHosted
              ? t('providers.form.credentialSelfHosted')
              : t('providers.form.credentialVendor')
        }
      >
        <Input
          {...describedBy('p-cred', err?.field('/credential'))}
          type="password"
          autoComplete="new-password"
          required={needsCredential}
          // A saved credential is never sent back: the mask says it is there and stays.
          placeholder={
            provider?.credential.configured && !urlChanged ? `••••••••${provider.credential.last_four ?? ''}` : undefined
          }
          value={credential}
          onChange={(e) => setCredential(e.target.value)}
        />
      </Field>
      {selfHosted && (
        <Field
          id="p-context"
          label={t('providers.field.defaultContextWindow')}
          optional={t('common.optional')}
          error={err?.field('/default_context_window')}
          hint={readNote || t('providers.form.contextHint')}
        >
          <div className="flex gap-2">
            <Input
              {...describedBy('p-context', err?.field('/default_context_window'))}
              type="number"
              min={1}
              value={contextDefault}
              onChange={(e) => setContextDefault(e.target.value)}
            />
            {provider && (
              <Button
                type="button"
                variant="outline"
                disabled={readDefault.isPending}
                onClick={() => {
                  setReadNote('')
                  readDefault.mutate(provider.id)
                }}
              >
                <ScanSearch aria-hidden />
                {t('providers.form.contextReadButton')}
              </Button>
            )}
          </div>
        </Field>
      )}
      <div className="flex items-center gap-2">
        <Switch id="p-enabled" checked={enabled} onCheckedChange={setEnabled} />
        <Label htmlFor="p-enabled">{t('providers.field.enabled')}</Label>
      </div>
      <button
        type="button"
        className="text-muted-foreground hover:text-foreground flex items-center gap-1 text-sm"
        aria-expanded={advanced}
        onClick={() => setAdvanced((v) => !v)}
      >
        <ChevronRight aria-hidden className={advanced ? 'size-4 rotate-90 transition-transform' : 'size-4 transition-transform'} />
        {t('providers.form.advanced')}
      </button>
      {advanced && (
        <div className="grid gap-4">
          <div className="grid gap-4 sm:grid-cols-2">
            {TIMEOUT_FIELDS.map((f) => (
              <Field key={f} id={`p-${f}`} label={t(`providers.timeouts.${f}`)} error={err?.field(`/timeouts/${f}`)}>
                <Input
                  {...describedBy(`p-${f}`, err?.field(`/timeouts/${f}`))}
                  type="number"
                  min={f === 'connect_ms' || f === 'first_byte_ms' ? 100 : 1000}
                  step={100}
                  value={timeouts[f]}
                  onChange={(e) => setTimeouts((v) => ({ ...v, [f]: Number(e.target.value) }))}
                />
              </Field>
            ))}
          </div>
          <Field id="p-headers" label={t('providers.field.extraHeaders')} optional={t('common.optional')} hint={t('providers.form.headersHint')}>
            <Textarea
              {...describedBy('p-headers')}
              className="font-mono text-xs"
              value={headers}
              placeholder="x-tenant: team-a"
              onChange={(e) => setHeaders(e.target.value)}
            />
          </Field>
        </div>
      )}
      <ProblemAlert error={mutation.error} />
      {err?.code === 'egress_denied' && (
        <p className="text-muted-foreground text-xs">
          {me.installation_admin ? (
            <>
              {t('providers.form.egressHintAdmin')}{' '}
              <Link className="text-primary underline-offset-4 hover:underline" to="/settings">
                {t('nav.settings')}
              </Link>
            </>
          ) : (
            t('providers.form.egressHint')
          )}
        </p>
      )}
      <DialogFooter>
        <Button type="button" variant="outline" onClick={() => onDone()}>
          {t('common.cancel')}
        </Button>
        <Button type="submit" disabled={mutation.isPending}>
          {provider ? t('common.save') : t('common.create')}
        </Button>
      </DialogFooter>
    </form>
  )
}
