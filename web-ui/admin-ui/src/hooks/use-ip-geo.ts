// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useQuery } from '@tanstack/react-query'
import { getGeoBatch } from '@/api/credentials'

export interface GeoInfo {
  country: string
  regionName: string
  city: string
  displayIp?: string
}

const GEO_REFRESH_MS = 2_000

export function useIpGeo(ips: string[]): Map<string, GeoInfo | null> {
  const uniqueIps = [...new Set(ips)].filter(Boolean)
  const { data } = useQuery({
    queryKey: ['ipGeo', uniqueIps],
    queryFn: ({ signal }) => getGeoBatch(uniqueIps, signal),
    enabled: uniqueIps.length > 0,
    gcTime: 0,
    retry: 1,
    refetchInterval: ({ state }) =>
      state.status === 'success' && state.data?.updating ? GEO_REFRESH_MS : false,
  })
  return new Map(Object.entries(data?.data ?? {}))
}
