import { Component } from "react";
import type { ReactNode, ErrorInfo } from "react";
import { useTranslation } from "@/i18n";

interface Props {
  children: ReactNode;
  resetKey?: string;
}

interface State {
  hasError: boolean;
}

const Fallback = ({ onReset }: { onReset: () => void }) => {
  const { t } = useTranslation();
  return (
    <div role="alert" className="flex-1 min-h-dvh md:min-h-0 flex items-center justify-center p-4">
      <div className="text-center">
        <h2 className="text-lg font-semibold text-slate-100 mb-1">{t.common.somethingWrong}</h2>
        <p className="text-sm text-muted mb-4">{t.common.unexpectedError}</p>
        <button
          type="button"
          onClick={onReset}
          className="px-4 py-2 rounded-lg text-sm font-medium bg-indigo-600 hover:bg-indigo-500 text-white"
        >
          {t.common.tryAgain}
        </button>
      </div>
    </div>
  );
};

export class ErrorBoundary extends Component<Props, State> {
  state: State = { hasError: false };

  static getDerivedStateFromError(): State {
    return { hasError: true };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error("ErrorBoundary caught:", error, info);
  }

  componentDidUpdate(prev: Props) {
    if (this.state.hasError && prev.resetKey !== this.props.resetKey) {
      this.setState({ hasError: false });
    }
  }

  render() {
    if (this.state.hasError) {
      return <Fallback onReset={() => this.setState({ hasError: false })} />;
    }
    return this.props.children;
  }
}
