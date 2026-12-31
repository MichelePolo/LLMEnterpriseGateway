import { useMutation, useQueryClient } from '@tanstack/react-query'
import { ChevronRight } from 'lucide-react'
import { useRef, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'

import { ApiError, adminApi, call, etagOf, idempotencyKey, type Schemas } from '@/api/client'
import { keys, useProjects, type McpServer } from '@/api/queries'
import { useMe } from '@/auth/session'
import { Field } from '@/components/app/field'
import { ProblemAlert } from '@/components/app/problem-alert'
import { QueryState } from '@/components/app/query-state'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { NativeSelect } from '@/components/ui/native-select'
import { Switch } from '@/components/ui/switch'
import { describedBy } from '@/lib/field'
import { changedFields, MERGE_PATCH } from '@/lib/merge-patch'
import { useSaveFeedback } from '@/lib/save-feedback'

/** Create or edit an MCP server. The credential is write-only: empty means "keep it". */
export function McpServerFormDialog({
  orgId,
  server,
  open,
  onOpenChange,
  onCreated,
}: {
  orgId: string
  server?: McpServer
  open: boolean
  onOpenChange: (open: boolean) => void
  onCreated?: (server: McpServer) => void
}) {
  const { t } = useTranslation()
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-h-[90dvh] overflow-y-auto sm:max-w-xl" closeLabel={t('common.close')}>
        <DialogHeader>
          <DialogTitle>{server ? t('mcp.form.editTitle', { name: server.name }) : t('mcp.form.createTitle')}</DialogTitle>
          <DialogDescription>{t('mcp.form.description')}</DialogDescription>
        </DialogHeader>
        {open && (
          <McpServerForm
            orgId={orgId}
            server={server}
            onDone={(saved) => {
              onOpenChange(false)
              if (!server && saved) onCreated?.(saved)
            }}
          />
        )}
      </DialogContent>
    </Dialog>
  )
}

