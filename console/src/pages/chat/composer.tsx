import { ArrowUp, Plus, Square } from 'lucide-react'
import { useId, useRef, useState, type ClipboardEvent, type KeyboardEvent, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'

import { Button } from '@/components/ui/button'
import { Textarea } from '@/components/ui/textarea'
import { IMAGE_TYPES } from '@/lib/chat/attachments'
import type { Attachment } from '@/lib/chat/types'

import { AttachmentChip } from './messages'

/** What the file picker offers: the types the chat takes (the check still runs after). */
const ACCEPT = [...IMAGE_TYPES, 'application/pdf', 'text/*', '.md,.csv,.json,.jsonl,.yaml,.yml,.toml,.xml,.ts,.tsx,.js,.py,.rs,.go,.java,.sql,.sh,.log'].join(',')

/**
 * The message box: text, attachments (button, paste; dropping is the page's), the page's
 * choices beside the attach button (`tools`), send and stop. Enter sends, Shift+Enter
 * starts a new line.
 */
export function Composer({
  attachments,
  onRemoveAttachment,
  onFiles,
  onSend,
  onStop,
  streaming,
  disabled,
  tools,
}: {
  attachments: Attachment[]
  onRemoveAttachment: (index: number) => void
  onFiles: (files: File[]) => void
  onSend: (text: string) => boolean
  onStop: () => void
  streaming: boolean
  disabled: boolean
  tools?: ReactNode
}) {
  const { t } = useTranslation()
  const hintId = useId()
  const [text, setText] = useState('')
  const picker = useRef<HTMLInputElement>(null)
  const canSend = !disabled && !streaming && (text.trim() !== '' || attachments.length > 0)

  const submit = () => {
    if (canSend && onSend(text)) setText('')
  }
  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
      e.preventDefault()
      submit()
    }
  }
  const onPaste = (e: ClipboardEvent<HTMLTextAreaElement>) => {
    const files = Array.from(e.clipboardData.files)
    if (files.length > 0) {
      e.preventDefault()
      onFiles(files)
    }
  }

  return (
    <form
      className="bg-card focus-within:ring-ring/50 grid min-w-0 gap-2 rounded-2xl border p-2 shadow-xs focus-within:ring-2"
      onSubmit={(e) => {
        e.preventDefault()
        submit()
      }}
    >
      {attachments.length > 0 && (
        <div className="flex flex-wrap gap-1.5 px-1 pt-1">
          {attachments.map((a, i) => (
            <AttachmentChip
              key={`${a.name}-${i}`}
              attachment={a}
              removeLabel={t('chat.removeAttachment', { name: a.name })}
              onRemove={() => onRemoveAttachment(i)}
            />
          ))}
        </div>
      )}
      <Textarea
        aria-label={t('chat.placeholder')}
        aria-describedby={hintId}
        placeholder={t('chat.placeholder')}
        className="max-h-60 min-h-12 resize-none border-0 bg-transparent shadow-none focus-visible:ring-0 dark:bg-transparent"
        rows={2}
        value={text}
        disabled={disabled}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={onKeyDown}
        onPaste={onPaste}
      />
      <p id={hintId} className="sr-only">
        {t('chat.composerHint')}
      </p>
      <div className="flex min-w-0 items-center gap-1">
        <input
          ref={picker}
          type="file"
          multiple
          accept={ACCEPT}
          className="hidden"
          onChange={(e) => {
            onFiles(Array.from(e.target.files ?? []))
            e.target.value = ''
          }}
        />
        <Button type="button" variant="ghost" size="icon-sm" disabled={disabled || streaming} aria-label={t('chat.attach')} title={t('chat.attach')} onClick={() => picker.current?.click()}>
          <Plus aria-hidden />
        </Button>
        <div className="flex min-w-0 flex-1 items-center gap-0.5">{tools}</div>
        {streaming ? (
          <Button type="button" size="icon-sm" variant="secondary" aria-label={t('chat.stop')} title={t('chat.stop')} onClick={onStop}>
            <Square aria-hidden className="fill-current" />
          </Button>
        ) : (
          <Button type="submit" size="icon-sm" disabled={!canSend} aria-label={t('chat.send')} title={t('chat.send')}>
            <ArrowUp aria-hidden />
          </Button>
        )}
      </div>
    </form>
  )
}
