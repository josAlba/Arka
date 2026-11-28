/**
 * The daily operations over the generated `commands.*` (SDD §10.12–§10.14): scripts, run conditions,
 * the report and e-mail, the calendar and `~/.ssh/config`.
 */
import { commands } from '@/bindings';
import type {
  CalendarDto,
  DailyBackend,
  DailySettingsDto,
  HookTestDto,
  RetimePreviewDto,
  RunConditionsCheckDto,
  SshImportPreviewDto,
  WeeklyReportDto,
} from '@/lib/contracts-daily';
import { withoutNulls } from './containers';
import { toBackendError } from './mappers';

async function call<T>(promise: Promise<T>): Promise<T> {
  try {
    return await promise;
  } catch (error) {
    throw toBackendError(error);
  }
}

/** `null` → absent, recursively (the contract of the UI uses optional fields). */
function clean<T>(value: unknown): T {
  if (Array.isArray(value)) return value.map((v) => clean(v)) as T;
  if (value !== null && typeof value === 'object') {
    return Object.fromEntries(
      Object.entries(value as Record<string, unknown>)
        .filter(([, v]) => v !== null)
        .map(([k, v]) => [k, clean(v)]),
    ) as T;
  }
  return value as T;
}

export function createTauriDaily(): DailyBackend {
  return {
    getDailySettings: async () => clean<DailySettingsDto>(await call(commands.getDailySettings())),
    updateDailySettings: async (input) => {
      await call(
        commands.updateDailySettings({
          conditions: input.conditions ?? null,
          wakeForCopies: input.wakeForCopies ?? null,
          report: input.report ?? null,
          email: input.email ? { ...input.email, user: input.email.user ?? null } : null,
          clearEmail: input.clearEmail ?? false,
          emailAlerts: input.emailAlerts ?? null,
        }),
      );
    },
    setEmailPassword: async (password) => {
      await call(commands.setEmailPassword(password));
    },
    testEmail: () => call(commands.testEmail()),
    testHook: async (req) =>
      clean<HookTestDto>(
        await call(
          commands.testHook({
            serverId: req.serverId,
            stage: req.stage,
            hook: { ...req.hook, timeoutSecs: req.hook.timeoutSecs ?? null },
            planName: req.planName ?? null,
          }),
        ),
      ),
    checkRunConditions: async (planId) => clean<RunConditionsCheckDto>(await call(commands.checkRunConditions(planId))),
    listDeferredRuns: async () => (await call(commands.listDeferredRuns())).map((d) => withoutNulls(d)),
    getWeeklyReport: async (period) => clean<WeeklyReportDto>(await call(commands.getWeeklyReport({ from: period.from ?? null, to: period.to ?? null }))),
    sendReportNow: () => call(commands.sendReportNow()),
    exportReportHtml: (period) => call(commands.exportReportHtml({ from: period.from ?? null, to: period.to ?? null })),
    getCalendar: async (from, to) => clean<CalendarDto>(await call(commands.getCalendar({ from, to }))),
    previewRetime: async (req) => clean<RetimePreviewDto>(await call(commands.previewRetime(req))),
    previewSshImport: async () => clean<SshImportPreviewDto>(await call(commands.previewSshImport())),
    importSshHosts: async (hosts) => clean(await call(commands.importSshHosts({ hosts: hosts.map((h) => ({ ...h, groupId: h.groupId ?? null })) }))),
  };
}
