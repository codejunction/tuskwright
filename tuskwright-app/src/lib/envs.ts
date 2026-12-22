// Environments (ADR-022): the project's databases in promotion order, e.g. develop → staging →
// prod. They live in the project (`.tuskwright/environments.json`, shared through git) with
// their connections but without passwords: a password stays on this computer.
import { project } from './api';
import { load, store } from './prefs';
import { toast } from './toast.svelte';

/** `provider`: a plugin knows where the database is, and there is no `url` (ADR-031). What else the
 * file says about such an environment is kept as it is. */
export type Env = { name: string; url: string; provider?: string; provider_resource_id?: string; [more: string]: unknown };

const FILE = '.tuskwright/environments.json';
export const defaultEnvs = (): Env[] => ['develop', 'staging', 'prod'].map((name) => ({ name, url: '' }));

const PASSWORD = /^(postgres(?:ql)?:\/\/[^:@/]+):([^@]+)@/i;
const secretsKey = (dir: string) => `tw.secrets:${dir}`;

/** The environments of project `dir`, with this computer's passwords. */
export async function loadEnvs(dir: string): Promise<Env[]> {
  let saved: Env[] | null = null;
  try {
    saved = JSON.parse(await project.read(dir, FILE)).environments;
  } catch {
    // No file yet: the targets kept on this computer before environments become them.
    const old = load<Env[]>(`tw.targets:${dir}`, []);
    if (old.length) {
      await saveEnvs(dir, old);
      toast('Your target databases are now the project\'s environments (.tuskwright/environments.json)');
      return old;
    }
    return [];
  }
  const secrets = load<Record<string, string>>(secretsKey(dir), {});
  return (saved ?? []).map((e) => ({ ...e, url: e.url ?? '' })).map((e) => ({
    ...e,
    url: secrets[e.name] && !PASSWORD.test(e.url) ? e.url.replace(/^(postgres(?:ql)?:\/\/[^:@/]+)@/i, `$1:${secrets[e.name]}@`) : e.url
  }));
}

/** Saves `envs` into the project; passwords go to this computer only. */
export async function saveEnvs(dir: string, envs: Env[]) {
  const secrets: Record<string, string> = {};
  const shared = envs.map((e) => {
    const m = e.url.trim().match(PASSWORD);
    if (m) secrets[e.name] = m[2];
    const { url, ...rest } = e;
    const saved = { ...rest, name: e.name.trim() };
    return e.provider ? saved : { ...saved, url: url.trim().replace(PASSWORD, '$1@') };
  });
  const version = envs.some((e) => e.provider) ? { version: 2 } : {};
  await project.write(dir, FILE, JSON.stringify({ ...version, environments: shared }, null, 2) + '\n');
  store(secretsKey(dir), secrets);
}

/** Why `envs` cannot be saved, or ''. */
export function envProblem(envs: Env[]): string {
  const names = envs.map((e) => e.name.trim());
  if (names.some((n) => !n)) return 'Every environment needs a name.';
  if (new Set(names).size !== names.length) return 'Environment names must differ.';
  return '';
}
