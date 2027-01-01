import { lineDiff, visible, type DiffLine } from '@/lib/definition'
import { cn } from '@/lib/utils'

const STYLE: Record<DiffLine['type'], string> = {
  same: '',
  added: 'bg-success-subtle text-success-subtle-foreground',
  removed: 'bg-destructive-subtle text-destructive-subtle-foreground',
}
const SIGN: Record<DiffLine['type'], string> = { same: ' ', added: '+', removed: '−' }

/**
 * Two texts line by line, for a `<pre>`. `null` is a side that is not there. `labels` says
 * to a screen reader what the signs and the colors say to the eye.
 */
export function DiffText({
  before,
  after,
  labels,
}: {
  before: string | null
  after: string | null
  labels: { removed: string; added: string }
}) {
  const whole = (type: DiffLine['type'], text: string | null) => (text ?? '').split('\n').map((l) => ({ type, text: l }))
  let lines: DiffLine[]
  if (before === null) lines = after === null ? [] : whole('added', after)
  else lines = after === null ? whole('removed', before) : lineDiff(before, after)
  return lines.map((l, i) => (
    <span key={i} className={cn('block', STYLE[l.type])}>
      {l.type !== 'same' && <span className="sr-only">{labels[l.type]}: </span>}
      <span aria-hidden>{SIGN[l.type]} </span>
      {visible(l.text)}
    </span>
  ))
}
