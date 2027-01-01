import { useQueries } from '@tanstack/react-query'

import { adminApi, call, type Schemas } from '@/api/client'
import { keys } from '@/api/queries'

/** Names by id. */
export type Names = ReadonlyMap<string, string>

/**
 * The names of the resources of some versions: a route says only the ids of its
 * deployments. Without them (still loading, or an error) the ids are shown alone.
 */
export function useNames(orgId: string, versions: number[]): Names {
  return useQueries({
    queries: versions.map((version) => ({
      queryKey: keys.configDocument(orgId, version),
      queryFn: async () =>
        (
          await call(
            adminApi.GET('/organizations/{org_id}/config/export', { params: { path: { org_id: orgId }, query: { version } } }),
          )
        ).data,
      staleTime: Infinity,
    })),
    combine: (results) => {
      const names = new Map<string, string>()
      for (const { data } of results)
        for (const section of Object.values(data?.resources ?? {}))
          for (const [id, { name }] of Object.entries(section)) if (typeof name === 'string') names.set(id, name)
      return names
    },
  })
}

/** The ids of a field that have a name. */
export function named(field: Schemas['ConfigFieldChange'], names: Names): [string, string][] {
  const ids = new Set(JSON.stringify([field.before, field.after]).match(/[a-z]+_[0-9a-z]+/g))
  return [...ids].flatMap((id) => (names.has(id) ? [[id, names.get(id)!] as [string, string]] : []))
}
