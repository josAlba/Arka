/** `Field` for a single control: wires its id and description into the child element. */
import { cloneElement, isValidElement, type ReactElement, type ReactNode } from 'react';
import { Field } from '@/design-system/primitives';

export function FormField({ label, hint, error, className, children }: { label: ReactNode; hint?: ReactNode; error?: string | null; className?: string; children: ReactNode }) {
  return (
    <Field label={label} hint={hint} error={error} {...(className ? { className } : {})}>
      {({ id, describedBy, invalid }) =>
        isValidElement(children)
          ? // The control is a DOM-like element (input, Segmented…): it accepts these props.
            cloneElement(children as ReactElement<Record<string, unknown>>, { id, 'aria-describedby': describedBy, ...(invalid ? { 'aria-invalid': true } : {}) })
          : children
      }
    </Field>
  );
}
