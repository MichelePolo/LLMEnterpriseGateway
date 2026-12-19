import { useInfiniteQuery, useQuery } from '@tanstack/react-query'
import { FileSearch, ShieldCheck } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { TFunction } from 'i18next'

import { adminApi, call, type Schemas } from '@/api/client'
import { EmptyState } from '@/components/app/empty-state'
import { QueryState } from '@/components/app/query-state'
import { StatusBadge } from '@/components/app/status-badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { useFormat } from '@/lib/format'

type Summary = Schemas['PayloadSummary']
type Body = Schemas['PayloadBody']

/** "12 KB", "1.2 MB". */
// oxlint-disable-next-line react/only-export-components
export function sizeLabel(bytes: number, lng = 'it'): string {
  const units = ['B', 'KB', 'MB']
  let n = bytes
  let i = 0
  while (n >= 1024 && i < units.length - 1) {
    n /= 1024
    i++
  }
  return `${new Intl.NumberFormat(lng, { maximumFractionDigits: i === 0 ? 0 : 1 }).format(n)} ${units[i]}`
}

/** The content of a body as text for display: JSON indented, text as it is. */
// oxlint-disable-next-line react/only-export-components
export function bodyText(b: Body): string {
  return b.encoding === 'json' ? JSON.stringify(b.content, null, 2) : String(b.content ?? '')
}

/** What the size line of a body says besides the size: put back together from a stream, cut, vectors left out. */
// oxlint-disable-next-line react/only-export-components
export function bodyNotes(t: TFunction, b: Body): string[] {
  const notes: string[] = []
  // A stream is stored as the body the dialect gives without streaming (payload schema 0.1.2).
  if (b.reassembled) notes.push(t('payloads.dialog.reassembled'))
  if (b.truncated) notes.push(t('payloads.dialog.truncated'))
  // An embeddings response is stored without its vectors (docs/spec/canonical-model.md#embedding).
  if (b.omitted?.includes('vectors')) notes.push(t('payloads.dialog.vectorsOmitted'))
  return notes
}

function statusTone(s: Summary['status']) {
  return s === 'success' ? 'success' : s === 'error' ? 'destructive' : 'warning'
}

function redactionsLine(t: TFunction, r: Record<string, number> | undefined): string {
  const entries = Object.entries(r ?? {})
  if (entries.length === 0) return t('payloads.noRedactions')
  return entries.map(([rule, n]) => `${t(`payloads.rule.${rule}`, { defaultValue: rule })}: ${n}`).join(' · ')
}

/** Recorded payloads of the organization, for payload readers (newest first). */
export function RecordedPayloads({ orgId, projectId, from, to }: { orgId: string; projectId?: string; from: string; to: string }) {
  const { t } = useTranslation()
  const fmt = useFormat()
  const [open, setOpen] = useState<Summary | null>(null)
  const list = useInfiniteQuery({
    queryKey: ['org', orgId, 'payloads', projectId ?? '', from, to],
    initialPageParam: undefined as string | undefined,
    queryFn: async ({ pageParam }) =>
      (
        await call(
          adminApi.GET('/organizations/{org_id}/payloads', {
            params: {
              path: { org_id: orgId },
              query: {
                limit: 50,
                from,
                to,
                ...(projectId && { project_id: projectId }),
                ...(pageParam && { cursor: pageParam }),
              },
            },
          }),
        )
      ).data,
    getNextPageParam: (last) => last.next_cursor ?? undefined,
  })
  return (
    <Card>
      <CardHeader>
        <CardTitle>{t('payloads.title')}</CardTitle>
        <CardDescription>{t('payloads.description')}</CardDescription>
      </CardHeader>
      <CardContent className="grid gap-3">
        <QueryState query={list} rows={3}>
          {(data) => {
            const rows = data.pages.flatMap((p) => p.data)
            if (rows.length === 0) return <EmptyState icon={FileSearch} title={t('payloads.empty.title')} description={t('payloads.empty.description')} />
            return (
              <>
                <Table>
                  <TableHeader>
                    <TableRow>
                      <TableHead>{t('payloads.col.time')}</TableHead>
                      <TableHead>{t('payloads.col.model')}</TableHead>
                      <TableHead>{t('payloads.col.key')}</TableHead>
                      <TableHead>{t('payloads.col.status')}</TableHead>
                      <TableHead className="text-right">{t('payloads.col.size')}</TableHead>
                      <TableHead>
                        <span className="sr-only">{t('common.actions')}</span>
                      </TableHead>
                    </TableRow>
                  </TableHeader>
                  <TableBody>
                    {rows.map((r) => (
                      <TableRow key={r.request_id}>
                        <TableCell className="whitespace-nowrap">{fmt.dateTime(r.captured_at)}</TableCell>
                        <TableCell>
                          <span className="font-mono text-xs">{r.model}</span>
                          <span className="text-muted-foreground text-xs"> · {t(`payloads.dialect.${r.dialect}`)}</span>
                          {r.stream && <span className="text-muted-foreground text-xs"> · {t('payloads.stream')}</span>}
                        </TableCell>
                        <TableCell className="font-mono text-xs">{r.key_id}</TableCell>
                        <TableCell>
                          <StatusBadge tone={statusTone(r.status)}>{t(`payloads.status.${r.status}`)}</StatusBadge>
                        </TableCell>
                        <TableCell className="text-right tabular-nums">{sizeLabel(r.size_bytes)}</TableCell>
                        <TableCell className="text-right">
                          <Button variant="ghost" size="sm" onClick={() => setOpen(r)}>
                            {t('payloads.open')}
                          </Button>
                        </TableCell>
                      </TableRow>
                    ))}
                  </TableBody>
                </Table>
                {list.hasNextPage && (
                  <div>
                    <Button variant="outline" size="sm" disabled={list.isFetchingNextPage} onClick={() => void list.fetchNextPage()}>
                      {t('payloads.more')}
                    </Button>
                  </div>
                )}
              </>
            )
          }}
        </QueryState>
      </CardContent>
      {open && <PayloadDialog summary={open} onOpenChange={(o) => !o && setOpen(null)} />}
    </Card>
  )
}

