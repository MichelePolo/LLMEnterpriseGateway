import { CheckCheck, FlaskConical, TriangleAlert } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'

import { adminApi, call, etagOf, type Schemas } from '@/api/client'
import { isActive, keys, useCapabilityTests, type CapabilityTest, type Deployment } from '@/api/queries'
import { ProblemAlert } from '@/components/app/problem-alert'
import { StatusBadge, type StatusTone } from '@/components/app/status-badge'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { PROBES, toApply, verdict, type ObservedCapability, type Probe, type Verdict } from '@/lib/capabilities'
import { useFormat } from '@/lib/format'
import { useAction } from '@/lib/use-action'

import { CapabilityTestDialog } from './capability-test-dialog'

type ProbeCode = Schemas['ProbeResult']['code']

const TONE: Record<Verdict, StatusTone> = {
  confirmed: 'success',
  confirmedNo: 'neutral',
  contradicted: 'destructive',
  extra: 'info',
  inconclusive: 'warning',
  stale: 'neutral',
  untested: 'neutral',
}

const declaredOf = (d: Deployment) => Object.fromEntries(PROBES.map((p) => [p, d.capabilities[p]])) as Record<Probe, boolean | undefined>
const observedOf = (d: Deployment) => (d.observed_capabilities ?? {}) as Partial<Record<Probe, ObservedCapability>>

/**
 * The capability matrix of a provider (ADR-0056): for each deployment and each tested
 * capability, what is declared next to what the latest test observed. A declared
 * capability a test contradicts stands out; «Applica» writes the outcomes that change the
 * capabilities, and only an organization admin starts tests or applies them.
 */
