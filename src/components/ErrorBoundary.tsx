import { Component, type ErrorInfo, type ReactNode } from "react";
import { AlertTriangle } from "lucide-react";
import i18n, { english } from "../i18n";

/** Translating can be what crashed, so this must not throw. */
function crashText(key: keyof typeof english.browse.crash): string {
  try {
    return i18n.t(`browse:crash.${key}`);
  } catch {
    return english.browse.crash[key];
  }
}

interface Props {
  children: ReactNode;
  resetKey?: unknown;
  onGoHome: () => void;
  fallback?: (actions: { reload: () => void; goHome: () => void }) => ReactNode;
}

interface State {
  error: Error | null;
}

export default class ErrorBoundary extends Component<Props, State> {
  state: State = { error: null };

  static getDerivedStateFromError(error: Error): State {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error("[ErrorBoundary] uncaught render error:", error, info);
  }

  componentDidUpdate(prev: Props) {
    if (prev.resetKey !== this.props.resetKey && this.state.error) {
      this.setState({ error: null });
    }
  }

  handleReload = () => {
    window.location.reload();
  };

  handleGoHome = () => {
    this.setState({ error: null });
    this.props.onGoHome();
  };

  render() {
    if (!this.state.error) return this.props.children;
    if (this.props.fallback) {
      return this.props.fallback({
        reload: this.handleReload,
        goHome: this.handleGoHome,
      });
    }

    return (
      <div className="h-full page-gradient flex items-center justify-center">
        <div className="flex flex-col items-center gap-4 text-center px-8">
          <AlertTriangle size={48} className="text-th-text-disabled" />
          <p className="text-th-text-primary font-semibold text-lg">
            {crashText("title")}
          </p>
          <p className="text-th-text-muted text-sm max-w-md">
            {crashText("message")}
          </p>
          <div className="mt-2 flex gap-3">
            <button
              onClick={this.handleGoHome}
              className="px-6 py-2 bg-th-accent text-th-on-accent rounded-full text-sm font-bold hover:bg-th-accent-hover hover:scale-105 transition-[transform,background-color]"
            >
              {crashText("goHome")}
            </button>
            <button
              onClick={this.handleReload}
              className="px-6 py-2 bg-th-surface-elevated text-th-text-primary border border-th-border rounded-full text-sm font-bold hover:scale-105 transition-transform"
            >
              {crashText("reload")}
            </button>
          </div>
        </div>
      </div>
    );
  }
}
