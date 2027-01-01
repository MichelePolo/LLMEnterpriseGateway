import { useMutation, useQuery } from '@tanstack/react-query'
import { ArrowLeft, CircleAlert, Info, KeyRound, ShieldAlert, Undo2 } from 'lucide-react'
import { useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Link, useNavigate, useParams } from 'react-router'

import { adminApi, ApiError, call, reasonHeader, type Schemas } from '@/api/client'
import { keys } from '@/api/queries'
import { useOrganization } from '@/auth/organization'
import { Field } from '@/components/app/field'
import { PageHeader } from '@/components/app/page-header'
import { ProblemAlert } from '@/components/app/problem-alert'
import { QueryState } from '@/components/app/query-state'
import { StatusBadge } from '@/components/app/status-badge'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { useCodeMessage } from '@/lib/problems'
import { useResourceName } from '@/lib/resources'
import { useSaveFeedback } from '@/lib/save-feedback'
import { NoOrganization } from '@/pages/no-organization'
import { NotFoundPage } from '@/pages/not-found-page'

import { ChangeList } from './change-list'
import { useNames } from './names'
import { VersionsAdminOnly } from './versions-page'

type Plan = Schemas['RollbackPlan']
const PATH = '/organizations/{org_id}/config/versions/{version}/rollback'

export function RollbackPage() {
  const { current, isOrgAdmin } = useOrganization()
  const { version = '' } = useParams()
  if (!current) return <NoOrganization />
  if (!isOrgAdmin) return <VersionsAdminOnly />
  if (!/^[1-9]\d{0,15}$/.test(version)) return <NotFoundPage />
  return <Rollback key={`${current.organization_id}/${version}`} orgId={current.organization_id} version={Number(version)} />
}

/** What going back would do, read before doing it: the plan is a rollback run and undone. */
function Rollback({ orgId, version }: { orgId: string; version: number }) {
  const { t } = useTranslation()
  const navigate = useNavigate()
  const saved = useSaveFeedback()
  const path = { org_id: orgId, version }
  const plan = useQuery({
    queryKey: keys.rollbackPlan(orgId, version),
    queryFn: async () =>
      (await call(adminApi.POST(PATH, { params: { path, query: { dry_run: true }, header: { 'If-Match': '*' } } }))).data,
    // What is confirmed is what was read: the plan changes only when asked to.
    gcTime: 0,
    staleTime: Infinity,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  })
  const apply = useMutation({
    mutationFn: ({ on, reason }: { on: Plan; reason: string }) =>
      call(
        adminApi.POST(PATH, {
          params: {
            path,
            query: { dry_run: false },
            header: { 'If-Match': `"${on.current_version}"`, ...reasonHeader(reason) },
          },
        }),
      ),
    onSuccess: ({ data, response }) => {
      saved(orgId, response, t('versions.rollback.done', { version }))
      void navigate(`/versions?from=${data.current_version}&to=${data.new_version}`)
    },
    onError: (err) => {
      // Someone saved in the meantime, or a check changed its answer: the plan read is old.
      if (err instanceof ApiError && [409, 412, 422].includes(err.status)) void plan.refetch()
    },
  })
  return (
    <>
      <Button asChild variant="ghost" size="sm" className="-ml-2 w-fit">
        <Link to="/versions">
          <ArrowLeft aria-hidden />
          {t('nav.versions')}
        </Link>
      </Button>
      <PageHeader title={t('versions.rollback.title', { version })} description={t('versions.rollback.description')} />
      <ProblemAlert error={apply.error} />
      <QueryState query={plan} rows={6}>
        {(p) => (
          <>
            <PlanSummary orgId={orgId} plan={p} />
            {p.valid && p.changes.length + p.protections.length > 0 && (
              <ConfirmForm
                // A new plan has to be read again.
                key={plan.dataUpdatedAt}
                plan={p}
                pending={apply.isPending || plan.isFetching}
                onConfirm={(reason) => apply.mutate({ on: p, reason })}
              />
            )}
          </>
        )}
      </QueryState>
    </>
  )
}

function Section({ title, description, children }: { title: string; description?: string; children: ReactNode }) {
  return (
    <Card>
      <CardHeader>
        <CardTitle>
          <h2>{title}</h2>
        </CardTitle>
        {description && <CardDescription>{description}</CardDescription>}
      </CardHeader>
      <CardContent className="grid gap-3">{children}</CardContent>
    </Card>
  )
}

