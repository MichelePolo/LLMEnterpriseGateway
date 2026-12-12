import { render, screen } from '@testing-library/react'
import { describe, expect, it } from 'vitest'

import { StatusBadge } from '@/components/app/status-badge'

describe('StatusBadge', () => {
  it('uses the semantic tokens of its tone', () => {
    render(<StatusBadge tone="success">Operativo</StatusBadge>)
    const badge = screen.getByText('Operativo')
    expect(badge.dataset.tone).toBe('success')
    expect(badge.className).toContain('bg-success-subtle')
    expect(badge.className).toContain('text-success-subtle-foreground')
  })

  it('defaults to neutral', () => {
    render(<StatusBadge>?</StatusBadge>)
    expect(screen.getByText('?').dataset.tone).toBe('neutral')
  })
})
