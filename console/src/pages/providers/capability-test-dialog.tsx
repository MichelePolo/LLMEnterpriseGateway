import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'

import { adminApi, call, idempotencyKey, type Schemas } from '@/api/client'
import { keys, type CapabilityTest, type Deployment } from '@/api/queries'
import { ProblemAlert } from '@/components/app/problem-alert'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Label } from '@/components/ui/label'
import { PROBES, type Probe } from '@/lib/capabilities'

type Money = Schemas['Money']

export function CapabilityTestDialog({
  orgId,
  providerId,
  deployments,
  open,
  onOpenChange,
  onStarted,
}: {
  orgId: string
  providerId: string
  deployments: Deployment[]
  open: boolean
  onOpenChange: (open: boolean) => void
  onStarted: () => void
}) {
  const { t } = useTranslation()
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-lg" closeLabel={t('common.close')}>
        <DialogHeader>
          <DialogTitle>{t('capabilityTests.dialog.title')}</DialogTitle>
          <DialogDescription>{t('capabilityTests.dialog.description')}</DialogDescription>
        </DialogHeader>
        {open && (
          <LaunchForm
            orgId={orgId}
            providerId={providerId}
            deployments={deployments}
            onDone={() => {
              onStarted()
              onOpenChange(false)
            }}
            onCancel={() => onOpenChange(false)}
          />
        )}
      </DialogContent>
    </Dialog>
  )
}

/**
 * The tests to run and what they may cost, from the estimate of the control plane. Each
 * deployment is launched on its own, with its own estimate as its ceiling: a vendor
 * deployment never spends more than the admin saw, whatever the others cost.
 */
function LaunchForm({
  orgId,
  providerId,
  deployments,
  onDone,
  onCancel,
}: {
  orgId: string
  providerId: string
  deployments: Deployment[]
  onDone: () => void
  onCancel: () => void
}) {
  const { t, i18n } = useTranslation()
  const queryClient = useQueryClient()
  const [probes, setProbes] = useState<Probe[]>([...PROBES])
  const [acceptUnknown, setAcceptUnknown] = useState(false)
  const ids = deployments.map((d) => d.id)
  const chosen = PROBES.filter((p) => probes.includes(p))

  const estimate = useQuery({
    queryKey: ['org', orgId, 'capability-estimate', ids, chosen],
    queryFn: async () =>
      (
        await call(
          adminApi.POST('/organizations/{org_id}/capability-tests/estimate', {
            params: { path: { org_id: orgId } },
            body: { deployment_ids: ids, probes: chosen },
          }),
        )
      ).data,
    enabled: ids.length > 0 && chosen.length > 0,
    retry: false,
    staleTime: 0,
  })
  const lines = estimate.data?.deployments ?? []
  const needsUnknown = lines.some((l) => l.confirmation === 'accept_unknown_cost')

  const launch = useMutation({
    mutationFn: async () => {
      const started: CapabilityTest[] = []
      for (const line of lines) {
        const r = await call(
          adminApi.POST('/organizations/{org_id}/capability-tests', {
            params: { path: { org_id: orgId }, header: { 'Idempotency-Key': idempotencyKey() } },
            body: {
              deployment_ids: [line.deployment_id],
              probes: chosen,
              ...(line.confirmation === 'max_cost' && line.estimate && { max_cost_per_deployment: line.estimate }),
              ...(line.confirmation === 'accept_unknown_cost' && { accept_unknown_cost: true }),
            },
          }),
        )
        started.push(...r.data.data)
      }
      return started
    },
    onSettled: () => void queryClient.invalidateQueries({ queryKey: keys.capabilityTests(orgId, providerId) }),
    onSuccess: (started) => {
      toast.success(t('capabilityTests.dialog.started', { count: started.length }))
      onDone()
    },
  })

  const money = (m: Money) =>
    new Intl.NumberFormat(i18n.language, { style: 'currency', currency: m.currency, maximumFractionDigits: 6 }).format(
      Number(m.amount),
    )
  const nameOf = (id: string) => deployments.find((d) => d.id === id)?.name ?? id
  const ready = chosen.length > 0 && lines.length > 0 && !estimate.isFetching && (!needsUnknown || acceptUnknown)

  return (
    <form
      className="grid gap-4"
      onSubmit={(e) => {
        e.preventDefault()
        if (ready) launch.mutate()
      }}
    >
      <fieldset className="grid gap-2">
        <legend className="mb-1 text-sm font-medium">{t('capabilityTests.dialog.probes')}</legend>
        <div className="grid gap-2 sm:grid-cols-2">
          {PROBES.map((p) => (
            <div key={p} className="flex items-center gap-2">
              <Checkbox
                id={`probe-${p}`}
                checked={probes.includes(p)}
                onCheckedChange={(c) => setProbes((s) => (c === true ? [...s, p] : s.filter((x) => x !== p)))}
              />
              <Label htmlFor={`probe-${p}`}>{t(`capability.${p}`)}</Label>
            </div>
          ))}
        </div>
      </fieldset>
      <div className="grid gap-2">
        <p className="text-sm font-medium">{t('capabilityTests.dialog.costs')}</p>
        {estimate.isFetching ? (
          <p className="text-muted-foreground text-sm">{t('capabilityTests.dialog.estimating')}</p>
        ) : (
          <ul className="grid gap-1 text-sm">
            {lines.map((l) => (
              <li key={l.deployment_id} className="flex flex-wrap justify-between gap-2">
                <span className="font-medium">{nameOf(l.deployment_id)}</span>
                <span className="text-muted-foreground tabular-nums">
                  {l.local
                    ? t('capabilityTests.dialog.local')
                    : l.estimate
                      ? t('capabilityTests.dialog.estimate', { amount: money(l.estimate) })
                      : t('capabilityTests.dialog.unknown')}
                </span>
              </li>
            ))}
          </ul>
        )}
        <ProblemAlert error={estimate.error} />
      </div>
      {needsUnknown && (
        <div className="flex items-center gap-2">
          <Checkbox id="accept-unknown" checked={acceptUnknown} onCheckedChange={(c) => setAcceptUnknown(c === true)} />
          <Label htmlFor="accept-unknown">{t('capabilityTests.dialog.acceptUnknown')}</Label>
        </div>
      )}
      <ProblemAlert error={launch.error} />
      <DialogFooter>
        <Button type="button" variant="outline" onClick={onCancel}>
          {t('common.cancel')}
        </Button>
        <Button type="submit" disabled={!ready || launch.isPending}>
          {t('capabilityTests.dialog.start')}
        </Button>
      </DialogFooter>
    </form>
  )
}
