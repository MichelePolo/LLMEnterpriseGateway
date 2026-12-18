import { Ellipsis, MessageSquarePlus, Pencil, Trash } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'

import { ConfirmDialog } from '@/components/app/confirm-dialog'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import type { ConversationSummary } from '@/lib/chat/types'
import { useFormat } from '@/lib/format'
import { cn } from '@/lib/utils'

/**
 * The saved conversations, newest first, with rename and delete. Locked while an answer
 * streams, so the answer lands in the conversation it belongs to.
 */
export function ConversationList({
  items,
  activeId,
  locked,
  persistent,
  onNew,
  onOpen,
  onRename,
  onDelete,
  onDeleteAll,
}: {
  items: ConversationSummary[]
  activeId: string | null
  locked: boolean
  persistent: boolean
  onNew: () => void
  onOpen: (id: string) => void
  onRename: (id: string, title: string) => void
  onDelete: (id: string) => void
  onDeleteAll: () => void
}) {
  const { t } = useTranslation()
  const fmt = useFormat()
  const [renaming, setRenaming] = useState<ConversationSummary | null>(null)
  const [deleting, setDeleting] = useState<ConversationSummary | null>(null)
  const [deletingAll, setDeletingAll] = useState(false)

  return (
    <nav aria-label={t('chat.conversations')} className="flex min-h-0 flex-col gap-2">
      <Button type="button" variant="outline" className="justify-start" disabled={locked} onClick={onNew}>
        <MessageSquarePlus aria-hidden />
        {t('chat.newConversation')}
      </Button>
      <div className="min-h-0 flex-1 overflow-y-auto">
        {items.length === 0 ? (
          <p className="text-muted-foreground px-2 py-3 text-xs">{t('chat.noConversations')}</p>
        ) : (
          <ul className="grid gap-0.5">
            {items.map((c) => (
              <li key={c.id} className="group flex items-center gap-1">
                <button
                  type="button"
                  disabled={locked && c.id !== activeId}
                  aria-current={c.id === activeId ? 'true' : undefined}
                  onClick={() => onOpen(c.id)}
                  className={cn(
                    'focus-visible:ring-ring/50 grid min-w-0 flex-1 rounded-md px-2 py-1.5 text-left outline-none focus-visible:ring-2 disabled:opacity-50',
                    c.id === activeId ? 'bg-muted text-foreground' : 'text-muted-foreground hover:bg-muted hover:text-foreground',
                  )}
                >
                  <span className="truncate text-sm">{c.title}</span>
                  <span className="text-muted-foreground truncate text-xs">{fmt.relative(c.updatedAt)}</span>
                </button>
                <DropdownMenu>
                  <DropdownMenuTrigger asChild>
                    <Button type="button" variant="ghost" size="icon-sm" disabled={locked} aria-label={t('common.actionsFor', { name: c.title })}>
                      <Ellipsis aria-hidden />
                    </Button>
                  </DropdownMenuTrigger>
                  <DropdownMenuContent align="end">
                    <DropdownMenuItem onSelect={() => setRenaming(c)}>
                      <Pencil aria-hidden />
                      {t('chat.rename')}
                    </DropdownMenuItem>
                    <DropdownMenuItem variant="destructive" onSelect={() => setDeleting(c)}>
                      <Trash aria-hidden />
                      {t('common.delete')}
                    </DropdownMenuItem>
                  </DropdownMenuContent>
                </DropdownMenu>
              </li>
            ))}
          </ul>
        )}
      </div>
      <div className="text-muted-foreground grid gap-1 border-t pt-2 text-xs">
        <p>{persistent ? t('chat.browserNote') : t('chat.memoryNote')}</p>
        {items.length > 0 && (
          <Button type="button" variant="ghost" size="sm" className="justify-start px-0" disabled={locked} onClick={() => setDeletingAll(true)}>
            <Trash aria-hidden />
            {t('chat.deleteAll')}
          </Button>
        )}
      </div>
      {renaming && (
        <RenameDialog
          key={renaming.id}
          title={renaming.title}
          onClose={() => setRenaming(null)}
          onSave={(title) => {
            onRename(renaming.id, title)
            setRenaming(null)
          }}
        />
      )}
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(o) => !o && setDeleting(null)}
        title={t('chat.deleteTitle')}
        description={t('chat.deleteDescription', { title: deleting?.title ?? '' })}
        confirmLabel={t('common.delete')}
        onConfirm={() => {
          if (deleting) onDelete(deleting.id)
          setDeleting(null)
        }}
      />
      <ConfirmDialog
        open={deletingAll}
        onOpenChange={setDeletingAll}
        title={t('chat.deleteAllTitle')}
        description={t('chat.deleteAllDescription')}
        confirmLabel={t('chat.deleteAll')}
        onConfirm={() => {
          onDeleteAll()
          setDeletingAll(false)
        }}
      />
    </nav>
  )
}

function RenameDialog({ title, onClose, onSave }: { title: string; onClose: () => void; onSave: (title: string) => void }) {
  const { t } = useTranslation()
  const [value, setValue] = useState(title)
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent closeLabel={t('common.close')}>
        <DialogHeader>
          <DialogTitle>{t('chat.renameTitle')}</DialogTitle>
          <DialogDescription>{t('chat.renameDescription')}</DialogDescription>
        </DialogHeader>
        <form
          className="grid gap-4"
          onSubmit={(e) => {
            e.preventDefault()
            if (value.trim()) onSave(value.trim())
          }}
        >
          <div className="grid gap-2">
            <Label htmlFor="chat-rename">{t('chat.renameField')}</Label>
            <Input id="chat-rename" required maxLength={120} value={value} onChange={(e) => setValue(e.target.value)} />
          </div>
          <DialogFooter>
            <Button type="button" variant="outline" onClick={onClose}>
              {t('common.cancel')}
            </Button>
            <Button type="submit">{t('common.save')}</Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
