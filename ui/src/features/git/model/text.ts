/** Labels of the Git view computed from DTOs (pure, so they are tested without React). */
import type { TFunction } from 'i18next';
import type { AccessKind } from '@/lib/contracts';
import type { ExecCapabilityDto, GitOperationDto } from '@/lib/contracts-git';
import { shortId } from '@/lib/contracts-git';

/** What an access can do with Git ("git 2.43 · comandos", "Solo lectura · FTP"…). */
export function capabilityText(t: TFunction<'git'>, cap: ExecCapabilityDto | undefined, access: AccessKind | null): string {
  if (access === 'ftp') return t('mode.readOnlyVia', { access: 'FTP' });
  if (!cap) return t('section.capability.unknown');
  if (!cap.canExec) return t('section.capability.noExec');
  return cap.gitVersion ? t('section.capability.commands', { version: cap.gitVersion }) : t('section.capability.noGit');
}

/** The branch or commit an operation lands on (for its title). */
export function operationTarget(op: GitOperationDto): string {
  switch (op.kind) {
    case 'checkout':
    case 'forceCheckout':
      return op.branch;
    case 'resetHard':
      return /^[0-9a-f]{7,40}$/.test(op.to) ? shortId(op.to) : op.to;
    default:
      return '';
  }
}
