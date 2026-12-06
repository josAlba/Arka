/** «Usar el acceso SFTP de…»: a server reached only through a bastion can not fill a destination. */
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { ServerDto } from '@/lib/contracts';
import { ServerAccessPicker } from './ServerAccessPicker';

const server = (id: string, name: string, jump: boolean): ServerDto =>
  ({
    id,
    name,
    host: `${name}.lan`,
    planIds: [],
    accessConfigs: [
      {
        kind: 'sftp',
        port: 22,
        user: 'deploy',
        auth: 'key',
        privateKeyPath: '~/.ssh/id_ed25519',
        hasSecret: false,
        hostKey: 'SHA256:abc',
        ...(jump ? { jump: { host: 'bastion.lan', port: 22, user: 'jump', auth: 'key' } } : {}),
      },
    ],
  }) as unknown as ServerDto; // Only the fields the picker reads.

vi.mock('@/lib/ipc', () => ({
  useServers: () => ({ data: [server('direct', 'web-01', false), server('jumped', 'web-02', true)] }),
}));

afterEach(cleanup);

describe('ServerAccessPicker', () => {
  it('disables a server whose SFTP access jumps through a bastion, saying why', () => {
    const onPick = vi.fn();
    render(<ServerAccessPicker onPick={onPick} />);
    const jumped = screen.getByRole<HTMLOptionElement>('option', { name: /web-02/ });
    expect(jumped.disabled).toBe(true);
    expect(jumped.textContent).toMatch(/bastión/);
    expect(screen.getByRole<HTMLOptionElement>('option', { name: /web-01/ }).disabled).toBe(false);

    fireEvent.change(screen.getByRole('combobox'), { target: { value: 'jumped' } });
    expect(onPick).not.toHaveBeenCalled();
    fireEvent.change(screen.getByRole('combobox'), { target: { value: 'direct' } });
    expect(onPick).toHaveBeenCalledTimes(1);
  });
});