function PlanSummary({ orgId, plan }: { orgId: string; plan: Plan }) {
  const { t } = useTranslation()
  const names = useNames(orgId, [plan.from_version, plan.current_version])
  const resourceName = useResourceName()
  const codeMessage = useCodeMessage()
  const version = plan.from_version
  const consequences = plan.disabled.length + plan.detached_credentials.length + plan.unroutable_models.length
  const nothing = plan.changes.length + plan.protections.length === 0
  return (
    <>
      {plan.problems.length > 0 && (
        <Alert variant="destructive">
          <CircleAlert aria-hidden />
          <AlertTitle>{t('versions.rollback.problems')}</AlertTitle>
          <AlertDescription>
            <ul className="list-disc pl-4">
              {plan.problems.map((p, i) => (
                <li key={i} className="wrap-anywhere">
                  {resourceName(p.resource_type)} <strong>{p.name ?? p.resource_id}</strong>: {codeMessage(p.code, p.detail)}
                </li>
              ))}
            </ul>
          </AlertDescription>
        </Alert>
      )}
      {nothing && plan.valid && (
        <Alert variant="info">
          <Info aria-hidden />
          <AlertTitle>{t('versions.rollback.nothing')}</AlertTitle>
          <AlertDescription>{t('versions.rollback.nothingHint')}</AlertDescription>
        </Alert>
      )}
      {plan.protections.length > 0 && (
        <Section title={t('versions.rollback.protections')} description={t('versions.rollback.protectionsHint')}>
          <ChangeList changes={plan.protections} names={names} />
        </Section>
      )}
      {consequences > 0 && (
        <Section title={t('versions.rollback.consequences')} description={t('versions.rollback.consequencesHint')}>
          <ul className="grid gap-2 text-sm">
            {plan.disabled.map((r) => (
              <Consequence key={`off/${r.resource_id}`} badge={t('versions.rollback.turnedOff')} resource={r}>
                {t(`versions.rollback.reason.${r.reason}`)}
              </Consequence>
            ))}
            {plan.detached_credentials.map((r) => (
              <Consequence key={`key/${r.resource_id}`} badge={t('versions.rollback.detached')} resource={r}>
                {t('versions.rollback.detachedHint')}
              </Consequence>
            ))}
            {plan.unroutable_models.map((r) => (
              <Consequence key={`model/${r.resource_id}`} badge={t('versions.rollback.unroutable')} resource={r}>
                {t('versions.rollback.unroutableHint')}
              </Consequence>
            ))}
          </ul>
        </Section>
      )}
      {plan.changes.length > 0 && (
        <Section title={t('versions.rollback.changes')} description={t('versions.rollback.changesHint')}>
          <ChangeList changes={plan.changes} names={names} />
        </Section>
      )}
      {plan.not_restored.length > 0 && (
        <Section title={t('versions.rollback.notRestored')} description={t('versions.rollback.notRestoredHint', { version })}>
          <ChangeList changes={plan.not_restored} names={names} stays={version} />
        </Section>
      )}
      {plan.changed_keys_total > 0 && (
        <Section
          title={t('versions.rollback.keys')}
          description={t('versions.rollback.keysHint', { version })}
        >
          <ul className="grid gap-2 text-sm">
            {plan.changed_keys.map((k) => (
              <li key={k.id} className="flex flex-wrap items-center gap-2">
                <KeyRound aria-hidden className="text-muted-foreground size-4" />
                <span className="font-medium wrap-anywhere">{k.name}</span>
                <StatusBadge tone={k.status === 'active' ? 'success' : k.status === 'expiring' ? 'warning' : 'neutral'}>
                  {t(`keys.status.${k.status}`)}
                </StatusBadge>
                <span className="text-muted-foreground">{t('versions.rollback.keyVersion', { version: k.last_version })}</span>
              </li>
            ))}
          </ul>
          {plan.changed_keys_total > plan.changed_keys.length && (
            <p className="text-muted-foreground text-sm">
              {t('versions.rollback.keysMore', { count: plan.changed_keys_total - plan.changed_keys.length })}
            </p>
          )}
        </Section>
      )}
    </>
  )
}

function Consequence({
  badge,
  resource,
  children,
}: {
  badge: string
  resource: Schemas['RollbackResource']
  children: ReactNode
}) {
  const resourceName = useResourceName()
  return (
    <li className="flex flex-wrap items-center gap-x-2 gap-y-1">
      <StatusBadge tone="warning">{badge}</StatusBadge>
      <span>
        {resourceName(resource.resource_type)} <strong className="font-medium wrap-anywhere">{resource.name}</strong>
      </span>
      <span className="text-muted-foreground">{children}</span>
    </li>
  )
}

/** The reason, and, when a protection changes, a separate word that it was read. */
function ConfirmForm({ plan, pending, onConfirm }: { plan: Plan; pending: boolean; onConfirm: (reason: string) => void }) {
  const { t } = useTranslation()
  const [reason, setReason] = useState('')
  const [read, setRead] = useState(false)
  const protections = plan.protections.length > 0
  return (
    <Section title={t('versions.rollback.confirm')}>
      <form
        className="grid gap-4"
        onSubmit={(e) => {
          e.preventDefault()
          onConfirm(reason)
        }}
      >
        <Field id="rb-reason" label={t('versions.rollback.reasonLabel')} optional={t('common.optional')} hint={t('versions.rollback.reasonHint')}>
          <Input id="rb-reason" aria-describedby="rb-reason-hint" maxLength={500} value={reason} onChange={(e) => setReason(e.target.value)} />
        </Field>
        {protections && (
          <div className="flex items-start gap-2">
            <Checkbox id="rb-read" className="mt-0.5" checked={read} onCheckedChange={(c) => setRead(c === true)} />
            <Label htmlFor="rb-read" className="leading-normal">
              <span className="flex items-start gap-1.5">
                <ShieldAlert aria-hidden className="text-warning mt-0.5 size-4 shrink-0" />
                {t('versions.rollback.read', { count: plan.protections.length })}
              </span>
            </Label>
          </div>
        )}
        <div className="flex flex-wrap items-center justify-end gap-3">
          <Button type="submit" disabled={pending || (protections && !read)}>
            <Undo2 aria-hidden />
            {t('versions.rollback.submit', { version: plan.from_version })}
          </Button>
        </div>
      </form>
    </Section>
  )
}
