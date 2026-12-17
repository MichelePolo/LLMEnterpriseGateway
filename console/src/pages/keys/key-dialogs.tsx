import { useMutation, useQueryClient } from '@tanstack/react-query'
import { useRef, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'

import { ApiError, adminApi, call, etagOf, idempotencyKey } from '@/api/client'
import { keys, useClientAccess, useModels, type ApiKey } from '@/api/queries'
import { Field } from '@/components/app/field'
import { ProblemAlert } from '@/components/app/problem-alert'
import { SecretOnce } from '@/components/app/secret-once'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { NativeSelect } from '@/components/ui/native-select'
import { describedBy } from '@/lib/field'
import { MERGE_PATCH } from '@/lib/merge-patch'
import { useSaveFeedback } from '@/lib/save-feedback'

import { ClientUrls } from './client-urls'

/** End of the chosen day in local time, as RFC 3339; null when no date is set. */
function endOfDay(date: string): string | null {
  if (!date) return null
  const d = new Date(`${date}T23:59:59`)
  return d.toISOString()
}

function dateInput(iso?: string | null): string {
  if (!iso) return ''
  const d = new Date(iso)
  const pad = (n: number) => String(n).padStart(2, '0')
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`
}

/** Create a key (secret shown once) or edit name, expiry and allowed models. */
export function KeyFormDialog({
  orgId,
  projectId,
  apiKey,
  open,
  onOpenChange,
}: {
  orgId: string
  projectId: string
  apiKey?: ApiKey
  open: boolean
  onOpenChange: (open: boolean) => void
}) {
  const { t } = useTranslation()
  const [secret, setSecret] = useState<string | null>(null)
  // Read while the form is filled in, so the URLs are there with the secret.
  useClientAccess()
  const close = () => {
    setSecret(null)
    onOpenChange(false)
  }
  return (
    <Dialog
      open={open}
      onOpenChange={(o) => {
        // A secret on screen closes only through its confirmation.
        if (!o && secret) return
        if (!o) close()
      }}
    >
      <DialogContent className="sm:max-w-xl" showCloseButton={!secret} closeLabel={t('common.close')}>
        <DialogHeader>
          <DialogTitle>{secret ? t('keys.created') : apiKey ? t('keys.form.editTitle') : t('keys.form.createTitle')}</DialogTitle>
          <DialogDescription>{secret ? t('keys.createdDescription') : t('keys.form.description')}</DialogDescription>
        </DialogHeader>
        {secret ? (
          <SecretOnce secret={secret} onDone={close}>
            <ClientUrls />
          </SecretOnce>
        ) : (
          open && <KeyForm orgId={orgId} projectId={projectId} apiKey={apiKey} onCreated={setSecret} onDone={close} />
        )}
      </DialogContent>
    </Dialog>
  )
}

function KeyForm({
  orgId,
  projectId,
  apiKey,
  onCreated,
  onDone,
}: {
  orgId: string
  projectId: string
  apiKey?: ApiKey
  onCreated: (secret: string) => void
  onDone: () => void
}) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const saved = useSaveFeedback()
  const models = useModels(orgId)
  const idem = useRef(idempotencyKey())
  const [name, setName] = useState(apiKey?.name ?? '')
  const [expires, setExpires] = useState(dateInput(apiKey?.expires_at))
  const [restrict, setRestrict] = useState((apiKey?.allowed_models?.length ?? 0) > 0)
  const [allowed, setAllowed] = useState<string[]>(apiKey?.allowed_models ?? [])

  const mutation = useMutation({
    mutationFn: async () => {
      const body = {
        name: name.trim(),
        expires_at: endOfDay(expires),
        allowed_models: restrict ? allowed : [],
      }
      const base = { org_id: orgId, project_id: projectId }
      if (!apiKey) {
        const res = await call(
          adminApi.POST('/organizations/{org_id}/projects/{project_id}/keys', {
            params: { path: base, header: { 'Idempotency-Key': idem.current } },
            body,
          }),
        )
        return { ...res, secret: res.data.secret as string | undefined }
      }
      const path = { ...base, key_id: apiKey.id }
      const cur = await call(adminApi.GET('/organizations/{org_id}/projects/{project_id}/keys/{key_id}', { params: { path } }))
      const res = await call(
        adminApi.PATCH('/organizations/{org_id}/projects/{project_id}/keys/{key_id}', {
          params: { path, header: { 'If-Match': etagOf(cur.response) } },
          headers: MERGE_PATCH,
          body,
        }),
      )
      return { ...res, secret: undefined }
    },
    onSuccess: ({ response, secret }) => {
      void queryClient.invalidateQueries({ queryKey: keys.apiKeys(orgId, projectId) })
      saved(orgId, response)
      if (secret) onCreated(secret)
      else onDone()
    },
  })
  const err = mutation.error instanceof ApiError ? mutation.error : undefined
  const submit = (e: FormEvent) => {
    e.preventDefault()
    mutation.mutate()
  }
  const [today] = useState(() => dateInput(new Date().toISOString()))

  return (
    <form className="grid gap-4" onSubmit={submit}>
      <Field id="k-name" label={t('keys.field.name')} error={err?.field('/name')} hint={t('keys.form.nameHint')}>
        <Input {...describedBy('k-name', err?.field('/name'))} required maxLength={200} value={name} onChange={(e) => setName(e.target.value)} />
      </Field>
      <Field id="k-expires" label={t('keys.field.expires')} optional={t('common.optional')} error={err?.field('/expires_at')} hint={t('keys.form.expiresHint')}>
        <Input {...describedBy('k-expires', err?.field('/expires_at'))} type="date" min={today} value={expires} onChange={(e) => setExpires(e.target.value)} />
      </Field>
      <fieldset className="grid gap-2">
        <legend className="mb-1 text-sm font-medium">{t('keys.field.models')}</legend>
        <NativeSelect aria-label={t('keys.field.models')} value={restrict ? 'some' : 'all'} onChange={(e) => setRestrict(e.target.value === 'some')}>
          <option value="all">{t('keys.form.allModels')}</option>
          <option value="some">{t('keys.form.someModels')}</option>
        </NativeSelect>
        {restrict && (
          <div className="flex flex-wrap gap-x-4 gap-y-2 pt-1">
            {(models.data ?? []).map((m) => (
              <div key={m.id} className="flex items-center gap-2">
                <Checkbox
                  id={`km-${m.id}`}
                  checked={allowed.includes(m.id)}
                  onCheckedChange={(v) => setAllowed((l) => (v === true ? [...l, m.id] : l.filter((x) => x !== m.id)))}
                />
                <Label htmlFor={`km-${m.id}`} className="font-mono font-normal">
                  {m.name}
                </Label>
              </div>
            ))}
            {models.data?.length === 0 && <p className="text-muted-foreground text-xs">{t('keys.form.noModels')}</p>}
          </div>
        )}
      </fieldset>
      <ProblemAlert error={mutation.error} />
      <DialogFooter>
        <Button type="button" variant="outline" onClick={onDone}>
          {t('common.cancel')}
        </Button>
        <Button type="submit" disabled={mutation.isPending || (restrict && allowed.length === 0)}>
          {apiKey ? t('common.save') : t('keys.form.create')}
        </Button>
      </DialogFooter>
    </form>
  )
}

const OVERLAPS = [0, 3600, 86400, 604800] as const

/** Rotation: a new key with the same settings, the old one valid for the overlap. */
export function RotateKeyDialog({
  orgId,
  projectId,
  apiKey,
  onOpenChange,
}: {
  orgId: string
  projectId: string
  apiKey: ApiKey | null
  onOpenChange: (open: boolean) => void
}) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const saved = useSaveFeedback()
  const [overlap, setOverlap] = useState<number>(86400)
  const [secret, setSecret] = useState<string | null>(null)
  const mutation = useMutation({
    mutationFn: async (k: ApiKey) => {
      const path = { org_id: orgId, project_id: projectId, key_id: k.id }
      const cur = await call(adminApi.GET('/organizations/{org_id}/projects/{project_id}/keys/{key_id}', { params: { path } }))
      return call(
        adminApi.POST('/organizations/{org_id}/projects/{project_id}/keys/{key_id}/rotate', {
          params: { path, header: { 'If-Match': etagOf(cur.response) } },
          body: { overlap_seconds: overlap },
        }),
      )
    },
    onSuccess: ({ data, response }) => {
      void queryClient.invalidateQueries({ queryKey: keys.apiKeys(orgId, projectId) })
      saved(orgId, response, t('keys.rotated'))
      setSecret(data.secret)
    },
  })
  const close = () => {
    setSecret(null)
    mutation.reset()
    onOpenChange(false)
  }
  return (
    <Dialog open={apiKey !== null} onOpenChange={(o) => !o && !secret && close()}>
      <DialogContent showCloseButton={!secret} closeLabel={t('common.close')}>
        <DialogHeader>
          <DialogTitle>{t('keys.rotateTitle', { name: apiKey?.name ?? '' })}</DialogTitle>
          <DialogDescription>{secret ? t('keys.createdDescription') : t('keys.rotateDescription')}</DialogDescription>
        </DialogHeader>
        {secret ? (
          <SecretOnce secret={secret} onDone={close} />
        ) : (
          <form
            className="grid gap-4"
            onSubmit={(e) => {
              e.preventDefault()
              if (apiKey) mutation.mutate(apiKey)
            }}
          >
            <Field id="k-overlap" label={t('keys.overlap')} hint={t('keys.overlapHint')}>
              <NativeSelect {...describedBy('k-overlap')} value={overlap} onChange={(e) => setOverlap(Number(e.target.value))}>
                {OVERLAPS.map((o) => (
                  <option key={o} value={o}>
                    {t(`keys.overlapOption.${o}`)}
                  </option>
                ))}
              </NativeSelect>
            </Field>
            <ProblemAlert error={mutation.error} />
            <DialogFooter>
              <Button type="button" variant="outline" onClick={close}>
                {t('common.cancel')}
              </Button>
              <Button type="submit" disabled={mutation.isPending}>
                {t('keys.rotate')}
              </Button>
            </DialogFooter>
          </form>
        )}
      </DialogContent>
    </Dialog>
  )
}
