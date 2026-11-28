/**
 * Pure helpers of the scripts editor (SDD §10.12): a new script, the warnings the editor
 * shows (a shell, an argument that looks like a secret — the backend refuses those) and the
 * cleaning of the draft before saving.
 */
import type { HookInput, HooksInput } from '@/lib/contracts-daily';

const SHELLS = ['sh', 'bash', 'zsh', 'dash', 'ksh', 'fish', 'cmd', 'cmd.exe', 'powershell', 'powershell.exe', 'pwsh'];
const SECRET_NAME = /(^|[-_])(pass(word|wd)?|pwd|secret|token|api[-_]?key|access[-_]key|private[-_]key|auth)$/i;

export function newHook(): HookInput {
  return { program: '', args: [], timeoutSecs: 60, onFailure: 'warnAndContinue' };
}

export function isShell(program: string): boolean {
  const name = program.split(/[/\\]/).pop()?.toLowerCase() ?? '';
  return SHELLS.includes(name);
}

/** Mirrors the backend's rule closely enough to warn while typing. */
export function looksLikeSecret(args: string[]): boolean {
  return args.some((arg, i) => {
    const [name, value] = arg.split('=', 2);
    if (value && !value.startsWith('{') && SECRET_NAME.test((name ?? '').replace(/^-+/, ''))) return true;
    if (/:\/\/[^/@:]+:[^/@]+@/.test(arg)) return true;
    if (/^-p.{4,}$/.test(arg) && !/^-p\d+$/.test(arg) && /[\d\W A-Z]/.test(arg.slice(2))) return true;
    if (/bearer /i.test(arg)) return true;
    const prev = args[i - 1];
    return prev !== undefined && prev.startsWith('-') && !prev.includes('=') && SECRET_NAME.test(prev.replace(/^-+/, '')) && arg !== '' && !arg.startsWith('-') && !arg.startsWith('{');
  });
}

export function hookWarnings(hook: HookInput): ('shell' | 'secret')[] {
  const out: ('shell' | 'secret')[] = [];
  if (isShell(hook.program.trim())) out.push('shell');
  if (looksLikeSecret(hook.args)) out.push('secret');
  return out;
}

/** Trims the program, drops empty arguments and empty scripts. */
export function cleanHooks(hooks: HooksInput | undefined): HooksInput | undefined {
  if (!hooks) return undefined;
  const clean = (h: HookInput | undefined): HookInput | undefined => {
    if (!h || h.program.trim() === '') return undefined;
    return { ...h, program: h.program.trim(), args: h.args.filter((a) => a !== '') };
  };
  const before = clean(hooks.before);
  const after = clean(hooks.after);
  if (!before && !after) return undefined;
  return { ...(before ? { before } : {}), ...(after ? { after } : {}) };
}
