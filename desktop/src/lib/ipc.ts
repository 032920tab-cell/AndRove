// Bridge to the Rust backend. Inside the app this is Tauri IPC. On Android the
// WebView injects window.AndRoveBridge (real Kotlin backend: cookies, proxy,
// device User-Agent, Roblox HTTP). The web build (play.rove.wtf) talks to
// rove-web. A plain browser preview falls back to an in-memory simulation.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

declare global {
  interface Window {
    AndRoveBridge?: {
      invoke: (cmd: string, argsJson: string) => string;
      invokeAsync: (cmd: string, argsJson: string, callbackId: string) => void;
      onResult: (callbackId: string, ok: boolean, body: string) => void;
    };
    __ANDROVE_ASYNC__?: Map<string, { resolve: (v: unknown) => void; reject: (e: Error) => void }>;
  }
}

export const inApp = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
export const inAndroid =
  typeof window !== "undefined" && typeof (window as Window).AndRoveBridge?.invoke === "function";
export const inWeb = !inApp && !inAndroid && import.meta.env.VITE_ROVE_WEB === "1";

function androidCall<T>(cmd: string, args: Record<string, unknown>): Promise<T> {
  const Bridge = window.AndRoveBridge!;
  // Async path (network commands)
  if (typeof Bridge.invokeAsync === "function") {
    return new Promise<T>((resolve, reject) => {
      const Id = `cb_${Date.now()}_${Math.random().toString(36).slice(2)}`;
      if (!window.__ANDROVE_ASYNC__) window.__ANDROVE_ASYNC__ = new Map();
      window.__ANDROVE_ASYNC__!.set(Id, {
        resolve: (v) => resolve(v as T),
        reject,
      });
      // Kotlin calls window.AndRoveOnResult(id, ok, json)
      Bridge.invokeAsync(cmd, JSON.stringify(args ?? {}), Id);
    });
  }
  // Sync fallback
  try {
    const Raw = Bridge.invoke(cmd, JSON.stringify(args ?? {}));
    const Parsed = JSON.parse(Raw);
    if (Parsed && typeof Parsed === "object" && "error" in Parsed && Parsed.ok === false) {
      return Promise.reject(new Error(String(Parsed.error)));
    }
    return Promise.resolve(Parsed as T);
  } catch (E) {
    return Promise.reject(E instanceof Error ? E : new Error(String(E)));
  }
}

export async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (inAndroid) return androidCall<T>(cmd, args ?? {});
  if (inApp) return invoke<T>(cmd, args);
  if (inWeb) return (await import("./web")).webCall<T>(cmd, args ?? {});
  // Design preview only in a plain desktop browser — never on Android.
  const { mockCall } = await import("./mock");
  return (await mockCall(cmd, args ?? {})) as T;
}

export async function on<T>(event: string, cb: (payload: T) => void): Promise<() => void> {
  if (inAndroid) {
    // Event bus filled by Kotlin via AndRoveEmit
    const Handler = (Ev: Event) => {
      const Detail = (Ev as CustomEvent).detail;
      if (Detail?.event === event) cb(Detail.payload as T);
    };
    window.addEventListener("androver-event", Handler as EventListener);
    return () => window.removeEventListener("androver-event", Handler as EventListener);
  }
  if (inApp) return listen<T>(event, (e) => cb(e.payload));
  if (inWeb) return (await import("./web")).webOn(event, cb as (p: unknown) => void);
  const { mockListen } = await import("./mock");
  return mockListen(event, cb as (p: unknown) => void);
}

export function errorText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e && typeof e === "object" && "message" in e) return String((e as { message: unknown }).message);
  return "Something went wrong";
}
