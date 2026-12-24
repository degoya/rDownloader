/**
 * A package no unpack program was there for (RD-1650-25): its files all arrived, and it does not
 * read as finished.
 */
import { fireEvent, screen } from '@testing-library/vue'
import { describe, expect, it, vi } from 'vitest'
import { toastMock } from '@/test/mocks'

import type { DownloadPackage } from '@/api/types'
import common from '@/locales/en/common.json'
import downloads from '@/locales/en/downloads.json'
import { mountComponent, passthrough } from '@/test/mount'

import PackageGroup from './PackageGroup.vue'

vi.mock('@nuxt/ui/composables', () => toastMock())

function renderFinished(extraction: string) {
  const loadPostprocess = vi.fn(async () => [])
  mountComponent(PackageGroup, {
    plugins: [{ install: (app: { provide: (key: string, value: unknown) => void }) => app.provide('loadPostprocess', loadPostprocess) }],
    messages: { downloads, common },
    props: {
      package: {
        id: 'package-1',
        name: 'Some Release',
        state: 'completed',
        destination: '/downloads/Some Release',
        category_id: null,
        priority: 'normal',
        position: 1,
        has_password: false,
        kind: 'http',
        nzb_import_id: null,
        created_at: '2026-12-24T10:00:00Z',
        enrichment: [],
        extraction_result: extraction
      } as unknown as DownloadPackage,
      downloads: [],
      categories: [],
      selection: 'none',
      open: false,
      complete: true,
      packageRate: 0,
      packageEta: null,
      dragging: false,
      canPause: false,
      canResume: false,
      controlBusy: null
    },
    stubs: { UBadge: passthrough }
  })
  return loadPostprocess
}

describe('PackageGroup without the unpack program', () => {
  it('says "not unpacked" in place of "finished" and opens the steps with the reason', async () => {
    const loadPostprocess = renderFinished('not_unpacked')
    expect(screen.queryByLabelText(downloads.package.complete)).toBeNull()
    expect(screen.queryByTestId('postprocess-failed')).toBeNull()

    await fireEvent.click(screen.getByRole('button', { name: downloads.package.not_unpacked }))
    expect(loadPostprocess).toHaveBeenCalledWith('package-1')
  })

  it('reads as finished once it was unpacked', () => {
    renderFinished('success')
    expect(screen.getByLabelText(downloads.package.complete)).toBeTruthy()
    expect(screen.queryByTestId('not-unpacked')).toBeNull()
  })
})
