import type { HTMLAttributes } from 'react';
import { cx } from '../cx';

/** Matte glass card (SDD §14.5): bg-2, 1 px border, soft shadow. */
export function Card({ className, ...rest }: HTMLAttributes<HTMLDivElement>) {
  return <div className={cx('rounded-md border border-border-1 bg-bg-2 shadow-node', className)} {...rest} />;
}
