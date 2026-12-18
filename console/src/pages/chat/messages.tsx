import { Brain, FileText, Image as ImageIcon, RotateCcw, TriangleAlert } from 'lucide-react'
import { memo, useMemo } from 'react'
import { useTranslation } from 'react-i18next'

import { CopyButton } from '@/components/app/copy-button'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { formatBytes } from '@/lib/chat/attachments'
import { chatMarkdown } from '@/lib/chat/markdown'
import type { AssistantMessage, Attachment, ChatFailure, UserMessage } from '@/lib/chat/types'
import { renderBlocks } from '@/lib/markdown-blocks'
import { cn } from '@/lib/utils'

/** Typography of model output: descendant variants, semantic palette only. */
const PROSE = cn(
  'min-w-0 text-sm leading-7 break-words',
  '[&_h1]:mt-4 [&_h1]:mb-2 [&_h1]:text-xl [&_h1]:font-semibold',
  '[&_h2]:mt-4 [&_h2]:mb-2 [&_h2]:text-lg [&_h2]:font-semibold',
  '[&_h3]:mt-3 [&_h3]:mb-1 [&_h3]:font-semibold',
  '[&_p]:my-2 [&_strong]:font-semibold [&_del]:line-through',
  '[&_ul]:my-2 [&_ul]:list-disc [&_ul]:pl-6 [&_ol]:my-2 [&_ol]:list-decimal [&_ol]:pl-6 [&_li]:my-0.5',
  '[&_a]:text-primary [&_a]:underline [&_a]:underline-offset-4',
  '[&_:not(pre)>code]:bg-muted [&_:not(pre)>code]:rounded [&_:not(pre)>code]:px-1.5 [&_:not(pre)>code]:py-0.5 [&_:not(pre)>code]:font-mono [&_:not(pre)>code]:text-xs',
  '[&_pre]:bg-muted [&_pre]:overflow-x-auto [&_pre]:rounded-lg [&_pre]:border [&_pre]:p-4 [&_pre]:pr-14 [&_pre]:font-mono [&_pre]:text-xs [&_pre]:leading-6',
  '[&_table]:my-3 [&_table]:block [&_table]:overflow-x-auto [&_table]:border-collapse [&_table]:text-left',
  '[&_th]:border-b [&_th]:px-3 [&_th]:py-1.5 [&_th]:font-medium [&_td]:border-b [&_td]:px-3 [&_td]:py-1.5 [&_td]:align-top',
  '[&_blockquote]:text-muted-foreground [&_blockquote]:border-l-2 [&_blockquote]:pl-4',
  '[&_hr]:my-4',
)

let renderer: ReturnType<typeof chatMarkdown> | undefined
const markdown = () => (renderer ??= chatMarkdown())

/** Model output rendered with mdlib-pure: memoized, so a frame redraws only what changed. */
const Markdown = memo(function Markdown({ text, className }: { text: string; className?: string }) {
  const { t } = useTranslation()
  const content = useMemo(() => renderBlocks(markdown().toVNodes(text), t('chat.copyCode')), [text, t])
  return <div className={cn(PROSE, className)}>{content}</div>
})

/** An attachment as a chip: never displayed inline, so nothing is fetched or decoded. */
export function AttachmentChip({ attachment, onRemove, removeLabel }: { attachment: Attachment; onRemove?: () => void; removeLabel?: string }) {
  const Icon = attachment.kind === 'image' ? ImageIcon : FileText
  return (
    <span className="bg-muted text-foreground inline-flex max-w-full items-center gap-1.5 rounded-md border px-2 py-1 text-xs">
      <Icon aria-hidden className="text-muted-foreground size-3.5 shrink-0" />
      <span className="truncate">{attachment.name}</span>
      <span className="text-muted-foreground shrink-0">{formatBytes(attachment.size)}</span>
      {onRemove && (
        <button
          type="button"
          className="text-muted-foreground hover:text-foreground focus-visible:ring-ring/50 -mr-0.5 rounded px-0.5 outline-none focus-visible:ring-2"
          aria-label={removeLabel}
          onClick={onRemove}
        >
          ×
        </button>
      )}
    </span>
  )
}

export function UserMessageView({ message }: { message: UserMessage }) {
  const { t } = useTranslation()
  return (
    <div className="flex justify-end">
      <div className="bg-secondary text-secondary-foreground grid max-w-[85%] gap-2 rounded-2xl px-4 py-2.5">
        <span className="sr-only">{t('chat.you')}</span>
        {message.attachments.length > 0 && (
          <div className="flex flex-wrap gap-1.5">
            {message.attachments.map((a, i) => (
              <AttachmentChip key={i} attachment={a} />
            ))}
          </div>
        )}
        {message.text && <p className="text-sm leading-6 break-words whitespace-pre-wrap">{message.text}</p>}
      </div>
    </div>
  )
}

