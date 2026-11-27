/** Keys of the terminal panel (SDD §14.11). Pure. */
import { platform } from '@/lib/platform';

/** ⌘F, ⌘+ / ⌘− / ⌘0 inside the terminal; ⌃⇧C / ⌃⇧V copy and paste on Windows and Linux. */
export function panelShortcut(event: KeyboardEvent, mac = platform === 'macos'): 'search' | 'bigger' | 'smaller' | 'reset' | 'clipboard' | null {
  const mod = mac ? event.metaKey : event.ctrlKey;
  const key = event.key.toLowerCase();
  if (!mac && event.ctrlKey && event.shiftKey && (key === 'c' || key === 'v')) return 'clipboard';
  if (!mod) return null;
  if (key === 'f' && (mac || event.shiftKey)) return 'search';
  if (key === '=' || key === '+') return 'bigger';
  if (key === '-') return 'smaller';
  if (key === '0') return 'reset';
  return null;
}