function PayloadDialog({ summary, onOpenChange }: { summary: Summary; onOpenChange: (o: boolean) => void }) {
  const { t } = useTranslation()
  const fmt = useFormat()
  // Each read is audited: never cached or retried behind the user's back.
  const payload = useQuery({
    queryKey: ['payload', summary.request_id],
    gcTime: 0,
    retry: false,
    refetchOnWindowFocus: false,
    queryFn: async () =>
      (
        await call(
          adminApi.GET('/payloads/{request_id}', {
            params: { path: { request_id: summary.request_id } },
          }),
        )
      ).data,
  })
  return (
    <Dialog open onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-4xl" closeLabel={t('common.close')}>
        <DialogHeader>
          <DialogTitle>{t('payloads.dialog.title')}</DialogTitle>
          <DialogDescription className="font-mono text-xs">{summary.request_id}</DialogDescription>
        </DialogHeader>
        <QueryState query={payload} rows={6}>
          {(p) => (
            <div className="grid gap-4 text-sm">
              <dl className="grid grid-cols-[max-content_1fr] gap-x-4 gap-y-1">
                <dt className="text-muted-foreground">{t('payloads.col.time')}</dt>
                <dd>{fmt.dateTime(p.captured_at)}</dd>
                <dt className="text-muted-foreground">{t('payloads.dialog.expires')}</dt>
                <dd>{fmt.dateTime(p.expires_at)}</dd>
                <dt className="text-muted-foreground">{t('payloads.col.model')}</dt>
                <dd>
                  <span className="font-mono text-xs">{p.model}</span> · {t(`payloads.dialect.${p.dialect}`)}
                </dd>
                <dt className="text-muted-foreground">{t('payloads.dialog.tenant')}</dt>
                <dd className="font-mono text-xs">
                  {p.project_id} / {p.key_id}
                </dd>
                <dt className="text-muted-foreground">{t('payloads.dialog.redaction')}</dt>
                <dd className="flex items-center gap-1.5">
                  {p.redacted && <ShieldCheck aria-hidden className="text-success size-4" />}
                  {p.redacted ? redactionsLine(t, p.redactions) : t('payloads.dialog.notRedacted')}
                </dd>
              </dl>
              <BodyView label={t('payloads.dialog.request')} body={p.request} />
              {p.response ? (
                <BodyView label={t('payloads.dialog.response')} body={p.response} />
              ) : (
                <p className="text-muted-foreground">{t(p.stream && p.redacted ? 'payloads.dialog.noResponseStream' : 'payloads.dialog.noResponse')}</p>
              )}
              <p className="text-muted-foreground text-xs">{t('payloads.dialog.audited')}</p>
            </div>
          )}
        </QueryState>
      </DialogContent>
    </Dialog>
  )
}

function BodyView({ label, body }: { label: string; body: Body }) {
  const { t } = useTranslation()
  const vectorsOmitted = body.omitted?.includes('vectors') ?? false
  return (
    <section className="grid gap-1.5" aria-label={label}>
      <div className="flex items-baseline justify-between gap-2">
        <h3 className="font-medium">{label}</h3>
        <span className="text-muted-foreground text-xs">
          {[sizeLabel(body.size_bytes), ...bodyNotes(t, body)].join(' · ')}
        </span>
      </div>
      <pre className="bg-muted max-h-80 overflow-auto rounded-md border p-3 font-mono text-xs break-words whitespace-pre-wrap">{bodyText(body)}</pre>
      {vectorsOmitted && <p className="text-muted-foreground text-xs">{t('payloads.dialog.vectorsOmittedHint')}</p>}
    </section>
  )
}
