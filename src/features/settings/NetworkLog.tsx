import { useEffect, useRef, useState } from "react";
import { useNetActivity } from "../../app/useNetActivity";
import { commands, type NetLogEntry } from "../../ipc/bindings";
import { errorText } from "../../ipc/errors";
import { APP_NAME } from "../../brand";

/** How many of the newest requests the page shows. */
export const LOG_ROWS = 100;

function startOfDay(d: Date): number {
  return new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
}

/** "Today, 2:41 PM", "Yesterday, 9:05 AM", "Nov 24, 9:05 AM". */
export function formatLogTime(at: number, now: Date): string {
  const d = new Date(at);
  const time = d.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
  const days = Math.round((startOfDay(now) - startOfDay(d)) / 86_400_000);
  if (days <= 0) return `Today, ${time}`;
  if (days === 1) return `Yesterday, ${time}`;
  const date = d.toLocaleDateString(undefined, {
    month: "short",
    day: "numeric",
    ...(d.getFullYear() === now.getFullYear() ? {} : { year: "numeric" }),
  });
  return `${date}, ${time}`;
}

/**
 * Every request the app has made: when, to which host, and why. Reloads
 * itself when a request finishes. With nothing in it, says so: nothing has
 * left this computer.
 */
export function NetworkLog({ now }: { now?: Date }) {
  const [rows, setRows] = useState<NetLogEntry[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const { active } = useNetActivity();
  const seq = useRef(0);

  // On first show, and each time the last request in flight ends.
  useEffect(() => {
    if (active > 0) return;
    const n = ++seq.current;
    commands.networkLog(LOG_ROWS).then(
      (list) => {
        if (n !== seq.current) return;
        setRows(list);
        setError(null);
      },
      (e: unknown) => {
        if (n === seq.current) setError(errorText(e));
      },
    );
  }, [active]);

  const clock = now ?? new Date();

  return (
    <div className="netlog-wrap">
      <h3 className="settings-sub__title" id="netlog-title">
        Network log
      </h3>
      <p className="settings-sub__lead">
        Every time {APP_NAME} uses the internet, it is written here: when, which website, and why.
        Programs you add under Connections make their own requests, and those are not listed here.
      </p>
      {error !== null && (
        <p className="settings-problem" role="alert">
          {error}
        </p>
      )}
      {rows === null && error === null && (
        <div className="settings-skeleton" aria-busy="true">
          <div className="settings-skeleton__line" />
          <div className="settings-skeleton__line settings-skeleton__line--short" />
        </div>
      )}
      {rows?.length === 0 && (
        <div className="netlog-empty">
          <p className="netlog-empty__title">Nothing has left this computer.</p>
          <p className="netlog-empty__body">
            When {APP_NAME} downloads a model or checks for an update, each request is listed here.
          </p>
        </div>
      )}
      {rows !== null && rows.length > 0 && (
        <>
          <table className="netlog" aria-label="Requests this app has made">
            <thead>
              <tr>
                <th scope="col">When</th>
                <th scope="col">Website</th>
                <th scope="col">Why</th>
              </tr>
            </thead>
            <tbody>
              {rows.map((r, i) => (
                <tr key={`${String(r.at)}-${String(i)}`}>
                  <td className="netlog__when">
                    <time dateTime={new Date(r.at).toISOString()}>
                      {formatLogTime(r.at, clock)}
                    </time>
                  </td>
                  <td className="netlog__host">{r.host}</td>
                  <td>
                    {r.purpose}
                    {r.status === 0 && (
                      <span className="netlog__note">No answer. It may still have been sent.</span>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
          {rows.length >= LOG_ROWS && (
            <p className="settings-sub__lead">
              Showing the latest {LOG_ROWS} requests, newest first.
            </p>
          )}
        </>
      )}
    </div>
  );
}
