import { useQuery } from '@tanstack/react-query'

import { adminApi, call } from '@/api/client'

/** Whether the first-run setup is still required (public endpoint, no token). */
export function useSetupStatus() {
  return useQuery({
    queryKey: ['setup'],
    queryFn: async () => (await call(adminApi.GET('/setup'))).data,
    staleTime: Infinity,
  })
}
