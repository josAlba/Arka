/**
 * The steps of a database access in the server editor (SDD §14.4): how to reach it, the SSH login
 * (only through a tunnel), the database credentials, and save and test. Each step says whether it
 * is complete, from the same validation the form uses.
 */
import { tunnelOn, usesSftpLogin, type AccessForm } from './form';
import type { AccessIssues } from './validation';

export type DbStepId = 'reach' | 'ssh' | 'database' | 'test';

export interface DbStep {
  id: DbStepId;
  done: boolean;
}

const REACH: (keyof AccessIssues)[] = ['tunnelHost', 'tunnelDbHost'];
const SSH: (keyof AccessIssues)[] = ['tunnelSftp', 'tunnelPort', 'tunnelUser', 'tunnelKeyPath', 'tunnelPassword'];
const DATABASE: (keyof AccessIssues)[] = ['port', 'user', 'password'];

const clean = (issues: AccessIssues | undefined, keys: (keyof AccessIssues)[]) => !keys.some((k) => issues?.[k]);

/**
 * `tested`: the last full test of this access succeeded. The SSH step is done when its fields are
 * valid and its host key is confirmed (with the SFTP login, the SFTP access holds the key).
 */
export function dbAccessSteps(a: AccessForm, issues: AccessIssues | undefined, tested: boolean): DbStep[] {
  const steps: DbStep[] = [{ id: 'reach', done: clean(issues, REACH) }];
  if (tunnelOn(a.tunnel)) {
    steps.push({ id: 'ssh', done: clean(issues, SSH) && (usesSftpLogin(a.tunnel) || Boolean(a.tunnel.hostKey)) });
  }
  steps.push({ id: 'database', done: clean(issues, DATABASE) });
  steps.push({ id: 'test', done: tested });
  return steps;
}
