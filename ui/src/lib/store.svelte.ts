import { call, on } from "./api";
import type { ResolveStatus, ResourceSnapshot, SystemInfo, TaskInfo, UpdateInfo } from "./types";

type Waiter = { resolve: (t: TaskInfo) => void; reject: (e: Error) => void };

class AppStore {
  system = $state<SystemInfo | null>(null);
  resources = $state<ResourceSnapshot | null>(null);
  /** CPU history for the sparkline (last 60 s). */
  cpuHistory = $state<number[]>([]);
  tasks = $state<TaskInfo[]>([]);
  /** Live link to DaVinci Resolve (null = script window not open). */
  resolve = $state<ResolveStatus | null>(null);
  /** Newer version found on the chosen channel. */
  update = $state<UpdateInfo | null>(null);
  page = $state("overview");
  toast = $state<{ text: string; kind: "ok" | "err" | "info" } | null>(null);
  private waiters = new Map<number, Waiter[]>();
  private toastTimer: ReturnType<typeof setTimeout> | undefined;

  async init() {
    this.system = await call<SystemInfo>("get_system");
    this.tasks = await call<TaskInfo[]>("list_tasks");
    await on<TaskInfo>("task", (t) => this.upsert(t));
    // Hardware detection finishes after start-up; the backend pushes the result.
    await on<SystemInfo>("system", (s) => (this.system = s));
    this.resolve = await call<ResolveStatus | null>("resolve_status");
    await on<ResolveStatus | null>("resolve", (r) => (this.resolve = r));
    await on<UpdateInfo>("update", (u) => (this.update = u));
    await on<ResourceSnapshot>("resources", (r) => {
      this.resources = r;
      this.cpuHistory = [...this.cpuHistory.slice(-59), r.process_cpu_percent];
    });
  }

  private upsert(t: TaskInfo) {
    const i = this.tasks.findIndex((x) => x.id === t.id);
    if (i >= 0) this.tasks[i] = t;
    else this.tasks = [...this.tasks, t];
    if (["completed", "failed", "cancelled"].includes(t.state)) {
      const ws = this.waiters.get(t.id) ?? [];
      this.waiters.delete(t.id);
      for (const w of ws) {
        if (t.state === "completed") w.resolve(t);
        else w.reject(new Error(t.state === "cancelled" ? "Cancelled" : t.error ?? "Task failed"));
      }
    }
  }

  task(id: number | null | undefined): TaskInfo | undefined {
    return id == null ? undefined : this.tasks.find((t) => t.id === id);
  }

  /** Resolve when a background task finishes. */
  wait(id: number): Promise<TaskInfo> {
    const t = this.task(id);
    if (t?.state === "completed") return Promise.resolve(t);
    if (t && (t.state === "failed" || t.state === "cancelled")) return Promise.reject(new Error(t.error ?? t.state));
    return new Promise((resolve, reject) => {
      const list = this.waiters.get(id) ?? [];
      list.push({ resolve, reject });
      this.waiters.set(id, list);
    });
  }

  get activeTasks() {
    return this.tasks.filter((t) => t.state === "running" || t.state === "queued");
  }

  notify(text: string, kind: "ok" | "err" | "info" = "info") {
    this.toast = { text, kind };
    clearTimeout(this.toastTimer);
    this.toastTimer = setTimeout(() => (this.toast = null), kind === "err" ? 7000 : 3500);
  }

  async refreshSystem() {
    this.system = await call<SystemInfo>("get_system");
  }
}

export const app = new AppStore();

export function errText(e: unknown): string {
  if (e instanceof Error) return e.message;
  return String(e);
}