function McpServerForm({ orgId, server, onDone }: { orgId: string; server?: McpServer; onDone: (saved?: McpServer) => void }) {
  const { t } = useTranslation()
  const me = useMe()
  const queryClient = useQueryClient()
  const saved = useSaveFeedback()
  const idem = useRef(idempotencyKey())
  const projects = useProjects(orgId)
  const [name, setName] = useState(server?.name ?? '')
  const [url, setUrl] = useState(server?.url ?? '')
  const [onPremises, setOnPremises] = useState<'' | 'yes' | 'no'>(server ? (server.on_premises ? 'yes' : 'no') : '')
  const [credential, setCredential] = useState('')
  const [removeCredential, setRemoveCredential] = useState(false)
  const [header, setHeader] = useState(server?.credential_header ?? '')
  const [allProjects, setAllProjects] = useState(server?.all_projects ?? false)
  const [projectIds, setProjectIds] = useState<string[]>(server?.project_ids ?? [])
  const [seconds, setSeconds] = useState(String((server?.timeout_ms ?? 60_000) / 1000))
  const [elicitation, setElicitation] = useState(server?.elicitation ?? false)
  const [enabled, setEnabled] = useState(server?.enabled ?? true)
  const [advanced, setAdvanced] = useState(false)

  const configured = server?.credential.configured ?? false
  // A credential is never sent to another address, nor in another header.
  const moved = server !== undefined && (url.trim() !== server.url || header.trim() !== (server.credential_header ?? ''))
  const needsCredential = configured && moved && !removeCredential

  const mutation = useMutation({
    mutationFn: async () => {
      const fields = {
        url: url.trim(),
        credential_header: header.trim() || null,
        on_premises: onPremises === 'yes',
        all_projects: allProjects,
        project_ids: projectIds,
        timeout_ms: Math.round(Number(seconds) * 1000),
        elicitation,
        enabled,
      }
      if (!server) {
        return call(
          adminApi.POST('/organizations/{org_id}/mcp-servers', {
            params: { path: { org_id: orgId }, header: { 'Idempotency-Key': idem.current } },
            body: { name: name.trim(), ...fields, ...(credential && { credential }) },
          }),
        )
      }
      const path = { org_id: orgId, mcp_server_id: server.id }
      const current = await call(adminApi.GET('/organizations/{org_id}/mcp-servers/{mcp_server_id}', { params: { path } }))
      const patch: Schemas['McpServerPatch'] = changedFields<typeof fields>(current.data, fields)
      if (removeCredential) patch.credential = null
      else if (credential) patch.credential = credential
      return call(
        adminApi.PATCH('/organizations/{org_id}/mcp-servers/{mcp_server_id}', {
          params: { path, header: { 'If-Match': etagOf(current.response) } },
          headers: MERGE_PATCH,
          body: patch,
        }),
      )
    },
    onSuccess: ({ data, response }) => {
      void queryClient.invalidateQueries({ queryKey: keys.mcpServers(orgId) })
      saved(orgId, response)
      onDone(data)
    },
  })
  const err = mutation.error instanceof ApiError ? mutation.error : undefined
  const submit = (e: FormEvent) => {
    e.preventDefault()
    mutation.mutate()
  }

  return (
    <form className="grid gap-4" onSubmit={submit}>
      <Field id="m-name" label={t('mcp.field.name')} error={err?.field('/name')} hint={server ? t('mcp.form.nameFixed') : t('mcp.form.nameHint')}>
        <Input
          {...describedBy('m-name', err?.field('/name'))}
          required
          disabled={server !== undefined}
          maxLength={63}
          autoComplete="off"
          pattern="(?!.*__)[a-z0-9]([a-z0-9_\-]*[a-z0-9])?"
          className="font-mono"
          value={name}
          onChange={(e) => setName(e.target.value)}
        />
      </Field>
      <Field id="m-url" label={t('mcp.field.url')} error={err?.field('/url')} hint={t('mcp.form.urlHint')}>
        <Input
          {...describedBy('m-url', err?.field('/url'))}
          type="url"
          required
          maxLength={2048}
          placeholder="https://mcp.example.com/mcp"
          value={url}
          onChange={(e) => setUrl(e.target.value)}
        />
      </Field>
      <Field id="m-onprem" label={t('mcp.field.onPremises')} hint={t('mcp.form.onPremisesHint')}>
        <NativeSelect {...describedBy('m-onprem')} required value={onPremises} onChange={(e) => setOnPremises(e.target.value as 'yes' | 'no')}>
          {onPremises === '' && (
            <option value="" disabled>
              {t('mcp.form.onPremisesPlaceholder')}
            </option>
          )}
          <option value="yes">{t('providers.onPremises.yes')}</option>
          <option value="no">{t('providers.onPremises.no')}</option>
        </NativeSelect>
      </Field>
      <Field
        id="m-cred"
        label={t('mcp.field.credential')}
        optional={needsCredential ? undefined : t('common.optional')}
        error={err?.field('/credential')}
        hint={
          needsCredential
            ? t('mcp.form.credentialAgain')
            : configured && !removeCredential
              ? t('mcp.form.credentialKeep', { last: server?.credential.last_four ?? '' })
              : t('mcp.form.credentialHint')
        }
      >
        <Input
          {...describedBy('m-cred', err?.field('/credential'))}
          type="password"
          autoComplete="new-password"
          required={needsCredential}
          disabled={removeCredential}
          placeholder={configured && !moved ? `••••••••${server?.credential.last_four ?? ''}` : undefined}
          value={credential}
          onChange={(e) => setCredential(e.target.value)}
        />
      </Field>
      {configured && (
        <CheckRow
          id="m-cred-remove"
          label={t('mcp.form.credentialRemove')}
          checked={removeCredential}
          onChange={(on) => {
            setRemoveCredential(on)
            if (on) setCredential('')
          }}
        />
      )}
      <fieldset className="grid gap-2">
        <legend className="mb-1 text-sm font-medium">{t('mcp.form.pickProjects')}</legend>
        <CheckRow id="m-all-projects" label={t('mcp.form.allProjects')} checked={allProjects} onChange={setAllProjects} />
        {!allProjects && (
          <QueryState query={projects} rows={1}>
            {(list) => {
              // An archived project has no working key; one already chosen can be taken off.
              const shown = list.filter((p) => p.status === 'active' || projectIds.includes(p.id))
              if (shown.length === 0) return <p className="text-muted-foreground text-sm">{t('mcp.form.noProjects')}</p>
              return (
                <div className="grid max-h-40 gap-2 overflow-y-auto py-1 pl-6">
                  {shown.map((p) => (
                    <CheckRow
                      key={p.id}
                      id={`m-project-${p.id}`}
                      label={p.name}
                      checked={projectIds.includes(p.id)}
                      onChange={(on) => setProjectIds((ids) => (on ? [...ids, p.id] : ids.filter((id) => id !== p.id)))}
                    />
                  ))}
                </div>
              )
            }}
          </QueryState>
        )}
      </fieldset>
      <div className="flex items-center gap-2">
        <Switch id="m-enabled" checked={enabled} onCheckedChange={setEnabled} />
        <Label htmlFor="m-enabled">{t('mcp.field.enabled')}</Label>
      </div>
      <button
        type="button"
        className="text-muted-foreground hover:text-foreground flex items-center gap-1 text-sm"
        aria-expanded={advanced}
        onClick={() => setAdvanced((v) => !v)}
      >
        <ChevronRight aria-hidden className={advanced ? 'size-4 rotate-90 transition-transform' : 'size-4 transition-transform'} />
        {t('mcp.form.advanced')}
      </button>
      {advanced && (
        <div className="grid gap-4">
          <div className="grid gap-4 sm:grid-cols-2">
            <Field
              id="m-header"
              label={t('mcp.field.credentialHeader')}
              optional={t('common.optional')}
              error={err?.field('/credential_header')}
              hint={t('mcp.form.headerHint')}
            >
              <Input
                {...describedBy('m-header', err?.field('/credential_header'))}
                maxLength={100}
                pattern="[A-Za-z0-9\-]+"
                className="font-mono"
                placeholder="x-api-key"
                value={header}
                onChange={(e) => setHeader(e.target.value)}
              />
            </Field>
            <Field id="m-timeout" label={t('mcp.form.timeout')} error={err?.field('/timeout_ms')}>
              <Input
                {...describedBy('m-timeout', err?.field('/timeout_ms'))}
                type="number"
                required
                min={1}
                max={600}
                step="any"
                value={seconds}
                onChange={(e) => setSeconds(e.target.value)}
              />
            </Field>
          </div>
          <div className="grid gap-1.5">
            <CheckRow id="m-elicitation" label={t('mcp.field.elicitation')} checked={elicitation} onChange={setElicitation} />
            <p className="text-muted-foreground text-xs">{t('mcp.form.elicitationHint')}</p>
          </div>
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
          {server ? t('common.save') : t('common.create')}
        </Button>
      </DialogFooter>
    </form>
  )
}

function CheckRow({ id, label, checked, onChange }: { id: string; label: string; checked: boolean; onChange: (on: boolean) => void }) {
  return (
    <div className="flex items-center gap-2">
      <Checkbox id={id} checked={checked} onCheckedChange={(v) => onChange(v === true)} />
      <Label htmlFor={id} className="font-normal">
        {label}
      </Label>
    </div>
  )
}