/** The sentence for a failed turn, with the node's own words underneath. */
function useFailureText() {
  const { t } = useTranslation()
  return (failure: ChatFailure, gatewayUrl: string): string => {
    switch (failure.kind) {
      case 'network':
        return t('chat.failure.network', { url: gatewayUrl })
      case 'rate_limited':
        return failure.retryAfter ? t('chat.failure.rate_limitedRetry', { seconds: failure.retryAfter }) : t('chat.failure.rate_limited')
      default:
        return t(`chat.failure.${failure.kind}`)
    }
  }
}

function Reasoning({ message, streaming }: { message: AssistantMessage; streaming: boolean }) {
  const { t } = useTranslation()
  const thinking = message.blocks.filter((b) => b.type === 'thinking')
  const text = thinking.map((b) => b.thinking).join('\n\n').trim()
  const redacted = message.blocks.some((b) => b.type === 'redacted_thinking')
  const answering = message.blocks.some((b) => b.type === 'text')
  const finished = !streaming && !message.error
  if (thinking.length === 0 && !redacted) {
    return message.reasoningRequested && finished && message.stopReason !== 'aborted' ? (
      <p className="text-muted-foreground text-xs">{t('chat.thinkingMissing')}</p>
    ) : null
  }
  const live = streaming && !answering
  return (
    <div className="grid gap-1">
      {text ? (
        <details className="group bg-muted/50 rounded-lg border px-3 py-2" open={live || undefined}>
          <summary className="text-muted-foreground flex cursor-pointer items-center gap-1.5 text-xs font-medium select-none">
            <Brain aria-hidden className={cn('size-3.5', live && 'animate-pulse')} />
            {live ? t('chat.thinkingLive') : t('chat.thinking')}
          </summary>
          <Markdown text={text} className="text-muted-foreground mt-2 text-xs leading-5" />
          <p className="text-muted-foreground mt-2 text-xs italic">{t('chat.thinkingSummary')}</p>
        </details>
      ) : (
        !live && <p className="text-muted-foreground text-xs">{t('chat.thinkingHidden')}</p>
      )}
      {live && !text && (
        <p className="text-muted-foreground flex items-center gap-1.5 text-xs">
          <Brain aria-hidden className="size-3.5 animate-pulse" />
          {t('chat.thinkingLive')}
        </p>
      )}
      {redacted && <p className="text-muted-foreground text-xs">{t('chat.thinkingRedacted')}</p>}
    </div>
  )
}

export function AssistantMessageView({
  message,
  streaming,
  gatewayUrl,
  onRetry,
}: {
  message: AssistantMessage
  streaming: boolean
  gatewayUrl: string
  onRetry?: () => void
}) {
  const { t } = useTranslation()
  const failureText = useFailureText()
  const answer = message.blocks.flatMap((b) => (b.type === 'text' ? [b.text] : [])).join('\n\n')
  const stop = message.stopReason
  const note = stop && ['max_tokens', 'refusal', 'aborted', 'pause_turn'].includes(stop) ? stop : null
  const usage = message.usage
  return (
    <div className="grid gap-2" aria-busy={streaming || undefined}>
      <Reasoning message={message} streaming={streaming} />
      {answer && <Markdown text={answer} />}
      {streaming && !answer && message.blocks.length === 0 && (
        <span className="bg-muted-foreground/60 inline-block size-2 animate-pulse rounded-full" aria-label={t('common.loading')} />
      )}
      {note && <p className="text-muted-foreground text-xs">{t(`chat.stopReason.${note as 'max_tokens'}`)}</p>}
      {message.error && (
        <Alert variant="destructive">
          <TriangleAlert aria-hidden />
          <AlertTitle>{failureText(message.error, gatewayUrl)}</AlertTitle>
          {(message.error.detail || onRetry || message.error.kind === 'rejected') && (
            <AlertDescription>
              {message.error.detail && <p className="font-mono text-xs break-words">{message.error.detail}</p>}
              {message.error.kind === 'rejected' && message.reasoningRequested && <p>{t('chat.failure.reasoningHint')}</p>}
              {onRetry && (
                <Button type="button" variant="outline" size="sm" className="mt-2" onClick={onRetry}>
                  <RotateCcw aria-hidden />
                  {t('common.retry')}
                </Button>
              )}
            </AlertDescription>
          )}
        </Alert>
      )}
      {!streaming && (answer || usage) && (
        <div className="text-muted-foreground flex flex-wrap items-center gap-x-3 gap-y-1 text-xs">
          <span className="font-mono">{message.model}</span>
          {usage?.inputTokens !== undefined && usage.outputTokens !== undefined && (
            <span>{t('chat.tokens', { input: usage.inputTokens, output: usage.outputTokens })}</span>
          )}
          {answer && <CopyButton value={answer} ariaLabel={t('chat.copyAnswer')} />}
        </div>
      )}
    </div>
  )
}
