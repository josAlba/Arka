/**
 * The Docker access in the mock (ADR-010): stored config, validation and the access test
 * (engine version and number of containers, RF-28; the SSH host key for TOFU).
 */
import type { AccessConfigDto, AccessInputDto, AccessTestResultDto, TestAccessInputDto } from '../contracts';
import { DEFAULT_DOCKER_SOCKET, type DockerAccessConfigDto, type DockerAccessInputDto } from '../contracts-containers';
import { between, type Random } from './random';
import { hostKeyOf } from './scenario';
import type { MockServer } from './world';

/** Containers each mock host "runs" (the test reports the count). */
export function containerCountOf(host: string): number {
  let h = 0;
  for (const ch of host) h = (h * 31 + ch.charCodeAt(0)) >>> 0;
  return 3 + (h % 9);
}

export function dockerConfig(
  host: string,
  a: DockerAccessInputDto,
  previous: AccessConfigDto | undefined,
  knownHosts: Record<string, string>,
): DockerAccessConfigDto {
  const prev = previous?.kind === 'docker' ? previous : undefined;
  const base = {
    kind: 'docker' as const,
    socket: a.socket?.trim() || DEFAULT_DOCKER_SOCKET,
    monitoring: a.monitoring ?? prev?.monitoring ?? 'onDemand',
  };
  if (a.via !== 'ssh') return { ...base, via: a.via, hasSecret: false };
  const known = knownHosts[`${host.toLowerCase()}:${a.port}`];
  return {
    ...base,
    via: 'ssh',
    port: a.port,
    user: a.user.trim(),
    auth: a.auth,
    ...(a.auth === 'key' ? { privateKeyPath: a.privateKeyPath } : {}),
    hasSecret: a.auth === 'password' ? Boolean(a.password) || (prev?.hasSecret ?? false) : Boolean(a.passphrase),
    ...(known ? { hostKey: known } : {}),
  };
}

/** `via: 'sftp'` needs the SFTP access; an own login needs a user and a port. */
export function validDockerInput(a: DockerAccessInputDto, kinds: readonly AccessInputDto['kind'][]): boolean {
  if (a.socket !== undefined && a.socket.trim() !== '' && !a.socket.trim().startsWith('/')) return false;
  if (a.via === 'sftp') return kinds.includes('sftp');
  if (a.via === 'local') return true;
  return Boolean(a.user.trim()) && a.port >= 1 && a.port <= 65535 && (a.auth !== 'key' || Boolean(a.privateKeyPath.trim()));
}

export function dockerTest(
  input: TestAccessInputDto,
  existing: MockServer | undefined,
  knownHosts: Record<string, string>,
  random: Random,
  delayMs: number,
): { result: AccessTestResultDto; delayMs: number } {
  const a = input.access;
  if (a.kind !== 'docker') throw new Error('not a docker access');
  const host = input.host.trim().toLowerCase();
  const count = containerCountOf(host);
  const serverVersion = `Docker 27.3.1 · ${count} contenedores`;
  if (a.via === 'local') return { result: { ok: true, latencyMs: 1, serverVersion }, delayMs: 700 };
  if (a.via === 'ssh' && (a.user.trim().toLowerCase() === 'wrong' || ('password' in a && a.password === 'wrong'))) {
    return { result: { ok: false, error: { code: 'auth', message: `SSH rechazó las credenciales de «${a.user}».` } }, delayMs };
  }
  if (a.socket?.includes('nope')) {
    return {
      result: { ok: false, error: { code: 'refused', message: `Docker no responde en ${a.socket}: ¿está en marcha?` } },
      delayMs,
    };
  }
  const sftp = existing?.accessConfigs.find((c) => c.kind === 'sftp');
  const port = a.via === 'ssh' ? a.port : sftp?.kind === 'sftp' ? sftp.port : 22;
  const fingerprint = hostKeyOf(host);
  const known = knownHosts[`${host}:${port}`];
  return {
    result: {
      ok: true,
      latencyMs: Math.round(existing?.latencyMs ?? between(random, 3, 30)) + 6,
      serverVersion,
      hostKey: { subject: 'ssh', algorithm: 'ED25519', fingerprint, trusted: known === fingerprint, changed: known !== undefined && known !== fingerprint },
    },
    delayMs,
  };
}
