import { Ban, FileText, Gauge, KeyRound, ListChecks, MoreHorizontal, Pencil, Plus, RefreshCw, ShieldCheck } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'

import { adminApi, call, etagOf } from '@/api/client'
import { keys, useApiKeys, useModels, useProjects, type ApiKey } from '@/api/queries'
import { useOrganization } from '@/auth/organization'
import { ConfirmDialog } from '@/components/app/confirm-dialog'
import { EmptyState } from '@/components/app/empty-state'
import { PageHeader } from '@/components/app/page-header'
import { QueryState } from '@/components/app/query-state'
import { StatusBadge, type StatusTone } from '@/components/app/status-badge'
import { Button } from '@/components/ui/button'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { Label } from '@/components/ui/label'
import { NativeSelect } from '@/components/ui/native-select'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { useFormat } from '@/lib/format'
import { useAction } from '@/lib/use-action'
import { EffectiveSettingsDialog, LimitsDialog } from '@/pages/limits/limits'
import { GuardrailsDialog } from '@/pages/limits/guardrails'
import { LoggingPolicyDialog } from '@/pages/limits/logging'
import { NoOrganization } from '@/pages/no-organization'

import { KeyFormDialog, RotateKeyDialog } from './key-dialogs'

const STATUS_TONE: Record<ApiKey['status'], StatusTone> = {
  active: 'success',
  expiring: 'warning',
  expired: 'neutral',
  revoked: 'destructive',
}

export function KeysPage() {
  const { current } = useOrganization()
  if (!current) return <NoOrganization />
  return <Keys orgId={current.organization_id} />
}

