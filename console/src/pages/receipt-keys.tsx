import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Ban, FileSignature } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'

import { adminApi, call, fetchAll, type Schemas } from '@/api/client'
import { keys, type ReceiptKey } from '@/api/queries'
import { CopyButton } from '@/components/app/copy-button'
import { Field } from '@/components/app/field'
import { ProblemAlert } from '@/components/app/problem-alert'
import { QueryState } from '@/components/app/query-state'
import { StatusBadge } from '@/components/app/status-badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { NativeSelect } from '@/components/ui/native-select'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { useFormat } from '@/lib/format'

type Reason = Schemas['ReceiptKeyRevocationReason']

const REASONS: Reason[] = ['compromised', 'unspecified']
const TONE = { active: 'success', retired: 'neutral', revoked: 'destructive' } as const

/** Enough of a thumbprint to tell the keys of a table apart; the copy button has it all. */
const short = (kid: string) => `${kid.slice(0, 12)}…`

/**
 * The keys the nodes sign receipts with (ADR-0061), retired ones included, and the public
 * address whoever verifies a receipt downloads them from. A rotation is asked to a node, in
 * the list of the nodes; here a key that may have been copied is revoked.
 */
export function ReceiptKeysCard() {
  const { t } = useTranslation()
  const fmt = useFormat()
  const list = useQuery({
    queryKey: keys.receiptKeys,
    queryFn: () =>
      fetchAll<ReceiptKey>((cursor) => call(adminApi.GET('/installation/receipt-keys', { params: { query: { limit: 200, cursor } } }))),
    refetchInterval: 15_000,
  })
  const [revoking, setRevoking] = useState<ReceiptKey | null>(null)
  const address = `${window.location.origin}/admin/v1/receipt-keys`
  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <FileSignature aria-hidden className="size-4" />
          {t('settings.receiptKeys.title')}
        </CardTitle>
        <CardDescription>{t('settings.receiptKeys.description')}</CardDescription>
      </CardHeader>
      <CardContent className="grid gap-4">
        <div className="grid gap-1.5">
          <p className="text-sm font-medium">{t('settings.receiptKeys.address')}</p>
          <div className="flex items-center gap-2">
            <code className="bg-muted flex-1 overflow-x-auto rounded-md px-2.5 py-2 font-mono text-xs break-all">{address}</code>
            <CopyButton value={address} ariaLabel={t('settings.receiptKeys.copyAddress')} />
          </div>
        </div>
        <QueryState query={list} rows={2}>
          {(rows) =>
            rows.length === 0 ? (
              <p className="text-muted-foreground text-sm">{t('settings.receiptKeys.empty')}</p>
            ) : (
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead>{t('settings.receiptKeys.node')}</TableHead>
                    <TableHead>{t('settings.receiptKeys.key')}</TableHead>
                    <TableHead>{t('settings.receiptKeys.state')}</TableHead>
                    <TableHead>{t('settings.receiptKeys.registered')}</TableHead>
                    <TableHead>{t('settings.receiptKeys.ended')}</TableHead>
                    <TableHead className="w-10">
                      <span className="sr-only">{t('common.actions')}</span>
                    </TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {rows.map((k) => (
                    <TableRow key={k.kid}>
                      <TableCell className="font-medium">{k.node_name}</TableCell>
                      <TableCell>
                        <span className="flex items-center gap-2">
                          <code className="font-mono text-xs" title={k.kid}>{short(k.kid)}</code>
                          <CopyButton value={k.kid} ariaLabel={t('settings.receiptKeys.copyKey', { key: short(k.kid) })} />
                        </span>
                      </TableCell>
                      <TableCell>
                        <StatusBadge tone={TONE[k.status]} title={t(`settings.receiptKeys.statusHint.${k.status}`)}>
                          {t(`settings.receiptKeys.status.${k.status}`)}
                        </StatusBadge>
                      </TableCell>
                      <TableCell>{fmt.dateTime(k.registered_at)}</TableCell>
                      <TableCell>{fmt.dateTime(k.revoked_at ?? k.retired_at)}</TableCell>
                      <TableCell>
                        {k.status !== 'revoked' && (
                          <Button
                            variant="ghost"
                            size="icon-sm"
                            aria-label={t('settings.receiptKeys.revokeFor', { key: short(k.kid), node: k.node_name })}
                            onClick={() => setRevoking(k)}
                          >
                            <Ban aria-hidden />
                          </Button>
                        )}
                      </TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            )
          }
        </QueryState>
      </CardContent>
      {revoking && <RevokeKeyDialog target={revoking} onClose={() => setRevoking(null)} />}
    </Card>
  )
}

/** Not a rotation, and it cannot be undone: the dialog says both, and asks for the public reason. */
function RevokeKeyDialog({ target, onClose }: { target: ReceiptKey; onClose: () => void }) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const [reason, setReason] = useState<Reason>('compromised')
  const revoke = useMutation({
    mutationFn: () =>
      call(adminApi.POST('/installation/receipt-keys/{kid}/revoke', { params: { path: { kid: target.kid } }, body: { reason } })),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: keys.receiptKeys })
      void queryClient.invalidateQueries({ queryKey: keys.nodes })
      toast.success(t('settings.receiptKeys.revoked'))
      onClose()
    },
  })
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent closeLabel={t('common.close')}>
        <DialogHeader>
          <DialogTitle>{t('settings.receiptKeys.revokeTitle', { node: target.node_name })}</DialogTitle>
          <DialogDescription>{t('settings.receiptKeys.revokeDescription')}</DialogDescription>
        </DialogHeader>
        <form
          className="grid gap-4"
          onSubmit={(e) => {
            e.preventDefault()
            revoke.mutate()
          }}
        >
          <p className="text-sm">{t(target.status === 'active' ? 'settings.receiptKeys.revokeActive' : 'settings.receiptKeys.revokeRetired')}</p>
          <Field id="rk-reason" label={t('settings.receiptKeys.reason')} hint={t('settings.receiptKeys.reasonHint')}>
            <NativeSelect id="rk-reason" aria-describedby="rk-reason-hint" value={reason} onChange={(e) => setReason(e.target.value as Reason)}>
              {REASONS.map((r) => (
                <option key={r} value={r}>
                  {t(`settings.receiptKeys.reasons.${r}`)}
                </option>
              ))}
            </NativeSelect>
          </Field>
          <ProblemAlert error={revoke.error} />
          <DialogFooter>
            <Button type="button" variant="outline" onClick={onClose}>
              {t('common.cancel')}
            </Button>
            <Button type="submit" variant="destructive" disabled={revoke.isPending}>
              {t('settings.receiptKeys.revoke')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
