import { useMemo, useState } from "react";
import { History, Search, X } from "lucide-react";
import type { AdminState } from "../types";
import { describeActivity, formatUtc } from "../utils";

interface Props {
  state: AdminState;
}

export function ActivityPage({ state }: Props) {
  const [query, setQuery] = useState("");
  const [memberId, setMemberId] = useState("");
  const [workspaceId, setWorkspaceId] = useState("");
  const [date, setDate] = useState("");

  const names = useMemo(
    () =>
      new Map([
        ...state.members.map(m => [m.id, m.name] as const),
        ...state.workspaces.map(w => [w.id, w.name] as const),
      ]),
    [state.members, state.workspaces],
  );

  const search = query.trim().toLowerCase();
  const hasFilters = Boolean(search || memberId || workspaceId || date);

  const rows = useMemo(() => {
    return state.activity.flatMap((event, index) => {
      const targets = event.target.split(" ");
      const info = describeActivity(event, names);
      if (date && formatUtc(event.at).slice(0, 10) !== date) return [];
      if (workspaceId && !targets.includes(workspaceId)) return [];
      if (memberId && event.actor !== memberId && !targets.includes(memberId)) return [];
      if (
        search &&
        ![event.actor, info.actorName, event.action, info.label, event.target, info.targetSummary, event.result].some(
          text => text.toLowerCase().includes(search),
        )
      ) {
        return [];
      }
      return [{ id: index, event, info }];
    });
  }, [state.activity, names, date, workspaceId, memberId, search]);

  return (
    <div className="page">
      <div className="page-header">
        <div>
          <h1>Activity</h1>
          <p className="page-subtitle">
            Latest 500 admin and workspace sync events on this server. Times are shown in UTC.
          </p>
        </div>
      </div>

      <div className="toolbar toolbar-wrap">
        <label className="search-field">
          <Search size={15} aria-hidden />
          <input
            type="search"
            aria-label="Search activity"
            placeholder="Search events…"
            value={query}
            onChange={event => setQuery(event.target.value)}
          />
        </label>

        <select
          aria-label="Filter by member"
          className="filter-select"
          value={memberId}
          onChange={event => setMemberId(event.target.value)}
        >
          <option value="">All members</option>
          {state.members.map(m => (
            <option key={m.id} value={m.id}>
              {m.name}
            </option>
          ))}
        </select>

        <select
          aria-label="Filter by workspace"
          className="filter-select"
          value={workspaceId}
          onChange={event => setWorkspaceId(event.target.value)}
        >
          <option value="">All workspaces</option>
          {state.workspaces.map(w => (
            <option key={w.id} value={w.id}>
              {w.name}
            </option>
          ))}
        </select>

        <input
          type="date"
          aria-label="Date (UTC)"
          className="filter-date"
          value={date}
          onChange={event => setDate(event.target.value)}
        />

        {hasFilters && (
          <button
            type="button"
            className="btn btn-sm btn-ghost"
            onClick={() => {
              setQuery("");
              setMemberId("");
              setWorkspaceId("");
              setDate("");
            }}
          >
            <X size={14} aria-hidden />
            Clear filters
          </button>
        )}
      </div>

      {!rows.length ? (
        <div className="empty-card" role="status">
          <History size={28} aria-hidden />
          <h2>{hasFilters ? "No matching events" : "No activity yet"}</h2>
          <p>
            {hasFilters
              ? "Try widening your filters."
              : "Admin changes and synced workspace edits will appear here."}
          </p>
        </div>
      ) : (
        <div className="table-wrap">
          <table className="data-table" aria-label="Activity">
            <thead>
              <tr>
                <th scope="col">Time (UTC)</th>
                <th scope="col">Actor</th>
                <th scope="col">Event</th>
                <th scope="col">Target</th>
                <th scope="col">Result</th>
              </tr>
            </thead>
            <tbody>
              {rows.map(({ id, event, info }) => (
                <tr key={id}>
                  <td data-label="Time (UTC)" className="mono-cell">
                    {formatUtc(event.at)}
                  </td>
                  <td data-label="Actor">
                    <strong>{info.actorName}</strong>
                  </td>
                  <td data-label="Event">{info.label}</td>
                  <td data-label="Target">
                    <span>{info.targetSummary}</span>
                  </td>
                  <td data-label="Result">
                    <span
                      className={
                        event.result === "denied" || event.result === "failed"
                          ? "status-dot status-danger"
                          : "status-dot status-ok"
                      }
                    >
                      {event.result}
                    </span>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}
