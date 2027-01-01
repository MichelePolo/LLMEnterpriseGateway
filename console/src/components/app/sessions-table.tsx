import { X } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'

import type { ConsoleSession } from '@/api/queries'
import { ConfirmDialog } from '@/components/app/confirm-dialog'
import { StatusBadge } from '@/components/app/status-badge'
import { Button } from '@/components/ui/button'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { useFormat } from '@/lib/format'
import { browserOf } from '@/lib/user-agent'

/** Open console sessions, each with its close button; the one in use ends with the logout. */
export function SessionsTable({
  sessions,
  people = false,
  onClose,
}: {
  sessions: ConsoleSession[]
  /** Also says whose session it is. */
  people?: boolean
  onClose: (session: ConsoleSession) => void
}) {
  const { t } = useTranslation()
  const fmt = useFormat()
  const [closing, setClosing] = useState<ConsoleSession | null>(null)
  const name = (s: ConsoleSession) => browserOf(s.user_agent) ?? t('sessions.unknownBrowser')
  return (
    <>
      <Table>
        <TableHeader>
          <TableRow>
            {people && <TableHead>{t('access.field.person')}</TableHead>}
            <TableHead>{t('sessions.browser')}</TableHead>
            <TableHead>{t('sessions.address')}</TableHead>
            <TableHead>{t('sessions.started')}</TableHead>
            <TableHead>{t('sessions.lastSeen')}</TableHead>
            <TableHead className="w-10">
              <span className="sr-only">{t('common.actions')}</span>
            </TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {sessions.map((s) => (
            <TableRow key={s.id}>
              {people && (
                <TableCell>
                  <div className="font-medium">{s.display_name}</div>
                  <div className="text-muted-foreground text-xs">{s.email}</div>
                </TableCell>
              )}
              <TableCell title={s.user_agent ?? undefined}>
                {name(s)}
                {s.current && (
                  <StatusBadge tone="info" className="ml-2">
                    {t('sessions.current')}
                  </StatusBadge>
                )}
              </TableCell>
              <TableCell className="font-mono text-xs">{s.ip ?? '—'}</TableCell>
              <TableCell title={fmt.dateTime(s.created_at)}>{fmt.relative(s.created_at)}</TableCell>
              <TableCell title={fmt.dateTime(s.last_seen_at)}>{fmt.relative(s.last_seen_at)}</TableCell>
              <TableCell>
                {!s.current && (
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    aria-label={t(people ? 'sessions.closeOf' : 'sessions.closeFor', { name: name(s), person: s.display_name })}
                    onClick={() => setClosing(s)}
                  >
                    <X aria-hidden />
                  </Button>
                )}
              </TableCell>
            </TableRow>
          ))}
        </TableBody>
      </Table>
      <ConfirmDialog
        open={closing !== null}
        onOpenChange={(o) => !o && setClosing(null)}
        title={t('sessions.closeTitle')}
        description={closing && t(people ? 'sessions.closeOfDescription' : 'sessions.closeDescription', { name: name(closing), person: closing.display_name })}
        confirmLabel={t('sessions.close')}
        onConfirm={() => closing && onClose(closing)}
      />
    </>
  )
}
