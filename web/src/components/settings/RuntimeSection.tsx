import { useEffect, useState } from 'react';
import {
  clearRuntimeDiagnostics,
  readRuntimeDiagnostics,
  subscribeRuntimeDiagnostics,
} from '../../state/app/runtimeDiagnostics';
import type { RuntimeDiagnostics } from '../../state/app/runtimeDiagnostics';
import { t as ui } from '../../i18n';

function timeOf(at: number): string {
  try {
    return new Date(at).toLocaleTimeString();
  } catch {
    return String(at);
  }
}

/**
 * The local half of observability: what this tab saw, not what a collector
 * received. It sits in Maintenance because it is evidence for a bug report,
 * not a control the user should need every day.
 */
export function RuntimeSection() {
  const [state, setState] = useState<RuntimeDiagnostics>(() => readRuntimeDiagnostics());

  useEffect(() => subscribeRuntimeDiagnostics(() => {
    setState(readRuntimeDiagnostics());
  }), []);

  const { metrics, incidents } = state;
  return (
    <div className="settings-runtime" data-testid="settings-runtime">
      <div className="settings-row settings-row-actions doctor-actions">
        <button
          type="button"
          className="button"
          data-testid="settings-runtime-clear"
          onClick={() => {
            clearRuntimeDiagnostics();
          }}
        >{ui('settings.runtime.clear')}</button>
        <span className="muted">{ui('settings.runtime.localOnly')}</span>
      </div>

      <dl className="doctor-paths">
        <dt>{ui('settings.runtime.longTasks')}</dt>
        <dd>{ui('settings.runtime.longTasksValue', {
          count: String(metrics.longTasks),
          ms: String(metrics.longestTaskMs),
        })}</dd>
        <dt>{ui('settings.runtime.layoutShift')}</dt>
        <dd>{metrics.layoutShift.toFixed(3)}</dd>
        <dt>{ui('settings.runtime.lcp')}</dt>
        <dd>{metrics.largestContentfulPaintMs === null ? '—' : `${String(metrics.largestContentfulPaintMs)} ms`}</dd>
        <dt>{ui('settings.runtime.navigation')}</dt>
        <dd>{metrics.navigationMs === null ? '—' : `${String(metrics.navigationMs)} ms`}</dd>
      </dl>

      {incidents.length === 0 ? (
        <p className="settings-note" data-testid="settings-runtime-empty">
          {ui('settings.runtime.empty')}
        </p>
      ) : (
        <ul className="doctor-checks" data-testid="settings-runtime-incidents">
          {incidents.map((incident, index) => (
            <li key={`${String(incident.at)}-${String(index)}`} className="doctor-check" data-status="fail">
              <span className="doctor-status doctor-status-fail">
                {incident.kind === 'rejection' ? ui('settings.runtime.rejection') : ui('settings.runtime.error')}
              </span>
              <div className="doctor-check-body">
                <div className="doctor-check-name">{timeOf(incident.at)}</div>
                <div className="doctor-check-detail">{incident.message}</div>
                <div className="doctor-check-hint">{incident.source}</div>
              </div>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
