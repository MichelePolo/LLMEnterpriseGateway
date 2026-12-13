import type { UseQueryResult } from '@tanstack/react-query'
import type { ReactNode } from 'react'

import { ProblemAlert } from '@/components/app/problem-alert'
import { Skeleton } from '@/components/ui/skeleton'

/** Loading skeleton, error banner or content of a query. */
export function QueryState<T>({
  query,
  children,
  rows = 3,
}: {
  query: Pick<UseQueryResult<T>, 'data' | 'error' | 'isPending'>
  children: (data: T) => ReactNode
  rows?: number
}) {
  if (query.isPending) {
    return (
      <div className="grid gap-2" aria-busy="true">
        {Array.from({ length: rows }, (_, i) => (
          <Skeleton key={i} className="h-9 w-full" />
        ))}
      </div>
    )
  }
  if (query.error) return <ProblemAlert error={query.error} />
  return <>{children(query.data as T)}</>
}
