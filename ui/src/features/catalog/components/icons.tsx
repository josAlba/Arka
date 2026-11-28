/** Icons of the Registro: version status, activity category and log level. */
import {
  Activity,
  CircleAlert,
  CircleCheck,
  CircleDashed,
  Cog,
  FileWarning,
  HeartPulse,
  Info,
  MonitorCog,
  Pin,
  Play,
  Scissors,
  TriangleAlert,
  Bug,
  CircleX,
  RotateCcw,
  SquareTerminal,
  FolderOpen,
  GitBranch,
  Container,
} from 'lucide-react';
import { TONE_COLOR, TONE_TINT } from '@/design-system/tone';
import type { ActivityCategory, ActivityLevel, LogLevel, VersionStatusFilter } from '@/lib/contracts';
import { CATEGORY_TONE, LEVEL_TONE, LOG_TONE, STATUS_TONE } from '../model/labels';

const STATUS_ICON: Record<VersionStatusFilter, typeof Pin> = {
  available: CircleCheck,
  pinned: Pin,
  deleted: CircleDashed,
  corrupt: FileWarning,
  missing: CircleAlert,
};

export function StatusIcon({ status, size = 12 }: { status: VersionStatusFilter; size?: number }) {
  const Icon = STATUS_ICON[status];
  return <Icon size={size} aria-hidden style={{ color: TONE_COLOR[STATUS_TONE[status]] }} />;
}

const CATEGORY_ICON: Record<ActivityCategory, typeof Pin> = {
  run: Play,
  retention: Scissors,
  health: HeartPulse,
  config: Cog,
  system: MonitorCog,
  restore: RotateCcw,
  terminal: SquareTerminal,
  files: FolderOpen,
  git: GitBranch,
  containers: Container,
};

/** Category in a tinted circle; an error/warn level recolors it. */
export function CategoryIcon({ category, level }: { category: ActivityCategory; level: ActivityLevel }) {
  const Icon = level === 'error' && category === 'run' ? CircleX : CATEGORY_ICON[category];
  const tone = level === 'info' ? CATEGORY_TONE[category] : LEVEL_TONE[level];
  return (
    <span className="grid size-7 shrink-0 place-items-center rounded-full" style={{ background: TONE_TINT[tone], color: TONE_COLOR[tone] }}>
      <Icon size={13} strokeWidth={2.2} aria-hidden />
    </span>
  );
}

const LEVEL_ICON: Record<ActivityLevel, typeof Pin> = { info: Info, warn: TriangleAlert, error: CircleX };

export function LevelIcon({ level, size = 12 }: { level: ActivityLevel; size?: number }) {
  const Icon = LEVEL_ICON[level];
  return <Icon size={size} aria-hidden style={{ color: TONE_COLOR[LEVEL_TONE[level]] }} />;
}

const LOG_ICON: Record<LogLevel, typeof Pin> = { debug: Bug, info: Activity, warn: TriangleAlert, error: CircleX };

export function LogLevelIcon({ level, size = 11 }: { level: LogLevel; size?: number }) {
  const Icon = LOG_ICON[level];
  return <Icon size={size} aria-hidden style={{ color: TONE_COLOR[LOG_TONE[level]] }} />;
}
