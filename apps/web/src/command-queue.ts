import type { Device, LightPatch, LightState } from "./api";

type Job = {
  queued?: LightPatch;
  inFlight?: LightPatch;
  urgent: boolean;
  lastSent?: number;
  timer?: ReturnType<typeof setTimeout>;
};

export function mergePatch(previous: LightPatch, next: LightPatch): LightPatch {
  const merged = { ...previous, ...next };
  if (next.rgb) delete merged.temperature;
  if (next.temperature !== undefined) delete merged.rgb;
  return merged;
}

export function applyPatch(
  state: LightState | null,
  patch: LightPatch | undefined,
) {
  if (!state || !patch) return state;
  return {
    ...state,
    ...patch,
    ...(patch.rgb && { temperature: null, scene: null }),
    ...(patch.temperature !== undefined && { rgb: null, scene: null }),
  };
}

export class CommandQueue {
  private readonly jobs = new Map<string, Job>();
  private readonly send: (id: string, patch: LightPatch) => Promise<Device>;
  private readonly confirmed: (device: Device) => void;
  private readonly failed: (id: string, error: unknown) => void;
  private readonly changed: () => void;
  private readonly interval: number;

  constructor(
    send: (id: string, patch: LightPatch) => Promise<Device>,
    confirmed: (device: Device) => void,
    failed: (id: string, error: unknown) => void,
    changed: () => void,
    interval = 150,
  ) {
    this.send = send;
    this.confirmed = confirmed;
    this.failed = failed;
    this.changed = changed;
    this.interval = interval;
  }

  enqueue(id: string, patch: LightPatch, urgent: boolean) {
    const job = this.jobs.get(id) ?? { urgent: false };
    this.jobs.set(id, job);
    job.queued = mergePatch(job.queued ?? {}, patch);
    job.urgent ||= urgent;
    this.changed();
    this.schedule(id, job);
  }

  pending(id: string): LightPatch | undefined {
    const job = this.jobs.get(id);
    if (!job?.queued) return job?.inFlight;
    return job.inFlight ? mergePatch(job.inFlight, job.queued) : job.queued;
  }

  clear(id: string) {
    const job = this.jobs.get(id);
    if (job?.timer) clearTimeout(job.timer);
    this.jobs.delete(id);
  }

  clearAll() {
    for (const id of this.jobs.keys()) this.clear(id);
  }

  private schedule(id: string, job: Job) {
    if (job.timer) clearTimeout(job.timer);
    job.timer = undefined;
    if (job.inFlight || !job.queued) return;
    const elapsed =
      job.lastSent === undefined
        ? this.interval
        : performance.now() - job.lastSent;
    const wait = job.urgent ? 0 : this.interval - elapsed;
    if (wait <= 0) void this.flush(id, job);
    else job.timer = setTimeout(() => this.schedule(id, job), Math.ceil(wait));
  }

  private async flush(id: string, job: Job) {
    const patch = job.queued;
    if (!patch) return;
    job.queued = undefined;
    job.inFlight = patch;
    job.urgent = false;
    job.lastSent = performance.now();
    try {
      const device = await this.send(id, patch);
      if (this.jobs.get(id) === job) this.confirmed(device);
    } catch (error) {
      if (this.jobs.get(id) === job) this.failed(id, error);
    } finally {
      if (this.jobs.get(id) === job) {
        job.inFlight = undefined;
        this.changed();
        this.schedule(id, job);
      }
    }
  }
}
