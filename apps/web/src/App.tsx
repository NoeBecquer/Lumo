import {
  CircleAlert,
  Download,
  Lightbulb,
  LoaderCircle,
  LockKeyhole,
  LogOut,
  Power,
  Radar,
  X,
} from "lucide-react";
import { useEffect, useState, useSyncExternalStore } from "react";
import type { FormEvent } from "react";
import { ApiError, errorMessage } from "./api";
import { LightCard } from "./LightCard";
import type { LightStore } from "./light-store";

type InstallPrompt = Event & {
  prompt(): Promise<unknown>;
  userChoice: Promise<{ outcome: "accepted" | "dismissed" }>;
};

function useInstall() {
  const [prompt, setPrompt] = useState<InstallPrompt | null>(null);
  useEffect(() => {
    const show = (event: Event) => {
      event.preventDefault();
      setPrompt(event as InstallPrompt);
    };
    const hide = () => setPrompt(null);
    window.addEventListener("beforeinstallprompt", show);
    window.addEventListener("appinstalled", hide);
    return () => {
      window.removeEventListener("beforeinstallprompt", show);
      window.removeEventListener("appinstalled", hide);
    };
  }, []);
  if (!prompt) return null;
  return () => {
    setPrompt(null);
    void prompt.prompt().catch(() => undefined);
  };
}

const connectionLabels = {
  loading: "Connecting",
  live: "Connected",
  reconnecting: "Reconnecting",
  offline: "Offline",
  locked: "Locked",
};