function Keys({ orgId }: { orgId: string }) {
  const { t } = useTranslation()
  const fmt = useFormat()
  const projects = useProjects(orgId)
  const active = (projects.data ?? []).filter((p) => p.status === 'active')
  const [chosen, setChosen] = useState<string | null>(null)
  const projectId = (active.find((p) => p.id === chosen) ?? active.find((p) => p.is_default) ?? active[0])?.id
  const apiKeys = useApiKeys(orgId, projectId)
  const models = useModels(orgId)
  const modelName = new Map((models.data ?? []).map((m) => [m.id, m.name]))

  const [editing, setEditing] = useState<ApiKey | undefined>()
  const [formOpen, setFormOpen] = useState(false)
  const [rotating, setRotating] = useState<ApiKey | null>(null)
  const [revoking, setRevoking] = useState<ApiKey | null>(null)
  const [limitsOf, setLimitsOf] = useState<ApiKey | null>(null)
  const [loggingOf, setLoggingOf] = useState<ApiKey | null>(null)
  const [guardrailsOf, setGuardrailsOf] = useState<ApiKey | null>(null)
  const [effectiveOf, setEffectiveOf] = useState<ApiKey | null>(null)

  const revoke = useAction({
    orgId,
    invalidate: [keys.apiKeys(orgId, projectId ?? '')],
    success: t('keys.revoked'),
    run: async (k: ApiKey) => {
      const path = { org_id: orgId, project_id: k.project_id, key_id: k.id }
      const cur = await call(adminApi.GET('/organizations/{org_id}/projects/{project_id}/keys/{key_id}', { params: { path } }))
      return call(
        adminApi.POST('/organizations/{org_id}/projects/{project_id}/keys/{key_id}/revoke', {
          params: { path, header: { 'If-Match': etagOf(cur.response) } },
        }),
      )
    },
  })

  const openCreate = () => {
    setEditing(undefined)
    setFormOpen(true)
  }
  const addButton = projectId && (
    <Button onClick={openCreate}>
      <Plus aria-hidden />
      {t('keys.add')}
    </Button>
  )

  return (
    <>
      <PageHeader title={t('nav.keys')} description={t('keys.description')} actions={addButton} />
      {/* The default project stays hidden while it is the only one (dashboard.md). */}
      {active.length > 1 && (
        <div className="flex max-w-sm items-center gap-2">
          <Label htmlFor="key-project" className="shrink-0">
            {t('keys.project')}
          </Label>
          <NativeSelect id="key-project" value={projectId} onChange={(e) => setChosen(e.target.value)}>
            {active.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
          </NativeSelect>
        </div>
      )}
      <QueryState
        query={{
          isPending: projects.isPending || (projectId !== undefined && apiKeys.isPending),
          error: projects.error ?? apiKeys.error,
          data: null,
        }}
      >
        {() =>
          !projectId ? (
            <EmptyState icon={KeyRound} title={t('keys.noProject.title')} description={t('keys.noProject.description')} />
          ) : (apiKeys.data ?? []).length === 0 ? (
            <EmptyState icon={KeyRound} title={t('keys.empty.title')} description={t('keys.empty.description')} action={addButton} />
          ) : (
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead>{t('keys.field.name')}</TableHead>
                  <TableHead>{t('keys.field.key')}</TableHead>
                  <TableHead>{t('keys.field.status')}</TableHead>
                  <TableHead>{t('keys.field.expires')}</TableHead>
                  <TableHead>{t('keys.field.lastUsed')}</TableHead>
                  <TableHead>{t('keys.field.models')}</TableHead>
                  <TableHead className="w-10">
                    <span className="sr-only">{t('common.actions')}</span>
                  </TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {(apiKeys.data ?? []).map((k) => {
                  const live = k.status === 'active' || k.status === 'expiring'
                  return (
                    <TableRow key={k.id}>
                      <TableCell className="font-medium">{k.name}</TableCell>
                      <TableCell className="font-mono text-xs">
                        {k.prefix}…{k.last_four}
                      </TableCell>
                      <TableCell>
                        <StatusBadge tone={STATUS_TONE[k.status]}>{t(`keys.status.${k.status}`)}</StatusBadge>
                        {live && k.creator_active === false && (
                          <StatusBadge tone="warning" className="ml-2">
                            <span title={t('keys.creatorLeftHint')}>{t('keys.creatorLeft')}</span>
                          </StatusBadge>
                        )}
                      </TableCell>
                      <TableCell title={fmt.dateTime(k.expires_at)}>{k.expires_at ? fmt.date(k.expires_at) : t('keys.never')}</TableCell>
                      <TableCell title={fmt.dateTime(k.last_used_at)}>{fmt.relative(k.last_used_at)}</TableCell>
                      <TableCell className="text-muted-foreground text-xs">
                        {k.allowed_models && k.allowed_models.length > 0
                          ? k.allowed_models.map((id) => modelName.get(id) ?? id).join(', ')
                          : t('keys.allModels')}
                      </TableCell>
                      <TableCell>
                        {live && (
                          <DropdownMenu>
                            <DropdownMenuTrigger asChild>
                              <Button variant="ghost" size="icon-sm" aria-label={t('common.actionsFor', { name: k.name })}>
                                <MoreHorizontal aria-hidden />
                              </Button>
                            </DropdownMenuTrigger>
                            <DropdownMenuContent align="end">
                              <DropdownMenuItem
                                onSelect={() => {
                                  setEditing(k)
                                  setFormOpen(true)
                                }}
                              >
                                <Pencil aria-hidden />
                                {t('common.edit')}
                              </DropdownMenuItem>
                              <DropdownMenuItem onSelect={() => setLimitsOf(k)}>
                                <Gauge aria-hidden />
                                {t('limits.edit')}
                              </DropdownMenuItem>
                              <DropdownMenuItem onSelect={() => setLoggingOf(k)}>
                                <FileText aria-hidden />
                                {t('logging.edit')}
                              </DropdownMenuItem>
                              <DropdownMenuItem onSelect={() => setGuardrailsOf(k)}>
                                <ShieldCheck aria-hidden />
                                {t('guardrails.edit')}
                              </DropdownMenuItem>
                              <DropdownMenuItem onSelect={() => setEffectiveOf(k)}>
                                <ListChecks aria-hidden />
                                {t('limits.effective.open')}
                              </DropdownMenuItem>
                              {k.status === 'active' && (
                                <DropdownMenuItem onSelect={() => setRotating(k)}>
                                  <RefreshCw aria-hidden />
                                  {t('keys.rotate')}
                                </DropdownMenuItem>
                              )}
                              <DropdownMenuItem variant="destructive" onSelect={() => setRevoking(k)}>
                                <Ban aria-hidden />
                                {t('keys.revoke')}
                              </DropdownMenuItem>
                            </DropdownMenuContent>
                          </DropdownMenu>
                        )}
                      </TableCell>
                    </TableRow>
                  )
                })}
              </TableBody>
            </Table>
          )
        }
      </QueryState>
      {projectId && (
        <>
          <KeyFormDialog orgId={orgId} projectId={projectId} apiKey={editing} open={formOpen} onOpenChange={setFormOpen} />
          <RotateKeyDialog orgId={orgId} projectId={projectId} apiKey={rotating} onOpenChange={(o) => !o && setRotating(null)} />
        </>
      )}
      {limitsOf && (
        <LimitsDialog
          target={{ level: 'key', orgId, projectId: limitsOf.project_id, keyId: limitsOf.id, name: limitsOf.name }}
          open
          onOpenChange={(o) => !o && setLimitsOf(null)}
        />
      )}
      {loggingOf && (
        <LoggingPolicyDialog
          target={{ level: 'key', orgId, projectId: loggingOf.project_id, keyId: loggingOf.id, name: loggingOf.name }}
          open
          onOpenChange={(o) => !o && setLoggingOf(null)}
        />
      )}
      {guardrailsOf && (
        <GuardrailsDialog
          target={{ level: 'key', orgId, projectId: guardrailsOf.project_id, keyId: guardrailsOf.id, name: guardrailsOf.name }}
          open
          onOpenChange={(o) => !o && setGuardrailsOf(null)}
        />
      )}
      {effectiveOf && (
        <EffectiveSettingsDialog
          orgId={orgId}
          projectId={effectiveOf.project_id}
          keyId={effectiveOf.id}
          name={effectiveOf.name}
          open
          onOpenChange={(o) => !o && setEffectiveOf(null)}
        />
      )}
      <ConfirmDialog
        open={revoking !== null}
        onOpenChange={(o) => !o && setRevoking(null)}
        title={t('keys.revokeTitle', { name: revoking?.name ?? '' })}
        description={t('keys.revokeDescription')}
        confirmLabel={t('keys.revoke')}
        onConfirm={() => revoking && revoke.mutate(revoking)}
      />
    </>
  )
}
