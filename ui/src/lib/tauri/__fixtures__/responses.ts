/** Real responses of the backend (see `app/tests/ui_fixtures.rs`), typed as the bindings declare them. */
import type * as B from '@/bindings';
import raw from './responses.json';

/** The fixture, typed as the bindings say the backend answers. */
export interface Responses {
  getSchematicEmpty: B.SchematicDto;
  getSchematic: B.SchematicDto;
  testAccess: B.AccessTestDto;
  browseSource: B.BrowseDto;
  previewFileSelection: B.FileSelectionPreviewDto;
  listPlans: B.PlanSummaryDto[];
  getPlan: B.PlanDefinitionDto;
  getPlanDetail: B.PlanDetailDto;
  previewScheduleCron: B.SchedulePreviewDto;
  previewScheduleInterval: B.SchedulePreviewDto;
  previewScheduleManual: B.SchedulePreviewDto;
  previewRetention: B.RetentionPreviewDto;
  getRunDetail: B.RunDetailDto;
  listRunOutcomes: B.FinishedRunDto[];
  listVersions: B.Page<B.VersionDto>;
  listActivity: B.Page<B.ActivityDto>;
  listServers: B.ServerSummaryDto[];
  listServerGroups: B.ServerGroupDto[];
  getServer: B.ServerDetailDto;
  getSettings: B.SettingsDto;
  getAppInfo: B.AppInfoDto;
  getDiagnostics: B.DiagnosticsDto;
  errors: { serverHasPlans: B.IpcError; notFound: B.IpcError };
  events: {
    'readmodel://invalidated': B.ReadModelInvalidatedPayload;
    'repository://status': B.RepositoryStatusPayload;
    'run://state': B.RunStatePayload;
    'server://health': B.ServerHealthPayload;
    'run://progress'?: B.RunProgressPayload;
  };
}

export const responses = raw as unknown as Responses;
