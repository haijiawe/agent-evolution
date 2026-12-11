// The last line of defence: a render error in the app shell, a session screen
// or a lazy route must not leave a blank page. Panel-level boundaries keep the
// rest of the workbench alive; this one keeps the document alive when the
// failure is above them.
import { Component, type ErrorInfo, type ReactNode } from 'react';
import { t as ui } from '../../i18n';
import './app-error-boundary.css';

interface Props {
  children: ReactNode;
}

interface State {
  error: Error | null;
}

export class AppErrorBoundary extends Component<Props, State> {
  override state: State = { error: null };

  static getDerivedStateFromError(error: Error): State {
    return { error };
  }

  override componentDidCatch(error: Error, info: ErrorInfo): void {
    // The local runtime diagnostics listener records window errors; this log is
    // the component stack React only exposes to a boundary.
    console.error('[app-boundary]', error, info.componentStack);
  }

  override render(): ReactNode {
    if (this.state.error === null) return this.props.children;
    return (
      <main className="app-error-screen" role="alert" data-testid="app-error-screen">
        <div className="app-error-card">
          <p className="app-error-kicker">{ui('app.error.kicker')}</p>
          <h1 className="app-error-title">{ui('app.error.title')}</h1>
          <p className="app-error-note">{ui('app.error.note')}</p>
          <pre className="app-error-detail">{this.state.error.message}</pre>
          <button
            type="button"
            className="button app-error-reload"
            onClick={() => window.location.reload()}
          >
            {ui('app.error.reload')}
          </button>
        </div>
      </main>
    );
  }
}