export function App({ store }: { store: LightStore }) {
  const view = useSyncExternalStore(store.subscribe, store.getSnapshot);
  useEffect(store.start, [store]);
  const install = useInstall();

  const reachable =
    view.connection === "live" || view.connection === "reconnecting";
  const available = view.lights.filter(
    ({ device }) => device.availability === "online",
  );
  const confirmedOn = available.filter(
    ({ device }) => device.confirmed_state?.power,
  ).length;
  const simulated = view.lights.some(
    ({ device }) => device.mode === "simulated",
  );
  const hasLights = view.lights.length > 0;

  return (
    <>
      <header className="topbar">
        <div className="shell flex min-h-17 items-center justify-between gap-3">
          <div className="brand">
            <img src="/icons/lumo-192.png" alt="" width={32} height={32} /> Lumo
          </div>
          <div className="header-utilities flex items-center gap-2 sm:gap-3">
            {simulated && <span className="simulation">Simulation</span>}
            <span
              className="connection"
              role="status"
              data-connection={view.connection}
            >
              <span className="status-dot" aria-hidden="true" />
              {connectionLabels[view.connection]}
            </span>
            {install && (
              <button
                type="button"
                className="icon-button header-action"
                aria-label="Install Lumo"
                title="Install Lumo"
                onClick={install}
              >
                <Download size={19} />
              </button>
            )}
            {view.session && (
              <button
                type="button"
                className="icon-button header-action"
                aria-label="Sign out"
                title="Sign out"
                onClick={() => void store.logout()}
              >
                <LogOut size={18} />
              </button>
            )}
          </div>
        </div>
      </header>

      <main className="shell dashboard">
        {view.connection === "locked" ? (
          <SignIn login={store.login} />
        ) : (
          <>
            <div className="page-heading">
              <div>
                <h1>Your lights</h1>
                <p>
                  {hasLights
                    ? `${view.lights.length} ${view.lights.length === 1 ? "light" : "lights"}${reachable ? ` · ${confirmedOn} on` : ""}`
                    : "Control your lights on the local network"}
                </p>
              </div>
              <button
                type="button"
                className="button primary discover-button"
                disabled={!reachable || view.discovering}
                onClick={() => void store.discover()}
              >
                {view.discovering ? (
                  <LoaderCircle className="spin" size={18} />
                ) : (
                  <Radar size={19} />
                )}
                {view.discovering ? "Discovering…" : "Discover lights"}
              </button>
            </div>

            {view.connection === "offline" && (
              <div className="banner banner-error" role="alert">
                <CircleAlert size={20} />
                <div>
                  <strong>Server offline</strong>
                  <p>Light controls are paused until Lumo reconnects.</p>
                </div>
                <button
                  type="button"
                  className="button quiet"
                  onClick={store.retry}
                >
                  Retry
                </button>
              </div>
            )}
            {view.notice && (
              <div
                className={`banner${view.notice.tone === "error" ? " banner-error" : ""}`}
                role={view.notice.tone === "error" ? "alert" : "status"}
              >
                <CircleAlert size={19} />
                <p>{view.notice.message}</p>
                <button
                  type="button"
                  className="icon-button"
                  aria-label="Dismiss message"
                  onClick={store.dismissNotice}
                >
                  <X size={17} />
                </button>
              </div>
            )}

            {hasLights && (
              <>
                <section className="fleet" aria-label="Global power controls">
                  <div className="fleet-description">
                    <div className="fleet-icon">
                      <Power size={19} strokeWidth={1.8} />
                    </div>
                    <div>
                      <h2>All lights</h2>
                      <p>
                        {reachable
                          ? `${available.length} available`
                          : "Connection required"}
                      </p>
                    </div>
                  </div>
                  <div className="fleet-actions">
                    <button
                      type="button"
                      className="button fleet-on"
                      disabled={
                        !reachable ||
                        !available.some(({ state }) => !state?.power)
                      }
                      onClick={() => store.setAll(true)}
                    >
                      Turn all on
                    </button>
                    <button
                      type="button"
                      className="button"
                      disabled={
                        !reachable ||
                        !available.some(({ state }) => state?.power)
                      }
                      onClick={() => store.setAll(false)}
                    >
                      Turn all off
                    </button>
                  </div>
                </section>
                <div className="grid items-start gap-4 md:grid-cols-2 md:gap-5">
                  {view.lights.map((light) => (
                    <LightCard
                      key={light.device.id}
                      light={light}
                      reachable={reachable}
                      onChange={store.change}
                      onRename={store.rename}
                    />
                  ))}
                </div>
              </>
            )}

            {!hasLights && view.connection === "loading" && (
              <div className="empty" role="status">
                <LoaderCircle size={25} className="spin" />
                <h2>Loading lights</h2>
              </div>
            )}
            {!hasLights && reachable && (
              <div className="empty">
                <span className="empty-icon">
                  <Lightbulb size={28} strokeWidth={1.5} />
                </span>
                <h2>
                  {view.discovering ? "Looking for lights" : "No lights found"}
                </h2>
                <p>
                  Connect your WiZ lights to the same network and run discovery.
                </p>
              </div>
            )}
          </>
        )}
      </main>
    </>
  );
}

function SignIn({ login }: { login: (token: string) => Promise<void> }) {
  const [token, setToken] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const secure = location.protocol === "https:";

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!token.trim() || busy) return;
    setBusy(true);
    setError("");
    try {
      await login(token);
      setToken("");
    } catch (error) {
      setError(
        error instanceof ApiError && error.status === 401
          ? "The access token was not accepted."
          : errorMessage(error),
      );
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="sign-in">
      <span className="empty-icon">
        <LockKeyhole size={23} strokeWidth={1.6} />
      </span>
      <h1>Connect to Lumo</h1>
      {secure ? (
        <form onSubmit={(event) => void submit(event)}>
          <label htmlFor="access-token">Access token</label>
          <input
            id="access-token"
            type="password"
            autoComplete="current-password"
            spellCheck={false}
            value={token}
            onChange={(event) => setToken(event.target.value)}
            required
          />
          {error && (
            <p className="light-error" role="alert">
              {error}
            </p>
          )}
          <button className="button primary" disabled={busy || !token.trim()}>
            {busy ? "Connecting…" : "Connect"}
          </button>
        </form>
      ) : (
        <p>Open the HTTPS address configured for Lumo to sign in.</p>
      )}
    </section>
  );
}
