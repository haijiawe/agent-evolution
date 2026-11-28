// The collapsible evidence strip above the workbench: plan, changed files, and
// the context the agent is running in. It is collapsed by default so the work
// surface stays the largest thing on screen; opening it is a deliberate "show
// me the receipts" action, not another permanent dashboard row.
import { fileUnit, t as ui } from '../i18n';
import { planCounts, type Plan } from '../state/plan';
import type { TurnChangeFile } from '../state/turnChanges';

export interface WorkSurfaceDetailsProps {
  plan: Plan | null;
  files: readonly TurnChangeFile[];
  addedLines: number;
  removedLines: number;
  /** Human-readable workspace label; the full path stays in the tooltip. */
  workspace: string;
  workspacePath: string;
  workbench: string;
  model: string;
  blocksLabel: string | null;
}

function planSummary(plan: Plan | null): string {
  if (plan === null) return ui('surface.noPlanShort');
  const counts = planCounts(plan.items);
  return `${String(counts.completed)}/${String(plan.items.length)}`;
}

export function WorkSurfaceDetails({
  plan,
  files,
  addedLines,
  removedLines,
  workspace,
  workspacePath,
  workbench,
  model,
  blocksLabel,
}: WorkSurfaceDetailsProps) {
  // Every row in the context column is a fact the session log already holds;
  // counting them in the summary makes "open the details" a promise with a
  // number behind it, not an empty disclosure triangle.
  const contextCount = 3 + (blocksLabel !== null && blocksLabel !== '' ? 1 : 0);
  return (
    <details className="cv-sections" data-testid="work-surface-details">
      <summary className="cv-sections-summary">
        <span>{ui('surface.details')}</span>
        <span className="cv-sections-counts">
          <span>{`${ui('surface.progress')} ${planSummary(plan)}`}</span>
          <span>{`${ui('surface.artifacts')} ${String(files.length)}`}</span>
          <span>{`${ui('surface.context')} ${String(contextCount)}`}</span>
        </span>
      </summary>
      <div className="cv-sections-body">
        <section className="cv-section">
          <h4 className="cv-section-title">{ui('surface.progress')}</h4>
          {plan === null ? (
            <p className="cv-section-empty">{ui('surface.noPlan')}</p>
          ) : (
            <ol className="cv-section-list">
              {plan.items.map((item, index) => (
                <li
                  key={`${String(plan.seq)}-${String(index)}`}
                  className={`cv-section-item cv-section-item-${item.status}`}
                >
                  <span className="cv-section-mark" aria-hidden="true" />
                  <span className="cv-section-text">{item.text}</span>
                </li>
              ))}
            </ol>
          )}
        </section>

        <section className="cv-section">
          <h4 className="cv-section-title">{ui('surface.artifacts')}</h4>
          {files.length === 0 ? (
            <p className="cv-section-empty">{ui('surface.noChanges')}</p>
          ) : (
            <>
              <p className="cv-section-total">
                <span>{`${String(files.length)}`}{fileUnit(files.length)}</span>
                <span className="task-bar-add">{`+${String(addedLines)}`}</span>
                <span className="task-bar-del">{`−${String(removedLines)}`}</span>
              </p>
              <ul className="cv-file-list">
                {files.map((file) => (
                  <li key={file.path} className="cv-file-row">
                    <span className="cv-file-path" title={file.path}>{file.path}</span>
                    <span className="cv-file-delta">
                      <span className="task-bar-add">{`+${String(file.added)}`}</span>
                      <span className="task-bar-del">{`−${String(file.removed)}`}</span>
                    </span>
                  </li>
                ))}
              </ul>
            </>
          )}
        </section>

        <section className="cv-section">
          <h4 className="cv-section-title">{ui('surface.context')}</h4>
          <dl className="cv-context-list">
            <div>
              <dt>{ui('surface.workspace')}</dt>
              <dd title={workspacePath}>{workspace}</dd>
            </div>
            <div>
              <dt>{ui('surface.workbench')}</dt>
              <dd>{workbench}</dd>
            </div>
            <div>
              <dt>{ui('surface.model')}</dt>
              <dd>{model}</dd>
            </div>
            {blocksLabel !== null && blocksLabel !== '' && (
              <div>
                <dt>{ui('surface.blocks')}</dt>
                <dd>{blocksLabel}</dd>
              </div>
            )}
          </dl>
        </section>
      </div>
    </details>
  );
}
