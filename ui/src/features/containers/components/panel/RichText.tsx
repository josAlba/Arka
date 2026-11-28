/**
 * A translated text with `<b>…</b>` (names) and `<i>…</i>` (commands) marks. It never
 * renders HTML: the marks become elements and everything else stays text.
 */
import { Fragment, type ReactNode } from 'react';

const MARK = /<(b|i)>(.*?)<\/\1>/g;

export function RichText({ text }: { text: string }) {
  const out: ReactNode[] = [];
  let last = 0;
  for (const m of text.matchAll(MARK)) {
    const at = m.index;
    if (at > last) out.push(<Fragment key={`t${last}`}>{text.slice(last, at)}</Fragment>);
    out.push(
      m[1] === 'b' ? (
        <strong key={`m${at}`} className="font-semibold text-fg-1">
          {m[2]}
        </strong>
      ) : (
        <code key={`m${at}`} className="font-mono text-[0.92em] text-fg-1">
          {m[2]}
        </code>
      ),
    );
    last = at + m[0].length;
  }
  if (last < text.length) out.push(<Fragment key={`t${last}`}>{text.slice(last)}</Fragment>);
  return <>{out}</>;
}