export function CapabilityTests({
  orgId,
  providerId,
  deployments,
  isOrgAdmin,
}: {
  orgId: string
  providerId: string
  deployments: Deployment[]
  isOrgAdmin: boolean
}) {
  const { t } = useTranslation()
  const fmt = useFormat()
  const tests = useCapabilityTests(orgId, providerId)
  const [selected, setSelected] = useState<string[]>([])
  const [launching, setLaunching] = useState(false)

  // Newest first: the first test of a deployment is its latest, the first active one its current.
  const latest = new Map<string, CapabilityTest>()
  const active = new Map<string, CapabilityTest>()
  for (const test of tests.data ?? []) {
    if (!latest.has(test.deployment_id)) latest.set(test.deployment_id, test)
    if (isActive(test) && !active.has(test.deployment_id)) active.set(test.deployment_id, test)
  }
  const contradicted = deployments
    .flatMap((d) => PROBES.map((p) => verdict(declaredOf(d)[p], observedOf(d)[p])))
    .filter((v) => v === 'contradicted').length

  const apply = useAction({
    orgId,
    invalidate: [keys.deployments(orgId, providerId), keys.models(orgId)],
    success: t('capabilityTests.applied'),
    run: async ({ deployment, capabilities }: { deployment: Deployment; capabilities: Probe[] }) => {
      const path = { org_id: orgId, provider_id: providerId, deployment_id: deployment.id }
      const cur = await call(
        adminApi.GET('/organizations/{org_id}/providers/{provider_id}/deployments/{deployment_id}', { params: { path } }),
      )
      return call(
        adminApi.POST('/organizations/{org_id}/providers/{provider_id}/deployments/{deployment_id}/observed-capabilities/apply', {
          params: { path, header: { 'If-Match': etagOf(cur.response) } },
          body: { capabilities },
        }),
      )
    },
  })

  const selectable = deployments.filter((d) => !active.has(d.id))
  const chosen = selectable.filter((d) => selected.includes(d.id))
  const toggle = (id: string, on: boolean) => setSelected((s) => (on ? [...s, id] : s.filter((x) => x !== id)))
  const allOn = selectable.length > 0 && chosen.length === selectable.length

  const lastTested = (d: Deployment) =>
    Object.values(observedOf(d))
      .map((o) => o?.tested_at)
      .filter((x): x is string => Boolean(x))
      .sort()
      .at(-1)

  return (
    <section className="grid gap-3" aria-labelledby="capability-tests-title">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <h2 id="capability-tests-title" className="text-lg font-semibold">
            {t('capabilityTests.title')}
          </h2>
          <p className="text-muted-foreground text-sm">{t('capabilityTests.description')}</p>
        </div>
        {isOrgAdmin && (
          <Button disabled={chosen.length === 0} onClick={() => setLaunching(true)}>
            <FlaskConical aria-hidden />
            {t('capabilityTests.run')}
          </Button>
        )}
      </div>
      {contradicted > 0 && (
        <Alert variant="destructive">
          <TriangleAlert aria-hidden />
          <AlertDescription>{t('capabilityTests.contradicted', { count: contradicted })}</AlertDescription>
        </Alert>
      )}
      <ProblemAlert error={tests.error} />
      <Table>
        <TableHeader>
          <TableRow>
            {isOrgAdmin && (
              <TableHead className="w-8">
                <Checkbox
                  aria-label={t('capabilityTests.selectAll')}
                  checked={allOn}
                  disabled={selectable.length === 0}
                  onCheckedChange={(c) => setSelected(c === true ? selectable.map((d) => d.id) : [])}
                />
              </TableHead>
            )}
            <TableHead>{t('capabilityTests.deployment')}</TableHead>
            {PROBES.map((p) => (
              <TableHead key={p}>{t(`capability.${p}`)}</TableHead>
            ))}
            {isOrgAdmin && (
              <TableHead className="w-10">
                <span className="sr-only">{t('common.actions')}</span>
              </TableHead>
            )}
          </TableRow>
        </TableHeader>
        <TableBody>
          {deployments.map((d) => {
            const running = active.get(d.id)
            const changes = toApply(declaredOf(d), observedOf(d))
            const node = latest.get(d.id)?.tested_on
            return (
              <TableRow key={d.id}>
                {isOrgAdmin && (
                  <TableCell>
                    <Checkbox
                      aria-label={t('capabilityTests.select', { name: d.name })}
                      checked={!running && selected.includes(d.id)}
                      disabled={Boolean(running)}
                      onCheckedChange={(c) => toggle(d.id, c === true)}
                    />
                  </TableCell>
                )}
                <TableCell>
                  <span className="grid justify-items-start gap-1">
                    <span className="font-medium">{d.name}</span>
                    <span className="text-muted-foreground font-mono text-xs">{d.upstream_model}</span>
                    {running ? (
                      <StatusBadge tone="info">{t(`capabilityTests.state.${running.state}`)}</StatusBadge>
                    ) : (
                      <span className="text-muted-foreground text-xs" title={node?.node_name && t('capabilityTests.testedOn', { name: node.node_name })}>
                        {lastTested(d)
                          ? t('capabilityTests.lastTestedAt', { date: fmt.dateTime(lastTested(d)) })
                          : t('capabilityTests.never')}
                      </span>
                    )}
                  </span>
                </TableCell>
                {PROBES.map((p) => (
                  <TableCell key={p}>
                    <Cell declared={declaredOf(d)[p]} observed={observedOf(d)[p]} />
                  </TableCell>
                ))}
                {isOrgAdmin && (
                  <TableCell>
                    {changes.length > 0 && (
                      <Button
                        variant="outline"
                        size="sm"
                        aria-label={t('capabilityTests.applyFor', { name: d.name })}
                        disabled={apply.isPending}
                        onClick={() => apply.mutate({ deployment: d, capabilities: changes })}
                      >
                        <CheckCheck aria-hidden />
                        {t('capabilityTests.apply')}
                      </Button>
                    )}
                  </TableCell>
                )}
              </TableRow>
            )
          })}
        </TableBody>
      </Table>
      <CapabilityTestDialog
        orgId={orgId}
        providerId={providerId}
        deployments={chosen}
        open={launching}
        onOpenChange={setLaunching}
        onStarted={() => setSelected([])}
      />
    </section>
  )
}

/** One cell: the declared value, then what the latest test says of it. */
function Cell({ declared, observed }: { declared: boolean | undefined; observed: ObservedCapability | undefined }) {
  const { t } = useTranslation()
  const fmt = useFormat()
  const v = verdict(declared, observed)
  const said = t(declared ? 'capabilityTests.declared.yes' : 'capabilityTests.declared.no')
  const code = observed && t(`capabilityTests.code.${observed.code as ProbeCode}`)
  const title = observed
    ? t('capabilityTests.cellTitle', { declared: said, code, date: fmt.dateTime(observed.tested_at) }) +
      (observed.stale ? ` (${t('capabilityTests.staleHint')})` : '')
    : t('capabilityTests.cellUntested', { declared: said })
  return (
    <span className="grid justify-items-start gap-1" title={title}>
      <span className="text-muted-foreground text-xs">{said}</span>
      <StatusBadge tone={TONE[v]}>{t(`capabilityTests.verdict.${v}`)}</StatusBadge>
      {(v === 'contradicted' || v === 'inconclusive') && <span className="text-muted-foreground text-xs">{code}</span>}
    </span>
  )
}
