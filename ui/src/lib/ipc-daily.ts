/**
 * Hooks of the daily operations (SDD §10.12–§10.14) over the `Backend` port. The backend invalidates
 * `['daily']` (settings), `['deferred']` and `['calendar']` (the deferred copies) with
 * `readmodel://invalidated`; the mutations invalidate what they change too.
 */
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { ReportPeriod, RetimeRequest, SshImportItem, TestHookRequest, UpdateDailySettingsInput } from './contracts-daily';
import { getBackend } from './ipc';

export const dailyKeys = {
  settings: ['daily', 'settings'] as const,
  deferred: ['deferred'] as const,
  calendar: (from: string, to: string) => ['calendar', from, to] as const,
  report: (period: ReportPeriod) => ['daily', 'report', period.from ?? '', period.to ?? ''] as const,
  sshImport: ['daily', 'sshImport'] as const,
  retime: (req: RetimeRequest) => ['calendar', 'retime', req] as const,
};

export function useDailySettings() {
  return useQuery({ queryKey: dailyKeys.settings, queryFn: () => getBackend().getDailySettings(), staleTime: 30_000 });
}

export function useUpdateDailySettings() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (input: UpdateDailySettingsInput) => getBackend().updateDailySettings(input),
    onSettled: () => Promise.all([qc.invalidateQueries({ queryKey: ['daily'] }), qc.invalidateQueries({ queryKey: ['activity'] })]),
  });
}

export function useSetEmailPassword() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (password: string | null) => getBackend().setEmailPassword(password),
    onSettled: () => qc.invalidateQueries({ queryKey: dailyKeys.settings }),
  });
}

export function useTestEmail() {
  return useMutation({ mutationFn: () => getBackend().testEmail() });
}

export function useTestHook() {
  return useMutation({ mutationFn: (req: TestHookRequest) => getBackend().testHook(req) });
}

/** The scheduled copies waiting for their conditions ("Esperando corriente"). */
export function useDeferredRuns() {
  return useQuery({ queryKey: dailyKeys.deferred, queryFn: () => getBackend().listDeferredRuns(), staleTime: 60_000 });
}

export function useWeeklyReport(period: ReportPeriod, enabled = true) {
  return useQuery({
    queryKey: dailyKeys.report(period),
    queryFn: () => getBackend().getWeeklyReport(period),
    enabled,
    placeholderData: keepPreviousData,
    staleTime: 60_000,
  });
}

export function useSendReportNow() {
  return useMutation({ mutationFn: () => getBackend().sendReportNow() });
}

export function useExportReportHtml() {
  return useMutation({ mutationFn: (period: ReportPeriod) => getBackend().exportReportHtml(period) });
}

export function useCalendar(from: string, to: string) {
  return useQuery({
    queryKey: dailyKeys.calendar(from, to),
    queryFn: () => getBackend().getCalendar(from, to),
    placeholderData: keepPreviousData,
    staleTime: 30_000,
  });
}

export function usePreviewRetime(req: RetimeRequest | null) {
  return useQuery({
    queryKey: dailyKeys.retime(req ?? { planId: '', from: '', to: '' }),
    queryFn: () => getBackend().previewRetime(req ?? { planId: '', from: '', to: '' }),
    enabled: req !== null,
    staleTime: 60_000,
  });
}

export function useSshImportPreview(enabled: boolean) {
  return useQuery({ queryKey: dailyKeys.sshImport, queryFn: () => getBackend().previewSshImport(), enabled, staleTime: 0 });
}

export function useImportSshHosts() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (hosts: SshImportItem[]) => getBackend().importSshHosts(hosts),
    onSettled: () =>
      Promise.all([
        qc.invalidateQueries({ queryKey: ['servers'] }),
        qc.invalidateQueries({ queryKey: ['schematic'] }),
        qc.invalidateQueries({ queryKey: dailyKeys.sshImport }),
      ]),
  });
}
