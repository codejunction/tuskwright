// The data migration that runs in the background (ADR-021). It lives here, not in a tab, so
// switching tabs or projects does not lose it, and the page finds it again after a reload.
// One at a time: the server refuses deploys and other runs until it finishes or is stopped.
import { data, project, envApi, type DataPlan, type DataProgress } from './api';
import { mask } from './prefs';
import { toast, fail } from './toast.svelte';

/** Where to record the deployment when the run succeeds. */
export type JobMeta = { dir: string; project: string; targetName: string; sql: string; /** A promotion: the environment the rows come from. */ from?: string; /** The commit deployed, when not the project's HEAD. */ commit?: string };
export type Job = {
  id: string;
  source: string;
  target: string;
  plan: DataPlan;
  meta: JobMeta;
  progress: DataProgress | null;
  stopping: boolean;
};

export const jobs = $state<{ job: Job | null; /** Bumped when a run records a deployment. */ recorded: number; /** Bumped when a run ends. */ ended: number }>({
  job: null,
  recorded: 0,
  ended: 0
});

/** A migration is running: deploys wait. */
export const migrating = () => !!jobs.job && !jobs.job.progress?.finished;

const safe = (s: string) => s.replace(/[^A-Za-z0-9_-]/g, '_');
/** `<stamp>_<env>`: a deployment and the snapshot taken after it share it. */
export const stampOf = (path: string) => path.split('/').pop()!.replace(/(\.baseline)?\.sql$/, '');
/** The snapshots (or deployments) of environment `env`, newest first. */
export const ofEnv = (all: string[], env: string) => all.filter((p) => stampOf(p).endsWith('_' + safe(env)));

/** Before an environment's first deployment: keeps its schema, a state a rollback can return to. */
export async function ensureBaseline(dir: string, env: string, url: string) {
  if (ofEnv(await envApi.snapshots(dir), env).length) return;
  await envApi.snapshot(dir, `${safe(new Date().toISOString().slice(0, 19) + 'Z')}_${safe(env)}.baseline`, url);
}

/** Writes a deployment into the project's history, with the commit it came from (`commit`, or
 * the project's HEAD) and what it lost, then snapshots the environment's schema (ADR-023). */
export async function recordDeployment(dir: string, projectName: string, t: { name: string; url: string }, sql: string, commit?: string) {
  const stamp = new Date().toISOString().slice(0, 19) + 'Z';
  if (commit === undefined) {
    const h = await envApi.head(dir).catch(() => null);
    commit = h ? h.hash + (h.dirty ? ' (with changes not committed)' : '') : '';
  }
  const lost = await envApi.losses(sql).catch(() => []);
  const header =
    `-- Deployed by Tuskwright\n-- Project: ${projectName}\n-- Target: ${t.name} (${mask(t.url)})\n-- At: ${stamp}\n` +
    (commit ? `-- Commit: ${commit}\n` : '') +
    lost.map((l) => `-- Lost: ${l.danger.replace('_', ' ')} ${l.object}\n`).join('') +
    '\n';
  await project.recordDeployment(dir, stamp, t.name, header + sql);
  await envApi.snapshot(dir, `${safe(stamp)}_${safe(t.name)}`, t.url).catch(fail);
}

let poll: ReturnType<typeof setInterval> | undefined;

function watch(job: Job) {
  clearInterval(poll);
  poll = setInterval(async () => {
    try {
      const p = await data.progress(job.id);
      if (jobs.job?.id !== job.id) return clearInterval(poll);
      jobs.job.progress = p;
      if (!p.finished) return;
      clearInterval(poll);
      jobs.ended++;
      if (p.error)
        return job.stopping
          ? toast(`Data migration into ${job.meta.targetName} stopped`)
          : fail(`The data migration into ${job.meta.targetName} failed: ${p.error}`);
      const rows = p.tables.reduce((n, t) => n + t.rows, 0);
      const secs = (p.millis / 1000).toFixed(1);
      toast(`Migrated ${rows.toLocaleString()} rows into ${job.meta.targetName} in ${secs} s`);
      // ponytail: recorded by the page that saw the run end; a run that ends while no page is
      // open is not recorded.
      const summary =
        `-- Data copied from ${mask(job.source)}: ${p.tables.length} table(s), ${rows} row(s), ` +
        `${job.plan.options.workers} worker(s), ${secs} s\n` +
        p.tables.map((t) => `--   ${t.table}: ${t.rows} row(s)`).join('\n');
      const from = job.meta.from ? `-- Promoted from ${job.meta.from}\n\n` : '';
      await recordDeployment(job.meta.dir, job.meta.project, { name: job.meta.targetName, url: job.target }, `${from}${job.meta.sql}\n\n${summary}\n`, job.meta.commit);
      jobs.recorded++;
    } catch (e) {
      clearInterval(poll);
      fail(e);
    }
  }, 400);
}

export async function startJob(source: string, target: string, plan: DataPlan, meta: JobMeta) {
  await ensureBaseline(meta.dir, meta.targetName, target);
  const id = await data.run(source, target, plan, meta.sql, meta);
  jobs.job = { id, source, target, plan, meta, progress: null, stopping: false };
  watch(jobs.job);
}

export async function stopJob() {
  if (!jobs.job) return;
  jobs.job.stopping = true;
  await data.stop(jobs.job.id).catch(fail);
}

/** Forgets a finished run. */
export function dismissJob() {
  if (!migrating()) jobs.job = null;
}

// After a reload: pick up a run that is still going.
data
  .current<JobMeta>()
  .then((r) => {
    if (!r?.meta || r.progress.finished || jobs.job) return;
    jobs.job = { ...r, stopping: false };
    watch(jobs.job);
  })
  .catch(() => {});
